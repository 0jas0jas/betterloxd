//! The For You feed.
//!
//! 1. **Candidates:** TMDB's "recommendations" for the user's best-rated and recent
//!    favourite films, plus the best-known films of their favourite directors.
//! 2. **Local scoring:** every candidate is scored against the taste profile (directors,
//!    cast, genres, keywords), with a little credit for being suggested by several of the
//!    user's films and for being well rated on TMDB.
//! 3. **Claude:** the top 40 go to Claude with a taste summary and the user's own reviews.
//!    Claude picks the 20 they're most likely to love and says why. Without Claude, the
//!    feed is the top 20 by local score.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use reqwest::Client;
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager};
use tokio::task::JoinSet;

use crate::claude::{self, Configured, ProviderChoice};
use crate::error::{AppError, AppResult};
use crate::matcher::{self, RunningGuard, posters_dir};
use crate::secrets::{self, Provider};
use crate::tmdb::{self, ListMovie};
use crate::{AppState, db, taste};

/// Seeds: the user's highest-rated films…
const SEEDS_TOP: usize = 20;
/// …and their recent favourites, so the feed follows where their taste is going.
const SEEDS_RECENT: usize = 10;
const SEED_DIRECTORS: usize = 5;
/// Candidates whose full details are fetched for proper scoring.
const DETAIL_POOL: usize = 90;
/// Candidates Claude chooses from.
const SHORTLIST: usize = 40;
const FEED_SIZE: usize = 20;
/// Skip films too obscure for TMDB's ratings to mean anything.
const MIN_VOTES: i64 = 150;
const IN_FLIGHT: usize = 6;
/// Shorter than this is a short film; those rarely make sense in a "what to watch" feed.
const MIN_RUNTIME: i64 = 40;
/// Keep the feed varied even when one director dominates the taste profile.
const MAX_PER_DIRECTOR: usize = 2;
const MAX_REVIEWS: usize = 12;
const REVIEW_CHARS: usize = 600;

