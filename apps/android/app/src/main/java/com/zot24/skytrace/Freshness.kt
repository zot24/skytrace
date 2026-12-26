package com.zot24.skytrace

/** Full opacity up to here. adsb.lol stops sending a position at 60 s. */
const val FRESH_MS = 30_000L
const val DROP_MS = 60_000L
/** About two polls: within this the fix is the latest the feed has; past it the drawn position is dead-reckoned. */
const val LIVE_MS = 12_000L
/** Past [FRESH_MS] a plane steps down to [FADED_FROM], so it reads as old at once, then sinks to [FADED_TO]. */
const val FADED_FROM = 0.45f
const val FADED_TO = 0.2f

data class Freshness(val ageMs: Long, val opacity: Float, val live: Boolean, val fresh: Boolean)

/** Null once the fix is too old to draw. */
fun freshness(ageMs: Long): Freshness? {
    val age = ageMs.coerceAtLeast(0L)
    if (age >= DROP_MS) return null
    val opacity = if (age <= FRESH_MS) 1f else FADED_FROM - (FADED_FROM - FADED_TO) * (age - FRESH_MS) / (DROP_MS - FRESH_MS).toFloat()
    return Freshness(age, opacity, live = age <= LIVE_MS, fresh = age <= FRESH_MS)
}

/**
 * The sheet's line for an aircraft the backend places by reckoning: "Estimated position · last heard 1 h 12 min ago",
 * or "last heard 14 min ago" under an hour.
 */
fun estimatedLabel(lastHeardMs: Long, nowMs: Long): String = "Estimated position · last heard ${span(nowMs - lastHeardMs)} ago"

/**
 * How far to trust it: "within about 460 km · towards LHR". The radius is in whole km, to the nearest 10 from 100 km
 * up, and left out when the backend gave none; so is the destination. Null when neither is known.
 */
fun estimatedNote(estimate: Estimate): String? {
    val km = estimate.errM / 1000.0
    val within = when {
        !km.isFinite() || km <= 0.0 -> null
        km >= 100.0 -> "within about ${java.text.NumberFormat.getIntegerInstance(java.util.Locale.US).format(Math.round(km / 10.0) * 10)} km"
        else -> "within about ${Math.round(km).coerceAtLeast(1L)} km"
    }
    val towards = estimate.destination.trim().takeIf { it.isNotEmpty() }?.let { "towards $it" }
    return listOfNotNull(within, towards).joinToString(" · ").ifEmpty { null }
}

/**
 * The dashed line of an estimated aircraft: from where it was last heard to where the backend puts it now, along
 * the great circle. It is the only line drawn over that silence. Empty for an aircraft that is heard.
 */
fun estimateGap(plane: VisiblePlane?): List<List<Pair<Double, Double>>> {
    val estimate = plane?.estimate ?: return emptyList()
    return routeLine(listOf(estimate.lastLat to estimate.lastLon, plane.lat to plane.lon))
}

fun seenLabel(f: Freshness): String = "seen ${f.ageMs / 1000}s ago · " + if (f.live) "live" else "estimated"
