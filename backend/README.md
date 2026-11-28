# skytrace backend

This Worker polls three free feeds for live aircraft positions around the world. For each aircraft it picks one fix, the most accurate one the feeds agree on, and serves it. It also records where each aircraft stood still and for how long, and keeps the flown track between stops.

It is a Rust crate built with [workers-rs](https://github.com/cloudflare/workers-rs). One Durable Object, `Hub`, holds every aircraft in memory and writes stays, track segments, and per-feed statistics to its SQLite storage. A cron trigger runs one tick a minute.

## Run it

You need Rust with the `wasm32-unknown-unknown` target, `worker-build` 0.9.0, and Wrangler. The backend was tested with Wrangler 4.169.0.

```bash
rustup target add wasm32-unknown-unknown
cargo install worker-build --version 0.9.0 --locked
```

Wrangler 4.129 cannot run this Worker locally. Its `workerd` rejects the `2026-10-01` compatibility date, and it lacks the `tracing` export that workers-rs 0.9 calls on every request.

Run the tests and lints from `backend/`:

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo clippy --target wasm32-unknown-unknown -- -D warnings
```

Start the Worker locally. `--test-scheduled` adds a route that fires the cron handler:

```bash
npx wrangler@4.169.0 dev --test-scheduled --var OPENSKY_EVERY_S:120
curl 'http://127.0.0.1:8789/__scheduled?cron=*+*+*+*+*'
curl 'http://127.0.0.1:8789/v1/aircraft?bbox=-1,51,1,52'
```

`scripts/live-check.sh [ticks]` does the same for a few ticks and prints the per-feed counters, the live aircraft by feed and fix age, and how many open stays lie within 3 km of an airport. Set `WRANGLER` to use a local Wrangler.

Each tick calls the real feeds, so mind the budgets in [Feeds and their terms](#feeds-and-their-terms). A tick takes 43 to 47 s, mostly the adsb.fi round. Wrangler keeps the SQLite state in `.wrangler/state`, so stays survive a restart.

To poll OpenSky with an account, put the client credentials in `.dev.vars` for local runs, or set them with `wrangler secret put` for a deployed Worker:

```
OPENSKY_CLIENT_ID=...
OPENSKY_CLIENT_SECRET=...
```

This repository does not deploy the backend.

## Endpoints

Every response is JSON with `access-control-allow-origin: *`. Bad input gets a `400` with `{"error": "<one line>"}`. A `bbox` is `minLon,minLat,maxLon,maxLat`. When `minLon` is greater than `maxLon`, the box crosses the antimeridian. Without a `bbox`, an endpoint covers the whole world.

| Route | Returns |
|---|---|
| `GET /v1/aircraft?bbox=` | Aircraft whose served fix is at most 180 s old. Each row has `icao`, `callsign`, `reg`, `type`, `lat`, `lon`, `alt_ft`, `ground`, `gs_kt`, `track`, `fix_ms`, `src`, `kind`, `err_m`, `sources`, `agree`, `conflict`, `state`, and `since_ms` when the state is not `moving`. |
| `GET /v1/stationary?bbox=` | Open stays, including aircraft that went silent while parked: `icao`, `callsign`, `lat`, `lon`, `ground`, `since_ms`, `last_seen_ms`. |
| `GET /v1/aircraft/{icao}` | `live` (the row above, or `null` when the fix is older than 180 s), `last` (the last served row at any age), `motion`, each feed's latest fix with its `deviation_m` from the served fix and whether it was an `outlier`, and the last 10 `stays`. `404` when the aircraft is unknown. |
| `GET /v1/aircraft/{icao}/history?from=&to=` | `stays` and `segments` that overlap the window, the open in-memory segment included. `from` and `to` are Unix milliseconds. The default window is the last 24 hours, and the longest is 7 days. |
| `GET /v1/sources` | For each feed: `next_due_ms`, `failures`, `last_error`, and this hour's counters. Then `hours`, the stored `source_hours` rows of the last 24 hours. |
| `GET /health` | Aircraft counts and the last tick's log line. |

`fix_ms` is when the position was measured, not when it was fetched. `err_m` is the estimated error of the served fix at the time of the request, so it grows while the fix ages. `sources` counts the feeds that had a fix younger than 60 s, `agree` counts those that agree with the chosen one, and `conflict` is true when any feed disagreed.

## How one fix is chosen

Feeds mostly disagree because their fixes have different ages. Over Frankfurt, adsb.fi and OpenSky were 694 to 872 m apart as fetched, and 15 to 109 m apart once both were moved to the same instant. So every comparison happens after dead reckoning: each fix moves along its track at its ground speed to the decision time.

Each fix gets an error estimate at that time:

```
err = epu + gs × resolution / 2 + age × (1 m/s + 0.03 × gs)
```

`epu` comes from the ADS-B NACp value when there is one. Otherwise it is 100 m for ADS-B, 250 m for MLAT, 500 m for TIS-B, and 1 km for anything else. Under GPS jamming NACp drops to 0, the ADS-B fix gets 18.5 km, and an MLAT fix wins. `resolution` is 1 s for OpenSky and 0.1 s for the readsb feeds. The age terms are guesses, named in `src/fuse.rs`.

Two fixes agree when they are within `2 × (err_a + err_b) + 100 m`. The chosen fix is the one most other feeds agree with, then the one with the lowest error, then the newest. The fix served last time counts as a half vote. It breaks a tie between two feeds, but two feeds that agree with each other always outvote it.

The served fix time for an aircraft never goes backwards unless the old fix is outvoted. When the previous fix agrees with the best candidate and is newer, it stays served.

Each tick polls adsb.lol's tile straight after adsb.fi polls the same tile. Fixes taken 45 s apart during a turn disagree by kilometres after dead reckoning, so the two feeds have to see a tile at nearly the same time to be compared fairly.

## When an aircraft is stationary

A fix is still when its ground speed is 3 kt or less, or when it has no speed and is on the ground. A fix leaves when its ground speed is 6 kt or more, or when it is farther than `max(75 m, 2 × epu)` from where the aircraft first stood still.

| State | Event | Next state |
|---|---|---|
| Moving | still fix | Settling, anchored at that fix |
| Settling | still for 5 minutes | Stationary. The stay opens at the first still fix. |
| Settling | 3 minutes of silence on the ground | Stationary. Transponders usually go off at the gate, so silence after a ground stop means parked. |
| Settling | 3 minutes of silence in the air | Moving |
| Settling | leaving fix | Moving, or Settling again at the new place if the fix is still |
| Stationary | any fix that does not leave | the same stay, with a new `last_seen_ms` |
| Stationary | leaving fix | Moving. The stay closes at that fix's time. |
| Stationary | silence | the same stay, open for as long as it takes |

A fix that is not newer than the last one is ignored.

Movement between stops is kept as segments of `[t_ms, lat, lon, alt_ft, gs_kt, track]` points. A point is kept when a minute has passed, or the track turned 5°, or the altitude changed 300 ft, or the speed changed 15 kt, as in `collector/`. A segment starts on the first fix that is not still. It closes after 30 minutes, when a stay opens, or when the aircraft is lost. Lost means no fix for 30 minutes while not stationary. On close, Douglas-Peucker simplification at 0.002° keeps the endpoints and the turns.

## Data model

All state lives in memory in `Hub`. SQLite keeps only what must outlive the process. Every table is `WITHOUT ROWID` with a composite primary key, so one upsert writes one row, and every write is an `INSERT … ON CONFLICT DO UPDATE`, so a repeated write changes nothing.

| Table | Key | Columns | Written |
|---|---|---|---|
| `stays` | `icao, started_ms` | `lat`, `lon`, `ground`, `last_seen_ms`, `ended_ms` (null while open), `callsign` | when a stay opens, at most every 30 minutes while it is seen, and when it closes |
| `segments` | `icao, started_ms` | `ended_ms`, `points` (JSON) | when a segment closes. Segments that ended over 30 days ago are deleted once per UTC day. |
| `source_hours` | `hour_ms, source` | `polls`, `errors`, `fixes`, `compared`, `outliers`, `dev_p50_m`, `dev_p90_m`, `age_p50_s` | each tick in which the feed's counters changed |

`icao` is the 24-bit address as an integer. On start, `Hub` creates the tables, puts every open stay back in memory, and reloads the current hour's counters.

In `source_hours`, `fixes` counts fixes newer than the one already held. `compared` counts decisions where the feed had a fix and another feed's fix was served. `dev_p50_m` and `dev_p90_m` are the distances from the served fix in those decisions, from a fixed-bucket histogram. `age_p50_s` is the fix age when it arrived.

## Feeds and their terms

| Feed | Call | Cadence | Limits and terms |
|---|---|---|---|
| OpenSky Network | `/api/states/all`, the whole world in one 1 MB call | every 120 s with `OPENSKY_CLIENT_ID` and `OPENSKY_CLIENT_SECRET`, every 900 s without. `OPENSKY_EVERY_S` overrides both. | A world call costs 4 credits. Anonymous use gets 400 credits a day per IP, a free account 4,000. Timestamps are whole seconds. Read OpenSky's terms of use before any commercial use. |
| adsb.fi | `opendata.adsb.fi/api/v3/lat/{lat}/lon/{lon}/dist/250` | all 40 tiles every tick, one after another, at least 1.1 s apart | 1 request per second, and 4xx responses count. Personal, non-commercial use only. |
| adsb.lol | `api.adsb.lol/v2/point/{lat}/{lon}/250` | one tile every 180 s, round robin | 500 requests a day per IP. The data is ODbL. |

The 40 tile centres are the grid in `worker/index.ts`. Every request sends `User-Agent: skytrace-backend (github.com/zot24/skytrace)` and gives up after 10 s. After a 429, a 5xx, a timeout, or a body that does not parse, the feed waits `min(60 s × 2^failures, 30 min)`, or longer if the server sends a retry-after.

## Cost

These are estimates. They assume the Workers Paid plan, where Durable Object SQLite includes 50 million rows written a month and charges $1 per million after that. Rows written are the cost driver.

| Rows written | Rate | A month |
|---|---|---|
| Segments that close every 30 minutes | 8,000 airborne aircraft ÷ 30 = 270 a minute | 11.5 million |
| Stays opened and closed | 70 arrivals a minute × 2 | 6 million |
| Segments that close when a stay opens | 70 a minute | 3 million |
| Open stays refreshed while seen | 2,000 transmitting parked aircraft ÷ 30 = 67 a minute | 2.9 million |
| `source_hours` | 3 a minute | 0.13 million |
| Daily deletes of 30-day-old segments, if deletes count as writes | 340 a minute | 14.6 million |
| Total | | about 38 million |

The rates are guesses for a busy hour, not measurements. A 10-minute local run against the real feeds wrote 867 rows, most of them the 566 stays that opened as the tracker first saw parked aircraft. That run was too short for any segment to reach 30 minutes. At about 38 million rows a month the writes stay inside the included 50 million.

The other meters are small at this size:

- Cron and Durable Object requests: 43,200 a month each, plus API calls.
- Duration: the object stays in memory all month. At 128 MB that is about 332,000 GB-s.
- Storage: about 15 million segment rows of 100 to 300 bytes for the 30 days kept, so 2 to 5 GB. `stays` is never pruned and grows by about 3 million small rows a month.
- Rows read: the daily purge scans `segments` once, and each start scans `stays` for open rows. A year of stays is about 36 million rows, so a start reads about $0.04 worth. An index on open stays would save that read but add two written rows to every stay, about 6 million a month, which costs more.

Check Cloudflare's current Durable Objects pricing before you rely on these numbers.

## Known limits

- All state lives in memory. A restart, a deploy, or an eviction keeps only the open stays and the current hour's counters. Open segments and the motion of aircraft that are not stationary start again.
- Cloudflare hibernates an idle Durable Object after about 10 s, and hibernation discards memory. Each tick leaves 10 to 15 s idle, so `Hub` keeps a 75 s timer pending. A pending timer makes it non-hibernateable, and those are evicted after 70 to 140 s of inactivity, which spans the gap between ticks. Cloudflare documents both figures as current behaviour, not as guarantees.
- `/v1/aircraft` keeps a served fix for 180 s, which bridges OpenSky's 2-minute cycle with an account. Without an account OpenSky polls every 15 minutes, so an aircraft that only OpenSky sees appears for 3 minutes after each poll and is then missing until the next one.
- The 40 tiles cover the busiest regions. Elsewhere only OpenSky reports, so fixes there are 2 to 15 minutes apart.
- A tick takes about 45 s, mostly the adsb.fi round. If a round runs past a minute, the next cron tick gets a `409` and is skipped.
- A parked aircraft that leaves where no feed sees it keeps an open stay. The stay closes at the first fix that arrives afterwards, which can be days later and far away.
- The error model's age terms are guesses. Two old fixes that dead-reckon the same old track can agree with each other and outvote a fresh one. Polling adsb.lol's tile right after adsb.fi's avoids the case where it was common.
- `segments.points` is a few hundred bytes of JSON. SQLite suggests rowid tables for rows that large, but a `WITHOUT ROWID` table writes one row per upsert instead of two.
