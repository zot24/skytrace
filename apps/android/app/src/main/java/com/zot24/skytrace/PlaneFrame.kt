package com.zot24.skytrace

const val PLANE_CULL_ZOOM = 8.0
const val GROUND_ZOOM = 11.0
const val THIN_FROM_PLANES = 300
const val AIRPORT_TRAFFIC_NM = 10.0
const val LOW_ZOOM_PUSH_MS = 200L
const val HIGH_ZOOM_PUSH_MS = 50L
const val PLANE_LAYER_ID = "plane-symbols"
const val HIT_HALF_DP = 32f
const val GROUND_SPREAD_DP = 40.0
/** The furthest a fanned-out parked aircraft is drawn from where it stands, in metres: about the width of an apron. */
const val GROUND_SPREAD_MAX_M = 250.0
/** How far up and to the right of its place a parked marker's count badge is drawn, so it sits beside the airport's dot. */
const val PARKED_BADGE_DP = 9f
/** How near the finger an icon's centre has to be for the tap to be on that icon: about half a drawn aircraft. */
const val HIT_ON_ICON_DP = 14f

data class PlaneHit(val hex: String, val x: Float, val y: Float)

class DrawnIndex {
    private val x = HashMap<String, Float>(512)
    private val y = HashMap<String, Float>(512)
    private val lat = HashMap<String, Double>(512)
    private val lon = HashMap<String, Double>(512)
    private val hdg = HashMap<String, Float>(512)
    private val op = HashMap<String, Float>(512)
    private var selected: String? = null
    private var trailSig: Int = 0

    fun unchanged(
        planes: List<VisiblePlane>,
        sx: FloatArray,
        sy: FloatArray,
        selected: String?,
        trailSig: Int,
    ): Boolean {
        if (selected != this.selected || trailSig != this.trailSig || planes.size != x.size) return false
        for (i in planes.indices) {
            val plane = planes[i]
            val ox = x[plane.hex] ?: return false
            val oy = y[plane.hex] ?: return false
            val dx = sx[i] - ox
            val dy = sy[i] - oy
            if (dx * dx + dy * dy > 1f) return false
            val previousHeading = hdg[plane.hex] ?: return false
            var turn = plane.trackDeg.toFloat() - previousHeading
            if (turn > 180f) turn -= 360f
            if (turn < -180f) turn += 360f
            if (turn > 1f || turn < -1f) return false
            val previousOpacity = op[plane.hex] ?: return false
            if (plane.opacity - previousOpacity > 0.04f || previousOpacity - plane.opacity > 0.04f) return false
        }
        return true
    }

    fun commit(
        planes: List<VisiblePlane>,
        sx: FloatArray,
        sy: FloatArray,
        selected: String?,
        trailSig: Int,
    ) {
        var same = planes.size == x.size
        if (same) {
            for (plane in planes) {
                if (plane.hex !in x) {
                    same = false
                    break
                }
            }
        }
        if (!same) {
            x.clear()
            y.clear()
            lat.clear()
            lon.clear()
            hdg.clear()
            op.clear()
        }
        for (i in planes.indices) {
            val plane = planes[i]
            x[plane.hex] = sx[i]
            y[plane.hex] = sy[i]
            lat[plane.hex] = plane.lat
            lon[plane.hex] = plane.lon
            hdg[plane.hex] = plane.trackDeg.toFloat()
            op[plane.hex] = plane.opacity
        }
        this.selected = selected
        this.trailSig = trailSig
    }

    fun reset() {
        x.clear()
        selected = "\u0000"
    }

    fun forEachGeo(block: (hex: String, lat: Double, lon: Double) -> Unit) {
        for ((hex, latitude) in lat) {
            val longitude = lon[hex] ?: continue
            block(hex, latitude, longitude)
        }
    }
}

/**
 * The aircraft a tap at [tapX], [tapY] means, nearest first. A finger is wider than an icon, so anything drawn within
 * [halfPx] either way is a candidate, and so is what the map itself found there, [queried]. They are not all meant:
 * the nearest one is, and with it only those whose centres lie within [onIconPx] of the finger or of that nearest
 * one, which are drawn on top of each other and cannot be told apart by a tap. An icon standing clear beside the
 * tapped one is left out, however near.
 */
