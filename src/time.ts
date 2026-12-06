/** "5 min ago" for a UTC "YYYY-MM-DD HH:MM:SS" timestamp from SQLite. */
export function timeAgo(utc: string): string {
  const then = new Date(`${utc.replace(" ", "T")}Z`).getTime();
  const mins = Math.round((Date.now() - then) / 60_000);
  if (!Number.isFinite(mins)) return "";
  if (mins < 1) return "just now";
  if (mins < 60) return `${mins} min ago`;
  const hours = Math.round(mins / 60);
  if (hours < 24) return `${hours} h ago`;
  return `${Math.round(hours / 24)} d ago`;
}
