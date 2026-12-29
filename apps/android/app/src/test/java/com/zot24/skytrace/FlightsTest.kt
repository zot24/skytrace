package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.TimeZone

class FlightsTest {
    private val utc = TimeZone.getTimeZone("UTC")
    private val t0 = 1_800_000_000_000L // 2027-01-15 08:00:00 UTC
    private val minute = 60_000L
    private val hour = 60 * minute

    /** The leg of the backend's README, word for word. */
    private val legJson = """
        {"id":"4ca6fb-1800000000000","icao":"4ca6fb","callsign":"RYR922","reg":"EI-DYX","type":"B738","status":"landed",
         "first_seen_ms":1800000000000,"takeoff_ms":1800000060000,"takeoff_observed":true,"landed_ms":1800007500000,
         "landing_observed":true,"last_seen_ms":1800007500000,"origin":{"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599},
         "destination":{"icao":"LEBL","iata":"BCN","lat":41.2971,"lon":2.0785},"max_alt_ft":36000,"distance_km":1147.9,
         "touch_and_goes":0,"last":{"lat":41.2971,"lon":2.0785,"alt_ft":0}}
    """.trimIndent()

    private val lhr = LegAirport("EGLL", "LHR", 51.4707, -0.4599)
    private val bcn = LegAirport("LEBL", "BCN", 41.2971, 2.0785)

    private fun leg(
        status: LegStatus = LegStatus.LANDED,
        takeoff: Long? = t0 + minute,
        landed: Long? = t0 + 125 * minute,
        origin: LegAirport? = lhr,
        destination: LegAirport? = bcn,
        callsign: String = "RYR922",
        lastSeen: Long = landed ?: (t0 + 125 * minute),
    ) = FlightLeg("4ca6fb-$t0", "4ca6fb", callsign, "EI-DYX", "B738", status, t0, takeoff, landed, lastSeen, origin, destination, 36_000, 1147.9)

    private val airports = listOf(
        Airport("EGLL", "LHR", "Heathrow", 51.4707, -0.4599, "L", "London"),
        Airport("LEBL", "BCN", "El Prat", 41.2971, 2.0785, "L", "Barcelona"),
        Airport("EGSS", "STN", "Stansted", 51.885, 0.235, "L", "London"),
        Airport("EIDW", "DUB", "Dublin", 53.4213, -6.2701, "L", "Dublin"),
    ).associateBy { it.icao }

    private fun plane(callsign: String = "RYR922", altFt: Double = 36_000.0, gsKt: Double = 450.0) =
        VisiblePlane("4ca6fb", callsign, "B738", "EI-DYX", altFt, gsKt, 160.0, 47.0, 0.8, 1f, Silhouette.NARROW_BODY)

    @Test
    fun aFlightsReplyIsRead() {
        val legs = parseFlights("""{"icao":"4ca6fb","now_ms":1800007740000,"count":1,"flights":[$legJson]}""")!!
        assertEquals(1, legs.size)
        val read = legs[0]
        assertEquals("4ca6fb-1800000000000", read.id)
        assertEquals("4ca6fb", read.hex)
        assertEquals("RYR922", read.callsign)
        assertEquals(LegStatus.LANDED, read.status)
        assertEquals(1_800_000_060_000L, read.takeoffMs)
        assertEquals(1_800_007_500_000L, read.landedMs)
        assertEquals(lhr, read.origin)
        assertEquals(bcn, read.destination)
        assertEquals(36_000, read.maxAltFt)
        assertEquals(1147.9, read.distanceKm, 1e-9)
    }

    @Test
    fun whatTheBackendDidNotHearIsNull() {
        val json = """
            {"flights":[{"id":"4ca6fb-1800000000000","icao":"4CA6FB","callsign":null,"reg":null,"type":null,"status":"airborne",
             "first_seen_ms":1800000000000,"takeoff_ms":null,"takeoff_observed":false,"landed_ms":null,"landing_observed":false,
             "last_seen_ms":1800000600000,"origin":null,"destination":null,"max_alt_ft":null,"distance_km":80.5,
             "last":{"lat":50.0,"lon":0.1,"alt_ft":null}}]}
        """.trimIndent()
        val read = parseFlights(json)!!.single()
        assertEquals("4ca6fb", read.hex)
        assertEquals("", read.callsign)
        assertEquals(LegStatus.AIRBORNE, read.status)
        assertNull(read.takeoffMs)
        assertNull(read.landedMs)
        assertNull(read.origin)
        assertNull(read.destination)
        assertNull(read.maxAltFt)
        assertEquals(t0, read.startMs)
        assertEquals(t0 + 10 * minute, read.endMs)
    }

