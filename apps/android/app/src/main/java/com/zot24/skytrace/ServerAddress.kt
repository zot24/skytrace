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
 * What is known of the saved address. A release before this one saved whatever was typed: `https://api.adsb.lol`,
 * or any other server. So a saved address counts only once its `/health` answered as a Skytrace backend, and the
 * answer is kept beside it as the verdict: see [serverVerdict].
 */
enum class SavedServer {
    /** Nothing saved, or the default itself. */
    DEFAULT,
    /** An ADS-B feed's host. Never asked anything. */
    FEED,
    /** It answered `/health` as a Skytrace backend, when it was typed or at a start since. */
    BACKEND,
    /** Its `/health` answered, and not as a Skytrace backend. Never asked again. */
    NOT_BACKEND,
    /** Saved by an earlier release and not asked yet. Its `/health` is asked once, and nothing else until it passes. */
    UNASKED,
}

/** The verdict kept for [base]: whether its `/health` answered as a Skytrace backend. */
fun serverVerdict(base: String, backend: Boolean): String = (if (backend) "ok " else "no ") + base

fun savedServer(saved: String?, verdict: String?): SavedServer = when {
    saved.isNullOrBlank() || saved == DEFAULT_BASE -> SavedServer.DEFAULT
    isFeedHost(saved) -> SavedServer.FEED
    verdict == serverVerdict(saved, true) -> SavedServer.BACKEND
    verdict == serverVerdict(saved, false) -> SavedServer.NOT_BACKEND
    else -> SavedServer.UNASKED
}

/**
 * The address to ask: the saved one when it is known to be a Skytrace backend, and the default otherwise. So a
 * server that is not a backend gets no request for aircraft, routes or anything else.
 */
fun serverFor(saved: String?, verdict: String?): String =
    if (saved != null && savedServer(saved, verdict) == SavedServer.BACKEND) saved else DEFAULT_BASE

/** What About says when the saved address was set aside for the default. Null when it is in use, or is the default. */
fun savedNote(saved: String?, verdict: String?): String? {
    val host = saved?.let(::serverHost).orEmpty()
    val default = serverHost(DEFAULT_BASE)
    return when (savedServer(saved, verdict)) {
        SavedServer.DEFAULT, SavedServer.BACKEND -> null
        SavedServer.FEED -> "The saved address $host is an ADS-B feed. Skytrace no longer reads feeds itself, so it uses $default."
        SavedServer.NOT_BACKEND -> "The saved address $host is not a Skytrace backend, so Skytrace uses $default and asks $host nothing more."
        SavedServer.UNASKED -> "Asking the saved address $host whether it is a Skytrace backend. Until it answers, Skytrace uses $default."
    }
}

/** What About says when the saved address did not answer its one `/health` request of this start. */
fun savedSilentNote(saved: String): String =
    "Nothing answered at the saved address ${serverHost(saved)}, so Skytrace uses ${serverHost(DEFAULT_BASE)}. It is asked again the next time the app starts."

/**
 * The verdict on a saved address from the reply of its `/health`, the status and body: see [serverVerdict]. Null
 * when nothing answered, or the server failed, which says nothing about what it is and is asked again at the next start.
 */
fun savedVerdict(saved: String, reply: Pair<Int, String>?): String? = when {
    reply == null || reply.first >= 500 -> null
    else -> serverVerdict(saved, reply.first in 200..299 && isSkytraceHealth(reply.second))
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
