package com.zot24.skytrace

import java.time.Instant
import java.time.OffsetDateTime
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter
import java.time.format.DateTimeParseException
import java.time.format.ResolverStyle
import java.util.Locale

/**
 * Where a link points. The widget opens `skytrace://` links. A shared flight is an `https://` link to the web
 * app, which this app opens too.
 */
sealed interface AppLink {
    /** [icao] is an ICAO code, or an IATA one from a web link. */
    data class AirportLink(val icao: String) : AppLink
    /** [flightId] is the flight a web link names, `flight/{id}`: null for a link to the aircraft itself. */
    data class AircraftLink(val hex: String, val flightId: String? = null) : AppLink
    /** A past moment, `at/{time}`, with the aircraft or the flight that was open then and the [place] the map showed. */
    data class PastLink(val atMs: Long, val hex: String? = null, val flightId: String? = null, val place: CameraJump? = null) : AppLink
}

/** Where the web app is served. Its links carry what is open after the `#`, so the server never sees it. */
const val WEB_HOST = "skytrace.skylog.lat"

private val LINK_HEX = Regex("^~?[0-9a-f]{6}$")
private val LINK_ICAO = Regex("^[A-Z0-9]{3,4}$")
private val LINK_LEG = Regex("^(~?[0-9a-f]{6})-[0-9]{1,15}$")
/** An airport in a web link: an ICAO or IATA code, or an OurAirports ident such as `US-0571`. */
private val LINK_WEB_AIRPORT = Regex("^[A-Z0-9-]{2,8}$")
private val LINK_NUMBER = Regex("^-?[0-9]+(\\.[0-9]+)?$")

/**
 * `skytrace://airport/EGLL` or `skytrace://aircraft/4ca7b5`, or a web app link such as
 * `https://skytrace.skylog.lat/#7.00/51.2346/-0.1234/ac/4ca7b5`. Case, a trailing slash and, on a `skytrace://`
 * link, anything after `?` or `#` are forgiven, since a shared link passes through other apps. Null for anything else.
 */
fun parseAppLink(uri: String?): AppLink? {
    val text = uri?.trim().orEmpty()
    if (!text.startsWith("skytrace://", ignoreCase = true)) return parseWebLink(text)
    val parts = text.substring("skytrace://".length).substringBefore('?').substringBefore('#').trimEnd('/').split('/')
    if (parts.size != 2) return null
    return when (parts[0].lowercase(Locale.US)) {
        "airport" -> airportLink(parts[1])
        "aircraft" -> parts[1].lowercase(Locale.US).takeIf { LINK_HEX.matches(it) }?.let { AppLink.AircraftLink(it) }
        else -> null
    }
}

private fun airportLink(code: String): AppLink? = code.uppercase(Locale.US).takeIf { LINK_ICAO.matches(it) }?.let { AppLink.AirportLink(it) }

/**
 * The web app's scheme, from its `src/link.ts`: an optional `zoom/lat/lon`, then the one thing that is open.
 * `at/{time}` before it opens the map at that past moment. `ac/{hex}` and `apt/{code}` open here as they do there. `flight/{id}` opens the aircraft that flew it, or the
 * flight itself, as a replay, when that aircraft is neither heard nor parked anywhere. The map
 * position and the web app's other views (`cs/`, `stats`, `alerts`) have no counterpart: see [linkForBrowser].
 * Only the web app's own host is taken, whatever the path: the intent filter hands over nothing else.
 */
private fun parseWebLink(text: String): AppLink? {
    val parts = webLinkParts(text) ?: return null
    val at = if (isPosition(parts)) 3 else 0
    if (parts.getOrNull(at) == "at") return pastLink(parts, at)
    val value = parts.getOrNull(at + 1).orEmpty()
    return when (parts.getOrNull(at)) {
        "ac" -> value.lowercase(Locale.US).takeIf { LINK_HEX.matches(it) }?.let { AppLink.AircraftLink(it) }
        "apt" -> value.uppercase(Locale.US).takeIf { LINK_WEB_AIRPORT.matches(it) }?.let { AppLink.AirportLink(it) }
        "flight" -> LINK_LEG.matchEntire(value.lowercase(Locale.US))?.let { AppLink.AircraftLink(it.groupValues[1], it.value) }
        else -> null
    }
}

/** UTC, so a link names the same moment wherever it is opened. Strict: the 30th of February is no moment. */
private val LINK_MOMENT = DateTimeFormatter.ofPattern("uuuu-MM-dd'T'HH:mm[:ss]X", Locale.US).withResolverStyle(ResolverStyle.STRICT)
private val LINK_MOMENT_SHAPE = Regex("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}(:[0-9]{2})?Z$")

/** `at/{time}`, at [at] of [parts], and what was open then. */
private fun pastLink(parts: List<String>, at: Int): AppLink? {
    // A browser, or an app the link went through, may have escaped its colons.
    val time = parts.getOrNull(at + 1).orEmpty().replace("%3A", ":", ignoreCase = true).uppercase(Locale.US)
    if (!LINK_MOMENT_SHAPE.matches(time)) return null
    val moment = try {
        OffsetDateTime.parse(time, LINK_MOMENT).toInstant().toEpochMilli()
    } catch (_: DateTimeParseException) {
        return null
    }
    val value = parts.getOrNull(at + 3).orEmpty().lowercase(Locale.US)
    return AppLink.PastLink(
        moment,
        hex = value.takeIf { parts.getOrNull(at + 2) == "ac" && LINK_HEX.matches(it) },
        flightId = value.takeIf { parts.getOrNull(at + 2) == "flight" && LINK_LEG.matches(it) },
        place = if (at == 3) CameraJump(parts[1].toDouble(), parts[2].toDouble(), parts[0].toDouble()) else null,
    )
}