    @Test
    fun anAircraftWithNoFlightIsAnEmptyListNotAMissingRoute() {
        assertEquals(emptyList<FlightLeg>(), parseFlights("""{"icao":"4ca6fb","now_ms":1,"count":0,"flights":[]}"""))
    }

    @Test
    fun aBodyThatIsNotAFlightsReplyIsNull() {
        assertNull(parseFlights("Not Found"))
        assertNull(parseFlights("""{"error":"not found"}"""))
        assertNull(parseFlights("""{"ac":[]}"""))
    }

    @Test
    fun aLegWithAnUnknownStatusOrNoIdIsLeftOut() {
        val legs = parseFlights("""{"flights":[{"id":"a","icao":"4ca6fb","status":"diverted","first_seen_ms":5},{"icao":"4ca6fb","status":"landed","first_seen_ms":5}, 7]}""")
        assertEquals(emptyList<FlightLeg>(), legs)
    }

    @Test
    fun aFlightWithItsTrackIsRead() {
        val json = """
            {"now_ms":1800007740000,"flight":$legJson,
             "points":[[1800000060000,51.38931,-0.43959,2000,297.5,160.0],[1800000000000,51.4707,-0.4599,0,15.0,160.0],
                       [1800000060000,51.38931,-0.43959,2000,297.5,160.0],[1800001080000,50.0057,-0.09437,36000,297.5,160.0]]}
        """.trimIndent()
        val track = parseLegTrack(json)!!
        assertEquals("4ca6fb-1800000000000", track.leg.id)
        assertEquals(listOf(1_800_000_000_000L, 1_800_000_060_000L, 1_800_001_080_000L), track.points.map { it.tMs })
        assertTrue(track.points.first().onGround)
        assertEquals(36_000.0, track.points.last().altFt, 0.0)
    }

    @Test
    fun aFlightReplyWithoutALegOrPointsIsNull() {
        assertNull(parseLegTrack("""{"error":"unknown flight"}"""))
        assertNull(parseLegTrack("""{"flight":$legJson}"""))
        assertNull(parseLegTrack("<html>404</html>"))
    }

    @Test
    fun urlsAreBuiltOnlyForRealIds() {
        assertEquals("https://x.test/v1/aircraft/4ca6fb/flights?limit=6", flightsUrl("https://x.test/", " 4CA6FB "))
        assertNull(flightsUrl("https://x.test", "~2a3b4c"))
        assertEquals("https://x.test/v1/flights/4ca6fb-1800000000000", flightUrl("https://x.test/", "4ca6fb-1800000000000"))
        assertNull(flightUrl("https://x.test", "4ca6fb-18/../x"))
        assertNull(flightUrl("https://x.test", "4ca6fb"))
    }

    @Test
    fun theCurrentLegIsTheNewestOnlyWhenItFitsWhatTheMapShows() {
        val flying = leg(status = LegStatus.AIRBORNE, landed = null, destination = null)
        val down = leg()
        assertEquals(flying, currentLeg(listOf(flying, down), airborne = true))
        assertEquals(down, currentLeg(listOf(down), airborne = false))
        // In the air, but the backend's newest leg has ended: it has not caught up with this take-off.
        assertNull(currentLeg(listOf(down), airborne = true))
        // On the ground, but the newest leg is still open: the landing has not reached the backend yet.
        assertNull(currentLeg(listOf(flying), airborne = false))
        assertNull(currentLeg(listOf(leg(status = LegStatus.LOST, landed = null)), airborne = true))
        assertNull(currentLeg(emptyList(), airborne = true))
        assertNull(currentLeg(null, airborne = false))
    }

