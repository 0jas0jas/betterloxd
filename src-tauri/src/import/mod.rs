pub mod export;

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;

use crate::error::AppResult;
use export::{ExportData, FilmRef};

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    pub films: i64,
    pub watched: i64,
    pub rated: i64,
    pub liked: i64,
    pub watchlist: i64,
    pub diary_entries: i64,
    pub reviews: i64,
}

/// Writes an export into the database. Re-importing a newer export is safe: the export is
/// treated as the truth for watched/rated/liked/watchlist and for export-sourced diary
/// entries, while TMDB matches and RSS-synced entries are kept.
pub fn apply(conn: &mut Connection, data: &ExportData) -> AppResult<ImportSummary> {
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE films SET watched = 0, rating = NULL, liked = 0, in_watchlist = 0, watchlist_added = NULL",
        [],
    )?;

    for film in &data.watched {
        let id = upsert_film(&tx, film)?;
        tx.execute("UPDATE films SET watched = 1 WHERE id = ?1", [id])?;
    }
    for (film, rating) in &data.ratings {
        let id = upsert_film(&tx, film)?;
        tx.execute(
            "UPDATE films SET rating = ?2 WHERE id = ?1",
            params![id, rating],
        )?;
    }
    for film in &data.likes {
        let id = upsert_film(&tx, film)?;
        tx.execute("UPDATE films SET liked = 1 WHERE id = ?1", [id])?;
    }
    for (film, added) in &data.watchlist {
        let id = upsert_film(&tx, film)?;
        tx.execute(
            "UPDATE films SET in_watchlist = 1, watchlist_added = ?2 WHERE id = ?1",
            params![id, added],
        )?;
    }

    let mut keys = HashSet::new();
    for entry in &data.diary {
        let film_id = upsert_film(&tx, &entry.film)?;
        tx.execute("UPDATE films SET watched = 1 WHERE id = ?1", [film_id])?;
        tx.execute(
            "INSERT INTO diary_entries
                 (film_id, watched_date, rating, rewatch, tags, review, source, source_key)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'export', ?7)
             ON CONFLICT (source_key) DO UPDATE SET
                 film_id = excluded.film_id, watched_date = excluded.watched_date,
                 rating = excluded.rating, rewatch = excluded.rewatch,
                 tags = excluded.tags, review = excluded.review",
            params![
                film_id,
                entry.watched_date,
                entry.rating,
                entry.rewatch,
                entry.tags,
                entry.review,
                entry.entry_uri
            ],
        )?;
        keys.insert(entry.entry_uri.as_str());
    }

    // Entries synced from RSS that this export now covers (same film, same watch date).
    tx.execute(
        "DELETE FROM diary_entries
         WHERE source = 'rss' AND EXISTS (
             SELECT 1 FROM diary_entries e
             WHERE e.source = 'export' AND e.film_id = diary_entries.film_id
               AND e.watched_date IS diary_entries.watched_date)",
        [],
    )?;

    // Entries deleted on Letterboxd since the last export.
    let stale: Vec<String> = {
        let mut stmt =
            tx.prepare("SELECT source_key FROM diary_entries WHERE source = 'export'")?;
        let all = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        all.into_iter()
            .filter(|k| !keys.contains(k.as_str()))
            .collect()
    };
    for key in stale {
        tx.execute("DELETE FROM diary_entries WHERE source_key = ?1", [key])?;
    }

    let summary = summarize(&tx)?;
    tx.commit()?;
    Ok(summary)
}

