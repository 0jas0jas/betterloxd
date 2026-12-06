import { useState, type FormEvent } from "react";
import { useMutation } from "@tanstack/react-query";
import { Link } from "react-router";

import { api, errorMessage, type PickRequest, type PickView } from "../api";
import { Card } from "./ForYou";
import feed from "./ForYou.module.css";
import styles from "./Tonight.module.css";

const MOODS = [
  "Light and funny",
  "Something to think about",
  "Edge of my seat",
  "A good cry",
  "Weird and surprising",
];

const TIMES: { label: string; minutes: number | null }[] = [
  { label: "Any length", minutes: null },
  { label: "Under 1h 45m", minutes: 105 },
  { label: "Under 2h", minutes: 120 },
  { label: "Under 2h 30m", minutes: 150 },
];

/** Last result, kept outside React so it's still there when you come back to the page. */
let last: { request: PickRequest; view: PickView } | null = null;

export default function Tonight() {
  const [mood, setMood] = useState(last?.request.mood ?? "");
  const [maxRuntime, setMaxRuntime] = useState<number | null>(
    last?.request.maxRuntime ?? null,
  );
  const [result, setResult] = useState(last);

  const pick = useMutation({
    mutationFn: async (request: PickRequest) => ({
      request,
      view: await api.pickFromWatchlist(request),
    }),
    onSuccess: (r) => {
      last = r;
      setResult(r);
    },
  });

  const run = (exclude: number[]) =>
    pick.mutate({ mood: mood.trim() || null, maxRuntime, exclude });

  const submit = (e: FormEvent) => {
    e.preventDefault();
    run([]);
  };

  // "Show me others" skips everything shown since the last fresh search.
  const showOthers = () => {
    if (!result) return;
    run([...result.request.exclude, ...result.view.items.map((r) => r.tmdbId)]);
  };

  const view = result?.view;
  const moodIgnored = view && !view.reasonsBy && result.request.mood;

  return (
    <div className={feed.page}>
      <header>
        <h1>What should I watch tonight?</h1>
        <p className={feed.muted}>
          Picks from your own watchlist, for the mood you're in.
        </p>
      </header>

      <form className={styles.form} onSubmit={submit}>
        <label htmlFor="mood" className={styles.label}>
          What are you in the mood for?
        </label>
        <input
          id="mood"
          value={mood}
          maxLength={300}
          placeholder="Anything goes, or describe it: “something cosy”, “a slow burn”…"
          onChange={(e) => setMood(e.target.value)}
        />
        <div className={styles.chips} role="group" aria-label="Mood ideas">
          {MOODS.map((m) => (
            <button
              key={m}
              type="button"
              className={mood === m ? styles.chipOn : styles.chip}
              aria-pressed={mood === m}
              onClick={() => setMood(mood === m ? "" : m)}
            >
              {m}
            </button>
          ))}
        </div>

        <span className={styles.label} id="time-label">
          How much time do you have?
        </span>
        <div
          className={styles.times}
          role="radiogroup"
          aria-labelledby="time-label"
        >
          {TIMES.map((t) => (
            <button
              key={t.label}
              type="button"
              role="radio"
              aria-checked={maxRuntime === t.minutes}
              className={maxRuntime === t.minutes ? styles.timeOn : styles.time}
              onClick={() => setMaxRuntime(t.minutes)}
            >
              {t.label}
            </button>
          ))}
        </div>

        <div className={styles.submit}>
          <button type="submit" className="primary" disabled={pick.isPending}>
            {pick.isPending ? "Picking…" : "Pick for me"}
          </button>
          {pick.isPending && (
            <span className={feed.muted}>
              Claude is going through your watchlist…
            </span>
          )}
        </div>
      </form>

      {pick.isError && <p className={feed.error}>{errorMessage(pick.error)}</p>}

      {view && !pick.isPending && (
        <>
          {view.claudeError && (
            <p className={feed.notice}>
              Claude couldn't help this time, so these are your best watchlist
              matches by taste score{moodIgnored ? ", without your mood" : ""}.{" "}
              {view.claudeError}{" "}
              <Link to="/settings">Check Claude in Settings</Link>.
            </p>
          )}
          {!view.claudeError && moodIgnored && (
            <p className={feed.notice}>
              Claude is turned off, so these are ranked by taste alone and your
              mood wasn't used.{" "}
              <Link to="/settings">Turn on Claude in Settings</Link>.
            </p>
          )}

          {view.items.length === 0 ? (
            <p className={feed.muted}>
              {view.watchlist === 0
                ? "Your watchlist is empty, or none of it has TMDB details yet. Add films on Letterboxd, then sync."
                : "Nothing on your watchlist fits. Try more time, or fewer exclusions with a fresh pick."}
            </p>
          ) : (
            <>
              <p className={feed.muted}>
                Chosen from {view.considered} of the {view.watchlist} films on
                your watchlist
                {view.reasonsBy ? `, with reasons by ${view.reasonsBy}` : ""}.
              </p>
              <ol className={feed.list}>
                {view.items.map((r, i) => (
                  <Card key={r.tmdbId} rank={i + 1} rec={r} />
                ))}
              </ol>
              <div>
                <button type="button" onClick={showOthers}>
                  Show me others
                </button>
              </div>
            </>
          )}
        </>
      )}
    </div>
  );
}
