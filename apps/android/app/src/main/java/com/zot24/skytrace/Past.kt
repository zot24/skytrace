package com.zot24.skytrace

import org.json.JSONArray
import org.json.JSONObject
import java.text.NumberFormat
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.roundToInt

/*
 * The map at a past moment: what the backend's `/v1/playback` answers, which moments there are, and where an
 * aircraft was at one of them. The rules are those of the web app's `src/playback.ts`. [PastPlayer] uses them.
 */

/** Seconds of the past in one second: as it was, then faster. A flight's own replay has [PLAYBACK_SPEEDS]. */
val PAST_SPEEDS = listOf(1, 15, 60, 240)
const val DEFAULT_PAST_SPEED = 60

data class PastSpan(val fromMs: Long, val toMs: Long)

/** The time that can be played. Nothing was recorded in its [holes]. */
data class PastPeriod(
    val fromMs: Long,
    val toMs: Long,
    val stepMs: Long,
    val holes: List<PastSpan>,
    /** False while the backend is still getting some of it ready. */
    val complete: Boolean,
    /** Some of it is from the archive, whose notice the app then shows. */
    val archived: Boolean,
)

class PastPlace(val lat: Double, val lon: Double, val altFt: Double, val gsKt: Double, val course: Double)

/** One flight in one step. [points] holds six numbers a point: seconds since the step began, lat, lon, feet, knots, degrees. */
class PastTrack(
    val hex: String,
    /** The flight's id, for [flightUrl]. */
    val flight: String,
    val callsign: String,
    val reg: String,
    val type: String,
    val silhouette: Silhouette,
    val source: String,
    private val points: DoubleArray,
) {
    /**
     * Where it was [s] seconds into the step, on the straight line between the points either side. Null when nobody
     * heard it then: before its first point, after its last, and in a silence of over [TRACE_GAP_MS].
     */
    fun placeAt(s: Double): PastPlace? {
        val n = points.size / 6
        if (n == 0 || s < points[0] || s > points[(n - 1) * 6]) return null
        var low = 0
        var high = n - 1
        while (high - low > 1) {
            val mid = (low + high) ushr 1
            if (points[mid * 6] <= s) low = mid else high = mid
        }
        // On a point it was heard, whatever lies beyond that point.
        if (s == points[high * 6]) low = high
        if (s == points[low * 6]) high = low
        val a = low * 6
        val b = high * 6
        val span = points[b] - points[a]
        if (span * 1000.0 > TRACE_GAP_MS) return null
        val f = if (span > 0.0) (s - points[a]) / span else 0.0
        fun mid(k: Int) = points[a + k] + (points[b + k] - points[a + k]) * f
        var east = points[b + 2] - points[a + 2]
        if (east > 180.0) east -= 360.0 else if (east < -180.0) east += 360.0
        val turn = (((points[b + 5] - points[a + 5]) % 360.0) + 540.0) % 360.0 - 180.0
        return PastPlace(mid(1), wrapLon(points[a + 2] + east * f), mid(3), mid(4), (points[a + 5] + turn * f + 360.0) % 360.0)
    }
}

/** The tracks of one step. With [oneIn] over 1 they are a sample: one aircraft in that many. */
class PastStep(val fromMs: Long, val oneIn: Int, val tracks: List<PastTrack>, val archived: Boolean) {
    /** The flight [hex] was on at [tMs]: of two that meet then, the later. */
    fun trackOf(hex: String, tMs: Long): PastTrack? {
        val s = (tMs - fromMs) / 1000.0
        return tracks.lastOrNull { it.hex == hex && it.placeAt(s) != null }
    }
}

private fun span(o: JSONObject?): PastSpan? {
    if (o == null || o.isNull("from_ms") || o.isNull("to_ms")) return null
    val from = o.optLong("from_ms", -1L)
    val to = o.optLong("to_ms", -1L)
    return if (from >= 0L && to > from) PastSpan(from, to) else null
}

private fun json(text: String): JSONObject? = try {
    JSONObject(text)
} catch (_: Exception) {
    null
}

private fun JSONObject.text(key: String): String = if (isNull(key)) "" else optString(key).trim()

private fun <T : Any> JSONArray?.mapObjects(read: (JSONObject) -> T?): List<T> =
    if (this == null) emptyList() else (0 until length()).mapNotNull { i -> optJSONObject(i)?.let(read) }

/** Null when the backend holds nothing to play, or is one from before the route. */
fun parsePeriod(text: String): PastPeriod? {
    val body = json(text) ?: return null
    val all = span(body) ?: return null
    val step = body.optLong("step_ms", 0L)
    if (step <= 0L) return null
    return PastPeriod(all.fromMs, all.toMs, step, body.optJSONArray("holes").mapObjects { span(it) }, body.optBoolean("complete", true), body.optJSONObject("archive") != null)
}

