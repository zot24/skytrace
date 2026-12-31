package com.zot24.skytrace

import org.json.JSONObject
import java.text.NumberFormat
import java.util.Locale

/** One of the feeds a Skytrace backend polls. [lastOkMs] is null for a feed it has never polled, such as one without a key. */
data class FeedHealth(val src: String, val ok: Boolean, val lastOkMs: Long?, val live: Int)

/**
 * How the backend's predictions turned out on the flights it heard land, over the days from [fromMs] on: the first
 * destination each flight was given, and the arrival time that stood half an hour before the landing. The backend
 * measures both. The app only words them.
 */
data class PredictionAccuracy(
    val fromMs: Long,
    val flights: Int,
    val right: Int,
    val etaFlights: Int,
    val etaWithin10: Int,
    /** Every flight the backend heard land, predicted or not, and the share of them it predicted. Null from a backend that does not say. */
    val landed: Int? = null,
    val predictedShare: Double? = null,
)

/** The numbers of `/v1/stats`: what a Skytrace backend holds right now. */
data class BackendStats(
    val nowMs: Long,
    val tracked: Int,
    val live: Int,
    val airborne: Int,
    val onGround: Int,
    val parked: Int,
    /** Flights that began since 00:00 UTC. */
    val flightsToday: Int,
    val flightsAirborne: Int,
    val feeds: List<FeedHealth>,
    /** Null from a backend that does not score its predictions. */
    val accuracy: PredictionAccuracy? = null,
    /** Null from a backend that lists no usual flights. */
    val habits: HabitTally? = null,
)

fun statsUrl(base: String): String = "${base.trimEnd('/')}/v1/stats"

/** Null when the body is not a stats reply, such as an older backend's 404 page. */
fun parseStats(json: String): BackendStats? {
    val body = try {
        JSONObject(json)
    } catch (_: Exception) {
        return null
    }
    if (!body.has("live") || !body.has("tracked")) return null
    val flights = body.optJSONObject("flights")
    val feeds = body.optJSONArray("feeds")?.let { list ->
        (0 until list.length()).mapNotNull { i ->
            val o = list.optJSONObject(i) ?: return@mapNotNull null
            val src = if (o.isNull("src")) "" else o.optString("src").trim()
            if (src.isEmpty()) return@mapNotNull null
            FeedHealth(src, o.optBoolean("ok", false), if (o.isNull("last_ok_ms")) null else o.optLong("last_ok_ms", 0L).takeIf { it > 0L }, o.optInt("live", 0))
        }
    }.orEmpty()
    val scored = body.optJSONObject("predictions")?.optJSONObject("accuracy")
    val first = scored?.optJSONObject("first")
    val eta = scored?.optJSONObject("half_hour")?.optJSONObject("eta")
    val accuracy = if (scored == null || first == null) {
        null
    } else {
        PredictionAccuracy(
            scored.optLong("from_ms", 0L), first.optInt("flights", 0), first.optInt("right", 0), eta?.optInt("flights", 0) ?: 0, eta?.optInt("within_10_min", 0) ?: 0,
            landed = if (scored.isNull("flights")) null else scored.optInt("flights", 0),
            predictedShare = if (scored.isNull("predicted_share")) null else scored.optDouble("predicted_share").takeIf { it.isFinite() },
        )
    }
    return BackendStats(
        accuracy = accuracy,
        habits = body.optJSONObject("habits")?.let { HabitTally(it.optInt("listed", 0), it.optInt("in_window", 0), it.optInt("outside", 0), it.optInt("unheard", 0)) },
        nowMs = body.optLong("now_ms", 0L),
        tracked = body.optInt("tracked", 0),
        live = body.optInt("live", 0),
        airborne = body.optInt("airborne", 0),
        onGround = body.optInt("on_ground", 0),
        parked = body.optInt("parked", 0),
        flightsToday = flights?.optInt("today", 0) ?: 0,
        flightsAirborne = flights?.optInt("airborne", 0) ?: 0,
        feeds = feeds,
    )
}

/**
 * "Destination predicted for 64% of 6,430 flights heard to land in the last 7 days, right for 83% of those · arrival time
 * within 10 min for 61%, half an hour out". "Right" is of the flights that were given a prediction, which the line says.
 * Null when the backend has scored no flight yet. The web app words it the same way.
 */
fun accuracyText(a: PredictionAccuracy): String? {
    if (a.flights <= 0) return null
    val numbers = NumberFormat.getIntegerInstance(Locale.US)
    fun share(part: Int, of: Int) = "${Math.round(part * 100.0 / of)}%"
    fun flights(n: Int) = "${numbers.format(n)} ${if (n == 1) "flight" else "flights"}"
    val destination = if (a.landed != null && a.predictedShare != null) {
        "Destination predicted for ${Math.round(a.predictedShare * 100)}% of ${flights(a.landed)} heard to land in the last 7 days, right for ${share(a.right, a.flights)} of those"
    } else {
        // A backend that does not say how many flights got no prediction: the line says whose share it is.
        "Destination right for ${share(a.right, a.flights)} of ${numbers.format(a.flights)} predicted ${if (a.flights == 1) "flight" else "flights"} in the last 7 days"
    }
    return if (a.etaFlights > 0) "$destination · arrival time within 10 min for ${share(a.etaWithin10, a.etaFlights)}, half an hour out" else destination
}

/** One row of the statistics card. [ok] is set on a feed's row: true while its last poll worked, null for one not in use. */
data class StatLine(val label: String, val value: String, val ok: Boolean? = null)

private val FEED_NAMES = mapOf("opensky" to "OpenSky", "flyitaly" to "FlyItalyADSB")

/** The card's rows: what is tracked now, flights today, then each feed's health. Ages are on the server's own clock. */
fun statsLines(stats: BackendStats): List<StatLine> {
    val numbers = NumberFormat.getIntegerInstance(Locale.US)
    fun n(value: Int) = numbers.format(value)
    val lines = arrayListOf(
        StatLine("Aircraft heard now", n(stats.live)),
        StatLine("In the air · on the ground", "${n(stats.airborne)} · ${n(stats.onGround)}"),
        StatLine("Parked and remembered", n(stats.parked)),
        StatLine("Flights today, since 00:00 UTC", n(stats.flightsToday)),
        StatLine("Flights in the air", n(stats.flightsAirborne)),
    )
    for (feed in stats.feeds) {
        val lastOk = feed.lastOkMs
        val name = FEED_NAMES[feed.src] ?: feed.src
        lines += when {
            feed.ok -> StatLine(name, "working · ${n(feed.live)} aircraft", true)
            lastOk == null -> StatLine(name, "not in use")
            else -> StatLine(name, "failing · last worked ${agoLabel((stats.nowMs - lastOk).coerceAtLeast(0L))}", false)
        }
    }
    return lines
}
