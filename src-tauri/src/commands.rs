//! Functions the React UI calls with `invoke("name", { ...args })`.

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::claude::{self, ProviderChoice};
use crate::error::{AppError, AppResult};
use crate::film::{self, FilmDetail};
use crate::import::{self, ImportSummary};
use crate::library::{self, LibraryFilm, Shelf, SortBy};
use crate::matcher::{self, MatchCounts, MatchProgress, UnmatchedFilm};
use crate::recommend::{self, RecsView};
use crate::rss_sync::{self, SyncSummary};
use crate::secrets::{self, Provider};
use crate::taste::{self, TasteProfile};
use crate::watchlist::{self, PickRequest, PickView};
use crate::{AppState, db, tmdb};

const USERNAME_KEY: &str = "letterboxd_username";
const CLAUDE_PROVIDER_KEY: &str = "claude_provider";
const RSS_LAST_SYNC_KEY: &str = "rss_last_sync";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    letterboxd_username: Option<String>,
    has_tmdb_key: bool,
    has_anthropic_key: bool,
    /// The Claude option in use: the saved choice, or a sensible default if none was saved.
    claude_provider: ProviderChoice,
    /// Where Claude Code was found, if it's installed.
    claude_cli_path: Option<String>,
    /// When the Letterboxd RSS feed was last synced (UTC, "YYYY-MM-DD HH:MM:SS").
    last_rss_sync: Option<String>,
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
    let (letterboxd_username, saved_provider, last_rss_sync) = {
        let conn = state.db.lock().unwrap();
        (
            db::get_setting(&conn, USERNAME_KEY)?,
            db::get_setting(&conn, CLAUDE_PROVIDER_KEY)?,
            db::get_setting(&conn, RSS_LAST_SYNC_KEY)?,
        )
    };
    let keys = blocking(|| {
        Ok((
            secrets::get(Provider::Tmdb)?,
            secrets::get(Provider::Anthropic)?,
        ))
    })
    .await;
    let (has_tmdb_key, has_anthropic_key, keychain_error) = match keys {
        Ok((t, a)) => (t.is_some(), a.is_some(), None),
        Err(e) => (false, false, Some(e.to_string())),
    };
    let cli = claude::find_cli();
    let claude_provider = saved_provider
        .as_deref()
        .and_then(ProviderChoice::parse)
        .unwrap_or_else(|| default_provider(cli.is_some(), has_anthropic_key));
    Ok(SettingsView {
        letterboxd_username,
        has_tmdb_key,
        has_anthropic_key,
        claude_provider,
        claude_cli_path: cli.map(|p| p.display().to_string()),
        last_rss_sync,
        keychain_error,
    })
}

/// The Claude option in use: the saved choice, or the default if none was saved.
async fn current_provider(state: &AppState) -> AppResult<ProviderChoice> {
    let saved = db::get_setting(&state.db.lock().unwrap(), CLAUDE_PROVIDER_KEY)?;
    if let Some(choice) = saved.as_deref().and_then(ProviderChoice::parse) {
        return Ok(choice);
    }
    let has_key = blocking(|| secrets::get(Provider::Anthropic))
        .await
        .is_ok_and(|k| k.is_some());
    Ok(default_provider(claude::find_cli().is_some(), has_key))
}

/// Until the user picks, prefer Claude Code (no key or billing), then a saved API key.
fn default_provider(has_cli: bool, has_api_key: bool) -> ProviderChoice {
    if has_cli {
        ProviderChoice::Cli
    } else if has_api_key {
        ProviderChoice::Api
    } else {
        ProviderChoice::Off
    }
}

#[tauri::command]
pub fn set_claude_provider(state: State<'_, AppState>, provider: ProviderChoice) -> AppResult<()> {
    db::set_setting(
        &state.db.lock().unwrap(),
        CLAUDE_PROVIDER_KEY,
        Some(provider.as_str()),
    )
}

