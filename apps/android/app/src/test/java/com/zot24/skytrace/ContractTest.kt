package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * The app's parsers on replies the backend itself wrote. The files in `contract/fixtures` come from the backend's
 * `contract` test, which fails when a reply changes until they are written again. A field the backend renames
 * then fails here.
 */
class ContractTest {
    private fun fixture(name: String): String {
        var dir: File? = File(System.getProperty("user.dir")!!).absoluteFile
        while (dir != null && !File(dir, "contract/fixtures").isDirectory) dir = dir.parentFile
        return File(dir ?: error("no contract/fixtures above ${System.getProperty("user.dir")}"), "contract/fixtures/$name.json").readText()
    }

    @Test
    fun aPointReplyGivesLiveRows() {
        val now = 1_795_826_476_001L
        val rows = parseFeed(fixture("v2_point"), now)!!.rows
        assertEquals(8, rows.size)
        val row = rows.first { it.hex == "40649f" }
        assertEquals(listOf("BAW5GU", "G-EUYK", "A320", "A3"), listOf(row.callsign, row.reg, row.typeCode, row.category))
        assertEquals(0.0, row.altFt, 0.0)
        assertEquals(0L, row.parkedSinceMs)
        assertTrue(rows.all { it.lat in 51.0..52.0 && it.lon in -1.0..0.5 && it.fixAtMs in (now - 60_000L)..now })
        assertTrue(rows.any { it.altFt > 0.0 && it.gsKt > 0.0 && it.trackDeg > 0.0 })
        assertTrue(rows.any { it.squawk.length == 4 })
        assertTrue(rows.any { it.vertRateFpm != null })
    }

    @Test
    fun aPointReplyGivesParkedRowsAndAHexLookupTheOneAircraft() {
        val now = 1_795_826_716_001L
        val parked = parseFeed(fixture("v2_point_parked"), now)!!.rows
        assertEquals(listOf("40649f", "4081bc"), parked.map { it.hex })
        assertEquals(1_795_826_475_371L, parked[0].parkedSinceMs)
        assertEquals(51.472914, parked[0].lat, 1e-9)
        assertEquals(now - 240_630L, parked[0].fixAtMs)
        assertEquals("", parked[1].callsign)
        // Both area replies count Heathrow's ground: three moving in the first, these two parked in the second.
        val heathrow = GroundAirport("EGLL", 51.4707, -0.4599, parked = 2, moving = 0)
        assertEquals(listOf(heathrow), parseFeed(fixture("v2_point_parked"), now)!!.ground)
        assertEquals(listOf(heathrow.copy(parked = 0, moving = 3)), parseFeed(fixture("v2_point"), now)!!.ground)

        val one = parseFeed(fixture("v2_hex"), 1_795_826_476_001L)!!.rows.single()
        assertEquals(listOf("4ca6fb", "RYR922", "EI-DYX", "B738"), listOf(one.hex, one.callsign, one.reg, one.typeCode))
        assertEquals(32_650.0, one.altFt, 0.0)
        assertEquals("7661", one.squawk)
        assertEquals(-1024.0, one.vertRateFpm!!, 0.0)
        assertEquals("", one.emergency)
        // A lookup is not an area reply and counts nobody's ground.
        assertEquals(null, parseFeed(fixture("v2_hex"), 1_795_826_476_001L)!!.ground)
    }

    @Test
    fun aPointReplyListsTheAircraftItPlacesByReckoning() {
        // 300 ms after the server wrote it.
        val now = 1_800_004_531_300L
        val body = parseFeed(fixture("v2_point_estimated"), now)!!
        assertEquals(emptyList<PlaneRow>(), body.rows)
        val row = body.estimated.single()
        assertEquals(listOf("400773", "BAW176A", "", "B772", ""), listOf(row.hex, row.callsign, row.reg, row.typeCode, row.category))
        assertEquals(listOf(53.274772, -47.407494, 38_000.0, 626.1, 74.4), listOf(row.lat, row.lon, row.altFt, row.gsKt, row.trackDeg))
        assertEquals(listOf(null, "", ""), listOf(row.vertRateFpm, row.squawk, row.emergency))
        assertEquals(0L, row.parkedSinceMs)
        // Last heard 72 minutes before the server clock of the reply, counted in the phone clock.
        val heard = now - 300L - 4_320_000L
        assertEquals(Estimate(heard, 48.38846, -65.72472, 460_290.0, "LHR"), row.estimate)
        assertEquals(heard, row.fixAtMs)
        assertEquals("Estimated position · last heard 1 h 12 min ago", estimatedLabel(row.estimate!!.lastHeardMs, now))
        assertEquals("within about 460 km · towards LHR", estimatedNote(row.estimate!!))

        // The other replies of the route say nobody is estimated, and so does a lookup of an aircraft that is heard.
        assertEquals(emptyList<PlaneRow>(), parseFeed(fixture("v2_point"), 1_795_826_476_001L)!!.estimated)
        assertEquals(emptyList<PlaneRow>(), parseFeed(fixture("v2_point_parked"), 1_795_826_716_001L)!!.estimated)
        assertEquals(emptyList<PlaneRow>(), parseFeed(fixture("v2_hex"), 1_795_826_476_001L)!!.estimated)

        // The lookup by address and the search give the same row, apart from the aircraft that are heard.
        val looked = parseFeed(fixture("v2_hex_estimated"), now)!!
        assertEquals(emptyList<PlaneRow>(), looked.rows)
        assertEquals(listOf(row), looked.estimated)
        val reply = parseSearch(fixture("v1_search_estimated"), now)!!
        assertEquals(listOf(0, 0), listOf(reply.total, reply.results.size))
        assertEquals(listOf(SearchResult(row, ResultState.ESTIMATED, "BA", rank = 10)), reply.estimated)
        assertEquals(emptyList<SearchResult>(), parseSearch(fixture("v1_search"), 1_795_826_716_001L)!!.estimated)
        val hit = searchHits("BA 176A", reply, emptyList(), emptyList(), now) { _, _ -> null }.single() as AircraftHit.Found
        assertEquals(listOf("BAW176A", "British Airways · B772 · estimated position · last heard 1 h 12 min ago"), listOf(hit.title, hit.line))
        assertEquals(ResultState.ESTIMATED, hit.result.state)
    }

