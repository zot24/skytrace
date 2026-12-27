package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class StatsTest {
    /** The reply of the backend's README, with a failing feed and an unused one added. */
    private val body = """
        {"now_ms":1800007740000,"tracked":30781,"live":7314,"airborne":6064,"on_ground":1250,"parked":17530,
         "flights":{"today":41250,"day_start_ms":1799971200000,"airborne":6040},
         "feeds":[
          {"src":"opensky","ok":false,"last_ok_ms":1800007440000,"failures":3,"last_error":"429","last_error_ms":1800007700000,
           "next_due_ms":1800007800000,"live":0,"hour":{"hour_ms":1800007200000,"polls":4,"errors":3,"fixes":900}},
          {"src":"adsb.fi","ok":true,"last_ok_ms":1800007731000,"failures":0,"last_error":null,"last_error_ms":null,
           "next_due_ms":1800007740000,"live":6419,"hour":{"hour_ms":1800007200000,"polls":88,"errors":0,"fixes":13120}},
          {"src":"adsb.lol","ok":true,"last_ok_ms":1800007700000,"failures":0,"last_error":null,"last_error_ms":null,
           "next_due_ms":1800007900000,"live":895,"hour":{"hour_ms":1800007200000,"polls":1,"errors":0,"fixes":2100}},
          {"src":"flyitaly","ok":false,"last_ok_ms":null,"failures":0,"last_error":null,"last_error_ms":null,
           "next_due_ms":0,"live":0,"hour":{"hour_ms":1800007200000,"polls":0,"errors":0,"fixes":0}}],
         "busiest_window_ms":3600000,
         "busiest_airports":[{"icao":"EGLL","iata":"LHR","lat":51.4707,"lon":-0.4599,"departures":38,"arrivals":41,"movements":79}]}
    """.trimIndent()

    @Test
    fun aStatsReplyIsRead() {
        val stats = parseStats(body)!!
        assertEquals(1_800_007_740_000L, stats.nowMs)
        assertEquals(30_781, stats.tracked)
        assertEquals(7_314, stats.live)
        assertEquals(6_064, stats.airborne)
        assertEquals(1_250, stats.onGround)
        assertEquals(17_530, stats.parked)
        assertEquals(41_250, stats.flightsToday)
        assertEquals(6_040, stats.flightsAirborne)
        assertEquals(
            listOf(
                FeedHealth("opensky", false, 1_800_007_440_000L, 0),
                FeedHealth("adsb.fi", true, 1_800_007_731_000L, 6_419),
                FeedHealth("adsb.lol", true, 1_800_007_700_000L, 895),
                FeedHealth("flyitaly", false, null, 0),
            ),
            stats.feeds,
        )
    }

    @Test
    fun aBodyThatIsNotAStatsReplyIsNull() {
        assertNull(parseStats("Not Found"))
        assertNull(parseStats("""{"error":"not found"}"""))
        // The backend's /health also has feeds, but it is not this reply.
        assertNull(parseStats("""{"ok":true,"feeds":[]}"""))
    }

    @Test
    fun theCardShowsCountsThenEachFeedsHealth() {
        val lines = statsLines(parseStats(body)!!)
        assertEquals(
            listOf(
                StatLine("Aircraft heard now", "7,314"),
                StatLine("In the air · on the ground", "6,064 · 1,250"),
                StatLine("Parked and remembered", "17,530"),
                StatLine("Flights today, since 00:00 UTC", "41,250"),
                StatLine("Flights in the air", "6,040"),
                StatLine("OpenSky", "failing · last worked 5m ago", false),
                StatLine("adsb.fi", "working · 6,419 aircraft", true),
                StatLine("adsb.lol", "working · 895 aircraft", true),
                StatLine("FlyItalyADSB", "not in use", null),
            ),
            lines,
        )
    }

    @Test
    fun aReplyWithoutFlightsOrFeedsStillShowsItsCounts() {
        val lines = statsLines(parseStats("""{"now_ms":5,"tracked":10,"live":4,"airborne":3,"on_ground":1,"parked":2}""")!!)
        assertEquals(5, lines.size)
        assertEquals(StatLine("Flights today, since 00:00 UTC", "0"), lines[3])
    }

    @Test
    fun theMeasuredAccuracyIsWordedFromWhatTheBackendScored() {
        assertNull(parseStats(body)!!.accuracy)
        val scored = body.replace(
            """"busiest_window_ms"""",
            """"predictions":{"routes":61200,"accuracy":{"from_ms":5,"flights":5020,"unpredicted":900,"predicted_share":0.821,
               "first":{"flights":4120,"right":3420,"share":0.83,"eta":{"flights":3000,"within_10_min":1500}},
               "half_hour":{"flights":3950,"right":3900,"share":0.987,"eta":{"flights":3900,"within_5_min":1700,"within_10_min":2379,"within_20_min":3800}}}},
               "busiest_window_ms"""",
        )
        val accuracy = parseStats(scored)!!.accuracy!!
        assertEquals(PredictionAccuracy(5L, 4_120, 3_420, 3_900, 2_379, 5_020, 0.821), accuracy)
        assertEquals(
            "Destination predicted for 82% of 5,020 flights heard to land in the last 7 days, right for 83% of those · arrival time within 10 min for 61%, half an hour out",
            accuracyText(accuracy),
        )
        assertEquals("Destination predicted for 82% of 5,020 flights heard to land in the last 7 days, right for 83% of those", accuracyText(accuracy.copy(etaFlights = 0, etaWithin10 = 0)))
        assertEquals("Destination predicted for 50% of 2 flights heard to land in the last 7 days, right for 100% of those", accuracyText(PredictionAccuracy(5L, 1, 1, 0, 0, 2, 0.5)))
        // A backend that does not say how many got none: the share is still said to be of the predicted flights.
        val unsaid = parseStats(scored.replace(""""flights":5020,""", "").replace(""""predicted_share":0.821,""", ""))!!.accuracy!!
        assertEquals(PredictionAccuracy(5L, 4_120, 3_420, 3_900, 2_379), unsaid)
        assertEquals("Destination right for 83% of 4,120 predicted flights in the last 7 days", accuracyText(unsaid.copy(etaFlights = 0)))
        assertEquals("Destination right for 100% of 1 predicted flight in the last 7 days", accuracyText(PredictionAccuracy(5L, 1, 1, 0, 0)))
        // Before any predicted flight was heard to land there is nothing to say.
        assertNull(accuracyText(PredictionAccuracy(5L, 0, 0, 0, 0)))
    }

    @Test
    fun theUrlIsTheBackendsRoute() {
        assertEquals("https://x.test/v1/stats", statsUrl("https://x.test/"))
    }
}
