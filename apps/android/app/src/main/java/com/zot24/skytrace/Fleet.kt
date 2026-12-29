package com.zot24.skytrace

import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.sin

const val EASE_MS = 1_000L

data class PlaneRow(
    val hex: String,
    val callsign: String,
    val lat: Double,
    val lon: Double,
    val altFt: Double,
    val gsKt: Double,
    val trackDeg: Double,
    val typeCode: String,
    val reg: String,
    val category: String,
    /** When the feed fixed this position, epoch ms; 0 means "as of this poll". */
    val fixAtMs: Long = 0L,
    /** Since when a Skytrace backend has held this aircraft parked on the ground, epoch ms; 0 when it does not say. */
    val parkedSinceMs: Long = 0L,
    /** Where a Skytrace backend says a parked aircraft stands: an airport, heliport or airfield. Null when it does not say. */
    val place: LegAirport? = null,
    /** Climb or descent in ft/min, barometric when the feed has it; null when the row does not say. */
    val vertRateFpm: Double? = null,
    /** The four-digit transponder code, or blank. */
    val squawk: String = "",
    /** The feed's emergency status, such as "general" or "nordo"; blank for none. */
    val emergency: String = "",
    /** In the air by the feed's word, but it gave no altitude, so [altFt] is 0 and must not be read as on the ground. */
    val airborneNoAlt: Boolean = false,
    /** The backend's own word that the aircraft is on the ground: an `alt_baro` of "ground". */
    val ground: Boolean = false,
    /** Set when the position is the backend's reckoning and not a fix; [fixAtMs] is then when it was last heard. */
    val estimate: Estimate? = null,
)

/**
 * What the backend says of an aircraft it no longer hears and places by reckoning towards [destination], an
 * airport's code or blank. [lastHeardMs] is in the phone's clock. [errM] is how far off the position may be, in
 * metres; 0 when the backend does not say.
 */
data class Estimate(val lastHeardMs: Long, val lastLat: Double, val lastLon: Double, val errM: Double, val destination: String)

/** On the ground as far as the row says: [isOnGround], except for a row the feed holds in the air without an altitude. */
fun rowOnGround(row: PlaneRow): Boolean = !row.airborneNoAlt && isOnGround(row.altFt, row.gsKt)

data class TrailPoint(val lon: Double, val lat: Double, val altFt: Double)

data class VisiblePlane(
    val hex: String,
    val callsign: String,
    val typeCode: String,
    val reg: String,
    val altFt: Double,
    val gsKt: Double,
    val trackDeg: Double,
    val lat: Double,
    val lon: Double,
    val opacity: Float,
    val silhouette: Silhouette,
    /** Last fix, held in place. The aircraft stopped emitting. */
    val resting: Boolean = false,
    /** Set on a resting aircraft that the backend holds as parked, epoch ms; 0 otherwise. */
    val parkedSinceMs: Long = 0L,
    /** Where the backend says a parked aircraft stands; see [PlaneRow.place]. */
    val place: LegAirport? = null,
    val vertRateFpm: Double? = null,
    val squawk: String = "",
    val emergency: String = "",
    /** The feed's own word that it is on the ground; see [PlaneRow.ground]. */
    val ground: Boolean = false,
    /** Set when [lat] and [lon] are the backend's reckoning, not a fix: drawn dim, and never taken as a measurement. */
    val estimate: Estimate? = null,
)

fun project(lat0: Double, lon0: Double, gsKt: Double, trackDeg: Double, dtSec: Double): Pair<Double, Double> {
    if (dtSec == 0.0 || gsKt <= 0.0) return lat0 to lon0
    val distNm = gsKt * (dtSec / 3600.0)
    val rad = Math.toRadians(trackDeg)
    val dLat = distNm * cos(rad) / 60.0
    val cosLat = cos(Math.toRadians(lat0))
    val dLon = distNm * sin(rad) / (60.0 * max(0.15, abs(cosLat)))
    var lat = lat0 + dLat
    var lon = lon0 + dLon
    if (lat > 85.0) lat = 85.0
    if (lat < -85.0) lat = -85.0
    while (lon > 180.0) lon -= 360.0
    while (lon < -180.0) lon += 360.0
    return lat to lon
}

