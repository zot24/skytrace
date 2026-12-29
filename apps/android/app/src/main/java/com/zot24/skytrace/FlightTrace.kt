package com.zot24.skytrace

import org.json.JSONArray
import org.json.JSONObject
import java.text.NumberFormat
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

/** A silence longer than this breaks the solid line; the map draws it dashed. */
const val TRACE_GAP_MS = 10 * 60_000L
const val HISTORY_SPAN_MS = 24 * 3_600_000L
const val HISTORY_POLL_MS = 60_000L

/**
 * Over a silence, an aircraft that kept flying covers about its own speed. Below this share
 * of it, the aircraft stopped somewhere the backend did not hear, so a new flight starts.
 */
private const val STOP_SPEED_SHARE = 0.5

/**
 * One point of a flown track. The backend stores 0 ft for a fix on the ground. [bridged] marks a point that starts
 * a step the older backend simplified away: however long it is, the aircraft was heard along it, so the step is
 * drawn as flown and not as a silence.
 */
data class TimedPoint(val tMs: Long, val lat: Double, val lon: Double, val altFt: Double, val gsKt: Double, val bridged: Boolean = false) {
    val onGround: Boolean get() = altFt == 0.0
}

/** True when the step from [a] to [b] is a time the aircraft was not heard: longer than [maxGapMs], and not bridged. */
fun isSilence(a: TimedPoint, b: TimedPoint, maxGapMs: Long = TRACE_GAP_MS): Boolean = b.tMs - a.tMs > maxGapMs && !a.bridged

/**
 * [sorted] points with each time once. Two segments share the point one ends and the next starts on, and the
 * mark is on the copy that starts a step, so it is kept whichever copy stays.
 */
internal fun onePerTime(sorted: List<TimedPoint>): List<TimedPoint> {
    val out = ArrayList<TimedPoint>(sorted.size)
    for (point in sorted) {
        val last = out.lastOrNull()
        if (last == null || last.tMs != point.tMs) out.add(point)
        else if (point.bridged && !last.bridged) out[out.lastIndex] = last.copy(bridged = true)
    }
    return out
}

/** A parked stop. [endedMs] is null while the aircraft is still there. */
data class Stay(val startedMs: Long, val endedMs: Long?, val ground: Boolean)

/** The reply of `/v1/aircraft/{icao}/history`: parked stops and flown segments, the open one last. */
data class History(val stays: List<Stay>, val segments: List<List<TimedPoint>>) {
    /** Every point once, oldest first. A segment starts on the point the one before it ended on. */
    val points: List<TimedPoint> by lazy { onePerTime(segments.flatten().sortedBy { it.tMs }) }
}

/** Null when the body is not a history reply, for example a server without the route. */
fun parseHistory(json: String): History? {
    val body = try {
        JSONObject(json)
    } catch (_: Exception) {
        return null
    }
    val segmentList = body.optJSONArray("segments") ?: return null
    val stays = ArrayList<Stay>()
    val stayList = body.optJSONArray("stays")
    if (stayList != null) {
        for (i in 0 until stayList.length()) {
            val stay = stayList.optJSONObject(i) ?: continue
            if (!stay.has("started_ms")) continue
            stays.add(
                Stay(
                    startedMs = stay.optLong("started_ms"),
                    endedMs = if (stay.isNull("ended_ms")) null else stay.optLong("ended_ms"),
                    ground = stay.optBoolean("ground", false),
                ),
            )
        }
    }
    val segments = ArrayList<List<TimedPoint>>(segmentList.length())
    for (i in 0 until segmentList.length()) {
        val segment = segmentList.optJSONObject(i) ?: continue
        val points = segment.optJSONArray("points") ?: continue
        segments.add(parsePoints(points, segment.optJSONArray("bridged")))
    }
    return History(stays, segments)
}

/**
 * `[t_ms, lat, lon, alt_ft, gs_kt, track]` rows. [bridged] is the reply's list of the times of the points that
 * start a step to draw as flown. A backend from before the list sends none, and every long step is then a silence.
 */
internal fun parsePoints(rows: JSONArray, bridged: JSONArray? = null): List<TimedPoint> {
    val marked = HashSet<Long>()
    if (bridged != null) for (i in 0 until bridged.length()) marked.add(bridged.optLong(i, -1L))
    val out = ArrayList<TimedPoint>(rows.length())
    for (i in 0 until rows.length()) {
        val row = rows.optJSONArray(i) ?: continue
        if (row.length() < 4) continue
        val lat = row.optDouble(1)
        val lon = row.optDouble(2)
        if (!lat.isFinite() || !lon.isFinite()) continue
        val t = row.optLong(0)
        out.add(TimedPoint(t, lat, lon, row.optDouble(3, 0.0), row.optDouble(4, 0.0), t in marked))
    }
    return out
}

private val HEX = Regex("^[0-9a-f]{6}$")

