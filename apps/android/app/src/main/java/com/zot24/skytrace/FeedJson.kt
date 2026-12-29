package com.zot24.skytrace

import org.json.JSONObject

data class FeedBody(
    val src: String,
    val stale: Boolean,
    val retryAfterMs: Long,
    val rows: List<PlaneRow>,
    /** Each airport's ground as the backend counts it, or null when the reply does not say: see [parseGroundAirports]. */
    val ground: List<GroundAirport>? = null,
    /**
     * Aircraft the backend no longer hears and places by reckoning: see [parseEstimated]. Kept apart from [rows], so
     * nothing that takes a row as a measurement meets one. Empty from an older backend.
     */
    val estimated: List<PlaneRow> = emptyList(),
    /**
     * Each airport where the backend takes aircraft to stand that nobody hears on the ground: see
     * [parseInferredAirports]. Never among [rows] or in [ground], which are measured. Empty from an older backend.
     */
    val inferred: List<InferredAirport> = emptyList(),
    /**
     * The aircraft last seen landing at an airport and not heard on its ground, which a lookup by address lists
     * apart: see [parseInferredCraft]. Not one of them has a measured position. Empty from an older backend.
     */
    val landed: List<InferredCraft> = emptyList(),
)

/**
 * A callsign as a reply gave it, or blank when it names nothing. A transponder with no callsign set sends filler,
 * and the feeds and an older backend pass it on: `00000000`, spaces, `@@@@@@@@`, dashes. So a callsign counts only
 * when it has a letter, or a digit other than 0. The backend applies the same rule to its feeds.
 */
fun cleanCallsign(raw: String): String {
    val callsign = raw.trim()
    return if (callsign.any { (it in 'A'..'Z' || it in 'a'..'z' || it in '1'..'9') }) callsign else ""
}

/** One airport's ground, counted by a Skytrace backend over every aircraft it holds. */
data class GroundAirport(val icao: String, val lat: Double, val lon: Double, val parked: Int, val moving: Int) {
    /** Everyone on its ground: standing in an open stay, and taxiing or stopped a moment. */
    val total: Int get() = parked + moving
}

/**
 * The `airports` of an area reply. Null when the reply has none: a lookup by address has none, and an area reply
 * without it is not a Skytrace backend's and is not taken. An empty list is an answer: nobody is on any ground in the area. A row without an ident, a position or both counts is
 * left out.
 */
fun parseGroundAirports(body: JSONObject): List<GroundAirport>? {
    val rows = body.optJSONArray("airports") ?: return null
    val out = ArrayList<GroundAirport>(rows.length())
    for (i in 0 until rows.length()) {
        val row = rows.optJSONObject(i) ?: continue
        val icao = if (row.isNull("icao")) "" else row.optString("icao").trim()
        val lat = row.optDouble("lat")
        val lon = row.optDouble("lon")
        val parked = row.optInt("parked", -1)
        val moving = row.optInt("moving", -1)
        if (icao.isEmpty() || !lat.isFinite() || !lon.isFinite() || parked < 0 || moving < 0) continue
        out.add(GroundAirport(icao, lat, lon, parked, moving))
    }
    return out
}

/**
 * One airport's aircraft that the backend takes to stand there without anyone hearing them on the ground: [count]
 * of them, at the airport's reference point, which is not a position of any of them. [kind] is the outline the map
 * draws there: that of the one last heard, so a helicopter shows as a helicopter.
 */
data class InferredAirport(val icao: String, val lat: Double, val lon: Double, val count: Int, val kind: Silhouette)

/**
 * The `airports_inferred` of an area reply, with the kind of each airport's newest row of `inferred`, which the
 * backend lists newest first. Empty when the reply has neither, as from an older backend. A row without an ident, a
 * position or a count above zero is left out.
 */
fun parseInferredAirports(body: JSONObject): List<InferredAirport> {
    val rows = body.optJSONArray("airports_inferred") ?: return emptyList()
    val kinds = HashMap<String, Silhouette>()
    body.optJSONArray("inferred")?.let { list ->
        for (i in 0 until list.length()) {
            val row = list.optJSONObject(i) ?: continue
            val craft = parseInferredCraft(row) ?: continue
            val at = row.optJSONObject("airport")?.optString("icao").orEmpty().trim()
            if (at.isNotEmpty() && at !in kinds) kinds[at] = silhouetteFor(craft.type, craft.category)
        }
    }
    val out = ArrayList<InferredAirport>(rows.length())
    for (i in 0 until rows.length()) {
        val row = rows.optJSONObject(i) ?: continue
        val icao = if (row.isNull("icao")) "" else row.optString("icao").trim()
        val lat = row.optDouble("lat")
        val lon = row.optDouble("lon")
        val count = row.optInt("inferred", 0)
        if (icao.isEmpty() || !lat.isFinite() || !lon.isFinite() || count <= 0) continue
        out.add(InferredAirport(icao, lat, lon, count, kinds[icao] ?: Silhouette.UNKNOWN))
    }
    return out
}

