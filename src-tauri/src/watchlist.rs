//! "What should I watch tonight?" Picks a few films from the user's own watchlist.
//!
//! Every unwatched watchlist film is scored against the taste profile (the same scoring
//! as the For You feed), filtered by the time available, and the best 30 go to Claude
//! along with the mood the user typed. Claude picks 5 and says why each fits tonight.
//! Without Claude it's the top 5 by score, and the mood can't be taken into account.

use std::path::Path;
use std::sync::Mutex;

use reqwest::Client;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::claude::{self, Configured};
use crate::error::AppResult;
use crate::recommend::{self, Recommendation};

const SHORTLIST: usize = 30;
const PICKS: usize = 5;
const MAX_MOOD_CHARS: usize = 300;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickRequest {
    /// Only films at most this long (minutes).
    pub max_runtime: Option<i64>,
    /// What the user is in the mood for, in their own words.
    pub mood: Option<String>,
    /// Films already shown, for "show me others".
    #[serde(default)]
    pub exclude: Vec<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickView {
    pub items: Vec<Recommendation>,
    /// Watchlist films that passed the filters.
    pub considered: usize,
    /// Unwatched watchlist films with TMDB details, before filters.
    pub watchlist: usize,
    pub reasons_by: Option<String>,
    pub claude_error: Option<String>,
}

const SYSTEM_PROMPT: &str = "You are the watchlist picker in Betterloxd, a film diary app. \
The person wants to watch something tonight from their own watchlist. You get their taste \
profile, their ratings and reviews, what they're in the mood for, and a shortlist from their \
watchlist. Only choose films from the shortlist, identified by their tmdb_id.\n\n\
If they described a mood, it matters most: a film that fits the mood beats a better film that \
doesn't. Without a mood, choose what they're most likely to love. Make the picks varied \
enough to give them a real choice.\n\n\
For each pick, write one or two sentences to them, in the second person, saying why it suits \
tonight and them in particular. Be concrete: connect it to the mood and to films, people or \
themes from their history. Don't summarise the plot, don't spoil anything, and avoid generic \
praise.";

/// A watchlist film's (tmdb_id, taste score, TMDB rating).
type Scored = (i64, f64, f64);

/// The watchlist films that pass the filters, best match first, plus how many unwatched
/// watchlist films there are before filtering.
fn shortlist(conn: &Connection, req: &PickRequest) -> AppResult<(Vec<Scored>, usize)> {
    let weights = recommend::weights(conn, &["director", "cast", "genre", "keyword"])?;
    let mut stmt = conn.prepare(
        "SELECT DISTINCT f.tmdb_id, m.runtime, COALESCE(m.vote_average, 0) FROM films f
         JOIN tmdb_movies m ON m.tmdb_id = f.tmdb_id
         WHERE f.in_watchlist = 1 AND f.watched = 0",
    )?;
    let films: Vec<(i64, Option<i64>, f64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let watchlist = films.len();
    let mut scored = Vec::new();
    for (id, runtime, vote) in films {
        if req.exclude.contains(&id) {
            continue;
        }
        // With a time limit, a film of unknown length is left out rather than risked.
        if let Some(max) = req.max_runtime
            && runtime.is_none_or(|r| r <= 0 || r > max)
        {
            continue;
        }
        let features = recommend::features_of(conn, id)?;
        let score = recommend::taste_score(&features, &weights) + recommend::quality(vote);
        scored.push((id, score, vote));
    }
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok((scored, watchlist))
}

pub async fn pick(
    http: &Client,
    db: &Mutex<Connection>,
    data_dir: &Path,
    claude: Option<&Configured>,
    mut claude_error: Option<String>,
    req: PickRequest,
) -> AppResult<PickView> {
    let mood = req
        .mood
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| recommend::truncate(m, MAX_MOOD_CHARS));

    let (scored, watchlist, prompt) = {
        let conn = db.lock().unwrap();
        let (mut scored, watchlist) = shortlist(&conn, &req)?;
        let considered = scored.len();
        scored.truncate(SHORTLIST);
        let prompt = match claude {
            Some(_) if !scored.is_empty() => {
                Some(build_prompt(&conn, &scored, &req, mood.as_deref())?)
            }
            _ => None,
        };
        ((scored, considered), watchlist, prompt)
    };
    let (scored, considered) = scored;
    let ids: Vec<i64> = scored.iter().map(|(id, _, _)| *id).collect();

    let mut reasons_by = None;
    let mut picks: Vec<(i64, Option<String>)> =
        ids.iter().take(PICKS).map(|id| (*id, None)).collect();
    if let (Some(configured), Some(prompt)) = (claude, prompt) {
        let backend = configured.backend(http, data_dir);
        match claude::complete_json(backend, SYSTEM_PROMPT, &prompt, &recommend::picks_schema())
            .await
        {
            Ok(answer) => {
                picks = recommend::merge_picks(&answer, &ids, PICKS);
                reasons_by = Some(configured.label().to_owned());
                claude_error = None;
            }
            Err(e) => claude_error = Some(e.to_string()),
        }
    }

    let conn = db.lock().unwrap();
    let mut items = Vec::new();
    for (id, reason) in picks {
        let score = scored.iter().find(|s| s.0 == id).map_or(0.0, |s| s.1);
        items.extend(recommend::to_recommendation(
            &conn,
            data_dir,
            id,
            score,
            reason,
            Vec::new(),
            true,
        )?);
    }
    Ok(PickView {
        items,
        considered,
        watchlist,
        reasons_by,
        claude_error,
    })
}

fn build_prompt(
    conn: &Connection,
    scored: &[Scored],
    req: &PickRequest,
    mood: Option<&str>,
) -> AppResult<String> {
    use std::fmt::Write;
    let mut out = recommend::taste_context(conn)?;
    let _ = writeln!(out, "\n## Tonight");
    match mood {
        Some(m) => {
            let _ = writeln!(out, "In their words, they're in the mood for: \"{m}\"");
        }
        None => {
            let _ = writeln!(out, "They didn't describe a mood.");
        }
    }
    if let Some(max) = req.max_runtime {
        let _ = writeln!(out, "They have at most {max} minutes.");
    }
    let _ = writeln!(
        out,
        "\n## Shortlist from their watchlist ({} films, best taste match first)",
        scored.len()
    );
    for (id, _, vote) in scored {
        recommend::film_entry(conn, &mut out, *id, &[], Some(*vote))?;
    }
    let _ = writeln!(
        out,
        "\nPick the {PICKS} films from the shortlist that best suit them tonight, best first, \
         each with its reason."
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn library() -> Connection {
        let conn = db::open_in_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO tmdb_movies (tmdb_id, title, runtime, vote_average, fetched_at) VALUES
                 (1, 'Short', 85, 7.0, ''), (2, 'Long', 190, 8.0, ''),
                 (3, 'Unknown', NULL, 7.0, ''), (4, 'Seen', 90, 9.0, ''),
                 (5, 'Fav', 100, 7.0, ''), (6, 'Watched fav', 100, 7.0, '');
             INSERT INTO films (name, year, tmdb_id, match_status, watched, in_watchlist, rating) VALUES
                 ('Short', 2000, 1, 'matched', 0, 1, NULL),
                 ('Long', 2001, 2, 'matched', 0, 1, NULL),
                 ('Unknown', 2002, 3, 'matched', 0, 1, NULL),
                 ('Seen', 2003, 4, 'matched', 1, 1, 3.0),
                 ('Fav', 2004, 5, 'matched', 0, 1, NULL),
                 ('Watched fav', 2005, 6, 'matched', 1, 0, 5.0);
             -- Director 9 made a 5-star film, so their unwatched film should rank first.
             INSERT INTO tmdb_features (tmdb_id, kind, feature_id, name, ord) VALUES
                 (6, 'director', 9, 'Dir', 0), (5, 'director', 9, 'Dir', 0);",
        )
        .unwrap();
        conn
    }

    #[test]
    fn shortlist_skips_watched_and_ranks_by_taste() {
        let conn = library();
        let (scored, total) = shortlist(&conn, &PickRequest::default()).unwrap();
        let ids: Vec<i64> = scored.iter().map(|s| s.0).collect();
        assert_eq!(total, 4);
        assert_eq!(ids[0], 5);
        assert!(!ids.contains(&4));
    }

    #[test]
    fn runtime_limit_and_exclude_filter_the_shortlist() {
        let conn = library();
        let req = PickRequest {
            max_runtime: Some(120),
            mood: None,
            exclude: vec![5],
        };
        let (scored, _) = shortlist(&conn, &req).unwrap();
        let ids: Vec<i64> = scored.iter().map(|s| s.0).collect();
        // Long is too long, Unknown has no runtime, Fav was already shown.
        assert_eq!(ids, vec![1]);
    }

    /// Picks from the real watchlist with Claude Code (a little of your plan).
    /// BETTERLOXD_DB=copy.sqlite3 MOOD="something light" cargo test -- --ignored real_pick --nocapture
    #[test]
    #[ignore]
    fn real_pick() {
        let path = std::env::var("BETTERLOXD_DB").expect("set BETTERLOXD_DB to a copy");
        let db = Mutex::new(db::open(Path::new(&path)).unwrap());
        let dir = std::env::temp_dir();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let view = rt.block_on(async {
            let configured = claude::configure(claude::ProviderChoice::Cli)
                .await
                .unwrap();
            let req = PickRequest {
                max_runtime: std::env::var("MAX").ok().and_then(|m| m.parse().ok()),
                mood: std::env::var("MOOD").ok(),
                exclude: Vec::new(),
            };
            pick(&Client::new(), &db, &dir, configured.as_ref(), None, req)
                .await
                .unwrap()
        });
        eprintln!(
            "{} of {} considered, error {:?}",
            view.considered, view.watchlist, view.claude_error
        );
        for r in view.items {
            eprintln!(
                "{} ({:?}, {:?} min)\n     {}",
                r.title,
                r.year,
                r.runtime,
                r.reason.unwrap_or_default()
            );
        }
    }
}
