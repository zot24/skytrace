package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.TimeZone
import kotlin.math.abs

class PlaybackTest {
    private val t0 = 1_800_000_000_000L
    private val minute = 60_000L

    /** Due north along the Greenwich meridian: on the ground, a climb, then level. */
    private val track = listOf(
        TimedPoint(t0, 51.0, 0.0, 0.0, 20.0),
        TimedPoint(t0 + minute, 51.1, 0.0, 2_000.0, 200.0),
        TimedPoint(t0 + 3 * minute, 51.5, 0.0, 10_000.0, 300.0),
        TimedPoint(t0 + 5 * minute, 51.9, 0.2, 10_000.0, 300.0),
    )

    @Test
    fun aMomentBetweenTwoFixesIsBetweenThem() {
        val frame = frameAt(track, t0 + 2 * minute)!!
        assertEquals(51.3, frame.lat, 1e-9)
        assertEquals(0.0, frame.lon, 1e-9)
        assertEquals(6_000.0, frame.altFt, 1e-6)
        assertEquals(250.0, frame.gsKt, 1e-6)
        assertEquals(0.0, frame.headingDeg, 1e-6)
        assertFalse(frame.silent)
        assertFalse(frame.onGround)
    }

    @Test
    fun aQuarterOfTheWayIsAQuarterOfTheStep() {
        val frame = frameAt(track, t0 + 15_000L)!!
        assertEquals(51.025, frame.lat, 1e-9)
        assertEquals(500.0, frame.altFt, 1e-6)
        assertEquals(65.0, frame.gsKt, 1e-6)
    }

    @Test
    fun aFixItselfIsReturnedExactly() {
        val frame = frameAt(track, t0 + 3 * minute)!!
        assertEquals(51.5, frame.lat, 1e-9)
        assertEquals(10_000.0, frame.altFt, 1e-6)
        // The course is the one of the step that starts here: north-east.
        assertTrue(frame.headingDeg in 10.0..30.0)
    }

    @Test
    fun beforeTheStartAndAfterTheEndItStaysAtTheEnds() {
        val before = frameAt(track, t0 - 10 * minute)!!
        assertEquals(51.0, before.lat, 0.0)
        assertTrue(before.onGround)
        assertEquals(t0, before.tMs)
        val after = frameAt(track, t0 + 60 * minute)!!
        assertEquals(51.9, after.lat, 0.0)
        assertEquals(0.2, after.lon, 0.0)
        assertEquals(t0 + 5 * minute, after.tMs)
        // At the last fix the aircraft still points the way it arrived.
        assertTrue(after.headingDeg in 10.0..30.0)
    }

    @Test
    fun anEmptyTrackHasNoFrameAndASingleFixIsItself() {
        assertNull(frameAt(emptyList(), t0))
        val only = frameAt(listOf(track[1]), t0 + 99 * minute)!!
        assertEquals(51.1, only.lat, 0.0)
        assertEquals(0.0, only.headingDeg, 0.0)
    }

    @Test
    fun theDateLineIsCrossedTheShortWay() {
        val pacific = listOf(TimedPoint(t0, 10.0, 179.0, 30_000.0, 480.0), TimedPoint(t0 + 2 * minute, 10.0, -179.0, 30_000.0, 480.0))
        val mid = frameAt(pacific, t0 + minute)!!
        assertEquals(180.0, abs(mid.lon), 1e-9)
        val late = frameAt(pacific, t0 + 90_000L)!!
        assertEquals(-179.5, late.lon, 1e-9)
        assertEquals(90.0, late.headingDeg, 1.0)
    }

    @Test
    fun aSilenceIsCrossedOnTheGreatCircleAndSaysSo() {
        val ocean = listOf(TimedPoint(t0, 50.0, -10.0, 36_000.0, 480.0), TimedPoint(t0 + 180 * minute, 50.0, -50.0, 38_000.0, 480.0))
        val mid = frameAt(ocean, t0 + 90 * minute)!!
        assertTrue(mid.silent)
        assertEquals(-30.0, mid.lon, 1e-6)
        // The great circle between two points on the 50th parallel bulges north of it.
        assertEquals(51.74, mid.lat, 0.01)
        assertEquals(37_000.0, mid.altFt, 1e-6)
        assertEquals("Not heard here: the position is a straight line across the silence", playbackReadout(mid).note)
    }

    @Test
    fun aStepThatDoesNotMoveBorrowsTheCourseOfItsNeighbour() {
        val held = listOf(
            TimedPoint(t0, 51.0, 0.0, 5_000.0, 200.0),
            TimedPoint(t0 + minute, 51.0, 0.5, 5_000.0, 200.0),
            TimedPoint(t0 + 2 * minute, 51.0, 0.5, 5_000.0, 200.0),
        )
        assertEquals(90.0, frameAt(held, t0 + 90_000L)!!.headingDeg, 1.0)
    }

