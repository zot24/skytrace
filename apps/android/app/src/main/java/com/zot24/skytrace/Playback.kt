package com.zot24.skytrace

import java.text.NumberFormat
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.atan
import kotlin.math.exp
import kotlin.math.ln
import kotlin.math.roundToInt
import kotlin.math.tan

/** How many seconds of the flight pass in one second of playback. */
val PLAYBACK_SPEEDS = listOf(30, 60, 120, 300, 600)

/** A two-hour flight plays in a minute. */
const val DEFAULT_PLAYBACK_SPEED = 120

/** The hex of the aircraft drawn along a replayed track. No real address is spelt like it. */
const val GHOST_HEX = "replay"

/**
 * Where a replayed flight was at one moment. [silent] is true inside a silence of over [TRACE_GAP_MS] that the backend did not mark as flown: the
 * position there is on the straight line across it, and the altitude and speed are a guess between its two ends.
 */
data class PlaybackFrame(
    val tMs: Long,
    val lat: Double,
    val lon: Double,
    val altFt: Double,
    val gsKt: Double,
    val headingDeg: Double,
    val silent: Boolean,
) {
    val onGround: Boolean get() = altFt == 0.0
}

/**
 * The aircraft's place on its track at [tMs], between the two fixes either side of it. Before the first fix it
 * is at the first, after the last at the last. [points] are oldest first, each time once. Null for an empty track.
 */
fun frameAt(points: List<TimedPoint>, tMs: Long): PlaybackFrame? {
    if (points.isEmpty()) return null
    if (points.size == 1 || tMs <= points.first().tMs) return fixed(points, 0)
    if (tMs >= points.last().tMs) return fixed(points, points.lastIndex)
    var low = 0
    var high = points.lastIndex
    while (high - low > 1) {
        val mid = (low + high) ushr 1
        if (points[mid].tMs <= tMs) low = mid else high = mid
    }
    val a = points[low]
    val b = points[high]
    val f = (tMs - a.tMs).toDouble() / (b.tMs - a.tMs).toDouble()
    val silent = isSilence(a, b)
    val lat: Double
    val lon: Double
    if (silent) {
        // The map draws a silence as a great circle, so the aircraft crosses it on the same line.
        val on = geodesic(a.lat, a.lon, b.lat, b.lon, f)
        lat = on.first
        lon = on.second
    } else {
        lat = a.lat + (b.lat - a.lat) * f
        lon = wrapLon(a.lon + lonStep(a.lon, b.lon) * f)
    }
    return PlaybackFrame(tMs, lat, lon, a.altFt + (b.altFt - a.altFt) * f, a.gsKt + (b.gsKt - a.gsKt) * f, heading(points, low), silent)
}

private fun fixed(points: List<TimedPoint>, index: Int): PlaybackFrame {
    val p = points[index]
    return PlaybackFrame(p.tMs, p.lat, p.lon, p.altFt, p.gsKt, heading(points, index.coerceAtMost(points.lastIndex - 1).coerceAtLeast(0)), false)
}

/** The shorter way round from [from] to [to], in degrees of longitude. */
private fun lonStep(from: Double, to: Double): Double {
    var step = to - from
    while (step > 180.0) step -= 360.0
    while (step < -180.0) step += 360.0
    return step
}

/** The course along the step that starts at [index], or along the nearest step that moves when this one does not. */
private fun heading(points: List<TimedPoint>, index: Int): Double {
    for (reach in 0 until points.size) {
        for (i in intArrayOf(index - reach, index + reach)) {
            if (i < 0 || i + 1 > points.lastIndex) continue
            val a = points[i]
            val b = points[i + 1]
            if (abs(a.lat - b.lat) > 1e-6 || abs(a.lon - b.lon) > 1e-6) return bearing(a.lat, a.lon, b.lat, b.lon)
        }
        if (reach > 8) break
    }
    return 0.0
}

