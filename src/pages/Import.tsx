import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";

import { api, errorMessage, type LibrarySummary } from "../api";
import styles from "./Import.module.css";

const EXPORT_URL = "https://letterboxd.com/settings/data/";

export default function Import() {
  const qc = useQueryClient();
  const library = useQuery({ queryKey: ["library-summary"], queryFn: api.librarySummary });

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
