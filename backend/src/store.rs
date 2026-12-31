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
/// A flight leg is deleted this long after its last fix: as long as its track is kept.
pub const FLIGHT_RETAIN_MS: i64 = SEGMENT_RETAIN_MS;

/// Creates the tables of a new database. An existing table keeps the columns it was made
/// with, and `migrations` adds the rest.
pub const SCHEMA: [&str; 13] = [
    "CREATE TABLE IF NOT EXISTS stays (
        icao INTEGER NOT NULL, started_ms INTEGER NOT NULL, lat REAL NOT NULL, lon REAL NOT NULL,
        ground INTEGER NOT NULL, last_seen_ms INTEGER NOT NULL, ended_ms INTEGER, callsign TEXT,
        reg TEXT, type_code TEXT, category TEXT, expired INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (icao, started_ms)) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS segments (
        icao INTEGER NOT NULL, started_ms INTEGER NOT NULL, ended_ms INTEGER NOT NULL, points TEXT NOT NULL,
        simplifier INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (icao, started_ms)) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS source_hours (
        hour_ms INTEGER NOT NULL, source TEXT NOT NULL, polls INTEGER NOT NULL, errors INTEGER NOT NULL,
        fixes INTEGER NOT NULL, compared INTEGER NOT NULL, outliers INTEGER NOT NULL,
        dev_p50_m REAL, dev_p90_m REAL, age_p50_s REAL,
        PRIMARY KEY (hour_ms, source)) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS flights (
        icao INTEGER NOT NULL, started_ms INTEGER NOT NULL, callsign TEXT, reg TEXT, type_code TEXT,
        takeoff_ms INTEGER, landed_ms INTEGER, status INTEGER NOT NULL, origin TEXT, dest TEXT,
        max_alt_ft INTEGER, dist_km REAL NOT NULL, last_ms INTEGER NOT NULL, last_lat REAL NOT NULL,
        last_lon REAL NOT NULL, last_alt_ft INTEGER, touch_and_goes INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (icao, started_ms)) WITHOUT ROWID",
    // The one index: a flight number's history is asked by callsign, and a scan would read
    // every leg of 30 days. It costs one more row written per leg. The boards and the
    // statistics are answered from memory instead, and a start scans the table once.
    "CREATE INDEX IF NOT EXISTS flights_callsign ON flights (callsign, started_ms) WHERE callsign IS NOT NULL",
    // What the legs that ended taught: one row per callsign, origin and destination, with no
    // index. Memory answers every question about it, and a start reads it whole. Code from
    // before it never reads it, so a rollback needs nothing.
    "CREATE TABLE IF NOT EXISTS routes (
        callsign TEXT NOT NULL, origin TEXT NOT NULL, dest TEXT NOT NULL, seen INTEGER NOT NULL,
        weight REAL NOT NULL, last_ms INTEGER NOT NULL, prev_ms INTEGER, dur_s REAL,
        dur_n INTEGER NOT NULL DEFAULT 0, dep_min REAL NOT NULL, days INTEGER NOT NULL, departures TEXT,
        PRIMARY KEY (callsign, origin, dest)) WITHOUT ROWID",
    // When each feed last gave a fix, to the tick: one row a feed. See `tracker::FeedMark`.
    // Code from before it never reads or writes it, and the row says which `source_hours`
    // row it was written beside, so a row that such code has left behind is not believed.
    "CREATE TABLE IF NOT EXISTS feed_last (
        source TEXT NOT NULL PRIMARY KEY, last_ms INTEGER NOT NULL, hour_ms INTEGER NOT NULL,
        fixes INTEGER NOT NULL) WITHOUT ROWID",
    // How the predictions of the legs heard to land turned out: one row per UTC day, source,
    // confidence bucket and checkpoint, some 20 a day. See `score`. Code from before it never
    // reads or writes it, so a rollback needs nothing and the counts wait for the next upgrade.
    "CREATE TABLE IF NOT EXISTS prediction_scores (
        day_ms INTEGER NOT NULL, source TEXT NOT NULL, bucket INTEGER NOT NULL, checkpoint TEXT NOT NULL,
        n INTEGER NOT NULL, ok INTEGER NOT NULL, eta_n INTEGER NOT NULL, eta_5 INTEGER NOT NULL,
        eta_10 INTEGER NOT NULL, eta_20 INTEGER NOT NULL, eta_abs_s INTEGER NOT NULL, eta_bias_s INTEGER NOT NULL,
        PRIMARY KEY (day_ms, source, bucket, checkpoint)) WITHOUT ROWID",
    // The latest predictions that were wrong, to look at: `score::MISSES_MAX` of them, and
    // those of the day until the daily purge.
    "CREATE TABLE IF NOT EXISTS prediction_misses (
        landed_ms INTEGER NOT NULL, icao INTEGER NOT NULL, checkpoint TEXT NOT NULL, started_ms INTEGER NOT NULL,
        callsign TEXT, origin TEXT, predicted TEXT NOT NULL, actual TEXT, source TEXT NOT NULL,
        bucket INTEGER NOT NULL, at_ms INTEGER NOT NULL, eta_error_s INTEGER,
        PRIMARY KEY (landed_ms, icao, checkpoint)) WITHOUT ROWID",
    // How the flights listed as due by their habit turned out: one row per UTC day of their
    // usual time. See `habits`. A build from before this table never reads it.
    "CREATE TABLE IF NOT EXISTS habit_scores (
        day_ms INTEGER NOT NULL PRIMARY KEY, listed INTEGER NOT NULL, in_window INTEGER NOT NULL,
        outside INTEGER NOT NULL, unheard INTEGER NOT NULL) WITHOUT ROWID",
    // The aircraft taken to stand where their landing was inferred, one row each. See
    // `tracker::InferredStand`. A build from before this table never reads it.
    "CREATE TABLE IF NOT EXISTS inferred_stands (
        icao INTEGER PRIMARY KEY, since_ms INTEGER NOT NULL, started_ms INTEGER NOT NULL, airport TEXT NOT NULL,
        how INTEGER NOT NULL, last_lat REAL NOT NULL, last_lon REAL NOT NULL, last_alt_ft INTEGER,
        callsign TEXT, reg TEXT, type_code TEXT, category TEXT) WITHOUT ROWID",
    // The tracks of `segments` once more, by time and place: see `playback`. An ordinary rowid
    // table, as `archive_tracks` is and for the same reason. Code from before it never reads
    // it, and what that code writes meanwhile is made into tiles after the next upgrade.
    "CREATE TABLE IF NOT EXISTS playback_tiles (id INTEGER PRIMARY KEY, tile BLOB NOT NULL)",
    // The steps whose tiles are written, of both sources: 96 rows a day each.
    "CREATE TABLE IF NOT EXISTS playback_steps (
        source INTEGER NOT NULL, step INTEGER NOT NULL, stamp INTEGER NOT NULL, tracks INTEGER NOT NULL,
        bytes INTEGER NOT NULL, PRIMARY KEY (source, step)) WITHOUT ROWID",
];

/// The tables of adsb.lol's archive, apart from what this backend heard itself: the licence of
/// the archive (ODbL 1.0) then covers these tables and no other, and the feed switches, which
/// withhold rows of the tables above, never read them. See `archive`.
///
/// A leg is a row of `archive_flights`, with the columns of `flights`, and its track a row of
/// `archive_tracks`, packed by `archive::encode`, so that a list of legs does not read
/// tracks. `archive_tracks` is an ordinary rowid table, unlike the others: a table WITHOUT
/// ROWID moves a blob of a few hundred bytes to overflow pages and wastes most of each, which
/// on a sample of a real day cost 900 bytes a leg where this costs 672. `archive_days` has a
/// row for each day whose import was finished.
pub const ARCHIVE_SCHEMA: [&str; 5] = [
    "CREATE TABLE IF NOT EXISTS archive_flights (
        icao INTEGER NOT NULL, started_ms INTEGER NOT NULL, callsign TEXT, reg TEXT, type_code TEXT,
        takeoff_ms INTEGER, landed_ms INTEGER, status INTEGER NOT NULL, origin TEXT, dest TEXT,
        max_alt_ft INTEGER, dist_km REAL NOT NULL, last_ms INTEGER NOT NULL, last_lat REAL NOT NULL,
        last_lon REAL NOT NULL, last_alt_ft INTEGER, touch_and_goes INTEGER NOT NULL DEFAULT 0,
        day INTEGER NOT NULL,
        PRIMARY KEY (icao, started_ms)) WITHOUT ROWID",
    "CREATE INDEX IF NOT EXISTS archive_flights_callsign ON archive_flights (callsign, started_ms)
        WHERE callsign IS NOT NULL",
    "CREATE TABLE IF NOT EXISTS archive_tracks (
        icao INTEGER NOT NULL, started_ms INTEGER NOT NULL, points BLOB NOT NULL,
        PRIMARY KEY (icao, started_ms))",
    "CREATE TABLE IF NOT EXISTS archive_days (
        day INTEGER NOT NULL PRIMARY KEY, release TEXT NOT NULL, aircraft INTEGER NOT NULL,
        flights INTEGER NOT NULL, points INTEGER NOT NULL, track_bytes INTEGER NOT NULL,
        imported_ms INTEGER NOT NULL) WITHOUT ROWID",
    // The archive's tracks by time and place, as `playback_tiles` holds the backend's own.
    "CREATE TABLE IF NOT EXISTS archive_tiles (id INTEGER PRIMARY KEY, tile BLOB NOT NULL)",
];

/// The statements on a table of tiles, whose ids `playback` gives out.
#[derive(Clone, Copy, Debug)]
pub struct Tiles {
    /// Binds the id and the bytes.
    pub put: &'static str,
    /// Deletes a step's tiles. Binds its first id and its last.
    pub clear: &'static str,
    /// Binds the first id, the last, and which of a cell's two tiles: 0 or 1.
    pub read: &'static str,
}

