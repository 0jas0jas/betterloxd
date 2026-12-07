import { useQuery } from "@tanstack/react-query";
import { convertFileSrc } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useNavigate, useParams } from "react-router";

import {
  api,
  errorMessage,
  type DiaryEntry,
  type FilmDetail,
  type Fit,
  type Tag,
} from "../api";
import styles from "./Film.module.css";

/** A taste score counts as a real preference from this size on, either way. */
const NOTABLE = 0.1;

export default function Film() {
  const { tmdbId } = useParams();
  const id = Number(tmdbId);
  const navigate = useNavigate();
  const film = useQuery({
    queryKey: ["film", id],
    queryFn: () => api.filmDetail(id),
    enabled: Number.isInteger(id),
  });

  if (film.isError)
    return <p className={styles.error}>{errorMessage(film.error)}</p>;
  if (!film.data) return null;
  const f = film.data;
  const poster = f.poster ? convertFileSrc(f.poster) : f.posterUrl;
  const letterboxd =
    f.history?.letterboxdUri ?? `https://letterboxd.com/tmdb/${f.tmdbId}/`;

  return (
    <article className={styles.page}>
      <header className={styles.hero}>
        {f.backdropUrl && (
          <div
            className={styles.backdrop}
            style={{ backgroundImage: `url(${f.backdropUrl})` }}
          />
        )}
        <div className={styles.heroInner}>
          <div className={styles.poster}>
            {poster ? <img src={poster} alt="" /> : <span>{f.title}</span>}
          </div>
          <div className={styles.heading}>
            <button
              type="button"
              className={styles.back}
              onClick={() => navigate(-1)}
            >
              ← Back
            </button>
            <h1>
              {f.title}
              {f.year && <span className={styles.year}> {f.year}</span>}
            </h1>
            {f.originalTitle && (
              <p className={styles.original}>{f.originalTitle}</p>
            )}
            <p className={styles.facts}>
              {[
                f.directors.length
                  ? `Directed by ${f.directors.map((d) => d.name).join(", ")}`
                  : null,
                f.runtime ? runtime(f.runtime) : null,
                f.voteAverage ? `TMDB ${f.voteAverage.toFixed(1)}` : null,
              ]
                .filter(Boolean)
                .join(" · ")}
            </p>
            <ul className={styles.genres}>
              {f.genres.map((g) => (
                <li key={g.id}>{g.name}</li>
              ))}
            </ul>
            <div className={styles.actions}>
              <button
                type="button"
                className="primary"
                onClick={() => openUrl(letterboxd)}
              >
                View on Letterboxd
              </button>
            </div>
          </div>
        </div>
      </header>

      <div className={styles.columns}>
        <div className={styles.main}>
          {f.overview && (
            <section>
              <p className={styles.overview}>{f.overview}</p>
            </section>
          )}
          {f.history && <History film={f} />}
          <People title="Cast" people={f.cast} />
          {f.keywords.length > 0 && (
            <section>
              <h2>Themes</h2>
              <ul className={styles.chips}>
                {f.keywords.map((k) => (
                  <li key={k.id} className={chipClass(k)} title={scoreTitle(k)}>
                    {k.name}
                  </li>
                ))}
              </ul>
            </section>
          )}
        </div>
        <aside className={styles.side}>
          <TasteFit film={f} />
        </aside>
      </div>
    </article>
  );
}

function History({ film }: { film: FilmDetail }) {
  const h = film.history!;
  return (
    <section className={styles.card}>
      <h2>Your history</h2>
      <p className={styles.status}>
        {h.watched ? "Watched" : "Not watched yet"}
        {h.rating != null && <Stars rating={h.rating} />}
        {h.liked && (
          <span className={styles.heart} aria-label="Liked">
            ♥
          </span>
        )}
        {h.inWatchlist && (
          <span className={styles.badge}>On your watchlist</span>
        )}
      </p>
      {h.diary.length > 0 && (
        <ol className={styles.diary}>
          {h.diary.map((d, i) => (
            <Entry key={i} entry={d} />
          ))}
        </ol>
      )}
    </section>
  );
}

