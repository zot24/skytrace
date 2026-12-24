//! The SQL that `shell` runs on the Durable Object's SQLite. It lives here, apart from the
//! Workers runtime, so the tests run it on a real SQLite: the migration on a database made
//! by the schema before it, and every write and delete.

const DAY_MS: i64 = 24 * 3_600_000;
/// Track segments are deleted this long after they ended.
pub const SEGMENT_RETAIN_MS: i64 = 30 * DAY_MS;
/// A closed stay is deleted this long after it ended: the same 30 days as the tracks, so a
/// stay is there for as long as the flights before and after it. Open stays are never
/// deleted.
pub const STAY_RETAIN_MS: i64 = SEGMENT_RETAIN_MS;

/// Creates the tables of a new database. An existing `stays` table keeps the columns it
/// was made with, and `stay_migrations` adds the rest.
pub const SCHEMA: [&str; 3] = [
    "CREATE TABLE IF NOT EXISTS stays (
        icao INTEGER NOT NULL, started_ms INTEGER NOT NULL, lat REAL NOT NULL, lon REAL NOT NULL,
        ground INTEGER NOT NULL, last_seen_ms INTEGER NOT NULL, ended_ms INTEGER, callsign TEXT,
        reg TEXT, type_code TEXT, category TEXT, expired INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (icao, started_ms)) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS segments (
        icao INTEGER NOT NULL, started_ms INTEGER NOT NULL, ended_ms INTEGER NOT NULL, points TEXT NOT NULL,
        PRIMARY KEY (icao, started_ms)) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS source_hours (
        hour_ms INTEGER NOT NULL, source TEXT NOT NULL, polls INTEGER NOT NULL, errors INTEGER NOT NULL,
        fixes INTEGER NOT NULL, compared INTEGER NOT NULL, outliers INTEGER NOT NULL,
        dev_p50_m REAL, dev_p90_m REAL, age_p50_s REAL,
        PRIMARY KEY (hour_ms, source)) WITHOUT ROWID",
];

/// Lists the columns of `stays`, one row each, with the column's name under `name`.
pub const STAY_TABLE_INFO: &str = "PRAGMA table_info(stays)";

/// Columns added to `stays` after its first schema, with their definitions. Each is
/// nullable or has a default, which is what lets SQLite add it to a table that holds rows.
const STAY_ADDED: [(&str, &str); 4] =
    [("reg", "TEXT"), ("type_code", "TEXT"), ("category", "TEXT"), ("expired", "INTEGER NOT NULL DEFAULT 0")];

/// The statements that bring a `stays` table with the columns `existing` up to `SCHEMA`.
/// Adding a column keeps every row: the new column reads null, or its default. Run again,
/// it returns nothing.
pub fn stay_migrations<S: AsRef<str>>(existing: &[S]) -> Vec<String> {
    STAY_ADDED
        .iter()
        .filter(|(name, _)| !existing.iter().any(|have| have.as_ref() == *name))
        .map(|(name, definition)| format!("ALTER TABLE stays ADD COLUMN {name} {definition}"))
        .collect()
}

/// True for the error SQLite gives when `ADD COLUMN` names a column the table has. The
/// shell treats it as done, in case `STAY_TABLE_INFO` could not be read.
pub fn is_duplicate_column(error: &str) -> bool {
    error.to_ascii_lowercase().contains("duplicate column name")
}

pub const STAY_COLUMNS: &str =
    "icao, started_ms, lat, lon, ground, last_seen_ms, ended_ms, callsign, reg, type_code, category, expired";
pub const HOUR_COLUMNS: &str =
    "hour_ms, source, polls, errors, fixes, compared, outliers, dev_p50_m, dev_p90_m, age_p50_s";

/// Binds `STAY_COLUMNS` in order. A name the write does not have keeps the stored one.
pub const UPSERT_STAY: &str = "INSERT INTO stays \
    (icao, started_ms, lat, lon, ground, last_seen_ms, ended_ms, callsign, reg, type_code, category, expired) \
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (icao, started_ms) DO UPDATE SET \
    lat = excluded.lat, lon = excluded.lon, ground = excluded.ground, \
    last_seen_ms = excluded.last_seen_ms, ended_ms = excluded.ended_ms, \
    callsign = COALESCE(excluded.callsign, stays.callsign), reg = COALESCE(excluded.reg, stays.reg), \
    type_code = COALESCE(excluded.type_code, stays.type_code), \
    category = COALESCE(excluded.category, stays.category), expired = excluded.expired";

