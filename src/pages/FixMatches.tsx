import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Link } from "react-router";

import { api, errorMessage, type SearchHit, type UnmatchedFilm } from "../api";
import styles from "./FixMatches.module.css";

export default function FixMatches() {
  const unmatched = useQuery({ queryKey: ["unmatched"], queryFn: api.listUnmatched });
  const [selectedId, setSelectedId] = useState<number | null>(null);

  const films = unmatched.data ?? [];
  const selected = films.find((f) => f.id === selectedId) ?? films[0];

  return (
    <div className={styles.page}>
      <header>
        <h1>Fix matches</h1>
        <p className={styles.muted}>
          These films couldn't be found on TMDB automatically. Pick the right one to get its poster
          and details. TV series can't be matched here, since TMDB lists them separately from
          films. It's fine to leave those.
        </p>
      </header>

      {unmatched.isError && <p className={styles.error}>{errorMessage(unmatched.error)}</p>}
      {unmatched.data && films.length === 0 && (
        <p className={styles.done}>
          Every film is matched. <Link to="/library">Back to your library</Link>
        </p>
      )}

      {selected && (
        <div className={styles.layout}>
          <ul className={styles.list} aria-label="Unmatched films">
            {films.map((f) => (
              <li key={f.id}>
                <button
                  type="button"
                  className={f.id === selected.id ? styles.itemOn : styles.item}
                  onClick={() => setSelectedId(f.id)}
                >
                  <span>{f.name}</span>
                  {f.year && <span className={styles.muted}>{f.year}</span>}
                </button>
              </li>
            ))}
          </ul>
          {/* key resets the search form when a different film is selected */}
          <FilmSearch
            key={selected.id}
            film={selected}
            onMatched={() => {
              const next = films[films.indexOf(selected) + 1] ?? films[0];
              setSelectedId(next && next.id !== selected.id ? next.id : null);
            }}
          />
        </div>
      )}
    </div>
  );
}

function FilmSearch({ film, onMatched }: { film: UnmatchedFilm; onMatched: () => void }) {
  const qc = useQueryClient();
  const [query, setQuery] = useState(film.name);
  const [year, setYear] = useState(film.year ? String(film.year) : "");
  const [submitted, setSubmitted] = useState({ query: film.name, year: film.year });

  const results = useQuery({
    queryKey: ["tmdb-search", submitted.query, submitted.year],
    queryFn: () => api.searchTmdb(submitted.query, submitted.year),
  });

  const match = useMutation({
    mutationFn: (hit: SearchHit) => api.matchFilm(film.id, hit.tmdbId),
    onSuccess: () => {
      onMatched();
      qc.invalidateQueries({ queryKey: ["unmatched"] });
      qc.invalidateQueries({ queryKey: ["match-counts"] });
      qc.invalidateQueries({ queryKey: ["library"] });
    },
  });

  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    const y = Number.parseInt(year, 10);
    setSubmitted({ query, year: Number.isFinite(y) ? y : null });
  };

  return (
    <section className={styles.panel}>
      <div className={styles.panelHeader}>
        <h2>
          {film.name} {film.year && <span className={styles.muted}>({film.year})</span>}
        </h2>
        {film.letterboxdUri && (
          <a
            href={film.letterboxdUri}
            onClick={(e) => {
              e.preventDefault();
              openUrl(film.letterboxdUri!);
            }}
          >
            View on Letterboxd
          </a>
        )}
      </div>

      <form className={styles.searchRow} onSubmit={onSubmit}>
        <input
          aria-label="Title"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Title"
        />
        <input
          aria-label="Year"
          className={styles.year}
          value={year}
          onChange={(e) => setYear(e.target.value.replace(/\D/g, "").slice(0, 4))}
          placeholder="Any year"
          inputMode="numeric"
        />
        <button type="submit">Search</button>
      </form>
      <p className={styles.muted}>
        Nothing turning up? Try the original title, or clear the year.
      </p>

      {results.isPending && <p className={styles.muted}>Searching…</p>}
      {results.isError && <p className={styles.error}>{errorMessage(results.error)}</p>}
      {match.isError && <p className={styles.error}>{errorMessage(match.error)}</p>}
      {results.data && results.data.length === 0 && (
        <p className={styles.muted}>No films found on TMDB for that search.</p>
      )}
      {results.data && results.data.length > 0 && (
        <ul className={styles.results}>
          {results.data.map((hit) => (
            <li key={hit.tmdbId} className={styles.result}>
              <div className={styles.thumb}>
                {hit.posterUrl ? <img src={hit.posterUrl} alt="" loading="lazy" /> : null}
              </div>
              <div className={styles.info}>
                <strong>
                  {hit.title} {hit.year && <span className={styles.muted}>({hit.year})</span>}
                </strong>
                {hit.originalTitle && <span className={styles.muted}>{hit.originalTitle}</span>}
                {hit.overview && <p className={styles.overview}>{hit.overview}</p>}
              </div>
              <button
                type="button"
                className="primary"
                disabled={match.isPending}
                onClick={() => match.mutate(hit)}
              >
                {match.isPending && match.variables?.tmdbId === hit.tmdbId ? "Saving…" : "This one"}
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
