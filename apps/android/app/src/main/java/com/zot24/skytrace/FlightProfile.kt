package com.zot24.skytrace

import java.text.NumberFormat
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.log10
import kotlin.math.pow

/** A value axis from zero to [max], with a grid line at each of [ticks]. */
data class Axis(val max: Double, val ticks: List<Double>)

/** A clock time on the chart's time axis, [x] from 0 at the first point to 1 at the last. */
data class TimeTick(val x: Float, val label: String)

/** One point of the chart. [x] is its share of the flight's time so far. */
data class ProfileSample(val x: Float, val tMs: Long, val altFt: Double, val gsKt: Double)

/**
 * The selected flight's altitude and ground speed over time, ready to draw. The two measures get a chart each
 * on one shared time axis. [runs] break where the backend heard nothing for over [TRACE_GAP_MS], as the map's trail does.
 */
data class FlightProfile(
    val runs: List<List<ProfileSample>>,
    val altAxis: Axis,
    val speedAxis: Axis,
    val startMs: Long,
    val endMs: Long,
    val timeTicks: List<TimeTick>,
)

/** The most points drawn. A day of fixes is thinned to this, which is still more than a phone is wide in dp. */
const val PROFILE_SAMPLES = 240

/** Never a flatter scale than these, so a short hop or a taxi does not fill the chart with noise. */
private const val MIN_ALT_AXIS_FT = 2_000.0
private const val MIN_SPEED_AXIS_KT = 100.0

/**
 * The smallest round axis that holds [dataMax]: steps of 1, 2 or 5 times a power of ten, at most [maxSteps] of them.
 * Never below [floorMax]. A value that is not a number counts as zero.
 */
fun niceAxis(dataMax: Double, floorMax: Double, maxSteps: Int = 4): Axis {
    val top = maxOf(if (dataMax.isFinite()) dataMax else 0.0, floorMax, 1e-9)
    val rough = top / maxSteps
    val power = 10.0.pow(floor(log10(rough)))
    val step = listOf(1.0, 2.0, 5.0, 10.0).map { it * power }.first { it >= rough * (1 - 1e-9) }
    val count = ceil(top / step - 1e-9).toInt().coerceAtLeast(1)
    return Axis(step * count, (0..count).map { it * step })
}

/** "0", "500", "10k", "2.5k": short enough for a chart's gutter. */
fun axisLabel(value: Double): String {
    if (abs(value) < 1_000.0) return value.toLong().toString()
    val thousands = value / 1_000.0
    return if (thousands == floor(thousands)) "${thousands.toLong()}k" else "%.1fk".format(Locale.US, thousands)
}

private val TIME_STEPS_MIN = longArrayOf(1, 2, 5, 10, 15, 30, 60, 120, 180, 360, 720)

/**
 * Round clock times between [startMs] and [endMs] in [zone]: the finest step that gives at most [maxTicks].
 * A time closer than [edge] of the span to either end is left out, so its label stays inside the chart.
 */
fun timeTicks(startMs: Long, endMs: Long, zone: TimeZone, maxTicks: Int = 4, edge: Float = 0.08f): List<TimeTick> {
    val span = endMs - startMs
    if (span <= 0L) return emptyList()
    val clock = SimpleDateFormat("HH:mm", Locale.US).apply { timeZone = zone }
    for (minutes in TIME_STEPS_MIN) {
        val step = minutes * 60_000L
        // Round in local time, so a zone half an hour off UTC still gets ticks on its own round hours.
        val offset = zone.getOffset(startMs).toLong()
        var t = Math.floorDiv(startMs + offset + step - 1, step) * step - offset
        val ticks = ArrayList<TimeTick>()
        while (t <= endMs) {
            val x = (t - startMs).toFloat() / span.toFloat()
            if (x >= edge && x <= 1f - edge) ticks.add(TimeTick(x, clock.format(Date(t))))
            t += step
        }
        if (ticks.size <= maxTicks) return ticks
    }
    return emptyList()
}

/**
 * Null when [points] hold less than two moments, which is nothing to draw. [points] are one flight, oldest first,
 * as [currentFlight] gives them.
 */
fun flightProfile(points: List<TimedPoint>, zone: TimeZone = TimeZone.getDefault(), maxSamples: Int = PROFILE_SAMPLES): FlightProfile? {
    if (points.size < 2) return null
    val start = points.first().tMs
    val end = points.last().tMs
    val span = end - start
    if (span <= 0L) return null
    val stride = ceil(points.size.toDouble() / maxSamples).toInt().coerceAtLeast(1)
    val runs = splitAtGaps(points).runs.map { run ->
        // The last point of a run always stays: it is where the line stops before a silence, or the aircraft now.
        run.filterIndexed { i, _ -> i % stride == 0 || i == run.lastIndex }.map { point ->
            ProfileSample((point.tMs - start).toFloat() / span.toFloat(), point.tMs, point.altFt.coerceAtLeast(0.0), point.gsKt.coerceAtLeast(0.0))
        }
    }
    return FlightProfile(
        runs = runs,
        altAxis = niceAxis(points.maxOf { it.altFt }, MIN_ALT_AXIS_FT),
        speedAxis = niceAxis(points.maxOf { it.gsKt }, MIN_SPEED_AXIS_KT),
        startMs = start,
        endMs = end,
        timeTicks = timeTicks(start, end, zone),
    )
}

/** The drawn point nearest [x] in time, for the readout under a finger. Null for an empty profile. */
fun sampleAt(profile: FlightProfile, x: Float): ProfileSample? =
    profile.runs.asSequence().flatten().minByOrNull { abs(it.x - x) }

/** "14:32 · 34,000 ft · 452 kt", the readout for one point. */
fun profileReadout(sample: ProfileSample, zone: TimeZone = TimeZone.getDefault()): String {
    val clock = SimpleDateFormat("HH:mm", Locale.US).apply { timeZone = zone }
    val numbers = NumberFormat.getIntegerInstance(Locale.US)
    return "${clock.format(Date(sample.tMs))} · ${numbers.format(sample.altFt.toLong())} ft · ${numbers.format(sample.gsKt.toLong())} kt"
}

/** Where [value] sits between the bottom (0) and the top (1) of [axis]. */
fun axisShare(axis: Axis, value: Double): Float = (value / axis.max).coerceIn(0.0, 1.0).toFloat()
