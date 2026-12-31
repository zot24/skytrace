# skytrace for Android

Jetpack Compose map of the Skytrace backend, the same one the web app reads.

## What it talks to

Every aircraft position and every fact about an aircraft or a flight comes from the Skytrace backend. The app never asks an ADS-B feed for anything: polling the feeds, caching their replies and everything worked out from them happen in the backend. The hosts the app contacts are:

| Host | For what |
|---|---|
| the Skytrace backend, `https://skytrace.skylog.lat` unless another backend's address is saved | aircraft, search, tracks, flights, boards, published routes, emergencies, statistics, and the weather report of an open airport and of the widget's airports |
| `tiles.openfreemap.org` | the dark and terrain map styles, their tiles and the label fonts |
| `tiles.maps.eox.at` | satellite imagery |
| `s3.amazonaws.com/elevation-tiles-prod` | the terrain style's hillshade |
| `api.planespotters.net` and the image host it names | the open aircraft's photo, once its sheet is expanded |
| `api.rainviewer.com` and the tile host it names | the weather radar, while the layer is on |

The credits sheet links to the feeds' sites and licences. Those open in the browser; the app asks them for nothing.

The address in About is a Skytrace backend's, for someone who hosts their own, and for tests. It is saved only when that server answers `/health` as a backend does: `ok` as a boolean, `now_ms`, and the counts `tracked` and `live`. The host of an ADS-B feed (adsb.lol, adsb.fi, adsb.one, ADS-B Exchange, airplanes.live, FlyItalyADSB, OpenSky) is refused without a request, and About says why. A phone that saved `https://api.adsb.lol` under an earlier release uses `https://skytrace.skylog.lat` from this one on, and About says so. An earlier release saved whatever was typed, so any other address it left behind is asked its `/health` once, at the first start, and the answer is kept. A backend is used from then on. A server that is not one is asked nothing more, at that start or later: the app uses `https://skytrace.skylog.lat` and About says so. If nothing answers, the app uses the default and asks that one request again at the next start. The widget and the alert check use a saved address only once it has passed. An area reply without the backend's `airports` key is not a backend's, and nothing of it is drawn.

## Build

Use JDK 21, Android platform 35, and build-tools 35.0.0.

```bash
export JAVA_HOME=/path/to/jdk-21
export ANDROID_HOME=/path/to/android-sdk
cd apps/android
./gradlew assembleDebug testDebugUnitTest
```

The debug APK is `app/build/outputs/apk/debug/app-debug.apk`.

