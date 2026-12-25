# End-to-end test of the backend

`node e2e/run.mjs` builds the backend Worker twice, runs both builds in a local [workerd](https://github.com/cloudflare/workerd), and drives them over HTTP. No feed is polled and nothing is deployed.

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

`GET /replay/stats` reports the size of the Worker's memory and of its database, which no public route does.

## The tests

- `test/scenario.test.mjs`: an hour around London, one tick a minute, with adsb.fi and adsb.lol replies built by `lib/feed.mjs` in the shape of the replies recorded in `backend/tests/fixtures`. Four aircraft: one taxis, flies, lands and parks; one stands in a database of the first schema, leaves and goes silent in the air; one squawks 7700 and lands; one flies through a restart. Every assertion reads a public route, and the replies are compared by shape with `contract/fixtures`.
- `test/downtime.test.mjs`: the Worker is down for 15 minutes while one aircraft flies on, one lands, one stays parked and one takes off.
- `test/site.test.mjs`: `GET /` is the page `vite build` wrote, every file is served byte for byte with its cache header, the API answers JSON, and an unknown `/v1/x` is a JSON `404`.
- `test/load.test.mjs`: 20,000 synthetic aircraft, then the latency of every route and the memory held. It prints its numbers.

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
