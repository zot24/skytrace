package com.zot24.skytrace

import okhttp3.OkHttpClient
import okhttp3.Request
import org.json.JSONObject
import java.util.Locale
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.sin
import kotlin.math.sqrt

/** Where a route came from, with the licence line the sheet shows under it. */
enum class RouteCredit(val line: String) {
    VRS("Route: VRS standing data (CC0)"),
    OBSERVED("Route: take-off and landing observed by the Skytrace backend"),
    EXPECTED("Expected destination: a prediction by the Skytrace backend from earlier flights of this flight number. Not a schedule"),
    PUBLISHED("Expected destination: the route VRS standing data (CC0) publishes for this flight number, as the Skytrace backend read it. Not a schedule"),
}

data class RouteResult(val airports: List<String>, val credit: RouteCredit)

/** One end of a scheduled route, as the flight card draws it. */
data class RouteEnd(val code: String, val place: String)

/** What the flight sheet shows. Progress and ETA are null unless they can be computed from the position. */
data class FlightRoute(
    val label: String,
    val from: RouteEnd?,
    val to: RouteEnd?,
    val progress: String?,
    val progressPct: Int?,
    val eta: String?,
    val credit: RouteCredit,
    val note: String?,
    /** Whether the route is the schedule's or what was observed, in words for the sheet. Null when there is nothing to say. */
    val basis: String? = null,
    /** True when the ends are the airports the flight was seen to use, not the schedule's. An unknown end is then null. */
    val observed: Boolean = false,
    /** ICAO codes of the airports to join on the map. */
    val stops: List<String> = emptyList(),
    /**
     * True when [to] is where the backend expects the flight to land, not where a schedule or an observation puts it.
     * The card then says "expected", and [basis] says what the expectation rests on and how sure it is.
     */
    val expected: Boolean = false,
)

/**
 * A callsign as the backend keys a published route: letters and digits only, upper case, and for an airline's
 * callsign the leading zeros of its number dropped, so `IBE0317` is `IBE317`.
 */
internal fun routeKey(callsign: String): String {
    val id = callsign.uppercase(Locale.US).filter { it in 'A'..'Z' || it in '0'..'9' }
    if (id.length < 4 || !id.take(3).all { it in 'A'..'Z' }) return id
    val rest = id.drop(3)
    val zeros = rest.takeWhile { it == '0' }.length
    val keep = if (rest.getOrNull(zeros)?.isDigit() == true) zeros else (zeros - 1).coerceAtLeast(0)
    return id.take(3) + rest.drop(keep)
}

/** `/v1/routes/{callsign}` of the backend. Null for a callsign too short to be a flight's. */
fun routesUrl(base: String, callsign: String): String? {
    val id = callsign.uppercase(Locale.US).filter { it in 'A'..'Z' || it in '0'..'9' }
    return if (id.length < 4) null else "%s/v1/routes/%s".format(Locale.US, base.trimEnd('/'), id)
}

/** What the backend publishes for a callsign: the stops in order, empty when it lists none, and its snapshot's date. */
data class PublishedRoute(val stops: List<String>, val asOf: String)

/**
 * The published route of a `/v1/routes/{callsign}` reply. `standing_routes` lists the callsign's stops in the
 * order VRS standing data gives them, every one, so `KDFW-KATL-KDFW` is read as it is written. A backend from
 * before that key has only `standing`, one row per step between airports it knows, and the steps are joined by
 * [chainStops]. Only the rows of [callsign] itself are read: a reply can also list the airlines an IATA flight
 * number may mean. Null when the body is not such a reply.
 */
