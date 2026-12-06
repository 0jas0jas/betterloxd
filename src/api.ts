// Typed wrappers around the Rust commands in src-tauri/src/commands.rs.
import { invoke } from "@tauri-apps/api/core";

export type Provider = "tmdb" | "anthropic";

export interface Settings {
  letterboxdUsername: string | null;
  hasTmdbKey: boolean;
  hasAnthropicKey: boolean;
  keychainError: string | null;
}

export const api = {
  getSettings: () => invoke<Settings>("get_settings"),
  setLetterboxdUsername: (username: string) =>
    invoke<string | null>("set_letterboxd_username", { username }),
  setApiKey: (provider: Provider, key: string) => invoke<void>("set_api_key", { provider, key }),
  testApiKey: (provider: Provider) => invoke<void>("test_api_key", { provider }),
};

// Rust errors arrive as plain strings (see AppError's Serialize impl).
export function errorMessage(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : String(e);
}
