package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.TimeZone

/** What the app says and opens for an aircraft nobody heard on the ground, and for a flight Skytrace did not hear. */
class InferredLandingTest {
    private val utc = TimeZone.getTimeZone("UTC")
    private val t0 = 1_800_000_000_000L
    private val minute = 60_000L
    private val bru = LegAirport("EBBR", "BRU", 50.9014, 4.4844)
    private val tfs = LegAirport("GCTS", "TFS", 28.0445, -16.5725)

    /** BEL7QJ of 28 December 2026, as skytrace.skylog.lat held it: last heard descending towards Tenerife South. */
    private val unheard = FlightLeg(
        "44cc41-$t0", "44cc41", "BEL7QJ", "OO-SBA", "A20N", LegStatus.LANDED, t0, t0 + minute, null, t0 + 237 * minute, bru, tfs, 39_050, 3232.1,
        landing = Landing.INFERRED, landingBasis = LandingBasis.DESCENT,
    )
    private val heard = unheard.copy(landedMs = t0 + 240 * minute, lastSeenMs = t0 + 240 * minute, landing = Landing.OBSERVED, landingBasis = null)

    @Test
    fun aBoardRowCarriesItsFlight() {
        assertEquals(unheard, arrivalRow(unheard, utc).leg)
        assertTrue(arrivalRow(unheard, utc).inferred)
        assertEquals(heard, arrivalRow(heard, utc).leg)
        assertEquals(heard, departureRow(heard, utc).leg)
        val craft = InferredCraft("44cc41", "BEL7QJ", "OO-SBA", "A20N", "A3", LandingBasis.DESCENT, unheard.lastSeenMs, 5_350, 21.6, unheard)
        val row = inferredGroundRow(craft, t0 + 300 * minute)
        assertEquals(unheard, row.leg)
        assertTrue(row.inferred)
        // A row with no flight, such as an aircraft parked since before the board's window, has none to open.
        assertNull(groundRow(GroundCraft("342189", "", "EC-JEJ", "A321", true, t0, t0, null, null), t0 + minute).leg)
    }

    @Test
    fun aLandingNobodyHeardIsSaidAsOne() {
        assertEquals("Last seen landing at TFS, not heard on the ground. The landing is inferred from its descent towards there.", landingNotice(unheard))
        assertEquals(
            "Last seen landing at TFS, not heard on the ground. The landing is inferred from its approach.",
            landingNotice(unheard.copy(landingBasis = LandingBasis.APPROACH)),
        )
        assertEquals("Last seen landing, not heard on the ground. The landing is inferred.", landingNotice(unheard.copy(destination = null, landingBasis = null)))
        assertNull(landingNotice(heard))
        assertNull(landingNotice(unheard.copy(status = LegStatus.AIRBORNE, landing = null)))
    }

    @Test
    fun aQuietAircraftLastHeardInTheAirIsOnTheFlightThatLandedUnheard() {
        // CFG2KF on 28 December 2026: last signal 17 minutes ago at 1,350 ft, its flight closed as landed at Gran Canaria.
        assertEquals(unheard, currentLeg(listOf(unheard, heard), airborne = true, quiet = true))
        assertEquals("Took off 08:01 · last seen landing at TFS, not heard on the ground", legLine(unheard, t0 + 300 * minute, utc))
        // One that is heard in the air has taken off again: the landed flight is not the one it is on.
        assertNull(currentLeg(listOf(unheard, heard), airborne = true, quiet = false))
        // A landing that was heard is not a flight for an aircraft in the air, quiet or not.
        assertNull(currentLeg(listOf(heard), airborne = true, quiet = true))
        assertEquals(heard, currentLeg(listOf(heard), airborne = false))
        // Its route card never calls the landing observed.
        val fields = listOf(
            Airport("EBBR", "BRU", "Zaventem", 50.9014, 4.4844, "L", "Brussels"),
            Airport("GCTS", "TFS", "Tenerife South", 28.0445, -16.5725, "L", "Tenerife"),
        ).associateBy { it.icao }
        val plane = VisiblePlane("44cc41", "BEL7QJ", "A20N", "OO-SBA", 5_350.0, 250.0, 200.0, 27.86, -16.65, 1f, Silhouette.NARROW_BODY, resting = true)
        val listed = flightRoute(RouteResult(listOf("EBBR", "GCTS"), RouteCredit.VRS), unheard, fields, plane, false, t0 + 300 * minute)!!
        assertEquals("Scheduled route · departure observed, landing inferred", listed.basis)
        val unlisted = flightRoute(null, unheard, fields, plane, false, t0 + 300 * minute)!!
        assertEquals("Observed departure, inferred landing", unlisted.basis)
        assertEquals("Observed route", flightRoute(null, heard, fields, plane, true, t0 + 300 * minute)!!.basis)
    }

    @Test
    fun anAircraftFoundOnlyByItsLastFlightSaysHowThatEnded() {
        val now = t0 + 327 * minute
        assertEquals("A20N · OO-SBA · BRU → TFS · last seen landing at TFS 1 h 30 min ago, not heard on the ground", lastFlightLine(unheard, now))
        assertEquals("A20N · OO-SBA · BRU → TFS · landed at TFS 1 h 27 min ago", lastFlightLine(heard, now))
        val lost = unheard.copy(status = LegStatus.LOST, destination = null, landing = null, landingBasis = null)
        assertEquals("A20N · OO-SBA · BRU → ? · lost contact 1 h 30 min ago", lastFlightLine(lost, now))
        val hit = lastFlightHit(unheard.copy(callsign = ""), now)
        assertEquals("OO-SBA", hit.title)
        assertEquals("44CC41", lastFlightHit(unheard.copy(callsign = "", reg = ""), now).title)
    }