pub const PLAYBACK_TILES: Tiles = Tiles {
    put: "INSERT OR REPLACE INTO playback_tiles (id, tile) VALUES (?, ?)",
    clear: "DELETE FROM playback_tiles WHERE id BETWEEN ? AND ?",
    read: "SELECT tile FROM playback_tiles WHERE id BETWEEN ? AND ? AND id % 2 = ?",
};
pub const ARCHIVE_TILES: Tiles = Tiles {
    put: "INSERT OR REPLACE INTO archive_tiles (id, tile) VALUES (?, ?)",
    clear: "DELETE FROM archive_tiles WHERE id BETWEEN ? AND ?",
    read: "SELECT tile FROM archive_tiles WHERE id BETWEEN ? AND ? AND id % 2 = ?",
};

/// The steps that are made.
pub const PLAYBACK_STEPS: &str = "SELECT source, step, stamp, tracks FROM playback_steps";
/// Marks a step as made. Binds the source, the step, what it was made from, and the legs and
/// the bytes of its tiles.
pub const PLAYBACK_STEP_MADE: &str =
    "INSERT OR REPLACE INTO playback_steps (source, step, stamp, tracks, bytes) VALUES (?, ?, ?, ?, ?)";
/// Binds the source and the step.
pub const FORGET_PLAYBACK_STEP: &str = "DELETE FROM playback_steps WHERE source = ? AND step = ?";

/// When each day of the archive was imported.
pub const ARCHIVE_IMPORTS: &str = "SELECT day, imported_ms FROM archive_days";
/// A row when the day is imported. Binds the day since 1970.
pub const ARCHIVE_IMPORTED: &str = "SELECT day FROM archive_days WHERE day = ?";

// Both tables of legs are read by their key a page at a time, because neither has an index by
// time: making one on 4.6 million rows holds up everything else for 2 to 10 seconds. A fence
// is the key that ends a page.
/// Binds the key before the page, and the rows of a page less one.
pub const ARCHIVE_LEGS_FENCE: &str = "SELECT icao, started_ms FROM archive_flights \
    WHERE (icao, started_ms) > (?, ?) ORDER BY icao, started_ms LIMIT 1 OFFSET ?";
/// The legs of a page in the air between two times. Binds the key before the page, its last
/// key, the later time and the earlier.
pub const ARCHIVE_LEGS_IN_PAGE: &str = "SELECT icao, started_ms FROM archive_flights \
    WHERE (icao, started_ms) > (?, ?) AND (icao, started_ms) <= (?, ?) AND started_ms < ? AND last_ms > ?";
pub const LEGS_FENCE: &str = "SELECT icao, started_ms FROM flights \
    WHERE (icao, started_ms) > (?, ?) ORDER BY icao, started_ms LIMIT 1 OFFSET ?";
/// The row of a leg in the air is as old as its take-off, so its `last_ms` says nothing.
pub const LEGS_IN_PAGE: &str = "SELECT icao, started_ms FROM flights \
    WHERE (icao, started_ms) > (?, ?) AND (icao, started_ms) <= (?, ?) AND started_ms < ? \
    AND (last_ms > ? OR status = 0)";
/// An aircraft's legs that began before one leg and before a time and ended after another.
/// Binds the address, when the leg began, and the two times.
pub const LEGS_BEFORE: &str =
    "SELECT started_ms FROM flights WHERE icao = ? AND started_ms < ? AND started_ms < ? AND last_ms > ?";
/// An archive leg's names and packed track. Binds its key.
pub const ARCHIVE_LEG_TRACK: &str = "SELECT f.callsign, f.reg, f.type_code, t.points FROM archive_flights f \
    JOIN archive_tracks t ON t.icao = f.icao AND t.started_ms = f.started_ms WHERE f.icao = ? AND f.started_ms = ?";
/// A leg's names and end. Binds its key.
pub const LEG_NAMES: &str =
    "SELECT callsign, reg, type_code, status, last_ms FROM flights WHERE icao = ? AND started_ms = ?";
/// An aircraft's segments that began between two times and ended after a third. Unlike
/// `SEGMENTS_BETWEEN` it does not read every older segment of the aircraft. Binds the address,
/// the earliest beginning, the latest, and the time.
pub const SEGMENTS_FROM: &str = "SELECT started_ms, points, simplifier FROM segments \
    WHERE icao = ? AND started_ms >= ? AND started_ms < ? AND ended_ms >= ? ORDER BY started_ms";

/// Writes an archive leg. Binds `FLIGHT_COLUMNS` in order, then the day since 1970 whose import
/// brought it: the day it ended in, or the day after for a leg that day never heard again. A
/// leg that was imported before is replaced whole: the importer hands a leg on again only when
/// it went on into the next day.
pub const UPSERT_ARCHIVE_FLIGHT: &str = "INSERT OR REPLACE INTO archive_flights \
    (icao, started_ms, callsign, reg, type_code, takeoff_ms, landed_ms, status, origin, dest, max_alt_ft, \
    dist_km, last_ms, last_lat, last_lon, last_alt_ft, touch_and_goes, day) \
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";

/// How many legs a day's import brought, under `n`. Binds the day since 1970. It reads every
/// leg of the archive.
pub const COUNT_ARCHIVE_DAY: &str = "SELECT count(*) AS n FROM archive_flights WHERE day = ?";

/// Deletes an imported day, in this order: the tracks of its legs, its legs, its listing. Each
/// binds the day since 1970. The first two read every leg of the archive: no index is kept
/// for something done by hand, once.
pub const DELETE_ARCHIVE_DAY: [&str; 3] = [
    "DELETE FROM archive_tracks WHERE (icao, started_ms) IN \
        (SELECT icao, started_ms FROM archive_flights WHERE day = ?)",
    "DELETE FROM archive_flights WHERE day = ?",
    "DELETE FROM archive_days WHERE day = ?",
];

/// Writes an archive leg's packed track. Binds the address, `started_ms` and the bytes.
pub const UPSERT_ARCHIVE_TRACK: &str =
    "INSERT OR REPLACE INTO archive_tracks (icao, started_ms, points) VALUES (?, ?, ?)";

/// Lists a day as imported. Binds the day since 1970, the release, the aircraft, legs, points
/// and track bytes of its manifest, and when.
pub const UPSERT_ARCHIVE_DAY: &str = "INSERT OR REPLACE INTO archive_days \
    (day, release, aircraft, flights, points, track_bytes, imported_ms) VALUES (?, ?, ?, ?, ?, ?, ?)";

/// The days imported, oldest first.
pub const ARCHIVE_DAYS: &str =
    "SELECT day, release, aircraft, flights, points, track_bytes, imported_ms FROM archive_days ORDER BY day";

/// An aircraft's archive legs that began before a time, newest first. Binds the address, the
/// time and how many.
pub const ARCHIVE_FLIGHTS_OF_AIRCRAFT: &str = "SELECT icao, started_ms, callsign, reg, type_code, takeoff_ms, \
    landed_ms, status, origin, dest, max_alt_ft, dist_km, last_ms, last_lat, last_lon, last_alt_ft, touch_and_goes \
    FROM archive_flights WHERE icao = ? AND started_ms < ? ORDER BY started_ms DESC LIMIT ?";

/// One archive leg. Binds the address and `started_ms`.
pub const ARCHIVE_FLIGHT_BY_KEY: &str = "SELECT icao, started_ms, callsign, reg, type_code, takeoff_ms, landed_ms, \
    status, origin, dest, max_alt_ft, dist_km, last_ms, last_lat, last_lon, last_alt_ft, touch_and_goes \
    FROM archive_flights WHERE icao = ? AND started_ms = ?";

/// One archive leg's packed track, as hex digits. Binds the address and `started_ms`.
pub const ARCHIVE_TRACK: &str = "SELECT hex(points) AS points FROM archive_tracks WHERE icao = ? AND started_ms = ?";

/// The archive legs flown under any of `callsigns` callsigns that began before a time, newest
/// first, through the callsign index. Binds each callsign, then the time and how many.
pub fn archive_flights_of_callsigns(callsigns: usize) -> String {
    let marks = vec!["?"; callsigns.max(1)].join(", ");
    format!(
        "SELECT {FLIGHT_COLUMNS} FROM archive_flights WHERE callsign IN ({marks}) AND started_ms < ? \
         ORDER BY started_ms DESC, icao LIMIT ?"
    )
}

/// A table that gained columns after its first schema.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Table {
    Stays,
    Segments,
    Routes,
}

impl Table {
    pub const ALL: [Table; 3] = [Table::Stays, Table::Segments, Table::Routes];

    pub fn name(self) -> &'static str {
        match self {
            Table::Stays => "stays",
            Table::Segments => "segments",
            Table::Routes => "routes",
        }
    }

    /// Lists the table's columns, one row each, with the column's name under `name`.
    pub fn info(self) -> &'static str {
        match self {
            Table::Stays => "PRAGMA table_info(stays)",
            Table::Segments => "PRAGMA table_info(segments)",
            Table::Routes => "PRAGMA table_info(routes)",
        }
    }

    /// The columns added after the first schema, with their definitions. Each is nullable
    /// or has a default, which is what lets SQLite add it to a table that holds rows, and
    /// what lets the code from before the column go on writing rows without it: a rollback
    /// needs no migration back.
    fn added(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Table::Stays => &[
                ("reg", "TEXT"),
                ("type_code", "TEXT"),
                ("category", "TEXT"),
                ("expired", "INTEGER NOT NULL DEFAULT 0"),
            ],
            // 0 in every row the code before the column wrote, then and after a rollback:
            // that code's simplifier is the first one. See `track::SIMPLIFIER`.
            Table::Segments => &[("simplifier", "INTEGER NOT NULL DEFAULT 0")],
            // Null in every row until its route is flown again. See `routes::RouteRow`.
            Table::Routes => &[("departures", "TEXT")],
        }
    }
}

/// The statements that bring `table` with the columns `existing` up to `SCHEMA`. Adding a
/// column keeps every row: the new column reads null, or its default, and SQLite rewrites
/// no row for it. Run again, it returns nothing.
pub fn migrations<S: AsRef<str>>(table: Table, existing: &[S]) -> Vec<String> {
    table
        .added()
        .iter()
        .filter(|(name, _)| !existing.iter().any(|have| have.as_ref() == *name))
        .map(|(name, definition)| format!("ALTER TABLE {} ADD COLUMN {name} {definition}", table.name()))
        .collect()
}