/// Sends one tiny real request through the chosen option, so a pass means
/// recommendations will work. For Claude Code it checks the sign-in first.
#[tauri::command]
pub async fn test_claude(state: State<'_, AppState>, provider: ProviderChoice) -> AppResult<()> {
    let schema = serde_json::json!({
        "type": "object",
        "properties": { "ok": { "type": "boolean" } },
        "required": ["ok"],
        "additionalProperties": false,
    });
    let system = "You are a connection check. Answer only with the requested JSON.";
    let prompt = "Reply with ok set to true.";

    let Some(configured) = claude::configure(provider).await? else {
        return Ok(());
    };
    let backend = configured.backend(&state.http, &state.data_dir);
    let answer = claude::complete_json(backend, system, prompt, &schema).await?;
    if answer["ok"] == true {
        Ok(())
    } else {
        Err(AppError::Other(
            "Claude answered, but not as expected.".into(),
        ))
    }
}

/// Imports a Letterboxd export ZIP from disk. Safe to run again with a newer export.
#[tauri::command]
pub async fn import_export(state: State<'_, AppState>, path: String) -> AppResult<ImportSummary> {
    let data = blocking(move || {
        let file = std::fs::File::open(&path)
            .map_err(|e| AppError::Invalid(format!("Couldn't open {path}: {e}")))?;
        import::export::read_zip(std::io::BufReader::new(file))
    })
    .await?;

    let mut conn = state.db.lock().unwrap();
    let summary = import::apply(&mut conn, &data)?;
    // Fill in the username from the export's profile if it wasn't set yet.
    if db::get_setting(&conn, USERNAME_KEY)?.is_none()
        && let Some(Ok(Some(name))) = data.username.as_deref().map(normalize_username)
    {
        db::set_setting(&conn, USERNAME_KEY, Some(&name))?;
    }
    Ok(summary)
}

#[tauri::command]
pub fn library_summary(state: State<'_, AppState>) -> AppResult<ImportSummary> {
    import::summarize(&state.db.lock().unwrap())
}

/// Matches every not-yet-matched film to TMDB. Progress arrives as `match-progress` events.
#[tauri::command]
pub async fn match_films(app: AppHandle) -> AppResult<MatchProgress> {
    matcher::run(app).await
}

#[tauri::command]
pub fn match_counts(state: State<'_, AppState>) -> AppResult<MatchCounts> {
    matcher::counts(&state.db.lock().unwrap())
}

#[tauri::command]
pub fn list_library(
    state: State<'_, AppState>,
    shelf: Shelf,
    sort: SortBy,
) -> AppResult<Vec<LibraryFilm>> {
    library::list(&state.db.lock().unwrap(), &state.data_dir, shelf, sort)
}

#[tauri::command]
pub fn list_unmatched(state: State<'_, AppState>) -> AppResult<Vec<UnmatchedFilm>> {
    matcher::list_unmatched(&state.db.lock().unwrap())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    tmdb_id: i64,
    title: String,
    original_title: Option<String>,
    year: Option<i64>,
    overview: Option<String>,
    /// Small remote thumbnail; only search results load images from the network.
    poster_url: Option<String>,
}

#[tauri::command]
pub async fn search_tmdb(
    state: State<'_, AppState>,
    query: String,
    year: Option<i64>,
) -> AppResult<Vec<SearchHit>> {
    let query = query.trim().to_owned();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let key = blocking(|| secrets::require(Provider::Tmdb)).await?;
    let results = tmdb::search_movies(&state.http, &key, &query, year).await?;
    Ok(results
        .into_iter()
        .take(12)
        .map(|r| SearchHit {
            tmdb_id: r.id,
            year: r.year(),
            original_title: r.original_title.filter(|t| *t != r.title),
            poster_url: r.poster_path.as_deref().map(|p| tmdb::image_url("w154", p)),
            title: r.title,
            overview: r.overview.filter(|o| !o.is_empty()),
        })
        .collect())
}

#[tauri::command]
pub async fn match_film(state: State<'_, AppState>, film_id: i64, tmdb_id: i64) -> AppResult<()> {
    matcher::match_manually(&state, film_id, tmdb_id).await
}