internal data class Craft(
    val row: PlaneRow,
    val fixAtMs: Long,
    val anchorLat: Double,
    val anchorLon: Double,
    val anchorTrack: Double,
    val anchorAtMs: Long,
)

internal const val REST_OPACITY = 0.55f
/** How long an aircraft a search or a favourite's lookup put on the map at its last fix is held there. */
internal const val REST_KEEP_MS = 18L * 60L * 60L * 1000L
internal const val REST_CAP = 400
/**
 * How long an aircraft that went quiet on the ground rests on the app's own word. The backend lists the parked
 * aircraft itself: it parks one after 3 minutes of silence on the ground, or 5 minutes standing, and its next reply
 * then lists it. One it still does not list after this long is not known to be there: it took off or
 * taxied on while this app was not looking.
 */
internal const val REST_BRIDGE_MS = 6L * 60L * 1000L
/** An estimated aircraft is as dim as a fix past [FRESH_MS], so it is not taken for one being heard. */
internal const val ESTIMATE_OPACITY = FADED_FROM
/** The backend stops estimating 8 hours after the last fix. One held past that, as a favourite is, has no reply behind it. */
internal const val ESTIMATE_KEEP_MS = 8L * 60L * 60L * 1000L + 10L * 60L * 1000L

class Fleet {
    private var craft = LinkedHashMap<String, Craft>()
    private var resting = LinkedHashMap<String, Craft>()
    private var kept = emptySet<String>()
    private val trails = HashMap<String, ArrayDeque<Pair<TrailPoint, Long>>>()
    private val deadScratch = ArrayList<String>(8)

    /** Favourites stay on the map when the area feed no longer lists them, until their own poll says they went quiet. */
    fun keep(ids: Set<String>) {
        kept = ids
    }

    fun accept(rows: List<PlaneRow>, now: Long, fresh: Boolean) {
        if (!fresh) {
            if (craft.isEmpty()) {
                for (row in rows) putNew(row, now)
            }
            return
        }
        val next = merge(craft, rows, now, kept, resting)
        install(next.live, next.resting)
    }

    /**
     * Updates only [rows], and parks [missing] at their last fix.
     * An area poll must not use this: it would leave the rest of the sky in place, which is the point for favourites.
     *
     * A row with an [Estimate], from a search or a lookup, is held among the resting as [merge] holds one, unless
     * the aircraft is being heard: a fix new enough to draw wins over its estimate.
     */
    fun upsert(rows: List<PlaneRow>, now: Long, missing: Set<String>): Set<String> {
        val parked = LinkedHashSet<String>()
        for (row in rows) {
            if (row.hex.isEmpty()) continue
            // A lookup's old fix says nothing newer than the estimate the area replies give.
            if (row.estimate == null && resting[row.hex]?.row?.estimate != null && now - fixOf(row, now) >= DROP_MS) continue
            if (row.estimate != null) {
                val heard = craft[row.hex]
                if (heard != null && freshness(now - heard.fixAtMs) != null) continue
                craft.remove(row.hex)
                resting[row.hex] = absorb(heard ?: resting[row.hex], row, now)
                continue
            }
            val prior = craft[row.hex] ?: resting.remove(row.hex)
            resting.remove(row.hex)
            craft[row.hex] = absorb(prior, row, now)
        }
        for (hex in missing) {
            val item = craft.remove(hex) ?: continue
            trails.remove(hex)
            resting[hex] = freeze(item)
            parked.add(hex)
        }
        trimResting(now)
        return parked
    }

    /** Drops [hex] when it rests at a last fix, such as a quiet flight a search put on the map. A live one stays. */
    fun forgetResting(hex: String) {
        resting.remove(hex)
    }

    /** An area reply that lists nobody lists no estimated aircraft either: they go, but for [except]. */
    fun forgetEstimates(except: Set<String>) {
        resting.entries.removeAll { (hex, item) -> item.row.estimate != null && hex !in except }
    }

    /** Main thread. A shallow copy, so a background merge never reads a map the frame loop is pruning. */
    internal fun snapshot(): Map<String, Craft> = HashMap(craft)

    internal fun restingSnapshot(): Map<String, Craft> = HashMap(resting)