/** Null when the text is not a step's reply. */
fun parsePastStep(text: String): PastStep? {
    val body = json(text) ?: return null
    val at = span(body) ?: return null
    val rows = body.optJSONArray("tracks") ?: return null
    val tracks = rows.mapObjects { row ->
        val hex = row.text("icao").lowercase(Locale.US)
        val list = row.optJSONArray("points")
        if (hex.isEmpty() || list == null || list.length() == 0) return@mapObjects null
        val points = DoubleArray(list.length() * 6)
        for (i in 0 until list.length()) {
            val p = list.optJSONArray(i) ?: return@mapObjects null
            for (k in 0 until 6) points[i * 6 + k] = p.optDouble(k, 0.0)
        }
        val type = row.text("type")
        PastTrack(hex, row.text("flight"), row.text("callsign"), row.text("reg"), type, silhouetteFor(type, ""), row.text("source"), points)
    }
    return PastStep(at.fromMs, body.optInt("one_in", 1).coerceAtLeast(1), tracks, body.optJSONObject("archive") != null)
}

/** Every aircraft heard at [tMs], once, where it was then, as the map draws a live one. */
fun planesAt(step: PastStep, tMs: Long): List<VisiblePlane> {
    val s = (tMs - step.fromMs) / 1000.0
    val out = LinkedHashMap<String, VisiblePlane>(step.tracks.size * 2)
    for (track in step.tracks) {
        val at = track.placeAt(s) ?: continue
        // A later flight of the same aircraft begins where the one before it ended: it is on the later.
        out[track.hex] = VisiblePlane(
            track.hex,
            track.callsign,
            track.type,
            track.reg,
            (at.altFt / 25.0).roundToInt() * 25.0,
            at.gsKt,
            at.course,
            at.lat,
            at.lon,
            1f,
            track.silhouette,
            ground = at.altFt <= 0.0,
        )
    }
    return out.values.toList()
}

// ---------- moments

private const val MINUTE_MS = 60_000L

fun holeAt(period: PastPeriod, tMs: Long): PastSpan? = period.holes.firstOrNull { tMs >= it.fromMs && tMs < it.toMs }

/** The start of the step that holds [tMs]. */
fun stepAt(period: PastPeriod, tMs: Long): Long = Math.floorDiv(tMs, period.stepMs) * period.stepMs

/** The moment nearest to [tMs] that can be shown. An end is no moment to play from, so a minute before it is taken. */
fun nearestMoment(period: PastPeriod, tMs: Long): Long {
    if (tMs < period.fromMs) return period.fromMs
    if (tMs >= period.toMs) return period.toMs - MINUTE_MS
    val hole = holeAt(period, tMs) ?: return tMs
    return if (tMs - hole.fromMs < hole.toMs - tMs) hole.fromMs - MINUTE_MS else hole.toMs
}

enum class PlayedHow { PLAYING, WAITING, JUMPED, ENDED }

data class Played(val tMs: Long, val how: PlayedHow)

/**
 * The clock after [realMs] of real time. It never runs into a step whose tracks are not here: it waits on the last
 * moment before it. Over a hole it goes to the hole's end, and at the end of the period it stops.
 */
fun playOn(period: PastPeriod, tMs: Long, realMs: Long, speed: Int, ready: (Long) -> Boolean): Played {
    if (!ready(stepAt(period, tMs))) return Played(tMs, PlayedHow.WAITING)
    val next = tMs + realMs.coerceAtLeast(0L) * speed
    if (next >= period.toMs) return Played(period.toMs - 1, PlayedHow.ENDED)
    holeAt(period, next)?.let { return Played(it.toMs, PlayedHow.JUMPED) }
    val door = stepAt(period, next)
    return if (door > tMs && !ready(door)) Played(door - 1, PlayedHow.WAITING) else Played(next, PlayedHow.PLAYING)
}

/** The steps to have here, the one of the moment first. While it plays, the next ones on the way too, further ahead the faster it plays. */
fun stepsWanted(period: PastPeriod, tMs: Long, playing: Boolean, speed: Int): List<Long> {
    val now = stepAt(period, tMs)
    val out = arrayListOf(now)
    if (!playing) return out
    val many = if (speed >= 240) 4 else 2
    var next = now + period.stepMs
    while (out.size < many && next < period.toMs) {
        next = holeAt(period, next)?.let { stepAt(period, it.toMs) } ?: next
        if (next < period.toMs) out += next
        next += period.stepMs
    }
    return out
}

private fun calendar(tMs: Long, zone: TimeZone) = Calendar.getInstance(zone, Locale.US).apply { timeInMillis = tMs }

/** The reader's own day that holds [tMs]: 23 or 25 hours long where the clocks change. */
fun dayOf(tMs: Long, zone: TimeZone = TimeZone.getDefault()): PastSpan {
    val day = calendar(tMs, zone).apply {
        for (field in intArrayOf(Calendar.HOUR_OF_DAY, Calendar.MINUTE, Calendar.SECOND, Calendar.MILLISECOND)) set(field, 0)
    }
    val from = day.timeInMillis
    day.add(Calendar.DAY_OF_MONTH, 1)
    return PastSpan(from, day.timeInMillis)
}

