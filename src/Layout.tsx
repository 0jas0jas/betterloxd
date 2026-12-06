import { NavLink, Outlet } from "react-router";
import SyncStatus from "./SyncStatus";
import styles from "./Layout.module.css";

const NAV = [
  { to: "/", label: "Home", end: true },
  { to: "/for-you", label: "For you" },
  { to: "/tonight", label: "Pick for tonight" },
  { to: "/taste", label: "Your taste" },
  { to: "/library", label: "Library" },
  { to: "/import", label: "Import" },
  { to: "/settings", label: "Settings" },
];

export default function Layout() {
  return (
    <div className={styles.shell}>
      <nav className={styles.sidebar} aria-label="Main">
        <div className={styles.brand}>
          better<span>loxd</span>
        </div>
        {NAV.map((item) => (
          <NavLink
            key={item.to}
            to={item.to}
            end={item.end}
            className={({ isActive }) => (isActive ? `${styles.link} ${styles.active}` : styles.link)}
          >
            {item.label}
          </NavLink>
        ))}
        <div className={styles.footer}>
          <SyncStatus />
          <p className={styles.attribution}>
            Film data from TMDB. This product uses the TMDB API but is not endorsed or certified
            by TMDB.
          </p>
        </div>
      </nav>
      <main className={styles.main}>
        <Outlet />
      </main>
    </div>
  );
}