    @Test
    fun theSheetLineSaysWhatWasHeard() {
        assertEquals("Landed 10:05 · flew 2 h 4 min", legLine(leg(), t0 + 3 * hour, utc))
        assertEquals("Landed 10:05", legLine(leg(takeoff = null), t0 + 3 * hour, utc))
        assertEquals("Took off 08:01 · landing not seen", legLine(leg(landed = null), t0 + 3 * hour, utc))
        assertEquals(
            "Took off 08:01 · flying 59 min",
            legLine(leg(status = LegStatus.AIRBORNE, landed = null, destination = null), t0 + hour, utc),
        )
        assertEquals(
            "First heard 08:00 · 30 min ago",
            legLine(leg(status = LegStatus.AIRBORNE, takeoff = null, landed = null), t0 + 30 * minute, utc),
        )
        assertEquals(
            "First heard 08:00 · last heard 08:40",
            legLine(leg(status = LegStatus.LOST, takeoff = null, landed = null, lastSeen = t0 + 40 * minute), t0 + 3 * hour, utc),
        )
    }

    @Test
    fun aRowOfRecentFlightsNamesDayRouteLengthAndEnd() {
        assertEquals(LegSummary("Today 08:01", "LHR → BCN", "2 h 4 min", "Landed"), legSummary(leg(), t0 + 5 * hour, utc))
        assertEquals("Yesterday 08:01", legSummary(leg(), t0 + 24 * hour, utc).date)
        assertEquals("Fri 15 Jan 08:01", legSummary(leg(), t0 + 72 * hour, utc).date)
    }

    @Test
    fun aRowSaysWhenItOnlyCountsWhatWasHeard() {
        val flying = legSummary(leg(status = LegStatus.AIRBORNE, landed = null, destination = null), t0 + 31 * minute, utc)
        assertEquals(LegSummary("Today 08:01", "LHR → ?", "30 min so far", "In the air"), flying)
        val unseenStart = legSummary(leg(takeoff = null, origin = null), t0 + 5 * hour, utc)
        assertEquals(LegSummary("Today 08:00", "? → BCN", "heard for 2 h 5 min", "Landed"), unseenStart)
        val unseenEnd = legSummary(leg(landed = null, lastSeen = t0 + 61 * minute), t0 + 5 * hour, utc)
        assertEquals("heard for 1 h 0 min", unseenEnd.duration)
        assertEquals("Landed, not seen", unseenEnd.status)
        val lost = legSummary(leg(status = LegStatus.LOST, landed = null, destination = null, lastSeen = t0 + 21 * minute), t0 + 5 * hour, utc)
        assertEquals("Lost contact", lost.status)
        assertEquals("heard for 20 min", lost.duration)
    }

    // The route: the schedule, or what was observed where the two differ.

    private val scheduled = RouteResult(listOf("EGLL", "LEBL"), RouteCredit.VRS)

    @Test
    fun withNoLegTheScheduleIsShownAsSuch() {
        val route = flightRoute(scheduled, null, airports, plane(), false, t0)!!
        assertEquals("LHR → BCN", route.label)
        assertEquals("Scheduled route", route.basis)
        assertFalse(route.observed)
        assertEquals(listOf("EGLL", "LEBL"), route.stops)
        assertEquals(RouteCredit.VRS, route.credit)
    }

    @Test
    fun withNeitherThereIsNoRoute() {
        assertNull(flightRoute(null, null, airports, plane(), false, t0))
        assertNull(flightRoute(null, leg(origin = null, destination = null), airports, plane(), false, t0))
    }

    @Test
    fun anObservedDepartureThatMatchesKeepsTheScheduleAndItsProgress() {
        val flying = leg(status = LegStatus.AIRBORNE, landed = null, destination = null)
        val route = flightRoute(scheduled, flying, airports, plane(), false, t0)!!
        assertEquals("Scheduled route · departure observed", route.basis)
        assertFalse(route.observed)
        assertEquals("BCN", route.to?.code)
        assertTrue(route.progressPct != null)
    }

    @Test
    fun anObservedDepartureElsewhereWinsOverTheSchedule() {
        val flying = leg(status = LegStatus.AIRBORNE, landed = null, destination = null, origin = LegAirport("EGSS", "STN", 51.885, 0.235))
        val route = flightRoute(scheduled, flying, airports, plane(), false, t0)!!
        assertTrue(route.observed)
        assertEquals("STN → ?", route.label)
        // The schedule is for a flight that leaves Heathrow, and this one did not: none of it is shown.
        assertEquals("Observed departure", route.basis)
        assertEquals(RouteEnd("STN", "London"), route.from)
        assertNull(route.to)
        assertNull(route.progressPct)
        assertNull(route.eta)
        assertEquals(RouteCredit.OBSERVED, route.credit)
        assertEquals(listOf("EGSS"), route.stops)
        assertEquals("The destination is known once the flight has landed.", route.note)
    }

