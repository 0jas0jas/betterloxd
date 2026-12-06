//! API keys are stored in the OS keychain (Secret Service on Linux, Keychain on macOS,
//! Credential Manager on Windows), never in the SQLite file or sent back to the UI.

use serde::Deserialize;

use crate::error::{AppError, AppResult};

const SERVICE: &str = "betterloxd";

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Tmdb,
    Anthropic,
}

impl Provider {
    fn account(self) -> &'static str {
        match self {
            Provider::Tmdb => "tmdb_api_key",
            Provider::Anthropic => "anthropic_api_key",
        }
    }
}

fn entry(provider: Provider) -> AppResult<keyring::Entry> {
    Ok(keyring::Entry::new(SERVICE, provider.account())?)
}

pub fn get(provider: Provider) -> AppResult<Option<String>> {
    match entry(provider)?.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn require(provider: Provider) -> AppResult<String> {
    get(provider)?.ok_or_else(|| {
        AppError::Invalid(match provider {
            Provider::Tmdb => "No TMDB key saved yet. Add one in Settings.".into(),
            Provider::Anthropic => "No Anthropic key saved yet. Add one in Settings.".into(),
        })
    })
}

pub fn set(provider: Provider, key: &str) -> AppResult<()> {
    Ok(entry(provider)?.set_password(key)?)
}

pub fn delete(provider: Provider) -> AppResult<()> {
    match entry(provider)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.into()),
    }
}