    /** Main thread. Swaps in a map built by [merge]. */
    internal fun install(next: LinkedHashMap<String, Craft>, restingNext: LinkedHashMap<String, Craft>? = null) {
        craft = next
        if (restingNext != null) resting = restingNext
        trails.keys.retainAll(craft.keys)
    }

    fun tracked(now: Long): Int {
        prune(now)
        return craft.size
    }

    fun freshness(hex: String, now: Long): Freshness? = craft[hex]?.let { freshness(now - it.fixAtMs) }

    fun fixAt(hex: String): Long? = craft[hex]?.fixAtMs ?: resting[hex]?.fixAtMs

    /**
     * True when what is held of [hex] is no longer the feed's word: the area replies stopped listing it, or it
     * rests where this app last heard it and no backend said it is parked there. Its own lookup settles it.
     */
    fun unconfirmed(hex: String, now: Long): Boolean {
        craft[hex]?.let { return now - it.fixAtMs > FRESH_MS }
        return resting[hex]?.let { it.row.parkedSinceMs == 0L && it.row.estimate == null } ?: false
    }

    fun freshCount(now: Long): Int {
        prune(now)
        return craft.values.count { now - it.fixAtMs <= FRESH_MS }
    }

    fun visible(
        now: Long,
        south: Double = -90.0,
        north: Double = 90.0,
        west: Double = -180.0,
        east: Double = 180.0,
        alwaysHex: String? = null,
    ): List<VisiblePlane> {
        prune(now)
        val out = ArrayList<VisiblePlane>(craft.size + resting.size)
        for (item in craft.values) {
            val pose = pose(item, now) ?: continue
            val keep = item.row.hex == alwaysHex || inside(pose.lon, pose.lat, south, north, west, east)
            if (keep) out.add(pose)
        }
        for ((hex, item) in resting) {
            if (hex in craft) continue
            val pose = pose(item, now, resting = true) ?: continue
            val keep = hex == alwaysHex || inside(pose.lon, pose.lat, south, north, west, east)
            if (keep) out.add(pose)
        }
        return out
    }

    /** Prunes once, then poses each hex. Calling one() per hex pruned the whole fleet every time. */
    fun snapshotFor(hexes: Set<String>, now: Long): List<VisiblePlane> {
        prune(now)
        return hexes.mapNotNull { hex ->
            craft[hex]?.let { pose(it, now) } ?: resting[hex]?.let { pose(it, now, resting = true) }
        }
    }

    fun one(hex: String, now: Long): VisiblePlane? {
        prune(now)
        val live = craft[hex]
        if (live != null) return pose(live, now)
        val parked = resting[hex] ?: return null
        return pose(parked, now, resting = true)
    }

    private fun prune(now: Long) {
        deadScratch.clear()
        for ((hex, item) in craft) {
            if (freshness(now - item.fixAtMs) == null) deadScratch.add(hex)
        }
        for (index in deadScratch.indices) {
            val hex = deadScratch[index]
            val item = craft.remove(hex) ?: continue
            trails.remove(hex)
            if (hex in kept || isOnGround(item.row.altFt, item.row.gsKt)) resting[hex] = freeze(item)
        }
        trimResting(now)
    }

    private fun trimResting(now: Long) = trimRestingMap(resting, now, kept)

    fun noteTrail(hex: String, lon: Double, lat: Double, altFt: Double, now: Long) {
        val path = trails.getOrPut(hex) { ArrayDeque() }
        val prev = path.lastOrNull()?.first
        if (prev != null) {
            var dLon = abs(prev.lon - lon)
            if (dLon > 180.0) dLon = 360.0 - dLon
            if (dLon + abs(prev.lat - lat) < 0.0015) return
        }
        path.addLast(TrailPoint(lon, lat, altFt) to now)
        while (path.size > 180) path.removeFirst()
    }

