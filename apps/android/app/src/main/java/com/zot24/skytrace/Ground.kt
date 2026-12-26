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

/** The backend's reach for the same: an aircraft on the ground is at the nearest airport within 7 km. */
const val COUNTED_AIRPORT_NM = 7.0 / 1.852

/**
 * How near an aircraft on the ground has to be to an airport to be on that airport's ground. With the backend's
 * counts it is the backend's reach, so an aircraft it counted at an airport is not drawn as a dot beside it too.
 */
fun groundReachNm(counted: Map<String, GroundAirport>?): Double = if (counted != null) COUNTED_AIRPORT_NM else PARKED_AIRPORT_NM

/** Between [GROUND_ZOOM] and [PARKED_EXPAND_ZOOM], parked icons are kept at least this far apart on screen. */
const val PARKED_GAP_DP = 26.0

/**
 * A parked icon is kept at least this far from a taxiing aircraft: about half an icon of each, so the one that
 * moves is never drawn on one that stands. Less than [PARKED_GAP_DP], so a taxiway beside an apron does not empty it.
 */
const val TAXI_GAP_DP = 16.0

/**
 * How large a taxiing aircraft's icon is at [GROUND_ZOOM] against one in the air. A busy airport is some 90 dp
 * across there and a dozen aircraft taxi on it, so full-size icons were one blob. They grow back as the map
 * zooms in, to full size at [PARKED_EXPAND_ZOOM].
 */
const val TAXI_ICON_SCALE = 0.65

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
 * frame. A parked icon also gives way to a taxiing aircraft or a pinned one within [TAXI_GAP_DP], which is always
 * drawn. From [PARKED_EXPAND_ZOOM] every one is drawn.
 *
 * Aircraft in [pins] (the open one, a followed one, favourites) are always icons. Flying aircraft are never touched, nor
 * taxiing ones from [GROUND_ZOOM] in.
 *
 * [counted] is each airport's ground as the backend counted it, by ident, or null when the server does not say. An
 * airport's count is then the backend's, less the pinned aircraft drawn as icons there, and its marker sits on the
 * airport: [planes] hold only the 200 parked aircraft nearest the centre of the view, so counting them gave the
 * airport nearest the centre whole and the others cut, differently as the map moved. An airport the backend counted
 * gets its marker even when none of its aircraft is among [planes]. An airport it did not list, and every airport
 * when [counted] is null, counts the aircraft of [planes] as before. Pass null while a filter hides some aircraft
 * on the ground: the backend counted them all.
 */
fun collapseParked(
    planes: List<VisiblePlane>,
    zoom: Double,
    pins: Set<String>,
    airports: AirportGrid,
    counted: Map<String, GroundAirport>? = null,
): GroundPicture {
    if (zoom >= PARKED_EXPAND_ZOOM) return GroundPicture(planes, emptyList())
    // Out here a taxiing aircraft is as much a part of the airport as a parked one, and as much of a pile.
    val low = zoom < GROUND_ZOOM
    val parked = planes.filter { it.hex !in pins && if (low) isGrounded(it) else isParked(it) }.sortedBy { it.hex }
    if (parked.isEmpty()) return GroundPicture(planes, if (low) countedMarkers(counted, emptySet(), planes, pins, airports) else emptyList())
    val lat0 = parked[0].lat
    val mPerLat = 111_320.0
    val mPerLon = 111_320.0 * cos(Math.toRadians(lat0)).coerceAtLeast(0.05)
    if (!low) {
        val gap = PARKED_GAP_DP * metresPerDp(lat0, zoom)
        val taxiGap = TAXI_GAP_DP * metresPerDp(lat0, zoom)
        fun rowOf(plane: VisiblePlane) = floor(plane.lat * mPerLat / gap).toLong()
        fun colOf(plane: VisiblePlane) = floor(plane.lon * mPerLon / gap).toLong()
        // Whoever is on the ground and always drawn: taxiing, or pinned.
        val moving = HashMap<Long, MutableList<VisiblePlane>>()
        for (plane in planes) {
            if (isGrounded(plane) && (plane.hex in pins || !isParked(plane))) moving.getOrPut(cellKey(rowOf(plane), colOf(plane))) { ArrayList(2) }.add(plane)
        }
        val kept = HashMap<Long, MutableList<VisiblePlane>>()
        val hidden = HashSet<String>()
        for (plane in parked) {
            val row = rowOf(plane)
            val col = colOf(plane)
            var crowded = false
            for (dr in -1L..1L) for (dc in -1L..1L) {
                if (moving[cellKey(row + dr, col + dc)]?.any { it2 ->
                        val dy = (it2.lat - plane.lat) * mPerLat
                        val dx = (it2.lon - plane.lon) * mPerLon
                        dx * dx + dy * dy < taxiGap * taxiGap
                    } == true
                ) crowded = true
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
    val reach = groundReachNm(counted)
    for (plane in parked) {
        val airport = airports.nearest(plane.lat, plane.lon, reach)
        val key = airport?.icao ?: "@${floor(plane.lat * mPerLat / cell).toLong()}:${floor(plane.lon * mPerLon / cell).toLong()}"
        groups.getOrPut(key) { ArrayList(4) }.add(plane)
        if (airport != null) names[key] = airport.icao
    }
    // An airport the backend counted is drawn from its count, below. The rest are what this list holds of them.
    val markers = ArrayList<ParkedMarker>(groups.size)
    for ((key, group) in groups) {
        val icao = names[key].orEmpty()
        if (counted != null && icao in counted) continue
        markers += ParkedMarker(group.sumOf { it.lat } / group.size, group.sumOf { it.lon } / group.size, group.size, icao)
    }
    markers += countedMarkers(counted, names.values.toSet(), planes, pins, airports)
    val gone = parked.mapTo(HashSet(parked.size * 2)) { it.hex }
    return GroundPicture(planes.filter { it.hex !in gone }, markers)
}

/**
 * A marker on each airport the backend counted somebody on the ground at, with that count less the pinned
 * aircraft there, which are drawn as icons. An airport in [drawn] has aircraft folded into its marker, so it keeps
 * a marker of at least one even if the backend's count, a few seconds older, has not caught up.
 */
private fun countedMarkers(
    counted: Map<String, GroundAirport>?,
    drawn: Set<String>,
    planes: List<VisiblePlane>,
    pins: Set<String>,
    airports: AirportGrid,
): List<ParkedMarker> {
    if (counted.isNullOrEmpty()) return emptyList()
    val pinned = HashMap<String, Int>()
    for (plane in planes) {
        if (plane.hex !in pins || !isGrounded(plane)) continue
        val icao = airports.nearest(plane.lat, plane.lon, COUNTED_AIRPORT_NM)?.icao ?: continue
        pinned[icao] = (pinned[icao] ?: 0) + 1
    }
    val markers = ArrayList<ParkedMarker>(counted.size)
    for (airport in counted.values) {
        val least = if (airport.icao in drawn) 1 else 0
        val count = (airport.total - (pinned[airport.icao] ?: 0)).coerceAtLeast(least)
        if (count > 0) markers += ParkedMarker(airport.lat, airport.lon, count, airport.icao)
    }
    return markers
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
