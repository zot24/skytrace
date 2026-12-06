package com.zot24.skytrace

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.cos
import kotlin.math.pow

/** A phone in portrait, 411 by 891 dp, showing [zoom] around a point. */
internal fun portrait(lat: Double, lon: Double, zoom: Double, widthDp: Double = 411.0, heightDp: Double = 891.0): ViewBox {
    val lonSpan = widthDp / (512.0 * 2.0.pow(zoom)) * 360.0
    val latSpan = heightDp / (512.0 * 2.0.pow(zoom)) * 360.0 * cos(Math.toRadians(lat))
    return ViewBox(lat - latSpan / 2, lat + latSpan / 2, lon - lonSpan / 2, lon + lonSpan / 2)
}

private fun ViewBox.shifted(screensUp: Double, screensRight: Double = 0.0): ViewBox {
    val dLat = (north - south) * screensUp
    val dLon = (east - west) * screensRight
    return ViewBox(south + dLat, north + dLat, west + dLon, east + dLon)
}

/** [nextPollDelay] without its jitter. */
private fun steadyDelay(fresh: Boolean, attempt: Int, retryAfterMs: Long): Long = when {
    fresh -> 5_000L
    retryAfterMs > 0L -> retryAfterMs
    else -> 2_000L shl (attempt - 1).coerceIn(0, 5)
}

@OptIn(ExperimentalCoroutinesApi::class)
class AreaFeedTest {
    private val nyc = portrait(40.7, -74.0, 9.0)
    private val mexico = portrait(19.43, -99.13, 9.0)

    /** Runs a feed whose requests take 100 ms and answer with [replies] in turn, then the last one forever. */
    private class Rig(val scope: TestScope, replies: List<AreaResult>, opening: ViewBox) {
        val feed = AreaFeed({ scope.testScheduler.currentTime }, ::steadyDelay)
        val starts = ArrayList<Long>()
        val views = ArrayList<ViewBox>()
        val states = ArrayList<RefreshState>()
        private val queue = ArrayDeque(replies)
        val job = scope.launch {
            feed.run({ opening }) { view ->
                starts += scope.testScheduler.currentTime
                views += view
                delay(100L)
                if (queue.size > 1) queue.removeFirst() else queue.first()
            }
        }
        val watcher = scope.launch { feed.refresh.collect { states += it } }

        fun at(ms: Long, action: AreaFeed.() -> Unit = {}) {
            scope.advanceTimeBy(ms - scope.testScheduler.currentTime)
            scope.runCurrent()
            feed.action()
            scope.runCurrent()
        }

        fun stop() {
            job.cancel()
            watcher.cancel()
        }
    }

    private val fresh = AreaResult.Answered(3_000L)

    @Test
    fun pollsAboutEveryFiveSecondsWhenNothingHappens() = runTest {
        val rig = Rig(this, listOf(fresh), nyc)
        rig.at(10_300L)
        assertEquals(listOf(0L, 5_100L, 10_200L), rig.starts)
        rig.stop()
    }

    @Test
    fun aPanToAnotherCityFetchesOnceTheCameraSettles() = runTest {
        val rig = Rig(this, listOf(fresh), nyc)
        rig.at(0L) { viewDrawn(nyc) }
        rig.at(2_000L) { cameraMoving(byUser = true) }
        rig.at(2_600L) { cameraIdle(mexico) }
        rig.at(2_999L)
        assertEquals(listOf(0L), rig.starts)
        rig.at(3_000L)
        assertEquals(listOf(0L, 3_000L), rig.starts)
        assertEquals(mexico, rig.views.last())
        // The usual cadence picks up from there.
        rig.at(8_200L)
        assertEquals(listOf(0L, 3_000L, 8_100L), rig.starts)
        rig.stop()
    }

    @Test
    fun aSmallPanWaitsForTheNextPoll() = runTest {
        val rig = Rig(this, listOf(fresh), nyc)
        rig.at(2_000L) { cameraIdle(nyc.shifted(0.08)) }
        rig.at(5_000L)
        assertEquals(listOf(0L), rig.starts)
        rig.at(5_100L)
        assertEquals(listOf(0L, 5_100L), rig.starts)
        rig.stop()
    }

