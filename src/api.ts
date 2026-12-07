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
  /** UTC, "YYYY-MM-DD HH:MM:SS" */
  lastRssSync: string | null;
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

export type Shelf = "watched" | "watchlist";
export type SortBy = "recent" | "rating" | "title" | "year";

export interface LibraryFilm {
  id: number;
  name: string;
  year: number | null;
  rating: number | null;
  liked: boolean;
  tmdbId: number | null;
  poster: string | null;
  reviewed: boolean;
}

export interface UnmatchedFilm {
  id: number;
  name: string;
  year: number | null;
  letterboxdUri: string | null;
}

export interface SearchHit {
  tmdbId: number;
  title: string;
  originalTitle: string | null;
  year: number | null;
  overview: string | null;
  posterUrl: string | null;
}

export interface SyncSummary {
  newEntries: number;
  updatedEntries: number;
  newFilms: number;
}

export interface FeatureStat {
  id: number;
  name: string;
  films: number;
  avgRating: number | null;
  score: number;
}

export interface Bucket {
  label: string;
  count: number;
  avgRating: number | null;
}

export interface TasteProfile {
  watched: number;
  rated: number;
  meanRating: number | null;
  hours: number;
  histogram: Bucket[];
  directors: FeatureStat[];
  cast: FeatureStat[];
  genresLoved: FeatureStat[];
  genresCooler: FeatureStat[];
  keywords: FeatureStat[];
  decades: Bucket[];
  loggedByYear: Bucket[];
}

export interface Recommendation {
  tmdbId: number;
  title: string;
  year: number | null;
  runtime: number | null;
  overview: string | null;
  poster: string | null;
  directors: string[];
  genres: string[];
  cast: string[];
  score: number;
  reason: string | null;
  because: string[];
  inWatchlist: boolean;
}

export interface RecsView {
  items: Recommendation[];
  generatedAt: string | null;
  reasonsBy: string | null;
  claudeError: string | null;
}

export interface RecsProgress {
  stage: string;
  done: number;
  total: number;
}

export interface PickRequest {
  maxRuntime: number | null;
  mood: string | null;
  exclude: number[];
}

export interface PickView {
  items: Recommendation[];
  considered: number;
  watchlist: number;
  reasonsBy: string | null;
  claudeError: string | null;
}

export interface Tag {
  id: number;
  name: string;
  score: number | null;
}

export interface Fit {
  kind: string;
  name: string;
  score: number;
}

export interface DiaryEntry {
  watchedDate: string | null;
  rating: number | null;
  rewatch: boolean;
  review: string | null;
  tags: string | null;
}

export interface FilmDetail {
  tmdbId: number;
  title: string;
  originalTitle: string | null;
  year: number | null;
  releaseDate: string | null;
  runtime: number | null;
  overview: string | null;
  poster: string | null;
  posterUrl: string | null;
  backdropUrl: string | null;
  voteAverage: number | null;
  directors: Tag[];
  cast: Tag[];
  genres: Tag[];
  keywords: Tag[];
  history: {
    watched: boolean;
    rating: number | null;
    liked: boolean;
    inWatchlist: boolean;
    letterboxdUri: string | null;
    diary: DiaryEntry[];
  } | null;
  tasteScore: number;
  strengths: Fit[];
  drawbacks: Fit[];
  recommendation: string | null;
}

export const api = {
  getSettings: () => invoke<Settings>("get_settings"),
  setLetterboxdUsername: (username: string) =>
    invoke<string | null>("set_letterboxd_username", { username }),
  setApiKey: (provider: Provider, key: string) =>
    invoke<void>("set_api_key", { provider, key }),
  testApiKey: (provider: Provider) =>
    invoke<void>("test_api_key", { provider }),
  setClaudeProvider: (provider: ClaudeProvider) =>
    invoke<void>("set_claude_provider", { provider }),
  testClaude: (provider: ClaudeProvider) =>
    invoke<void>("test_claude", { provider }),
  importExport: (path: string) =>
    invoke<LibrarySummary>("import_export", { path }),
  librarySummary: () => invoke<LibrarySummary>("library_summary"),
  matchFilms: () => invoke<MatchProgress>("match_films"),
  matchCounts: () => invoke<MatchCounts>("match_counts"),
  listLibrary: (shelf: Shelf, sort: SortBy) =>
    invoke<LibraryFilm[]>("list_library", { shelf, sort }),
  listUnmatched: () => invoke<UnmatchedFilm[]>("list_unmatched"),
  searchTmdb: (query: string, year: number | null) =>
    invoke<SearchHit[]>("search_tmdb", { query, year }),
  matchFilm: (filmId: number, tmdbId: number) =>
    invoke<void>("match_film", { filmId, tmdbId }),
  syncRss: () => invoke<SyncSummary>("sync_rss"),
  tasteProfile: () => invoke<TasteProfile>("taste_profile"),
  recommendations: () => invoke<RecsView>("get_recommendations"),
  refreshRecommendations: () => invoke<RecsView>("refresh_recommendations"),
  filmDetail: (tmdbId: number) => invoke<FilmDetail>("film_detail", { tmdbId }),
  pickFromWatchlist: (request: PickRequest) =>
    invoke<PickView>("pick_from_watchlist", { request }),
  dismissRecommendation: (tmdbId: number) =>
    invoke<void>("dismiss_recommendation", { tmdbId }),
};

// Rust errors arrive as plain strings (see AppError's Serialize impl).
export function errorMessage(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : String(e);
}
