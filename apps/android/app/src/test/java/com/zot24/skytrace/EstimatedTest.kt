package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** An aircraft the backend lost over an ocean and places by reckoning: BAW176A to Heathrow, as the fixture has it. */
class EstimatedTest {
    private val minute = 60_000L
    private val t0 = 1_800_004_531_000L
    private val heardAt = t0 - 72 * minute

    private fun estimated(lat: Double = 53.274772, lon: Double = -47.407494, heard: Long = heardAt) = PlaneRow(
        "400773", "BAW176A", lat, lon, 38_000.0, 626.1, 74.4, "B772", "", "",
        fixAtMs = heard,
        estimate = Estimate(heard, 48.38846, -65.72472, 460_290.0, "LHR"),
    )

    private fun live(hex: String, at: Long, lat: Double = 50.0, lon: Double = -30.0) =
        PlaneRow(hex, "TST1", lat, lon, 36_000.0, 450.0, 90.0, "A320", "N1", "A3", fixAtMs = at)

    @Test
    fun theSheetSaysItIsEstimatedAndHowFarToTrustIt() {
        assertEquals("Estimated position · last heard 1 h 12 min ago", estimatedLabel(heardAt, t0))
        assertEquals("Estimated position · last heard 14 min ago", estimatedLabel(t0 - 14 * minute - 30_000L, t0))
        assertEquals("within about 460 km · towards LHR", estimatedNote(estimated().estimate!!))
        assertEquals("within about 1,230 km", estimatedNote(Estimate(heardAt, 0.0, 0.0, 1_234_000.0, "")))
        assertEquals("within about 42 km · towards EGLL", estimatedNote(Estimate(heardAt, 0.0, 0.0, 41_600.0, "EGLL")))
        assertEquals("towards LHR", estimatedNote(Estimate(heardAt, 0.0, 0.0, 0.0, "LHR")))
        assertNull(estimatedNote(Estimate(heardAt, 0.0, 0.0, 0.0, "")))
    }

    @Test
    fun itIsDrawnDimWhereTheBackendPutItForAsLongAsRepliesListIt() {
        val fleet = Fleet()
        fleet.accept(listOf(estimated()), t0, fresh = true, listsParked = true)
        val plane = fleet.one("400773", t0)!!
        assertEquals(ESTIMATE_OPACITY, plane.opacity, 0f)
        assertTrue(plane.opacity < 1f)
        assertFalse(plane.resting)
        assertFalse(isGrounded(plane))
        assertEquals(listOf(38_000.0, 626.1), listOf(plane.altFt, plane.gsKt))
        assertEquals(estimated().estimate, plane.estimate)
        // No dead reckoning by the app: a minute on, with no new reply, it is where the backend said.
        val later = fleet.one("400773", t0 + minute)!!
        assertEquals(listOf(53.274772, -47.407494), listOf(later.lat, later.lon))
        // The next reply moves it, and it is still there hours after it was heard, among the visible.
        fleet.accept(listOf(estimated(lat = 53.4, lon = -46.9)), t0 + 2 * minute, fresh = true, listsParked = true)
        assertEquals(53.4, fleet.one("400773", t0 + 30 * minute)!!.lat, 1e-9)
        assertEquals(listOf("400773"), fleet.visible(t0 + 30 * minute).map { it.hex })
        // Not one of the aircraft being heard, and its own lookup is not asked for.
        assertEquals(0, fleet.tracked(t0 + 2 * minute))
        assertEquals(0, fleet.freshCount(t0 + 2 * minute))
        assertNull(fleet.freshness("400773", t0 + 2 * minute))
        assertFalse(fleet.unconfirmed("400773", t0 + 2 * minute))
    }