/// Pulls new diary entries and reviews from the user's public Letterboxd RSS feed.
/// Films it adds still need TMDB details; run match_films afterwards.
#[tauri::command]
pub async fn sync_rss(state: State<'_, AppState>) -> AppResult<SyncSummary> {
    let username = db::get_setting(&state.db.lock().unwrap(), USERNAME_KEY)?.ok_or_else(|| {
        AppError::Invalid("Set your Letterboxd username in Settings first.".into())
    })?;
    let xml = rss_sync::fetch(&state.http, &username).await?;
    let entries = rss_sync::parse(&xml)?;
    let mut conn = state.db.lock().unwrap();
    let summary = rss_sync::apply(&mut conn, &entries)?;
    let now: String = conn.query_row("SELECT datetime('now')", [], |r| r.get(0))?;
    db::set_setting(&conn, RSS_LAST_SYNC_KEY, Some(&now))?;
    Ok(summary)
}

#[tauri::command]
pub fn taste_profile(state: State<'_, AppState>) -> AppResult<TasteProfile> {
    taste::profile(&state.db.lock().unwrap())
}

#[tauri::command]
pub fn get_recommendations(state: State<'_, AppState>) -> AppResult<RecsView> {
    recommend::load(&state.db.lock().unwrap(), &state.data_dir)
}

/// Rebuilds the For You feed. Progress arrives as `recs-progress` events.
#[tauri::command]
pub async fn refresh_recommendations(app: AppHandle) -> AppResult<RecsView> {
    let state = app.state::<AppState>();
    let provider = current_provider(&state).await?;
    recommend::refresh(&app, provider).await
}

#[tauri::command]
pub fn dismiss_recommendation(state: State<'_, AppState>, tmdb_id: i64) -> AppResult<()> {
    recommend::dismiss(&state.db.lock().unwrap(), tmdb_id)
}

#[tauri::command]
pub fn film_detail(state: State<'_, AppState>, tmdb_id: i64) -> AppResult<FilmDetail> {
    film::detail(&state.db.lock().unwrap(), &state.data_dir, tmdb_id)
}

/// Picks a few films from the watchlist for tonight.
#[tauri::command]
pub async fn pick_from_watchlist(
    state: State<'_, AppState>,
    request: PickRequest,
) -> AppResult<PickView> {
    let provider = current_provider(&state).await?;
    // As with the feed, a Claude problem falls back to taste scores instead of failing.
    let (configured, setup_error) = match claude::configure(provider).await {
        Ok(c) => (c, None),
        Err(e) => (None, Some(e.to_string())),
    };
    watchlist::pick(
        &state.http,
        &state.db,
        &state.data_dir,
        configured.as_ref(),
        setup_error,
        request,
    )
    .await
}

fn normalize_username(raw: &str) -> AppResult<Option<String>> {
    // Accept a pasted profile URL as well as a bare username.
    let trimmed = raw.trim().trim_end_matches('/');
    let name = trimmed
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim_start_matches('@');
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
        if key.is_empty() {
            secrets::delete(provider)
        } else {
            secrets::set(provider, &key)
        }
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
    use super::{ProviderChoice, default_provider, normalize_username};

    #[test]
    fn default_provider_prefers_claude_code_then_api_key() {
        assert_eq!(default_provider(true, true), ProviderChoice::Cli);
        assert_eq!(default_provider(false, true), ProviderChoice::Api);
        assert_eq!(default_provider(false, false), ProviderChoice::Off);
    }

    #[test]
    fn username_accepts_bare_names_and_profile_urls() {
        let n = |s| normalize_username(s).unwrap();
        assert_eq!(n("Dave_99"), Some("dave_99".into()));
        assert_eq!(
            n("  https://letterboxd.com/dave_99/ "),
            Some("dave_99".into())
        );
        assert_eq!(n("@dave"), Some("dave".into()));
        assert_eq!(n("   "), None);
        assert!(normalize_username("bad name!").is_err());
    }
}
