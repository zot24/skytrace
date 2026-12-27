# End-to-end test of the backend

`node e2e/run.mjs` builds the backend Worker twice, and once more from the commit that is deployed today, runs the builds in a local [workerd](https://github.com/cloudflare/workerd), and drives them over HTTP. No feed is polled and nothing is deployed.

```bash
npm ci                 # at the repository root: the web app is part of the deployed build
(cd e2e && npm ci)     # wrangler, and workerd at the version of the self-hosted host
node e2e/run.mjs
```

It needs what the backend needs (Rust with the `wasm32-unknown-unknown` target, `worker-build` 0.9.0) and Node 22.13 or newer. `--no-build` runs the tests on the bundles already in `e2e/.out`, and `--no-load` leaves out the 20,000-aircraft measurement.

## What runs

| Bundle | Built from | Used for |
|---|---|---|
| `.out/prod` | `wrangler deploy --dry-run` on `backend/wrangler.toml`, as `workerd-deploy.mjs` runs it | the site and the API from one origin, and that there is no replay route |
| `.out/replay` | the same on `e2e/wrangler.replay.toml`: the same code with the cargo feature `replay` | the scripted hour and the load measurement |
| `.out/deployed` | `wrangler deploy --dry-run` on the `backend/wrangler.toml` of the deployed commit, taken from git into `.out/src/<commit>` | the upgrade and the rollback |

`run.mjs` names the deployed commit, `087f3ac` now, and `SKYTRACE_E2E_DEPLOYED_REF` overrides it. Move it at each deployment, so the test is always of the next one. Its cargo target folder is `.out/target-deployed` and is kept between runs.

`lib/workerd.mjs` writes a Cap'n Proto config for one workerd process, as the host does: the bundle's modules, the `Hub` Durable Object on SQLite files in a temporary folder, and one HTTP socket on a free loopback port. Stopping the process and starting it on the same folder is the restart the tests do.

## Why no feed can be polled

- workerd has no cron of its own, and the config has no trigger. In production the host fires `scheduled()`. Here nothing does.
- The Worker's outbound service allows no address (`network = (allow = [])`). A fetch from a Worker under that config fails with "is not allowed".
- In the replay build no code path fetches: `poll` takes the replayed body, and `scheduled()` returns at once.
- The deployed build has no public way to run a tick, and `test/site.test.mjs` checks that.

## The replay feature

A cargo feature, not a runtime switch, so the deployed binary does not contain the code. It is not a default feature and `backend/wrangler.toml` does not enable it. `test/site.test.mjs` checks the deployed bundle: `/replay/tick` is a JSON `404` even with `SKYTRACE_REPLAY=1` bound, and none of the replay strings are in its `.wasm`. The replay build itself answers the routes only where `SKYTRACE_REPLAY` is bound to `1`.

`POST /replay/tick` with `{"now_ms": <time>, "feeds": {"adsb.fi": "<raw reply>", "adsb.lol": "..."}}` runs one tick at that time. Everything from the feed's parser on is the deployed code: scheduling, fusing, motion, tracks, legs, the SQLite writes. What differs:

- A source makes one call a tick, and that call gets the whole reply, wherever it was aimed. A source with no reply, or not yet due (adsb.lol is due every 3 minutes), makes none, and the tick's log lists its reply under `replay_unused`.
- The 1.1 s wait between a source's calls is skipped.
- The clock is the real one plus an offset. It is stored in a `replay_clock` table, so a restart goes on at the replayed time, and `SKYTRACE_REPLAY_START_MS` sets it for a database no tick has run on.

`GET /replay/stats` reports the size of the Worker's memory and of its database, which no public route does. It also reports what the allocator holds, the most it held during the last tick and since the start, and the tracker's memory part by part: the replay build counts every allocation, and `backend/src/mem.rs` says how.

## The deployed build on scripted traffic

The deployed commit has no replay feature, and it is built unchanged. `lib/deployed-driver.mjs` is loaded as the entry module of its workerd config in the bundle's place, imports the bundle, and gives it from outside what the feature gives the current build from inside:

- `Date` is the real clock plus an offset. The offset is kept in the same `replay_clock` table the feature uses, so a restart goes on at the replayed time whichever build ran last.
- `fetch` answers a feed's URL with the body posted for that feed, once, and with an empty reply after that. The deployed code makes all 44 adsb.fi calls of a tick: the first gets the reply and the rest get no aircraft. Any other URL is refused.
- `setTimeout` skips waits of 5 s or less, which are the 1.1 s between adsb.fi calls.
- The Durable Object class is wrapped. `POST /v1/__replay/tick` sets the clock and the bodies and then asks the wrapped object for `/tick`, as the cron handler does. The path is under `/v1` because that build's entry passes only `/health`, `/v1` and `/v2` on to the object.

This works because workerd runs a Worker and its Durable Objects in one isolate, so the globals the driver replaces are the ones the bundle's wasm glue calls. Everything below those three globals is the deployed code: its scheduler, its SQL, its simplifier.

## The tests

- `test/scenario.test.mjs`: an hour around London, one tick a minute, with adsb.fi and adsb.lol replies built by `lib/feed.mjs` in the shape of the replies recorded in `backend/tests/fixtures`. Four aircraft: one taxis, flies, lands and parks; one stands in a database of the first schema, leaves and goes silent in the air; one squawks 7700 and lands; one flies through a restart. Every assertion reads a public route, and the replies are compared by shape with `contract/fixtures`.
- `test/downtime.test.mjs`: the Worker is down for 15 minutes while one aircraft flies on, one lands, one stays parked and one takes off.
- `test/switches.test.mjs`: the feed switches on one database. With `PERMITTED_FEEDS=adsb.fi,opensky` both feeds are fused. Restarted without it, adsb.fi's reply is never asked for, the aircraft are live from adsb.lol alone, and the leg, track and stay that began before are on no route, while a leg that began after is. Restarted again with the feeds still off, it withholds up to the same time and still serves that leg. A misspelt `DISABLED_FEEDS` switches every feed off. Permitted again, everything is served again. Every other replay test sets `PERMITTED_FEEDS=adsb.fi,opensky`, since it replays adsb.fi's replies.
- `test/site.test.mjs`: `GET /` is the page `vite build` wrote, every file is served byte for byte with its cache header, the API answers JSON, and an unknown `/v1/x` is a JSON `404`.
- `test/coast.test.mjs`: a flight from Heathrow to Kennedy that VRS publishes, heard for 43 minutes and then silent for 2 h 37 min. For the first 10 minutes of silence it is listed nowhere. Then it is a row of `estimated` in `/v1/aircraft` and `/v2/point`, at the place its last ground speed reaches on the great circle, with its last fix and an error radius, and `/v1/stats` counts it apart from the live aircraft. The leg closes as `lost` after 30 minutes and the estimate goes on. The stored track ends at the last fix, the silent ticks write only the feed's counters, and Kennedy's board lists nothing. The first fix after the silence makes it an aircraft again on the same leg.
- `test/predict.test.mjs`: three days of one flight number, Gatwick to Birmingham, with a restart after the second. Nothing is predicted on the first two days. On the third, flown by another aircraft, the leg has `predicted` from its first fix in the air: on the leg, on the aircraft's row, among Birmingham's `inbound` and Gatwick's departures, with the distance remaining and an ETA held against the scripted landing. A callsign never seen before gets the route VRS publishes for it, as `standing` with no confidence. When the legs land they move to `arrivals` and `/v1/stats` counts both predictions as right. `/v1/routes/{callsign}` and `/v1/airports/{code}/routes` are read after each day, and the `routes` table from the stopped database.
- `test/upgrade.test.mjs`: the first deployment of this code and the way back, on one storage folder. The deployed build runs 45 minutes of four aircraft and makes a database of the first schema. This build starts on it and runs 35 minutes. The deployed build starts on what this build left, must answer `/health`, `/v1/stationary`, `/v2/point` and `/v1/aircraft/{icao}/history` from it, and runs 33 minutes: it closes a stay, opens one and stores a segment. Then this build starts again. The test reads the SQLite file between the builds: the tables and columns each left, and which simplifier each segment names. A second test has the deployed build hold 8,000 aircraft in the air, and measures the first tick of this build, which opens a leg for each.
- `test/archive.test.mjs`: flights from adsb.lol's archive. It builds `skytrace-archive`, runs it on the two real trace files of `backend/tests/fixtures/archive`, and posts what it wrote with `scripts/archive-load.sh`. The import route refuses a wrong key. The first day lists the flight that ended in it and not the one in the air at midnight, and the second day hands that one on as one leg with one track. The lists page back with `before_ms`, each flight once. A client that does not send `archive=1` sees none of it. After a restart with adsb.fi switched off, the leg the backend heard is withheld and the archive's are served, and a Worker without `ARCHIVE_IMPORT_KEY` has no import route and no delete route. With the key a day is deleted, the other day stays, and the day loads again.
- `test/load.test.mjs`: 20,000 synthetic aircraft, then the latency of every route and the memory held: bytes an aircraft by part, and the most a tick held while it parsed a whole reply. It prints its numbers.

## The web app against the backend

`node e2e/browser.mjs` is the one place where the web app and the backend meet with nothing pretended between them. It bundles the replay Worker with the site embedded (`.out/replay-web`), replays 71 minutes of six scripted aircraft that end at the present, and goes on with a tick every five seconds while headless Chromium uses the page that Worker serves: at 1440x900 and at 390x844, the map, the emergencies mark and list, an aircraft with its recent flights, a flown leg and its replay, a flight number, the statistics, two airport boards, and eight links opened cold. It checks that the page reads the origin that served it, that every API request was answered with a `200`, that nothing but map tiles was asked of another host, and that no track heard all along is drawn as a silence.

```bash
npm ci && (cd e2e && npm ci)
npx playwright install chromium     # once
node e2e/browser.mjs                # --no-build, --tiles, --serve: see the top of the file
```

The map is blank unless `--tiles` lets the basemap load. Screenshots go to `SKYTRACE_E2E_SHOTS`, or `skytrace-e2e-shots` in the system's temporary folder. `--serve` replays and then keeps serving, to look by hand. It is not part of `run.mjs` or of CI: it needs a browser, and takes about five minutes.

What it found when the two first met, each fixed with a test:

- The site called `https://skytrace.skylog.lat` whatever host served it. The backend's build now sets `VITE_SKYTRACE_API=self`.
- A stored track kept only the points that stand out, so a stretch flown straight and level was two points up to 30 minutes apart, which both apps draw as a silence. A closed segment now keeps a point every five minutes.
- The statistics called the backend's `on_ground` "Moving on the ground" and its `parked` "transponder quiet". Neither is what the backend counts.