    /** A search result or a lookup puts one on the map without an area reply: it is held the same way. */
    @Test
    fun oneASearchFoundIsHeldAsTheRepliesHoldIt() {
        val fleet = Fleet()
        fleet.upsert(listOf(estimated()), t0, emptySet())
        val plane = fleet.one("400773", t0 + minute)!!
        assertEquals(estimated().estimate, plane.estimate)
        assertEquals(ESTIMATE_OPACITY, plane.opacity, 0f)
        assertEquals(listOf(53.274772, -47.407494), listOf(plane.lat, plane.lon))
        assertEquals(0, fleet.tracked(t0 + minute))
        // The same row again moves nothing, and an aircraft that is being heard is not made an estimate.
        fleet.upsert(listOf(estimated(lat = 53.4, lon = -46.9)), t0 + 2 * minute, emptySet())
        assertEquals(53.4, fleet.one("400773", t0 + 2 * minute)!!.lat, 1e-9)
        fleet.accept(listOf(live("400773", t0 + 3 * minute)), t0 + 3 * minute, fresh = true, listsParked = true)
        fleet.upsert(listOf(estimated()), t0 + 3 * minute + 1_000L, emptySet())
        assertNull(fleet.one("400773", t0 + 3 * minute + 1_000L)!!.estimate)
        assertEquals(1, fleet.tracked(t0 + 3 * minute + 1_000L))
    }

    @Test
    fun itGoesWithTheFirstReplyThatDoesNotListIt() {
        val fleet = Fleet()
        fleet.accept(listOf(estimated(), live("aaa111", t0)), t0, fresh = true, listsParked = true)
        fleet.accept(listOf(live("aaa111", t0 + 5_000L)), t0 + 5_000L, fresh = true, listsParked = true)
        assertNull(fleet.one("400773", t0 + 5_000L))

        // A reply that lists nobody at all is not merged, so the view model drops the estimates itself, but for the open one.
        val empty = Fleet()
        empty.accept(listOf(estimated()), t0, fresh = true)
        empty.forgetEstimates(setOf("400773"))
        assertTrue(empty.one("400773", t0) != null)
        empty.forgetEstimates(emptySet())
        assertNull(empty.one("400773", t0))

        // A favourite is kept when unlisted, but not past the 8 hours the backend estimates for.
        val kept = merge(emptyMap(), listOf(estimated()), t0, keep = setOf("400773"))
        val still = merge(kept.live, emptyList(), t0 + minute, keep = setOf("400773"), resting = kept.resting)
        assertTrue("400773" in still.resting)
        val gone = merge(still.live, emptyList(), heardAt + ESTIMATE_KEEP_MS, keep = setOf("400773"), resting = still.resting)
        assertFalse("400773" in gone.resting)
    }

    @Test
    fun heardAgainItIsLiveAndAHeardRowWinsOverItsEstimate() {
        val fleet = Fleet()
        fleet.accept(listOf(estimated()), t0, fresh = true)
        val back = live("400773", t0 + 10_000L, lat = 53.5, lon = -46.0)
        fleet.accept(listOf(back), t0 + 10_000L, fresh = true)
        val plane = fleet.one("400773", t0 + 12_000L)!!
        assertNull(plane.estimate)
        assertEquals(1f, plane.opacity, 0f)
        assertEquals(1, fleet.tracked(t0 + 12_000L))

        val both = merge(emptyMap(), listOf(back, estimated()), t0 + 10_000L)
        assertTrue("400773" in both.live)
        assertFalse("400773" in both.resting)
        assertNull(both.live.getValue("400773").row.estimate)

        // A lookup's old fix of it does not take the estimate off the map.
        val looked = Fleet()
        looked.accept(listOf(estimated()), t0, fresh = true)
        looked.upsert(listOf(live("400773", heardAt)), t0, emptySet())
        assertEquals(estimated().estimate, looked.one("400773", t0)!!.estimate)
    }

    @Test
    fun theTrackEndsAtTheLastFixAndOnlyADashedLineCrossesTheGap() {
        val fleet = Fleet()
        fleet.accept(listOf(estimated()), t0, fresh = true)
        val plane = fleet.one("400773", t0)!!
        // No live trail of its own.
        assertEquals(emptyList<List<TrailPoint>>(), fleet.trailSegments("400773", t0))
        // The backend's track ended at the last fix seconds before the estimate's: the estimate is not joined to it.
        val run = listOf(TrailPoint(-67.0, 48.0, 38_000.0), TrailPoint(-65.72472, 48.38846, 38_000.0))
        val track = FlightTrack("400773", listOf(run), emptyList(), heardAt - 5_000L, null, 1)
        assertEquals(listOf(run), fleet.trailSegments("400773", t0, track))
        // The dashed line runs from where it was last heard to where it is put now.
        val gap = estimateGap(plane).flatten()
        assertEquals(48.38846 to -65.72472, gap.first())
        assertEquals(plane.lat, gap.last().first, 1e-6)
        assertEquals(plane.lon, gap.last().second, 1e-6)
        assertTrue(gap.size > 2)
        // A heard aircraft has none.
        val heard = Fleet()
        heard.accept(listOf(live("aaa111", t0)), t0, fresh = true)
        assertEquals(emptyList<List<Pair<Double, Double>>>(), estimateGap(heard.one("aaa111", t0)))
        assertEquals(emptyList<List<Pair<Double, Double>>>(), estimateGap(null))
    }

