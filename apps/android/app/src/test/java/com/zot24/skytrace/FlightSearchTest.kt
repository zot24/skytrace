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
