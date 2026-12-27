package com.zot24.skytrace

import android.content.Context
import android.util.Log
import okhttp3.OkHttpClient
import okhttp3.Request
import org.json.JSONArray
import java.io.File
import java.io.RandomAccessFile
import java.util.concurrent.TimeUnit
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
 * Callsign to scheduled route.
 *
 * Default: VRS standing data (CC0). A snapshot of the routes table ships in the APK
 * (data/vrs-routes.txt.gz, built by tools/update-vrs-routes.sh). The airline block a lookup needs
 * is refreshed from raw.githubusercontent.com/vradarserver/standing-data at most once a week.
 *
 * VRS is the only route source. Other route sets were checked and left out on licence grounds.
 */
object RouteSource {
    private const val TAG = "skytrace-route"
    private const val VRS_RAW = "https://raw.githubusercontent.com/vradarserver/standing-data/main/routes/schema-01"
    private const val VRS_LIST = "https://api.github.com/repos/vradarserver/standing-data/contents/routes/schema-01"
    private const val WEEK_MS = 7L * 24 * 3600_000L

    @Volatile var snapshotLabel: String = ""
    private var snapshotMs = 0L

    private val client by lazy { OkHttpClient.Builder().callTimeout(20, TimeUnit.SECONDS).build() }
    private var dir: File? = null
    private var bundle: File? = null
    private val index = HashMap<String, LongArray>()
    private val blocks = object : LinkedHashMap<String, Map<String, String>>(32, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Map<String, String>>?) = size > 48
    }
    private val tried = HashMap<String, Long>()

    /** Unpacks the bundled snapshot once and indexes it by callsign prefix. Call off the main thread. */
    @Synchronized
    fun init(context: Context) {
        if (bundle != null) return
        val started = System.nanoTime()
        val root = File(context.filesDir, "routes").apply { mkdirs() }
        val unpacked = File(root, "vrs-routes.txt")
        val stamp = File(root, "vrs-routes.version")
        val apkVersion = context.packageManager.getPackageInfo(context.packageName, 0).lastUpdateTime.toString()
        if (!unpacked.exists() || stamp.takeIf { it.exists() }?.readText() != apkVersion) {
            // The build ships data/vrs-routes.txt.gz; AGP stores it inflated as assets/vrs-routes.txt (deflated in the APK).
            context.assets.open("vrs-routes.txt").use { input -> unpacked.outputStream().use { input.copyTo(it) } }
            stamp.writeText(apkVersion)
        }
        RandomAccessFile(unpacked, "r").use { file ->
            val bytes = ByteArray(file.length().toInt())
            file.readFully(bytes)
            var lineStart = 0
            var current: String? = null
            var blockStart = 0L
            for (i in bytes.indices) {
                if (bytes[i] != '\n'.code.toByte()) continue
                if (bytes[lineStart] == '='.code.toByte()) {
                    current?.let { index[it] = longArrayOf(blockStart, lineStart - blockStart) }
                    current = String(bytes, lineStart + 1, i - lineStart - 1)
                    blockStart = (i + 1).toLong()
                } else if (bytes[lineStart] == '#'.code.toByte()) {
                    val parts = String(bytes, lineStart, i - lineStart).split(' ')
                    snapshotLabel = parts.getOrNull(2)?.take(10).orEmpty()
                    snapshotMs = runCatching { java.time.OffsetDateTime.parse(parts[2]).toInstant().toEpochMilli() }.getOrDefault(0L)
                }
                lineStart = i + 1
            }
            current?.let { index[it] = longArrayOf(blockStart, bytes.size - blockStart) }
        }
        dir = root
        bundle = unpacked
        Log.i(TAG, "vrs snapshot=$snapshotLabel prefixes=${index.size} initMs=${(System.nanoTime() - started) / 1_000_000}")
    }

    /** Blocking lookup, call off the main thread. */
    fun lookup(callsign: String): RouteResult? {
        val cs = callsign.trim().uppercase()
        if (cs.length < 4 || bundle == null) return null
        val prefix = cs.take(3)
        refreshIfStale(prefix)
        val codes = block(prefix)[cs.drop(3)]
        return codes?.let { RouteResult(it.split('-'), RouteCredit.VRS) }
    }

    @Synchronized
    private fun block(prefix: String): Map<String, String> {
        blocks[prefix]?.let { return it }
        val live = File(dir, "live-$prefix.txt")
        val text = if (live.exists()) live.readText() else {
            val at = index[prefix] ?: return emptyMap<String, String>().also { blocks[prefix] = it }
            RandomAccessFile(bundle, "r").use { f -> ByteArray(at[1].toInt()).also { f.seek(at[0]); f.readFully(it) } }.toString(Charsets.UTF_8)
        }
        val map = HashMap<String, String>()
        for (line in text.lineSequence()) {
            val comma = line.indexOf(',')
            if (comma > 0) map[line.substring(0, comma)] = line.substring(comma + 1)
        }
        blocks[prefix] = map
        return map
    }

    /** Re-fetches one airline's VRS files from GitHub when the local copy is over a week old. */
    private fun refreshIfStale(prefix: String) {
        val live = File(dir, "live-$prefix.txt")
        val now = System.currentTimeMillis()
        val bundledFresh = index.containsKey(prefix) && snapshotMs > now - WEEK_MS
        if (bundledFresh || (live.exists() && live.lastModified() > now - WEEK_MS)) return
        synchronized(tried) {
            if ((tried[prefix] ?: 0L) > now - 3600_000L) return
            tried[prefix] = now
        }
        try {
            val listing = client.newCall(Request.Builder().url("$VRS_LIST/${prefix[0]}").header("Accept", "application/vnd.github+json").build()).execute().use {
                if (!it.isSuccessful) return
                JSONArray(it.body?.string().orEmpty())
            }
            val out = StringBuilder()
            for (i in 0 until listing.length()) {
                val name = listing.getJSONObject(i).optString("name")
                if (!name.startsWith("$prefix-") || !name.endsWith(".csv")) continue
                client.newCall(Request.Builder().url("$VRS_RAW/${prefix[0]}/$name").build()).execute().use { response ->
                    if (!response.isSuccessful) return
                    response.body?.string().orEmpty().lineSequence().drop(1).forEach { row ->
                        val f = row.split(',')
                        if (f.size >= 5 && f[0].length > 3 && f[0].startsWith(prefix)) out.append(f[0].drop(3)).append(',').append(f[4]).append('\n')
                    }
                }
            }
            if (out.isEmpty()) return
            live.writeText(out.toString())
            synchronized(this) { blocks.remove(prefix) }
            Log.i(TAG, "vrs refreshed prefix=$prefix bytes=${out.length}")
        } catch (e: Exception) {
            Log.w(TAG, "vrs refresh failed prefix=$prefix ${e.message}")
        }
    }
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
 *    what it flew). That is evidence about this flight number now, so it wins over the phone's schedule where the
 *    two name different airports. Where they name the same one, the schedule is shown and says it is usually flown.
 * 3. **Scheduled.** [scheduled] is the route VRS standing data lists for the callsign, from the phone's own copy.
 *    It is shown when it fits what was observed, with progress and an arrival estimate from the aircraft's position.
 *    Of a route with stops, only the leg the flight is on is shown: see [publishedLeg].
 * 4. **Published.** The backend's prediction from the same VRS data (source STANDING) says nothing the phone's
 *    schedule does not, so it is used only when the phone has no schedule that fits: the lookup found none, or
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
    val listed = scheduled?.airports.orEmpty()
    // The schedule as far as the observed origin allows it, for a note beside what is shown in its place.
    val planned = publishedLeg(listed, from?.icao, null).orEmpty()
    val stops = publishedLeg(listed, from?.icao, to?.icao).orEmpty()
    val fitted = scheduled?.copy(airports = stops)
    // A prediction is for a flight in the air, under the callsign it was made for, and only until it lands.
    val predicted = leg?.predicted?.takeIf { same && leg.status == LegStatus.AIRBORNE && to == null && !onGround }
    val fits = stops.size >= 2
    val agrees = predicted != null && fits && predicted.destination.icao == stops.last()
    // What the flight number was heard to do lately wins over a schedule that names another airport.
    val learnedElsewhere = predicted != null && predicted.source == PredictedSource.LEARNED && !agrees
    if (predicted != null && (learnedElsewhere || !fits)) return expectedRoute(leg!!, from, predicted, planned, airports, plane, now, zone)
    val usual = if (agrees && predicted?.source == PredictedSource.LEARNED) (if (predicted.few) " · ${flownBefore(predicted)}" else " · usually flown, ${confidenceLabel(predicted)}") else ""
    if (from == null && to == null) {
        if (fitted == null) return null
        return describeRoute(fitted, airports, plane, onGround, now).copy(basis = ("Scheduled route$usual").takeIf { stops.size >= 2 }, stops = stops)
    }
    if (fitted != null && fits) {
        val seen = when {
            from != null && to != null -> "departure and arrival observed"
            from != null -> "departure observed"
            else -> "arrival observed"
        }
        return describeRoute(fitted, airports, plane, onGround, now).copy(basis = "Scheduled route · $seen$usual", stops = stops)
    }
    val what = when {
        from != null && to != null -> "Observed route"
        from != null -> "Observed departure"
        else -> "Observed arrival"
    }
    val schedule = if (planned.size >= 2) " · scheduled ${planned.joinToString(" → ") { code -> airports[code]?.iata?.ifBlank { null } ?: code }}" else ""
    fun end(airport: LegAirport) = airports[airport.icao]?.let(::routeEnd) ?: RouteEnd(airport.code, "")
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
    fun end(airport: LegAirport) = airports[airport.icao]?.let(::routeEnd) ?: RouteEnd(airport.code, "")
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
        PredictedSource.LEARNED -> if (predicted.few) "Expected · ${flownBefore(predicted)} to ${to.code}" else {
            val sure = predicted.confidence?.let { " · ${confidenceLabel(predicted)} confidence" }.orEmpty()
            // Every flight since the route was first heard, not those of the last 30 days.
            "Expected · usually flies to ${to.code}$sure · ${predicted.observations} ${if (predicted.observations == 1) "flight" else "flights"} heard"
        }
        PredictedSource.STANDING -> "Expected · published route, confidence not measured"
    }
    val schedule = if (scheduledStops.size >= 2) " · scheduled ${scheduledStops.joinToString(" → ") { code -> airports[code]?.iata?.ifBlank { null } ?: code }}" else ""
    return FlightRoute(
        label = "${from?.code ?: "?"} → ${to.code} (expected)",
        from = from?.let(::end),
        to = end(to),
        progress = (pct?.let { "$it% · " }.orEmpty()) + "${leftNm.toInt()} nm to go, if it lands at ${to.code}",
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
