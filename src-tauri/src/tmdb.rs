//! TMDB v3 API client: search, movie details and poster downloads.

use std::path::Path;
use std::time::Duration;

use reqwest::{Client, RequestBuilder, StatusCode};
use serde::Deserialize;

use crate::error::{AppError, AppResult};

const BASE: &str = "https://api.themoviedb.org/3";
const IMAGE_BASE: &str = "https://image.tmdb.org/t/p";
/// Poster width to cache. w342 looks sharp in a grid and is ~30 KB per film.
pub const POSTER_SIZE: &str = "w342";

/// TMDB issues two kinds of credential: a short v3 "API key" (sent as a query param)
/// and a long v4 "read access token" (a JWT, sent as a bearer token). Accept either.
fn authed(req: RequestBuilder, key: &str) -> RequestBuilder {
    if key.starts_with("eyJ") {
        req.bearer_auth(key)
    } else {
        req.query(&[("api_key", key)])
    }
}

pub fn get(http: &Client, key: &str, path: &str) -> RequestBuilder {
    authed(http.get(format!("{BASE}{path}")), key)
}

/// Sends a request, retrying a few times if TMDB says we're going too fast.
async fn send_json<T: for<'de> Deserialize<'de>>(req: RequestBuilder) -> AppResult<T> {
    for attempt in 0..4u64 {
        let res = req
            .try_clone()
            .expect("GET requests are cloneable")
            .send()
            .await?;
        match res.status() {
            s if s.is_success() => return Ok(res.json().await?),
            StatusCode::TOO_MANY_REQUESTS => {
                tokio::time::sleep(Duration::from_millis(500 * (attempt + 1))).await;
            }
            StatusCode::UNAUTHORIZED => {
                return Err(AppError::Invalid(
                    "TMDB rejected the API key. Check it in Settings.".into(),
                ));
            }
            s => return Err(AppError::Other(format!("TMDB returned HTTP {s}."))),
        }
    }
    Err(AppError::Other(
        "TMDB kept rate-limiting requests. Try again in a minute.".into(),
    ))
}

/// Checks the key against TMDB's authentication endpoint.
pub async fn verify_key(http: &Client, key: &str) -> AppResult<()> {
    let res = get(http, key, "/authentication").send().await?;
    match res.status() {
        s if s.is_success() => Ok(()),
        StatusCode::UNAUTHORIZED => Err(AppError::Invalid("TMDB rejected this key.".into())),
        s => Err(AppError::Other(format!("TMDB returned HTTP {s}."))),
    }
}

// ---------- Search ----------

#[derive(Debug, Clone, Deserialize)]
pub struct SearchResult {
    pub id: i64,
    pub title: String,
    #[serde(default)]
    pub original_title: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
}

impl SearchResult {
    pub fn year(&self) -> Option<i64> {
        self.release_date.as_deref()?.get(..4)?.parse().ok()
    }
}

#[derive(Deserialize)]
struct SearchPage {
    results: Vec<SearchResult>,
}

async fn search(
    http: &Client,
    key: &str,
    query: &str,
    year_param: Option<(&str, i64)>,
) -> AppResult<Vec<SearchResult>> {
    let mut req =
        get(http, key, "/search/movie").query(&[("query", query), ("include_adult", "false")]);
    if let Some((param, year)) = year_param {
        req = req.query(&[(param, year.to_string())]);
    }
    Ok(send_json::<SearchPage>(req).await?.results)
}

/// A search typed by the user. The year (if given) matches any release year, not just the first.
pub async fn search_movies(
    http: &Client,
    key: &str,
    query: &str,
    year: Option<i64>,
) -> AppResult<Vec<SearchResult>> {
    search(http, key, query, year.map(|y| ("year", y))).await
}

pub fn image_url(size: &str, path: &str) -> String {
    format!("{IMAGE_BASE}/{size}{path}")
}

/// Finds the TMDB movie for a Letterboxd film name + year, or None if nothing fits.
/// Letterboxd's year is the film's first release year, which is TMDB's primary release year.
pub async fn find_movie(
    http: &Client,
    key: &str,
    name: &str,
    year: Option<i64>,
) -> AppResult<Option<SearchResult>> {
    let Some(year) = year else {
        return Ok(pick(name, None, search(http, key, name, None).await?));
    };
    let exact = search(http, key, name, Some(("primary_release_year", year))).await?;
    if let Some(hit) = pick(name, Some(year), exact) {
        return Ok(Some(hit));
    }
    // Release years can differ between sites (festival premiere vs. theatrical release).
    let loose = search(http, key, name, None).await?;
    Ok(pick(name, Some(year), loose))
}

/// Chooses the best search result: same title and year first, then same year, then
/// (when the year is up to two off) a same-title result.
fn pick(name: &str, year: Option<i64>, results: Vec<SearchResult>) -> Option<SearchResult> {
    let want = normalize(name);
    let title_matches = |r: &SearchResult| {
        normalize(&r.title) == want
            || r.original_title
                .as_deref()
                .is_some_and(|t| normalize(t) == want)
    };
    let Some(year) = year else {
        return results
            .iter()
            .find(|r| title_matches(r))
            .or(results.first())
            .cloned();
    };
    let same_year = |r: &SearchResult| r.year() == Some(year);
    let near_year = |r: &SearchResult| r.year().is_some_and(|y| (y - year).abs() <= 2);
    results
        .iter()
        .find(|r| same_year(r) && title_matches(r))
        .or_else(|| results.iter().find(|r| same_year(r)))
        .or_else(|| results.iter().find(|r| near_year(r) && title_matches(r)))
        .cloned()
}

/// Lowercase letters and digits only, so "Crouching Tiger, Hidden Dragon" == "crouching tiger hidden dragon".
fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

