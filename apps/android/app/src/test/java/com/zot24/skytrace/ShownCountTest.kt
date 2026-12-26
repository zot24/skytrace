package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ShownCountTest {
    private val nyc = ViewBox(40.0, 41.0, -74.5, -73.0)
    private val t0 = 1_800_000_000_000L

    private fun plane(hex: String, lat: Double, lon: Double, altFt: Double = 30_000.0, gsKt: Double = 420.0, resting: Boolean = false) =
        VisiblePlane(hex, "", "", "", altFt, gsKt, 0.0, lat, lon, 1f, Silhouette.NARROW_BODY, resting)

    @Test
    fun itCountsWhatIsInTheViewFlyingAndOnTheGroundApart() {
        val planes = listOf(
            plane("fly1", 40.5, -73.8),
            plane("fin", 40.63, -73.77, altFt = 350.0, gsKt = 135.0),
            plane("taxi", 40.64, -73.78, altFt = 0.0, gsKt = 12.0),
            plane("rest", 40.64, -73.78, altFt = 0.0, gsKt = 0.0, resting = true),
            plane("away", 45.0, -73.8),
        )
        assertEquals(ShownCount(flying = 2, ground = 2), countShown(planes, nyc))
        assertEquals(ShownCount(flying = 3, ground = 2), countShown(planes, null))
    }

    @Test
    fun aViewAcrossTheAntimeridianCountsBothSides() {
        val pacific = ViewBox(-10.0, 10.0, 170.0, -170.0)
        val planes = listOf(plane("w", 0.0, 175.0), plane("e", 0.0, -175.0), plane("out", 0.0, 0.0))
        assertEquals(ShownCount(2, 0), countShown(planes, pacific))
    }

    /** The defect: resting aircraft on the map, every live fix past 30 s, and a header reading "0 aircraft". */
    @Test
    fun aircraftWithOldFixesAndRestingOnesStillCount() {
        val fleet = Fleet()
        val parked = PlaneRow("aaa111", "JBU1190", 40.64, -73.78, 0.0, 0.0, 90.0, "A321", "N934JB", "A3", fixAtMs = t0 - 3_600_000L, parkedSinceMs = t0 - 3_600_000L)
        val flying = PlaneRow("bbb222", "DAL1", 40.5, -73.8, 30_000.0, 0.0, 90.0, "B738", "N2", "A3", fixAtMs = t0)
        fleet.accept(listOf(parked, flying), t0, fresh = true)
        val late = t0 + 45_000L
        assertEquals(0, fleet.freshCount(late))
        assertEquals(ShownCount(flying = 1, ground = 1), countShown(fleet.visible(late), nyc))
    }

    @Test
    fun aReplyIsLateOnlyAfterOneHasComeAndTwentySecondsHavePassed() {
        assertFalse(replyIsLate(0L, t0))
        assertFalse(replyIsLate(t0, t0 + 6_000L))
        assertTrue(replyIsLate(t0, t0 + LATE_REPLY_MS + 1))
    }

    @Test
    fun theHeaderLineKeepsItsCountsAndSaysUpdatingWhenAReplyIsLate() {
        assertEquals("1,280 flying · 64 on ground · skytrace", headerLine(ShownCount(1_280, 64), "skytrace", late = false))
        assertEquals("1,280 flying · 64 on ground · updating…", headerLine(ShownCount(1_280, 64), "skytrace", late = true))
        assertEquals("12 flying · skytrace", headerLine(ShownCount(12, 0), "skytrace", late = false))
        assertEquals("38 on ground · skytrace", headerLine(ShownCount(0, 38), "skytrace", late = false))
        assertEquals("No aircraft in view · skytrace", headerLine(ShownCount(0, 0), "skytrace", late = false))
        // A feed that has failed outright already says so.
        assertEquals("12 flying · skytrace · stale", headerLine(ShownCount(12, 0), "skytrace · stale", late = true))
        assertEquals("No aircraft in view · connecting", headerLine(ShownCount(0, 0), "connecting", late = true))
        // A replay is named: the counts are of the live map, not of the flight being replayed.
        assertEquals("Replaying AAL94 · skytrace", headerLine(ShownCount(0, 38), "skytrace", late = false, replaying = "AAL94"))
        assertEquals("Replaying a flight · updating…", headerLine(ShownCount(3, 38), "skytrace", late = true, replaying = ""))
    }

    /** The backend's reply for a place with nobody in it, as it answers over Argentina at night. */
    @Test
    fun anAnswerThatListsNobodyNamesTheFeedAndDoesNotCallItUnavailable() {
        val body = parseFeed("""{"ac":[],"msg":"No error","now":$t0,"total":0,"ctime":$t0,"ptime":0,"estimated":[]}""", t0)!!
        assertEquals(listOf(0, 0, false), listOf(body.rows.size, body.estimated.size, body.stale))
        val src = body.copy(src = "skytrace").src
        // It read "No aircraft in view · feed unavailable": the empty answer was taken for no answer.
        val named = sourceAfterReply(answered = true, src = src, before = "connecting", tracked = 0)
        assertEquals("No aircraft in view · skytrace", headerLine(ShownCount(0, 0), named, late = false))
        // Aircraft held from the place the camera left do not make an answer stale either.
        assertEquals("skytrace", sourceAfterReply(answered = true, src = src, before = "skytrace", tracked = 3))
        assertEquals("adsb.lol", sourceAfterReply(answered = true, src = "", before = "connecting", tracked = 0))
        // An error status, or a backend that names no feed, is not an answer: what is held goes stale.
        assertEquals("skytrace · stale", sourceAfterReply(answered = false, src = src, before = "skytrace", tracked = 3))
        assertEquals("feed unavailable", sourceAfterReply(answered = false, src = src, before = "skytrace", tracked = 0))
        assertEquals("skytrace · stale", sourceAfterReply(answered = true, src = "none", before = "skytrace · stale", tracked = 3))
        assertEquals("feed unavailable", sourceAfterReply(answered = true, src = "none", before = "connecting", tracked = 3))
        assertEquals("feed unavailable", staleSource("feed unavailable", 3))
    }
}
