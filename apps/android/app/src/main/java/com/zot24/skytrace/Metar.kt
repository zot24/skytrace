package com.zot24.skytrace

import org.json.JSONObject
import java.util.Locale

/**
 * An airport's latest weather report as the Skytrace backend gives it: the METAR whole, and the parts of it a pilot
 * glances at, which the backend decodes. The app asks the backend for it and never the weather service. A part the
 * backend could not read is null, and [raw] is still shown.
 */
data class Weather(
    val conditions: String,
    val temperatureC: Int?,
    val dewPointC: Int?,
    val humidityPct: Int?,
    val wind: String,
    val pressure: String?,
    /** When the report was observed, on this phone's clock. Null when the backend did not say. */
    val observedAtMs: Long?,
    val raw: String,
    /** Who published the report, as the backend names it: "NOAA Aviation Weather Center". Empty when it does not say. */
    val source: String = "",
) {
    fun ageMin(now: Long = System.currentTimeMillis()): Int? = observedAtMs?.let { ((now - it) / 60_000L).toInt().coerceAtLeast(0) }
}

/** `/v1/airports/{code}/weather` of the backend. Null for a code that cannot be an airport's. */
fun weatherUrl(base: String, icao: String): String? {
    val code = icao.trim().uppercase(Locale.US)
    return if (code.length !in 3..4 || !code.all { it in 'A'..'Z' || it in '0'..'9' }) null else "${base.trimEnd('/')}/v1/airports/$code/weather"
}

/**
 * The reply of `/v1/airports/{code}/weather`. The report's time is in the server's clock and is read as a time
 * before its `now_ms`, so its age is right on a phone whose clock is off. Null when the body is not such a reply.
 */
fun parseWeather(text: String, receivedAt: Long = System.currentTimeMillis()): Weather? {
    val body = try {
        JSONObject(text)
    } catch (_: Exception) {
        return null
    }
    val raw = if (body.isNull("raw")) "" else body.optString("raw").trim()
    if (raw.isEmpty()) return null
    fun int(o: JSONObject, key: String): Int? = (o.opt(key) as? Number)?.toInt()
    val wind = body.optJSONObject("wind")?.let { w ->
        val speed = int(w, "speed") ?: return@let null
        val unit = w.optString("unit").ifBlank { "kt" }
        val dir = int(w, "dir_deg")
        when {
            speed == 0 -> "Calm"
            w.optBoolean("variable") || dir == null -> "Variable $speed $unit"
            else -> "%03d° %d %s".format(Locale.US, dir, speed, unit)
        } + (int(w, "gust")?.let { ", gusts $it" } ?: "")
    }
    val pressure = body.optJSONObject("pressure")?.let { p ->
        val value = (p.opt("value") as? Number)?.toDouble() ?: return@let null
        if (p.optString("unit") == "inHg") "%.2f inHg".format(Locale.US, value) else "%d hPa".format(Locale.US, Math.round(value))
    }
    val serverNow = body.optLong("now_ms", 0L)
    val observed = body.optLong("observed_ms", 0L)
    return Weather(
        conditions = if (body.isNull("conditions")) "—" else body.optString("conditions").ifBlank { "—" },
        temperatureC = int(body, "temp_c"),
        dewPointC = int(body, "dewpoint_c"),
        humidityPct = int(body, "humidity_pct"),
        wind = wind ?: "—",
        pressure = pressure,
        observedAtMs = if (observed > 0L && serverNow > 0L) receivedAt - (serverNow - observed).coerceAtLeast(0L) else null,
        raw = raw,
        source = if (body.isNull("source")) "" else body.optString("source").trim(),
    )
}

/** How long an airport's weather is kept before the backend is asked for it again, also while its sheet stays open. */
const val WEATHER_KEEP_MS = 10 * 60_000L

/**
 * The credit shown with a report, beside the weather itself: who published the METAR, in the backend's words, or
 * the NOAA Aviation Weather Center, which is where every Skytrace backend reads it, when the reply names nobody.
 */
fun weatherCredit(weather: Weather): String =
    "METAR: ${weather.source.ifBlank { "NOAA Aviation Weather Center" }}"

fun ageText(min: Int?): String = when {
    min == null -> ""
    min < 1 -> "just now"
    min < 90 -> "$min min ago"
    else -> "${min / 60} h ago"
}
