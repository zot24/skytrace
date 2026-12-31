package com.zot24.skytrace

import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import kotlin.math.roundToInt

/** How often an open airport's board is asked for again. */
const val BOARD_POLL_MS = 60_000L

/** Rows asked for in each list of a board. The sheet shows fewer, and the counts say how many there are. */
const val BOARD_ROWS = 20

/** An aircraft on the ground at an airport: parked in a stay the backend holds, or heard moving in the last minutes. */
data class GroundCraft(
    val hex: String,
    val callsign: String,
    val reg: String,
    val type: String,
    val parked: Boolean,
    /** Since when it has been parked, Unix ms. Null for one that is not. */
    val sinceMs: Long?,
    val lastSeenMs: Long,
    val gsKt: Double?,
    /** The flight that brought it here, when that ended in the last 12 hours. */
    val flight: FlightLeg?,
)

/**
 * An aircraft the backend takes to stand at an airport though no feed heard it on the ground there: its last flight
 * was closed as landed from its last fixes in the air. Never a [GroundCraft]: nothing measured it on the ground.
 */
data class InferredCraft(
    val hex: String,
    val callsign: String,
    val reg: String,
    val type: String,
    /** The ADS-B emitter category, which tells a helicopter whose type is not known. */
    val category: String,
    val basis: LandingBasis?,
    /** When it was last heard, in the air, Unix ms. */
    val sinceMs: Long,
    /** How high it was then, and how far from the airport's reference point. Null when the backend does not say. */
    val lastAltFt: Int?,
    val lastKm: Double?,
    val flight: FlightLeg?,
    /** Where it is taken to stand. Null only from a reply that does not say. */
    val airport: LegAirport? = null,
    /** The leg that came down there, for [flightUrl]. Blank when the backend does not say. */
    val flightId: String = "",
)

/**
 * An airport's board from a Skytrace backend: the flights it observed landing and leaving in the last [windowMs],
 * and the aircraft on the ground now. It has no schedule. [inbound] are the flights in the air that the backend
 * expects here, soonest first: predictions, each with its [FlightLeg.predicted], and empty from a backend that
 * predicts nothing, which [predicts] tells apart. The counts are of the whole lists, which the reply may have cut.
 */
data class AirportBoard(
    val icao: String,
    val windowMs: Long,
    val arrivals: List<FlightLeg>,
    val departures: List<FlightLeg>,
    val ground: List<GroundCraft>,
    val arrivalCount: Int,
    val departureCount: Int,
    val groundCount: Int,
    val inbound: List<FlightLeg> = emptyList(),
    val inboundCount: Int = 0,
    val predicts: Boolean = false,
    /** Aircraft taken to stand here that nobody hears on the ground, newest first. Never among [ground]. Empty from an older backend. */
    val groundInferred: List<InferredCraft> = emptyList(),
    val groundInferredCount: Int = 0,
    /** How many of [arrivalCount] are landings nobody heard. */
    val arrivalInferredCount: Int = 0,
    /** What usually leaves and arrives, by the days before. In none of the lists and counts above. Null from an older backend. */
    val usual: Usual? = null,
) {
    /** The landings a feed heard, or found the aircraft on the ground after. */
    val arrivalMeasuredCount: Int get() = (arrivalCount - arrivalInferredCount).coerceAtLeast(0)
}

/** "Arrivals 12", or "Arrivals 1 + 33 inferred": a count that keeps what was measured apart from what was inferred. */
fun countLabel(title: String, measured: Int, inferred: Int): String =
    if (inferred > 0) "$title $measured + $inferred inferred" else "$title $measured"

private fun text(o: JSONObject, key: String): String = if (o.isNull(key)) "" else o.optString(key).trim()