    /** With [track], the backend's track of this flight replaces the 150 s stub and leads into the live trail. */
    fun trailSegments(hex: String, now: Long, track: FlightTrack? = null): List<List<TrailPoint>> {
        if (track != null) return joinTrack(hex, now, track)
        val item = craft[hex] ?: return emptyList()
        val pose = pose(item, now) ?: return emptyList()
        val stored = trails[hex].orEmpty()
        val real = ArrayList<TrailPoint>(stored.size + 1)
        for (point in stored) real.add(point.first)
        val tip = TrailPoint(pose.lon, pose.lat, pose.altFt)
        if (real.isEmpty() || !same(real.last(), tip)) real.add(tip)
        val features = ArrayList<List<TrailPoint>>()
        val originT = stored.firstOrNull()?.second ?: item.fixAtMs
        val span = if (stored.isEmpty()) 0L else now - originT
        if (span < 150_000L && item.row.gsKt >= 40.0 && real.isNotEmpty()) {
            val origin = real.first()
            val back = project(origin.lat, origin.lon, item.row.gsKt, item.row.trackDeg, -150.0)
            features.add(listOf(TrailPoint(back.second, back.first, origin.altFt), origin))
        }
        features.addAll(splitAntimeridian(real))
        return features
    }

    /**
     * The track's runs, then the live points newer than its last point, then the plane. A parked plane
     * that stopped emitting ends the line at its last fix. A tail that starts more than [TRACE_GAP_MS]
     * after the track is drawn apart, so a long silence is not bridged by a straight line.
     */
    private fun joinTrack(hex: String, now: Long, track: FlightTrack): List<List<TrailPoint>> {
        val live = craft[hex]
        val tail = ArrayList<TrailPoint>()
        var tailMs = Long.MAX_VALUE
        if (live != null) {
            for ((point, at) in trails[hex].orEmpty()) {
                if (at <= track.lastMs) continue
                if (tail.isEmpty()) tailMs = at
                tail.add(point)
            }
        }
        // An estimated position is no point of the track: the line ends at the last fix. See [estimateGap].
        val parked = if (live == null) resting[hex]?.takeIf { it.row.estimate == null } else null
        val pose = live?.let { pose(it, now) } ?: parked?.let { pose(it, now, resting = true) }
        if (pose != null) {
            val tip = TrailPoint(pose.lon, pose.lat, pose.altFt)
            if (tail.isEmpty()) tailMs = parked?.fixAtMs ?: now
            if (tail.isEmpty() || !same(tail.last(), tip)) tail.add(tip)
        }
        val runs = ArrayList(track.runs)
        val last = runs.lastOrNull()
        if (tail.isNotEmpty()) {
            if (last != null && tailMs - track.lastMs <= TRACE_GAP_MS) {
                val joined = ArrayList<TrailPoint>(last.size + tail.size)
                joined.addAll(last)
                for (point in tail) if (!same(joined.last(), point)) joined.add(point)
                runs[runs.lastIndex] = joined
            } else {
                runs.add(tail)
            }
        }
        val lines = ArrayList<List<TrailPoint>>(runs.size)
        for (run in runs) lines.addAll(splitAntimeridian(run))
        return lines
    }

    private fun putNew(row: PlaneRow, now: Long) {
        if (row.hex.isEmpty()) return
        craft[row.hex] = Craft(row, fixOf(row, now), row.lat, row.lon, row.trackDeg, Long.MIN_VALUE)
    }
}