    @Test
    fun onlyAnAddressTheSearchDidNotFindIsAskedForItsFlights() {
        val nothing = SearchReply(listOf("44CC41"), emptyList(), 0, emptyList())
        assertEquals("44cc41", hexForLastFlight("44cc41", nothing))
        assertEquals("44cc41", hexForLastFlight(" 44CC41 ", nothing))
        assertNull(hexForLastFlight("BEL7QJ", nothing))
        assertNull(hexForLastFlight("44cc4", nothing))
        val row = PlaneRow("44cc41", "BEL7QJ", 28.0, -16.5, 0.0, 0.0, 0.0, "A20N", "OO-SBA", "A3", t0)
        assertNull(hexForLastFlight("44cc41", nothing.copy(total = 1, results = listOf(SearchResult(row, ResultState.PARKED, null)))))
        // One the search lists as landed unheard has its flight in the reply already.
        val craft = InferredCraft("44cc41", "BEL7QJ", "OO-SBA", "A20N", "A3", LandingBasis.DESCENT, t0, 5_350, 21.6, null, tfs, "44cc41-$t0")
        assertNull(hexForLastFlight("44cc41", nothing.copy(inferred = listOf(LandedResult(craft, null)))))
    }

    @Test
    fun anArchiveFlightSaysSoInItsReplay() {
        // The licence's notice is in the replay's note whole, as it is under a list.
        assertTrue(ARCHIVE_REPLAY_NOTE.endsWith(ARCHIVE_NOTICE))
        assertTrue(ARCHIVE_REPLAY_NOTE.startsWith("From the adsb.lol archive: Skytrace did not hear this flight."))
    }

    @Test
    fun theWeatherNamesWhoPublishedTheReport() {
        val body = """{"now_ms":1800000000000,"observed_ms":1799998800000,"raw":"GCLP 281330Z 02018KT 9999 FEW030 22/14 Q1024","conditions":"Few clouds",
            "temp_c":22,"source":"NOAA Aviation Weather Center","source_url":"https://aviationweather.gov/"}"""
        val weather = parseWeather(body, t0)!!
        assertEquals("NOAA Aviation Weather Center", weather.source)
        assertEquals("METAR: NOAA Aviation Weather Center", weatherCredit(weather))
        // A backend that names nobody still reads its reports there.
        assertEquals(weatherCredit(weather), weatherCredit(weather.copy(source = "")))
        // The age is of the moment it is asked for, not of the moment the report arrived.
        assertEquals(20, weather.ageMin(t0))
        assertEquals(23, weather.ageMin(t0 + 3 * minute))
    }

    @Test
    fun aLegOfAFlightNumberWithStopsNamesTheWholeRoute() {
        // ETH500 on 28 December 2026: VRS lists Addis Ababa, Rome, Washington, and the flight left Rome.
        val fields = listOf(
            Airport("HAAB", "ADD", "Bole", 8.9779, 38.7993, "L", "Addis Ababa"),
            Airport("LIRF", "FCO", "Fiumicino", 41.8045, 12.252, "L", "Rome"),
            Airport("KIAD", "IAD", "Dulles", 38.9445, -77.4558, "L", "Washington"),
        ).associateBy { it.icao }
        val plane = VisiblePlane("04016a", "ETH500", "A35K", "ET-BAZ", 4_250.0, 133.0, 160.0, 39.0, -77.6, 1f, Silhouette.WIDE_BODY)
        val listed = RouteResult(listOf("HAAB", "LIRF", "KIAD"), RouteCredit.VRS)
        val leg = unheard.copy(
            hex = "04016a", callsign = "ETH500", status = LegStatus.AIRBORNE, origin = LegAirport("LIRF", "FCO", 41.8045, 12.252),
            destination = null, landing = null, landingBasis = null,
        )
        val route = flightRoute(listed, leg, fields, plane, false, t0 + 600 * minute)!!
        assertEquals("FCO → IAD", route.label)
        assertEquals(listOf("LIRF", "KIAD"), route.stops)
        assertEquals("Scheduled route, one leg of ADD → FCO → IAD · departure observed", route.basis)
        // Nobody heard where it left: the card's two ends are those of the whole route, so the line under them names every stop.
        val unseen = flightRoute(listed, null, fields, plane, false, t0)!!
        assertEquals("ADD → FCO → IAD", unseen.label)
        assertEquals("ADD" to "IAD", unseen.from?.code to unseen.to?.code)
        assertEquals("Scheduled route ADD → FCO → IAD, flown one leg at a time", unseen.basis)
        // The same for a leg the backend holds whose take-off nobody heard.
        assertEquals(unseen.basis, flightRoute(listed, leg.copy(origin = null), fields, plane, false, t0)!!.basis)
        // A route of one leg says nothing about legs.
        val direct = flightRoute(RouteResult(listOf("LIRF", "KIAD"), RouteCredit.VRS), leg, fields, plane, false, t0 + 600 * minute)!!
        assertEquals("Scheduled route · departure observed", direct.basis)
        assertEquals("Scheduled route", flightRoute(RouteResult(listOf("LIRF", "KIAD"), RouteCredit.VRS), null, fields, plane, false, t0)!!.basis)
    }
}