/** Null when the body is not a board, such as an older backend's 404 page. [icao] is the airport that was asked for. */
fun parseBoard(json: String, icao: String): AirportBoard? {
    val body = try {
        JSONObject(json)
    } catch (_: Exception) {
        return null
    }
    val counts = body.optJSONObject("counts") ?: return null
    fun legs(key: String): List<FlightLeg> =
        body.optJSONArray(key)?.let { list -> (0 until list.length()).mapNotNull { parseLeg(list.optJSONObject(it)) } }.orEmpty()
    val ground = body.optJSONArray("ground")?.let { list ->
        (0 until list.length()).mapNotNull { i ->
            val o = list.optJSONObject(i) ?: return@mapNotNull null
            val hex = text(o, "icao").lowercase(Locale.US)
            if (hex.isEmpty()) return@mapNotNull null
            GroundCraft(
                hex = hex,
                callsign = cleanCallsign(text(o, "callsign")),
                reg = text(o, "reg"),
                type = text(o, "type"),
                parked = text(o, "state") == "parked",
                sinceMs = if (o.isNull("since_ms")) null else o.optLong("since_ms", 0L).takeIf { it > 0L },
                lastSeenMs = o.optLong("last_seen_ms", 0L),
                gsKt = if (o.isNull("gs_kt")) null else o.optDouble("gs_kt").takeIf { it.isFinite() },
                flight = parseLeg(o.optJSONObject("flight")),
            )
        }
    }.orEmpty()
    val unheard = body.optJSONArray("ground_inferred")?.let { list ->
        (0 until list.length()).mapNotNull { parseInferredCraft(list.optJSONObject(it)) }
    }.orEmpty()
    val arrivals = legs("arrivals")
    val departures = legs("departures")
    // A row here with nothing that says why it is expected cannot be worded honestly, so it is left out.
    val inbound = legs("inbound").filter { it.predicted != null }
    return AirportBoard(
        icao = icao,
        windowMs = body.optLong("window_ms", 12 * 3_600_000L),
        arrivals = arrivals,
        departures = departures,
        ground = ground,
        arrivalCount = counts.optInt("arrivals", arrivals.size),
        departureCount = counts.optInt("departures", departures.size),
        groundCount = counts.optInt("ground", ground.size),
        inbound = inbound,
        inboundCount = maxOf(inbound.size, counts.optInt("inbound", 0)),
        predicts = body.optJSONArray("inbound") != null,
        groundInferred = unheard,
        groundInferredCount = maxOf(unheard.size, counts.optInt("ground_inferred", 0)),
        arrivalInferredCount = counts.optInt("arrivals_inferred", arrivals.count { it.landingInferred }),
        usual = parseUsual(body.optJSONObject("usual")),
    )
}

/** A row of a board's `ground_inferred`, or of an area reply's `inferred`. Null without an address, or when it is not marked inferred. */
internal fun parseInferredCraft(o: JSONObject?): InferredCraft? {
    if (o == null || !o.optBoolean("inferred", false)) return null
    val hex = text(o, "icao").lowercase(Locale.US)
    if (hex.isEmpty()) return null
    val last = o.optJSONObject("last_heard")
    return InferredCraft(
        hex = hex,
        callsign = cleanCallsign(text(o, "callsign")),
        reg = text(o, "reg"),
        type = text(o, "type"),
        category = text(o, "category"),
        basis = parseLandingBasis(text(o, "basis")),
        sinceMs = o.optLong("since_ms", 0L),
        lastAltFt = last?.takeIf { !it.isNull("alt_ft") }?.optInt("alt_ft"),
        lastKm = last?.optDouble("km")?.takeIf { it.isFinite() && it >= 0.0 },
        flight = parseLeg(o.optJSONObject("flight")),
        airport = parseLegAirport(o.optJSONObject("airport")),
        flightId = text(o, "flight_id"),
    )
}

/**
 * The `inferred` of a lookup by address, of a search or of an area reply, each with its row. [clockMs] is what to
 * add to the backend's times to have them on the phone's clock.
 */
