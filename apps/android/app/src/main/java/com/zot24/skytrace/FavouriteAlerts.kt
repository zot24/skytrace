package com.zot24.skytrace

import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

/** An event older than this when a check finds it is not announced: the check was held back too long for it to be news. */
const val ALERT_MAX_AGE_MS = 3 * 3_600_000L

/** Starred aircraft checked per run, so a long list cannot turn a check into a burst of requests. */
const val ALERT_FAVOURITES = 20

/**
 * What the last check saw of one starred aircraft: its newest flight and how that stood. Both are null for an
 * aircraft the backend had no flight for. An aircraft that was never checked has no memory at all, which is how
 * the first check knows to say nothing.
 */
data class AlertMemory(val legId: String?, val status: LegStatus?)

sealed interface AlertEvent {
    val leg: FlightLeg

    data class TookOff(override val leg: FlightLeg) : AlertEvent

    data class Landed(override val leg: FlightLeg) : AlertEvent
}

/** Alerts run only when switched on, with something starred, against a server that keeps flights. */
fun alertsWanted(enabled: Boolean, favourites: Set<String>, base: String): Boolean =
    enabled && favourites.isNotEmpty() && feedName(base) == "skytrace"

/** What a background run does. */
enum class AlertRun {
    /** Alerts are not wanted: stop scheduling the work. */
    STOP,

    /** Wanted, but Android would show nothing: ask the backend nothing and keep what was remembered. */
    WAIT,
    CHECK,
}

/**
 * A run that could not show a notification makes no requests. It would also use up the events: a take-off seen
 * while notifications are blocked would be remembered and never announced. The work stays scheduled, so alerts
 * come back when notifications are allowed again without the app being opened.
 */
fun alertRun(wanted: Boolean, canNotify: Boolean): AlertRun = when {
    !wanted -> AlertRun.STOP
    !canNotify -> AlertRun.WAIT
    else -> AlertRun.CHECK
}

/**
 * What happened to one aircraft between two checks. [legs] are its flights now, newest first, and [before] is
 * what the last check remembered.
 *
 * - The first check of an aircraft announces nothing. It has nothing to compare with, and a flight that began
 *   hours ago is not news.
 * - A flight that was not there before and is in the air: it took off.
 * - A flight that was not there before and has already landed: it took off and landed between the checks. One
 *   event, the landing.
 * - The same flight, not landed before and landed now: it landed. That includes a flight lost from coverage and
 *   later heard on the ground.
 * - The same flight going from lost back to in the air is the same flight heard again, and one going from landed
 *   to in the air is a touch-and-go. Neither is announced, nor is losing contact.
 * - Anything older than [ALERT_MAX_AGE_MS] is dropped.
 */
fun alertEvents(before: AlertMemory?, legs: List<FlightLeg>, nowMs: Long): List<AlertEvent> {
    if (before == null) return emptyList()
    val newest = legs.firstOrNull() ?: return emptyList()
    val event: AlertEvent = when {
        newest.id != before.legId -> when (newest.status) {
            LegStatus.AIRBORNE -> AlertEvent.TookOff(newest)
            LegStatus.LANDED -> AlertEvent.Landed(newest)
            LegStatus.LOST -> null
        }
        newest.status == LegStatus.LANDED && before.status != LegStatus.LANDED -> AlertEvent.Landed(newest)
        else -> null
    } ?: return emptyList()
    val at = when (event) {
        is AlertEvent.TookOff -> newest.startMs
        is AlertEvent.Landed -> newest.endMs
    }
    return if (nowMs - at > ALERT_MAX_AGE_MS) emptyList() else listOf(event)
}

/** What to remember of [legs] for the next check. */
fun alertMemory(legs: List<FlightLeg>): AlertMemory = legs.firstOrNull().let { AlertMemory(it?.id, it?.status) }

data class AlertStep(val events: List<AlertEvent>, val memory: Map<String, AlertMemory>)