    // Flights heard on skytrace.skylog.lat on 2026-12-26, with the routes VRS standing data lists for their numbers.

    private val fields = listOf(
        Airport("KLAX", "LAX", "Los Angeles", 33.9425, -118.408, "L", "Los Angeles"),
        Airport("KSJC", "SJC", "San Jose", 37.3626, -121.929, "L", "San Jose"),
        Airport("KSAN", "SAN", "San Diego", 32.7336, -117.19, "L", "San Diego"),
        Airport("KATL", "ATL", "Atlanta", 33.6367, -84.4281, "L", "Atlanta"),
        Airport("KSEA", "SEA", "Seattle", 47.449, -122.309, "L", "Seattle"),
        Airport("KBUR", "BUR", "Burbank", 34.2007, -118.359, "L", "Burbank"),
        Airport("KORD", "ORD", "Chicago", 41.9786, -87.9048, "L", "Chicago"),
        Airport("KCOS", "COS", "Colorado Springs", 38.8058, -104.701, "L", "Colorado Springs"),
        Airport("LIRN", "NAP", "Naples", 40.886, 14.2908, "L", "Naples"),
        Airport("KSFO", "SFO", "San Francisco", 37.619, -122.375, "L", "San Francisco"),
        Airport("PHNL", "HNL", "Honolulu", 21.3187, -157.922, "L", "Honolulu"),
        Airport("KBNA", "BNA", "Nashville", 36.1245, -86.6782, "L", "Nashville"),
        Airport("KMCO", "MCO", "Orlando", 28.4294, -81.309, "L", "Orlando"),
        Airport("KSLC", "SLC", "Salt Lake City", 40.7884, -111.978, "L", "Salt Lake City"),
    ).associateBy { it.icao }

    private fun at(icao: String) = fields.getValue(icao).let { LegAirport(it.icao, it.iata, it.lat, it.lon) }

    private fun heard(callsign: String, from: String, to: String? = null, predicted: Predicted? = null) = leg(
        status = if (to == null) LegStatus.AIRBORNE else LegStatus.LANDED,
        landed = if (to == null) null else t0 + 125 * minute,
        origin = at(from),
        destination = to?.let(::at),
        callsign = callsign,
    ).copy(predicted = predicted)

    private fun shown(callsign: String, listed: String, leg: FlightLeg?): FlightRoute? {
        val p = plane(callsign)
        return flightRoute(RouteResult(listed.split('-'), RouteCredit.VRS), leg, fields, p, leg?.status == LegStatus.LANDED, t0)
    }

    @Test
    fun aFlightThatLeftAnAirportItsPublishedRouteDoesNotLeaveShowsNoneOfThatRoute() {
        // ASA523 left Los Angeles. The phone's route for the number was San Jose to San Diego.
        val asa523 = shown("ASA523", "KSJC-KSAN", heard("ASA523", "KLAX"))!!
        assertEquals("LAX → ?", asa523.label)
        assertEquals("Observed departure", asa523.basis)
        assertNull(asa523.to)
        assertEquals(listOf("KLAX"), asa523.stops)
        assertEquals(RouteCredit.OBSERVED, asa523.credit)
        // ASA1408 left Atlanta, listed Seattle to Burbank. DAL279 left Atlanta, where its listed route from Naples ends.
        for ((callsign, listed) in listOf("ASA1408" to "KSEA-KBUR", "DAL279" to "LIRN-KATL")) {
            val route = shown(callsign, listed, heard(callsign, "KATL"))!!
            assertEquals(callsign, "ATL → ?", route.label)
            assertEquals(callsign, "Observed departure", route.basis)
            assertEquals(callsign, listOf("KATL"), route.stops)
        }
        // SWA198 flew Atlanta to Nashville, listed Anchorage to Denver.
        val swa198 = shown("SWA198", "PANC-KDEN", heard("SWA198", "KATL", "KBNA"))!!
        assertEquals("ATL → BNA" to "Observed route", swa198.label to swa198.basis)
        // Before the backend has said where it left from, the listed route is all there is.
        assertEquals("SJC → SAN", shown("ASA523", "KSJC-KSAN", null)!!.label)
    }