fun parsePublishedRoute(text: String, callsign: String): PublishedRoute? {
    val body = try {
        JSONObject(text)
    } catch (_: Exception) {
        return null
    }
    val rows = body.optJSONArray("standing") ?: return null
    val want = routeKey(callsign)
    val asOf = if (body.isNull("standing_as_of")) "" else body.optString("standing_as_of").trim()
    body.optJSONArray("standing_routes")?.let { routes ->
        for (i in 0 until routes.length()) {
            val route = routes.optJSONObject(i) ?: continue
            if (routeKey(route.optString("callsign")) != want) continue
            val listed = route.optJSONArray("stops") ?: continue
            val stops = (0 until listed.length()).mapNotNull { at ->
                listed.optJSONObject(at)?.takeUnless { it.isNull("icao") }?.optString("icao")?.trim()?.ifEmpty { null }
            }
            // A stop the reply could not name would join two airports the route does not join.
            return PublishedRoute(if (stops.size == listed.length()) stops else emptyList(), asOf)
        }
        return PublishedRoute(emptyList(), asOf)
    }
    val steps = ArrayList<Pair<String, String>>(rows.length())
    for (i in 0 until rows.length()) {
        val row = rows.optJSONObject(i) ?: continue
        if (routeKey(row.optString("callsign")) != want) continue
        val from = row.optJSONObject("origin")?.optString("icao").orEmpty().trim()
        val to = row.optJSONObject("destination")?.optString("icao").orEmpty().trim()
        if (from.isNotEmpty() && to.isNotEmpty()) steps.add(from to to)
    }
    return PublishedRoute(chainStops(steps), asOf)
}

/**
 * The steps of a route joined into its stops: `A-B` and `B-C` are `A, B, C`. It starts at the stop no step
 * arrives at, or at the first step of a round trip, and follows the steps from there. A step that does not join on,
 * because the backend left out a stop it has no airport for, is dropped.
 */
internal fun chainStops(steps: List<Pair<String, String>>): List<String> {
    val left = steps.distinct().toMutableList()
    val start = left.firstOrNull { (from, _) -> left.none { it.second == from } } ?: left.firstOrNull() ?: return emptyList()
    val stops = arrayListOf(start.first)
    while (true) {
        val next = left.firstOrNull { it.first == stops.last() } ?: break
        left.remove(next)
        stops.add(next.second)
    }
    return stops
}

/**
 * Callsign to published route, asked of the Skytrace backend, which bundles VRS standing data (CC0) and answers
 * `/v1/routes/{callsign}` from memory. The app holds no copy of that data and downloads none.
 *
 * An answer is kept in memory for [KEEP_MS], so a favourite's sighting every few minutes is not a request each.
 * A request that failed is not kept, and is made again at the next lookup.
 */
object RouteSource {
    private const val KEEP_MS = 6L * 3600_000L
    private const val KEEP = 256
    /** Request timeout, too early, too many requests: answers about the moment, not about the callsign. */
    private val RETRY_CODES = setOf(408, 425, 429)

    /** The date of the backend's snapshot, such as `2026-10-24`. Blank until a lookup has answered. */
    @Volatile var snapshotLabel: String = ""

    private val answers = object : LinkedHashMap<String, Pair<Long, RouteResult?>>(64, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Pair<Long, RouteResult?>>?) = size > KEEP
    }

    /** Blocking lookup, call off the main thread. Null when nothing is published for [callsign], or nothing answered. */
    fun lookup(http: OkHttpClient, base: String, callsign: String, now: Long = System.currentTimeMillis()): RouteResult? {
        val url = routesUrl(base, callsign) ?: return null
        synchronized(answers) { answers[url]?.takeIf { now - it.first < KEEP_MS }?.let { return it.second } }
        val found = try {
            val request = Request.Builder().url(url).header("Accept", "application/json").header("User-Agent", USER_AGENT).build()
            http.newCall(request).execute().use { response ->
                val text = response.body?.string().orEmpty()
                when {
                    response.isSuccessful -> parsePublishedRoute(text, callsign)
                    // A request the server had no time for says nothing about the route, and is made again.
                    response.code in RETRY_CODES -> null
                    // A backend from before this route says so once, and is not asked for every callsign again and again.
                    response.code in 400..499 -> PublishedRoute(emptyList(), "")
                    else -> null
                }
            }
        } catch (_: Exception) {
            null
        } ?: return null
        if (found.asOf.isNotEmpty()) snapshotLabel = found.asOf
        val route = found.stops.takeIf { it.size >= 2 }?.let { RouteResult(it, RouteCredit.VRS) }
        synchronized(answers) { answers[url] = now to route }
        return route
    }

    /** Forgets every answer, as a test between two backends does. */
    internal fun clear() = synchronized(answers) { answers.clear() }
}

