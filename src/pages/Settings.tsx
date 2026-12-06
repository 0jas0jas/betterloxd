import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { openUrl } from "@tauri-apps/plugin-opener";

import {
  api,
  errorMessage,
  type ClaudeProvider,
  type Provider,
  type Settings as SettingsData,
} from "../api";
import styles from "./Settings.module.css";

export default function Settings() {
  const settings = useQuery({ queryKey: ["settings"], queryFn: api.getSettings });

  return (
    <div className={styles.page}>
      <h1>Settings</h1>
      {settings.isPending && <p className={styles.muted}>Loading…</p>}
      {settings.isError && <p className={styles.error}>{errorMessage(settings.error)}</p>}
      {settings.data && (
        <>
          {settings.data.keychainError && (
            <p className={styles.error}>
              Can't reach your system keychain, so API keys can't be saved:{" "}
              {settings.data.keychainError}
            </p>
          )}
          <UsernameSection current={settings.data.letterboxdUsername} />
          <KeySection
            provider="tmdb"
            title="TMDB API key"
            saved={settings.data.hasTmdbKey}
            help="Required. Used for film details, posters and recommendation candidates. Free with a TMDB account; either the API key or the read access token works."
            getKeyUrl="https://www.themoviedb.org/settings/api"
          />
          <ClaudeSection settings={settings.data} />
          <p className={styles.muted}>
            Keys are stored in your system keychain, not in Betterloxd's database.
          </p>
        </>
      )}
    </div>
  );
}

function UsernameSection({ current }: { current: string | null }) {
  const qc = useQueryClient();
  const [value, setValue] = useState(current ?? "");
  const save = useMutation({
    mutationFn: () => api.setLetterboxdUsername(value),
    onSuccess: (saved) => {
      setValue(saved ?? "");
      qc.setQueryData<SettingsData>(["settings"], (s) => s && { ...s, letterboxdUsername: saved });
    },
  });

  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    save.mutate();
  };

  return (
    <section className={styles.section}>
      <h2>Letterboxd username</h2>
      <p className={styles.muted}>
        Used to sync new diary entries from your public RSS feed. Nothing is ever posted to
        Letterboxd.
      </p>
      <form className={styles.row} onSubmit={onSubmit}>
        <input
          aria-label="Letterboxd username"
          placeholder="username or profile URL"
          value={value}
          onChange={(e) => setValue(e.target.value)}
          spellCheck={false}
          autoCapitalize="off"
        />
        <button className="primary" type="submit" disabled={save.isPending || value === (current ?? "")}>
          Save
        </button>
      </form>
      {save.isError && <p className={styles.error}>{errorMessage(save.error)}</p>}
      {save.isSuccess && <p className={styles.ok}>Saved.</p>}
    </section>
  );
}

const CLAUDE_OPTIONS: { value: ClaudeProvider; label: string; detail: string }[] = [
  {
    value: "cli",
    label: "Claude Code",
    detail: "Uses the Claude plan you're signed into in Claude Code. No API key needed.",
  },
  {
    value: "api",
    label: "Anthropic API key",
    detail: "Billed per use to your Anthropic account.",
  },
  {
    value: "off",
    label: "Off",
    detail: "Recommendations still work, ranked locally, without written reasons.",
  },
];