The app talks to the Skytrace backend (`https://skytrace.skylog.lat/v2/point/{lat}/{lon}/{nm}` around the view, about every 5 s, backing off on errors and honouring `Retry-After`). It also asks at once when the map settles somewhere new (more than 15% of the area it would ask for was not in the last request), when a search or the location button moves the camera, and when the refresh button is tapped. Those early requests keep 1 s apart, wait out the backoff while the server is failing, and reach a failing server at most every 5 s from the refresh button. The backend only starts watching a place when someone asks for it, so a first reply that is empty, or whose flying aircraft have a median position age over 15 s, is asked again after 2 s and 3 s. Parked aircraft are left out of that median: their positions can be hours old and still right. The backend's `/v2` routes keep the row format of readsb, which is why the reply looks like a feed's; see [What it talks to](#what-it-talks-to). Tap the credit line to open About and change the backend's address. Cleartext HTTP is allowed only for `10.0.2.2`, `localhost`, and `127.0.0.1`.

The location button asks for coarse location on its first tap. It takes one fix from Android's `LocationManager`, centres the map there and marks it with a dot. Nothing listens afterwards, the fix is kept in memory only, and it reaches the network only as the centre of the usual area request.

Airport search reads `public/airports.json`. The Gradle build copies that file into the app assets.

Aircraft search asks the Skytrace backend's `/v1/search` once the box has been still for 250 ms. It finds an aircraft anywhere the backend holds it, flying, parked, or no longer heard, by callsign, registration, or hex, ignoring case, spaces, and hyphens. A flight number with the airline's IATA code, such as `FR 1234`, finds the ICAO callsign `RYR1234`. An aircraft last seen landing at an airport and not heard on its ground, which the reply lists apart in `inferred`, has a row that says so, "last seen landing at LPA 1 h 30 min ago, not heard on the ground", and a tap replays the flight that came down. It is never put on the map as an aircraft, since nothing measured where it is; when the flight's track is gone, the airport opens instead. The aircraft heard, those at an estimated position and those landed unheard are one list with the best match first, in the order `backend/README.md` gives. The list shows up to 8 aircraft from the backend, then aircraft in view that only the phone matches, such as by type, then favourites this phone saw, and says how many more the backend matched. Picking an aircraft selects it and moves the map there. A parked aircraft rests at its stand, and one no feed has heard for over a minute rests at its last fix until something else is selected. When a flight number matches nothing, the list says no aircraft is transmitting that callsign right now. If at least a fifth of the airline's callsigns on the air end in letters, such as `RYR10KN`, it says how many, since such a callsign differs from the ticket's flight number. The backend counts them as it searches. A type such as 737 filters the map instead. When the search fails, or the backend is one from before `/v1/search`, the list holds only what the phone already has: the aircraft in view and the favourites it saw.

Favourites for airports and aircraft stay on the device in DataStore. There is no account.

Share, on the flight sheet, sends the flight in plain words and a link to the web app, such as `https://skytrace.skylog.lat/#7.00/51.2346/-0.1234/ac/4ca7b5`: the zoom, the aircraft's position, and its address, in the scheme of the web app's `src/link.ts`. Anyone can open it in a browser. The app opens such links too, `ac/{hex}` and `apt/{code}` as the web app does and `flight/{id}` as the aircraft that flew it; the map position in the link is not used, except with `at/{time}`, which opens the map at that past moment and place, with the aircraft or the flight the link names. A linked aircraft is asked for by its address, `/v2/hex/{hex}`. An aircraft that landed where no receiver hears the ground is in that reply's `inferred` with the flight that came down: the link opens the replay of that flight, or of the one a `flight/{id}` link names, and the replay says "Last seen landing at LPA, not heard on the ground". When the lookup lists nothing, as an older backend's does for one parked for days or landed unheard, the app asks `/v1/search` for the address and then `/v1/aircraft/{hex}/flights`, and opens what it finds or the last flight. A link opened on a cold start is known before there is a map: the camera move waits for the map, which then opens at the linked place. The filter cannot see what follows the `#`, so the app is also handed links to views it lacks: a flight number, the statistics, the emergencies, a bare map position, an airport its list leaves out. It passes those on to the phone's browser, asked for by category so the link does not come straight back. That hand-over was checked on the JVM only, not on a phone. The widget's `skytrace://aircraft/{hex}` and `skytrace://airport/{icao}` links still work.

The https filter in the manifest is a plain one, for `https://skytrace.skylog.lat/` only, not the API paths on the same host. It is not a verified app link, so on Android 12 and later a tapped link goes to the browser unless the phone's owner turns on "Open supported links" for Skytrace in its app settings. Verified links would need three things: `android:autoVerify="true"` on that filter, a release signing key that is kept private (the debug keystore in this repository has a public password, so anyone could sign an app that passes), and `https://skytrace.skylog.lat/.well-known/assetlinks.json` served by the site, naming `com.zot24.skytrace` and that key's SHA-256 fingerprint.

Eight things use routes that a Skytrace backend from before them lacks. Each is left out, with no error, when the route answers 404.

| What | Route | When it is asked |
|---|---|---|
| Recent flights in the expanded flight sheet, the take-off line, and whether the route shown is scheduled or observed | `/v1/aircraft/{icao}/flights` | every minute while an aircraft is open |
| "Past flights of EIN154" in the expanded flight sheet: the legs flown under the open aircraft's callsign in the last 30 days, by any aircraft, each replayable | `/v1/callsign/{callsign}/flights` | once per callsign, when the sheet is expanded |
| Replay of one flight: its track on the map, a scrubber, play, pause and speed | `/v1/flights/{id}` | once, on a tap on a recent flight |
| The airport sheet's Departures, Arrivals and Ground, with times | `/v1/airports/{icao}/board` | every minute while an airport is open |
| The mark beside Layers while an aircraft declares an emergency, and its list | `/v1/emergencies` | every minute while the app is open |
| The statistics card in About, with the line on how often the expected destinations and arrival times were right | `/v1/stats` | once each time About is opened |
| The map at a past moment: see [Playback](#playback) | `/v1/playback`, `/v1/playback/{from_ms}?bbox=` | the first every 10 minutes while the app is open; the second for each quarter of an hour played |
| The published route of a flight number, for the route card and a favourite's last sighting | `/v1/routes/{callsign}` | once per callsign, then from memory for 6 hours |

The area reply carries `airports`: for each airport in the area, how many aircraft are parked and how many are moving on its ground, counted over every aircraft the backend holds. Below zoom 11, where an airport's ground is one marker, the marker shows that count and sits on the airport, and the header's ground count adds the airports in view. The rows are not counted in its place: a point reply lists only the 200 parked aircraft nearest its centre. Under a type filter the rows are counted, since the backend's count is of every type.

An aircraft that drops out of the replies while on the ground rests where it was last heard. The backend lists the parked aircraft itself, within about 5 minutes of the last signal, so the app's own guess holds for 6 minutes: an aircraft the backend still lists neither live nor parked is taken off the map, because it may have taken off while the app was in the background. The aircraft whose sheet is open is kept, and looked up by its address every 10 s while the area replies do not list it, so its sheet says what the backend holds. On 26 December 2026 AAL94 read "Resting · last signal 16m ago" at JFK under "Took off 00:47 · flying 13 min", while the backend had it at 27,675 ft.

A callsign with no letter and no digit other than 0, such as `00000000` or `@@@@@@@@`, is filler from a transponder with none set, and is read as no callsign in every reply.

A tap opens whatever is drawn nearest the finger: an aircraft, an airport's dot, or a ground marker's badge.

### Expected destinations

A newer backend says where it expects a flight in the air to land, with a landing time. That is a prediction, and the app never shows it as fact: the airport is in gold with "expected" under it, the progress line ends "if it lands at DUB", and the line below says what it rests on, such as "usually flies to DUB · 86% confidence · 12 flights heard", "flown once before to DUB" where the backend marks the flights as too few for a percentage, or "published route, confidence not measured". The sources for the route card win in this order, in `flightRoute`:

1. Airports the backend observed this flight use. A landing somewhere else than planned is shown where it happened.
2. The backend's learned destination, from earlier flights of the same flight number. It replaces the phone's schedule only where the two name different airports. Where they agree the schedule stays and adds "usually flown, 86%".
3. The route VRS standing data publishes for the callsign, as the backend's `/v1/routes/{callsign}` lists it, when it fits what was observed.
4. The published route the backend put on the flight itself, which is the same VRS data, only when the third has none that fits or did not answer.

The app holds no copy of VRS standing data and downloads none. The backend bundles a snapshot, and its reply says the snapshot's date, which the credits sheet shows.

A row of a landing nobody heard, under Arrivals or under Ground's "Last seen landing here", opens that flight's replay, since there is no aircraft to open. Any other row opens its aircraft, or its flight when nobody hears the aircraft now. The replay of a flight from adsb.lol's archive is marked `adsb.lol archive` and carries the ODbL notice.

The sheet's weather says how old the report is, counted while the sheet is open, and credits who published it, as the backend names them. The report is asked for again every 10 minutes while the sheet stays open.

A flight number with stops shows the leg the flight is on, and the line under it names the whole route: "Scheduled route, one leg of ADD → FCO → IAD". Where nobody heard it leave, any leg may be the one: the card shows the ends of the whole route, and the line names every stop, "Scheduled route DFW → BRU → DOH, flown one leg at a time".

### Playback

The clock button above the refresh button opens the map as it was at a past moment. It shows once the backend has answered `/v1/playback` with a period, so against an older backend there is none. A sheet asks for the moment: a date and a time in the phone's own time zone, or an hour, a day or a week ago.

While the past is open the map is drawn by the same path as the live one, `prepareFrame`, from `PastPlayer` instead of the fleet. A gold frame goes round the screen, the header counts the aircraft of that moment, and what is only true now is stopped as well as hidden: the area polls, the favourites' lookups, the emergencies, the radar, the boards. The sheet at the bottom has the time large, play and pause, a scrubber over that day with a line under it where something was recorded, the day before and after, the speeds 1×, 15×, 60× and 240×, Share, and "Back to live". Back does the same.

A tap on an aircraft shows what is known of it at that moment, and its whole flight as a line on the map. "Its flight" opens that flight's replay at the same moment, alone on the map, with the playback waiting under it. The search box finds only aircraft of the moment on the map.

The rules are those of the web app's `src/playback.ts`, and `Past.kt` holds them: one request at a time, each for a quarter of an hour and a box on a grid; nothing asked for while the clock stands in a step it has; no aircraft drawn in a silence of over 10 minutes. When the backend sends a sample, one aircraft in 2 to 16, the header and the sheet say so. The archive's notice is on the first sheet, and with each aircraft that is from it.

## The first draw

The aircraft wait for the backend and for nothing of the base map's:

- The style document of the dark and terrain maps, the JSON that names their layers and tiles, is fetched once and kept in the app's files (`StyleDocs.kt`). Later starts read it there, and fetch it again for the next start when it is over a day old. Until the first one arrives the map is a plain background in the style's colour with the aircraft on it. The document is asked for again after 2 s, 4 s and so on up to every 30 s, and replaces the plain background when it comes.
- Tiles fill in under the aircraft as they arrive.
- Callsigns, airport codes and counts are drawn from sources of their own. MapLibre shows nothing of a source's tile until the fonts of every label in it have arrived, so an aircraft that shared a source with its callsign was not drawn until then.

When another map style is picked, the old one stays, with its aircraft moving, until the new one's document is there. A still of it then covers the new style until that has drawn its tiles, for 3 s at most. The credit line names the style on the screen.

The airport sheet's Arrivals list starts with the flights expected there, soonest first, under "Expected · predictions, not a schedule", each with its basis and a time written "~08:31". A departure still in the air says "expected BCN · 90%". An older backend sends none of this, and nothing is then called expected.

The sheet also lists flight numbers that usually leave or arrive in the next 4 hours and were not heard leaving: "Usually leaves" first under Departures, "Usually arrives" between Expected and Landed under Arrivals. The backend learns them from the flights it heard (see "What usually leaves and arrives" in `backend/README.md`), and the app only words what it returns, in the web app's words (`Usual.kt`): "about 08:05", then "usually to BCN · within 25 min of that time · seen on 4 of the last 5 days". It is habit and not a schedule, and the list says so. One whose time is over reads "not heard leaving, 50 min past its usual time". Six rows are shown, then "Show N more". A row opens nothing: there is no aircraft yet, and the app has no page for a flight number. A departure that was heard says how far it left from its usual time when its habit is tight enough to compare with. About says how many of the flights listed did leave within the time given. An older backend sends none of this, and the sheet is then as it was.

A long step in a track that the backend marks as simplified (`bridged`) is drawn solid in the trail, the replay and the profile, and does not split a flight. Unmarked steps of over 10 minutes stay dashed silences.


Against a backend from before the flight routes the app does what it did before them: the take-off time comes from the backend's track, read on the phone (`FlightTrace.kt`), and the airport lists from live positions near the field.

Favourite alerts, a switch in About that is off by default, notify when a starred aircraft takes off or lands. WorkManager asks `/v1/aircraft/{icao}/flights` for each starred aircraft, 20 at most, about every 15 minutes, the shortest period Android allows, and only with a network connection. An alert is therefore up to 15 minutes late, and Android can hold a check back for hours in Doze or battery saver. The first check of an aircraft says nothing, an event over 3 hours old is dropped, and a flight that takes off and lands between two checks gives one alert, for the landing. The notification permission of Android 13 and later is asked for when the switch is turned on. No work is scheduled while the switch is off or nothing is starred.

## Aircraft icons

Aircraft icons based on Pinhead by Quincy Morgan (CC0 1.0), https://github.com/waysidemapping/pinhead

A known ICAO type code picks the silhouette. A missing or unknown type uses the ADS-B emitter category. The category comes from the row's `category` field. A known type wins over the category.

| Input | Silhouette |
| --- | --- |
| A388, A359, A310, B744, B77W, B789 | Wide body |
| A319, A320, B738 | Narrow body |
| E75L, CRJ9, BCS1 | Regional jet |
| C56X, GLEX | Bizjet |
| AT76, DH8D | Turboprop |
| C172 | Light piston |
| R22, R44 | Helicopter, light |
| H60, emitter category A7 | Helicopter, medium |
| H47 | Helicopter, heavy |
| Emitter category A5 or A4 | Wide body |
| Emitter category A3, or no type and no category | Narrow body |
| Emitter category A2 | Regional jet |
| Emitter category A6 | Bizjet |
| Emitter category A1 | Light piston |

Category A7 is drawn as a medium helicopter. The category does not carry a weight class.

## Motion

Every frame dead-reckons from the last fresh ground speed and track. A new fix eases in over 1 second, so the icon does not jump. A stale payload or HTTP 429 does not refresh that fix and does not remove aircraft. Full opacity lasts 60 seconds from the last fresh fix. The icon then fades over 10 seconds and is removed. A fresh snapshot removes aircraft that are no longer in the feed.

## Screenshots without a device

`ScreenshotTest` draws the real screen on the JVM with Robolectric and Roborazzi, on a 360 x 640 dp phone and, for a few sheets, a 360 x 800 dp one. MapLibre cannot run there, so a plain colour stands where the map would be, one for each map style. `FakeBackend` answers every request from memory with a made-up afternoon around London, in the backend's own reply formats, so the tests never touch the network.

```sh
./gradlew recordRoborazziDebug --tests '*ScreenshotTest*'
```

This writes 65 PNGs, about 6 MB, to `app/build/screenshots`. They are not committed: they show clock times, so they differ from one run to the next, and they would nearly double the repository. A plain `./gradlew testDebugUnitTest` runs the same steps without writing images, and still checks that the header and the bottom sheet never overlap, that a swipe down folds the expanded flight sheet before it hides it, that an ADS-B feed's address is refused and one that is not a Skytrace backend is not saved, and, after every test, that no feed's host was asked for anything.

The app has one colour scheme, dark, over all three map styles. The pictures cover the flight sheet folded and expanded, the replay, the playback, the airport board, search, the layers and aircraft lists, the emergencies list, credits, About, and the selected pill. What they cannot show: the map itself, the status and navigation bar insets, which are zero here, and fonts other than the ones Robolectric ships.
