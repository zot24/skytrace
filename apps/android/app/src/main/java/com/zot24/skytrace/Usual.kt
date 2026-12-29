package com.zot24.skytrace

import org.json.JSONArray
import org.json.JSONObject
import java.text.NumberFormat
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import kotlin.math.abs

/** On how many of so many days something was seen. */
data class DaysSeen(val seen: Int, val of: Int)

/**
 * A flight number that usually leaves or arrives about now, by the days before, and was not heard leaving. The
 * backend learned it from the flights it heard. It has no schedule, and the words here never say it has.
 */
data class UsualRow(
    val callsign: String,
    val origin: LegAirport,
    /** Null when its flights went to more than one place. */
    val destination: LegAirport?,
    /** The usual time today, Unix ms: of the take-off among the departures, of the landing among the arrivals. */
    val usualMs: Long,
    /** The usual take-off. */
    val leavesMs: Long,
    /** It usually leaves within this many minutes of that. */
    val windowMin: Int,
    /** Its usual time and window are over, and nobody heard it leave. */
    val late: Boolean,
    /** On how many of the last days it left around that time. */
    val seen: Int,
    val of: Int,
    /** The same for this day of the week, when it keeps to some days of the week. */
    val weekday: DaysSeen?,
)

/** What usually leaves an airport and arrives there within [aheadMs]. In none of a board's other lists and counts. */
data class Usual(
    val aheadMs: Long,
    val departures: List<UsualRow>,
    val arrivals: List<UsualRow>,
    val departureCount: Int,
    val arrivalCount: Int,
    /** False when the flights that leave here, or leave for here, are not heard well enough to tell that one has not left. */
    val departuresHeard: Boolean,
    val arrivalsHeard: Boolean,
)

/** How far a flight left from the time its flight number usually leaves at. [offMin] is above 0 when it left later. */
data class Habit(val usualMs: Long, val offMin: Int)

/** How the flights listed as usually leaving turned out over the last 7 days, as the backend counted them. */
data class HabitTally(val listed: Int, val inWindow: Int, val outside: Int, val unheard: Int)

/** A departure's `habit`. Null when it is missing: the flight number keeps to no time, or the backend is older. */
fun parseHabit(o: JSONObject?): Habit? {
    if (o == null || o.isNull("usual_ms") || o.isNull("off_min")) return null
    return Habit(o.optLong("usual_ms"), o.optInt("off_min"))
}

/** A board's `usual`. Null when it is missing, as from an older backend. */
fun parseUsual(o: JSONObject?): Usual? {
    val departures = o?.optJSONArray("departures") ?: return null
    val arrivals = o.optJSONArray("arrivals") ?: return null
    fun rows(list: JSONArray): List<UsualRow> = (0 until list.length()).mapNotNull { i -> parseUsualRow(list.optJSONObject(i)) }
    val leaving = rows(departures)
    val landing = rows(arrivals)
    val counts = o.optJSONObject("counts")
    return Usual(
        aheadMs = o.optLong("ahead_ms", 4 * 3_600_000L),
        departures = leaving,
        arrivals = landing,
        departureCount = counts?.optInt("departures", leaving.size) ?: leaving.size,
        arrivalCount = counts?.optInt("arrivals", landing.size) ?: landing.size,
        departuresHeard = o.optBoolean("departures_heard", true),
        arrivalsHeard = o.optBoolean("arrivals_heard", true),
    )
}

private fun parseUsualRow(o: JSONObject?): UsualRow? {
    if (o == null || o.isNull("usual_ms")) return null
    val callsign = if (o.isNull("callsign")) "" else cleanCallsign(o.optString("callsign"))
    val origin = parseLegAirport(o.optJSONObject("origin")) ?: return null
    if (callsign.isEmpty()) return null
    val usual = o.optLong("usual_ms")
    return UsualRow(
        callsign = callsign,
        origin = origin,
        destination = parseLegAirport(o.optJSONObject("destination")),
        usualMs = usual,
        leavesMs = if (o.isNull("usual_departure_ms")) usual else o.optLong("usual_departure_ms"),
        windowMin = o.optInt("window_min", 60),
        late = o.optString("state") == "late",
        seen = o.optInt("seen", 0),
        of = o.optInt("of", 0),
        weekday = o.optJSONObject("weekday")?.let { DaysSeen(it.optInt("seen", 0), it.optInt("of", 0)) },
    )
}

