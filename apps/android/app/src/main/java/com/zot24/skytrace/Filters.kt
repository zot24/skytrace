package com.zot24.skytrace

import org.maplibre.android.style.expressions.Expression

enum class TypeChip(val label: String, val detail: String, val kinds: List<Silhouette>) {
    AIRLINERS("Airliners", "Boeing, Airbus, and regional jets", listOf(Silhouette.WIDE_BODY, Silhouette.NARROW_BODY, Silhouette.REGIONAL_JET)),
    BIZJETS("Private jets", "Gulfstream, Citation, Falcon, and similar", listOf(Silhouette.BIZJET)),
    PROPS("Small planes", "Cessna, Piper, and turboprops", listOf(Silhouette.TURBOPROP, Silhouette.LIGHT_PISTON)),
    HELIS("Helicopters", "Any rotorcraft", listOf(Silhouette.HELI_LIGHT, Silhouette.HELI_MEDIUM, Silhouette.HELI_HEAVY)),
    GROUND("On ground", "Waiting, not flying", emptyList()),
    FAVOURITES("Favourites", "Aircraft you starred", emptyList()),
}

/** No chip selected means every type. Several chips widen the set. */
fun keepsPlane(chips: Set<TypeChip>, kind: Silhouette, favourite: Boolean, onGround: Boolean): Boolean {
    if (chips.isEmpty()) return true
    for (chip in chips) {
        val keep = when (chip) {
            TypeChip.FAVOURITES -> favourite
            TypeChip.GROUND -> onGround
            else -> kind in chip.kinds
        }
        if (keep) return true
    }
    return false
}

/**
 * The same rule as [keepsPlane] as a layer filter, so a change shows before the next source push.
 * `pin` is only the open flight and a flight being followed. Favourites use their own clause.
 */
fun planeFilterExpression(chips: Set<TypeChip>): Expression? {
    if (chips.isEmpty()) return null
    val parts = ArrayList<Expression>(3)
    parts += Expression.eq(Expression.get("pin"), true)
    val kinds = chips.flatMap { it.kinds }
    if (kinds.isNotEmpty()) {
        val stops = kinds.map { Expression.stop(it.name, true) }.toTypedArray()
        parts += Expression.match(Expression.get("type"), Expression.literal(false), *stops)
    }
    if (TypeChip.FAVOURITES in chips) parts += Expression.eq(Expression.get("fav"), true)
    if (TypeChip.GROUND in chips) parts += Expression.eq(Expression.get("gnd"), true)
    return Expression.any(*parts.toTypedArray())
}
