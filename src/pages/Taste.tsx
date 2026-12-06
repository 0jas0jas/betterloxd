import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router";

import { api, errorMessage, type Bucket, type FeatureStat, type TasteProfile } from "../api";
import styles from "./Taste.module.css";

const MIN_RATED = 10;

export default function Taste() {
  const profile = useQuery({ queryKey: ["taste"], queryFn: api.tasteProfile });

  if (profile.isError) return <p className={styles.error}>{errorMessage(profile.error)}</p>;
  if (!profile.data) return <p className={styles.muted}>Working out your taste…</p>;
  const p = profile.data;

  if (p.rated < MIN_RATED) {
    return (
      <div className={styles.page}>
        <h1>Your taste</h1>
        <p className={styles.muted}>
          Your taste profile needs at least {MIN_RATED} rated films with TMDB details.{" "}
          <Link to="/import">Import your Letterboxd export</Link> to get started.
        </p>
      </div>
    );
  }

  return (
    <div className={styles.page}>
      <header>
        <h1>Your taste</h1>
        <p className={styles.lede}>
          Scores show how differently you rate films with something compared with your own{" "}
          {p.meanRating?.toFixed(2)}★ average, counting likes too. Things you've only seen once
          or twice are pulled toward zero.
        </p>
      </header>

      <Tiles p={p} />

      <section className={styles.card}>
        <h2>How you rate</h2>
        <ColumnChart
          data={p.histogram.map((b) => ({
            label: Number(b.label) % 1 === 0 ? `${b.label}★` : "",
            value: b.count,
            title: `${stars(Number(b.label))}: ${plural(b.count, "film")}`,
          }))}
        />
      </section>

      <div className={styles.columns}>
        <FeatureList title="Directors you rate highest" items={p.directors} />
        <FeatureList title="Actors you rate highest" items={p.cast} />
      </div>

      <section className={styles.card}>
        <h2>Genres</h2>
        <p className={styles.muted}>Compared with your average rating.</p>
        <GenreChart loved={p.genresLoved} cooler={p.genresCooler} />
      </section>

      <section className={styles.card}>
        <h2>Themes you keep coming back to</h2>
        <p className={styles.muted}>TMDB keywords from films you rated above your average.</p>
        <ul className={styles.chips}>
          {p.keywords.map((k) => (
            <li key={k.id} title={`${plural(k.films, "film")}, score ${signed(k.score)}`}>
              {k.name}
            </li>
          ))}
        </ul>
      </section>

      <div className={styles.columns}>
        <section className={styles.card}>
          <h2>Release decades</h2>
          <ColumnChart
            data={p.decades.map((d) => ({
              label: d.label.replace(/^(\d\d)(\d0s)$/, "’$2"),
              value: d.count,
              title: decadeTitle(d),
            }))}
          />
        </section>
        <section className={styles.card}>
          <h2>Films logged per year</h2>
          <ColumnChart
            data={p.loggedByYear.map((y) => ({
              label: `’${y.label.slice(2)}`,
              value: y.count,
              title: `${y.label}: ${plural(y.count, "diary entry", "diary entries")}`,
            }))}
          />
        </section>
      </div>
    </div>
  );
}

function Tiles({ p }: { p: TasteProfile }) {
  const tiles: [string, string][] = [
    ["Films watched", p.watched.toLocaleString()],
    ["Hours of film", Math.round(p.hours).toLocaleString()],
    ["Average rating", `${p.meanRating?.toFixed(2)}★`],
    ["Films rated", p.rated.toLocaleString()],
  ];
  return (
    <dl className={styles.tiles}>
      {tiles.map(([label, value]) => (
        <div key={label}>
          <dd>{value}</dd>
          <dt>{label}</dt>
        </div>
      ))}
    </dl>
  );
}

interface Column {
  label: string;
  value: number;
  /** Full description, shown on hover/focus and read by screen readers. */
  title: string;
}

/** Vertical bars for counts. Hover or focus a column to see its exact value. */
function ColumnChart({ data }: { data: Column[] }) {
  const max = Math.max(1, ...data.map((d) => d.value));
  return (
    <ul className={styles.columnChart}>
      {data.map((d, i) => (
        <li key={i} tabIndex={0} aria-label={d.title} className={styles.column}>
          <span className={styles.tip} role="tooltip">
            {d.title}
          </span>
          <span className={styles.track}>
            <span
              className={styles.columnBar}
              style={{ height: `${(d.value / max) * 100}%` }}
            />
          </span>
          <span className={styles.columnLabel} aria-hidden>
            {d.label}
          </span>
        </li>
      ))}
    </ul>
  );
}

function FeatureList({ title, items }: { title: string; items: FeatureStat[] }) {
  const max = Math.max(0.01, ...items.map((i) => i.score));
  return (
    <section className={styles.card}>
      <h2>{title}</h2>
      {items.length === 0 ? (
        <p className={styles.muted}>Not enough films yet.</p>
      ) : (
        <ol className={styles.features}>
          {items.map((f) => (
            <li key={f.id}>
              <div className={styles.featureText}>
                <span className={styles.featureName}>{f.name}</span>
                <span className={styles.muted}>
                  {plural(f.films, "film")}
                  {f.avgRating != null && ` · avg ${f.avgRating.toFixed(1)}★`}
                </span>
              </div>
              <span className={styles.scoreTrack} aria-hidden>
                <span style={{ width: `${(f.score / max) * 100}%` }} />
              </span>
              <span className={styles.score}>{signed(f.score)}</span>
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}

/** Diverging bars around zero: loved genres to the right, cooler ones to the left. */
function GenreChart({ loved, cooler }: { loved: FeatureStat[]; cooler: FeatureStat[] }) {
  const rows = [...loved, ...[...cooler].reverse()];
  const max = Math.max(0.01, ...rows.map((r) => Math.abs(r.score)));
  return (
    <ul className={styles.diverging}>
      {rows.map((g) => {
        const width = `${(Math.abs(g.score) / max) * 100}%`;
        const title = `${g.name}: ${plural(g.films, "film")}${
          g.avgRating != null ? `, avg ${g.avgRating.toFixed(1)}★` : ""
        }, score ${signed(g.score)}`;
        return (
          <li key={g.id} tabIndex={0} aria-label={title} title={title}>
            <span className={styles.genreName}>{g.name}</span>
            <span className={styles.half}>
              {g.score < 0 && <span className={styles.neg} style={{ width }} />}
            </span>
            <span className={styles.half}>
              {g.score > 0 && <span className={styles.pos} style={{ width }} />}
            </span>
            <span className={styles.score}>{signed(g.score)}</span>
          </li>
        );
      })}
    </ul>
  );
}

function decadeTitle(d: Bucket) {
  const avg = d.avgRating != null ? `, avg ${d.avgRating.toFixed(1)}★` : "";
  return `${d.label}: ${plural(d.count, "film")}${avg}`;
}

function stars(r: number) {
  return `${"★".repeat(Math.floor(r))}${r % 1 ? "½" : ""}`;
}

function signed(n: number) {
  return `${n >= 0 ? "+" : "−"}${Math.abs(n).toFixed(2)}`;
}

function plural(n: number, one: string, many = `${one}s`) {
  return `${n.toLocaleString()} ${n === 1 ? one : many}`;
}
