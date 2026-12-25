package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class EmergenciesTest {
    private val serverNow = 1_795_826_481_001L

    /** Rows in the shape of the backend's README: keys the aircraft did not send are absent. */
    private val body = """
        {"now_ms": $serverNow, "count": 4, "aircraft": [
         {"icao":"4CA6FB","callsign":"RYR922","reg":"EI-DYX","type":"B738","lat":51.559071,"lon":-3.055878,"alt_ft":32650,"ground":false,
          "gs_kt":484.5,"track":102.5,"fix_ms":${serverNow - 5_116},"src":"adsb.fi","kind":"adsb","state":"moving",
          "squawk":"7700","emergency":"general","vert_rate_fpm":-1024},
         {"icao":"40649f","callsign":"BAW5GU","reg":"G-EUYK","type":"A320","lat":51.47,"lon":-0.48,"alt_ft":null,"ground":true,
          "gs_kt":0.0,"track":270.0,"fix_ms":${serverNow - 60_000},"squawk":"7600","emergency":"nordo"},
         {"icao":"3c6444","callsign":"CHX12","reg":"D-HDSA","type":"EC35","lat":50.1,"lon":8.6,"alt_ft":1500,"ground":false,
          "gs_kt":110.0,"track":10.0,"fix_ms":${serverNow - 2_000},"squawk":"0020","emergency":"lifeguard"},
         {"icao":"425957","callsign":"SQUID32","reg":"GND","type":"GND","lat":51.477482,"lon":-0.48917,"alt_ft":null,"ground":true,
          "gs_kt":0.8,"track":95.6,"fix_ms":${serverNow - 1_000},"squawk":"7700","emergency":"general","class":"vehicle"}
        ]}
    """.trimIndent()

    @Test
    fun rowsAreReadOntoThePhonesClockAndVehiclesAreLeftOut() {
        val rows = parseEmergencies(body, serverNow + 400L)!!
        assertEquals(listOf("4ca6fb", "40649f", "3c6444"), rows.map { it.hex })
        val first = rows[0]
        assertEquals("RYR922", first.callsign)
        assertEquals(32_650.0, first.altFt, 0.0)
        assertEquals(484.5, first.gsKt, 0.0)
        assertEquals("7700", first.squawk)
        assertEquals("general", first.emergency)
        assertEquals(-1024.0, first.vertRateFpm!!, 0.0)
        // 5,116 ms before the server's now, which the phone received 400 ms later by its own clock.
        assertEquals(serverNow - 5_116L, first.fixAtMs)
        assertEquals(0.0, rows[1].altFt, 0.0)
        assertNull(rows[1].vertRateFpm)
    }

    @Test
    fun noEmergencyIsAnEmptyListNotAMissingRoute() {
        assertEquals(emptyList<PlaneRow>(), parseEmergencies("""{"now_ms":1795826481001,"count":0,"aircraft":[]}"""))
    }

    @Test
    fun aBodyThatIsNotTheReplyIsNull() {
        assertNull(parseEmergencies("Not Found"))
        assertNull(parseEmergencies("""{"error":"not found"}"""))
        assertNull(parseEmergencies("""{"ac":[]}"""))
    }

    @Test
    fun theListShowsWhatItIsAndWhereAirborneFirst() {
        val list = emergencyRows(parseEmergencies(body, serverNow)!!)
        assertEquals(listOf("RYR922", "BAW5GU"), list.map { it.title })
        assertEquals("Squawk 7700 · general emergency", list[0].what)
        assertEquals("B738 · EI-DYX · 32,650 ft", list[0].line)
        assertEquals("Squawk 7600 · radio failure", list[1].what)
        assertEquals("A320 · G-EUYK · on the ground", list[1].line)
    }

    @Test
    fun anAircraftInTheAirWithoutAnAltitudeIsNotOnTheGround() {
        // Placed by multilateration: the backend holds it in the air and has no altitude or speed for it.
        val mlat = """
            {"now_ms": $serverNow, "count": 2, "aircraft": [
             {"icao":"4ca002","callsign":null,"reg":null,"type":null,"lat":53.1,"lon":-6.0,"alt_ft":null,"ground":false,
              "gs_kt":null,"track":null,"fix_ms":$serverNow,"squawk":"7600","emergency":"nordo"},
             {"icao":"40649f","callsign":"BAW5GU","reg":"G-EUYK","type":"A320","lat":51.47,"lon":-0.48,"alt_ft":null,"ground":true,
              "gs_kt":0.0,"track":270.0,"fix_ms":$serverNow,"squawk":"7600","emergency":"nordo"}
            ]}
        """.trimIndent()
        val rows = parseEmergencies(mlat, serverNow)!!
        assertEquals(listOf(false, true), rows.map { rowOnGround(it) })
        val list = emergencyRows(rows.reversed())
        // In the air first, and its line does not say it is on the ground.
        assertEquals(listOf("4CA002", "BAW5GU"), list.map { it.title })
        assertEquals("in the air, altitude not known", list[0].line)
        assertEquals("A320 · G-EUYK · on the ground", list[1].line)
    }

    @Test
    fun aPriorityFlightIsNotAnEmergency() {
        val rows = parseEmergencies(body, serverNow)!!
        assertTrue(rows.any { it.emergency == "lifeguard" })
        assertTrue(emergencyRows(rows).none { it.row.emergency == "lifeguard" })
    }

    @Test
    fun aRowWithoutNamesFallsBackToItsAddress() {
        val bare = PlaneRow("abc123", "", 1.0, 2.0, 5_000.0, 200.0, 0.0, "", "", "", squawk = "7500")
        val row = emergencyRows(listOf(bare)).single()
        assertEquals("ABC123", row.title)
        assertEquals("Squawk 7500 · unlawful interference", row.what)
        assertEquals("5,000 ft", row.line)
    }

    @Test
    fun theUrlIsTheBackendsRoute() {
        assertEquals("https://x.test/v1/emergencies", emergenciesUrl("https://x.test/"))
    }
}
