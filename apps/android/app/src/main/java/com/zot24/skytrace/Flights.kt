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

/** How many flights "Show earlier flights" adds to a list. */
const val EARLIER_ROWS = 12

/**
 * One end of a flight as a Skytrace backend observed it. [icao] is the key of the app's own airport table.
 * A heliport or small airfield is not in that table: the backend then sends its [name] and its [kind], `heliport`
 * or `airfield`. Both are blank for an airport of a leg and from an older backend. Where an aircraft is parked,
 * [kind] can also be `airport`, with no name.
 */
data class LegAirport(
    val icao: String,
    val iata: String?,
    val lat: Double,
    val lon: Double,
    val name: String = "",
    val kind: String = "",
) {
    /** The code a person reads: IATA when the airport has one. */
    val code: String get() = iata ?: icao

    /** What a line of text calls it: the backend's name for a heliport or airfield, else [code]. */
    val label: String get() = name.ifBlank { code }
}

/** What a prediction rests on: flights this backend heard under the callsign, or the route VRS standing data publishes for it. */
enum class PredictedSource { LEARNED, STANDING }

/**
 * Where a Skytrace backend expects a flight in the air to land. It is a prediction from past flights or from a
 * published route, never an observation, and the app words it so. [confidence] is 0.5 to 1 for a learned route and
 * null for a published one, which nothing measures. [observations] counts the flights heard on the route since the first.
 * [few] is the backend's word that a learned route was flown too few times for a percentage: the app then says how
 * often it was flown. It is false from a backend that does not say.
 * [remainingKm] is the great circle from the flight's last fix, and [etaMs] the expected landing, when there is one.
 */
data class Predicted(
    val destination: LegAirport,
    val source: PredictedSource,
    val confidence: Double?,
    val observations: Int,
    val remainingKm: Double,
    val etaMs: Long?,
    val few: Boolean = false,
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
     * "adsb.lol archive": a flight from before the backend began to record. Its row in a list says so.
     */
    val source: String = "",
    /** How the landing is known, as the backend says it. Null for a leg that has not landed, and from an older backend. */
    val landing: Landing? = null,
    /** What an [Landing.INFERRED] landing rests on. Null otherwise. */
    val landingBasis: LandingBasis? = null,
    /** How far it left from its flight number's usual time. Only on a board's departures, and only when there is a usual time to compare with. */
    val habit: Habit? = null,
) {
    /** True when nobody heard the aircraft on the ground where the backend says it landed. */
    val landingInferred: Boolean get() = landing == Landing.INFERRED

    /** True for a flight the backend did not hear itself. */
    val archived: Boolean get() = source.isNotEmpty()

    /** The take-off when it was heard, or else the first fix in the air. */
    val startMs: Long get() = takeoffMs ?: firstSeenMs

    /** The landing when it was heard, or else the last fix. */
    val endMs: Long get() = landedMs ?: lastSeenMs
}

/** How a leg's landing is known. */
enum class Landing {
    /** A feed heard the touchdown. */
    OBSERVED,
    /** The aircraft was heard on that airport's ground afterwards. */
    FOUND,
    /** Nobody heard it on the ground: the backend worked the landing out. See [LandingBasis]. */
    INFERRED,
}

/** What the backend inferred a landing from. */
enum class LandingBasis {
    /** Last heard on an approach to the airport, then not heard. */
    APPROACH,
    /** Last heard descending towards the airport it was predicted to. */
    DESCENT,
    /** Its aircraft was next heard leaving the airport. */
    DEPARTURE,
}

/** "inferred from its approach": what an inferred landing rests on, in words. [here] is false away from that airport's board. */
fun landingBasisWords(basis: LandingBasis?, here: Boolean = true): String = when (basis) {
    LandingBasis.APPROACH -> "inferred from its approach"
    LandingBasis.DESCENT -> if (here) "inferred from its descent towards here" else "inferred from its descent towards it"
    LandingBasis.DEPARTURE -> if (here) "it next left from here" else "it next left from there"
    null -> "inferred"
}