/// True for the error SQLite gives when `ADD COLUMN` names a column the table has. The
/// shell treats it as done, in case `Table::info` could not be read.
pub fn is_duplicate_column(error: &str) -> bool {
    error.to_ascii_lowercase().contains("duplicate column name")
}

pub const STAY_COLUMNS: &str =
    "icao, started_ms, lat, lon, ground, last_seen_ms, ended_ms, callsign, reg, type_code, category, expired";
pub const HOUR_COLUMNS: &str =
    "hour_ms, source, polls, errors, fixes, compared, outliers, dev_p50_m, dev_p90_m, age_p50_s";

pub const FLIGHT_COLUMNS: &str = "icao, started_ms, callsign, reg, type_code, takeoff_ms, landed_ms, status, \
    origin, dest, max_alt_ft, dist_km, last_ms, last_lat, last_lon, last_alt_ft, touch_and_goes";

const INSERT_FLIGHT: &str = "INSERT INTO flights \
    (icao, started_ms, callsign, reg, type_code, takeoff_ms, landed_ms, status, origin, dest, max_alt_ft, \
    dist_km, last_ms, last_lat, last_lon, last_alt_ft, touch_and_goes) \
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (icao, started_ms) DO UPDATE SET \
    reg = excluded.reg, type_code = excluded.type_code, takeoff_ms = excluded.takeoff_ms, \
    landed_ms = excluded.landed_ms, status = excluded.status, origin = excluded.origin, dest = excluded.dest, \
    max_alt_ft = excluded.max_alt_ft, dist_km = excluded.dist_km, last_ms = excluded.last_ms, \
    last_lat = excluded.last_lat, last_lon = excluded.last_lon, last_alt_ft = excluded.last_alt_ft, \
    touch_and_goes = excluded.touch_and_goes";

/// The statement that writes a flight leg. Binds `FLIGHT_COLUMNS` in order. A new row takes
/// every column. An existing row keeps its callsign unless `renamed`, because SQLite rewrites
/// an index entry whenever its column is in the `SET` list, changed or not, and each index
/// entry written counts as a row.
pub fn upsert_flight(renamed: bool) -> String {
    if renamed { format!("{INSERT_FLIGHT}, callsign = excluded.callsign") } else { INSERT_FLIGHT.to_string() }
}

/// An aircraft's legs that began before a time, newest first. Binds the address, the time and
/// how many.
pub const FLIGHTS_OF_AIRCRAFT: &str = "SELECT icao, started_ms, callsign, reg, type_code, takeoff_ms, landed_ms, \
    status, origin, dest, max_alt_ft, dist_km, last_ms, last_lat, last_lon, last_alt_ft, touch_and_goes \
    FROM flights WHERE icao = ? AND started_ms < ? ORDER BY started_ms DESC LIMIT ?";

/// An aircraft's legs that may overlap a span of time: begun by its end, and in the air or
/// last heard since its start. Binds the address, the end and the start of the span.
pub const FLIGHTS_OF_AIRCRAFT_BETWEEN: &str = "SELECT icao, started_ms, callsign, reg, type_code, takeoff_ms, \
    landed_ms, status, origin, dest, max_alt_ft, dist_km, last_ms, last_lat, last_lon, last_alt_ft, touch_and_goes \
    FROM flights WHERE icao = ? AND started_ms <= ? AND (last_ms >= ? OR status = 0) \
    ORDER BY started_ms DESC LIMIT 500";

/// The same for the legs flown under any of `callsigns` callsigns. Binds each callsign, then
/// the end and the start of the span.
pub fn flights_of_callsigns_between(callsigns: usize) -> String {
    let marks = vec!["?"; callsigns.max(1)].join(", ");
    format!(
        "SELECT {FLIGHT_COLUMNS} FROM flights WHERE callsign IN ({marks}) AND started_ms <= ? \
         AND (last_ms >= ? OR status = 0) ORDER BY started_ms DESC, icao LIMIT 500"
    )
}

/// One leg. Binds the address and `started_ms`.
pub const FLIGHT_BY_KEY: &str = "SELECT icao, started_ms, callsign, reg, type_code, takeoff_ms, landed_ms, \
    status, origin, dest, max_alt_ft, dist_km, last_ms, last_lat, last_lon, last_alt_ft, touch_and_goes \
    FROM flights WHERE icao = ? AND started_ms = ?";

/// The legs flown under any of `callsigns` callsigns, newest first, through the callsign
/// index, those that began before a time. Binds each callsign, then the time and how many.
pub fn flights_of_callsigns(callsigns: usize) -> String {
    let marks = vec!["?"; callsigns.max(1)].join(", ");
    format!(
        "SELECT {FLIGHT_COLUMNS} FROM flights WHERE callsign IN ({marks}) AND started_ms < ? \
         ORDER BY started_ms DESC, icao LIMIT ?"
    )
}

/// The legs to put back in memory at a start: those in the air, and those whose last fix
/// is not older than the time bound. It reads the whole table.
pub const RESTORE_FLIGHTS: &str = "SELECT icao, started_ms, callsign, reg, type_code, takeoff_ms, landed_ms, \
    status, origin, dest, max_alt_ft, dist_km, last_ms, last_lat, last_lon, last_alt_ft, touch_and_goes \
    FROM flights WHERE status = 0 OR last_ms >= ?";

/// For each leg not seen to land, the first stay on the ground that began after the leg's
/// last fix, open or closed: where the aircraft came down, if a start finds the leg still in
/// the air. Binds the time bound of `RESTORE_FLIGHTS`, so it covers the legs put back. It
/// reads the whole `flights` table and looks each such leg's aircraft up in `stays` by key.
pub const FIRST_STANDS: &str = "SELECT s.icao AS icao, s.started_ms AS started_ms, s.lat AS lat, s.lon AS lon \
    FROM flights f JOIN stays s ON s.icao = f.icao AND s.started_ms = \
    (SELECT min(x.started_ms) FROM stays x WHERE x.icao = f.icao AND x.started_ms > f.last_ms AND x.ground = 1) \
    WHERE f.status = 0 OR (f.status = 2 AND f.last_ms >= ?)";

/// For each leg whose row says it is in the air, the last point of the newest stored
/// segment of its aircraft, when that point is newer than the row: a leg's row is as old
/// as its take-off, and its track goes on to at most `track::SEGMENT_MAX_MS` before the
/// restart. It reads the whole `flights` table and looks each such aircraft up in
/// `segments` by key.
pub const LAST_HEARD: &str = "SELECT f.icao AS icao, \
    json_extract(s.points, '$[#-1][0]') AS at_ms, json_extract(s.points, '$[#-1][1]') AS lat, \
    json_extract(s.points, '$[#-1][2]') AS lon, json_extract(s.points, '$[#-1][3]') AS alt_ft \
    FROM flights f JOIN segments s ON s.icao = f.icao AND s.started_ms = \
    (SELECT max(x.started_ms) FROM segments x WHERE x.icao = f.icao) \
    WHERE f.status = 0 AND s.ended_ms > f.last_ms AND json_valid(s.points) \
    AND json_type(s.points, '$[#-1][0]') = 'integer' AND json_type(s.points, '$[#-1][1]') IN ('real', 'integer') \
    AND json_type(s.points, '$[#-1][2]') IN ('real', 'integer')";

/// The legs stored as `lost` with no destination, last heard at or below the altitude
/// bound, whose aircraft's next leg began after that last fix, at most the time bound
/// later, and left from somewhere: see `flight::landed_where_left`. Binds the altitude and
/// the time. It reads the whole table and looks each such leg's successor up by key.
pub const LOST_THEN_LEFT: &str = "SELECT f.icao AS icao, f.started_ms AS started_ms, f.last_lat AS last_lat, \
    f.last_lon AS last_lon, n.origin AS left_from \
    FROM flights f JOIN flights n ON n.icao = f.icao AND n.started_ms = \
    (SELECT min(x.started_ms) FROM flights x WHERE x.icao = f.icao AND x.started_ms > f.started_ms) \
    WHERE f.status = 2 AND f.dest IS NULL AND f.last_alt_ft <= ? AND n.origin IS NOT NULL \
    AND n.started_ms > f.last_ms AND n.started_ms - f.last_ms <= ?";

/// Ends a `lost` leg as landed at an airport, the landing inferred from where the aircraft
/// next left: status 5, `flight::Inferred::Departure`. Binds the airport and the leg's key.
pub const LAND_WHERE_LEFT: &str =
    "UPDATE flights SET status = 5, dest = ? WHERE icao = ? AND started_ms = ? AND status = 2";

/// How many legs started at or after the time bound, under `n`. It reads the whole table.
pub const COUNT_FLIGHTS_SINCE: &str = "SELECT count(*) AS n FROM flights WHERE started_ms >= ?";

pub const ROUTE_COLUMNS: &str =
    "callsign, origin, dest, seen, weight, last_ms, prev_ms, dur_s, dur_n, dep_min, days, departures";

/// Writes a learned route as memory holds it. Binds `ROUTE_COLUMNS` in order.
pub const UPSERT_ROUTE: &str = "INSERT INTO routes \
    (callsign, origin, dest, seen, weight, last_ms, prev_ms, dur_s, dur_n, dep_min, days, departures) \
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (callsign, origin, dest) DO UPDATE SET \
    seen = excluded.seen, weight = excluded.weight, last_ms = excluded.last_ms, prev_ms = excluded.prev_ms, \
    dur_s = excluded.dur_s, dur_n = excluded.dur_n, dep_min = excluded.dep_min, days = excluded.days, \
    departures = excluded.departures";

/// Binds the callsign, the origin and the destination.
pub const DELETE_ROUTE: &str = "DELETE FROM routes WHERE callsign = ? AND origin = ? AND dest = ?";

