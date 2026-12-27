package com.zot24.skytrace

import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

/** How often the open aircraft's flights are asked for again. */
const val FLIGHTS_POLL_MS = 60_000L

/** Flights asked for, and listed at most, under "Recent flights". */
const val FLIGHT_ROWS = 6

/** One end of a flight as a Skytrace backend observed it. [icao] is the key of the app's own airport table. */
data class LegAirport(val icao: String, val iata: String?, val lat: Double, val lon: Double) {
    /** The code a person reads: IATA when the airport has one. */
    val code: String get() = iata ?: icao
}

/** What a prediction rests on: flights this backend heard under the callsign, or the route VRS standing data publishes for it. */
enum class PredictedSource { LEARNED, STANDING }

/**
 * Where a Skytrace backend expects a flight in the air to land. It is a prediction from past flights or from a
 * published route, never an observation, and the app words it so. [confidence] is 0.5 to 1 for a learned route and
 * null for a published one, which nothing measures. [observations] counts the flights heard on the route in 30 days.
 * [remainingKm] is the great circle from the flight's last fix, and [etaMs] the expected landing, when there is one.
 */
data class Predicted(
    val destination: LegAirport,
    val source: PredictedSource,
    val confidence: Double?,
    val observations: Int,
    val remainingKm: Double,
    val etaMs: Long?,
)

/** `lost`: not heard for 30 minutes and not seen to land. */
enum class LegStatus { AIRBORNE, LANDED, LOST }

/**
 * One flight, from leaving the ground or the first fix in the air to being on the ground again or lost, as a
 * Skytrace backend observed it. It has no schedule: [destination] is known only once the flight has landed.
 * [takeoffMs] and [landedMs] are null when that moment was not heard. Times are the server's Unix ms.
 */
data class FlightLeg(
    val id: String,
    val hex: String,
    val callsign: String,
    val reg: String,
    val type: String,
    val status: LegStatus,
    val firstSeenMs: Long,
    val takeoffMs: Long?,
    val landedMs: Long?,
    val lastSeenMs: Long,
    val origin: LegAirport?,
    val destination: LegAirport?,
    val maxAltFt: Int?,
    val distanceKm: Double,
    /** Where it is expected to land, only while it is in the air and the backend predicts it. Never an observation. */
    val predicted: Predicted? = null,
    /**
     * Empty for a flight the backend heard itself. Otherwise where the backend read it from, such as
     * "adsb.lol archive": a flight from before the backend began to record. The app lists those apart.
     */
    val source: String = "",
) {
    /** True for a flight the backend did not hear itself. */
    val archived: Boolean get() = source.isNotEmpty()

    /** The take-off when it was heard, or else the first fix in the air. */
    val startMs: Long get() = takeoffMs ?: firstSeenMs

    /** The landing when it was heard, or else the last fix. */
    val endMs: Long get() = landedMs ?: lastSeenMs
}

private fun text(o: JSONObject, key: String): String = if (o.isNull(key)) "" else o.optString(key).trim()

private fun time(o: JSONObject, key: String): Long? = if (o.isNull(key)) null else o.optLong(key, 0L).takeIf { it > 0L }

private fun parseLegAirport(o: JSONObject?): LegAirport? {
    if (o == null) return null
    val icao = text(o, "icao").uppercase(Locale.US)
    val lat = o.optDouble("lat")
    val lon = o.optDouble("lon")
    if (icao.isEmpty() || !lat.isFinite() || !lon.isFinite()) return null
    return LegAirport(icao, text(o, "iata").uppercase(Locale.US).ifBlank { null }, lat, lon)
}

/** Null when the key is missing, as from an older backend, or is not a prediction this app has words for. */
fun parsePredicted(o: JSONObject?): Predicted? {
    if (o == null) return null
    val destination = parseLegAirport(o.optJSONObject("destination")) ?: return null
    val source = when (text(o, "source")) {
        "learned" -> PredictedSource.LEARNED
        "standing" -> PredictedSource.STANDING
        else -> return null
    }
    val remaining = o.optDouble("distance_remaining_km").takeIf { it.isFinite() && it >= 0.0 } ?: return null
    return Predicted(
        destination = destination,
        source = source,
        confidence = if (source == PredictedSource.LEARNED && !o.isNull("confidence")) o.optDouble("confidence").takeIf { it.isFinite() } else null,
        observations = o.optInt("observations", 0),
        remainingKm = remaining,
        etaMs = time(o, "eta_ms"),
    )
}

/** "86%", or what stands in for it: a published route has no measured confidence, and the app invents none. */
fun confidenceLabel(predicted: Predicted): String = when {
    predicted.source == PredictedSource.STANDING -> "published route"
    predicted.confidence != null -> "%d%%".format(Locale.US, Math.round(predicted.confidence * 100))
    else -> "usual route"
}

