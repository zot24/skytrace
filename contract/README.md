# Contract between the backend and the apps

`fixtures/` holds one real reply of every backend route the Android app and the web app call. The backend's `contract` test in `backend/src/api.rs` builds each reply and fails when it differs from the file. `ContractTest.kt` and `test/contract.test.ts` run the apps' own parsers on the same files.

`v1_flights_predicted`, `v1_aircraft_predicted`, `v1_board_inbound`, `v1_routes` and `v1_airport_routes` are the replies with a predicted destination and the two route lists, described in `backend/README.md` under "Predicted destinations". The web app asks for the two route lists, so they are in its part of `urls.json`. The Android app asks for `/v1/routes/{callsign}` and reads the published route from its `standing_routes`, the stops in order, or from `standing` when an older backend has no such key. `v1_routes_stops` is the reply for AAL1008, which VRS lists as Dallas, Atlanta, Dallas: three stops whose steps, sorted by airport, read the wrong way round.

`v1_airport_weather` is the reply of `/v1/airports/{code}/weather` for Heathrow, built from what aviationweather.gov answered on 27 December 2026. Both apps show their weather block from it, and neither asks the weather service.

`health` is the reply of `/health`. The Android app asks it of an address typed in About and saves the address only when the reply is this one, so no server but a Skytrace backend is ever taken, and never an ADS-B feed.

`v1_stats_predicted` is `/v1/stats` of that same backend, with two landings scored under `predictions.accuracy`, which both apps word in their statistics. `v1_stats_predictions` is its `/v1/stats/predictions`. No app asks for that route, so it is in neither part of `urls.json`.

`v2_point_estimated`, `v1_aircraft_estimated`, `v2_hex_estimated` and `v1_search_estimated` are the replies with an aircraft at an estimated position, described there under "Estimated positions": around it, in the whole world, looked up by its address and searched for by its flight number. Every area reply, lookup by address and search has the list `estimated`, empty in the other fixtures. An estimated aircraft is never a row of `ac`, `aircraft` or `results`.

`v1_flights_archive`, `v1_callsign_flights_archive`, `v1_flight_archive` and `v1_archive` are the replies with flights of adsb.lol's archive, made from the two real trace files in `backend/tests/fixtures/archive`: one aircraft on 25 and 26 December 2026, with a flight over midnight UTC. `v1_flights_archive_page` is the same aircraft's list one flight at a time: the first page, with `next_before_ms` for the second. Both apps read these but `v1_archive`. They are described in `backend/README.md` under "Flights from adsb.lol's archive".

`v2_hex_inferred` and `v1_search_inferred` are the replies for an aircraft last seen landing at an airport and not heard on its ground, looked up by its address and searched for by its registration: the helicopter of `v1_board_inferred`, which the tracker no longer holds. Both carry it in the list `inferred`, empty in the other fixtures, and never in `ac` or `results`. They are described in `backend/README.md` under "Aircraft taken to stand where nobody hears the ground". A board's `counts` has `arrivals_found` beside `arrivals_inferred`.

`v1_board_usual` is Heathrow's board at 10:00 UTC on a Tuesday with what usually leaves and arrives there: a flight not heard leaving, one due, one that goes on Tuesdays, one due to arrive, and among the departures heard one that left 14 minutes after its usual time. Every board but `kind=ground` has the key `usual`, with empty lists in the other fixtures, and every `/v1/stats` has `habits`. They are described in `backend/README.md` under "What usually leaves and arrives".

`v1_playback` and `v1_playback_step` are what can be played back and one quarter of an hour of it, described in `backend/README.md` under "Playback". They hold one aircraft of the archive, from its real trace file, and one the backend heard, so both sources and the notice are in them. The web app sends `one_in` back and the Android app's listed request does not: both forms route.

`urls.json` lists the requests each app makes. The backend test checks that every one routes, and the apps' tests check that their URL builders make them. Every path either app asks for is listed, the flight routes included.

`links.json` is the link scheme the two apps share, written out in the root README under "Links". `shared` lists aircraft with the link the Android app's share sends, which is the link the web app writes for the same aircraft and place. `opens` lists links with what the web app's `parseLink` reads from each. `test/contract.test.ts` and `ShareLinkTest.kt` both read the file. The Android app opens the aircraft and airport links, and a flight link as its aircraft.

After a reply changes on purpose, write the files again and run the apps' tests:

```bash
(cd backend && SKYTRACE_WRITE_FIXTURES=1 cargo test contract)
npm test
(cd apps/android && ./gradlew testDebugUnitTest)
```
