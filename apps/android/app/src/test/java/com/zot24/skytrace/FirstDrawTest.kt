package com.zot24.skytrace

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

/** What the aircraft wait for before they are drawn: nothing of the base map's, on the first style or on a switch. */
@OptIn(ExperimentalCoroutinesApi::class)
class FirstDrawTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val dark = """{"version":8,"sources":{},"layers":[{"id":"background","type":"background"}]}"""
    private val newer = dark.replace("background\"}", "background\",\"paint\":{}}")

    private fun docs(clock: () -> Long = System::currentTimeMillis, get: suspend (String) -> String?) =
        StyleDocs(File(folder.root, "styles"), { """{"asset":"$it"}""" }, clock, get)

    @Test
    fun theFirstStyleNeverHoldsTheAircraft() {
        val gate = StyleGate()
        // Nothing covers the map, so there is nothing to wait behind, however long the tiles take.
        gate.begin(MapStyle.DARK, covered = false)
        assertFalse(gate.holdsAircraft)
        gate.aircraftPushed()
        assertFalse(gate.holdsAircraft)
        assertFalse(gate.lift(MapStyle.DARK))
        // The plain background that stands in for a style, likewise.
        gate.begin(null, covered = false)
        assertFalse(gate.holdsAircraft)
    }

    @Test
    fun aSwitchPutsTheAircraftOnTheNewStyleAndThenWaitsForItsTiles() {
        val gate = StyleGate()
        gate.begin(MapStyle.TERRAIN, covered = true)
        assertFalse(gate.holdsAircraft)
        gate.aircraftPushed()
        assertTrue(gate.holdsAircraft)
        // A frame or a timeout of the style before says nothing about this one.
        assertFalse(gate.lift(MapStyle.DARK))
        assertTrue(gate.holdsAircraft)
        // All tiles drawn, or the time is up: the still goes, once.
        assertTrue(gate.lift(MapStyle.TERRAIN))
        assertFalse(gate.holdsAircraft)
        assertFalse(gate.lift(MapStyle.TERRAIN))
        assertTrue("a still hides the live aircraft for ${StyleGate.COVER_MS} ms", StyleGate.COVER_MS <= 3_000L)
    }

    @Test
    fun aStyleIsAskedForUntilItComesAndIsThenOnThePhone() = runTest {
        val replies = ArrayDeque(listOf(null, "<html>Sign in to the hotel's wifi</html>", """{"version":8}""", dark))
        val asked = ArrayList<Pair<String, Long>>()
        val docs = docs { url ->
            asked += url to currentTime
            replies.removeFirst()
        }
        assertNull(docs.saved(MapStyle.DARK))
        assertEquals(dark, docs.fetched(MapStyle.DARK))
        assertEquals(listOf(0L, 2_000L, 6_000L, 14_000L), asked.map { it.second })
        assertEquals(setOf("https://tiles.openfreemap.org/styles/dark"), asked.map { it.first }.toSet())
        // The next start has it without asking, and the other style is not taken for it.
        val next = docs { error("asked for $it") }
        assertEquals(dark, next.saved(MapStyle.DARK))
        assertNull(next.saved(MapStyle.TERRAIN))
        // The satellite style is in the app.
        assertEquals("""{"asset":"satellite.json"}""", next.saved(MapStyle.SATELLITE))
    }

    @Test
    fun aTileHostThatNeverAnswersIsAskedEveryHalfMinuteAtMost() = runTest {
        val times = ArrayList<Long>()
        val docs = docs { times += currentTime; null }
        val waiting = async { docs.fetched(MapStyle.DARK) }
        testScheduler.advanceTimeBy(300_000L)
        testScheduler.runCurrent()
        waiting.cancel()
        assertEquals(30_000L, times.zipWithNext { a, b -> b - a }.max())
        assertTrue("asked ${times.size} times in 5 minutes", times.size in 10..14)
    }

    @Test
    fun aKeptStyleIsFetchedAgainOnceADayAndAFailureLosesNothing() = runTest {
        // The clock runs on: one that stood still would be behind the time the file is written at.
        var ahead = 0L
        var reply: String? = dark
        var asked = 0
        val docs = docs({ System.currentTimeMillis() + ahead }) { asked++; reply }
        docs.fetched(MapStyle.DARK)
        docs.refresh(MapStyle.DARK)
        assertEquals(1, asked)
        ahead = 25 * 3_600_000L
        reply = null
        docs.refresh(MapStyle.DARK)
        assertEquals(2, asked)
        assertEquals(dark, docs.saved(MapStyle.DARK))
        reply = newer
        docs.refresh(MapStyle.DARK)
        assertEquals(newer, docs.saved(MapStyle.DARK))
        docs.refresh(MapStyle.SATELLITE)
        assertEquals(3, asked)
    }

    @Test
    fun thePlainStyleIsAStyleThatNeedsNoTileHost() {
        for (style in MapStyle.entries) {
            val plain = plainStyle(style)
            assertTrue(isStyle(plain))
            assertEquals(0, JSONObject(plain).getJSONObject("sources").length())
            assertEquals(style.ground, JSONObject(plain).getJSONArray("layers").getJSONObject(0).getJSONObject("paint").getString("background-color"))
        }
    }

    /** The map withholds all of a source's tile while any label in it waits for its font, so names have a source of their own. */
    @Test
    fun theAircraftsSourceHasNoTextToWaitForAFont() {
        fun plane(hex: String, callsign: String, altFt: Double, gsKt: Double) =
            VisiblePlane(hex, callsign, "A320", "EC-$hex", altFt, gsKt, 90.0, 40.0, -3.0, 1f, Silhouette.NARROW_BODY)
        val planes = listOf(plane("a", "IBE1", 30_000.0, 440.0), plane("b", "IBE2", 31_000.0, 450.0), plane("c", "", 0.0, 12.0))
        val body = StringBuilder()
        appendPlaneJson(body, planes, "a", setOf("a"), emptySet())
        val features = JSONObject(body.toString()).getJSONArray("features")
        assertEquals(3, features.length())
        for (i in 0 until 3) assertFalse(features.getJSONObject(i).getJSONObject("properties").has("cs"))

        fun names(zoom: Double): List<String> {
            appendNameJson(body, planes, setOf("b"), zoom)
            val rows = JSONObject(body.toString()).getJSONArray("features")
            return (0 until rows.length()).map { rows.getJSONObject(it).getJSONObject("properties").getString("cs") }
        }
        // In the air the ones [placeLabels] chose, and on the ground everyone, once zoomed in to an airport.
        assertEquals(listOf("IBE2"), names(8.0))
        assertEquals(listOf("IBE2", "EC-c"), names(GROUND_ZOOM))
    }
}