fun planesInHitBox(
    tapX: Float,
    tapY: Float,
    halfPx: Float,
    onIconPx: Float,
    rendered: List<PlaneHit>,
    queried: List<PlaneHit>,
): List<PlaneHit> {
    val hits = ArrayList<PlaneHit>(8)
    val seen = HashSet<String>(8)
    for (hit in rendered) {
        val dx = hit.x - tapX
        val dy = hit.y - tapY
        if (dx <= halfPx && dx >= -halfPx && dy <= halfPx && dy >= -halfPx) {
            hits.add(hit)
            seen.add(hit.hex)
        }
    }
    for (hit in queried) {
        if (hit.hex.isEmpty() || hit.hex in seen) continue
        hits.add(hit)
        seen.add(hit.hex)
    }
    hits.sortBy { hit ->
        val dx = hit.x - tapX
        val dy = hit.y - tapY
        dx * dx + dy * dy
    }
    val nearest = hits.firstOrNull() ?: return hits
    val reach = onIconPx * onIconPx
    return hits.filter { hit ->
        val fx = hit.x - tapX
        val fy = hit.y - tapY
        val nx = hit.x - nearest.x
        val ny = hit.y - nearest.y
        fx * fx + fy * fy <= reach || nx * nx + ny * ny <= reach
    }
}

/**
 * Something a tap can open that is not an aircraft, drawn at [x], [y] on screen: an [airport]'s own dot, or else a
 * parked marker, whose badge stands for the aircraft on the ground at [icao], or away from any airport when blank.
 */
data class TapMark(val x: Float, val y: Float, val icao: String, val lat: Double, val lon: Double, val airport: Boolean)

/** What a tap is taken to mean. */
sealed interface TapPick {
    /** The aircraft under the finger, nearest first. */
    data class Aircraft(val hexes: List<String>) : TapPick

    data class Mark(val mark: TapMark) : TapPick

    data object Nothing : TapPick
}

/**
 * Which of the things near a tap at [tapX], [tapY] it means: the aircraft in [planes], nearest first as
 * [planesInHitBox] gives them, or one of [marks]. Whatever is drawn nearest the finger wins. An aircraft is a
 * candidate from [HIT_HALF_DP] away, far more than a marker is wide, so an aircraft flying past an airport used to
 * take every tap on that airport's ground badge. An aircraft and a mark equally near go to the aircraft.
 */
fun pickTap(tapX: Float, tapY: Float, planes: List<PlaneHit>, marks: List<TapMark>): TapPick {
    fun squared(x: Float, y: Float): Float = (x - tapX) * (x - tapX) + (y - tapY) * (y - tapY)
    val mark = marks.minByOrNull { squared(it.x, it.y) }
    val plane = planes.firstOrNull()
    return when {
        plane == null && mark == null -> TapPick.Nothing
        mark == null -> TapPick.Aircraft(planes.map { it.hex })
        plane == null || squared(mark.x, mark.y) < squared(plane.x, plane.y) -> TapPick.Mark(mark)
        else -> TapPick.Aircraft(planes.map { it.hex })
    }
}

fun routeSignature(route: List<List<Pair<Double, Double>>>): Int {
    var signature = route.size
    for (segment in route) {
        signature = signature * 31 + segment.size
        val tip = segment.lastOrNull() ?: continue
        signature = signature * 31 + tip.first.hashCode()
        signature = signature * 31 + tip.second.hashCode()
    }
    return signature
}

fun appendRouteJson(out: StringBuilder, route: List<List<Pair<Double, Double>>>) {
    out.setLength(0)
    out.append("{\"type\":\"FeatureCollection\",\"features\":[")
    var written = 0
    for (segment in route) {
        if (segment.size < 2) continue
        if (written > 0) out.append(',')
        written += 1
        out.append("{\"type\":\"Feature\",\"geometry\":{\"type\":\"LineString\",\"coordinates\":[")
        for (i in segment.indices) {
            if (i > 0) out.append(',')
            val (lat, lon) = segment[i]
            out.append('[').append(lon).append(',').append(lat).append(']')
        }
        out.append("]}}")
    }
    out.append("]}")
}

fun trailSignature(trails: List<List<TrailPoint>>): Int {
    var signature = trails.size
    for (segment in trails) {
        signature = signature * 31 + segment.size
        val tip = segment.lastOrNull() ?: continue
        signature = signature * 31 + tip.lon.hashCode()
        signature = signature * 31 + tip.lat.hashCode()
    }
    return signature
}

