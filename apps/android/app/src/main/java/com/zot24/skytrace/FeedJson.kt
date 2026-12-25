package com.zot24.skytrace

import org.json.JSONObject

data class FeedBody(
    val src: String,
    val stale: Boolean,
    val retryAfterMs: Long,
    val rows: List<PlaneRow>,
    /** Each airport's ground as the backend counts it, or null when the reply does not say: see [parseGroundAirports]. */
    val ground: List<GroundAirport>? = null,
)

/**
 * A callsign as a reply gave it, or blank when it names nothing. A transponder with no callsign set sends filler,
 * and adsb.lol and an older backend pass it on: `00000000`, spaces, `@@@@@@@@`, dashes. So a callsign counts only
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
 * The `airports` of an area reply. Null when the reply has none: an older backend, or adsb.lol. Then the app counts
 * the rows it was sent, as it always did, though a point query lists only the 200 nearest parked aircraft. An empty
 * list is an answer: nobody is on any ground in the area. A row without an ident, a position or both counts is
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
 * An adsb.lol v2 response. A plane's age is its `seen_pos` plus however long the response sat in caches
 * since adsb.lol's `now`, capped so a fast phone clock cannot age everything out.
 * A Skytrace backend adds `parked_since` to an aircraft parked on the ground, in the server's epoch ms. It is
 * read as a time before `now`, so it lines up with the fix times on a phone whose clock is off.
 * `baro_rate` (ft/min), `squawk` and `emergency` are read when a row has them; adsb.lol sends them, and a row without them
 * simply shows no vertical rate or squawk.
 * A Skytrace backend also counts each airport's ground, in `airports`: see [parseGroundAirports].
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
                vertRateFpm = (ac.opt("baro_rate") as? Number ?: ac.opt("geom_rate") as? Number)?.toDouble()?.takeIf { it.isFinite() },
                squawk = ac.optString("squawk").trim(),
                emergency = ac.optString("emergency").trim().lowercase().takeUnless { it == "none" }.orEmpty(),
                ground = baro == "ground",
            ),
        )
    }
    return FeedBody(src = "adsb.lol", stale = false, retryAfterMs = 0L, rows = rows, ground = parseGroundAirports(body))
}

internal const val MAX_TRANSIT_MS = 10_000L

/** The circle a point query asks for. */
data class AreaCircle(val lat: Double, val lon: Double, val radiusNm: Double)

/**
 * The view's centre, and a radius that reaches its corners; 250 nm is adsb.lol's maximum.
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

/** adsb.lol's point query around the view's centre, wide enough for its corners. */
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