/// How many routes a start reads at a time. A page is some 2 MB while it is held: a row is
/// four strings and a JavaScript object before it becomes the 56 bytes memory keeps.
pub const ROUTES_PAGE: usize = 5_000;

/// One page of the routes to put back in memory at a start, in key order. Binds the key of
/// the last row of the page before, or three empty strings, then the time bound, now less
/// `routes::EXPIRE_MS`, then `ROUTES_PAGE`. The pages together read the whole table once.
pub const RESTORE_ROUTES_PAGE: &str = "SELECT callsign, origin, dest, seen, weight, last_ms, prev_ms, dur_s, dur_n, \
    dep_min, days, departures FROM routes WHERE (callsign, origin, dest) > (?, ?, ?) AND last_ms >= ? \
    ORDER BY callsign, origin, dest LIMIT ?";

/// Binds the time before which a route's last leg makes it old: now less `routes::EXPIRE_MS`.
pub const PURGE_ROUTES: &str = "DELETE FROM routes WHERE last_ms < ?";

/// The stored track of an aircraft between two times. Binds the address, the end and the start.
pub const SEGMENTS_BETWEEN: &str = "SELECT started_ms, ended_ms, points, simplifier FROM segments \
    WHERE icao = ? AND started_ms <= ? AND ended_ms >= ? ORDER BY started_ms";

/// Binds `STAY_COLUMNS` in order. A name the write does not have keeps the stored one.
pub const UPSERT_STAY: &str = "INSERT INTO stays \
    (icao, started_ms, lat, lon, ground, last_seen_ms, ended_ms, callsign, reg, type_code, category, expired) \
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (icao, started_ms) DO UPDATE SET \
    lat = excluded.lat, lon = excluded.lon, ground = excluded.ground, \
    last_seen_ms = excluded.last_seen_ms, ended_ms = excluded.ended_ms, \
    callsign = COALESCE(excluded.callsign, stays.callsign), reg = COALESCE(excluded.reg, stays.reg), \
    type_code = COALESCE(excluded.type_code, stays.type_code), \
    category = COALESCE(excluded.category, stays.category), expired = excluded.expired";

/// Binds the address, the start, the end and the points. The row says which simplifier cut
/// the points: the `1` is `track::SIMPLIFIER`, and a test holds the two together.
pub const UPSERT_SEGMENT: &str = "INSERT INTO segments (icao, started_ms, ended_ms, points, simplifier) \
    VALUES (?, ?, ?, ?, 1) ON CONFLICT (icao, started_ms) DO UPDATE SET \
    ended_ms = excluded.ended_ms, points = excluded.points, simplifier = excluded.simplifier";

/// Binds `HOUR_COLUMNS` in order.
pub const UPSERT_SOURCE_HOUR: &str = "INSERT INTO source_hours \
    (hour_ms, source, polls, errors, fixes, compared, outliers, dev_p50_m, dev_p90_m, age_p50_s) \
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
    ON CONFLICT (hour_ms, source) DO UPDATE SET polls = excluded.polls, \
    errors = excluded.errors, fixes = excluded.fixes, compared = excluded.compared, \
    outliers = excluded.outliers, dev_p50_m = excluded.dev_p50_m, \
    dev_p90_m = excluded.dev_p90_m, age_p50_s = excluded.age_p50_s";

/// For each feed, the last hour it gave a fix in and the fixes counted in it: what a start
/// knows of when a feed that is switched off now last ran, without `feed_last`. `fixes` is
/// of the row that holds the `max`, as SQLite gives a bare column beside one `max`. It reads
/// the whole table, 96 small rows a day.
pub const FEED_LAST_HOURS: &str =
    "SELECT source, max(hour_ms) AS hour_ms, fixes FROM source_hours WHERE fixes > 0 GROUP BY source";

/// Every feed's `feed_last` row.
pub const FEED_LAST: &str = "SELECT source, last_ms, hour_ms, fixes FROM feed_last";

/// Binds the feed's name, `last_ms`, `hour_ms` and `fixes`.
pub const UPSERT_FEED_LAST: &str = "INSERT INTO feed_last (source, last_ms, hour_ms, fixes) VALUES (?, ?, ?, ?) \
    ON CONFLICT (source) DO UPDATE SET last_ms = excluded.last_ms, hour_ms = excluded.hour_ms, \
    fixes = excluded.fixes";

pub const SCORE_COLUMNS: &str =
    "day_ms, source, bucket, checkpoint, n, ok, eta_n, eta_5, eta_10, eta_20, eta_abs_s, eta_bias_s";

/// Writes a day's tally as memory holds it. Binds `SCORE_COLUMNS` in order.
pub const UPSERT_SCORE: &str = "INSERT INTO prediction_scores \
    (day_ms, source, bucket, checkpoint, n, ok, eta_n, eta_5, eta_10, eta_20, eta_abs_s, eta_bias_s) \
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (day_ms, source, bucket, checkpoint) DO UPDATE SET \
    n = excluded.n, ok = excluded.ok, eta_n = excluded.eta_n, eta_5 = excluded.eta_5, \
    eta_10 = excluded.eta_10, eta_20 = excluded.eta_20, eta_abs_s = excluded.eta_abs_s, \
    eta_bias_s = excluded.eta_bias_s";

/// The tallies to put back in memory at a start. Binds the first day wanted.
pub const RESTORE_SCORES: &str = "SELECT day_ms, source, bucket, checkpoint, n, ok, eta_n, eta_5, eta_10, eta_20, \
    eta_abs_s, eta_bias_s FROM prediction_scores WHERE day_ms >= ? ORDER BY day_ms";

/// Binds the day before which a tally is old: now less `score::RETAIN_MS`.
pub const PURGE_SCORES: &str = "DELETE FROM prediction_scores WHERE day_ms < ?";

pub const HABIT_COLUMNS: &str = "day_ms, listed, in_window, outside, unheard";

/// Writes a day's count as memory holds it. Binds `HABIT_COLUMNS` in order.
pub const UPSERT_HABIT_SCORE: &str = "INSERT INTO habit_scores (day_ms, listed, in_window, outside, unheard) \
    VALUES (?, ?, ?, ?, ?) ON CONFLICT (day_ms) DO UPDATE SET listed = excluded.listed, \
    in_window = excluded.in_window, outside = excluded.outside, unheard = excluded.unheard";

/// The counts to put back in memory at a start. Binds the first day wanted.
pub const RESTORE_HABIT_SCORES: &str =
    "SELECT day_ms, listed, in_window, outside, unheard FROM habit_scores WHERE day_ms >= ? ORDER BY day_ms";

/// Binds the day before which a count is old: now less `score::RETAIN_MS`.
pub const PURGE_HABIT_SCORES: &str = "DELETE FROM habit_scores WHERE day_ms < ?";

pub const MISS_COLUMNS: &str =
    "landed_ms, icao, checkpoint, started_ms, callsign, origin, predicted, actual, source, bucket, at_ms, eta_error_s";

/// Binds `MISS_COLUMNS` in order. A miss is written once and never changes.
pub const INSERT_MISS: &str = "INSERT INTO prediction_misses \
    (landed_ms, icao, checkpoint, started_ms, callsign, origin, predicted, actual, source, bucket, at_ms, \
    eta_error_s) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (landed_ms, icao, checkpoint) DO NOTHING";

/// The latest misses, newest first. Binds how many: `score::MISSES_MAX`.
pub const RESTORE_MISSES: &str = "SELECT landed_ms, icao, checkpoint, started_ms, callsign, origin, predicted, actual, \
    source, bucket, at_ms, eta_error_s FROM prediction_misses ORDER BY landed_ms DESC, icao DESC LIMIT ?";

/// Binds the columns of `inferred_stands` in order. An aircraft has one stand at most.
pub const UPSERT_INFERRED: &str = "INSERT INTO inferred_stands \
    (icao, since_ms, started_ms, airport, how, last_lat, last_lon, last_alt_ft, callsign, reg, type_code, category) \
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (icao) DO UPDATE SET since_ms = excluded.since_ms, \
    started_ms = excluded.started_ms, airport = excluded.airport, how = excluded.how, last_lat = excluded.last_lat, \
    last_lon = excluded.last_lon, last_alt_ft = excluded.last_alt_ft, callsign = excluded.callsign, \
    reg = excluded.reg, type_code = excluded.type_code, category = excluded.category";

/// Binds the address.
pub const DELETE_INFERRED: &str = "DELETE FROM inferred_stands WHERE icao = ?";

/// Every inferred stand, as a start reads them.
pub const RESTORE_INFERRED: &str = "SELECT icao, since_ms, started_ms, airport, how, last_lat, last_lon, last_alt_ft, \
    callsign, reg, type_code, category FROM inferred_stands";

/// Binds the landing before which a miss is no longer among those kept.
pub const PURGE_MISSES: &str = "DELETE FROM prediction_misses WHERE landed_ms < ?";

/// Binds the time before which a segment's end makes it old: now less `SEGMENT_RETAIN_MS`.
pub const PURGE_SEGMENTS: &str = "DELETE FROM segments WHERE ended_ms < ?";
/// Binds the time before which a stay's end makes it old: now less `STAY_RETAIN_MS`. An
/// open stay has no end and stays.
pub const PURGE_STAYS: &str = "DELETE FROM stays WHERE ended_ms IS NOT NULL AND ended_ms < ?";

/// Binds the time before which a leg's last fix makes it old: now less `FLIGHT_RETAIN_MS`.
pub const PURGE_FLIGHTS: &str = "DELETE FROM flights WHERE last_ms < ?";

/// A real SQLite for tests, with the flight statements run as the shell runs them.
#[cfg(test)]
pub mod testing {
    use rusqlite::{Connection, Row, ToSql, params, params_from_iter};

    use super::*;
    use crate::flight::FlightRow;
    use crate::model::SourceId;
    use crate::routes::RouteRow;
    use crate::score::{MissRow, ScoreRow};
    use crate::tracker::{FeedLastRow, FeedMark, InferredRow, SourceHourRow, StandRow, Write};