    @Test
    fun aFlingThatStopsAndGoesAsksOnceAtTheEnd() = runTest {
        val rig = Rig(this, listOf(fresh), nyc)
        rig.at(2_000L) { cameraIdle(nyc.shifted(0.5)) }
        rig.at(2_200L) { cameraMoving(byUser = true) }
        rig.at(2_500L) { cameraIdle(nyc.shifted(1.0)) }
        rig.at(2_800L) { cameraMoving(byUser = true) }
        rig.at(3_000L) { cameraIdle(nyc.shifted(1.5)) }
        rig.at(4_000L)
        assertEquals(listOf(0L, 3_400L), rig.starts)
        assertEquals(nyc.shifted(1.5), rig.views.last())
        rig.stop()
    }

    @Test
    fun earlyRequestsKeepASecondApart() = runTest {
        val rig = Rig(this, listOf(fresh), nyc)
        rig.at(150L) { cameraIdle(mexico) }
        rig.at(999L)
        assertEquals(listOf(0L), rig.starts)
        rig.at(1_000L)
        assertEquals(listOf(0L, 1_000L), rig.starts)
        // Hopping between cities as fast as the camera allows still asks at most once a second.
        // The request at 2 s takes the view on screen then, so the last hop is already covered when it settles.
        rig.at(1_050L) { cameraIdle(nyc) }
        rig.at(1_500L) { cameraIdle(mexico.shifted(1.0)) }
        rig.at(1_950L) { cameraIdle(nyc.shifted(1.0)) }
        rig.at(5_000L)
        assertEquals(listOf(0L, 1_000L, 2_000L), rig.starts)
        assertEquals(nyc.shifted(1.0), rig.views.last())
        rig.stop()
    }

    @Test
    fun whileTheServerFailsANewPlaceWaitsForTheBackoff() = runTest {
        val rig = Rig(this, listOf(AreaResult.Failed()), nyc)
        rig.at(2_500L) { cameraIdle(mexico) }
        rig.at(6_100L)
        assertEquals(listOf(0L, 2_100L), rig.starts)
        rig.at(6_200L)
        assertEquals(listOf(0L, 2_100L, 6_200L), rig.starts)
        assertEquals(mexico, rig.views.last())
        rig.stop()
    }

    @Test
    fun retryAfterHoldsBackEveryKindOfRequest() = runTest {
        val rig = Rig(this, listOf(AreaResult.Failed(retryAfterMs = 30_000L), fresh), nyc)
        rig.at(1_000L) { refresh() }
        assertEquals(RefreshState.Held(30_100L), rig.feed.refresh.value)
        rig.at(2_000L) { jumpTo(mexico) }
        rig.at(3_000L) { cameraIdle(mexico) }
        rig.at(30_099L)
        assertEquals(listOf(0L), rig.starts)
        rig.at(30_100L)
        assertEquals(listOf(0L, 30_100L), rig.starts)
        assertEquals(RefreshState.Busy, rig.feed.refresh.value)
        rig.at(30_200L)
        assertEquals(RefreshState.Idle, rig.feed.refresh.value)
        rig.stop()
    }

    @Test
    fun aStaleFirstReplyIsAskedAgainSoonTwiceAtMost() = runTest {
        val rig = Rig(
            this,
            listOf(fresh, AreaResult.Answered(42_000L), AreaResult.Answered(30_000L), AreaResult.Answered(20_000L), fresh),
            nyc,
        )
        rig.at(1_000L) { cameraIdle(mexico) }
        rig.at(20_000L)
        // 1.4 s ask, then 2 s and 3 s after each stale reply, then every 5 s even though the third was stale too.
        assertEquals(listOf(0L, 1_400L, 3_500L, 6_600L, 11_700L, 16_800L), rig.starts)
        rig.stop()
    }

    @Test
    fun aReplyForThePlaceJustLeftDoesNotUseUpTheNewPlacesRetries() = runTest {
        val stale = AreaResult.Answered(42_000L)
        val rig = Rig(this, listOf(stale, stale, stale, fresh), nyc)
        rig.at(50L) { jumpTo(mexico) }
        rig.at(1_400L) { cameraIdle(mexico) }
        rig.at(12_000L)
        // New York's stale reply lands after the jump. Mexico City still gets both quick retries.
        assertEquals(listOf(0L, 1_000L, 3_100L, 6_200L, 11_300L), rig.starts)
        assertEquals(listOf(nyc, mexico, mexico, mexico, mexico), rig.views)
        rig.stop()
    }