const GENERATED_AT_KEY: &str = "recs_generated_at";
const REASONS_BY_KEY: &str = "recs_reasons_by";
const CLAUDE_ERROR_KEY: &str = "recs_claude_error";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recommendation {
    pub tmdb_id: i64,
    pub title: String,
    pub year: Option<i64>,
    pub runtime: Option<i64>,
    pub overview: Option<String>,
    /// Absolute path of the cached poster, if there is one.
    pub poster: Option<String>,
    pub directors: Vec<String>,
    pub genres: Vec<String>,
    pub cast: Vec<String>,
    pub score: f64,
    /// Claude's explanation, if Claude was used.
    pub reason: Option<String>,
    /// The user's films that led TMDB to suggest this one.
    pub because: Vec<String>,
    pub in_watchlist: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecsView {
    pub items: Vec<Recommendation>,
    /// When the feed was built (UTC, "YYYY-MM-DD HH:MM:SS"); None if never.
    pub generated_at: Option<String>,
    /// "Claude Code" or "the Claude API" when Claude wrote the reasons.
    pub reasons_by: Option<String>,
    /// Why Claude couldn't be used last time, if it was meant to be.
    pub claude_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecsProgress {
    pub stage: &'static str,
    pub done: usize,
    pub total: usize,
}

/// What `generate` needs, borrowed from the app state (or from a test).
pub struct Ctx<'a> {
    pub http: &'a Client,
    pub tmdb_key: &'a str,
    pub db: &'a Mutex<Connection>,
    pub data_dir: &'a Path,
}

pub async fn refresh(app: &AppHandle, provider: ProviderChoice) -> AppResult<RecsView> {
    let state = app.state::<AppState>();
    if state.recommending.swap(true, Ordering::SeqCst) {
        return Err(AppError::Invalid(
            "The feed is already being refreshed.".into(),
        ));
    }
    let _guard = RunningGuard(&state.recommending);

    let tmdb_key = tokio::task::spawn_blocking(|| secrets::require(Provider::Tmdb))
        .await
        .map_err(|e| AppError::Other(e.to_string()))??;
    // A Claude problem shouldn't stop the feed: fall back to local scores and say why.
    let (configured, setup_error) = match claude::configure(provider).await {
        Ok(c) => (c, None),
        Err(e) => (None, Some(e.to_string())),
    };
    let ctx = Ctx {
        http: &state.http,
        tmdb_key: &tmdb_key,
        db: &state.db,
        data_dir: &state.data_dir,
    };
    let emit = |p: RecsProgress| {
        let _ = app.emit("recs-progress", p);
    };
    generate(&ctx, configured.as_ref(), setup_error, &emit).await?;
    load(&state.db.lock().unwrap(), &state.data_dir)
}

/// Builds and stores a new feed.
pub async fn generate(
    ctx: &Ctx<'_>,
    claude: Option<&Configured>,
    mut claude_error: Option<String>,
    progress: &(dyn Fn(RecsProgress) + Sync),
) -> AppResult<()> {
    let (seeds, directors, exclude, genre_w, today) = {
        let conn = ctx.db.lock().unwrap();
        let mean = taste::mean_rating(&conn)?.ok_or_else(|| {
            AppError::Invalid("Import some rated films before asking for recommendations.".into())
        })?;
        let today: String = conn.query_row("SELECT date('now')", [], |r| r.get(0))?;
        (
            seed_films(&conn, mean)?,
            top_directors(&conn)?,
            excluded(&conn)?,
            weights(&conn, &["genre"])?,
            today,
        )
    };

    // ---- 1. Candidates ----
    enum Source {
        Seed(String),
        Director,
    }
    let jobs: Vec<(Source, i64)> = seeds
        .into_iter()
        .map(|(id, name)| (Source::Seed(name), id))
        .chain(directors.into_iter().map(|id| (Source::Director, id)))
        .collect();
    let total = jobs.len();
    let stage = "Finding films like your favourites";
    progress(RecsProgress {
        stage,
        done: 0,
        total,
    });

    let mut cands: HashMap<i64, Candidate> = HashMap::new();
    let mut done = 0;
    let (http, key) = (ctx.http.clone(), ctx.tmdb_key.to_owned());
    in_parallel(
        jobs,
        move |(source, id)| {
            let (http, key) = (http.clone(), key.clone());
            async move {
                let films = match source {
                    Source::Seed(_) => tmdb::recommendations(&http, &key, id).await,
                    Source::Director => tmdb::discover_by_crew(&http, &key, id).await,
                };
                (source, films)
            }
        },
        |(source, films)| {
            done += 1;
            progress(RecsProgress { stage, done, total });
            let films = match films {
                Ok(f) => f,
                Err(e @ AppError::Invalid(_)) => return Err(e),
                Err(_) => return Ok(()), // One failed list isn't worth stopping for.
            };
            for m in films {
                let released = m
                    .release_date
                    .as_deref()
                    .is_some_and(|d| !d.is_empty() && *d <= *today);
                if m.adult || !released || m.vote_count < MIN_VOTES || exclude.contains(&m.id) {
                    continue;
                }
                let c = cands.entry(m.id).or_insert_with(|| Candidate {
                    movie: m,
                    because: Vec::new(),
                    by_director: false,
                    score: 0.0,
                    directors: Vec::new(),
                    runtime: None,
                });
                match &source {
                    Source::Seed(name) if !c.because.contains(name) => c.because.push(name.clone()),
                    Source::Seed(_) => {}
                    Source::Director => c.by_director = true,
                }
            }
            Ok(())
        },
    )
    .await?;

    // Quick pre-score from the list data, to choose which films get full details.
    let mut pool: Vec<Candidate> = cands.into_values().collect();
    for c in &mut pool {
        let genre = mean(c.movie.genre_ids.iter().map(|g| w(&genre_w, "genre", *g)));
        c.score = genre
            + support(c)
            + quality(c.movie.vote_average)
            + if c.by_director { 0.3 } else { 0.0 };
    }
    sort_by_score(&mut pool);
    pool.truncate(DETAIL_POOL);

    // ---- 2. Details for the pool ----
    let cached: HashSet<i64> = {
        let conn = ctx.db.lock().unwrap();
        let mut stmt = conn.prepare("SELECT tmdb_id FROM tmdb_movies")?;
        stmt.query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?
    };
    let missing: Vec<i64> = pool
        .iter()
        .map(|c| c.movie.id)
        .filter(|id| !cached.contains(id))
        .collect();
    let posters = posters_dir(ctx.data_dir);
    std::fs::create_dir_all(&posters).map_err(|e| AppError::Other(e.to_string()))?;
    let (stage, total) = ("Reading up on the best matches", missing.len());
    progress(RecsProgress {
        stage,
        done: 0,
        total,
    });
    let mut failed: HashSet<i64> = HashSet::new();
    let mut done = 0;
    let (http, key) = (ctx.http.clone(), ctx.tmdb_key.to_owned());
    in_parallel(
        missing,
        move |id| {
            let (http, key, posters) = (http.clone(), key.clone(), posters.clone());
            async move {
                (
                    id,
                    matcher::fetch_and_cache(&http, &key, id, &posters).await,
                )
            }
        },
        |(id, details)| {
            done += 1;
            progress(RecsProgress { stage, done, total });
            match details {
                Ok(d) => matcher::store_details(&ctx.db.lock().unwrap(), &d)?,
                Err(e @ AppError::Invalid(_)) => return Err(e),
                Err(_) => {
                    failed.insert(id);
                }
            }
            Ok(())
        },
    )
    .await?;
    pool.retain(|c| !failed.contains(&c.movie.id));

    // ---- 3. Full local score ----
    {
        let conn = ctx.db.lock().unwrap();
        let all_w = weights(&conn, &["director", "cast", "genre", "keyword"])?;
        for c in &mut pool {
            let features = features_of(&conn, c.movie.id)?;
            c.score = taste_score(&features, &all_w) + support(c) + quality(c.movie.vote_average);
            c.directors = features
                .iter()
                .filter(|(k, _, _)| k == "director")
                .map(|(_, id, _)| *id)
                .collect();
            c.runtime = conn.query_row(
                "SELECT runtime FROM tmdb_movies WHERE tmdb_id = ?1",
                [c.movie.id],
                |r| r.get(0),
            )?;
        }
    }
    sort_by_score(&mut pool);
    let pool = diversify(pool, SHORTLIST);
    let shortlist: Vec<i64> = pool.iter().map(|c| c.movie.id).collect();

    // ---- 4. Claude picks and explains ----
    let mut reasons_by = None;
    let mut picks: Vec<(i64, Option<String>)> = shortlist
        .iter()
        .take(FEED_SIZE)
        .map(|id| (*id, None))
        .collect();
    if let Some(configured) = claude {
        progress(RecsProgress {
            stage: "Asking Claude to pick and explain",
            done: 0,
            total: 0,
        });
        let prompt = build_prompt(&ctx.db.lock().unwrap(), &pool)?;
        let backend = configured.backend(ctx.http, ctx.data_dir);
        match claude::complete_json(backend, SYSTEM_PROMPT, &prompt, &picks_schema()).await {
            Ok(answer) => {
                picks = merge_picks(&answer, &shortlist, FEED_SIZE);
                reasons_by = Some(configured.label());
                claude_error = None;
            }
            Err(e) => claude_error = Some(e.to_string()),
        }
    }

    // ---- 5. Store ----
    let by_id: HashMap<i64, &Candidate> = pool.iter().map(|c| (c.movie.id, c)).collect();
    let mut conn = ctx.db.lock().unwrap();
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM recommendations", [])?;
    for (rank, (id, reason)) in picks.iter().enumerate() {
        let c = by_id[id];
        tx.execute(
            "INSERT INTO recommendations (tmdb_id, rank, score, reason, because)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                id,
                rank as i64,
                c.score,
                reason,
                serde_json::to_string(&c.because).unwrap()
            ],
        )?;
    }
    let now: String = tx.query_row("SELECT datetime('now')", [], |r| r.get(0))?;
    db::set_setting(&tx, GENERATED_AT_KEY, Some(&now))?;
    db::set_setting(&tx, REASONS_BY_KEY, reasons_by)?;
    db::set_setting(&tx, CLAUDE_ERROR_KEY, claude_error.as_deref())?;
    tx.commit()?;
    Ok(())
}

