# Betterloxd

A local desktop app that learns your taste from your Letterboxd history and recommends what to
watch next. Your data stays on your computer; Letterboxd is only ever read from, never written to.

Built with [Tauri 2](https://tauri.app) (Rust backend) and React + TypeScript + Vite (UI).

## Requirements

- Rust (stable) and Node.js
- Linux: WebKitGTK 4.1 and a Secret Service keychain (GNOME Keyring or KWallet), see
  [Tauri prerequisites](https://tauri.app/start/prerequisites/)
- A free [TMDB API key](https://www.themoviedb.org/settings/api)
- Optional: an Anthropic API key, for Claude-written recommendation reasons

## Develop

```bash
npm install
npm run tauri dev      # run the app with hot reload
```

```bash
cd src-tauri && cargo test   # backend tests
```

```bash
npm run tauri build    # installable bundles in src-tauri/target/release/bundle/
```

## Layout

```
src/                      React UI (pages/, api.ts wraps the Rust commands)
src-tauri/src/
  lib.rs                  app setup, shared state, command registration
  commands.rs             functions the UI calls via invoke()
  db.rs                   SQLite connection + migrations (migrations/*.sql)
  secrets.rs              API keys in the OS keychain
  tmdb.rs, claude.rs      HTTP clients
```

App data (the SQLite database and, later, cached posters) lives in the OS app-data folder,
e.g. `~/.local/share/com.betterloxd.app` on Linux.

## Roadmap

1. ~~Scaffold, database, Settings~~
2. ~~Import the Letterboxd export ZIP and match films to TMDB~~
3. ~~Sync new diary entries from the Letterboxd RSS feed~~
4. ~~Taste profile page~~
5. ~~"For You" feed: local scoring, then Claude picks and explains~~
6. ~~Watchlist picker~~

---

This product uses the TMDB API but is not endorsed or certified by TMDB. Betterloxd is not
affiliated with Letterboxd.
