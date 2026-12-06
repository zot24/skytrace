package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LocateTest {
    @Test
    fun aWideOrVeryCloseViewGoesToZoomNineAndANearbyZoomIsKept() {
        assertEquals(9.0, locateZoom(null), 0.0)
        assertEquals(9.0, locateZoom(4.0), 0.0)
        assertEquals(10.5, locateZoom(10.5), 0.0)
        assertEquals(12.0, locateZoom(12.0), 0.0)
        assertEquals(9.0, locateZoom(15.0), 0.0)
    }

    @Test
    fun asksFusedThenNetworkThenGpsAndNeverPassive() {
        assertEquals(listOf("fused", "network", "gps"), locateProviders(listOf("passive", "gps", "network", "fused")))
        // Coarse permission alone below Android 12: Android lists no GPS.
        assertEquals(listOf("network"), locateProviders(listOf("passive", "network")))
        assertEquals(emptyList<String>(), locateProviders(listOf("passive")))
    }

    @Test
    fun takesTheNewestFixWithinTheAgeAndTheSharperOfATie() {
        val now = 10_000_000L
        val old = DeviceFix(1.0, 1.0, 50f, now - 20 * 60_000L)
        val recent = DeviceFix(2.0, 2.0, 2_000f, now - 30_000L)
        val sharper = DeviceFix(3.0, 3.0, 100f, now - 30_000L)
        assertEquals(sharper, freshestFix(listOf(old, recent, sharper), now, RECENT_FIX_MS))
        assertNull(freshestFix(listOf(old), now, RECENT_FIX_MS))
        assertEquals(old, freshestFix(listOf(old), now, OLD_FIX_MS))
        // A fix stamped after now (another boot's clock) is not trusted.
        assertNull(freshestFix(listOf(DeviceFix(0.0, 0.0, 10f, now + 5_000L)), now, OLD_FIX_MS))
    }

    @Test
    fun saysWhatWentWrongAndOffersSettingsWhereTheyHelp() {
        assertNull(locateNote(LocateState.Idle))
        assertNull(locateNote(LocateState.Centred()))
        assertEquals("Finding your location…" to null, locateNote(LocateState.Finding))
        assertEquals("Last known position, 12 min old" to null, locateNote(LocateState.Centred(12)))
        assertEquals("Settings", locateNote(LocateState.NotAllowed)!!.second)
        assertEquals("Settings", locateNote(LocateState.Off)!!.second)
        assertNull(locateNote(LocateState.NoFix)!!.second)
    }

    @Test
    fun staysCentredUntilTheCameraMovesAwayFromThePhone() {
        val view = portrait(51.5, -0.12, 9.0)
        assertTrue(nearCentre(view, 51.5, -0.12, 51.5, -0.12))
        // The header and a sheet pad the camera, so its target is not the view's middle; it is still centred.
        assertTrue(nearCentre(view, 51.45, -0.12, 51.45, -0.12))
        assertFalse(nearCentre(view, 51.8, -0.12, 51.5, -0.12))
        assertFalse(nearCentre(view, 51.5, 0.2, 51.5, -0.12))
        assertTrue(nearCentre(ViewBox(-18.0, -17.0, 179.5, -179.5), -17.5, 179.99, -17.5, -179.99))
    }

    @Test
    fun theHaloCoversTheFixesAccuracyOnTheGround() {
        // At the equator one zoom-0 pixel is 78.3 km.
        assertEquals(1.0, haloRadiusAtZoom0(78_271.52f, 0.0), 1e-4)
        assertEquals(2.0, haloRadiusAtZoom0(78_271.52f, 60.0), 1e-4)
    }
}