    @Test
    fun aPublishedRouteWithStopsGivesTheLegThatStartsWhereTheFlightLeft() {
        // UAL1398 left Chicago, the middle of Colorado Springs, Chicago, Atlanta.
        val ual1398 = shown("UAL1398", "KCOS-KORD-KATL", heard("UAL1398", "KORD"))!!
        assertEquals("ORD → ATL", ual1398.label)
        assertEquals("Scheduled route, one leg of COS → ORD → ATL · departure observed", ual1398.basis)
        assertEquals(listOf("KORD", "KATL"), ual1398.stops)
        assertEquals(RouteEnd("ATL", "Atlanta"), ual1398.to)
        // UAL1170 left Los Angeles, the start of Los Angeles, Honolulu, San Francisco: Honolulu is next, not the last stop.
        val ual1170 = shown("UAL1170", "KLAX-PHNL-KSFO", heard("UAL1170", "KLAX"))!!
        assertEquals("LAX → HNL", ual1170.label)
        assertEquals(listOf("KLAX", "PHNL"), ual1170.stops)
        // The backend's own reading of the same route agrees, and adds nothing.
        val published = Predicted(at("KATL"), PredictedSource.STANDING, null, 0, 900.0, null)
        assertEquals("ORD → ATL", shown("UAL1398", "KCOS-KORD-KATL", heard("UAL1398", "KORD", predicted = published))!!.label)
        // UAL1382 left Chicago for Nashville, listed Salt Lake City, Chicago, Orlando: the leg it was on, and where it went.
        val ual1382 = shown("UAL1382", "KSLC-KORD-KMCO", heard("UAL1382", "KORD", "KBNA"))!!
        assertEquals("ORD → BNA" to "Observed route · scheduled ORD → MCO", ual1382.label to ual1382.basis)
        // With no leg heard, the route is shown as listed.
        assertEquals("COS → ORD → ATL", shown("UAL1398", "KCOS-KORD-KATL", null)!!.label)
    }

    @Test
    fun thePublishedLegIsTheOneTheObservationIsOn() {
        val there = listOf("KCOS", "KORD", "KATL")
        assertEquals(there, publishedLeg(there, null, null))
        assertEquals(listOf("KCOS", "KORD"), publishedLeg(there, "KCOS", null))
        assertEquals(listOf("KORD", "KATL"), publishedLeg(there, "KORD", null))
        assertEquals(listOf("KORD", "KATL"), publishedLeg(there, "KORD", "KATL"))
        assertEquals(listOf("KCOS", "KORD"), publishedLeg(there, null, "KORD"))
        // Not a stop, the last stop, or a landing off the leg.
        assertNull(publishedLeg(there, "KLAX", null))
        assertNull(publishedLeg(there, "KATL", null))
        assertNull(publishedLeg(there, "KCOS", "KATL"))
        assertNull(publishedLeg(there, null, "KCOS"))
        // There and back: each end is left once.
        val back = listOf("KATL", "KSHV", "KATL")
        assertEquals(listOf("KATL", "KSHV"), publishedLeg(back, "KATL", null))
        assertEquals(listOf("KSHV", "KATL"), publishedLeg(back, "KSHV", null))
        // A stop left for two places says nothing.
        assertNull(publishedLeg(listOf("KATL", "KSHV", "KATL", "KBNA"), "KATL", null))
        assertNull(publishedLeg(listOf("KATL"), "KATL", null))
        assertEquals(listOf("KATL"), publishedLeg(listOf("KATL"), null, null))
    }

    @Test
    fun withNoScheduleTheObservedAirportsAreTheRoute() {
        val route = flightRoute(null, leg(), airports, plane(altFt = 0.0, gsKt = 0.0), true, t0)!!
        assertTrue(route.observed)
        assertEquals("LHR → BCN", route.label)
        assertEquals("Observed route", route.basis)
        assertEquals(RouteEnd("BCN", "Barcelona"), route.to)
        assertEquals(listOf("EGLL", "LEBL"), route.stops)
        assertNull(route.note)
    }