/** The link to a past moment, as the web app writes it: what the map showed, the moment to the second, and the aircraft open then. */
fun momentWebLink(atMs: Long, view: CameraJump?, hex: String?): String {
    val time = Instant.ofEpochSecond(Math.floorDiv(atMs, 1_000L)).atOffset(ZoneOffset.UTC)
    val place = view?.let { "%.2f/%.4f/%.4f".format(Locale.US, it.zoom, it.lat, it.lon) }.orEmpty()
    val moment = time.format(DateTimeFormatter.ofPattern(if (time.second == 0) "uuuu-MM-dd'T'HH:mm'Z'" else "uuuu-MM-dd'T'HH:mm:ss'Z'", Locale.US))
    val open = hex?.trim()?.lowercase(Locale.US)?.takeIf { LINK_HEX.matches(it) }?.let { "/ac/$it" }.orEmpty()
    return "https://$WEB_HOST/#$place/at/$moment$open"
}

/** The parts after the `#` of a link to the web app's host. Null for any other text, empty for a link without any. */
private fun webLinkParts(text: String): List<String>? {
    val rest = when {
        text.startsWith("https://", ignoreCase = true) -> text.substring(8)
        text.startsWith("http://", ignoreCase = true) -> text.substring(7)
        else -> return null
    }
    if (!rest.substringBefore('/').substringBefore('#').substringBefore('?').equals(WEB_HOST, ignoreCase = true)) return null
    return rest.substringAfter('#', "").split('/').filter { it.isNotEmpty() }
}

/**
 * The link itself when it is one to the web app that opens something this app cannot show: a flight number, the
 * statistics, the emergencies, a place on the map. The manifest's filter cannot see what follows the `#`, so the
 * app is offered every link to the web app, and has to pass these on to a browser instead of swallowing them. Null
 * for a link the app opens, for one that names nothing, where the app just opens, and for any other text.
 */
fun linkForBrowser(uri: String?): String? {
    val text = uri?.trim().orEmpty()
    val parts = webLinkParts(text) ?: return null
    return text.takeIf { parts.isNotEmpty() && parseWebLink(text) == null }
}

/** Whether a link starts with `zoom/lat/lon`, by the web app's rule: zoom 0 to 22, and a place on the Earth. */
private fun isPosition(parts: List<String>): Boolean {
    if (parts.size < 3 || !parts.take(3).all { LINK_NUMBER.matches(it) }) return false
    val (zoom, lat, lon) = parts.take(3).map { it.toDouble() }
    return zoom in 0.0..22.0 && lat in -90.0..90.0 && lon in -180.0..180.0
}

/** The `skytrace://` link that opens [hex] in the app, which the widget uses. Null for an address that is not one. */
fun aircraftLink(hex: String): String? {
    val id = hex.trim().lowercase(Locale.US)
    return if (LINK_HEX.matches(id)) "skytrace://aircraft/$id" else null
}

/**
 * The link a share sends: the web app, centred on the aircraft with it open. Anyone can open it in a browser, and
 * a phone with this app can open it here. Null for an address that is not one.
 */
fun aircraftWebLink(hex: String, lat: Double, lon: Double, zoom: Double): String? {
    val id = hex.trim().lowercase(Locale.US)
    if (!LINK_HEX.matches(id) || !lat.isFinite() || !lon.isFinite()) return null
    return "https://%s/#%.2f/%.4f/%.4f/ac/%s".format(Locale.US, WEB_HOST, zoom, lat, lon, id)
}

/**
 * What a share sends: the flight in plain words, readable without opening anything, then the link to it.
 * [route] is a label such as "DUB → STN", or null when the route is unknown.
 */
fun shareText(detail: PlaneDetail, route: String?): String {
    val lines = ArrayList<String>(4)
    val id = listOf(detail.reg, detail.type).filter { it.isNotBlank() && it != "—" && it != detail.title }
    lines.add(if (id.isEmpty()) detail.title else "${detail.title} · ${id.joinToString(" · ")}")
    route?.trim()?.takeIf { it.isNotEmpty() }?.let { lines.add(it) }
    val where = "%.4f, %.4f".format(Locale.US, detail.lat, detail.lon)
    lines.add(
        when {
            detail.estimated -> "Estimated position, not heard now: near $where"
            detail.resting -> "Last heard at $where"
            detail.onGround -> "On the ground at $where"
            else -> "At $where · ${detail.altitude} · ${detail.speed}"
        },
    )
    // The zoom the app itself opens an aircraft at: close for one on the ground, wide for one in the air.
    aircraftWebLink(detail.hex, detail.lat, detail.lon, if (detail.onGround || detail.resting) 11.0 else 7.0)?.let { lines.add("Track it on Skytrace: $it") }
    return lines.joinToString("\n")
}
