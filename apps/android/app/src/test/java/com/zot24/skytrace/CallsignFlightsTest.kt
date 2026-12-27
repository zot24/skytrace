package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class CallsignFlightsTest {
    private fun leg(hex: String, status: LegStatus, reg: String = "EI-DEO", type: String = "A320", first: Long = 1_800_000_000_000L) =
        FlightLeg("$hex-$first", hex, "EIN154", reg, type, status, first, first + 60_000L, null, first + 3_600_000L, null, null, 23_000, 450.0)

    @Test
    fun theUrlTakesACallsignAndNothingElse() {
        assertEquals("https://skytrace.skylog.lat/v1/callsign/EIN154/flights?limit=6", callsignFlightsUrl("https://skytrace.skylog.lat/", "EIN154"))
        assertEquals("http://10.0.2.2:8787/v1/callsign/EZY12KP/flights?limit=3", callsignFlightsUrl("http://10.0.2.2:8787", " ezy12kp ", 3))
        assertEquals("https://x.test/v1/callsign/BA117/flights?limit=6", callsignFlightsUrl("https://x.test", "ba 117"))
        assertNull(callsignFlightsUrl("https://x.test", ""))
        assertNull(callsignFlightsUrl("https://x.test", "A"))
        assertNull(callsignFlightsUrl("https://x.test", "TOOLONGCALLSIGN"))
        assertNull(callsignFlightsUrl("https://x.test", "../v1/stats"))
        assertNull(callsignFlightsUrl("https://x.test", "EIN154?x=1"))
        assertNull(callsignFlightsUrl("https://x.test", "EIN/154"))
    }

    /** The reply as `backend/README.md` gives it. It carries the same legs as an aircraft's own list. */
    @Test
    fun theReplyIsReadAsAListOfLegs() {
        val body = """{"callsign":"BA117","tried":["BA117","BAW117","SHT117"],"now_ms":1800007740000,"count":2,"flights":[
            {"id":"4ca6fb-1800000000000","icao":"4ca6fb","callsign":"BAW117","reg":"G-XWBA","type":"A35K","status":"landed","first_seen_ms":1800000000000,"takeoff_ms":1800000060000,"takeoff_observed":true,"landed_ms":1800007500000,"landing_observed":true,"last_seen_ms":1800007500000,"origin":{"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599},"destination":{"icao":"KJFK","iata":"JFK","lat":40.6398,"lon":-73.7789},"max_alt_ft":36000,"distance_km":5540.1,"touch_and_goes":0,"last":{"lat":40.6398,"lon":-73.7789,"alt_ft":0}},
            {"id":"406d8a-1799900000000","icao":"406d8a","callsign":"BAW117","reg":null,"type":null,"status":"lost","first_seen_ms":1799900000000,"takeoff_ms":null,"takeoff_observed":false,"landed_ms":null,"landing_observed":false,"last_seen_ms":1799903600000,"origin":null,"destination":null,"max_alt_ft":null,"distance_km":812.0,"touch_and_goes":0,"last":{"lat":51.0,"lon":-12.0,"alt_ft":38000}}]}"""
        val legs = parseFlights(body)!!
        assertEquals(listOf("4ca6fb", "406d8a"), legs.map { it.hex })
        assertEquals(listOf("G-XWBA · A35K", "406D8A"), legs.map { legAircraft(it) })
        assertEquals("LHR → JFK", legSummary(legs[0], 1_800_007_740_000L).route)
        assertEquals(LegStatus.LOST, legs[1].status)
    }

    @Test
    fun a404PageOrAnErrorBodyIsNotAList() {
        assertNull(parseFlights("not found"))
        assertNull(parseFlights("""{"error":"no such route"}"""))
        assertNull(pastCallsignFlights(null, "4ca7b5"))
    }

    @Test
    fun theFlightTheOpenAircraftIsOnNowIsLeftOutAndAnEmptyListHidesTheHeading() {
        val mine = leg("4ca7b5", LegStatus.AIRBORNE)
        val minePast = leg("4ca7b5", LegStatus.LANDED, first = 1_799_900_000_000L)
        val other = leg("4ca9cd", LegStatus.AIRBORNE)
        assertEquals(listOf(minePast, other), pastCallsignFlights(listOf(mine, minePast, other), "4ca7b5"))
        assertNull(pastCallsignFlights(listOf(mine), "4ca7b5"))
        assertNull(pastCallsignFlights(emptyList(), "4ca7b5"))
        // Every flight loaded is listed: the first page is FLIGHT_ROWS long, and each earlier page adds to it.
        assertEquals(9, pastCallsignFlights(List(9) { leg("4ca9cd", LegStatus.LANDED, first = 1_799_000_000_000L + it) }, "4ca7b5")!!.size)
    }

    @Test
    fun aRowNamesTheAircraftThatFlewIt() {
        assertEquals("EI-DEO · A320", legAircraft(leg("4ca9cd", LegStatus.LANDED)))
        assertEquals("EI-DEO", legAircraft(leg("4ca9cd", LegStatus.LANDED, type = "")))
        assertEquals("4CA9CD", legAircraft(leg("4ca9cd", LegStatus.LANDED, reg = "", type = " ")))
    }
}
