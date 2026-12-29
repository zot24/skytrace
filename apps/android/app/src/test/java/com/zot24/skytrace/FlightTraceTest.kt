package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.TimeZone

class FlightTraceTest {
    private val utc = TimeZone.getTimeZone("UTC")
    private val t0 = 1_800_000_000_000L // 08:00 UTC
    private val min = 60_000L

    private fun fixture(hex: String): History = parseHistory(javaClass.getResource("/history/$hex.json")!!.readText())!!

    private fun air(at: Long, lat: Double, lon: Double, alt: Double = 30_000.0, gs: Double = 450.0) = TimedPoint(at, lat, lon, alt, gs)

    private fun ground(at: Long, lat: Double, lon: Double, gs: Double = 15.0) = TimedPoint(at, lat, lon, 0.0, gs)

    @Test
    fun parsesARealReply() {
        val history = fixture("a4ca6a")
        assertEquals(4, history.stays.size)
        assertEquals(Stay(1796428663095L, 1796432438588L, true), history.stays.last())
        assertEquals(14, history.segments.size)
        assertEquals(95, history.segments.sumOf { it.size })
        // Each segment starts on the point the one before it ended on; those are kept once.
        assertEquals(86, history.points.size)
        assertEquals(TimedPoint(1796440821982L, 42.83863, -106.78266, 36000.0, 444.0), history.points.last())
        assertTrue(history.points.zipWithNext().all { (a, b) -> a.tMs < b.tMs })
    }

    @Test
    fun aNonHistoryBodyIsNoHistory() {
        assertNull(parseHistory("""{"error":"not found"}"""))
        assertNull(parseHistory("<html></html>"))
        val empty = parseHistory("""{"icao":"abc123","from_ms":0,"to_ms":0,"stays":[],"segments":[]}""")!!
        assertTrue(currentFlight(empty).isEmpty())
        assertNull(flightTimes(empty))
        assertNull(flightTrack("abc123", empty))
    }

    @Test
    fun airborneAfterAStayStartsAtTheTakeOffRoll() {
        val history = fixture("a4ca6a")
        val flight = currentFlight(history)
        val stayEnd = history.stays.last().endedMs!!
        // 01:08:36, taxiing at 13 kt, the last fix on the ground; 01:10:46 is the first one airborne.
        assertEquals(1796432916851L, flight.first().tMs)
        assertTrue(flight.first().tMs >= stayEnd)
        assertEquals(history.points.last(), flight.last())
        assertEquals(29, flight.size)
        val times = flightTimes(history)!!
        assertEquals(1796433046927L, times.takeoffMs)
        assertFalse(times.ended)
        assertNull(times.landedMs)
    }

    @Test
    fun withoutStaysTheFlightStartsAtTheLastGroundFix() {
        // AAL1010: no stay in 24 h but five earlier legs. Only the leg out of DFW at 02:49 is this flight.
        val history = fixture("a02e0a")
        assertTrue(history.stays.isEmpty())
        val flight = currentFlight(history)
        assertEquals(1796438911548L, flight.first().tMs)
        assertTrue(flight.first().onGround)
        assertEquals(history.points.last(), flight.last())
        assertEquals(1796438976952L, flightTimes(history)!!.takeoffMs)
        assertEquals("Took off 02:49 · flying 32 min", flightLine(flightTimes(history)!!, 1796440903346L, utc))
    }

    @Test
    fun aSilenceTooSlowToHaveBeenFlownStartsANewFlight() {
        // DAL604: heard at FL350 until 19:52, then at FL320 from 23:53, 28 nm away. It must have landed in between.
        val history = fixture("a69bcd")
        val flight = currentFlight(history)
        assertEquals(1796428424494L, flight.first().tMs)
        val times = flightTimes(history)!!
        assertNull(times.takeoffMs)
        assertEquals(1796428424494L, times.firstSeenMs)
        assertEquals("First seen 23:53 at 32,000 ft · 3 h 27 min ago", flightLine(times, 1796440903346L, utc))
    }

