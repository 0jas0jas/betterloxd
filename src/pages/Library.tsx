import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { convertFileSrc } from "@tauri-apps/api/core";
import { Link } from "react-router";

import {
  api,
  errorMessage,
  type LibraryFilm,
  type Shelf,
  type SortBy,
} from "../api";
import styles from "./Library.module.css";

const SHELVES: { value: Shelf; label: string }[] = [
  { value: "watched", label: "Watched" },
  { value: "watchlist", label: "Watchlist" },
];

const SORTS: { value: SortBy; label: string }[] = [
  { value: "recent", label: "Recently added" },
  { value: "rating", label: "Your rating" },
  { value: "title", label: "Title" },
  { value: "year", label: "Release year" },
];

export default function Library() {
  const [shelf, setShelf] = useState<Shelf>("watched");
  const [sort, setSort] = useState<SortBy>("recent");
  const films = useQuery({
    queryKey: ["library", shelf, sort],
    queryFn: () => api.listLibrary(shelf, sort),
  });

  return (
    <div className={styles.page}>
      <header className={styles.header}>
        <h1>Library</h1>
        <div className={styles.controls}>
          <div className={styles.tabs} role="tablist" aria-label="Shelf">
            {SHELVES.map((s) => (
              <button
                key={s.value}
                type="button"
                role="tab"
                aria-selected={shelf === s.value}
                className={shelf === s.value ? styles.tabOn : styles.tab}
                onClick={() => setShelf(s.value)}
              >
                {s.label}
              </button>
            ))}
          </div>
          <label className={styles.sort}>
            Sort by
            <select
              value={sort}
              onChange={(e) => setSort(e.target.value as SortBy)}
            >
              {SORTS.map((s) => (
                <option key={s.value} value={s.value}>
                  {s.label}
                </option>
              ))}
            </select>
          </label>
        </div>
      </header>

      {films.isError && (
        <p className={styles.error}>{errorMessage(films.error)}</p>
      )}
      {films.data && films.data.length === 0 && (
        <p className={styles.muted}>
          Nothing here yet.{" "}
          <Link to="/import">Import your Letterboxd export</Link> to fill your
          library.
        </p>
      )}
      {films.data && films.data.length > 0 && (
        <>
          <p className={styles.muted}>
            {films.data.length.toLocaleString()} films
          </p>
          <ul className={styles.grid}>
            {films.data.map((film) => (
              <FilmCard key={film.id} film={film} />
            ))}
          </ul>
        </>
      )}
    </div>
  );
}

function FilmCard({ film }: { film: LibraryFilm }) {
  const title = film.year ? `${film.name} (${film.year})` : film.name;
  return (
    <li className={styles.card} title={title}>
      <FilmLink tmdbId={film.tmdbId}>
        <div className={styles.poster}>
          {film.poster ? (
            <img src={convertFileSrc(film.poster)} alt="" loading="lazy" />
          ) : (
            <span className={styles.placeholder}>{film.name}</span>
          )}
        </div>
        <div className={styles.meta}>
          <span className={styles.name}>{film.name}</span>
          <span className={styles.icons}>
            {film.rating != null && <Stars rating={film.rating} />}
            {film.liked && (
              <span className={styles.heart} aria-label="Liked">
                ♥
              </span>
            )}
            {film.reviewed && (
              <span
                className={styles.review}
                aria-label="Reviewed"
                title="Reviewed"
              >
                ≡
              </span>
            )}
          </span>
        </div>
      </FilmLink>
    </li>
  );
}

/** Links to the film page when the film is matched to TMDB; otherwise renders as is. */
function FilmLink({
  tmdbId,
  children,
}: {
  tmdbId: number | null;
  children: React.ReactNode;
}) {
  if (tmdbId == null) return <>{children}</>;
  return (
    <Link to={`/film/${tmdbId}`} className={styles.link}>
      {children}
    </Link>
  );
}

function Stars({ rating }: { rating: number }) {
  const full = Math.floor(rating);
  const half = rating - full >= 0.5;
  return (
    <span className={styles.stars} aria-label={`Rated ${rating} out of 5`}>
      {"★".repeat(full)}
      {half && "½"}
    </span>
  );
}
