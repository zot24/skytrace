package com.zot24.skytrace

import org.json.JSONObject
import java.text.NumberFormat
import java.util.Locale

/** One of the feeds a Skytrace backend polls. [lastOkMs] is null for a feed it has never polled, such as one without a key. */
data class FeedHealth(val src: String, val ok: Boolean, val lastOkMs: Long?, val live: Int)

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
    return BackendStats(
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