    @Test
    fun aLandingSomewhereElseIsShownAsObserved() {
        val diverted = leg(destination = LegAirport("EIDW", "DUB", 53.4213, -6.2701))
        val route = flightRoute(scheduled, diverted, airports, plane(altFt = 0.0, gsKt = 0.0), true, t0)!!
        assertTrue(route.observed)
        assertEquals("LHR → DUB", route.label)
        assertEquals("Observed route · scheduled LHR → BCN", route.basis)
    }

    @Test
    fun aLandingThatMatchesConfirmsTheSchedule() {
        val route = flightRoute(scheduled, leg(), airports, plane(altFt = 0.0, gsKt = 0.0), true, t0)!!
        assertFalse(route.observed)
        assertEquals("Scheduled route · departure and arrival observed", route.basis)
        val arrivalOnly = flightRoute(scheduled, leg(origin = null, takeoff = null), airports, plane(altFt = 0.0, gsKt = 0.0), true, t0)!!
        assertEquals("Scheduled route · arrival observed", arrivalOnly.basis)
    }

    @Test
    fun anAirportTheAppDoesNotListIsShownByItsCode() {
        val route = flightRoute(null, leg(origin = LegAirport("EGTK", null, 51.83, -1.32)), airports, plane(), true, t0)!!
        assertEquals("EGTK → BCN", route.label)
        assertEquals(RouteEnd("EGTK", ""), route.from)
    }

    @Test
    fun aLegFlownUnderAnotherCallsignIsThePreviousFlightAndIsLeftOut() {
        val previous = leg(callsign = "RYR921", origin = LegAirport("EIDW", "DUB", 53.4213, -6.2701), destination = lhr)
        val route = flightRoute(scheduled, previous, airports, plane(altFt = 0.0, gsKt = 0.0), true, t0)!!
        assertFalse(route.observed)
        assertEquals("Scheduled route", route.basis)
        assertNull(flightRoute(null, previous, airports, plane(altFt = 0.0, gsKt = 0.0), true, t0))
    }

    // Where the backend expects a flight to land: a prediction, placed against the schedule and what was observed.

    private val dub = LegAirport("EIDW", "DUB", 53.4213, -6.2701)

    private fun learned(to: LegAirport = bcn, confidence: Double? = 0.86, eta: Long? = t0 + 95 * minute) =
        Predicted(to, PredictedSource.LEARNED, confidence, 12, 610.0, eta)

    private fun published(to: LegAirport = bcn) = Predicted(to, PredictedSource.STANDING, null, 0, 610.0, t0 + 95 * minute)

    private fun flying(predicted: Predicted?, origin: LegAirport? = lhr, callsign: String = "RYR922") =
        leg(status = LegStatus.AIRBORNE, landed = null, destination = null, origin = origin, callsign = callsign).copy(predicted = predicted)

    @Test
    fun aPredictionIsReadOnlyFromAFlightInTheAir() {
        val predicted = """"predicted":{"destination":{"icao":"KJFK","iata":"JFK","lat":40.6394,"lon":-73.7793},"source":"learned","confidence":0.86,"observations":12,"distance_remaining_km":3361.7,"eta_ms":1800201360000}"""
        val airborne = legJson.replace("\"status\":\"landed\"", "\"status\":\"airborne\",$predicted")
        val read = parseFlights("""{"flights":[$airborne]}""")!!.single().predicted!!
        assertEquals(Predicted(LegAirport("KJFK", "JFK", 40.6394, -73.7793), PredictedSource.LEARNED, 0.86, 12, 3361.7, 1_800_201_360_000L), read)
        // A landed flight has where it landed, whatever else the reply says.
        val landed = legJson.replace("\"status\":\"landed\"", "\"status\":\"landed\",$predicted")
        assertNull(parseFlights("""{"flights":[$landed]}""")!!.single().predicted)
        // An older backend sends no such key, or null.
        assertNull(parseFlights("""{"flights":[$legJson]}""")!!.single().predicted)
        assertNull(parsePredicted(null))
    }