/**
 * Where a replay stands. [positionMs] is a time of the flight, between [startMs] and [endMs]. While [playing],
 * each second of real time moves it [speed] seconds.
 */
/** Two frames further apart than this were not one after the other: the app was stopped or stalled between them. */
const val MAX_FRAME_GAP_MS = 500L

/**
 * The playing time of the [gapMs] between two frames. Compose stops its frame clock while the activity is in the
 * background, so the first frame after coming back carries the whole absence. That gap is not played: a replay
 * left at 120x for 30 s would otherwise jump an hour.
 */
fun playedMs(gapMs: Long): Long = if (gapMs in 0L..MAX_FRAME_GAP_MS) gapMs else 0L

data class Playback(
    val startMs: Long,
    val endMs: Long,
    val positionMs: Long = startMs,
    val playing: Boolean = false,
    val speed: Int = DEFAULT_PLAYBACK_SPEED,
) {
    val atEnd: Boolean get() = positionMs >= endMs

    /** 0 at the start of the flight, 1 at its end. */
    val fraction: Float get() = ((positionMs - startMs).toDouble() / (endMs - startMs).toDouble()).toFloat().coerceIn(0f, 1f)

    /**
     * [realMs] of real time went by. Playback stops at the end of the flight. Pass what [playedMs] makes of the
     * time between two frames, so time the app spent stopped is not played.
     */
    fun advance(realMs: Long): Playback {
        if (!playing || realMs <= 0L) return this
        val next = positionMs + realMs * speed
        return if (next >= endMs) copy(positionMs = endMs, playing = false) else copy(positionMs = next)
    }

    /** The scrubber moved. Dragging to the end stops playback, since there is nothing left to play. */
    fun seek(fraction: Float): Playback {
        val f = fraction.coerceIn(0f, 1f).toDouble()
        val next = (startMs + ((endMs - startMs) * f).toLong()).coerceIn(startMs, endMs)
        return copy(positionMs = next, playing = playing && next < endMs)
    }

    /** Play or pause. Play at the end starts over. */
    fun toggle(): Playback = when {
        playing -> copy(playing = false)
        atEnd -> copy(positionMs = startMs, playing = true)
        else -> copy(playing = true)
    }

    /** The next speed up, and back to the slowest after the fastest. */
    fun faster(): Playback {
        val at = PLAYBACK_SPEEDS.indexOfFirst { it > speed }
        return copy(speed = if (at < 0) PLAYBACK_SPEEDS.first() else PLAYBACK_SPEEDS[at])
    }
}

/** A paused replay at the start of [points]. Null when the track is too short to play: under two fixes, or no time between them. */
fun playbackFor(points: List<TimedPoint>): Playback? {
    val first = points.firstOrNull() ?: return null
    val last = points.last()
    return if (last.tMs > first.tMs) Playback(first.tMs, last.tMs) else null
}

/** What the replay sheet shows beside the scrubber. */
data class PlaybackReadout(val time: String, val altitude: String, val speed: String, val note: String?)

fun playbackReadout(frame: PlaybackFrame, zone: TimeZone = TimeZone.getDefault()): PlaybackReadout {
    val numbers = NumberFormat.getIntegerInstance(Locale.US)
    return PlaybackReadout(
        time = SimpleDateFormat("HH:mm:ss", Locale.US).apply { timeZone = zone }.format(Date(frame.tMs)),
        altitude = if (frame.onGround) "On ground" else "${numbers.format((frame.altFt / 25.0).roundToInt() * 25)} ft",
        speed = "${numbers.format(frame.gsKt.roundToInt())} kt",
        note = "Not heard here: the position is a straight line across the silence".takeIf { frame.silent },
    )
}

private fun mercator(lat: Double): Double = ln(tan(PI / 4.0 + Math.toRadians(lat.coerceIn(-85.0, 85.0)) / 2.0))

