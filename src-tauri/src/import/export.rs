//! Parses the ZIP from letterboxd.com/settings/data ("Export your data").
//!
//! How the files link up (checked against a real export):
//! - watched / ratings / likes/films / watchlist rows carry the *film's* link (boxd.it/…).
//! - diary rows carry a *diary entry's* link, and a review shares its diary entry's link.
//! - So films are identified by name + year, and reviews are merged into diary entries.

use std::collections::HashMap;
use std::io::{Read, Seek};

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, PartialEq)]
pub struct FilmRef {
    pub name: String,
    pub year: Option<i64>,
    /// The film's own Letterboxd link, when the row has one.
    pub uri: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiaryRow {
    pub film: FilmRef,
    /// The diary entry's Letterboxd link; used to dedupe across imports.
    pub entry_uri: String,
    pub watched_date: Option<String>,
    pub rating: Option<f64>,
    pub rewatch: bool,
    pub tags: Option<String>,
    pub review: Option<String>,
}

#[derive(Debug, Default)]
pub struct ExportData {
    pub username: Option<String>,
    pub watched: Vec<FilmRef>,
    pub ratings: Vec<(FilmRef, f64)>,
    pub likes: Vec<FilmRef>,
    /// Film plus the date it was added.
    pub watchlist: Vec<(FilmRef, Option<String>)>,
    pub diary: Vec<DiaryRow>,
}

pub fn read_zip<R: Read + Seek>(reader: R) -> AppResult<ExportData> {
    let files = read_csv_files(reader)?;
    let get = |name: &str| files.get(name).map(Vec::as_slice);

    if get("watched.csv").is_none() && get("diary.csv").is_none() {
        return Err(AppError::Invalid(
            "This doesn't look like a Letterboxd export: no watched.csv or diary.csv inside."
                .into(),
        ));
    }

    let mut data = ExportData::default();
    if let Some(bytes) = get("profile.csv") {
        data.username = Table::parse(bytes)?
            .rows
            .first()
            .and_then(|r| r.get("Username"));
    }
    if let Some(bytes) = get("watched.csv") {
        data.watched = Table::parse(bytes)?
            .rows
            .iter()
            .filter_map(film_ref)
            .collect();
    }
    if let Some(bytes) = get("ratings.csv") {
        data.ratings = Table::parse(bytes)?
            .rows
            .iter()
            .filter_map(|r| Some((film_ref(r)?, parse_rating(r.get("Rating"))?)))
            .collect();
    }
    if let Some(bytes) = get("likes/films.csv") {
        data.likes = Table::parse(bytes)?
            .rows
            .iter()
            .filter_map(film_ref)
            .collect();
    }
    if let Some(bytes) = get("watchlist.csv") {
        data.watchlist = Table::parse(bytes)?
            .rows
            .iter()
            .filter_map(|r| Some((film_ref(r)?, r.get("Date"))))
            .collect();
    }

    // Diary entries, then reviews merged onto the entry they belong to.
    let mut diary: Vec<DiaryRow> = match get("diary.csv") {
        Some(bytes) => Table::parse(bytes)?
            .rows
            .iter()
            .filter_map(diary_row)
            .collect(),
        None => Vec::new(),
    };
    if let Some(bytes) = get("reviews.csv") {
        let index: HashMap<String, usize> = diary
            .iter()
            .enumerate()
            .map(|(i, d)| (d.entry_uri.clone(), i))
            .collect();
        for row in &Table::parse(bytes)?.rows {
            let Some(mut entry) = diary_row(row) else {
                continue;
            };
            entry.review = row.get("Review");
            match index.get(&entry.entry_uri) {
                Some(&i) => diary[i].review = entry.review,
                // A review without a diary entry still counts as one.
                None => diary.push(entry),
            }
        }
    }
    data.diary = diary;
    Ok(data)
}

/// Reads the CSVs we use into memory, keyed by their path inside the export.
/// Exports normally have files at the root; a single top-level folder is tolerated.
fn read_csv_files<R: Read + Seek>(reader: R) -> AppResult<HashMap<String, Vec<u8>>> {
    const WANTED: &[&str] = &[
        "profile.csv",
        "watched.csv",
        "ratings.csv",
        "diary.csv",
        "reviews.csv",
        "watchlist.csv",
        "likes/films.csv",
    ];
    let bad_zip =
        |e: zip::result::ZipError| AppError::Invalid(format!("Couldn't read the ZIP: {e}"));
    let mut archive = zip::ZipArchive::new(reader).map_err(bad_zip)?;
    let mut files = HashMap::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(bad_zip)?;
        let path = file.name().map_err(bad_zip)?.replace('\\', "/");
        let key = match WANTED.iter().find(|w| path == **w) {
            Some(w) => *w,
            None => match path.split_once('/') {
                Some((dir, rest)) if dir.starts_with("letterboxd-") && WANTED.contains(&rest) => {
                    WANTED.iter().find(|w| **w == rest).unwrap()
                }
                _ => continue,
            },
        };
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|e| AppError::Invalid(e.to_string()))?;
        files.insert(key.to_owned(), bytes);
    }
    Ok(files)
}