/**
 * Turns a route into sheet text. Progress and ETA only appear for a single leg whose ends are known
 * airports, with the plane airborne, moving and roughly on the line between them.
 */
fun describeRoute(route: RouteResult, airports: Map<String, Airport>, plane: VisiblePlane, onGround: Boolean, now: Long): FlightRoute {
    if (route.airports.isEmpty()) return FlightRoute("", null, null, null, null, null, route.credit, null)
    val label = route.airports.joinToString(" → ") { code -> airports[code]?.iata?.ifBlank { null } ?: code }
    val origin = airports[route.airports.first()]
    val destination = airports[route.airports.last()]
    val from = origin?.let(::routeEnd)
    val to = if (route.airports.size >= 2) destination?.let(::routeEnd) else null
    fun bare() = FlightRoute(label, from, to, null, null, null, route.credit, null)
    if (route.airports.size != 2 || origin == null || destination == null || onGround || plane.gsKt < 80) return bare()
    val total = distanceNm(origin.lat, origin.lon, destination.lat, destination.lon)
    val done = distanceNm(origin.lat, origin.lon, plane.lat, plane.lon)
    val left = distanceNm(plane.lat, plane.lon, destination.lat, destination.lon)
    if (total < 20 || done + left > total * 1.15 + 30) return bare()
    val pct = (100 * done / (done + left)).toInt().coerceIn(0, 100)
    val minutes = (left / plane.gsKt * 60).toInt()
    val clock = java.text.SimpleDateFormat("HH:mm", java.util.Locale.US).format(java.util.Date(now + minutes * 60_000L))
    val eta = "~$clock (${if (minutes >= 60) "${minutes / 60} h ${minutes % 60} min" else "$minutes min"} at current speed)"
    return FlightRoute(label, from, to, "$pct% · ${left.toInt()} nm to go", pct, eta, route.credit, null)
}

/**
 * The part of a published route that the flight observed can be on. [stops] is what VRS lists for the flight
 * number: one leg, or several in a row (A-B-C), and it can be stale or for another day. [from] and [to] are the
 * airports this flight was seen to leave and reach, null when nobody saw.
 *
 * With an observed origin it is the one leg that starts there. Without one, and with an observed landing, the one
 * leg that ends there. With neither, the whole route. Null when what was observed is not on the route that way:
 * the origin is not a stop the route leaves, it leaves it for two places, or the landing is not where that leg
 * goes. The route is then not this flight's, and the caller shows none of it.
 */
fun publishedLeg(stops: List<String>, from: String?, to: String?): List<String>? {
    // Nothing observed: the route as listed, whatever it lists.
    if (from == null && to == null) return stops
    val legs = stops.zipWithNext().filter { (a, b) -> if (from != null) a == from else b == to }.distinct()
    val (a, b) = legs.singleOrNull() ?: return null
    return listOf(a, b).takeIf { to == null || b == to }
}

/**
 * The route the sheet shows, from three sources that can disagree. In the order they win:
 *
 * 1. **Observed.** [leg] says where this flight really took off and, once it is down, landed. An observed airport is
 *    never replaced: a landing somewhere else than planned is shown where it happened.
 * 2. **Learned.** While the flight is in the air, the backend may expect it where the same flight number landed
 *    before from the same origin ([Predicted], source LEARNED: at least two flights heard, and at least half of
 *    what it flew). That is evidence about this flight number now, so it wins over the schedule where the
 *    two name different airports. Where they name the same one, the schedule is shown and says it is usually flown.
 * 3. **Scheduled.** [scheduled] is the route VRS standing data lists for the callsign, as the backend's
 *    `/v1/routes/{callsign}` gives it: see [RouteSource].
 *    It is shown when it fits what was observed, with progress and an arrival estimate from the aircraft's position.
 *    Of a route with stops, only the leg the flight is on is shown, see [publishedLeg], and the line under it
 *    names the whole route: "Scheduled route, one leg of ADD → FCO → IAD". Where nobody heard it leave, any leg may
 *    be the one, so the card shows the whole route's ends and the line names the stops between them.
 * 4. **Published.** The backend's prediction from the same VRS data (source STANDING) says nothing the schedule
 *    does not, so it is used only when there is no schedule that fits: the lookup found none or did not answer, or
 *    the flight left from somewhere else.
 *
 * A flight seen to leave an airport the schedule does not leave is not the flight the schedule names: nothing of
 * the schedule is shown then, not even as a note. Where the origin fits and the rest does not, a landing somewhere
 * else or a learned destination, the card says what the schedule was.
 *
 * A destination from 2 or 4 is a prediction: [FlightRoute.expected] is set, the label says "expected", and
 * [FlightRoute.basis] says what it rests on and how sure it is. With none of the four, an end nobody observed
 * stays unknown.
 *
 * A leg flown under another callsign is the aircraft's previous flight, not the one the schedule names, so it is
 * left out, and its prediction with it.
 */