    @Test
    fun aSearchReplyGivesALiveAndAParkedAircraft() {
        val now = 1_795_826_716_001L
        val reply = parseSearch(fixture("v1_search"), now)!!
        assertEquals(2, reply.total)
        assertEquals(listOf("BAW5GU"), reply.tried)
        assertEquals(AirlineCount("BAW", "BA", "British Airways", 1, 1, "BAW5GU"), reply.airlines.single())
        val (live, parked) = reply.results
        assertEquals(ResultState.LIVE, live.state)
        assertEquals(listOf("4ca000", "BAW5GU", "", ""), listOf(live.row.hex, live.row.callsign, live.row.reg, live.row.typeCode))
        assertEquals(listOf(53.0, -6.0, 30_000.0, 450.0, 90.0), listOf(live.row.lat, live.row.lon, live.row.altFt, live.row.gsKt, live.row.trackDeg))
        assertEquals(now, live.row.fixAtMs)
        assertEquals(ResultState.PARKED, parked.state)
        assertEquals(listOf("40649f", "G-EUYK", "A320", "A3"), listOf(parked.row.hex, parked.row.reg, parked.row.typeCode, parked.row.category))
        assertEquals(1_795_826_475_371L, parked.row.parkedSinceMs)
        assertEquals(now - 240_600L, parked.row.fixAtMs)
        assertEquals(0.0, parked.row.altFt, 0.0)
        assertNull(parked.via)
    }

    @Test
    fun anEmergenciesReplyGivesRowsTheListShows() {
        val now = 1_795_826_481_001L
        val rows = parseEmergencies(fixture("v1_emergencies"), now)!!
        assertEquals(listOf("4ca001", "4ca002", "4ca003"), rows.map { it.hex })
        assertEquals(listOf("7700", "7600", "1000"), rows.map { it.squawk })
        assertEquals(listOf("general", "nordo", "lifeguard"), rows.map { it.emergency })
        val first = rows[0]
        assertEquals(listOf("EIN1AB", "EI-DVM", "A320"), listOf(first.callsign, first.reg, first.typeCode))
        assertEquals(listOf(9_000.0, 250.0, 95.0, -2_500.0), listOf(first.altFt, first.gsKt, first.trackDeg, first.vertRateFpm))
        assertEquals(now - 1_000L, first.fixAtMs)
        // A medical flight asking for priority is not an emergency in the list.
        assertEquals(listOf("4CA002", "EIN1AB"), emergencyRows(rows).map { it.title })
        // 4ca002 has no altitude and is not on the ground: both are in the air, in order of name.
        assertEquals(listOf("in the air, altitude not known", "A320 · EI-DVM · 9,000 ft"), emergencyRows(rows).map { it.line })
    }

    private fun assertTheFlight(leg: FlightLeg) {
        assertEquals("4ca6fb-1800000000000", leg.id)
        assertEquals(listOf("4ca6fb", "RYR922", "EI-DYX", "B738"), listOf(leg.hex, leg.callsign, leg.reg, leg.type))
        assertEquals(LegStatus.LANDED, leg.status)
        assertEquals(1_800_000_000_000L, leg.firstSeenMs)
        assertEquals(1_800_000_060_000L, leg.takeoffMs)
        assertEquals(1_800_007_500_000L, leg.landedMs)
        assertEquals(1_800_007_500_000L, leg.lastSeenMs)
        assertEquals(LegAirport("EGLL", "LHR", 51.4707, -0.4599), leg.origin)
        assertEquals(LegAirport("LEBL", "BCN", 41.2971, 2.0785), leg.destination)
        assertEquals(36_000, leg.maxAltFt)
        assertEquals(1147.9, leg.distanceKm, 0.0)
    }

    @Test
    fun aFlightsReplyAndAFlightWithItsTrackAreRead() {
        assertTheFlight(parseFlights(fixture("v1_flights"))!!.single())
        val track = parseLegTrack(fixture("v1_flight"))!!
        assertTheFlight(track.leg)
        assertEquals(69, track.points.size)
        assertEquals(TimedPoint(1_800_000_000_000L, 51.4707, -0.4599, 0.0, 15.0), track.points.first())
        assertEquals(1_800_007_500_000L, track.points.last().tMs)
        assertTrue(track.points.last().onGround)
        assertEquals(36_000.0, track.points.maxOf { it.altFt }, 0.0)
        assertTrue(track.points.zipWithNext().all { (a, b) -> a.tMs < b.tMs })
    }