    @Test
    fun aFirstReplyOfOnlyParkedAircraftIsAskedAgainSoon() = runTest {
        val rig = Rig(this, listOf(AreaResult.Answered(null), fresh), nyc)
        rig.at(8_000L)
        assertEquals(listOf(0L, 2_100L, 7_200L), rig.starts)
        rig.stop()
    }

    @Test
    fun anEmptyFirstReplyIsAskedAgainSoon() = runTest {
        val rig = Rig(this, listOf(AreaResult.Empty, fresh), nyc)
        rig.at(8_000L)
        assertEquals(listOf(0L, 2_100L, 7_200L), rig.starts)
        rig.stop()
    }

    @Test
    fun aStaleReplyToARoutinePollKeepsTheCadence() = runTest {
        val rig = Rig(this, listOf(fresh, AreaResult.Answered(40_000L), fresh), nyc)
        rig.at(10_300L)
        assertEquals(listOf(0L, 5_100L, 10_200L), rig.starts)
        rig.stop()
    }

    @Test
    fun refreshAsksNowAndSaysSoWhileItRuns() = runTest {
        val rig = Rig(this, listOf(fresh), nyc)
        rig.at(2_000L) { refresh() }
        assertEquals(listOf(0L, 2_000L), rig.starts)
        assertEquals(RefreshState.Busy, rig.feed.refresh.value)
        // A second tap while it runs does nothing.
        rig.at(2_050L) { refresh() }
        rig.at(2_100L)
        assertEquals(RefreshState.Idle, rig.feed.refresh.value)
        assertEquals(listOf(RefreshState.Idle, RefreshState.Busy, RefreshState.Idle), rig.states)
        rig.at(7_100L)
        assertEquals(listOf(0L, 2_000L, 7_100L), rig.starts)
        rig.stop()
    }

    @Test
    fun aRefreshTappedDuringARequestRunsASecondAfterIt() = runTest {
        val rig = Rig(this, listOf(fresh), nyc)
        rig.at(50L) { refresh() }
        assertEquals(RefreshState.Busy, rig.feed.refresh.value)
        rig.at(1_100L)
        assertEquals(listOf(0L, 1_000L), rig.starts)
        assertEquals(RefreshState.Idle, rig.feed.refresh.value)
        rig.stop()
    }

    @Test
    fun aFailedRefreshSaysSoUntilAReplyComes() = runTest {
        val rig = Rig(this, listOf(fresh, AreaResult.Failed(), fresh), nyc)
        rig.at(2_000L) { refresh() }
        rig.at(2_100L)
        assertEquals(RefreshState.Failed, rig.feed.refresh.value)
        // The next poll, after the 2 s backoff, answers.
        rig.at(4_200L)
        assertEquals(listOf(0L, 2_000L, 4_100L), rig.starts)
        assertEquals(RefreshState.Idle, rig.feed.refresh.value)
        rig.stop()
    }

    @Test
    fun aFailingServerIsPolledWithBackoff() = runTest {
        val alone = Rig(this, listOf(AreaResult.Failed()), nyc)
        alone.at(40_000L)
        // Polls alone back off: 2 s, 4 s, 8 s, 16 s after each failure.
        assertEquals(listOf(0L, 2_100L, 6_200L, 14_300L, 30_400L), alone.starts)
        alone.stop()
    }

    @Test
    fun tappingRefreshAgainstAFailingServerAsksAtMostEveryFiveSeconds() = runTest {
        val rig = Rig(this, listOf(AreaResult.Failed()), nyc)
        var t = 0L
        while (t < 40_000L) {
            t += 200L
            rig.at(t) { refresh() }
        }
        // A tap five times a second: the first two taps wait for the backoff's own polls, then one request
        // per 5 s, the pace of a healthy poll. The button shows the wait instead of spinning.
        assertEquals(listOf(0L, 2_100L, 6_200L, 11_200L, 16_200L, 21_200L, 26_200L, 31_200L, 36_200L), rig.starts)
        assertTrue(rig.states.any { it is RefreshState.Held })
        assertTrue(RefreshState.Failed in rig.states)
        rig.stop()
    }

