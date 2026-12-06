import { useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

import { api, errorMessage, type SyncSummary } from "./api";
import styles from "./Layout.module.css";

/** Syncs the Letterboxd RSS feed once per launch and offers a manual "Sync now". */
export default function SyncStatus() {
  const qc = useQueryClient();
  const settings = useQuery({ queryKey: ["settings"], queryFn: api.getSettings });
  const library = useQuery({ queryKey: ["library-summary"], queryFn: api.librarySummary });
  const [, rerender] = useState(0);

  const sync = useMutation({
    mutationFn: async (): Promise<SyncSummary> => {
      const summary = await api.syncRss();
      // New films, and films whose TMDB id the feed corrected, need details and posters.
      // If matching is already running (e.g. from the Import page), it picks them up anyway.
      const { pending } = await api.matchCounts();
      if (pending > 0) await api.matchFilms().catch(() => undefined);
      return summary;
    },
    onSettled: () => {
      for (const key of ["settings", "library", "library-summary", "match-counts", "unmatched"]) {
        qc.invalidateQueries({ queryKey: [key] });
      }
    },
  });

  // Only sync automatically once there's a username and an imported library.
  const ready = !!settings.data?.letterboxdUsername && (library.data?.films ?? 0) > 0;
  const autoSynced = useRef(false);
  useEffect(() => {
    if (ready && !autoSynced.current) {
      autoSynced.current = true;
      sync.mutate();
    }
  }, [ready, sync]);

  // Keep "synced 3 min ago" fresh.
  useEffect(() => {
    const id = setInterval(() => rerender((n) => n + 1), 60_000);
    return () => clearInterval(id);
  }, []);

  if (!settings.data?.letterboxdUsername) return null;

  let status: string;
  if (sync.isPending) status = "Syncing with Letterboxd…";
  else if (sync.isError) status = `Sync failed: ${errorMessage(sync.error)}`;
  else if (sync.data && sync.data.newEntries > 0)
    status = `${sync.data.newEntries} new diary ${sync.data.newEntries === 1 ? "entry" : "entries"}`;
  else if (settings.data.lastRssSync) status = `Synced ${timeAgo(settings.data.lastRssSync)}`;
  else status = "Not synced yet";

  return (
    <div className={styles.sync}>
      <span className={sync.isError ? styles.syncError : undefined} title={status}>
        {status}
      </span>
      <button type="button" disabled={sync.isPending} onClick={() => sync.mutate()}>
        Sync now
      </button>
    </div>
  );
}

function timeAgo(utc: string): string {
  const then = new Date(`${utc.replace(" ", "T")}Z`).getTime();
  const mins = Math.round((Date.now() - then) / 60_000);
  if (!Number.isFinite(mins)) return "";
  if (mins < 1) return "just now";
  if (mins < 60) return `${mins} min ago`;
  const hours = Math.round(mins / 60);
  if (hours < 24) return `${hours} h ago`;
  return `${Math.round(hours / 24)} d ago`;
}