/** The same time of day [days] days on, in the reader's own zone. */
fun daysOn(tMs: Long, days: Int, zone: TimeZone = TimeZone.getDefault()): Long =
    calendar(tMs, zone).apply { add(Calendar.DAY_OF_MONTH, days) }.timeInMillis

// ---------- boxes

/** A box of whole degrees. [east] passes 180 when it crosses the antimeridian. */
data class PastBox(val west: Int, val south: Int, val east: Int, val north: Int) {
    val size: Int get() = (east - west) * (north - south)
}

/** The box to ask for around [view], on a grid, so that moving the map a little asks for the same one again. */
fun pastBox(view: ViewBox): PastBox {
    val width = lonSpan(view)
    if (width >= 180.0) return PastBox(-180, -90, 180, 90)
    val wide = maxOf(width, view.north - view.south)
    val grid = if (wide <= 5.0) 2 else if (wide <= 20.0) 5 else 10
    fun low(v: Double) = (floor(v / grid) * grid).toInt()
    fun high(v: Double) = (ceil(v / grid) * grid).toInt()
    val west = low(view.west).coerceAtLeast(-180)
    return PastBox(west, low(view.south).coerceAtLeast(-90), high(view.west + width).coerceAtMost(west + 360), high(view.north).coerceAtMost(90))
}

/** Whether the tracks of [box] no longer serve [view]: it left the box, or a box half the size would show more of the aircraft. */
fun isStale(box: PastBox, oneIn: Int, view: ViewBox): Boolean {
    val east = view.west + lonSpan(view)
    val tall = view.south.coerceAtLeast(-90.0) >= box.south && view.north.coerceAtMost(90.0) <= box.north
    val held = tall && (box.east - box.west >= 360 || listOf(-360, 0, 360).any { view.west + it >= box.west && east + it <= box.east })
    return !held || (oneIn > 1 && pastBox(view).size <= box.size / 2)
}

fun playbackUrl(base: String): String = "${base.trimEnd('/')}/v1/playback"

/** [oneIn] keeps a sample from growing and shrinking between steps: the same aircraft stay on the map. */
fun playbackStepUrl(base: String, fromMs: Long, box: PastBox, oneIn: Int): String {
    val east = if (box.east > 180) box.east - 360 else box.east
    return "${playbackUrl(base)}/$fromMs?bbox=${box.west},${box.south},$east,${box.north}" + if (oneIn > 1) "&one_in=$oneIn" else ""
}

// ---------- words

private fun format(pattern: String, tMs: Long, zone: TimeZone) = SimpleDateFormat(pattern, Locale.US).apply { timeZone = zone }.format(Date(tMs))

fun pastClock(tMs: Long, seconds: Boolean = false, zone: TimeZone = TimeZone.getDefault()): String = format(if (seconds) "HH:mm:ss" else "HH:mm", tMs, zone)

fun pastDay(tMs: Long, zone: TimeZone = TimeZone.getDefault()): String = format("EEE d MMM", tMs, zone)

fun sampleText(oneIn: Int): String? = "1 in $oneIn aircraft shown. Zoom in to see them all.".takeIf { oneIn > 1 }

/** What can be played, in the reader's own time. */
fun periodText(period: PastPeriod, zone: TimeZone = TimeZone.getDefault()): String {
    fun range(from: Long, to: Long) = "${format("d MMM HH:mm", from, zone)} to ${format("d MMM HH:mm", to, zone)}"
    val holes = period.holes.take(3).joinToString(", from ") { range(it.fromMs, it.toMs) }
    val more = (period.holes.size - 3).takeIf { it > 0 }?.let { ", and in $it more gaps" }.orEmpty()
    return listOfNotNull(
        "Recorded from ${range(period.fromMs, period.toMs)}.",
        "Nothing was recorded from $holes$more.".takeIf { holes.isNotEmpty() },
        "Some of it is still being prepared.".takeIf { !period.complete },
    ).joinToString("\n")
}

/** The line under the app's name during a playback. [count] is null while the tracks of the moment are on their way. */
fun pastHeader(count: Int?, tMs: Long, oneIn: Int, zone: TimeZone = TimeZone.getDefault()): String {
    val moment = "${pastClock(tMs, zone = zone)}, ${pastDay(tMs, zone)}"
    if (count == null) return "Playback · loading $moment"
    val sample = if (oneIn > 1) " · 1 in $oneIn shown" else ""
    return "Playback · ${NumberFormat.getIntegerInstance(Locale.US).format(count)} aircraft at $moment$sample"
}

/** "141° SE", or "—" for one on the ground, whose reported course means little. */
fun courseText(plane: VisiblePlane): String {
    if (plane.ground) return "—"
    val course = ((plane.trackDeg % 360.0) + 360.0) % 360.0
    val points = listOf("N", "NE", "E", "SE", "S", "SW", "W", "NW")
    return "%03d° %s".format(Locale.US, course.roundToInt() % 360, points[(course / 45.0).roundToInt() % 8])
}