    @Test
    fun aPredictedDestinationIsReadFromALegAndFromTheBoard() {
        val leg = parseFlights(fixture("v1_flights_predicted"))!!.single()
        assertEquals(LegStatus.AIRBORNE, leg.status)
        assertNull(leg.destination)
        assertEquals(
            Predicted(LegAirport("KJFK", "JFK", 40.6394, -73.7793), PredictedSource.LEARNED, 0.75, 2, 3361.7, 1_800_201_540_000L, few = true),
            leg.predicted,
        )
        val board = parseBoard(fixture("v1_board_inbound"), "KJFK")!!
        assertTrue(board.predicts)
        assertEquals(1, board.inboundCount)
        assertEquals(leg, board.inbound.single())
        assertEquals(BoardRow("4ca6fb", "BAW117", "B738", "from LHR · flown 2 times before", "~15:59", expected = true, leg = leg), inboundRow(board.inbound.single(), java.util.TimeZone.getTimeZone("UTC"), 0L))
        // The boards from before predictions say so, and list nobody as expected.
        val before = parseBoard(fixture("v1_board"), "LEBL")!!
        assertTrue(before.inbound.isEmpty())
        assertNull(parseFlights(fixture("v1_flights"))!!.single().predicted)
    }

    @Test
    fun simplifiedStretchesAreMarkedAsFlown() {
        val track = parseLegTrack(fixture("v1_flight_bridged"))!!
        assertEquals(44, track.points.size)
        assertEquals(6, track.points.count { it.bridged })
        assertTrue(track.points.zipWithNext().any { (a, b) -> b.tMs - a.tMs > TRACE_GAP_MS })
        assertTrue(splitAtGaps(track.points).gaps.isEmpty())
        // Without the marks the same points break into silences.
        assertTrue(splitAtGaps(track.points.map { it.copy(bridged = false) }).gaps.isNotEmpty())
        val history = parseHistory(fixture("v1_history_bridged"))!!
        assertEquals(6, history.points.count { it.bridged })
        assertTrue(splitAtGaps(history.points).gaps.isEmpty())
        assertTrue(parseHistory(fixture("v1_history"))!!.points.none { it.bridged })
    }

    @Test
    fun aCallsignsFlightsAreTheSameLegs() {
        val legs = parseFlights(fixture("v1_callsign_flights"))!!
        assertTheFlight(legs.single())
        assertEquals(parseFlights(fixture("v1_flights")), legs)
    }

    @Test
    fun flightsOfTheArchiveAreMarkedAndReplayThroughMidnight() {
        // 9H-VJN on 25 and 26 December 2026, from the two real traces in backend/tests/fixtures/archive.
        val all = parseFlights(fixture("v1_flights_archive"))!!
        assertEquals(listOf("4d20f6-1798242037000", "4d20f6-1798156802000"), all.map { it.id })
        assertEquals(listOf(ARCHIVE_NAME, ARCHIVE_NAME), all.map { it.source })
        assertEquals(emptyList<FlightLeg>(), heardFlights(all))
        assertTrue(all.all { it.archived })
        val leg = all.first()
        assertEquals(listOf("VJT861", "9H-VJN", "GLEX", "KVNY", "KAPA"), listOf(leg.callsign, leg.reg, leg.type, leg.origin?.icao, leg.destination?.icao))
        assertEquals(LegStatus.LANDED, leg.status)
        // The notice the app shows is the one the backend sends.
        val sent = org.json.JSONObject(fixture("v1_flights_archive")).getJSONObject("archive")
        assertEquals(sent.getString("notice"), ARCHIVE_NOTICE)
        assertEquals(sent.getString("source"), ARCHIVE_NAME)
        assertEquals(all, parseFlights(fixture("v1_callsign_flights_archive")))

        val track = parseLegTrack(fixture("v1_flight_archive"))!!
        assertEquals(leg, track.leg)
        val midnight = 1_798_243_200_000L
        assertTrue(leg.takeoffMs!! < midnight && leg.landedMs!! > midnight)
        assertEquals(leg.firstSeenMs, track.points.first().tMs)
        assertEquals(leg.lastSeenMs, track.points.last().tMs)
        assertTrue(track.points.any { it.tMs < midnight } && track.points.any { it.tMs > midnight })
        // adsb.lol heard it all the way: no step of the replay is a silence.
        assertTrue(splitAtGaps(track.points).gaps.isEmpty())

        // What the backend heard itself has no source, and is all of what the sheet builds on.
        val heard = parseFlights(fixture("v1_flights"))!!
        assertEquals(listOf(""), heard.map { it.source })
        assertEquals(heard, heardFlights(heard))
        assertFalse(heard.any { it.archived })
        assertTrue(ARCHIVE_CAPTION.endsWith(sent.getString("notice")))
        assertNull(heardFlights(null))
        // A favourite's alerts never ask for the archive: an old flight is no take-off or landing now.
        assertEquals("https://backend.test/v1/aircraft/4ca6fb/flights?limit=3", flightsUrl("https://backend.test/", "4CA6FB", limit = 3))
    }

