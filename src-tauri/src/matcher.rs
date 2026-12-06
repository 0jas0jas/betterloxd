//! Matches imported films to TMDB, stores their details and caches posters.
//! Runs a few requests at once and reports progress to the UI as `match-progress` events.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use reqwest::Client;
use rusqlite::{Connection, params};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::task::JoinSet;

use crate::AppState;
use crate::error::{AppError, AppResult};
use crate::secrets::{self, Provider};
use crate::tmdb::{self, MovieDetails};

const IN_FLIGHT: usize = 6;
const TOP_CAST: usize = 10;
const MAX_KEYWORDS: usize = 30;

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchProgress {
    pub done: usize,
    pub total: usize,
    pub matched: usize,
    pub unmatched: usize,
    /// Network errors; those films stay pending and are retried next run.
    pub failed: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchCounts {
    pub pending: i64,
    pub matched: i64,
    pub unmatched: i64,
}

pub fn counts(conn: &Connection) -> AppResult<MatchCounts> {
    let count = |status: &str| {
        conn.query_row(
            "SELECT COUNT(*) FROM films WHERE match_status = ?1",
            [status],
            |r| r.get::<_, i64>(0),
        )
    };
    Ok(MatchCounts {
        pending: count("pending")?,
        matched: count("matched")? + count("manual")?,
        unmatched: count("unmatched")?,
    })
}

pub fn posters_dir(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("posters")
}

/// Resets the "running" flag even if the run fails or panics.
pub(crate) struct RunningGuard<'a>(pub &'a std::sync::atomic::AtomicBool);
impl Drop for RunningGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub async fn run(app: AppHandle) -> AppResult<MatchProgress> {
    let state = app.state::<AppState>();
    if state.matching.swap(true, Ordering::SeqCst) {
        return Err(AppError::Invalid("Matching is already running.".into()));
    }
    let _guard = RunningGuard(&state.matching);

    let key = tauri::async_runtime::spawn_blocking(|| secrets::require(Provider::Tmdb))
        .await
        .map_err(|e| AppError::Other(e.to_string()))??;
    let posters = posters_dir(&state.data_dir);
    std::fs::create_dir_all(&posters).map_err(|e| AppError::Other(e.to_string()))?;

    // Films from the RSS feed arrive with a TMDB id already; the rest need a search.
    let pending: Vec<(i64, String, Option<i64>, Option<i64>)> = {
        let conn = state.db.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, year, tmdb_id FROM films WHERE match_status = 'pending' ORDER BY id",
        )?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?
    };

    let mut progress = MatchProgress {
        total: pending.len(),
        ..Default::default()
    };
    let _ = app.emit("match-progress", &progress);

    let mut queue = pending.into_iter();
    let mut tasks = JoinSet::new();
    loop {
        while tasks.len() < IN_FLIGHT {
            let Some((film_id, name, year, known_id)) = queue.next() else {
                break;
            };
            let (http, key, posters) = (state.http.clone(), key.clone(), posters.clone());
            tasks.spawn(async move {
                let outcome = match known_id {
                    Some(id) => fetch_and_cache(&http, &key, id, &posters).await.map(Some),
                    None => match_one(&http, &key, &name, year, &posters).await,
                };
                (film_id, outcome)
            });
        }
        let Some(joined) = tasks.join_next().await else {
            break;
        };
        let (film_id, outcome) = joined.map_err(|e| AppError::Other(e.to_string()))?;

        match outcome {
            Ok(Some(details)) => {
                let conn = state.db.lock().unwrap();
                store_details(&conn, &details)?;
                set_match(&conn, film_id, details.id, "matched")?;
                progress.matched += 1;
            }
            Ok(None) => {
                state.db.lock().unwrap().execute(
                    "UPDATE films SET match_status = 'unmatched' WHERE id = ?1",
                    [film_id],
                )?;
                progress.unmatched += 1;
            }
            // A bad key will fail every film, so stop instead of grinding through them.
            Err(e @ AppError::Invalid(_)) => {
                tasks.abort_all();
                return Err(e);
            }
            Err(_) => progress.failed += 1,
        }
        progress.done += 1;
        let _ = app.emit("match-progress", &progress);
    }
    Ok(progress)
}

