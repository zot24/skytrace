package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class FlightFactsTest {
    /** An adsb.lol row squawking 7700 in a descent, and a row as a backend without the new fields sends it. */
    private val body = """
        {"ac": [
          {"hex": "4ca7b5", "flight": "RYR1AB", "alt_baro": 12000, "gs": 320.0, "track": 90.0, "lat": 50.0, "lon": 8.0,
           "baro_rate": -1856, "geom_rate": -1800, "squawk": "7700", "emergency": "general"},
          {"hex": "400f2a", "flight": "HLE60", "alt_baro": 1000, "gs": 90.0, "track": 20.0, "lat": 51.5, "lon": -0.2},
          {"hex": "3c6444", "alt_baro": 36000, "gs": 450.0, "lat": 48.0, "lon": 11.0, "geom_rate": 64,
           "squawk": "1000", "emergency": "none"}
        ], "now": 1800000000000}
    """.trimIndent()

    @Test
    fun aRowCarriesItsVerticalRateSquawkAndEmergency() {
        val row = parseFeed(body, 1_800_000_000_400L)!!.rows[0]
        assertEquals(-1856.0, row.vertRateFpm!!, 0.0)
        assertEquals("7700", row.squawk)
        assertEquals("general", row.emergency)
    }

    @Test
    fun aRowWithoutTheFieldsHasNone() {
        val row = parseFeed(body, 1_800_000_000_400L)!!.rows[1]
        assertNull(row.vertRateFpm)
        assertEquals("", row.squawk)
        assertEquals("", row.emergency)
        assertNull(verticalRateLabel(row.vertRateFpm))
        assertNull(squawkLabel(row.squawk))
        assertNull(emergencyBanner(row.squawk, row.emergency))
    }

    @Test
    fun theGeometricRateStandsInAndNoEmergencyIsBlank() {
        val row = parseFeed(body, 1_800_000_000_400L)!!.rows[2]
        assertEquals(64.0, row.vertRateFpm!!, 0.0)
        assertEquals("", row.emergency)
    }

    @Test
    fun theFleetKeepsTheFactsAndDropsTheRateOnceResting() {
        val fleet = Fleet()
        val now = 1_800_000_000_400L
        val rows = parseFeed(body, now)!!.rows
        fleet.accept(rows, now, fresh = true)
        val live = fleet.one("4ca7b5", now)!!
        assertEquals(-1856.0, live.vertRateFpm!!, 0.0)
        assertEquals("7700", live.squawk)
        fleet.upsert(emptyList(), now, setOf("4ca7b5"))
        val resting = fleet.one("4ca7b5", now)!!
        assertEquals(true, resting.resting)
        assertNull(resting.vertRateFpm)
        assertEquals("7700", resting.squawk)
    }

    @Test
    fun aRateReadsAsClimbDescentOrLevel() {
        assertEquals("↑ 1,800 ft/min", verticalRateLabel(1792.0))
        assertEquals("↓ 1,850 ft/min", verticalRateLabel(-1856.0))
        assertEquals("Level", verticalRateLabel(64.0))
        assertEquals("Level", verticalRateLabel(-99.0))
        assertEquals("↑ 100 ft/min", verticalRateLabel(100.0))
        assertNull(verticalRateLabel(Double.NaN))
    }

    @Test
    fun onlyAFourDigitOctalCodeIsASquawk() {
        assertEquals("2041", squawkLabel(" 2041 "))
        assertNull(squawkLabel("7800"))
        assertNull(squawkLabel("12"))
        assertNull(squawkLabel(""))
    }

    @Test
    fun theThreeEmergencyCodesRaiseABanner() {
        assertEquals("Squawk 7500 · unlawful interference", emergencyBanner("7500", ""))
        assertEquals("Squawk 7600 · radio failure", emergencyBanner("7600", "nordo"))
        assertEquals("Squawk 7700 · general emergency", emergencyBanner("7700", "general"))
        assertNull(emergencyBanner("7000", ""))
        assertNull(emergencyBanner("2041", "none"))
    }

    @Test
    fun aDeclaredEmergencyWithoutTheCodeStillShows() {
        assertEquals("Emergency · minimum fuel", emergencyBanner("2041", "minfuel"))
        assertNull(emergencyBanner("2041", "lifeguard"))
        assertNull(emergencyBanner("2041", "reserved"))
    }
}