    @Test
    fun itIsCountedApartFromTheFlyingAndIsNoAirportsTraffic() {
        val fleet = Fleet()
        fleet.accept(listOf(estimated(), live("aaa111", t0)), t0, fresh = true)
        val shown = countShown(fleet.visible(t0), null)
        assertEquals(ShownCount(flying = 1, ground = 0, estimated = 1), shown)
        assertEquals("1 flying · 1 estimated · skytrace", headerLine(shown, "skytrace", late = false))
        assertEquals("2 estimated · skytrace", headerLine(ShownCount(0, 0, 2), "skytrace", late = false))
        assertEquals("12 flying · 2 estimated · 64 on ground · skytrace", headerLine(ShownCount(12, 64, 2), "skytrace", late = false))

        // Low and slow by its last heard numbers, and placed over a field: still not that field's traffic.
        val field = Airport("EGLL", "LHR", "Heathrow", 51.4707, -0.4599, "large_airport", "London")
        val over = estimated(lat = 51.48, lon = -0.47).copy(altFt = 0.0, gsKt = 0.0)
        val near = Fleet()
        near.accept(listOf(over), t0, fresh = true)
        val traffic = classifyTraffic(field, near.visible(t0))
        assertTrue(traffic.ground.isEmpty() && traffic.arrivals.isEmpty() && traffic.departures.isEmpty())
        assertEquals("B772 · estimated position", describeHit(fleet.one("400773", t0)!!))
    }

    @Test
    fun aMalformedRowIsLeftOutAndAHeardAircraftIsNotAlsoEstimated() {
        val good = """{"icao":"400773","callsign":"BAW176A","reg":null,"type":"B772","estimated":true,"lat":53.2,"lon":-47.4,"alt_ft":38000,"gs_kt":626.1,"track":74.4,"err_m":460290.0,"last":{"fix_ms":1000,"lat":48.3,"lon":-65.7},"destination":null}"""
        val rows = listOf(
            good,
            """{"icao":"400774","lat":53.2,"lon":-47.4}""",
            """{"icao":"400775","lat":"x","lon":-47.4,"last":{"fix_ms":1000,"lat":48.3,"lon":-65.7}}""",
            """{"lat":53.2,"lon":-47.4,"last":{"fix_ms":1000,"lat":48.3,"lon":-65.7}}""",
            """{"icao":"400776","lat":53.2,"lon":-47.4,"last":{"fix_ms":null,"lat":48.3,"lon":-65.7}}""",
            "7",
            "null",
            good.replace("400773", "4CA6FB"),
        ).joinToString(",")
        val body = parseFeed("""{"ac":[{"hex":"4ca6fb","lat":1.0,"lon":2.0}],"now":0,"estimated":[$rows]}""", 5_000L)!!
        assertEquals(listOf("4ca6fb"), body.rows.map { it.hex })
        val only = body.estimated.single()
        assertEquals("400773", only.hex)
        assertEquals(listOf("", ""), listOf(only.reg, only.estimate!!.destination))
        // No server clock in the reply: the time is taken as it is.
        assertEquals(1_000L, only.estimate!!.lastHeardMs)
        // Not a list, or not there: nobody is estimated.
        assertEquals(emptyList<PlaneRow>(), parseFeed("""{"ac":[],"estimated":{"a":1}}""")!!.estimated)
        assertEquals(emptyList<PlaneRow>(), parseFeed("""{"ac":[]}""")!!.estimated)
    }
}