    @Test
    fun aListOfFlightsSaysWhereThePageBeforeItBeginsAndThePagesJoinIntoOneList() {
        val all = parseFlightPage(fixture("v1_flights_archive"))!!
        // Both flights fit the page: there is no way on.
        assertNull(all.nextBeforeMs)
        assertNull(parseFlightPage(fixture("v1_callsign_flights_archive"))!!.nextBeforeMs)
        // The same aircraft a flight at a time: the first page names the time the second begins before.
        val first = parseFlightPage(fixture("v1_flights_archive_page"))!!
        assertEquals(listOf("4d20f6-1798242037000"), first.legs.map { it.id })
        assertEquals(1_798_242_037_000L, first.nextBeforeMs)
        assertEquals(
            "https://backend.test/v1/aircraft/4d20f6/flights?limit=12&archive=1&before_ms=1798242037000",
            sheetFlightsUrl("https://backend.test/", "4D20F6", first.nextBeforeMs),
        )
        val second = all.legs.drop(1)
        assertEquals(all.legs, joinFlights(first.legs, second))
        // A backend from before the pages ignores before_ms and sends the first page again: nothing is added twice.
        assertEquals(first.legs, joinFlights(first.legs, first.legs))
        assertEquals(all.legs, joinFlights(all.legs, all.legs))
        // The first page asked again: the earlier page already shown stays under it.
        assertEquals(all.legs, joinFlights(first.legs, all.legs))
        assertEquals(second, joinFlights(emptyList(), second))
        // A reply from before the pages has no cursor, and the app then offers no earlier flights.
        assertNull(parseFlightPage(fixture("v1_flights"))!!.nextBeforeMs)
        assertNull(parseFlightPage("""{"flights":[]}""")!!.nextBeforeMs)
        assertNull(parseFlightPage("Not Found"))
    }

    @Test
    fun aHistoryReplyGivesStaysAndEveryPointOnce() {
        val history = parseHistory(fixture("v1_history"))!!
        assertEquals(listOf(Stay(1_799_982_000_000L, 1_799_999_940_000L, true)), history.stays)
        assertEquals(5, history.segments.size)
        assertEquals(76, history.segments.sumOf { it.size })
        assertEquals(72, history.points.size)
        assertEquals(36_000.0, history.points.maxOf { it.altFt }, 0.0)
        assertTrue(history.points.any { it.gsKt > 250.0 })
    }

    @Test
    fun aBoardReplyGivesArrivalsAndWhoIsOnTheGround() {
        val board = parseBoard(fixture("v1_board"), "LEBL")!!
        assertEquals(12 * 3_600_000L, board.windowMs)
        assertEquals(listOf(1, 0, 1), listOf(board.arrivalCount, board.departureCount, board.groundCount))
        assertTheFlight(board.arrivals.single())
        assertTrue(board.departures.isEmpty())
        val moving = board.ground.single()
        assertEquals(listOf("4ca6fb", "RYR922", "EI-DYX", "B738"), listOf(moving.hex, moving.callsign, moving.reg, moving.type))
        assertFalse(moving.parked)
        assertNull(moving.sinceMs)
        assertEquals(15.0, moving.gsKt!!, 0.0)
        assertTheFlight(moving.flight!!)

        val parked = parseBoard(fixture("v1_board_parked"), "LEBL")!!.ground.single()
        assertTrue(parked.parked)
        assertEquals(1_800_007_740_000L, parked.sinceMs)
        assertEquals(1_800_007_740_000L, parked.lastSeenMs)
        assertNull(parked.gsKt)
        assertTheFlight(parked.flight!!)
    }

    @Test
    fun aLandingNobodyHeardIsReadAsInferredAndTheAircraftIsListedApartFromTheMeasuredGround() {
        val now = 1_798_278_087_000L
        val board = parseBoard(fixture("v1_board_inferred"), "KBKL")!!
        // One arrival, and it is inferred: none was measured. Nobody is heard on the ground.
        assertEquals(listOf(1, 1, 0, 0, 1), listOf(board.arrivalCount, board.arrivalInferredCount, board.arrivalMeasuredCount, board.groundCount, board.groundInferredCount))
        assertTrue(board.ground.isEmpty())
        assertEquals("Arrivals 0 + 1 inferred", countLabel("Arrivals", board.arrivalMeasuredCount, board.arrivalInferredCount))
        assertEquals("Ground 0 + 1 inferred", countLabel("Ground", board.groundCount, board.groundInferredCount))
        val leg = board.arrivals.single()
        assertEquals(listOf(Landing.INFERRED, LandingBasis.APPROACH, LegStatus.LANDED, null), listOf(leg.landing, leg.landingBasis, leg.status, leg.landedMs))
        val arrival = arrivalRow(leg, java.util.TimeZone.getTimeZone("UTC"))
        assertTrue(arrival.inferred)
        assertEquals("origin not heard · landing not heard: inferred from its approach", arrival.line)
        assertEquals("After 08:56", arrival.time)
        // The aircraft taken to stand there: a helicopter, last heard 625 ft up and 0.1 km out, 45 minutes before.
        val craft = board.groundInferred.single()
        assertEquals(listOf("4ca6fb", "", "N979CC", "EC45", "A7"), listOf(craft.hex, craft.callsign, craft.reg, craft.type, craft.category))
        assertEquals(listOf(LandingBasis.APPROACH, 1_798_275_387_000L, 625, 0.1), listOf(craft.basis, craft.sinceMs, craft.lastAltFt, craft.lastKm))
        assertEquals(leg, craft.flight)
        val row = inferredGroundRow(craft, now)
        assertEquals(listOf("N979CC", "EC45", "625 ft · 0.1 km out · from its approach", "45 min ago"), listOf(row.title, row.type, row.line, row.time))
        assertTrue(row.inferred)
        assertEquals(Silhouette.HELI_MEDIUM, row.kind)
        // The same leg in the aircraft's list of flights.
        assertEquals(Landing.INFERRED, parseFlights(fixture("v1_flights_inferred"))!!.single().landing)

        // An area reply: no row and no measured count, and one hollow marker on the airport, a helicopter's.
        val area = parseFeed(fixture("v2_point_inferred"), now)!!
        assertTrue(area.rows.isEmpty())
        assertEquals(emptyList<GroundAirport>(), area.ground)
        assertEquals(listOf(InferredAirport("KBKL", 41.5175, -81.6833, 1, Silhouette.HELI_MEDIUM)), area.inferred)
        val json = StringBuilder()
        appendInferredJson(json, area.inferred)
        val feature = org.json.JSONObject(json.toString()).getJSONArray("features").getJSONObject(0)
        assertEquals("HOLLOW_HELI_MEDIUM", feature.getJSONObject("properties").getString("kind"))
        assertEquals(1, feature.getJSONObject("properties").getInt("n"))
        assertEquals(-81.6833, feature.getJSONObject("geometry").getJSONArray("coordinates").getDouble(0), 0.0)
    }