/** Null for an object that is not a leg. */
fun parseLeg(o: JSONObject?): FlightLeg? {
    if (o == null) return null
    val id = text(o, "id")
    val hex = text(o, "icao").lowercase(Locale.US)
    val firstSeen = time(o, "first_seen_ms") ?: return null
    if (id.isEmpty() || hex.isEmpty()) return null
    val status = when (text(o, "status")) {
        "airborne" -> LegStatus.AIRBORNE
        "landed" -> LegStatus.LANDED
        "lost" -> LegStatus.LOST
        else -> return null
    }
    return FlightLeg(
        id = id,
        hex = hex,
        callsign = cleanCallsign(text(o, "callsign")),
        reg = text(o, "reg"),
        type = text(o, "type"),
        status = status,
        firstSeenMs = firstSeen,
        takeoffMs = time(o, "takeoff_ms"),
        landedMs = time(o, "landed_ms"),
        lastSeenMs = time(o, "last_seen_ms") ?: firstSeen,
        origin = parseLegAirport(o.optJSONObject("origin")),
        destination = parseLegAirport(o.optJSONObject("destination")),
        maxAltFt = if (o.isNull("max_alt_ft")) null else o.optInt("max_alt_ft"),
        distanceKm = o.optDouble("distance_km", 0.0).takeIf { it.isFinite() } ?: 0.0,
        // Only a flight in the air has somewhere it is expected: a landed one has where it landed.
        predicted = if (status == LegStatus.AIRBORNE) parsePredicted(o.optJSONObject("predicted")) else null,
        source = text(o, "source"),
    )
}

/** The reply of `/v1/aircraft/{icao}/flights`, newest first. Null when the body is not one, such as an older backend's 404 page. */
fun parseFlights(json: String): List<FlightLeg>? {
    val body = try {
        JSONObject(json)
    } catch (_: Exception) {
        return null
    }
    val list = body.optJSONArray("flights") ?: return null
    return (0 until list.length()).mapNotNull { parseLeg(list.optJSONObject(it)) }
}

/** A flight with its track, from `/v1/flights/{id}`. */
data class LegTrack(val leg: FlightLeg, val points: List<TimedPoint>)

/** Null when the body is not a flight reply. Points come back oldest first, each time once. */
fun parseLegTrack(json: String): LegTrack? {
    val body = try {
        JSONObject(json)
    } catch (_: Exception) {
        return null
    }
    val leg = parseLeg(body.optJSONObject("flight")) ?: return null
    val rows = body.optJSONArray("points") ?: return null
    return LegTrack(leg, onePerTime(parsePoints(rows, body.optJSONArray("bridged")).sortedBy { it.tMs }))
}

private val FLIGHT_HEX = Regex("^[0-9a-f]{6}$")
private val FLIGHT_ID = Regex("^[0-9a-f]{6}-[0-9]{1,16}$")

/**
 * The notice adsb.lol's licence, ODbL 1.0, asks to be shown with what is made from its archive, in the words the
 * backend sends as `archive.notice`. Fixed text, like the other credits, and held to the backend's by a test.
 */
const val ARCHIVE_NOTICE = "Contains information from adsb.lol globe_history, which is made available here under the Open Database License (ODbL)."

/** What an archive flight is called in a list heading. */
const val ARCHIVE_NAME = "adsb.lol archive"

/** The flights of [legs] the backend heard itself, which everything about the aircraft as it is now is built on. */
fun heardFlights(legs: List<FlightLeg>?): List<FlightLeg>? = legs?.filterNot { it.archived }

/** The flights of [legs] from an archive, newest first, as many as a list shows. They are never mixed with the heard ones. */
fun archiveFlights(legs: List<FlightLeg>?): List<FlightLeg> = legs.orEmpty().filter { it.archived }.take(FLIGHT_ROWS)

/** `&archive=1` asks a backend for the flights of adsb.lol's archive too. One from before the archive ignores the word. */
private fun archiveWord(archive: Boolean) = if (archive) "&archive=1" else ""

/** Null for an address a backend cannot look up, such as adsb.lol's `~` non-ICAO ones. */
fun flightsUrl(base: String, hex: String, limit: Int = FLIGHT_ROWS, archive: Boolean = false): String? {
    val id = hex.trim().lowercase(Locale.US)
    if (!FLIGHT_HEX.matches(id)) return null
    return "%s/v1/aircraft/%s/flights?limit=%d%s".format(Locale.US, base.trimEnd('/'), id, limit, archiveWord(archive))
}

/** What the open aircraft's sheet asks: room for [FLIGHT_ROWS] flights heard and as many from the archive. */
fun sheetFlightsUrl(base: String, hex: String): String? = flightsUrl(base, hex, 2 * FLIGHT_ROWS, archive = true)

/** The same for the flights under a callsign. */
fun sheetCallsignFlightsUrl(base: String, callsign: String): String? = callsignFlightsUrl(base, callsign, 2 * FLIGHT_ROWS, archive = true)

private val FLIGHT_CALLSIGN = Regex("^[A-Z0-9]{2,8}$")

/**
 * `/v1/callsign/{callsign}/flights`: the legs flown under a callsign, by any aircraft, over the days the backend
 * keeps. Its reply has the same `flights` list as an aircraft's, so [parseFlights] reads it. Spaces and case are
 * forgiven, as the backend forgives them. Null for a blank callsign or one that could not be a callsign.
 */