function Entry({ entry }: { entry: DiaryEntry }) {
  return (
    <li>
      <p className={styles.entryHead}>
        <span>
          {entry.watchedDate ? formatDate(entry.watchedDate) : "Undated"}
        </span>
        {entry.rating != null && <Stars rating={entry.rating} />}
        {entry.rewatch && <span className={styles.muted}>Rewatch</span>}
      </p>
      {entry.review && <p className={styles.review}>{entry.review}</p>}
      {entry.tags && <p className={styles.muted}>Tags: {entry.tags}</p>}
    </li>
  );
}

function TasteFit({ film }: { film: FilmDetail }) {
  const watched = film.history?.watched ?? false;
  return (
    <section className={styles.card}>
      <h2>{watched ? "How it fits your taste" : "Will you like it?"}</h2>
      <p className={styles.verdict}>
        <strong>{verdict(film.tasteScore)}</strong>
        <span className={styles.muted}> · score {signed(film.tasteScore)}</span>
      </p>
      {film.recommendation && (
        <blockquote className={styles.reason}>
          {film.recommendation}
          <footer>From your For You feed</footer>
        </blockquote>
      )}
      <FitList title="In its favour" items={film.strengths} />
      <FitList title="Against it" items={film.drawbacks} />
      {film.strengths.length === 0 && film.drawbacks.length === 0 && (
        <p className={styles.muted}>
          Nothing about it stands out from what you've watched, for or against.
        </p>
      )}
      <p className={styles.note}>
        Scores are how much higher or lower than your average you rate films
        with each thing.
        {watched && " Your own rating of this film counts toward them."}
      </p>
    </section>
  );
}

function FitList({ title, items }: { title: string; items: Fit[] }) {
  if (items.length === 0) return null;
  return (
    <div>
      <h3>{title}</h3>
      <ul className={styles.fit}>
        {items.map((f) => (
          <li key={`${f.kind}-${f.name}`}>
            <span>
              {f.name}{" "}
              <span className={styles.muted}>{f.kind.toLowerCase()}</span>
            </span>
            <span className={f.score > 0 ? styles.pos : styles.neg}>
              {signed(f.score)}
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}

function People({ title, people }: { title: string; people: Tag[] }) {
  if (people.length === 0) return null;
  return (
    <section>
      <h2>{title}</h2>
      <ul className={styles.chips}>
        {people.map((p) => (
          <li key={p.id} className={chipClass(p)} title={scoreTitle(p)}>
            {p.name}
          </li>
        ))}
      </ul>
    </section>
  );
}

function Stars({ rating }: { rating: number }) {
  const full = Math.floor(rating);
  return (
    <span className={styles.stars} aria-label={`Rated ${rating} out of 5`}>
      {"★".repeat(full)}
      {rating - full >= 0.5 && "½"}
    </span>
  );
}

/** Chips for things the user already rates well or badly get an outline in that colour. */
function chipClass(t: Tag) {
  if (t.score == null || Math.abs(t.score) < NOTABLE) return undefined;
  return t.score > 0 ? styles.chipPos : styles.chipNeg;
}

function scoreTitle(t: Tag) {
  return t.score == null
    ? "Not in anything you've watched"
    : `Your taste score: ${signed(t.score)}`;
}

function verdict(score: number) {
  if (score >= 1) return "Strong match";
  if (score >= 0.4) return "Good match";
  if (score > -0.1) return "Mixed";
  return "Not your usual thing";
}

function signed(n: number) {
  return `${n >= 0 ? "+" : "−"}${Math.abs(n).toFixed(2)}`;
}

function runtime(mins: number) {
  const h = Math.floor(mins / 60);
  return h ? `${h}h ${mins % 60}m` : `${mins}m`;
}

function formatDate(iso: string) {
  const d = new Date(`${iso}T00:00:00`);
  return Number.isNaN(d.getTime())
    ? iso
    : d.toLocaleDateString(undefined, {
        day: "numeric",
        month: "short",
        year: "numeric",
      });
}