    @Test
    fun anAircraftThatLandedUnheardIsFoundByItsAddressAndByItsRegistration() {
        val now = 1_798_278_087_000L
        val lookup = parseFeed(fixture("v2_hex_inferred"), now)!!
        // No row: nothing measured where it is.
        assertTrue(lookup.rows.isEmpty() && lookup.estimated.isEmpty())
        val craft = lookup.landed.single()
        assertEquals(listOf("4ca6fb", "N979CC", "KBKL", "4ca6fb-1798275374000"), listOf(craft.hex, craft.reg, craft.airport?.icao, craft.flightId))
        val search = parseSearch(fixture("v1_search_inferred"), now)!!
        assertEquals(listOf(0, 0), listOf(search.total, search.results.size))
        assertEquals(craft, search.inferred.single().craft)
        val hit = searchHits("N979CC", search, emptyList(), emptyList(), now) { _, _ -> null }.single() as AircraftHit.Landed
        assertEquals("N979CC", hit.title)
        assertEquals("EC45 · last seen landing at BKL 45 min ago, not heard on the ground", hit.line)
        // The flight it opens is one the app can ask for.
        assertEquals("https://sky.example/v1/flights/4ca6fb-1798275374000", flightUrl("https://sky.example", craft.flightId))
    }

    @Test
    fun repliesWithNothingInferredAndThoseOfAnOlderBackendReadAsBefore() {
        // The backend of today, with nobody inferred anywhere.
        val board = parseBoard(fixture("v1_board"), "LEBL")!!
        assertEquals(listOf(0, 0, 1), listOf(board.arrivalInferredCount, board.groundInferredCount, board.arrivalMeasuredCount))
        assertTrue(board.groundInferred.isEmpty())
        assertEquals(Landing.OBSERVED, board.arrivals.single().landing)
        assertNull(board.arrivals.single().landingBasis)
        assertFalse(arrivalRow(board.arrivals.single()).inferred)
        assertEquals("Ground 1", countLabel("Ground", board.groundCount, board.groundInferredCount))
        assertTrue(parseFeed(fixture("v2_point"), 1_795_826_476_001L)!!.inferred.isEmpty())
        assertTrue(parseFeed(fixture("v2_point_parked"), 1_795_826_716_001L)!!.inferred.isEmpty())
        // A backend from before these fields: the same replies without them.
        fun strip(o: Any?) {
            when (o) {
                is org.json.JSONObject -> {
                    for (key in listOf("landing", "landing_basis", "ground_inferred", "arrivals_inferred", "inferred", "airports_inferred")) o.remove(key)
                    for (key in o.keys().asSequence().toList()) strip(o.opt(key))
                }
                is org.json.JSONArray -> for (i in 0 until o.length()) strip(o.opt(i))
            }
        }
        fun older(name: String): String = org.json.JSONObject(fixture(name)).also { strip(it) }.toString()
        val old = parseBoard(older("v1_board_inferred"), "KBKL")!!
        assertEquals(listOf(1, 0, 0, 0), listOf(old.arrivalCount, old.arrivalInferredCount, old.groundCount, old.groundInferredCount))
        assertTrue(old.groundInferred.isEmpty())
        assertNull(old.arrivals.single().landing)
        assertEquals("origin not heard", arrivalRow(old.arrivals.single()).line)
        // But for how the landing is known, an older backend's board is the same board.
        fun bare(b: AirportBoard) = b.copy(arrivals = b.arrivals.map { it.copy(landing = null) }, ground = b.ground.map { g -> g.copy(flight = g.flight?.copy(landing = null)) })
        assertEquals(bare(board), parseBoard(older("v1_board"), "LEBL")!!)
        assertTrue(parseFeed(older("v2_point_inferred"), 1_798_278_087_000L)!!.inferred.isEmpty())
        // A row that does not say it is inferred is never taken for one.
        assertNull(parseInferredCraft(org.json.JSONObject("""{"icao":"4ca6fb","state":"parked"}""")))
    }

