// Typed wrappers around the Rust commands in src-tauri/src/commands.rs.
import { invoke } from "@tauri-apps/api/core";

export type Provider = "tmdb" | "anthropic";
export type ClaudeProvider = "cli" | "api" | "off";

export interface Settings {
  letterboxdUsername: string | null;
  hasTmdbKey: boolean;
  hasAnthropicKey: boolean;
  claudeProvider: ClaudeProvider;
  claudeCliPath: string | null;
  keychainError: string | null;
}

export interface LibrarySummary {
  films: number;
  watched: number;
  rated: number;
  liked: number;
  watchlist: number;
  diaryEntries: number;
  reviews: number;
}

export interface MatchProgress {
  done: number;
  total: number;
  matched: number;
  unmatched: number;
  failed: number;
}

export interface MatchCounts {
  pending: number;
  matched: number;
  unmatched: number;
}

export const api = {
  getSettings: () => invoke<Settings>("get_settings"),
  setLetterboxdUsername: (username: string) =>
    invoke<string | null>("set_letterboxd_username", { username }),
  setApiKey: (provider: Provider, key: string) => invoke<void>("set_api_key", { provider, key }),
  testApiKey: (provider: Provider) => invoke<void>("test_api_key", { provider }),
  setClaudeProvider: (provider: ClaudeProvider) =>
    invoke<void>("set_claude_provider", { provider }),
  testClaude: (provider: ClaudeProvider) => invoke<void>("test_claude", { provider }),
  importExport: (path: string) => invoke<LibrarySummary>("import_export", { path }),
  librarySummary: () => invoke<LibrarySummary>("library_summary"),
  matchFilms: () => invoke<MatchProgress>("match_films"),
  matchCounts: () => invoke<MatchCounts>("match_counts"),
};

// Rust errors arrive as plain strings (see AppError's Serialize impl).
export function errorMessage(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : String(e);
}
