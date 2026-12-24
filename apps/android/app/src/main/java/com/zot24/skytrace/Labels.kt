package com.zot24.skytrace

/** Callsign labels under airborne aircraft start here, where [declutter] no longer thins the planes. */
const val LABEL_ZOOM = PLANE_CULL_ZOOM

/** Past this many aircraft on screen there is no room for labels, and no point in searching for some. */
const val LABEL_MAX_PLANES = 400

/** One aircraft on screen, in pixels. [text] is blank for one that gets no label, such as an aircraft on the ground. */
data class LabelSpot(val hex: String, val x: Float, val y: Float, val text: String, val rank: Int = RANK_OTHER)

const val RANK_SELECTED = 0
const val RANK_PINNED = 1
const val RANK_OTHER = 2

/**
 * Sizes in pixels. A label is centred under its icon: its top edge [drop] below the aircraft, [lineHeight] tall
 * and [charWidth] per character plus [pad] each side. An icon keeps a square of [iconHalf] around its centre clear.
 */
data class LabelMetrics(val charWidth: Float, val lineHeight: Float, val drop: Float, val iconHalf: Float, val pad: Float) {
    companion object {
        /** For the 10 sp bold-less label the map draws, on a screen of [density]. Widths are a little generous on purpose. */
        fun forDensity(density: Float) = LabelMetrics(
            charWidth = 6.5f * density,
            lineHeight = 13f * density,
            drop = 12f * density,
            iconHalf = 11f * density,
            pad = 3f * density,
        )
    }
}

internal class Box(val left: Float, val top: Float, val right: Float, val bottom: Float) {
    fun overlaps(other: Box): Boolean = left < other.right && other.left < right && top < other.bottom && other.top < bottom
}

internal fun labelBox(spot: LabelSpot, m: LabelMetrics): Box {
    val half = spot.text.length * m.charWidth / 2f + m.pad
    return Box(spot.x - half, spot.y + m.drop, spot.x + half, spot.y + m.drop + m.lineHeight)
}

internal fun iconBox(spot: LabelSpot, m: LabelMetrics): Box = Box(spot.x - m.iconHalf, spot.y - m.iconHalf, spot.x + m.iconHalf, spot.y + m.iconHalf)

/**
 * Which aircraft get their label. No two labels overlap, and no label covers another aircraft's icon.
 * Where two would collide, the selected aircraft wins, then a favourite or followed one, then the lower address,
 * so the same aircraft keeps its label from frame to frame instead of the two trading places.
 */
fun placeLabels(spots: List<LabelSpot>, metrics: LabelMetrics): Set<String> {
    if (spots.isEmpty() || spots.size > LABEL_MAX_PLANES) return emptySet()
    val icons = spots.map { iconBox(it, metrics) }
    val order = spots.indices.filter { spots[it].text.isNotBlank() }.sortedWith(compareBy({ spots[it].rank }, { spots[it].hex }))
    val placed = ArrayList<Box>(order.size)
    val out = HashSet<String>(order.size * 2)
    for (index in order) {
        val box = labelBox(spots[index], metrics)
        if (placed.any { it.overlaps(box) }) continue
        if (icons.indices.any { it != index && icons[it].overlaps(box) }) continue
        placed.add(box)
        out.add(spots[index].hex)
    }
    return out
}

/**
 * The frame's aircraft as label candidates. An aircraft on the ground keeps its own label layer, which starts
 * at [GROUND_ZOOM]; here it only stands in the way.
 */
fun labelSpots(planes: List<VisiblePlane>, sx: FloatArray, sy: FloatArray, selected: String?, pins: Set<String>): List<LabelSpot> =
    planes.mapIndexed { i, plane ->
        LabelSpot(
            hex = plane.hex,
            x = sx[i],
            y = sy[i],
            text = if (isParked(plane.altFt, plane.gsKt) || plane.resting) "" else plane.callsign.ifBlank { plane.reg },
            rank = when (plane.hex) {
                selected -> RANK_SELECTED
                in pins -> RANK_PINNED
                else -> RANK_OTHER
            },
        )
    }
