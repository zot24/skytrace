package com.zot24.skytrace

import org.json.JSONObject
import java.net.URLEncoder
import java.util.Locale

/**
 * Aircraft photos come from the Planespotters.net photo API, under its Photo API Terms of Use
 * (planespotters.net/photo/api). What the app does to follow them:
 *  - the photographer is credited in text next to the photo, and a tap on the photo opens [AircraftPhoto.link], unchanged;
 *  - requests carry [PHOTO_USER_AGENT], which names the app and a contact URL;
 *  - the JSON reply is kept in memory for at most [PHOTO_JSON_KEEP_MS] (the terms allow 24 hours);
 *  - the image is fetched by the phone straight from the URL the API returned, is never written to storage, and is
 *    held only while it is on screen.
 */
const val PHOTO_USER_AGENT = "skytrace-android/1.0 (+https://github.com/zot24/skytrace)"
const val PHOTO_JSON_KEEP_MS = 24 * 3_600_000L
private const val PHOTO_API = "https://api.planespotters.net/pub/photos"

/** One photo as the API describes it. [imageUrl] and [link] are the API's own URLs, never rewritten. */
data class AircraftPhoto(
    val imageUrl: String,
    val width: Int,
    val height: Int,
    val link: String,
    val photographer: String,
) {
    /** The credit shown with the photo. */
    val credit: String get() = "© $photographer · Planespotters.net"
}

private val ICAO_HEX = Regex("^[0-9a-f]{6}$")
private val REGISTRATION = Regex("^[A-Z0-9-]{2,10}$")

/**
 * The lookup for an aircraft: by its 24-bit address when it has a real one, else by registration.
 * Null when neither is usable, such as adsb.lol's `~` addresses with no registration.
 */
fun photoUrl(hex: String, reg: String): String? {
    val id = hex.trim().lowercase(Locale.US)
    if (ICAO_HEX.matches(id)) return "$PHOTO_API/hex/$id"
    val mark = reg.trim().uppercase(Locale.US)
    if (REGISTRATION.matches(mark)) return "$PHOTO_API/reg/${URLEncoder.encode(mark, "UTF-8")}"
    return null
}

/** What a lookup said. [Failed] is a reply that cannot be read, or an error: it is not remembered. */
sealed interface PhotoReply {
    data class Found(val photo: AircraftPhoto) : PhotoReply
    data object None : PhotoReply
    data object Failed : PhotoReply
}

/**
 * The large thumbnail when there is one, else the small one: the two sizes the API offers.
 * A photo without a photographer or a link cannot be credited, so it is not shown.
 */
fun parsePhoto(json: String): PhotoReply {
    val body = try {
        JSONObject(json)
    } catch (_: Exception) {
        return PhotoReply.Failed
    }
    val photos = body.optJSONArray("photos") ?: return PhotoReply.Failed
    val first = photos.optJSONObject(0) ?: return PhotoReply.None
    val thumb = first.optJSONObject("thumbnail_large")?.takeIf { secure(it.optString("src")) }
        ?: first.optJSONObject("thumbnail")?.takeIf { secure(it.optString("src")) }
        ?: return PhotoReply.None
    val link = first.optString("link")
    val photographer = first.optString("photographer").trim()
    if (!secure(link) || photographer.isEmpty()) return PhotoReply.None
    val size = thumb.optJSONObject("size")
    return PhotoReply.Found(
        AircraftPhoto(
            imageUrl = thumb.optString("src"),
            width = size?.optInt("width", 0)?.takeIf { it > 0 } ?: 420,
            height = size?.optInt("height", 0)?.takeIf { it > 0 } ?: 280,
            link = link,
            photographer = photographer,
        ),
    )
}

private fun secure(url: String): Boolean = url.startsWith("https://")

/**
 * API replies by lookup URL, in memory only, for [PHOTO_JSON_KEEP_MS]. "No photo" is remembered too, so an
 * aircraft without one is asked about once a day, not on every tap.
 */
class PhotoCache(private val keepMs: Long = PHOTO_JSON_KEEP_MS, private val capacity: Int = 64) {
    private val entries = object : LinkedHashMap<String, Pair<Long, AircraftPhoto?>>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Pair<Long, AircraftPhoto?>>): Boolean = size > capacity
    }

    /** Null when [url] has to be asked; otherwise what the API said within the keep time. */
    fun get(url: String, nowMs: Long): PhotoReply? {
        val (at, photo) = entries[url] ?: return null
        if (nowMs - at >= keepMs || nowMs < at) {
            entries.remove(url)
            return null
        }
        return photo?.let { PhotoReply.Found(it) } ?: PhotoReply.None
    }

    fun put(url: String, reply: PhotoReply, nowMs: Long) {
        when (reply) {
            is PhotoReply.Found -> entries[url] = nowMs to reply.photo
            PhotoReply.None -> entries[url] = nowMs to null
            PhotoReply.Failed -> Unit
        }
    }
}