    @Test
    fun aParkedAircraftSaysHowLongNobodyHasHeardIt() {
        val day = 86_400_000L
        assertNull(notHeardFor(day - 1))
        assertEquals("not heard for 1 day", notHeardFor(day))
        assertEquals("not heard for 12 days", notHeardFor(12 * day + 5_000L))
        val utc = java.util.TimeZone.getTimeZone("UTC")
        val t0 = 1_800_000_000_000L
        assertEquals("Parked since Sat 08:00 · 13 d 0 h · not heard for 12 days", restingLine(t0 - 13 * day, t0 - 12 * day, t0, utc))
        assertEquals("Parked since 07:00 · 1 h 0 min", restingLine(t0 - 3_600_000L, t0 - 60_000L, t0, utc))
        val parked = parseBoard(fixture("v1_board_parked"), "LEBL")!!.ground.single()
        assertEquals("parked", groundRow(parked, parked.lastSeenMs + 5 * 60_000L).line)
        assertEquals("parked · not heard for 12 days", groundRow(parked, parked.lastSeenMs + 12 * day).line)
    }

    @Test
    fun aStatsReplyGivesTheCountsAndEachFeed() {
        val stats = parseStats(fixture("v1_stats"))!!
        // Nothing predicted has landed there. Where two flights have, both were scored, and the card says so.
        assertEquals(PredictionAccuracy(1_799_452_800_000L, 0, 0, 0, 0, 1, 0.0), stats.accuracy)
        assertNull(accuracyText(stats.accuracy!!))
        val scored = parseStats(fixture("v1_stats_predicted"))!!.accuracy!!
        assertEquals(PredictionAccuracy(1_799_625_600_000L, 2, 2, 2, 0, 2, 1.0), scored)
        assertEquals(
            "Destination predicted for 100% of 2 flights heard to land in the last 7 days, right for 100% of those · arrival time within 10 min for 0%, half an hour out",
            accuracyText(scored),
        )
        assertEquals(1_800_007_740_000L, stats.nowMs)
        assertEquals(listOf(1, 1, 0, 1, 0), listOf(stats.tracked, stats.live, stats.airborne, stats.onGround, stats.parked))
        assertEquals(listOf(1, 0), listOf(stats.flightsToday, stats.flightsAirborne))
        assertEquals(
            listOf(
                FeedHealth("opensky", false, null, 0),
                FeedHealth("adsb.fi", true, 1_800_007_740_000L, 1),
                FeedHealth("adsb.lol", false, null, 0),
                FeedHealth("flyitaly", false, null, 0),
            ),
            stats.feeds,
        )
    }

    @Test
    fun theRoutesReplyGivesThePublishedRouteOfTheCallsignAsked() {
        // BA117 was asked: the reply lists what BAW117 publishes, which is not the callsign BA117.
        assertEquals(PublishedRoute(emptyList(), "2026-10-24"), parsePublishedRoute(fixture("v1_routes"), "BA117"))
        assertEquals(PublishedRoute(listOf("EGLL", "KJFK"), "2026-10-24"), parsePublishedRoute(fixture("v1_routes"), "BAW117"))
        assertEquals(PublishedRoute(listOf("EGLL", "KJFK"), "2026-10-24"), parsePublishedRoute(fixture("v1_routes"), "baw0117"))
        assertNull(parsePublishedRoute(fixture("v1_stats"), "BAW117"))
        assertNull(parsePublishedRoute("not found", "BAW117"))
    }

    @Test
    fun aRouteWithStopsIsReadInTheOrderItIsPublished() {
        // Dallas to Atlanta and back, as the table on the phone had it. Joined from its two steps it can as well
        // read Atlanta, Dallas, Atlanta.
        val reply = fixture("v1_routes_stops")
        assertEquals(PublishedRoute(listOf("KDFW", "KATL", "KDFW"), "2026-10-24"), parsePublishedRoute(reply, "AAL1008"))
        assertEquals(PublishedRoute(emptyList(), "2026-10-24"), parsePublishedRoute(reply, "AAL1009"))
        // A backend from before `standing_routes`: the steps are joined, in the order the reply lists them.
        val older = org.json.JSONObject(reply).apply { remove("standing_routes") }.toString()
        assertEquals(listOf("KDFW", "KATL", "KDFW"), parsePublishedRoute(older, "AAL1008")!!.stops)
        // A stop the backend has no airport for is still a stop.
        val odd = """{"standing_as_of":"2026-10-24","standing":[],"standing_routes":[{"callsign":"ABC12","stops":[
            {"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599},{"icao":"ZZZZ","iata":null,"lat":null,"lon":null},
            {"icao":"KJFK","iata":"JFK","lat":40.6394,"lon":-73.7793}]}]}"""
        assertEquals(listOf("EGLL", "ZZZZ", "KJFK"), parsePublishedRoute(odd, "ABC12")!!.stops)
    }

