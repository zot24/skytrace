package com.zot24.skytrace

import java.text.NumberFormat
import java.util.Locale
import kotlin.math.abs
import kotlin.math.roundToInt

/** Below this many ft/min an aircraft is flying level; feeds jitter by a few tens either way. */
const val LEVEL_FPM = 100.0

/**
 * "↑ 1,800 ft/min", "↓ 900 ft/min" or "Level". Null when the feed gave no rate, so the sheet leaves the line out.
 * Rounded to 50 ft/min, the step most transponders report in.
 */
fun verticalRateLabel(fpm: Double?): String? {
    if (fpm == null || !fpm.isFinite()) return null
    if (abs(fpm) < LEVEL_FPM) return "Level"
    val rounded = (abs(fpm) / 50.0).roundToInt() * 50
    val arrow = if (fpm > 0) "↑" else "↓"
    return "$arrow ${NumberFormat.getIntegerInstance(Locale.US).format(rounded)} ft/min"
}

/** A transponder code as the sheet shows it: four octal digits, or null for anything else. */
fun squawkLabel(squawk: String): String? = squawk.trim().takeIf { SQUAWK.matches(it) }

private val SQUAWK = Regex("^[0-7]{4}$")

/** What the three emergency transponder codes mean. */
private val EMERGENCY_SQUAWKS = mapOf(
    "7500" to "unlawful interference",
    "7600" to "radio failure",
    "7700" to "general emergency",
)

/** The feed's own emergency words that are an emergency. "lifeguard" is a priority flight, not one, and "reserved" says nothing. */
private val EMERGENCY_WORDS = mapOf(
    "general" to "general emergency",
    "nordo" to "radio failure",
    "unlawful" to "unlawful interference",
    "downed" to "downed aircraft",
    "minfuel" to "minimum fuel",
)

/**
 * The banner over the flight sheet: "Squawk 7700 · general emergency" for the three emergency codes, or
 * "Emergency · minimum fuel" when only the feed's emergency field says so. Null otherwise.
 */
fun emergencyBanner(squawk: String, emergency: String): String? {
    val code = squawk.trim()
    EMERGENCY_SQUAWKS[code]?.let { return "Squawk $code · $it" }
    return EMERGENCY_WORDS[emergency.trim().lowercase(Locale.US)]?.let { "Emergency · $it" }
}
