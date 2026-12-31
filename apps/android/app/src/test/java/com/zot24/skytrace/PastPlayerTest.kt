package com.zot24.skytrace

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** What the playback asks the backend for, and when. The reply's parsing runs on another thread: [settle] waits for it. */
@OptIn(ExperimentalCoroutinesApi::class)
class PastPlayerTest {
    private val step = 900_000L
    private val from = 1_797_510_600_000L
    private val around = ViewBox(48.3, 51.2, 6.1, 9.9)
    private val asked = ArrayList<String>()
    /** What the next requests for a step are answered with, before they are answered as usual. */
    private val refusals = ArrayDeque<Pair<Int, String>?>()

    private suspend fun get(url: String): Pair<Int, String>? {
        asked += url.substringAfter("https://b.test/v1/")
        // A request is never answered in the moment it is made.
        kotlinx.coroutines.delay(20L)
        if (url.endsWith("/playback")) return 200 to """{"step_ms":$step,"from_ms":$from,"to_ms":${from + 10 * step},"holes":[],"complete":true}"""
        if ("/flights/" in url) return 404 to ""
        if (refusals.isNotEmpty()) return refusals.removeFirst()
        val at = url.substringAfter("/playback/").substringBefore('?').toLong()
        val points = (0..900 step 300).joinToString(",") { "[$it,50.0,${7.0 + it / 1000.0},30000,400,90]" }
        return 200 to """{"from_ms":$at,"to_ms":${at + step},"one_in":1,"count":1,"tracks":[{"icao":"4ca7b5","flight":"4ca7b5-$at","callsign":"EIN1AB","source":"skytrace","points":[$points]}]}"""
    }

    private fun steps() = asked.filter { it.startsWith("playback/") }.map { (it.removePrefix("playback/").substringBefore('?').toLong() - from) / step }

    /** Lets replies come until [done]: they are read on a thread of their own. */
    private fun TestScope.settle(what: String, done: () -> Boolean) {
        val limit = System.nanoTime() + 20_000_000_000L
        while (true) {
            advanceTimeBy(10L)
            runCurrent()
            if (done()) return
            check(System.nanoTime() < limit) { "timed out waiting for $what, asked $asked" }
            Thread.sleep(1L)
        }
    }

    private fun play(body: TestScope.(PastPlayer) -> Unit) = runTest {
        val player = PastPlayer(this, ::get) { "https://b.test" }
        assertFalse(player.enter(from, around, play = false))
        assertEquals(600_000L, player.offer())
        body(player)
        player.leave()
    }

    @Test
    fun aStillClockAsksForItsOwnStepOnce() = play { player ->
        assertTrue(player.enter(from + 60_000L, around, play = false))
        assertTrue(player.active && player.waiting && player.shown == null)
        settle("the step") { !player.waiting }
        assertEquals(listOf("playback", "playback/$from?bbox=6,48,10,52"), asked)
        assertEquals(listOf(7.06), player.planes().map { it.lon })
        // Moving the clock inside the step, or the map inside the box, asks for nothing.
        player.seek(from + 600_000L)
        for (t in 0L..2_000L step 100L) player.viewDrawn(ViewBox(48.0, 51.0, 6.0, 9.0), t)
        advanceTimeBy(5_000L)
        runCurrent()
        assertEquals(1, steps().size)
        assertEquals(listOf(7.6), player.planes().map { it.lon })
        // A map that comes to rest elsewhere does, once it rests.
        for (t in 0L..200L step 50L) player.viewDrawn(ViewBox(40.0, 42.0, 1.0, 3.0), 5_000L + t)
        assertFalse(player.waiting)
        player.viewDrawn(ViewBox(40.0, 42.0, 1.0, 3.0), 5_300L)
        assertTrue(player.waiting)
        // Until those tracks are here the ones at hand stay.
        assertEquals(1, player.planes().size)
        settle("the other box") { !player.waiting }
        assertEquals("playback/$from?bbox=0,40,4,42", asked.last())
    }

    @Test
    fun aRunningClockHasTheNextStepHereBeforeItGetsThere() = play { player ->
        player.enter(from + step - 30_000L, around, play = true)
        assertTrue(player.playing)
        player.advance(100L)
        // The first tracks are not here: the clock waits.
        assertEquals(from + step - 30_000L, player.tMs)
        settle("two steps") { steps() == listOf(0L, 1L) && !player.waiting }
        advanceTimeBy(100L)
        settle("the next") { player.apply { advance(100L) }.tMs > from + step }
        assertFalse(player.waiting)
        player.toggle()
        val stood = player.tMs
        player.advance(1_000L)
        assertEquals(stood, player.tMs)
    }

    @Test
    fun aRefusedStepIsAskedForAgainAfterARestThatGrows() = play { player ->
        refusals.addAll(listOf(429 to "", 503 to "", null))
        player.enter(from, around, play = false)
        advanceTimeBy(1_000L)
        runCurrent()
        assertEquals(1, steps().size)
        assertFalse(player.failing)
        settle("the second try") { steps().size == 2 }
        settle("its failure") { player.failing }
        settle("the reply") { !player.waiting }
        assertEquals(listOf(0L, 0L, 0L, 0L), steps())
        assertFalse(player.failing)
    }

    @Test
    fun aStepWithNothingHeldIsAnEmptyMapAndTheSampleStaysTheSame() = play { player ->
        refusals.add(404 to """{"error":"nothing is held of that time"}""")
        player.enter(from, around, play = false)
        settle("the answer") { !player.waiting }
        assertEquals(emptyList<VisiblePlane>(), player.planes())
        refusals.add(200 to """{"from_ms":${from + step},"to_ms":${from + 2 * step},"one_in":4,"count":0,"tracks":[]}""")
        player.seek(from + step)
        settle("the sample") { steps().size == 2 && !player.waiting }
        player.seek(from + 2 * step)
        settle("the next sample") { steps().size == 3 && !player.waiting }
        assertTrue(asked.last().endsWith("&one_in=4"))
    }

    @Test
    fun backToLiveForgetsTheMomentAndAsksNothingMore() = play { player ->
        player.enter(from + 60_000L, around, play = true, picked = "4ca7b5")
        settle("the aircraft") { player.plane() != null }
        assertEquals("EIN1AB", player.plane()!!.callsign)
        assertEquals("4ca7b5-$from", player.track()!!.flight)
        settle("its flight asked for") { "flights/4ca7b5-$from" in asked }
        player.leave()
        assertTrue(!player.active && !player.playing && player.shown == null && player.hex == null && player.count == null)
        val before = asked.size
        advanceTimeBy(10_000L)
        runCurrent()
        assertEquals(before, asked.size)
        assertNull(player.plane())
    }
}
