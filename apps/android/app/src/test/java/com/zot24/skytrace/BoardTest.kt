package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.TimeZone

class BoardTest {
    private val utc = TimeZone.getTimeZone("UTC")
    private val t0 = 1_800_000_000_000L // 08:00:00 UTC
    private val minute = 60_000L

    private val legJson = """
        {"id":"4ca6fb-1800000000000","icao":"4ca6fb","callsign":"RYR922","reg":"EI-DYX","type":"B738","status":"landed",
         "first_seen_ms":1800000000000,"takeoff_ms":1800000060000,"takeoff_observed":true,"landed_ms":1800007500000,
         "landing_observed":true,"last_seen_ms":1800007500000,"origin":{"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599},
         "destination":{"icao":"LEBL","iata":"BCN","lat":41.2971,"lon":2.0785},"max_alt_ft":36000,"distance_km":1147.9,
         "touch_and_goes":0,"last":{"lat":41.2971,"lon":2.0785,"alt_ft":0}}
    """.trimIndent()

    /** The board of the backend's README. */
    private val body = """
        {"now_ms":1800007740000,"airport":{"icao":"LEBL","iata":"BCN","lat":41.2971,"lon":2.0785},"window_ms":43200000,
         "counts":{"arrivals":61,"departures":0,"ground":2},"arrivals":[$legJson],"departures":[],"ground":[
          {"icao":"4ca6fb","callsign":"RYR922","reg":"EI-DYX","type":"B738","category":"A3","state":"active","lat":41.2971,"lon":2.0785,
           "last_seen_ms":1800007680000,"gs_kt":15.0,"flight":$legJson},
          {"icao":"40649F","callsign":"BAW5GU","reg":"G-EUYK","type":"A320","category":"A3","state":"parked","lat":41.2903,"lon":2.0704,
           "since_ms":1800000540000,"last_seen_ms":1800000600000}]}
    """.trimIndent()

    private fun leg(
        status: LegStatus = LegStatus.LANDED,
        takeoff: Long? = t0 + minute,
        landed: Long? = t0 + 125 * minute,
        origin: LegAirport? = LegAirport("EGLL", "LHR", 51.47, -0.46),
        destination: LegAirport? = LegAirport("LEBL", "BCN", 41.3, 2.08),
        callsign: String = "RYR922",
    ) = FlightLeg("4ca6fb-$t0", "4ca6fb", callsign, "EI-DYX", "B738", status, t0, takeoff, landed, landed ?: (t0 + 90 * minute), origin, destination, 36_000, 1147.9)

    @Test
    fun aBoardIsRead() {
        val board = parseBoard(body, "LEBL")!!
        assertEquals("LEBL", board.icao)
        assertEquals(12 * 3_600_000L, board.windowMs)
        assertEquals(61, board.arrivalCount)
        assertEquals(0, board.departureCount)
        assertEquals(2, board.groundCount)
        assertEquals("RYR922", board.arrivals.single().callsign)
        assertTrue(board.departures.isEmpty())
        val (active, parked) = board.ground
        assertEquals(false, active.parked)
        assertEquals(15.0, active.gsKt!!, 0.0)
        assertNull(active.sinceMs)
        assertEquals("4ca6fb-1800000000000", active.flight?.id)
        assertEquals("40649f", parked.hex)
        assertTrue(parked.parked)
        assertEquals(1_800_000_540_000L, parked.sinceMs)
        assertNull(parked.gsKt)
        assertNull(parked.flight)
    }

    @Test
    fun aReplyCutToOneKindStillReads() {
        val board = parseBoard("""{"now_ms":1,"window_ms":43200000,"counts":{"arrivals":3,"departures":4,"ground":5},"arrivals":[$legJson]}""", "LEBL")!!
        assertEquals(1, board.arrivals.size)
        assertEquals(4, board.departureCount)
        assertTrue(board.ground.isEmpty())
    }

    @Test
    fun aBodyThatIsNotABoardIsNull() {
        assertNull(parseBoard("Not Found", "LEBL"))
        assertNull(parseBoard("""{"error":"unknown airport"}""", "LEBL"))
        assertNull(parseBoard("""{"ac":[]}""", "LEBL"))
    }

    @Test
    fun theUrlTakesOnlyAnAirportCode() {
        assertEquals("https://x.test/v1/airports/LEBL/board?limit=20", boardUrl("https://x.test/", " lebl "))
        assertEquals("https://x.test/v1/airports/US-0571/board?limit=5", boardUrl("https://x.test", "US-0571", 5))
        assertNull(boardUrl("https://x.test", "LE/BL"))
        assertNull(boardUrl("https://x.test", ""))
    }

    @Test
    fun anArrivalSaysWhereFromAndWhenItLanded() {
        assertEquals(BoardRow("4ca6fb", "RYR922", "B738", "from LHR", "Landed 10:05", leg = leg()), arrivalRow(leg(), utc))
        // The landing was not heard: the last fix in the air is all there is.
        assertEquals("After 09:30", arrivalRow(leg(landed = null), utc).time)
        // A leg first heard in the air has no origin. The row says so, not "from ?".
        assertEquals("origin not heard", arrivalRow(leg(origin = null), utc).line)
    }