// ---------- Details ----------

#[derive(Debug, Deserialize)]
pub struct MovieDetails {
    pub id: i64,
    pub title: String,
    pub original_title: Option<String>,
    pub release_date: Option<String>,
    pub runtime: Option<i64>,
    pub overview: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub vote_average: Option<f64>,
    pub popularity: Option<f64>,
    #[serde(default)]
    pub genres: Vec<Named>,
    #[serde(default)]
    pub credits: Credits,
    #[serde(default)]
    pub keywords: Keywords,
}

#[derive(Debug, Deserialize)]
pub struct Named {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct Credits {
    #[serde(default)]
    pub cast: Vec<CastMember>,
    #[serde(default)]
    pub crew: Vec<CrewMember>,
}

#[derive(Debug, Deserialize)]
pub struct CastMember {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub order: i64,
}

#[derive(Debug, Deserialize)]
pub struct CrewMember {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub job: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct Keywords {
    #[serde(default)]
    pub keywords: Vec<Named>,
}

pub async fn movie_details(http: &Client, key: &str, id: i64) -> AppResult<MovieDetails> {
    let req = get(http, key, &format!("/movie/{id}"))
        .query(&[("append_to_response", "credits,keywords")]);
    send_json(req).await
}

// ---------- Lists (recommendations, discover) ----------

/// A film as it appears in TMDB's list endpoints: enough to pre-score it before
/// fetching full details.
#[derive(Debug, Clone, Deserialize)]
pub struct ListMovie {
    pub id: i64,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub genre_ids: Vec<i64>,
    #[serde(default)]
    pub vote_average: f64,
    #[serde(default)]
    pub vote_count: i64,
    #[serde(default)]
    pub adult: bool,
}

#[derive(Deserialize)]
struct ListPage {
    results: Vec<ListMovie>,
}

/// TMDB's "if you liked this, try…" list for one film (first page, about 20 films).
pub async fn recommendations(http: &Client, key: &str, id: i64) -> AppResult<Vec<ListMovie>> {
    let req = get(http, key, &format!("/movie/{id}/recommendations"));
    Ok(send_json::<ListPage>(req).await?.results)
}

/// The best-known films a person worked on as crew (for directors, the films they directed
/// plus a few they wrote or produced; details later say which).
pub async fn discover_by_crew(
    http: &Client,
    key: &str,
    person_id: i64,
) -> AppResult<Vec<ListMovie>> {
    let req = get(http, key, "/discover/movie").query(&[
        ("with_crew", person_id.to_string().as_str()),
        ("sort_by", "vote_count.desc"),
        ("include_adult", "false"),
    ]);
    Ok(send_json::<ListPage>(req).await?.results)
}

/// Downloads a poster to `dest` unless it's already there.
pub async fn download_poster(http: &Client, poster_path: &str, dest: &Path) -> AppResult<()> {
    if dest.exists() {
        return Ok(());
    }
    let res = http
        .get(format!("{IMAGE_BASE}/{POSTER_SIZE}{poster_path}"))
        .send()
        .await?;
    if !res.status().is_success() {
        return Err(AppError::Other(format!(
            "Poster download failed: HTTP {}",
            res.status()
        )));
    }
    let bytes = res.bytes().await?;
    // Write to a temp name first so a half-written file is never mistaken for a poster.
    let tmp = dest.with_extension("part");
    std::fs::write(&tmp, &bytes).map_err(|e| AppError::Other(e.to_string()))?;
    std::fs::rename(&tmp, dest).map_err(|e| AppError::Other(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: i64, title: &str, date: &str) -> SearchResult {
        SearchResult {
            id,
            title: title.into(),
            original_title: None,
            release_date: Some(date.into()),
            poster_path: None,
            overview: None,
        }
    }

    #[test]
    fn prefers_same_title_and_year() {
        let results = vec![r(1, "Heat", "1986-01-01"), r(2, "Heat", "1995-12-15")];
        assert_eq!(pick("Heat", Some(1995), results).unwrap().id, 2);
    }

    #[test]
    fn ignores_punctuation_and_case() {
        let results = vec![
            r(1, "Hidden Dragon", "2000-05-01"),
            r(2, "Crouching Tiger, Hidden Dragon", "2000-07-06"),
        ];
        assert_eq!(
            pick("crouching tiger hidden dragon", Some(2000), results)
                .unwrap()
                .id,
            2
        );
    }

    #[test]
    fn matches_original_title() {
        let mut film = r(7, "Spirited Away", "2001-07-20");
        film.original_title = Some("千と千尋の神隠し".into());
        assert_eq!(
            pick("千と千尋の神隠し", Some(2001), vec![film]).unwrap().id,
            7
        );
    }

    #[test]
    fn accepts_nearby_year_only_with_same_title() {
        let results = vec![
            r(1, "Other Film", "2019-01-01"),
            r(2, "Parasite", "2019-05-30"),
        ];
        assert_eq!(pick("Parasite", Some(2020), results.clone()).unwrap().id, 2);
        assert!(pick("Something Else", Some(2020), results.clone()).is_none());
        // Festival premiere two years before release.
        assert_eq!(pick("Parasite", Some(2017), results.clone()).unwrap().id, 2);
        assert!(pick("Parasite", Some(2016), results).is_none());
    }

    #[test]
    fn no_year_takes_title_match_then_first() {
        let results = vec![r(1, "A", "2000-01-01"), r(2, "B", "2001-01-01")];
        assert_eq!(pick("b", None, results.clone()).unwrap().id, 2);
        assert_eq!(pick("zzz", None, results).unwrap().id, 1);
    }
}
