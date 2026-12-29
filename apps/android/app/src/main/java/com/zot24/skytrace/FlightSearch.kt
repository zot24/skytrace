package com.zot24.skytrace

import org.json.JSONObject
import java.net.URLEncoder
import java.text.NumberFormat
import java.util.Locale

/** Search results the app asks a Skytrace backend for, and shows at most. */
const val SEARCH_ROWS = 8

/**
 * What a Skytrace backend's `/v1/search` says an aircraft is doing. [ESTIMATED] is one nobody hears, at the place
 * the backend reckons: a row of the reply's `estimated`, never of its `results`, with [PlaneRow.estimate] set.
 */
enum class ResultState { LIVE, PARKED, QUIET, ESTIMATED }

/** One aircraft from `/v1/search`. [row] is on the phone's clock, ready for the fleet. */
data class SearchResult(
    val row: PlaneRow,
    val state: ResultState,
    /** The IATA code, such as FR, when the aircraft was found by a flight number rather than as typed. */
    val via: String?,
    /** Its place in the backend's order: see [matchRank]. */
    val rank: Int = UNRANKED,
)

/** An airline the query named, with its live callsigns and how many of them end in letters. */
data class AirlineCount(
    val icao: String,
    val iata: String?,
    val name: String?,
    val live: Int,
    val alphanumeric: Int,
    val example: String?,
)

data class SearchReply(
    /** The query as the backend matched it, then the callsigns its flight number stands for. */
    val tried: List<String>,
    val airlines: List<AirlineCount>,
    /** Every match that is heard or parked, of which [results] are the first. */
    val total: Int,
    val results: List<SearchResult>,
    /** The matches the backend places by reckoning, apart from [results] and not counted in [total]. See [parseEstimated]. */
    val estimated: List<SearchResult> = emptyList(),
    /** The matches last seen landing at an airport and not heard on its ground, apart from the rest in the same way. */
    val inferred: List<LandedResult> = emptyList(),
)

/** An aircraft of a search's `inferred`. It has no [PlaneRow]: nobody measured where it is, and the map never draws it there. */
data class LandedResult(val craft: InferredCraft, val via: String?, val rank: Int = UNRANKED)

/** The rank of a row that says nothing of its match, as from an older backend: after every row that does. */
const val UNRANKED = 303

/**
 * A row's place in the backend's order, smaller first, from what the row says of its match: `exact` before `prefix`
 * before `contains`, then the query as typed before a flight number's callsign, then a callsign before a
 * registration before an address. The reply's three lists are each in this order, and are shown as one.
 */
internal fun matchRank(row: JSONObject): Int {
    val tier = when (text(row, "match")) { "exact" -> 0; "prefix" -> 1; "contains" -> 2; else -> 3 }
    val field = when (text(row, "field")) { "callsign" -> 0; "reg" -> 1; "icao" -> 2; else -> 3 }
    return tier * 100 + (if (text(row, "via").isEmpty()) 0 else 10) + field
}

