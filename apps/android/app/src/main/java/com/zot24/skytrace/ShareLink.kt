package com.zot24.skytrace

import java.util.Locale

/** Where a `skytrace://` link points. The widget opens them, and so does a shared flight. */
sealed interface AppLink {
    data class AirportLink(val icao: String) : AppLink
    data class AircraftLink(val hex: String) : AppLink
}

private val LINK_HEX = Regex("^~?[0-9a-f]{6}$")
private val LINK_ICAO = Regex("^[A-Z0-9]{3,4}$")

/**
 * `skytrace://airport/EGLL` or `skytrace://aircraft/4ca7b5`. Case, a trailing slash and anything after `?` or `#`
 * are forgiven, since a shared link passes through other apps. Null for anything else.
 */
fun parseAppLink(uri: String?): AppLink? {
    val text = uri?.trim().orEmpty()
    if (!text.startsWith("skytrace://", ignoreCase = true)) return null
    val parts = text.substring("skytrace://".length).substringBefore('?').substringBefore('#').trimEnd('/').split('/')
    if (parts.size != 2) return null
    return when (parts[0].lowercase(Locale.US)) {
        "airport" -> parts[1].uppercase(Locale.US).takeIf { LINK_ICAO.matches(it) }?.let { AppLink.AirportLink(it) }
        "aircraft" -> parts[1].lowercase(Locale.US).takeIf { LINK_HEX.matches(it) }?.let { AppLink.AircraftLink(it) }
        else -> null
    }
}

/** The link that opens [hex] in the app. Null for an address that is not one. */
fun aircraftLink(hex: String): String? {
    val id = hex.trim().lowercase(Locale.US)
    return if (LINK_HEX.matches(id)) "skytrace://aircraft/$id" else null
}

/**
 * What a share sends: the flight in plain words, readable by someone without the app, then the link that opens
 * it in the app. [route] is a label such as "DUB → STN", or null when the route is unknown.
 */
fun shareText(detail: PlaneDetail, route: String?): String {
    val lines = ArrayList<String>(4)
    val id = listOf(detail.reg, detail.type).filter { it.isNotBlank() && it != "—" && it != detail.title }
    lines.add(if (id.isEmpty()) detail.title else "${detail.title} · ${id.joinToString(" · ")}")
    route?.trim()?.takeIf { it.isNotEmpty() }?.let { lines.add(it) }
    val where = "%.4f, %.4f".format(Locale.US, detail.lat, detail.lon)
    lines.add(
        when {
            detail.resting -> "Last heard at $where"
            detail.onGround -> "On the ground at $where"
            else -> "At $where · ${detail.altitude} · ${detail.speed}"
        },
    )
    aircraftLink(detail.hex)?.let { lines.add("Open in Skytrace: $it") }
    return lines.joinToString("\n")
}