    @Test
    fun aSilenceFlownAtSpeedStaysOneFlight() {
        // 40 min unheard at 450 kt over 300 nm: still flying, so the line is dashed rather than cut.
        val points = listOf(
            ground(t0, 40.0, -74.0),
            air(t0 + min, 40.02, -74.0, alt = 1_500.0, gs = 160.0),
            air(t0 + 10 * min, 40.9, -73.5),
            air(t0 + 50 * min, 45.9, -73.5),
            air(t0 + 51 * min, 46.0, -73.5),
        )
        val history = History(emptyList(), listOf(points))
        assertEquals(points, currentFlight(history))
        assertEquals(t0 + min, flightTimes(history)!!.takeoffMs)
        val split = splitAtGaps(currentFlight(history))
        assertEquals(2, split.runs.size)
        assertEquals(listOf(points[2] to points[3]), split.gaps)
    }

    @Test
    fun noStayAndNoGroundFixMeansEveryPoint() {
        val points = (0 until 5).map { air(t0 + it * min, 40.0 + it * 0.1, -74.0) }
        val history = History(emptyList(), listOf(points.take(3), points.drop(2)))
        assertEquals(points, currentFlight(history))
        val times = flightTimes(history)!!
        assertNull(times.takeoffMs)
        assertEquals(t0, times.firstSeenMs)
        assertFalse(times.ended)
    }

    @Test
    fun parkedNowShowsTheFlightThatJustLanded() {
        val stays = listOf(Stay(t0 - 120 * min, t0 - 2 * min, true), Stay(t0 + 140 * min, null, true))
        val cruise = (0..12).map { air(t0 + (2 + 10 * it) * min, 40.05 + it * 0.9, -74.0) }
        val points = listOf(ground(t0 - 5 * min, 40.0, -74.0), ground(t0, 40.001, -74.0)) + cruise + listOf(
            air(t0 + 128 * min, 51.0, -74.0, alt = 900.0, gs = 140.0),
            ground(t0 + 130 * min, 51.05, -74.0, gs = 110.0),
            ground(t0 + 136 * min, 51.06, -74.01),
        )
        val history = History(stays, listOf(points))
        // From the last fix on the ground before take-off to the touchdown; the taxi to the stand is left out.
        assertEquals(points.subList(1, points.size - 1), currentFlight(history))
        val times = flightTimes(history)!!
        assertEquals(t0 + 2 * min, times.takeoffMs)
        assertTrue(times.ended)
        assertEquals(t0 + 130 * min, times.landedMs)
        assertEquals("Landed 10:10 · flew 2 h 8 min", flightLine(times, t0 + 200 * min, utc))
    }

    @Test
    fun landedWithoutASeenTakeOffGivesOnlyTheLandingTime() {
        val points = listOf(
            air(t0, 40.0, -74.0),
            air(t0 + 8 * min, 41.0, -74.0, alt = 3_000.0, gs = 200.0),
            ground(t0 + 10 * min, 41.05, -74.0, gs = 120.0),
        )
        val times = flightTimes(History(emptyList(), listOf(points)))!!
        assertNull(times.takeoffMs)
        assertEquals(t0, times.firstSeenMs)
        assertEquals(t0 + 10 * min, times.landedMs)
        assertEquals("Landed 08:10", flightLine(times, t0 + 60 * min, utc))
    }

    @Test
    fun aLandingNotHeardIsSaid() {
        val points = listOf(
            ground(t0, 40.0, -74.0),
            air(t0 + min, 40.02, -74.0, alt = 1_200.0, gs = 160.0),
            air(t0 + 20 * min, 41.5, -74.0),
        )
        val history = History(listOf(Stay(t0 + 300 * min, null, true)), listOf(points))
        val times = flightTimes(history)!!
        assertTrue(times.ended)
        assertNull(times.landedMs)
        assertEquals("Took off 08:01 · landing not seen", flightLine(times, t0 + 400 * min, utc))
    }

    @Test
    fun aMoveBetweenStandsStillShowsTheLastFlight() {
        // Landed 08:10, parked 08:15 to 09:30, towed to another stand, parked again from 09:40.
        val stays = listOf(Stay(t0 + 15 * min, t0 + 90 * min, true), Stay(t0 + 100 * min, null, true))
        val points = listOf(
            ground(t0 - 8 * min, 40.0, -74.0),
            air(t0 - 6 * min, 40.05, -74.0, alt = 2_000.0, gs = 180.0),
            air(t0 + 4 * min, 41.0, -74.0, alt = 5_000.0),
            ground(t0 + 10 * min, 41.4, -74.0, gs = 120.0),
            ground(t0 + 90 * min, 41.41, -74.0, gs = 5.0),
            ground(t0 + 95 * min, 41.42, -74.0, gs = 5.0),
        )
        val history = History(stays, listOf(points))
        assertEquals(points.subList(0, 4), currentFlight(history))
        val times = flightTimes(history)!!
        assertEquals(t0 + 10 * min, times.landedMs)
        assertEquals("Landed 08:10 · flew 16 min", flightLine(times, t0 + 120 * min, utc))
    }

