package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.TimeZone

class FlightProfileTest {
    private val utc = TimeZone.getTimeZone("UTC")
    private val minute = 60_000L
    /** 2027-01-15 14:02:00 UTC. */
    private val start = 1_800_021_720_000L

    private fun point(atMin: Long, altFt: Double, gsKt: Double) = TimedPoint(start + atMin * minute, 50.0, 8.0 + atMin * 0.01, altFt, gsKt)

    @Test
    fun anAxisIsTheSmallestRoundOneThatHoldsTheData() {
        assertEquals(Axis(40_000.0, listOf(0.0, 10_000.0, 20_000.0, 30_000.0, 40_000.0)), niceAxis(37_000.0, 2_000.0))
        assertEquals(Axis(60_000.0, listOf(0.0, 20_000.0, 40_000.0, 60_000.0)), niceAxis(41_000.0, 2_000.0))
        assertEquals(Axis(600.0, listOf(0.0, 200.0, 400.0, 600.0)), niceAxis(452.0, 100.0))
        assertEquals(Axis(8_000.0, listOf(0.0, 2_000.0, 4_000.0, 6_000.0, 8_000.0)), niceAxis(8_000.0, 2_000.0))
    }

    @Test
    fun anAxisNeverGoesBelowItsFloor() {
        assertEquals(Axis(2_000.0, listOf(0.0, 500.0, 1_000.0, 1_500.0, 2_000.0)), niceAxis(300.0, 2_000.0))
        assertEquals(Axis(100.0, listOf(0.0, 50.0, 100.0)), niceAxis(0.0, 100.0))
        assertEquals(Axis(100.0, listOf(0.0, 50.0, 100.0)), niceAxis(Double.NaN, 100.0))
    }

    @Test
    fun everyAxisHoldsItsDataInAtMostFourSteps() {
        var value = 1.0
        while (value < 100_000.0) {
            val axis = niceAxis(value, 1.0)
            assertTrue("max ${axis.max} < $value", axis.max >= value)
            assertTrue("ticks ${axis.ticks} for $value", axis.ticks.size in 2..5)
            assertEquals(axis.max, axis.ticks.last(), 0.0)
            value *= 1.37
        }
    }

    @Test
    fun axisLabelsAreShort() {
        assertEquals("0", axisLabel(0.0))
        assertEquals("500", axisLabel(500.0))
        assertEquals("10k", axisLabel(10_000.0))
        assertEquals("2.5k", axisLabel(2_500.0))
    }

    @Test
    fun timeTicksFallOnRoundClockTimes() {
        // 14:02 to 16:16: quarter hours would be nine, so half hours.
        val ticks = timeTicks(start, start + 134 * minute, utc)
        assertEquals(listOf("14:30", "15:00", "15:30", "16:00"), ticks.map { it.label })
        assertEquals(28f / 134f, ticks[0].x, 1e-4f)
    }

    @Test
    fun aShortFlightGetsFinerTicks() {
        val ticks = timeTicks(start, start + 20 * minute, utc)
        assertEquals(listOf("14:05", "14:10", "14:15", "14:20"), ticks.map { it.label })
    }

    @Test
    fun ticksAreRoundInTheReadersOwnZone() {
        // Kolkata is UTC+5:30: its round hours are on UTC half hours.
        val ticks = timeTicks(start, start + 134 * minute, TimeZone.getTimeZone("Asia/Kolkata"))
        assertEquals(listOf("20:00", "20:30", "21:00", "21:30"), ticks.map { it.label })
        assertEquals(28f / 134f, ticks[0].x, 1e-4f)
    }

    @Test
    fun aTickAtTheEdgeIsLeftOutAndNoSpanHasNone() {
        val ticks = timeTicks(start - 2 * minute, start + 58 * minute, utc)
        assertEquals(listOf("14:15", "14:30", "14:45"), ticks.map { it.label })
        assertTrue(timeTicks(start, start, utc).isEmpty())
    }

    @Test
    fun aProfileScalesTimeAndPicksItsAxes() {
        val profile = flightProfile((0L..12L).map { point(it * 5, it * 3_000.0 + 1_000.0, 30.0 + it * 35.0) }, utc)!!
        assertEquals(1, profile.runs.size)
        assertEquals(listOf(0f, 5f / 60f, 10f / 60f), profile.runs[0].take(3).map { it.x })
        assertEquals(1f, profile.runs[0].last().x, 0f)
        assertEquals(40_000.0, profile.altAxis.max, 0.0)
        assertEquals(600.0, profile.speedAxis.max, 0.0)
        assertEquals(37_000.0 / 40_000.0, axisShare(profile.altAxis, 37_000.0).toDouble(), 1e-6)
        assertEquals(listOf("14:15", "14:30", "14:45"), profile.timeTicks.map { it.label })
    }

    @Test
    fun aSilenceBreaksTheLine() {
        val profile = flightProfile(listOf(point(0, 30_000.0, 440.0), point(1, 30_000.0, 440.0), point(40, 31_000.0, 450.0), point(41, 31_000.0, 450.0)), utc)!!
        assertEquals(listOf(2, 2), profile.runs.map { it.size })
    }

    @Test
    fun aLongTrackIsThinnedButKeepsItsEnds() {
        val points = (0L until 1_000L).map { point(it, 30_000.0 + it, 400.0) }
        val profile = flightProfile(points, utc)!!
        val drawn = profile.runs.flatten()
        assertTrue("${drawn.size} drawn", drawn.size <= PROFILE_SAMPLES + 1)
        assertEquals(0f, drawn.first().x, 0f)
        assertEquals(1f, drawn.last().x, 0f)
        // The axis is from every point, not only the drawn ones.
        assertEquals(40_000.0, profile.altAxis.max, 0.0)
    }

    @Test
    fun lessThanTwoMomentsIsNothingToDraw() {
        assertNull(flightProfile(emptyList(), utc))
        assertNull(flightProfile(listOf(point(0, 100.0, 80.0)), utc))
        assertNull(flightProfile(listOf(point(3, 100.0, 80.0), point(3, 200.0, 90.0)), utc))
    }

    @Test
    fun aFingerReadsTheNearestPoint() {
        val profile = flightProfile(listOf(point(0, 0.0, 30.0), point(30, 34_000.0, 452.0), point(60, 37_000.0, 460.0)), utc)!!
        assertEquals(3, profile.runs.size)
        val sample = sampleAt(profile, 0.45f)!!
        assertEquals("14:32 · 34,000 ft · 452 kt", profileReadout(sample, utc))
        assertEquals(0.0, sampleAt(profile, -3f)!!.altFt, 0.0)
    }

    @Test
    fun aHistoryReplyCarriesItsProfile() {
        val history = History(emptyList(), listOf(listOf(point(0, 0.0, 20.0), point(2, 3_000.0, 180.0), point(10, 20_000.0, 380.0))))
        val track = flightTrack("4ca7b5", history)!!
        assertEquals(3, track.profile!!.runs.flatten().size)
    }
}
