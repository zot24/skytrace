package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class DeclutterTest {
    private val canaries = ViewBox(24.0, 32.0, -19.0, -13.0)
    private val tfs = Airport("GCTS", "TFS", "Tenerife Sur", 28.0445, -16.5725, "L", "Tenerife")
    private val airports = AirportGrid(listOf(tfs))

    private fun plane(hex: String, lat: Double, lon: Double, altFt: Double = 35_000.0, gsKt: Double = 450.0) =
        VisiblePlane(hex, "", "", "", altFt, gsKt, 0.0, lat, lon, 1f, Silhouette.NARROW_BODY)

    private fun cluster(count: Int) = (0 until count).map { plane("c%04d".format(it), 28.0 + it * 1e-4, -16.0) }

    private fun drawn(planes: List<VisiblePlane>, zoom: Double) = declutter(planes, canaries, zoom, emptySet(), airports).map { it.hex }.toSet()

    @Test
    fun aSparseViewDrawsEveryPlaneEvenWhenTheyShareAGridCell() {
        assertEquals(THIN_FROM_PLANES - 1, drawn(cluster(THIN_FROM_PLANES - 1), 6.0).size)
    }

    @Test
    fun aCrowdedViewStillKeepsOnePlanePerGridCell() {
        assertEquals(1, drawn(cluster(THIN_FROM_PLANES), 6.0).size)
    }

    @Test
    fun aHelicopterShowsAwayFromAirportsBelowGroundZoom() {
        val heli = plane("heli", 29.5, -18.0, altFt = 500.0, gsKt = 90.0).copy(silhouette = Silhouette.HELI_LIGHT)
        assertEquals(setOf("heli"), drawn(listOf(heli), 9.0))
    }

    @Test
    fun aCrowdedViewKeepsHelicoptersAsWellAsOnePlanePerCell() {
        val heli = plane("heli", 28.0, -16.0, altFt = 500.0, gsKt = 90.0).copy(silhouette = Silhouette.HELI_MEDIUM)
        val ids = drawn(cluster(THIN_FROM_PLANES) + heli, 6.0)
        assertEquals(true, "heli" in ids)
        assertEquals(2, ids.size)
    }

    @Test
    fun aRestingAircraftStaysVisibleAwayFromAirports() {
        val rest = plane("rest", 29.5, -18.0, altFt = 0.0, gsKt = 0.0).copy(resting = true)
        assertEquals(setOf("rest"), drawn(listOf(rest), 9.0))
    }

    @Test
    fun groundTrafficShowsNearAnAirportAndHidesElsewhereBelowGroundZoom() {
        val taxiing = plane("near", 28.05, -16.58, altFt = 0.0, gsKt = 14.0)
        val parked = plane("apron", 28.045, -16.572, altFt = 0.0, gsKt = 0.0)
        val faraway = plane("far", 29.5, -18.0, altFt = 0.0, gsKt = 14.0)
        assertEquals(setOf("near", "apron"), drawn(listOf(taxiing, parked, faraway), 9.0))
        assertEquals(setOf("near", "apron", "far"), drawn(listOf(taxiing, parked, faraway), GROUND_ZOOM))
    }

    @Test
    fun lowSlowFlyingTrafficStaysOnTheMapAwayFromAirports() {
        val lowAndSlow = plane("low", 29.5, -18.0, altFt = 900.0, gsKt = 140.0)
        assertEquals(setOf("low"), drawn(listOf(lowAndSlow), 9.0))
    }

    @Test
    fun theOnGroundOptionShowsAircraftWaitingAwayFromAirports() {
        val waiting = plane("wait", 29.5, -18.0, altFt = 0.0, gsKt = 0.0)
        val flying = plane("fly", 29.5, -18.0)
        assertEquals(emptySet<String>(), drawn(listOf(waiting), 9.0))
        val kept = planesForFrame(listOf(waiting, flying), setOf(TypeChip.GROUND), null, emptySet(), emptySet())
        assertEquals(listOf("wait"), kept.map { it.hex })
        val shown = declutter(kept, canaries, 9.0, emptySet(), airports, showGround = true)
        assertEquals(setOf("wait"), shown.map { it.hex }.toSet())
    }

    @Test
    fun parkedPlanesOnOneStandAreSpreadApartAndAirborneOnesStayPut() {
        val a = plane("ana109", 40.6413, -73.7781, altFt = 0.0, gsKt = 0.0)
        val b = plane("rpa5822", 40.6413, -73.7781, altFt = 0.0, gsKt = 2.0)
        val c = plane("c", 40.64131, -73.77811, altFt = 0.0, gsKt = 0.0)
        val overhead = plane("high", 40.6413, -73.7781)
        val zoom = 14.0
        val out = spreadGround(listOf(a, b, c, overhead), zoom).associateBy { it.hex }
        val gapM = GROUND_SPREAD_DP * 40_075_016.686 * Math.cos(Math.toRadians(40.6413)) / (512.0 * Math.pow(2.0, zoom))
        val parked = listOf("ana109", "rpa5822", "c").map { out.getValue(it) }
        for (i in parked.indices) for (j in i + 1 until parked.size) {
            val metres = distanceNm(parked[i].lat, parked[i].lon, parked[j].lat, parked[j].lon) * 1852.0
            assertTrue("$i-$j only $metres m apart", metres >= gapM * 0.99)
        }
        assertEquals(overhead, out.getValue("high"))
    }

    @Test
    fun parkedPlanesAlreadyApartAreLeftAlone() {
        val planes = listOf(plane("a", 28.0445, -16.5725, 0.0, 0.0), plane("b", 28.0500, -16.5600, 0.0, 0.0))
        assertEquals(planes, spreadGround(planes, 14.0))
    }

    @Test
    fun parkedPlanesStayOnTheirRealPositionWhenZoomedOut() {
        val planes = listOf(plane("a", 40.6413, -73.7781, 0.0, 0.0), plane("b", 40.6413, -73.7781, 0.0, 0.0))
        assertEquals(planes, spreadGround(planes, 6.0))
    }

    /** Twenty aircraft at one terminal, seen from far enough out that a ring with room for all would reach the bay. */
    @Test
    fun aFannedOutPlaneStaysNearWhereItStands() {
        val terminal = (0 until 20).map { plane("t%02d".format(it), 40.6413 + it * 2e-4, -73.7781 - it * 2e-4, altFt = 0.0, gsKt = 0.0) }
        for (zoom in listOf(11.0, 12.5, 14.0, 16.0)) {
            val gapM = GROUND_SPREAD_DP * 40_075_016.686 * Math.cos(Math.toRadians(40.6413)) / (512.0 * Math.pow(2.0, zoom))
            val most = minOf(gapM, GROUND_SPREAD_MAX_M)
            val out = spreadGround(terminal, zoom).associateBy { it.hex }
            for (was in terminal) {
                val now = out.getValue(was.hex)
                val metres = distanceNm(was.lat, was.lon, now.lat, now.lon) * 1852.0
                assertTrue("${was.hex} at zoom $zoom drawn $metres m away", metres <= most * 1.01)
            }
        }
    }
}
