# Contract between the backend and the apps

`fixtures/` holds one real reply of every backend route the Android app and the web app call. The backend's `contract` test in `backend/src/api.rs` builds each reply and fails when it differs from the file. `ContractTest.kt` and `test/contract.test.ts` run the apps' own parsers on the same files.

`v1_flights_predicted`, `v1_aircraft_predicted`, `v1_board_inbound`, `v1_routes` and `v1_airport_routes` are the replies with a predicted destination and the two route lists, described in `backend/README.md` under "Predicted destinations". The web app asks for the two route lists, so they are in its part of `urls.json`. The Android app does not ask for them.

`v2_point_estimated`, `v1_aircraft_estimated`, `v2_hex_estimated` and `v1_search_estimated` are the replies with an aircraft at an estimated position, described there under "Estimated positions": around it, in the whole world, looked up by its address and searched for by its flight number. Every area reply, lookup by address and search has the list `estimated`, empty in the other fixtures. An estimated aircraft is never a row of `ac`, `aircraft` or `results`.

`v1_flights_archive`, `v1_callsign_flights_archive`, `v1_flight_archive` and `v1_archive` are the replies with flights of adsb.lol's archive, made from the two real trace files in `backend/tests/fixtures/archive`: one aircraft on 25 and 26 December 2026, with a flight over midnight UTC. `v1_flights_archive_page` is the same aircraft's list one flight at a time: the first page, with `next_before_ms` for the second. Both apps read these but `v1_archive`. They are described in `backend/README.md` under "Flights from adsb.lol's archive".

`urls.json` lists the requests each app makes. The backend test checks that every one routes, and the apps' tests check that their URL builders make them. Every path either app asks for is listed, the flight routes included.

`links.json` is the link scheme the two apps share, written out in the root README under "Links". `shared` lists aircraft with the link the Android app's share sends, which is the link the web app writes for the same aircraft and place. `opens` lists links with what the web app's `parseLink` reads from each. `test/contract.test.ts` and `ShareLinkTest.kt` both read the file. The Android app opens the aircraft and airport links, and a flight link as its aircraft.

After a reply changes on purpose, write the files again and run the apps' tests:

```bash
(cd backend && SKYTRACE_WRITE_FIXTURES=1 cargo test contract)
npm test
(cd apps/android && ./gradlew testDebugUnitTest)
```
