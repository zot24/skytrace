package com.zot24.skytrace

import org.json.JSONObject

/**
 * The weather radar overlay comes from the RainViewer Weather Maps API (rainviewer.com/api.html). Its terms make
 * it free for personal, educational and small community use, ask for the index to be cached, and require a visible
 * "Weather data by RainViewer" credit with a link to rainviewer.com. The app shows that credit while the overlay
 * is on and in the credits sheet. It is not licensed for a commercial or high-volume product.
 */
const val RADAR_INDEX_URL = "https://api.rainviewer.com/public/weather-maps.json"
const val RADAR_SITE = "https://www.rainviewer.com/"
const val RADAR_CREDIT = "Weather data by RainViewer"

/** RainViewer makes a frame every 10 minutes; asking every 5 shows a new one within that. */
const val RADAR_POLL_MS = 5 * 60_000L

/** The API serves tiles to zoom 7. The map stretches them beyond that. */
const val RADAR_MAX_ZOOM = 7

/**
 * Colour scheme 2, "Universal Blue", the only one the API documents; smoothed (1); snow in its own colours (1).
 * Its colour table is transparent where there is no echo (below -10 dBZ), a faint tan for weak echoes up to
 * 14 dBZ, and fully opaque blue from 15 dBZ, where rain begins. The API has no option to leave weak echoes out.
 */
private const val RADAR_STYLE = "2/1_1"

/**
 * How much of the radar picture is drawn. Rain is opaque in the tiles, so at this the streets and coast under it
 * still read, and the widespread weak echoes are left as a tint and not a wash.
 */
const val RADAR_OPACITY = 0.45f

/** The newest radar picture: when it was made, epoch seconds, and its `{z}/{x}/{y}` tile URL. */
data class RadarFrame(val timeS: Long, val tiles: String)

/** The latest past frame of the index. Null when the body is not an index, or names no frame over https. */
fun parseRadar(json: String): RadarFrame? {
    val body = try {
        JSONObject(json)
    } catch (_: Exception) {
        return null
    }
    val host = body.optString("host").trimEnd('/')
    if (!host.startsWith("https://")) return null
    val past = body.optJSONObject("radar")?.optJSONArray("past") ?: return null
    var best: RadarFrame? = null
    for (i in 0 until past.length()) {
        val frame = past.optJSONObject(i) ?: continue
        val time = frame.optLong("time", 0L)
        val path = frame.optString("path")
        if (time <= 0L || !PATH.matches(path)) continue
        if (best == null || time > best.timeS) best = RadarFrame(time, "$host$path/256/{z}/{x}/{y}/$RADAR_STYLE.png")
    }
    return best
}

private val PATH = Regex("^/[A-Za-z0-9/_-]+$")