/** Null for an address the backend cannot look up, such as adsb.lol's `~` non-ICAO ones. */
fun historyUrl(base: String, hex: String, fromMs: Long): String? {
    val id = hex.trim().lowercase(Locale.US)
    if (!HEX.matches(id)) return null
    return "%s/v1/aircraft/%s/history?from=%d".format(Locale.US, base.trimEnd('/'), id, fromMs)
}

/**
 * When the flight started and ended, as far as the backend heard it.
 * [takeoffMs] is set only when the backend heard the aircraft on the ground just before; otherwise the
 * flight was first heard in the air at [firstSeenMs]. [ended] is true once the aircraft is back on the
 * ground or parked; [landedMs] is null if the landing itself was not heard.
 */
data class FlightTimes(
    val takeoffMs: Long?,
    val firstSeenMs: Long,
    val firstSeenAltFt: Double,
    val ended: Boolean,
    val landedMs: Long?,
) {
    val takeoffSeen: Boolean get() = takeoffMs != null
}

/** Indices into [History.points]: the drawn track runs [from]..[to], the first airborne point is [firstAir]. */
private class Leg(val from: Int, val to: Int, val firstAir: Int, val takeoffSeen: Boolean, val ended: Boolean, val landedMs: Long?)

/**
 * The latest flight in [history]: the one in the air now, or, on the ground, the last one flown. A move
 * between stands, with a stay either side, is not a flight.
 *
 * A flight starts after the last of: the end of a parked stay, a fix on the ground, or a silence too slow
 * to have been spent flying. A stay alone is not enough: the backend opens one only when it hears the
 * aircraft standing still, and many airports are not heard on the ground.
 */
private fun locate(history: History): Leg? {
    val points = history.points
    val parked = history.stays.filter { it.ground }
    val lastAir = points.indexOfLast { !it.onGround }
    if (lastAir < 0) return null
    val lower = parked.mapNotNull { it.endedMs }.filter { it <= points[lastAir].tMs }.maxOrNull()
    val first = points.indexOfFirst { it.tMs >= (lower ?: Long.MIN_VALUE) }

    var start = lastAir
    while (start > first && !points[start - 1].onGround && !stopped(points[start - 1], points[start])) start--
    val before = if (start > first) points[start - 1] else null
    val takeoffSeen = if (before != null) {
        before.onGround && points[start].tMs - before.tMs <= TRACE_GAP_MS
    } else {
        lower != null && points[start].tMs - lower <= TRACE_GAP_MS
    }
    val from = if (takeoffSeen && before != null) start - 1 else start

    val ended = lastAir < points.lastIndex || parked.any { it.endedMs == null }
    var to = lastAir
    var landedMs: Long? = null
    if (ended) {
        val touchdown = lastAir + 1
        val nextStay = parked.filter { it.startedMs >= points[lastAir].tMs }.minByOrNull { it.startedMs }
        if (touchdown <= points.lastIndex && points[touchdown].tMs - points[lastAir].tMs <= TRACE_GAP_MS) {
            to = touchdown
            landedMs = points[touchdown].tMs
        } else if (nextStay != null && nextStay.startedMs - points[lastAir].tMs <= TRACE_GAP_MS) {
            landedMs = nextStay.startedMs
        }
    }
    return Leg(from, to, start, takeoffSeen, ended, landedMs)
}

/** A silence the aircraft could not have spent flying at the speed it showed on either side. */
private fun stopped(a: TimedPoint, b: TimedPoint): Boolean {
    val gapMs = b.tMs - a.tMs
    if (!isSilence(a, b)) return false
    val impliedKt = distanceNm(a.lat, a.lon, b.lat, b.lon) / (gapMs / 3_600_000.0)
    return impliedKt < STOP_SPEED_SHARE * (a.gsKt + b.gsKt) / 2.0
}

/** The points of the latest flight, from the last fix on the ground before take-off when it was heard. */
fun currentFlight(history: History): List<TimedPoint> {
    val leg = locate(history) ?: return emptyList()
    return history.points.subList(leg.from, leg.to + 1).toList()
}

fun flightTimes(history: History): FlightTimes? {
    val leg = locate(history) ?: return null
    val firstAir = history.points[leg.firstAir]
    return FlightTimes(
        takeoffMs = if (leg.takeoffSeen) firstAir.tMs else null,
        firstSeenMs = firstAir.tMs,
        firstSeenAltFt = firstAir.altFt,
        ended = leg.ended,
        landedMs = leg.landedMs,
    )
}

/** Solid runs, and the pairs of points either side of each silence longer than [maxGapMs]. A bridged step stays in its run. */
data class TraceSplit(val runs: List<List<TimedPoint>>, val gaps: List<Pair<TimedPoint, TimedPoint>>)

