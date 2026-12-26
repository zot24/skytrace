package com.zot24.skytrace

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import okhttp3.Interceptor
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.json.JSONObject
import java.io.ByteArrayOutputStream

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
 * Colour scheme 2, "Universal Blue", the only one the API still serves: on 26 December 2026 a tile asked for in
 * scheme 0 or 4 came back byte for byte the same. Smoothed (1); snow in its own colours (1).
 *
 * Its colour table (rainviewer.com/files/rainviewer_api_colors_table.csv) is made for a pale map. Weak echoes,
 * -10 to 14 dBZ, are a translucent tan. Rain from 15 dBZ is fully opaque and runs from a pale cyan for the
 * lightest, #88DDEE, down to a navy for 34 dBZ, #004768, then yellow, red and magenta from 35 dBZ. Over a dark
 * map that is the wrong way round: drizzle over half a country was the brightest thing on screen and a downpour
 * as dark as the sea. The API has no option for another table, so [radarInk] repaints each tile as it arrives.
 */
private const val RADAR_STYLE = "2/1_1"

/** The rain and snow that is barely there: how opaque the lightest of it is drawn. */
private const val RADAR_FAINT = 0.06f

/** How opaque rain is as it turns from blue to yellow, 34 dBZ, and how opaque everything heavier is. */
private const val RADAR_STRONG = 0.70f
private const val RADAR_HEAVY = 0.85f

/** The blues light and moderate rain are repainted in: pale, then a blue that stands out on a dark map and a pale one. */
private const val RAIN_LIGHT = 0x9AD0FF
private const val RAIN_STRONG = 0x2E7DFF

/**
 * One pixel of a RainViewer tile, ARGB, as the map should show it: how hard it rains decides how much it covers.
 *
 * - A translucent pixel is an echo too weak to be rain or snow on the ground. It is left out.
 * - Rain from 15 to 34 dBZ, the table's cyan to navy, goes from [RADAR_FAINT] to [RADAR_STRONG], slowly at first:
 *   20 dBZ, a light rain, is about a sixth opaque, 30 dBZ over a half. Its colour goes from [RAIN_LIGHT] to [RAIN_STRONG].
 * - Snow, the table's whites and blues with full blue, keeps its colour and gets the same rise, full at 35 dBZ.
 * - Anything else is 35 dBZ and up, a downpour, hail, or the pinks of mixed precipitation: it keeps its colour at
 *   [RADAR_HEAVY], and the dark reds of 50 dBZ and over are lifted so they do not sink into a dark map.
 */
fun radarInk(pixel: Int): Int {
    if (pixel ushr 24 < 255) return 0
    val r = pixel shr 16 and 0xff
    val g = pixel shr 8 and 0xff
    val b = pixel and 0xff
    return when {
        // Rain, 15 to 34 dBZ: #88DDEE to #004768. Green falls all the way, so it says how hard it rains.
        r <= 0x88 && g > r && b > g && b < 0xff -> {
            val t = ((0xdd - g) / (0xdd - 0x47).toFloat()).coerceIn(0f, 1f)
            ink(mix(RAIN_LIGHT, RAIN_STRONG, t), RADAR_FAINT + (RADAR_STRONG - RADAR_FAINT) * t * t)
        }
        // Snow, 10 dBZ and up: #BFFFFF to #0000FF.
        b == 0xff && r < g -> {
            val t = ((0xff - g) / (0xff - 0x7f).toFloat()).coerceIn(0f, 1f)
            ink(pixel, RADAR_FAINT + (RADAR_STRONG - RADAR_FAINT) * t * t)
        }
        // Dark red, 50 to 54 dBZ: #C10000 to #5D0000.
        g == 0 && b == 0 -> ink(maxOf(r, 0xd0) shl 16, RADAR_HEAVY)
        else -> ink(pixel, RADAR_HEAVY)
    }
}

private fun ink(rgb: Int, alpha: Float): Int = ((alpha * 255f + 0.5f).toInt() shl 24) or (rgb and 0xffffff)

private fun mix(from: Int, to: Int, t: Float): Int {
    fun channel(shift: Int): Int {
        val a = from shr shift and 0xff
        return (a + ((to shr shift and 0xff) - a) * t + 0.5f).toInt() shl shift
    }
    return channel(16) or channel(8) or channel(0)
}

/** True for a tile of the radar picture, wherever the index says the tiles are. */
fun isRadarTile(host: String, path: String): Boolean =
    (host == "rainviewer.com" || host.endsWith(".rainviewer.com")) && path.endsWith("/$RADAR_STYLE.png")

/** A radar tile's PNG repainted with [radarInk]. Null when [png] is not a picture. */
fun repaintRadar(png: ByteArray): ByteArray? {
    val options = BitmapFactory.Options().apply { inPremultiplied = false }
    val tile = BitmapFactory.decodeByteArray(png, 0, png.size, options) ?: return null
    val pixels = IntArray(tile.width * tile.height)
    tile.getPixels(pixels, 0, tile.width, 0, 0, tile.width, tile.height)
    for (i in pixels.indices) pixels[i] = radarInk(pixels[i])
    val out = Bitmap.createBitmap(pixels, tile.width, tile.height, Bitmap.Config.ARGB_8888)
    return ByteArrayOutputStream(png.size).also { out.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
}

/**
 * Repaints the radar tiles the map asks for, and leaves every other request alone. The map's own cache then
 * holds the repainted tile. A tile that cannot be read goes through as it came.
 */
val radarRepaint = Interceptor { chain ->
    val request = chain.request()
    val response = chain.proceed(request)
    if (!response.isSuccessful || !isRadarTile(request.url.host, request.url.encodedPath)) return@Interceptor response
    val body = response.body ?: return@Interceptor response
    val png = body.bytes()
    val painted = runCatching { repaintRadar(png) }.getOrNull() ?: png
    response.newBuilder().removeHeader("Content-Length").body(painted.toResponseBody("image/png".toMediaType())).build()
}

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
