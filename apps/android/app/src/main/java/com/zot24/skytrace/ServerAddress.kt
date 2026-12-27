package com.zot24.skytrace

import org.json.JSONObject
import java.util.Locale

/**
 * The server address the app talks to. It is always a Skytrace backend: the app never reads an ADS-B feed itself.
 * Polling the feeds, caching their replies and everything worked out from them happen in the backend.
 */

/** Hosts of ADS-B feeds, each with its subdomains. None of them is ever taken as the server address. */
private val FEED_HOSTS = listOf(
    "adsb.lol",
    "adsb.fi",
    "adsb.one",
    "adsbexchange.com",
    "airplanes.live",
    "flyitalyadsb.com",
    "opensky-network.org",
)

/** The host of [base], lower case, without port or path. */
fun serverHost(base: String): String =
    base.substringAfter("://").substringBefore('/').substringBefore('?').substringBefore('#').substringAfterLast('@').substringBefore(':').lowercase(Locale.US)

/** True when [base] names an ADS-B feed's own host, such as `api.adsb.lol`. */
fun isFeedHost(base: String): Boolean {
    val host = serverHost(base).trimEnd('.')
    return FEED_HOSTS.any { host == it || host.endsWith(".$it") }
}

/** What a person typed, as an address: the default when blank, `http://` put before a bare host, no trailing slash. */
fun cleanServer(raw: String): String {
    val trimmed = raw.trim().ifBlank { DEFAULT_BASE }
    val withScheme = if (trimmed.startsWith("http://") || trimmed.startsWith("https://")) trimmed else "http://$trimmed"
    return withScheme.trimEnd('/')
}

/** Why [base] is refused before anything is asked of it, in words for About. Null when it may be asked. */
fun feedRefusal(base: String): String? =
    if (isFeedHost(base)) {
        "${serverHost(base)} is an ADS-B feed, not a Skytrace backend. Skytrace reads feeds only through its backend, so this address was not saved."
    } else {
        null
    }

/**
 * The address to use for a saved one: the saved address, or the default when it is blank or names a feed. A release
 * before this one took `https://api.adsb.lol` as the address, and a phone can still hold it.
 */
fun serverFor(saved: String?): String = saved?.ifBlank { null }?.takeUnless { isFeedHost(it) } ?: DEFAULT_BASE

/** What About says when the saved address is a feed's and was set aside. Null otherwise. */
fun savedFeedNote(saved: String?): String? =
    saved?.takeIf { it.isNotBlank() && isFeedHost(it) }?.let {
        "The saved address ${serverHost(it)} is an ADS-B feed. Skytrace no longer reads feeds itself, so it uses ${serverHost(DEFAULT_BASE)}."
    }

fun healthUrl(base: String): String = "${base.trimEnd('/')}/health"

/**
 * True for the body of a Skytrace backend's `/health`: `ok` as a boolean, the server's `now_ms`, and the counts
 * `tracked` and `live`. A feed, a web page or another API has no such reply.
 */
fun isSkytraceHealth(text: String): Boolean {
    val body = try {
        JSONObject(text)
    } catch (_: Exception) {
        return false
    }
    return body.opt("ok") is Boolean && body.optLong("now_ms", 0L) > 0L && body.opt("tracked") is Number && body.opt("live") is Number
}

/**
 * Why the server at [base] is not taken after its `/health` was asked, in words for About. Null when it answered as
 * a Skytrace backend. [reply] is the status and body, or null when nothing answered.
 */
fun healthRefusal(base: String, reply: Pair<Int, String>?): String? {
    val host = serverHost(base)
    return when {
        reply == null -> "Nothing answered at $host, so this address was not saved."
        reply.first !in 200..299 -> "$host is not a Skytrace backend: its /health answered HTTP ${reply.first}. This address was not saved."
        !isSkytraceHealth(reply.second) -> "$host is not a Skytrace backend: its /health is not a Skytrace reply. This address was not saved."
        else -> null
    }
}
