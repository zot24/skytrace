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
    @Test
    fun aCallsignOfFillerIsNoCallsignWhicheverReplyCarriesIt() {
        for (junk in listOf("", " ", "        ", "00000000", "0", " 000 ", "@@@@@@@@", "????????", "--------", "________", "........", "0-0 0")) {
            assertEquals(junk, "", cleanCallsign(junk))
        }
        for ((given, kept) in listOf("RYR922  " to "RYR922", " N100AB" to "N100AB", "1" to "1", "A0" to "A0", "0001" to "0001", "A@B " to "A@B")) {
            assertEquals(kept, cleanCallsign(given))
        }
        // adsb.lol and an older backend still send them: the label falls back to the registration, or to nothing.
        val point = """{"now":5,"ac":[{"hex":"aaaaaa","flight":"00000000","r":"EC-ZZZ","lat":1,"lon":1},{"hex":"bbbbbb","flight":"@@@@@@@@","lat":1,"lon":1},
            {"hex":"cccccc","flight":"IBE04FR ","lat":1,"lon":1},{"hex":"dddddd","flight":"        ","lat":1,"lon":1}]}"""
        assertEquals(listOf("", "", "IBE04FR", ""), parseFeed(point, 5L)!!.rows.map { it.callsign })
        val alerts = """{"now_ms":5,"count":1,"aircraft":[{"icao":"aaaaaa","callsign":"00000000","lat":1,"lon":1,"fix_ms":5,"squawk":"7700","emergency":"general"}]}"""
        assertEquals(listOf(""), parseEmergencies(alerts, 5L)!!.map { it.callsign })
        val found = """{"now_ms":5,"q":"ECZZZ","total":1,"results":[{"icao":"aaaaaa","callsign":"--------","reg":"EC-ZZZ","state":"live","lat":1,"lon":1,"fix_ms":5,"age_s":0,"match":"exact","field":"reg"}]}"""
        assertEquals(listOf(""), parseSearch(found, 5L)!!.results.map { it.row.callsign })
        val leg = org.json.JSONObject("""{"id":"aaaaaa-5","icao":"aaaaaa","callsign":"00000000","status":"landed","first_seen_ms":5,"last_seen_ms":9,"last":{"lat":1,"lon":1,"alt_ft":0}}""")
        assertEquals("", parseLeg(leg)!!.callsign)
        val board = """{"now_ms":5,"airport":{"icao":"LEBL","iata":"BCN","lat":41.3,"lon":2.1},"counts":{"arrivals":0,"inbound":0,"departures":0,"ground":1},
            "arrivals":[],"inbound":[],"departures":[],"ground":[{"icao":"aaaaaa","callsign":"00000000","reg":"EC-ZZZ","state":"parked","lat":41.3,"lon":2.1,"since_ms":3,"last_seen_ms":4}]}"""
        assertEquals(listOf(""), parseBoard(board, "LEBL")!!.ground.map { it.callsign })
    }
}
