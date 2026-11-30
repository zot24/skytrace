# skytrace

Every live plane in the world, moving smoothly on a dark vector map.

## Run

```bash
npm i
npm run dev
```

That starts Vite at http://127.0.0.1:5173 and the API worker with `wrangler dev` on port 8787. Vite proxies `/api` to the worker. This repo does not deploy anything.

`http://127.0.0.1:5173/?synthetic=10000` draws 10,000 simulated aircraft in the browser for performance checks. No feed is called.

```bash
npm run check
```

Typechecks, builds, and runs a headless Playwright smoke test (synthetic traffic, a plane click, and a JFK search). It prints first-load milliseconds and fps measured over 5 seconds.

`npm run airports` rebuilds `public/airports.json` from the OurAirports CSV.

## Android

`apps/android` is the native map. Build and icon credits are in `apps/android/README.md`.

## Backend

`backend/` is a Rust Worker that polls OpenSky, adsb.fi, adsb.lol, and, when its key is set, FlyItalyADSB each minute. It aims each regional call where the served positions are stalest, serves one fused fix per aircraft, and records where aircraft park and where they flew. How to run it, its endpoints, and its cost estimates are in `backend/README.md`. It is not wired to the map yet.

## Data and licences

The code is MIT. The data is not, and it is not all licensed the same way.

- **adsb.lol** is the primary feed. The API and the data it publishes are ODbL. If you build a derived database from it, that database stays share-alike. There is no world snapshot (`/v2/all` is gone). `/api/planes` walks `https://api.adsb.lol/v2/point/{lat}/{lon}/250` — 250 nautical miles is the maximum radius — a few tiles per refresh, and keeps a short-lived tile cache. Upstream answers 429 if you request faster than that. Ask them before production use; an API key may be required later.
- **adsb.fi** feeds most of the backend's regional calls. Its open data API is for personal, non-commercial use only, at 1 request per second.
- **FlyItalyADSB** feeds the backend when `FLYITALY_API_KEY` is set. Commercial use is allowed on every plan, the Free plan included. The data is CC BY-SA 4.0, and the app must show "Flight data: FlyItalyADSB (flyitalyadsb.com), CC BY-SA 4.0", with a link, wherever users see it.
- **OpenSky Network** gives the backend a world snapshot every 2 to 15 minutes. Read OpenSky's terms of use before any commercial use.
- **OurAirports** supplies the large and medium airports. The dataset is public domain, with no warranty.
- The basemap is **OpenFreeMap**’s dark style, © **OpenStreetMap** contributors. Those credits, plus the feed credits, stay visible in the map.
- **Satellite imagery (Android)** is EOxCloudless 2025 (Sentinel-2 cloudless) from EOX, licensed **CC BY-NC-SA 4.0: non-commercial use only**. The app shows EOX's required attribution while satellite is on. A paid or freemium tier would need a different imagery source or a commercial EOX licence.
- **Routes (Android)** come from VRS standing data (CC0), bundled as a snapshot and refreshed from GitHub.

`/api/planes` is cached for about 5 seconds with the Cache API. The browser dead-reckons between those updates from ground speed and heading.
