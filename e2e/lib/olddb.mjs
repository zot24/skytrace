// Turns a Durable Object's database into one made by the backend's first schema: a `stays`
// table without `reg`, `type_code`, `category` and `expired`, and no `flights` table. The
// Worker must be stopped. The next start has to migrate it.
import { DatabaseSync } from 'node:sqlite';

// The `stays` table as the first deployed backend created it (FIRST_STAYS in backend/src/store.rs).
const FIRST_STAYS = `CREATE TABLE stays (
  icao INTEGER NOT NULL, started_ms INTEGER NOT NULL, lat REAL NOT NULL, lon REAL NOT NULL,
  ground INTEGER NOT NULL, last_seen_ms INTEGER NOT NULL, ended_ms INTEGER, callsign TEXT,
  PRIMARY KEY (icao, started_ms)) WITHOUT ROWID`;

/** @param {{icao: string, started_ms: number, lat: number, lon: number, last_seen_ms: number, ended_ms: number | null, callsign: string | null}[]} stays */
export function makeOldDatabase(file, stays) {
  const db = new DatabaseSync(file);
  try {
    db.exec('DROP TABLE IF EXISTS flights');
    db.exec('DROP TABLE IF EXISTS stays');
    db.exec(FIRST_STAYS);
    const insert = db.prepare('INSERT INTO stays (icao, started_ms, lat, lon, ground, last_seen_ms, ended_ms, callsign) VALUES (?, ?, ?, ?, 1, ?, ?, ?)');
    for (const s of stays) insert.run(parseInt(s.icao, 16), s.started_ms, s.lat, s.lon, s.last_seen_ms, s.ended_ms, s.callsign);
    return db.prepare('PRAGMA table_info(stays)').all().map((c) => c.name);
  } finally {
    db.close();
  }
}

/** The columns of a table and its row count, read from the stopped database. */
export function inspect(file, table) {
  const db = new DatabaseSync(file, { readOnly: true });
  try {
    return {
      columns: db.prepare(`PRAGMA table_info(${table})`).all().map((c) => c.name),
      rows: db.prepare(`SELECT count(*) AS n FROM ${table}`).get().n,
    };
  } finally {
    db.close();
  }
}