    @Test
    fun aGroundFixLongBeforeIsNotATakeOff() {
        val points = listOf(ground(t0, 40.0, -74.0), air(t0 + 40 * min, 41.0, -74.0))
        val times = flightTimes(History(emptyList(), listOf(points)))!!
        assertNull(times.takeoffMs)
        assertEquals(listOf(points[1]), currentFlight(History(emptyList(), listOf(points))))
    }

    @Test
    fun splitsOnlyOverTheLimit() {
        val a = air(t0, 40.0, -74.0)
        val at = air(t0 + TRACE_GAP_MS, 40.5, -74.0)
        val under = air(at.tMs + TRACE_GAP_MS - 1, 41.0, -74.0)
        val over = air(under.tMs + TRACE_GAP_MS + 1, 42.0, -74.0)
        val split = splitAtGaps(listOf(a, at, under, over))
        assertEquals(listOf(listOf(a, at, under), listOf(over)), split.runs)
        assertEquals(listOf(under to over), split.gaps)
        assertEquals(TraceSplit(emptyList(), emptyList()), splitAtGaps(emptyList()))
    }

    @Test
    fun parkedLineSaysSinceWhenAndHowLong() {
        // t0 is Friday 08:00 UTC.
        assertEquals("Parked since 04:50 · 3 h 10 min", parkedLine(t0 - 190 * min, t0, utc))
        assertEquals("Parked since 07:58 · 2 min", parkedLine(t0 - 2 * min, t0, utc))
        // A stay from an earlier day names the weekday; from two days on, the span is in days.
        assertEquals("Parked since Thu 21:00 · 11 h 0 min", parkedLine(t0 - 11 * 60 * min, t0, utc))
        assertEquals("Parked since Tue 06:00 · 3 d 2 h", parkedLine(t0 - (3 * 24 + 2) * 60 * min, t0, utc))
        // In the phone's zone: 04:50 UTC is 13:50 in Tokyo.
        assertEquals("Parked since 13:50 · 3 h 10 min", parkedLine(t0 - 190 * min, t0, TimeZone.getTimeZone("Asia/Tokyo")))
        // A heliport or airfield the backend names is said; an airport, which has no name here, is not.
        assertEquals("Parked at Battersea Heliport since 04:50 · 3 h 10 min", parkedLine(t0 - 190 * min, t0, utc, LegAirport("EGLW", null, 51.47, -0.18, "Battersea Heliport", "heliport")))
        assertEquals("Parked since 04:50 · 3 h 10 min", parkedLine(t0 - 190 * min, t0, utc, LegAirport("EGLL", "LHR", 51.47, -0.46, "", "airport")))
    }

    @Test
    fun aRestingAircraftSaysHowLongItIsParkedOrWhenItWasLastHeard() {
        assertEquals("Parked since 04:50 · 3 h 10 min", restingLine(t0 - 190 * min, t0 - 30 * min, t0, utc))
        // Without the backend's word, as from api.adsb.lol or an aircraft seen landing.
        assertEquals("last signal 30m ago", restingLine(0L, t0 - 30 * min, t0, utc))
        assertEquals("last signal just now", restingLine(0L, null, t0, utc))
    }

    @Test
    fun historyUrlTakesOnlyIcaoHex() {
        assertEquals("https://x.dev/v1/aircraft/a4ca6a/history?from=1000", historyUrl("https://x.dev/", "A4CA6A", 1000L))
        assertNull(historyUrl("https://x.dev", "~a4ca6a", 1000L))
    }