    /// The inferred stands, as a start reads them.
    pub fn inferred(db: &Connection) -> Vec<InferredRow> {
        let mut q = db.prepare(RESTORE_INFERRED).unwrap();
        let row = |r: &Row| {
            Ok(InferredRow {
                icao: r.get("icao")?,
                since_ms: r.get("since_ms")?,
                started_ms: r.get("started_ms")?,
                airport: r.get("airport")?,
                how: r.get("how")?,
                last_lat: r.get("last_lat")?,
                last_lon: r.get("last_lon")?,
                last_alt_ft: r.get("last_alt_ft")?,
                callsign: r.get("callsign")?,
                reg: r.get("reg")?,
                type_code: r.get("type_code")?,
                category: r.get("category")?,
            })
        };
        q.query_map([], row).unwrap().map(Result::unwrap).collect()
    }

    pub fn open() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        for ddl in SCHEMA.into_iter().chain(ARCHIVE_SCHEMA) {
            db.execute(ddl, []).unwrap();
        }
        db
    }

    /// Stores archive legs and lists a day, as the import route does.
    pub fn archive_store(
        db: &Connection,
        legs: &[crate::archive::Stored],
        on: i64,
        day: Option<(i64, &str, [i64; 4])>,
    ) {
        for leg in legs {
            let r = &leg.row;
            db.execute(
                UPSERT_ARCHIVE_FLIGHT,
                params![
                    r.icao,
                    r.started_ms,
                    r.callsign,
                    r.reg,
                    r.type_code,
                    r.takeoff_ms,
                    r.landed_ms,
                    r.status,
                    r.origin,
                    r.dest,
                    r.max_alt_ft,
                    r.dist_km,
                    r.last_ms,
                    r.last_lat,
                    r.last_lon,
                    r.last_alt_ft,
                    r.touch_and_goes,
                    on
                ],
            )
            .unwrap();
            db.execute(UPSERT_ARCHIVE_TRACK, params![r.icao, r.started_ms, leg.track]).unwrap();
        }
        if let Some((day, release, [aircraft, flights, points, track_bytes])) = day {
            db.execute(UPSERT_ARCHIVE_DAY, params![day, release, aircraft, flights, points, track_bytes, 0]).unwrap();
        }
    }

    /// An archive leg's packed track as the shell reads it: hex digits.
    pub fn archive_track(db: &Connection, icao: i64, started_ms: i64) -> Option<String> {
        db.query_row(ARCHIVE_TRACK, params![icao, started_ms], |r| r.get(0)).ok()
    }

    /// What a start reads of each feed, as the shell reads it. `told` is `FEED_LAST_FIX_MS`.
    pub fn feed_last(db: &Connection, told: &[(SourceId, i64)]) -> Vec<FeedLastRow> {
        let mut hours = db.prepare(FEED_LAST_HOURS).unwrap();
        let hours: Vec<(String, i64, i64)> =
            hours.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect();
        let mut stored = db.prepare(FEED_LAST).unwrap();
        let mark = |r: &Row| Ok((r.get(0)?, FeedMark { last_ms: r.get(1)?, hour_ms: r.get(2)?, fixes: r.get(3)? }));
        let stored: Vec<(String, FeedMark)> = stored.query_map([], mark).unwrap().map(Result::unwrap).collect();
        let row = |source: SourceId| FeedLastRow {
            source,
            hour: hours.iter().find(|r| r.0 == source.name()).map(|r| (r.1, r.2)),
            stored: stored.iter().find(|r| r.0 == source.name()).map(|r| r.1),
            told_ms: told.iter().find(|(s, _)| *s == source).map(|(_, ms)| *ms),
        };
        SourceId::ALL.map(row).to_vec()
    }

    /// The `source_hours` rows of `hour_ms`, as a start reads them.
    pub fn source_hours(db: &Connection, hour_ms: i64) -> Vec<SourceHourRow> {
        let mut q = db.prepare(&format!("SELECT {HOUR_COLUMNS} FROM source_hours WHERE hour_ms = ?")).unwrap();
        let row = |r: &Row| {
            Ok(SourceHourRow {
                hour_ms: r.get(0)?,
                source: r.get(1)?,
                polls: r.get(2)?,
                errors: r.get(3)?,
                fixes: r.get(4)?,
                compared: r.get(5)?,
                outliers: r.get(6)?,
                dev_p50_m: r.get(7)?,
                dev_p90_m: r.get(8)?,
                age_p50_s: r.get(9)?,
            })
        };
        q.query_map([hour_ms], row).unwrap().map(Result::unwrap).collect()
    }

    /// Runs the flight, route, segment and feed writes, as `shell::apply` does, and skips the
    /// rest.
    pub fn apply(db: &Connection, writes: &[Write]) {
        for w in writes {
            match w {
                Write::UpsertFlight { row: r, renamed } => {
                    let sql = upsert_flight(*renamed);
                    db.execute(
                        &sql,
                        params![
                            r.icao,
                            r.started_ms,
                            r.callsign,
                            r.reg,
                            r.type_code,
                            r.takeoff_ms,
                            r.landed_ms,
                            r.status,
                            r.origin,
                            r.dest,
                            r.max_alt_ft,
                            r.dist_km,
                            r.last_ms,
                            r.last_lat,
                            r.last_lon,
                            r.last_alt_ft,
                            r.touch_and_goes
                        ],
                    )
                    .unwrap();
                }
                Write::UpsertSegment { icao, started_ms, ended_ms, points_json } => {
                    db.execute(UPSERT_SEGMENT, params![icao.0, started_ms, ended_ms, points_json]).unwrap();
                }
                Write::UpsertRoute { row: r } => {
                    db.execute(
                        UPSERT_ROUTE,
                        params![
                            r.callsign,
                            r.origin,
                            r.dest,
                            r.seen,
                            r.weight,
                            r.last_ms,
                            r.prev_ms,
                            r.dur_s,
                            r.dur_n,
                            r.dep_min,
                            r.days,
                            r.departures
                        ],
                    )
                    .unwrap();
                }
                Write::UpsertHabitScore { row: r } => {
                    db.execute(UPSERT_HABIT_SCORE, params![r.day_ms, r.listed, r.in_window, r.outside, r.unheard])
                        .unwrap();
                }
                Write::DeleteRoute { callsign, origin, dest } => {
                    db.execute(DELETE_ROUTE, params![callsign, origin, dest]).unwrap();
                }
                Write::UpsertFeedLast { source, mark } => {
                    db.execute(UPSERT_FEED_LAST, params![source.name(), mark.last_ms, mark.hour_ms, mark.fixes])
                        .unwrap();
                }
                Write::UpsertSourceHour {
                    hour_ms,
                    source,
                    polls,
                    errors,
                    fixes,
                    compared,
                    outliers,
                    dev_p50_m,
                    dev_p90_m,
                    age_p50_s,
                } => {
                    db.execute(
                        UPSERT_SOURCE_HOUR,
                        params![
                            hour_ms,
                            source.name(),
                            polls,
                            errors,
                            fixes,
                            compared,
                            outliers,
                            dev_p50_m,
                            dev_p90_m,
                            age_p50_s
                        ],
                    )
                    .unwrap();
                }
                Write::UpsertScore { row: r } => {
                    db.execute(
                        UPSERT_SCORE,
                        params![
                            r.day_ms,
                            r.source,
                            r.bucket,
                            r.checkpoint,
                            r.n,
                            r.ok,
                            r.eta_n,
                            r.eta_5,
                            r.eta_10,
                            r.eta_20,
                            r.eta_abs_s,
                            r.eta_bias_s
                        ],
                    )
                    .unwrap();
                }
                Write::UpsertInferred { row: r } => {
                    db.execute(
                        UPSERT_INFERRED,
                        params![
                            r.icao,
                            r.since_ms,
                            r.started_ms,
                            r.airport,
                            r.how,
                            r.last_lat,
                            r.last_lon,
                            r.last_alt_ft,
                            r.callsign,
                            r.reg,
                            r.type_code,
                            r.category
                        ],
                    )
                    .unwrap();
                }
                Write::DeleteInferred { icao } => {
                    db.execute(DELETE_INFERRED, params![i64::from(icao.0)]).unwrap();
                }
                Write::InsertMiss { row: r } => {
                    db.execute(
                        INSERT_MISS,
                        params![
                            r.landed_ms,
                            r.icao,
                            r.checkpoint,
                            r.started_ms,
                            r.callsign,
                            r.origin,
                            r.predicted,
                            r.actual,
                            r.source,
                            r.bucket,
                            r.at_ms,
                            r.eta_error_s
                        ],
                    )
                    .unwrap();
                }
                _ => {}
            }
        }
    }

    /// The tallies of the days from `since_ms` on, as a start reads them.
    pub fn scores(db: &Connection, since_ms: i64) -> Vec<ScoreRow> {
        let mut q = db.prepare(RESTORE_SCORES).unwrap();
        let row = |r: &Row| {
            Ok(ScoreRow {
                day_ms: r.get("day_ms")?,
                source: r.get("source")?,
                bucket: r.get("bucket")?,
                checkpoint: r.get("checkpoint")?,
                n: r.get("n")?,
                ok: r.get("ok")?,
                eta_n: r.get("eta_n")?,
                eta_5: r.get("eta_5")?,
                eta_10: r.get("eta_10")?,
                eta_20: r.get("eta_20")?,
                eta_abs_s: r.get("eta_abs_s")?,
                eta_bias_s: r.get("eta_bias_s")?,
            })
        };
        q.query_map([since_ms], row).unwrap().map(Result::unwrap).collect()
    }

    /// The latest `limit` misses, as a start reads them.
    pub fn misses(db: &Connection, limit: usize) -> Vec<MissRow> {
        let mut q = db.prepare(RESTORE_MISSES).unwrap();
        let row = |r: &Row| {
            Ok(MissRow {
                landed_ms: r.get("landed_ms")?,
                icao: r.get("icao")?,
                checkpoint: r.get("checkpoint")?,
                started_ms: r.get("started_ms")?,
                callsign: r.get("callsign")?,
                origin: r.get("origin")?,
                predicted: r.get("predicted")?,
                actual: r.get("actual")?,
                source: r.get("source")?,
                bucket: r.get("bucket")?,
                at_ms: r.get("at_ms")?,
                eta_error_s: r.get("eta_error_s")?,
            })
        };
        q.query_map([limit as i64], row).unwrap().map(Result::unwrap).collect()
    }

    /// The stored routes flown since `since_ms`, as a start reads them: page by page.
    pub fn routes(db: &Connection, since_ms: i64) -> Vec<RouteRow> {
        route_pages(db, since_ms, ROUTES_PAGE).into_iter().flatten().collect()
    }

    /// The pages a start reads, each of at most `page` routes.
    pub fn route_pages(db: &Connection, since_ms: i64, page: usize) -> Vec<Vec<RouteRow>> {
        let mut q = db.prepare(RESTORE_ROUTES_PAGE).unwrap();
        let row = |r: &Row| {
            Ok(RouteRow {
                callsign: r.get("callsign")?,
                origin: r.get("origin")?,
                dest: r.get("dest")?,
                seen: r.get("seen")?,
                weight: r.get("weight")?,
                last_ms: r.get("last_ms")?,
                prev_ms: r.get("prev_ms")?,
                dur_s: r.get("dur_s")?,
                dur_n: r.get("dur_n")?,
                dep_min: r.get("dep_min")?,
                days: r.get("days")?,
                departures: r.get("departures")?,
            })
        };
        let mut pages: Vec<Vec<RouteRow>> = Vec::new();
        loop {
            let after =
                pages.last().and_then(|p| p.last()).map(|r| (r.callsign.clone(), r.origin.clone(), r.dest.clone()));
            let (callsign, origin, dest) = after.unwrap_or_default();
            let rows: Vec<RouteRow> = q
                .query_map(params![callsign, origin, dest, since_ms, page as i64], row)
                .unwrap()
                .map(Result::unwrap)
                .collect();
            let last = rows.len() < page;
            if !rows.is_empty() {
                pages.push(rows);
            }
            if last {
                return pages;
            }
        }
    }

    fn flight(r: &Row) -> rusqlite::Result<FlightRow> {
        Ok(FlightRow {
            icao: r.get("icao")?,
            started_ms: r.get("started_ms")?,
            callsign: r.get("callsign")?,
            reg: r.get("reg")?,
            type_code: r.get("type_code")?,
            takeoff_ms: r.get("takeoff_ms")?,
            landed_ms: r.get("landed_ms")?,
            status: r.get("status")?,
            origin: r.get("origin")?,
            dest: r.get("dest")?,
            max_alt_ft: r.get("max_alt_ft")?,
            dist_km: r.get("dist_km")?,
            last_ms: r.get("last_ms")?,
            last_lat: r.get("last_lat")?,
            last_lon: r.get("last_lon")?,
            last_alt_ft: r.get("last_alt_ft")?,
            touch_and_goes: r.get("touch_and_goes")?,
        })
    }

    /// Stores a stay at `at`, as `UPSERT_STAY` does, open when `ended_ms` is `None`.
    pub fn stay(db: &Connection, icao: i64, started_ms: i64, at: (f64, f64), ground: bool, ended_ms: Option<i64>) {
        let none = None::<String>;
        db.execute(
            UPSERT_STAY,
            params![icao, started_ms, at.0, at.1, ground, started_ms, ended_ms, none, none, none, none, 0],
        )
        .unwrap();
    }

    /// `FIRST_STANDS`, as a start reads it.
    pub fn stands(db: &Connection, since_ms: i64) -> Vec<StandRow> {
        let mut q = db.prepare(FIRST_STANDS).unwrap();
        let row = |r: &Row| {
            Ok(StandRow {
                icao: r.get("icao")?,
                started_ms: r.get("started_ms")?,
                lat: r.get("lat")?,
                lon: r.get("lon")?,
            })
        };
        q.query_map([since_ms], row).unwrap().map(Result::unwrap).collect()
    }

    /// `LAST_HEARD`, as a start reads it.
    pub fn last_heard(db: &Connection) -> Vec<crate::flight::LastHeardRow> {
        let mut q = db.prepare(LAST_HEARD).unwrap();
        let row = |r: &Row| {
            Ok(crate::flight::LastHeardRow {
                icao: r.get("icao")?,
                at_ms: r.get("at_ms")?,
                lat: r.get("lat")?,
                lon: r.get("lon")?,
                alt_ft: r.get("alt_ft")?,
            })
        };
        q.query_map([], row).unwrap().map(Result::unwrap).collect()
    }

    /// What a start does with the legs stored as lost: `LOST_THEN_LEFT`, then
    /// `LAND_WHERE_LEFT` for each that `flight::landed_where_left` keeps. How many it ended.
    pub fn land_where_left(db: &Connection) -> usize {
        let lost: Vec<crate::flight::LostRow> = {
            let mut q = db.prepare(LOST_THEN_LEFT).unwrap();
            let row = |r: &Row| {
                Ok(crate::flight::LostRow {
                    icao: r.get("icao")?,
                    started_ms: r.get("started_ms")?,
                    last_lat: r.get("last_lat")?,
                    last_lon: r.get("last_lon")?,
                    left_from: r.get("left_from")?,
                })
            };
            let binds = params![crate::flight::LOST_THEN_LEFT_MAX_FT, crate::flight::RECENT_MS];
            q.query_map(binds, row).unwrap().map(Result::unwrap).collect()
        };
        let landed = crate::flight::landed_where_left(&lost);
        for (icao, started_ms, airport) in &landed {
            db.execute(LAND_WHERE_LEFT, params![airport, icao, started_ms]).unwrap();
        }
        landed.len()
    }

    pub fn flights(db: &Connection, sql: &str, binds: &[&dyn ToSql]) -> Vec<FlightRow> {
        let mut q = db.prepare(sql).unwrap();
        q.query_map(params_from_iter(binds), flight).unwrap().map(Result::unwrap).collect()
    }

    /// SQLite's plan for a statement, one line per step.
    pub fn plan(db: &Connection, sql: &str, binds: &[&dyn ToSql]) -> String {
        let mut q = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let steps: Vec<String> =
            q.query_map(params_from_iter(binds), |r| r.get::<_, String>(3)).unwrap().map(Result::unwrap).collect();
        steps.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::{Connection, params};

    use super::*;
    use crate::model::SourceId;
    use crate::tracker::FeedMark;

    /// The `stays` table as every database made before `reg` was stored has it.
    const FIRST_STAYS: &str = "CREATE TABLE IF NOT EXISTS stays (
        icao INTEGER NOT NULL, started_ms INTEGER NOT NULL, lat REAL NOT NULL, lon REAL NOT NULL,
        ground INTEGER NOT NULL, last_seen_ms INTEGER NOT NULL, ended_ms INTEGER, callsign TEXT,
        PRIMARY KEY (icao, started_ms)) WITHOUT ROWID";

    /// The `segments` table as every database made before `simplifier` has it.
    const FIRST_SEGMENTS: &str = "CREATE TABLE IF NOT EXISTS segments (
        icao INTEGER NOT NULL, started_ms INTEGER NOT NULL, ended_ms INTEGER NOT NULL, points TEXT NOT NULL,
        PRIMARY KEY (icao, started_ms)) WITHOUT ROWID";
    /// The write of the code that made such a table, which a rollback runs again.
    const FIRST_UPSERT_SEGMENT: &str = "INSERT INTO segments (icao, started_ms, ended_ms, points) VALUES (?, ?, ?, ?) \
        ON CONFLICT (icao, started_ms) DO UPDATE SET ended_ms = excluded.ended_ms, points = excluded.points";

    fn columns(db: &Connection, table: Table) -> Vec<String> {
        let mut q = db.prepare(table.info()).unwrap();
        q.query_map([], |r| r.get::<_, String>("name")).unwrap().map(Result::unwrap).collect()
    }

    /// What `Hub::new` does: create, read the columns, add the missing ones. Returns how
    /// many it added to `stays`.
    fn open(db: &Connection) -> usize {
        for ddl in SCHEMA {
            db.execute(ddl, []).unwrap();
        }
        let mut added = [0; 3];
        for (i, table) in Table::ALL.into_iter().enumerate() {
            let steps = migrations(table, &columns(db, table));
            for step in &steps {
                db.execute(step, []).unwrap();
            }
            added[i] = steps.len();
        }
        added[0]
    }

    fn simplifiers(db: &Connection) -> Vec<(i64, i64)> {
        let mut q = db.prepare("SELECT started_ms, simplifier FROM segments ORDER BY started_ms").unwrap();
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
    }

    #[test]
    fn a_segment_says_which_simplifier_cut_it_and_an_older_one_reads_as_the_first() {
        assert!(UPSERT_SEGMENT.contains(&format!("VALUES (?, ?, ?, ?, {})", crate::track::SIMPLIFIER)));
        let db = Connection::open_in_memory().unwrap();
        db.execute(FIRST_SEGMENTS, []).unwrap();
        db.execute(FIRST_UPSERT_SEGMENT, params![0x4ca6fb, 1_000, 2_000, "[]"]).unwrap();
        assert!(db.prepare(SEGMENTS_BETWEEN).is_err(), "the old table lacks the column");
        open(&db);
        assert_eq!(columns(&db, Table::Segments).last().map(String::as_str), Some("simplifier"));
        assert_eq!(migrations(Table::Segments, &columns(&db, Table::Segments)), [""; 0]);
        db.execute(UPSERT_SEGMENT, params![0x4ca6fb, 3_000, 4_000, "[]"]).unwrap();
        // After a rollback the code before the column writes on: its rows are the first
        // simplifier's, and one it writes over a newer row is its own again.
        db.execute(FIRST_UPSERT_SEGMENT, params![0x4ca6fb, 5_000, 6_000, "[]"]).unwrap();
        assert_eq!(simplifiers(&db), [(1_000, 0), (3_000, 1), (5_000, 0)]);
        db.execute(UPSERT_SEGMENT, params![0x4ca6fb, 5_000, 6_500, "[]"]).unwrap();
        assert_eq!(simplifiers(&db), [(1_000, 0), (3_000, 1), (5_000, 1)]);
    }

    /// The `routes` table as every database made before `departures` has it, and the write of
    /// the code that made it, which a rollback runs again.
    const FIRST_ROUTES: &str = "CREATE TABLE IF NOT EXISTS routes (
        callsign TEXT NOT NULL, origin TEXT NOT NULL, dest TEXT NOT NULL, seen INTEGER NOT NULL,
        weight REAL NOT NULL, last_ms INTEGER NOT NULL, prev_ms INTEGER, dur_s REAL,
        dur_n INTEGER NOT NULL DEFAULT 0, dep_min REAL NOT NULL, days INTEGER NOT NULL,
        PRIMARY KEY (callsign, origin, dest)) WITHOUT ROWID";
    const FIRST_UPSERT_ROUTE: &str = "INSERT INTO routes \
        (callsign, origin, dest, seen, weight, last_ms, prev_ms, dur_s, dur_n, dep_min, days) \
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (callsign, origin, dest) DO UPDATE SET \
        seen = excluded.seen, weight = excluded.weight, last_ms = excluded.last_ms, prev_ms = excluded.prev_ms, \
        dur_s = excluded.dur_s, dur_n = excluded.dur_n, dep_min = excluded.dep_min, days = excluded.days";

    #[test]
    fn a_route_gains_its_departures_and_one_an_older_build_wrote_since_reads_as_its_last_two() {
        const MIN: i64 = 60_000;
        const T0: i64 = 1_800_000_000_000;
        let db = Connection::open_in_memory().unwrap();
        db.execute(FIRST_ROUTES, []).unwrap();
        let old = |seen: i64, last_ms: i64, prev_ms: Option<i64>| {
            let write = params!["RYR922", "EGLL", "LEBL", seen, 1.0, last_ms, prev_ms, None::<f64>, 0, 480.0, 1];
            db.execute(FIRST_UPSERT_ROUTE, write).unwrap();
        };
        old(5, T0 + 4 * DAY_MS, Some(T0 + 3 * DAY_MS));
        open(&db);
        assert_eq!(columns(&db, Table::Routes).join(", "), ROUTE_COLUMNS);
        assert_eq!(migrations(Table::Routes, &columns(&db, Table::Routes)), [""; 0]);

        let held = || {
            let mut routes = crate::routes::Routes::default();
            routes.restore(&testing::routes(&db, 0), T0 + 9 * DAY_MS);
            routes
        };
        let left = |routes: &crate::routes::Routes| -> Vec<i64> {
            routes.all()[0].departures().map(|m| (i64::from(m) * MIN - T0) / DAY_MS).collect()
        };
        let mut routes = held();
        assert_eq!((left(&routes), routes.all()[0].flown_before_those()), (vec![4, 3], true));
        // This build learns the next flight and writes all three.
        let find = |code: &str| crate::airports::find(code).unwrap();
        let row = routes.learn(&crate::routes::Observation {
            callsign: crate::routes::Callsign::parse("RYR922").unwrap(),
            origin: find("EGLL"),
            dest: find("LEBL"),
            left_ms: T0 + 5 * DAY_MS,
            duration_s: None,
        });
        testing::apply(&db, &[crate::tracker::Write::UpsertRoute { row: Box::new(row) }]);
        assert_eq!(left(&held()), [5, 4, 3]);
        // A rollback writes two more and leaves the column as it was: what it says is old, and
        // the days it does not name are not days without a flight.
        old(8, T0 + 7 * DAY_MS, Some(T0 + 6 * DAY_MS));
        assert_eq!((left(&held()), held().all()[0].flown_before_those()), (vec![7, 6], true));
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
        assert_eq!(migrations(Table::Stays, &["icao", "reg", "category"]).len(), 2);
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
        assert_eq!(columns(&db, Table::Stays).join(", "), STAY_COLUMNS);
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
    fn a_start_reads_each_feeds_last_hour_with_a_fix_and_its_count() {
        let db = testing::open();
        let hour = |hour_ms: i64, source: &str, fixes: i64| {
            db.execute(UPSERT_SOURCE_HOUR, params![hour_ms, source, 1, 0, fixes, 0, 0, 1.5, 2.5, 4.0]).unwrap();
        };
        // Written out of order, with a later hour that counts no fix.
        hour(7_200_000, "opensky", 40);
        hour(3_600_000, "opensky", 90);
        hour(10_800_000, "opensky", 0);
        hour(3_600_000, "adsb.fi", 5);
        db.execute(UPSERT_FEED_LAST, params!["adsb.fi", 1, 2, 3]).unwrap();
        db.execute(UPSERT_FEED_LAST, params!["adsb.fi", 4_000_000, 3_600_000, 5]).unwrap();
        let rows = testing::feed_last(&db, &[]);
        let of = |source: SourceId| rows.iter().find(|r| r.source == source).map(|r| (r.hour, r.stored));
        assert_eq!(of(SourceId::OpenSky), Some((Some((7_200_000, 40)), None)));
        let mark = FeedMark { last_ms: 4_000_000, hour_ms: 3_600_000, fixes: 5 };
        assert_eq!(of(SourceId::AdsbFi), Some((Some((3_600_000, 5)), Some(mark))));
        assert_eq!(of(SourceId::AdsbLol), Some((None, None)));
    }

    fn leg(icao: i64, started_ms: i64, callsign: Option<&str>, status: i64, last_ms: i64) -> crate::flight::FlightRow {
        crate::flight::FlightRow {
            icao,
            started_ms,
            callsign: callsign.map(str::to_string),
            reg: Some("EI-DYX".into()),
            type_code: Some("B738".into()),
            takeoff_ms: Some(started_ms + 20_000),
            landed_ms: None,
            status,
            origin: Some("EGLL".into()),
            dest: None,
            max_alt_ft: Some(36_000),
            dist_km: 812.4,
            last_ms,
            last_lat: 48.1,
            last_lon: 2.5,
            last_alt_ft: Some(12_000),
            touch_and_goes: 0,
        }
    }

    #[test]
    fn flight_rows_round_trip_and_a_plain_write_keeps_the_callsign() {
        use crate::tracker::Write;
        let db = testing::open();
        let write = |row: &crate::flight::FlightRow, renamed: bool| {
            testing::apply(&db, &[Write::UpsertFlight { row: Box::new(row.clone()), renamed }]);
        };
        let opened = leg(0x4ca6fb, 1_000, Some("RYR922"), 0, 21_000);
        write(&opened, false);
        let all = format!("SELECT {FLIGHT_COLUMNS} FROM flights ORDER BY icao, started_ms");
        assert_eq!(testing::flights(&db, &all, &[]), std::slice::from_ref(&opened));
        // Closing writes every column but the callsign, which only a rename sets.
        let mut closed = crate::flight::FlightRow {
            status: 1,
            landed_ms: Some(90_000),
            dest: Some("LEBL".into()),
            last_ms: 90_000,
            last_alt_ft: Some(0),
            touch_and_goes: 1,
            callsign: Some("RYR9ZZ".into()),
            ..opened.clone()
        };
        write(&closed, false);
        let stored = testing::flights(&db, &all, &[]);
        assert_eq!(stored, [crate::flight::FlightRow { callsign: Some("RYR922".into()), ..closed.clone() }]);
        write(&closed, true);
        assert_eq!(testing::flights(&db, &all, &[]), [closed.clone()]);
        closed.callsign = None;
        write(&leg(0x4ca6fb, 500, None, 2, 700), false);
        assert_eq!(
            testing::flights(&db, FLIGHTS_OF_AIRCRAFT, &[&0x4ca6fb, &i64::MAX, &1]),
            [testing::flights(&db, &all, &[])[1].clone()]
        );
        assert_eq!(testing::flights(&db, FLIGHT_BY_KEY, &[&0x4ca6fb, &500]).len(), 1);
        assert_eq!(testing::flights(&db, FLIGHT_BY_KEY, &[&0x4ca6fb, &501]).len(), 0);
    }

    #[test]
    fn a_callsign_is_found_through_its_index_and_an_aircraft_through_the_key() {
        use crate::tracker::Write;
        let db = testing::open();
        for (i, callsign) in [Some("RYR922"), Some("BAW117"), None, Some("RYR922"), Some("SHT117")].iter().enumerate() {
            let row = leg(0x400000 + i as i64, 1_000 * i as i64, *callsign, 1, 5_000);
            testing::apply(&db, &[Write::UpsertFlight { row: Box::new(row), renamed: false }]);
        }
        let two = flights_of_callsigns(2);
        let found = testing::flights(&db, &two, &[&"BAW117", &"SHT117", &i64::MAX, &10]);
        assert_eq!(found.iter().map(|f| f.started_ms).collect::<Vec<_>>(), [4_000, 1_000]);
        let one = flights_of_callsigns(1);
        assert_eq!(testing::flights(&db, &one, &[&"RYR922", &i64::MAX, &1])[0].started_ms, 3_000);
        // A page: what began before a time.
        assert_eq!(testing::flights(&db, &one, &[&"RYR922", &3_000, &5])[0].started_ms, 0);
        assert_eq!(testing::flights(&db, FLIGHTS_OF_AIRCRAFT, &[&0x400003, &3_000, &5]).len(), 0);
        // The legs that may overlap a span: begun by its end and heard since its start.
        let between = flights_of_callsigns_between(2);
        let started = |rows: Vec<crate::flight::FlightRow>| rows.iter().map(|f| f.started_ms).collect::<Vec<_>>();
        assert_eq!(started(testing::flights(&db, &between, &[&"BAW117", &"SHT117", &3_999, &0])), [1_000]);
        assert_eq!(started(testing::flights(&db, &between, &[&"BAW117", &"SHT117", &9_000, &5_001])), [0i64; 0]);
        assert_eq!(started(testing::flights(&db, FLIGHTS_OF_AIRCRAFT_BETWEEN, &[&0x400001, &1_000, &5_000])), [1_000]);
        assert_eq!(started(testing::flights(&db, FLIGHTS_OF_AIRCRAFT_BETWEEN, &[&0x400001, &999, &0])), [0i64; 0]);
        for (sql, plan) in [
            (two.as_str(), testing::plan(&db, &two, &[&"BAW117", &"SHT117", &i64::MAX, &10])),
            (one.as_str(), testing::plan(&db, &one, &[&"RYR922", &i64::MAX, &1])),
            (between.as_str(), testing::plan(&db, &between, &[&"BAW117", &"SHT117", &1, &1])),
        ] {
            assert!(plan.contains("USING INDEX flights_callsign"), "{sql}: {plan}");
        }
        let plan = testing::plan(&db, FLIGHTS_OF_AIRCRAFT, &[&1, &i64::MAX, &1]);
        assert!(plan.contains("SEARCH flights USING PRIMARY KEY (icao=? AND started_ms<?)"), "{plan}");
        // A start reads the legs in the air and the recent ones, and counts today's.
        assert_eq!(testing::flights(&db, RESTORE_FLIGHTS, &[&5_001]).len(), 0);
        assert_eq!(testing::flights(&db, RESTORE_FLIGHTS, &[&5_000]).len(), 5);
        let n: i64 = db.query_row(COUNT_FLIGHTS_SINCE, [2_000], |r| r.get("n")).unwrap();
        assert_eq!(n, 3);
        assert_eq!(db.execute(PURGE_FLIGHTS, [5_000]).unwrap(), 0);
        assert_eq!(db.execute(PURGE_FLIGHTS, [5_001]).unwrap(), 5);
    }

    /// Prints what a stored leg takes, table and callsign index together.
    #[test]
    #[ignore = "measurement: cargo test flight_storage -- --ignored --nocapture"]
    fn flight_storage() {
        use crate::tracker::Write;
        let db = testing::open();
        let pages = |db: &Connection| db.query_row("PRAGMA page_count", [], |r| r.get::<_, i64>(0)).unwrap();
        let page: i64 = db.query_row("PRAGMA page_size", [], |r| r.get(0)).unwrap();
        let empty = pages(&db);
        let legs = 100_000;
        db.execute_batch("BEGIN").unwrap();
        for i in 0..legs {
            // 20,000 aircraft with 5 legs each, written at take-off and again at landing.
            let (icao, started) = (0x400000 + (i * 7919) % 20_000, 1_800_000_000_000 + i * 86_400);
            let opened = leg(icao, started, Some(&format!("RYR{}", i % 9_000)), 0, started + 20_000);
            let closed = crate::flight::FlightRow {
                status: 1,
                landed_ms: Some(started + 7_000_000),
                dest: Some("LEBL".into()),
                last_ms: started + 7_000_000,
                ..opened.clone()
            };
            for row in [opened, closed] {
                testing::apply(&db, &[Write::UpsertFlight { row: Box::new(row), renamed: false }]);
            }
        }
        db.execute_batch("COMMIT; VACUUM").unwrap();
        let bytes = (pages(&db) - empty) * page;
        println!("{legs} legs: {bytes} bytes, {} a leg", bytes / legs);
    }

    #[test]
    fn a_start_reads_the_routes_a_page_at_a_time_each_once_and_in_key_order() {
        let db = testing::open();
        let route = |callsign: &str, dest: &str, last_ms: i64| {
            db.execute(
                UPSERT_ROUTE,
                params![callsign, "EGLL", dest, 1, 1.0, last_ms, None::<i64>, None::<f64>, 0, 0.0, 1, None::<String>],
            )
            .unwrap();
        };
        // 23 routes flown since the bound and 4 from before it, among them.
        for n in 0..27 {
            let dest = ["LEBL", "KJFK", "LEGE"][n % 3];
            route(&format!("RYR{}", 900 + n / 3), dest, if n % 7 == 3 { 999 } else { 1_000 + n as i64 });
        }
        let pages = testing::route_pages(&db, 1_000, 5);
        assert_eq!(pages.iter().map(Vec::len).collect::<Vec<_>>(), [5, 5, 5, 5, 3]);
        let keys: Vec<(String, String)> =
            pages.iter().flatten().map(|r| (r.callsign.clone(), r.dest.clone())).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!((keys.len(), &keys), (23, &sorted), "each route once, in the order of the key");
        assert!(pages.iter().flatten().all(|r| r.last_ms >= 1_000));
        // A page of exactly the rows left is followed by an empty one, not by a second reading.
        assert_eq!(testing::route_pages(&db, 1_000, 23).len(), 1);
        assert_eq!(testing::routes(&db, 1_000).len(), 23);
        // Each page starts where the last ended, by the key, and sorts nothing.
        let plan = testing::plan(&db, RESTORE_ROUTES_PAGE, &[&"RYR903", &"EGLL", &"KJFK", &1_000, &5]);
        assert!(plan.contains("SEARCH routes USING PRIMARY KEY") && !plan.contains("B-TREE"), "{plan}");
    }

    /// The archive tables on a real SQLite, with the two days of `tests/fixtures/archive`.
    #[test]
    fn archive_legs_are_stored_apart_and_found_by_aircraft_and_callsign() {
        use crate::archive::tests::{CROSSING_MS, two_days};
        use crate::archive::{Stored, decode, encode, from_hex};
        let db = testing::open();
        let (first, second) = two_days();
        let stored = |legs: &[crate::archive::Leg]| -> Vec<Stored> {
            legs.iter().map(|l| Stored { row: l.row.clone(), track: encode(&l.points) }).collect()
        };
        testing::archive_store(
            &db,
            &stored(&first),
            20_812,
            Some((20_812, "v2026.12.25-planes-readsb-prod-0", [1, 1, 34, 399])),
        );
        // Before the next day comes, the flight in the air at midnight is in no table.
        let of_aircraft =
            |db: &Connection| testing::flights(db, ARCHIVE_FLIGHTS_OF_AIRCRAFT, &[&0x4d20f6, &i64::MAX, &20]);
        assert_eq!(of_aircraft(&db), vec![first[0].row.clone()]);
        testing::archive_store(
            &db,
            &stored(&second),
            20_813,
            Some((20_813, "v2026.12.26-planes-readsb-prod-0", [1, 1, 59, 669])),
        );
        // Twice is once: a leg that is imported again replaces itself.
        testing::archive_store(&db, &stored(&second), 20_813, None);
        assert_eq!(of_aircraft(&db), vec![second[0].row.clone(), first[0].row.clone()]);
        assert_eq!(
            testing::flights(&db, ARCHIVE_FLIGHT_BY_KEY, &[&0x4d20f6, &CROSSING_MS]),
            vec![second[0].row.clone()]
        );
        let by_callsign = archive_flights_of_callsigns(2);
        assert_eq!(
            testing::flights(&db, &by_callsign, &[&"VJT861", &"VJT0861", &i64::MAX, &1]),
            vec![second[0].row.clone()]
        );
        let plan = testing::plan(&db, &by_callsign, &[&"VJT861", &"VJT0861", &i64::MAX, &1]);
        assert!(plan.contains("USING INDEX archive_flights_callsign"), "{plan}");
        let plan = testing::plan(&db, ARCHIVE_FLIGHTS_OF_AIRCRAFT, &[&1, &i64::MAX, &1]);
        assert!(plan.contains("SEARCH archive_flights USING PRIMARY KEY (icao=? AND started_ms<?)"), "{plan}");
        // The track comes back as hex digits and unpacks to the points that went in.
        let hex = testing::archive_track(&db, 0x4d20f6, CROSSING_MS).expect("a track");
        assert_eq!(from_hex(&hex).and_then(|b| decode(&b)).map(|p| p.len()), Some(second[0].points.len()));
        assert_eq!(testing::archive_track(&db, 0x4d20f6, CROSSING_MS + 1), None);
        let days: Vec<(i64, String, i64)> = db
            .prepare(ARCHIVE_DAYS)
            .unwrap()
            .query_map([], |r| Ok((r.get("day")?, r.get("release")?, r.get("flights")?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            days,
            [
                (20_812, "v2026.12.25-planes-readsb-prod-0".to_string(), 1),
                (20_813, "v2026.12.26-planes-readsb-prod-0".to_string(), 1)
            ]
        );
        // What this backend heard is in other tables, and its purges never reach the archive.
        assert!(testing::flights(&db, FLIGHTS_OF_AIRCRAFT, &[&0x4d20f6, &i64::MAX, &20]).is_empty());
        for purge in [PURGE_FLIGHTS, PURGE_SEGMENTS, PURGE_STAYS] {
            assert_eq!(db.execute(purge, [i64::MAX]).unwrap(), 0, "{purge}");
        }
        assert_eq!(of_aircraft(&db).len(), 2);
        // A page of the archive: what began before a time.
        let before = testing::flights(&db, ARCHIVE_FLIGHTS_OF_AIRCRAFT, &[&0x4d20f6, &CROSSING_MS, &20]);
        assert_eq!(before, vec![first[0].row.clone()]);
        // Deleting a day takes its legs, their tracks and its listing, and leaves the other day.
        let n: i64 = db.query_row(COUNT_ARCHIVE_DAY, [20_813], |r| r.get("n")).unwrap();
        assert_eq!(n, 1);
        let deleted: Vec<usize> = DELETE_ARCHIVE_DAY.iter().map(|sql| db.execute(sql, [20_813]).unwrap()).collect();
        assert_eq!(deleted, [1, 1, 1]);
        assert_eq!(of_aircraft(&db), vec![first[0].row.clone()]);
        assert_eq!(testing::archive_track(&db, 0x4d20f6, CROSSING_MS), None);
        assert!(testing::archive_track(&db, 0x4d20f6, first[0].row.started_ms).is_some());
        let left: i64 = db.query_row("SELECT count(*) FROM archive_days", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 1);
        assert_eq!(db.execute(DELETE_ARCHIVE_DAY[1], [20_813]).unwrap(), 0);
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