private fun format(pattern: String, ms: Long, zone: TimeZone): String =
    SimpleDateFormat(pattern, Locale.US).apply { timeZone = zone }.format(Date(ms))

/** "about 08:05", on the phone's clock. */
fun usualTime(row: UsualRow, zone: TimeZone = TimeZone.getDefault()): String = "about ${format("HH:mm", row.usualMs, zone)}"

/** "seen on 4 of the last 5 days", or for a flight that keeps to some days of the week "seen on the last 2 Tuesdays". */
fun seenWords(row: UsualRow, zone: TimeZone = TimeZone.getDefault()): String {
    val week = row.weekday ?: return if (row.of == 1) "seen on the last day heard" else "seen on ${row.seen} of the last ${row.of} days"
    val day = format("EEEE", row.leavesMs, zone)
    return when {
        week.of == 1 -> "seen last $day"
        week.seen == week.of -> "seen on the last ${week.of} ${day}s"
        else -> "seen on ${week.seen} of the last ${week.of} ${day}s"
    }
}

/** The line of a row: where it usually goes or comes from, how wide its time is, and what that rests on. */
fun usualLine(row: UsualRow, arrival: Boolean, now: Long, zone: TimeZone = TimeZone.getDefault()): String = listOfNotNull(
    if (row.late) "not heard leaving${if (arrival) " ${row.origin.label}" else ""}, ${span(now - row.leavesMs)} past its usual time" else null,
    when {
        arrival -> "usually from ${row.origin.label}"
        row.destination != null -> "usually to ${row.destination.label}"
        else -> "to more than one place"
    },
    if (row.late) null else "within ${row.windowMin} min of that time",
    seenWords(row, zone),
).joinToString(" · ")

/** "left 12 min after its usual time". The usual time is known to 5 minutes, so nearer than that is at it. */
fun offWords(habit: Habit): String =
    if (abs(habit.offMin) <= 5) "left at its usual time" else "left ${span(abs(habit.offMin) * 60_000L)} ${if (habit.offMin > 0) "after" else "before"} its usual time"

/** The sentence over a list that has rows. */
fun usualNote(usual: Usual, arrivals: Boolean): String = "Learned from the flights heard on the days before, not a schedule: nothing here knows whether a flight goes today." + when {
    arrivals && !usual.arrivalsHeard -> " Flights to here are not heard well now, so one listed may be on its way already."
    !arrivals && !usual.departuresHeard -> " Take-offs are not heard well here now, so a flight listed may have left already."
    else -> ""
}

/** The sentence in place of an empty list. */
fun usualEmpty(usual: Usual, arrivals: Boolean): String {
    val what = "No flight number is known to ${if (arrivals) "arrive" else "leave"} here in the next ${usual.aheadMs / 3_600_000L} hours that was not heard yet."
    return what + if (!arrivals && !usual.departuresHeard) {
        " Take-offs are not heard well here, so little is learned of them."
    } else {
        " One is listed once it was heard around the same time on two days or more."
    }
}

/** Null before the backend counted any. */
fun habitTallyText(t: HabitTally): String? {
    if (t.listed <= 0) return null
    fun share(n: Int) = "${Math.round(n * 100.0 / t.listed)}%"
    val flights = "${NumberFormat.getIntegerInstance(Locale.US).format(t.listed)} ${if (t.listed == 1) "flight" else "flights"}"
    return "${share(t.inWindow)} of $flights listed as usually leaving in the last 7 days left within the time given. ${share(t.outside)} left outside it and ${share(t.unheard)} were not heard leaving."
}