struct Candidate {
    movie: ListMovie,
    because: Vec<String>,
    by_director: bool,
    score: f64,
    /// Filled in once details are fetched.
    directors: Vec<i64>,
    runtime: Option<i64>,
}

/// The best `n` candidates (already sorted), skipping short films and any film whose
/// director already has MAX_PER_DIRECTOR picks.
fn diversify(pool: Vec<Candidate>, n: usize) -> Vec<Candidate> {
    let mut per_director: HashMap<i64, usize> = HashMap::new();
    let mut out = Vec::new();
    for c in pool {
        if out.len() == n {
            break;
        }
        if c.runtime.is_some_and(|r| r > 0 && r < MIN_RUNTIME)
            || c.directors
                .iter()
                .any(|d| per_director.get(d).copied().unwrap_or(0) >= MAX_PER_DIRECTOR)
        {
            continue;
        }
        for d in &c.directors {
            *per_director.entry(*d).or_default() += 1;
        }
        out.push(c);
    }
    out
}

/// Runs `make(item)` for every item, a few at a time, handing each result to `on_done`
/// as it finishes. Stops early if `on_done` returns an error.
async fn in_parallel<I, T, Fut>(
    items: impl IntoIterator<Item = I>,
    make: impl Fn(I) -> Fut,
    mut on_done: impl FnMut(T) -> AppResult<()>,
) -> AppResult<()>
where
    Fut: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let mut queue = items.into_iter();
    let mut tasks = JoinSet::new();
    loop {
        while tasks.len() < IN_FLIGHT {
            let Some(item) = queue.next() else { break };
            tasks.spawn(make(item));
        }
        let Some(joined) = tasks.join_next().await else {
            return Ok(());
        };
        let result = joined.map_err(|e| AppError::Other(e.to_string()))?;
        if let Err(e) = on_done(result) {
            tasks.abort_all();
            return Err(e);
        }
    }
}

