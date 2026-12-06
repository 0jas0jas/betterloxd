use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::AppResult;

/// Ordered schema migrations. `PRAGMA user_version` records how many have run.
/// Never edit a shipped migration; append a new one instead.
const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/001_init.sql"),
    include_str!("../migrations/002_recommendations.sql"),
];

pub fn open(path: &Path) -> AppResult<Connection> {
    let mut conn = Connection::open(path)?;
    configure(&conn)?;
    migrate(&mut conn)?;
    Ok(conn)
}

#[cfg(test)]
pub fn open_in_memory() -> AppResult<Connection> {
    let mut conn = Connection::open_in_memory()?;
    configure(&conn)?;
    migrate(&mut conn)?;
    Ok(conn)
}

fn configure(conn: &Connection) -> AppResult<()> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(())
}

fn migrate(conn: &mut Connection) -> AppResult<()> {
    let applied: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(applied as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

pub fn get_setting(conn: &Connection, key: &str) -> AppResult<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?)
}

pub fn set_setting(conn: &Connection, key: &str, value: Option<&str>) -> AppResult<()> {
    match value {
        Some(v) => conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, v],
        )?,
        None => conn.execute("DELETE FROM settings WHERE key = ?1", [key])?,
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_apply_and_are_idempotent() {
        let mut conn = open_in_memory().unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as i64);
        // Running again must be a no-op, not a "table already exists" error.
        migrate(&mut conn).unwrap();
    }

    #[test]
    fn settings_round_trip() {
        let conn = open_in_memory().unwrap();
        assert_eq!(get_setting(&conn, "k").unwrap(), None);
        set_setting(&conn, "k", Some("a")).unwrap();
        set_setting(&conn, "k", Some("b")).unwrap();
        assert_eq!(get_setting(&conn, "k").unwrap().as_deref(), Some("b"));
        set_setting(&conn, "k", None).unwrap();
        assert_eq!(get_setting(&conn, "k").unwrap(), None);
    }

    #[test]
    fn film_name_year_is_unique_and_rating_is_bounded() {
        let conn = open_in_memory().unwrap();
        conn.execute("INSERT INTO films (name, year) VALUES ('Heat', 1995)", [])
            .unwrap();
        assert!(
            conn.execute("INSERT INTO films (name, year) VALUES ('Heat', 1995)", [])
                .is_err()
        );
        assert!(
            conn.execute(
                "INSERT INTO films (name, year, rating) VALUES ('Ran', 1985, 6)",
                []
            )
            .is_err()
        );
    }
}