fun splitAtGaps(points: List<TimedPoint>, maxGapMs: Long = TRACE_GAP_MS): TraceSplit {
    val runs = ArrayList<List<TimedPoint>>()
    val gaps = ArrayList<Pair<TimedPoint, TimedPoint>>()
    var run = ArrayList<TimedPoint>()
    for (point in points) {
        val prev = run.lastOrNull()
        if (prev != null && isSilence(prev, point, maxGapMs)) {
            runs.add(run)
            gaps.add(prev to point)
            run = ArrayList()
        }
        run.add(point)
    }
    if (run.isNotEmpty()) runs.add(run)
    return TraceSplit(runs, gaps)
}

/** The open flight's track, split once per reply so a frame only has to join the live tail to it. */
class FlightTrack(
    val hex: String,
    val runs: List<List<TrailPoint>>,
    /** Great-circle lines over each silence, as lat/lon pairs. */
    val gaps: List<List<Pair<Double, Double>>>,
    val lastMs: Long,
    val times: FlightTimes?,
    /** Changes when a refetch brings new points. */
    val stamp: Int,
    /** The same flight as altitude and speed over time, for the sheet's chart. Null for a single fix. */
    val profile: FlightProfile? = null,
)

/** Null when the reply holds no flight. */
fun flightTrack(hex: String, history: History): FlightTrack? {
    val points = currentFlight(history)
    if (points.isEmpty()) return null
    val split = splitAtGaps(points)
    return FlightTrack(
        hex = hex,
        runs = split.runs.map { run -> run.map { TrailPoint(it.lon, it.lat, it.altFt) } },
        gaps = split.gaps.flatMap { (a, b) -> routeLine(listOf(a.lat to a.lon, b.lat to b.lon)) },
        lastMs = points.last().tMs,
        times = flightTimes(history),
        stamp = points.size * 31 + points.last().tMs.hashCode(),
        profile = flightProfile(points),
    )
}

/** The sheet line under the route card. Times are in [zone], the phone's own by default. */
fun flightLine(times: FlightTimes, nowMs: Long, zone: TimeZone = TimeZone.getDefault()): String {
    val clock = SimpleDateFormat("HH:mm", Locale.US).apply { timeZone = zone }
    fun at(ms: Long) = clock.format(Date(ms))
    val takeoff = times.takeoffMs
    val landed = times.landedMs
    val seen = "First seen ${at(times.firstSeenMs)} at ${NumberFormat.getIntegerInstance(Locale.US).format(times.firstSeenAltFt.toLong())} ft"
    return when {
        landed != null && takeoff != null -> "Landed ${at(landed)} · flew ${span(landed - takeoff)}"
        landed != null -> "Landed ${at(landed)}"
        times.ended -> (if (takeoff != null) "Took off ${at(takeoff)}" else seen) + " · landing not seen"
        takeoff != null -> "Took off ${at(takeoff)} · flying ${span(nowMs - takeoff)}"
        else -> "$seen · ${span(nowMs - times.firstSeenMs)} ago"
    }
}

/**
 * The sheet line of an aircraft the backend holds as parked, such as "Parked since 14:02 · 3 h 10 min".
 * A stay that began on an earlier day names the weekday. Times are in [zone], the phone's own by default.
 * [place] is the heliport or airfield the backend says it stands at, by name: "Parked at Battersea Heliport since 14:02".
 * It is null at an airport, which the sheet does not name, and when the backend names no place.
 */
fun parkedLine(sinceMs: Long, nowMs: Long, zone: TimeZone = TimeZone.getDefault(), place: LegAirport? = null): String {
    val day = SimpleDateFormat("yyyyMMdd", Locale.US).apply { timeZone = zone }
    val today = day.format(Date(sinceMs)) == day.format(Date(nowMs))
    val clock = SimpleDateFormat(if (today) "HH:mm" else "EEE HH:mm", Locale.US).apply { timeZone = zone }
    val at = place?.name?.ifBlank { null }?.let { " at $it" }.orEmpty()
    return "Parked$at since ${clock.format(Date(sinceMs))} · ${span(nowMs - sinceMs)}"
}

/** The sheet line of a resting aircraft: how long it has been parked when the backend says, else its last signal. */
fun restingLine(parkedSinceMs: Long, lastSignalMs: Long?, nowMs: Long, zone: TimeZone = TimeZone.getDefault(), place: LegAirport? = null): String =
    if (parkedSinceMs > 0L) {
        // A stay is kept for 30 days of silence: from a day on, the line says how long nobody has heard it.
        listOfNotNull(parkedLine(parkedSinceMs, nowMs, zone, place), lastSignalMs?.let { notHeardFor(nowMs - it) }).joinToString(" · ")
    } else {
        "last signal ${agoLabel((nowMs - (lastSignalMs ?: nowMs)).coerceAtLeast(0L))}"
    }

internal fun span(ms: Long): String {
    val minutes = (ms / 60_000L).coerceAtLeast(0L)
    return when {
        minutes >= 48 * 60 -> "${minutes / (24 * 60)} d ${minutes % (24 * 60) / 60} h"
        minutes >= 60 -> "${minutes / 60} h ${minutes % 60} min"
        else -> "$minutes min"
    }
}