fun callsignFlightsUrl(base: String, callsign: String, limit: Int = FLIGHT_ROWS, archive: Boolean = false): String? {
    val id = callsign.trim().uppercase(Locale.US).filter { it != ' ' }
    if (!FLIGHT_CALLSIGN.matches(id)) return null
    return "%s/v1/callsign/%s/flights?limit=%d%s".format(Locale.US, base.trimEnd('/'), id, limit, archiveWord(archive))
}

/**
 * The rows of "Past flights of …" on the sheet of [openHex]: [legs] without the flight that aircraft is on now,
 * which the sheet already shows. Null when there is nothing to list, so the heading is left out too.
 */
fun pastCallsignFlights(legs: List<FlightLeg>?, openHex: String): List<FlightLeg>? =
    legs?.filterNot { it.hex == openHex && it.status == LegStatus.AIRBORNE }?.take(FLIGHT_ROWS)?.takeIf { it.isNotEmpty() }

/** Which aircraft flew a leg, for a list that mixes several: "EI-DEO · A320". The address when nothing else is known. */
fun legAircraft(leg: FlightLeg): String =
    listOf(leg.reg, leg.type).filter { it.isNotBlank() }.joinToString(" · ").ifEmpty { leg.hex.uppercase(Locale.US) }

/** Null for anything that is not a flight id, so nothing odd is ever put in a URL. */
fun flightUrl(base: String, id: String): String? =
    if (FLIGHT_ID.matches(id)) "%s/v1/flights/%s".format(Locale.US, base.trimEnd('/'), id) else null

/**
 * The flight of [legs], newest first, that the open aircraft is on: the one in the air when it is [airborne], or,
 * on the ground, the last one flown. Null when the newest does not fit what the map shows, for example a take-off
 * the backend has not caught up with, so the caller falls back to what the phone can work out itself.
 */
fun currentLeg(legs: List<FlightLeg>?, airborne: Boolean): FlightLeg? {
    val newest = legs?.firstOrNull() ?: return null
    return newest.takeIf { (it.status == LegStatus.AIRBORNE) == airborne }
}

/** The sheet line under the route card, from the backend's flight. Times are in [zone], the phone's own by default. */
fun legLine(leg: FlightLeg, nowMs: Long, zone: TimeZone = TimeZone.getDefault()): String {
    val clock = SimpleDateFormat("HH:mm", Locale.US).apply { timeZone = zone }
    fun at(ms: Long) = clock.format(Date(ms))
    val takeoff = leg.takeoffMs
    val landed = leg.landedMs
    val began = if (takeoff != null) "Took off ${at(takeoff)}" else "First heard ${at(leg.firstSeenMs)}"
    return when {
        landed != null && takeoff != null -> "Landed ${at(landed)} · flew ${span(landed - takeoff)}"
        landed != null -> "Landed ${at(landed)}"
        leg.status == LegStatus.LANDED -> "$began · landing not seen"
        leg.status == LegStatus.LOST -> "$began · last heard ${at(leg.lastSeenMs)}"
        takeoff != null -> "$began · flying ${span(nowMs - takeoff)}"
        else -> "$began · ${span(nowMs - leg.firstSeenMs)} ago"
    }
}

/** One row of "Recent flights". */
data class LegSummary(val date: String, val route: String, val duration: String, val status: String)

/**
 * A flight in a few words: when it began, between which airports, for how long, and how it ended. An end that was
 * not observed is a "?", and a duration with an unheard take-off or landing says it counts only what was heard.
 */
fun legSummary(leg: FlightLeg, nowMs: Long, zone: TimeZone = TimeZone.getDefault()): LegSummary {
    val day = SimpleDateFormat("yyyyMMdd", Locale.US).apply { timeZone = zone }
    val clock = SimpleDateFormat("HH:mm", Locale.US).apply { timeZone = zone }
    val start = leg.startMs
    val date = when (day.format(Date(start))) {
        day.format(Date(nowMs)) -> "Today ${clock.format(Date(start))}"
        day.format(Date(nowMs - 24 * 3_600_000L)) -> "Yesterday ${clock.format(Date(start))}"
        else -> SimpleDateFormat("EEE d MMM HH:mm", Locale.US).apply { timeZone = zone }.format(Date(start))
    }
    val flying = leg.status == LegStatus.AIRBORNE
    val length = span((if (flying) nowMs else leg.endMs) - start)
    val whole = leg.takeoffMs != null && (flying || leg.landedMs != null)
    val duration = when {
        flying && whole -> "$length so far"
        whole -> length
        else -> "heard for $length"
    }
    val status = when (leg.status) {
        // The route keeps its "?": where it is expected is said beside it, as expected.
        LegStatus.AIRBORNE -> leg.predicted?.let { "In the air, expected ${it.destination.code}" } ?: "In the air"
        LegStatus.LANDED -> if (leg.landedMs != null) "Landed" else "Landed, not seen"
        LegStatus.LOST -> "Lost contact"
    }
    return LegSummary(date, "${leg.origin?.code ?: "?"} → ${leg.destination?.code ?: "?"}", duration, status)
}