fun flightRoute(
    scheduled: RouteResult?,
    leg: FlightLeg?,
    airports: Map<String, Airport>,
    plane: VisiblePlane,
    onGround: Boolean,
    now: Long,
    zone: java.util.TimeZone = java.util.TimeZone.getDefault(),
): FlightRoute? {
    val same = leg != null && (leg.callsign.isBlank() || plane.callsign.isBlank() || leg.callsign.equals(plane.callsign.trim(), ignoreCase = true))
    val from = leg?.origin?.takeIf { same }
    val to = leg?.destination?.takeIf { same }
    // A landing nobody heard is the backend's inference, and is never called observed.
    val unheard = to != null && leg?.landingInferred == true
    val listed = scheduled?.airports.orEmpty()
    // The schedule as far as the observed origin allows it, for a note beside what is shown in its place.
    val planned = publishedLeg(listed, from?.icao, null).orEmpty()
    val stops = publishedLeg(listed, from?.icao, to?.icao).orEmpty()
    val fitted = scheduled?.copy(airports = stops)
    // A prediction is for a flight in the air, under the callsign it was made for, and only until it lands.
    val predicted = leg?.predicted?.takeIf { same && leg.status == LegStatus.AIRBORNE && to == null && !onGround }
    val fits = stops.size >= 2
    // A flight number with stops flies one leg at a time: the card shows that leg, and says what it is a leg of.
    fun codes(route: List<String>) = route.joinToString(" → ") { code -> airports[code]?.iata?.ifBlank { null } ?: code }
    val whole = if (fits && listed.size > stops.size) ", one leg of ${codes(listed)}" else ""
    val agrees = predicted != null && fits && predicted.destination.icao == stops.last()
    // What the flight number was heard to do lately wins over a schedule that names another airport.
    val learnedElsewhere = predicted != null && predicted.source == PredictedSource.LEARNED && !agrees
    if (predicted != null && (learnedElsewhere || !fits)) return expectedRoute(leg!!, from, predicted, planned, airports, plane, now, zone)
    val usual = if (agrees && predicted?.source == PredictedSource.LEARNED) (if (predicted.few) " · ${flownBefore(predicted)}" else " · usually flown, ${confidenceLabel(predicted)}") else ""
    if (from == null && to == null) {
        if (fitted == null) return null
        // Nobody heard which leg this is, so the card's two ends are the whole route's, and the stops between are named here.
        val named = if (stops.size > 2) " ${codes(stops)}, flown one leg at a time" else ""
        return describeRoute(fitted, airports, plane, onGround, now).copy(basis = "Scheduled route$named$usual".takeIf { stops.size >= 2 }, stops = stops)
    }
    if (fitted != null && fits) {
        val seen = when {
            from != null && to != null -> if (unheard) "departure observed, landing inferred" else "departure and arrival observed"
            from != null -> "departure observed"
            else -> if (unheard) "landing inferred" else "arrival observed"
        }
        return describeRoute(fitted, airports, plane, onGround, now).copy(basis = "Scheduled route$whole · $seen$usual", stops = stops)
    }
    val what = when {
        from != null && to != null -> if (unheard) "Observed departure, inferred landing" else "Observed route"
        from != null -> "Observed departure"
        else -> if (unheard) "Inferred landing" else "Observed arrival"
    }
    val schedule = if (planned.size >= 2) " · scheduled ${codes(planned)}" else ""
    fun end(airport: LegAirport) = airports[airport.icao]?.let(::routeEnd) ?: RouteEnd(airport.code, airport.name)
    return FlightRoute(
        label = "${from?.code ?: "?"} → ${to?.code ?: "?"}",
        from = from?.let(::end),
        to = to?.let(::end),
        progress = null,
        progressPct = null,
        eta = null,
        credit = RouteCredit.OBSERVED,
        note = "The destination is known once the flight has landed.".takeIf { to == null && leg?.status == LegStatus.AIRBORNE },
        basis = what + schedule,
        observed = true,
        stops = listOfNotNull(from?.icao, to?.icao),
    )
}

