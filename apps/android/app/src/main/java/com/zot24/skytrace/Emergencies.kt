package com.zot24.skytrace

import org.json.JSONObject
import java.text.NumberFormat
import java.util.Locale

/** How often a Skytrace backend is asked which aircraft declare an emergency, while the app is open. */
const val EMERGENCY_POLL_MS = 60_000L

fun emergenciesUrl(base: String): String = "${base.trimEnd('/')}/v1/emergencies"

private fun text(o: JSONObject, key: String): String = if (o.isNull(key)) "" else o.optString(key).trim()

/**
 * The aircraft of `/v1/emergencies`, as rows ready for the map. A fix time is counted back from the reply's
 * `now_ms`, as [parseFeed] does, so it lines up on a phone whose clock is off. Surface vehicles and tower
 * transmitters, which the backend marks with `class`, are left out. Null when the body is not that reply, such
 * as an older backend's 404 page.
 */
fun parseEmergencies(json: String, receivedAt: Long = System.currentTimeMillis()): List<PlaneRow>? {
    val body = try {
        JSONObject(json)
    } catch (_: Exception) {
        return null
    }
    val list = body.optJSONArray("aircraft") ?: return null
    val serverNow = body.optLong("now_ms", 0L)
    val transitMs = if (serverNow > 0L) (receivedAt - serverNow).coerceIn(0L, MAX_TRANSIT_MS) else 0L
    val heardAt = receivedAt - transitMs
    val rows = ArrayList<PlaneRow>(list.length())
    for (i in 0 until list.length()) {
        val o = list.optJSONObject(i) ?: continue
        val hex = text(o, "icao").lowercase(Locale.US)
        val lat = o.optDouble("lat")
        val lon = o.optDouble("lon")
        if (hex.isEmpty() || !lat.isFinite() || !lon.isFinite() || text(o, "class").isNotEmpty()) continue
        val ground = o.optBoolean("ground", false)
        val fixMs = o.optLong("fix_ms", 0L)
        rows.add(
            PlaneRow(
                hex = hex,
                callsign = cleanCallsign(text(o, "callsign")),
                lat = lat,
                lon = lon,
                altFt = if (ground || o.isNull("alt_ft")) 0.0 else o.optDouble("alt_ft", 0.0),
                gsKt = if (o.isNull("gs_kt")) 0.0 else o.optDouble("gs_kt", 0.0),
                trackDeg = if (o.isNull("track")) 0.0 else o.optDouble("track", 0.0),
                typeCode = text(o, "type"),
                reg = text(o, "reg"),
                category = text(o, "category"),
                fixAtMs = if (serverNow > 0L && fixMs > 0L) heardAt - (serverNow - fixMs).coerceAtLeast(0L) else heardAt,
                vertRateFpm = if (o.isNull("vert_rate_fpm")) null else o.optDouble("vert_rate_fpm").takeIf { it.isFinite() },
                squawk = text(o, "squawk"),
                emergency = text(o, "emergency").lowercase(Locale.US),
                airborneNoAlt = !ground && o.isNull("alt_ft"),
            ),
        )
    }
    return rows
}

/** One aircraft in the emergencies list: its name, what it declares, and where it is. */
data class EmergencyRow(val row: PlaneRow, val title: String, val what: String, val line: String)

/**
 * The rows the list shows, the ones in the air first. Only what the flight sheet's red banner would also call an
 * emergency is kept, so a medical flight asking for priority ("lifeguard") is not listed. A code is taken as the
 * backend gives it: a transponder test on the ground shows too, and its line says it is on the ground. An
 * aircraft in the air whose altitude the feed does not have, such as one placed by multilateration, is in the air.
 */
fun emergencyRows(rows: List<PlaneRow>): List<EmergencyRow> {
    val numbers = NumberFormat.getIntegerInstance(Locale.US)
    return rows.mapNotNull { row ->
        val what = emergencyBanner(row.squawk, row.emergency) ?: return@mapNotNull null
        val where = when {
            row.airborneNoAlt -> "in the air, altitude not known"
            rowOnGround(row) -> "on the ground"
            else -> "${numbers.format(row.altFt.toLong())} ft"
        }
        val id = listOf(row.typeCode, row.reg).filter { it.isNotBlank() && !it.equals(row.callsign, ignoreCase = true) }
        EmergencyRow(row, row.callsign.ifBlank { row.reg.ifBlank { row.hex.uppercase(Locale.US) } }, what, (id + where).joinToString(" · "))
    }.sortedWith(compareBy<EmergencyRow> { rowOnGround(it.row) }.thenBy { it.title })
}