    @Test
    fun aJumpAsksForItsDestinationBeforeTheCameraLands() = runTest {
        val rig = Rig(this, listOf(fresh), nyc)
        rig.at(0L) { viewDrawn(nyc) }
        rig.at(2_000L) { jumpTo(mexico) }
        assertEquals(listOf(0L, 2_000L), rig.starts)
        assertEquals(mexico, rig.views.last())
        rig.at(2_010L) { cameraMoving(byUser = false) }
        // Mid-flight the map draws somewhere in between. The landing settles on what was already asked for.
        rig.at(2_700L) { viewDrawn(portrait(30.0, -86.0, 6.0)) }
        rig.at(3_400L) { cameraIdle(mexico) }
        rig.at(7_200L)
        assertEquals(listOf(0L, 2_000L, 7_100L), rig.starts)
        assertEquals(mexico, rig.views.last())
        rig.stop()
    }

    @Test
    fun aJumpThatNeverLandsStopsStandingInForTheView() = runTest {
        val rig = Rig(this, listOf(fresh), nyc)
        rig.at(0L) { viewDrawn(nyc) }
        rig.at(2_000L) { jumpTo(mexico) }
        rig.at(7_200L)
        assertEquals(listOf(0L, 2_000L, 7_100L), rig.starts)
        assertEquals(nyc, rig.views.last())
        rig.stop()
    }

    @Test
    fun theOpeningIsAskedForBeforeTheMapDrawsAndAStaleReplyIsRetried() = runTest {
        val rig = Rig(this, listOf(AreaResult.Answered(42_000L), fresh), mexico)
        rig.at(3_000L)
        assertEquals(listOf(0L, 2_100L), rig.starts)
        assertEquals(listOf(mexico, mexico), rig.views)
        rig.stop()
    }

    @Test
    fun comingBackToTheScreenAsksAtOnceAsANewPlace() = runTest {
        val rig = Rig(this, listOf(fresh), nyc)
        rig.at(0L) { viewDrawn(nyc) }
        rig.at(3_000L)
        rig.job.cancel()
        advanceTimeBy(60_000L)
        val back = ArrayList<Long>()
        val replies = ArrayDeque(listOf<AreaResult>(AreaResult.Answered(42_000L), fresh))
        val job = launch {
            rig.feed.run({ nyc }) {
                back += testScheduler.currentTime
                delay(100L)
                if (replies.size > 1) replies.removeFirst() else replies.first()
            }
        }
        advanceTimeBy(3_000L)
        runCurrent()
        assertEquals(listOf(63_000L, 65_100L), back)
        job.cancel()
        rig.stop()
    }

    @Test
    fun aRefreshCutOffWhenTheScreenStopsRunsWhenItComesBack() = runTest {
        val rig = Rig(this, listOf(fresh), nyc)
        rig.at(2_000L) { refresh() }
        rig.at(2_050L)
        rig.job.cancel()
        runCurrent()
        assertEquals(RefreshState.Busy, rig.feed.refresh.value)
        val job = launch { rig.feed.run({ nyc }) { delay(100L); fresh } }
        advanceTimeBy(60_000L)
        runCurrent()
        assertEquals(RefreshState.Idle, rig.feed.refresh.value)
        job.cancel()
        rig.stop()
    }
}

class AreaGeometryTest {
    private val nyc = portrait(40.7, -74.0, 9.0)

    @Test
    fun theSameViewIsNotANewPlace() {
        assertFalse(isNewArea(requestCircle(nyc), nyc))
        assertTrue(isNewArea(null, nyc))
    }

    @Test
    fun panningUpOrDownAQuarterOfTheScreenIsANewPlace() {
        val asked = requestCircle(nyc)
        assertFalse(isNewArea(asked, nyc.shifted(0.1)))
        assertFalse(isNewArea(asked, nyc.shifted(-0.2)))
        assertTrue(isNewArea(asked, nyc.shifted(0.25)))
        assertTrue(isNewArea(asked, nyc.shifted(-0.25)))
    }

    @Test
    fun panningSidewaysStaysInsideTheCircleLonger() {
        // The circle reaches the corners of a tall view, so it reaches well past its sides.
        val asked = requestCircle(nyc)
        assertFalse(isNewArea(asked, nyc.shifted(0.0, 0.5)))
        assertTrue(isNewArea(asked, nyc.shifted(0.0, 0.8)))
    }

    @Test
    fun zoomingInNeverAsksAndZoomingOutABitDoes() {
        val asked = requestCircle(nyc)
        assertFalse(isNewArea(asked, portrait(40.7, -74.0, 11.0)))
        assertFalse(isNewArea(asked, portrait(40.7, -74.0, 9.2)))
        assertTrue(isNewArea(asked, portrait(40.7, -74.0, 8.5)))
    }

