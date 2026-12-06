//! Syncs new diary entries from the public feed at letterboxd.com/<username>/rss/.
//!
//! The feed only holds the latest ~50 activities, so it complements the export rather than
//! replacing it. Each item carries the film's TMDB ID, so synced films need no title search.
//! RSS ids and export links differ for the same diary entry, so entries are deduped on
//! film + watch date instead.

use std::str::FromStr;

use reqwest::{Client, StatusCode};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, PartialEq)]
pub struct FeedEntry {
    /// Stable id, e.g. "letterboxd-review-1612212784".
    pub guid: String,
    pub film_title: String,
    pub film_year: Option<i64>,
    pub tmdb_id: Option<i64>,
    pub watched_date: Option<String>,
    pub rating: Option<f64>,
    pub rewatch: bool,
    pub liked: Option<bool>,
    pub review: Option<String>,
}

#[derive(Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncSummary {
    pub new_entries: usize,
    pub updated_entries: usize,
    pub new_films: usize,
}

pub async fn fetch(http: &Client, username: &str) -> AppResult<String> {
    let res = http
        .get(format!("https://letterboxd.com/{username}/rss/"))
        .send()
        .await?;
    match res.status() {
        s if s.is_success() => Ok(res.text().await?),
        StatusCode::NOT_FOUND => Err(AppError::Invalid(format!(
            "Letterboxd has no user named \"{username}\". Check the username in Settings."
        ))),
        s => Err(AppError::Other(format!(
            "Letterboxd returned HTTP {s} for the RSS feed."
        ))),
    }
}

pub fn parse(xml: &str) -> AppResult<Vec<FeedEntry>> {
    let channel = rss::Channel::from_str(xml)
        .map_err(|e| AppError::Other(format!("Couldn't read the Letterboxd feed: {e}")))?;
    Ok(channel.items().iter().filter_map(entry).collect())
}

