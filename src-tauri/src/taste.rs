//! Works out what the user likes from their ratings, likes and TMDB features.
//!
//! Each watched film contributes a signal: how far its rating is from the user's own
//! average (a 4.5 from someone who averages 3.5 counts as +1), plus a like term that is also
//! relative to the user: for someone who likes 90% of what they watch, a like adds little
//! and a missing like counts against the film. A feature's score is the sum of its films' signals divided by (films + PRIOR),
//! which pulls features seen in only one or two films toward zero.

use std::collections::HashMap;

use rusqlite::Connection;
use serde::Serialize;

use crate::error::AppResult;

/// Pretend every feature also appeared in this many neutral films.
const PRIOR: f64 = 2.0;
/// How much liking (vs. not liking) a film can move its signal.
const LIKE_WEIGHT: f64 = 0.5;
const TOP_N: usize = 10;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureStat {
    pub id: i64,
    pub name: String,
    /// Watched films with this feature.
    pub films: i64,
    pub avg_rating: Option<f64>,
    /// Roughly "stars above or below your average", after shrinkage.
    pub score: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bucket {
    pub label: String,
    pub count: i64,
    pub avg_rating: Option<f64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TasteProfile {
    pub watched: i64,
    pub rated: i64,
    pub mean_rating: Option<f64>,
    pub hours: f64,
    /// Count of films at each rating from 0.5 to 5.0.
    pub histogram: Vec<Bucket>,
    pub directors: Vec<FeatureStat>,
    pub cast: Vec<FeatureStat>,
    pub genres_loved: Vec<FeatureStat>,
    pub genres_cooler: Vec<FeatureStat>,
    pub keywords: Vec<FeatureStat>,
    pub decades: Vec<Bucket>,
    pub logged_by_year: Vec<Bucket>,
}

/// One watched film's contribution.
struct FilmSignal {
    rating: Option<f64>,
    signal: f64,
}

pub fn mean_rating(conn: &Connection) -> AppResult<Option<f64>> {
    Ok(conn.query_row(
        "SELECT AVG(rating) FROM films WHERE watched = 1 AND rating IS NOT NULL",
        [],
        |r| r.get(0),
    )?)
}

/// Signals for every watched film with TMDB details, keyed by tmdb_id.
fn film_signals(conn: &Connection, mean: f64) -> AppResult<HashMap<i64, FilmSignal>> {
    let like_rate: f64 = conn.query_row(
        "SELECT COALESCE(AVG(liked), 0) FROM films WHERE watched = 1",
        [],
        |r| r.get(0),
    )?;
    let mut stmt = conn.prepare(
        "SELECT f.tmdb_id, MAX(f.rating), MAX(f.liked) FROM films f
         JOIN tmdb_movies m ON m.tmdb_id = f.tmdb_id
         WHERE f.watched = 1
         GROUP BY f.tmdb_id",
    )?;
    let rows = stmt.query_map([], |r| {
        let rating: Option<f64> = r.get(1)?;
        let liked: bool = r.get(2)?;
        let like = if liked { 1.0 } else { 0.0 };
        let signal = rating.map_or(0.0, |x| x - mean) + LIKE_WEIGHT * (like - like_rate);
        Ok((r.get::<_, i64>(0)?, FilmSignal { rating, signal }))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Scores every feature of one kind ("director", "genre", …) the user has watched.
pub fn feature_scores(conn: &Connection, kind: &str) -> AppResult<Vec<FeatureStat>> {
    let Some(mean) = mean_rating(conn)? else {
        return Ok(Vec::new());
    };
    let signals = film_signals(conn, mean)?;
    let mut stmt =
        conn.prepare("SELECT tmdb_id, feature_id, name FROM tmdb_features WHERE kind = ?1")?;
    // feature id -> (name, films, rating sum, rated count, signal sum)
    let mut agg: HashMap<i64, (String, i64, f64, i64, f64)> = HashMap::new();
    let rows = stmt.query_map([kind], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (tmdb_id, feature_id, name) = row?;
        let Some(film) = signals.get(&tmdb_id) else {
            continue;
        };
        let e = agg.entry(feature_id).or_insert((name, 0, 0.0, 0, 0.0));
        e.1 += 1;
        if let Some(r) = film.rating {
            e.2 += r;
            e.3 += 1;
        }
        e.4 += film.signal;
    }
    Ok(agg
        .into_iter()
        .map(|(id, (name, films, sum, rated, signal))| FeatureStat {
            id,
            name,
            films,
            avg_rating: (rated > 0).then(|| sum / rated as f64),
            score: signal / (films as f64 + PRIOR),
        })
        .collect())
}

/// The best-scoring features with at least `min_films` films, best first.
fn top(mut stats: Vec<FeatureStat>, min_films: i64, n: usize) -> Vec<FeatureStat> {
    stats.retain(|s| s.films >= min_films && s.score > 0.0);
    stats.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.films.cmp(&a.films)));
    stats.truncate(n);
    stats
}

fn bottom(mut stats: Vec<FeatureStat>, min_films: i64, n: usize) -> Vec<FeatureStat> {
    stats.retain(|s| s.films >= min_films && s.score < 0.0);
    stats.sort_by(|a, b| a.score.total_cmp(&b.score));
    stats.truncate(n);
    stats
}

fn buckets(conn: &Connection, sql: &str) -> AppResult<Vec<Bucket>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        Ok(Bucket {
            label: r.get(0)?,
            count: r.get(1)?,
            avg_rating: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn profile(conn: &Connection) -> AppResult<TasteProfile> {
    let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0));
    let minutes: f64 = conn.query_row(
        "SELECT COALESCE(SUM(m.runtime), 0) FROM films f
         JOIN tmdb_movies m ON m.tmdb_id = f.tmdb_id WHERE f.watched = 1",
        [],
        |r| r.get(0),
    )?;

    let mut histogram = Vec::new();
    for half_stars in 1..=10 {
        let rating = f64::from(half_stars) / 2.0;
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM films WHERE watched = 1 AND rating = ?1",
            [rating],
            |r| r.get(0),
        )?;
        histogram.push(Bucket {
            label: format!("{rating}"),
            count: n,
            avg_rating: None,
        });
    }

    let genres = feature_scores(conn, "genre")?;
    Ok(TasteProfile {
        watched: count("SELECT COUNT(*) FROM films WHERE watched = 1")?,
        rated: count("SELECT COUNT(*) FROM films WHERE watched = 1 AND rating IS NOT NULL")?,
        mean_rating: mean_rating(conn)?,
        hours: minutes / 60.0,
        histogram,
        directors: top(feature_scores(conn, "director")?, 2, TOP_N),
        cast: top(feature_scores(conn, "cast")?, 3, TOP_N),
        genres_loved: top(genres.clone(), 3, 6),
        genres_cooler: bottom(genres, 3, 4),
        keywords: top(feature_scores(conn, "keyword")?, 4, 16),
        decades: buckets(
            conn,
            "SELECT (year / 10 * 10) || 's', COUNT(*), AVG(rating) FROM films
             WHERE watched = 1 AND year IS NOT NULL
             GROUP BY year / 10 ORDER BY year / 10",
        )?,
        logged_by_year: buckets(
            conn,
            "SELECT substr(watched_date, 1, 4), COUNT(*), AVG(rating) FROM diary_entries
             WHERE watched_date IS NOT NULL
             GROUP BY 1 ORDER BY 1",
        )?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    /// Two directors: A made three films rated 5, B made three rated 2. Mean is 3.5.
    fn library() -> Connection {
        let conn = db::open_in_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO tmdb_movies (tmdb_id, title, runtime, fetched_at) VALUES
                 (1, 'a1', 100, ''), (2, 'a2', 100, ''), (3, 'a3', 100, ''),
                 (4, 'b1', 90, ''), (5, 'b2', 90, ''), (6, 'b3', 90, ''), (7, 'once', 80, '');
             INSERT INTO films (name, year, tmdb_id, watched, rating, liked) VALUES
                 ('a1', 1995, 1, 1, 5.0, 1), ('a2', 1997, 2, 1, 5.0, 0), ('a3', 2001, 3, 1, 5.0, 0),
                 ('b1', 2010, 4, 1, 2.0, 0), ('b2', 2012, 5, 1, 2.0, 0), ('b3', 2014, 6, 1, 2.0, 0),
                 ('once', 2020, 7, 1, NULL, 1);
             INSERT INTO tmdb_features (tmdb_id, kind, feature_id, name) VALUES
                 (1, 'director', 10, 'A'), (2, 'director', 10, 'A'), (3, 'director', 10, 'A'),
                 (4, 'director', 20, 'B'), (5, 'director', 20, 'B'), (6, 'director', 20, 'B'),
                 (7, 'director', 30, 'Once'),
                 (1, 'genre', 1, 'Drama'), (2, 'genre', 1, 'Drama'), (3, 'genre', 1, 'Drama'),
                 (4, 'genre', 2, 'Action'), (5, 'genre', 2, 'Action'), (6, 'genre', 2, 'Action');",
        )
        .unwrap();
        conn
    }

    #[test]
    fn scores_reflect_ratings_relative_to_average() {
        let conn = library();
        let scores = feature_scores(&conn, "director").unwrap();
        let get = |name: &str| scores.iter().find(|s| s.name == name).unwrap().clone();
        let p = 2.0 / 7.0; // like rate: 2 of 7 watched films are liked
        let like = |liked: bool| LIKE_WEIGHT * (if liked { 1.0 } else { 0.0 } - p);
        // A: three films at +1.5, one liked, over (3 films + PRIOR 2).
        let a = (1.5 * 3.0 + like(true) + 2.0 * like(false)) / 5.0;
        assert!((get("A").score - a).abs() < 1e-9);
        assert_eq!(get("A").avg_rating, Some(5.0));
        let b = (-1.5 * 3.0 + 3.0 * like(false)) / 5.0;
        assert!((get("B").score - b).abs() < 1e-9);
        // Once: an unrated but liked film still counts a little.
        assert!((get("Once").score - like(true) / 3.0).abs() < 1e-9);
        assert_eq!(get("Once").avg_rating, None);
    }

    #[test]
    fn profile_has_top_and_bottom_lists_and_stats() {
        let p = profile(&library()).unwrap();
        assert_eq!(p.watched, 7);
        assert_eq!(p.rated, 6);
        assert_eq!(p.mean_rating, Some(3.5));
        assert!((p.hours - 650.0 / 60.0).abs() < 1e-9);
        assert_eq!(p.histogram.len(), 10);
        assert_eq!(p.histogram[9].count, 3); // three 5-star films
        // Min 2 films for directors drops "Once"; B is negative so not a favourite.
        let names: Vec<_> = p.directors.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["A"]);
        assert_eq!(p.genres_loved[0].name, "Drama");
        assert_eq!(p.genres_cooler[0].name, "Action");
        let decades: Vec<_> = p
            .decades
            .iter()
            .map(|d| (d.label.as_str(), d.count))
            .collect();
        assert_eq!(
            decades,
            [("1990s", 2), ("2000s", 1), ("2010s", 3), ("2020s", 1)]
        );
    }

    #[test]
    fn empty_library_gives_empty_profile() {
        let conn = db::open_in_memory().unwrap();
        let p = profile(&conn).unwrap();
        assert_eq!(p.watched, 0);
        assert!(p.directors.is_empty());
        assert_eq!(p.mean_rating, None);
    }
}

/// Prints the profile of a real database (opened read-only).
/// Run with: BETTERLOXD_DB=~/.local/share/com.betterloxd.app/betterloxd.sqlite3 cargo test -- --ignored real_profile --nocapture
#[cfg(test)]
mod live {
    #[test]
    #[ignore]
    fn real_profile() {
        let path = std::env::var("BETTERLOXD_DB").expect("set BETTERLOXD_DB");
        let conn =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        let p = super::profile(&conn).unwrap();
        let fmt = |v: &[super::FeatureStat]| {
            v.iter()
                .map(|s| format!("{} ({}f, {:+.2})", s.name, s.films, s.score))
                .collect::<Vec<_>>()
                .join(", ")
        };
        println!(
            "watched {} rated {} mean {:.2} hours {:.0}",
            p.watched,
            p.rated,
            p.mean_rating.unwrap_or(0.0),
            p.hours
        );
        println!(
            "histogram {:?}",
            p.histogram.iter().map(|b| b.count).collect::<Vec<_>>()
        );
        println!("directors: {}", fmt(&p.directors));
        println!("cast: {}", fmt(&p.cast));
        println!("genres+: {}", fmt(&p.genres_loved));
        println!("genres-: {}", fmt(&p.genres_cooler));
        println!("keywords: {}", fmt(&p.keywords));
        println!(
            "decades {:?}",
            p.decades
                .iter()
                .map(|b| (&b.label, b.count))
                .collect::<Vec<_>>()
        );
        println!(
            "logged {:?}",
            p.logged_by_year
                .iter()
                .map(|b| (&b.label, b.count))
                .collect::<Vec<_>>()
        );
    }
}
