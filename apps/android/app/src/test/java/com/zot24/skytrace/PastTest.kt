package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.TimeZone

/** The map at a past moment: which moments there are, how the clock runs over them, and where an aircraft was. */
class PastTest {
    private val step = 900_000L
    private val from = 1_797_510_600_000L
    private val utc = TimeZone.getTimeZone("UTC")

    /** Ten steps, of which the fourth and the fifth hold nothing. */
    private val period = PastPeriod(from, from + 10 * step, step, listOf(PastSpan(from + 3 * step, from + 5 * step)), complete = true, archived = false)

    private fun track(vararg points: DoubleArray, hex: String = "4ca7b5", source: String = "skytrace") =
        PastTrack(hex, "$hex-1", "EIN1AB", "EI-DVM", "A320", Silhouette.NARROW_BODY, source, points.flatMap { it.toList() }.toDoubleArray())

    private fun at(s: Int, lat: Double, lon: Double, alt: Int = 30_000, gs: Int = 400, course: Int = 90) =
        doubleArrayOf(s.toDouble(), lat, lon, alt.toDouble(), gs.toDouble(), course.toDouble())

    @Test
    fun aMomentWithNothingRecordedOpensAtTheNearestThatHasSome() {
        assertEquals(from, nearestMoment(period, from - 1))
        assertEquals(from + 10 * step - 60_000L, nearestMoment(period, from + 11 * step))
        assertEquals(from + 7, nearestMoment(period, from + 7))
        // The hole's near end: a minute before it, or its own end.
        assertEquals(from + 3 * step - 60_000L, nearestMoment(period, from + 3 * step + 1))
        assertEquals(from + 5 * step, nearestMoment(period, from + 5 * step - 1))
    }

    @Test
    fun theClockWaitsForTracksJumpsAHoleAndStopsAtTheEnd() {
        assertEquals(Played(from + 6_000L, PlayedHow.PLAYING), playOn(period, from, 100L, 60) { true })
        // The step it is in is not here yet, and then the next one is not.
        assertEquals(Played(from, PlayedHow.WAITING), playOn(period, from, 100L, 60) { false })
        assertEquals(Played(from + step - 1, PlayedHow.WAITING), playOn(period, from + step - 1_000L, 100L, 60) { it == from })
        assertEquals(Played(from + 5 * step, PlayedHow.JUMPED), playOn(period, from + 3 * step - 1_000L, 100L, 60) { true })
        assertEquals(Played(from + 10 * step - 1, PlayedHow.ENDED), playOn(period, from + 10 * step - 1_000L, 100L, 60) { true })
    }

    @Test
    fun theStepsAheadAreAskedForInTurnAndNeverInAHole() {
        assertEquals(listOf(from), stepsWanted(period, from + 5, playing = false, speed = 240))
        assertEquals(listOf(from, from + step), stepsWanted(period, from + 5, playing = true, speed = 60))
        assertEquals(listOf(from + step, from + 2 * step, from + 5 * step, from + 6 * step), stepsWanted(period, from + step, playing = true, speed = 240))
        assertEquals(listOf(from + 9 * step), stepsWanted(period, from + 9 * step, playing = true, speed = 240))
    }

    @Test
    fun anAircraftIsOnTheLineBetweenTwoPointsAndNowhereInASilence() {
        val t = track(at(0, 50.0, 179.0, 30_000, 400, 350), at(100, 51.0, -179.0, 31_000, 420, 10), at(800, 52.0, -170.0))
        val half = t.placeAt(50.0)!!
        assertEquals(50.5, half.lat, 1e-9)
        assertEquals(180.0, Math.abs(half.lon), 1e-9)
        assertEquals(listOf(30_500.0, 410.0, 0.0), listOf(half.altFt, half.gsKt, half.course % 360.0))
        assertEquals(51.0, t.placeAt(100.0)!!.lat, 1e-9)
        // 700 seconds unheard, before the first point and after the last.
        for (s in listOf(101.0, 799.0, -1.0, 801.0)) assertNull(t.placeAt(s))
        assertEquals(-170.0, t.placeAt(800.0)!!.lon, 1e-9)
    }

