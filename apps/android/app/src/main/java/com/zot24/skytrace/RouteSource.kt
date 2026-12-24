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
 * The route the sheet shows, from the schedule and from what a Skytrace backend observed of this flight.
 *
 * The schedule ([scheduled], VRS standing data) says where a callsign usually flies. [leg] says where this flight
 * really took off and, once it is down, landed. When the two agree, or nothing was observed, the schedule is shown,
 * with its progress and arrival estimate. When they disagree, or there is no schedule, the observed airports are
 * shown and an end nobody observed stays unknown. [FlightRoute.basis] says which it is.
 *
 * A leg flown under another callsign is the aircraft's previous flight, not the one the schedule names, so it is
 * left out.
 */
fun flightRoute(
    scheduled: RouteResult?,
    leg: FlightLeg?,
    airports: Map<String, Airport>,
    plane: VisiblePlane,
    onGround: Boolean,
    now: Long,
): FlightRoute? {
    val same = leg != null && (leg.callsign.isBlank() || plane.callsign.isBlank() || leg.callsign.equals(plane.callsign.trim(), ignoreCase = true))
    val from = leg?.origin?.takeIf { same }
    val to = leg?.destination?.takeIf { same }
    val stops = scheduled?.airports.orEmpty()
    if (from == null && to == null) {
        if (scheduled == null) return null
        return describeRoute(scheduled, airports, plane, onGround, now).copy(basis = "Scheduled route".takeIf { stops.size >= 2 }, stops = stops)
    }
    val fits = stops.size >= 2 && (from == null || from.icao == stops.first()) && (to == null || to.icao == stops.last())
    if (scheduled != null && fits) {
        val seen = when {
            from != null && to != null -> "departure and arrival observed"
            from != null -> "departure observed"
            else -> "arrival observed"
        }
        return describeRoute(scheduled, airports, plane, onGround, now).copy(basis = "Scheduled route · $seen", stops = stops)
    }
    val what = when {
        from != null && to != null -> "Observed route"
        from != null -> "Observed departure"
        else -> "Observed arrival"
    }
    val schedule = if (stops.size >= 2) " · scheduled ${stops.joinToString(" → ") { code -> airports[code]?.iata?.ifBlank { null } ?: code }}" else ""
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