internal fun parseInferredRows(body: JSONObject, clockMs: Long): List<Pair<InferredCraft, JSONObject>> {
    val list = body.optJSONArray("inferred") ?: return emptyList()
    return (0 until list.length()).mapNotNull { i ->
        val row = list.optJSONObject(i)
        parseInferredCraft(row)?.let { (if (it.sinceMs > 0L) it.copy(sinceMs = it.sinceMs + clockMs) else it) to row }
    }
}

private val BOARD_CODE = Regex("^[A-Z0-9-]{2,8}$")

/** Null for a code that is not an airport's, so nothing odd is put in a URL. */
fun boardUrl(base: String, icao: String, limit: Int = BOARD_ROWS): String? {
    val code = icao.trim().uppercase(Locale.US)
    if (!BOARD_CODE.matches(code)) return null
    return "%s/v1/airports/%s/board?limit=%d".format(Locale.US, base.trimEnd('/'), code, limit)
}

/** One line of a board: who, what type, what it did, and when. [expected] rows are predictions, not observations. */
data class BoardRow(
    val hex: String,
    val title: String,
    val type: String,
    val line: String,
    val time: String,
    val expected: Boolean = false,
    /** True for a landing nobody heard, and for an aircraft taken to stand here unheard: worded and drawn apart. */
    val inferred: Boolean = false,
    /** The outline drawn before an inferred aircraft's row: a helicopter's for a helicopter. Null for a row with no icon. */
    val kind: Silhouette? = null,
    /** The flight the row is about: the one that landed or left here, or that brought the aircraft. A tap can open it. */
    val leg: FlightLeg? = null,
)

private fun clock(zone: TimeZone) = SimpleDateFormat("HH:mm", Locale.US).apply { timeZone = zone }

private fun name(callsign: String, reg: String, hex: String): String = callsign.ifBlank { reg.ifBlank { hex.uppercase(Locale.US) } }

/** "from JFK", or that the leg began in the air: the backend names an origin only when it heard the take-off or the climb-out. */
private fun fromLine(leg: FlightLeg): String = leg.origin?.let { "from ${it.label}" } ?: "origin not heard"

/**
 * What an expected arrival rests on, after where it left: "from DUB · 94%". A leg first heard in the air has no
 * origin, and the line then says only what the expectation rests on, since "from ?" told nobody anything.
 */
private fun inboundLine(leg: FlightLeg, predicted: Predicted): String {
    val basis = confidenceLabel(predicted)
    val origin = leg.origin
    return when {
        origin != null -> "from ${origin.label} · $basis"
        basis.endsWith("%") -> "usual route · $basis"
        else -> basis
    }
}

/** A flight that landed here: where it came from, and when it touched down, or else when it was last heard in the air. */
fun arrivalRow(leg: FlightLeg, zone: TimeZone = TimeZone.getDefault()): BoardRow {
    val landed = leg.landedMs
    return BoardRow(
        hex = leg.hex,
        title = name(leg.callsign, leg.reg, leg.hex),
        type = leg.type.ifBlank { "—" },
        line = if (leg.landingInferred) "${fromLine(leg)} · landing not heard: ${landingBasisWords(leg.landingBasis)}" else fromLine(leg),
        inferred = leg.landingInferred,
        leg = leg,
        time = if (landed != null) "Landed ${clock(zone).format(Date(landed))}" else "After ${clock(zone).format(Date(leg.lastSeenMs))}",
    )
}

/**
 * A flight in the air that is expected here: where it came from, what the expectation rests on, and the expected
 * landing, or how far out it is when the backend gives no time. An expected landing whose time has passed is
 * "due now", not a time to wait for. Null for a leg that carries no prediction.
 */
