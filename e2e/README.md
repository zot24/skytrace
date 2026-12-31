# End-to-end test of the backend

`node e2e/run.mjs` builds the backend Worker twice, and once each from the commit first deployed and the commit that is live today, runs the builds in a local [workerd](https://github.com/cloudflare/workerd), and drives them over HTTP. No feed is polled and nothing is deployed.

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
| `.out/deployed` | `wrangler deploy --dry-run` on the `backend/wrangler.toml` of the deployed commit, taken from git into `.out/src/<commit>` | the upgrade from the first schema and the rollback |
| `.out/live` | the same on the `e2e/wrangler.replay.toml` of the commit that is live today, with its `backend` and the route table it packs | the upgrade from what is live and the rollback to it |

`run.mjs` names both commits. `DEPLOYED_REF` is `087f3ac`, the first deployment, and stays there: `test/upgrade.test.mjs` asserts what that build did. `LIVE_REF` is `023fbdc` now: move it at each deployment, so `test/live.test.mjs` is always of the next one. `SKYTRACE_E2E_DEPLOYED_REF` and `SKYTRACE_E2E_LIVE_REF` override them. The two share one cargo target folder, `.out/target-deployed`, kept between runs, so the second compiles its own crate and the few dependencies the first lacks: about 11 s here with the first already built.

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
- `test/predict.test.mjs`: three days of one flight number, Gatwick to Birmingham, with a restart after the second. Nothing is predicted on the first day. On the second the flight is expected where the first day's went, and on the third, flown by another aircraft, from the first fix in the air, beside a flight number never seen that VRS publishes. Each landing is scored against what was predicted: `/v1/stats/predictions` counts one flight with no prediction and three that landed where first expected, and the tallies of the first two days come back from SQLite after the restart.
- `test/habits.test.mjs`: two flight numbers leave Gatwick for Birmingham at the same minutes three days running. On the fourth morning both are listed as usually leaving there and usually arriving at Birmingham. One leaves 12 minutes after its usual time and moves to the departures heard, with those 12 minutes. The other is not heard: it is `late` once its window is over and off the list two hours later. `/v1/stats` then counts one of two as left in its window, and still does after a restart.
- `test/misses.test.mjs`: one flight number from Gatwick to Birmingham, then to Stansted the next day. Birmingham is expected from the one flight before and is wrong, so `/v1/stats/predictions` lists the flight among its misses and counts it as not right. After a restart the miss, the tallies and the legs are read back from SQLite. Then the table of tallies is replaced by one of another shape: the start logs that it cannot read it and has its legs and routes all the same, and the next landing is stored as a leg though its tally cannot be written.
- `test/upgrade.test.mjs`: the first deployment of this code and the way back, on one storage folder. The deployed build runs 45 minutes of four aircraft and makes a database of the first schema. This build starts on it and runs 35 minutes. The deployed build starts on what this build left, must answer `/health`, `/v1/stationary`, `/v2/point` and `/v1/aircraft/{icao}/history` from it, and runs 33 minutes: it closes a stay, opens one and stores a segment. Then this build starts again. The test reads the SQLite file between the builds: the tables and columns each left, and which simplifier each segment names. A second test has the deployed build hold 8,000 aircraft in the air, and measures the first tick of this build, which opens a leg for each.
- `test/live.test.mjs`: the next deployment and the way back, against the build that is live. That build is a replay build of its own commit, so it needs no driver. Over four days of one flight number on one storage folder, the live build learns a route, this build predicts from it and scores the landing, the live build starts on the database, serves it and lands another flight, and this build takes up the tally and adds to it. On the second day another aircraft's touchdown goes unheard under this build: its leg is stored as landed with the landing inferred and the aircraft stands in `inferred_stands`. The live build serves both as they were left, and this build finds the aircraft again by a search and by its address. This build makes the tiles of playback from what the live build heard. Between the builds the test compares the schema: this build adds the three tables of the tiles, and the live build leaves them alone.
- `test/start.test.mjs`: what a start does with stored legs. An aircraft is 43 minutes into a flight when the Worker restarts, and is next heard on the ground: its leg ends at the last stored point of its track, not at its first fix. Then two rows are put in the stopped database as an older build left them, a leg lost low by Birmingham and the next leg from Birmingham: the start lands the first there, inferred from where the aircraft next left, and a second start finds nothing to do. The live build then starts on the database and serves it.
- `test/places.test.mjs`: a helicopter between two places that are no airport, and the way back. An EC135 flies from London Heliport at Battersea to the roof of the Royal London Hospital, heard on the ground at both ends. Its leg begins and ends at those places by name, the helicopter parked on the roof is at the helipad in `/v1/stationary`, `/v2/point` and `/v1/search`, an airliner's transponder beside it is nowhere, and the helipad's board, routes and weather answer `404` with what it is. The build that is live today then starts on the database, serves the leg with no origin and no destination, and leaves the row; this build names both again.
- `test/inferred.test.mjs`: a touchdown nobody hears, and a go-around. One aircraft is heard down to 3,000 ft and 12 km from Birmingham and then not again: for 9 minutes it is still flying, within 31 it is landed there with `landing` `inferred`, and it stands there in `ground_inferred` and in an area's `inferred`, never in a measured row or count, through a restart, until it is heard climbing out, when the new leg starts at Birmingham. The other is silent for 8 minutes on its approach to Stansted, flies on and lands at Gatwick, heard: one leg, never landed at Stansted.
- `test/archive.test.mjs`: flights from adsb.lol's archive. It builds `skytrace-archive`, runs it on the two real trace files of `backend/tests/fixtures/archive`, and posts what it wrote with `scripts/archive-load.sh`. The import route refuses a wrong key. The first day lists the flight that ended in it and not the one in the air at midnight, and the second day hands that one on as one leg with one track. The lists page back with `before_ms`, each flight once. A client that does not send `archive=1` sees none of it. After a restart with adsb.fi switched off, the leg the backend heard is withheld and the archive's are served, and a Worker without `ARCHIVE_IMPORT_KEY` has no import route and no delete route. With the key a day is deleted, the other day stays, and the day loads again.
- `test/playback.test.mjs`: the map at a past moment. A flight heard over an hour and the archive's two trace files are cut into tiles, a few pieces at a time through `POST /replay/tiles`, which does what the cron does. A step is not served until all of it is made, also when the Worker restarts in the middle. Each source has its own cache time, the archive its notice, the time between the two is a hole, 40 requests at once are made one after another or told to come back while `/health` answers, a feed switched off takes its tracks out of steps already made, and a deleted archive day goes and comes back when it is loaded again.
- `test/load.test.mjs`: 20,000 synthetic aircraft, then the latency of every route and the memory held: bytes an aircraft by part, and the most a tick held while it parsed a whole reply. It prints its numbers.

## The web app against the backend

`node e2e/browser.mjs` is the one place where the web app and the backend meet with nothing pretended between them. It bundles the replay Worker with the site embedded (`.out/replay-web`), replays 71 minutes of six scripted aircraft that end at the present, and goes on with a tick every five seconds while headless Chromium uses the page that Worker serves: at 1440x900 and at 390x844, the map, the emergencies mark and list, an aircraft with its recent flights, a flown leg and its replay, a flight number, the statistics, two airport boards, and eight links opened cold. It checks that the page reads the origin that served it, that every API request was answered with a `200`, that nothing but map tiles was asked of another host, and that no track heard all along is drawn as a silence.

```bash
npm ci && (cd e2e && npm ci)
npx playwright install chromium     # once
node e2e/browser.mjs                # --no-build, --tiles, --serve: see the top of the file
```

The map is blank unless `--tiles` lets the basemap load. Screenshots go to `SKYTRACE_E2E_SHOTS`, or `skytrace-e2e-shots` in the system's temporary folder. `--serve` replays and then keeps serving, to look by hand. It is not part of `run.mjs` or of CI: it needs a browser, and takes about five minutes.

`node e2e/seen.mjs` is a second run of the same kind, for what an on-screen check of the live site found wrong on 28 December 2026. It replays two earlier days and an afternoon, and at 1440x900 and 390x844 looks at: an airport's count of the landings it did not hear beside its rows, an aircraft landed by inference found by a search and opened by its link, the exact match first in a search and opened by Enter with no row's tag covered, a leg heard once and the rows of a flight number, how often a predicted landing was heard, an aircraft that stays Live through 20 s without a fix, and the list of parked aircraft with one opened by its link. It takes `--no-build` and `--serve`, and the same `SKYTRACE_E2E_SHOTS`.

`node e2e/usual.mjs` is a third, for what usually leaves and arrives. It replays the last 7 days and the same day two weeks ago, then looks at 1440x900 and 390x844 at what usually leaves Heathrow and arrives at Birmingham, at Edinburgh, where nothing is learned to leave, and at the line in the statistics: the words, their order, that nothing is clipped, and that nothing says "scheduled", "delayed" or "cancelled". Add `--serve` to keep the replay Worker up afterwards, for the Android app on the emulator.

What it found when the two first met, each fixed with a test:

- The site called `https://skytrace.skylog.lat` whatever host served it. The backend's build now sets `VITE_SKYTRACE_API=self`.
- A stored track kept only the points that stand out, so a stretch flown straight and level was two points up to 30 minutes apart, which both apps draw as a silence. A closed segment now keeps a point every five minutes.
- The statistics called the backend's `on_ground` "Moving on the ground" and its `parked` "transponder quiet". Neither is what the backend counts.
