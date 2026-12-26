package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RestingTest {
    @Test
    fun aGroundAircraftThatLeavesTheFeedStaysWhereItShutDown() {
        val fleet = Fleet()
        val landed = PlaneRow("aaa111", "TST1", 28.0, -16.5, 0.0, 0.0, 90.0, "A320", "N1", "")
        val flying = PlaneRow("bbb222", "TST2", 28.1, -16.4, 35_000.0, 400.0, 90.0, "B738", "N2", "")
        fleet.accept(listOf(landed, flying), 0L, fresh = true)
        fleet.accept(listOf(flying), 1_000L, fresh = true)
        val rest = fleet.one("aaa111", 1_000L)!!
        assertTrue(rest.resting)
        assertEquals(28.0, rest.lat, 1e-9)
        assertEquals(-16.5, rest.lon, 1e-9)
        assertEquals(28.0, fleet.one("aaa111", 30_000L)!!.lat, 1e-9)
        assertEquals(-16.5, fleet.one("aaa111", 30_000L)!!.lon, 1e-9)
        assertFalse(fleet.one("bbb222", 1_000L)!!.resting)
    }

    /**
     * AAL94 at JFK on 26 December 2026: last heard taxiing at 00:44 UTC, took off at 00:47 while the app was not
     * polling, and 16 minutes later still rested at the airport under "Took off 00:47 · flying 13 min". The backend
     * listed it neither live there nor parked: `/v2/hex/aa4548` had it at 27,675 ft.
     */
    @Test
    fun aGroundAircraftTheBackendNeverListsParkedDoesNotRestForLong() {
        val t0 = 1_798_245_840_000L
        val minute = 60_000L
        val taxiing = PlaneRow("aa4548", "AAL94", 40.6452, -73.7858, 0.0, 14.0, 222.0, "B772", "N761AJ", "A5", fixAtMs = t0, ground = true)
        val parkedNear = PlaneRow("a8de33", "DAL1883", 40.6403, -73.7742, 0.0, 0.0, 90.0, "B752", "N6710E", "A4", fixAtMs = t0, parkedSinceMs = t0 - minute)
        fun fleetAt(listsParked: Boolean): Fleet {
            val fleet = Fleet()
            fleet.accept(listOf(taxiing, parkedNear), t0, fresh = true, listsParked = listsParked)
            // The next reply leaves it out: it rests where it was, for the minutes a backend takes to park it.
            fleet.accept(listOf(parkedNear), t0 + minute, fresh = true, listsParked = listsParked)
            return fleet
        }
        val fleet = fleetAt(listsParked = true)
        assertTrue(fleet.one("aa4548", t0 + minute)!!.resting)
        assertTrue(fleet.unconfirmed("aa4548", t0 + minute))
        fleet.accept(listOf(parkedNear), t0 + REST_BRIDGE_MS - 1_000L, fresh = true, listsParked = true)
        assertTrue(fleet.one("aa4548", t0 + REST_BRIDGE_MS - 1_000L)!!.resting)
        // Sixteen minutes on the backend still lists it neither live nor parked: it is not there.
        fleet.accept(listOf(parkedNear), t0 + 16 * minute, fresh = true, listsParked = true)
        assertNull(fleet.one("aa4548", t0 + 16 * minute))
        // The one the backend parked stays, and needs no lookup.
        assertTrue(fleet.one("a8de33", t0 + 16 * minute)!!.resting)
        assertFalse(fleet.unconfirmed("a8de33", t0 + 16 * minute))

        // adsb.lol lists no parked aircraft, so there the last fix on the ground is all there is, as before.
        val plain = fleetAt(listsParked = false)
        plain.accept(listOf(parkedNear), t0 + 16 * minute, fresh = true)
        assertTrue(plain.one("aa4548", t0 + 16 * minute)!!.resting)
    }

    @Test
    fun aRestingAircraftKeptOpenIsLiveAgainOnceItsOwnLookupHearsItFlying() {
        val t0 = 1_798_245_840_000L
        val minute = 60_000L
        val taxiing = PlaneRow("aa4548", "AAL94", 40.6452, -73.7858, 0.0, 14.0, 222.0, "B772", "N761AJ", "A5", fixAtMs = t0, ground = true)
        val base = merge(emptyMap(), listOf(taxiing), t0)
        // Open in the sheet, it is kept through the replies that leave it out, however long.
        val kept = merge(base.live, emptyList(), t0 + 16 * minute, keep = setOf("aa4548"), resting = base.resting, listsParked = true)
        val fleet = Fleet()
        fleet.install(kept.live, kept.resting)
        val stale = fleet.one("aa4548", t0 + 16 * minute)!!
        assertTrue(stale.resting)
        assertTrue(fleet.unconfirmed("aa4548", t0 + 16 * minute))
        // `/v2/hex/aa4548` as the backend answered: climbing through 27,675 ft, 13 minutes after take-off.
        val flying = PlaneRow("aa4548", "AAL94", 41.482, -71.911, 27_675.0, 498.0, 52.0, "B772", "N761AJ", "A5", fixAtMs = t0 + 16 * minute - 4_000L, vertRateFpm = 1_600.0)
        fleet.upsert(listOf(flying), t0 + 16 * minute, emptySet())
        val now = fleet.one("aa4548", t0 + 16 * minute)!!
        assertFalse(now.resting)
        assertEquals(27_675.0, now.altFt, 0.0)
        assertEquals(498.0, now.gsKt, 0.0)
        assertFalse(fleet.unconfirmed("aa4548", t0 + 16 * minute))
        // Once the area replies have not listed it for a while, it is asked for again.
        assertTrue(fleet.unconfirmed("aa4548", t0 + 16 * minute + FRESH_MS + 1_000L))
    }

    @Test
    fun anAreaUpdateKeepsAFavouriteUntilItsOwnPollSaysItWentQuiet() {
        val fleet = Fleet()
        fleet.keep(setOf("abc123"))
        fleet.accept(listOf(PlaneRow("abc123", "HELI1", 28.2, -16.3, 800.0, 90.0, 20.0, "R44", "N44", "A7")), 0L, fresh = true)
        fleet.accept(emptyList(), 1_000L, fresh = true)
        val still = fleet.one("abc123", 1_000L)!!
        assertFalse(still.resting)
        val parked = fleet.upsert(emptyList(), 2_000L, setOf("abc123"))
        assertEquals(setOf("abc123"), parked)
        val rest = fleet.one("abc123", 2_000L)!!
        assertTrue(rest.resting)
        assertEquals(28.2, rest.lat, 1e-9)
        assertEquals(-16.3, rest.lon, 1e-9)
        val later = fleet.one("abc123", 30_000L)!!
        assertEquals(28.2, later.lat, 1e-9)
        assertEquals(-16.3, later.lon, 1e-9)
        assertNull(fleet.one("missing", 30_000L))
    }
}