/** The ground a track covers. [east] is past 180 for one that crosses the date line. */
data class TrackBox(val south: Double, val north: Double, val west: Double, val east: Double)

/** How far a fitted track stays from the header, the sheet and the map's sides. */
private const val FIT_MARGIN_DP = 16f
/** The least of the map, each way, that a track is fitted into where the header and the sheet leave less. */
private const val FIT_LEAST_DP = 96f
/** Wide enough for Glasgow to the Canaries in the 145 dp a small phone has between the header and a replay's sheet. */
private const val FIT_ZOOM_MIN = 0.5
private const val FIT_ZOOM_MAX = 12.0

/**
 * The zoom at which all of [CameraJump.fit] shows on a map of [widthPx] by [heightPx] pixels of which the header and
 * the sheet cover [insets]. The map keeps its camera's target in the middle of what they leave. The jump's own zoom
 * when it has nothing to fit, or the map has no size yet.
 */
fun fitZoom(jump: CameraJump, widthPx: Int, heightPx: Int, insets: MapInsets, density: Float): Double {
    val track = jump.fit ?: return jump.zoom
    if (widthPx <= 0 || heightPx <= 0) return jump.zoom
    fun room(px: Int) = (px / density - 2 * FIT_MARGIN_DP).coerceAtLeast(FIT_LEAST_DP).toDouble()
    // At zoom 0 the world is a square of 512 dp.
    val wide = (track.east - track.west) / 360.0 * 512.0
    val tall = (mercator(track.north) - mercator(track.south)) / (2 * PI) * 512.0
    val scale = minOf(room(widthPx) / wide.coerceAtLeast(1e-9), room(heightPx - insets.top - insets.bottom) / tall.coerceAtLeast(1e-9))
    return (ln(scale) / ln(2.0)).coerceIn(FIT_ZOOM_MIN, FIT_ZOOM_MAX)
}

/**
 * A camera move that shows all of [track], given as lat/lon pairs in flown order. The map works out the zoom from
 * [CameraJump.fit] and what is covered when it moves: see [fitZoom]. The one given here says roughly how much will
 * show, for asking for its aircraft, from what the map shows now, [view] at [zoom], and is a wide guess when the map
 * has not reported one. Null for an empty track.
 */
fun jumpToFit(track: List<Pair<Double, Double>>, view: ViewBox?, zoom: Double?): CameraJump? {
    val first = track.firstOrNull() ?: return null
    var south = first.first
    var north = first.first
    // Longitudes are unrolled along the track, so one that crosses the date line stays in one piece.
    var lon = first.second
    var west = lon
    var east = lon
    for ((pointLat, pointLon) in track) {
        south = minOf(south, pointLat)
        north = maxOf(north, pointLat)
        lon += lonStep(wrapLon(lon), pointLon)
        west = minOf(west, lon)
        east = maxOf(east, lon)
    }
    // Half way up the map between the two, which on a long track is well north of half way between the latitudes.
    val centreLat = Math.toDegrees(2.0 * atan(exp((mercator(south) + mercator(north)) / 2.0)) - PI / 2.0)
    val centreLon = wrapLon((west + east) / 2.0)
    val lonNeed = ((east - west) * 2.0).coerceAtLeast(0.05)
    val latNeed = ((mercator(north) - mercator(south)) * 2.6).coerceAtLeast(0.001)
    val fitted = if (view != null && zoom != null) {
        val lonHave = lonSpan(view).coerceAtLeast(1e-6)
        val latHave = (mercator(view.north) - mercator(view.south)).coerceAtLeast(1e-9)
        zoom + ln(minOf(lonHave / lonNeed, latHave / latNeed)) / ln(2.0)
    } else {
        ln(360.0 / lonNeed) / ln(2.0) - 1.0
    }
    return CameraJump(centreLat, centreLon, fitted.coerceIn(FIT_ZOOM_MIN, FIT_ZOOM_MAX), TrackBox(south, north, west, east))
}
