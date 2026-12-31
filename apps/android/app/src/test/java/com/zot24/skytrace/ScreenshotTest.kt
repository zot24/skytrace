package com.zot24.skytrace

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.os.SystemClock
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeDown
import androidx.lifecycle.viewModelScope
import androidx.work.testing.WorkManagerTestInitHelper
import com.github.takahirom.roborazzi.captureRoboImage
import kotlinx.coroutines.cancel
import okhttp3.OkHttpClient
import org.junit.After
import androidx.datastore.preferences.core.edit
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.rules.ExternalResource
import org.robolectric.Shadows.shadowOf
import android.content.ComponentName
import androidx.activity.ComponentActivity
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.getBoundsInRoot
import androidx.compose.ui.test.swipeUp
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowSystemClock
import java.io.ByteArrayOutputStream
import java.time.Duration
import java.util.TimeZone
import java.util.concurrent.CopyOnWriteArrayList

/**
 * Draws the real screen on the JVM, on a 360 x 640 dp phone, with a plain colour where the map would be: MapLibre
 * cannot run here. Every request is answered by [FakeBackend], so nothing reaches the network.
 *
 * `./gradlew recordRoborazziDebug` writes the images to `app/build/screenshots`. A plain `testDebugUnitTest`
 * runs the same steps and their checks without writing images. The images show clock times, so they change from
 * one recording to the next and are for looking at, not for comparing pixel by pixel.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w360dp-h640dp-xhdpi")
class ScreenshotTest {
    /** Outermost, so it also times the other rules and `tearDown`. A test here takes a few seconds, and waits 30 s at most for any one thing. */
    @get:Rule(order = 0)
    val guard = StallGuard()

    /** The compose rule draws in a bare ComponentActivity, which no manifest of the app declares: it is declared here, for every build type. */
    @get:Rule(order = 1)
    val host = object : ExternalResource() {
        override fun before() {
            val app = RuntimeEnvironment.getApplication()
            shadowOf(app.packageManager).addActivityIfNotPresent(ComponentName(app.packageName, ComponentActivity::class.java.name))
        }
    }

    @get:Rule(order = 2)
    val compose = createComposeRule()

    private lateinit var vm: SkyViewModel
    private lateinit var backend: FakeBackend
    private val zone = TimeZone.getDefault()

    @Before
    fun setUp() {
        TimeZone.setDefault(TimeZone.getTimeZone("UTC"))
        WorkManagerTestInitHelper.initializeTestWorkManager(RuntimeEnvironment.getApplication())
        backend = FakeBackend(placeholderPhoto())
        vm = freshModel()
    }

    /** The app as it starts, with the fake network in place before it asks for anything. */
    private fun freshModel(): SkyViewModel {
        val app = RuntimeEnvironment.getApplication()
        return SkyViewModel(app, OkHttpClient.Builder().addInterceptor(backend).build(), app.skyStore.data)
    }

    @After
    fun tearDown() {
        TimeZone.setDefault(zone)
        // Whatever a test did, no ADS-B feed was asked for anything: every aircraft comes from the backend. So does
        // the weather: the weather service is not asked either.
        val feeds = backend.asked.filter { isFeedHost(it) || "aviationweather.gov" in it }
        // Nothing else ends the view model: its polls and its writes of settings would go on into the next test.
        vm.viewModelScope.cancel()
        // Favourites and switches are saved on the device: left behind, they would show up in the next test's pictures.
        // A write the view model asked for may still be on its way, and it needs this thread: see [clearStore].
        clearStore(RuntimeEnvironment.getApplication().skyStore)
        RouteSource.clear()
        assertEquals(emptyList<String>(), feeds)
    }

    /** What the photo host serves: a grey card that says what it is, so no real photograph is in the repository. */
    private fun placeholderPhoto(): ByteArray {
        val bitmap = Bitmap.createBitmap(420, 280, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        canvas.drawColor(0xFF3A4654.toInt())
        val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xFFB8C4D2.toInt(); textSize = 22f; textAlign = Paint.Align.CENTER }
        canvas.drawText("aircraft photo placeholder", 210f, 146f, paint)
        return ByteArrayOutputStream().also { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
    }

    private fun start() {
        compose.setContent {
            SkytraceTheme {
                SkyScreen(vm) { modifier, _, _ ->
                    val style by vm.mapStyle.collectAsState()
                    // Roughly what each base map looks like under the controls: night blue, forest, pale land.
                    val ground = when (style) {
                        MapStyle.DARK -> Color(0xFF111A24)
                        MapStyle.SATELLITE -> Color(0xFF2F4A35)
                        MapStyle.TERRAIN -> Color(0xFFE9E5DC)
                    }
                    Box(modifier.background(ground))
                }
            }
        }
        await("the first aircraft") { vm.source == "skytrace" && vm.airports.isNotEmpty() }
    }

    /** Lets the screen's timers and the fake replies run until [done]. The screen's clock is virtual, so this is quick. */
    private fun await(what: String, done: () -> Boolean) {
        val deadline = System.nanoTime() + 30_000_000_000L
        while (true) {
            compose.waitForIdle()
            if (done()) return
            if (System.nanoTime() > deadline) error("timed out waiting for $what")
            compose.mainClock.advanceTimeBy(50L)
            // The area feed times its polls on the system clock, which stands still here unless it is moved along too.
            ShadowSystemClock.advanceBy(Duration.ofMillis(50L))
            Thread.sleep(5L)
        }
    }

    /** What [RouteStrip] says for the flight of [FakeBackend.HERO]. */
    private val routeStripText = "DUB  ✈  LHR"

    private fun shot(name: String) {
        compose.waitForIdle()
        compose.onRoot().captureRoboImage("build/screenshots/$name.png")
    }

    /** How far the flight sheet's body is scrolled, in pixels. */
    private fun bodyScroll(): Float =
        compose.onNodeWithText("DUB").fetchSemanticsNode().let { dub -> -dub.positionInRoot.y }

    private fun open(hex: String) {
        compose.runOnIdle { vm.focusAircraft(hex) }
        await("the flights of $hex") { vm.detail?.hex == hex && vm.flightsHex == hex && vm.routeLookedUp && vm.route != null }
    }

    private fun expand() {
        compose.runOnIdle { vm.detailExpanded = true }
        await("the photo") { vm.photo != null }
        await("the photo's image") { compose.onAllNodes(hasContentDescription("Photo of this aircraft", substring = true)).fetchSemanticsNodes().isNotEmpty() }
    }

    /** The header and the bottom sheet must leave the map some room: a sheet that reaches the header hides everything. */
    private fun assertSheetFits() {
        compose.waitForIdle()
        val height = compose.onRoot().fetchSemanticsNode().size.height
        val insets = vm.mapInsets
        assertTrue("header ${insets.top}px + sheet ${insets.bottom}px on a ${height}px screen", insets.top + insets.bottom <= height)
    }

    @Test
    fun flightSheetCollapsed() {
        start()
        open(FakeBackend.LONG_HAUL)
        assertNull(vm.detail?.emergency)
        shot("flight_collapsed")
        assertSheetFits()
        compose.runOnIdle { vm.setStyle(MapStyle.TERRAIN) }
        shot("flight_collapsed_terrain")
        compose.runOnIdle { vm.setStyle(MapStyle.SATELLITE) }
        shot("flight_collapsed_satellite")
        assertSheetFits()
    }

    @Test
    fun flightSheetExpandedWithEmergency() {
        start()
        open(FakeBackend.HERO)
        await("the profile") { vm.profile != null }
        assertEquals("Squawk 7700 · general emergency", vm.detail?.emergency?.let { it.substringBefore(" · ") + " · " + it.substringAfter(" · ").lowercase() })
        shot("flight_emergency_collapsed")
        assertSheetFits()
        val folded = bodyScroll()
        expand()
        // The folded sheet already fills its room here, so expanding has to bring what it adds into view.
        await("the expanded part") { bodyScroll() > folded }
        compose.onNode(hasContentDescription("Photo of this aircraft", substring = true)).assertIsDisplayed()
        // The route card has scrolled away to make room: its airports stay, on a strip under the banner.
        compose.onNodeWithText(routeStripText).assertIsDisplayed()
        shot("flight_expanded")
        assertSheetFits()
        compose.onNode(hasContentDescription("Photo of this aircraft", substring = true)).performScrollTo()
        shot("flight_expanded_photo")
        compose.onNodeWithText("Flight profile", substring = true).performScrollTo()
        shot("flight_expanded_profile")
        compose.onNodeWithText("Recent flights").performScrollTo()
        shot("flight_expanded_flights")
        await("the callsign's flights") { vm.callsignFlights != null }
        compose.onNodeWithText("Past flights of EIN154").performScrollTo()
        shot("flight_expanded_callsign")
        compose.onNodeWithText("Registration").performScrollTo()
        shot("flight_expanded_scrolled")
        compose.runOnIdle { vm.toggleFollow() }
        shot("flight_expanded_following")
        assertSheetFits()
    }

    /**
     * On a small phone the expanded sheet's body is a few lines tall. Wherever it is scrolled to, the sheet still
     * says which flight this is and where it is going; back at the top the route card says it and the strip is gone.
     */
    @Test
    @Config(sdk = [35], qualifiers = "w320dp-h568dp-xhdpi")
    fun aSmallPhoneKeepsTheRouteInSightWhenExpanded() {
        start()
        open(FakeBackend.HERO)
        shot("small_flight_collapsed")
        compose.onAllNodes(hasText(routeStripText)).assertCountEquals(0)
        expand()
        await("the route strip") { compose.onAllNodes(hasText(routeStripText)).fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithText("EIN154").assertIsDisplayed()
        compose.onNodeWithText(routeStripText).assertIsDisplayed()
        compose.onNodeWithText("14,200 ft").assertIsDisplayed()
        shot("small_flight_expanded")
        compose.onNodeWithText("Registration").performScrollTo()
        compose.onNodeWithText(routeStripText).assertIsDisplayed()
        shot("small_flight_expanded_scrolled")
        // A tap on the strip goes back to the whole card, which says the same and more.
        compose.onNodeWithText(routeStripText).performClick()
        await("the route card") { compose.onAllNodes(hasText(routeStripText)).fetchSemanticsNodes().isEmpty() }
        compose.onNodeWithText("DUB").assertIsDisplayed()
        shot("small_flight_expanded_top")
        assertSheetFits()
    }

    /** A swipe down on the expanded sheet folds it; it does not put the sheet away, which is what the next swipe does. */
    @Test
    fun aSwipeDownFoldsTheExpandedSheetBeforeItHidesIt() {
        start()
        open(FakeBackend.HERO)
        expand()
        compose.onNodeWithText("EIN154").performTouchInput { swipeDown(startY = centerY, endY = centerY + 300f) }
        compose.runOnIdle {
            assertEquals(false, vm.detailExpanded)
            assertEquals(false, vm.detailHidden)
        }
        compose.onNodeWithText("EIN154").performTouchInput { swipeDown(startY = centerY, endY = centerY + 300f) }
        compose.runOnIdle { assertEquals(true, vm.detailHidden) }
    }

    /** Folded, the body does not scroll, even where it is cut short: a swipe up on it expands the sheet. */
    @Test
    fun aSwipeUpOnTheFoldedBodyExpandsTheSheet() {
        start()
        open(FakeBackend.HERO)
        compose.onNodeWithText("DUB").performTouchInput { swipeUp(startY = centerY, endY = centerY - 300f) }
        compose.runOnIdle { assertEquals(true, vm.detailExpanded) }
    }

    /** A list dropped from the header lies over the sheet for as long as it is open. The sheet keeps its room. */
    @Test
    fun aListDroppedFromTheHeaderDoesNotSqueezeTheSheet() {
        start()
        open(FakeBackend.HERO)
        val sheet = vm.mapInsets.bottom
        compose.onNodeWithText("All aircraft").performClick()
        compose.onNodeWithText("Airliners").assertIsDisplayed()
        shot("flight_under_filter")
        assertEquals(sheet, vm.mapInsets.bottom)
        compose.onNodeWithText("Follow").assertIsDisplayed()
        compose.onNodeWithText("All aircraft").performClick()
        compose.onNodeWithText("Layers ▾").performClick()
        compose.onNodeWithText("Weather radar").assertIsDisplayed()
        assertEquals(sheet, vm.mapInsets.bottom)
        compose.onNodeWithText("Layers ▴").performClick()
        compose.onNode(hasSetTextAction()).performTextInput("ba 117")
        await("the search reply") { vm.aircraftHits.size >= 3 }
        shot("flight_under_search")
        assertEquals(sheet, vm.mapInsets.bottom)
        compose.onNodeWithText("Follow").assertIsDisplayed()
    }

    /** Held sideways the header leaves the sheet too little, so the sheet takes its least room and covers part of the header. */
    @Test
    @Config(sdk = [35], qualifiers = "w640dp-h360dp-xhdpi")
    fun aPhoneHeldSideways() {
        start()
        open(FakeBackend.HERO)
        shot("landscape_flight_collapsed")
        compose.onNodeWithText("EIN154").assertIsDisplayed()
        compose.onNodeWithText("Follow").assertIsDisplayed()
        assertTrue(compose.onNodeWithText("Follow").getBoundsInRoot().let { it.bottom - it.top } > 16.dp)
        expand()
        compose.onNodeWithText("Registration").performScrollTo().assertIsDisplayed()
        shot("landscape_flight_expanded")
        compose.onNodeWithText("Follow").assertIsDisplayed()
        compose.runOnIdle { vm.focusAirport(vm.airports.first { it.icao == "EGLL" }) }
        await("the board and the weather") { vm.board != null && vm.weather != null }
        shot("landscape_airport")
    }

    /** A flight whose track is gone says so under the row that was tapped, in the list it was tapped in. */
    @Test
    @Config(sdk = [35], qualifiers = "w360dp-h800dp-xhdpi")
    fun aReplayThatFailsSaysSoWhereItWasTapped() {
        start()
        open(FakeBackend.HERO)
        expand()
        await("the callsign's flights") { vm.callsignFlights != null }
        backend.lostTracks = true
        val row = compose.onNodeWithText("EI-NSA", substring = true).performScrollTo().getBoundsInRoot()
        compose.onNodeWithText("EI-NSA", substring = true).performClick()
        await("the note") { vm.replayNote != null }
        val note = compose.onNodeWithText("That flight's track is not available.").assertIsDisplayed().getBoundsInRoot()
        assertEquals(row.top, note.top)
        assertTrue(note.top > compose.onNodeWithText("Past flights of EIN154").getBoundsInRoot().bottom)
        shot("tall_replay_failed")
        assertNull(vm.replay)
    }

    /** A parked aircraft the lookup by address does not list opens from its link all the same: the search holds it. */
    @Test
    fun aLinkToAParkedAircraftOpensIt() {
        start()
        compose.runOnIdle { vm.openLink("skytrace://aircraft/${FakeBackend.STOOD}") }
        await("the parked aircraft") { vm.detail?.hex == FakeBackend.STOOD }
        assertEquals(true, vm.detail?.resting)
        assertEquals(40.463252, vm.detail!!.lat, 1e-6)
    }

    /** An aircraft that landed unheard is in no list of aircraft. Its link opens its last flight, which says how it ended. */
    @Test
    fun aLinkToAnAircraftThatLandedUnheardOpensItsLastFlight() {
        start()
        for (link in listOf("skytrace://aircraft/${FakeBackend.UNHEARD}", "https://skytrace.skylog.lat/#7.00/51.4706/-0.4619/ac/${FakeBackend.UNHEARD}")) {
            compose.runOnIdle { vm.openLink(link) }
            await("the last flight of $link") { vm.replay?.leg?.hex == FakeBackend.UNHEARD }
            compose.onNodeWithText("Replay · KLM1023").assertIsDisplayed()
            compose.onNodeWithText("Last seen landing at LHR, not heard on the ground. The landing is inferred from its approach.").assertIsDisplayed()
            compose.runOnIdle { vm.closeReplay() }
        }
        // A link to one of its flights opens that flight, not the newest: here the fake backend's stand-in for any other id.
        compose.runOnIdle { vm.openLink("https://skytrace.skylog.lat/#/flight/${FakeBackend.UNHEARD}-1700000000000") }
        await("the linked flight") { vm.replay != null }
        assertTrue(backend.asked.contains("https://skytrace.skylog.lat/v1/flights/${FakeBackend.UNHEARD}-1700000000000"))
        assertEquals("EIN152", vm.replay?.leg?.callsign)
        compose.runOnIdle { vm.closeReplay() }
        compose.runOnIdle { vm.openLink("skytrace://aircraft/${FakeBackend.UNHEARD}") }
        await("the last flight again") { vm.replay?.leg?.hex == FakeBackend.UNHEARD }
        shot("link_landed_unheard")
    }

    /** The same aircraft, typed into the search by its address: the row is its last flight, and a tap replays it. */
    @Test
    fun anAircraftThatLandedUnheardIsFoundByItsAddress() {
        start()
        compose.onNode(hasSetTextAction()).performTextInput(FakeBackend.UNHEARD)
        await("its last flight") { vm.aircraftHits.any { it is AircraftHit.LastFlight } }
        val hit = vm.aircraftHits.single() as AircraftHit.LastFlight
        assertEquals("KLM1023", hit.title)
        assertTrue(hit.line, hit.line.startsWith("B738 · PH-BXA · AMS → LHR · last seen landing at LHR "))
        assertTrue(hit.line, hit.line.endsWith(" ago, not heard on the ground"))
        shot("search_landed_unheard")
        compose.onNodeWithText("KLM1023").performClick()
        await("the replay") { vm.replay?.leg?.hex == FakeBackend.UNHEARD }
    }

    /** By its registration or callsign the search lists it apart: the row says how it was last seen, and a tap opens the flight that came down. */
    @Test
    fun anAircraftThatLandedUnheardIsFoundByItsRegistration() {
        backend.landedListed = true
        start()
        open(FakeBackend.HERO)
        for (query in listOf("KLM1023", "PH-BXA")) {
            compose.onNode(hasSetTextAction()).performTextInput(query)
            await("the row for $query") { vm.aircraftHits.any { it is AircraftHit.Landed } }
            val hit = vm.aircraftHits.single() as AircraftHit.Landed
            assertEquals("KLM1023", hit.title)
            assertTrue(hit.line, hit.line.startsWith("KLM · B738 · PH-BXA · last seen landing at LHR ") && hit.line.endsWith(" ago, not heard on the ground"))
            if (query == "PH-BXA") shot("search_landed_listed")
            compose.onNodeWithText(hit.line).performClick()
            await("the replay") { vm.replay?.leg?.hex == FakeBackend.UNHEARD }
            // It is not put on the map as an aircraft, and the one that was open is not left under its replay.
            assertNull(vm.fleet.one(FakeBackend.UNHEARD, System.currentTimeMillis()))
            assertNull(vm.selected)
            compose.runOnIdle { vm.closeReplay() }
        }
        // Its flight's track is gone: the airport it landed at opens, which lists it on its ground.
        backend.lostTracks = true
        compose.onNode(hasSetTextAction()).performTextInput("PH-BXA")
        await("the row") { vm.aircraftHits.any { it is AircraftHit.Landed } }
        compose.onNodeWithText((vm.aircraftHits.single() as AircraftHit.Landed).line).performClick()
        await("the airport") { vm.airportSheet?.icao == "EGLL" }
        assertNull(vm.replay)
    }

    /** The lookup by address says where it was last seen landing and by which flight, so a link asks for nothing else. */
    @Test
    fun aLinkToAnAircraftTheLookupListsAsLandedOpensThatFlight() {
        backend.landedListed = true
        start()
        compose.runOnIdle { vm.openLink("skytrace://aircraft/${FakeBackend.UNHEARD}") }
        await("the flight") { vm.replay?.leg?.hex == FakeBackend.UNHEARD }
        assertEquals(emptyList<String>(), backend.asked.filter { "/v1/search" in it || "${FakeBackend.UNHEARD}/flights" in it })
        assertNull(vm.fleet.one(FakeBackend.UNHEARD, System.currentTimeMillis()))
    }

    /** On a cold start a link can be known before there is a map to move: the move waits for the map, and only the last one counts. */
    @Test
    fun aCameraMoveWaitsForTheMap() {
        vm.openLink("skytrace://airport/GCTS")
        start()
        await("the sheet") { vm.airportSheet?.icao == "GCTS" }
        val moves = CopyOnWriteArrayList<CameraJump>()
        vm.viewModelScope.launch { vm.camera.collect { moves += it } }
        await("the move") { moves.isNotEmpty() }
        val field = vm.airports.first { it.icao == "GCTS" }
        assertEquals(listOf(CameraJump(field.lat, field.lon, 11.0)), moves.toList())
        // Taken once: a map that comes back is not moved again.
        val later = CopyOnWriteArrayList<CameraJump>()
        vm.viewModelScope.launch { vm.camera.collect { later += it } }
        compose.waitForIdle()
        assertEquals(emptyList<CameraJump>(), later.toList())
    }

    /** A row of an aircraft last seen landing here, and of a landing nobody heard, opens that flight with its track. */
    @Test
    fun aRowOfALandingNobodyHeardOpensItsFlight() {
        backend.unheard = true
        start()
        val heathrow = vm.airports.first { it.icao == "EGLL" }
        compose.runOnIdle { vm.focusAirport(heathrow) }
        await("the board") { vm.board?.groundInferred?.isNotEmpty() == true }
        await("the Ground tab") { compose.onAllNodes(hasText("Ground 87 + 1 inferred")).fetchSemanticsNodes().isNotEmpty() }
        // All three counts are on screen, whole: the longest wraps onto a line of its own instead of leaving the sheet.
        val sheet = compose.onRoot().fetchSemanticsNode().size.width
        for (label in listOf("Departures 298", "Arrivals 311 + 1 inferred", "Ground 87 + 1 inferred")) {
            val chip = compose.onNodeWithText(label).assertIsDisplayed().fetchSemanticsNode()
            assertTrue(label, chip.positionInRoot.x >= 0f && chip.positionInRoot.x + chip.size.width <= sheet)
        }
        compose.onNodeWithText("Ground 87 + 1 inferred").performClick()
        compose.onNodeWithText("Last seen landing here · 1").performScrollTo().assertIsDisplayed()
        shot("airport_ground_inferred")
        compose.onNodeWithText("KLM1023").performScrollTo().performClick()
        await("the replay") { vm.replay?.leg?.hex == FakeBackend.UNHEARD }
        assertNull(vm.airportSheet)
        assertNull(vm.boardNote)
        compose.onNodeWithText("Last seen landing at LHR, not heard on the ground. The landing is inferred from its approach.").assertIsDisplayed()
        shot("replay_landed_unheard")
        assertSheetFits()
        // The same flight, from its row under Arrivals.
        compose.runOnIdle { vm.closeReplay(); vm.focusAirport(heathrow) }
        await("the board again") { vm.board != null }
        compose.runOnIdle { vm.openBoardRow(arrivalRow(vm.board!!.arrivals.first { it.landingInferred })) }
        await("the replay") { vm.replay?.leg?.hex == FakeBackend.UNHEARD }
        // When its track is gone, the board says so.
        backend.lostTracks = true
        compose.runOnIdle { vm.closeReplay(); vm.focusAirport(heathrow) }
        await("the board a third time") { vm.board != null }
        compose.runOnIdle { vm.openBoardRow(arrivalRow(vm.board!!.arrivals.first { it.landingInferred })) }
        await("the note") { vm.boardNote != null }
        assertEquals("That flight's track is not available.", vm.boardNote)
        assertNull(vm.replay)
    }

    /** The note under a board's rows comes after the last of them, in the one scroll of the sheet, never over a row. */
    @Test
    fun theNoteUnderABoardFollowsItsLastRow() {
        start()
        compose.runOnIdle { vm.focusAirport(vm.airports.first { it.icao == "EGLL" }) }
        await("the board and the weather") { vm.board != null && vm.weather != null }
        await("the tabs") { compose.onAllNodes(hasText("Departures 298")).fetchSemanticsNodes().isNotEmpty() }
        val note = compose.onNodeWithText("Take-offs observed in the last 12 h", substring = true).performScrollTo().assertIsDisplayed().getBoundsInRoot()
        val last = compose.onNodeWithText("UAL931").assertIsDisplayed().getBoundsInRoot()
        assertTrue("the note at ${note.top} starts under the last row, which ends at ${last.bottom}", note.top >= last.bottom)
        shot("airport_departures_end")
    }

    /** The age of the weather report is counted while the sheet is open, and NOAA is credited beside the report. */
    @Test
    fun theWeatherReportAgesWhileTheSheetIsOpen() {
        start()
        compose.runOnIdle { vm.focusAirport(vm.airports.first { it.icao == "EGLL" }) }
        await("the weather") { compose.onAllNodes(hasText("Report 20 min ago")).fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithText("METAR: NOAA Aviation Weather Center").assertExists()
        // Three minutes on, with the same report held: the sheet reads the clock again, it does not keep the age it opened with.
        compose.runOnIdle { vm.wallClock = { System.currentTimeMillis() + 3 * 60_000L } }
        await("an older report") { compose.onAllNodes(hasText("Report 23 min ago")).fetchSemanticsNodes().isNotEmpty() }
    }

    /** The app is offered every link to the web app. One it cannot show goes on to a browser, and none is left waiting. */
    @Test
    fun aWebLinkTheAppCannotShowIsPassedToABrowser() {
        start()
        for (hash in listOf("#/cs/BA117", "#/alerts", "#4.20/47.0000/8.0000/stats", "#4.20/47.0000/8.0000", "#/apt/US-0571")) {
            val link = "https://skytrace.skylog.lat/$hash"
            compose.runOnIdle { vm.openLink(link) }
            compose.runOnIdle {
                assertEquals(link, vm.browserLink)
                vm.browserLink = null
            }
        }
        for (link in listOf("https://skytrace.skylog.lat/", "https://skytrace.skylog.lat/#", "skytrace://airport/ZZZZ", "skytrace://nothing/here")) {
            compose.runOnIdle { vm.openLink(link) }
            compose.runOnIdle { assertNull(link, vm.browserLink) }
        }
        compose.runOnIdle { vm.openLink("https://skytrace.skylog.lat/#/apt/LHR") }
        await("the airport") { vm.airportSheet?.icao == "EGLL" }
        assertNull(vm.browserLink)
        // The unknown airports above are not left waiting to open later.
        compose.runOnIdle { vm.closeAirport() }
        await("nothing reopens") { true }
        assertNull(vm.airportSheet)
    }

    /** A backend without the route, or one that knows no flight under the callsign, answers 404: no heading, and no second request. */
    @Test
    fun aCallsignWithoutHistoryShowsNoListAndIsAskedOnce() {
        start()
        open(FakeBackend.LONG_HAUL)
        expand()
        await("the callsign request") { backend.asked.any { "/v1/callsign/BAW117/flights" in it } }
        compose.waitForIdle()
        assertNull(vm.callsignFlights)
        assertEquals(0, compose.onAllNodes(hasText("Past flights of", substring = true)).fetchSemanticsNodes().size)
        compose.runOnIdle { vm.detailExpanded = false }
        expand()
        assertEquals(1, backend.asked.count { "/v1/callsign/" in it })
        // The aircraft's own list is still there.
        compose.onNodeWithText("Recent flights").performScrollTo()
    }

    /** The same sheets on a phone of today's usual height, where nothing has to give way. */
    @Test
    @Config(sdk = [35], qualifiers = "w360dp-h800dp-xhdpi")
    fun tallerPhone() {
        start()
        open(FakeBackend.HERO)
        shot("tall_flight_collapsed")
        expand()
        shot("tall_flight_expanded")
        compose.onNodeWithText("Flight profile", substring = true).performScrollTo()
        shot("tall_flight_expanded_profile")
        compose.onNodeWithText("Recent flights").performScrollTo()
        shot("tall_flight_expanded_chart")
        compose.onNodeWithText("Registration").performScrollTo()
        compose.onNodeWithText("Past flights of EIN154").performScrollTo()
        shot("tall_flight_expanded_callsign")
        shot("tall_flight_expanded_end")
        assertSheetFits()
        compose.runOnIdle { vm.focusAirport(vm.airports.first { it.icao == "EGLL" }) }
        await("the board and the weather") { vm.board != null && vm.weather != null }
        shot("tall_airport")
        assertSheetFits()
    }

    /** A destination nobody observed and no schedule fits is the backend's prediction, and every line of the card says so. */
    @Test
    fun flightSheetWithAnExpectedDestination() {
        start()
        open(FakeBackend.DIVERTED_START)
        val route = vm.route!!
        assertTrue(route.expected)
        assertEquals("LHR → DUB (expected)", route.label)
        assertEquals("Expected · usually flies to DUB · 86% confidence · 12 flights heard", route.basis)
        compose.onNodeWithText("expected · Dublin").assertIsDisplayed()
        shot("flight_expected")
        assertSheetFits()
        expand()
        compose.onNodeWithText("Recent flights").performScrollTo()
        compose.onNodeWithText("In the air, expected DUB", substring = true).performScrollTo().assertIsDisplayed()
        shot("flight_expected_flights")
    }

    /** The schedule the phone holds stays when the backend expects the same airport, and says it is usually flown. */
    @Test
    fun aScheduleTheBackendAgreesWithSaysSo() {
        start()
        open(FakeBackend.LONG_HAUL)
        await("the leg") { vm.route?.basis?.contains("usually flown") == true }
        assertEquals("Scheduled route · departure observed · usually flown, 92%", vm.route?.basis)
        assertEquals(false, vm.route?.expected)
        shot("flight_schedule_usual")
    }

    /** Against a backend from before predictions, nothing is called expected anywhere. */
    @Test
    fun anOlderBackendShowsNoPredictions() {
        backend.predictions = false
        start()
        open(FakeBackend.DIVERTED_START)
        // The route arrives after the sheet opens; on a slow machine the first read is too early.
        await("the route") { vm.route?.label == "LHR → ?" }
        assertEquals(false, vm.route?.expected)
        compose.runOnIdle { vm.focusAirport(vm.airports.first { it.icao == "EGLL" }) }
        await("the board") { vm.board != null }
        assertEquals(false, vm.board?.predicts)
        // The tabs are drawn a frame after the board arrives.
        await("the Arrivals tab") { compose.onAllNodes(hasText("Arrivals 312")).fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithText("Arrivals 312").performClick()
        compose.onAllNodes(hasText("Expected", substring = true)).assertCountEquals(0)
        compose.onAllNodes(hasText("Usually", substring = true)).assertCountEquals(0)
        shot("airport_arrivals_older_backend")
    }

    /** With the sheet expanded and scrolled, what slides under the pinned emergency banner fades out instead of being cut. */
    @Test
    fun whatScrollsUnderThePinnedBannerFades() {
        start()
        open(FakeBackend.HERO)
        expand()
        compose.onNodeWithText("Flight profile", substring = true).performScrollTo()
        compose.onNodeWithText("DUB").performScrollTo()
        // The route card sits half under the banner: scrolled a little, as a finger leaves it.
        compose.onNodeWithText("Flight profile", substring = true).performTouchInput { swipeUp(startY = centerY, endY = centerY - 46.dp.toPx(), durationMillis = 400) }
        shot("flight_expanded_route_under_banner")
    }

    @Test
    fun selectedPill() {
        start()
        open(FakeBackend.HERO)
        compose.runOnIdle { vm.hideDetail() }
        shot("selected_pill")
    }

    @Test
    fun replaySheet() {
        start()
        open(FakeBackend.HERO)
        compose.runOnIdle { vm.openReplay(vm.flights!![2]) }
        await("the replay") { vm.replay != null }
        compose.runOnIdle { vm.replaySeek(0.42f) }
        shot("replay")
        assertSheetFits()
    }

    @Test
    fun airportSheetWithBoard() {
        start()
        compose.runOnIdle { vm.focusAirport(vm.airports.first { it.icao == "EGLL" }) }
        await("the board and the weather") { vm.board != null && vm.weather != null }
        shot("airport_departures")
        assertSheetFits()
        // The weather is the backend's: asked of it, decoded by it, and shown with the report whole.
        assertTrue(backend.asked.contains("https://skytrace.skylog.lat/v1/airports/EGLL/weather"))
        compose.onNodeWithText("240° 12 kt").assertExists()
        compose.onNodeWithText("Q1018", substring = true).assertExists()
        assertEquals(true, vm.board?.predicts)
        // The tabs are drawn a frame after the board arrives.
        await("the Arrivals tab") { compose.onAllNodes(hasText("Arrivals 312")).fetchSemanticsNodes().isNotEmpty() }
        // What usually leaves comes first, as habit, and the flights heard follow under a heading of their own.
        compose.onNodeWithText("Usually leaves · 41").performScrollTo().assertIsDisplayed()
        compose.onNodeWithText("not heard leaving, 47 min past its usual time", substring = true).performScrollTo().assertIsDisplayed()
        shot("airport_usually_leaves")
        compose.onAllNodes(hasText("VLG7823")).assertCountEquals(0)
        compose.onNodeWithText("Show 2 more").performScrollTo().performClick()
        compose.onNodeWithText("VLG7823").performScrollTo().assertIsDisplayed()
        compose.onNodeWithText("Departed · 298").performScrollTo().assertIsDisplayed()
        compose.onNodeWithText("left 12 min after its usual time", substring = true).performScrollTo().assertIsDisplayed()
        shot("airport_departed_from_habit")
        compose.onNodeWithText("Arrivals 312").performScrollTo().performClick()
        compose.onNodeWithText("Usually arrives · 2").assertExists()
        compose.onNodeWithText("Expected · 23").assertIsDisplayed()
        compose.onNodeWithText("from DUB · 94%").assertIsDisplayed()
        compose.onNodeWithText("from MAD · published route").assertExists()
        shot("airport_arrivals")
        // The lists scroll with the weather: the end of the list is where the note says what "expected" means.
        compose.onNodeWithText("A prediction, not a schedule", substring = true).performScrollTo()
        // The board is a list of its own inside the sheet, and the expected flights come first in it.
        compose.onNodeWithText("usual route · 50%").assertExists()
        compose.onNodeWithText("Landed · 312").performScrollTo().assertIsDisplayed()
        shot("airport_arrivals_landed")
        compose.onNodeWithText("Ground 87").performClick()
        shot("airport_ground")
        assertSheetFits()
    }

    @Test
    fun searchResults() {
        start()
        compose.onNode(hasSetTextAction()).performTextInput("ba 117")
        await("the search reply") { vm.aircraftHits.size >= 3 }
        shot("search_flight")
        compose.onNodeWithText("×").performClick()
        compose.onNode(hasSetTextAction()).performTextInput("london")
        await("no flight for a place name") { vm.aircraftHits.none { it is AircraftHit.Found } }
        shot("search_airport")
    }

    /** A flight nobody hears over the ocean is found by its number, and opens where the backend reckons it is, saying so. */
    @Test
    fun anEstimatedFlightOpensFromSearch() {
        start()
        compose.onNode(hasSetTextAction()).performTextInput("ba 176a")
        await("the search reply") { vm.aircraftHits.isNotEmpty() }
        val hit = vm.aircraftHits.single() as AircraftHit.Found
        assertEquals(ResultState.ESTIMATED, hit.result.state)
        assertEquals("British Airways · B772 · estimated position · last heard 1 h 12 min ago", hit.line)
        shot("search_estimated")
        compose.onNodeWithText("BAW176A").performClick()
        await("the sheet") { vm.detail?.hex == FakeBackend.OCEANIC }
        assertEquals(true, vm.detail?.estimated)
        compose.onNodeWithText("Estimated position · last heard 1 h 12 min ago").assertIsDisplayed()
        compose.onNodeWithText("within about 460 km · towards LHR").assertIsDisplayed()
        compose.onNodeWithText("Altitude · as last heard").assertIsDisplayed()
        // The map has gone to it, and the replies around it go on listing it as estimated: it stays one.
        await("the replies around it") { backend.asked.any { "/v2/point/" in it && "/-4" in it } }
        compose.waitForIdle()
        assertEquals(true, vm.detail?.estimated)
        assertEquals(53.274772, vm.detail!!.lat, 1e-6)
        shot("flight_estimated_from_search")
    }

    @Test
    fun layersControl() {
        start()
        compose.onNodeWithText("Layers ▾").performClick()
        shot("layers")
        compose.onNodeWithText("Weather radar").performClick()
        compose.onNodeWithText("Layers ▴").performClick()
        compose.onNodeWithText("All aircraft").performClick()
        shot("aircraft_filter")
    }

    @Test
    fun emergenciesList() {
        start()
        await("the emergencies") { vm.emergencies.size == 3 }
        compose.onNode(hasContentDescription("3 aircraft declaring an emergency")).performClick()
        shot("emergencies")
    }

    /** A style can take long to come where the tile host is slow. The word for it fits beside the emergencies and does not push the search box down. */
    @Test
    fun theHeaderKeepsItsHeightWhileAStyleLoads() {
        start()
        await("the emergencies") { vm.emergencies.size == 3 }
        compose.waitForIdle()
        val height = vm.mapInsets.top
        compose.runOnIdle { vm.styleLoading = MapStyle.TERRAIN }
        shot("style_loading")
        assertEquals(height, vm.mapInsets.top)
        compose.onNode(hasContentDescription("Loading the terrain map")).assertIsDisplayed()
        compose.runOnIdle { vm.emergencies = emptyList() }
        shot("style_loading_word")
        assertEquals(height, vm.mapInsets.top)
        compose.onNodeWithText("Loading…").assertIsDisplayed()
    }

    @Test
    fun aboutWithStatsAndAlerts() {
        start()
        compose.onNodeWithText("ⓘ").performClick()
        shot("credits")
        assertSheetFits()
        // Each feed and each licence that asks for a link is one that can be tapped.
        for (label in listOf("adsb.fi ↗", "adsb.lol ↗", "Open Database License (ODbL) 1.0 ↗", "FlyItalyADSB ↗", "CC BY-SA 4.0 ↗", "The OpenSky Network ↗")) {
            compose.onNodeWithText(label).performScrollTo().assert(androidx.compose.ui.test.hasClickAction())
        }
        compose.onNodeWithText("About and server address").performClick()
        await("the statistics") { vm.stats != null }
        shot("about")
        compose.onNodeWithText("Save").performScrollTo()
        shot("about_scrolled")
    }

    /**
     * The server address is a Skytrace backend or nothing. An ADS-B feed's host is refused without a request, a
     * server that does not answer `/health` as a backend is refused after that one request, and both leave the
     * address as it was. A backend somewhere else is taken, and asked from then on.
     */
    @Test
    fun onlyASkytraceBackendIsTakenAsTheServerAddress() {
        start()
        compose.runOnIdle { vm.saveBaseUrl("https://api.adsb.lol") }
        assertEquals(
            "api.adsb.lol is an ADS-B feed, not a Skytrace backend. Skytrace reads feeds only through its backend, so this address was not saved.",
            vm.serverNote,
        )
        assertEquals(DEFAULT_BASE, vm.baseUrl)
        compose.runOnIdle { vm.saveBaseUrl("https://example.org") }
        await("the answer about example.org") { !vm.serverChecking && vm.serverNote != null }
        assertEquals("example.org is not a Skytrace backend: its /health answered HTTP 404. This address was not saved.", vm.serverNote)
        assertEquals(DEFAULT_BASE, vm.baseUrl)
        compose.onNodeWithText("ⓘ").performClick()
        compose.onNodeWithText("About and server address").performClick()
        compose.onNodeWithText("Save").performScrollTo()
        shot("about_refused")
        backend.otherBackends += "sky.example"
        compose.runOnIdle { vm.saveBaseUrl("https://sky.example/") }
        await("the new address") { vm.baseUrl == "https://sky.example" }
        assertNull(vm.serverNote)
        await("its aircraft") { backend.asked.any { it.startsWith("https://sky.example/v2/point/") } }
        assertEquals(listOf("https://example.org/health"), backend.asked.filter { "example.org" in it })
    }

    /**
     * Starts the app again on a phone whose settings hold [address] as the server, saved by a release that kept
     * whatever was typed. Written from another thread while this one runs what is posted to it: see [clearStore].
     */
    private fun startAgainWithSaved(address: String) {
        vm.viewModelScope.cancel()
        val app = RuntimeEnvironment.getApplication()
        val written = kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.IO).async {
            app.skyStore.edit { prefs ->
                prefs[keyUrl] = address
                prefs.remove(keyServerVerdict)
            }
        }
        while (!written.isCompleted) {
            shadowOf(android.os.Looper.getMainLooper()).idle()
            Thread.sleep(1L)
        }
        vm = freshModel()
    }

    /**
     * An address an earlier release saved that is no Skytrace backend: its `/health` is asked once, and it is asked
     * nothing else, not for aircraft, not for an open aircraft's flights or route, and not at the next start either.
     * The default backend is asked instead, and About says so.
     */
    @Test
    fun aSavedAddressThatIsNotABackendIsAskedItsHealthOnceAndNothingElse() {
        startAgainWithSaved("https://tracker.example")
        start()
        await("the verdict on the saved address") { vm.serverNote?.contains("is not a Skytrace backend") == true }
        assertEquals(DEFAULT_BASE, vm.baseUrl)
        assertEquals(
            "The saved address tracker.example is not a Skytrace backend, so Skytrace uses skytrace.skylog.lat and asks tracker.example nothing more.",
            vm.serverNote,
        )
        // Everything the screen asks while an aircraft is open: the area, the aircraft, its flights, its route.
        open(FakeBackend.HERO)
        expand()
        await("the open aircraft's flights and route") {
            backend.asked.any { "/flights" in it } && backend.asked.any { "/v1/routes/" in it } && backend.asked.count { "/v2/point/" in it } >= 2
        }
        compose.runOnIdle { vm.closeDetail() }
        compose.onNodeWithText("ⓘ").performClick()
        compose.onNodeWithText("About and server address").performClick()
        compose.onNodeWithText("Save").performScrollTo()
        shot("about_saved_not_a_backend")
        // The next start knows the answer, and asks the address nothing at all.
        startAgainWithSavedVerdictKept()
        await("the next start") { vm.serverNote?.contains("is not a Skytrace backend") == true }
        await("its aircraft") { backend.asked.count { "/v2/point/" in it } >= 4 }
        assertEquals(DEFAULT_BASE, vm.baseUrl)
        assertEquals(listOf("https://tracker.example/health"), backend.asked.filter { "tracker.example" in it })
    }

    /** The app started again with its settings as they are. */
    private fun startAgainWithSavedVerdictKept() {
        vm.viewModelScope.cancel()
        vm = freshModel()
    }

    /** A self-hosted backend an earlier release saved is asked its `/health` once at the start, and used from then on. */
    @Test
    fun aSavedAddressThatIsABackendIsKeptAfterOneHealthRequest() {
        backend.otherBackends += "sky.example"
        startAgainWithSaved("https://sky.example")
        start()
        await("the saved backend") { vm.baseUrl == "https://sky.example" }
        assertNull(vm.serverNote)
        await("its aircraft") { backend.asked.any { it.startsWith("https://sky.example/v2/point/") } }
        assertEquals(1, backend.asked.count { it == "https://sky.example/health" })
        // Until its health answered, nothing else was asked of it.
        assertEquals("https://sky.example/health", backend.asked.first { "sky.example" in it })
    }

    /** A phone that saved `https://api.adsb.lol` under an earlier release asks the Skytrace backend, and About says why. */
    @Test
    fun aFeedAddressSavedByAnEarlierReleaseIsSetAside() {
        start()
        // Written from another thread: the main thread must stay free for the view model's own reads. See [clearStore].
        val store = RuntimeEnvironment.getApplication().skyStore
        kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.IO).launch {
            store.edit { prefs -> prefs[keyUrl] = "https://api.adsb.lol" }
        }
        await("the saved address") { vm.serverNote != null }
        assertEquals(DEFAULT_BASE, vm.baseUrl)
        assertEquals(
            "The saved address api.adsb.lol is an ADS-B feed. Skytrace no longer reads feeds itself, so it uses skytrace.skylog.lat.",
            vm.serverNote,
        )
    }

    /** Draws what the map would: the real one cannot run here, and it is the map that asks for each frame. */
    private fun frame(zoom: Double = 7.0): FramePicture =
        compose.runOnIdle { vm.prepareFrame(System.currentTimeMillis(), ViewBox(50.0, 54.0, -6.0, 3.0), zoom) }

    private fun live(url: String) = Regex("/v2/|/v1/(emergencies|stats|search|airports|aircraft)").containsMatchIn(url)

    /** From the button on the map to a past afternoon and back. */
    @Test
    fun aPlaybackShowsThePastAndNothingLive() {
        start()
        await("what can be played") { vm.past.period != null && vm.emergencies.isNotEmpty() }
        frame()
        compose.onNode(hasContentDescription("Playback")).performClick()
        compose.onNodeWithText("Recorded from", substring = true).assertIsDisplayed()
        shot("past_chooser")
        assertSheetFits()
        // While it plays the screen never comes to rest: its clock is moved by hand.
        compose.mainClock.autoAdvance = false
        compose.onNodeWithText("Yesterday").performClick()
        await("the clock to run") { vm.past.active && vm.past.shown != null && vm.past.count == null && vm.past.playing }
        val began = vm.past.tMs
        await("ten minutes of it") { vm.past.tMs > began + 600_000L }
        compose.onNodeWithText("Pause").performClick()
        await("the pause") { !vm.past.playing && !vm.past.waiting }
        compose.mainClock.autoAdvance = true
        val asked = backend.asked.size
        val drawn = frame()
        assertEquals(setOf(FakeBackend.HERO, "4ca4e5", "3c6593", "406b2a", "43bf95"), drawn.planes.map { it.hex }.toSet())
        assertTrue(drawn.parked.isEmpty() && drawn.inferred.isEmpty())
        compose.onNodeWithText("Playback · 5 aircraft at", substring = true).assertIsDisplayed()
        compose.onNodeWithText("Back to live").assertIsDisplayed()
        compose.onNodeWithText(ARCHIVE_NOTICE).assertIsDisplayed()
        // What is of now is gone: the emergencies, the refresh button and the way in.
        compose.onAllNodes(hasContentDescription("Refresh aircraft")).assertCountEquals(0)
        compose.onAllNodes(hasContentDescription("Playback")).assertCountEquals(0)
        compose.onAllNodes(hasContentDescription("emergenc", substring = true)).assertCountEquals(0)
        shot("past_playing")
        assertSheetFits()

        // One of its aircraft, and the flight it was on.
        compose.runOnIdle { vm.onPlaneHit(listOf(FakeBackend.HERO), System.currentTimeMillis()) }
        await("its flight") { vm.past.flight != null }
        assertEquals(FakeBackend.HERO, vm.marked)
        compose.onNodeWithText("EIN154").assertIsDisplayed()
        compose.onNodeWithText("14,200 ft").assertIsDisplayed()
        assertTrue(frame().trails.isNotEmpty())
        shot("past_aircraft")
        assertSheetFits()
        compose.onNodeWithText("Its flight ▶").performClick()
        await("the replay") { vm.replay != null }
        // Its replay stands alone: the others are at another moment.
        assertEquals(listOf(GHOST_HEX), frame().planes.map { it.hex })
        shot("past_flight")
        compose.runOnIdle { vm.closeReplay() }
        compose.onNodeWithText("Back to live").assertIsDisplayed()

        // A minute and a half of it asked for nothing that is of now.
        val until = SystemClock.elapsedRealtime() + 90_000L
        await("a minute and a half") { SystemClock.elapsedRealtime() >= until }
        assertEquals(emptyList<String>(), backend.asked.drop(asked).filter(::live))

        compose.onNodeWithText("Back to live").performClick()
        await("live aircraft again") { backend.asked.drop(asked).any { "/v2/point/" in it } && vm.emergencies.isNotEmpty() }
        compose.onAllNodes(hasText("Back to live")).assertCountEquals(0)
        compose.onNodeWithText("flying", substring = true).assertIsDisplayed()
    }

    /** A shared moment opens at once, and a server without playback hands a web link on to the browser. */
    @Test
    fun aLinkToAPastMomentOpensIt() {
        start()
        val at = System.currentTimeMillis() - 30 * 3_600_000L
        val link = momentWebLink(at, CameraJump(52.0, -2.0, 7.0), FakeBackend.HERO)
        compose.runOnIdle { vm.openLink(link) }
        await("the moment") { vm.past.active && vm.past.plane() != null }
        assertEquals(at / 1000, vm.past.tMs / 1000)
        assertEquals(false, vm.past.playing)
        compose.onNodeWithText("EIN154").assertIsDisplayed()
        // A link to an airport of now leaves the past.
        compose.runOnIdle { vm.openLink("https://$WEB_HOST/#/apt/LHR") }
        await("the airport") { vm.airportSheet?.icao == "EGLL" }
        assertEquals(false, vm.past.active)
    }

    @Test
    fun aBackendWithoutPlaybackHasNoWayIn() {
        backend.playback = false
        start()
        await("the question") { backend.asked.any { it.endsWith("/v1/playback") } }
        compose.onAllNodes(hasContentDescription("Playback")).assertCountEquals(0)
        val link = momentWebLink(1_797_516_300_000L, null, null)
        compose.runOnIdle { vm.openLink(link) }
        await("the browser") { vm.browserLink == link }
        assertEquals(false, vm.past.active)
    }
}
