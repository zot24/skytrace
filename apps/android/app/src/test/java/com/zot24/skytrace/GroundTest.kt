package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class GroundTest {
    private val jfk = Airport("KJFK", "JFK", "John F Kennedy", 40.6413, -73.7781, "L", "New York")
    private val lga = Airport("KLGA", "LGA", "LaGuardia", 40.7769, -73.8740, "L", "New York")
    private val airports = AirportGrid(listOf(jfk, lga))

    private fun parked(hex: String, lat: Double, lon: Double) =
        VisiblePlane(hex, "", "A320", "", 0.0, 0.0, 0.0, lat, lon, REST_OPACITY, Silhouette.NARROW_BODY, resting = true)

    private fun flying(hex: String, lat: Double, lon: Double, altFt: Double = 3_000.0, gsKt: Double = 180.0) =
        VisiblePlane(hex, "", "A320", "", altFt, gsKt, 0.0, lat, lon, 1f, Silhouette.NARROW_BODY)

    /** Forty aircraft on stands 60 m apart, in rows of eight. */
    private fun apron(at: Airport, prefix: String, count: Int = 40) = (0 until count).map {
        parked("$prefix%03d".format(it), at.lat + (it / 8) * 5.4e-4, at.lon + (it % 8) * 7.1e-4)
    }

    @Test
    fun atLowZoomABusyAirportsParkedAircraftAreOneMarkerWithTheirCount() {
        val overhead = flying("fly", jfk.lat, jfk.lon)
        val final = flying("fin", jfk.lat + 0.01, jfk.lon, altFt = 350.0, gsKt = 135.0)
        val taxi = flying("taxi", jfk.lat, jfk.lon, altFt = 0.0, gsKt = 15.0).copy(ground = true)
        val out = collapseParked(apron(jfk, "j") + apron(lga, "l", 12) + overhead + final + taxi, 8.0, emptySet(), airports)
        assertEquals(listOf("fly", "fin"), out.planes.map { it.hex })
        assertEquals(mapOf("KJFK" to 41, "KLGA" to 12), out.markers.associate { it.icao to it.count })
        val marker = out.markers.first { it.icao == "KJFK" }
        assertTrue(distanceNm(marker.lat, marker.lon, jfk.lat, jfk.lon) < 1.0)
    }

    @Test
    fun aLoneParkedAircraftAwayFromAnyAirportIsADotOfOne() {
        val strip = parked("solo", 41.9, -72.1)
        val out = collapseParked(listOf(strip), 9.0, emptySet(), airports)
        assertEquals(emptyList<VisiblePlane>(), out.planes)
        assertEquals(listOf(ParkedMarker(41.9, -72.1, 1, "")), out.markers)
    }

    @Test
    fun theOpenAircraftAndFavouritesStayIconsInACollapsedApron() {
        val out = collapseParked(apron(jfk, "j"), 8.0, setOf("j007"), airports)
        assertEquals(listOf("j007"), out.planes.map { it.hex })
        assertEquals(39, out.markers.single().count)
    }

    @Test
    fun atMidZoomParkedIconsAreThinnedSoNoTwoOverlapAndTheSameOnesStay() {
        val planes = apron(jfk, "j")
        for (zoom in listOf(11.0, 12.0, 13.0, 13.9)) {
            val out = collapseParked(planes, zoom, emptySet(), airports)
            assertEquals(emptyList<ParkedMarker>(), out.markers)
            val gapM = PARKED_GAP_DP * metresPerDp(jfk.lat, zoom)
            for (i in out.planes.indices) for (j in i + 1 until out.planes.size) {
                val a = out.planes[i]
                val b = out.planes[j]
                val metres = distanceNm(a.lat, a.lon, b.lat, b.lon) * 1852.0
                assertTrue("${a.hex}-${b.hex} at zoom $zoom only $metres m apart", metres >= gapM * 0.98)
            }
            assertTrue("zoom $zoom keeps ${out.planes.size}", out.planes.size in 1 until planes.size)
            assertEquals("j000", out.planes.first().hex)
            // The order the feed lists them in does not change which ones are drawn.
            assertEquals(out.planes.map { it.hex }.toSet(), collapseParked(planes.reversed(), zoom, emptySet(), airports).planes.map { it.hex }.toSet())
        }
        // Closer in, more of them fit.
        val far = collapseParked(planes, 11.0, emptySet(), airports).planes.size
        val near = collapseParked(planes, 13.5, emptySet(), airports).planes.size
        assertTrue("$far at 11, $near at 13.5", far < near)
    }

    @Test
    fun thinningNeverDropsFlyingTaxiingOrPinnedAircraft() {
        val taxi = flying("taxi", jfk.lat, jfk.lon, altFt = 0.0, gsKt = 15.0).copy(ground = true)
        val final = flying("fin", jfk.lat, jfk.lon, altFt = 300.0, gsKt = 135.0)
        val out = collapseParked(apron(jfk, "j") + taxi + final, 11.0, setOf("j001"), airports).planes.map { it.hex }
        assertTrue(out.containsAll(listOf("taxi", "fin", "j001")))
    }

    /** A taxiing aircraft is always drawn, so a parked icon it would lie on is not. One a little further off stays. */
    @Test
    fun aParkedIconGivesWayToATaxiingAircraftBesideIt() {
        val zoom = 12.0
        val dp = metresPerDp(jfk.lat, zoom) / 111_320.0
        val beside = parked("near", jfk.lat + (TAXI_GAP_DP - 2) * dp, jfk.lon)
        val apart = parked("apart", jfk.lat - (TAXI_GAP_DP + 2) * dp, jfk.lon)
        val taxi = flying("taxi", jfk.lat, jfk.lon, altFt = 0.0, gsKt = 15.0).copy(ground = true)
        assertEquals(listOf("apart", "taxi"), collapseParked(listOf(beside, apart, taxi), zoom, emptySet(), airports).planes.map { it.hex })
        // Flying over the apron hides nothing, and neither does the taxiing aircraft once every stand is drawn.
        val over = flying("over", jfk.lat, jfk.lon)
        assertEquals(3, collapseParked(listOf(beside, apart, over), zoom, emptySet(), airports).planes.size)
        assertEquals(3, collapseParked(listOf(beside, apart, taxi), PARKED_EXPAND_ZOOM, emptySet(), airports).planes.size)
    }

    @Test
    fun fromTheExpandZoomEveryParkedAircraftIsAnIcon() {
        val planes = apron(jfk, "j")
        val out = collapseParked(planes, PARKED_EXPAND_ZOOM, emptySet(), airports)
        assertEquals(planes, out.planes)
        assertEquals(emptyList<ParkedMarker>(), out.markers)
    }

    @Test
    fun markersAreWrittenAsPointsWithTheirCount() {
        val out = StringBuilder()
        appendParkedJson(out, listOf(ParkedMarker(40.5, -73.5, 12, "KJFK"), ParkedMarker(41.0, -72.0, 1, "")))
        assertEquals(
            """{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":12,"icao":"KJFK"},"geometry":{"type":"Point","coordinates":[-73.5,40.5]}},""" +
                """{"type":"Feature","properties":{"n":1,"icao":""},"geometry":{"type":"Point","coordinates":[-72.0,41.0]}}]}""",
            out.toString(),
        )
    }
}