    @Test
    fun theWeatherReplyIsShownAsThePhoneUsedToDecodeIt() {
        // Heathrow on 27 December 2026, read 10 minutes after it was observed, on a phone whose clock is an hour fast.
        val received = 1_798_380_000_000L + 3_600_000L
        val weather = parseWeather(fixture("v1_airport_weather"), received)!!
        assertEquals("METAR EGLL 271350Z COR AUTO 25013KT 9999 BKN023 11/07 Q1019 NOSIG", weather.raw)
        assertEquals("Broken clouds", weather.conditions)
        assertEquals(listOf(11, 7, 76), listOf(weather.temperatureC, weather.dewPointC, weather.humidityPct))
        assertEquals("250° 13 kt", weather.wind)
        assertEquals("1019 hPa", weather.pressure)
        assertEquals(10, weather.ageMin(received))
        assertEquals("10 min ago", ageText(weather.ageMin(received)))
        assertNull(parseWeather(fixture("v1_board")))
        assertNull(parseWeather("""{"error":"no weather report for EGLL"}"""))
        // Gusts from the east in inches of mercury, a variable wind, calm air, and a report with nothing decoded.
        fun reply(wind: String, pressure: String) =
            """{"now_ms":2000,"observed_ms":null,"raw":"KJFK","conditions":null,"temp_c":-2,"dewpoint_c":null,"humidity_pct":null,"wind":$wind,"pressure":$pressure}"""
        val gusty = parseWeather(reply("""{"dir_deg":50,"variable":false,"speed":12,"gust":25,"unit":"kt"}""", """{"value":29.92,"unit":"inHg"}"""))!!
        assertEquals(listOf("050° 12 kt, gusts 25", "29.92 inHg", "—"), listOf(gusty.wind, gusty.pressure, gusty.conditions))
        assertEquals(listOf(-2, null, null), listOf(gusty.temperatureC, gusty.dewPointC, gusty.ageMin()))
        assertEquals("Variable 3 m/s", parseWeather(reply("""{"dir_deg":null,"variable":true,"speed":3,"gust":null,"unit":"m/s"}""", "null"))!!.wind)
        assertEquals("Calm", parseWeather(reply("""{"dir_deg":null,"variable":false,"speed":0,"gust":null,"unit":"kt"}""", "null"))!!.wind)
        val bare = parseWeather(reply("null", "null"))!!
        assertEquals(listOf("—", null), listOf(bare.wind, bare.pressure))
        assertEquals("https://sky.example/v1/airports/EGLL/weather", weatherUrl("https://sky.example/", " egll "))
        assertNull(weatherUrl("https://sky.example", "AR-0767"))
    }

    @Test
    fun theHealthReplyIsTheOneAServerAddressIsCheckedAgainst() {
        assertTrue(isSkytraceHealth(fixture("health")))
        for (other in listOf("v2_point", "v2_hex", "v1_stats", "v1_aircraft")) assertFalse(other, isSkytraceHealth(fixture(other)))
    }

    @Test
    fun theUrlsTheAppBuildsAreTheOnesTheBackendRoutes() {
        var dir: File? = File(System.getProperty("user.dir")!!).absoluteFile
        while (dir != null && !File(dir, "contract/urls.json").isFile) dir = dir.parentFile
        val listed = org.json.JSONObject(File(dir!!, "contract/urls.json").readText()).getJSONArray("android")
        val base = "https://backend.test/"
        val built = listOf(
            planesUrl(base, 51.4, 51.54, -0.55, -0.35),
            hexesUrl(base, listOf("4CA6FB", "40649f")),
            searchUrl(base, "fr 922"),
            historyUrl(base, "4CA6FB", 1_800_007_740_000L - HISTORY_SPAN_MS)!!,
            sheetFlightsUrl(base, "4CA6FB")!!,
            sheetFlightsUrl(base, "4CA6FB", 1_800_000_000_000L)!!,
            flightUrl(base, "4ca6fb-1800000000000")!!,
            sheetCallsignFlightsUrl(base, "ryr 922")!!,
            sheetCallsignFlightsUrl(base, "ryr 922", 1_800_000_000_000L)!!,
            boardUrl(base, "lebl")!!,
            weatherUrl(base, "lebl")!!,
            routesUrl(base, "baw 117")!!,
            emergenciesUrl(base),
            statsUrl(base),
            playbackUrl(base),
            playbackStepUrl(base, 1_797_519_600_000L, PastBox(-10, 45, 10, 55), 1),
            healthUrl(base),
        )
        assertEquals((0 until listed.length()).map { "https://backend.test" + listed.getString(it) }, built)
    }

    @Test
    fun aPlaybackReplyAndOneStepOfItAreRead() {
        val period = parsePeriod(fixture("v1_playback"))!!
        assertEquals(PastPeriod(1_798_243_200_000L, 1_798_247_700_000L, 900_000L, emptyList(), complete = true, archived = true), period)
        val step = parsePastStep(fixture("v1_playback_step"))!!
        assertEquals(listOf(1_798_244_100_000L, 1, true), listOf(step.fromMs, step.oneIn, step.archived))
        val (archived, own) = step.tracks
        assertEquals(listOf("4d20f6", "4d20f6-1798242037000", "VJT861", "", "GLEX", ARCHIVE_NAME), listOf(archived.hex, archived.flight, archived.callsign, archived.reg, archived.type, archived.source))
        assertEquals(listOf("4ca7b5", "", "G-5023669", "skytrace"), listOf(own.hex, own.callsign, own.reg, own.source))
        // Its flight is one the app can open.
        assertEquals("https://b.test/v1/flights/4d20f6-1798242037000", flightUrl("https://b.test", archived.flight))
        val planes = planesAt(step, step.fromMs + 179_000L)
        assertEquals(listOf("4d20f6", "4ca7b5"), planes.map { it.hex })
        assertEquals(listOf(36.6527, -113.2519, 41_000.0, 596.0, 70.0), planes[0].let { listOf(it.lat, it.lon, it.altFt, it.gsKt, it.trackDeg) })
        // An older backend answers with something else, and so does one that holds nothing yet.
        assertNull(parsePeriod("""{"error":"not found"}"""))
        assertNull(parsePeriod("""{"now_ms":1,"step_ms":900000,"from_ms":null,"to_ms":null,"holes":[],"sources":[]}"""))
        assertNull(parsePastStep("<html>"))
    }