    @Test
    fun aPredictionTheAppHasNoWordsForIsDropped() {
        fun of(source: String, rest: String = ""","confidence":0.9,"distance_remaining_km":10.0,"eta_ms":null""") =
            parsePredicted(org.json.JSONObject("""{"destination":{"icao":"LEBL","iata":"BCN","lat":41.3,"lon":2.08},"source":"$source"$rest}"""))
        assertNull(of("guessed"))
        assertNull(of("learned", ""","confidence":0.9"""))
        assertNull(parsePredicted(org.json.JSONObject("""{"source":"learned","distance_remaining_km":10.0}""")))
        // A published route has no measured confidence, even when one is sent.
        val standing = of("standing")!!
        assertNull(standing.confidence)
        assertNull(standing.etaMs)
        assertEquals("published route", confidenceLabel(standing))
        assertEquals("90%", confidenceLabel(of("learned")!!))
        assertEquals("usual route", confidenceLabel(of("learned", ""","confidence":null,"distance_remaining_km":10.0""")!!))
    }

    @Test
    fun aRouteFlownAFewTimesIsSaidAsThatAndNotAsAPercentage() {
        fun of(source: String, observations: Int, few: String) = parsePredicted(
            org.json.JSONObject("""{"destination":{"icao":"LEBL","iata":"BCN","lat":41.3,"lon":2.08},"source":"$source","confidence":0.67,"observations":$observations,"distance_remaining_km":10.0,"eta_ms":null$few}"""),
        )!!
        val once = of("learned", 1, ""","few_observations":true""")
        assertTrue(once.few)
        assertEquals("flown once before", confidenceLabel(once))
        assertEquals("flown 3 times before", confidenceLabel(of("learned", 3, ""","few_observations":true""")))
        // The backend's word, not a count the app compares: an older backend does not say, and its percentage stands.
        assertEquals("67%", confidenceLabel(of("learned", 1, "")))
        assertEquals("67%", confidenceLabel(of("learned", 1, ""","few_observations":false""")))
        assertEquals("published route", confidenceLabel(of("standing", 1, ""","few_observations":true""")))

        val route = flightRoute(null, flying(once), airports, plane(), false, t0, utc)!!
        assertEquals("Expected · flown once before to BCN", route.basis)
        val thrice = flightRoute(null, flying(once.copy(observations = 3)), airports, plane(), false, t0, utc)!!
        assertEquals("Expected · flown 3 times before to BCN", thrice.basis)
        assertEquals("expected BCN · flown once before", departureRow(flying(once), utc).line)
        assertEquals("from LHR · flown once before", inboundRow(flying(once), utc, t0)!!.line)
    }

    @Test
    fun withNoScheduleTheLearnedDestinationIsShownAsExpected() {
        val route = flightRoute(null, flying(learned()), airports, plane(), false, t0, utc)!!
        assertTrue(route.expected)
        assertFalse(route.observed)
        assertEquals("LHR → BCN (expected)", route.label)
        assertEquals(RouteEnd("BCN", "Barcelona"), route.to)
        assertEquals("Expected · usually flies to BCN · 86% confidence · 12 flights heard", route.basis)
        assertEquals("~09:35 expected (in 1 h 35 min)", route.eta)
        // Five minutes after that time, still in the air: no time in the past is shown.
        assertEquals("due now", flightRoute(null, flying(learned()), airports, plane(), false, t0 + 100 * minute, utc)!!.eta)
        assertEquals(RouteCredit.EXPECTED, route.credit)
        assertEquals(listOf("EGLL", "LEBL"), route.stops)
        assertTrue(route.progress!!.endsWith("nm to go, if it lands at BCN"))
        assertTrue(route.progressPct!! in 0..100)
        assertEquals("Expected, not observed: the destination is known once the flight has landed.", route.note)
    }

    @Test
    fun aScheduleThatAgreesStaysAndSaysItIsUsuallyFlown() {
        val route = flightRoute(scheduled, flying(learned()), airports, plane(), false, t0, utc)!!
        assertFalse(route.expected)
        assertEquals("LHR → BCN", route.label)
        assertEquals("Scheduled route · departure observed · usually flown, 86%", route.basis)
        assertEquals(RouteCredit.VRS, route.credit)
        // The published route is the schedule again: it adds nothing to say.
        assertEquals("Scheduled route · departure observed", flightRoute(scheduled, flying(published()), airports, plane(), false, t0, utc)!!.basis)
    }

