//! Functions the React UI calls with `invoke("name", { ...args })`.

use serde::Serialize;
use tauri::State;

use crate::error::{AppError, AppResult};
use crate::secrets::{self, Provider};
use crate::{AppState, claude, db, tmdb};

const USERNAME_KEY: &str = "letterboxd_username";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    letterboxd_username: Option<String>,
    has_tmdb_key: bool,
    has_anthropic_key: bool,
    /// Set when the OS keychain can't be reached, so the UI can explain why keys won't save.
    keychain_error: Option<String>,
}

/// Keychain calls can block on D-Bus, so run them off the main thread.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::Other(e.to_string()))?
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> AppResult<SettingsView> {
    let letterboxd_username = db::get_setting(&state.db.lock().unwrap(), USERNAME_KEY)?;
    let keys = blocking(|| Ok((secrets::get(Provider::Tmdb)?, secrets::get(Provider::Anthropic)?))).await;
    let (has_tmdb_key, has_anthropic_key, keychain_error) = match keys {
        Ok((t, a)) => (t.is_some(), a.is_some(), None),
        Err(e) => (false, false, Some(e.to_string())),
    };
    Ok(SettingsView { letterboxd_username, has_tmdb_key, has_anthropic_key, keychain_error })
}

fn normalize_username(raw: &str) -> AppResult<Option<String>> {
    // Accept a pasted profile URL as well as a bare username.
    let trimmed = raw.trim().trim_end_matches('/');
    let name = trimmed.rsplit('/').next().unwrap_or("").trim_start_matches('@');
    if name.is_empty() {
        return Ok(None);
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(AppError::Invalid(
            "Letterboxd usernames only contain letters, numbers and underscores.".into(),
        ));
    }
    Ok(Some(name.to_ascii_lowercase()))
}

#[tauri::command]
pub fn set_letterboxd_username(
    state: State<'_, AppState>,
    username: String,
) -> AppResult<Option<String>> {
    let name = normalize_username(&username)?;
    db::set_setting(&state.db.lock().unwrap(), USERNAME_KEY, name.as_deref())?;
    Ok(name)
}

/// Saves a key to the keychain. An empty key removes the saved one.
#[tauri::command]
pub async fn set_api_key(provider: Provider, key: String) -> AppResult<()> {
    let key = key.trim().to_owned();
    blocking(move || {
        if key.is_empty() { secrets::delete(provider) } else { secrets::set(provider, &key) }
    })
    .await
}

/// Makes a free test request with the saved key.
#[tauri::command]
pub async fn test_api_key(state: State<'_, AppState>, provider: Provider) -> AppResult<()> {
    let key = blocking(move || secrets::require(provider)).await?;
    match provider {
        Provider::Tmdb => tmdb::verify_key(&state.http, &key).await,
        Provider::Anthropic => claude::verify_key(&state.http, &key).await,
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_username;

    #[test]
    fn username_accepts_bare_names_and_profile_urls() {
        let n = |s| normalize_username(s).unwrap();
        assert_eq!(n("Dave_99"), Some("dave_99".into()));
        assert_eq!(n("  https://letterboxd.com/dave_99/ "), Some("dave_99".into()));
        assert_eq!(n("@dave"), Some("dave".into()));
        assert_eq!(n("   "), None);
        assert!(normalize_username("bad name!").is_err());
    }
}
