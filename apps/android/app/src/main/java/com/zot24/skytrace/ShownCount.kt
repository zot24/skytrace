package com.zot24.skytrace

import java.text.NumberFormat
import java.util.Locale

/** The aircraft on the part of the map the screen shows: in the air, and on the ground (parked or taxiing). */
data class ShownCount(val flying: Int, val ground: Int)

/** The feed answers every five seconds or so. Past this long without an answer, the header says it is waiting. */
const val LATE_REPLY_MS = 20_000L

/**
 * What the header counts: every aircraft of [planes] inside [view], whether the map draws it as an icon, folds it
 * into a parked marker or thins it out of a crowd. It counts what the map holds, old fixes and resting aircraft
 * included, so a late reply does not empty it while the aircraft are still drawn.
 */
fun countShown(planes: List<VisiblePlane>, view: ViewBox?): ShownCount {
    var flying = 0
    var ground = 0
    for (plane in planes) {
        if (view != null && !inView(view, plane.lat, plane.lon)) continue
        if (isGrounded(plane)) ground += 1 else flying += 1
    }
    return ShownCount(flying, ground)
}

/** A view across the antimeridian comes as west > east. */
internal fun inView(view: ViewBox, lat: Double, lon: Double): Boolean {
    if (lat < view.south || lat > view.north) return false
    return if (view.west <= view.east) lon >= view.west && lon <= view.east else lon >= view.west || lon <= view.east
}

/** True when a reply has come before, and none for [LATE_REPLY_MS]. */
fun replyIsLate(lastAnswerMs: Long, now: Long): Boolean = lastAnswerMs > 0L && now - lastAnswerMs > LATE_REPLY_MS

/**
 * The line under the app's name: "128 flying · 64 on ground · skytrace". While a reply is [late] the counts stay,
 * and "updating…" stands where the feed's name was; a feed already marked stale keeps saying so.
 */
fun headerLine(shown: ShownCount, source: String, late: Boolean): String {
    val n = NumberFormat.getIntegerInstance(Locale.US)
    val counts = when {
        shown.flying == 0 && shown.ground == 0 -> "No aircraft in view"
        shown.ground == 0 -> "${n.format(shown.flying)} flying"
        shown.flying == 0 -> "${n.format(shown.ground)} on ground"
        else -> "${n.format(shown.flying)} flying · ${n.format(shown.ground)} on ground"
    }
    val named = source.endsWith("stale") || source == "connecting" || source == "feed unavailable"
    return "$counts · ${if (late && !named) "updating…" else source}"
}