/**
 * One whole check. [replies] holds each asked aircraft's flights, or null where the request failed or the backend
 * has no such route: that aircraft keeps what was remembered and announces nothing, so an outage is not taken for
 * a landing. An aircraft that is no longer starred is forgotten.
 */
fun alertStep(favourites: Set<String>, before: Map<String, AlertMemory>, replies: Map<String, List<FlightLeg>?>, nowMs: Long): AlertStep {
    val events = ArrayList<AlertEvent>()
    val memory = LinkedHashMap<String, AlertMemory>()
    for (hex in favourites.sorted()) {
        val legs = replies[hex]
        if (legs == null) {
            before[hex]?.let { memory[hex] = it }
            continue
        }
        events.addAll(alertEvents(before[hex], legs, nowMs))
        memory[hex] = alertMemory(legs)
    }
    return AlertStep(events, memory)
}

/** One aircraft per line: address, flight id, status. Tabs and line breaks cannot occur in any of them. */
fun encodeAlertMemory(memory: Map<String, AlertMemory>): String =
    memory.entries.joinToString("\n") { (hex, seen) -> "$hex\t${seen.legId.orEmpty()}\t${seen.status?.name.orEmpty()}" }

fun decodeAlertMemory(raw: String?): Map<String, AlertMemory> {
    val out = LinkedHashMap<String, AlertMemory>()
    for (line in raw.orEmpty().lines()) {
        val parts = line.split('\t')
        if (parts.size != 3 || parts[0].isBlank()) continue
        val status = LegStatus.entries.firstOrNull { it.name == parts[2] }
        val id = parts[1].ifBlank { null }
        // A flight without a status, or a status without a flight, is a damaged line: forget it and start over.
        if ((id == null) != (status == null)) continue
        out[parts[0]] = AlertMemory(id, status)
    }
    return out
}

data class AlertText(val title: String, val body: String)

/**
 * The notification for [event]. [place] names an airport, such as "Barcelona (BCN)". A moment the backend did not
 * hear is said to be unheard, not given a time it does not have.
 */
fun alertText(event: AlertEvent, zone: TimeZone = TimeZone.getDefault(), place: (LegAirport) -> String = { it.code }): AlertText {
    val leg = event.leg
    val clock = SimpleDateFormat("HH:mm", Locale.US).apply { timeZone = zone }
    fun at(ms: Long) = clock.format(Date(ms))
    val name = when {
        leg.callsign.isNotBlank() && leg.reg.isNotBlank() && !leg.callsign.equals(leg.reg, ignoreCase = true) -> "${leg.callsign} (${leg.reg})"
        leg.callsign.isNotBlank() -> leg.callsign
        leg.reg.isNotBlank() -> leg.reg
        else -> leg.hex.uppercase(Locale.US)
    }
    val takeoff = leg.takeoffMs
    val landed = leg.landedMs
    return when (event) {
        is AlertEvent.TookOff -> if (takeoff != null) {
            AlertText("$name took off", (leg.origin?.let { "From ${place(it)} at " } ?: "At ") + at(takeoff))
        } else {
            AlertText("$name is in the air", "First heard at ${at(leg.firstSeenMs)}" + (leg.origin?.let { ", leaving ${place(it)}" } ?: "") + ". The take-off itself was not heard.")
        }
        is AlertEvent.Landed -> if (landed != null) {
            val flew = if (takeoff != null) " · flew ${span(landed - takeoff)}" else ""
            AlertText("$name landed", (leg.destination?.let { "At ${place(it)} at " } ?: "At ") + at(landed) + (leg.origin?.let { " from ${place(it)}" } ?: "") + flew)
        } else {
            AlertText("$name is on the ground", (leg.destination?.let { "At ${place(it)}. " } ?: "") + "The landing itself was not heard; last heard in the air at ${at(leg.lastSeenMs)}.")
        }
    }
}