fun inboundRow(leg: FlightLeg, zone: TimeZone = TimeZone.getDefault(), now: Long = System.currentTimeMillis()): BoardRow? {
    val predicted = leg.predicted ?: return null
    val eta = predicted.etaMs
    return BoardRow(
        hex = leg.hex,
        title = name(leg.callsign, leg.reg, leg.hex),
        type = leg.type.ifBlank { "—" },
        line = inboundLine(leg, predicted),
        time = when {
            eta == null -> "${predicted.remainingKm.roundToInt()} km out"
            eta < now -> "due now"
            else -> "~${clock(zone).format(Date(eta))}"
        },
        expected = true,
        leg = leg,
    )
}

/** A flight that left here: when, and what became of it. Its destination is known only once it has landed. */
fun departureRow(leg: FlightLeg, zone: TimeZone = TimeZone.getDefault()): BoardRow {
    val took = leg.takeoffMs
    return BoardRow(
        hex = leg.hex,
        title = name(leg.callsign, leg.reg, leg.hex),
        type = leg.type.ifBlank { "—" },
        line = when (leg.status) {
            LegStatus.AIRBORNE -> leg.predicted?.let { "expected ${it.destination.label} · ${confidenceLabel(it)}" } ?: "in the air"
            LegStatus.LANDED -> leg.destination?.let { "landed ${it.label}" } ?: "landed"
            LegStatus.LOST -> "lost contact"
        } + leg.habit?.let { " · ${offWords(it)}" }.orEmpty(),
        time = if (took != null) "Left ${clock(zone).format(Date(took))}" else "Heard ${clock(zone).format(Date(leg.firstSeenMs))}",
        leg = leg,
    )
}

/** An aircraft on the ground here: parked and for how long, or moving and how fast. */
fun groundRow(craft: GroundCraft, nowMs: Long): BoardRow {
    val since = craft.sinceMs
    val speed = craft.gsKt
    return BoardRow(
        hex = craft.hex,
        title = name(craft.callsign, craft.reg, craft.hex),
        type = craft.type.ifBlank { "—" },
        line = when {
            craft.parked -> listOfNotNull("parked", notHeardFor(nowMs - craft.lastSeenMs).takeIf { craft.lastSeenMs > 0L }).joinToString(" · ")
            speed != null && speed >= 2.0 -> "moving · ${speed.roundToInt()} kt"
            else -> "stopped"
        },
        time = when {
            craft.parked && since != null -> span(nowMs - since)
            else -> craft.flight?.origin?.let { "from ${it.label}" }.orEmpty()
        },
        leg = craft.flight,
    )
}

/**
 * An aircraft taken to stand here that nobody hears on the ground: where it was last heard, in the air, and how long
 * ago. "625 ft · 0.1 km out · from its approach", "45 min ago".
 */
fun inferredGroundRow(craft: InferredCraft, nowMs: Long): BoardRow {
    val heard = listOfNotNull(
        craft.lastAltFt?.let { "%,d ft".format(Locale.US, it) },
        craft.lastKm?.let { "%.1f km out".format(Locale.US, it) },
        when (craft.basis) {
            LandingBasis.APPROACH -> "from its approach"
            LandingBasis.DESCENT -> "from its descent towards here"
            LandingBasis.DEPARTURE, null -> null
        },
    )
    return BoardRow(
        hex = craft.hex,
        title = name(craft.callsign, craft.reg, craft.hex),
        type = craft.type.ifBlank { "—" },
        line = heard.joinToString(" · ").ifEmpty { "last heard in the air" },
        time = if (craft.sinceMs > 0L) "${span(nowMs - craft.sinceMs)} ago" else "",
        inferred = true,
        kind = silhouetteFor(craft.type, craft.category),
        leg = craft.flight,
    )
}

/** "not heard for 12 days", from a day of silence on. Null before: a parked aircraft is often quiet for hours. */
fun notHeardFor(silentMs: Long): String? {
    val days = silentMs / 86_400_000L
    return when {
        days < 1L -> null
        days == 1L -> "not heard for 1 day"
        else -> "not heard for $days days"
    }
}