async fn match_one(
    http: &Client,
    key: &str,
    name: &str,
    year: Option<i64>,
    posters: &std::path::Path,
) -> AppResult<Option<MovieDetails>> {
    let Some(hit) = tmdb::find_movie(http, key, name, year).await? else {
        return Ok(None);
    };
    Ok(Some(fetch_and_cache(http, key, hit.id, posters).await?))
}

/// Fetches a movie's details and downloads its poster.
pub(crate) async fn fetch_and_cache(
    http: &Client,
    key: &str,
    tmdb_id: i64,
    posters: &std::path::Path,
) -> AppResult<MovieDetails> {
    let details = tmdb::movie_details(http, key, tmdb_id).await?;
    if let Some(path) = &details.poster_path {
        // A missing poster isn't worth failing the match over.
        let _ =
            tmdb::download_poster(http, path, &posters.join(format!("{}.jpg", details.id))).await;
    }
    Ok(details)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnmatchedFilm {
    pub id: i64,
    pub name: String,
    pub year: Option<i64>,
    pub letterboxd_uri: Option<String>,
}

pub fn list_unmatched(conn: &Connection) -> AppResult<Vec<UnmatchedFilm>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, year, letterboxd_uri FROM films
         WHERE match_status = 'unmatched' ORDER BY name COLLATE NOCASE",
    )?;
    let films = stmt
        .query_map([], |r| {
            Ok(UnmatchedFilm {
                id: r.get(0)?,
                name: r.get(1)?,
                year: r.get(2)?,
                letterboxd_uri: r.get(3)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(films)
}

/// Links a film to the TMDB movie the user picked. Manual matches are never overwritten
/// by automatic matching.
pub async fn match_manually(state: &AppState, film_id: i64, tmdb_id: i64) -> AppResult<()> {
    let key = tauri::async_runtime::spawn_blocking(|| secrets::require(Provider::Tmdb))
        .await
        .map_err(|e| AppError::Other(e.to_string()))??;
    let posters = posters_dir(&state.data_dir);
    std::fs::create_dir_all(&posters).map_err(|e| AppError::Other(e.to_string()))?;
    let details = fetch_and_cache(&state.http, &key, tmdb_id, &posters).await?;
    let conn = state.db.lock().unwrap();
    store_details(&conn, &details)?;
    set_match(&conn, film_id, tmdb_id, "manual")
}

fn set_match(conn: &Connection, film_id: i64, tmdb_id: i64, status: &str) -> AppResult<()> {
    let changed = conn.execute(
        "UPDATE films SET tmdb_id = ?2, match_status = ?3 WHERE id = ?1",
        params![film_id, tmdb_id, status],
    )?;
    if changed == 0 {
        return Err(AppError::Invalid(
            "That film is no longer in your library.".into(),
        ));
    }
    Ok(())
}

/// Saves a movie's details and its features (genres, director, cast, keywords).
pub fn store_details(conn: &Connection, d: &MovieDetails) -> AppResult<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO tmdb_movies (tmdb_id, title, original_title, release_date, runtime, overview,
                                  poster_path, backdrop_path, vote_average, popularity, fetched_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, datetime('now'))
         ON CONFLICT (tmdb_id) DO UPDATE SET
             title = excluded.title, original_title = excluded.original_title,
             release_date = excluded.release_date, runtime = excluded.runtime,
             overview = excluded.overview, poster_path = excluded.poster_path,
             backdrop_path = excluded.backdrop_path, vote_average = excluded.vote_average,
             popularity = excluded.popularity, fetched_at = excluded.fetched_at",
        params![
            d.id,
            d.title,
            d.original_title,
            d.release_date,
            d.runtime,
            d.overview,
            d.poster_path,
            d.backdrop_path,
            d.vote_average,
            d.popularity
        ],
    )?;
    tx.execute("DELETE FROM tmdb_features WHERE tmdb_id = ?1", [d.id])?;
    {
        let mut insert = tx.prepare(
            "INSERT OR IGNORE INTO tmdb_features (tmdb_id, kind, feature_id, name, ord)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for (i, g) in d.genres.iter().enumerate() {
            insert.execute(params![d.id, "genre", g.id, g.name, i as i64])?;
        }
        let directors = d.credits.crew.iter().filter(|c| c.job == "Director");
        for (i, c) in directors.enumerate() {
            insert.execute(params![d.id, "director", c.id, c.name, i as i64])?;
        }
        let mut cast: Vec<_> = d.credits.cast.iter().collect();
        cast.sort_by_key(|c| c.order);
        for c in cast.into_iter().take(TOP_CAST) {
            insert.execute(params![d.id, "cast", c.id, c.name, c.order])?;
        }
        for (i, k) in d.keywords.keywords.iter().take(MAX_KEYWORDS).enumerate() {
            insert.execute(params![d.id, "keyword", k.id, k.name, i as i64])?;
        }
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    #[test]
    fn stores_details_and_features() {
        let conn = db::open_in_memory().unwrap();
        let details: MovieDetails = serde_json::from_value(serde_json::json!({
            "id": 949, "title": "Heat", "original_title": "Heat", "release_date": "1995-12-15",
            "runtime": 170, "overview": "…", "poster_path": "/p.jpg", "backdrop_path": null,
            "vote_average": 7.9, "popularity": 50.0,
            "genres": [{ "id": 80, "name": "Crime" }, { "id": 18, "name": "Drama" }],
            "credits": {
                "cast": [{ "id": 2, "name": "Robert De Niro", "order": 1 },
                         { "id": 1, "name": "Al Pacino", "order": 0 }],
                "crew": [{ "id": 3, "name": "Michael Mann", "job": "Director" },
                         { "id": 3, "name": "Michael Mann", "job": "Writer" }]
            },
            "keywords": { "keywords": [{ "id": 10, "name": "heist" }] }
        }))
        .unwrap();
        store_details(&conn, &details).unwrap();
        // Storing twice replaces rather than duplicates.
        store_details(&conn, &details).unwrap();

        let count = |kind: &str| -> i64 {
            conn.query_row(
                "SELECT COUNT(*) FROM tmdb_features WHERE tmdb_id = 949 AND kind = ?1",
                [kind],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(count("genre"), 2);
        assert_eq!(count("director"), 1);
        assert_eq!(count("cast"), 2);
        assert_eq!(count("keyword"), 1);
        let runtime: i64 = conn
            .query_row(
                "SELECT runtime FROM tmdb_movies WHERE tmdb_id = 949",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(runtime, 170);
    }

    #[test]
    fn unmatched_films_are_listed_and_manual_match_clears_them() {
        let conn = db::open_in_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO films (id, name, year, match_status) VALUES
                 (1, 'Squid Game', 2021, 'unmatched'),
                 (2, 'Heat', 1995, 'matched'),
                 (3, 'Messe Noire', 1928, 'unmatched');",
        )
        .unwrap();
        let names: Vec<_> = list_unmatched(&conn)
            .unwrap()
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert_eq!(names, ["Messe Noire", "Squid Game"]);

        set_match(&conn, 3, 12345, "manual").unwrap();
        assert_eq!(list_unmatched(&conn).unwrap().len(), 1);
        assert_eq!(counts(&conn).unwrap().matched, 2);
        assert!(set_match(&conn, 99, 1, "manual").is_err());
    }
}

/// Searches TMDB for the first films of a real export and reports the match rate.
/// Run with: BETTERLOXD_EXPORT=/path/to/export.zip cargo test -- --ignored real_match_rate --nocapture
#[cfg(test)]
mod live {
    #[test]
    #[ignore]
    fn real_match_rate() {
        let path = std::env::var("BETTERLOXD_EXPORT").expect("set BETTERLOXD_EXPORT");
        let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
        let data = crate::import::export::read_zip(file).unwrap();
        let key = crate::secrets::require(crate::secrets::Provider::Tmdb).unwrap();
        let http = reqwest::Client::new();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let films: Vec<_> = data
            .watched
            .iter()
            .chain(data.watchlist.iter().map(|(f, _)| f))
            .take(
                std::env::var("LIMIT")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(60),
            )
            .collect();
        let mut misses = Vec::new();
        rt.block_on(async {
            for f in &films {
                match crate::tmdb::find_movie(&http, &key, &f.name, f.year)
                    .await
                    .unwrap()
                {
                    Some(hit)
                        if hit.release_date.as_deref().and_then(|d| d.get(..4))
                            != f.year.map(|y| y.to_string()).as_deref() =>
                    {
                        println!(
                            "year differs: {} ({:?}) -> {} ({:?})",
                            f.name, f.year, hit.title, hit.release_date
                        )
                    }
                    Some(_) => {}
                    None => misses.push(format!("{} ({:?})", f.name, f.year)),
                }
            }
        });
        println!(
            "matched {}/{}; misses: {misses:?}",
            films.len() - misses.len(),
            films.len()
        );
    }
}
