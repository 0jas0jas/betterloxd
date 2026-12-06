import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Link } from "react-router";

import { api, errorMessage, type LibrarySummary, type MatchProgress } from "../api";
import styles from "./Import.module.css";

const EXPORT_URL = "https://letterboxd.com/settings/data/";

export default function Import() {
  const qc = useQueryClient();
  const library = useQuery({ queryKey: ["library-summary"], queryFn: api.librarySummary });
  const matching = useMatchRun();

  const importZip = useMutation({
    mutationFn: async () => {
      const path = await open({
        title: "Choose your Letterboxd export",
        multiple: false,
        directory: false,
        filters: [{ name: "Letterboxd export", extensions: ["zip"] }],
      });
      // null means the picker was cancelled.
      return path ? api.importExport(path) : null;
    },
    onSuccess: (summary) => {
      if (!summary) return;
      qc.setQueryData(["library-summary"], summary);
      // The import may have filled in the Letterboxd username.
      qc.invalidateQueries({ queryKey: ["settings"] });
      qc.invalidateQueries({ queryKey: ["match-counts"] });
      // New films need TMDB details before they show up with posters.
      matching.start();
    },
  });

  const hasLibrary = !!library.data && library.data.films > 0;

  return (
    <div className={styles.page}>
      <h1>Import from Letterboxd</h1>

      <section className={styles.card}>
        <ol className={styles.steps}>
          <li>
            On Letterboxd, go to{" "}
            <a
              href={EXPORT_URL}
              onClick={(e) => {
                e.preventDefault();
                openUrl(EXPORT_URL);
              }}
            >
              Settings → Data
            </a>{" "}
            and click <strong>Export your data</strong>.
          </li>
          <li>Choose the ZIP file it downloads. There's no need to unzip it.</li>
        </ol>
        <div>
          <button
            className="primary"
            type="button"
            disabled={importZip.isPending}
            onClick={() => importZip.mutate()}
          >
            {importZip.isPending ? "Importing…" : hasLibrary ? "Import a newer export…" : "Choose export ZIP…"}
          </button>
        </div>
        {importZip.isError && <p className={styles.error}>{errorMessage(importZip.error)}</p>}
        {importZip.data && <p className={styles.ok}>Import finished.</p>}
        <p className={styles.muted}>
          Re-importing a newer export updates your library in place. Nothing is sent to Letterboxd.
        </p>
      </section>

      {hasLibrary && <MatchSection matching={matching} />}
      {hasLibrary && <Stats summary={library.data} />}
    </div>
  );
}

function Stats({ summary }: { summary: LibrarySummary }) {
  const items: [string, number][] = [
    ["Watched", summary.watched],
    ["Rated", summary.rated],
    ["Liked", summary.liked],
    ["Diary entries", summary.diaryEntries],
    ["Reviews", summary.reviews],
    ["Watchlist", summary.watchlist],
  ];
  return (
    <section className={styles.card}>
      <h2>Your library</h2>
      <dl className={styles.stats}>
        {items.map(([label, value]) => (
          <div key={label}>
            <dd>{value.toLocaleString()}</dd>
            <dt>{label}</dt>
          </div>
        ))}
      </dl>
    </section>
  );
}

/** Runs TMDB matching and tracks the progress events the backend sends. */
function useMatchRun() {
  const qc = useQueryClient();
  const [progress, setProgress] = useState<MatchProgress | null>(null);

  useEffect(() => {
    const unlisten = listen<MatchProgress>("match-progress", (e) => setProgress(e.payload));
    return () => {
      unlisten.then((stop) => stop());
    };
  }, []);

  const run = useMutation({
    mutationFn: api.matchFilms,
    onMutate: () => setProgress(null),
    onSettled: () => {
      qc.invalidateQueries({ queryKey: ["match-counts"] });
      qc.invalidateQueries({ queryKey: ["library"] });
    },
  });

  return { progress, run, start: () => run.mutate() };
}

function MatchSection({ matching }: { matching: ReturnType<typeof useMatchRun> }) {
  const settings = useQuery({ queryKey: ["settings"], queryFn: api.getSettings });
  const counts = useQuery({ queryKey: ["match-counts"], queryFn: api.matchCounts });
  const { progress, run, start } = matching;
  const running = run.isPending;
  const pct = progress && progress.total > 0 ? (progress.done / progress.total) * 100 : 0;

  return (
    <section className={styles.card}>
      <h2>Film details from TMDB</h2>
      {settings.data && !settings.data.hasTmdbKey ? (
        <p className={styles.muted}>
          Add a TMDB key in <Link to="/settings">Settings</Link> to fetch posters and details.
        </p>
      ) : (
        <>
          {counts.data && (
            <p className={styles.muted}>
              {counts.data.matched.toLocaleString()} matched
              {counts.data.pending > 0 && ` · ${counts.data.pending.toLocaleString()} waiting`}
              {counts.data.unmatched > 0 && (
                <>
                  {" · "}
                  <Link to="/fix-matches">
                    {counts.data.unmatched.toLocaleString()} couldn't be found, fix them
                  </Link>
                </>
              )}
            </p>
          )}
          {running && (
            <div className={styles.progress}>
              <div
                className={styles.bar}
                role="progressbar"
                aria-valuemin={0}
                aria-valuemax={progress?.total ?? 0}
                aria-valuenow={progress?.done ?? 0}
              >
                <div style={{ width: `${pct}%` }} />
              </div>
              <span className={styles.muted}>
                {progress ? `${progress.done} of ${progress.total} films` : "Starting…"}
              </span>
            </div>
          )}
          {!running && (counts.data?.pending ?? 0) > 0 && (
            <div>
              <button className="primary" type="button" onClick={start}>
                Match {counts.data!.pending.toLocaleString()} films with TMDB
              </button>
            </div>
          )}
          {run.isError && <p className={styles.error}>{errorMessage(run.error)}</p>}
          {run.data && run.data.failed > 0 && (
            <p className={styles.error}>
              {run.data.failed} films hit network errors and are still waiting. Try again.
            </p>
          )}
        </>
      )}
    </section>
  );
}
