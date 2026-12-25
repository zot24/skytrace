package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ParkedStateTest {
    private fun plane(altFt: Double, gsKt: Double, ground: Boolean = false, resting: Boolean = false, parkedSinceMs: Long = 0L) =
        VisiblePlane("aaa111", "TST1", "A320", "N1", altFt, gsKt, 40.0, 40.6413, -73.7781, 1f, Silhouette.NARROW_BODY, resting, parkedSinceMs, ground = ground)

    @Test
    fun anAircraftOnShortFinalIsNeitherParkedNorOnTheGround() {
        val final = plane(altFt = 400.0, gsKt = 135.0)
        assertFalse(isParked(final))
        assertFalse(isGrounded(final))
        // Over the threshold a barometric height can read under 50 ft: on the ground by height, but not parked.
        assertFalse(isParked(plane(altFt = 30.0, gsKt = 130.0)))
    }

    @Test
    fun anAircraftJustAfterTakeOffIsNotParked() {
        assertFalse(isParked(plane(altFt = 600.0, gsKt = 155.0)))
        assertFalse(isParked(plane(altFt = 0.0, gsKt = 150.0, ground = true)))
    }

    @Test
    fun aTaxiingAircraftIsOnTheGroundButNotParked() {
        val taxi = plane(altFt = 0.0, gsKt = 14.0, ground = true)
        assertTrue(isGrounded(taxi))
        assertFalse(isParked(taxi))
    }

    @Test
    fun theFeedsGroundFlagWithNoSpeedIsParked() {
        assertTrue(isParked(plane(altFt = 0.0, gsKt = 0.0, ground = true)))
        assertTrue(isParked(plane(altFt = 0.0, gsKt = 1.5, ground = true)))
    }

    @Test
    fun withoutAGroundFlagOnlyALowStandstillIsParked() {
        assertTrue(isParked(plane(altFt = 20.0, gsKt = 0.0)))
        // A helicopter hovering at 200 ft stands still, and is not parked.
        assertFalse(isParked(plane(altFt = 200.0, gsKt = 0.0)))
    }

    @Test
    fun theBackendsParkedStateAndARestingFixAreParkedWhateverTheLastRowSaid() {
        assertTrue(isParked(plane(altFt = 900.0, gsKt = 0.0, resting = true)))
        assertTrue(isParked(plane(altFt = 0.0, gsKt = 0.0, parkedSinceMs = 1_800_000_000_000L)))
        assertTrue(isGrounded(plane(altFt = 900.0, gsKt = 0.0, resting = true)))
    }

    @Test
    fun theFeedsGroundWordIsReadFromTheRow() {
        val json = """{"now": 1800000000000, "ac": [
            {"hex": "aaa111", "alt_baro": "ground", "gs": 0.0, "lat": 40.64, "lon": -73.77, "seen_pos": 1.0},
            {"hex": "bbb222", "alt_baro": 350, "gs": 132.0, "lat": 40.62, "lon": -73.75, "seen_pos": 1.0}
        ]}"""
        val rows = parseFeed(json, 1_800_000_000_500L)!!.rows.associateBy { it.hex }
        assertTrue(rows.getValue("aaa111").ground)
        assertFalse(rows.getValue("bbb222").ground)
        val fleet = Fleet()
        fleet.accept(rows.values.toList(), 1_800_000_000_500L, fresh = true)
        val seen = fleet.visible(1_800_000_000_600L).associateBy { it.hex }
        assertEquals(listOf(true, false), listOf(isParked(seen.getValue("aaa111")), isParked(seen.getValue("bbb222"))))
    }

    @Test
    fun anAircraftOnShortFinalIsNotFannedOutWithTheApron() {
        val stands = listOf(
            plane(0.0, 0.0, ground = true).copy(hex = "s1"),
            plane(0.0, 0.0, ground = true).copy(hex = "s2"),
        )
        val final = plane(altFt = 300.0, gsKt = 135.0).copy(hex = "fin")
        val out = spreadGround(stands + final, 15.0).associateBy { it.hex }
        assertEquals(final, out.getValue("fin"))
        assertTrue(out.getValue("s1").lat != stands[0].lat || out.getValue("s1").lon != stands[0].lon)
    }
}
