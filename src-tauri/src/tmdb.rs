//! TMDB v3 API client. Search, details and recommendations are added in later milestones.

use reqwest::{Client, RequestBuilder, StatusCode};

use crate::error::{AppError, AppResult};

const BASE: &str = "https://api.themoviedb.org/3";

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

/// Checks the key against TMDB's authentication endpoint.
pub async fn verify_key(http: &Client, key: &str) -> AppResult<()> {
    let res = get(http, key, "/authentication").send().await?;
    match res.status() {
        s if s.is_success() => Ok(()),
        StatusCode::UNAUTHORIZED => Err(AppError::Invalid("TMDB rejected this key.".into())),
        s => Err(AppError::Other(format!("TMDB returned HTTP {s}."))),
    }
}