private fun pose(item: Craft, now: Long, resting: Boolean = false): VisiblePlane? {
    val estimate = item.row.estimate
    if (estimate != null) {
        // Where the backend put it, as it is: the backend already reckoned it forward, and the next reply moves it.
        return VisiblePlane(
            hex = item.row.hex,
            callsign = item.row.callsign,
            typeCode = item.row.typeCode,
            reg = item.row.reg,
            altFt = item.row.altFt,
            gsKt = item.row.gsKt,
            trackDeg = item.row.trackDeg,
            lat = item.row.lat,
            lon = item.row.lon,
            opacity = ESTIMATE_OPACITY,
            silhouette = silhouetteFor(item.row.typeCode, item.row.category),
            estimate = estimate,
        )
    }
    if (resting) {
        return VisiblePlane(
            hex = item.row.hex,
            callsign = item.row.callsign,
            typeCode = item.row.typeCode,
            reg = item.row.reg,
            altFt = item.row.altFt,
            gsKt = 0.0,
            trackDeg = item.row.trackDeg,
            lat = item.row.lat,
            lon = item.row.lon,
            opacity = REST_OPACITY,
            silhouette = silhouetteFor(item.row.typeCode, item.row.category),
            resting = true,
            parkedSinceMs = item.row.parkedSinceMs,
            place = item.row.place.takeIf { item.row.parkedSinceMs > 0L },
            squawk = item.row.squawk,
            emergency = item.row.emergency,
        )
    }
    val opacity = freshness(now - item.fixAtMs)?.opacity ?: return null
    val dt = (now - item.fixAtMs) / 1000.0
    val projected = project(item.row.lat, item.row.lon, item.row.gsKt, item.row.trackDeg, dt)
    val easing = item.anchorAtMs >= 0 && now < item.anchorAtMs + EASE_MS
    val lat: Double
    val lon: Double
    val track: Double
    if (easing) {
        val u = (now - item.anchorAtMs).toDouble() / EASE_MS.toDouble()
        val s = smoothstep(u)
        lat = item.anchorLat + (projected.first - item.anchorLat) * s
        lon = item.anchorLon + (projected.second - item.anchorLon) * s
        track = lerpAngle(item.anchorTrack, item.row.trackDeg, s)
    } else {
        lat = projected.first
        lon = projected.second
        track = item.row.trackDeg
    }
    return VisiblePlane(
        hex = item.row.hex,
        callsign = item.row.callsign,
        typeCode = item.row.typeCode,
        reg = item.row.reg,
        altFt = item.row.altFt,
        gsKt = item.row.gsKt,
        trackDeg = track,
        lat = lat,
        lon = lon,
        opacity = opacity,
        silhouette = silhouetteFor(item.row.typeCode, item.row.category),
        vertRateFpm = item.row.vertRateFpm,
        squawk = item.row.squawk,
        emergency = item.row.emergency,
        ground = item.row.ground,
    )
}

private fun smoothstep(u: Double): Double {
    val x = u.coerceIn(0.0, 1.0)
    return x * x * (3.0 - 2.0 * x)
}

private fun lerpAngle(from: Double, to: Double, t: Double): Double {
    var delta = (to - from) % 360.0
    if (delta > 180.0) delta -= 360.0
    if (delta < -180.0) delta += 360.0
    var value = from + delta * t
    value %= 360.0
    if (value < 0.0) value += 360.0
    return value
}

private fun inside(lon: Double, lat: Double, south: Double, north: Double, west: Double, east: Double): Boolean {
    if (lat < south || lat > north) return false
    return if (west <= east) lon in west..east else lon >= west || lon <= east
}

private fun same(a: TrailPoint, b: TrailPoint): Boolean {
    return abs(a.lon - b.lon) < 1e-6 && abs(a.lat - b.lat) < 1e-6
}

internal fun splitAntimeridian(points: List<TrailPoint>): List<List<TrailPoint>> {
    val lines = ArrayList<List<TrailPoint>>()
    var current = ArrayList<TrailPoint>()
    for (point in points) {
        val prev = current.lastOrNull()
        if (prev != null && abs(prev.lon - point.lon) > 180.0) {
            if (current.size >= 2) lines.add(current)
            current = ArrayList()
        }
        current.add(point)
    }
    if (current.size >= 2) lines.add(current)
    return lines
}

internal data class Merged(val live: LinkedHashMap<String, Craft>, val resting: LinkedHashMap<String, Craft>)

/**
 * Any thread. The fresh-poll half of [Fleet.accept], built from a [Fleet.snapshot].
 *
 * A row the backend marks parked rests at once, however old its last signal. It stays while the area polls list it,
 * since the backend lists every parked aircraft near the view, nearest first. One it stops listing has left, or is
 * out of view, so it goes unless it is a favourite.
 *
 * An aircraft that drops out of the replies while on the ground rests where it was last heard, on the app's own
 * word. That word holds for [REST_BRIDGE_MS] only: by then the backend lists it parked, or it is not known to be
 * there. Without this an aircraft that taxied out and took off while the app was in the background rested at the
 * airport for hours.
 *
 * A row with an [Estimate] is held the way a parked one is, among the resting: drawn where the backend put it for
 * as long as the replies list it, however long ago it was heard, and gone with the first reply that does not. A
 * row that hears the same aircraft wins over its estimate.
 */
