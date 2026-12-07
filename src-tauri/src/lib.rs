mod claude;
mod commands;
mod db;
mod error;
mod film;
mod import;
mod library;
mod matcher;
mod recommend;
mod rss_sync;
mod secrets;
mod taste;
mod tmdb;
mod watchlist;

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use tauri::Manager;

pub struct AppState {
    pub db: Mutex<rusqlite::Connection>,
    pub http: reqwest::Client,
    /// The app's data folder; also the working directory for Claude Code calls.
    pub data_dir: PathBuf,
    /// True while a TMDB matching run is in progress, so two can't overlap.
    pub matching: AtomicBool,
    /// True while the For You feed is being rebuilt.
    pub recommending: AtomicBool,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            // ~/.local/share/com.betterloxd.app on Linux
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let conn = db::open(&data_dir.join("betterloxd.sqlite3"))?;
            let http = reqwest::Client::builder()
                .user_agent(concat!("Betterloxd/", env!("CARGO_PKG_VERSION")))
                .build()?;
            app.manage(AppState {
                db: Mutex::new(conn),
                http,
                data_dir,
                matching: AtomicBool::new(false),
                recommending: AtomicBool::new(false),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::set_letterboxd_username,
            commands::set_api_key,
            commands::test_api_key,
            commands::set_claude_provider,
            commands::test_claude,
            commands::import_export,
            commands::library_summary,
            commands::match_films,
            commands::match_counts,
            commands::list_library,
            commands::list_unmatched,
            commands::search_tmdb,
            commands::match_film,
            commands::sync_rss,
            commands::taste_profile,
            commands::get_recommendations,
            commands::refresh_recommendations,
            commands::dismiss_recommendation,
            commands::pick_from_watchlist,
            commands::film_detail,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
