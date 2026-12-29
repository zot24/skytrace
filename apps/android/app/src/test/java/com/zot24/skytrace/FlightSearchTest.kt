package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class FlightSearchTest {
    private val serverNow = 1_800_000_000_000L
    private val hour = 3_600_000L
    private val heathrow = Airport("EGLL", "LHR", "Heathrow", 51.47, -0.4543, "large_airport", "London")

    /** A `/v1/search` reply for FR922 that also lists a parked and a quiet aircraft, as the backend sends them. */
    private val body = """
        {"now_ms": $serverNow, "q": "FR922", "tried": ["FR922", "RYR922"],
         "airlines": [{"icao": "RYR", "iata": "FR", "name": "Ryanair", "live": 320, "alphanumeric": 295, "example": "RYR10KN"}],
         "total": 40,
         "results": [
          {"icao": "4ca6fb", "callsign": "RYR922", "reg": "EI-DYX", "type": "B738", "category": "A3", "state": "live",
           "lat": 51.3, "lon": -1.2, "alt_ft": 32650, "ground": false, "gs_kt": 484.5, "track": 101.2,
           "fix_ms": ${serverNow - 1_500}, "age_s": 1.5, "match": "exact", "field": "callsign", "via": "FR"},
          {"icao": "40649F", "callsign": "BAW5GU", "reg": "G-EUYK", "type": "A320", "category": "A3", "state": "parked",
           "lat": 51.472914, "lon": -0.480347, "alt_ft": null, "ground": true, "gs_kt": null, "track": 270.0,
           "fix_ms": ${serverNow - 7_200_500}, "age_s": 7200.5, "parked_since_ms": ${serverNow - 3 * hour},
           "match": "prefix", "field": "callsign"},
          {"icao": "407477", "callsign": "NPT3E", "reg": "G-NPTA", "type": "B738", "category": null, "state": "quiet",
           "lat": 51.5, "lon": -0.9, "alt_ft": 250, "ground": false, "gs_kt": 116.0, "track": 89.0,
           "fix_ms": ${serverNow - 240_500}, "age_s": 240.5, "match": "contains", "field": "callsign"}
         ]}
    """.trimIndent()

    private fun reply(tried: List<String>, vararg airlines: AirlineCount) = SearchReply(tried, airlines.toList(), 0, emptyList())

    @Test
    fun aReplyBecomesRowsOnThePhonesClock() {
        val reply = parseSearch(body, serverNow + 400L)!!
        assertEquals(listOf("FR922", "RYR922"), reply.tried)
        assertEquals(listOf(AirlineCount("RYR", "FR", "Ryanair", 320, 295, "RYR10KN")), reply.airlines)
        assertEquals(40, reply.total)
        val (live, parked, quiet) = reply.results
        assertEquals(ResultState.LIVE, live.state)
        assertEquals("FR", live.via)
        assertEquals(
            PlaneRow("4ca6fb", "RYR922", 51.3, -1.2, 32_650.0, 484.5, 101.2, "B738", "EI-DYX", "A3", serverNow - 1_500L, 0L),
            live.row,
        )
        // Parked: on the ground at its stand, with both times counted back from `now_ms`, 400 ms in transit.
        assertEquals(ResultState.PARKED, parked.state)
        assertNull(parked.via)
        assertEquals("40649f", parked.row.hex)
        assertEquals(0.0, parked.row.altFt, 0.0)
        assertEquals(0.0, parked.row.gsKt, 0.0)
        assertEquals(serverNow - 7_200_500L, parked.row.fixAtMs)
        assertEquals(serverNow - 3 * hour, parked.row.parkedSinceMs)
        assertEquals(ResultState.QUIET, quiet.state)
        assertEquals("", quiet.row.category)
        assertEquals(serverNow - 240_500L, quiet.row.fixAtMs)
        assertNull(parseSearch("""{"ac": []}"""))
        assertNull(parseSearch("not json"))
    }

    @Test
    fun aResultLineSaysWhatTheAircraftIsDoing() {
        val (live, parked, quiet) = parseSearch(body, serverNow)!!.results
        assertEquals("Ryanair · B738 · EI-DYX · 32,650 ft", resultLine(live, serverNow, null))
        assertEquals("British Airways · A320 · G-EUYK · parked at LHR for 3 h 0 min", resultLine(parked, serverNow, heathrow))
        assertEquals("B738 · G-NPTA · last heard 4m ago at 250 ft", resultLine(quiet, serverNow, null))
        // A live fix the map would no longer draw reads as last heard.
        assertEquals("Ryanair · B738 · EI-DYX · last heard 2m ago at 32,650 ft", resultLine(live, serverNow + 2 * 60_000L, null))
    }

    @Test
    fun aMissingFlightSaysNoAircraftIsTransmittingIt() {
        val ryanair = AirlineCount("RYR", "FR", "Ryanair", 320, 295, "RYR10KN")
        assertEquals(
            NoMatch(
                "No aircraft is transmitting RYR1234 right now",
                "Ryanair transmits a callsign with letters, such as RYR10KN, on 295 of its 320 flights on the air now. " +
                    "Such a callsign differs from the flight number on the ticket.",
            ),
            noMatch("FR 1234", reply(listOf("FR1234", "RYR1234"), ryanair)),
        )
        val ba = noMatch(
            "ba 117",
            reply(
                listOf("BA117", "BAW117", "SHT117"),
                AirlineCount("BAW", "BA", "British Airways", 78, 38, "BAW04A"),
                AirlineCount("SHT", "BA", "British Airways Shuttle", 5, 5, "SHT18Z"),
            ),
        )!!
        assertEquals("No aircraft is transmitting BAW117 or SHT117 right now", ba.title)
        assertTrue(ba.hint!!.startsWith("British Airways transmits a callsign with letters, such as BAW04A, on 38 of its 78"))
        // An airline whose callsigns are its flight numbers, and one the backend cannot name.
        val delta = reply(listOf("DL123", "DAL123"), AirlineCount("DAL", "DL", "Delta Air Lines", 516, 0, null))
        assertEquals("It may not have taken off yet, or no receiver hears it.", noMatch("DL123", delta)!!.hint)
        assertEquals(
            NoMatch("No aircraft is transmitting XX123 right now", "Some airlines transmit a callsign that differs from the flight number on the ticket."),
            noMatch("xx123", reply(listOf("XX123"))),
        )
        assertEquals("No aircraft is transmitting RYR1234 right now", noMatch("RYR1234", reply(listOf("RYR1234"), ryanair))!!.title)
        // A registration or an address is not a flight. Letters alone are left to the airport list.
        assertEquals(NoMatch("No aircraft registered EC-MXV is tracked right now", null), noMatch("ec-mxv", reply(listOf("ECMXV"))))
        assertEquals("No aircraft registered N12345 is tracked right now", noMatch("N12345", reply(listOf("N12345", "XXX2345")))!!.title)
        assertEquals(NoMatch("No aircraft with address 4ca7b5 is tracked right now", null), noMatch("4CA7B5", reply(listOf("4CA7B5"))))
        assertNull(noMatch("Madrid", reply(listOf("MADRID"))))
    }

    /** An aircraft silent at cruise is a row of `estimated`, and for its first half hour also a quiet result: it is listed once. */
    @Test
    fun anEstimatedAircraftIsListedOnceAndNeverAsHeard() {
        val row = """{"icao": "400773", "callsign": "BAW176A", "reg": null, "type": "B772", "estimated": true,
            "lat": 53.27, "lon": -47.41, "alt_ft": 38000, "gs_kt": 626.1, "track": 74.4, "err_m": 460290.0,
            "last": {"fix_ms": ${serverNow - 20 * 60_000L}, "lat": 48.39, "lon": -65.72},
            "destination": {"icao": "EGLL", "iata": "LHR", "lat": 51.47, "lon": -0.46}, "distance_remaining_km": 3135.7,
            "match": "exact", "field": "callsign"}"""
        fun quiet(state: String) = """{"icao": "400773", "callsign": "BAW176A", "state": "$state", "lat": 48.39, "lon": -65.72,
            "alt_ft": 38000, "ground": false, "gs_kt": 626.1, "track": 74.4, "age_s": 1200.0}"""
        fun reply(results: String, estimated: String) =
            parseSearch("""{"now_ms": $serverNow, "q": "BAW176A", "tried": ["BAW176A"], "airlines": [], "total": 1, "results": [$results], "estimated": [$estimated]}""", serverNow)!!
        val both = reply(quiet("quiet"), row)
        assertEquals(listOf(ResultState.QUIET), both.results.map { it.state })
        val estimate = both.estimated.single()
        assertEquals(listOf(ResultState.ESTIMATED, null), listOf(estimate.state, estimate.via))
        assertEquals(Estimate(serverNow - 20 * 60_000L, 48.39, -65.72, 460_290.0, "LHR"), estimate.row.estimate)
        val hits = searchHits("BAW176A", both, emptyList(), emptyList(), serverNow) { _, _ -> null }
        assertEquals(listOf("British Airways · B772 · estimated position · last heard 20 min ago"), hits.map { (it as AircraftHit.Found).line })
        // Heard again in the same reply, it is the heard one. A row that does not say when it was last heard is no hit.
        assertEquals(emptyList<SearchResult>(), reply(quiet("live"), row).estimated)
        assertEquals(emptyList<SearchResult>(), reply("", """{"icao": "400773", "lat": 53.27, "lon": -47.41}""").estimated)
        // An older backend sends no list.
        assertEquals(emptyList<SearchResult>(), parseSearch(body, serverNow)!!.estimated)
    }

    /** EC-OHE of 29 December 2026, last seen landing at Gran Canaria, as `inferred` lists it. */
    private fun unheard(hex: String = "3480c3", callsign: String = "IBB81VJ", match: String = "exact", field: String = "reg") = """
        {"icao": "$hex", "callsign": "$callsign", "reg": "EC-OHE", "type": "E295", "category": "A3", "inferred": true, "basis": "approach",
         "airport": {"icao": "GCLP", "iata": "LPA", "lat": 27.931900, "lon": -15.386600}, "lat": 27.931900, "lon": -15.386600,
         "position": "airport", "since_ms": ${serverNow - 90 * 60_000L}, "last_heard": {"lat": 27.99, "lon": -15.37, "alt_ft": 1350, "km": 6.6},
         "flight_id": "$hex-1798547203158", "match": "$match", "field": "$field"}"""

    @Test
    fun anAircraftThatLandedUnheardIsFoundAndSaidToBeInferred() {
        val reply = parseSearch("""{"now_ms": $serverNow, "tried": ["ECOHE"], "airlines": [], "total": 0, "results": [], "estimated": [], "inferred": [${unheard()}]}""", serverNow + 400L)!!
        val found = reply.inferred.single()
        assertEquals(listOf("3480c3", "3480c3-1798547203158", "LPA"), listOf(found.craft.hex, found.craft.flightId, found.craft.airport?.label))
        // On the phone's clock, as every other time of a search is.
        assertEquals(serverNow - 90 * 60_000L, found.craft.sinceMs)
        val hit = searchHits("EC-OHE", reply, emptyList(), emptyList(), serverNow) { _, _ -> null }.single() as AircraftHit.Landed
        assertEquals("IBB81VJ", hit.title)
        assertEquals("E295 · EC-OHE · last seen landing at LPA 1 h 30 min ago, not heard on the ground", hit.line)
        // A row that does not say it is inferred is never taken for one, and an older backend sends no list.
        assertEquals(emptyList<LandedResult>(), parseSearch("""{"results": [], "inferred": [${unheard().replace("\"inferred\": true,", "")}]}""", serverNow)!!.inferred)
        assertEquals(emptyList<LandedResult>(), parseSearch(body, serverNow)!!.inferred)
    }

    /** `backend/README.md`: the three lists are merged by match, then as typed before by flight number, then field, the heard first. */
    @Test
    fun anExactMatchComesFirstWhicheverListHoldsIt() {
        fun heard(hex: String, callsign: String, match: String, state: String = "live") = """{"icao": "$hex", "callsign": "$callsign", "state": "$state",
            "lat": 28.0, "lon": -15.0, "alt_ft": 9000, "ground": false, "gs_kt": 250.0, "track": 10.0, "age_s": 2.0, "match": "$match", "field": "callsign"}"""
        val estimated = """{"icao": "eeeeee", "callsign": "IBB8", "estimated": true, "lat": 30.0, "lon": -20.0, "alt_ft": 38000, "gs_kt": 440.0,
            "track": 10.0, "last": {"fix_ms": ${serverNow - 20 * 60_000L}, "lat": 29.0, "lon": -20.0}, "match": "exact", "field": "callsign"}"""
        val eight = (1..8).map { heard("aaaaa$it", "IBB8$it", "prefix") }
        val reply = parseSearch(
            """{"now_ms": $serverNow, "tried": ["IBB8"], "airlines": [], "total": 9, "results": [${(eight.dropLast(1) + heard("3480c3", "IBB8", "exact", "quiet")).joinToString()}],
                "estimated": [$estimated], "inferred": [${unheard(callsign = "IBB8", field = "callsign")}, ${unheard(hex = "cccccc", match = "contains")}]}""",
            serverNow,
        )!!
        val hits = searchHits("IBB8", reply, emptyList(), emptyList(), serverNow) { _, _ -> null }
        fun hex(hit: AircraftHit) = when (hit) {
            is AircraftHit.Found -> hit.result.row.hex
            is AircraftHit.Landed -> hit.craft.hex
            else -> hit.toString()
        }
        // The one that landed unheard is a quiet result too for its first half hour: it is listed once, as landed.
        assertEquals(listOf("eeeeee", "3480c3", "aaaaa1", "aaaaa2", "aaaaa3", "aaaaa4", "aaaaa5", "aaaaa6"), hits.take(8).map(::hex))
        // Left out: the seventh of those heard, the one the reply cut off, and the last of those landed unheard.
        assertEquals(AircraftHit.More(3), hits[8])
    }

    @Test
    fun theListPutsTheBackendFirstThenLocalMatchesAndSaysHowManyMore() {
        val reply = parseSearch(body, serverNow)!!
        val inView = VisiblePlane("4ca6fb", "RYR922", "B738", "EI-DYX", 32_650.0, 484.5, 101.2, 51.3, -1.2, 1f, Silhouette.NARROW_BODY)
        val other = inView.copy(hex = "abcdef", callsign = "RYR9220")
        val seen = Sighting("4d2217", "RYR922", 40.0, -3.0, 0.0, true, serverNow - hour, null)
        val hits = searchHits("FR922", reply, listOf(inView, other), listOf(seen), serverNow) { _, _ -> heathrow }
        assertEquals(
            listOf("RYR922", "BAW5GU", "NPT3E"),
            hits.filterIsInstance<AircraftHit.Found>().map { it.title },
        )
        assertEquals("British Airways · A320 · G-EUYK · parked at LHR for 3 h 0 min", (hits[1] as AircraftHit.Found).line)
        assertEquals(listOf("abcdef"), hits.filterIsInstance<AircraftHit.Live>().map { it.hex })
        assertEquals(listOf("4d2217"), hits.filterIsInstance<AircraftHit.LastSeen>().map { it.sighting.hex })
        assertEquals(AircraftHit.More(37), hits.last())
        assertEquals("37 more aircraft match. Type more to narrow the list.", moreLine(37))
        assertEquals("1 more aircraft matches. Type more to narrow the list.", moreLine(1))

        val none = SearchReply(listOf("FR1234", "RYR1234"), emptyList(), 0, emptyList())
        assertEquals(
            listOf(AircraftHit.NotFound("No aircraft is transmitting RYR1234 right now", "Some airlines transmit a callsign that differs from the flight number on the ticket.")),
            searchHits("FR1234", none, emptyList(), emptyList(), serverNow) { _, _ -> null },
        )
        assertEquals(emptyList<AircraftHit>(), searchHits("Madrid", none.copy(tried = listOf("MADRID")), emptyList(), emptyList(), serverNow) { _, _ -> null })
    }

    @Test
    fun theQueryGoesInTheUrlAsTyped() {
        assertEquals("https://sky.example/v1/search?q=FR+1234&limit=8", searchUrl("https://sky.example/", " FR 1234 "))
        assertEquals("https://sky.example/v1/search?q=EC-MXV&limit=8", searchUrl("https://sky.example", "EC-MXV"))
        assertFalse(backendSearchable("F"))
        assertFalse(backendSearchable("G-"))
        assertTrue(backendSearchable("FR 1"))
        assertFalse(backendSearchable("ABCDEFGHIJKLMNOPQ"))
    }

    @Test
    fun aPickedResultStaysOnTheMapWhereverItIs() {
        val (live, parked, quiet) = parseSearch(body, serverNow)!!.results
        val now = serverNow + 1_000L
        val fleet = Fleet()
        fleet.upsert(listOf(live.row), now, emptySet())
        assertFalse(fleet.one(live.row.hex, now)!!.resting)
        // A parked one rests at its stand. An area reply for the place the camera left keeps it while it is selected.
        fleet.upsert(listOf(parked.row), now, emptySet())
        val stand = fleet.one(parked.row.hex, now)!!
        assertTrue(stand.resting)
        assertEquals(serverNow - 3 * hour, stand.parkedSinceMs)
        val elsewhere = listOf(live.row.copy(hex = "aaaaaa", fixAtMs = now))
        assertTrue(parked.row.hex in merge(fleet.snapshot(), elsewhere, now, setOf(parked.row.hex), fleet.restingSnapshot()).resting)
        assertFalse(parked.row.hex in merge(fleet.snapshot(), elsewhere, now, emptySet(), fleet.restingSnapshot()).resting)
        // A quiet one, too old to draw flying, rests at its last fix until it is let go.
        fleet.upsert(listOf(quiet.row), now, setOf(quiet.row.hex))
        val last = fleet.one(quiet.row.hex, now)!!
        assertTrue(last.resting)
        assertEquals(250.0, last.altFt, 0.0)
        fleet.forgetResting(quiet.row.hex)
        assertNull(fleet.one(quiet.row.hex, now))
    }
}