/** The markers of [inferred] as GeoJSON points carrying `n`, the count, `icao` and `kind`, the outline's image. */
fun appendInferredJson(out: StringBuilder, inferred: List<InferredAirport>) {
    out.setLength(0)
    out.append("{\"type\":\"FeatureCollection\",\"features\":[")
    for (i in inferred.indices) {
        if (i > 0) out.append(',')
        val at = inferred[i]
        out.append("{\"type\":\"Feature\",\"properties\":{\"n\":").append(at.count)
        out.append(",\"icao\":\"").append(at.icao.filter { it.isLetterOrDigit() || it == '-' }).append('"')
        out.append(",\"kind\":\"").append(HOLLOW_PREFIX).append(at.kind.name).append("\"}")
        out.append(",\"geometry\":{\"type\":\"Point\",\"coordinates\":[").append(at.lon).append(',').append(at.lat).append("]}}")
    }
    out.append("]}")
}

/** Before a [Silhouette]'s name: the map image that is its outline, for an aircraft nobody measured where it is drawn. */
const val HOLLOW_PREFIX = "HOLLOW_"

/**
 * A reply of the Skytrace backend's `/v2` routes, which keep the row format of readsb. The app asks only the
 * backend for them, never a feed. A plane's age is its `seen_pos` plus however long the response sat in caches
 * since the backend's `now`, capped so a fast phone clock cannot age everything out.
 * The backend adds `parked_since` to an aircraft parked on the ground, in the server's epoch ms. It is
 * read as a time before `now`, so it lines up with the fix times on a phone whose clock is off.
 * `baro_rate` (ft/min), `squawk` and `emergency` are read when a row has them, and a row without them
 * simply shows no vertical rate or squawk.
 * An area reply also counts each airport's ground, in `airports`: see [parseGroundAirports].
 * It lists the aircraft the backend lost over an ocean in `estimated`: see [parseEstimated].
 */
fun parseFeed(json: String, receivedAt: Long = System.currentTimeMillis()): FeedBody? {
    val body = try {
        JSONObject(json)
    } catch (_: Exception) {
        return null
    }
    val list = body.optJSONArray("ac") ?: return null
    val serverNow = body.optLong("now", 0L)
    val transitMs = if (serverNow > 0L) (receivedAt - serverNow).coerceIn(0L, MAX_TRANSIT_MS) else 0L
    val rows = ArrayList<PlaneRow>(list.length())
    for (i in 0 until list.length()) {
        val ac = list.optJSONObject(i) ?: continue
        val hex = ac.optString("hex").trim().lowercase()
        if (hex.isEmpty()) continue
        val last = ac.optJSONObject("lastPosition")
        val hasPos = ac.has("lat") && ac.has("lon")
        val lat = if (hasPos) ac.optDouble("lat") else last?.optDouble("lat") ?: Double.NaN
        val lon = if (hasPos) ac.optDouble("lon") else last?.optDouble("lon") ?: Double.NaN
        if (!lat.isFinite() || !lon.isFinite()) continue
        val seenPos = (if (hasPos) ac.optDouble("seen_pos", 0.0) else last?.optDouble("seen_pos", 0.0) ?: 0.0)
        val baro = ac.opt("alt_baro")
        val parkedSince = ac.optLong("parked_since", 0L)
        rows.add(
            PlaneRow(
                hex = hex,
                callsign = cleanCallsign(ac.optString("flight")),
                lat = lat,
                lon = lon,
                altFt = if (baro == "ground") 0.0 else (baro as? Number)?.toDouble() ?: ac.optDouble("alt_geom", 0.0),
                gsKt = ac.optDouble("gs", 0.0),
                trackDeg = ac.optDouble("track", ac.optDouble("true_heading", 0.0)),
                typeCode = ac.optString("t").trim(),
                reg = ac.optString("r").trim(),
                category = ac.optString("category").trim(),
                fixAtMs = receivedAt - transitMs - (seenPos * 1000).toLong(),
                parkedSinceMs = when {
                    parkedSince <= 0L -> 0L
                    serverNow > 0L -> receivedAt - transitMs - (serverNow - parkedSince).coerceAtLeast(0L)
                    else -> parkedSince
                },
                place = if (parkedSince > 0L) parseLegAirport(ac.optJSONObject("parked_at")) else null,
                vertRateFpm = (ac.opt("baro_rate") as? Number ?: ac.opt("geom_rate") as? Number)?.toDouble()?.takeIf { it.isFinite() },
                squawk = ac.optString("squawk").trim(),
                emergency = ac.optString("emergency").trim().lowercase().takeUnless { it == "none" }.orEmpty(),
                ground = baro == "ground",
            ),
        )
    }
    val heard = rows.mapTo(HashSet(rows.size * 2)) { it.hex }
    val estimated = parseEstimated(body, receivedAt, serverNow, transitMs).filter { it.hex !in heard }
    val clockMs = if (serverNow > 0L) receivedAt - transitMs - serverNow else 0L
    return FeedBody(
        src = SOURCE_NAME,
        stale = false,
        retryAfterMs = 0L,
        rows = rows,
        ground = parseGroundAirports(body),
        estimated = estimated,
        inferred = parseInferredAirports(body),
        landed = parseInferredRows(body, clockMs).map { it.first },
    )
}

