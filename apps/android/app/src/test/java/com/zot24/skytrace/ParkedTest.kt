package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ParkedTest {
    private val t0 = 1_800_000_000_000L
    private val hour = 3_600_000L

    /** A row as `parseFeed` makes it from the backend's parked row: stand, last signal and since when. */
    private fun parked(hex: String, lastSignalMs: Long, sinceMs: Long, lat: Double = 28.0) =
        PlaneRow(hex, "IBE123", lat, -16.5, 0.0, 0.0, 90.0, "A320", "EC-ABC", "A3", fixAtMs = lastSignalMs, parkedSinceMs = sinceMs)

    private fun live(hex: String, at: Long, gs: Double = 0.0) =
        PlaneRow(hex, "IBE123", 28.0005, -16.5, 0.0, gs, 90.0, "", "", "", fixAtMs = at)

    private val flying = PlaneRow("bbb222", "TST2", 28.1, -16.4, 35_000.0, 400.0, 90.0, "B738", "N2", "A3")

    @Test
    fun aParkedRowRestsAtItsStandHoweverLongAgoItWasHeard() {
        val fleet = Fleet()
        val now = t0 + 30 * hour
        fleet.accept(listOf(parked("aaa111", t0, t0 - hour), flying), now, fresh = true)
        val rest = fleet.one("aaa111", now)!!
        assertTrue(rest.resting)
        assertEquals(t0 - hour, rest.parkedSinceMs)
        assertEquals(28.0, rest.lat, 0.0)
        assertEquals("A320", rest.typeCode)
        assertEquals(t0, fleet.fixAt("aaa111"))
        // The header counts only the sky; a parked aircraft is not in it.
        assertEquals(1, fleet.freshCount(now))
        // Past the 18 h an aircraft seen landing is kept, the backend still lists it.
        fleet.accept(listOf(parked("aaa111", t0, t0 - hour), flying), now + 5_000L, fresh = true)
        assertTrue(fleet.one("aaa111", now + 60_000L)!!.resting)
        assertEquals(1, fleet.visible(now + 60_000L).count { it.hex == "aaa111" })
    }

    @Test
    fun aParkedAircraftTheBackendStopsListingGoesUnlessItIsAFavourite() {
        val fleet = Fleet()
        fleet.keep(setOf("ccc333"))
        val now = t0 + hour
        fleet.accept(listOf(parked("aaa111", t0, t0), parked("ccc333", t0, t0), flying), now, fresh = true)
        fleet.accept(listOf(flying), now + 5_000L, fresh = true)
        assertNull(fleet.one("aaa111", now + 5_000L))
        assertTrue(fleet.one("ccc333", now + 5_000L)!!.resting)
    }

    @Test
    fun aParkedAircraftHeardAgainIsLiveOnceAndParksAgainWhenQuiet() {
        val fleet = Fleet()
        val now = t0 + 3 * hour
        fleet.accept(listOf(parked("aaa111", t0, t0 - hour)), now, fresh = true)
        // Its transponder comes on at the stand.
        fleet.accept(listOf(live("aaa111", now + 5_000L)), now + 5_000L, fresh = true)
        val heard = fleet.visible(now + 6_000L).filter { it.hex == "aaa111" }
        assertEquals(1, heard.size)
        assertFalse(heard[0].resting)
        assertEquals(0L, heard[0].parkedSinceMs)
        // What the backend knew is kept.
        assertEquals("A320", heard[0].typeCode)
        // Quiet again: the backend lists it parked, the same stay.
        val later = now + 70_000L
        fleet.accept(listOf(parked("aaa111", now + 5_000L, t0 - hour)), later, fresh = true)
        val again = fleet.visible(later).filter { it.hex == "aaa111" }
        assertEquals(1, again.size)
        assertTrue(again[0].resting)
        assertEquals(t0 - hour, again[0].parkedSinceMs)
        // Pushback: live and moving.
        fleet.accept(listOf(live("aaa111", later + 5_000L, gs = 8.0)), later + 5_000L, fresh = true)
        val moving = fleet.one("aaa111", later + 5_000L)!!
        assertFalse(moving.resting)
        assertEquals(8.0, moving.gsKt, 0.0)
    }

    @Test
    fun anOldLookupRowLeavesAParkedFavouriteParked() {
        val fleet = Fleet()
        fleet.keep(setOf("aaa111"))
        val now = t0 + hour
        fleet.accept(listOf(parked("aaa111", now - 90_000L, t0)), now, fresh = true)
        // A hex lookup returns its last fix, 90 s old, without `parked_since`.
        fleet.upsert(listOf(live("aaa111", now - 90_000L)), now + 1_000L, emptySet())
        val still = fleet.one("aaa111", now + 1_000L)!!
        assertTrue(still.resting)
        assertEquals(t0, still.parkedSinceMs)
        // A fresh one means it was heard again.
        fleet.upsert(listOf(live("aaa111", now + 2_000L)), now + 2_000L, emptySet())
        val heard = fleet.one("aaa111", now + 2_000L)!!
        assertFalse(heard.resting)
        assertEquals(0L, heard.parkedSinceMs)
    }

    @Test
    fun withoutParkedSinceAnOldGroundFixRestsAsBefore() {
        // What a release without `parked_since` does with the backend's parked row, and what api.adsb.lol never sends.
        val fleet = Fleet()
        val now = t0 + 3 * hour
        fleet.accept(listOf(parked("aaa111", t0, 0L), flying), now, fresh = true)
        val rest = fleet.one("aaa111", now)!!
        assertTrue(rest.resting)
        assertEquals(0L, rest.parkedSinceMs)
        // Not listed any more, it stays where it was, as an aircraft seen landing does.
        fleet.accept(listOf(flying), now + 5_000L, fresh = true)
        assertTrue(fleet.one("aaa111", now + 5_000L)!!.resting)
        // Gone once its last signal is 18 hours old.
        assertNull(fleet.one("aaa111", t0 + REST_KEEP_MS))
    }
}