internal fun merge(
    base: Map<String, Craft>,
    rows: List<PlaneRow>,
    now: Long,
    keep: Set<String> = emptySet(),
    resting: Map<String, Craft> = emptyMap(),
): Merged {
    val live = LinkedHashMap<String, Craft>(rows.size * 2)
    val rest = LinkedHashMap(resting)
    val parked = HashSet<String>()
    for (row in rows) {
        if (row.hex.isEmpty()) continue
        if (row.estimate != null && row.hex in live) continue
        val existing = base[row.hex] ?: rest[row.hex]
        rest.remove(row.hex)
        if (row.estimate != null) {
            parked.add(row.hex)
            rest[row.hex] = absorb(existing, row, now)
        } else if (row.parkedSinceMs > 0L) {
            parked.add(row.hex)
            rest[row.hex] = freeze(absorb(existing, row, now))
        } else {
            live[row.hex] = absorb(existing, row, now)
        }
    }
    for ((hex, item) in base) {
        if (hex in live || hex in parked) continue
        if (hex in keep) {
            live[hex] = item
            continue
        }
        if (isOnGround(item.row.altFt, item.row.gsKt)) rest[hex] = freeze(item)
    }
    rest.entries.removeAll { (hex, item) -> (item.row.parkedSinceMs > 0L || item.row.estimate != null) && hex !in parked && hex !in keep }
    rest.entries.removeAll { (hex, item) -> item.row.parkedSinceMs == 0L && item.row.estimate == null && hex !in keep && now - item.fixAtMs >= REST_BRIDGE_MS }
    trimRestingMap(rest, now, keep)
    return Merged(live, rest)
}

private fun absorb(existing: Craft?, row: PlaneRow, now: Long): Craft {
    if (existing == null) return Craft(row, fixOf(row, now), row.lat, row.lon, row.trackDeg, Long.MIN_VALUE)
    val posed = pose(existing, now)
    val merged = existing.row.copy(
        callsign = row.callsign.ifBlank { existing.row.callsign },
        lat = row.lat,
        lon = row.lon,
        altFt = row.altFt,
        gsKt = row.gsKt,
        trackDeg = row.trackDeg,
        typeCode = row.typeCode.ifBlank { existing.row.typeCode },
        reg = row.reg.ifBlank { existing.row.reg },
        category = row.category.ifBlank { existing.row.category },
        vertRateFpm = row.vertRateFpm,
        squawk = row.squawk,
        emergency = row.emergency,
        estimate = row.estimate,
        // Only a fix new enough to draw says a parked aircraft was heard again, such as a lookup's old row.
        parkedSinceMs = when {
            row.parkedSinceMs > 0L -> row.parkedSinceMs
            now - fixOf(row, now) >= DROP_MS -> existing.row.parkedSinceMs
            else -> 0L
        },
        // The place goes with the stay: kept with it, and dropped once the aircraft is heard again.
        place = when {
            row.parkedSinceMs > 0L -> row.place
            now - fixOf(row, now) >= DROP_MS -> existing.row.place
            else -> null
        },
    )
    return if (posed == null) {
        Craft(merged, fixOf(row, now), row.lat, row.lon, row.trackDeg, Long.MIN_VALUE)
    } else {
        Craft(merged, fixOf(row, now), posed.lat, posed.lon, posed.trackDeg, now)
    }
}

private fun freeze(item: Craft): Craft = item.copy(row = item.row.copy(gsKt = 0.0, vertRateFpm = null))

/** A parked aircraft the backend lists is kept however long ago it was last heard; [merge] drops it once unlisted. */
private fun trimRestingMap(rest: LinkedHashMap<String, Craft>, now: Long, keep: Set<String>) {
    val it = rest.entries.iterator()
    while (it.hasNext()) {
        val entry = it.next()
        if (entry.value.row.estimate != null) {
            if (now - entry.value.fixAtMs >= ESTIMATE_KEEP_MS) it.remove()
            continue
        }
        if (entry.key in keep || entry.value.row.parkedSinceMs > 0L) continue
        if (now - entry.value.fixAtMs >= REST_KEEP_MS) it.remove()
    }
    while (rest.size > REST_CAP) {
        val oldest = rest.entries.firstOrNull { it.key !in keep } ?: break
        rest.remove(oldest.key)
    }
}

/** The feed's own fix time when it gave one, never later than now. */
private fun fixOf(row: PlaneRow, now: Long): Long = if (row.fixAtMs in 1..now) row.fixAtMs else now
