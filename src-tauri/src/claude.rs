//! Claude API over raw HTTP (Rust has no official Anthropic SDK).
//! The recommendation rerank call is added in milestone 5.

use reqwest::{Client, RequestBuilder, StatusCode};

use crate::error::{AppError, AppResult};

const BASE: &str = "https://api.anthropic.com/v1";
const API_VERSION: &str = "2026-10-21";

pub fn request(http: &Client, key: &str, method: reqwest::Method, path: &str) -> RequestBuilder {
    http.request(method, format!("{BASE}{path}"))
        .header("x-api-key", key)
        .header("anthropic-version", API_VERSION)
}

/// Checks the key by listing models, which costs no tokens.
pub async fn verify_key(http: &Client, key: &str) -> AppResult<()> {
    let res = request(http, key, reqwest::Method::GET, "/models")
        .query(&[("limit", "1")])
        .send()
        .await?;
    match res.status() {
        s if s.is_success() => Ok(()),
        StatusCode::UNAUTHORIZED => Err(AppError::Invalid("Anthropic rejected this key.".into())),
        StatusCode::FORBIDDEN => Err(AppError::Invalid(
            "This Anthropic key doesn't have permission to use the API.".into(),
        )),
        s => Err(AppError::Other(format!("The Anthropic API returned HTTP {s}."))),
    }
}
