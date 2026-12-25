# skytrace

Live aircraft on a map: a Rust backend that fuses four community feeds, an Android app, and a web app.

## Web app

The web app is a static site (Vite, TypeScript, MapLibre GL) that reads the Skytrace backend straight from the browser. There is no server of its own.

```bash
npm ci
npm run dev        # http://127.0.0.1:5173, reading the default backend
```

It reads `https://skytrace.skylog.lat` unless told otherwise:

- At build time, set `VITE_SKYTRACE_API`, for example `VITE_SKYTRACE_API=http://127.0.0.1:8789 npm run build`.
- For one page load, add `?api=`, for example `http://127.0.0.1:5173/?api=http://127.0.0.1:8789`. Only an http or https URL is taken. A built site takes it only for a backend on the same machine: `localhost`, a loopback address, or a name under `.localhost` or `.test`. The app sends the backend the map's centre every few seconds, so a link must not be able to point it at someone else's server. `npm run dev` takes any.

`npm run build` writes the site to `dist/`. Its URLs are relative, so it can be served from any path. This repo does not deploy it.

### What it does

- **Live map.** Aircraft are drawn by kind (wide-body, narrow-body, regional, business jet, turboprop, light, helicopter, glider, balloon) from the type code or, without one, the ADS-B emitter category. They are coloured by altitude, turned to their track, and moved along it between replies. A position over 30 s old is faded. Parked aircraft are grey. Zoomed out, aircraft on the ground and aircraft in a crowd become dots.
- **Aircraft panel.** Callsign, registration, type, altitude, speed, heading, the track flown since take-off coloured by altitude, take-off time and time flying, an altitude and speed profile, and "parked since" for a parked aircraft. The vertical rate is shown when a row carries one; otherwise it is worked out from the last two points of the track and marked "est.".
- **Search.** Flights, registrations, hex codes and airports, with the keyboard or a pointer. `/` focuses the box.
- **Airports.** Click one for the aircraft on the ground there and those likely arriving and departing. The backend has no schedules, so this is read from position, height and heading, and the panel says so.
- **Controls.** Dark, light and satellite maps, my location, filters by kind and altitude band, a legend, and a list of the aircraft in view for people who do not use a pointer.
- **Links.** The address holds the map position and what is open, such as `#11.00/41.3000/2.0800/ac/3420cc` or `.../apt/LEBL`, so a link reopens the same view.
- **Install.** A manifest and a service worker make it installable. The worker keeps the page, its scripts, the icons and the airport list, and nothing else served from the same origin. It never stores aircraft data or map tiles. Each build has its own cache, and the one before is deleted when the new worker takes over.

### How it asks the backend

A view that fits in a 250 nm circle asks `/v2/point/{lat}/{lon}/{nm}` every 5 s, which also lists parked aircraft. A wider view asks `/v1/aircraft?bbox=` every 30 s, without parked aircraft: that reply can hold thousands of aircraft, and the backend refreshes most of the world once a minute. A new place is asked for 350 ms after the map stops moving. After an error the wait doubles from 3 s up to 60 s, and `Retry-After` is honoured: until the time it names, moving the map asks for nothing, and neither do the once-a-minute track and the lookup of the selected aircraft. Nothing is asked while the tab is hidden. Selecting an aircraft reads `/v1/aircraft/{icao}/history` once a minute.

Search uses `/v1/search`. A backend without that route answers 404; the app then asks `/v2/callsign`, `/v2/reg` and `/v2/hex`, which find only a whole callsign, registration or address of an aircraft flying now, and it says so under the results.

### Weather is left out

The airport panel links to the METAR page on aviationweather.gov but does not show the report. Its data API sends no `Access-Control-Allow-Origin` header (checked on 24 December 2026), so a browser on another site cannot read it, and this app has no server to fetch it through.

### Checks

```bash
npm run check      # typecheck, unit tests, build, then the browser test
```

- `npm test` runs the unit tests in `test/` with Node's own runner. The logic (parsing, dead reckoning, the latest flight, airport lists, search ranking, links, backoff) lives in plain TypeScript modules without the DOM.
- `npm run smoke` drives the built app in headless Chromium (`npx playwright install chromium` first). It answers the backend, the map styles and the tiles itself, so it never calls the live backend or the feeds. It prints first-load milliseconds and frames per second with 10,000 simulated aircraft.
- `http://127.0.0.1:5173/?synthetic=10000` draws simulated aircraft for performance checks. No backend is called.
- `npm run airports` rebuilds `public/airports.json` from the OurAirports CSV. `npm run icons` renders the app icons from `public/icon.svg`.

The old proxy Worker in `worker/` is gone. It fanned out to adsb.lol for `/api/planes`, which the backend now does better, with four feeds, parked aircraft and history.

## Android

`apps/android` is the native map. Build and icon credits are in `apps/android/README.md`.

## Backend

`backend/` is a Rust Worker that polls OpenSky, adsb.fi, adsb.lol, and, when its key is set, FlyItalyADSB each minute. It aims each regional call where the served positions are stalest, serves one fused fix per aircraft, and records where aircraft park and where they flew. How to run it, its endpoints, and its cost estimates are in `backend/README.md`. The web app and the Android app both read it.

## Data and licences

The code is MIT. The data is not, and it is not all licensed the same way.

- **adsb.lol** feeds the backend. The API and the data it publishes are ODbL. If you build a derived database from it, that database stays share-alike. Ask them before production use; an API key may be required later.
- **adsb.fi** feeds most of the backend's regional calls. Its open data API is for personal, non-commercial use only, at 1 request per second.
- **FlyItalyADSB** feeds the backend when `FLYITALY_API_KEY` is set. Commercial use is allowed on every plan, the Free plan included. The data is CC BY-SA 4.0, and the app must show "Flight data: FlyItalyADSB (flyitalyadsb.com), CC BY-SA 4.0", with a link, wherever users see it.
- **OpenSky Network** gives the backend a world snapshot every 2 to 15 minutes. Read OpenSky's terms of use before any commercial use.
- **OurAirports** supplies the large and medium airports. The dataset is public domain, with no warranty.
- The dark and light basemaps are **OpenFreeMap** styles. Its public instance is free without limits, and asks for the credit "OpenFreeMap © OpenMapTiles Data from OpenStreetMap". That credit and the feed credits stay visible under the map, and "All credits" lists every source with its licence.
- **Satellite imagery (Android and web)** is EOxCloudless 2025 (Sentinel-2 cloudless) from EOX, licensed **CC BY-NC-SA 4.0: non-commercial use only**. The app shows EOX's required attribution while satellite is on. A paid or freemium tier would need a different imagery source or a commercial EOX licence.
- **Routes (Android)** come from VRS standing data (CC0), bundled as a snapshot and refreshed from GitHub.

The web app's aircraft symbols were drawn for Skytrace (`src/shapes.ts`) and are MIT like the code.