function ClaudeSection({ settings }: { settings: SettingsData }) {
  const qc = useQueryClient();
  const provider = settings.claudeProvider;
  const [status, setStatus] = useState<{ kind: "ok" | "error"; text: string } | null>(null);

  const choose = useMutation({
    mutationFn: (p: ClaudeProvider) => api.setClaudeProvider(p),
    onMutate: (p) => {
      setStatus(null);
      qc.setQueryData<SettingsData>(["settings"], (s) => s && { ...s, claudeProvider: p });
    },
    onError: (e) => setStatus({ kind: "error", text: errorMessage(e) }),
    onSettled: () => qc.invalidateQueries({ queryKey: ["settings"] }),
  });

  const test = useMutation({
    mutationFn: () => api.testClaude(provider),
    onMutate: () => setStatus(null),
    onSuccess: () => setStatus({ kind: "ok", text: "Claude answered. You're all set." }),
    onError: (e) => setStatus({ kind: "error", text: errorMessage(e) }),
  });

  const canTest =
    (provider === "cli" && !!settings.claudeCliPath) ||
    (provider === "api" && settings.hasAnthropicKey);

  return (
    <section className={styles.section}>
      <h2>Claude</h2>
      <p className={styles.muted}>
        Optional. Claude ranks your recommendations and explains why you'd like each film.
      </p>
      <div className={styles.options} role="radiogroup" aria-label="How to reach Claude">
        {CLAUDE_OPTIONS.map((opt) => {
          const missingCli = opt.value === "cli" && !settings.claudeCliPath;
          return (
            <label
              key={opt.value}
              className={`${styles.option} ${provider === opt.value ? styles.optionOn : ""}`}
            >
              <input
                type="radio"
                name="claude-provider"
                value={opt.value}
                checked={provider === opt.value}
                onChange={() => choose.mutate(opt.value)}
              />
              <span>
                <strong>{opt.label}</strong>
                <span className={styles.muted}>
                  {opt.detail}
                  {opt.value === "cli" &&
                    (missingCli
                      ? " Not found on this computer."
                      : ` Found at ${settings.claudeCliPath}.`)}
                </span>
              </span>
            </label>
          );
        })}
      </div>

      {provider !== "off" && (
        <div className={styles.row}>
          <button type="button" disabled={!canTest || test.isPending} onClick={() => test.mutate()}>
            {test.isPending ? "Asking Claude…" : "Test"}
          </button>
        </div>
      )}
      {status && <p className={status.kind === "ok" ? styles.ok : styles.error}>{status.text}</p>}

      {provider === "api" && (
        <KeySection
          provider="anthropic"
          title="Anthropic API key"
          saved={settings.hasAnthropicKey}
          help="Paste a key from the Claude Console."
          getKeyUrl="https://platform.claude.com/settings/keys"
          nested
        />
      )}
    </section>
  );
}

interface KeySectionProps {
  nested?: boolean;
  provider: Provider;
  title: string;
  saved: boolean;
  help: string;
  getKeyUrl: string;
}

function KeySection({ provider, title, saved, help, getKeyUrl, nested }: KeySectionProps) {
  const qc = useQueryClient();
  const [value, setValue] = useState("");
  const [status, setStatus] = useState<{ kind: "ok" | "error"; text: string } | null>(null);

  const refresh = () => qc.invalidateQueries({ queryKey: ["settings"] });
  const fail = (e: unknown) => setStatus({ kind: "error", text: errorMessage(e) });

  const save = useMutation({
    mutationFn: async () => {
      await api.setApiKey(provider, value);
      await api.testApiKey(provider);
    },
    onMutate: () => setStatus(null),
    onSuccess: () => {
      setValue("");
      setStatus({ kind: "ok", text: "Saved and working." });
    },
    onError: fail,
    onSettled: refresh,
  });

  const test = useMutation({
    mutationFn: () => api.testApiKey(provider),
    onMutate: () => setStatus(null),
    onSuccess: () => setStatus({ kind: "ok", text: "Key works." }),
    onError: fail,
  });

  const remove = useMutation({
    mutationFn: () => api.setApiKey(provider, ""),
    onMutate: () => setStatus(null),
    onSuccess: () => setStatus({ kind: "ok", text: "Removed." }),
    onError: fail,
    onSettled: refresh,
  });

  const busy = save.isPending || test.isPending || remove.isPending;

  return (
    <section className={nested ? styles.nested : styles.section}>
      <div className={styles.heading}>
        {nested ? <h3>{title}</h3> : <h2>{title}</h2>}
        <span className={saved ? styles.badgeOn : styles.badgeOff}>{saved ? "Saved" : "Not set"}</span>
      </div>
      <p className={styles.muted}>
        {help}{" "}
        <a
          href={getKeyUrl}
          onClick={(e) => {
            e.preventDefault();
            openUrl(getKeyUrl);
          }}
        >
          Get a key
        </a>
      </p>
      <form
        className={styles.row}
        onSubmit={(e) => {
          e.preventDefault();
          save.mutate();
        }}
      >
        <input
          type="password"
          aria-label={title}
          placeholder={saved ? "Paste a new key to replace the saved one" : "Paste your key"}
          value={value}
          onChange={(e) => setValue(e.target.value)}
          autoComplete="off"
          spellCheck={false}
        />
        <button className="primary" type="submit" disabled={busy || value.trim() === ""}>
          {save.isPending ? "Checking…" : "Save"}
        </button>
        <button type="button" disabled={busy || !saved} onClick={() => test.mutate()}>
          {test.isPending ? "Testing…" : "Test"}
        </button>
        <button type="button" disabled={busy || !saved} onClick={() => remove.mutate()}>
          Remove
        </button>
      </form>
      {status && <p className={status.kind === "ok" ? styles.ok : styles.error}>{status.text}</p>}
    </section>
  );
}
