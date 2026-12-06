package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Test

class FeedJsonTest {
    private val serverNow = 1_800_000_000_000L
    private val hour = 3_600_000L

    /** A parked row as the Skytrace backend's `/v2/point` sends it, and a live adsb.lol row. */
    private val body = """
        {"ac": [
          {"hex": "40649f", "flight": "BAW5GU  ", "r": "G-EUYK", "t": "A320", "category": "A3", "alt_baro": "ground",
           "track": 270.0, "lastPosition": {"lat": 51.4745, "lon": -0.4803, "seen_pos": 7200.5},
           "parked_since": ${serverNow - 3 * hour}, "dst": 1.2, "dir": 280.2},
          {"hex": "400F2A", "flight": "HLE60", "t": "EC30", "category": "A7", "alt_baro": 1000, "gs": 90.0, "track": 20.0,
           "lat": 51.5, "lon": -0.2, "seen_pos": 1.5}
        ], "msg": "No error", "now": $serverNow, "total": 2, "ctime": $serverNow}
    """.trimIndent()

    @Test
    fun aParkedRowTakesItsStandAndHowLongItHasStood() {
        val receivedAt = serverNow + 400L
        val parked = parseFeed(body, receivedAt)!!.rows[0]
        assertEquals("BAW5GU", parked.callsign)
        assertEquals(51.4745, parked.lat, 0.0)
        assertEquals(-0.4803, parked.lon, 0.0)
        assertEquals(0.0, parked.altFt, 0.0)
        assertEquals(0.0, parked.gsKt, 0.0)
        assertEquals(270.0, parked.trackDeg, 0.0)
        assertEquals("A3", parked.category)
        // Both times are counted back from the reply's `now`, 400 ms in transit.
        assertEquals(serverNow - 7_200_500L, parked.fixAtMs)
        assertEquals(serverNow - 3 * hour, parked.parkedSinceMs)
    }

    @Test
    fun aRowWithoutParkedSinceIsNotParked() {
        val live = parseFeed(body, serverNow + 400L)!!.rows[1]
        assertEquals("400f2a", live.hex)
        assertEquals(0L, live.parkedSinceMs)
        assertEquals("A7", live.category)
        assertEquals(Silhouette.HELI_MEDIUM, silhouetteFor("EC30", live.category))
    }

    @Test
    fun thePointQuerySitsOnTheViewsCentre() {
        assertEquals("https://x/v2/point/51.500/-0.250/42", planesUrl("https://x/", 51.0, 52.0, -1.0, 0.5))
        // Across the antimeridian the centre is on it, not at Greenwich, in either form the map gives.
        assertEquals("https://x/v2/point/-17.000/180.000/250", planesUrl("https://x", -20.0, -14.0, 175.0, -175.0))
        assertEquals("https://x/v2/point/-17.000/-178.000/250", planesUrl("https://x", -20.0, -14.0, 177.0, 187.0))
        val circle = requestCircle(ViewBox(-20.0, -14.0, 179.0, -179.0))
        assertEquals(180.0, kotlin.math.abs(circle.lon), 1e-9)
        // 2 degrees wide, not 358.
        assertEquals(189.0, circle.radiusNm, 0.0)
    }

    @Test
    fun parkedSinceFollowsThePhoneClockLikeTheFixTimes() {
        // The phone is 5 minutes ahead. Transit is capped at 10 s, and the rest is taken as the clocks' offset.
        val receivedAt = serverNow + 5 * 60_000L
        val parked = parseFeed(body, receivedAt)!!.rows[0]
        assertEquals(3 * hour + 10_000L, receivedAt - parked.parkedSinceMs)
        assertEquals(7_200_500L + 10_000L, receivedAt - parked.fixAtMs)
    }
}