/// Finds a film by its Letterboxd link, then by name + year; creates it if neither matches.
fn upsert_film(tx: &Transaction, film: &FilmRef) -> AppResult<i64> {
    if let Some(uri) = &film.uri {
        let by_uri: Option<i64> = tx
            .query_row(
                "SELECT id FROM films WHERE letterboxd_uri = ?1",
                [uri],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = by_uri {
            // The film may have been retitled on Letterboxd since the last import.
            tx.execute(
                "UPDATE films SET name = ?2, year = ?3 WHERE id = ?1",
                params![id, film.name, film.year],
            )?;
            return Ok(id);
        }
    }
    // `IS` (not `=`) so that two films with no year still count as the same key.
    let by_name: Option<i64> = tx
        .query_row(
            "SELECT id FROM films WHERE name = ?1 AND year IS ?2",
            params![film.name, film.year],
            |r| r.get(0),
        )
        .optional()?;
    match by_name {
        Some(id) => {
            if film.uri.is_some() {
                tx.execute(
                    "UPDATE films SET letterboxd_uri = COALESCE(letterboxd_uri, ?2) WHERE id = ?1",
                    params![id, film.uri],
                )?;
            }
            Ok(id)
        }
        None => {
            tx.execute(
                "INSERT INTO films (name, year, letterboxd_uri) VALUES (?1, ?2, ?3)",
                params![film.name, film.year, film.uri],
            )?;
            Ok(tx.last_insert_rowid())
        }
    }
}

pub fn summarize(conn: &Connection) -> AppResult<ImportSummary> {
    let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0));
    Ok(ImportSummary {
        films: count("SELECT COUNT(*) FROM films")?,
        watched: count("SELECT COUNT(*) FROM films WHERE watched = 1")?,
        rated: count("SELECT COUNT(*) FROM films WHERE rating IS NOT NULL")?,
        liked: count("SELECT COUNT(*) FROM films WHERE liked = 1")?,
        watchlist: count("SELECT COUNT(*) FROM films WHERE in_watchlist = 1")?,
        diary_entries: count("SELECT COUNT(*) FROM diary_entries")?,
        reviews: count("SELECT COUNT(*) FROM diary_entries WHERE review IS NOT NULL")?,
    })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::db;
    use export::tests::sample_export;

    fn sample() -> ExportData {
        export::read_zip(Cursor::new(sample_export(""))).unwrap()
    }

    #[test]
    fn imports_sample_export() {
        let mut conn = db::open_in_memory().unwrap();
        let s = apply(&mut conn, &sample()).unwrap();
        assert_eq!(
            s,
            ImportSummary {
                films: 3, // Heat, Crouching Tiger, Ran (watchlist only)
                watched: 2,
                rated: 1,
                liked: 1,
                watchlist: 1,
                diary_entries: 3,
                reviews: 2,
            }
        );
        let uri: String = conn
            .query_row(
                "SELECT letterboxd_uri FROM films WHERE name = 'Heat'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(uri, "https://boxd.it/aaa");
    }

    #[test]
    fn reimport_is_idempotent_and_keeps_tmdb_matches() {
        let mut conn = db::open_in_memory().unwrap();
        let first = apply(&mut conn, &sample()).unwrap();
        conn.execute(
            "UPDATE films SET tmdb_id = 949, match_status = 'matched' WHERE name = 'Heat'",
            [],
        )
        .unwrap();
        let second = apply(&mut conn, &sample()).unwrap();
        assert_eq!(first, second);
        let tmdb: i64 = conn
            .query_row("SELECT tmdb_id FROM films WHERE name = 'Heat'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(tmdb, 949);
    }

    /// Imports a real export into an in-memory database and prints the counts.
    /// Run with: BETTERLOXD_EXPORT=/path/to/export.zip cargo test -- --ignored real_export --nocapture
    #[test]
    #[ignore]
    fn real_export() {
        let path = std::env::var("BETTERLOXD_EXPORT").expect("set BETTERLOXD_EXPORT");
        let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
        let data = export::read_zip(file).unwrap();
        let mut conn = db::open_in_memory().unwrap();
        let first = apply(&mut conn, &data).unwrap();
        println!("{first:#?}");
        assert_eq!(
            first,
            apply(&mut conn, &data).unwrap(),
            "re-import changed counts"
        );
    }

    #[test]
    fn reimport_drops_what_was_removed_on_letterboxd() {
        let mut conn = db::open_in_memory().unwrap();
        apply(&mut conn, &sample()).unwrap();
        // A later export where Ran left the watchlist and one diary entry was deleted.
        let mut later = sample();
        later.watchlist.clear();
        later.diary.retain(|d| d.entry_uri != "https://boxd.it/e2");
        let s = apply(&mut conn, &later).unwrap();
        assert_eq!(s.watchlist, 0);
        assert_eq!(s.diary_entries, 2);
    }
}