    @Test
    fun aViewWiderThanTheCapComparesOnlyWhatARequestCouldCover() {
        // At zoom 4 the view spans thousands of miles but a request covers 250 nm round its centre.
        val wide = portrait(40.0, -95.0, 4.0)
        val asked = requestCircle(wide)
        assertEquals(250.0, asked.radiusNm, 0.0)
        assertFalse(isNewArea(asked, portrait(40.0, -95.0, 3.0)))
        assertFalse(isNewArea(asked, wide.shifted(0.0, 0.02)))
        assertTrue(isNewArea(asked, wide.shifted(0.0, 0.15)))
    }

    @Test
    fun anotherCityIsANewPlace() {
        assertTrue(isNewArea(requestCircle(nyc), portrait(19.43, -99.13, 9.0)))
        assertEquals(1.0, uncoveredShare(requestCircle(nyc), portrait(19.43, -99.13, 9.0)), 0.0)
    }

    @Test
    fun aViewAcrossTheAntimeridianIsComparedAcrossIt() {
        val fiji = ViewBox(-18.5, -17.0, 179.5, -179.5)
        assertFalse(isNewArea(requestCircle(fiji), fiji))
        assertFalse(isNewArea(requestCircle(fiji), ViewBox(-18.5, -17.0, 179.6, -179.4)))
    }

    @Test
    fun aJumpScalesTodaysViewToTheDestinationZoom() {
        val atParis = viewForJump(nyc, 9.0, CameraJump(48.86, 2.35, 11.0))
        assertEquals(lonSpan(nyc) / 4.0, lonSpan(atParis), 1e-9)
        assertEquals(48.86, (atParis.south + atParis.north) / 2.0, 0.01)
        assertEquals(2.35, (atParis.west + atParis.east) / 2.0, 1e-9)
        // About a quarter of the height in degrees, less a little for Paris being further north.
        val ratio = (atParis.north - atParis.south) / (nyc.north - nyc.south)
        assertTrue("ratio $ratio", ratio in 0.18..0.25)
        // Close enough that the map landing there is not a new place.
        assertFalse(isNewArea(requestCircle(atParis), portrait(48.86, 2.35, 11.0)))
    }

    @Test
    fun aJumpBeforeTheMapHasDrawnAsksWide() {
        assertEquals(boxAround(48.86, 2.35), viewForJump(null, null, CameraJump(48.86, 2.35, 11.0)))
        val world = viewForJump(ViewBox(-10.0, 10.0, -100.0, 100.0), 3.0, CameraJump(0.0, 170.0, 1.0))
        assertEquals(-180.0, world.west, 0.0)
        assertEquals(180.0, world.east, 0.0)
    }

    @Test
    fun medianAgeOfAReplyLeavesOutParkedAircraft() {
        fun row(age: Long, parked: Boolean = false) =
            PlaneRow("a", "", 0.0, 0.0, 0.0, 0.0, 0.0, "", "", "", fixAtMs = 100_000L - age, parkedSinceMs = if (parked) 1L else 0L)
        assertEquals(5_000L, medianAgeMs(listOf(row(42_000L), row(1_000L), row(5_000L)), 100_000L))
        assertEquals(42_000L, medianAgeMs(listOf(row(42_000L), row(1_000L)), 100_000L))
        // Around a big airport most rows can be parked, hours old. Measured at New York: median 23 min with them.
        val airport = List(30) { row(7_200_000L, parked = true) } + listOf(row(2_000L), row(4_000L), row(9_000L))
        assertEquals(4_000L, medianAgeMs(airport, 100_000L))
        assertNull(medianAgeMs(listOf(row(7_200_000L, parked = true)), 100_000L))
        assertNull(medianAgeMs(emptyList(), 100_000L))
    }

    @Test
    fun retryAfterInSecondsOnly() {
        assertEquals(30_000L, parseRetryAfter("30"))
        assertEquals(5_000L, parseRetryAfter(" 5 "))
        assertEquals(600_000L, parseRetryAfter("86400"))
        assertEquals(0L, parseRetryAfter("Wed, 21 Oct 2015 07:28:00 GMT"))
        assertEquals(0L, parseRetryAfter("-3"))
        assertEquals(0L, parseRetryAfter(null))
    }
}
