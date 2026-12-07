//! Everything the film page shows about one TMDB film: its details, the user's own
//! history with it, and how it lines up with their taste.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

use crate::error::{AppError, AppResult};
use crate::matcher::posters_dir;
use crate::recommend;
use crate::tmdb;

/// Only features the user feels this strongly about are called out as strengths or drawbacks.
const NOTABLE: f64 = 0.1;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub id: i64,
    pub name: String,
    /// The user's taste score for this person/genre/keyword; None if they've never
    /// watched a film with it.
    pub score: Option<f64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fit {
    /// "Director", "Actor", "Genre" or "Theme".
    pub kind: &'static str,
    pub name: String,
    pub score: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiaryEntry {
    pub watched_date: Option<String>,
    pub rating: Option<f64>,
    pub rewatch: bool,
    pub review: Option<String>,
    pub tags: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YourHistory {
    pub watched: bool,
    pub rating: Option<f64>,
    pub liked: bool,
    pub in_watchlist: bool,
    pub letterboxd_uri: Option<String>,
    /// Newest first.
    pub diary: Vec<DiaryEntry>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilmDetail {
    pub tmdb_id: i64,
    pub title: String,
    /// Only when it differs from the title.
    pub original_title: Option<String>,
    pub year: Option<i64>,
    pub release_date: Option<String>,
    pub runtime: Option<i64>,
    pub overview: Option<String>,
    /// Cached poster on disk, if downloaded.
    pub poster: Option<String>,
    /// TMDB URL for the poster, for films whose poster isn't cached.
    pub poster_url: Option<String>,
    pub backdrop_url: Option<String>,
    pub vote_average: Option<f64>,
    pub directors: Vec<Tag>,
    pub cast: Vec<Tag>,
    pub genres: Vec<Tag>,
    pub keywords: Vec<Tag>,
    /// None if the film isn't in the user's Letterboxd data.
    pub history: Option<YourHistory>,
    /// Overall fit with the user's taste, roughly "stars above your average".
    pub taste_score: f64,
    pub strengths: Vec<Fit>,
    pub drawbacks: Vec<Fit>,
    /// Claude's reason, if the film is in the current For You feed.
    pub recommendation: Option<String>,
}

pub fn detail(conn: &Connection, data_dir: &Path, tmdb_id: i64) -> AppResult<FilmDetail> {
    type Row = (
        String,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<f64>,
    );
    let row: Option<Row> = conn
        .query_row(
            "SELECT title, original_title, release_date, runtime, overview, poster_path,
                    backdrop_path, vote_average
             FROM tmdb_movies WHERE tmdb_id = ?1",
            [tmdb_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()?;
    let Some((
        title,
        original_title,
        release_date,
        runtime,
        overview,
        poster_path,
        backdrop_path,
        vote_average,
    )) = row
    else {
        return Err(AppError::Invalid(
            "Betterloxd doesn't have details for this film.".into(),
        ));
    };

    let weights = recommend::weights(conn, &["director", "cast", "genre", "keyword"])?;
    let tags = |kind: &'static str, limit: i64| -> AppResult<Vec<Tag>> {
        let mut stmt = conn.prepare(
            "SELECT feature_id, name FROM tmdb_features
             WHERE tmdb_id = ?1 AND kind = ?2 ORDER BY ord LIMIT ?3",
        )?;
        let rows = stmt.query_map(rusqlite::params![tmdb_id, kind, limit], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name) = row?;
            out.push(Tag {
                id,
                name,
                score: weights.get(&(kind, id)).copied(),
            });
        }
        Ok(out)
    };
    let directors = tags("director", 5)?;
    let cast = tags("cast", 12)?;
    let genres = tags("genre", 10)?;
    let keywords = tags("keyword", 30)?;

    let features = recommend::features_of(conn, tmdb_id)?;
    let taste_score =
        recommend::taste_score(&features, &weights) + vote_average.map_or(0.0, recommend::quality);
    let (strengths, drawbacks) = fit(&directors, &cast, &genres, &keywords);

    let poster = posters_dir(data_dir).join(format!("{tmdb_id}.jpg"));
    let poster = poster.exists().then(|| poster.display().to_string());
    let poster_url = match (&poster, &poster_path) {
        (None, Some(p)) => Some(tmdb::image_url(tmdb::POSTER_SIZE, p)),
        _ => None,
    };

    Ok(FilmDetail {
        tmdb_id,
        original_title: original_title.filter(|o| *o != title),
        title,
        year: release_date
            .as_deref()
            .and_then(|d| d.get(..4)?.parse().ok()),
        release_date,
        runtime: runtime.filter(|r| *r > 0),
        overview: overview.filter(|o| !o.is_empty()),
        poster,
        poster_url,
        backdrop_url: backdrop_path.map(|p| tmdb::image_url("w1280", &p)),
        vote_average: vote_average.filter(|v| *v > 0.0),
        directors,
        cast,
        genres,
        keywords,
        history: history(conn, tmdb_id)?,
        taste_score,
        strengths,
        drawbacks,
        recommendation: conn
            .query_row(
                "SELECT reason FROM recommendations WHERE tmdb_id = ?1",
                [tmdb_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten(),
    })
}

/// The features the user feels most strongly about, for and against. Only the leading
/// cast count, matching how the taste score treats them.
fn fit(directors: &[Tag], cast: &[Tag], genres: &[Tag], keywords: &[Tag]) -> (Vec<Fit>, Vec<Fit>) {
    let groups: [(&'static str, &[Tag]); 4] = [
        ("Director", directors),
        ("Actor", &cast[..cast.len().min(6)]),
        ("Genre", genres),
        ("Theme", keywords),
    ];
    let mut all: Vec<Fit> = groups
        .into_iter()
        .flat_map(|(kind, tags)| {
            tags.iter().filter_map(move |t| {
                t.score.map(|score| Fit {
                    kind,
                    name: t.name.clone(),
                    score,
                })
            })
        })
        .collect();
    all.sort_by(|a, b| b.score.total_cmp(&a.score));
    let strengths = all.iter().filter(|f| f.score >= NOTABLE).take(6);
    let strengths: Vec<Fit> = strengths
        .map(|f| Fit {
            kind: f.kind,
            name: f.name.clone(),
            score: f.score,
        })
        .collect();
    let mut drawbacks: Vec<Fit> = all.into_iter().filter(|f| f.score <= -NOTABLE).collect();
    drawbacks.reverse();
    drawbacks.truncate(4);
    (strengths, drawbacks)
}

/// (films.id, watched, rating, liked, in_watchlist, letterboxd_uri)
type FilmRow = (i64, bool, Option<f64>, bool, bool, Option<String>);

fn history(conn: &Connection, tmdb_id: i64) -> AppResult<Option<YourHistory>> {
    // Two Letterboxd entries can point at one TMDB film (e.g. a re-release); merge them.
    let mut stmt = conn.prepare(
        "SELECT id, watched, rating, liked, in_watchlist, letterboxd_uri FROM films
         WHERE tmdb_id = ?1 ORDER BY watched DESC, id",
    )?;
    let films: Vec<FilmRow> = stmt
        .query_map([tmdb_id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    let Some(first) = films.first() else {
        return Ok(None);
    };
    let mut diary_stmt = conn.prepare(
        "SELECT watched_date, rating, rewatch, review, tags FROM diary_entries
         WHERE film_id = ?1",
    )?;
    let mut diary = Vec::new();
    for f in &films {
        let rows = diary_stmt.query_map([f.0], |r| {
            Ok(DiaryEntry {
                watched_date: r.get(0)?,
                rating: r.get(1)?,
                rewatch: r.get(2)?,
                review: r
                    .get::<_, Option<String>>(3)?
                    .filter(|t| !t.trim().is_empty()),
                tags: r
                    .get::<_, Option<String>>(4)?
                    .filter(|t| !t.trim().is_empty()),
            })
        })?;
        for row in rows {
            diary.push(row?);
        }
    }
    diary.sort_by(|a, b| b.watched_date.cmp(&a.watched_date));
    Ok(Some(YourHistory {
        watched: films.iter().any(|f| f.1),
        rating: films.iter().find_map(|f| f.2),
        liked: films.iter().any(|f| f.3),
        in_watchlist: films.iter().any(|f| f.4),
        letterboxd_uri: first.5.clone(),
        diary,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    #[test]
    fn detail_combines_tmdb_history_and_taste() {
        let conn = db::open_in_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO tmdb_movies (tmdb_id, title, original_title, release_date, runtime,
                                      vote_average, backdrop_path, fetched_at) VALUES
                 (1, 'Loved', 'Loved', '2001-02-03', 100, 7.5, '/b.jpg', ''),
                 (2, 'Meh', 'Meh', '2002-01-01', 90, 6.5, NULL, ''),
                 (3, 'New', 'Nouveau', '2020-01-01', 0, 0, NULL, '');
             INSERT INTO films (id, name, year, tmdb_id, match_status, watched, rating, liked) VALUES
                 (10, 'Loved', 2001, 1, 'matched', 1, 5.0, 1),
                 (11, 'Meh', 2002, 2, 'matched', 1, 2.0, 0);
             INSERT INTO diary_entries (film_id, watched_date, rating, rewatch, review, source, source_key) VALUES
                 (10, '2024-01-01', 4.5, 0, 'Great.', 'export', 'a'),
                 (10, '2025-06-01', 5.0, 1, '  ', 'export', 'b');
             INSERT INTO tmdb_features (tmdb_id, kind, feature_id, name, ord) VALUES
                 (1, 'director', 7, 'Good Director', 0), (3, 'director', 7, 'Good Director', 0),
                 (2, 'genre', 8, 'Dull Genre', 0), (3, 'genre', 8, 'Dull Genre', 0),
                 (3, 'cast', 9, 'Stranger', 0);
             INSERT INTO recommendations (tmdb_id, rank, score, reason) VALUES (3, 0, 1.0, 'Try it.');",
        )
        .unwrap();

        let seen = detail(&conn, Path::new("/nonexistent"), 1).unwrap();
        assert_eq!(seen.year, Some(2001));
        assert_eq!(seen.original_title, None);
        assert_eq!(
            seen.backdrop_url.as_deref(),
            Some("https://image.tmdb.org/t/p/w1280/b.jpg")
        );
        let h = seen.history.unwrap();
        assert!(h.watched && h.liked);
        assert_eq!(h.rating, Some(5.0));
        assert_eq!(h.diary.len(), 2);
        assert_eq!(h.diary[0].watched_date.as_deref(), Some("2025-06-01"));
        assert!(h.diary[0].rewatch && h.diary[0].review.is_none());

        let new = detail(&conn, Path::new("/nonexistent"), 3).unwrap();
        assert!(new.history.is_none());
        assert_eq!(new.original_title.as_deref(), Some("Nouveau"));
        assert_eq!(new.runtime, None);
        assert_eq!(new.recommendation.as_deref(), Some("Try it."));
        assert_eq!(new.strengths[0].name, "Good Director");
        assert_eq!(new.drawbacks[0].name, "Dull Genre");
        assert!(new.cast[0].score.is_none());

        assert!(detail(&conn, Path::new("/nonexistent"), 99).is_err());
    }
}