// ---------- Inputs from the library ----------

/// The user's best-rated films plus recent favourites, as (tmdb_id, title).
fn seed_films(conn: &Connection, mean: f64) -> AppResult<Vec<(i64, String)>> {
    let mut seeds: Vec<(i64, String)> = Vec::new();
    let latest = "(SELECT MAX(d.watched_date) FROM diary_entries d WHERE d.film_id = f.id)";
    let queries = [
        (
            format!(
                "SELECT f.tmdb_id, f.name FROM films f
                 WHERE f.watched = 1 AND f.tmdb_id IS NOT NULL AND f.rating IS NOT NULL
                 ORDER BY f.rating DESC, f.liked DESC, {latest} DESC LIMIT ?1"
            ),
            SEEDS_TOP,
        ),
        (
            format!(
                "SELECT f.tmdb_id, f.name FROM films f
                 WHERE f.watched = 1 AND f.tmdb_id IS NOT NULL AND f.rating >= ?2
                 ORDER BY {latest} DESC LIMIT ?1"
            ),
            SEEDS_RECENT,
        ),
    ];
    for (sql, limit) in queries {
        let mut stmt = conn.prepare(&sql)?;
        // The first query has no ?2; rusqlite needs the parameter count to match.
        let rows: Vec<(i64, String)> = if sql.contains("?2") {
            stmt.query_map(params![limit as i64, mean + 0.5], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<Result<_, _>>()?
        } else {
            stmt.query_map(params![limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        for row in rows {
            if !seeds.iter().any(|(id, _)| *id == row.0) {
                seeds.push(row);
            }
        }
    }
    Ok(seeds)
}

fn top_directors(conn: &Connection) -> AppResult<Vec<i64>> {
    let mut stats = taste::feature_scores(conn, "director")?;
    stats.retain(|s| s.films >= 2 && s.score > 0.0);
    stats.sort_by(|a, b| b.score.total_cmp(&a.score));
    Ok(stats
        .into_iter()
        .take(SEED_DIRECTORS)
        .map(|s| s.id)
        .collect())
}

/// Films never to recommend: already watched, or dismissed.
fn excluded(conn: &Connection) -> AppResult<HashSet<i64>> {
    let mut stmt = conn.prepare(
        "SELECT tmdb_id FROM films WHERE watched = 1 AND tmdb_id IS NOT NULL
         UNION SELECT tmdb_id FROM dismissed",
    )?;
    Ok(stmt
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?)
}

// ---------- Scoring ----------

pub(crate) type Weights = HashMap<(&'static str, i64), f64>;

pub(crate) fn weights(conn: &Connection, kinds: &[&'static str]) -> AppResult<Weights> {
    let mut out = Weights::new();
    for kind in kinds {
        for s in taste::feature_scores(conn, kind)? {
            out.insert((kind, s.id), s.score);
        }
    }
    Ok(out)
}

fn w(weights: &Weights, kind: &'static str, id: i64) -> f64 {
    weights.get(&(kind, id)).copied().unwrap_or(0.0)
}

fn mean(xs: impl Iterator<Item = f64>) -> f64 {
    let (sum, n) = xs.fold((0.0, 0), |(s, n), x| (s + x, n + 1));
    if n == 0 { 0.0 } else { sum / n as f64 }
}

/// A film's features as (kind, feature_id, billing order).
pub(crate) fn features_of(conn: &Connection, tmdb_id: i64) -> AppResult<Vec<(String, i64, i64)>> {
    let mut stmt =
        conn.prepare("SELECT kind, feature_id, ord FROM tmdb_features WHERE tmdb_id = ?1")?;
    Ok(stmt
        .query_map([tmdb_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?)
}

/// How well a film's people, genres and themes fit the user's taste, roughly in
/// "stars above your average".
pub(crate) fn taste_score(features: &[(String, i64, i64)], weights: &Weights) -> f64 {
    let of = |kind: &'static str| {
        features
            .iter()
            .filter(move |(k, _, _)| k == kind)
            .map(move |(_, id, ord)| (w(weights, kind, *id), *ord))
    };
    // A favourite director counts in full; disliked ones count against.
    let director = of("director")
        .map(|(x, _)| x)
        .max_by(f64::total_cmp)
        .unwrap_or(0.0);
    // Leads matter more than the rest of the cast. Capped, so a sequel sharing a whole
    // cast with a favourite doesn't win on that alone.
    let cast: f64 = (of("cast")
        .filter(|(_, ord)| *ord < 6)
        .map(|(x, _)| x)
        .sum::<f64>()
        * 0.5)
        .clamp(-1.0, 1.0);
    let genre = mean(of("genre").map(|(x, _)| x));
    // Many keywords per film, most unseen: average over sqrt(n) so a long list isn't a bonus.
    let kw: Vec<f64> = of("keyword").map(|(x, _)| x).collect();
    let keyword = if kw.is_empty() {
        0.0
    } else {
        kw.iter().sum::<f64>() / (kw.len() as f64).sqrt()
    };
    director + cast + genre + keyword
}

/// Credit for being suggested by several of the user's films.
fn support(c: &Candidate) -> f64 {
    0.15 * (1.0 + c.because.len() as f64).ln()
}

/// A small nudge toward films TMDB users rate well.
pub(crate) fn quality(vote_average: f64) -> f64 {
    0.2 * (vote_average - 6.5)
}

fn sort_by_score(pool: &mut [Candidate]) {
    pool.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.movie.id.cmp(&b.movie.id))
    });
}

// ---------- Claude ----------

const SYSTEM_PROMPT: &str = "You are the recommender in Betterloxd, a film diary app. \
You choose films for one person from a shortlist, using their taste profile, their ratings \
and their own reviews. Only choose films from the shortlist, identified by their tmdb_id.\n\n\
For each pick, write one or two sentences to them, in the second person, saying why they in \
particular would like it. Be concrete: connect it to films, directors, actors or themes from \
their history and to what they say in their reviews. Don't summarise the plot, don't spoil \
anything, and avoid generic praise such as \"masterpiece\" or \"must-see\". If a film is a \
stretch, say what makes it worth the risk.";

pub(crate) fn picks_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "picks": {
                "type": "array",
                "description": "Best first.",
                "items": {
                    "type": "object",
                    "properties": {
                        "tmdb_id": { "type": "integer" },
                        "reason": { "type": "string" }
                    },
                    "required": ["tmdb_id", "reason"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["picks"],
        "additionalProperties": false
    })
}

/// Claude's picks in order (unknown or repeated ids dropped), topped up from the local
/// ranking if it returned fewer than `size`.
pub(crate) fn merge_picks(
    answer: &Value,
    shortlist: &[i64],
    size: usize,
) -> Vec<(i64, Option<String>)> {
    let mut out: Vec<(i64, Option<String>)> = Vec::new();
    for p in answer["picks"].as_array().into_iter().flatten() {
        let Some(id) = p["tmdb_id"].as_i64() else {
            continue;
        };
        if !shortlist.contains(&id) || out.iter().any(|(x, _)| *x == id) {
            continue;
        }
        let reason = p["reason"]
            .as_str()
            .map(str::trim)
            .filter(|r| !r.is_empty());
        out.push((id, reason.map(|r| truncate(r, 500))));
        if out.len() == size {
            return out;
        }
    }
    for id in shortlist {
        if out.len() == size {
            break;
        }
        if !out.iter().any(|(x, _)| x == id) {
            out.push((*id, None));
        }
    }
    out
}

pub(crate) fn truncate(s: &str, max_chars: usize) -> String {
    match s.char_indices().nth(max_chars) {
        Some((i, _)) => format!("{}…", s[..i].trim_end()),
        None => s.to_owned(),
    }
}

fn stars(r: f64) -> String {
    format!("{r}★")
}

fn build_prompt(conn: &Connection, shortlist: &[Candidate]) -> AppResult<String> {
    use std::fmt::Write;
    let mut out = taste_context(conn)?;
    let _ = writeln!(
        out,
        "\n## Shortlist ({} films they haven't seen, best local match first)",
        shortlist.len()
    );
    for c in shortlist {
        film_entry(
            conn,
            &mut out,
            c.movie.id,
            &c.because,
            Some(c.movie.vote_average),
        )?;
    }
    let _ = writeln!(
        out,
        "\nPick the {FEED_SIZE} films from the shortlist this person is most likely to love, \
         best first, each with its reason."
    );
    Ok(out)
}

/// Who the user is as a viewer: taste profile, best and worst films, recent reviews.
pub(crate) fn taste_context(conn: &Connection) -> AppResult<String> {
    use std::fmt::Write;
    let p = taste::profile(conn)?;
    let mut out = String::new();
    let list = |stats: &[taste::FeatureStat]| {
        stats
            .iter()
            .map(|s| format!("{} ({} films, {:+.2})", s.name, s.films, s.score))
            .collect::<Vec<_>>()
            .join("; ")
    };
    let _ = writeln!(out, "## Their taste");
    let _ = writeln!(
        out,
        "{} films watched, {} rated, average rating {:.2}★. Scores below are how much higher \
         or lower than that average they rate films with each thing.",
        p.watched,
        p.rated,
        p.mean_rating.unwrap_or(0.0)
    );
    let _ = writeln!(out, "- Directors they rate highest: {}", list(&p.directors));
    let _ = writeln!(out, "- Actors they rate highest: {}", list(&p.cast));
    let _ = writeln!(out, "- Genres above average: {}", list(&p.genres_loved));
    let _ = writeln!(out, "- Genres below average: {}", list(&p.genres_cooler));
    let _ = writeln!(out, "- Recurring themes: {}", list(&p.keywords));

    let film_list = |sql: &str| -> AppResult<String> {
        let mut stmt = conn.prepare(sql)?;
        let rows: Vec<String> = stmt
            .query_map([], |r| {
                let (name, year, rating): (String, Option<i64>, f64) =
                    (r.get(0)?, r.get(1)?, r.get(2)?);
                Ok(match year {
                    Some(y) => format!("{name} ({y}) {}", stars(rating)),
                    None => format!("{name} {}", stars(rating)),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows.join("; "))
    };
    let _ = writeln!(
        out,
        "\n## Films they rated highest\n{}",
        film_list(
            "SELECT name, year, rating FROM films WHERE watched = 1 AND rating IS NOT NULL
             ORDER BY rating DESC, liked DESC LIMIT 20"
        )?
    );
    let _ = writeln!(
        out,
        "\n## Films they rated lowest\n{}",
        film_list(
            "SELECT name, year, rating FROM films WHERE watched = 1 AND rating IS NOT NULL
             ORDER BY rating ASC LIMIT 10"
        )?
    );

    let mut stmt = conn.prepare(
        "SELECT f.name, f.year, d.rating, d.review FROM diary_entries d
         JOIN films f ON f.id = d.film_id
         WHERE d.review IS NOT NULL AND TRIM(d.review) != ''
         ORDER BY d.watched_date DESC LIMIT ?1",
    )?;
    let reviews: Vec<(String, Option<i64>, Option<f64>, String)> = stmt
        .query_map([MAX_REVIEWS as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<Result<_, _>>()?;
    if !reviews.is_empty() {
        let _ = writeln!(out, "\n## Their recent reviews, in their own words");
        for (name, year, rating, text) in reviews {
            let year = year.map(|y| format!(" ({y})")).unwrap_or_default();
            let rating = rating
                .map(|r| format!(", {}", stars(r)))
                .unwrap_or_default();
            let text = truncate(
                &text.split_whitespace().collect::<Vec<_>>().join(" "),
                REVIEW_CHARS,
            );
            let _ = writeln!(out, "- {name}{year}{rating}: \"{text}\"");
        }
    }
    Ok(out)
}

/// One film in a shortlist sent to Claude.
pub(crate) fn film_entry(
    conn: &Connection,
    out: &mut String,
    tmdb_id: i64,
    because: &[String],
    vote_average: Option<f64>,
) -> AppResult<()> {
    use std::fmt::Write;
    {
        let Some(card) = card(conn, tmdb_id)? else {
            return Ok(());
        };
        let keywords = names(conn, tmdb_id, "keyword", 8)?;
        let _ = write!(out, "\n[tmdb_id {}] {}", card.tmdb_id, card.title);
        if let Some(y) = card.year {
            let _ = write!(out, " ({y})");
        }
        let _ = writeln!(out);
        let field = |label: &str, v: &[String]| {
            (!v.is_empty()).then(|| format!("{label}: {}\n", v.join(", ")))
        };
        out.push_str(&field("Directed by", &card.directors).unwrap_or_default());
        out.push_str(&field("Genres", &card.genres).unwrap_or_default());
        out.push_str(&field("Starring", &card.cast).unwrap_or_default());
        out.push_str(&field("Keywords", &keywords).unwrap_or_default());
        out.push_str(&field("Suggested by their", because).unwrap_or_default());
        if let Some(r) = card.runtime.filter(|r| *r > 0) {
            let _ = writeln!(out, "Runtime: {r} min");
        }
        if let Some(v) = vote_average {
            let _ = writeln!(out, "TMDB rating: {v:.1}");
        }
        if let Some(o) = card.overview.as_deref().filter(|o| !o.is_empty()) {
            let _ = writeln!(out, "Overview: {}", truncate(o, 350));
        }
    }
    Ok(())
}

// ---------- Reading the feed ----------

struct Card {
    tmdb_id: i64,
    title: String,
    year: Option<i64>,
    runtime: Option<i64>,
    overview: Option<String>,
    directors: Vec<String>,
    genres: Vec<String>,
    cast: Vec<String>,
}

fn names(conn: &Connection, tmdb_id: i64, kind: &str, limit: usize) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT name FROM tmdb_features WHERE tmdb_id = ?1 AND kind = ?2 ORDER BY ord LIMIT ?3",
    )?;
    Ok(stmt
        .query_map(params![tmdb_id, kind, limit as i64], |r| r.get(0))?
        .collect::<Result<_, _>>()?)
}

fn card(conn: &Connection, tmdb_id: i64) -> AppResult<Option<Card>> {
    let row = conn.query_row(
        "SELECT title, release_date, runtime, overview FROM tmdb_movies WHERE tmdb_id = ?1",
        [tmdb_id],
        |r| {
            let date: Option<String> = r.get(1)?;
            Ok((
                r.get::<_, String>(0)?,
                date.and_then(|d| d.get(..4)?.parse().ok()),
                r.get(2)?,
                r.get(3)?,
            ))
        },
    );
    let (title, year, runtime, overview) = match row {
        Ok(row) => row,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    Ok(Some(Card {
        tmdb_id,
        title,
        year,
        runtime,
        overview,
        directors: names(conn, tmdb_id, "director", 3)?,
        genres: names(conn, tmdb_id, "genre", 4)?,
        cast: names(conn, tmdb_id, "cast", 4)?,
    }))
}

/// The stored feed, minus anything watched or dismissed since it was built.
pub fn load(conn: &Connection, data_dir: &Path) -> AppResult<RecsView> {
    let mut stmt = conn.prepare(
        "SELECT r.tmdb_id, r.score, r.reason, r.because,
                EXISTS (SELECT 1 FROM films f WHERE f.tmdb_id = r.tmdb_id AND f.in_watchlist = 1)
         FROM recommendations r
         WHERE r.tmdb_id NOT IN (SELECT tmdb_id FROM films WHERE watched = 1 AND tmdb_id IS NOT NULL)
           AND r.tmdb_id NOT IN (SELECT tmdb_id FROM dismissed)
         ORDER BY r.rank",
    )?;
    let rows: Vec<(i64, f64, Option<String>, String, bool)> = stmt
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<Result<_, _>>()?;
    let mut items = Vec::new();
    for (tmdb_id, score, reason, because, in_watchlist) in rows {
        let because = serde_json::from_str(&because).unwrap_or_default();
        items.extend(to_recommendation(
            conn,
            data_dir,
            tmdb_id,
            score,
            reason,
            because,
            in_watchlist,
        )?);
    }
    Ok(RecsView {
        items,
        generated_at: db::get_setting(conn, GENERATED_AT_KEY)?,
        reasons_by: db::get_setting(conn, REASONS_BY_KEY)?,
        claude_error: db::get_setting(conn, CLAUDE_ERROR_KEY)?,
    })
}

/// A film ready for the UI, or None if its TMDB details aren't stored.
pub(crate) fn to_recommendation(
    conn: &Connection,
    data_dir: &Path,
    tmdb_id: i64,
    score: f64,
    reason: Option<String>,
    because: Vec<String>,
    in_watchlist: bool,
) -> AppResult<Option<Recommendation>> {
    let Some(c) = card(conn, tmdb_id)? else {
        return Ok(None);
    };
    let poster = posters_dir(data_dir).join(format!("{tmdb_id}.jpg"));
    Ok(Some(Recommendation {
        tmdb_id,
        title: c.title,
        year: c.year,
        runtime: c.runtime,
        overview: c.overview,
        poster: poster.exists().then(|| poster.display().to_string()),
        directors: c.directors,
        genres: c.genres,
        cast: c.cast,
        score,
        reason,
        because,
        in_watchlist,
    }))
}

pub fn dismiss(conn: &Connection, tmdb_id: i64) -> AppResult<()> {
    conn.execute(
        "INSERT OR IGNORE INTO dismissed (tmdb_id) VALUES (?1)",
        [tmdb_id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taste_score_rewards_liked_people_and_themes() {
        let mut wts = Weights::new();
        wts.insert(("director", 1), 0.8);
        wts.insert(("cast", 10), 0.4);
        wts.insert(("genre", 20), 0.2);
        wts.insert(("genre", 21), -0.4);
        wts.insert(("keyword", 30), 0.3);
        let f = |kind: &str, id, ord| (kind.to_owned(), id, ord);

        let liked = vec![
            f("director", 1, 0),
            f("cast", 10, 0),
            f("genre", 20, 0),
            f("keyword", 30, 0),
        ];
        let unknown = vec![f("director", 2, 0), f("genre", 20, 0)];
        let disliked_genre = vec![f("director", 2, 0), f("genre", 21, 0)];
        assert!(taste_score(&liked, &wts) > taste_score(&unknown, &wts));
        assert!(taste_score(&unknown, &wts) > taste_score(&disliked_genre, &wts));

        // A liked actor far down the billing doesn't count.
        let minor_role = vec![f("cast", 10, 9)];
        assert_eq!(taste_score(&minor_role, &wts), 0.0);
    }

    #[test]
    fn merge_picks_keeps_valid_order_and_tops_up() {
        let shortlist = [1, 2, 3, 4];
        let answer = json!({ "picks": [
            { "tmdb_id": 3, "reason": " Because. " },
            { "tmdb_id": 99, "reason": "Not on the list" },
            { "tmdb_id": 3, "reason": "Repeat" },
            { "tmdb_id": 1, "reason": "" },
        ]});
        assert_eq!(
            merge_picks(&answer, &shortlist, 3),
            vec![(3, Some("Because.".into())), (1, None), (2, None)]
        );
        assert_eq!(
            merge_picks(&json!({}), &shortlist, 2),
            vec![(1, None), (2, None)]
        );
    }

    #[test]
    fn diversify_caps_directors_and_skips_shorts() {
        let c = |id, director, runtime| Candidate {
            movie: serde_json::from_value(json!({ "id": id })).unwrap(),
            because: Vec::new(),
            by_director: false,
            score: 0.0,
            directors: vec![director],
            runtime: Some(runtime),
        };
        let pool = vec![
            c(1, 7, 100),
            c(2, 7, 12),
            c(3, 7, 90),
            c(4, 7, 95),
            c(5, 8, 120),
        ];
        let ids: Vec<i64> = diversify(pool, 10).iter().map(|c| c.movie.id).collect();
        assert_eq!(ids, vec![1, 3, 5]);
    }

    #[test]
    fn truncate_respects_characters() {
        assert_eq!(truncate("héllo wörld", 5), "héllo…");
        assert_eq!(truncate("short", 10), "short");
    }

    #[test]
    fn load_hides_watched_and_dismissed() {
        let conn = db::open_in_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO tmdb_movies (tmdb_id, title, release_date, fetched_at) VALUES
                 (1, 'Keep', '2001-01-01', ''), (2, 'Seen', '2002-01-01', ''),
                 (3, 'Nope', '2003-01-01', '');
             INSERT INTO recommendations (tmdb_id, rank, score, because) VALUES
                 (1, 0, 1.0, '[\"Heat\"]'), (2, 1, 0.9, '[]'), (3, 2, 0.8, '[]');
             INSERT INTO films (name, year, tmdb_id, match_status, watched)
                 VALUES ('Seen', 2002, 2, 'matched', 1);",
        )
        .unwrap();
        dismiss(&conn, 3).unwrap();
        let view = load(&conn, Path::new("/nonexistent")).unwrap();
        assert_eq!(view.items.len(), 1);
        assert_eq!(view.items[0].title, "Keep");
        assert_eq!(view.items[0].year, Some(2001));
        assert_eq!(view.items[0].because, vec!["Heat".to_owned()]);
    }

    /// Builds a real feed from a copy of the app's database. Uses TMDB, and Claude Code
    /// if CLAUDE=1 (a little of your plan).
    /// Copy the database with `sqlite3 <db> ".backup copy.sqlite3"` (a plain cp misses
    /// recent changes still in the -wal file), then run:
    /// BETTERLOXD_DB=copy.sqlite3 cargo test -- --ignored real_recommendations --nocapture
    #[test]
    #[ignore]
    fn real_recommendations() {
        let path = std::env::var("BETTERLOXD_DB").expect("set BETTERLOXD_DB to a copy");
        let conn = Mutex::new(db::open(Path::new(&path)).unwrap());
        let key = secrets::require(Provider::Tmdb).unwrap();
        let http = Client::new();
        let dir = std::env::temp_dir().join("betterloxd-real-feed");
        std::fs::create_dir_all(&dir).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let configured = if std::env::var("CLAUDE").is_ok() {
                claude::configure(ProviderChoice::Cli).await.unwrap()
            } else {
                None
            };
            let ctx = Ctx {
                http: &http,
                tmdb_key: &key,
                db: &conn,
                data_dir: &dir,
            };
            let log = |p: RecsProgress| eprintln!("{} {}/{}", p.stage, p.done, p.total);
            generate(&ctx, configured.as_ref(), None, &log)
                .await
                .unwrap();
        });
        let view = load(&conn.lock().unwrap(), &dir).unwrap();
        eprintln!(
            "reasons by {:?}, error {:?}",
            view.reasons_by, view.claude_error
        );
        for r in view.items {
            eprintln!(
                "{:.2} {} ({:?}) dir {:?} | because {:?}\n     {}",
                r.score,
                r.title,
                r.year,
                r.directors,
                r.because,
                r.reason.unwrap_or_default()
            );
        }
    }
}