pub const UPSERT_SEGMENT: &str = "INSERT INTO segments (icao, started_ms, ended_ms, points) VALUES (?, ?, ?, ?) \
    ON CONFLICT (icao, started_ms) DO UPDATE SET ended_ms = excluded.ended_ms, points = excluded.points";

/// Binds `HOUR_COLUMNS` in order.
pub const UPSERT_SOURCE_HOUR: &str = "INSERT INTO source_hours \
    (hour_ms, source, polls, errors, fixes, compared, outliers, dev_p50_m, dev_p90_m, age_p50_s) \
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
    ON CONFLICT (hour_ms, source) DO UPDATE SET polls = excluded.polls, \
    errors = excluded.errors, fixes = excluded.fixes, compared = excluded.compared, \
    outliers = excluded.outliers, dev_p50_m = excluded.dev_p50_m, \
    dev_p90_m = excluded.dev_p90_m, age_p50_s = excluded.age_p50_s";

/// Binds the time before which a segment's end makes it old: now less `SEGMENT_RETAIN_MS`.
pub const PURGE_SEGMENTS: &str = "DELETE FROM segments WHERE ended_ms < ?";
/// Binds the time before which a stay's end makes it old: now less `STAY_RETAIN_MS`. An
/// open stay has no end and stays.
pub const PURGE_STAYS: &str = "DELETE FROM stays WHERE ended_ms IS NOT NULL AND ended_ms < ?";

#[cfg(test)]
mod tests {
    use rusqlite::{Connection, params};

    use super::*;

