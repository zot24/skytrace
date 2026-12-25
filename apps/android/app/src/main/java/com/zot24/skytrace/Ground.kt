package com.zot24.skytrace

import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.pow

/** From here in, every parked aircraft is drawn as its own icon: stands are further apart than an icon is wide. */
const val PARKED_EXPAND_ZOOM = 14.0

/** Below this a parked marker is only a dot; from here it carries its count. */
const val PARKED_COUNT_ZOOM = 7.0

/** A parked aircraft this near an airport belongs to that airport's marker. */
const val PARKED_AIRPORT_NM = 3.0

/** Between [GROUND_ZOOM] and [PARKED_EXPAND_ZOOM], parked icons are kept at least this far apart on screen. */
const val PARKED_GAP_DP = 26.0

/** Parked aircraft away from any airport are gathered by screen cells of this size. */
const val PARKED_CELL_DP = 32.0

/** One quiet marker standing for [count] aircraft on the ground. [icao] is their airport, or blank away from one. */
data class ParkedMarker(val lat: Double, val lon: Double, val count: Int, val icao: String)

/** What the map draws of the ground: [planes] as icons, and [markers] for the parked aircraft left out of them. */
class GroundPicture(val planes: List<VisiblePlane>, val markers: List<ParkedMarker>)

internal fun metresPerDp(lat: Double, zoom: Double): Double = 40_075_016.686 * cos(Math.toRadians(lat)) / (512.0 * 2.0.pow(zoom))

/**
 * Parked aircraft, drawn so that an apron never outweighs the sky around it.
 *
 * Below [GROUND_ZOOM] a busy airport is a few pixels across, so the aircraft on its ground, parked or taxiing,
 * become one marker with their count, and a lone one a dot. From [GROUND_ZOOM] to [PARKED_EXPAND_ZOOM] they are icons again, thinned so that
 * no two stand closer than [PARKED_GAP_DP]: of two that would overlap, the lower address stays, the same one every
 * frame. From [PARKED_EXPAND_ZOOM] every one is drawn.
 *
 * Aircraft in [pins] (the open one, a followed one, favourites) are always icons. Flying aircraft are never touched, nor
 * taxiing ones from [GROUND_ZOOM] in.
 */
fun collapseParked(planes: List<VisiblePlane>, zoom: Double, pins: Set<String>, airports: AirportGrid): GroundPicture {
    if (zoom >= PARKED_EXPAND_ZOOM) return GroundPicture(planes, emptyList())
    // Out here a taxiing aircraft is as much a part of the airport as a parked one, and as much of a pile.
    val low = zoom < GROUND_ZOOM
    val parked = planes.filter { it.hex !in pins && if (low) isGrounded(it) else isParked(it) }.sortedBy { it.hex }
    if (parked.isEmpty()) return GroundPicture(planes, emptyList())
    val lat0 = parked[0].lat
    val mPerLat = 111_320.0
    val mPerLon = 111_320.0 * cos(Math.toRadians(lat0)).coerceAtLeast(0.05)
    if (!low) {
        val gap = PARKED_GAP_DP * metresPerDp(lat0, zoom)
        val kept = HashMap<Long, MutableList<VisiblePlane>>()
        val hidden = HashSet<String>()
        for (plane in parked) {
            val row = floor(plane.lat * mPerLat / gap).toLong()
            val col = floor(plane.lon * mPerLon / gap).toLong()
            var crowded = false
            for (dr in -1L..1L) for (dc in -1L..1L) {
                val near = kept[cellKey(row + dr, col + dc)] ?: continue
                if (near.any { it2 ->
                        val dy = (it2.lat - plane.lat) * mPerLat
                        val dx = (it2.lon - plane.lon) * mPerLon
                        dx * dx + dy * dy < gap * gap
                    }
                ) crowded = true
            }
            if (crowded) hidden += plane.hex else kept.getOrPut(cellKey(row, col)) { ArrayList(2) }.add(plane)
        }
        return GroundPicture(if (hidden.isEmpty()) planes else planes.filter { it.hex !in hidden }, emptyList())
    }
    val cell = PARKED_CELL_DP * metresPerDp(lat0, zoom)
    val groups = LinkedHashMap<String, MutableList<VisiblePlane>>()
    val names = HashMap<String, String>()
    for (plane in parked) {
        val airport = airports.nearest(plane.lat, plane.lon, PARKED_AIRPORT_NM)
        val key = airport?.icao ?: "@${floor(plane.lat * mPerLat / cell).toLong()}:${floor(plane.lon * mPerLon / cell).toLong()}"
        groups.getOrPut(key) { ArrayList(4) }.add(plane)
        if (airport != null) names[key] = airport.icao
    }
    val markers = groups.map { (key, group) ->
        ParkedMarker(group.sumOf { it.lat } / group.size, group.sumOf { it.lon } / group.size, group.size, names[key].orEmpty())
    }
    val gone = parked.mapTo(HashSet(parked.size * 2)) { it.hex }
    return GroundPicture(planes.filter { it.hex !in gone }, markers)
}

private fun cellKey(row: Long, col: Long): Long = (row shl 32) xor (col and 0xffffffffL)

/** The markers as GeoJSON points carrying `n`, the count, and `icao`. */
fun appendParkedJson(out: StringBuilder, markers: List<ParkedMarker>) {
    out.setLength(0)
    out.append("{\"type\":\"FeatureCollection\",\"features\":[")
    for (i in markers.indices) {
        if (i > 0) out.append(',')
        val marker = markers[i]
        out.append("{\"type\":\"Feature\",\"properties\":{\"n\":").append(marker.count)
        out.append(",\"icao\":\"").append(marker.icao.filter { it.isLetterOrDigit() }).append("\"}")
        out.append(",\"geometry\":{\"type\":\"Point\",\"coordinates\":[").append(marker.lon).append(',').append(marker.lat).append("]}}")
    }
    out.append("]}")
}