    private val helipad = LegAirport("GB-0343", null, 51.5179, -0.0583, "The Royal London Hospital Helipad", "heliport")

    @Test
    fun aLegThatEndedAtAHeliportNamesIt() {
        val utc = java.util.TimeZone.getTimeZone("UTC")
        val leg = parseFlights(fixture("v1_flights_heliport"))!!.single()
        assertEquals(LegAirport("EGLW", null, 51.4699, -0.1795, "London Heliport", "heliport"), leg.origin)
        assertEquals(helipad, leg.destination)
        assertEquals("London Heliport → The Royal London Hospital Helipad", legSummary(leg, leg.endMs, utc).route)
        assertEquals("from London Heliport", arrivalRow(leg, utc).line)
        assertEquals("landed The Royal London Hospital Helipad", departureRow(leg, utc).line)
        assertEquals(
            AlertText("HLE27 (G-LAAB) landed", "At The Royal London Hospital Helipad at 08:05 from London Heliport · flew 4 min"),
            alertText(AlertEvent.Landed(leg), utc),
        )
        // The route card keeps the ident in its large type and has the name under it. Neither end is in the airport list.
        val plane = VisiblePlane("4ca6fb", "HLE27", "EC35", "G-LAAB", 0.0, 0.0, 0.0, 51.5179, -0.0583, 1f, silhouetteFor("EC35", "A7"))
        val route = flightRoute(null, leg, emptyMap(), plane, true, leg.endMs)!!
        assertEquals(RouteEnd("EGLW", "London Heliport"), route.from)
        assertEquals(RouteEnd("GB-0343", "The Royal London Hospital Helipad"), route.to)
        // An airport of a leg has neither key, and reads by its code as before.
        val airport = parseFlights(fixture("v1_flights"))!!.single()
        assertEquals(listOf("", "", "LHR"), listOf(airport.origin!!.name, airport.origin!!.kind, airport.origin!!.label))
        assertEquals("LHR → BCN", legSummary(airport, airport.endMs, utc).route)
    }

    @Test
    fun aParkedAircraftSaysWhereItStands() {
        val utc = java.util.TimeZone.getTimeZone("UTC")
        val now = 1_800_003_600_000L
        val heathrow = Airport("EGLL", "LHR", "Heathrow", 51.47, -0.4543, "large_airport", "London")
        val row = parseFeed(fixture("v2_point_heliport"), now)!!.rows.single()
        assertEquals(helipad, row.place)
        assertEquals("Parked at The Royal London Hospital Helipad since 08:00 · 1 h 0 min", restingLine(row.parkedSinceMs, row.fixAtMs, now, utc, row.place))
        // The fleet carries the place to the aircraft the sheet shows.
        val fleet = Fleet().apply { accept(listOf(row), now, fresh = true) }
        assertEquals(helipad, fleet.visible(now).single().place)
        val found = parseSearch(fixture("v1_search_heliport"), now)!!.results.single()
        assertEquals(helipad, found.row.place)
        // The backend's place stands before the phone's own nearest airport.
        assertEquals("EC35 · G-LAAB · parked at The Royal London Hospital Helipad for 1 h 0 min", resultLine(found, now, heathrow))

        // At an airport the place has no name: the sheet line is as before, and the result names the airport's code.
        val later = 1_795_826_716_001L
        val atAirport = parseFeed(fixture("v2_point_parked"), later)!!.rows.first()
        assertEquals(LegAirport("EGLL", "LHR", 51.4707, -0.4599, "", "airport"), atAirport.place)
        assertEquals(restingLine(atAirport.parkedSinceMs, atAirport.fixAtMs, later, utc), restingLine(atAirport.parkedSinceMs, atAirport.fixAtMs, later, utc, atAirport.place))
        val parked = parseSearch(fixture("v1_search"), later)!!.results[1]
        assertEquals("airport", parked.row.place!!.kind)
        assertTrue(resultLine(parked, later, null).contains("parked at LHR for "))

        // An older backend sends neither key: no place, and the lines are the phone's own.
        fun older(name: String) = org.json.JSONObject(fixture(name)).also { body ->
            val rows = body.optJSONArray("ac") ?: body.getJSONArray("results")
            for (i in 0 until rows.length()) rows.getJSONObject(i).apply { remove("parked_at"); remove("place") }
        }.toString()
        val oldRow = parseFeed(older("v2_point_heliport"), now)!!.rows.single()
        assertNull(oldRow.place)
        assertEquals(row.copy(place = null), oldRow)
        assertEquals("Parked since 08:00 · 1 h 0 min", restingLine(oldRow.parkedSinceMs, oldRow.fixAtMs, now, utc, oldRow.place))
        val oldFound = parseSearch(older("v1_search_heliport"), now)!!.results.single()
        assertNull(oldFound.row.place)
        assertEquals("EC35 · G-LAAB · parked at LHR for 1 h 0 min", resultLine(oldFound, now, heathrow))
        assertEquals("EC35 · G-LAAB · parked for 1 h 0 min", resultLine(oldFound, now, null))
    }
}