    @Test
    fun aLearnedDestinationElsewhereWinsOverTheSchedule() {
        val route = flightRoute(scheduled, flying(learned(dub)), airports, plane(), false, t0, utc)!!
        assertTrue(route.expected)
        assertEquals("LHR → DUB (expected)", route.label)
        assertEquals("Expected · usually flies to DUB · 86% confidence · 12 flights heard · scheduled LHR → BCN", route.basis)
    }

    @Test
    fun aPublishedDestinationElsewhereLosesToThePhonesSchedule() {
        val route = flightRoute(scheduled, flying(published(dub)), airports, plane(), false, t0, utc)!!
        assertFalse(route.expected)
        assertEquals("LHR → BCN", route.label)
        assertEquals("Scheduled route · departure observed", route.basis)
    }

    @Test
    fun aPublishedDestinationFillsInWhenNoScheduleFits() {
        val none = flightRoute(null, flying(published()), airports, plane(), false, t0, utc)!!
        assertTrue(none.expected)
        assertEquals("Expected · published route, confidence not measured", none.basis)
        assertEquals(RouteCredit.PUBLISHED, none.credit)
        // The flight left from somewhere the schedule does not name: the schedule does not fit, the prediction is for this flight.
        val elsewhere = flightRoute(scheduled, flying(published(dub), origin = LegAirport("EGSS", "STN", 51.885, 0.235)), airports, plane(), false, t0, utc)!!
        assertEquals("STN → DUB (expected)", elsewhere.label)
        assertEquals("Expected · published route, confidence not measured", elsewhere.basis)
    }

    @Test
    fun anObservedLandingAlwaysWinsOverAPrediction() {
        // The backend sends none for a landed flight; one that slipped through must still lose.
        val landed = leg(destination = dub).copy(predicted = learned())
        val route = flightRoute(scheduled, landed, airports, plane(altFt = 0.0, gsKt = 0.0), true, t0, utc)!!
        assertFalse(route.expected)
        assertTrue(route.observed)
        assertEquals("LHR → DUB", route.label)
        // On the ground with a leg still open, nothing is expected either.
        assertFalse(flightRoute(null, flying(learned()), airports, plane(altFt = 0.0, gsKt = 0.0), true, t0, utc)!!.expected)
    }

    @Test
    fun aPredictionForThePreviousCallsignIsLeftOut() {
        assertNull(flightRoute(null, flying(learned(), callsign = "RYR921"), airports, plane(), false, t0, utc))
    }

    @Test
    fun anExpectedRouteWithoutAnOriginOrAnEtaSaysOnlyWhatItKnows() {
        val route = flightRoute(null, flying(learned(confidence = null, eta = null), origin = null), airports, plane(), false, t0, utc)!!
        assertEquals("? → BCN (expected)", route.label)
        assertNull(route.from)
        assertNull(route.eta)
        assertEquals("Expected · usually flies to BCN · 12 flights heard", route.basis)
        assertEquals(listOf("LEBL"), route.stops)
    }

    @Test
    fun progressToAnExpectedAirportIsFromTheOriginOrFromWhatWasFlown() {
        assertEquals(50, expectedProgressPct(lhr, 0.0, bcn, distanceNm(lhr.lat, lhr.lon, bcn.lat, bcn.lon) / 2))
        assertEquals(0, expectedProgressPct(lhr, 0.0, bcn, 5_000.0))
        assertEquals(100, expectedProgressPct(lhr, 0.0, bcn, 0.0))
        assertEquals(75, expectedProgressPct(null, 3 * 185.2, bcn, 100.0))
        assertNull(expectedProgressPct(null, 0.0, bcn, 0.0))
        assertNull(expectedProgressPct(lhr, 0.0, lhr, 10.0))
        assertNull(expectedProgressPct(lhr, 0.0, bcn, Double.NaN))
    }

    @Test
    fun aFlightInTheAirSaysWhereItIsExpectedInItsRow() {
        assertEquals("In the air, expected BCN", legSummary(flying(learned()), t0 + hour, utc).status)
        assertEquals("LHR → ?", legSummary(flying(learned()), t0 + hour, utc).route)
        assertEquals("In the air", legSummary(flying(null), t0 + hour, utc).status)
    }
}