/**
 * The aircraft as the map's icons need them. Their names are in [appendNameJson], a source of their own: the map
 * shows nothing of a source's tile until the fonts of every label in it have arrived, so one callsign beside its
 * aircraft kept the aircraft themselves off the map for as long as the tile host did not answer.
 */
fun appendPlaneJson(
    out: StringBuilder,
    planes: List<VisiblePlane>,
    selected: String?,
    held: Set<String>,
    favourites: Set<String>,
) {
    out.setLength(0)
    out.append("{\"type\":\"FeatureCollection\",\"features\":[")
    for (i in planes.indices) {
        if (i > 0) out.append(',')
        val plane = planes[i]
        val icon = plane.silhouette.name
        out.append("{\"type\":\"Feature\",\"properties\":{\"hex\":\"")
        appendJsonString(out, plane.hex)
        out.append("\",\"icon\":\"")
        appendJsonString(out, icon)
        out.append("\",\"type\":\"")
        appendJsonString(out, plane.silhouette.name)
        out.append("\",\"hdg\":")
        out.append(plane.trackDeg)
        out.append(",\"op\":")
        out.append(plane.opacity.toDouble())
        out.append(",\"alt\":")
        out.append(plane.altFt.toInt())
        out.append(",\"sel\":")
        out.append(plane.hex == selected)
        out.append(",\"pin\":")
        out.append(plane.hex in held)
        out.append(",\"fav\":")
        out.append(plane.hex in favourites)
        out.append(",\"gnd\":")
        out.append(isGrounded(plane))
        out.append(",\"pk\":")
        out.append(isParked(plane))
        out.append("},\"geometry\":{\"type\":\"Point\",\"coordinates\":[")
        out.append(plane.lon)
        out.append(',')
        out.append(plane.lat)
        out.append("]}}")
    }
    out.append("]}")
}

/**
 * The names beside the aircraft at [zoom]: of those in the air the [labels] that [placeLabels] chose, and from
 * [GROUND_ZOOM] in everyone on the ground, whom the map's own collision check thins out.
 */
fun appendNameJson(out: StringBuilder, planes: List<VisiblePlane>, labels: Set<String>, zoom: Double) {
    out.setLength(0)
    out.append("{\"type\":\"FeatureCollection\",\"features\":[")
    var written = 0
    for (plane in planes) {
        val grounded = isGrounded(plane)
        val name = plane.callsign.ifBlank { plane.reg }
        if (name.isEmpty() || (plane.hex !in labels && !(grounded && zoom >= GROUND_ZOOM))) continue
        if (written > 0) out.append(',')
        written += 1
        out.append("{\"type\":\"Feature\",\"properties\":{\"gnd\":")
        out.append(grounded)
        out.append(",\"cs\":\"")
        appendJsonString(out, name)
        out.append("\"},\"geometry\":{\"type\":\"Point\",\"coordinates\":[")
        out.append(plane.lon)
        out.append(',')
        out.append(plane.lat)
        out.append("]}}")
    }
    out.append("]}")
}

/** One two-point line per step, each carrying its mean altitude, so the layer colours the trail by height. */
fun appendTrailJson(out: StringBuilder, trails: List<List<TrailPoint>>) {
    out.setLength(0)
    out.append("{\"type\":\"FeatureCollection\",\"features\":[")
    var written = 0
    for (segment in trails) {
        for (i in 1 until segment.size) {
            val a = segment[i - 1]
            val b = segment[i]
            if (written > 0) out.append(',')
            written += 1
            out.append("{\"type\":\"Feature\",\"properties\":{\"alt\":")
            out.append(((a.altFt + b.altFt) / 2).toInt())
            out.append("},\"geometry\":{\"type\":\"LineString\",\"coordinates\":[[")
            out.append(a.lon).append(',').append(a.lat).append("],[")
            out.append(b.lon).append(',').append(b.lat).append("]]}}")
        }
    }
    out.append("]}")
}

private fun appendJsonString(out: StringBuilder, value: String) {
    for (ch in value) {
        if (ch == '\\' || ch == '"') out.append('\\')
        out.append(ch)
    }
}