    @Test
    fun playbackStartsPausedAtTheFirstFix() {
        val play = playbackFor(track)!!
        assertEquals(t0, play.positionMs)
        assertEquals(t0 + 5 * minute, play.endMs)
        assertFalse(play.playing)
        assertEquals(0f, play.fraction, 0f)
        assertEquals(DEFAULT_PLAYBACK_SPEED, play.speed)
        assertTrue(DEFAULT_PLAYBACK_SPEED in PLAYBACK_SPEEDS)
    }

    @Test
    fun aTrackWithNoTimeInItCannotBePlayed() {
        assertNull(playbackFor(emptyList()))
        assertNull(playbackFor(listOf(track[0])))
        assertNull(playbackFor(listOf(track[0], track[0].copy(lat = 52.0))))
    }

    @Test
    fun realTimeIsMultipliedByTheSpeed() {
        val play = playbackFor(track)!!.copy(playing = true, speed = 60)
        assertEquals(t0 + minute, play.advance(1_000L).positionMs)
        assertEquals(t0 + 2 * minute, play.copy(speed = 120).advance(1_000L).positionMs)
        assertEquals(t0 + 16 * 30L, play.copy(speed = 30).advance(16L).positionMs)
    }

    @Test
    fun timeSpentInTheBackgroundIsNotPlayed() {
        val play = playbackFor(track)!!.copy(playing = true, speed = 120)
        // 60 frames a second, and a slow one.
        assertEquals(16L, playedMs(16L))
        assertEquals(MAX_FRAME_GAP_MS, playedMs(MAX_FRAME_GAP_MS))
        // Home for 30 s: the frame clock stood still and the next frame carries all of it.
        assertEquals(0L, playedMs(30_000L))
        assertEquals(play, play.advance(playedMs(30_000L)))
        assertEquals(0L, playedMs(-5L))
    }

    @Test
    fun aPausedReplayDoesNotMove() {
        val play = playbackFor(track)!!
        assertEquals(play, play.advance(5_000L))
        assertEquals(play.copy(playing = true), play.copy(playing = true).advance(0L))
    }

    @Test
    fun playbackStopsAtTheEndAndPlayStartsOver() {
        val play = playbackFor(track)!!.copy(playing = true, speed = 600)
        val done = play.advance(10_000L)
        assertEquals(t0 + 5 * minute, done.positionMs)
        assertFalse(done.playing)
        assertTrue(done.atEnd)
        assertEquals(1f, done.fraction, 0f)
        val again = done.toggle()
        assertTrue(again.playing)
        assertEquals(t0, again.positionMs)
    }

    @Test
    fun playAndPauseKeepThePlace() {
        val moved = playbackFor(track)!!.seek(0.4f)
        assertEquals(t0 + 2 * minute, moved.positionMs)
        val playing = moved.toggle()
        assertTrue(playing.playing)
        assertEquals(moved.positionMs, playing.positionMs)
        assertEquals(moved, playing.toggle())
    }

    @Test
    fun theScrubberSetsThePlaceAndIsClamped() {
        val play = playbackFor(track)!!.copy(playing = true)
        assertEquals(t0 + 150_000L, play.seek(0.5f).positionMs)
        assertEquals(0.5f, play.seek(0.5f).fraction, 1e-6f)
        assertTrue(play.seek(0.5f).playing)
        assertEquals(t0, play.seek(-3f).positionMs)
        val end = play.seek(7f)
        assertEquals(t0 + 5 * minute, end.positionMs)
        assertFalse(end.playing)
    }

    @Test
    fun speedsStepUpAndWrapAround() {
        var play = playbackFor(track)!!.copy(speed = PLAYBACK_SPEEDS.first())
        val seen = ArrayList<Int>()
        repeat(PLAYBACK_SPEEDS.size) {
            seen.add(play.speed)
            play = play.faster()
        }
        assertEquals(PLAYBACK_SPEEDS, seen)
        assertEquals(PLAYBACK_SPEEDS.first(), play.speed)
        // The place and the playing state are kept.
        val mid = playbackFor(track)!!.seek(0.5f).copy(playing = true)
        assertEquals(mid.copy(speed = mid.faster().speed), mid.faster())
    }

    @Test
    fun aWholeReplayPlayedInFramesEndsExactlyAtTheLastFix() {
        var play = playbackFor(track)!!.toggle()
        var frames = 0
        while (play.playing && frames < 100_000) {
            play = play.advance(16L)
            frames += 1
        }
        assertEquals(t0 + 5 * minute, play.positionMs)
        // 5 minutes at 120× is 2.5 s, or 157 frames of 16 ms.
        assertEquals(157, frames)
        assertEquals(51.9, frameAt(track, play.positionMs)!!.lat, 0.0)
    }

    @Test
    fun theReadoutShowsTimeAltitudeAndSpeed() {
        val utc = TimeZone.getTimeZone("UTC")
        val air = playbackReadout(frameAt(track, t0 + 2 * minute)!!, utc)
        assertEquals(PlaybackReadout("08:02:00", "6,000 ft", "250 kt", null), air)
        val ground = playbackReadout(frameAt(track, t0)!!, utc)
        assertEquals("On ground", ground.altitude)
        assertEquals("20 kt", ground.speed)
    }