/**
 * The card of a flight whose destination is the backend's prediction: the observed origin, when there is one, and
 * the expected airport. How far along it is comes from where the aircraft is now, and the landing time from the
 * backend, which gives none for an aircraft that reports no speed. Every line says expected.
 */
private fun expectedRoute(
    leg: FlightLeg,
    from: LegAirport?,
    predicted: Predicted,
    scheduledStops: List<String>,
    airports: Map<String, Airport>,
    plane: VisiblePlane,
    now: Long,
    zone: java.util.TimeZone,
): FlightRoute {
    fun end(airport: LegAirport) = airports[airport.icao]?.let(::routeEnd) ?: RouteEnd(airport.code, airport.name)
    val to = predicted.destination
    val leftNm = distanceNm(plane.lat, plane.lon, to.lat, to.lon)
    val pct = expectedProgressPct(from, leg.distanceKm, to, leftNm)
    val eta = predicted.etaMs?.let { at ->
        val clock = java.text.SimpleDateFormat("HH:mm", java.util.Locale.US).apply { timeZone = zone }.format(java.util.Date(at))
        when {
            // The estimate's time has passed and the flight is still in the air.
            at < now -> "due now"
            at - now >= 60_000L -> "~$clock expected (in ${span(at - now)})"
            else -> "~$clock expected"
        }
    }
    val why = when (predicted.source) {
        PredictedSource.LEARNED -> if (predicted.few) "Expected · ${flownBefore(predicted)} to ${to.label}" else {
            val sure = predicted.confidence?.let { " · ${confidenceLabel(predicted)} confidence" }.orEmpty()
            // Every flight since the route was first heard, not those of the last 30 days.
            "Expected · usually flies to ${to.label}$sure · ${predicted.observations} ${if (predicted.observations == 1) "flight" else "flights"} heard"
        }
        PredictedSource.STANDING -> "Expected · published route, confidence not measured"
    }
    val schedule = if (scheduledStops.size >= 2) " · scheduled ${scheduledStops.joinToString(" → ") { code -> airports[code]?.iata?.ifBlank { null } ?: code }}" else ""
    return FlightRoute(
        label = "${from?.code ?: "?"} → ${to.code} (expected)",
        from = from?.let(::end),
        to = end(to),
        progress = (pct?.let { "$it% · " }.orEmpty()) + "${leftNm.toInt()} nm to go, if it lands at ${to.label}",
        progressPct = pct,
        eta = eta,
        credit = if (predicted.source == PredictedSource.LEARNED) RouteCredit.EXPECTED else RouteCredit.PUBLISHED,
        note = "Expected, not observed: the destination is known once the flight has landed.",
        basis = why + schedule,
        observed = false,
        stops = listOfNotNull(from?.icao, to.icao),
        expected = true,
    )
}

/**
 * How much of the way to the expected airport is behind the aircraft, 0 to 100. From the origin when it was
 * observed: the great circle between the two airports, less what is left. Without one, what the flight has flown
 * against what is left. Null when neither can be said.
 */
fun expectedProgressPct(from: LegAirport?, flownKm: Double, to: LegAirport, leftNm: Double): Int? {
    if (!leftNm.isFinite() || leftNm < 0.0) return null
    if (from != null) {
        val whole = distanceNm(from.lat, from.lon, to.lat, to.lon)
        if (whole < 1.0) return null
        // A departure that heads away first is farther than the whole route: nothing done yet.
        return Math.round(100.0 * (1.0 - leftNm / whole)).toInt().coerceIn(0, 100)
    }
    val flownNm = flownKm / 1.852
    val whole = flownNm + leftNm
    return if (whole < 1.0) null else Math.round(100.0 * flownNm / whole).toInt().coerceIn(0, 100)
}