internal fun parseLandingBasis(word: String): LandingBasis? = when (word) {
    "approach" -> LandingBasis.APPROACH
    "descent" -> LandingBasis.DESCENT
    "departure" -> LandingBasis.DEPARTURE
    else -> null
}

private fun text(o: JSONObject, key: String): String = if (o.isNull(key)) "" else o.optString(key).trim()

private fun time(o: JSONObject, key: String): Long? = if (o.isNull(key)) null else o.optLong(key, 0L).takeIf { it > 0L }

/** A place a backend names: one end of a leg, or where an aircraft is parked. Null for anything else. */
fun parseLegAirport(o: JSONObject?): LegAirport? {
    if (o == null) return null
    val icao = text(o, "icao").uppercase(Locale.US)
    val lat = o.optDouble("lat")
    val lon = o.optDouble("lon")
    if (icao.isEmpty() || !lat.isFinite() || !lon.isFinite()) return null
    return LegAirport(icao, text(o, "iata").uppercase(Locale.US).ifBlank { null }, lat, lon, text(o, "name"), text(o, "kind").lowercase(Locale.US))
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
        few = source == PredictedSource.LEARNED && o.optBoolean("few_observations", false),
    )
}

/** "flown once before", "flown 3 times before": what is said of a route the backend marks as flown [Predicted.few] times. */
fun flownBefore(predicted: Predicted): String =
    if (predicted.observations == 1) "flown once before" else "flown %d times before".format(Locale.US, predicted.observations)

/**
 * "86%", or what stands in for it: a published route has no measured confidence, and the app invents none, and a
 * route flown a few times is said as that, not as a percentage.
 */