/// A CSV parsed into rows that can be read by column name, so column order doesn't matter.
struct Table {
    rows: Vec<Row>,
}

struct Row(HashMap<String, String>);

impl Row {
    /// The trimmed value of a column, or None if it's missing or empty.
    fn get(&self, col: &str) -> Option<String> {
        self.0
            .get(col)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }
}

impl Table {
    fn parse(bytes: &[u8]) -> AppResult<Table> {
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes); // UTF-8 BOM
        let mut rdr = csv::ReaderBuilder::new().flexible(true).from_reader(bytes);
        let bad_csv = |e: csv::Error| AppError::Invalid(format!("Couldn't read a CSV file: {e}"));
        let headers: Vec<String> = rdr
            .headers()
            .map_err(bad_csv)?
            .iter()
            .map(|h| h.trim().to_owned())
            .collect();
        let mut rows = Vec::new();
        for record in rdr.records() {
            let record = record.map_err(bad_csv)?;
            rows.push(Row(headers
                .iter()
                .cloned()
                .zip(record.iter().map(str::to_owned))
                .collect()));
        }
        Ok(Table { rows })
    }
}

fn film_ref(row: &Row) -> Option<FilmRef> {
    Some(FilmRef {
        name: row.get("Name")?,
        year: row.get("Year").and_then(|y| y.parse().ok()),
        uri: row.get("Letterboxd URI"),
    })
}

fn parse_rating(s: Option<String>) -> Option<f64> {
    s?.parse::<f64>().ok().filter(|r| (0.5..=5.0).contains(r))
}

