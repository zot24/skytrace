package com.zot24.skytrace

import java.text.NumberFormat
import java.util.Locale

/**
 * The aircraft on the part of the map the screen shows: in the air, and on the ground (parked or taxiing).
 * [estimated] are the ones the backend no longer hears and places by reckoning; they are not among the flying.
 */
data class ShownCount(val flying: Int, val ground: Int, val estimated: Int = 0)

/** The feed answers every five seconds or so. Past this long without an answer, the header says it is waiting. */
const val LATE_REPLY_MS = 20_000L

/**
 * What the header counts: every aircraft of [planes] inside [view], whether the map draws it as an icon, folds it
 * into a parked marker or thins it out of a crowd. It counts what the map holds, old fixes and resting aircraft
 * included, so a late reply does not empty it while the aircraft are still drawn.
 *
 * With [counted], each airport's ground as the backend counted it, the ground is what the airports' markers say:
 * every counted airport inside [view] adds its count, and an aircraft of [planes] standing at a counted airport, as
 * [airports] places it, is not counted again. The rows hold only the 200 parked aircraft nearest the centre, so
 * without this the header said fewer than the markers under it. Pass [counted] only where the map draws airports
 * as markers: closer in, an airport's stands spill past the edge of the screen and its whole count is too many.
 */
fun countShown(
    planes: List<VisiblePlane>,
    view: ViewBox?,
    counted: Map<String, GroundAirport>? = null,
    airports: AirportGrid? = null,
): ShownCount {
    var flying = 0
    var ground = 0
    var estimated = 0
    val known = if (airports == null) null else counted
    for (plane in planes) {
        if (view != null && !inView(view, plane.lat, plane.lon)) continue
        if (plane.estimate != null) {
            estimated += 1
        } else if (!isGrounded(plane)) {
            flying += 1
        } else if (known == null || airports?.nearest(plane.lat, plane.lon, COUNTED_AIRPORT_NM)?.icao !in known) {
            ground += 1
        }
    }
    if (known != null) {
        for (airport in known.values) if (view == null || inView(view, airport.lat, airport.lon)) ground += airport.total
    }
    return ShownCount(flying, ground, estimated)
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
 *
 * While a flight is replayed the line names it, as [replaying], in place of the counts: the map then shows a past
 * flight, and "38 on ground" alone read as if that were all there was to it.
 */
fun headerLine(shown: ShownCount, source: String, late: Boolean, replaying: String? = null): String {
    val n = NumberFormat.getIntegerInstance(Locale.US)
    val parts = listOfNotNull(
        shown.flying.takeIf { it > 0 }?.let { "${n.format(it)} flying" },
        shown.estimated.takeIf { it > 0 }?.let { "${n.format(it)} estimated" },
        shown.ground.takeIf { it > 0 }?.let { "${n.format(it)} on ground" },
    )
    val counts = when {
        replaying != null -> if (replaying.isBlank()) "Replaying a flight" else "Replaying $replaying"
        parts.isEmpty() -> "No aircraft in view"
        else -> parts.joinToString(" · ")
    }
    val named = source.endsWith("stale") || source == "connecting" || source == "feed unavailable"
    return "$counts · ${if (late && !named) "updating…" else source}"
}

/**
 * The feed's name for the header after an area reply. [answered] is a 2xx reply that is not marked stale, and
 * [src] the feed it names. Such a reply is the feed's word even when it lists nobody: over Argentina at night the
 * backend answers with no aircraft, and the header read "feed unavailable" for it, as if nothing had answered.
 * Any other reply leaves what is held as it was, so the name [before] is marked stale: see [staleSource].
 */
fun sourceAfterReply(answered: Boolean, src: String, before: String, tracked: Int): String =
    if (answered && src != "none") src.ifBlank { SOURCE_NAME }
    else staleSource(src.takeIf { it.isNotBlank() && it != "none" } ?: before, tracked)

/** The feed's name once it stopped answering: "skytrace · stale" while [tracked] aircraft are still held, and "feed unavailable" with none. */
fun staleSource(label: String, tracked: Int): String {
    val base = label.removeSuffix(" · stale")
    return if (tracked > 0 && base.isNotBlank() && base != "connecting" && base != "feed unavailable") "$base · stale" else "feed unavailable"
}
