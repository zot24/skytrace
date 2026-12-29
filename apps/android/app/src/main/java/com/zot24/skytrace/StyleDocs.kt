package com.zot24.skytrace

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.util.Locale

/**
 * The style documents of the base maps: the 20 to 45 KB of JSON that name a map's layers, tiles and fonts, without
 * which nothing can be drawn on it. The map used to fetch them itself and drew nothing until one arrived.
 *
 * A document fetched once is kept in [dir] and used from there at every later start, so the map never waits for the
 * tile host again. The satellite style is in the app and comes from [bundled]. [get] fetches a URL's text, or gives
 * null when that failed.
 */
class StyleDocs(
    private val dir: File,
    private val bundled: (String) -> String,
    private val clock: () -> Long = System::currentTimeMillis,
    private val get: suspend (String) -> String?,
) {
    /** The document already on the phone, or null when [style] has never been fetched. */
    suspend fun saved(style: MapStyle): String? = withContext(Dispatchers.IO) {
        if (style.url == null) return@withContext bundled(style.file)
        runCatching { File(dir, style.file).readText() }.getOrNull()?.takeIf(::isStyle)
    }

    /** Fetches the document and keeps it. Tries until it has one, waiting [RETRY_FIRST_MS] and then ever longer, up to [RETRY_MAX_MS]. */
    suspend fun fetched(style: MapStyle): String {
        var wait = RETRY_FIRST_MS
        while (true) {
            fetchOnce(style)?.let { return it }
            delay(wait)
            wait = (wait * 2).coerceAtMost(RETRY_MAX_MS)
        }
    }

    /** Fetches the document again for the next start, when the one kept is over a day old, as long as the host lets it be cached. */
    suspend fun refresh(style: MapStyle) {
        if (style.url == null) return
        val age = clock() - withContext(Dispatchers.IO) { File(dir, style.file).lastModified() }
        if (age !in 0..FRESH_MS) fetchOnce(style)
    }

    private suspend fun fetchOnce(style: MapStyle): String? {
        // A hotel's sign-in page answers 200 as well: only a style is taken, and only a style is kept.
        val text = style.url?.let { get(it) }?.takeIf(::isStyle) ?: return null
        withContext(Dispatchers.IO) {
            runCatching {
                dir.mkdirs()
                val part = File(dir, "${style.file}.part")
                part.writeText(text)
                part.renameTo(File(dir, style.file))
            }
        }
        return text
    }

    companion object {
        const val RETRY_FIRST_MS = 2_000L
        const val RETRY_MAX_MS = 30_000L
        const val FRESH_MS = 24 * 3_600_000L
    }
}

/** True for the text of a map style: JSON of version 8 with at least one layer. */
internal fun isStyle(text: String): Boolean = try {
    JSONObject(text).let { it.optInt("version") == 8 && (it.optJSONArray("layers")?.length() ?: 0) > 0 && it.optJSONObject("sources") != null }
} catch (_: Exception) {
    false
}

/**
 * What stands in for a style whose document has not arrived: its plain background, for the aircraft to be drawn on.
 * It names the label fonts, so callsigns appear as soon as the fonts do.
 */
fun plainStyle(style: MapStyle): String = String.format(
    Locale.US,
    """{"version":8,"glyphs":"%s","sources":{},"layers":[{"id":"background","type":"background","paint":{"background-color":"%s"}}]}""",
    GLYPHS_URL,
    style.ground,
)

private const val GLYPHS_URL = "https://tiles.openfreemap.org/fonts/{fontstack}/{range}.pbf"

/**
 * What happens to the aircraft while a style is put on the map. A switch from one style to another is hidden behind a
 * still of the old one until the new one has drawn its tiles, for at most [COVER_MS]. The new style gets the aircraft
 * once, so they are on it when the still goes, and is then left alone: each push re-tiles their source, and a frame
 * only counts as fully drawn when no source is mid-update. Without a still there is nothing to wait behind: the
 * aircraft are drawn at once and the tiles fill in under them.
 */
internal class StyleGate {
    private var covering: MapStyle? = null
    private var pushed = false

    fun begin(style: MapStyle?, covered: Boolean) {
        covering = style.takeIf { covered }
        pushed = false
    }

    /** The aircraft were handed to the style on the map. */
    fun aircraftPushed() {
        pushed = true
    }

    val holdsAircraft: Boolean get() = covering != null && pushed

    /** Every tile of [style] is drawn, or its time is up. True when the still over it is to go. */
    fun lift(style: MapStyle?): Boolean {
        if (covering == null || covering != style) return false
        covering = null
        return true
    }

    companion object {
        const val COVER_MS = 3_000L
    }
}
