package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Test

/** Which aircraft a tap on the map means. Distances are in pixels: the finger's reach is 64, an icon's 28. */
class PlaneHitTest {
    private fun hexes(tapX: Float, tapY: Float, rendered: List<PlaneHit>, queried: List<PlaneHit> = emptyList()) =
        planesInHitBox(tapX, tapY, 64f, 28f, rendered, queried).map { it.hex }

    /** Fanned-out icons stand some 70 px apart. A tap on one is that one, not a list of its neighbours. */
    @Test
    fun aTapOnOneIconPicksItAndNotTheIconsBesideIt() {
        val ring = listOf(PlaneHit("aal2289", 545f, 645f), PlaneHit("aal2430", 550f, 715f), PlaneHit("aal811", 520f, 580f))
        assertEquals(listOf("aal2289"), hexes(545f, 645f, ring))
        assertEquals(listOf("aal2289"), hexes(552f, 655f, ring))
    }

    @Test
    fun aTapBesideAnIconStillPicksTheNearestOne() {
        val ring = listOf(PlaneHit("near", 500f, 500f), PlaneHit("far", 560f, 500f))
        assertEquals(listOf("near"), hexes(460f, 470f, ring))
    }

    @Test
    fun iconsDrawnOnTopOfEachOtherAreAllListedNearestFirst() {
        val stand = listOf(PlaneHit("b", 506f, 500f), PlaneHit("a", 500f, 500f), PlaneHit("clear", 545f, 500f))
        assertEquals(listOf("a", "b"), hexes(498f, 500f, stand))
        // A finger between two icons that it touches both of means either.
        assertEquals(listOf("a", "c"), hexes(520f, 500f, listOf(PlaneHit("a", 500f, 500f), PlaneHit("c", 544f, 500f))))
    }

    @Test
    fun nothingWithinReachIsNothing() {
        assertEquals(emptyList<String>(), hexes(100f, 100f, listOf(PlaneHit("a", 500f, 500f))))
    }

    /** What only the map found under the finger counts as the drawn ones do, once. */
    @Test
    fun anIconOnlyTheMapFoundIsPickedLikeAnyOther() {
        val drawn = listOf(PlaneHit("a", 500f, 500f))
        assertEquals(listOf("q"), hexes(300f, 300f, drawn, listOf(PlaneHit("q", 310f, 300f))))
        assertEquals(listOf("a"), hexes(500f, 500f, drawn, listOf(PlaneHit("a", 500f, 500f), PlaneHit("q", 590f, 500f))))
    }
    /** The defect: a flying aircraft within the finger's reach took a tap that was on an airport's ground badge. */
    @Test
    fun aTapOnAnAirportsBadgeOpensTheAirportThoughAnAircraftFliesNearby() {
        val badge = TapMark(509f, 491f, "KJFK", 40.64, -73.78, airport = false)
        val overhead = listOf(PlaneHit("dal1", 545f, 520f))
        assertEquals(TapPick.Mark(badge), pickTap(510f, 492f, overhead, listOf(badge)))
        // The same aircraft, and the finger nearer to it than to the badge.
        assertEquals(TapPick.Aircraft(listOf("dal1")), pickTap(535f, 512f, overhead, listOf(badge)))
    }

    @Test
    fun theNearestOfSeveralMarksIsTheOneMeantAndAnAircraftWinsATie() {
        val dot = TapMark(500f, 500f, "KJFK", 40.64, -73.78, airport = true)
        val badge = TapMark(520f, 480f, "KJFK", 40.64, -73.78, airport = false)
        val other = TapMark(470f, 500f, "KLGA", 40.78, -73.87, airport = true)
        assertEquals(TapPick.Mark(badge), pickTap(518f, 483f, emptyList(), listOf(dot, badge, other)))
        assertEquals(TapPick.Mark(other), pickTap(474f, 500f, emptyList(), listOf(dot, badge, other)))
        assertEquals(TapPick.Aircraft(listOf("a")), pickTap(510f, 500f, listOf(PlaneHit("a", 520f, 500f)), listOf(dot)))
        assertEquals(TapPick.Mark(dot), pickTap(509f, 500f, listOf(PlaneHit("a", 520f, 500f)), listOf(dot)))
    }

    @Test
    fun aTapWithOnlyAircraftOrOnlyNothingIsAsBefore() {
        val stand = listOf(PlaneHit("a", 500f, 500f), PlaneHit("b", 506f, 500f))
        assertEquals(TapPick.Aircraft(listOf("a", "b")), pickTap(498f, 500f, stand, emptyList()))
        assertEquals(TapPick.Nothing, pickTap(498f, 500f, emptyList(), emptyList()))
    }

    /** The whole path: what the finger's box holds, then which of it is meant. */
    @Test
    fun aircraftInTheFingersBoxLoseToAMarkThatIsNearer() {
        val rendered = listOf(PlaneHit("near", 560f, 500f), PlaneHit("out", 900f, 900f))
        val hits = planesInHitBox(510f, 492f, 64f, 28f, rendered, emptyList())
        assertEquals(listOf("near"), hits.map { it.hex })
        val badge = TapMark(509f, 491f, "KTEB", 40.85, -74.06, airport = false)
        assertEquals(TapPick.Mark(badge), pickTap(510f, 492f, hits, listOf(badge)))
        assertEquals(TapPick.Aircraft(listOf("near")), pickTap(510f, 492f, hits, emptyList()))
    }
}