/**
 * The `estimated` of an area reply: aircraft not heard for 10 minutes to 8 hours that were at cruise towards a
 * predicted destination. Their position is the backend's reckoning along the great circle, never a measurement,
 * and the altitude and speed are the last ones heard. `last.fix_ms` is in the server's clock and is read as a time
 * before `now`, as `parked_since` is. A row without an address, a position or a last fix is left out.
 */
internal fun parseEstimated(body: JSONObject, receivedAt: Long, serverNow: Long, transitMs: Long): List<PlaneRow> {
    val list = body.optJSONArray("estimated") ?: return emptyList()
    fun text(o: JSONObject, key: String): String = if (o.isNull(key)) "" else o.optString(key).trim()
    val out = ArrayList<PlaneRow>(list.length())
    for (i in 0 until list.length()) {
        val row = list.optJSONObject(i) ?: continue
        val hex = text(row, "icao").lowercase()
        val lat = row.optDouble("lat")
        val lon = row.optDouble("lon")
        val last = row.optJSONObject("last") ?: continue
        val fixMs = last.optLong("fix_ms", 0L)
        val lastLat = last.optDouble("lat")
        val lastLon = last.optDouble("lon")
        if (hex.isEmpty() || !lat.isFinite() || !lon.isFinite() || fixMs <= 0L || !lastLat.isFinite() || !lastLon.isFinite()) continue
        val heardMs = if (serverNow > 0L) receivedAt - transitMs - (serverNow - fixMs).coerceAtLeast(0L) else fixMs
        val destination = row.optJSONObject("destination")?.let { d -> text(d, "iata").ifEmpty { text(d, "icao") } }.orEmpty()
        out.add(
            PlaneRow(
                hex = hex,
                callsign = cleanCallsign(text(row, "callsign")),
                lat = lat,
                lon = lon,
                altFt = row.optDouble("alt_ft", 0.0).takeIf { it.isFinite() } ?: 0.0,
                gsKt = row.optDouble("gs_kt", 0.0).takeIf { it.isFinite() } ?: 0.0,
                trackDeg = row.optDouble("track", 0.0).takeIf { it.isFinite() } ?: 0.0,
                typeCode = text(row, "type"),
                reg = text(row, "reg"),
                category = "",
                fixAtMs = heardMs,
                estimate = Estimate(
                    lastHeardMs = heardMs,
                    lastLat = lastLat,
                    lastLon = lastLon,
                    errM = row.optDouble("err_m", 0.0).takeIf { it.isFinite() && it > 0.0 } ?: 0.0,
                    destination = destination,
                ),
            ),
        )
    }
    return out
}

internal const val MAX_TRANSIT_MS = 10_000L

/** The circle a point query asks for. */
data class AreaCircle(val lat: Double, val lon: Double, val radiusNm: Double)

/**
 * The view's centre, and a radius that reaches its corners; 250 nm is the most the backend's point query takes.
 * A view across the antimeridian comes as west > east, or with a longitude past ±180.
 */
fun requestCircle(view: ViewBox): AreaCircle {
    val span = lonSpan(view)
    val lat = (view.south + view.north) / 2.0
    val lon = wrapLon(view.west + span / 2.0)
    val dLat = (view.north - view.south) / 2.0 * 60.0
    val dLon = span / 2.0 * 60.0 * kotlin.math.cos(Math.toRadians(lat))
    val radius = kotlin.math.sqrt(dLat * dLat + dLon * dLon).coerceIn(5.0, 250.0)
    return AreaCircle(lat, lon, kotlin.math.ceil(radius))
}

/** Degrees of longitude from the view's west edge east to its east edge. */
internal fun lonSpan(view: ViewBox): Double {
    val span = if (view.east >= view.west) view.east - view.west else 360.0 - view.west + view.east
    return span.coerceAtMost(360.0)
}

/** The backend's point query around the view's centre, wide enough for its corners. */
fun planesUrl(base: String, south: Double, north: Double, west: Double, east: Double): String {
    val circle = requestCircle(ViewBox(south, north, west, east))
    return "%s/v2/point/%.3f/%.3f/%.0f".format(java.util.Locale.US, base.trimEnd('/'), circle.lat, circle.lon, circle.radiusNm)
}

fun nextPollDelay(fresh: Boolean, attempt: Int, retryAfterMs: Long): Long {
    if (fresh) return 5_000L + kotlin.random.Random.nextLong(0L, 801L)
    if (retryAfterMs > 0L) return retryAfterMs
    val exp = kotlin.math.min(60_000.0, 2_000.0 * Math.pow(2.0, kotlin.math.min(attempt - 1, 5).toDouble()))
    return kotlin.math.round(exp * (0.5 + Math.random() * 0.5)).toLong().coerceAtLeast(1L)
}