    /// The `stays` table as every database made before `reg` was stored has it.
    const FIRST_STAYS: &str = "CREATE TABLE IF NOT EXISTS stays (
        icao INTEGER NOT NULL, started_ms INTEGER NOT NULL, lat REAL NOT NULL, lon REAL NOT NULL,
        ground INTEGER NOT NULL, last_seen_ms INTEGER NOT NULL, ended_ms INTEGER, callsign TEXT,
        PRIMARY KEY (icao, started_ms)) WITHOUT ROWID";

    fn columns(db: &Connection) -> Vec<String> {
        let mut q = db.prepare(STAY_TABLE_INFO).unwrap();
        q.query_map([], |r| r.get::<_, String>("name")).unwrap().map(Result::unwrap).collect()
    }

    /// What `Hub::new` does: create, read the columns, add the missing ones.
    fn open(db: &Connection) -> usize {
        for ddl in SCHEMA {
            db.execute(ddl, []).unwrap();
        }
        let steps = stay_migrations(&columns(db));
        for step in &steps {
            db.execute(step, []).unwrap();
        }
        steps.len()
    }

    type Stay = (i64, i64, Option<i64>, Option<String>, Option<String>, Option<String>, Option<String>, i64);

    fn stays(db: &Connection) -> Vec<Stay> {
        let sql = format!("SELECT {STAY_COLUMNS} FROM stays ORDER BY icao, started_ms");
        let mut q = db.prepare(&sql).unwrap();
        q.query_map([], |r| {
            Ok((
                r.get("icao")?,
                r.get("last_seen_ms")?,
                r.get("ended_ms")?,
                r.get("callsign")?,
                r.get("reg")?,
                r.get("type_code")?,
                r.get("category")?,
                r.get("expired")?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    }

    fn text(s: &str) -> Option<String> {
        Some(s.to_string())
    }

    #[test]
    fn the_migration_keeps_the_rows_of_a_database_made_before_it() {
        let db = Connection::open_in_memory().unwrap();
        db.execute(FIRST_STAYS, []).unwrap();
        let insert = "INSERT INTO stays (icao, started_ms, lat, lon, ground, last_seen_ms, ended_ms, callsign) \
                      VALUES (?, ?, ?, ?, ?, ?, ?, ?)";
        db.execute(insert, params![0x40649f, 1_000, 51.47, -0.48, 1, 2_000, None::<i64>, "BAW5GU"]).unwrap();
        db.execute(insert, params![0x4ca6fb, 1_500, 53.42, -6.27, 1, 2_500, 3_000, None::<String>]).unwrap();
        assert!(db.prepare(&format!("SELECT {STAY_COLUMNS} FROM stays")).is_err(), "the old table lacks the columns");

        assert_eq!(open(&db), 4);
        assert_eq!(
            stays(&db),
            [
                (0x40649f, 2_000, None, text("BAW5GU"), None, None, None, 0),
                (0x4ca6fb, 2_500, Some(3_000), None, None, None, None, 0),
            ]
        );
        // A second start, and a start after only some columns were added, change nothing more.
        assert_eq!(open(&db), 0);
        assert_eq!(stay_migrations(&["icao", "reg", "category"]).len(), 2);
        assert_eq!(stays(&db).len(), 2);
        let again = db.execute("ALTER TABLE stays ADD COLUMN reg TEXT", []).unwrap_err().to_string();
        assert!(is_duplicate_column(&again), "{again}");
        assert!(!is_duplicate_column("no such table: stays"));

        // The aircraft is heard again at its stand: the refresh fills in what it now sends
        // and keeps the callsign that this write lacks.
        let none = None::<String>;
        db.execute(
            UPSERT_STAY,
            params![0x40649f, 1_000, 51.47, -0.48, 1, 9_000, None::<i64>, none, "G-EUYK", "A320", "A3", 0],
        )
        .unwrap();
        assert_eq!(stays(&db)[0], (0x40649f, 9_000, None, text("BAW5GU"), text("G-EUYK"), text("A320"), text("A3"), 0));
    }

    #[test]
    fn a_new_database_has_every_column_and_takes_every_write() {
        let db = Connection::open_in_memory().unwrap();
        assert_eq!(open(&db), 0);
        assert_eq!(columns(&db).join(", "), STAY_COLUMNS);
        let none = None::<String>;
        db.execute(UPSERT_STAY, params![1, 10, 1.0, 2.0, 1, 20, None::<i64>, "ABC1", "N1", "C172", "A1", 0]).unwrap();
        // Closing by expiry keeps the names.
        db.execute(UPSERT_STAY, params![1, 10, 1.0, 2.0, 1, 20, 900, none, none, none, none, 1]).unwrap();
        assert_eq!(stays(&db), [(1, 20, Some(900), text("ABC1"), text("N1"), text("C172"), text("A1"), 1)]);
        db.execute(UPSERT_SEGMENT, params![1, 10, 20, "[]"]).unwrap();
        db.execute(UPSERT_SEGMENT, params![1, 10, 30, "[[1]]"]).unwrap();
        db.execute(UPSERT_SOURCE_HOUR, params![0, "adsb.fi", 1, 0, 5, 2, 0, 1.5, 2.5, None::<f64>]).unwrap();
        db.execute(UPSERT_SOURCE_HOUR, params![0, "adsb.fi", 2, 1, 9, 3, 1, 1.5, 2.5, 4.0]).unwrap();
        let count = |table: &str| db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get::<_, i64>(0));
        assert_eq!((count("segments"), count("source_hours")), (Ok(1), Ok(1)));
        let hour: (i64, i64) = db
            .query_row(&format!("SELECT {HOUR_COLUMNS} FROM source_hours"), [], |r| Ok((r.get(2)?, r.get(4)?)))
            .unwrap();
        assert_eq!(hour, (2, 9));
    }

    #[test]
    fn the_purge_deletes_only_stays_that_ended_over_30_days_ago() {
        let db = Connection::open_in_memory().unwrap();
        open(&db);
        let now = 100 * DAY_MS;
        let none = None::<String>;
        let stay = |icao: i64, started: i64, last_seen: i64, ended: Option<i64>, expired: i64| {
            db.execute(
                UPSERT_STAY,
                params![icao, started, 1.0, 2.0, 1, last_seen, ended, none, none, none, none, expired],
            )
            .unwrap();
        };
        // Open since day 10 and silent since: kept, however old.
        stay(1, 10 * DAY_MS, 10 * DAY_MS, None, 0);
        // Ended 30 days and a millisecond ago, and expired as long ago: deleted.
        stay(2, 60 * DAY_MS, 69 * DAY_MS, Some(now - STAY_RETAIN_MS - 1), 0);
        stay(3, 50 * DAY_MS, 62 * DAY_MS, Some(now - STAY_RETAIN_MS - 1), 1);
        // Ended exactly 30 days ago, and yesterday after starting 80 days ago: kept.
        stay(4, 60 * DAY_MS, 69 * DAY_MS, Some(now - STAY_RETAIN_MS), 0);
        stay(5, 20 * DAY_MS, 99 * DAY_MS, Some(99 * DAY_MS), 0);
        assert_eq!(db.execute(PURGE_STAYS, params![now - STAY_RETAIN_MS]).unwrap(), 2);
        assert_eq!(stays(&db).iter().map(|s| s.0).collect::<Vec<_>>(), [1, 4, 5]);
        db.execute(UPSERT_SEGMENT, params![1, 10, now - SEGMENT_RETAIN_MS - 1, "[]"]).unwrap();
        db.execute(UPSERT_SEGMENT, params![2, 10, now - SEGMENT_RETAIN_MS, "[]"]).unwrap();
        assert_eq!(db.execute(PURGE_SEGMENTS, params![now - SEGMENT_RETAIN_MS]).unwrap(), 1);
    }
}