    @Test
    fun trailWithHistoryHasNoStubAndNoRepeatAtTheJoin() {
        val now = t0 + 60 * min
        val fleet = Fleet()
        val row = PlaneRow("abc123", "DAL42", 40.05, -74.0, 30_000.0, 450.0, 0.0, "B738", "N1", "A3", fixAtMs = now)
        fleet.accept(listOf(row), now, fresh = true)
        val history = History(
            emptyList(),
            listOf(listOf(ground(now - 12 * min, 39.9, -74.0), air(now - 11 * min, 39.92, -74.0, alt = 1_000.0, gs = 160.0), air(now - min, 40.0, -74.0))),
        )
        val track = flightTrack("abc123", history)!!

        // A plane just picked gets a 150 s stub behind it; with the track there is none.
        val stub = fleet.trailSegments("abc123", now)
        assertEquals(1, stub.size)
        assertTrue(stub[0][0].lat < 40.0)
        assertEquals(listOf(39.9, 39.92, 40.0, 40.05), fleet.trailSegments("abc123", now, track).single().map { it.lat })

        fleet.noteTrail("abc123", -74.0, 39.99, 30_000.0, now - 3 * min) // older than the track's last point: dropped
        fleet.noteTrail("abc123", -74.0, 40.0, 30_000.0, now - 30_000L) // where the track ends: not repeated
        fleet.noteTrail("abc123", -74.0, 40.02, 30_000.0, now - 20_000L)
        val line = fleet.trailSegments("abc123", now, track).single()
        assertEquals(TrailPoint(-74.0, 39.9, 0.0), line.first())
        assertEquals(listOf(39.9, 39.92, 40.0, 40.02, 40.05), line.map { it.lat })
        assertTrue(line.zipWithNext().none { (a, b) -> a == b })
    }

    @Test
    fun aTrackThatStoppedLongAgoIsNotJoinedToThePlane() {
        val now = t0 + 60 * min
        val fleet = Fleet()
        fleet.accept(listOf(PlaneRow("abc123", "DAL42", 41.0, -74.0, 30_000.0, 450.0, 0.0, "B738", "N1", "A3", fixAtMs = now)), now, fresh = true)
        val history = History(emptyList(), listOf(listOf(air(t0, 39.0, -74.0), air(t0 + min, 39.1, -74.0))))
        val trail = fleet.trailSegments("abc123", now, flightTrack("abc123", history)!!)
        assertEquals(1, trail.size)
        assertEquals(listOf(39.0, 39.1), trail[0].map { it.lat })
    }

    // Steps the backend simplified: long, but flown and heard, so not a silence.

    @Test
    fun aBridgedStepStaysInItsRunAndAnUnmarkedOneIsASilence() {
        val a = air(0L, 50.0, 0.0)
        val b = air(25 * 60_000L, 50.0, 4.0)
        val c = air(26 * 60_000L, 50.0, 4.2)
        assertEquals(1, splitAtGaps(listOf(a, b, c)).gaps.size)
        val marked = splitAtGaps(listOf(a.copy(bridged = true), b, c))
        assertTrue(marked.gaps.isEmpty())
        assertEquals(1, marked.runs.size)
        assertEquals(3, marked.runs.single().size)
        assertTrue(isSilence(a, b))
        assertFalse(isSilence(a.copy(bridged = true), b))
        // The mark is on the point a step starts from: a long step into a marked point is still a silence.
        assertTrue(isSilence(a, b.copy(bridged = true)))
    }

    @Test
    fun theMarkSurvivesWhereTwoSegmentsShareAPoint() {
        val json = """{"stays":[],"segments":[
            {"points":[[0,50.0,0.0,30000,450,90],[60000,50.0,0.1,30000,450,90]],"bridged":[]},
            {"points":[[60000,50.0,0.1,30000,450,90],[1560000,50.0,4.0,30000,450,90]],"bridged":[60000]}]}"""
        val history = parseHistory(json)!!
        assertEquals(listOf(false, true, false), history.points.map { it.bridged })
        assertTrue(splitAtGaps(history.points).gaps.isEmpty())
        // The same reply from a backend that marks nothing: the long step is a silence, as before.
        val old = parseHistory(json.replace("\"bridged\":[60000]", "\"bridged\":[]"))!!
        assertEquals(1, splitAtGaps(old.points).gaps.size)
    }

    @Test
    fun aSlowBridgedStepDoesNotStartANewFlight() {
        // 25 minutes for 20 nm would be a stop somewhere unheard, were it a silence. Marked, it was heard: one flight.
        val points = listOf(air(0L, 50.0, 0.0), air(60_000L, 50.0, 0.1), air(26 * 60_000L, 50.0, 0.6), air(27 * 60_000L, 50.0, 0.7))
        assertEquals(2, currentFlight(History(emptyList(), listOf(points))).size)
        val bridged = points.mapIndexed { i, p -> if (i == 1) p.copy(bridged = true) else p }
        assertEquals(4, currentFlight(History(emptyList(), listOf(bridged))).size)
    }
}