fun confidenceLabel(predicted: Predicted): String = when {
    predicted.source == PredictedSource.STANDING -> "published route"
    predicted.few -> flownBefore(predicted)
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
        landing = when (text(o, "landing")) {
            "observed" -> Landing.OBSERVED
            "found" -> Landing.FOUND
            "inferred" -> Landing.INFERRED
            else -> null
        },
        landingBasis = if (text(o, "landing") == "inferred") parseLandingBasis(text(o, "landing_basis")) else null,
        habit = parseHabit(o.optJSONObject("habit")),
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

/**
 * One page of a flight list, newest first. [nextBeforeMs] is what to send as `before_ms` for the flights before
 * these: null when these are the last, and from a backend older than the pages, which then offers no way on.
 */
data class FlightPage(val legs: List<FlightLeg>, val nextBeforeMs: Long?)

/** [parseFlights] with the reply's `next_before_ms`. */
fun parseFlightPage(json: String): FlightPage? {
    val legs = parseFlights(json) ?: return null
    val next = JSONObject(json).optLong("next_before_ms", 0L)
    return FlightPage(legs, next.takeIf { it > 0 })
}

/**
 * [newer] with the flights of [older] after them that began before the last of [newer] and are not among them.
 * A page of earlier flights joins a list this way, and so do the earlier pages already shown when the first page
 * is asked again. A backend that does not know `before_ms` sends the first page once more, and nothing is added.
 */
fun joinFlights(newer: List<FlightLeg>, older: List<FlightLeg>): List<FlightLeg> {
    val last = newer.lastOrNull()
    val have = newer.mapTo(HashSet()) { it.id }
    return newer + older.filter { it.id !in have && (last == null || it.firstSeenMs < last.firstSeenMs) }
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

/** What marks an archive flight in a list, as the backend names it in `source`. */
const val ARCHIVE_NAME = "adsb.lol archive"

/** What the replay of an archive flight says under its summary: that Skytrace did not hear it, and the licence's notice. */
const val ARCHIVE_REPLAY_NOTE = "From the $ARCHIVE_NAME: Skytrace did not hear this flight. $ARCHIVE_NOTICE"

/**
 * What a flight opened on its own says about a landing nobody heard: "Last seen landing at LPA, not heard on the
 * ground", then what the backend inferred the landing from. Null for any other flight.
 */
fun landingNotice(leg: FlightLeg): String? {
    if (!leg.landingInferred) return null
    val at = leg.destination?.label?.let { " at $it" }.orEmpty()
    return "Last seen landing$at, not heard on the ground. " + when (leg.landingBasis) {
        LandingBasis.APPROACH -> "The landing is inferred from its approach."
        LandingBasis.DESCENT -> "The landing is inferred from its descent towards there."
        LandingBasis.DEPARTURE -> "The landing is inferred: the aircraft was next heard leaving there."
        null -> "The landing is inferred."
    }
}

/**
 * The line under an aircraft that search finds only by its last flight, because nobody hears it and it is parked
 * nowhere the backend knows: its type, registration and route, then how that flight ended and how long ago.
 */
fun lastFlightLine(leg: FlightLeg, nowMs: Long): String {
    val ago = "${span(nowMs - leg.endMs)} ago"
    val at = leg.destination?.label?.let { " at $it" }.orEmpty()
    val ended = when {
        leg.landingInferred -> "last seen landing$at $ago, not heard on the ground"
        leg.status == LegStatus.LANDED -> "landed$at $ago"
        leg.status == LegStatus.LOST -> "lost contact $ago"
        else -> "last heard $ago"
    }
    val reg = leg.reg.takeIf { it.isNotBlank() && !it.equals(leg.callsign, ignoreCase = true) }
    val route = "${leg.origin?.label ?: "?"} → ${leg.destination?.label ?: "?"}"
    return (listOfNotNull(leg.type.ifBlank { null }, reg, route) + ended).joinToString(" · ")
}

/** The search row of an aircraft found only by [leg], its last flight. See [lastFlightLine]. */
fun lastFlightHit(leg: FlightLeg, nowMs: Long): AircraftHit.LastFlight =
    AircraftHit.LastFlight(leg, leg.callsign.ifBlank { leg.reg.ifBlank { leg.hex.uppercase(Locale.US) } }, lastFlightLine(leg, nowMs))

/** The search row of an aircraft the backend lists as last seen landing somewhere unheard. See [landedLine]. */
fun landedHit(craft: InferredCraft, nowMs: Long): AircraftHit.Landed =
    AircraftHit.Landed(craft, craft.callsign.ifBlank { craft.reg.ifBlank { craft.hex.uppercase(Locale.US) } }, landedLine(craft, nowMs))

/**
 * The address a search may be for, when the backend's search found no aircraft under it: six hex digits. The
 * aircraft's flights are then asked for, since one that is lost, or that an older backend has as landed unheard, is
 * in no list of aircraft. Null otherwise.
 */
fun hexForLastFlight(query: String, reply: SearchReply): String? {
    if (reply.results.isNotEmpty() || reply.estimated.isNotEmpty() || reply.inferred.isNotEmpty()) return null
    val compact = compactQuery(query).lowercase(Locale.US)
    return compact.takeIf { FLIGHT_HEX.matches(it) }
}

/** What a list says under its rows when one of them is from the archive. */
const val ARCHIVE_CAPTION = "Flights marked $ARCHIVE_NAME were not heard by Skytrace. $ARCHIVE_NOTICE"

/** The flights of [legs] the backend heard itself, which everything about the aircraft as it is now is built on. */
fun heardFlights(legs: List<FlightLeg>?): List<FlightLeg>? = legs?.filterNot { it.archived }

/**
 * `&archive=1` asks a backend for the flights of adsb.lol's archive too, and `&before_ms=` for the page of
 * flights that began before a time. A backend from before either ignores the word.
 */
private fun pageWords(archive: Boolean, beforeMs: Long?) =
    (if (archive) "&archive=1" else "") + (beforeMs?.let { "&before_ms=$it" } ?: "")

/** Null for an address a backend cannot look up, such as adsb.lol's `~` non-ICAO ones. */
fun flightsUrl(base: String, hex: String, limit: Int = FLIGHT_ROWS, archive: Boolean = false, beforeMs: Long? = null): String? {
    val id = hex.trim().lowercase(Locale.US)
    if (!FLIGHT_HEX.matches(id)) return null
    return "%s/v1/aircraft/%s/flights?limit=%d%s".format(Locale.US, base.trimEnd('/'), id, limit, pageWords(archive, beforeMs))
}

/**
 * What the open aircraft's sheet asks: the newest [FLIGHT_ROWS] flights, the archive's among them. With
 * [beforeMs], the page of [EARLIER_ROWS] flights before those shown.
 */
fun sheetFlightsUrl(base: String, hex: String, beforeMs: Long? = null): String? =
    flightsUrl(base, hex, if (beforeMs == null) FLIGHT_ROWS else EARLIER_ROWS, archive = true, beforeMs = beforeMs)

/** The same for the flights under a callsign. */
fun sheetCallsignFlightsUrl(base: String, callsign: String, beforeMs: Long? = null): String? =
    callsignFlightsUrl(base, callsign, if (beforeMs == null) FLIGHT_ROWS else EARLIER_ROWS, archive = true, beforeMs = beforeMs)

private val FLIGHT_CALLSIGN = Regex("^[A-Z0-9]{2,8}$")

/**
 * `/v1/callsign/{callsign}/flights`: the legs flown under a callsign, by any aircraft, over the days the backend
 * keeps. Its reply has the same `flights` list as an aircraft's, so [parseFlights] reads it. Spaces and case are
 * forgiven, as the backend forgives them. Null for a blank callsign or one that could not be a callsign.
 */
fun callsignFlightsUrl(base: String, callsign: String, limit: Int = FLIGHT_ROWS, archive: Boolean = false, beforeMs: Long? = null): String? {
    val id = callsign.trim().uppercase(Locale.US).filter { it != ' ' }
    if (!FLIGHT_CALLSIGN.matches(id)) return null
    return "%s/v1/callsign/%s/flights?limit=%d%s".format(Locale.US, base.trimEnd('/'), id, limit, pageWords(archive, beforeMs))
}

/**
 * The rows of "Past flights of …" on the sheet of [openHex]: [legs] without the flight that aircraft is on now,
 * which the sheet already shows. Null when there is nothing to list, so the heading is left out too.
 */
fun pastCallsignFlights(legs: List<FlightLeg>?, openHex: String): List<FlightLeg>? =
    legs?.filterNot { it.hex == openHex && it.status == LegStatus.AIRBORNE }?.takeIf { it.isNotEmpty() }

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
fun currentLeg(legs: List<FlightLeg>?, airborne: Boolean, quiet: Boolean = false): FlightLeg? {
    val newest = legs?.firstOrNull() ?: return null
    // An aircraft nobody hears now ([quiet]), last heard in the air, whose flight the backend closed as landed
    // unheard: its last fix is in the air because nobody heard it land, and that flight is the one it is on.
    if (airborne && quiet && newest.landingInferred) return newest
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
        leg.landingInferred -> "$began · last seen landing${leg.destination?.label?.let { " at $it" }.orEmpty()}, not heard on the ground"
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
        LegStatus.AIRBORNE -> leg.predicted?.let { "In the air, expected ${it.destination.label}" } ?: "In the air"
        LegStatus.LANDED -> if (leg.landedMs != null) "Landed" else "Landed, not seen"
        LegStatus.LOST -> "Lost contact"
    }
    return LegSummary(date, "${leg.origin?.label ?: "?"} → ${leg.destination?.label ?: "?"}", duration, status)
}
