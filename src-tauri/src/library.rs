//! Lists the user's films for the Library page.

use std::path::Path;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::error::AppResult;
use crate::matcher::posters_dir;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shelf {
    Watched,
    Watchlist,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SortBy {
    /// Most recently logged (or added to the watchlist) first.
    Recent,
    Rating,
    Title,
    Year,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryFilm {
    pub id: i64,
    pub name: String,
    pub year: Option<i64>,
    pub rating: Option<f64>,
    pub liked: bool,
    pub tmdb_id: Option<i64>,
    /// Absolute path of the cached poster, if one was downloaded.
    pub poster: Option<String>,
    pub reviewed: bool,
}

pub fn list(
    conn: &Connection,
    data_dir: &Path,
    shelf: Shelf,
    sort: SortBy,
) -> AppResult<Vec<LibraryFilm>> {
    let filter = match shelf {
        Shelf::Watched => "f.watched = 1",
        Shelf::Watchlist => "f.in_watchlist = 1",
    };
    let recent = match shelf {
        Shelf::Watched => "last_watched DESC NULLS LAST",
        Shelf::Watchlist => "f.watchlist_added DESC NULLS LAST",
    };
    let order = match sort {
        SortBy::Recent => format!("{recent}, f.name"),
        SortBy::Rating => "f.rating DESC NULLS LAST, f.name".into(),
        SortBy::Title => "f.name COLLATE NOCASE".into(),
        SortBy::Year => "f.year DESC NULLS LAST, f.name".into(),
    };
    let sql = format!(
        "SELECT f.id, f.name, f.year, f.rating, f.liked, f.tmdb_id,
                MAX(d.watched_date) AS last_watched,
                MAX(d.review IS NOT NULL) AS reviewed
         FROM films f
         LEFT JOIN diary_entries d ON d.film_id = f.id
         WHERE {filter}
         GROUP BY f.id
         ORDER BY {order}"
    );
    let posters = posters_dir(data_dir);
    let mut stmt = conn.prepare(&sql)?;
    let films = stmt
        .query_map([], |r| {
            let tmdb_id: Option<i64> = r.get(5)?;
            let poster = tmdb_id
                .map(|id| posters.join(format!("{id}.jpg")))
                .filter(|p| p.exists())
                .map(|p| p.display().to_string());
            Ok(LibraryFilm {
                id: r.get(0)?,
                name: r.get(1)?,
                year: r.get(2)?,
                rating: r.get(3)?,
                liked: r.get(4)?,
                tmdb_id,
                poster,
                reviewed: r.get::<_, Option<bool>>(7)?.unwrap_or(false),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(films)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::db;
    use crate::import::{self, export};

    fn library() -> Connection {
        let mut conn = db::open_in_memory().unwrap();
        let data = export::read_zip(Cursor::new(export::tests::sample_export(""))).unwrap();
        import::apply(&mut conn, &data).unwrap();
        conn
    }

    #[test]
    fn lists_watched_and_watchlist_shelves() {
        let conn = library();
        let dir = std::env::temp_dir();
        let watched = list(&conn, &dir, Shelf::Watched, SortBy::Title).unwrap();
        let names: Vec<_> = watched.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Crouching Tiger, Hidden Dragon", "Heat"]);
        assert!(watched[1].liked && watched[1].reviewed);
        assert_eq!(watched[1].rating, Some(4.5));

        let watchlist = list(&conn, &dir, Shelf::Watchlist, SortBy::Recent).unwrap();
        assert_eq!(watchlist.len(), 1);
        assert_eq!(watchlist[0].name, "Ran");
    }

    #[test]
    fn sorts_by_rating_with_unrated_last() {
        let conn = library();
        let films = list(&conn, &std::env::temp_dir(), Shelf::Watched, SortBy::Rating).unwrap();
        assert_eq!(films[0].name, "Heat");
        assert_eq!(films[1].rating, None);
    }

    #[test]
    fn recent_uses_latest_diary_date() {
        let conn = library();
        let films = list(&conn, &std::env::temp_dir(), Shelf::Watched, SortBy::Recent).unwrap();
        // Heat was last logged 2024-02-01, Crouching Tiger 2024-01-05.
        assert_eq!(films[0].name, "Heat");
    }
}
