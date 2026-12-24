# skytrace backend

This Worker polls OpenSky, adsb.fi, adsb.lol, and, when its key is set, FlyItalyADSB for live aircraft positions around the world. For each aircraft it picks one fix, the most accurate one the feeds agree on, and serves it. It aims each regional call where it cuts the served error most. It also records where each aircraft stood still and for how long, and keeps the flown track between stops.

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
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo clippy --target wasm32-unknown-unknown -- -D warnings
```

Start the Worker locally. `--test-scheduled` adds a route that fires the cron handler:

```bash
npx wrangler@4.169.0 dev --test-scheduled --var OPENSKY_EVERY_S:120
curl 'http://127.0.0.1:8789/__scheduled?cron=*+*+*+*+*'
curl 'http://127.0.0.1:8789/v1/aircraft?bbox=-1,51,1,52'
```

`scripts/live-check.sh [ticks]` does the same for a few ticks. For each tick it prints the calls per feed and how many distinct centres adsb.fi used. At the end it prints the per-feed counters, the live aircraft by feed with each feed's share, the p50 and p90 of fix age and `err_m`, and how many open stays lie within 3 km of an airport. Set `WRANGLER` to use a local Wrangler. Set `VIEW_BBOX=minLon,minLat,maxLon,maxLat` to request `/v1/aircraft` for that box every 10 s during the ticks. The script then says for each tick whether an adsb.fi centre lay within 463 km of the box's centre.

Each tick calls the real feeds, so mind the budgets in [Feeds and their terms](#feeds-and-their-terms). Each tick makes 44 adsb.fi calls at least 1.1 s apart, so it takes about 50 s. With 40 calls it took 43 to 47 s. Wrangler keeps the SQLite state in `.wrangler/state`, so stays survive a restart.

To poll OpenSky with an account, or to add FlyItalyADSB, put the secrets in `backend/.dev.vars` for local runs. `.dev.vars` is gitignored. For a deployed Worker, set them with `wrangler secret put`.

```
OPENSKY_CLIENT_ID=...
OPENSKY_CLIENT_SECRET=...
FLYITALY_API_KEY=...
```

Without `FLYITALY_API_KEY`, FlyItalyADSB gets no calls.

This repository does not deploy the backend.

## Endpoints

Every response is JSON with `access-control-allow-origin: *`. Bad input gets a `400` with `{"error": "<one line>"}`. A `bbox` is `minLon,minLat,maxLon,maxLat`. When `minLon` is greater than `maxLon`, the box crosses the antimeridian. Without a `bbox`, an endpoint covers the whole world.

| Route | Returns |
|---|---|
| `GET /v1/aircraft?bbox=` | Aircraft whose served fix is at most 180 s old. Each row has `icao`, `callsign`, `reg`, `type`, `lat`, `lon`, `alt_ft`, `ground`, `gs_kt`, `track`, `fix_ms`, `src`, `kind`, `err_m`, `sources`, `agree`, `conflict`, `state`, and `since_ms` when the state is not `moving`. Then, each only when it applies, `class` and the [reported fields](#reported-fields-emergencies-and-class). |
| `GET /v1/emergencies` | The aircraft of `/v1/aircraft`, anywhere in the world, that declare an emergency now. See [Reported fields, emergencies and class](#reported-fields-emergencies-and-class). |
| `GET /v1/stationary?bbox=&vehicles=` | Open stays, including aircraft that went silent while parked, until they have been silent for 7 days: `icao`, `callsign`, `reg`, `type`, `category`, `lat`, `lon`, `ground`, `since_ms`, `last_seen_ms`, and `class` for a vehicle or obstacle, which is listed only with `vehicles=1`. See [Parked aircraft](#parked-aircraft). |
| `GET /v1/aircraft/{icao}` | `live` (the row above, or `null` when the fix is older than 180 s), `last` (the last served row at any age), `motion`, each feed's latest fix with its `deviation_m` from the served fix and whether it was an `outlier`, and the last 10 `stays`, each as in [Parked aircraft](#parked-aircraft). `404` when the aircraft is unknown. |
| `GET /v1/aircraft/{icao}/history?from=&to=` | `stays` and `segments` that overlap the window, the open in-memory segment included. `from` and `to` are Unix milliseconds. The default window is the last 24 hours, and the longest is 7 days. |
| `GET /v1/sources` | For each feed: `next_due_ms`, `failures`, `last_error`, `used_month` and `quota_month` when the feed reports them, and this hour's counters. Then `hours`, the stored `source_hours` rows of the last 24 hours. |
| `GET /v1/search?q=&limit=&vehicles=` | Aircraft whose callsign, registration or ICAO address matches `q`, live, parked or quiet, with what a result row and a map need. A flight number such as `FR1234` also finds `RYR1234`. See [Search](#search). |
| `GET /v1/views` | `active_views`, how many places were requested in the last 30 s, and `cells`, the 100 most viewed 2° cells with their centre `lat` and `lon`, their view `weight`, and whether they are `active`, viewed in the last 30 s. It lists cells only, never the points requested, since a point can be where someone stands. |
| `GET /health` | Aircraft counts and the last tick's log line. |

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

- An aircraft not heard for 7 days is no longer listed, and its stay is closed as expired. See [When an aircraft is stationary](#when-an-aircraft-is-stationary).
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

`ended_ms` is null while the stay is open. `last_seen_ms` is when the aircraft was last heard at the stand. When `expired` is false, `ended_ms` is the time of the first fix that showed the aircraft leaving. When `expired` is true, nobody saw it leave: the backend gave up after 7 days of silence, `ended_ms` is when it gave up, and the aircraft left at some unknown time after `last_seen_ms`. So an expired stay's `ended_ms` is not a departure time. `reg`, `type` and `category` are null in a stay that a backend older than these columns stored, unless the aircraft was heard at the stand since. Closed stays are kept for 30 days after `ended_ms`.

`fix_ms` is when the position was measured, not when it was fetched. `err_m` is the estimated error of the served fix at the time of the request, so it grows while the fix ages. `sources` counts the feeds that had a fix younger than 60 s, `agree` counts those that agree with the chosen one, and `conflict` is true when any feed disagreed.

## adsb.lol URLs

The app calls adsb.lol. These routes answer the same URLs in adsb.lol's shape, so the app can switch by changing only its base URL.

| Route | Returns |
|---|---|
| `GET /v2/point/{lat}/{lon}/{radius}?vehicles=` | Aircraft within `radius` nautical miles of the point, sorted by `hex`, and up to 200 aircraft parked there. The radius must be above 0 and at most 250, as on adsb.lol. `vehicles=1` adds parked vehicles and obstacles. |
| `GET /v2/hex/{hex,hex,...}` | The aircraft asked for, in the order asked. An address that is not 6 hex digits is skipped. |
| `GET /v2/callsign/{callsign}` | Aircraft with that callsign, ignoring case. |
| `GET /v2/reg/{reg}` | Aircraft with that registration, ignoring case. |

The body is `{"ac": [...], "msg": "No error", "now", "total", "ctime"}`, with `now` and `ctime` in Unix milliseconds. Each row comes from the aircraft's served fix: `hex`, `flight`, `r`, `t`, `category`, `alt_baro` in feet or `"ground"`, `gs` in knots, `track` in degrees, `lat`, `lon`, and `seen_pos`, the fix's age in seconds. `category` is the ADS-B emitter category, such as `A3` or `A7` for a rotorcraft. It is the first one any readsb feed gave for the aircraft, and a later fix without one does not clear it. The app draws an aircraft by its category when its type code is missing or unknown. OpenSky sends a category only with `extended=1`, and over Frankfurt on 6 December 2026 it was 0 or 1, no information, for all 30 aircraft, so the backend does not ask for it. A point query adds `dst` in nautical miles and `dir` in degrees from the point. A field the backend does not hold is left out, never guessed: `seen`, `type`, `nac_p`, and the rest of readsb's fields. `alt_baro` falls back to the geometric altitude when a feed gave no barometric one. adsb.lol's `ptime` is left out too.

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

A point query also lists the aircraft the backend holds as parked on the ground, as in `/v1/stationary` with `ground` true, whose last fix is older than 60 s and younger than 7 days. A parked vehicle or obstacle is listed only with `?vehicles=1`. Around Heathrow in the test fixture, 2 of the 5 parked rows within 5 nm were aircraft, 2 were tower transmitters and 1 a vehicle. Transponders usually go off at the gate, so without them a parked aircraft would drop off the map a minute after it went quiet. Only `/v2/point` lists them, the 200 nearest to the point, so the airport in view is listed whole. On 6 December 2026 the backend held 7,919 parked aircraft. The most within 5 nm of one place, the app's smallest radius, were 143 around Tokyo Haneda, and the most within 250 nm were 835 around Los Angeles. A parked row has about 230 bytes of JSON, so 200 add about 45 KB to a reply.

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

## Search

`/v1/search` looks through every aircraft the backend holds: live ones, parked ones, and quiet ones that no feed has heard for over 180 s. It matches `q` against the callsign, the registration and the ICAO address. Case and everything other than letters and digits are ignored, so `ec mxv` finds `EC-MXV`. Zeros at the start of a callsign's number count as nothing, as VRS standing data normalises callsigns, so `IBE317` finds `IBE0317` and the reverse. `q` must have 2 to 16 letters and digits. `limit` is 10 by default and at most 25. A parked vehicle or obstacle is found only with `vehicles=1`.

Exact matches come first, then values that start with `q`, then, when `q` has 3 or more letters and digits, values that contain it. Within each, a match on `q` as typed comes before one on a flight number, a callsign before a registration before an address, live before parked before quiet, and shorter values first.

A flight number with the airline's IATA code, such as `FR1234`, `FR 1234` or `ba 117`, is also read as the callsign the airline's ICAO code gives: `RYR1234`, `BAW117`. An IATA code can belong to more than one airline, and each is tried: `BA117` tries `BAW117` and `SHT117`, British Airways Shuttle. A flight number is a 2-character code, then 1 to 4 digits after any leading zeros, then at most 2 letters. The codes are the 1,375 airlines with both codes in the airlines table of [VRS standing data](https://github.com/vradarserver/standing-data) (CC0), kept in `data/airlines.tsv`. `scripts/update-airlines.sh` rebuilds that file. The mapping lives here rather than in the app, so it changes without an app release and serves every client, and the same pass over the aircraft counts each airline's callsigns, below.

The body is `{"now_ms", "q", "tried", "airlines", "total", "results"}`. `q` is the query as matched, `tried` is `q` and the callsigns its flight number stands for, `total` counts every match, and `results` holds the first `limit`. Each row has `icao`, `callsign`, `reg`, `type`, `category`, `state`, `lat`, `lon`, `alt_ft`, `ground`, `gs_kt`, `track`, `fix_ms`, `age_s`, `match` (`exact`, `prefix` or `contains`), `field` (`callsign`, `reg` or `icao`), and `via`, the IATA code, when the match was on a flight number. Then `class` for a vehicle or obstacle, and, for a `live` row only, the [reported fields](#reported-fields-emergencies-and-class) a feed gave, `squawk` and `emergency` among them. `state` is one of:

- `live`: the served fix is at most 180 s old, as in `/v1/aircraft`.
- `parked`: on the ground in an open stay, not live, and heard in the last 7 days, as a point query lists it. The position is where it stopped, `fix_ms` is when it was last heard, and `parked_since_ms` is when the stay began. `alt_ft` and `gs_kt` are null.
- `quiet`: neither, such as a flight beyond every feed's reach. The position is its served fix, `age_s` old. The tracker drops an aircraft that is not parked after 30 minutes of silence.

Parked aircraft are listed because people look for a flight that has landed, and for an airframe by its registration. `/v2/callsign` answers as adsb.lol does, live aircraft only, so a parked aircraft with its transponder off is not found there: on 6 December 2026, `/v2/callsign/IBE04BH` was empty while IBE04BH stood parked at Barcelona. A parked aircraft keeps the callsign of the flight that brought it, which can be days old, so its row says `parked` and since when, and it comes after a live aircraft with the same match. That evening 7,453 of the 7,656 parked aircraft that were not live had a callsign. A stay is stored with its callsign, registration, type and category, so a search finds a parked aircraft by its registration after a restart too. A stay that a backend older than these columns stored has only its callsign until a feed hears the aircraft again.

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

`views` sums the recent `/v1/aircraft`, `/v1/stationary`, and `/v2/point` requests whose `bbox` overlaps the cell. For `/v2/point` the box is the one around its circle. A view counts 1 when new and halves every 10 minutes. Views older than 30 minutes do not count, and at most 2,000 are kept. Requests without a `bbox`, or wider or taller than 30°, are ignored. A cell's `views` is capped at 8.

adsb.fi leads, and adsb.lol and FlyItalyADSB follow it. A follower's calls fall evenly between adsb.fi's calls. Each one reuses the centre of adsb.fi's latest call, with the follower's own radius, unless it serves a watched place, below. When adsb.fi has no call this tick, or its round stopped after a failure, a follower aims by its own demand.

### Places watched now

The view weights move calls over minutes. A person looking at a map needs fresh positions now, and the app draws an aircraft faded once its fix is 30 s old. So each map request also marks the circle it shows as watched: the circle of a `/v2/point` request, or the circle around a `bbox` that reaches its corners. Requests for the same place, to 0.01° and 1 km, share one watched place. A place stops being watched 30 s after its last request. The app asks every 10 s. At most 256 places are kept, and when that many are watched, the one requested longest ago makes room.

Every second adsb.fi call after the first, 22 of its 44, may serve a watched place. Such a call goes to the watched place that adsb.fi covered longest ago, if that was more than 10 s ago, and is centred on it. A call covers a place when its circle holds the place's circle, or as much of it as one circle can hold, to within 50 km at the edge. When no place is due, the call is aimed by demand as before. With nobody watching, every call is aimed exactly as it was before watched places existed. Since the covered cells count as polled, demand then sends the other calls elsewhere.

Each FlyItalyADSB call first goes to the watched place that no feed covered for longest, if that was more than 10 s ago. Otherwise it follows adsb.fi as before. A FlyItalyADSB call never stands in for adsb.fi's: its fixes seldom become the served fix while adsb.fi's are recent. Its 1.2 s time resolution costs an aircraft at 450 kt 127 m, as much as 16 s of age, so the served fix of a fast aircraft stays adsb.fi's older one, and the app's `seen_pos` would not drop. In a simulated run where FlyItalyADSB's calls counted, a watched place's served fixes reached 23 s, and 17 s where they did not. FlyItalyADSB also hears little in some regions: over Delhi it returned 4 aircraft where adsb.fi returned 72. FlyItalyADSB's calls at watched places help most when adsb.fi is backing off.

None of this adds a call. Each feed makes the same calls per tick, and adsb.fi's are still at least 1.1 s apart.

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
| Stationary | silence for less than 7 days | the same stay |
| Stationary | 7 days of silence | The stay closes as expired, and the aircraft is dropped from memory. |

A fix that is not newer than the last one is ignored.

A stay otherwise ends only when a feed sees the aircraft leave. One that left where no feed heard it, or was scrapped or re-registered under another address, would stay parked for good. On 24 December 2026 the backend held 21,597 open ground stays in a database 19.8 days old, and the count grew by about 800 a day. 7,355 were last heard under a day before, 9,889 from 1 to 7 days before, and 4,353 over 7 days before. The number last heard on each day back fell from 2,832 on the first day to 936 on the seventh. That snapshot cannot say how many of the silent ones were still there. Seven days keeps an airliner over a weekend or a short maintenance visit, and drops the fifth of the list least likely to still be there. `PARKED_EXPIRE_MS` in `src/tracker.rs` sets it.

From the moment a stay is 7 days silent, no route lists the aircraft as parked. The tick's sweep then closes the stay with `expired` set and `ended_ms` the time of the sweep, at most 500 stays a sweep, so the first ticks after a restart that brought back thousands of old stays do not write them all at once. An aircraft that was there all along and is heard again parks again within 5 minutes, as a new stay that starts at that fix.

Movement between stops is kept as segments of `[t_ms, lat, lon, alt_ft, gs_kt, track]` points, with 0 ft for a fix on the ground. A point is kept when a minute has passed, the track turned 5°, the altitude changed 300 ft, the speed changed 15 kt, or the aircraft left or reached the ground. The first four rules are those of `collector/`. A segment starts on the first fix that is not still. It closes after 30 minutes, when a stay opens, or when the aircraft is lost. Lost means no fix for 30 minutes while not stationary. On close, Douglas-Peucker simplification drops the points that lie within 0.002°, about 200 m, of the line between the points it keeps, and within 300 ft of a steady climb or descent between them. It always keeps the endpoints, the last point on the ground and the first in the air at each take-off, and the last in the air and the first on the ground at each landing. So a closed segment dates a take-off or landing to the fix that showed it, and keeps the climb and descent within 300 ft.

## Data model

All state lives in memory in `Hub`. SQLite keeps only what must outlive the process. Every table is `WITHOUT ROWID` with a composite primary key, so one upsert writes one row, and every write is an `INSERT … ON CONFLICT DO UPDATE`, so a repeated write changes nothing.

| Table | Key | Columns | Written |
|---|---|---|---|
| `stays` | `icao, started_ms` | `lat`, `lon`, `ground`, `last_seen_ms`, `ended_ms` (null while open), `callsign`, `reg`, `type_code`, `category`, `expired` (1 when closed for silence) | when a stay opens, at most every 30 minutes while it is seen, and when it closes or expires. Closed stays that ended over 30 days ago are deleted once per UTC day. Open stays are never deleted. |
| `segments` | `icao, started_ms` | `ended_ms`, `points` (JSON) | when a segment closes. Segments that ended over 30 days ago are deleted once per UTC day. |
| `source_hours` | `hour_ms, source` | `polls`, `errors`, `fixes`, `compared`, `outliers`, `dev_p50_m`, `dev_p90_m`, `age_p50_s` | each tick in which the feed's counters changed |

`icao` is the 24-bit address as an integer. On start, `Hub` creates the tables, adds the columns an older `stays` table lacks, puts every open stay back in memory, and reloads the current hour's counters.

`reg`, `type_code`, `category` and `expired` were added after the first schema. `Hub` reads the table's columns with `PRAGMA table_info(stays)` and runs `ALTER TABLE stays ADD COLUMN` for each one missing. Adding a column keeps every row: the three names read null and `expired` reads 0. A write that has no callsign, registration, type or category keeps the stored one. The SQL is in `src/store.rs`, and its tests run it on a real SQLite, the migration on a table made by the first schema with rows in it. The start logs `stay_columns_added`, 4 on the first start with this code and 0 after. On 24 December 2026, under `wrangler dev` 4.177.0 with no cron and no tick, a database that the code before this change had made, holding two open and two closed stays, started with `stay_columns_added` 4. `/v1/aircraft/{icao}` then listed its stays with their callsigns and null `reg`, `type` and `category`, and the next start logged 0. No tick ran there, so the writes with the new columns ran only on the tests' SQLite, not in workerd.

In `source_hours`, `fixes` counts fixes newer than the one already held. `compared` counts decisions where the feed had a fix and another feed's fix was served. `dev_p50_m` and `dev_p90_m` are the distances from the served fix in those decisions, from a fixed-bucket histogram. `age_p50_s` is the fix age when it arrived.

## Feeds and their terms

| Feed | Call | Cadence | Limits and terms |
|---|---|---|---|
| OpenSky Network | `/api/states/all`, the whole world in one 1 MB call | every 120 s with `OPENSKY_CLIENT_ID` and `OPENSKY_CLIENT_SECRET`, every 900 s without. `OPENSKY_EVERY_S` overrides both. | A world call costs 4 credits. Anonymous use gets 400 credits a day per IP, a free account 4,000. Timestamps are whole seconds. Read OpenSky's terms of use before any commercial use. |
| adsb.fi | `opendata.adsb.fi/api/v3/lat/{lat}/lon/{lon}/dist/250`, in nautical miles, so 463 km | 44 calls every tick, at least 1.1 s apart. Every second call after the first may serve a watched place. | 1 request per second, and 4xx responses count. Personal, non-commercial use only. |
| adsb.lol | `api.adsb.lol/v2/point/{lat}/{lon}/250`, in nautical miles | one call every 180 s, after adsb.fi's 22nd call | 500 requests a day per IP. The data is ODbL. |
| FlyItalyADSB | `api.flyitalyadsb.com/v2/lat/{lat}/lon/{lon}/dist/500`, in km, with the key in `X-Api-Key` | 6 calls every tick, after adsb.fi's calls 4, 11, 18, 26, 33, and 40, and at least 2 s apart. Each goes to a watched place that is due, or follows adsb.fi. Only when `FLYITALY_API_KEY` is set. No calls for the rest of the month once the month's use reaches 95% of the quota. | The Free plan allows 30 requests a minute, 300,000 a month, 100 a minute per IP, and a radius of 500 km. 6 calls a minute are 267,840 in a 31-day month. Commercial use is allowed on every plan. The data is CC BY-SA 4.0. |

The 40 seeds for exploring are the grid in `worker/index.ts`. Every request sends `User-Agent: skytrace-backend (github.com/zot24/skytrace)` and gives up after 10 s. FlyItalyADSB's Cloudflare blocks requests without a user agent. A feed's calls start at least its gap apart, also across ticks. After any status other than 2xx, a timeout, or a body that does not parse, the rest of the feed's round is skipped, and the feed waits `min(60 s × 2^failures, 30 min)`, or longer if the server sends `Retry-After` in seconds. For FlyItalyADSB a 401 means a bad key, a 403 a radius above the plan, and a 429 the rate or the monthly quota.

FlyItalyADSB's replies carry `x-fia-used-month` and `x-fia-quota-month`. The backend reads them from every reply, whatever its status, and `/v1/sources` shows the last values as `used_month` and `quota_month`. Once `used_month` reaches 95% of `quota_month`, the rest of the round is skipped and FlyItalyADSB is not called again until the next UTC month. In the first 3 days of a month the provider's month may not have turned yet, so a quota that still reads as spent then waits only until the next UTC day. The values live in memory, so after a restart the first FlyItalyADSB call reads them again.

FlyItalyADSB's licence asks for the credit "Flight data: FlyItalyADSB (flyitalyadsb.com), CC BY-SA 4.0" wherever users see the data, with a link to flyitalyadsb.com. The app must show this credit whenever the backend runs with the key set.

## Cost

These are estimates. They assume the Workers Paid plan, where Durable Object SQLite includes 50 million rows written a month and charges $1 per million after that. Rows written are the cost driver.

| Rows written | Rate | A month |
|---|---|---|
| Segments that close every 30 minutes | 8,000 airborne aircraft ÷ 30 = 270 a minute | 11.5 million |
| Stays opened and closed | 70 arrivals a minute × 2 | 6 million |
| Segments that close when a stay opens | 70 a minute | 3 million |
| Open stays refreshed while seen | 2,000 transmitting parked aircraft ÷ 30 = 67 a minute | 2.9 million |
| `source_hours` | 4 a minute, with FlyItalyADSB | 0.17 million |
| Daily deletes of 30-day-old segments, if deletes count as writes | 340 a minute | 14.6 million |
| Daily deletes of stays closed 30 days ago, if deletes count as writes | 70 a minute | 3 million |
| Stays that expire | about 800 a day | 0.02 million |
| Total | | about 41 million |

The rates are guesses for a busy hour, not measurements. A 10-minute local run against the real feeds wrote 867 rows, most of them the 566 stays that opened as the tracker first saw parked aircraft. That run was too short for any segment to reach 30 minutes. At about 41 million rows a month the writes stay inside the included 50 million.

The other meters are small at this size:

- Cron and Durable Object requests: 43,200 a month each, plus API calls.
- Duration: the object stays in memory all month. At 128 MB that is about 332,000 GB-s.
- Storage: about 16 million segment rows and 13 GB for the 30 days kept. On 1,581 adsb.lol traces of 2026-11-27, fed one fix a minute, an airborne hour took 2.87 rows, 29 points, 1,475 bytes of JSON, and 2.3 KB of SQLite after `VACUUM`. SQLite takes more than the JSON because the 6% of rows over about 1 KB spill into overflow pages. 8,000 aircraft in the air for 30 days are 5.8 million airborne hours. 13 GB is more than the 10 GB that one Durable Object may store. `stays` keeps closed stays for 30 days, so at about 3 million stays a month it levels off near 3 million small rows.
- Rows read: the daily purge scans `segments` and `stays` once each, and each start scans `stays` for open rows. 30 days of stays are about 3 million rows, so a start reads well under a cent's worth. An index on open stays would save that read but add two written rows to every stay, about 6 million a month, which costs more.

Check Cloudflare's current Durable Objects pricing before you rely on these numbers.

## Known limits

- All state lives in memory. A restart, a deploy, or an eviction keeps only the open stays and the current hour's counters. Open segments and the motion of aircraft that are not stationary start again. A stay that a backend older than this stored has its callsign but no registration, type or category, so such a parked aircraft is listed without them, and a vehicle among them is taken for an aircraft, until it is heard again or expires after 7 days of silence. On 6 December 2026, 47 of 60 parked aircraft sampled had none.
- Cloudflare hibernates an idle Durable Object after about 10 s, and hibernation discards memory. Each tick leaves about 10 s idle, so `Hub` keeps a 75 s timer pending. A pending timer makes it non-hibernateable, and those are evicted after 70 to 140 s of inactivity, which spans the gap between ticks. Cloudflare documents both figures as current behaviour, not as guarantees.
- `/v1/aircraft` keeps a served fix for 180 s, which bridges OpenSky's 2-minute cycle with an account. Without an account OpenSky polls every 15 minutes, so an aircraft that only OpenSky sees appears for 3 minutes after each poll and is then missing until the next one.
- adsb.fi aims only at aircraft that some feed already reported, at seeds, and at viewed cells. It does not find traffic elsewhere that OpenSky misses. Where adsb.fi hears nothing, only OpenSky reports, 2 to 15 minutes apart.
- A view's weight does not depend on who sent it. A client that refreshes every 10 s would give its cells a view factor near 76, so the factor is capped at 8. A watched place then gets at most 3 times the polls, whether one person or a thousand watch it. Counting distinct viewers needs the per-install session that app-only access would add.
- adsb.fi's 22 calls a tick for watched places keep about 4 separate places within 10 s, since each is due about 5 times a tick. People who watch the same area share calls. With more separate places, each is served in turn, so each waits longer. A client that requests many places can take all 22 calls, but never more, so demand keeps the other half. With 2 places watched, the rest of the world's median fix age rose about 4 s. With 5 or more, demand gets half of adsb.fi's calls. `view_every` in `src/feeds.rs` sets the share.
- A watched place gets its calls even when demand already keeps it fresh, as it did New York. Skipping a place while its served fixes are young would leave more calls to demand.
- A tick takes about 50 s, mostly adsb.fi's 44 calls. If a round runs past a minute, the next cron tick gets a `409` and is skipped.
- A parked aircraft that leaves where no feed sees it keeps an open stay, and `/v2/point` lists it as parked there, for up to 7 days. The stay closes at the first fix that arrives afterwards, which can be days later and far away, or expires. An aircraft that really stands silent for over 7 days drops off the parked list until it is heard again.
- The reported fields of each fix are held in memory, about 84 bytes a fix and up to five fixes an aircraft. That is an estimate from the field sizes, about 8 MB for 23,000 aircraft, and it has not been measured in the Worker.
- `/v1/emergencies` trusts the squawk and status the feeds relay. It does not filter test codes on the ground or a code received garbled.
- The error model's age terms are guesses. Two old fixes that dead-reckon the same old track can agree with each other and outvote a fresh one. Polling the followers' circles right after adsb.fi's avoids the case where it was common.
- `segments.points` is a few hundred bytes of JSON. SQLite suggests rowid tables for rows that large, but a `WITHOUT ROWID` table writes one row per upsert instead of two.
