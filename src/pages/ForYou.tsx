import { useEffect, useState } from "react";
import {
  useIsMutating,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { convertFileSrc } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Link } from "react-router";

import {
  api,
  errorMessage,
  type Recommendation,
  type RecsProgress,
  type RecsView,
} from "../api";
import { timeAgo } from "../time";
import styles from "./ForYou.module.css";

const REFRESH_KEY = ["refresh-recs"];

export default function ForYou() {
  const qc = useQueryClient();
  const recs = useQuery({ queryKey: ["recs"], queryFn: api.recommendations });
  const progress = useRecsProgress();

  // The refresh keeps running if you leave the page; useIsMutating sees it when you return.
  const refresh = useMutation({
    mutationKey: REFRESH_KEY,
    mutationFn: api.refreshRecommendations,
    onSuccess: (view) => qc.setQueryData(["recs"], view),
  });
  const refreshing = useIsMutating({ mutationKey: REFRESH_KEY }) > 0;

  const dismiss = useMutation({
    mutationFn: api.dismissRecommendation,
    onMutate: (tmdbId) =>
      qc.setQueryData<RecsView>(
        ["recs"],
        (v) => v && { ...v, items: v.items.filter((r) => r.tmdbId !== tmdbId) },
      ),
    onError: () => qc.invalidateQueries({ queryKey: ["recs"] }),
  });

  if (recs.isError)
    return <p className={styles.error}>{errorMessage(recs.error)}</p>;
  if (!recs.data) return null;
  const view = recs.data;
  const never = view.generatedAt == null;

  return (
    <div className={styles.page}>
      <header className={styles.header}>
        <div>
          <h1>For you</h1>
          {!never && (
            <p className={styles.muted}>
              Films you haven't seen, picked for your taste
              {view.reasonsBy ? ` and explained by ${view.reasonsBy}` : ""} ·
              updated {timeAgo(view.generatedAt!)}
            </p>
          )}
        </div>
        {!never && (
          <button
            type="button"
            className="primary"
            disabled={refreshing}
            onClick={() => refresh.mutate()}
          >
            {refreshing ? "Refreshing…" : "Refresh"}
          </button>
        )}
      </header>

      {refreshing && <Progress progress={progress} />}
      {refresh.isError && (
        <p className={styles.error}>{errorMessage(refresh.error)}</p>
      )}

      {view.claudeError && !refreshing && (
        <p className={styles.notice}>
          Claude couldn't pick and explain this time, so these are your best
          matches by taste score alone. {view.claudeError}{" "}
          <Link to="/settings">Check Claude in Settings</Link>.
        </p>
      )}

      {never && !refreshing && (
        <section className={styles.empty}>
          <p>
            Betterloxd looks at what TMDB suggests for the films you rated
            highest and the work of your favourite directors, scores each one
            against <Link to="/taste">your taste</Link>, then asks Claude to
            pick the best 20 and say why. Your recent reviews are sent to Claude
            to help it understand you.
          </p>
          <button
            type="button"
            className="primary"
            onClick={() => refresh.mutate()}
          >
            Build my feed
          </button>
        </section>
      )}

      {!never && view.items.length === 0 && !refreshing && (
        <p className={styles.muted}>
          You've watched or dismissed everything here. Refresh for more.
        </p>
      )}

      <ol className={styles.list}>
        {view.items.map((r, i) => (
          <Card
            key={r.tmdbId}
            rank={i + 1}
            rec={r}
            onDismiss={() => dismiss.mutate(r.tmdbId)}
          />
        ))}
      </ol>
    </div>
  );
}

/** Latest `recs-progress` event. Kept outside React so it survives leaving the page. */
let lastProgress: RecsProgress | null = null;

function useRecsProgress() {
  const [progress, setProgress] = useState(lastProgress);
  useEffect(() => {
    const unlisten = listen<RecsProgress>("recs-progress", (e) => {
      lastProgress = e.payload;
      setProgress(e.payload);
    });
    return () => {
      unlisten.then((stop) => stop());
    };
  }, []);
  return progress;
}

function Progress({ progress }: { progress: RecsProgress | null }) {
  const stage = progress?.stage ?? "Starting";
  const counted = progress != null && progress.total > 0;
  return (
    <div className={styles.progress} role="status">
      <span>
        {stage}
        {counted ? ` (${progress.done} of ${progress.total})` : "…"}
        {stage.startsWith("Asking Claude") &&
          " This usually takes under a minute."}
      </span>
      <div className={styles.bar}>
        <div
          className={counted ? styles.fill : styles.indeterminate}
          style={
            counted
              ? { width: `${(progress.done / progress.total) * 100}%` }
              : undefined
          }
        />
      </div>
    </div>
  );
}

/** One recommended film. Also used by the watchlist picker, which has no "Not interested". */
export function Card({
  rank,
  rec,
  onDismiss,
}: {
  rank: number;
  rec: Recommendation;
  onDismiss?: () => void;
}) {
  const meta = [
    rec.directors.length ? `Directed by ${rec.directors.join(", ")}` : null,
    rec.runtime ? runtime(rec.runtime) : null,
    rec.genres.slice(0, 3).join(", ") || null,
  ].filter(Boolean);

  return (
    <li className={styles.card}>
      <Link
        to={`/film/${rec.tmdbId}`}
        className={styles.poster}
        aria-label={rec.title}
      >
        {rec.poster ? (
          <img src={convertFileSrc(rec.poster)} alt="" loading="lazy" />
        ) : (
          <span>{rec.title}</span>
        )}
        <span className={styles.rank} aria-hidden>
          {rank}
        </span>
      </Link>
      <div className={styles.body}>
        <h2>
          <Link to={`/film/${rec.tmdbId}`} className={styles.titleLink}>
            {rec.title}
          </Link>
          {rec.year && <span className={styles.year}> {rec.year}</span>}
          {rec.inWatchlist && onDismiss && (
            <span className={styles.badge}>On your watchlist</span>
          )}
        </h2>
        <p className={styles.meta}>{meta.join(" · ")}</p>
        {rec.reason ? (
          <p className={styles.reason}>{rec.reason}</p>
        ) : (
          rec.overview && <p className={styles.overview}>{rec.overview}</p>
        )}
        {rec.because.length > 0 && (
          <p className={styles.because}>
            Because you loved {listOf(rec.because)}
          </p>
        )}
        <div className={styles.actions}>
          <button
            type="button"
            onClick={() =>
              openUrl(`https://letterboxd.com/tmdb/${rec.tmdbId}/`)
            }
          >
            View on Letterboxd
          </button>
          {onDismiss && (
            <button type="button" className={styles.quiet} onClick={onDismiss}>
              Not interested
            </button>
          )}
        </div>
      </div>
    </li>
  );
}

function runtime(mins: number) {
  const h = Math.floor(mins / 60);
  return h ? `${h}h ${mins % 60}m` : `${mins}m`;
}

function listOf(items: string[]) {
  if (items.length <= 1) return items.join("");
  return `${items.slice(0, -1).join(", ")} and ${items[items.length - 1]}`;
}