    @Test
    fun aDepartureSaysWhenItLeftAndWhatBecameOfIt() {
        assertEquals(
            BoardRow("4ca6fb", "RYR922", "B738", "in the air", "Left 08:01", leg = leg(status = LegStatus.AIRBORNE, landed = null, destination = null)),
            departureRow(leg(status = LegStatus.AIRBORNE, landed = null, destination = null), utc),
        )
        assertEquals("landed BCN", departureRow(leg(), utc).line)
        // A heliport the app has no entry for is named as the backend named it.
        assertEquals("landed Battersea Heliport", departureRow(leg(destination = LegAirport("EGLW", null, 51.47, -0.18, "Battersea Heliport", "heliport")), utc).line)
        assertEquals("landed", departureRow(leg(destination = null), utc).line)
        assertEquals("lost contact", departureRow(leg(status = LegStatus.LOST, landed = null), utc).line)
        assertEquals("Heard 08:00", departureRow(leg(takeoff = null), utc).time)
    }

    @Test
    fun aRowWithoutACallsignFallsBackToRegistrationThenAddress() {
        assertEquals("EI-DYX", arrivalRow(leg(callsign = ""), utc).title)
        val bare = GroundCraft("4ca6fb", "", "", "", true, t0, t0, null, null)
        assertEquals("4CA6FB", groundRow(bare, t0).title)
        assertEquals("—", groundRow(bare, t0).type)
    }

    @Test
    fun aGroundRowSaysParkedForHowLongOrMovingHowFast() {
        val parked = GroundCraft("40649f", "BAW5GU", "G-EUYK", "A320", true, t0, t0 + minute, null, null)
        assertEquals(BoardRow("40649f", "BAW5GU", "A320", "parked", "3 h 10 min"), groundRow(parked, t0 + 190 * minute))
        val taxiing = GroundCraft("4ca6fb", "RYR922", "EI-DYX", "B738", false, null, t0, 15.4, leg())
        assertEquals(BoardRow("4ca6fb", "RYR922", "B738", "moving · 15 kt", "from LHR", leg = leg()), groundRow(taxiing, t0))
        val held = taxiing.copy(gsKt = 0.4, flight = null)
        assertEquals("stopped", groundRow(held, t0).line)
        assertEquals("", groundRow(held, t0).time)
    }

    // Flights expected here: predictions, kept apart from what was observed.

    private fun inbound(source: PredictedSource, confidence: Double?, eta: Long?) =
        leg(status = LegStatus.AIRBORNE, landed = null, destination = null)
            .copy(predicted = Predicted(LegAirport("LEBL", "BCN", 41.3, 2.08), source, confidence, 12, 412.4, eta))

    @Test
    fun anExpectedArrivalSaysWhatItRestsOnAndWhen() {
        val usual = inboundRow(inbound(PredictedSource.LEARNED, 0.86, t0 + 95 * minute), utc, t0)!!
        assertEquals(BoardRow("4ca6fb", "RYR922", "B738", "from LHR · 86%", "~09:35", expected = true, leg = inbound(PredictedSource.LEARNED, 0.86, t0 + 95 * minute)), usual)
        val published = inboundRow(inbound(PredictedSource.STANDING, null, null), utc)!!
        assertEquals("from LHR · published route", published.line)
        assertEquals("412 km out", published.time)
        // A leg first heard in the air has no origin: the row says what it knows, not "from ?".
        assertEquals("published route", inboundRow(inbound(PredictedSource.STANDING, null, null).copy(origin = null), utc)!!.line)
        assertEquals("usual route · 86%", inboundRow(inbound(PredictedSource.LEARNED, 0.86, null).copy(origin = null), utc)!!.line)
        assertEquals("usual route", inboundRow(inbound(PredictedSource.LEARNED, null, null).copy(origin = null), utc)!!.line)
        assertNull(inboundRow(leg(status = LegStatus.AIRBORNE, landed = null, destination = null), utc))
        // An expected landing whose time has passed is not shown as a time still to come.
        assertEquals("due now", inboundRow(inbound(PredictedSource.LEARNED, 0.86, t0 + 95 * minute), utc, t0 + 96 * minute)!!.time)
        assertEquals("~09:35", inboundRow(inbound(PredictedSource.LEARNED, 0.86, t0 + 95 * minute), utc, t0 + 95 * minute)!!.time)
    }

    @Test
    fun aDepartureInTheAirSaysWhereItIsExpected() {
        assertEquals("expected BCN · 86%", departureRow(inbound(PredictedSource.LEARNED, 0.86, null), utc).line)
        assertEquals("expected BCN · published route", departureRow(inbound(PredictedSource.STANDING, null, null), utc).line)
    }

    @Test
    fun aBoardWithoutPredictionsIsToldApartFromAnEmptyList() {
        val old = parseBoard(body, "LEBL")!!
        assertEquals(false, old.predicts)
        assertTrue(old.inbound.isEmpty())
        assertEquals(0, old.inboundCount)
        val empty = parseBoard(body.replace("\"departures\":[]", "\"departures\":[],\"inbound\":[]"), "LEBL")!!
        assertEquals(true, empty.predicts)
        assertTrue(empty.inbound.isEmpty())
        // A row with no prediction in it is not something to call expected.
        val bare = parseBoard(body.replace("\"departures\":[]", "\"departures\":[],\"inbound\":[$legJson]"), "LEBL")!!
        assertTrue(bare.inbound.isEmpty())
    }
}