private fun routeEnd(airport: Airport) = RouteEnd(airport.iata.ifBlank { airport.icao }, airport.city.ifBlank { airport.name })

/**
 * Great-circle line through [stops], as lat/lon pairs. A leg that crosses the date line
 * comes back as two segments so the map does not draw it the long way across the world.
 */
fun routeLine(stops: List<Pair<Double, Double>>): List<List<Pair<Double, Double>>> {
    if (stops.size < 2) return emptyList()
    val points = ArrayList<Pair<Double, Double>>()
    for (leg in 0 until stops.lastIndex) {
        val start = stops[leg]
        val end = stops[leg + 1]
        val steps = (distanceNm(start.first, start.second, end.first, end.second) / 60.0).toInt().coerceIn(1, 48)
        if (points.isEmpty()) points.add(start)
        for (step in 1..steps) {
            points.add(geodesic(start.first, start.second, end.first, end.second, step.toDouble() / steps))
        }
    }
    return splitDateLine(points)
}

internal fun geodesic(lat1: Double, lon1: Double, lat2: Double, lon2: Double, fraction: Double): Pair<Double, Double> {
    val p1 = Math.toRadians(lat1)
    val l1 = Math.toRadians(lon1)
    val p2 = Math.toRadians(lat2)
    val l2 = Math.toRadians(lon2)
    val dp = p2 - p1
    val dl = l2 - l1
    val h = sin(dp / 2) * sin(dp / 2) + cos(p1) * cos(p2) * sin(dl / 2) * sin(dl / 2)
    val d = 2 * atan2(sqrt(h), sqrt(1 - h.coerceAtMost(1.0)))
    if (d < 1e-8) return lat2 to lon2
    val a = sin((1 - fraction) * d) / sin(d)
    val b = sin(fraction * d) / sin(d)
    val x = a * cos(p1) * cos(l1) + b * cos(p2) * cos(l2)
    val y = a * cos(p1) * sin(l1) + b * cos(p2) * sin(l2)
    val z = a * sin(p1) + b * sin(p2)
    val lat = Math.toDegrees(atan2(z, sqrt(x * x + y * y)))
    var lon = Math.toDegrees(atan2(y, x))
    while (lon > 180.0) lon -= 360.0
    while (lon < -180.0) lon += 360.0
    return lat to lon
}

private fun splitDateLine(points: List<Pair<Double, Double>>): List<List<Pair<Double, Double>>> {
    if (points.size < 2) return emptyList()
    val segments = ArrayList<List<Pair<Double, Double>>>()
    var segment = ArrayList<Pair<Double, Double>>()
    segment.add(points[0])
    var prevLon = points[0].second
    for (index in 1 until points.size) {
        val lat = points[index].first
        var lon = points[index].second
        var delta = lon - prevLon
        while (delta > 180.0) {
            lon -= 360.0
            delta -= 360.0
        }
        while (delta < -180.0) {
            lon += 360.0
            delta += 360.0
        }
        if (lon > 180.0 || lon < -180.0) {
            val boundary = if (lon > 180.0) 180.0 else -180.0
            val span = lon - prevLon
            val crossed = if (span == 0.0) lat else segment.last().first + (lat - segment.last().first) * ((boundary - prevLon) / span)
            segment.add(crossed to boundary)
            if (segment.size >= 2) segments.add(segment)
            val wrappedBoundary = if (boundary > 0) -180.0 else 180.0
            val wrapped = if (lon > 180.0) lon - 360.0 else lon + 360.0
            segment = ArrayList()
            segment.add(crossed to wrappedBoundary)
            segment.add(lat to wrapped)
            prevLon = wrapped
        } else {
            segment.add(lat to lon)
            prevLon = lon
        }
    }
    if (segment.size >= 2) segments.add(segment)
    return segments
}