fn entry(item: &rss::Item) -> Option<FeedEntry> {
    let ext = |ns: &str, name: &str| -> Option<String> {
        item.extensions()
            .get(ns)?
            .get(name)?
            .first()?
            .value()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    // List posts and other non-film activity have no film title.
    let film_title = ext("letterboxd", "filmTitle")?;
    let guid = item.guid()?.value().to_owned();
    let is_review = guid.starts_with("letterboxd-review-");
    let yes_no = |v: Option<String>| v.map(|v| v.eq_ignore_ascii_case("yes"));
    Some(FeedEntry {
        film_title,
        film_year: ext("letterboxd", "filmYear").and_then(|y| y.parse().ok()),
        tmdb_id: ext("tmdb", "movieId").and_then(|id| id.parse().ok()),
        watched_date: ext("letterboxd", "watchedDate"),
        rating: ext("letterboxd", "memberRating")
            .and_then(|r| r.parse().ok())
            .filter(|r: &f64| (0.5..=5.0).contains(r)),
        rewatch: yes_no(ext("letterboxd", "rewatch")).unwrap_or(false),
        liked: yes_no(ext("letterboxd", "memberLike")),
        review: if is_review {
            item.description().and_then(review_text)
        } else {
            None
        },
        guid,
    })
}

/// Turns the item's HTML description into plain review text: drops the poster image and
/// the spoiler notice, keeps paragraphs and line breaks.
fn review_text(html: &str) -> Option<String> {
    let paragraphs: Vec<String> = html
        .split("</p>")
        .map(|p| {
            let p = p
                .replace("<br />", "\n")
                .replace("<br/>", "\n")
                .replace("<br>", "\n");
            decode_entities(&strip_tags(&p)).trim().to_owned()
        })
        .filter(|p| !p.is_empty() && p != "This review may contain spoilers.")
        .collect();
    let text = paragraphs.join("\n\n");
    (!text.is_empty()).then_some(text)
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find(';').filter(|&e| e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => entity
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Writes feed entries to the database. Running it again with the same feed changes nothing.
pub fn apply(conn: &mut Connection, entries: &[FeedEntry]) -> AppResult<SyncSummary> {
    let tx = conn.transaction()?;
    let mut summary = SyncSummary::default();
    // The feed is newest first; apply oldest first so the latest rating wins.
    for e in entries.iter().rev() {
        let (film_id, created) = upsert_film(&tx, e)?;
        if created {
            summary.new_films += 1;
        }
        tx.execute("UPDATE films SET watched = 1 WHERE id = ?1", [film_id])?;
        if let Some(rating) = e.rating {
            tx.execute(
                "UPDATE films SET rating = ?2 WHERE id = ?1",
                params![film_id, rating],
            )?;
        }
        if let Some(liked) = e.liked {
            tx.execute(
                "UPDATE films SET liked = ?2 WHERE id = ?1",
                params![film_id, liked],
            )?;
        }

        // Same entry already stored, from an earlier sync or an export?
        let existing: Option<(i64, Option<f64>, Option<String>, bool)> = tx
            .query_row(
                "SELECT id, rating, review, rewatch FROM diary_entries
                 WHERE source_key = ?1 OR (film_id = ?2 AND watched_date IS ?3)
                 ORDER BY source_key = ?1 DESC LIMIT 1",
                params![e.guid, film_id, e.watched_date],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        match existing {
            Some((id, old_rating, old_review, old_rewatch)) => {
                // Keep an exported review if the feed item has none.
                let review = e.review.clone().or_else(|| old_review.clone());
                if old_rating != e.rating || old_review != review || old_rewatch != e.rewatch {
                    tx.execute(
                        "UPDATE diary_entries SET rating = ?2, review = ?3, rewatch = ?4
                         WHERE id = ?1",
                        params![id, e.rating, review, e.rewatch],
                    )?;
                    summary.updated_entries += 1;
                }
            }
            None => {
                tx.execute(
                    "INSERT INTO diary_entries
                         (film_id, watched_date, rating, rewatch, review, source, source_key)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'rss', ?6)",
                    params![
                        film_id,
                        e.watched_date,
                        e.rating,
                        e.rewatch,
                        e.review,
                        e.guid
                    ],
                )?;
                summary.new_entries += 1;
            }
        }
    }
    tx.commit()?;
    Ok(summary)
}

/// Finds the film by TMDB id, then by name + year; creates it otherwise.
/// Letterboxd's TMDB id is trusted over an automatic match, but never over a manual one.
fn upsert_film(tx: &Transaction, e: &FeedEntry) -> AppResult<(i64, bool)> {
    if let Some(tmdb_id) = e.tmdb_id {
        let by_tmdb: Option<i64> = tx
            .query_row("SELECT id FROM films WHERE tmdb_id = ?1", [tmdb_id], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(id) = by_tmdb {
            return Ok((id, false));
        }
    }
    let by_name: Option<(i64, Option<i64>, String)> = tx
        .query_row(
            "SELECT id, tmdb_id, match_status FROM films WHERE name = ?1 AND year IS ?2",
            params![e.film_title, e.film_year],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match by_name {
        Some((id, current, status)) => {
            if let Some(tmdb_id) = e.tmdb_id
                && current != Some(tmdb_id)
                && status != "manual"
            {
                // 'pending' with a tmdb_id set makes the matcher fetch details for that id.
                tx.execute(
                    "UPDATE films SET tmdb_id = ?2, match_status = 'pending' WHERE id = ?1",
                    params![id, tmdb_id],
                )?;
            }
            Ok((id, false))
        }
        None => {
            tx.execute(
                "INSERT INTO films (name, year, tmdb_id, match_status) VALUES (?1, ?2, ?3, 'pending')",
                params![e.film_title, e.film_year, e.tmdb_id],
            )?;
            Ok((tx.last_insert_rowid(), true))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    const FEED: &str = r#"<?xml version='1.0' encoding='utf-8'?>
<rss version="2.0" xmlns:letterboxd="https://letterboxd.com" xmlns:tmdb="https://themoviedb.org">
<channel><title>Letterboxd - film_fan</title><link>https://letterboxd.com/film_fan/</link>
<description>x</description>
<item>
  <title>Heat, 1995 - ★★★★★</title>
  <link>https://letterboxd.com/film_fan/film/heat/1/</link>
  <guid isPermaLink="false">letterboxd-review-200</guid>
  <letterboxd:watchedDate>2024-03-01</letterboxd:watchedDate>
  <letterboxd:rewatch>Yes</letterboxd:rewatch>
  <letterboxd:filmTitle>Heat</letterboxd:filmTitle>
  <letterboxd:filmYear>1995</letterboxd:filmYear>
  <letterboxd:memberRating>5.0</letterboxd:memberRating>
  <letterboxd:memberLike>Yes</letterboxd:memberLike>
  <tmdb:movieId>949</tmdb:movieId>
  <description><![CDATA[ <p><img src="https://a.ltrbxd.com/p.jpg"/></p><p><em>This review may contain spoilers.</em></p><p>Still the best &amp; tightest<br/>heist film.</p><p>De Niro &#8211; perfect.</p> ]]></description>
</item>
<item>
  <title>Ran, 1985</title>
  <link>https://letterboxd.com/film_fan/film/ran/</link>
  <guid isPermaLink="false">letterboxd-watch-100</guid>
  <letterboxd:watchedDate>2024-02-01</letterboxd:watchedDate>
  <letterboxd:rewatch>No</letterboxd:rewatch>
  <letterboxd:filmTitle>Ran</letterboxd:filmTitle>
  <letterboxd:filmYear>1985</letterboxd:filmYear>
  <tmdb:movieId>11645</tmdb:movieId>
  <description><![CDATA[ <p><img src="https://a.ltrbxd.com/r.jpg"/></p> <p>Watched on Thursday February 1, 2024.</p> ]]></description>
</item>
<item>
  <title>My favourites</title>
  <link>https://letterboxd.com/film_fan/list/favs/</link>
  <guid isPermaLink="false">letterboxd-list-5</guid>
  <description><![CDATA[ <p>A list</p> ]]></description>
</item>
</channel></rss>"#;

    #[test]
    fn parses_reviews_and_watches_and_skips_lists() {
        let entries = parse(FEED).unwrap();
        assert_eq!(entries.len(), 2);
        let heat = &entries[0];
        assert_eq!(heat.tmdb_id, Some(949));
        assert_eq!(heat.rating, Some(5.0));
        assert!(heat.rewatch);
        assert_eq!(heat.liked, Some(true));
        assert_eq!(
            heat.review.as_deref(),
            Some("Still the best & tightest\nheist film.\n\nDe Niro – perfect.")
        );
        let ran = &entries[1];
        assert_eq!(ran.review, None, "watch-only entries have no review");
        assert_eq!(ran.rating, None);
        assert_eq!(ran.liked, None);
    }

    #[test]
    fn apply_creates_films_with_tmdb_ids_and_is_idempotent() {
        let mut conn = db::open_in_memory().unwrap();
        let entries = parse(FEED).unwrap();
        let first = apply(&mut conn, &entries).unwrap();
        assert_eq!(
            first,
            SyncSummary {
                new_entries: 2,
                updated_entries: 0,
                new_films: 2
            }
        );
        let (tmdb, status, rating): (i64, String, f64) = conn
            .query_row(
                "SELECT tmdb_id, match_status, rating FROM films WHERE name = 'Heat'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((tmdb, status.as_str(), rating), (949, "pending", 5.0));

        let again = apply(&mut conn, &entries).unwrap();
        assert_eq!(again, SyncSummary::default());
    }

    #[test]
    fn merges_with_an_exported_entry_for_the_same_watch() {
        let mut conn = db::open_in_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO films (id, name, year, tmdb_id, match_status, watched)
                 VALUES (1, 'Heat', 1995, 949, 'matched', 1);
             INSERT INTO diary_entries (film_id, watched_date, rating, rewatch, source, source_key)
                 VALUES (1, '2024-03-01', 4.0, 1, 'export', 'https://boxd.it/e9');",
        )
        .unwrap();
        let s = apply(&mut conn, &parse(FEED).unwrap()[..1]).unwrap();
        assert_eq!(s.new_entries, 0);
        assert_eq!(s.updated_entries, 1);
        let (n, rating, has_review): (i64, f64, bool) = conn
            .query_row(
                "SELECT COUNT(*), MAX(rating), MAX(review IS NOT NULL) FROM diary_entries",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((n, rating, has_review), (1, 5.0, true));
    }

    #[test]
    fn letterboxd_tmdb_id_replaces_auto_match_but_not_manual() {
        let mut conn = db::open_in_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO films (id, name, year, tmdb_id, match_status) VALUES
                 (1, 'Heat', 1995, 1, 'matched'),
                 (2, 'Ran', 1985, 2, 'manual');",
        )
        .unwrap();
        apply(&mut conn, &parse(FEED).unwrap()).unwrap();
        let get = |id: i64| -> (i64, String) {
            conn.query_row(
                "SELECT tmdb_id, match_status FROM films WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        assert_eq!(get(1), (949, "pending".into()));
        assert_eq!(get(2), (2, "manual".into()));
    }

    /// Applies a saved copy of a real feed on top of a real export and prints the result.
    /// Run with: BETTERLOXD_EXPORT=export.zip BETTERLOXD_FEED=feed.xml cargo test -- --ignored real_feed --nocapture
    #[test]
    #[ignore]
    fn real_feed() {
        let zip = std::fs::File::open(std::env::var("BETTERLOXD_EXPORT").unwrap()).unwrap();
        let data = crate::import::export::read_zip(std::io::BufReader::new(zip)).unwrap();
        let xml = std::fs::read_to_string(std::env::var("BETTERLOXD_FEED").unwrap()).unwrap();
        let entries = parse(&xml).unwrap();
        let mut conn = db::open_in_memory().unwrap();
        crate::import::apply(&mut conn, &data).unwrap();
        let first = apply(&mut conn, &entries).unwrap();
        println!(
            "feed entries: {}, reviews: {}",
            entries.len(),
            entries.iter().filter(|e| e.review.is_some()).count()
        );
        println!("{first:?}");
        assert_eq!(apply(&mut conn, &entries).unwrap(), SyncSummary::default());
        // Re-importing the export must not leave duplicates of entries it covers.
        let before = crate::import::summarize(&conn).unwrap().diary_entries;
        crate::import::apply(&mut conn, &data).unwrap();
        let after = crate::import::summarize(&conn).unwrap().diary_entries;
        println!("diary entries after sync: {before}, after re-import: {after}");
    }

    #[test]
    fn decodes_entities() {
        assert_eq!(
            decode_entities("a &amp; b &#39;c&#x27; &bogus; & d"),
            "a & b 'c' &bogus; & d"
        );
    }
}
