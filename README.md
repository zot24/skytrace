# skytrace

Live aircraft on a map: a Rust backend that fuses four community feeds, an Android app, and a web app.

## Web app

The web app is a static site (Vite, TypeScript, MapLibre GL) that reads the Skytrace backend straight from the browser. There is no server of its own.

```bash
npm ci
npm run dev        # http://127.0.0.1:5173, reading the default backend
```

It reads `https://skytrace.skylog.lat` unless told otherwise:

- At build time, set `VITE_SKYTRACE_API`, for example `VITE_SKYTRACE_API=http://127.0.0.1:8789 npm run build`. The value `self` means the origin the page is served from. The backend's own build sets it, so the site a backend serves reads that backend, whatever its host.
- For one page load, add `?api=`, for example `http://127.0.0.1:5173/?api=http://127.0.0.1:8789`. Only an http or https URL is taken. A built site takes it only for a backend on the same machine: `localhost`, a loopback address, or a name under `.localhost` or `.test`. The app sends the backend the map's centre every few seconds, so a link must not be able to point it at someone else's server. `npm run dev` takes any.

`npm run build` writes the site to `dist/`. Its URLs are relative, so it can be served from any path. This repo does not deploy it.

### What it does

- **Live map.** Aircraft are drawn by kind (wide-body, narrow-body, regional, business jet, turboprop, light, helicopter, glider, balloon) from the type code or, without one, the ADS-B emitter category. They are coloured by altitude, turned to their track, and moved along it between replies. A position over 30 s old is faded. Parked aircraft are grey. Zoomed out, aircraft on the ground and aircraft in a crowd become dots. A favourite never does, and carries a gold star.
- **Aircraft panel.** Callsign, registration, type, altitude, speed, heading, the track flown since take-off coloured by altitude, an altitude and speed profile, and "parked since" for a parked aircraft. The airports and the take-off time come from the backend's own flight when it has one; otherwise the times are read from the track. The vertical rate, the squawk and a declared emergency are shown when the row carries them. Only without a reported rate is one worked out from the last two points of the track, and marked "est.".
- **Recent flights and replay.** The panel lists the aircraft's last flights. Picking one draws that flight alone, with its two airports, times, distance and profile, and replays it: play and pause, a scrubber, three speeds, and a ghost aircraft on the map labelled with the time, altitude and speed at that moment. Between two recorded fixes the ghost moves in a straight line. Across a silence of over 10 minutes it says "not heard here".
- **Playback.** The clock button opens the map as it was at a past moment: a date and a time in the reader's own time zone, or an hour, a day or a week ago. A bar shows the time large, with play and pause, a scrubber over that day, the day before and after, and four speeds, 1×, 15×, 60× and 240×. While it is open the map has an amber frame, the status line counts the aircraft of that moment, and nothing live is asked for or shown: no emergencies, no statistics, no counts at airports. Clicking an aircraft shows its height, speed and heading then, its track, and leads to its flight. An aircraft nobody heard for over 10 minutes is not drawn. A wide view shows one aircraft in 2, 4, 8 or 16 and says so. "Back to live" ends it. See [Playback in the backend's README](backend/README.md#playback).
- **Flight numbers.** A callsign or flight number such as `BA117` lists the flights heard under it over the last 30 days, grouped by day. It is offered in the search box, on the aircraft panel and on a flight.
- **Search.** Flights, registrations, hex codes and airports, with the keyboard or a pointer. `/` focuses the box.
- **Airports.** Click one for its board: the flights heard landing and leaving in the last 12 hours and the aircraft on the ground, as the backend recorded them. The backend has no schedules and cannot say where a flight in the air is going, so "likely on approach" is read from position, height and heading, and the panel says so.
- **What usually leaves and arrives.** An airport also lists flight numbers that usually leave or arrive in the next 4 hours and were not heard leaving, as "Usually leaves" and "Usually arrives". The backend learns the times from the flights it heard on the days before. It is habit and not a schedule, and the panel says so on every list: about when, within how many minutes, and on how many of the last days. The statistics say how many of the flights listed did leave within the time given.
- **Landings nobody heard.** Some airports are heard in the air and not on the ground. The backend then infers the landing from the last fixes, and the apps say so: an arrival reads "landing not heard: inferred from its approach", the ground tab lists such aircraft apart as "last seen landing here, not heard on the ground" with an outline icon of their kind, and the map draws a hollow ring with their count at the airport. Counts keep measured and inferred apart. A parked aircraft that has been silent for a day or more says "not heard for 12 days", up to the 30 days the backend keeps it. See [the backend's README](backend/README.md#landings-nobody-heard).
- **Emergencies and statistics.** A mark appears on the map while any aircraft squawks 7500, 7600 or 7700 or sends an emergency status, and opens the list. The statistics view shows aircraft tracked now, flights today, each feed's health and the busiest airports of the last hour. Under the expected destinations it says how often they were right, as the backend measured it on the flights it heard land: "Destination predicted for 82% of 5,020 flights heard to land in the last 7 days, right for 83% of those · arrival time within 10 min for 61%, half an hour out".
- **Favourites.** The star at the top right of an aircraft's, an airport's or a flight number's panel keeps it, up to 50 in all. The star in the map controls opens the list: what each is doing now, a click to open it, and removal with undo. They stay in this browser, as there are no accounts, and the list says so. See [Favourites and alerts](#favourites-and-alerts).
- **Controls.** Dark, light and satellite maps, my location, filters by kind and altitude band, a legend, and a list of the aircraft in view for people who do not use a pointer.
- **Links.** The address holds the map position and what is open, so a link reopens the same view. See [Links](#links).
- **Install.** A manifest and a service worker make it installable. The worker keeps the page, its scripts, the icons and the airport list, and nothing else served from the same origin. It never stores aircraft data or map tiles. Each build has its own cache, and the one before is deleted when the new worker takes over.

### How it asks the backend

A view that fits in a 250 nm circle asks `/v2/point/{lat}/{lon}/{nm}` every 5 s, which also lists parked aircraft. A wider view asks `/v1/aircraft?bbox=` every 30 s, without parked aircraft: that reply can hold thousands of aircraft, and the backend refreshes most of the world once a minute. A new place is asked for 350 ms after the map stops moving. After an error the wait doubles from 3 s up to 60 s, and `Retry-After` is honoured: until the time it names, moving the map asks for nothing, and neither do the once-a-minute track and the lookup of the selected aircraft. Nothing is asked while the tab is hidden, but for [favourite alerts](#favourites-and-alerts). Selecting an aircraft reads `/v1/aircraft/{icao}/history` once a minute.

Search uses `/v1/search` and nothing else. A backend from before that route answers 404, and the box then finds airports only.

The page asks no ADS-B feed for anything. Besides the backend it contacts `tiles.openfreemap.org` for the dark and light maps and the label fonts, `tiles.maps.eox.at` for satellite imagery, and its own origin for the page and the airport list. An airport's weather is read from the backend's `/v1/airports/{code}/weather`, which fetches and keeps the METAR, so the page asks `aviationweather.gov` for nothing. The credit under the report links there and opens in a new tab, as the credits link to the feeds' sites. A feed's host is never taken as the backend, from `?api=`, from `VITE_SKYTRACE_API` or under `npm run dev`.

The flight routes are read only for what is open. `archive=1` asks for the flights of [adsb.lol's archive](backend/README.md#flights-from-adsblols-archive) too, which the app marks "adsb.lol archive" and shows with the notice its licence asks for. "Show earlier flights" under either list asks for the page before with `before_ms`, 20 flights of an aircraft or 40 of a flight number at a time, while the backend says there is one:

| Route | When | What a 404 does |
|---|---|---|
| `/v1/emergencies` | at start, then once a minute | the mark and the list are never shown, and it is not asked again |
| `/v1/aircraft/{icao}/flights?limit=8&archive=1` | when an aircraft is selected, then every 5 minutes | "Recent flights" is hidden, the panel's times are read from the track, and it is not asked again |
| `/v1/flights/{id}` | when a flight is opened, then once a minute while it is in the air | the panel closes and says the flight is not on the server |
| `/v1/callsign/{callsign}/flights?limit=40&archive=1` | when a flight number is opened | the panel closes, and flight numbers are no longer offered |
| `/v1/airports/{code}/board?limit=50` | when an airport is opened, then once a minute | that airport shows the lists read from positions, as before. It is not asked at all once `/v1/emergencies` has answered 404 |
| `/v1/stats` | when the statistics are opened, then once a minute | the panel closes and the button is hidden |
| `/v1/playback` | at start, then every 5 minutes while the past is played | the playback button is not shown |
| `/v1/playback/{from_ms}?bbox=` | in a playback: the quarter of an hour on the map, and the next one to three while it plays | the map is empty for that quarter of an hour |

The backend deployed today is older than these routes, so each of them answers 404 there. The statistics button and the flight number entries are shown only once one of the routes has answered, so on that backend they never appear. A reply that is not the expected JSON counts as a 404.

### Links

The whole state of a link is in the URL fragment. Nothing in it is sent to any server by the page load.

```
#[{zoom}/{lat}/{lon}][/at/{time}][/{what}]
```

Every part is optional, and the position always comes first. `{zoom}` is 0 to 22, `{lat}` is -90 to 90 and `{lon}` is -180 to 180, as decimal numbers. The app writes them with 2 and 4 decimals. `{time}` is the moment the map is played back at, in UTC, such as `2026-12-17T14:05Z` or `2026-12-17T14:05:30Z`; without it the map is live. `{what}` is one of:

| `{what}` | Opens | Value |
|---|---|---|
| `ac/{hex}` | an aircraft | its ICAO 24-bit address, 6 hex digits, with a leading `~` for a non-ICAO address |
| `flight/{id}` | one flight with its replay | the backend's flight id, `{hex}-{first_seen_ms}`, such as `4ca6fb-1800000000000` |
| `apt/{code}` | an airport | its ICAO code, or OurAirports' ident, as in `public/airports.json`. An IATA code is taken too |
| `cs/{callsign}` | the flights under a callsign or flight number | 2 to 8 letters and digits, such as `RYR922` or `BA117` |
| `stats` | the statistics | none |
| `alerts` | the aircraft declaring an emergency | none |

```
https://example.org/#11.00/41.3000/2.0800/ac/3420cc
https://example.org/#/ac/3420cc
https://example.org/#5.20/46.5000/1.0000/flight/4ca6fb-1800000000000
https://example.org/#/flight/4ca6fb-1800000000000
https://example.org/#10.00/41.2971/2.0785/apt/LEBL
https://example.org/#/cs/BA117
https://example.org/#/stats
https://example.org/#3.50/47.0000/8.0000/alerts
https://example.org/#5.00/50.0000/8.0000/at/2026-12-17T14:05Z
https://example.org/#/at/2026-12-17T14:05Z/ac/4ca7b5
```

- Case does not matter on the way in. The app writes hex digits in lower case and airport codes and callsigns in upper case.
- Everything but letters and digits is dropped from a callsign, so `cs/ba%20117` opens `BA117`.
- The slash after `#` is optional: `#ac/3420cc` and `#/ac/3420cc` are the same link.
- The list of favourites is not part of a link: it is this browser's own.
- With a position, the map opens there and stays there. Without one, the map moves to what the link names: to the aircraft, to the airport, or to show the whole track of a flight. A callsign, the statistics and the emergencies do not move the map.
- A moment opens the map as it was then, stopped. After it only an aircraft, as it was at that moment, and a flight are opened. A moment nothing is recorded of opens at the nearest one that is, and the page says so. One that is no time, such as the 30th of February, is dropped with everything after it: what it names was not of now.
- One thing is open at a time. Only the first `{what}` is read, and anything after it is ignored.
- A value that does not fit is ignored, and the map opens alone: at the position when the link has a valid one, otherwise at the start view. A position out of range is dropped with everything after it.
- A link to an aircraft that is not heard now and not parked, to a flight the backend no longer keeps, or to something the backend has no route for, opens the map and says so in a message.

The app keeps the address current as the map moves and as things open and close, with `history.replaceState`, so it adds no history entries. "Copy link" on a panel copies it. `src/link.ts` parses and writes the fragment, and `test/basics.test.ts` holds the cases above.

### Favourites and alerts

`localStorage` holds the favourites under `skytrace.favourites`:

```json
{ "v": 1, "alerts": false, "stars": [{ "kind": "aircraft", "id": "3420cc", "name": "EC-IZR", "at": 1798662202674 }] }
```

`kind` is `aircraft`, `flight` or `airport`, and `id` an address, a callsign or an ICAO code. A damaged entry is left out and the others are kept. Damaged data, or a version the page does not know, reads as an empty list and is overwritten by the next change. Tabs of one browser keep one list. Where storage is blocked or full, the favourites last until the page is closed, and the list says so. An aircraft with an address that is not a 24-bit one (`~2a91c3`) has no star: the backend's lookup skips it.

Favourites are sent nowhere but in the paths of these requests, and only while the list is open or alerts are on:

| Request | When |
|---|---|
| `/v2/hex/{address,address,…}`, all starred aircraft in one | once a minute. In a hidden tab every 3 minutes, only with alerts on and notifications allowed, and from one tab only |
| `/v1/aircraft/{icao}/flights?limit=3`, `/v1/callsign/{callsign}/flights?limit=1`, `/v1/airports/{code}/board?limit=1` | only while the list is open, one after the other, each at most every 5 minutes. No route answers these for several at once: they say where a flying aircraft is going, when a silent one was last heard, and what a flight number and an airport are doing |
| `/v1/aircraft/{icao}/flights?limit=3` | with alerts on, when an aircraft's row changed between flying and on the ground, or it is heard again after 10 minutes. While its flights do not yet agree with the row it is asked again, after 1 minute at first and every 5 in the end |

With alerts on that is 60 requests an hour beside the 720 of a map in view, and 20 an hour in a hidden tab. An open list adds at most 12 an hour per favourite. The waits after an error and `Retry-After` are those of the map.

Alerts follow the Android app's rules and words. They are off until switched on in the list, and only that click asks the browser for its permission. The page does the checking, so they come while Skytrace is open in a tab and not when it is closed, and a phone or a computer that sleeps pauses them.

- A take-off or landing is told when the aircraft's row changed and its flights bear that out. The first check after switching on, or after starring an aircraft, tells nothing, and neither does the first one after the page was closed for 10 minutes.
- An aircraft that only went silent is never told. When the backend infers its landing, the alert reads "is on the ground … The landing itself was not heard".
- A touch-and-go and an event older than 3 hours are not told. A tab that slept through a whole flight tells its landing.
- Each is told once, whatever the number of tabs. `skytrace.favourites.seen` holds what the last check saw, and is emptied when alerts are switched off.
- Without notifications (none in the browser, not allowed, or a page not opened over https) the alert is a card inside the page that says why.

`src/stars.ts`, `src/starstate.ts` and `src/staralerts.ts` hold the storage, the words and the decision, and `src/favourites.ts` puts them on the page.

### Weather comes through the backend

The airport panel shows the airport's latest METAR: temperature, weather or sky, wind, pressure, dew point and humidity, then the report whole and a credit to the NOAA Aviation Weather Center. The data API of aviationweather.gov sends no `Access-Control-Allow-Origin` header (checked on 24 December 2026), so a browser on another site cannot read it. The backend fetches it instead, decodes it and keeps it for every client: see "Airport weather" in `backend/README.md`. A report is asked for when an airport is opened and again after ten minutes. An airport whose station files none, and a backend from before the route, show no weather block.

### Checks

```bash
npm run check      # typecheck, unit tests, build, then the browser test
```

- `npm test` runs the unit tests in `test/` with Node's own runner. The logic (parsing, dead reckoning, the latest flight, flight legs, replay interpolation, airport lists, search ranking, links, backoff) lives in plain TypeScript modules without the DOM. `test/contract.test.ts` runs the parsers on the replies in `contract/fixtures`, which the backend's own test writes.
- `npm run smoke` drives the built app in headless Chromium (`npx playwright install chromium` first). It answers the backend, the map styles and the tiles itself, so it never calls the live backend or the feeds. It pretends to be two backends, one without the flight routes and one with them. It prints first-load milliseconds and frames per second with 10,000 simulated aircraft. CI runs it on every change of the web app and keeps the screenshots of a failed run. `SKYTRACE_SMOKE_PORT` moves it off port 4173, and `SKYTRACE_SMOKE_SHOTS` names the folder for its screenshots.
- `http://127.0.0.1:5173/?synthetic=10000` draws simulated aircraft for performance checks. No backend is called.
- `npm run airports` rebuilds `public/airports.json` from the OurAirports CSV. `npm run icons` renders the app icons from `public/icon.svg`.

The old proxy Worker in `worker/` is gone. It fanned out to adsb.lol for `/api/planes`, which the backend now does better, with four feeds, parked aircraft and history.

## Android

`apps/android` is the native map. Build and icon credits are in `apps/android/README.md`.

## Backend

`backend/` is a Rust Worker that polls OpenSky, adsb.fi, adsb.lol, and, when its key is set, FlyItalyADSB each minute. It aims each regional call where the served positions are stalest, serves one fused fix per aircraft, and records where aircraft park and where they flew. How to run it, its endpoints, and its cost estimates are in `backend/README.md`. The web app and the Android app both read it, and neither reads a feed: every aircraft position and fact reaches them through the backend.

## Data and licences

The code is MIT. The data is not, and it is not all licensed the same way.

- **adsb.lol** feeds the backend. The API and the data it publishes are ODbL. If you build a derived database from it, that database stays share-alike. Ask them before production use; an API key may be required later.
- **adsb.fi** feeds most of the backend's regional calls. Its open data API is for personal, non-commercial use only, at 1 request per second.
- **FlyItalyADSB** feeds the backend when `FLYITALY_API_KEY` is set. Commercial use is allowed on every plan, the Free plan included. The data is CC BY-SA 4.0, and the app must show "Flight data: FlyItalyADSB (flyitalyadsb.com), CC BY-SA 4.0", with a link, wherever users see it.
- **OpenSky Network** gives the backend a world snapshot every 2 to 15 minutes. Read OpenSky's terms of use before any commercial use.
- **OurAirports** supplies the large and medium airports. The dataset is public domain, with no warranty.
- The dark and light basemaps are **OpenFreeMap** styles. Its public instance is free without limits, and asks for the credit "OpenFreeMap © OpenMapTiles Data from OpenStreetMap". That credit and the feed credits stay visible under the map, and "All credits" lists every source with its licence.
- **Satellite imagery (Android and web)** is EOxCloudless 2025 (Sentinel-2 cloudless) from EOX, licensed **CC BY-NC-SA 4.0: non-commercial use only**. The app shows EOX's required attribution while satellite is on. A paid or freemium tier would need a different imagery source or a commercial EOX licence.
- **Published routes** come from VRS standing data (CC0). The backend bundles a snapshot (`backend/data/vrs-routes.txt.gz`, rebuilt by `backend/scripts/update-vrs-routes.sh`) and serves it in `/v1/routes/{callsign}`. Neither app holds a copy or downloads one.

The web app's aircraft symbols were drawn for Skytrace (`src/shapes.ts`) and are MIT like the code.