    @Test
    fun theCameraFitsTheWholeTrack() {
        val view = ViewBox(40.0, 50.0, -10.0, 10.0)
        val jump = jumpToFit(listOf(51.0 to 0.0, 41.0 to 2.0), view, 5.0)!!
        // Half way between them on the map, which is a little north of half way between the latitudes.
        assertEquals(46.227, jump.lat, 1e-3)
        assertEquals(1.0, jump.lon, 1e-9)
        // The track needs more height than the view has, so the camera pulls back, but not far.
        assertTrue(jump.zoom < 5.0 && jump.zoom > 3.0)
        // A short hop zooms in, never past the cap.
        val hop = jumpToFit(listOf(51.0 to 0.0, 51.001 to 0.001), view, 5.0)!!
        assertEquals(12.0, hop.zoom, 0.0)
        assertNull(jumpToFit(emptyList(), view, 5.0))
    }

    /**
     * EXS9CM on 29 December 2026, Glasgow to Gran Canaria, on a 720 x 1280 px phone at density 2: both ends of the
     * track were under the header and the replay's sheet. Every end must fall in the strip of map between them.
     */
    @Test
    fun theWholeTrackShowsBetweenTheHeaderAndTheSheet() {
        val glasgow = 55.87 to -4.43
        val grancanaria = 27.93 to -15.39
        val insets = MapInsets(top = 328, bottom = 662)
        // What the map showed, the Canaries at zoom 5.5, when the replay was opened.
        val jump = jumpToFit(listOf(glasgow, 40.0 to -9.5, grancanaria), ViewBox(22.0, 34.0, -20.0, -11.0), 5.5)!!
        val zoom = fitZoom(jump, 720, 1280, insets, 2f)
        val world = 512.0 * 2.0 * Math.pow(2.0, zoom)
        fun mercator(lat: Double) = Math.log(Math.tan(Math.PI / 4 + Math.toRadians(lat) / 2)) / (2 * Math.PI)
        // The map puts the camera's target in the middle of what the insets leave.
        val middle = (insets.top + (1280 - insets.bottom)) / 2.0
        for ((lat, lon) in listOf(glasgow, grancanaria)) {
            val y = middle - (mercator(lat) - mercator(jump.lat)) * world
            val x = 360.0 + (lon - jump.lon) / 360.0 * world
            assertTrue("$lat is drawn at $y px, zoom $zoom", y > insets.top + 30 && y < 1280 - insets.bottom - 30)
            assertTrue("$lon is drawn at $x px", x in 20.0..700.0)
        }
        // It fills the strip: one zoom level more would not fit.
        assertTrue("zoom $zoom", (mercator(glasgow.first) - mercator(grancanaria.first)) * world * 2 > 1280 - insets.bottom - insets.top)
    }

    @Test
    fun aFitNeedsAMapWithASizeAndStaysInRange() {
        val hop = jumpToFit(listOf(51.0 to 0.0, 51.001 to 0.001), null, null)!!
        assertEquals(12.0, fitZoom(hop, 720, 1280, MapInsets(300, 600), 2f), 0.0)
        // Not laid out yet, or a move that has nothing to fit: the zoom it came with.
        assertEquals(hop.zoom, fitZoom(hop, 0, 0, MapInsets(0, 0), 2f), 0.0)
        assertEquals(7.0, fitZoom(CameraJump(51.0, 0.0, 7.0), 720, 1280, MapInsets(300, 600), 2f), 0.0)
        // A phone held sideways, where the header and the sheet leave nothing between them.
        val long = jumpToFit(listOf(55.0 to 0.0, 28.0 to -15.0), null, null)!!
        assertTrue(fitZoom(long, 1280, 720, MapInsets(330, 420), 2f) in 0.5..12.0)
    }

    @Test
    fun aTrackAcrossTheDateLineIsCentredOnIt() {
        val jump = jumpToFit(listOf(10.0 to 170.0, 12.0 to 179.0, 14.0 to -172.0), null, null)!!
        assertEquals(179.0, jump.lon, 1e-9)
        assertEquals(12.007, jump.lat, 1e-3)
        assertTrue(jump.zoom in 1.5..12.0)
    }

    @Test
    fun aBridgedStepIsPlayedAsFlownNotAsASilence() {
        val a = TimedPoint(0L, 50.0, 0.0, 30_000.0, 450.0, bridged = true)
        val b = TimedPoint(25 * 60_000L, 50.0, 4.0, 30_000.0, 450.0)
        assertEquals(false, frameAt(listOf(a, b), 10 * 60_000L)!!.silent)
        assertEquals(true, frameAt(listOf(a.copy(bridged = false), b), 10 * 60_000L)!!.silent)
    }
}
