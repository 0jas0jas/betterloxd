import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router";

import { api, errorMessage } from "../api";
import styles from "./Home.module.css";

export default function Home() {
  const settings = useQuery({ queryKey: ["settings"], queryFn: api.getSettings });
  const s = settings.data;

  const steps = s && [
    { done: s.hasTmdbKey, label: "Add a TMDB API key", required: true },
    { done: !!s.letterboxdUsername, label: "Set your Letterboxd username", required: true },
    {
      done:
        (s.claudeProvider === "cli" && !!s.claudeCliPath) ||
        (s.claudeProvider === "api" && s.hasAnthropicKey),
      label: "Connect Claude for written reasons",
      required: false,
    },
  ];

  return (
    <div className={styles.page}>
      <header>
        <h1>What should you watch next?</h1>
        <p className={styles.lede}>
          Betterloxd learns your taste from your Letterboxd history and recommends films you're
          likely to love, all on your own computer.
        </p>
      </header>

      {settings.isError && <p className={styles.error}>{errorMessage(settings.error)}</p>}
      {steps && (
        <section className={styles.card}>
          <h2>Get set up</h2>
          <ul className={styles.steps}>
            {steps.map((step) => (
              <li key={step.label} className={step.done ? styles.done : undefined}>
                <span className={styles.check} aria-hidden>
                  {step.done ? "✓" : ""}
                </span>
                {step.label}
                {!step.required && <span className={styles.optional}>optional</span>}
              </li>
            ))}
          </ul>
          <Link to="/settings">Open Settings</Link>
        </section>
      )}
    </div>
  );
}