/** Letters and digits only, as the backend compares them. */
fun compactQuery(query: String): String =
    query.filter { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' }.uppercase(Locale.US)

/** A query the backend takes: 2 to 16 letters and digits. */
fun backendSearchable(query: String): Boolean = compactQuery(query).length in 2..16

fun searchUrl(base: String, query: String, limit: Int = SEARCH_ROWS): String =
    "%s/v1/search?q=%s&limit=%d".format(Locale.US, base.trimEnd('/'), URLEncoder.encode(query.trim(), "UTF-8"), limit)

/**
 * A `/v1/search` reply. Times are counted back from the reply's `now_ms`, as [parseFeed] does, so they line up
 * with the fix times on a phone whose clock is off. Null when the body is not a search reply.
 */
fun parseSearch(json: String, receivedAt: Long = System.currentTimeMillis()): SearchReply? {
    val body = try {
        JSONObject(json)
    } catch (_: Exception) {
        return null
    }
    val list = body.optJSONArray("results") ?: return null
    val serverNow = body.optLong("now_ms", 0L)
    val transitMs = if (serverNow > 0L) (receivedAt - serverNow).coerceIn(0L, MAX_TRANSIT_MS) else 0L
    val heardAt = receivedAt - transitMs
    val results = ArrayList<SearchResult>(list.length())
    for (i in 0 until list.length()) {
        val r = list.optJSONObject(i) ?: continue
        val hex = r.optString("icao").trim().lowercase(Locale.US)
        val lat = r.optDouble("lat")
        val lon = r.optDouble("lon")
        if (hex.isEmpty() || !lat.isFinite() || !lon.isFinite()) continue
        val state = when (r.optString("state")) {
            "parked" -> ResultState.PARKED
            "quiet" -> ResultState.QUIET
            else -> ResultState.LIVE
        }
        val ground = r.optBoolean("ground", false)
        val parkedSince = if (r.isNull("parked_since_ms")) 0L else r.optLong("parked_since_ms", 0L)
        val row = PlaneRow(
            hex = hex,
            callsign = cleanCallsign(text(r, "callsign")),
            lat = lat,
            lon = lon,
            altFt = if (ground || r.isNull("alt_ft")) 0.0 else r.optDouble("alt_ft", 0.0),
            gsKt = if (r.isNull("gs_kt")) 0.0 else r.optDouble("gs_kt", 0.0),
            trackDeg = if (r.isNull("track")) 0.0 else r.optDouble("track", 0.0),
            typeCode = text(r, "type"),
            reg = text(r, "reg"),
            category = text(r, "category"),
            fixAtMs = heardAt - (r.optDouble("age_s", 0.0) * 1000).toLong(),
            parkedSinceMs = when {
                state != ResultState.PARKED || parkedSince <= 0L -> 0L
                serverNow > 0L -> heardAt - (serverNow - parkedSince).coerceAtLeast(0L)
                else -> parkedSince
            },
            place = if (state == ResultState.PARKED) parseLegAirport(r.optJSONObject("place")) else null,
        )
        results.add(SearchResult(row, state, text(r, "via").ifBlank { null }, matchRank(r)))
    }
    val tried = body.optJSONArray("tried")?.let { a -> (0 until a.length()).map { a.optString(it) }.filter { it.isNotBlank() } }.orEmpty()
    val airlines = body.optJSONArray("airlines")?.let { a ->
        (0 until a.length()).mapNotNull { i ->
            val o = a.optJSONObject(i) ?: return@mapNotNull null
            AirlineCount(
                icao = text(o, "icao"),
                iata = text(o, "iata").ifBlank { null },
                name = text(o, "name").ifBlank { null },
                live = o.optInt("live", 0),
                alphanumeric = o.optInt("alphanumeric", 0),
                example = text(o, "example").ifBlank { null },
            )
        }
    }.orEmpty()
    // An aircraft heard in the same reply is not estimated. An older backend sends no list.
    val heard = results.filter { it.state != ResultState.QUIET }.mapTo(HashSet()) { it.row.hex }
    val matches = HashMap<String, JSONObject>()
    body.optJSONArray("estimated")?.let { a ->
        for (i in 0 until a.length()) a.optJSONObject(i)?.let { o -> matches[text(o, "icao").lowercase(Locale.US)] = o }
    }
    val estimated = parseEstimated(body, receivedAt, serverNow, transitMs)
        .filter { it.hex !in heard }
        .map { SearchResult(it, ResultState.ESTIMATED, matches[it.hex]?.let { o -> text(o, "via") }?.ifBlank { null }, matches[it.hex]?.let(::matchRank) ?: UNRANKED) }
    val inferred = parseInferredRows(body, if (serverNow > 0L) heardAt - serverNow else 0L)
        .filter { (craft, _) -> craft.hex !in heard }
        .map { (craft, row) -> LandedResult(craft, text(row, "via").ifBlank { null }, matchRank(row)) }
    return SearchReply(tried, airlines, body.optInt("total", results.size), results, estimated, inferred)
}

private fun text(o: JSONObject, key: String): String = if (o.isNull(key)) "" else o.optString(key).trim()

/**
 * The line under a result: airline, type, registration, then what it is doing. A position the map can draw shows
 * its altitude, a parked aircraft where and how long it has stood, and any other when it was last heard.
 * Where it stands is the backend's word when the row has one, a heliport or airfield by its name, and else [near].
 */
fun resultLine(result: SearchResult, nowMs: Long, near: Airport?): String {
    val row = result.row
    val where = row.place?.let { it.name.ifBlank { it.iata.orEmpty() } }?.ifBlank { null } ?: near?.iata?.ifBlank { null }
    val at = where?.let { " at $it" }.orEmpty()
    val onGround = isOnGround(row.altFt, row.gsKt)
    val altitude = "${NumberFormat.getIntegerInstance(Locale.US).format(row.altFt.toLong())} ft"
    val age = (nowMs - row.fixAtMs).coerceAtLeast(0L)
    val doing = when {
        row.estimate != null -> "estimated position · last heard ${span(nowMs - row.estimate.lastHeardMs)} ago"
        result.state == ResultState.PARKED && row.parkedSinceMs > 0L -> "parked$at for ${span(nowMs - row.parkedSinceMs)}"
        result.state == ResultState.PARKED -> "parked$at"
        result.state == ResultState.LIVE && age < DROP_MS -> if (onGround) "on the ground$at" else altitude
        onGround -> "on the ground$at, last heard ${agoLabel(age)}"
        else -> "last heard ${agoLabel(age)} at $altitude"
    }
    val reg = row.reg.takeIf { it.isNotBlank() && !it.equals(row.callsign, ignoreCase = true) }
    return (listOfNotNull(airlineName(row.callsign), row.typeCode.ifBlank { null }, reg) + doing).joinToString(" · ")
}

/**
 * The line under an aircraft that a search lists as landed unheard: "E295 · EC-OHE · last seen
 * landing at LPA 1 h 30 min ago, not heard on the ground". It says how it was last seen, never where it is.
 */
fun landedLine(craft: InferredCraft, nowMs: Long): String {
    val at = craft.airport?.label?.let { " at $it" }.orEmpty()
    val ago = if (craft.sinceMs > 0L) " ${span((nowMs - craft.sinceMs).coerceAtLeast(0L))} ago" else ""
    val reg = craft.reg.takeIf { it.isNotBlank() && craft.callsign.isNotBlank() && !it.equals(craft.callsign, ignoreCase = true) }
    return (listOfNotNull(airlineName(craft.callsign), craft.type.ifBlank { null }, reg) + "last seen landing$at$ago, not heard on the ground").joinToString(" · ")
}

/** What to say when a search found nothing. [hint] is a second, quieter line. */
data class NoMatch(val title: String, val hint: String?)

/**
 * Says what is true when nothing matched: no aircraft is transmitting that callsign now. For an airline that often
 * sends a callsign with letters, which is not the ticket's number, it says how often, as the backend counted just now.
 * Null for a query of letters only, such as a city: the airport list below answers it.
 */
fun noMatch(query: String, reply: SearchReply): NoMatch? {
    val compact = compactQuery(query)
    if (compact.none { it.isDigit() } && '-' !in query) return null
    val flights = reply.tried.drop(1)
    // A hyphen or a US N-number says registration. Six hex digits may still be a flight number, such as BA1234.
    val kind = lookupKind(query.trim().replace(" ", "")) ?: lookupKind(compact)
    return when {
        kind == LookupKind.REG -> NoMatch("No aircraft registered ${query.trim().uppercase(Locale.US)} is tracked right now", null)
        flights.isNotEmpty() || kind == LookupKind.CALLSIGN -> {
            val callsigns = flights.ifEmpty { listOf(compact) }
            NoMatch("No aircraft is transmitting ${callsigns.joinToString(" or ")} right now", airlineHint(reply.airlines))
        }
        kind == LookupKind.HEX -> NoMatch("No aircraft with address ${compact.lowercase(Locale.US)} is tracked right now", null)
        else -> NoMatch("Nothing tracked matches $compact right now", null)
    }
}

/** At least this share of an airline's callsigns on the air end in letters before the hint names the airline. */
private const val LETTERED_SHARE = 0.2

private fun airlineHint(airlines: List<AirlineCount>): String {
    val airline = airlines.maxByOrNull { it.live }
    if (airline == null || airline.live == 0) return "Some airlines transmit a callsign that differs from the flight number on the ticket."
    if (airline.alphanumeric < airline.live * LETTERED_SHARE) return "It may not have taken off yet, or no receiver hears it."
    val name = airlineName(airline.icao) ?: airline.name ?: airline.icao
    val example = airline.example?.let { ", such as $it," }.orEmpty()
    return "$name transmits a callsign with letters$example on ${airline.alphanumeric} of its ${airline.live} flights on the air now. " +
        "Such a callsign differs from the flight number on the ticket."
}

fun moreLine(count: Int): String =
    (if (count == 1) "1 more aircraft matches" else "$count more aircraft match") + ". Type more to narrow the list."

/**
 * The rows under the search box for a backend reply: the aircraft it holds, those it places by reckoning and those
 * last seen landing somewhere unheard, as one list with the best match first (see [matchRank]) and the ones heard
 * first among equals. Then aircraft in view that only the phone matches, such as by type, then favourites this phone
 * saw, up to [SEARCH_ROWS]. A note follows when the backend matched more than is shown, and stands alone when nothing
 * matched. [near] names the airport by a position on the ground.
 *
 * An estimated aircraft, or one that landed unheard, is still a quiet result for its first half hour of silence: it is
 * listed once, as estimated or landed.
 */
fun searchHits(
    query: String,
    reply: SearchReply,
    local: List<VisiblePlane>,
    sightings: List<Sighting>,
    nowMs: Long,
    near: (Double, Double) -> Airport?,
): List<AircraftHit> {
    val hits = ArrayList<AircraftHit>(SEARCH_ROWS + 1)
    val listed = HashSet<String>()
    val unheard = reply.estimated.mapTo(HashSet()) { it.row.hex }.also { all -> reply.inferred.mapTo(all) { it.craft.hex } }
    val heard = reply.results.filterNot { it.state == ResultState.QUIET && it.row.hex in unheard }
    fun found(result: SearchResult): AircraftHit {
        val row = result.row
        val grounded = result.state != ResultState.ESTIMATED && (result.state == ResultState.PARKED || isOnGround(row.altFt, row.gsKt))
        val line = resultLine(result, nowMs, if (grounded) near(row.lat, row.lon) else null)
        return AircraftHit.Found(result, row.callsign.ifBlank { row.hex.uppercase(Locale.US) }, line)
    }
    // Sorting keeps the order of equals: within one rank the backend's stands, and the ones heard come first.
    val ranked = (
        (heard + reply.estimated).map { Triple(it.rank, it.row.hex) { found(it) } } +
            reply.inferred.map { Triple(it.rank, it.craft.hex) { landedHit(it.craft, nowMs) } }
        ).sortedBy { it.first }.distinctBy { it.second }
    for ((_, hex, hit) in ranked.take(SEARCH_ROWS)) {
        listed.add(hex)
        hits.add(hit())
    }
    val more = ranked.size - hits.size + (reply.total - reply.results.size).coerceAtLeast(0)
    for (plane in local) {
        if (hits.size >= SEARCH_ROWS) break
        if (listed.add(plane.hex)) hits.add(AircraftHit.Live(plane.hex, plane.callsign.ifBlank { plane.hex.uppercase(Locale.US) }, describeHit(plane)))
    }
    for (sighting in sightings) {
        if (hits.size >= SEARCH_ROWS) break
        if (listed.add(sighting.hex)) hits.add(AircraftHit.LastSeen(sighting))
    }
    if (more > 0) hits.add(AircraftHit.More(more))
    if (hits.isEmpty()) noMatch(query, reply)?.let { hits.add(AircraftHit.NotFound(it.title, it.hint)) }
    return hits
}