fn diary_row(row: &Row) -> Option<DiaryRow> {
    let film = film_ref(row)?;
    Some(DiaryRow {
        // The link in a diary row is the entry's, not the film's.
        entry_uri: film.uri.clone()?,
        film: FilmRef { uri: None, ..film },
        watched_date: row.get("Watched Date"),
        rating: parse_rating(row.get("Rating")),
        rewatch: row
            .get("Rewatch")
            .is_some_and(|v| v.eq_ignore_ascii_case("yes")),
        tags: row.get("Tags"),
        review: None,
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    /// Builds an in-memory ZIP that looks like a small Letterboxd export.
    pub fn sample_export(prefix: &str) -> Vec<u8> {
        let files: &[(&str, &str)] = &[
            (
                "profile.csv",
                "Date Joined,Username,Given Name\n2020-01-01,film_fan,Sam\n",
            ),
            (
                "watched.csv",
                "Date,Name,Year,Letterboxd URI\n\
                 2024-01-01,Heat,1995,https://boxd.it/aaa\n\
                 2024-01-02,\"Crouching Tiger, Hidden Dragon\",2000,https://boxd.it/bbb\n",
            ),
            (
                "ratings.csv",
                "Date,Name,Year,Letterboxd URI,Rating\n\
                 2024-01-01,Heat,1995,https://boxd.it/aaa,4.5\n\
                 2024-01-02,\"Crouching Tiger, Hidden Dragon\",2000,https://boxd.it/bbb,bogus\n",
            ),
            (
                "likes/films.csv",
                "Date,Name,Year,Letterboxd URI\n2024-01-01,Heat,1995,https://boxd.it/aaa\n",
            ),
            (
                "watchlist.csv",
                "Date,Name,Year,Letterboxd URI\n2024-03-01,Ran,1985,https://boxd.it/ccc\n",
            ),
            (
                "diary.csv",
                "Date,Name,Year,Letterboxd URI,Rating,Rewatch,Tags,Watched Date\n\
                 2024-01-01,Heat,1995,https://boxd.it/e1,4.5,,\"crime, la\",2023-12-31\n\
                 2024-02-01,Heat,1995,https://boxd.it/e2,,Yes,,2024-02-01\n",
            ),
            (
                "reviews.csv",
                "Date,Name,Year,Letterboxd URI,Rating,Rewatch,Review,Tags,Watched Date\n\
                 2024-01-01,Heat,1995,https://boxd.it/e1,4.5,,\"Great.\nThe diner scene!\",,2023-12-31\n\
                 2024-01-05,\"Crouching Tiger, Hidden Dragon\",2000,https://boxd.it/e3,4,,Lovely,,2024-01-05\n",
            ),
            // Must be ignored even though it's also named diary.csv.
            (
                "deleted/diary.csv",
                "Date,Name,Year,Letterboxd URI,Rating,Rewatch,Tags,Watched Date\n2024-01-01,Gone,1999,https://boxd.it/x,1,,,\n",
            ),
        ];
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in files {
            zip.start_file(
                format!("{prefix}{name}"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn parses_a_sample_export() {
        let data = read_zip(Cursor::new(sample_export(""))).unwrap();
        assert_eq!(data.username.as_deref(), Some("film_fan"));
        assert_eq!(data.watched.len(), 2);
        assert_eq!(data.watched[1].name, "Crouching Tiger, Hidden Dragon");
        assert_eq!(data.watched[1].uri.as_deref(), Some("https://boxd.it/bbb"));
        // The unparseable rating is skipped rather than failing the import.
        assert_eq!(data.ratings.len(), 1);
        assert_eq!(data.ratings[0].1, 4.5);
        assert_eq!(data.likes.len(), 1);
        assert_eq!(data.watchlist[0].1.as_deref(), Some("2024-03-01"));

        // Two diary entries plus one review that had no diary entry; deleted/ is ignored.
        assert_eq!(data.diary.len(), 3);
        let first = &data.diary[0];
        assert_eq!(first.entry_uri, "https://boxd.it/e1");
        assert_eq!(
            first.film.uri, None,
            "diary links are entry links, not film links"
        );
        assert_eq!(first.review.as_deref(), Some("Great.\nThe diner scene!"));
        assert_eq!(first.tags.as_deref(), Some("crime, la"));
        assert!(data.diary[1].rewatch);
        assert_eq!(data.diary[1].rating, None);
        assert_eq!(data.diary[2].review.as_deref(), Some("Lovely"));
    }

    #[test]
    fn tolerates_a_top_level_folder() {
        let data = read_zip(Cursor::new(sample_export("letterboxd-film_fan-2024/"))).unwrap();
        assert_eq!(data.watched.len(), 2);
        assert_eq!(data.diary.len(), 3);
    }

    #[test]
    fn rejects_zips_that_are_not_exports() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("hello.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        assert!(read_zip(Cursor::new(bytes)).is_err());
        assert!(read_zip(Cursor::new(b"not a zip".to_vec())).is_err());
    }
}
