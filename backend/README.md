# skytrace backend

This Worker polls OpenSky, adsb.fi, adsb.lol, and, when its key is set, FlyItalyADSB for live aircraft positions around the world. For each aircraft it picks one fix, the most accurate one the feeds agree on, and serves it. It aims each regional call where it cuts the served error most. It also records where each aircraft stood still and for how long, keeps the flown track between stops, and cuts what it flew into flights, each with its take-off, its landing and its airports.

It is a Rust crate built with [workers-rs](https://github.com/cloudflare/workers-rs). One Durable Object, `Hub`, holds every aircraft in memory and writes stays, track segments, flights, and per-feed statistics to its SQLite storage. A cron trigger runs one tick a minute.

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
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo clippy --target wasm32-unknown-unknown -- -D warnings
cargo clippy --target wasm32-unknown-unknown --features replay -- -D warnings
```

Run the end-to-end test from the repository root. It builds the Worker as a deployment does and runs it in a local workerd on replayed feed replies, so it polls no feed. See [End-to-end test](#end-to-end-test):

```bash
npm ci && (cd e2e && npm ci)
node e2e/run.mjs
```

`wrangler.toml` builds through `scripts/build.sh`, which runs the web app's `vite build` and then `worker-build --release` with the web app's files embedded. So `wrangler dev` and a deployment need `npm ci` at the repository root first. `SKYTRACE_WEB=0` in the environment builds the API alone, without Node. See [The web app on the same origin](#the-web-app-on-the-same-origin).

Start the Worker locally. `--test-scheduled` adds a route that fires the cron handler:

```bash
npx wrangler@4.169.0 dev --test-scheduled --var OPENSKY_EVERY_S:120
curl 'http://127.0.0.1:8789/__scheduled?cron=*+*+*+*+*'
curl 'http://127.0.0.1:8789/v1/aircraft?bbox=-1,51,1,52'
```

`scripts/update-airports.sh` rebuilds `data/airports.tsv` from the web app's `public/airports.json`, and needs Node. `scripts/update-places.sh` rebuilds `data/places.tsv`, the heliports and small airfields, from the OurAirports CSV, and needs Node too. `scripts/update-vrs-routes.sh` rebuilds `data/vrs-routes.txt.gz`, the routes table of VRS standing data that `build.rs` packs into the Worker, and needs git and network access to GitHub. The apps hold no copy of it: they ask `/v1/routes/{callsign}`.

`scripts/live-check.sh [ticks]` does the same for a few ticks. For each tick it prints the calls per feed and how many distinct centres adsb.fi used. At the end it prints the per-feed counters, the live aircraft by feed with each feed's share, the p50 and p90 of fix age and `err_m`, and how many open stays lie within 3 km of an airport. Set `WRANGLER` to use a local Wrangler. Set `VIEW_BBOX=minLon,minLat,maxLon,maxLat` to request `/v1/aircraft` for that box every 10 s during the ticks. The script then says for each tick whether an adsb.fi centre lay within 463 km of the box's centre.

Each tick calls the real feeds, so mind the budgets in [Feeds and terms](#feeds-and-terms). Each tick makes 40 adsb.fi calls at least 1.25 s apart, so it takes 49 s or more. With 44 calls 1.1 s apart it took about 50 s. Wrangler keeps the SQLite state in `.wrangler/state`, so stays survive a restart.

To poll OpenSky with an account, or to add FlyItalyADSB, put the secrets in `backend/.dev.vars` for local runs. `.dev.vars` is gitignored. For a deployed Worker, set them with `wrangler secret put`.

```
OPENSKY_CLIENT_ID=...
OPENSKY_CLIENT_SECRET=...
FLYITALY_API_KEY=...
ADSBLOL_API_KEY=...
```

Without `FLYITALY_API_KEY`, FlyItalyADSB gets no calls. adsb.lol answers without a key, and `ADSBLOL_API_KEY` raises its quota: see [adsb.lol with a key](#adsblol-with-a-key). OpenSky and adsb.fi get no calls unless `PERMITTED_FEEDS` names them, and `DISABLED_FEEDS=flyitaly` takes any feed out, both without a code change: see [Switching a feed off](#switching-a-feed-off).

This repository does not deploy the backend.

## Endpoints

Every response of the API is JSON with `access-control-allow-origin: *` and `cache-control: no-store`, except a step of [Playback](#playback) that is over, which a client may keep. The API is `/health` and everything under `/v1` and `/v2`, and an unknown path there gets a `404` with `{"error": "not found"}`. Every other path belongs to [the web app](#the-web-app-on-the-same-origin). Bad input gets a `400` with `{"error": "<one line>"}`. A `bbox` is `minLon,minLat,maxLon,maxLat`. When `minLon` is greater than `maxLon`, the box crosses the antimeridian. Without a `bbox`, an endpoint covers the whole world.

| Route | Returns |
|---|---|
| `GET /v1/aircraft?bbox=` | Aircraft whose served fix is at most 180 s old. Each row has `icao`, `callsign`, `reg`, `type`, `lat`, `lon`, `alt_ft`, `ground`, `gs_kt`, `track`, `fix_ms`, `src`, `kind`, `err_m`, `sources`, `agree`, `conflict`, `state`, and `since_ms` when the state is not `moving`. Then, each only when it applies, `class`, the [reported fields](#reported-fields-emergencies-and-class), and `predicted`, where its leg is [expected to land](#predicted-destinations). The body is `{"now_ms", "count", "aircraft", "airports", "estimated"}`, with [each airport's ground](#airports-ground-in-an-area-reply) in `airports` and the aircraft nobody hears, where they should be by now, in [`estimated`](#estimated-positions). |
| `GET /v1/emergencies` | The aircraft of `/v1/aircraft`, anywhere in the world, that declare an emergency now. See [Reported fields, emergencies and class](#reported-fields-emergencies-and-class). |
| `GET /v1/stationary?bbox=&vehicles=` | Open stays, including aircraft that went silent while parked, until they have been silent for 30 days: `icao`, `callsign`, `reg`, `type`, `category`, `lat`, `lon`, `ground`, `since_ms`, `last_seen_ms`, and `class` for a vehicle or obstacle, which is listed only with `vehicles=1`. See [Parked aircraft](#parked-aircraft). |
| `GET /v1/aircraft/{icao}` | `live` (the row above, or `null` when the fix is older than 180 s), `last` (the last served row at any age), `estimated` (its row of [`estimated`](#estimated-positions), or `null`), `motion`, each feed's latest fix with its `deviation_m` from the served fix and whether it was an `outlier`, and the last 10 `stays`, each as in [Parked aircraft](#parked-aircraft). `404` when the aircraft is unknown. |
| `GET /v1/aircraft/{icao}/history?from=&to=` | `stays` and `segments` that overlap the window, the open in-memory segment included. `from` and `to` are Unix milliseconds. The default window is the last 24 hours, and the longest is 7 days. A segment is `{"started_ms", "ended_ms", "open", "points", "bridged"}`. See [Simplified or silent](#simplified-or-silent) for `bridged`. |
| `GET /v1/sources` | For each feed: `next_due_ms`, `failures`, `last_error`, `used_month` and `quota_month`, or `quota_day` and `quota_left`, when the feed reports them, `bytes_day`, the bytes of its replies in the last 24 hours, `off` when it is switched off, lacks permission or its key is missing, and this hour's counters. Then `hours`, the stored `source_hours` rows of the last 24 hours. |
| `GET /v1/search?q=&limit=&vehicles=` | Aircraft whose callsign, registration or ICAO address matches `q`, live, parked or quiet, with what a result row and a map need. A flight number such as `FR1234` also finds `RYR1234`. Matching aircraft at an [estimated position](#estimated-positions) are listed apart, in `estimated`. See [Search](#search). |
| `GET /v1/aircraft/{icao}/flights?limit=` | The aircraft's flight legs, newest first. See [Flights](#flights) for this and the next four. |
| `GET /v1/flights/{id}` | One leg with its whole track. |
| `GET /v1/callsign/{callsign}/flights?limit=` | The legs flown under a callsign or flight number, across days. |
| `GET /v1/airports/{code}/board?kind=&limit=` | The legs that landed at and left an airport in the last 12 hours, the legs in the air predicted to land there, and the aircraft on the ground there. |
| `GET /v1/routes/{callsign}` | The routes a callsign or flight number was seen to fly in the last 30 days, and the route published for it. See [Predicted destinations](#predicted-destinations) for this and the next. |
| `GET /v1/airports/{code}/routes?limit=` | The destinations seen from an airport in the last 30 days, with counts. |
| `GET /v1/stats` | Counts of aircraft and of today's legs, each feed's health, the busiest airports of the last hour, and how often the predictions of the last 7 days were right. |
| `GET /v1/stats/predictions` | How the predictions of the flights heard to land turned out: today, over 7 days and over the 90 days kept, by source and confidence, day by day, and the latest misses. See [How often the predictions are right](#how-often-the-predictions-are-right). |
| `GET /v1/airports/{code}/weather` | The airport's latest METAR, decoded and whole, from the NOAA Aviation Weather Center, kept in memory for 5 minutes. See [Airport weather](#airport-weather). |
| `GET /v1/archive` | The days of adsb.lol's archive this backend holds. The three flight routes above serve their flights with `archive=1`. See [Flights from adsb.lol's archive](#flights-from-adsblols-archive). |
| `GET /v1/playback` | What can be played back: from when to when, with the holes, the sources and the archive's notice. See [Playback](#playback) for this and the next. |
| `GET /v1/playback/{from_ms}?bbox=&one_in=` | The tracks flown in a box in one step of 15 minutes, for an app to draw every moment of it. The one route whose replies may be cached. |
| `GET /v1/views` | `active_views`, how many places were requested in the last 30 s, and `cells`, the 100 most viewed 2° cells with their centre `lat` and `lon`, their view `weight`, and whether they are `active`, viewed in the last 30 s. It lists cells only, never the points requested, since a point can be where someone stands. |
| `GET /health` | Aircraft counts and the last tick's log line: `ok`, `now_ms`, `tracked`, `live`, `stationary`, `ticking`, `last_tick`. The Android app takes a server address only when it answers this with `ok` as a boolean, `now_ms`, `tracked` and `live`, so keep those four. |

A transponder with no callsign set sends filler, and the feeds pass it on: `00000000`, spaces, `@@@@@@@@`, dashes. A callsign counts only when it has a letter or a digit other than 0. Anything else is read as no callsign, from every feed and from a stored stay, so no route serves it.

`/v1/aircraft`, `/v1/stationary`, and `/v2/point` record their `bbox`, so later calls favour the places people watch, and the place they show stays watched for 30 s. See [Where each call is aimed](#where-each-call-is-aimed).

### Reported fields, emergencies and class

Besides its position an aircraft reports a squawk, rates, headings, speeds and more. The backend keeps what each feed gave and merges it per aircraft: for each field, the newest fix that has it wins, so a feed that lacks a field does not erase another feed's value. A feed's squawk and emergency status count while its fix is at most 180 s older than the newest fix held for the aircraft. Its other fields count for 30 s, because a vertical rate or a heading from an older moment would be wrong now. The readsb feeds, adsb.fi, adsb.lol and FlyItalyADSB, send every field below when the aircraft sends it. OpenSky sends a squawk, a vertical rate and a geometric altitude. It does not say whether its vertical rate is barometric or geometric, and the backend keeps it as barometric.

A `/v1` row, in `/v1/aircraft`, `/v1/emergencies`, `/v1/aircraft/{icao}` and, for a live aircraft, `/v1/search`, carries each of these only when a feed gave it. A missing key means unknown, never zero.

| Key | Type | Meaning |
|---|---|---|
| `squawk` | string of 4 digits, such as `"7700"` or `"0237"` | transponder code |
| `emergency` | string | present only when the aircraft declares an emergency, below |
| `vert_rate_fpm` | integer | vertical rate in feet per minute, negative in descent: the barometric one, or else the geometric one |
| `alt_geom_ft` | integer | geometric (GNSS) altitude in feet. `alt_ft` is barometric when the feed has it. |
| `mag_heading`, `true_heading` | number, one decimal | where the nose points, in degrees. `track` is where the aircraft moves. |
| `ias_kt`, `tas_kt` | integer | indicated and true airspeed in knots |
| `mach` | number, three decimals | Mach number |
| `nav_alt_ft` | integer | the altitude selected on the autopilot panel, or the flight management system's when the feed gave only that |
| `nav_heading` | number, one decimal | selected heading in degrees |
| `wind_dir`, `wind_kt` | integer | the wind the aircraft computes: where it comes from in degrees, and its speed |
| `oat_c`, `tat_c` | integer | outside and total air temperature in °C |

A row of a flight in cruise, from one adsb.fi fix:

```json
{"icao":"4ca6fb","callsign":"RYR922","reg":"EI-DYX","type":"B738","lat":51.559071,"lon":-3.055878,"alt_ft":32650,"ground":false,"gs_kt":484.5,"track":102.5,"fix_ms":1795826475885,"src":"adsb.fi","kind":"adsb","err_m":106.4,"sources":1,"agree":1,"conflict":false,"state":"moving","squawk":"7661","vert_rate_fpm":-1024,"alt_geom_ft":32925,"mag_heading":108.6,"true_heading":108.9,"ias_kt":268,"tas_kt":434,"mach":0.752,"nav_alt_ft":20992,"nav_heading":109.7,"wind_dir":240,"wind_kt":71,"oat_c":-54,"tat_c":-29}
```

An aircraft declares an emergency when its squawk is 7500, 7600 or 7700, or when its ADS-B emergency status is anything other than `none`. `emergency` says which, in readsb's words. The squawk decides first:

| `emergency` | From |
|---|---|
| `unlawful` | squawk 7500, unlawful interference, or that status |
| `nordo` | squawk 7600, radio failure, or that status |
| `general` | squawk 7700, or that status |
| `lifeguard`, `minfuel`, `downed`, `reserved` | the status alone: a medical flight, minimum fuel, a downed aircraft, a reserved value |

`lifeguard` and `minfuel` ask for priority and are not distress, so a client may want to show them differently from the first three.

`GET /v1/emergencies` takes no parameters and answers `{"now_ms": 1795826481001, "count": 1, "aircraft": [row, ...]}`. Each row is a `/v1/aircraft` row, always with `emergency`, sorted by `icao`. `count` is 0 and `aircraft` is `[]` when there is none. An aircraft is listed while its served fix is at most 180 s old and a feed heard the squawk or status within 180 s of its newest fix. A squawk is taken as the feed gives it: a code garbled in reception, or 7700 set during a transponder test on the ground, is listed too.

`class` tells the airport vehicles and fixed transmitters that the feeds list apart from aircraft. It is `"vehicle"` for a surface vehicle: type code `GND`, or ADS-B category `C1`, an emergency vehicle, or `C2`, a service vehicle. It is `"obstacle"` for a fixed transmitter: type code `TWR`, or category `C3`, `C4` or `C5`. The key is missing for an aircraft, which is everything else. Either the type or the category decides, so an aircraft whose transponder is set to a `C` category reads as a vehicle. A live vehicle is listed like an aircraft, with its `class`. A parked one is left out of every parked listing unless the request has `vehicles=1`. `vehicles` must be `0` or `1`, and anything else gets a `400`.

```json
{"icao":"425957","callsign":"SQUID32","reg":"GND","type":"GND","lat":51.477482,"lon":-0.48917,"alt_ft":null,"ground":true,"gs_kt":0.8,"track":95.6,"fix_ms":1795826465338,"src":"adsb.fi","kind":"adsb","err_m":20.8,"sources":1,"agree":1,"conflict":false,"state":"settling","since_ms":1795826465338,"class":"vehicle"}
```

### Parked aircraft

An aircraft is parked while it has an open stay on the ground. Three routes list parked aircraft: `/v2/point`, `/v1/search` with `state` `parked`, and `/v1/stationary`, which also lists stays in the air, such as a hovering helicopter's. The same two rules hold in all three:

- An aircraft not heard for 30 days is no longer listed, and its stay is closed as expired. `last_seen_ms` is in every parked row, and the apps say "not heard for 12 days" from it. See [When an aircraft is stationary](#when-an-aircraft-is-stationary).
- A vehicle or obstacle is listed only with `vehicles=1`, and then carries `class`.

A `/v1/stationary` row. `reg`, `type` and `category` are null when no feed gave them:

```json
{"icao":"40649f","callsign":"BAW5GU","reg":"G-EUYK","type":"A320","category":"A3","lat":51.472914,"lon":-0.480347,"ground":true,"since_ms":1795826475371,"last_seen_ms":1795826475371}
```

The body is `{"now_ms", "count", "stays": [row, ...]}`.

A stored stay, in the `stays` of `/v1/aircraft/{icao}` and `/v1/aircraft/{icao}/history`:

```json
{"started_ms":1800000000000,"ended_ms":1800000540000,"last_seen_ms":1800000060000,"lat":41.290283,"lon":2.070358,"ground":true,"callsign":"IBE04BH","reg":"EC-MXV","type":"A359","category":"A5","expired":false}
```

`ended_ms` is null while the stay is open. `last_seen_ms` is when the aircraft was last heard at the stand. When `expired` is false, `ended_ms` is the time of the first fix that showed the aircraft leaving. When `expired` is true, nobody saw it leave: the backend gave up after 30 days of silence, `ended_ms` is when it gave up, and the aircraft left at some unknown time after `last_seen_ms`. So an expired stay's `ended_ms` is not a departure time. `reg`, `type` and `category` are null in a stay that a backend older than these columns stored, unless the aircraft was heard at the stand since. Closed stays are kept for 30 days after `ended_ms`.

`fix_ms` is when the position was measured, not when it was fetched. `err_m` is the estimated error of the served fix at the time of the request, so it grows while the fix ages. `sources` counts the feeds that had a fix younger than 60 s, `agree` counts those that agree with the chosen one, and `conflict` is true when any feed disagreed.

## Airport weather

`GET /v1/airports/{code}/weather` gives the latest METAR of an airport, by its ICAO or IATA code. The apps ask this route and never the weather service: a browser cannot read that service, which sends no `Access-Control-Allow-Origin`, and one cache here serves every client.

```json
{"now_ms":1798380000000,"airport":{"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599},"fetched_ms":1798380000000,"observed_ms":1798379400000,
 "raw":"METAR EGLL 271350Z COR AUTO 25013KT 9999 BKN023 11/07 Q1019 NOSIG","conditions":"Broken clouds","temp_c":11,"dewpoint_c":7,"humidity_pct":76,
 "wind":{"dir_deg":250,"variable":false,"speed":13,"gust":null,"unit":"kt"},"pressure":{"value":1019.0,"unit":"hPa"},
 "source":"NOAA Aviation Weather Center","source_url":"https://aviationweather.gov/"}
```

| Key | Type | Meaning |
|---|---|---|
| `raw` | string | the report as the station filed it, always whole |
| `observed_ms`, `fetched_ms` | integer or null, integer | when it was observed, and when this backend got it. A report's age is `now_ms` less `observed_ms`. |
| `conditions` | string or null | the weather when the report names some, such as `Light rain` or `Heavy snow`, or else the sky by its densest layer: `Clear`, `Few clouds`, `Scattered clouds`, `Broken clouds`, `Overcast`, `Sky obscured` |
| `temp_c`, `dewpoint_c` | integer or null | in °C |
| `humidity_pct` | integer or null | relative humidity from the two, by the Magnus formula |
| `wind` | object or null | `dir_deg`, where it blows from, null when calm or variable; `variable`; `speed` and `gust`, null without gusts; `unit`, `kt` or `m/s` as the station reports |
| `pressure` | object or null | `value` and `unit`: `hPa`, or `inHg` to two decimals, as the station reports |
| `source`, `source_url` | string | who to credit beside the report |

Any decoded key is null when the report lacks that group or it could not be read. Only the observation is read: remarks after `RMK` and a trend after `TEMPO` or `BECMG` are not.

A `404` with `{"error": ...}` means the airport is unknown, has no ICAO code, or its station files no report. A `503` means the source did not answer and nothing recent is held: ask again in a minute.

The source is the [data API of the NOAA Aviation Weather Center](https://aviationweather.gov/data/api/), `/api/data/metar?ids={icao}&format=json`. Its terms, read on 27 December 2026: "All requests are rate limited to 100 requests per minute", "Set a custom user agent to prevent automated filtering", "Consider product update frequency. For example most METARs update once per hour". The data is a work of the US government, in the public domain, and the page asks for no credit. The apps credit it anyway. What the backend does to keep to that:

- One station is asked at a time, only when a client asks for that airport. The API's file of every station, `metars.cache.csv.gz`, was 261,662 bytes gzipped on that day and is rewritten each minute: far more than the few airports open at a time, and it would have to be inflated in the Worker.
- A report is served from memory for 5 minutes, and "no report for this station", which the source says with a `204`, for 30 minutes.
- At most 30 requests leave in any 60 s, whatever the clients ask. A request over that is answered from what is held.
- When the source fails, the report held is served until it is 2 hours old, and the station is not asked again for 30 s.

The cache is in the Durable Object's memory and is lost at a restart. A replay build asks nobody, so there the route answers `503`.

## adsb.lol URLs

These routes keep the URLs and the row format of adsb.lol, from the time the app called it. The apps call no feed now, and only this backend answers them: both ask `/v2/point` and `/v2/hex`, and neither asks `/v2/callsign` or `/v2/reg` any more, since `/v1/search` finds more.

| Route | Returns |
|---|---|
| `GET /v2/point/{lat}/{lon}/{radius}?vehicles=` | Aircraft within `radius` nautical miles of the point, sorted by `hex`, up to 200 aircraft parked there, [each airport's ground](#airports-ground-in-an-area-reply) counted whole, and in `estimated` the aircraft [estimated to be there](#estimated-positions). The radius must be above 0 and at most 250, as on adsb.lol. `vehicles=1` adds parked vehicles and obstacles. |
| `GET /v2/hex/{hex,hex,...}` | The aircraft asked for, in the order asked. An address that is not 6 hex digits is skipped. A parked aircraft, however long it has been silent, has the row `/v2/point` gives it, without `dst` and `dir`: its stand under `lastPosition`, `parked_since`, and no `lat` or `lon`. Before 28 December 2026 only aircraft heard in the last 180 s were listed, so a lookup of one parked for two days was empty. Those of them at an [estimated position](#estimated-positions) are listed apart, in `estimated`, and those [taken to stand at an airport](#inferred-in-a-lookup) where nobody hears the ground in `inferred`. |
| `GET /v2/callsign/{callsign}` | Aircraft with that callsign, ignoring case. |
| `GET /v2/reg/{reg}` | Aircraft with that registration, ignoring case. |

The body is `{"ac": [...], "msg": "No error", "now", "total", "ctime"}`, with `now` and `ctime` in Unix milliseconds. A point query adds `airports` and `estimated`, and a lookup by address adds `estimated`. Each row comes from the aircraft's served fix: `hex`, `flight`, `r`, `t`, `category`, `alt_baro` in feet or `"ground"`, `gs` in knots, `track` in degrees, `lat`, `lon`, and `seen_pos`, the fix's age in seconds. `category` is the ADS-B emitter category, such as `A3` or `A7` for a rotorcraft. It is the first one any readsb feed gave for the aircraft, and a later fix without one does not clear it. The app draws an aircraft by its category when its type code is missing or unknown. OpenSky sends a category only with `extended=1`, and over Frankfurt on 6 December 2026 it was 0 or 1, no information, for all 30 aircraft, so the backend does not ask for it. A point query adds `dst` in nautical miles and `dir` in degrees from the point. A field the backend does not hold is left out, never guessed: `seen`, `type`, `nac_p`, and the rest of readsb's fields. `alt_baro` falls back to the geometric altitude when a feed gave no barometric one. adsb.lol's `ptime` is left out too.

A row also carries what the aircraft reports besides its position, under readsb's names and in its units, each only when a feed gave it, merged as in [Reported fields, emergencies and class](#reported-fields-emergencies-and-class). They come after `track` and before `lat`:

| Key | Type | The `/v1` key it matches |
|---|---|---|
| `squawk` | string of 4 digits | `squawk` |
| `emergency` | string | readsb's status, `none` included. Squawk 7500, 7600 or 7700 with no status, or with `none`, reads `unlawful`, `nordo` or `general`. So the aircraft declares an emergency when the key is present and not `"none"`. |
| `baro_rate`, `geom_rate` | integer, feet per minute | `vert_rate_fpm` is `baro_rate`, or else `geom_rate` |
| `alt_geom` | integer, feet | `alt_geom_ft` |
| `mag_heading`, `true_heading`, `nav_heading` | number, one decimal | the same names |
| `ias`, `tas` | integer, knots | `ias_kt`, `tas_kt` |
| `mach` | number, three decimals | `mach` |
| `nav_altitude_mcp` | integer, feet | `nav_alt_ft`. It holds readsb's `nav_altitude_fms` when the feed gave only that. |
| `wd`, `ws` | integer, degrees and knots | `wind_dir`, `wind_kt` |
| `oat`, `tat` | integer, °C | `oat_c`, `tat_c` |

After `category`, a vehicle's or obstacle's row has `class`, which is not a readsb field: `"vehicle"` or `"obstacle"`. An aircraft's row has no `class`.

```json
{"hex":"4ca6fb","flight":"RYR922","r":"EI-DYX","t":"B738","category":"A3","alt_baro":32650,"gs":484.5,"track":102.5,"squawk":"7661","emergency":"none","baro_rate":-1024,"geom_rate":-1024,"alt_geom":32925,"mag_heading":108.6,"true_heading":108.9,"ias":268,"tas":434,"mach":0.752,"nav_altitude_mcp":20992,"nav_heading":109.7,"wd":240,"ws":71,"oat":-54,"tat":-29,"lat":51.559071,"lon":-3.055878,"seen_pos":0.116,"dst":97.348,"dir":274.2}
```

The app's `parseFeed` reads `alt_geom` when a row has no `alt_baro`, and `true_heading` when it has no `track`. A row has `alt_baro` whenever the backend holds any altitude, and `track` already falls back to the true heading, so neither changes what an older release of the app shows.

readsb, which serves adsb.lol, drops a position after 60 s. So a point query lists only served fixes up to 60 s old, and then parked aircraft, below. A lookup lists fixes up to 180 s old, like `/v1/aircraft`, and puts a position older than 60 s under `lastPosition`, as readsb does. An aircraft that is not live gets `200` with an empty `ac` and `total` 0, which is what adsb.lol answers for an aircraft it does not hear. The app then parks a favourite at its last fix. Bad point parameters get a `400` with `{"error": ...}`; adsb.lol answers a radius above 250 with a `403` in plain text.

### Parked aircraft in a point query

A point query also lists the aircraft the backend holds as parked on the ground, as in `/v1/stationary` with `ground` true, whose last fix is older than 60 s and younger than 30 days. A parked vehicle or obstacle is listed only with `?vehicles=1`. Around Heathrow in the test fixture, 2 of the 5 parked rows within 5 nm were aircraft, 2 were tower transmitters and 1 a vehicle. Transponders usually go off at the gate, so without them a parked aircraft would drop off the map a minute after it went quiet. Only `/v2/point` lists them, the 200 nearest to the point, so the airport in view is listed whole. On 6 December 2026 the backend held 7,919 parked aircraft. The most within 5 nm of one place, the app's smallest radius, were 143 around Tokyo Haneda, and the most within 250 nm were 835 around Los Angeles. A parked row has about 230 bytes of JSON, so 200 add about 45 KB to a reply.

A parked row keeps adsb.lol's shape and adds one field:

- `alt_baro` is `"ground"`.
- Its position, where it stopped, is under `lastPosition` with `seen_pos`, the seconds since the aircraft was last heard, as readsb gives an old position. A client that reads only `lat` and `lon` skips the row.
- `parked_since` is when the stay began, in Unix milliseconds like `now`.
- `hex`, `flight`, `r`, `t`, `category`, `class` for a vehicle or obstacle, and `dst` and `dir`. `flight`, `r`, `t` and `category` are stored with the stay, so they are there after a restart too. `track` is from its last fix, and is missing after a restart until the aircraft is heard again.
- It has none of the reported fields: no `squawk`, no `emergency`.

```json
{"hex":"40649f","flight":"BAW5GU","r":"G-EUYK","t":"A320","category":"A3","alt_baro":"ground","lastPosition":{"lat":51.472914,"lon":-0.480347,"seen_pos":240.63},"parked_since":1795826475371,"dst":0.99,"dir":280.2}
```

An aircraft is listed once. A fix younger than 60 s makes it a live row again, without `parked_since`, and the stay goes on until a fix leaves the stand. The app reads `parked_since`, draws the aircraft as resting, and says how long it has stood there. A release of the app that does not read it takes the row as an old position on the ground: it draws the aircraft resting at its last fix with the time since its last signal, until that is 18 hours old.

A served fix is only as new as the backend's last poll of that place, while adsb.lol serves positions as it hears them. On 30 November 2026, for `/v2/point/40.720/-73.980/250` right after the second of two local ticks, the backend listed 421 aircraft and adsb.lol 437, with 417 in both. The median `seen_pos` was 4.8 s from the backend and 0.27 s from adsb.lol. Moved to the same instant, the two positions of the same aircraft were 9 m apart at the median and 37 m at p90. Of the 20 aircraft only adsb.lol listed, 19 were on the ground. In a run where the place was last polled earlier in the tick, the median `seen_pos` was 34 s. The app draws an aircraft faded once its fix is 30 s old. A place someone watches gets an adsb.fi call about every 11 s. See [Places watched now](#places-watched-now) for how old its positions were.

### Airports' ground in an area reply

`/v2/point` and `/v1/aircraft` carry one more key, `airports`: for each airport of the area, how many aircraft are on its ground. A client draws an airport's count from it. It must not count the rows instead: a point query lists the 200 nearest parked aircraft only, so around New York the nearest airport to the centre of the view was whole and the others were cut, and the cut moved with the map.

```json
"airports":[{"icao":"KJFK","lat":40.6394,"lon":-73.7793,"parked":260,"moving":2},{"icao":"KTEB","lat":40.8501,"lon":-74.0608,"parked":30,"moving":0}]
```

| Key | Type | Meaning |
|---|---|---|
| `icao`, `lat`, `lon` | string, numbers | the airport, as in a leg's `origin`: the ICAO code, or OurAirports' ident where it has none |
| `parked` | integer | aircraft in an open stay on its ground, heard in the last 30 days, whether their transponder is on or off |
| `moving` | integer | aircraft heard on its ground in the last 180 s that are not parked: taxiing, rolling, or stopped for under 5 minutes |

An aircraft belongs to the nearest airport of the table within 7 km, as on [the airport's board](#the-routes), so `parked + moving` is that board's `counts.ground`. Vehicles and transmitters are never counted, with `vehicles=1` or without. The counts are over every aircraft the backend holds, and they are the airport's own: the same from wherever the area is centred. An airport is listed when it lies in the circle or the `bbox`, or within 7 km of it, because an aircraft in the area can stand at such an airport. One with nobody on its ground is left out, and the list is in the order of the idents. With no aircraft on any ground the key is `[]`. A backend older than this, and adsb.lol, send no `airports` key, and the apps then count the rows as they did before. `/v2/hex`, `/v2/callsign` and `/v2/reg` have no such key.

The counting rides on the pass a reply makes over the aircraft anyway. On 25 December 2026, `cargo test --release ground_summary_cost -- --ignored --nocapture` held 32,000 aircraft, 20,000 parked and 2,000 taxiing at airports and 10,000 in the air, in a native release build: a pass that only looks at each aircraft took 3.4 ms, and one that also counts the ground took 4.4 ms for 250 nm around London, 6.1 ms for Europe and 8.2 ms for the whole world, where 22,000 aircraft are looked up, about 220 ns each. The same change asks the box around a point query's circle before working out a distance, and a `bbox` before building a row, so no reply got slower. In the load test of the same day with 32,000 aircraft in workerd (`SKYTRACE_E2E_LOAD_COUNT=32000`), 7,965 of them on the ground at 3,187 airports, the median of 25 requests, twice before and twice after:

| Route | Before | With `airports` | Added to the reply |
|---|---|---|---|
| `/v2/point` at 250 nm around London, 138 airports | 31 to 33 ms | 30 to 32 ms | 9,061 bytes of 562,800 |
| `/v1/aircraft` for Europe | 29 to 34 ms | 18 to 21 ms | 47,316 bytes of 1.5 MB |
| `/v1/aircraft` for a 2° box | 21 to 22 ms | 8 to 9 ms | 1,682 bytes |
| `/v1/aircraft` for the whole world, 3,187 airports | 103 to 111 ms | 100 to 101 ms | 211,307 bytes of 10.7 MB |

The build measured as "before" had no standing routes, so its rows carried fewer predictions and it had a little less to do.

## Search

`/v1/search` looks through every aircraft the backend holds: live ones, parked ones, and quiet ones that no feed has heard for over 180 s. It matches `q` against the callsign, the registration and the ICAO address. Case and everything other than letters and digits are ignored, so `ec mxv` finds `EC-MXV`. Zeros at the start of a callsign's number count as nothing, as VRS standing data normalises callsigns, so `IBE317` finds `IBE0317` and the reverse. `q` must have 2 to 16 letters and digits. `limit` is 10 by default and at most 25. A parked vehicle or obstacle is found only with `vehicles=1`.

Exact matches come first, then values that start with `q`, then, when `q` has 3 or more letters and digits, values that contain it. Within each, a match on `q` as typed comes before one on a flight number, a callsign before a registration before an address, live before parked before quiet, and shorter values first.

A flight number with the airline's IATA code, such as `FR1234`, `FR 1234` or `ba 117`, is also read as the callsign the airline's ICAO code gives: `RYR1234`, `BAW117`. An IATA code can belong to more than one airline, and each is tried: `BA117` tries `BAW117` and `SHT117`, British Airways Shuttle. A flight number is a 2-character code, then 1 to 4 digits after any leading zeros, then at most 2 letters. The codes are the 1,375 airlines with both codes in the airlines table of [VRS standing data](https://github.com/vradarserver/standing-data) (CC0), kept in `data/airlines.tsv`. `scripts/update-airlines.sh` rebuilds that file. The mapping lives here rather than in the app, so it changes without an app release and serves every client, and the same pass over the aircraft counts each airline's callsigns, below.

The body is `{"now_ms", "q", "tried", "airlines", "total", "results", "estimated", "inferred"}`. `q` is the query as matched, `tried` is `q` and the callsigns its flight number stands for, `total` counts every match in `results`, `results` holds the first `limit`, and `estimated` and `inferred` are described [below](#estimated-in-a-search). Each row has `icao`, `callsign`, `reg`, `type`, `category`, `state`, `lat`, `lon`, `alt_ft`, `ground`, `gs_kt`, `track`, `fix_ms`, `age_s`, `match` (`exact`, `prefix` or `contains`), `field` (`callsign`, `reg` or `icao`), and `via`, the IATA code, when the match was on a flight number. Then `class` for a vehicle or obstacle, and, for a `live` row only, the [reported fields](#reported-fields-emergencies-and-class) a feed gave, `squawk` and `emergency` among them. `state` is one of:

- `live`: the served fix is at most 180 s old, as in `/v1/aircraft`.
- `parked`: on the ground in an open stay, not live, and heard in the last 30 days, as a point query lists it. The position is where it stopped, `fix_ms` is when it was last heard, and `parked_since_ms` is when the stay began. `alt_ft` and `gs_kt` are null.
- `quiet`: neither, such as a flight beyond every feed's reach. The position is its served fix, `age_s` old. The tracker drops an aircraft that is not parked after 30 minutes of silence.

Parked aircraft are listed because people look for a flight that has landed, and for an airframe by its registration. `/v2/callsign` answers as adsb.lol does, live aircraft only, so a parked aircraft with its transponder off is not found there: on 6 December 2026, `/v2/callsign/IBE04BH` was empty while IBE04BH stood parked at Barcelona. A parked aircraft keeps the callsign of the flight that brought it, which can be days old, so its row says `parked` and since when, and it comes after a live aircraft with the same match. That evening 7,453 of the 7,656 parked aircraft that were not live had a callsign. A stay is stored with its callsign, registration, type and category, so a search finds a parked aircraft by its registration after a restart too. A stay that a backend older than these columns stored has only its callsign until a feed hears the aircraft again.

<a id="estimated-in-a-search"></a>`estimated` lists the matching aircraft at an [estimated position](#estimated-positions): a flight that went silent at cruise, such as one over an ocean. It is a list of its own, as in the area replies, at most `limit` long and best match first. Each row is the row described there, with `estimated: true`, then `match`, `field` and `via` as above. It has no `state`, `fix_ms` or `age_s`, and is never a row of `results` or counted in `total`, so a client from before the list shows none of them as heard. The aircraft is matched by the callsign and registration of the leg it was lost on. For its first 30 minutes of silence it is still held, and it is then also a `quiet` row of `results` at its last fix, as it was before: a client that reads `estimated` shows it once, as estimated.

<a id="inferred-in-a-search"></a>`inferred` lists the matching aircraft [taken to stand at an airport](#inferred-in-a-lookup) where nobody hears the ground, in the same way: a list of its own, at most `limit` long, best match first, each row the row described there with `match`, `field` and `via`. None is a row of `results` or counted in `total`. The aircraft is matched by the callsign and registration of the leg that came down. Before this list a search for such an aircraft found nothing once the tracker had dropped it, half an hour after its last fix: on 28 December 2026 `OO-SBA`, landed at Tenerife South by inference, could not be found or opened.

Each of the three lists is in the order above. A client that shows them as one list merges them by `match` (`exact`, `prefix`, `contains`), then a row without `via` before one with it, then `field` (`callsign`, `reg`, `icao`), and takes `results` first where those are equal. An exact match is then first whichever list holds it. The web app appended `estimated` after `results`, so `DAL17`, estimated, came ninth under eight callsigns that only begin with it.

`airlines` lists each airline that `q` names, by an IATA code or by an ICAO code followed by a digit, with `icao`, and `iata` and `name` when VRS lists them. `live` counts its live aircraft whose callsign is the code and digits, perhaps with letters after them. `alphanumeric` counts those with letters after the digits, and `example` is the first in alphabetical order. Such a callsign, like easyJet's `EZY12KP`, does not carry the flight number on the ticket, so no flight number finds it. On 6 December 2026 at 21:00 UTC, 1,559 of the 7,246 live airline callsigns with an IATA code were alphanumeric: 295 of Ryanair's 320, 103 of easyJet's 105, 48 of Vueling's 56 and 27 of Iberia's 41, while Delta, American, United and Southwest had none. VRS standing data keys its routes by callsign, and its flight number column is the callsign's own digits, so it does not say which flight number an alphanumeric callsign carries. Matching routes instead would be a guess: of all 1,600 live alphanumeric callsigns, 579 had no VRS route, and 737 shared their route with two or more numeric callsigns of the same airline.

The IATA code on a ticket belongs to the airline that sells the flight. When another airline of the group flies it, such as easyJet Europe for some `U2` flights, the callsign carries that airline's ICAO code, which the table does not link to the ticket's code.

On a copy of the backend's aircraft from 6 December 2026, 11,204 live and 7,656 parked:

| Typed | Queries | Found in the first 10 | Listed first |
|---|---|---|---|
| A numeric airline callsign's flight number with its IATA code, as `FR1234` and as `fr 1234` | 11,374 | 11,374 | 11,350 |
| A live callsign, in lower case | 11,070 | | 11,017 |
| A live registration, without its hyphen, in lower case | 11,154 | 10,970 | |
| A parked aircraft's callsign | 7,345 | 7,307 | |

Each aircraft keeps its callsign and registration in the form a search compares, built again only when a feed changes them. A search reads every aircraft once, as a point query does. On that copy, in a native release build, a search took about 1.7 ms and `/v2/point` around London at 250 nm 7.9 ms. `cargo test --release search_cost -- --ignored --nocapture` times one over 23,000 made-up aircraft.

## Flights

A flight here is one leg: from leaving the ground, or from the first fix in the air, to being on the ground again or lost. The backend has no schedule. Everything observed in a leg comes from the fixes: its times, its airports, its highest altitude and its distance. So `destination` is known once a leg has ended, never before. Where a leg in the air is expected to land is a prediction, kept apart in `predicted`. See [Predicted destinations](#predicted-destinations).

`src/flight.rs` steps the legs with every served fix. The rules are those the Android app used on the phone in `FlightTrace.kt`, plus the airports:

| Event | What happens |
|---|---|
| A fix in the air at 30 kt or more, or with no speed, and no open leg | A leg opens. A slower fix opens none: some aircraft report themselves airborne while they taxi. |
| The aircraft was heard on the ground at most 10 minutes before, within 50 km | The take-off is observed. The leg starts on that ground fix, and `takeoff_ms` is the first fix in the air. |
| It was last known on the ground within 50 km, longer ago, such as parked with its transponder off | The take-off is not observed, and the origin is still the airport it stood at. |
| A fix on the ground, at most 200 kt | The leg ends as `landed`. The landing is observed when the last fix in the air was at most 10 minutes before, and `landed_ms` is that ground fix. A ground fix under 60 s after an observed take-off is ignored, and so is one faster than 200 kt: both are bad air/ground bits. |
| A fix in the air at most 2 minutes after a landing | A touch-and-go: the same leg goes on, and `touch_and_goes` counts it. Later than that, a new leg opens. |
| A silence over 10 minutes during which the aircraft covered less than half its speed | It stopped somewhere unheard. The leg ends as `landed` with the landing not observed, and a new leg opens. Its destination is the airport its last fix was on an approach to, or else the one the new leg leaves from: see [Landings nobody heard](#landings-nobody-heard). A longer silence at its usual speed changes nothing. |
| The last fix was on an approach, 10 minutes or more ago, and the feed that gave it has since asked a circle that holds the airport and got no fix of the aircraft | The leg closes as `landed` there, `landing` `inferred`, and the aircraft is taken to stand at that airport. |
| No fix for 30 minutes | The leg closes: as `landed` and `inferred` when its last fix was on an approach, or in a descent towards the airport it was predicted to. Otherwise as `lost`. |
| A leg that is `lost`, or stopped unheard, and came down within 150 km of the airport the aircraft's next leg leaves | It becomes `landed` there, `inferred`, basis `departure`. |
| A leg closed for silence is heard flying again within 12 hours, and could have flown the silence | The same leg goes on, `airborne` again: one leg across an ocean, not two. |
| A leg's aircraft is heard on the ground within 12 hours of the leg's last fix | The leg becomes `landed` there, landing not observed. |
| It is heard on the ground later than that | A leg still in the air becomes `lost`: where the aircraft is 12 hours on is not where that leg went. No destination is set and no route is learned. |
| At a start, a leg in the air, or `lost` in the last 12 hours, whose aircraft has a stay on the ground that began after the leg's last fix and within 12 hours of it | The leg becomes `landed` at the first such stay, landing not observed, whether that stay is still open or not. This happens after a rollback: the older code keeps stays and no legs, so it parks the aircraft and leaves the leg in the air. The first stand is used, not where the aircraft stands now: after a long rollback it may have flown on twice since. The start logs how many as `flights_landed_parked`. |
| At a start, a leg stored as `lost` with no destination, last heard at or below 10,000 ft, whose aircraft's next leg began within 12 hours and left an airport at most 150 km from that last fix | The leg becomes `landed` there, `inferred`, basis `departure`: the rule three rows up, for the legs it never reached. That rule works on an aircraft's latest leg in memory, so a leg lost under a build from before it, or no longer in memory after a restart, stayed `lost` for good, as Tenerife South's arrivals of before 28 December 2026 did. The stored row has no vertical rate, so the altitude alone must say it was coming down, and no route is learned from it. It runs before the legs are read, changes only `status` and `dest` of such rows, and finds nothing the second time. The start logs how many as `flights_landed_where_left`. |
| At a start, a leg in the air | It goes on from the last stored point of its track, not from its row. A leg is written when it opens and when it ends, so the row of one in the air is as old as its take-off, while its track is stored up to at most 30 minutes before the restart. Without this a leg whose aircraft was next heard on the ground ended at its first fix: G-JZHS on 27 December 2026 was heard from Fuerteventura for 3 h 34 min, the backend restarted, and its leg to Leeds was served as a flight of 0 minutes with one point. The start logs how many as `flights_caught_up`. Legs already stored that way stay as they are. |

Surface vehicles and tower transmitters, by `class`, fly no legs.

### Landings nobody heard

Some airports are heard in the air and not on the ground, and some not below a few thousand feet. On 28 December 2026 Tenerife South's board had 1 arrival, 36 departures and nobody on the ground in 12 hours, and Gran Canaria's 57 arrivals and no departure. A leg now lands without a ground fix in three ways, and says which in `landing_basis`. Each is a conclusion and never a measurement: `landing` is `inferred`, `landed_ms` stays null and `landing_observed` false.

| Basis | The leg's last fix | And then | Destination |
|---|---|---|---|
| `approach` | at or below 5,000 ft, descending 300 ft a minute or more, by the rate reported or else by the fix before; the nearest airport at most 15 km away; at most 250 kt; and, farther than 5 km out, a track within 90° of the way to the airport | silent for 10 minutes while the feed that gave the fix asked a circle holding the airport 20 km inside its edge, and returned no fix of it; or silent for 30 minutes | that airport |
| `approach`, a helicopter (type code of a helicopter, or category `A7`) | at or below 5,000 ft, descending 100 ft a minute or more, at most 110 kt, the nearest airport at most 5 km away, any track | the same | that airport |
| `descent` | at or below 25,000 ft, descending 300 ft a minute or more, at most 150 km from the airport the leg was [predicted](#predicted-destinations) to | silent for 30 minutes | the predicted airport |
| `departure` | descending 300 ft a minute or more, or at or below 10,000 ft, the leg ended with no destination | the aircraft's next leg, within 12 hours, starts at an airport at most 150 km from that fix | that airport |

The table of airports has no runways, no elevations and no heliports, so an approach is judged against the airport's reference point and by barometric altitude, and a helicopter that lands at a hospital or a private pad lands nowhere the backend knows.

Why 10 minutes. In adsb.lol's archive of 26 December 2026, the whole world, 880 aeroplanes were last heard on such an approach and then silent for 4 to 10 minutes: 482 of them were next heard flying nearby, a circuit, a touch-and-go or a go-around. Silent for 10 minutes or more, 18,532 of 18,622 were next on that airport's ground or left from it, and most of the other 90 looked at had landed and were next heard at cruise hours later. A helicopter by the aeroplane's thresholds was right 664 times of 671, and by its own 532 of 532. A leg lost in a descent was next heard at the airport its published route named 1,073 times and at another 43 times, half of those the other airport of the same city; 3,677 more were next heard too high or too far to tell.

What is not a landing: an approach that is heard again inside 10 minutes; a fix that is level, climbing, faster than 250 kt, or pointing away from the airport more than 5 km out; a loss at low level with no airport of the table within 15 km. A leg closed this way that is heard flying again, and could have flown the silence, goes on as the same leg, as every leg closed for silence does. One heard on that airport's ground within 12 hours becomes an ordinary leg found on the ground, `landing` `found`.

An inferred landing feeds the airport's board with its marker. It is never scored: [the predictions' tally](#how-often-the-predictions-are-right) counts only landings that were heard. `approach` and `departure` teach the callsign's route as any landing does, since neither rests on a prediction. `descent` teaches nothing and counts for nothing, since its destination is the prediction.

The sequences behind this are in `tests/fixtures/inferred`: 14 legs lost on the way down to Tenerife South with the leg each aircraft flew next, 12 legs first heard after leaving Gran Canaria, and 17 from the archive day: approaches that went silent and were then found there, helicopters, approaches silent for under 10 minutes, go-arounds heard throughout, and two losses at low level far from any airport. Of the 14 at Tenerife South, none was an approach, last heard at 4,600 to 24,075 ft and 20 to 106 km out: 6 land by `descent`, having a published route there, and 8 by `departure`. Of the 36 departures on that board, 33 had such a leg before them.

### Aircraft taken to stand where nobody hears the ground

After an `approach` or `descent` landing the aircraft is taken to stand at that airport: "last seen landing here, not heard on the ground". It is never a parked row, never in `ac`, `aircraft`, a board's `ground`, or any count of those, which are measured. It ends with the first fix of the aircraft anywhere, and after 30 days of silence, as a parked stay does. A `departure` landing stands nobody anywhere: the aircraft has left. The airport is then the origin of the aircraft's next leg when its first fix is within 50 km, take-off not observed, which is what gives Gran Canaria its departures.

`/v2/point` and `/v1/aircraft` carry two keys for them: `inferred`, the latest 200 rows of the airports the reply's `airports` would list, newest first, and `airports_inferred`, the count of all of them by airport.

```json
"inferred":[{"icao":"a12345","callsign":null,"reg":"N979CC","type":"EC45","category":"A7","inferred":true,"basis":"approach","airport":{"icao":"KBKL","iata":"BKL","lat":41.5175,"lon":-81.6833},"lat":41.5175,"lon":-81.6833,"position":"airport","since_ms":1798275387000,"last_heard":{"lat":41.51656,"lon":-81.68235,"alt_ft":625,"km":0.1},"flight_id":"a12345-1798275374000"}],
"airports_inferred":[{"icao":"KBKL","lat":41.5175,"lon":-81.6833,"inferred":1}]
```

`lat` and `lon` are the airport's reference point, and `position` says so: nothing measured where the aircraft is. `since_ms` is when it was last heard, in the air, and `last_heard` where, with the distance from the reference point. `flight_id` is the leg that came down. `type` and `category` are there so that a client draws a helicopter as one. A backend older than this sends neither key. `/health` counts them as `inferred`. They are kept in the table `inferred_stands` and put back at a start.

<a id="inferred-in-a-lookup"></a>**Finding one.** Such an aircraft has no row of `ac`, `aircraft` or `results`, so it is also given where a client looks one aircraft up, each time under the key `inferred`, with the row above and `inferred: true`:

| Route | `inferred` |
|---|---|
| `/v2/hex/{hex,...}` | a list: the rows of the addresses asked, in the order asked. Never in `ac` or `total`. |
| `/v1/search` | a list: the matching rows, each with `match`, `field` and `via`. Never in `results` or `total`. See [Search](#inferred-in-a-search). |
| `/v1/aircraft/{icao}` | the row, or null. The route answers for an aircraft known only by its inferred stand. |

```json
{"ac":[],"total":0,"estimated":[],"inferred":[{"icao":"4ca6fb","callsign":null,"reg":"N979CC","type":"EC45","category":"A7","inferred":true,"basis":"approach","airport":{"icao":"KBKL","iata":"BKL","lat":41.5175,"lon":-81.6833},"lat":41.5175,"lon":-81.6833,"position":"airport","since_ms":1798275387000,"last_heard":{"lat":41.51656,"lon":-81.68235,"alt_ft":625,"km":0.1},"flight_id":"4ca6fb-1798275374000"}]}
```

A client from before the key reads `ac` or `results`, finds nothing and says so, as it did. One that reads it shows the aircraft as last seen landing at `airport` and not heard on the ground, with the leg `flight_id` as its last flight, and never draws `lat` and `lon` as a position of the aircraft: `position` is `airport`. `contract/fixtures/v2_hex_inferred.json` and `v1_search_inferred.json` are the two replies. One takes 144 bytes in memory and its place in the table, so 20,000 of them about 4 MB; the load test holds none, so that is not in the figures of [Memory](#memory).

An airport is the nearest one in the table within 7 km of a fix on the ground. When the take-off was not heard, the origin is the nearest airport within 15 km of the first fix, but only at or below 5,000 ft and climbing at 300 ft a minute or more, by the rate the aircraft reports. A first fix that is level, or has no rate, names no origin. The table is `data/airports.tsv`: the 5,280 large and medium airports of [OurAirports](https://ourairports.com/data/) (public domain) that the web app lists in `public/airports.json`, cut down to ident, IATA code and position. The apps hold the names. `scripts/update-airports.sh` rebuilds it.

### Heliports and small airfields

A helicopter rarely lands at a large airport, and `data/airports.tsv` has only the 5,280 large and medium airports of OurAirports. `data/places.tsv` adds its 23,388 heliports and 42,742 small airfields, with their names, since no app holds them. `scripts/update-places.sh` rebuilds it. Closed places, seaplane bases and balloonports are left out.

What an aircraft can be given follows what it is (`places::Lands`):

| Aircraft | By | Can begin or end a leg at |
|---|---|---|
| A helicopter | emitter category `A7`, or a helicopter's type code | an airport, a small airfield or a heliport |
| A light aircraft, a glider or an ultralight | emitter category `A1`, `B1` or `B4` | an airport or a small airfield |
| Anything else, and anything unknown | | an airport alone |

So an airliner is never given a heliport, whatever is nearest. Of the places an aircraft can be given, the nearest one within its reach is taken:

| | Airport | Small airfield | Heliport |
|---|---|---|---|
| A fix on the ground, and a parked aircraft | 7 km | 2 km | 500 m |
| A helicopter's last fix on an approach, or first fix in a climb | 5 km | 3 km | 1 km |
| A light aircraft's, the same | 15 km | 2 km | |

A helicopter on a hospital's roof 4 km from an airport is at the hospital's helipad, and one parked on the airport's apron is at the airport. A stop near none of them stays unnamed. A helicopter first heard climbing is now given an airport only within 5 km, not 15: it lifts off from places no table has.

A place is a leg's `origin` or `destination` with two more keys than an airport, its `name` and its `kind`, `heliport` or `airfield`:

```json
{"icao": "GB-0343", "iata": null, "lat": 51.5179, "lon": -0.0583, "name": "The Royal London Hospital Helipad", "kind": "heliport"}
```

A parked row says where the aircraft stands, in the same object: `place` in `/v1/stationary` and `/v1/search`, `parked_at` in `/v2/point`. There `kind` is `airport` for an airport, which has no `name`. The key is missing when the aircraft stands near nothing it can land at.

A place is no airport to anything else. It has no board, routes or weather: `/v1/airports/GB-0343/board` answers `404` with `GB-0343 is The Royal London Hospital Helipad, a heliport: only a large or medium airport has a board, routes and weather`. No route is learned to or from one and nothing is predicted to one. A landing inferred at one ends the leg there, but the aircraft is not listed in `inferred`, which is by airport. No map draws them.

The `flights` table is unchanged: `origin` and `dest` hold the place's ident. The code before this reads an ident it does not know as no airport, so after a rollback such a leg has no origin or destination, and the row keeps them. A helicopter's leg stored before this, or read from the archive, has no destination in its row when no airport was near: if its touchdown was heard, the reply names the heliport or small airfield its last fix is at. Nothing says where such a leg began.

**The evidence, 28 December 2026.** Of 404 helicopters standing still in `/v1/stationary`, 212 stood within 3 km of an airport of the table, 80 within 500 m of a heliport, 91 within 2 km of a small airfield and 15 nowhere near any. Of 2,050 legs of 72 of them that ended on the ground, in this backend's legs and the 30 archive days, 621 ended within 3 km of an airport, 976 within 500 m of a heliport, 208 within 2 km of a small airfield, 40 between 3 and 7 km from an airport and 205 nowhere. For the landings nobody heard, on the archive day of 26 December: of the helicopters last heard descending within 1 km of a heliport and heard again, 997 of 1,045 were next heard there, within 3 km of a small airfield 250 of 266, and of the light aircraft within 2 km of a small airfield 1,229 of 1,325. Most of the others had landed there and were next heard elsewhere hours later.

**In the Canary Islands** OurAirports lists 14 heliports and 4 small airfields, and they are in the table. No source had a helicopter there to test with: none among the 4 open stays and the 44 live aircraft of the islands that day, none among the 306 aircraft the archive heard within 70 km of Tenerife South on 26 December, and none of the 72 helicopters sampled had a leg there. The feeds hear nobody below about 5,000 ft at Tenerife South, so a helicopter parked there is heard only if a receiver nearby is added.

**What it costs.** `build.rs` packs the table into 3,126,569 bytes that are searched in place, sorted by latitude: no heap and nothing to do at a start. The Worker's wasm grew from 6,945,421 to 10,081,834 bytes, 3,666,074 to 5,127,403 gzipped, before `wasm-opt`. A lookup reads the band of latitudes its reach covers. Natively, `cargo test --release places_cost -- --ignored --nocapture` measured 0.14 µs for the airport alone, as before, 0.6 µs for a light aircraft and 1.0 µs for a helicopter. It runs when a leg opens or ends and once per parked row of a reply, never per fix in the air.

### A leg

Every flight route lists legs in this shape:

```json
{"id":"4ca6fb-1800000000000","icao":"4ca6fb","callsign":"RYR922","reg":"EI-DYX","type":"B738","status":"landed","first_seen_ms":1800000000000,"takeoff_ms":1800000060000,"takeoff_observed":true,"landed_ms":1800007500000,"landing_observed":true,"landing":"observed","landing_basis":null,"last_seen_ms":1800007500000,"origin":{"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599},"destination":{"icao":"LEBL","iata":"BCN","lat":41.2971,"lon":2.0785},"predicted":null,"max_alt_ft":36000,"distance_km":1147.9,"touch_and_goes":0,"last":{"lat":41.2971,"lon":2.0785,"alt_ft":0}}
```

| Key | Type | Meaning |
|---|---|---|
| `id` | string | `{icao}-{first_seen_ms}`. It never changes, and `/v1/flights/{id}` takes it. |
| `icao` | string | the aircraft's 24-bit address, 6 hex digits |
| `callsign`, `reg`, `type` | string or null | as the feeds gave them during the leg. The callsign is the last one heard in the air. |
| `status` | `"airborne"`, `"landed"` or `"lost"` | `lost`: not heard for 30 minutes and not seen to land |
| `first_seen_ms` | integer | the first fix of the leg: the last one on the ground when the take-off was observed, or else the first one in the air |
| `takeoff_ms` | integer or null | the first fix in the air, only when the take-off was observed |
| `takeoff_observed` | boolean | `takeoff_ms` is not null |
| `landed_ms` | integer or null | the first fix on the ground, only when the landing was observed |
| `landing_observed` | boolean | `landed_ms` is not null. A leg can be `landed` with this false: it is on the ground, and nobody heard when it got there. |
| `landing` | `"observed"`, `"found"`, `"inferred"` or null | how the landing is known. `observed`: a feed heard the touchdown. `found`: the aircraft was heard on that airport's ground afterwards. `inferred`: nobody heard it on the ground there. Null for a leg that has not landed, and for one that stopped nobody knows where. |
| `landing_basis` | `"approach"`, `"descent"`, `"departure"` or null | what an `inferred` landing rests on: see [Landings nobody heard](#landings-nobody-heard). Null otherwise. |
| `last_seen_ms` | integer | the last fix of the leg: the landing when it was observed, or else the last fix in the air |
| `origin`, `destination` | object or null | `{"icao", "iata", "lat", "lon"}`. `icao` is the ICAO code, or OurAirports' ident where the airport has none, and is the key of the apps' own airport table. `iata` is null when the airport has none. Null when no airport of the table was near, or the end was not heard low enough. For a helicopter or a light aircraft it can be a heliport or a small airfield, with its `name` and `kind`: see [Heliports and small airfields](#heliports-and-small-airfields). |
| `predicted` | object or null | where the leg is expected to land, only while it is `airborne` and something predicts it. Never an observation: see [Predicted destinations](#predicted-destinations). |
| `max_alt_ft` | integer or null | the highest altitude heard in the air, barometric when the feed has it |
| `distance_km` | number, one decimal | the distance along the fixes, in steps of 500 m or more. A silence counts as the straight line across it. |
| `touch_and_goes` | integer | landings that were followed by a take-off within 2 minutes |
| `last` | object | `{"lat", "lon", "alt_ft"}` at `last_seen_ms`. `alt_ft` is 0 on the ground and null when the feed gave none. |

All times are Unix milliseconds. A leg in the air is read from memory, so it is current to the last fix.

### The routes

`GET /v1/aircraft/{icao}/flights?limit=` lists an aircraft's legs, newest first. `limit` is 20 by default and at most 100. An aircraft with no leg gets `count` 0, not a `404`. `before_ms=` asks for the legs that began before that time: the reply's `next_before_ms` is the value to send for the page after it, and null when there is none. The callsign route below pages the same way.

```json
{"icao":"4ca6fb","now_ms":1800007740000,"count":1,"flights":[leg, ...]}
```

`GET /v1/flights/{id}` gives one leg with its track, for a replay and an altitude and speed profile. `points` are `[t_ms, lat, lon, alt_ft, gs_kt, track]`, as in `/v1/aircraft/{icao}/history`, with 0 ft on the ground. They are joined from the stored segments and the open one, each point once, oldest first, from `first_seen_ms` to `last_seen_ms`, or to now while the leg is in the air. So the taxiing before and after is left out. A client draws a gap of over 10 minutes between two points as a silence, unless the time of the first of the two is in `bridged`. See [Simplified or silent](#simplified-or-silent). A malformed id gets a `400`, and an unknown one a `404`.

```json
{"now_ms":1800007740000,"flight":leg,"points":[[1800000000000,51.4707,-0.4599,0,15.0,160.0],[1800000060000,51.38931,-0.43959,2000,297.5,160.0],[1800001080000,50.0057,-0.09437,36000,297.5,160.0]],"bridged":[1800000060000]}
```

`GET /v1/callsign/{callsign}/flights?limit=` lists the legs flown under a callsign, newest first, over the 30 days kept: the history of a flight number across days. Case and everything but letters and digits are ignored. A flight number with an IATA code is also read as the callsign of each airline with that code, as in [Search](#search), and `tried` lists what was looked up. The match is on the whole callsign, zeros included, so `IBE317` does not find `IBE0317`. An alphanumeric callsign such as `EZY12KP` is found only as itself. `limit` is as above.

```json
{"callsign":"BA117","tried":["BA117","BAW117","SHT117"],"now_ms":1800007740000,"count":2,"flights":[leg, ...]}
```

`GET /v1/airports/{code}/board?kind=&limit=` is an airport's board. `code` is an ICAO or IATA code, in either case, and an airport that is not in the table gets a `404`. `kind` is `arrivals`, `departures` or `ground`, and picks one list, `arrivals` with `inbound` beside it. Without it the reply has them all. `limit` cuts each list: 50 by default, at most 200. `counts` says how long each list is before the cut, whatever `kind` is.

- `arrivals`: the legs that landed here in the last 12 hours, newest landing first. Each says how its landing is known in `landing`, and `counts` splits them by that same word: `arrivals_found` were found on the ground here after a touchdown nobody heard, `arrivals_inferred` were never heard on the ground, and the rest of `arrivals` were heard to touch down. On 28 December 2026 Gran Canaria's board had 75 arrivals, 57 found and 18 inferred, none heard to touch down: a client that says how many landings were not heard adds the two.
- `inbound`: the legs in the air whose `predicted.destination` is this airport, soonest `predicted.eta_ms` first, then those with no ETA, nearest first. These are predictions: each has a null `destination`, and its `predicted` says from what and how sure. A leg leaves this list when it lands, here or elsewhere, or when it flies away.
- `departures`: the legs that left here, newest first, whose aircraft is still in the air or whose leg ended in the last 12 hours. Their `status` says which. One in the air has its `predicted` destination when there is one.
- `ground`: the aircraft on the ground here now, the latest to arrive first. Here means within 7 km, with this airport the nearest. Vehicles and transmitters are left out.
- `usual`, beside `arrivals` and `departures`: what usually leaves and arrives in the next hours, from habit. It is in no other list and in none of these `counts`. See [What usually leaves and arrives](#what-usually-leaves-and-arrives).
- `ground_inferred`, beside `ground`: the aircraft [taken to stand here](#aircraft-taken-to-stand-where-nobody-hears-the-ground) that nobody hears on the ground, last heard first. Each is the row of an area reply's `inferred`, with `state` `inferred` and, while it is held, the leg as `flight`. `counts.ground_inferred` counts them, and `counts.ground` never does.

```json
{"now_ms":1800007740000,"airport":{"icao":"LEBL","iata":"BCN","lat":41.2971,"lon":2.0785},"window_ms":43200000,"counts":{"arrivals":1,"arrivals_found":0,"arrivals_inferred":0,"inbound":1,"departures":0,"ground":2,"ground_inferred":0},"arrivals":[leg, ...],"inbound":[leg, ...],"departures":[],"ground":[
  {"icao":"4ca6fb","callsign":"RYR922","reg":"EI-DYX","type":"B738","category":"A3","state":"active","lat":41.2971,"lon":2.0785,"last_seen_ms":1800007680000,"gs_kt":15.0,"flight":leg},
  {"icao":"40649f","callsign":"BAW5GU","reg":"G-EUYK","type":"A320","category":"A3","state":"parked","lat":41.2903,"lon":2.0704,"since_ms":1800000540000,"last_seen_ms":1800000600000}],"ground_inferred":[]}
```

A `ground` row's `state` is `parked`, in an open stay as in [Parked aircraft](#parked-aircraft), with `since_ms` and no `gs_kt`. Or it is `active`: heard on the ground in the last 180 s and not parked, so taxiing, or stopped for under 5 minutes, with `gs_kt` and no `since_ms`. `flight` is the leg that brought the aircraft here, and is there only while that is its latest leg and it ended in the last 12 hours.

`GET /v1/stats` takes no parameters:

```json
{"now_ms":1800007740000,"tracked":30781,"live":7314,"airborne":6064,"on_ground":1250,"parked":17530,"flights":{"today":41250,"day_start_ms":1799971200000,"airborne":6040},"predictions":{"routes":61200,"airborne":{"learned":2950,"standing":2100,"none":990},"since_start":{"learned":{"right":8120,"wrong":310,"dropped":95},"standing":{"right":5210,"wrong":940,"dropped":410}}},"feeds":[{"src":"adsb.fi","ok":true,"last_ok_ms":1800007731000,"failures":0,"last_error":null,"last_error_ms":null,"next_due_ms":1800007740000,"live":6419,"hour":{"hour_ms":1800007200000,"polls":88,"errors":0,"fixes":13120}}],"busiest_window_ms":3600000,"busiest_airports":[{"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599,"departures":38,"arrivals":41,"movements":79}]}
```

The numbers in this example are made up. `tracked` counts every aircraft held, `live` those whose served fix is at most 180 s old, `airborne` and `on_ground` split the live ones, and `parked` counts aircraft in an open ground stay heard in the last 30 days. `estimated`, a key after `parked` that the example lacks, counts the aircraft at an [estimated position](#estimated-positions): none of them is in `live` or `airborne`. `flights.today` counts the legs that started since `day_start_ms`, 00:00 UTC, and `flights.airborne` the legs in the air. `predictions` is described under [Predicted destinations](#predicted-destinations), and its `accuracy`, which the example lacks, under [How often the predictions are right](#how-often-the-predictions-are-right). `habits`, a key after `predictions` that the example lacks too, is under [What usually leaves and arrives](#what-usually-leaves-and-arrives). `feeds` has one entry per feed, in the order `opensky`, `adsb.fi`, `adsb.lol`, `flyitaly`: `ok` is true when its last poll succeeded, `live` counts the live aircraft whose served fix is its own, and `hour` holds this hour's counters. A feed that was never polled, such as FlyItalyADSB without a key, has `ok` false and a null `last_ok_ms`. `busiest_airports` are the 10 airports with the most take-offs and landings in the last hour, by the legs' origins and destinations.

### Predicted destinations

These are predictions from past flights, not schedules. The backend knows no timetable, no delay and no cancellation. It knows what a callsign flew before, and what VRS standing data publishes for it. A prediction is never written into `destination`: it has its own object, `predicted`, on a leg and on the aircraft's row in `/v1/aircraft` and `/v1/aircraft/{icao}` (`live` and `last`), and a client must label it as expected, not as fact.

```json
"predicted":{"destination":{"icao":"KJFK","iata":"JFK","lat":40.6394,"lon":-73.7793},"source":"learned","confidence":0.75,"observations":2,"few_observations":true,"distance_remaining_km":3361.7,"eta_ms":1800201540000}
```

| Key | Type | Meaning |
|---|---|---|
| `destination` | object | `{"icao", "iata", "lat", "lon"}`, as a leg's `destination` |
| `source` | `"learned"` or `"standing"` | `learned`: this backend saw the callsign fly there from the leg's origin. `standing`: VRS standing data publishes that route for the callsign. |
| `confidence` | number from 0.5 to under 1, two decimals, or null | for `learned`, the route's share of what the callsign flew from this origin, recent flights weighing more, pulled towards a half the fewer flights there were: 0.67 after one flight, 0.75 after two, 0.93 after twelve to the same place. [The formula](#when-a-learned-route-predicts) is below. Null for `standing`: nothing measures how often a published route is right for one flight. |
| `observations` | integer | how many legs this backend saw fly this route under the callsign since it first saw one. A route not flown for 30 days is forgotten and counts from 1 again. At least 1 for `learned`, 0 or more for `standing`. |
| `few_observations` | boolean | true for a `learned` route with fewer than 5 `observations`: too few for the confidence to be shown as a percentage. Both apps then say how often the route was flown, "flown once before to JFK", and no percentage. False for `standing`. A client from before the key shows the confidence. |
| `distance_remaining_km` | number, one decimal | the great circle from the last fix to the airport |
| `eta_ms` | integer or null | the expected landing, Unix milliseconds, to the minute. Null when the aircraft reports no ground speed or under 80 kt, when it is climbing below 30,000 ft on a route with no usual duration, and when the estimate is already past. |

On a leg, `predicted` is null when there is none. On an aircraft's row the key is left out, as the other optional keys are.

**What is learned.** When a leg ends as `landed` with an origin, a destination that differs from it, and an airline's callsign, its route gets one row in `routes`: the callsign, the two airports, how many legs flew it, when the last one left, and the typical duration, time of departure and days of the week. An airline's callsign is three letters, then 1 to 4 digits and letters that begin with a digit, such as `BAW117` or `EZY81RP`. Leading zeros are dropped, so `IBE0317` and `IBE317` are one. A registration flown as a callsign is not learned: an aircraft's own trips do not repeat as a flight number's do. A leg that goes on after a touch-and-go or a silence is taken back out. A route not flown for 30 days is forgotten, in memory at once and in storage at the daily purge.

<a id="when-a-learned-route-predicts"></a>**When a learned route predicts.** For a leg in the air with a callsign and an origin, the route from that origin is predicted when all three hold:

1. it was flown at least once,
2. it is where the callsign's latest leg from this origin went, and
3. it holds at least half the weight of the callsign's routes from this origin, each leg counting half for every 7 days of its age.

`confidence` is that share with two more legs counted, one that went there and one that did not: `(share × n + 1) / (n + 2)`, where `n` is how many legs the callsign was seen to fly from this origin on the routes still held. One flight is 0.67, not 1.0: the share alone called a single flight certain, and since one flight is enough to predict, most learned predictions rest on one. Five flights to the same place are 0.86, twelve 0.93, and a share of a half stays a half. It is a caution about small counts, not a measured rate: the [tallies](#how-often-the-predictions-are-right) say how often each tenth of it was right. So a flight number seen once is predicted where it went, one diverted flight stops the prediction of a route flown more often for the next flight only, and a flight number that moves to another route is predicted there once the new route outweighs the old: after 7 daily flights when the old one was flown daily for a month. Before the predictions were scored a route had to be flown twice. [What the sample showed](#what-was-measured-and-what-it-changed) is why once is enough. The prediction is by callsign, not by aircraft, so another aircraft on the same flight number is predicted too.

**The published route.** When no learned route predicts, the leg gets the next stop after its origin on the route VRS standing data lists for the callsign, as `standing`, unless the callsign's latest leg from this origin went somewhere else. A leg with no origin, first heard in the air, gets the far end of a published direct route when the aircraft is no farther from it than the route is long plus 80 km, and is not leaving it: an aircraft whose track points more than 90° away from that airport, and that is climbing at 300 ft a minute or more or is over 100 km from it, has just left the route's far end and is flying the route the other way. The table is `data/vrs-routes.txt.gz` from [vradarserver/standing-data](https://github.com/vradarserver/standing-data), CC0, which `build.rs` packs into 3,990,576 bytes: 660,545 steps of 1,510 airlines between 3,801 airports, 6 bytes a step, kept in each route's order and searched in place. A stop the backend's airports table lacks is kept by its ident, so a route can be listed whole, and predicts nothing. It is crowd-sourced and as old as the day it was fetched, which `standing_as_of` says.

**Geometry.** The leg remembers how close it has been to the predicted airport. Once it is 80 km farther away than that, the prediction is dropped for the rest of the leg: a flight that turned back or diverted says nothing instead of something wrong. A leg that never gets closer is dropped after its first 80 km. 80 km allows a departure in the opposite direction and a hold. A prediction that was dropped stays dropped when the callsign changes and the leg is predicted anew, and the closest distance is kept across the change: two feeds that disagree about a callsign do not bring back the airport the flight turned away from.

**The ETA** is the time of the last fix, plus the remaining great circle at a speed, plus 8 minutes, plus 1 minute for each 8,000 ft of altitude, rounded to the minute. The speed is the reported ground speed, or the route's usual speed when that is faster: the great circle between the airports over the learned route's `typical_duration_s`. While the aircraft climbs at 300 ft a minute or more below 30,000 ft its ground speed says little: the ETA is then the remaining great circle at the usual speed with nothing added, since that speed is the whole flight's, and there is none when the route has no usual speed, as a published route and a learned one with no typical duration have none. The two allowances stand for the slower descent and the approach. They were 2 minutes and 5,000 ft, and guesses, until they were [fitted to 150 landings](#what-was-measured-and-what-it-changed). It knows nothing of winds ahead, of the runway in use or of holding.

**After a restart** the routes come back from storage and each leg in the air is predicted again once it is heard. That it had flown away before the restart is not kept, so a dropped prediction can come back until the aircraft is 80 km farther again.

`GET /v1/routes/{callsign}` lists what a flight number flew, newest first. The callsign is read as in `/v1/callsign/{callsign}/flights`, and `tried` lists what was looked up.

```json
{"callsign":"BA117","tried":["BA117","BAW117","SHT117"],"now_ms":1800184800000,"window_ms":2592000000,"count":1,"routes":[
  {"callsign":"BAW117","origin":{"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599},"destination":{"icao":"KJFK","iata":"JFK","lat":40.6394,"lon":-73.7793},"observations":2,"last_seen_ms":1800086460000,"share":1.0,"predicts":true,"typical_duration_s":27540,"typical_departure_utc_min":481,"days_utc":[5,6],"distance_km":5539.8}],
 "standing_as_of":"2026-10-24","standing":[
  {"callsign":"BAW117","origin":{"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599},"destination":{"icao":"KJFK","iata":"JFK","lat":40.6394,"lon":-73.7793},"distance_km":5539.8}],
 "standing_routes":[
  {"callsign":"BAW117","stops":[{"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599},{"icao":"KJFK","iata":"JFK","lat":40.6394,"lon":-73.7793}]}]}
```

| Key of a `routes` row | Type | Meaning |
|---|---|---|
| `callsign` | string | as learned, without leading zeros |
| `origin`, `destination` | object | airports, as on a leg |
| `observations` | integer | legs seen to fly it since the first one, not only in the last 30 days. A route that was forgotten counts from 1 when it is flown again. |
| `last_seen_ms` | integer | when the latest of them left, to the minute |
| `share` | number, two decimals | its share of the callsign's legs from this origin, weighted as above |
| `predicts` | boolean | whether a leg of this callsign leaving this origin now would be predicted here |
| `typical_duration_s` | integer or null | from take-off to landing, over the legs with both observed: a running mean that follows the last 10. Null when no leg had both. |
| `typical_departure_utc_min` | integer, 0 to 1439 | the minute of the UTC day it usually leaves at, the same kind of mean, taken around the clock so 23:50 and 00:10 give 00:00 |
| `days_utc` | array of integers | the UTC days of the week it left on, 1 for Monday to 7 for Sunday |
| `distance_km` | number, one decimal | the great circle between the airports |

The published route is given twice. `standing` holds each step VRS publishes for the callsigns tried, in the route's order, so `A-B-C` is two rows. A step to or from an airport the backend's table lacks is left out, and a step the route flies twice is listed once. `standing_routes` holds one row per callsign that has a route, with `stops`, every stop in the order VRS lists them: `KDFW-KATL-KDFW` is three stops. A stop the table lacks has its `icao` as VRS writes it and null `iata`, `lat` and `lon`. A client that shows the route as a chain of stops reads `stops` and joins nothing: joined from the steps, an out-and-back route can read the wrong way round, as 5,089 of the 34,812 routes with stops did before 27 December 2026, when the steps came sorted by airport. A backend older than that has no `standing_routes`. `count` is the length of `routes`. An unknown callsign gets empty lists, not a `404`.

`GET /v1/airports/{code}/routes?limit=` lists where the legs that left an airport landed, on the routes flown in the last 30 days, from airline callsigns only. The order is by the flights of late: each leg counts half for every 7 days of its age, as in `share`, so a route flown daily last year and once this month comes after one flown daily this month. `limit` is 200 by default and at most 1,000. `count` is the number of destinations before the cut, and `observations` the legs over all of them, counted since each route was first seen.

```json
{"now_ms":1800184800000,"airport":{"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599},"window_ms":2592000000,"count":1,"observations":2,"routes":[
  {"destination":{"icao":"KJFK","iata":"JFK","lat":40.6394,"lon":-73.7793},"observations":2,"callsigns":1,"last_seen_ms":1800086460000,"distance_km":5539.8}]}
```

`callsigns` is how many flight numbers flew there. Both routes are answered from memory.

In `/v1/stats`, `predictions.routes` is how many routes are held, `airborne` splits the legs in the air by what predicts them, and `since_start` counts, since the process started, the legs that landed at a listed airport with a prediction still standing as `right` or `wrong`, and those whose prediction the geometry took away as `dropped`. `since_start` flatters: it scores only the prediction that was still standing at the landing, and forgets everything at a restart. `accuracy` is the measure to read.

### What usually leaves and arrives

A board also says which flights usually leave and arrive in the next hours. This is habit, learned from the flights heard, and not a schedule: the backend has no timetable. It does not know that a flight was moved, dropped or added, and a client must say so and must not write "scheduled", "delayed" or "cancelled". `src/habits.rs` holds the rule, and reads only the learned `routes`. The [archive](#flights-from-adsblols-archive) feeds nothing here.

```json
"usual":{"basis":"habit","ahead_ms":14400000,"counts":{"departures":3,"arrivals":1},"departures_heard":true,"arrivals_heard":true,"departures":[
  {"callsign":"RYR922","origin":{"icao":"EGLL", ...},"destination":{"icao":"LEBL", ...},"usual_ms":1800961500000,"window_min":25,"basis":"habit","state":"due","seen":7,"of":7,"weekday":null,"days_utc":[1,2,3,4,5,6,7],"last_left_ms":1800875160000}, ...],"arrivals":[...]}
```

| Key | Type | Meaning |
|---|---|---|
| `departures` | array | flights that usually leave from 2 hours ago to `ahead_ms` ahead, and were not heard leaving, soonest first, cut to `limit` |
| `arrivals` | array | flights that usually arrive within `ahead_ms` and were not heard leaving their origin. One in the air is in `inbound` instead. |
| `counts` | object | how long the two lists are before the cut |
| `departures_heard`, `arrivals_heard` | boolean | false when what leaves this airport, or leaves for it, is not heard well enough to tell that a flight has not left. Then no row is `late`. |
| `callsign` | string | the callsign it is flown under. ADS-B carries the operating airline's alone, so a codeshare is one row. |
| `origin`, `destination` | object | as on a leg. `destination` is null when under half of its flights, the latest weighing more, went to one place. |
| `usual_ms` | integer | today's occurrence of the usual time, to 5 minutes: of the take-off in `departures`, of the landing in `arrivals` |
| `usual_departure_ms` | integer | in `arrivals` only: the usual take-off |
| `window_min` | integer, 25 to 60 | it usually leaves within this many minutes of its usual time, before or after |
| `state` | `"due"` or `"late"` | `late`: the window is over and nobody heard it leave. It may have left unheard, or not fly today. Two hours after its window it is no longer listed. |
| `seen`, `of` | integers | it left around that time on `seen` of the last 7 days, of the `of` on which it could be heard |
| `weekday` | object or null | the same, `{"seen", "of"}`, for this day of the week in the last 4 weeks, when the flight keeps to some days of the week. Then this is the pair to show. |
| `days_utc` | array | the UTC days of the week it left on in the last 4 weeks, 1 for Monday to 7 |
| `last_left_ms` | integer | when it last left |

A leg in `departures` whose take-off was heard has `habit`, `{"usual_ms", "off_min", "window_min"}`, when its flight number left from there on 3 days or more, within 30 minutes. `off_min` is how far it left from its usual time, above 0 when later. The key is left out otherwise, and for a take-off over 3 hours from the usual time.

**The rule.** A route holds its latest 15 departures to the minute. A flight number's departures from one airport are split where the clock has 90 minutes without any, so one flown at 06:00 and 14:00 has two habits, and minutes near midnight are neighbours. For each habit:

- The usual time is the median of its times, a flight counting half for every 5 days of its age and one of the same weekday three times.
- The window is three times the mean distance from it, as if three more flights had left 12 minutes off. So a flight seen twice gets a wide window, and a punctual one 25 minutes.
- A day counts for it when it left within an hour of that time, and against it when it did not and the airport was heard that day: at least a quarter as many flights as on its fullest. A day the backend was down counts for nothing.
- It is listed when it was kept on 2 days or more and the days say it is at least 60% likely to go. A day counts half for every 5 days of its age, and the same weekday 16 times. So a new record goes by the last days, and once there is a week the same weekday decides. Nothing has to be changed for that.
- It is listed as well when it left on each of the last 5 days though not a week ago, unless it was missed two weeks ago too: a flight that goes on every day but one is like that on the day it does not go.
- It is not listed when it left on neither of the last two days and did on both the same days a week before: it stopped. Of 35 such flights 11 left.

One whose callsign goes elsewhere now keeps its time and changes its destination.

**Why these numbers.** They were measured on 29 December 2026 on 3,095 flights of 106 flight numbers from 21 airports, 27 November to 29 December, from the archive, which the live backend does not learn from. The flight numbers were drawn from those of 24 aircraft in the weeks before, so that one that no longer flies was as likely to be in it. Take-off times differ from the mean of the earlier ones by 13 minutes at the median and 32 at the 80th percentile. A flight seen on each of the last 3 days left within an hour of its time on 87% of the next, and was not heard at all on 7%. One seen on 1 of the last 5 left on 17%. One seen the same day last week left on 86%, one not seen then on 25%.

The code of `src/habits.rs` then ran over the same flights as `Watch` runs, day by day:

| | Listed | Left in its window | Left outside it | Not heard | Of all that left, listed |
|---|---|---|---|---|---|
| 33 days | 1,738 | 1,432 (82%) | 151 | 155 | 59% of 2,410 |
| 28 and 29 December, only what the live backend had learned in 3 days | 88 | 65 (74%) | 18 | 5 | about 36% of 181 |

By airport it was 73% (São Paulo) to 88% (Amsterdam). Usual arrival times were 12 minutes off at the median and 30 at the 80th percentile. Of the flights not gone when their window ended, about half still left, and 2 hours later 1 in 10.

**What it gets wrong.** Around a holiday the days before say little: on 24 to 26 December 47 to 78% left within an hour of their time, by day. After a clock change every flight of that region leaves an hour from its habit, and the time follows after about 6 daily flights. A flight that goes once a week is listed after its second week. A route is learned only when a landing is heard, so on 29 December the live backend knew 62 to 89% of the departures of New York, London, Madrid, Tokyo, Atlanta and Amsterdam, 25% in Delhi, 22% in São Paulo, and none in Las Palmas, whose take-offs nobody hears.

**The tally.** Once an hour the backend takes down every flight it lists as usually leaving in the hour after next, at airports whose take-offs are heard, and looks 2 hours after each window whether it left. `/v1/stats` has the sum of the last 7 days in `habits`:

```json
"habits":{"from_ms":1800403200000,"listed":40,"in_window":33,"outside":4,"unheard":3,"share":0.825}
```

`share` is `in_window` of `listed`, and null before the first is judged. The rows are in `habit_scores`, one a day. What was taken down and not yet judged is lost at a restart, and counts for nothing. So does what could only be judged over 6 hours late, after a silence of the backend.

**What it costs.** Measured natively on 29 December 2026 with a release build: 2.7 ms for the busiest airport of a table of 82,000 routes and 50,000 legs, 13.5 ms at 400,000 and 100,000, and 25 ms and 109 ms for the hourly count. `cargo test --release habits_cost -- --ignored --nocapture` prints them. In workerd it takes longer. A route grew from 32 to 56 bytes in memory: 2 MB more at 82,000 routes, 9.6 MB more at the most a start reads.

### How often the predictions are right

The backend scores itself. Every leg whose landing is heard is compared with what the leg predicted, and the result is added to a tally that is stored. `src/score.rs` holds the rules.

**What is compared.** A prediction changes during a flight, so it is scored as it stood at two fixed moments:

| Checkpoint | The prediction scored | What it says |
|---|---|---|
| `first` | The first destination the leg was predicted to, with the first arrival time that prediction was given. A published route has an arrival time only once the climb is over. | What someone who opens the flight early is told. A prediction that the geometry took away later still counts here, as wrong when the flight landed elsewhere. |
| `half_hour` | What stood 30 minutes before the landing. The leg keeps what it predicts at the first fix of every 10 minutes, the last four of them, and the landing takes the newest that is 30 to 60 minutes old. | What someone waiting at the airport is told. A leg that predicted nothing then is not counted here, and neither is one shorter than 30 minutes or not heard for the hour before. |

The destination is right when the leg landed at the predicted airport. A landing with no listed airport within 7 km is right only within 15 km of the predicted one, the far end of a long runway, and wrong otherwise. The arrival time is scored only when the destination was right: its error is `eta_ms` less `landed_ms`.

**Which legs.** Those with `landing_observed` true, once the landing is 2 minutes old and so no touch-and-go. A leg that ends by silence, or is found on the ground later, is not scored: nobody heard when or where it came down. A leg under an airline's callsign that was never predicted anywhere is counted as `unpredicted`, so the share of flights that get a prediction can be read beside how good the predictions are. A leg put back after a restart is scored at `half_hour` only: what it was first told is not stored.

**What is stored.** Two tables, both new with the scoring and neither read by older code:

- `prediction_scores`: one row per UTC day of landing, source (`learned`, `standing` or `none`), confidence bucket and checkpoint, with how many legs were scored, how many were right, how many of those had an arrival time, how many of these were within 5, 10 and 20 minutes, and the sums of the errors with and without their signs. A few dozen rows a day at most, kept for 90 days. A tick writes the rows that changed in it.
- `prediction_misses`: the latest 200 predictions that were wrong, to look at: a wrong airport at either checkpoint, or an arrival time over 20 minutes off at the half hour. Older ones go at the daily purge.

Nothing else is kept per flight. In memory a leg that was ever predicted holds its five kept moments, 12 bytes each, and every leg a pointer to them.

**Buckets.** A learned route's bucket is its `confidence` in tenths, rounded down, `"0.5"` to `"0.9"`, and `"once"` for a route flown once before, whatever its confidence. A published route has no confidence, so its bucket says what stands behind it: `"no_origin"` for a leg first heard in the air, `"unseen"` for a route from the leg's origin that this backend never saw the callsign fly, and `"seen"` for one its latest leg from there flew.

`GET /v1/stats/predictions` takes no parameters:

```json
{"now_ms":1800201540000,"retain_ms":7776000000,"half_hour_ms":[1800000,3600000],
 "today":{"from_ms":1800144000000,"flights":5330,"unpredicted":1210,"predicted_share":0.773,"first":tally,"half_hour":tally,"sources":[
   {"source":"learned","first":tally,"half_hour":tally,"buckets":[{"bucket":"once","first":tally,"half_hour":tally}]},
   {"source":"standing","first":tally,"half_hour":tally,"buckets":[{"bucket":"unseen","first":tally,"half_hour":tally}]}]},
 "week":{...},"all":{...},
 "days":[{"day_ms":1800144000000,"flights":5330,"unpredicted":1210,"predicted_share":0.773,"first":tally,"half_hour":tally,"sources":[{"source":"learned","first":tally,"half_hour":tally},{"source":"standing","first":tally,"half_hour":tally}]}],
 "misses":[{"id":"4ca6fb-1800000000000","icao":"4ca6fb","callsign":"RYR922","checkpoint":"first","predicted_ms":1800000060000,"landed_ms":1800007500000,"source":"standing","bucket":"unseen","origin":{"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599},"predicted":{"icao":"LEGE","iata":"GRO","lat":41.901,"lon":2.7606},"actual":{"icao":"LEBL","iata":"BCN","lat":41.2971,"lon":2.0785},"eta_error_s":null}]}
```

A `tally` is:

```json
{"flights":4120,"right":3420,"share":0.83,"eta":{"flights":3300,"within_5_min":1500,"within_10_min":2013,"within_20_min":2900,"within_10_min_share":0.61,"mean_abs_error_s":540,"mean_error_s":-95}}
```

The numbers in both examples are made up. In a tally, `flights` are the legs scored at the checkpoint, `right` those that landed where predicted, and `share` their share to three decimals, null when none was scored. A tally counts only legs that were given a prediction. Beside the tallies of a period, `unpredicted` counts the legs under an airline's callsign that were given none, `flights` is those and the legs of `first` together, and `predicted_share` is the share of them that were given a prediction, to three decimals, null when there were none: what `first.share` is a share of. `eta.flights` are the right ones that had an arrival time. `mean_error_s` is above 0 when the times were too late. `today` counts the landings since 00:00 UTC, `week` today and the six days before, `all` everything kept. `days` lists up to 30 days, newest first, from the first day with a tally. `misses` are newest first: `id` is the leg's, `predicted_ms` when the prediction scored was made, `actual` null for a landing at no listed airport, and `eta_error_s` null for a wrong airport.

`/v1/stats` carries the week without its sources, as `predictions.accuracy`: `{"from_ms", "flights", "unpredicted", "predicted_share", "first": tally, "half_hour": tally}`. Both apps show one line from it in their statistics, how many flights were given a destination by `predicted_share`, how many of those rightly by `first`, and the arrival time by `half_hour`: "Destination predicted for 77% of 5,330 flights heard to land in the last 7 days, right for 83% of those · arrival time within 10 min for 61%, half an hour out". They show nothing until a predicted flight was scored.

#### What was measured, and what it changed

This is one sample, reconstructed offline, not a count of live predictions. The backend deployed on 27 December 2026 kept no prediction on a leg that had landed, so what its predictions were worth was worked out from what it did keep. That day it held the legs of about two days, and 427 `GET` requests took from it: the 4,716 arrivals on the boards of 25 large airports over those two days, the legs of 250 of their flight numbers, and the tracks of 150 of those legs. The rules were then replayed on these offline: each row's "before" is what the rules of that backend would have said, and "after" what the changed rules would.

| Question | Sample | Before | After |
|---|---|---|---|
| A published route from the origin: how often right? | 3,228 arrivals with an origin and an airline's callsign | Predicted 56.2%, of those 96.5% right (1,750 of 1,814) | not changed |
| The same for a leg first heard in the air | 1,426 arrivals without an origin | 83.3% right (955 of 1,146) before the check that the aircraft is not leaving the airport. On the 24 such legs with a track, 20 of 24 before it and 20 of 20 after | not changed |
| A route flown once before: where does the next flight from there go? | 102 legs with one earlier leg from the same airport, among 324 legs of 250 flight numbers | Not predicted from one flight. 50.0% of the 324 legs predicted, 96.9% of those right | The same place, 102 of 102, so one flight predicts: 64.5% predicted, 97.6% right |
| A published route against where the number last went | 3 legs where the two differed | Nothing was said | The last flight was right all 3 times, and is now what is predicted |
| The arrival time 30 to 60 minutes before landing | 144 legs with a fix then | 5.2 minutes early at the median. Within 5 minutes 48.6%, within 10 minutes 75.0% | 1.3 minutes early. Within 5 minutes 68.8%, within 10 minutes 88.9%. On the 74 legs the allowances were not fitted on: within 10 minutes 93.2%, where it had been 78.4% |
| The first arrival time a leg is given, with no usual duration | 147 legs | Within 10 minutes 49.0%, within 20 minutes 65.3% | Within 10 minutes 58.5%, within 20 minutes 76.2% |
| The same where the number flew the route before | 43 legs | Within 10 minutes 81.4% (35), within 20 minutes 97.7% | Within 10 minutes 76.7% (33), within 20 minutes 97.7%. At the half hour 90.2% within 10 minutes, where it had been 78.0% |

So three rules changed: `MIN_OBSERVATIONS` in `src/routes.rs` from 2 to 1, the ETA's allowances from 2 minutes and 5,000 ft to 8 minutes and 8,000 ft, and the altitude below which a climbing aircraft gets no ETA from its ground speed from 18,000 to 30,000 ft. What the sample did not support was left alone: the published routes and the 80 km of the geometry. The confidence was changed for another reason, after the sample: with one flight enough to predict, a share of 1.0 on a single flight read as certainty, so it is now [pulled towards a half](#when-a-learned-route-predicts) where the flights are few. The sample says nothing about whether that number is calibrated.

The live counters agree on the published routes: since its last start the deployed backend counted 26,856 right, 1,154 wrong and 1,939 dropped, 95.9% of those still standing at the landing.

What the sample cannot say, and a week of tallies will:

- **Days of the week.** Two days of a holiday week cannot show a flight number that goes elsewhere on Mondays. The `once` bucket holds exactly the predictions the new rule adds. If it reads well under the 97% of the others, `MIN_OBSERVATIONS` goes back to 2.
- **Whether the confidence means anything.** No learned route had a share under 1.0 in two days. With a week each bucket from `0.5` to `0.9` has its own share right, which is what a calibrated confidence would be read from.
- **The geometry.** How often a prediction is taken away in flight, and whether that was right, shows as the gap between `first` and `half_hour`. The replay could not apply the 80 km rule without every track.
- **Every airport and hour.** The sample was 25 large airports over about two days of one holiday week. The tallies count every landing heard, at regional airports and overnight too.
- **The real fixes.** The ETA was replayed on stored tracks, a point every few minutes with the climb rate worked out from the altitudes. The tallies use the rate the aircraft reports at the fix the prediction was made on.
- **Long flights.** Few of the 150 tracks were heard hours before landing: 51 had a fix two hours out. The first ETA of a flight across an ocean is scored like any other from now on.

### Estimated positions

No feed hears an aircraft over an ocean. Both free feeds stop about 250 nm off Ireland, so a flight from New York to London is silent for three to four hours, and it used to leave the map for that long. The backend now says where such a flight should be, in a list of its own, `estimated`, in `/v1/aircraft`, `/v2/point`, `/v2/hex`, `/v1/search` and `/v1/aircraft/{icao}`. An estimate is never a row of `aircraft` or `ac`, never in `count` or `total`, and never live. A client that does not read the list shows none of them.

```json
{"icao":"400773","callsign":"BAW176A","reg":null,"type":"B772","estimated":true,"lat":53.274772,"lon":-47.407494,"alt_ft":38000,"gs_kt":626.1,"track":74.4,"err_m":460290.0,"last":{"fix_ms":1800000211000,"lat":48.38846,"lon":-65.72472},"destination":{"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599},"distance_remaining_km":3135.7}
```

| Key | Type | Meaning |
|---|---|---|
| `icao`, `callsign`, `reg`, `type` | string or null | as the leg holds them |
| `estimated` | `true` | always. It marks the row wherever a client carries it. |
| `lat`, `lon`, `track` | numbers | worked out, never measured: the place on the great circle from the last fix to `destination` that the last ground speed reaches in the silence, and the bearing of that circle there |
| `alt_ft`, `gs_kt` | integer, number | as last heard |
| `err_m` | number | how far from `lat` and `lon` the aircraft may be, in metres. It grows with the silence. |
| `last` | object | `{"fix_ms", "lat", "lon"}`: when and where the aircraft was last heard |
| `destination` | object | the leg's [predicted destination](#predicted-destinations), which the estimate flies towards |
| `distance_remaining_km` | number | from the estimate to `destination` |

A row has no `src`, `fix_ms`, `state`, squawk or rate: nothing a measured row has that the estimate cannot know.

**When a flight is estimated.** All of these hold, by the constants `COAST_*` in `src/flight.rs`:

| Rule | Value | Why |
|---|---|---|
| Its last fix is this old | 10 minutes to 8 hours | On 26 December 2026 the fixes of one aircraft came 3 to 5 minutes apart inside coverage, and once 13, so a shorter silence is the polling. 10 minutes is also the silence the apps draw as a gap. From 3 to 10 minutes an aircraft is listed nowhere, as before. |
| That fix was at cruise | 25,000 ft or above, 300 kt or more, not descending at 300 ft a minute or more | Never an aircraft that is low, slow or coming down: it may land anywhere near. |
| The leg had a predicted destination | learned or published | Without one nothing says which way it went on. |
| That destination was far | 800 km or more from the last fix | |
| Its track pointed there | within 20° of the bearing to it | Of 7 legs with a destination that went silent at cruise that night, five were 2° to 20° off, AAL5 was 28° off, and ANA211, from Tokyo to London by the Pacific, 94°. |
| The estimate has not come near | more than 400 km from the destination | Receivers around an airport hear an aircraft from farther out. One still silent there is not where it is estimated to be. |
| It left what the feeds hear | a call that missed it, or an estimate 500 km or more from every airport | Silence alone does not say so. See below. |
| The aircraft is not heard | no served fix in the last 180 s | The first fix ends the estimate, and the leg goes on as [before](#flights). |

The leg must be in the air, or `lost` and still able to go on. One that began under a feed that is switched off is not estimated.

**Left coverage, or only not polled.** A feed is asked for one circle at a time, so an aircraft inside coverage goes unheard for as long as no call covers it. With adsb.lol alone, one circle every 3 minutes, 58 aircraft stood estimated against 208 heard after 24 minutes under the age rule alone, UAL1053 over South Carolina among them: its track has a silence of 9.9 minutes there, between two fixes of the same feed. So a silent leg is estimated only once one of these held since its last fix, and stays estimated until it is heard:

- **It was looked for and not found.** A successful circle call of the feed that gave its last fix, more than 70 s after that fix, held the estimate and its whole error radius, and did not return the aircraft. A feed returns positions up to 60 s old, so an older last fix after such a reply means the feed no longer hears it. Another feed's call says nothing, since feeds hear different aircraft, and neither does a circle that holds the last fix but not where the aircraft would be by then. OpenSky's world reply is not counted.
- **It is where no feed hears.** The estimate is 500 km or more from every airport of the table. Of 2,730 aircraft heard at cruise on 26 December 2026 the farthest from an airport was 413 km out, and receivers in Ireland heard the flights of `ocean-adsblol.json` up to 470 km out. This is what estimates a flight over an ocean that no call is aimed at. It starts later than 10 minutes when the last fix was near land: UAL201, last heard 270 km west of Honolulu, is estimated from 31 minutes on, 503 km from Kauai.

A flight that goes silent over land with no receivers, and that its feed does not look for, is not estimated: nothing says it is not just unpolled. Both are kept as one flag with the leg, in room the leg already had, and no grid or list of calls is held. A call checks the legs once its fixes are taken in, and a tick marks the legs estimated then, so that an estimate does not end where it comes within 500 km of an island or a coast.

**The error radius** is the distance between the estimate and where the aircraft would be had it kept its last track, plus a tenth of the way estimated for a ground speed that does not hold. AAL5 was heard again after 12.8 minutes and 167 km, 71 km from where the great circle put it: this radius is 100 km there. BAW176A, 13° off, has 64 km after 10 minutes and 460 km after 72. The tenth is a guess. No estimate was checked against a flight heard again after an ocean, because the deployed backend had no such flight yet.

**What an estimate does not do.** Its place is worked out when a reply asks for it, from the leg's last fix, and only that the leg left coverage is kept: no tick writes a row for it. So it adds no point to a track, opens, closes or changes no leg or stay, counts as no fix of any feed, and puts no leg on a board: `inbound` lists a leg while it is `airborne`, as before, and `arrivals` only one that was found on the ground. A leg holds 16 bytes more for it: the speed and track of its last fix, and the airport it was predicted to when it was closed as `lost`.

**After a restart** a leg has no speed, track or prediction until it is heard again, so nothing is estimated: every deployment takes the estimated aircraft off the map until they are next heard. `/v1/search` and `/v2/hex` list an estimated aircraft in their own `estimated`, as the area replies do, so a search for a flight over an ocean finds it, marked as what it is. `/v2/callsign` and `/v2/reg` answer for aircraft that are heard, as adsb.lol does.

`contract/fixtures/v2_point_estimated.json`, `v1_aircraft_estimated.json`, `v2_hex_estimated.json` and `v1_search_estimated.json` are the replies for BAW176A, and `e2e/test/coast.test.mjs` replays a crossing beside a flight that is only not polled.

### What the legs cost and where they are kept

A leg is written when it opens and when it closes, and again only when it goes on after a silence or a touch-and-go, or changes its callsign in the air. Nothing is written while it flies. So the row of a leg in the air is as old as its take-off, and memory holds the rest: every aircraft's latest leg, and the earlier ones of the last 12 hours that have an airport. The boards and `/v1/stats` are answered from memory alone, and the other routes read the rows and take a leg in the air from memory.

A start reads the `flights` table once to put the legs in the air and those of the last 12 hours back, and once more to count today's. A leg put back in the air gets 30 minutes from the start to be heard again. Its distance then counts the part flown before the start as the straight line from where its row left it, and its highest altitude only what is heard after the start, unless the row had it.

On 24 December 2026, under `wrangler dev` 4.177.0 with no cron and no tick, a database seeded with four legs and one segment started with `restored_flights` 2, and all five routes answered from it as documented here. No tick ran there, so the leg writes ran only on the tests' SQLite, not in workerd.

## Flights from adsb.lol's archive

Skytrace knows a flight only if it heard it. adsb.lol publishes what its network heard, every day since 2024, and this backend can serve flights from those days: the same legs with the same tracks, each marked as the archive's. Nothing is imported unless the owner runs the two commands below. The apps ask the backend and nothing else.

### What the archive is

Checked on 27 December 2026 against the releases of 25 and 26 December 2026.

- One release a day in `github.com/adsblol/globe_history_2024`, `_2025` and `_2026`, tagged `v2026.12.26-planes-readsb-prod-0`. The same day also has `-staging-0` and `-mlatonly-0` releases, which this importer reads only when `ARCHIVE_RELEASE` names one.
- A release is one tar in two parts, `.tar.aa` of 2,000,000,000 bytes and `.tar.ab`. Together they were 3,115,541,504 bytes on 26 December and 2,277,426,176 bytes on 25 December.
- The tar holds `./heatmap/NN.bin.ttf` first, about 0.75 GB, then `./traces/<last two hex digits>/trace_full_<icao>.json`, one file an aircraft. Each is gzip, whatever its name says. An address that starts with `~` is not an ICAO address.
- A trace is readsb's: `{"icao", "r", "t", "desc", "timestamp", "trace": [...]}`. `timestamp` is 00:00 UTC of the day in seconds. A row of `trace` is seconds after it, latitude, longitude, barometric altitude in feet or `"ground"` or `null`, ground speed, track, flags (1 stale, 2 new leg), vertical rate, an object with `flight` or `null`, the kind of position, then geometric altitude and rate, IAS and roll.
- One aircraft's day cannot be fetched alone. GitHub answers range requests, but the tar has no index and its folders are not in order, so finding one file means reading the tar until it comes. The importer reads a day whole.

### The licence, and what Skytrace must show

The three repositories are under ODbL 1.0: GitHub reports `ODbL-1.0`, and each README says "This database is made available under the Open Database License". The feeders' own data is CC0. What follows is a reading of the licence text, not legal advice.

- **Notice (4.3).** A page or screen made from the archive must make anyone who sees it aware that its content came from the database and that the database is under ODbL. The backend sends the words with every reply that has an archive flight, and both apps show them with links: "Contains information from adsb.lol globe_history, which is made available here under the Open Database License (ODbL)." with `https://github.com/adsblol` and `https://opendatacommons.org/licenses/odbl/1-0/`.
- **Share alike (4.4).** The tables the importer makes are a derivative database. Serving them to the public is a public use, so those tables are themselves under ODbL 1.0. A reply's `archive.licence` says so.
- **Kept apart (4.5).** The archive's legs are in their own tables and are never merged into the rows made from adsb.fi, OpenSky or FlyItalyADSB, whose terms differ. Side by side they are a collective database, and ODbL then covers only the archive's tables.
- **The method (4.6).** Whoever receives a reply made from the tables may ask for the tables or for the way they were made. The way is this repository: `src/archive.rs` and `src/bin/skytrace-archive.rs`, with the release named in `/v1/archive`. The repository must stay public for this to hold, or the tables must be offered.
- **No locks (4.7).** Archive flights may not be put behind terms or technical measures that stop a recipient from reusing them. A paid tier can charge for the service, but cannot forbid reuse of what it serves from the archive.

### How a day becomes legs

`skytrace-archive` is a program of this crate, built with `--features import`, that runs on any machine and never in the Worker. It reads the tar from standard input, a tar file or a folder of trace files, and feeds each aircraft's fixes to the code the Worker runs on live fixes: `flight::Flights` opens and closes the legs and finds the airports with `airports::nearest`, and `track::simplify` thins each leg's track. So a take-off, a landing, a lost leg and a touch-and-go mean the same in an archive leg as in one the backend heard. Times are whole seconds, as the archive has them. A `~` address and a ground vehicle are skipped.

Two rules are the importer's own, because it has the whole day in hand where the backend has only the last fix:

- **Another flight number is another flight.** The backend takes a lost leg up again when the aircraft is heard within 12 hours, since it cannot tell an ocean crossing from a landing nobody heard. When the silence was 30 minutes or more and the first callsign heard within 10 minutes of its end is not the one before it, the importer ends the leg there and begins a new one. Under the same callsign the leg goes on, as in the backend.
- **No leg of no distance.** A leg whose distance is 0 km is one fix or an aircraft that did not move, and is left out.

`--no-tracks` writes the legs without their tracks. Such a leg is listed with its times and airports, `/v1/flights/{id}` answers with `points: []`, and both apps then say that it has no track.

A leg's track is packed with `archive::encode`: varints of the differences in time, position, altitude, speed and track, about 11 bytes a point.

**Midnight.** A day's file ends at 24:00 UTC with many aircraft in the air. The importer writes `OUT/carry.json`: for each aircraft whose latest leg is in the air, was lost less than 12 hours before, or landed less than 2 minutes before, the leg, its track so far and what the reducer knew. The next day's run reads it and goes on with the same leg, so a flight over midnight is one leg with one id and one track. A leg in the air at the end of the last day imported is in `carry.json` only, and is served once the next day is imported. Days must be run in order with the same `OUT`, each once: `carry.json` names the day it was written after, and the importer refuses any day but the next, because the same day again, or a day after a gap, would begin from the wrong flights and write a day with legs missing. To begin again at some day, remove `carry.json`: the flights in the air at that day's start are then left out.

The importer writes `OUT/<day>/batch-NNNNN.json`, 2,000 legs each, and `manifest.json` last. A tar that ends early fails the run and leaves no manifest, and `archive-load.sh` refuses a day without one.

### The routes

| Route | Returns |
|---|---|
| `GET /v1/aircraft/{icao}/flights?limit=&archive=1&before_ms=` | As without `archive`, with the archive's legs of the aircraft among the others, newest first. Each archive leg has `"source": "adsb.lol archive"`. A leg the backend heard has no `source`. The body has `archive`: `{"source", "licence", "licence_url", "url", "notice", "count"}`, with `count` the archive legs in this reply. |
| `GET /v1/callsign/{callsign}/flights?limit=&archive=1&before_ms=` | The same for a callsign or flight number. |
| `GET /v1/flights/{id}` | An id the backend has no leg for is looked up in the archive. The reply then has `flight.source`, `archive` with the notice, and `bridged: []`. |
| `GET /v1/archive` | The notice and `days`: each imported day with its `release`, `aircraft`, `flights`, `points`, `track_bytes` and `imported_ms`. |
| `POST /v1/archive/import` | Takes one batch file. It exists only where `ARCHIVE_IMPORT_KEY` is set, and answers `404` otherwise. The key comes in the header `x-archive-key`. `403` for another key, `400` for a body that is not a batch. Replies `{"day", "stored", "listed"}`. |
| `DELETE /v1/archive/days/{day}` | Removes an imported day: the legs its import brought, their tracks and its line in `/v1/archive`. Under the same key as the import, and `404` without one. `400` for a day that is not like `2026-12-26`. Replies `{"day", "deleted", "listed"}`, with `deleted` the legs removed and `listed` whether the day was listed. A day that was never imported answers with 0 and `false`. |

Without `archive=1` no reply has an archive leg, so a client from before this change sees nothing new but the key `next_before_ms`. An archive leg that overlaps in time a leg of the same aircraft that the backend heard is left out: it is the same flight, and the backend's own is shown, on whichever page it is.

**Pages.** The newest legs heard would fill any list, and an airliner's archive flights would never come. So both lists are paged. A reply holds the newest `limit` legs that began before `before_ms`, of those heard and those of the archive together, and `next_before_ms`: the start of its last leg when older ones exist, else null. A client asks again with that value as `before_ms` and so goes back through the legs heard and then the archive's, each once. A page is cut before a leg is withheld or left out as the same flight, so it can show fewer than `limit` legs, or none, and still have a page after it. A backend from before the pages ignores `before_ms` and sends no `next_before_ms`: the apps then offer no earlier flights, and add nothing twice if they ask.

The feed switches of [Switching a feed off](#switching-a-feed-off) withhold rows by which feed gave them. They never read the archive's tables: an archive leg is served whatever `PERMITTED_FEEDS` and `DISABLED_FEEDS` say, and a leg the backend heard is withheld as before whatever the archive holds. The 30-day purge does not touch the archive either.

A leg belongs to the day whose import brought it: the day it ended in, or the day after for a leg in the air at midnight that was never heard again. Deleting a day reads every leg of the archive once, and SQLite keeps the freed pages for the next import: the file does not shrink.

Both apps list archive flights among the others, in an aircraft's "Recent flights" and a flight number's flights, each row ending in "adsb.lol archive", with the notice under a list that has one and in the open flight. Under each list "Show earlier flights" asks for the page before, while there is one. Both replay an archive flight like any other. Neither counts one as the flight an aircraft is on now, and the Android alerts never ask for the archive.

### What a day costs

Measured on the whole of 26 December 2026, release `v2026.12.26-planes-readsb-prod-0`, read on 27 December with `scripts/archive-day.sh` into an empty folder, so without the flights in the air when the day began. The earlier figures were six of the 256 folders multiplied by 256/6, and the last column says how far above the day they were.

| | Six folders | Estimated from them | The whole day | Estimate over by |
|---|---|---|---|---|
| Trace files | 1,310 | 55,900 | 54,960 | 2% |
| Compressed traces | 57.3 MB | 2.45 GB | 2.32 GB, in a tar of 3.1 GB | 6% |
| Extracted JSON | 372 MB | 15.9 GB | 15.0 GB | 6% |
| Aircraft with a leg | 1,169 | 49,900 | 47,662 | 5% |
| Legs | 3,330 | 142,000 | 135,525 | 5% |
| Flight hours | 5,342 | 228,000 | 199,608 | 14% |
| Track points kept | 139,302 | 5.9 million | 5,508,088 | 7% |
| Batch files | 4.2 MB | 178 MB | 166,749,721 bytes, 68 files | 7% |
| SQLite, legs and tracks | 2,240,512 bytes | 96 MB | 91,144,192 bytes | 5% |
| SQLite, legs alone | 405,504 bytes | 17 MB | 17,940,480 bytes | 5% under |

The six-folder column is from a run that began with the carry file of the day before, so it holds the flights that crossed midnight. The same six folders read alone, as the whole day was, gave 3,317 legs of 1,165 aircraft, 137,393 points and 1,523,488 bytes of track. The whole-day column is the importer with the two rules of [How a day becomes legs](#how-a-day-becomes-legs): without them the day was 134,951 legs of 47,737 aircraft. 5,584 files were left out as not an aircraft's. The day's packed tracks are 61,130,988 bytes, 11.1 bytes a point.

The SQLite sizes are the file of the Durable Object in a local workerd after the day was loaded and the Worker stopped: 673 bytes a leg with its track, 132 without.

| Kept | A day | 30 days | A year | Days in 1 GB |
|---|---|---|---|---|
| Legs and tracks | 91 MB | 2.7 GB | 33 GB | 11 |
| Legs alone | 18 MB | 0.5 GB | 6.5 GB | 55 |

What the run took on this machine:

| | Measured | Was estimated |
|---|---|---|
| `archive-day.sh`, download and importer in one pipe | 82 s | about 2 minutes |
| The importer's share, one core | 81.6 s, 28 MB of gzip a second | 70 to 80 s |
| The importer's peak memory | 82 MB | not estimated |
| `carry.json` | 58 MB | 63 MB |
| `archive-load.sh`, 68 batches into a local workerd | 7.9 s | a few seconds |
| The same without tracks | 3.3 s | |
| A start of the Worker with the day loaded | 75 ms | not measured |
| `DELETE /v1/archive/days/2026-12-26` | 0.65 s | |

And what a request took with the day loaded, over loopback, the median and the slowest of 200:

| Request | Median | Slowest |
|---|---|---|
| An aircraft's list with `archive=1&limit=8`, the aircraft with most legs (55) | 1.1 ms | 9.9 ms |
| The same without `archive` | 0.6 ms | 3.3 ms |
| A flight number's list with `archive=1&limit=40`, the callsign with most legs (54) | 2.1 ms | 15.4 ms |
| A leg with its track, the longest of the day, 2,503 points in 20,249 bytes | 4.0 ms | 16.9 ms |

Paging that aircraft's list 8 at a time gave its 55 legs in 7 pages, each once.

### On Umbrel

The deployment has one Durable Object, and its SQLite file is the only storage. Under workerd on Umbrel that file has no size limit but the disk. So the smallest thing that works is the one built: the archive's tables in the same file. No object store and no second database are needed until the file is too large to back up or copy comfortably. At 91 MB a day, 90 days are 8.2 GB and a year 33 GB.

If that is too much, the next smaller option is legs without tracks: 18 MB a day, the lists and the airports of every flight, and no replay. `ARCHIVE_NO_TRACKS=1 sh scripts/archive-day.sh ...` reads a day that way.

One day was loaded, not many. The lists read by key and by the callsign index, so they should not slow as days are added, but that was not tried on a file of many gigabytes, and neither was a start of the Worker. Deleting a day reads every leg held, so it takes longer the more days there are.

### The commands

```sh
cd backend
# 1. Read a day into batch files. Sends nothing to any backend. Run days oldest first.
sh scripts/archive-day.sh 2026-12-26 archive-out

# 2. Set ARCHIVE_IMPORT_KEY on the backend to a long random value, restart it, then:
ARCHIVE_IMPORT_KEY=... sh scripts/archive-load.sh archive-out/2026-12-26 https://skytrace.example
```

Posting a day twice changes nothing. To take a day out again:

```sh
printf 'header = "x-archive-key: %s"\n' "$ARCHIVE_IMPORT_KEY" | curl --config - -sS -X DELETE https://skytrace.example/v1/archive/days/2026-12-26
```

Unset `ARCHIVE_IMPORT_KEY` afterwards and both routes are gone again.

`archive-day.sh` fails, removes the day's manifest and puts `carry.json` back as it was when the download fails or comes short, so a day cut off is never loaded.

### Known limits of the archive legs

- The legs are only as good as the reducer. Of the legs of 26 December 2026, 63% ended in an observed landing and 36% have both airports. 27% have neither, and most of those, 22% of all, were lost: aircraft crossing an ocean, or the edge of adsb.lol's coverage.
- Before the importer's two rules, 549 of the day's 134,951 legs looked wrong: 91 from an airport back to itself that lasted 6 hours or more, in 81 of which the callsign changed over the longest silence, 1 of over 20 hours, and 457 of no distance. With the rules 4 of 135,525 do, all four from an airport back to itself in 6 to 8 hours, none over 20 hours and none of no distance. The case that showed it is in `tests/fixtures/archive/joined`: AFL1942 into Almaty and AFL1943 over Moscow 9 hours 35 minutes later were one leg.
- Two flights flown under one callsign with a silence between them are still joined, as in the backend, and so is a round trip whose turn nobody heard.
- adsb.lol heard less in 2024 than now, so older days hold fewer flights. Only two days of December 2026 were looked at.
- The predicted destinations of [Predicted destinations](#predicted-destinations) do not learn from archive legs. They would be under ODbL if they did.

## Playback

Both apps can show the map as it was at a past moment and play it on from there. The tracks for that are the ones already stored: those of [adsb.lol's archive](#flights-from-adsblols-archive) and those of the legs this backend heard. They are kept once more, cut by time and place, because the question is another one.

### Why the tracks are kept twice

A leg and its track are stored under the aircraft. "Every aircraft in this box between two times" would read a page here and there of a file of many gigabytes for each of thousands of legs. Measured on 30 December 2026 on a database of the live one's size, 4.88 million archive legs, 692,000 of the backend's own and 1.82 million segments, 6.9 GB:

| Answering from the tables as they are | Cold | Warm |
|---|---|---|
| Finding the legs that overlap 10 minutes, no index: a scan of the archive's legs | 8.7 s | 285 ms |
| `CREATE INDEX` on the legs' times, which holds the one thread the whole time | 10.5 s | 1.9 s |
| `CREATE INDEX` on the segments' times | 20.9 s | not measured |
| With the index: reading the tracks of the 11,736 archive legs of 10 minutes, worldwide | 1.4 s | 78 ms |
| With the index: reading the backend's own segments of 10 minutes | 4.1 s | 64 ms to parse 9.8 MB of JSON |

One request would have held every other request and every feed call for seconds. So the work is done before anyone asks, in pieces, and a request reads what is ready.

### Tiles

A tile is what was flown in one 10° cell of the map in one step of 15 minutes. Its tracks are cut at the step's two ends, with a point worked out there, unless a silence of over 10 minutes lies across the end. A track is in every cell it touches. Each cell has two tiles, one with the eighth of the aircraft that a thinned reply always shows and one with the rest, so a view of the world reads an eighth of the bytes. Points are packed to 0.0001°, 25 ft, 1 kt, 1° and whole seconds.

The two sources stay apart in storage: `archive_tiles` holds the archive's and `playback_tiles` the backend's own. A day of the archive, 135,000 legs, is 96 steps and 111 MB of tiles. A day of the backend's own is about 80 MB. Other sizes were tried on one archive day: 10 minutes × 10° took 123 MB, 30 minutes × 10° 104 MB. Dropping more points saved 11 to 35% and was not worth the loss.

**Making them.** Once a minute the cron asks the object for its tick and, beside it, for `/tiles`. That makes tiles for up to 55 s in small pieces: 40 archive tracks loaded, 12 of the backend's own, 4,000 rows scanned or 96 KB written, whichever the piece is. After each it rests for 9 times as long as the piece took, and at least 40 ms, so the work has the thread for a tenth of the time at most. The newest step goes first, and the backend's own before the archive's. A step of the backend's own is made 3 minutes after it ends. A step is served only once all its tiles are written, and `playback_steps` says so, so a restart in the middle goes on with that step from its start.

**Making them again.** A step is made again when its archive day is imported again, and when a feed switched back on brings withheld rows back. Steps of the backend's own over 30 days old are deleted, as the segments are, and so are those of an archive day that was deleted.

### The routes

`GET /v1/playback` takes no parameters and says what can be played:

```json
{
  "now_ms": 1798248600000, "step_ms": 900000,
  "from_ms": 1798243200000, "to_ms": 1798247700000,
  "holes": [], "complete": true,
  "sources": [
    {"source": "adsb.lol archive", "from_ms": 1798243200000, "to_ms": 1798245000000},
    {"source": "skytrace", "from_ms": 1798244100000, "to_ms": 1798247700000}
  ],
  "archive": {"source": "adsb.lol archive", "licence": "...", "licence_url": "...", "url": "...", "notice": "..."}
}
```

`from_ms` and `to_ms` are `null` when nothing is held. `holes` are the parts between them in which nothing is: days of the archive not imported, a time the backend was down, or the time from the archive's last day to the first row of its own that may be served. `complete` is `false` while tiles are still being made, so what is there can still grow. `archive` is there when a step of the archive is, and an app must show its `notice`: see [the licence](#the-licence-and-what-skytrace-must-show).

`GET /v1/playback/{from_ms}?bbox=&one_in=` is one step. `from_ms` is a multiple of `step_ms`, or the answer is a `400`. `bbox` is widened to whole degrees, and without one the box is the world. The reply:

| Field | Meaning |
|---|---|
| `from_ms`, `to_ms`, `bbox` | The step and the box, in whole degrees |
| `one_in` | 1 when every aircraft is listed. 4 when one in four is: a box with more than about 3,000 tracks is thinned to one in 2, 4, 8 or 16. How many there are is judged from one aircraft in eight, so a reply can hold a few hundred more. The choice is made by a number worked out from the address, so the same aircraft are left in at every step. `one_in` in the request thins at least that much: an app sends back the last one it got, so that aircraft do not come and go between steps. |
| `count` | How many tracks are listed |
| `tracks` | Each with `icao`, `flight` (for `/v1/flights/{id}`), `callsign`, or `reg` when there is none, `type`, `source`, and `points`: `[seconds after from_ms, lat, lon, altitude in feet, knots, track]`. An altitude of 0 is on the ground. Fields that are not known are left out. |
| `archive` | The notice, when a track of the archive is listed |

Between two points an aircraft flew in a straight line, to within what [the simplifier](#simplified-or-silent) allows. Two points over 10 minutes apart are a silence: nobody heard the aircraft between them, and an app must not draw it there. An aircraft that both sources heard is listed once, from the one that heard it longer in that step, with `skytrace` first when they are equal.

A step with every tile made carries `cache-control: public, max-age=2592000` when all of it is the archive's and `max-age=86400` when some of it is the backend's own, which a feed switched off can still take back. Any other reply is `no-store`. A step nothing is held of is a `404` with `{"error": "nothing is held of that time: /v1/playback says what is"}`.

**What a caller cannot do.** One request is one step of 15 minutes and at most about 3,000 tracks, whatever its box. The last 8 MB of replies are kept in memory. A reply that is not among them is made at its turn, and turns are 150 ms apart, so two are never made back to back. A request waits at most 1.2 s for its turn; one that would wait longer gets a `429` with `Retry-After: 1`. The limit is shared by all callers: the object does not know who asks.

**What is withheld stays withheld.** With `withheld_to_ms` set in `/health`, the backend's own tracks from before that time are neither put into tiles nor served from tiles made before a feed was switched off. The archive's are not affected.

### What it costs

Measured on 31 December 2026 in `workerd` on the development machine, on databases of the live one's size, with 20,000 aircraft, a tick a second with one feed call's 500 aircraft in it, and live requests all the while. Two runs of a minute each. Played flat out means six clients that ask for the next step the moment they have one, over boxes from 10° to the whole world: 406 replies a minute, 284 MB before compression.

| | `/health`, p50 | p95 | p99 | slowest | `/v2/point`, p99 | Tick, median and longest | Memory of the process |
|---|---|---|---|---|---|---|---|
| The build before | 1.7, 1.7 ms | 5, 5 ms | 13, 14 ms | 24, 33 ms | 22, 20 ms | 13 and 16 ms | 357, 369 MB |
| This build, nobody plays | 1.6, 1.7 ms | 5, 4 ms | 13, 12 ms | 41, 32 ms | 20, 21 ms | 12 and 15 ms | 368, 377 MB |
| Played flat out | 1.7, 1.7 ms | 9, 7 ms | 18, 16 ms | 37, 536 ms | 32, 30 ms | 13 and 16 ms | 339, 337 MB |
| Played flat out while tiles are made | 1.8, 1.9 ms | 11, 10 ms | 24, 21 ms | 55, 43 ms | 30, 41 ms | 13 and 25 ms | 359, 386 MB |

The one 536 ms is not the playback's. Now and then a write waits 200 to 700 ms for the disk's journal, and the thread with it. It came with the build before too, about once in several minutes, and a sample of the thread during one showed it in the kernel's `jbd2_log_wait_commit`, using no processor time. One client that plays alone gets a reply in 7 ms at the median and 27 ms at most; six that never pause wait 0.9 s for theirs, which is the turns at work. The wasm memory grew by 3 MB.

A step of Europe by day is 1.4 MB of JSON and one of the world, thinned, 0.9 to 1.3 MB. Compressed it is about a third of that, 0.5 MB for Europe, and that is what readers get where Cloudflare compresses it, as it does the live `/v2/point`. The backend does not: compressing 1.4 MB would hold the thread longer than making it. So on a home server the whole size goes up its line, once for each step a client plays: one every 15 seconds at 60×, about 90 KB a second.

Disk is the real price. For the 30 archive days the live backend holds the tiles came to 3.1 GB, and for 30 days of its own they will come to about 2.4 GB, by the 80 MB a day measured over 5 days. The file grows by the first 3.1 GB while the archive's tiles are made and by the rest over a month. 223,546 pieces made it all in 293 s of work natively. At a tenth of the thread and with a slower disk that is a few hours on the live server: an estimate, not measured there.

### Upgrade and rollback of the tiles

The first start creates `archive_tiles`, `playback_tiles` and `playback_steps`, empty, and changes no table that was there. No index is added to `flights`, `segments` or the archive's tables. A build from before does not know the three and leaves them alone. It deletes nothing from them either, so after a rollback their size stays until a newer build runs again. That one then looks through what was imported or deleted meanwhile and makes the steps it lacks. `e2e/test/live.test.mjs` checks the turn against the live build.

### Known limits of playback

- Parked and taxiing aircraft are in it only as far as a leg's track goes: a stand is no leg, so an airport at night looks empty.
- An open segment is lost at a restart, as in the rest of the backend, so the half hour before one can be thin.
- While tiles of an archive day are being made the backend's own newest step can wait for the end of that day's: 10 to 20 minutes on the live server, by estimate.
- An aircraft in a silence of over 10 minutes is not drawn and not counted, as over an ocean.
- A step is made 3 minutes after it ends. A leg that is changed after that, by an inferred landing, keeps its track in the tile.

## The web app on the same origin

The Worker serves the web app at `/`, so one origin has the site and the API, and a share link opens a real page. The self-hosted workerd this backend deploys to refuses a config with `[assets]` (its `workerd-deploy.mjs` host lists `assets` and `site` among the bindings it does not provide, and answers the deploy with a `400`). So the files are embedded instead: `build.rs` reads the folder named by `SKYTRACE_WEB_DIR`, which `scripts/build.sh` sets to the output of `vite build`, and compiles every file into the `.wasm` with a hash of its bytes as its entity tag. Without `SKYTRACE_WEB_DIR` nothing is embedded and every path outside the API is a JSON `404`, which is what `cargo test` and the lints build. A web build over 8 MiB is refused.

| Request | Reply |
|---|---|
| `GET /` or `/index.html` | the page, `cache-control: no-cache` |
| `GET /assets/...` | a file Vite named by its content hash, `public, max-age=31536000, immutable` |
| `GET /sw.js` | the service worker, `no-cache` |
| `GET` of any other file of the build: icons, manifest, `airports.json` | the file, `public, max-age=3600` |
| `GET` of a path that is no file, has no extension in its last part, and asks for `text/html` | `302` to `/`, so a mistyped path still opens the app. The page links its files relatively and would not load under another path |
| anything else outside the API, and every method but `GET` and `HEAD` | `404` with `{"error": "not found"}` |
| anything under `/v1`, `/v2` or `/health` | the API, never the page |

Every file carries an `etag`, and a request whose `if-none-match` names it gets a `304`. Files are sent as they are: the Worker does not compress, and relies on the proxy in front of it for that. The rules are in `src/web.rs` and are tested there.

On 25 December 2026 the web build was 14 files and 2,195,970 bytes, and the release `.wasm` was 3,389,892 bytes with it, 1,187,913 without. The deploy host accepts 40 MiB. The files live in the Worker's memory. `scripts/build.sh` builds the web app with `VITE_SKYTRACE_API=self` unless that variable is already set, so the site calls the origin that served it, on any host.

## End-to-end test

`node e2e/run.mjs`, from the repository root, runs the release build in a local workerd and replays a scripted hour of feed replies through real ticks: aircraft depart, fly, land and park, one goes silent, one squawks 7700, the Worker restarts in mid-flight, and a database of the first schema is migrated. A second run keeps the Worker down for 15 minutes while aircraft land and take off. A third is the first deployment: the commit first deployed, built unchanged, makes a database, this build starts on it, that build starts again on what this build left, and this build once more. A fourth does the same turn with the commit that is live today. See [Upgrade and rollback](#upgrade-and-rollback). It asserts through the public routes only. It also checks the site and the API on one origin, and measures 20,000 aircraft. [`e2e/README.md`](../e2e/README.md) says how it works and why it cannot poll a feed.

The replies come in through `POST /replay/tick`, which exists only in a build with the cargo feature `replay`. A deployment never enables it, so the deployed `.wasm` has none of that code, and the test checks the deployed bundle for it.

What it measured on 25 December 2026, with workerd 1.20261127.1 on one machine, all on loopback:

- The scripted hour: 57 ticks with 4 aircraft wrote 197 rows, 3.46 a tick and at most 8, 8 of them leg writes. Three rows every tick are adsb.fi's: one of `source_hours` and two of `feed_last`. Three more every third tick are adsb.lol's.
- 20,000 aircraft seen for the first time, 15,033 of them in the air, wrote 30,074 rows: a leg and its callsign index entry each. The next ticks wrote 1 row each, until the 2,470 standing aircraft opened their stays in one tick after 5 minutes.
- A tick that parses one 7.3 MB reply with all 20,000 took 74 to 92 ms in the Worker. It took 165 to 190 ms when the reply was read into a tree first.
- With 20,000 aircraft live, the median of 25 requests: `/v1/aircraft` for the whole world 64 ms for 6.6 MB, for Europe 11 ms, for a 2° box 10 ms, `/v2/point` at 250 nm 8 ms, `/v1/stationary` for the world 13 ms, `/v1/emergencies` 7 ms, `/v1/airports/LHR/board` 6 ms, `/v1/search` 4 to 5 ms, `/v1/stats` 3 ms, and the routes of one aircraft under 2 ms. The machine was busier than on the first run, so only the world list, which is now written out without a tree, can be compared: it took 104 ms then, and 233 ms in a run on the same day as this one.
- Memory: see [Memory](#memory). The Worker's wasm memory was 1.9 MB empty, 21.4 MB once it held the 20,000 aircraft, and 51.6 MB after six ticks of whole replies and every route. Before the cuts described there it was 89 MB and 157 MB. The workerd process was 80 MB, 136 MB and 360 MB resident at those three points. Cloudflare allows a Durable Object 128 MB. The self-hosted workerd sets no limit.
- A restart with 15,033 legs in the air had them back 215 ms after the process started.
- The 15 minutes down showed a bug, since fixed: a leg found on the ground after a silence counted the unheard stretch twice, 168.3 km for the 86.7 km from Gatwick to Stansted.
- The flight that was in the air across the restart kept its leg, take-off and origin. Its track began at the first fix after the restart, 13 minutes into the flight, and its highest altitude read 10,500 ft where it had cruised at 14,000. Both are the limits described under [Known limits](#known-limits).

### Memory

The replay build counts every byte its allocator holds and the most it held, and walks the tracker to say which part of an aircraft the bytes are. `GET /replay/stats` returns both and the load test prints them, so the figures below can be taken again with `node e2e/run.mjs`. The parts add up to what the allocator counts to within 2%.

With 20,000 aircraft, each heard by one feed, 15,033 of them in the air:

| | before | after |
|---|---|---|
| Held by the allocator, an aircraft, seen once | 2,520 bytes | 861 bytes |
| The same after 6 ticks, with 6 track points each | 2,785 bytes | 1,127 bytes |
| wasm memory holding them | 89.1 MB | 21.4 MB |
| The most a tick held above what it began with, parsing a 7.3 MB reply | 76.7 MB | 6.8 MB |
| The most held in that tick, the reply's text included | 136.7 MB | 35.1 MB |
| wasm memory after six such ticks and every route | 157.0 MB | 51.6 MB |
| Blocks on the heap | 302,714 | 72,648 |

Where the 2,520 bytes were, and what was done:

| Part | before | after | What changed |
|---|---|---|---|
| Room in the table of aircraft for aircraft it does not hold | 798 | 7 | The table held each aircraft in place, 1,240 bytes, and a hash table keeps up to half its room free and doubles. It now holds a pointer to each. |
| The newest fix of each feed | 768 | 144 | Four places of 192 bytes for the four feeds, used or not. Now a list of the feeds that reported the aircraft: 144 bytes for each. |
| The aircraft itself | 256 | 280 | Callsign, registration, type and category were four blocks on the heap, and are held in place up to 14 bytes each. |
| The served fix and its decision | 224 | 192 | The outliers and the deviations were two lists on the heap when two feeds reported, and are a byte and four numbers in place. |
| The same names again in every fix | 38 | 0 | A fix no longer carries names. A row of a reply does, and the tracker keeps them once. |
| Legs | 169 | 168 | Three names a leg, held in place. |
| Room in the table of legs | 186 | 9 | A pointer to each leg, as for the aircraft. |
| Track points of the open segment, 40 bytes each | 35 | 35 | Not changed. After 6 ticks it is 210, and 70 of room. |

Nothing the routes return changed: no field was dropped, and no number is held in fewer bits. An aircraft heard by more feeds takes 144 bytes for each further feed, so the live figure will be above 861. It has not been measured with several feeds.

A reply used to be read into a `serde_json::Value` tree and the fields looked up in it, which held about 10 times the reply's size until the parse ended. The parsers now read the reply as a stream and make each row's fix as they pass it. `feeds_value.rs` keeps the first parsers, for the tests only, and a test holds the two to the same result on the 7 recorded replies and on 20,000 made-up ones with fields missing, doubled, out of range and of the wrong type, the refused replies and their error text included. `/v1/aircraft` built its reply as a tree too, about 50 MB for the whole world, and writes it out row by row now, byte for byte the same.

The 51.6 MB is more than a deployed Worker would reach: the replay route holds the request's text and the reply inside it, about 15 MB together, and a deployed tick holds the reply once. At the 32,000 aircraft the live backend tracks, the same arithmetic gives about 36 MB held and 11 MB more in a tick that parsed them all in one reply. That is inferred from these figures and not measured.

### Upgrade and rollback

`e2e/test/upgrade.test.mjs` runs the deployed commit (`087f3ac`) and this code in turn on one database. What it showed on 25 December 2026:

- **Upgrade.** This build starts on the deployed build's database, adds 4 columns to `stays` and 1 to `segments`, creates `flights` and its index, and keeps the open stay with its start. The segment the deployed build stored, 30 minutes of level cruise as 2 points, comes back with `bridged`.
- **Rollback.** The deployed build starts on the migrated database with no step in between. It puts both open stays back, the one this build opened included, and lists them in `/v1/stationary` and `/v2/point` in the shape it had before. `/v1/aircraft/{icao}/history` returns this build's segments point for point. It then closes a stay this build had refreshed, which keeps the registration this build stored, opens a new stay, whose `reg` is null and `expired` 0, and stores a segment, whose `simplifier` reads 0. It never reads `flights`.
- **Upgrade again.** A leg that was in the air at the rollback, and whose aircraft the deployed build then parked, came back as `airborne` and read `lost` 30 minutes later. A start now lands it at the first place the aircraft stood after the leg's last fix, when that was within 12 hours of it, and marks it `lost` otherwise. A leg that flew on through the rollback goes on as the same leg. An aircraft that took off under the deployed build gets a leg from its first fix under this one, with no origin.

What a rollback loses: the legs and the `reg`, `type` and `category` of the stays opened while the older code runs, and `flights` rows are not purged meanwhile. The same test covers the two tables of the prediction tallies, against the build of `087f3ac` it is pinned to: this build creates them on that build's database and scores a landing, the older build runs on beside them and leaves the row as it was, and this build reads it back. The test asserts what that first build did, so it cannot simply be pointed at a later commit.

`e2e/test/live.test.mjs` does the same turn against the build that is live, `main` of 30 December 2026 (`023fbdc`), which `e2e/run.mjs` builds from its commit with the replay feature. On one database: the live build hears a flight and learns its route, this build predicts the next day's flight from that route and scores the landing, the live build starts on the database, serves both legs and lands a third flight, and this build reads the tally back and adds to it. On the second day an aircraft's touchdown goes unheard under this build, so the database then holds a leg with `status` 3 and a row of `inferred_stands`. The live build serves both as this build left them, and this build serves them again two days later. Between the builds the test reads the schema: this build adds the three tables of [Playback](#playback) and changes nothing the live build made. The live build leaves the tiles as they were, and this build then makes those of the day the live build heard. So a rollback loses playback from view and nothing of what is stored. A rollback to a build from before the column `departures` of `routes` goes on writing that table without it: this build then sees that the column does not end at the row's latest flight, and goes on from the latest two, which both builds write. `e2e/test/inferred.test.mjs` replays an unheard touchdown and a go-around through the release Worker. Move `LIVE_REF` in `run.mjs` at each deployment.

A start reads the tallies in a step of its own. When they cannot be read, the error is logged as `restore_scores_error`, the tallies start empty, and the stays, routes and legs are restored all the same. A tally that cannot be written is logged as `score_write_error` and the tick's other rows are written. `e2e/test/misses.test.mjs` replaces the table with one of another shape and checks both. The landings heard while the older code runs are not scored, and neither is a leg that code's stay ended: nobody heard it land. What the test cannot show: the live database's size. `ALTER TABLE … ADD COLUMN` with a default changes the schema and rewrites no row, so it does not depend on the row count, but it was run here on a table of 2 rows.

The first tick after the first deployment opens a leg for every aircraft in the air. With 8,000 in the air, all in one reply, that tick wrote 16,001 rows and took 100 to 120 ms in the Worker, where the next ticks with the same reply took 22 to 31 ms. So the legs are not spread over several ticks: it would save about 0.1 s once, and until its turn came a leg would be missing from `/v1/callsign/{callsign}/flights`, which reads the rows, and from memory after a restart. In production the fixes arrive over 45 calls, so the writes are already spread over the tick.

## How one fix is chosen

Feeds mostly disagree because their fixes have different ages. Over Frankfurt, adsb.fi and OpenSky were 694 to 872 m apart as fetched, and 15 to 109 m apart once both were moved to the same instant. So every comparison happens after dead reckoning: each fix moves along its track at its ground speed to the decision time.

Each fix gets an error estimate at that time:

```
err = epu + gs × resolution / 2 + age × (1 m/s + 0.03 × gs)
```

`epu` comes from the ADS-B NACp value when there is one. Otherwise it is 100 m for ADS-B, 250 m for MLAT, 500 m for TIS-B, and 1 km for anything else. Under GPS jamming NACp drops to 0, the ADS-B fix gets 18.5 km, and an MLAT fix wins. `resolution` is 1 s for OpenSky and 0.1 s for the readsb feeds. The age terms are guesses, named in `src/fuse.rs`.

Two fixes agree when they are within `2 × (err_a + err_b) + 100 m`. The chosen fix is the one most other feeds agree with, then the one with the lowest error, then the newest. The fix served last time counts as a half vote. It breaks a tie between two feeds, but two feeds that agree with each other always outvote it.

The served fix time for an aircraft never goes backwards unless the old fix is outvoted. When the previous fix agrees with the best candidate and is newer, it stays served.

adsb.lol and FlyItalyADSB poll the centre that adsb.fi polled seconds before. Fixes taken 45 s apart during a turn disagree by kilometres after dead reckoning, so two feeds have to see a place at nearly the same time to be compared fairly.

## Where each call is aimed

OpenSky returns the whole world in one call. adsb.fi, adsb.lol, and FlyItalyADSB return the aircraft within a radius of a centre, so each of their calls needs a centre. `src/aim.rs` picks it just before the fetch, so each choice sees the fixes from the call before. The 40 fixed tiles that aiming replaced covered 62.3% of the 8,377 positions in one OpenSky snapshot. 40 circles placed by traffic covered 85.4%.

The world is split into 2° cells, 90 rows by 180 columns. For one feed, each cell gets a demand:

```
demand = (1 + views) × Σ growth × age²
```

The sum runs over the aircraft whose served fix lies in the cell. `growth` is how many metres per second the fix's error grows, `1 m/s + 0.03 × gs`, from the error model above. `age` is the time since the served fix was taken. It stops at the time since the feed last polled the cell, and at 300 s. Squaring the age gives each place a poll rate that grows with the square root of its traffic. That spends a fixed number of calls where they cut the average error most, and quiet places still get polled. In a simulated run, places with 9 times the traffic got 2.8 times the polls. Aircraft without a served fix, and lost aircraft, do not count.

A feed skips an aircraft when it polled the aircraft's cell after the served fix was taken, and its own newest fix of that aircraft is older than that poll by more than 70 s. The feed did not hear it there. The aircraft counts again once another feed reports it. In a simulated run without this rule, adsb.fi went back to aircraft that only OpenSky hears every few seconds after each OpenSky call.

Each call goes to the centre of the cell whose circle covers the most demand. A cell counts when its centre lies within the feed's radius of the circle's centre, by great-circle distance. Ties go to the lower cell. In a native release build, one choice over 8,000 aircraft and 2,000 views of 30° takes about 2 ms.

The first adsb.fi call of every tick explores, and so does any call when no cell has demand. Exploring goes to the target that the feed polled longest ago. The targets are the 40 seeds in `TILES` and the cells that people view. At one call a minute, each seed is visited at least every 40 minutes.

After a start the lead first sweeps every seed once, at most 40 calls, so one tick. Nothing is known then, and demand only goes back to aircraft some feed already reported. OpenSky's world call used to say where the traffic is. With it off, the calls stayed around the first seeds, which are in the United States. In a simulation over 8,462 live positions from 29 December 2026, no aircraft over Europe was heard for 12 minutes after a start. With the sweep, 74% of them are heard after 1 minute and 93% after 2. To measure it again, run `PLANES=positions.tsv cargo test measure_the_ramp -- --ignored --nocapture` with one `lat<TAB>lon` per line.

`views` sums the recent `/v1/aircraft`, `/v1/stationary`, and `/v2/point` requests whose `bbox` overlaps the cell. For `/v2/point` the box is the one around its circle. A view counts 1 when new and halves every 10 minutes. Views older than 30 minutes do not count, and at most 2,000 are kept. Requests without a `bbox`, or wider or taller than 30°, are ignored. A cell's `views` is capped at 8.

adsb.fi leads, and adsb.lol and FlyItalyADSB follow it. A follower's calls fall evenly between adsb.fi's calls. Each one reuses the centre of adsb.fi's latest call, with the follower's own radius, unless it serves a watched place, below. When adsb.fi has no call this tick, or its round stopped after a failure, a follower aims by its own demand.

### Places watched now

The view weights move calls over minutes. A person looking at a map needs fresh positions now, and the app draws an aircraft faded once its fix is 30 s old. So each map request also marks the circle it shows as watched: the circle of a `/v2/point` request, or the circle around a `bbox` that reaches its corners. Requests for the same place, to 0.01° and 1 km, share one watched place. A place stops being watched 30 s after its last request. The app asks every 10 s. At most 256 places are kept, and when that many are watched, the one requested longest ago makes room.

Every second adsb.fi call after the first, 20 of its 40, may serve a watched place. Such a call goes to the watched place that adsb.fi covered longest ago, if that was more than 10 s ago, and is centred on the nearest half degree to it, at most 39 km off. The centre goes to the feed in the request's address and into the tick's log, and the point of a request can be where someone stands, so the point itself is never sent. A call covers a place when its circle holds the place's circle, or as much of it as one circle can hold, to within 50 km at the edge. When no place is due, the call is aimed by demand as before. With nobody watching, every call is aimed exactly as it was before watched places existed. Since the covered cells count as polled, demand then sends the other calls elsewhere.

Each FlyItalyADSB call first goes to the watched place that no feed covered for longest, if that was more than 10 s ago. Otherwise it follows adsb.fi as before. A FlyItalyADSB call never stands in for adsb.fi's: its fixes seldom become the served fix while adsb.fi's are recent. Its 1.2 s time resolution costs an aircraft at 450 kt 127 m, as much as 16 s of age, so the served fix of a fast aircraft stays adsb.fi's older one, and the app's `seen_pos` would not drop. In a simulated run where FlyItalyADSB's calls counted, a watched place's served fixes reached 23 s, and 17 s where they did not. FlyItalyADSB also hears little in some regions: over Delhi it returned 4 aircraft where adsb.fi returned 72. FlyItalyADSB's calls at watched places help most when adsb.fi is backing off.

None of this adds a call. Each feed makes the same calls per tick, and adsb.fi's are still at least 1.25 s apart.

On 30 November 2026, under `wrangler dev`, one client requested `/v2/point/40.720/-73.980/250` and another `/v2/point/41.4/2.1/120` every 10 s for 7 ticks. Their responses were sampled across whole ticks and the gaps between them. The code from before watched places ran the same test right after. For each response, take the median `seen_pos`. The table gives the median of those over all responses, their 90th percentile, and the oldest response after the first.

| Place | Before | With watched places |
|---|---|---|
| New York, 250 nm, about 560 aircraft | 8.6 s, 14.2 s, 19.5 s | 7.4 s, 12.1 s, 21.9 s |
| Barcelona, 120 nm, 75 to 90 aircraft | 10.5 s, 20.5 s, 23.4 s | 8.6 s, 14.6 s, 18.6 s |

New York, the busiest place in the world, was already polled often by demand and its view weight, so it gained little. Barcelona gained more. The oldest responses came at the start of a tick, after the gap between ticks. With nobody watching, the two places were 17.2 s and 21.2 s at the median. Across the world, the median fix age in `/v1/aircraft` was 31.2 s on ticks with an OpenSky call and 35.3 s on the others while the two places were watched. It was 26.9 s and 31.6 s before, and 27.2 s and 33.1 s with nobody watching, so watched places cost the rest of the world 2 to 4 s.

The tick's log line lists each circle feed's centres under `polls`, rounded to 0.1°.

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
| Stationary | silence for less than 30 days | the same stay |
| Stationary | 30 days of silence | The stay closes as expired, and the aircraft is dropped from memory. |

A fix that is not newer than the last one is ignored.

A stay otherwise ends only when a feed sees the aircraft leave. One that left where no feed heard it, or was scrapped or re-registered under another address, would stay parked for good. On 24 December 2026 the backend held 21,597 open ground stays in a database 19.8 days old, and the count grew by about 800 a day. 7,355 were last heard under a day before, 9,889 from 1 to 7 days before, and 4,353 over 7 days before. The number last heard on each day back fell from 2,832 on the first day to 936 on the seventh. That snapshot cannot say how many of the silent ones were still there. The limit was 7 days until 28 December 2026 and is 30 days now, `PARKED_EXPIRE_MS` in `src/tracker.rs`: a helicopter or a light aircraft can stand for weeks with its transponder off, and 7 days dropped it. The row carries `last_seen_ms`, so a client says how long ago that was.

What 30 days cost in memory. A silent stay holds its aircraft, 861 bytes by [Memory](#memory), or 1,127 with a few track points. On 28 December 2026 `/health` counted 14,699 open stays under the 7-day limit. The snapshot above had 4,353 stays silent for 7 to 19.8 days, about 340 for each day of age, so 23 more days keep at most about 7,800 more: 6.7 to 8.8 MB, on the 36 MB the 32,000 aircraft are worked out to take. That is arithmetic from those figures, not a measurement, and the count falls with age, so it is an upper bound. No row is added: an open stay was never deleted.

From the moment a stay is 30 days silent, no route lists the aircraft as parked. The tick's sweep then closes the stay with `expired` set and `ended_ms` the time of the sweep, at most 500 stays a sweep, so the first ticks after a restart that brought back thousands of old stays do not write them all at once. An aircraft that was there all along and is heard again parks again within 5 minutes, as a new stay that starts at that fix.

Movement between stops is kept as segments of `[t_ms, lat, lon, alt_ft, gs_kt, track]` points, with 0 ft for a fix on the ground. A point is kept when a minute has passed, the track turned 5°, the altitude changed 300 ft, the speed changed 15 kt, or the aircraft left or reached the ground. The first four rules are those of `collector/`. A segment starts on the first fix that is not still. It closes after 30 minutes, when a stay opens, or when the aircraft is lost. Lost means no fix for 30 minutes while not stationary. On close, Douglas-Peucker simplification drops the points that lie within 0.002°, about 200 m, of the line between the points it keeps, and within 300 ft of a steady climb or descent between them. It always keeps the endpoints, the last point on the ground and the first in the air at each take-off, and the last in the air and the first on the ground at each landing. So a closed segment dates a take-off or landing to the fix that showed it, and keeps the climb and descent within 300 ft. It also keeps a point at least every 5 minutes wherever there were points: the apps draw a step of over 10 minutes as a silence, and a stretch flown straight and level would otherwise be stored as its two ends. A step longer than that in a stored track is a time the aircraft was not heard.

### Simplified or silent

The code deployed before this one stored a stretch flown straight and level as its two ends, up to a whole segment apart, and those rows stay for 30 days. In such a segment a long step can be a stretch that was heard all along or a silence. The row does not say which.

Each segment row says which simplifier cut it, in the column `simplifier`: 0 for the first one, 1 for the one that keeps a point every 5 minutes. A row written before the column existed reads 0, and so does a row the older code writes after a rollback, because the column defaults to 0 and that code does not name it.

`/v1/aircraft/{icao}/history` gives each segment a `bridged` list, and `/v1/flights/{id}` gives one for its `points`. It holds the `t_ms` of each point that starts a step a client should draw as flown though it is longer than 10 minutes. A client that does not read it draws those steps as silences, as before. The list is empty for a segment of simplifier 1 and for the open segment: there a long step is a silence.

A step of a simplifier 0 segment is bridged when all of these hold:

- It is longer than 10 minutes and at most 40. A segment closes on the first fix that takes it to 30 minutes, so a longer step holds a silence.
- Both ends are in the air, or both on the ground. The points either side of a take-off or landing were always kept.
- The distance between the ends is within 20% of what the aircraft covers at the mean of its two ground speeds.
- The track at each end is within 15° of the line between the ends.

This is read from the two ends, since nothing else is left. An aircraft that was not heard for 20 minutes and flew straight on at its speed is bridged too, and the line drawn for it is the line it flew. One that held, turned back or landed in between is not. The rule is `track::bridged`, and `contract/fixtures/v1_history_bridged.json` and `v1_flight_bridged.json` hold the replies for one flight as the older code stored it.

## Data model

All state lives in memory in `Hub`. SQLite keeps only what must outlive the process. Every table is `WITHOUT ROWID` with a composite primary key, so one upsert writes one row, and every write is an `INSERT … ON CONFLICT DO UPDATE`, so a repeated write changes nothing.

| Table | Key | Columns | Written |
|---|---|---|---|
| `stays` | `icao, started_ms` | `lat`, `lon`, `ground`, `last_seen_ms`, `ended_ms` (null while open), `callsign`, `reg`, `type_code`, `category`, `expired` (1 when closed for silence) | when a stay opens, at most every 30 minutes while it is seen, and when it closes or expires. Closed stays that ended over 30 days ago are deleted once per UTC day. Open stays are never deleted. |
| `segments` | `icao, started_ms` | `ended_ms`, `points` (JSON), `simplifier` (0 or 1, see [Simplified or silent](#simplified-or-silent)) | when a segment closes. Segments that ended over 30 days ago are deleted once per UTC day. |
| `flights` | `icao, started_ms` | `callsign`, `reg`, `type_code`, `takeoff_ms`, `landed_ms`, `status` (0 airborne, 1 landed, 2 lost; landed with the landing inferred: 3 from an approach, 4 from a descent, 5 from the next departure), `origin`, `dest` (airport idents), `max_alt_ft`, `dist_km`, `last_ms`, `last_lat`, `last_lon`, `last_alt_ft`, `touch_and_goes` | when a leg opens and when it closes, and when it goes on after a silence or a touch-and-go or changes its callsign. Legs whose last fix is over 30 days old are deleted once per UTC day. |
| `routes` | `callsign, origin, dest` | `seen`, `weight`, `last_ms`, `prev_ms`, `dur_s`, `dur_n`, `dep_min`, `days`, `departures` (text: the minute of the latest since 1970, then how many minutes before it each earlier one left, at most 15) | once when a leg lands with an airline's callsign and both airports, and once more if that leg then goes on. Routes not flown for 30 days are deleted once per UTC day. |
| `source_hours` | `hour_ms, source` | `polls`, `errors`, `fixes`, `compared`, `outliers`, `dev_p50_m`, `dev_p90_m`, `age_p50_s` | each tick in which the feed's counters changed |
| `feed_last` | `source` | `last_ms`, `hour_ms`, `fixes` | twice in each tick in which the feed answers: before its fixes are taken in, and at the tick's end. See [Switching a feed off](#switching-a-feed-off). |
| `prediction_scores` | `day_ms, source, bucket, checkpoint` | `n`, `ok`, `eta_n`, `eta_5`, `eta_10`, `eta_20`, `eta_abs_s`, `eta_bias_s` | at a tick's end, each row that a landing changed in it. Rows of days over 90 days ago are deleted once per UTC day. See [How often the predictions are right](#how-often-the-predictions-are-right). |
| `habit_scores` | `day_ms` | `listed`, `in_window`, `outside`, `unheard` | once an hour, when flights listed as due were judged. Rows of days over 90 days ago are deleted once per UTC day. See [What usually leaves and arrives](#what-usually-leaves-and-arrives). |
| `inferred_stands` | `icao` | `since_ms`, `started_ms` (the leg), `airport`, `how` (3 or 4, as a leg's `status`), `last_lat`, `last_lon`, `last_alt_ft`, `callsign`, `reg`, `type_code`, `category` | once when a landing is inferred, and deleted at the aircraft's next fix or after 30 days, at most 500 a sweep together with the stays |
| `prediction_misses` | `landed_ms, icao, checkpoint` | `started_ms`, `callsign`, `origin`, `predicted`, `actual`, `source`, `bucket`, `at_ms`, `eta_error_s` | once for each prediction that was wrong. All but the latest 200 are deleted once per UTC day. |

Three more tables hold the tiles of [Playback](#playback). Two of them are plain rowid tables, since their rows are blobs of up to about 100 KB:

| Table | Key | Columns | Written |
|---|---|---|---|
| `archive_tiles`, `playback_tiles` | `id`: step × 2,048 + cell × 2 + (0 for the eighth always shown, 1 for the rest) | `tile` (packed tracks) | when a step is made, 96 KB at a time. Deleted with the step. |
| `playback_steps` | `source, step` | `stamp` (what the step was made from), `tracks`, `bytes` | once when all tiles of the step are written. A step without a row is not served. |

`icao` is the 24-bit address as an integer. On start, `Hub` creates the tables, adds the columns an older `stays`, `segments` or `routes` table lacks, puts every open stay back in memory, puts back the learned routes of the last 30 days, then the flight legs in the air and those of the last 12 hours, and reloads the current hour's counters and when each feed last gave a fix.

`flights` has the one index of the database, `flights_callsign` on `(callsign, started_ms)` where the callsign is not null, because a flight number's history is asked by callsign and a scan would read every leg of 30 days. A leg's key is the aircraft and its first fix, so an aircraft's legs need no index. A leg writes its first change of callsign at once and later ones at most every 10 minutes, so two feeds that name one aircraft differently cost 6 writes an hour at most, not one a poll. A write that does not rename a leg leaves `callsign` out of its `SET` list, because SQLite rewrites an index entry whenever its column is set, changed or not. The boards would need two more indexes, on origin and on destination, so they are answered from memory instead.

`reg`, `type_code`, `category` and `expired` were added to `stays` after the first schema, `simplifier` to `segments`, and `departures` to `routes`. `Hub` reads each table's columns with `PRAGMA table_info` and runs `ALTER TABLE … ADD COLUMN` for each one missing. Adding a column keeps every row and rewrites none: the three names read null, and `expired` and `simplifier` read 0. Every added column is nullable or has a default, so the code from before it can still insert rows: a rollback needs no migration back. A write that has no callsign, registration, type or category keeps the stored one. The SQL is in `src/store.rs`, and its tests run it on a real SQLite, the migration on a table made by the first schema with rows in it. The start logs `stay_columns_added`, 4 on the first start with this code and 0 after, `segment_columns_added`, 1 and then 0, and `route_columns_added`, the same. On 24 December 2026, under `wrangler dev` 4.177.0 with no cron and no tick, a database that the code before this change had made, holding two open and two closed stays, started with `stay_columns_added` 4. `/v1/aircraft/{icao}` then listed its stays with their callsigns and null `reg`, `type` and `category`, and the next start logged 0. No tick ran there, so the writes with the new columns ran only on the tests' SQLite, not in workerd.

In `source_hours`, `fixes` counts fixes newer than the one already held. `compared` counts decisions where the feed had a fix and another feed's fix was served. `dev_p50_m` and `dev_p90_m` are the distances from the served fix in those decisions, from a fixed-bucket histogram. `age_p50_s` is the fix age when it arrived.

## Feeds and terms

### What the backend polls

| Feed | Call | Cadence | Limits |
|---|---|---|---|
| OpenSky Network | `/api/states/all`, the whole world in one 1 MB call | every 120 s with `OPENSKY_CLIENT_ID` and `OPENSKY_CLIENT_SECRET`, every 900 s without. `OPENSKY_EVERY_S` overrides both. | A world call costs 4 credits. Anonymous use gets 400 credits a day per IP, a free account 4,000, an active feeder 8,000. Timestamps are whole seconds. |
| adsb.fi | `opendata.adsb.fi/api/v3/lat/{lat}/lon/{lon}/dist/250`, in nautical miles, so 463 km | 40 calls every tick, at least 1.25 s apart and 1 s after the last reply began. Every second call after the first may serve a watched place. | 1 request per second, and 4xx responses count. |
| adsb.lol | `api.adsb.lol/v2/point/{lat}/{lon}/250`, in nautical miles, with `ADSBLOL_API_KEY` in `x-api-key` when it is set | Without a key, one call every 180 s, after adsb.fi's 22nd call. With a larger daily quota, more: see [adsb.lol with a key](#adsblol-with-a-key). | 500 requests a day per IP without a key. No calls for the rest of a rate window once 2% of it is left. |
| FlyItalyADSB | `api.flyitalyadsb.com/v2/lat/{lat}/lon/{lon}/dist/500`, in km, with the key in `X-Api-Key` | 5 calls every tick, after adsb.fi's calls 4, 13, 22, 31, and 40, and at least 2 s apart. Each goes to a watched place that is due, or follows adsb.fi. Only when `FLYITALY_API_KEY` is set. No calls for the rest of the month once the month's use reaches 95% of the quota. | The Free plan allows 30 requests a minute, 300,000 a month, 100 a minute per IP, and a radius of 500 km. 5 calls a minute are 223,200 in a 31-day month. |

This is the schedule with every feed on. OpenSky and adsb.fi are off until `PERMITTED_FEEDS` names them, and `DISABLED_FEEDS` takes any feed out. See [Switching a feed off](#switching-a-feed-off).

### What each provider allows

Read on 25 December 2026, each from the provider's own page unless the row says otherwise. "Probe" is what single requests from this backend's address returned that day between 04:44 and 04:47 UTC, on Christmas morning, so the counts are low. This is a reading of published terms, not legal advice.

| Provider | API | Limits | Terms, quoted | Credit asked | May this public backend pass it on? | Here |
|---|---|---|---|---|---|---|
| [adsb.lol](https://www.adsb.lol/docs/open-data/api/) | readsb JSON, `/v2/point/{lat}/{lon}/{nm}` up to 250 nm, and lookups by hex, callsign, registration, type, squawk. Newer: `/v2/closest`, `/1/trace/full/{hex}` and `/1/trace/recent/{hex}`, and `/1/aircraft-data-links`, a WebSocket of ACARS, VDL2 and HFDL messages that needs a key. | "no key: 500 requests/day per IP", "adhoc (free, request form): 1,000/day", "feeder (free, by feeding the network): 7,200/day, 2 GB/day", "over quota returns 429 with Retry-After". Replies carry `x-ratelimit-limit: 500, 500;w=86400`, `x-ratelimit-remaining` and `x-ratelimit-reset`. | "the API is available to everyone. license: ODbL 1.0" | ODbL 1.0 asks for a notice that the data comes from the database and is under that licence. | Yes. ODbL allows passing the data on with that notice and under the same licence. | Polled. The only feed here that a public backend may clearly re-serve without a key. |
| [FlyItalyADSB](https://flyitalyadsb.com/terms/) | readsb-like JSON, `/v2/lat/{lat}/lon/{lon}/dist/{km}`, free key by email | Free plan: 30 a minute, 300,000 a month, 500 km | "The data is published under the Creative Commons Attribution-ShareAlike 4.0 licence (CC BY-SA 4.0)." "Commercial use is allowed on every plan, Free included, within that plan's limits." Not allowed: "resell or redistribute the data in real time as an API or feed for other people's products." | "anyone reusing it must credit "FlyItalyADSB" with a link to flyitalyadsb.com." | Yes for this project's own apps and site, whose users a server may serve. Not as a feed for other people's products: do not offer `/v1` or `/v2` to third parties as an API while the key is set. Nothing in the backend enforces that: every route answers anyone, with `access-control-allow-origin: *` and no key, and `/v2/point` is a readsb API by design, since the apps call it. Keeping to the term is the operator's part: do not publish the address as an API, and set `DISABLED_FEEDS=flyitaly` if someone builds on it. | Polled when `FLYITALY_API_KEY` is set. Their terms page refused a plain request from here, so these quotes were read through a fetch tool that summarises pages. |
| [adsb.fi](https://github.com/adsbfi/opendata) | readsb JSON, `/api/v3/lat/{lat}/lon/{lon}/dist/{nm}` up to 250 nm, and lookups. `/v2/snapshot`, the whole world, for feeders only, once every 30 s. | "The public endpoints are rate limited to 1 request per second". "Requests returning a 400, 401, 403, 404, or 429 status code count toward the limit." | "adsb.fi open data is for personal, non-commercial use only. You may not license, sell, rent, or lease any part of the data or the service." "Please contact us if you have commercial or higher request rate requirements." | "You must cite adsb.fi and include a link to our home page." | Not clearly. The owner running it for themselves is personal use. Serving its positions to anyone who asks, in published apps, is more than one person's use, even with no money involved. Ask adsb.fi, or switch it off. | Not polled, and what it gave is withheld, unless `PERMITTED_FEEDS` names it. |
| [OpenSky Network](https://openskynetwork.github.io/opensky-api/) | `/api/states/all`, the world or a box, as arrays | 400 credits a day anonymous, 4,000 with a free account, 8,000 for an active feeder. A world call costs 4. | API documentation: "If you want to retrieve live flight information for commercial purposes, please contact us". General Terms of Use, section 1: a licence "solely for the purpose of non-profit research, non-profit education, commercial internal testing and evaluation of the data, or for government purposes. No license is granted for any other purpose". Section 3 (iii): "You will not distribute, disclose, transfer or otherwise make available the data set(s) to any person other than those employed by your institute". | "you should cite the original OpenSky paper" on web pages too: Schäfer, Strohmeier, Lenders, Martinovic and Wilhelm, "Bringing Up OpenSky: A Large-scale ADS-B Sensor Network for Research", IPSN 2014. | No, not without written permission. A public tracker is none of the four purposes, and section 3 (iii) forbids making the data available to others. | Not polled, and what it gave is withheld, unless `PERMITTED_FEEDS` names it. opensky-network.org timed out from here on 24 and 25 December, so the General Terms were read from the copy OpenSky published with a dataset at zenodo.org/records/6325961. Read the current page before relying on this. |
| [airplanes.live](https://airplanes.live/api-guide/) | readsb JSON, `api.airplanes.live/v2/point/{lat}/{lon}/{nm}` | Needs a key now. Its plans page lists paid plans only, by FlyItalyADSB's comparison of 13 December 2026: from $25 a month. | The API's own reply: "Missing or invalid API key. To get an API key, contact us at contact@airplanes.live or visit https://airplanes.live/api-plans/". The guide and plans pages answered 403 to a plain request, so their terms were not read. | not read | Not without a paid plan. | Not polled. Probe: HTTP 403, twice. |
| [ADSB One](https://github.com/ADSB-One/api) | `api.adsb.one/v2/point/...`, 1 request a second | none stated | No terms. "This repository was archived by the owner on Apr 29, 2026." | none stated | Unknown: no terms to rely on. | Not polled. Probe: HTTP 403 from Cloudflare, twice. |
| [ADSBHub](https://www.adsbhub.org/howtogetdata.php) | Not HTTP: one TCP stream of every aircraft in SBS format from `data.adsbhub.org:5002`, open only to the addresses in the user's profile | "Every ADSBHub user has to share data feed at least one ADS-B station." | "There are no restrictions on how the users will use the data. Everybody is allowed to publish the data for free or to use it for commercial purposes." | none | Yes. | Not polled. It needs an account and a receiver that feeds ADSBHub, and a stream reader that this tick-driven Worker does not have. The owner gets access by registering at adsbhub.org, feeding one station, and listing the backend's address in the profile. The terms are the clearest of all, so it is the best next source if the owner runs a receiver. Not probed. |
| [TheAirTraffic](https://theairtraffic.com/terms) | "An API for approved users". "Use our API with a key (contact us to get one)" | not published | "You may use the Service for personal, non-commercial purposes." Of the files behind its map: "They are not a public API." | "Flight data: TheAirTraffic" with a link to theairtraffic.com | Not without their approval. | Not polled. `api.theairtraffic.com` does not resolve. |
| [HP Radar](https://hpradar.com/api) | `api.hpradar.com/adsb/aircraft`, all aircraft heard by 8 stations in Hai Phong, Vietnam | "Free tier 100 requests/hour" | "API access is currently available upon request." No licence or terms on the page. | none stated | Unknown: no terms. | Not polled. One city's coverage. |
| [plane.watch](https://www.plane.watch/about/) | none published | | No API or data terms on its site. | | No. | Not polled. Australian community tracker. |
| ADS-B Exchange | on RapidAPI, with a key | By FlyItalyADSB's comparison: 10,000 requests a month for $10 | not read | | Paid, so out of scope. | Not polled. |
| Satellite and oceanic | Space-based ADS-B (Aireon, Spire) is sold, with no free tier found. The free route found is adsb.lol's `/1/aircraft-data-links`: HFDL and satellite ACARS carry position reports from mid-ocean. | adsb.lol's key and quota | ODbL 1.0, as adsb.lol | as adsb.lol | Yes. | Not built: it needs a key, a WebSocket held open, and a decoder for position reports inside ACARS text. |

So no new keyless feed can be added: every other aggregator with an API now wants a key, an approval or a receiver. The coverage that can be added within the terms is more of adsb.lol, below, and ADSBHub once the owner feeds it.

### What the probes returned

Aircraft with a position at most 60 s old within 250 nm, the same place asked of adsb.fi and adsb.lol within a second. OpenSky timed out, as it has from this address before.

| Place | adsb.fi | adsb.lol | In both | Only adsb.fi | Only adsb.lol |
|---|---|---|---|---|---|
| London | 84 | 86 | 80 | 4 | 6 |
| New York | 189 | 204 | 186 | 3 | 18 |
| Tokyo | 187 | 189 | 187 | 0 | 2 |
| Delhi | 90 | 3 | 3 | 87 | 0 |
| São Paulo | 6 | 6 | 6 | 0 | 0 |
| Sydney | 40 | 38 | 38 | 2 | 0 |
| Ocean west of Ireland, 51° N 18° W | 7 | 10 | 7 | 0 | 3 |
| Mid-Atlantic, 52° N 30° W | 0 | 0 | 0 | 0 | 0 |
| All eight | 603 | 536 | 507 | 96 | 29 |

Neither hears the open ocean: both stop about 250 nm off Ireland. Outside Delhi adsb.lol heard 533 of the 542 aircraft either feed heard, and of the 9 it missed one was in the air. Over Delhi it heard 3 of 90. These are eight places at one quiet hour, not a survey: where adsb.lol has few feeders, as in India that morning, adsb.fi is the only one of the two that sees anything. `tests/fixtures/ocean-adsblol.json` is the ocean reply.

### Switching a feed off

Two variables decide which feeds run. Each is a variable or a secret like the keys: `--var PERMITTED_FEEDS:adsb.fi` for `wrangler dev`, a line in `.dev.vars`, or the deployment's environment. No code changes.

- `PERMITTED_FEEDS` names the feeds whose terms do not let a public backend pass their data on, and that the operator may use all the same: OpenSky and adsb.fi. Unset, neither gets a call. Name one when its operator has agreed in writing, or when the backend serves only you.
- `DISABLED_FEEDS` names feeds to leave out. It wins over `PERMITTED_FEEDS`.

```
                                  # unset: adsb.lol, and FlyItalyADSB with its key. Only ODbL and CC BY-SA data
PERMITTED_FEEDS=adsb.fi,opensky   # every feed, as the backend ran before these switches
PERMITTED_FEEDS=adsb.fi           # adsb.fi too, once adsb.fi has agreed
DISABLED_FEEDS=flyitaly           # FlyItalyADSB out, whatever else is set
```

The names are `opensky`, `adsb.fi`, `adsb.lol` and `flyitaly`, and also what the providers call themselves: `FlyItalyADSB`, `opensky-network`, `opendata.adsb.fi`, `api.adsb.lol`. Case, dots, hyphens and underscores are ignored, and anything else separates two names: a comma, a space, `/`, `|`, `+`, a new line.

Both fail towards off. A name in `DISABLED_FEEDS` that is no feed's switches every feed off: the one that was meant is then off, and a backend with no aircraft is noticed where one that still polls the feed is not. A name in `PERMITTED_FEEDS` that is no feed's permits nothing. The tick's log line, which `/health` shows as `last_tick`, lists the feeds that are off under `feeds_off`, those of them that only lack permission under `feeds_unpermitted`, and every name that is no feed's under `feeds_unknown`. `/v1/sources` shows `off: true`, and `/v1/stats` shows the feed with `ok` false, like a feed without its key.

A feed that is off gets no calls from the next tick on, its fixes leave memory at once, and what it gave before is withheld. A stored stay, track segment or leg does not say which feeds it came from, because one served fix is chosen from all of them. So every one that began before the feed's last fix could no longer be fused, 60 s after it came in, is left out of every route: `/v1/stationary`, the parked rows of `/v2/point`, `/v1/search`, an aircraft's `stays` and `motion`, `/history`, the legs, a leg's track, the boards and the counts of `/v1/stats`. `withheld_to_ms` in the tick's log is that time, null when nothing is withheld. A restart withholds up to the same time. `feed_last` holds when each feed last gave a fix: each tick stores, before it takes in a feed's fixes, that the feed may give fixes for 73 s more, and at its end the time of the last one, so the row is never behind a fix that a stored row may hold, wherever the tick is cut off. A start never withholds past itself: after a start memory is empty, so what begins then holds only the feeds that are on.

`feed_last` came on 26 December 2026. A database from before it says only the last hour `source_hours` counts a fix of the feed in, so the first start on it withholds up to the end of that hour and the 60 s after it, or to itself, whichever is earlier, and stores that. Until then every start did so: after OpenSky went off at 00:16 UTC, any later deployment would have hidden what began up to 01:01 under the permitted feeds. The same holds after a rollback: a build from before the table counts fixes and leaves the row alone, so the row also says which hour and how many fixes it was written beside, and a row that no longer agrees with `source_hours` is not believed. When only the hour is known, `FEED_LAST_FIX_MS` can say more: `FEED_LAST_FIX_MS=opensky=1798244100061` says OpenSky gave no fix after that time. It counts only when the feed has no `feed_last` row and the time lies in the feed's last hour, and the start stores it, so the variable can go after one start. Take the time from the running backend before the deployment that brings the table: `withheld_to_ms` in `/health`, less 60,000. A fix measured before that time and fetched after it is not taken, because it would begin a leg, a stay or a segment at a withheld time, and the aircraft is heard again within the tick. Before 26 December 2026 the start counted 60 s more: the deployment that first switched OpenSky off hid the leg of every aircraft heard in its first minute for the rest of its flight, and JFK's board listed no landing for 45 minutes while O'Hare's, first polled in the second minute, listed 59. `tests/fixtures/jfk-after-switch-off.json` is what was recorded. A leg that was in the air before such a start, and stored, stays withheld until it ends, so the first deployment that switches a feed off still lists no landing of a flight it found in a stored leg. Nothing is deleted: permit the feed again and it is all served again. To delete it, purge the tables.

Two things are kept. The learned routes are counts of landings by flight number and airport pair, not positions, and go on predicting. And an aircraft that has stood still since before the switch stays unlisted even when another feed hears it, until it moves and parks again, because its stay began under the feed that is off.

So the first deployment of this code without `PERMITTED_FEEDS` shows no parked aircraft, no history and no legs from before it, and builds them again from adsb.lol and FlyItalyADSB. adsb.fi answered 403 and OpenSky timed out from Cloudflare's network when they were last probed, so the live positions lose little by it.

With adsb.fi off, adsb.lol and FlyItalyADSB have no lead to follow. They take turns within the tick, each call aimed by its own demand or at a watched place nothing covered for 10 s. Every fifth call of each explores a seed or a viewed cell, because demand alone only returns to aircraft some feed already reported, and with OpenSky off too nothing else would find traffic elsewhere. The same holds in a tick adsb.fi sits out because it failed and is backing off, up to an hour at a time.

While adsb.fi runs, a call of adsb.lol or FlyItalyADSB that takes more than 2.5 s to answer is that feed's last of the tick, when adsb.fi still has calls to make: a tick has 53 s for adsb.fi's 40, and twelve adsb.lol calls of 4 s would take 48 of them. It is not a failure and nothing backs off. The tick's log has the call's time as `stopped_slow_ms` under the feed.

What is lost with adsb.fi off is mostly the number of calls, not the aircraft a call returns:

| Setup | Circle calls a minute | Circles |
|---|---|---|
| `PERMITTED_FEEDS=adsb.fi,opensky`, with a FlyItalyADSB key | 40 adsb.fi + 5 FlyItalyADSB + 0.33 adsb.lol | 45.3 |
| Unset, no keys | 0.33 adsb.lol | 0.33 |
| Unset, with a FlyItalyADSB key | 5 + 0.33 | 5.3 |
| Unset, with an adsb.lol feeder key too | 5 + 4 | 9 |

So with no keys the map is almost empty, and a watched place would get a fresh circle every 3 minutes. With both free keys one watched place still gets a FlyItalyADSB call about every 12 s, and the whole world shares 9 calls a minute where it now has 45, so positions away from watched places are several times older. In the probes above adsb.lol returned 507 of the 603 aircraft adsb.fi did, 84%, and 98% outside Delhi. What FlyItalyADSB hears was not probed, since no key is on this machine. No tick was run with the switch on against the real feeds: the schedule and the aiming are tested in `src/feeds.rs` and `src/aim.rs`, the rest is arithmetic from the probes.

### adsb.lol with a key

adsb.lol gives two free keys that raise the daily quota: an ad hoc one, 1,000 a day, by the request form linked from [its API page](https://www.adsb.lol/docs/open-data/api/), and a feeder's, 7,200 a day, to whoever feeds a receiver to adsb.lol. Set the key as `ADSBLOL_API_KEY`, like the other secrets. The backend then sends it as `x-api-key`.

The schedule follows the quota. It reads the 24-hour window from `x-ratelimit-limit` in each reply, and spends at most 96% of it:

| Requests a day | Schedule | Calls a day |
|---|---|---|
| 500, without a key | 1 call every 180 s | 480 |
| 1,000 | 1 call every 120 s | 720 |
| 7,200 | 4 calls every tick, between adsb.fi's calls, 1 s apart | 5,760 |
| 18,000 and more | 12 calls every tick at most | 17,280 |

`ADSBLOL_DAILY` sets the quota by hand and wins over the header. The quota read from a reply lives in memory, so after a restart the first call runs on the 500 schedule and the next round on the real one. When a reply says 2% or less of its rate window is left, adsb.lol gets no call until `x-ratelimit-reset` seconds have passed, and a `429` waits out its `Retry-After`. `/v1/sources` shows `quota_day` and `quota_left`. From its second call in a tick, every second adsb.lol call may go to a watched place that no feed covered for 10 s.

The feeder tier also allows 2 GB a day. The page does not say how it counts them, so the backend counts each reply's body as read, the larger figure, and makes no adsb.lol call for the rest of 24 hours once 1.92 GB is reached. `/v1/sources` shows the count as `bytes_day`. It lives in memory, so a restart counts from nothing. At 5,760 calls a day the allowance is reached only when replies average over 333 KB, about 600 aircraft a call.

The header's shape without a key was recorded on 25 December 2026. With a key it was not seen, because no key was requested: if a keyed reply names its daily window differently, `quota_day` stays null in `/v1/sources` and `ADSBLOL_DAILY` is the way to set it.

### Requests, failures and credits

The 40 seeds for exploring are the grid in `worker/index.ts`. Every request sends `User-Agent: skytrace-backend (github.com/zot24/skytrace)` and gives up after 10 s. FlyItalyADSB's Cloudflare blocks requests without a user agent. A feed's calls start at least its gap apart, also across ticks. [Pacing adsb.fi](#pacing-adsbfi) has its two further rules. After any status other than 2xx, a timeout, or a body that does not parse, the rest of the feed's round is skipped, and the feed waits `min(60 s × 2^failures, 30 min)`, or longer if the server sends `Retry-After` in seconds. For FlyItalyADSB a 401 means a bad key, a 403 a radius above the plan, and a 429 the rate or the monthly quota.

### Pacing adsb.fi

adsb.fi allows one request a second and counts it where it arrives, and its `429` names no wait: the three replies read on 27 December 2026 carried no `Retry-After` and no rate header, and what a `429` carries has not been seen yet. The scheduler can only space the starts. A request that takes 300 ms to get there, on a connection that had to be opened again, followed by one that takes 20 ms, arrives 280 ms closer than the two started. Until 27 December 2026 the starts were 1.1 s apart, so 100 ms of that was enough for a `429`, and a call that answered after more than 1.1 s let the next one start at once. A normal hour had 1 to 5 `429`s. Each ended the round and cost the next tick too, about 60 calls. From 17:00 UTC that day the hours had 10, 17, 23 and 15, and 2,133, 1,566, 1,204 and 1,739 calls where 2,640 were planned.

Three rules now:

- The starts are 1.25 s apart, and a call starts at least 1 s after the reply to the one before began to arrive. The feed had that request before it answered, so two requests reach it at least 1 s apart however long either took to get there. Both count from what happened, so nothing is caught up after a late call. 40 calls take 39 gaps, 48.75 s, of the 53 s a tick has for starting calls. When replies take more than 250 ms to begin, the gap is that much wider, and a tick that runs out of its 53 s drops its last calls and counts them in `cut_short`.
- A first `429` pauses adsb.fi for 5 s, or for its `Retry-After` when that is longer and at most 10 s, and the round goes on with calls 2.5 s apart for 30 s. First means that the call before it succeeded and that no `429` came in the 30 s before. It counts in the hour's `errors` and shows as `last_error`, not in `failures`.
- Any other `429` ends the round and backs off as every failure does: 60 s, then doubling to 30 minutes, or the `Retry-After` if that is longer. A feed that refuses every call gets 7 calls in an hour.

A simulated hour with a `429` every three and a half minutes, 17 of them, makes 2,241 of its 2,400 calls. The schedule before made 1,800 of 2,640. The tick's log lists each `429` under `refusals`, with the feed, the time, and every header of the reply whose name holds `retry`, `ratelimit` or `rate-limit`.

FlyItalyADSB's replies carry `x-fia-used-month` and `x-fia-quota-month`. The backend reads them from every reply, whatever its status, and `/v1/sources` shows the last values as `used_month` and `quota_month`. Once `used_month` reaches 95% of `quota_month`, the rest of the round is skipped and FlyItalyADSB is not called again until the next UTC month. In the first 3 days of a month the provider's month may not have turned yet, so a quota that still reads as spent then waits only until the next UTC day. The values live in memory, so after a restart the first FlyItalyADSB call reads them again.

Both apps credit every feed the backend can poll, in the line under the map and in their credits: adsb.fi with its address, adsb.lol as "© adsb.lol contributors" under ODbL 1.0, "Flight data: FlyItalyADSB (flyitalyadsb.com), CC BY-SA 4.0" with a link, and The OpenSky Network with the paper it asks to be cited. The credits are fixed text, so they still name a feed that is switched off.

## Cost

These are estimates. They assume the Workers Paid plan, where Durable Object SQLite includes 50 million rows written a month and charges $1 per million after that. Rows written are the cost driver.

| Rows written | Rate | A month |
|---|---|---|
| Segments that close every 30 minutes | 8,000 airborne aircraft ÷ 30 = 270 a minute | 11.5 million |
| Stays opened and closed | 70 arrivals a minute × 2 | 6 million |
| Segments that close when a stay opens | 70 a minute | 3 million |
| Open stays refreshed while seen | 2,000 transmitting parked aircraft ÷ 30 = 67 a minute | 2.9 million |
| `source_hours` | 4 a minute, with FlyItalyADSB | 0.17 million |
| `feed_last` | 2 a minute for each feed that answers, 8 with every feed | 0.35 million |
| Daily deletes of 30-day-old segments, if deletes count as writes | 340 a minute | 14.6 million |
| Daily deletes of stays closed 30 days ago, if deletes count as writes | 70 a minute | 3 million |
| Stays that expire | about 800 a day | 0.02 million |
| Flight legs opened and closed | 70 a minute × 2 | 6 million |
| The callsign index entry of each leg | 70 a minute | 3 million |
| Daily deletes of 30-day-old legs and their index entries | 140 a minute | 6 million |
| Learned routes: one row for each leg that lands with an airline's callsign and both airports | at most 70 a minute | at most 3 million |
| Daily deletes of routes not flown for 30 days | under 1 a minute | under 0.05 million |
| Prediction tallies: the `prediction_scores` rows a tick's landings changed, and a row for each miss | about 20 a minute, a guess | under 1 million |
| [Playback](#playback) tiles of the backend's own tracks, and their deletes after 30 days | 240 a step of 15 minutes, measured | 1.4 million |
| Total | | about 60 million |

The tiles of 30 archive days are 727,330 rows more, written once.

The rates are guesses for a busy hour, not measurements. A 10-minute local run against the real feeds wrote 867 rows, most of them the 566 stays that opened as the tracker first saw parked aircraft. That run was too short for any segment to reach 30 minutes.

What was measured, on 24 December 2026:

- One tick of the deployed backend, which has no flights yet, at 23:03 UTC wrote 150 rows, by its own `rows_written`, with 7,314 aircraft live and 6,064 of them in the air. At that rate a month is 6.5 million rows, a sixth of the table's 41 million without flights. It is one tick on a quiet evening, so it bounds nothing.
- Of those 6,064 aircraft in the air, 6,047 had a callsign, so nearly every leg writes its index entry when it opens, and 24 flew under 30 kt.
- In the tests a leg writes its row twice: at take-off and at landing. A leg lost over an ocean and taken up again writes 4 times, and each touch-and-go adds 2.
- A stored leg takes 125 bytes of SQLite with its index entry: 100,000 legs written twice, after `VACUUM`. `cargo test --release flight_storage -- --ignored --nocapture` repeats it. 3 million legs are 0.4 GB.

Not measured: how many legs a day there are, and how Cloudflare counts the index. The 70 legs a minute is the table's guess for arrivals. Cloudflare's pricing page says deletes count as rows written and does not mention indexes. D1's rule, one more row written for each index a write touches, is assumed here. By these guesses flights add 15 million rows a month, which takes the total past the included 50 million by 6 million, about $6 a month. The tick's log line now has `flight_writes`, the legs written in the tick, next to `rows_written`, so a day of the deployed backend will say what the real rates are. The first ticks after the first start with this code open a leg for every aircraft in the air at once, about 6,000 to 8,000 rows and as many index entries. [Upgrade and rollback](#upgrade-and-rollback) has what that tick took and why it is left as it is.

The other meters are small at this size:

- Cron and Durable Object requests: 43,200 a month each, plus API calls.
- Duration: the object stays in memory all month. At 128 MB that is about 332,000 GB-s.
- Storage: about 16 million segment rows and 13 GB for the 30 days kept. On 1,581 adsb.lol traces of 2026-11-27, fed one fix a minute, an airborne hour took 2.87 rows, 29 points, 1,475 bytes of JSON, and 2.3 KB of SQLite after `VACUUM`. SQLite takes more than the JSON because the 6% of rows over about 1 KB spill into overflow pages. 8,000 aircraft in the air for 30 days are 5.8 million airborne hours. 13 GB is more than the 10 GB that one Durable Object may store. `stays` keeps closed stays for 30 days, so at about 3 million stays a month it levels off near 3 million small rows.
- Rows read: each start also scans `flights` twice, about 3 million rows each time. 25 billion rows read a month are included.
- Memory for the legs: every aircraft's latest and about 12 hours of earlier ones, perhaps 60,000. A leg is 216 bytes and its place in the table 9, as measured with 15,033 legs under [Memory](#memory), so about 14 MB. The count is an estimate.
- The Worker's size: the release `.wasm` grew from 1,952,328 to 2,261,129 bytes, and from 521,397 to 630,278 gzipped, before `wasm-opt`. The airports table is 134,256 bytes of that, 69,869 gzipped. With names and cities it would have been 182,000 bytes more.
- Learned routes: `routes` has no index and is read once at a start, 5,000 rows a page by its primary key, so a start never holds more than a page of rows beside the table it builds. A route is 56 bytes in memory, 28 of them its latest departures, and memory holds 400,000 at most, 22.4 MB: at that many a start stops reading and logs `routes_full`, and a new route is not learned until the purge has made room, while the routes held go on counting. How many there are after 30 days was not measured: VRS lists 647,282 steps for the whole world, and the backend learns only what it sees land, so fewer. In the end-to-end test, four legs that landed over three days wrote 4 route rows among the 125 rows of 81 ticks.
- The standing routes add 3,990,576 bytes to the `.wasm` and to the Worker's memory, 82,526 more than when the figures of this paragraph were measured. The load test of 25 December 2026 read 5.6 MB of wasm memory empty, 26.0 MB holding 20,000 aircraft and 56.2 MB after six ticks of whole replies, where the figures under [Memory](#memory), from before the table, are 1.9, 21.4 and 51.6 MB. On 25 December 2026 the release `.wasm` without the web app was 5,235,947 bytes in the replay build, and 7,474,508 with the web app's 2,232,202 bytes. The deploy host accepts 40 MiB.
- Rows read: the daily purge scans `segments` and `stays` once each, and each start scans `stays` for open rows. 30 days of stays are about 3 million rows, so a start reads well under a cent's worth. An index on open stays would save that read but add two written rows to every stay, about 6 million a month, which costs more.

Check Cloudflare's current Durable Objects pricing before you rely on these numbers.

## Known limits

- All state lives in memory. A restart, a deploy, or an eviction keeps only the open stays and the current hour's counters. Open segments and the motion of aircraft that are not stationary start again. A stay that a backend older than this stored has its callsign but no registration, type or category, so such a parked aircraft is listed without them, and a vehicle among them is taken for an aircraft, until it is heard again or expires after 30 days of silence. On 6 December 2026, 47 of 60 parked aircraft sampled had none.
- Cloudflare hibernates an idle Durable Object after about 10 s, and hibernation discards memory. Each tick leaves about 10 s idle, so `Hub` starts a 150 s timer with each tick. A pending timer makes it non-hibernateable, and those are evicted after 70 to 140 s of inactivity, which spans the gap between ticks. Cloudflare documents both figures as current behaviour, not as guarantees. `workerd` on a host of your own keeps an object while a timer is pending. The timer was 75 s until 31 December 2026. That day, after a deployment, a tick took 60.7 s, the host skipped the next one, and the live map was empty for a minute. `e2e/test/idle.test.mjs` holds the backend silent for 125 s.
- `/v1/aircraft` keeps a served fix for 180 s, which bridges OpenSky's 2-minute cycle with an account. Without an account OpenSky polls every 15 minutes, so an aircraft that only OpenSky sees appears for 3 minutes after each poll and is then missing until the next one.
- With adsb.fi switched off, as it is until `PERMITTED_FEEDS` names it, a watched place is served only by FlyItalyADSB's calls and every second adsb.lol call, and only one call in five of each explores. Without a FlyItalyADSB key and an adsb.lol key that is one circle every 3 minutes for the whole world. See [Switching a feed off](#switching-a-feed-off).
- adsb.fi aims only at aircraft that some feed already reported, at seeds, and at viewed cells. It does not find traffic elsewhere that OpenSky misses. Where adsb.fi hears nothing, only OpenSky reports, 2 to 15 minutes apart.
- A view's weight does not depend on who sent it. A client that refreshes every 10 s would give its cells a view factor near 76, so the factor is capped at 8. A watched place then gets at most 3 times the polls, whether one person or a thousand watch it. Counting distinct viewers needs the per-install session that app-only access would add.
- adsb.fi's 20 calls a tick for watched places keep about 4 separate places within 10 s, since each is due about 5 times a tick. People who watch the same area share calls. With more separate places, each is served in turn, so each waits longer. A client that requests many places can take all 22 calls, but never more, so demand keeps the other half. With 2 places watched, the rest of the world's median fix age rose about 4 s. With 5 or more, demand gets half of adsb.fi's calls. `view_every` in `src/feeds.rs` sets the share.
- A watched place gets its calls even when demand already keeps it fresh, as it did New York. Skipping a place while its served fixes are young would leave more calls to demand.
- A tick takes about 50 s, mostly adsb.fi's 40 calls. If a round runs past a minute, the next cron tick gets a `409` and is skipped.
- A parked aircraft that leaves where no feed sees it keeps an open stay, and `/v2/point` lists it as parked there, for up to 30 days. The stay closes at the first fix that arrives afterwards, which can be days later and far away, or expires. An aircraft that really stands silent for over 30 days drops off the parked list until it is heard again.
- An inferred landing is a conclusion. About 1 in 200 approaches that go silent for 10 minutes did not land there, by the archive day above, and a descent lands at the predicted airport, which was the wrong one of two nearby about 1 time in 25. An aircraft that lands unheard and leaves unheard is shown standing there for up to 30 days. Where no callsign has a prediction and nobody hears below 5,000 ft, as for most arrivals of Tenerife South, the landing is known only once the aircraft leaves, so it is on the board's arrivals afterwards and never shown standing. A helicopter at a heliport, a hospital or a field is not inferred at all: the table has large and medium airports only.
- No schedule is behind the flights. A leg has a `destination` only once it has ended. Where it is expected is a prediction from past flights or from a crowd-sourced route table, so nothing is ever "delayed", "scheduled" or "on time", and a flight that has not taken off is not listed anywhere. How often the predictions are right was worked out once, offline, from 4,716 arrivals at 25 airports over about two days, and is counted on every landing a build with the tallies hears, from its first start on. No such build was deployed when this was written, so no live tally exists yet: see [How often the predictions are right](#how-often-the-predictions-are-right).
- A callsign that an airline uses for two destinations from one airport on different days is predicted by its latest flight, so wrongly on the day it changes. A flight with stops under one callsign is predicted leg by leg. A leg from or to an airport outside the table is neither learned nor predicted, and one first heard in the air with no origin gets only a published direct route.
- The ETA assumes the present ground speed for the whole remaining great circle. Its allowances were fitted to 150 real arrivals of one evening, and half an hour out it was within 10 minutes for 89% of them. Hours out it is looser: before the fit, 61% of the 51 legs with a fix two hours before landing were within 10 minutes, and that distance was not measured again after it.
- A leg's first prediction and its kept moments live in memory only. After a restart the legs in the air are scored on what they predict from then on, at the half hour only.
- Only large and medium airports are in the table, so a leg from or to a small airfield has no origin or destination, or, within 7 km of a listed airport, gets that one. The table has no elevations, so an end that was not heard on the ground is matched only below 5,000 ft barometric, which leaves out airports above about 4,000 ft.
- The air/ground bit decides everything. An aircraft that never reports itself on the ground lands only by silence, and one that reports itself on the ground in flight under 200 kt ends its leg there.
- A leg in the air at a restart keeps its take-off and origin when the backend was down for at most 10 minutes. How long it was down is taken from the newest fix of the stored legs, because a leg opens or closes every few seconds. After a longer stop, a leg goes on only if the aircraft is far enough from where its row was last written, which is usually the take-off, so a hold, a circuit or an out-and-back flight becomes two legs, the first closed as landed with no landing time. An aircraft first heard on the ground within those 10 minutes landed at that fix. Its track has a hole, because the open segment is lost, its distance bridges the hole with a straight line, and its highest altitude may be too low. `flights.today` counts from the first start with this code.
- Legs closed for silence are taken up again only within 12 hours and only while the backend keeps running or restarts with the row marked `lost`. A leg closed as landed by an airport that then flies on after a restart becomes two legs.
- The reported fields of each fix are held in memory, 84 bytes of the 144 a fix takes, for each feed that reported the aircraft and for the served fix. [Memory](#memory) has the measurement.
- `/v1/emergencies` trusts the squawk and status the feeds relay. It does not filter test codes on the ground or a code received garbled.
- The error model's age terms are guesses. Two old fixes that dead-reckon the same old track can agree with each other and outvote a fresh one. Polling the followers' circles right after adsb.fi's avoids the case where it was common.
- `segments.points` is a few hundred bytes of JSON. SQLite suggests rowid tables for rows that large, but a `WITHOUT ROWID` table writes one row per upsert instead of two.