    @Test
    fun aMomentsAircraftAreDrawnAsTheLiveOnesAre() {
        val later = track(at(450, 40.0, 5.0), at(900, 41.0, 5.0), hex = "4ca7b5", source = "adsb.lol archive")
        val ground = track(at(0, 41.0, 2.0, 0, 12), at(900, 41.0, 2.0, 0, 12).also { it[0] = 500.0 }, hex = "3420cc")
        val held = PastStep(from, 1, listOf(track(at(0, 50.0, 8.0, 34_966), at(450, 50.0, 9.0, 34_966)), later, ground), archived = true)
        val planes = planesAt(held, from + 225_000L)
        assertEquals(listOf("4ca7b5", "3420cc"), planes.map { it.hex })
        val plane = planes.first()
        // Feet to 25, as they were heard.
        assertEquals(listOf("EIN1AB", "A320", "EI-DVM", 34_975.0, 8.5, 1f), listOf(plane.callsign, plane.typeCode, plane.reg, plane.altFt, plane.lon, plane.opacity))
        assertFalse(plane.ground)
        assertTrue(planes[1].ground && isGrounded(planes[1]))
        // At its end one leg gives way to the next of the same aircraft: it is drawn once.
        assertEquals(listOf(5.0), planesAt(held, from + 450_000L).filter { it.hex == "4ca7b5" }.map { it.lon })
        assertEquals("adsb.lol archive", held.trackOf("4ca7b5", from + 450_000L)!!.source)
        assertNull(held.trackOf("aaaaaa", from))
    }

    @Test
    fun aBoxIsOnAGridAndServesUntilTheViewLeavesIt() {
        val box = pastBox(ViewBox(48.3, 51.2, 6.1, 9.9))
        assertEquals(PastBox(6, 48, 10, 52), box)
        assertFalse(isStale(box, 1, ViewBox(48.0, 52.0, 6.0, 10.0)))
        assertTrue(isStale(box, 1, ViewBox(47.9, 51.0, 6.0, 10.0)))
        // Over the antimeridian the east end counts on, and the address turns it back.
        val pacific = pastBox(ViewBox(-20.0, -10.0, 175.0, -175.0))
        assertEquals(PastBox(175, -20, 185, -10), pacific)
        assertEquals("https://b.test/v1/playback/$from?bbox=175,-20,-175,-10", playbackStepUrl("https://b.test/", from, pacific, 1))
        assertFalse(isStale(pacific, 1, ViewBox(-19.0, -11.0, 176.0, -176.0)))
        assertEquals(PastBox(-180, -90, 180, 90), pastBox(ViewBox(-60.0, 75.0, -170.0, 170.0)))
        // A sample gives way once a box half the size would do: that one may hold every aircraft.
        val wide = pastBox(ViewBox(30.0, 60.0, -10.0, 40.0))
        assertFalse(isStale(wide, 1, ViewBox(48.3, 51.2, 6.1, 9.9)))
        assertTrue(isStale(wide, 4, ViewBox(48.3, 51.2, 6.1, 9.9)))
    }

    @Test
    fun theDayOfTheScrubberIsTheReadersOwn() {
        val madrid = TimeZone.getTimeZone("Europe/Madrid")
        assertEquals(PastSpan(1_797_462_000_000L, 1_797_548_400_000L), dayOf(1_797_516_300_000L, madrid))
        // 25 October 2026 has 25 hours there.
        assertEquals(25 * 3_600_000L, dayOf(1_792_922_400_000L, madrid).let { it.toMs - it.fromMs })
        assertEquals("15:05:30", pastClock(1_797_516_330_000L, seconds = true, zone = madrid))
        assertEquals("Thu 17 Dec", pastDay(1_797_516_330_000L, madrid))
        // The same time of the day before, also over the change of the clocks.
        assertEquals(1_792_836_000_000L, daysOn(1_792_922_400_000L, -1, TimeZone.getTimeZone("UTC")))
        assertEquals(PastSpan(1_792_792_800_000L, 1_792_879_200_000L), dayOf(daysOn(1_792_926_000_000L, -1, madrid), madrid))
    }

    @Test
    fun whatTheBarSaysIsPlain() {
        assertEquals("Recorded from 17 Dec 12:30 to 17 Dec 15:00.\nNothing was recorded from 17 Dec 13:15 to 17 Dec 13:45.", periodText(period, utc))
        assertTrue(periodText(period.copy(complete = false), utc).endsWith("Some of it is still being prepared."))
        assertEquals("Playback · 1,929 aircraft at 14:05, Thu 17 Dec · 1 in 4 shown", pastHeader(1_929, 1_797_516_300_000L, 4, utc))
        assertEquals("Playback · 1 aircraft at 14:05, Thu 17 Dec", pastHeader(1, 1_797_516_300_000L, 1, utc))
        assertEquals("Playback · loading 14:05, Thu 17 Dec", pastHeader(null, 1_797_516_300_000L, 1, utc))
    }
}
