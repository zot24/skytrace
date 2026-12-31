package com.zot24.skytrace

import okhttp3.Interceptor
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.json.JSONArray
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import java.util.concurrent.CopyOnWriteArrayList

/**
 * Answers every request of the screen from memory, in the formats of `backend/README.md`, so the screenshot tests
 * draw a busy, made-up afternoon around London and never touch the network. The flights are invented; the
 * callsigns are ones VRS standing data publishes a route for, and `/v1/routes/{callsign}` answers with it, so the
 * route card fills in as it does in the app.
 *
 * [photoPng] is what the photo host "serves". [asked] lists every URL the app requested.
 */
class FakeBackend(private val photoPng: ByteArray, private val now: () -> Long = System::currentTimeMillis) : Interceptor {
    val asked = CopyOnWriteArrayList<String>()

    /** When false, every `/v1/` route answers 404, as a backend from before them does. */
    @Volatile
    var skytraceRoutes = true
    /** When false, the backend is one from before predictions: no leg says where it is expected, no board lists who is. */
    @Volatile
    var predictions = true
    /** When set, Heathrow's board also holds a landing nobody heard, and the aircraft last seen landing there. */
    @Volatile
    var unheard = false
    /** When set, the search and the lookup by address list the aircraft last seen landing somewhere, as a backend since 28 December 2026 does. */
    @Volatile
    var landedListed = false
    /** When false, the backend is one from before playback. */
    @Volatile
    var playback = true
    /** When set, no flight's track is kept any more: `/v1/flights/{id}` answers 404. */
    var lostTracks = false

    override fun intercept(chain: Interceptor.Chain): Response {
        val url = chain.request().url
        asked += url.toString()
        val path = url.encodedPath
        val reply: Triple<Int, String, ByteArray> = when {
            url.host == "api.planespotters.net" -> json(photoReply())
            url.host == "t.plnspttrs.net" -> Triple(200, "image/png", photoPng)
            // Nothing but the backend and the photo host is ever asked: a request to a feed, or to the weather service, fails the test that made it.
            url.host != BACKEND_HOST && url.host !in otherBackends -> notFound()
            path == "/health" -> json(JSONObject().put("ok", true).put("now_ms", now()).put("tracked", 31_764).put("live", 11_482).put("stationary", 7_656).put("ticking", true))
            // The estimated flight is listed where it is reckoned to be, over the ocean, and to a lookup of its address.
            path.startsWith("/v2/point/") -> json(feed(AIRCRAFT).put("airports", grounds()).put("estimated", estimated(skytraceRoutes && path.split('/')[4].toDouble() < -30.0)))
            path.startsWith("/v2/hex/") -> path.substringAfterLast('/').split(',').let { asked ->
                json(feed(AIRCRAFT.filter { it.hex in asked }).put("estimated", estimated(skytraceRoutes && OCEANIC in asked)).put("inferred", landed(UNHEARD in asked)))
            }
            !path.startsWith("/v1/") || !skytraceRoutes -> notFound()
            path.startsWith("/v1/routes/") -> json(routes(path.substringAfterLast('/')))
            path == "/v1/emergencies" -> json(emergencies())
            path == "/v1/stats" -> json(stats())
            path.startsWith("/v1/playback") && !playback -> notFound()
            path == "/v1/playback" -> json(playable())
            path.startsWith("/v1/playback/") -> json(playedStep(path.substringAfterLast('/').toLong()))
            path == "/v1/search" -> json(search(url.queryParameter("q").orEmpty()))
            path.endsWith("/history") -> if (HERO in path) json(history()) else json(JSONObject().put("stays", JSONArray()).put("segments", JSONArray()))
            path.startsWith("/v1/aircraft/") && path.endsWith("/flights") -> json(flightsOf(path.split('/')[3]))
            path.startsWith("/v1/callsign/") && path.endsWith("/flights") -> callsignFlights(path.split('/')[3])
            path.startsWith("/v1/flights/") && lostTracks -> notFound()
            path.startsWith("/v1/flights/") -> json(flightTrack(path.substringAfterLast('/')))
            path.startsWith("/v1/airports/") && path.endsWith("/board") -> json(board(path.split('/')[3]))
            path.startsWith("/v1/airports/") && path.endsWith("/weather") -> json(weather(path.split('/')[3]))
            else -> notFound()
        }
        return Response.Builder()
            .request(chain.request())
            .protocol(Protocol.HTTP_1_1)
            .code(reply.first)
            .message(if (reply.first == 200) "OK" else "Not Found")
            .body(reply.third.toResponseBody(reply.second.toMediaType()))
            .build()
    }

    private fun json(body: JSONObject) = Triple(200, "application/json", body.toString().toByteArray())

    /** Other hosts that answer as this backend does, such as a self-hosted one a test saves as the address. */
    val otherBackends = CopyOnWriteArrayList<String>()

    /** Heathrow's ground as the backend counts it: one aircraft parked and one taxiing, the two of [AIRCRAFT]. */
    private fun grounds(): JSONArray =
        JSONArray().put(JSONObject().put("icao", "EGLL").put("lat", 51.4706).put("lon", -0.4619).put("parked", 1).put("moving", 1))

    /** `/v1/routes/{callsign}`: nothing learned, and the route VRS standing data publishes for the callsign. */
    private fun routes(callsign: String): JSONObject {
        val standing = JSONArray()
        PUBLISHED[callsign]?.split('-')?.zipWithNext()?.forEach { (from, to) ->
            standing.put(JSONObject().put("callsign", callsign).put("origin", airport(from)).put("destination", airport(to)).put("distance_km", 450.0))
        }
        return JSONObject().put("callsign", callsign).put("tried", JSONArray().put(callsign)).put("now_ms", now()).put("window_ms", 2_592_000_000L)
            .put("count", 0).put("routes", JSONArray()).put("standing_as_of", "2026-10-24").put("standing", standing)
    }

    private fun notFound() = Triple(404, "text/plain", "not found".toByteArray())

    private class Craft(
        val hex: String,
        val callsign: String,
        val reg: String,
        val type: String,
        val lat: Double,
        val lon: Double,
        val altFt: Int?,
        val gsKt: Double,
        val track: Double,
        val squawk: String = "2000",
        val emergency: String = "none",
        val rate: Int? = 0,
    )

    private fun feed(rows: List<Craft>): JSONObject {
        val list = JSONArray()
        for (c in rows) {
            val ac = JSONObject()
                .put("hex", c.hex).put("flight", c.callsign).put("r", c.reg).put("t", c.type).put("category", "A3")
                .put("alt_baro", c.altFt ?: "ground").put("gs", c.gsKt).put("track", c.track)
                .put("squawk", c.squawk).put("emergency", c.emergency)
                .put("lat", c.lat).put("lon", c.lon).put("seen_pos", 0.6)
            c.rate?.let { ac.put("baro_rate", it) }
            list.put(ac)
        }
        return JSONObject().put("ac", list).put("now", now()).put("total", rows.size)
    }

    private class Field(val icao: String, val iata: String, val lat: Double, val lon: Double)

    private fun airport(icao: String?): JSONObject? {
        val f = FIELDS.firstOrNull { it.icao == icao } ?: return null
        return JSONObject().put("icao", f.icao).put("iata", f.iata).put("lat", f.lat).put("lon", f.lon)
    }

    private fun min(minutes: Int) = minutes * 60_000L

    /** A leg in the backend's shape. Times are minutes before now; a null take-off or landing was not heard. */
    private fun leg(
        hex: String,
        callsign: String,
        reg: String,
        type: String,
        status: String,
        firstAgo: Int,
        takeoffAgo: Int?,
        landedAgo: Int?,
        from: String?,
        to: String?,
        maxAlt: Int = 36_000,
        km: Double = 450.0,
    ): JSONObject {
        val t = now() / 60_000L * 60_000L
        val first = t - min(firstAgo)
        val last = if (landedAgo != null) t - min(landedAgo) else if (status == "airborne") t else first + min(47)
        return JSONObject()
            .put("id", "$hex-$first").put("icao", hex).put("callsign", callsign).put("reg", reg).put("type", type)
            .put("status", status).put("first_seen_ms", first)
            .put("takeoff_ms", takeoffAgo?.let { t - min(it) } ?: JSONObject.NULL).put("takeoff_observed", takeoffAgo != null)
            .put("landed_ms", landedAgo?.let { t - min(it) } ?: JSONObject.NULL).put("landing_observed", landedAgo != null)
            .put("last_seen_ms", last)
            .put("origin", airport(from) ?: JSONObject.NULL).put("destination", airport(to) ?: JSONObject.NULL)
            .put("max_alt_ft", maxAlt).put("distance_km", km).put("touch_and_goes", 0)
    }

    private val day = 24 * 60

    /**
     * [leg] with where the backend expects it to land, or as it is on a backend that predicts nothing. A learned
     * route has a [confidence]; a published one has none, and [observations] of 0.
     */
    private fun JSONObject.expected(to: String, confidence: Double?, observations: Int, leftKm: Double, etaIn: Int?): JSONObject {
        if (!predictions) return this
        return put(
            "predicted",
            JSONObject().put("destination", airport(to)).put("source", if (confidence != null) "learned" else "standing")
                .put("confidence", confidence ?: JSONObject.NULL).put("observations", observations)
                .put("distance_remaining_km", leftKm).put("eta_ms", etaIn?.let { now() / 60_000L * 60_000L + min(it) } ?: JSONObject.NULL),
        )
    }

    /** The open aircraft's own flights, newest first: one in the air, landed ones, one that began unheard, one lost. */
    private fun heroLegs(): List<JSONObject> = listOf(
        leg(HERO, "EIN154", "EI-DVM", "A320", "airborne", 44, 38, null, "EIDW", null, 23_000, 262.0),
        leg(HERO, "EIN153", "EI-DVM", "A320", "landed", 190, 187, 118, "EGLL", "EIDW", 24_000, 449.0),
        leg(HERO, "EIN152", "EI-DVM", "A320", "landed", 330, 326, 262, "EIDW", "EGLL", 23_000, 451.0),
        leg(HERO, "EIN16W", "EI-DVM", "A320", "landed", day + 215, null, day + 150, null, "EIDW", 37_000, 1_480.0),
        leg(HERO, "EIN58K", "EI-DVM", "A320", "lost", day + 520, day + 516, null, "EIDW", null, 36_000, 610.0),
        leg(HERO, "EIN5BV", "EI-DVM", "A320", "landed", 2 * day + 95, 2 * day + 91, 2 * day + 10, "LEMD", "EIDW", 38_000, 1_452.0),
    )

    /** The flight of [UNHEARD]: from Amsterdam, last heard on its approach to Heathrow, and closed as landed there. */
    private fun unheardLeg(): JSONObject =
        leg(UNHEARD, "KLM1023", "PH-BXA", "B738", "landed", 95, 90, null, "EHAM", "EGLL")
            .put("landing", "inferred").put("landing_basis", "approach")

    private fun flightsOf(hex: String): JSONObject {
        val legs = when (hex) {
            UNHEARD -> listOf(unheardLeg())
            HERO -> heroLegs()
            LONG_HAUL -> listOf(
                leg(LONG_HAUL, "BAW117", "G-XWBA", "A35K", "airborne", 96, 92, null, "EGLL", null, 38_000, 1_120.0)
                    .expected("KJFK", 0.92, 26, 4_420.0, 322),
            )
            // Left Heathrow, where its published route starts at Stansted: only what it usually does says where it is going.
            DIVERTED_START -> listOf(
                leg(DIVERTED_START, "RYR205", "EI-DWE", "B738", "airborne", 31, 27, null, "EGLL", null, 24_350, 214.0)
                    .expected("EIDW", 0.86, 12, 282.0, 34),
                leg(DIVERTED_START, "RYR204", "EI-DWE", "B738", "landed", 150, 146, 78, "EIDW", "EGLL", 36_000, 452.0),
            )
            else -> emptyList()
        }
        return JSONObject().put("icao", hex).put("now_ms", now()).put("count", legs.size).put("flights", JSONArray(legs))
    }

    /** The same flight number on other days, flown by more than one airframe. 404 for a callsign nobody flew. */
    private fun callsignFlights(callsign: String): Triple<Int, String, ByteArray> {
        if (callsign.uppercase(Locale.US) != "EIN154") return notFound()
        val legs = listOf(
            heroLegs()[0],
            leg("4ca9cd", "EIN154", "EI-DEO", "A320", "landed", day + 52, day + 47, day - 22, "EIDW", "EGLL", 23_000, 452.0),
            leg(HERO, "EIN154", "EI-DVM", "A320", "landed", 2 * day + 49, 2 * day + 44, 2 * day - 20, "EIDW", "EGLL", 23_000, 450.0),
            leg("4cc2a6", "EIN154", "EI-NSA", "A20N", "landed", 3 * day + 80, 3 * day + 71, 3 * day + 2, "EIDW", "EGLL", 25_000, 455.0),
            leg("4ca9cd", "EIN154", "EI-DEO", "A320", "landed", 4 * day + 40, null, 4 * day - 27, null, "EGLL", 23_000, 310.0),
        )
        return json(
            JSONObject().put("callsign", "EIN154").put("tried", JSONArray(listOf("EIN154"))).put("now_ms", now())
                .put("count", legs.size).put("flights", JSONArray(legs)),
        )
    }

    /** Dublin to the Welsh border: taxi, climb, a short cruise and the start of the descent. */
    private fun heroPoints(startMs: Long, endMs: Long, upTo: Double = 1.0): JSONArray {
        val points = JSONArray()
        val steps = 48
        for (i in 0..(steps * upTo).toInt()) {
            val f = i / steps.toDouble()
            val alt = when {
                f < 0.05 -> 0.0
                f < 0.35 -> (f - 0.05) / 0.30 * 23_000
                f < 0.70 -> 23_000.0
                else -> 23_000 - (f - 0.70) / 0.30 * 8_800
            }
            val gs = when {
                f < 0.05 -> 14.0
                f < 0.35 -> 160 + (f - 0.05) / 0.30 * 265
                f < 0.70 -> 425.0 + 6 * Math.sin(f * 40)
                else -> 425 - (f - 0.70) / 0.30 * 53
            }
            points.put(
                JSONArray().put(startMs + ((endMs - startMs) * f).toLong())
                    .put(53.4213 + (52.60 - 53.4213) * f).put(-6.2701 + (-3.20 + 6.2701) * f)
                    .put(Math.round(alt)).put(Math.round(gs * 10) / 10.0).put(118.0),
            )
        }
        return points
    }

    private fun history(): JSONObject {
        val t = now() / 60_000L * 60_000L
        val start = t - min(40)
        val stay = JSONObject().put("started_ms", t - min(118)).put("ended_ms", start).put("last_seen_ms", start)
            .put("lat", 53.4213).put("lon", -6.2701).put("ground", true).put("callsign", "EIN153").put("reg", "EI-DVM")
            .put("type", "A320").put("category", "A3").put("expired", false)
        val segment = JSONObject().put("started_ms", start).put("ended_ms", t).put("open", true).put("points", heroPoints(start, t))
        return JSONObject().put("icao", HERO).put("from_ms", t - min(day)).put("to_ms", t)
            .put("stays", JSONArray().put(stay)).put("segments", JSONArray().put(segment))
    }

    /** Any flight id replays the Dublin to Heathrow leg of earlier today. */
    /** `/v1/playback`: three days up to the last quarter of an hour, with two hours of yesterday missing. */
    private fun playable(): JSONObject {
        val to = now() / STEP * STEP
        val hole = JSONObject().put("from_ms", to - 100 * STEP).put("to_ms", to - 92 * STEP)
        return JSONObject().put("now_ms", now()).put("step_ms", STEP).put("from_ms", to - 288 * STEP).put("to_ms", to)
            .put("holes", JSONArray().put(hole)).put("complete", true).put("sources", JSONArray()).put("archive", JSONObject().put("source", ARCHIVE_NAME))
    }

    /** `/v1/playback/{from_ms}`: the flying of [AIRCRAFT], each on a straight line through where the live map has it, the first from the archive. */
    private fun playedStep(from: Long): JSONObject {
        val tracks = JSONArray()
        for (c in AIRCRAFT.filter { it.altFt != null }) {
            val points = JSONArray()
            for (s in 0..900 step 300) {
                val (lat, lon) = project(c.lat, c.lon, c.gsKt, c.track, s - 450.0)
                points.put(JSONArray().put(s).put(lat).put(lon).put(c.altFt).put(c.gsKt).put(c.track))
            }
            tracks.put(JSONObject().put("icao", c.hex).put("flight", "${c.hex}-${from}").put("callsign", c.callsign).put("reg", c.reg).put("type", c.type)
                .put("source", if (c.hex == HERO) ARCHIVE_NAME else "skytrace").put("points", points))
        }
        return JSONObject().put("from_ms", from).put("to_ms", from + STEP).put("one_in", 1).put("count", tracks.length()).put("tracks", tracks)
            .put("archive", JSONObject().put("source", ARCHIVE_NAME))
    }

    private fun flightTrack(id: String): JSONObject {
        val flown = (heroLegs() + unheardLeg()).firstOrNull { it.getString("id") == id } ?: heroLegs()[2]
        val start = flown.getLong("first_seen_ms")
        return JSONObject().put("now_ms", now()).put("flight", flown).put("points", heroPoints(start, flown.getLong("last_seen_ms")))
    }

    private fun board(icao: String): JSONObject {
        val departures = listOf(
            leg("406b2a", "BAW472", "G-EUUR", "A320", "airborne", 9, 6, null, icao, null).expected("LEBL", 0.9, 18, 1_090.0, 104),
            leg("3c6593", "DLH903", "D-AIMS", "A388", "airborne", 21, 17, null, icao, null).expected("EDDF", null, 0, 540.0, 52),
            leg("4ca87d", "EIN159", "EI-DEH", "A320", "landed", 96, 91, 22, icao, "EIDW"),
            leg("484f6d", "KLM1010", "PH-BXK", "B738", "landed", 110, 104, 48, icao, "EHAM"),
            leg("39856a", "AFR1681", "F-HEPF", "A320", "landed", 131, 127, 70, icao, "LFPG"),
            leg("43c6f4", "", "ZZ336", "A332", "lost", 150, 146, null, icao, null),
            leg("3443c4", "IBE3167", "EC-MXV", "A359", "landed", 214, 208, 74, icao, "LEMD"),
            leg("a7f2b1", "UAL931", "N78004", "B772", "airborne", 260, 252, null, icao, null),
        )
        val arrivals = listOf(
            leg("4ca9cd", "EIN152", "EI-DEO", "A320", "landed", 80, 76, 4, "EIDW", icao),
            leg("3c4b26", "DLH2FK", "D-AIBF", "A319", "landed", 95, 92, 11, "EDDF", icao),
            leg("a4c1f0", "AAL100", "N723AN", "B77W", "landed", 420, null, 19, null, icao),
            leg("4840d6", "KLM1009", "PH-BXK", "B738", "landed", 95, 90, 27, "EHAM", icao),
            leg("34510c", "VLG7822", "EC-NCG", "A20N", "landed", 160, 153, 33, "LEBL", icao),
            leg("406a93", "BAW1445", "G-EUPJ", "A319", "landed", 120, 112, 41, "EGPH", icao),
        )
        // In the air and expected here, soonest first: two the backend learned, one from the published route, one with no speed to time.
        val inbound = listOf(
            leg("4ca215", "EIN168", "EI-DVL", "A320", "airborne", 58, 54, null, "EIDW", null, 23_000, 404.0).expected(icao, 0.94, 31, 61.0, 9),
            leg("3944ef", "AFR1280", "F-GKXS", "A320", "airborne", 49, 44, null, "LFPG", null, 27_000, 251.0).expected(icao, 0.71, 7, 118.0, 17),
            leg("34324e", "IBE3166", "EC-NBE", "A21N", "airborne", 96, 90, null, "LEMD", null, 37_000, 902.0).expected(icao, null, 0, 348.0, 41),
            leg("4d2228", "", "9H-VJM", "GLF6", "airborne", 310, null, null, null, null, 45_000, 3_480.0).expected(icao, 0.5, 2, 1_260.0, null),
        )
        val ground = JSONArray()
        fun onGround(hex: String, callsign: String?, reg: String, type: String, parkedAgo: Int?, gs: Double?, from: JSONObject?) {
            val o = JSONObject().put("icao", hex).put("callsign", callsign ?: JSONObject.NULL).put("reg", reg).put("type", type)
                .put("category", "A3").put("state", if (parkedAgo != null) "parked" else "active")
                .put("lat", 51.47).put("lon", -0.46).put("last_seen_ms", now() - 20_000L)
            parkedAgo?.let { o.put("since_ms", now() - min(it)) }
            gs?.let { o.put("gs_kt", it) }
            from?.let { o.put("flight", it) }
            ground.put(o)
        }
        onGround("4ca9cd", "EIN152", "EI-DEO", "A320", null, 14.0, arrivals[0])
        onGround("3c4b26", "DLH2FK", "D-AIBF", "A319", null, 0.4, arrivals[1])
        onGround("a4c1f0", "AAL100", "N723AN", "B77W", 12, null, arrivals[2])
        onGround("407994", null, "G-STBO", "B77W", 380, null, null)
        onGround("4007f9", "BAW9151", "G-XLEA", "A388", 2 * day + 95, null, null)
        val counts = JSONObject().put("arrivals", 312).put("departures", 298).put("ground", 87).also { if (predictions) it.put("inbound", 23) }
        val board = JSONObject().put("now_ms", now()).put("airport", airport(icao) ?: JSONObject().put("icao", icao))
            .put("window_ms", 12 * 3_600_000L)
            .put("counts", counts)
            .put("arrivals", JSONArray(if (unheard) listOf(unheardLeg()) + arrivals else arrivals)).put("departures", JSONArray(departures)).put("ground", ground)
            .also { if (predictions) it.put("inbound", JSONArray(inbound)) }
        if (predictions) {
            // Eight that usually leave, one of them not heard and one on Tuesdays alone, and two that usually arrive.
            fun usually(callsign: String, from: String, to: String?, inMin: Int, seen: Int, of: Int, state: String = "due", arrives: Int? = null, weekday: JSONObject? = null) =
                JSONObject().put("callsign", callsign).put("origin", airport(from)).put("destination", to?.let { airport(it) } ?: JSONObject.NULL)
                    .put("usual_ms", now() + min(arrives ?: inMin)).put("window_min", 25).put("basis", "habit").put("state", state)
                    .put("seen", seen).put("of", of).put("weekday", weekday ?: JSONObject.NULL).put("days_utc", JSONArray(listOf(1, 2, 3, 4, 5)))
                    .put("last_left_ms", now() - min(day)).also { if (arrives != null) it.put("usual_departure_ms", now() + min(inMin)) }
            val leaving = listOf(
                usually("BAW1476", icao, "EGPH", -47, 5, 5, "late"),
                usually("EIN163", icao, "EIDW", 10, 4, 5),
                usually("BAW552", icao, null, 25, 6, 7),
                usually("DLH2FM", icao, "EDDF", 40, 7, 7),
                usually("TOM9CB", icao, "LEMD", 65, 1, 7, weekday = JSONObject().put("seen", 2).put("of", 2)),
                usually("KLM1012", icao, "EHAM", 95, 7, 7),
                usually("AFR1781", icao, "LFPG", 140, 5, 6),
                usually("VLG7823", icao, "LEBL", 200, 3, 3),
            )
            val landing = listOf(
                usually("EIN170", "EIDW", icao, -40, 5, 5, "late", arrives = 25),
                usually("BAW478", "LEBL", icao, 15, 6, 7, arrives = 130),
            )
            departures[0].put("habit", JSONObject().put("usual_ms", now() - min(18)).put("off_min", 12).put("window_min", 25))
            board.put(
                "usual",
                JSONObject().put("basis", "habit").put("ahead_ms", 4 * 3_600_000L).put("counts", JSONObject().put("departures", 41).put("arrivals", 2))
                    .put("departures_heard", true).put("arrivals_heard", true).put("departures", JSONArray(leaving)).put("arrivals", JSONArray(landing)),
            )
        }
        if (unheard) {
            val flight = unheardLeg()
            counts.put("arrivals_inferred", 1).put("ground_inferred", 1)
            board.put(
                "ground_inferred",
                JSONArray().put(
                    JSONObject().put("icao", UNHEARD).put("callsign", "KLM1023").put("reg", "PH-BXA").put("type", "B738").put("category", "A3")
                        .put("inferred", true).put("basis", "approach").put("state", "inferred").put("since_ms", flight.getLong("last_seen_ms"))
                        .put("last_heard", JSONObject().put("lat", 51.44).put("lon", -0.31).put("alt_ft", 1_400).put("km", 10.6))
                        .put("flight_id", flight.getString("id")).put("flight", flight),
                ),
            )
        }
        return board
    }

    private fun emergencies(): JSONObject {
        fun row(hex: String, callsign: String?, reg: String?, type: String?, lat: Double, lon: Double, alt: Int?, gs: Double?, squawk: String, word: String) =
            JSONObject().put("icao", hex).put("callsign", callsign ?: JSONObject.NULL).put("reg", reg ?: JSONObject.NULL)
                .put("type", type ?: JSONObject.NULL).put("lat", lat).put("lon", lon).put("alt_ft", alt ?: JSONObject.NULL)
                .put("ground", false).put("gs_kt", gs ?: JSONObject.NULL).put("track", 118.0).put("fix_ms", now() - 2_000L)
                .put("src", "adsb.fi").put("kind", "adsb").put("state", "moving").put("squawk", squawk).put("emergency", word)
        return JSONObject().put("now_ms", now()).put("count", 3).put(
            "aircraft",
            JSONArray()
                .put(row(HERO, "EIN154", "EI-DVM", "A320", 52.60, -3.20, 14_200, 372.0, "7700", "general"))
                .put(row("a1b2c3", "N512QS", "N512QS", "C68A", 39.9, -82.1, 41_000, 438.0, "7600", "nordo"))
                .put(row("7c6d2f", null, null, null, -33.9, 151.2, null, null, "7700", "none")),
        )
    }

    private fun stats(): JSONObject {
        val t = now()
        fun feed(src: String, ok: Boolean, lastOkAgo: Int?, live: Int) = JSONObject().put("src", src).put("ok", ok)
            .put("last_ok_ms", lastOkAgo?.let { t - min(it) } ?: JSONObject.NULL).put("failures", if (ok) 0 else 3).put("live", live)
        return JSONObject().put("now_ms", t).put("tracked", 31_764).put("live", 11_482).put("airborne", 9_317)
            .put("on_ground", 2_165).put("parked", 7_656)
            .put("flights", JSONObject().put("today", 48_213).put("day_start_ms", t / 86_400_000L * 86_400_000L).put("airborne", 9_102))
            .put(
                "feeds",
                JSONArray().put(feed("adsb.fi", true, 0, 10_911)).put(feed("adsb.lol", false, 47, 0))
                    .put(feed("opensky", false, null, 0)).put(feed("flyitaly", true, 0, 571)),
            )
            .put("busiest_window_ms", 3_600_000L).put("busiest_airports", JSONArray())
    }

    /**
     * BAW176A as `contract/fixtures/v1_search_estimated.json` has it: silent for 72 minutes over the ocean, at the
     * place the backend reckons. The list is empty unless [listed].
     */
    private fun estimated(listed: Boolean): JSONArray {
        if (!listed) return JSONArray()
        return JSONArray().put(
            JSONObject().put("icao", OCEANIC).put("callsign", "BAW176A").put("reg", JSONObject.NULL).put("type", "B772")
                .put("estimated", true).put("lat", 53.274772).put("lon", -47.407494).put("alt_ft", 38_000).put("gs_kt", 626.1)
                .put("track", 74.4).put("err_m", 460_290.0)
                .put("last", JSONObject().put("fix_ms", now() - min(72) - 20_000L).put("lat", 48.38846).put("lon", -65.72472))
                .put("destination", airport("EGLL")).put("distance_remaining_km", 3_135.7),
        )
    }

    /** [UNHEARD] as the `inferred` of a lookup and of a search has it: at Heathrow's reference point, which is not its position. */
    private fun landed(asked: Boolean): JSONArray {
        val flight = unheardLeg()
        val row = JSONObject().put("icao", UNHEARD).put("callsign", "KLM1023").put("reg", "PH-BXA").put("type", "B738").put("category", "A3")
            .put("inferred", true).put("basis", "approach").put("airport", airport("EGLL")).put("lat", 51.4707).put("lon", -0.4599).put("position", "airport")
            .put("since_ms", flight.getLong("last_seen_ms")).put("last_heard", JSONObject().put("lat", 51.4775).put("lon", -0.31).put("alt_ft", 1_350).put("km", 10.4))
            .put("flight_id", flight.getString("id"))
        return if (asked && landedListed) JSONArray().put(row) else JSONArray()
    }

    private fun search(q: String): JSONObject {
        if (landedListed && q.uppercase(Locale.US).filter { it.isLetterOrDigit() } in setOf("PHBXA", "KLM1023")) {
            val row = landed(true).getJSONObject(0).put("match", "exact").put("field", if ('K' in q.uppercase(Locale.US)) "callsign" else "reg")
            return JSONObject().put("now_ms", now()).put("q", q).put("tried", JSONArray(listOf(q))).put("airlines", JSONArray())
                .put("total", 0).put("results", JSONArray()).put("estimated", JSONArray()).put("inferred", JSONArray().put(row))
        }
        if (q.uppercase(Locale.US).filter { it.isLetterOrDigit() } == "BA176A") {
            val hit = estimated(true).getJSONObject(0).put("match", "exact").put("field", "callsign").put("via", "BA")
            return JSONObject().put("now_ms", now()).put("q", "BA176A").put("tried", JSONArray(listOf("BA176A", "BAW176A", "SHT176A")))
                .put("airlines", JSONArray()).put("total", 0).put("results", JSONArray()).put("estimated", JSONArray().put(hit))
        }
        val asked = q.uppercase(Locale.US).filter { it.isLetterOrDigit() }
        // An address is matched as an address: the aircraft parked for days is found, the one that landed unheard is not.
        if (asked == STOOD.uppercase(Locale.US) || asked == UNHEARD.uppercase(Locale.US)) {
            val results = JSONArray()
            if (asked == STOOD.uppercase(Locale.US)) {
                results.put(
                    JSONObject().put("icao", STOOD).put("callsign", ".EC-JEJ").put("reg", "EC-JEJ").put("type", "A321").put("category", "A3")
                        .put("state", "parked").put("lat", 40.463252).put("lon", -3.535631).put("alt_ft", JSONObject.NULL).put("ground", true)
                        .put("gs_kt", JSONObject.NULL).put("track", JSONObject.NULL).put("fix_ms", now() - 2 * day * 60_000L)
                        .put("age_s", 2 * day * 60.0).put("parked_since_ms", now() - 2 * day * 60_000L).put("match", "exact").put("field", "icao"),
                )
            }
            return JSONObject().put("now_ms", now()).put("q", asked).put("tried", JSONArray(listOf(asked)))
                .put("airlines", JSONArray()).put("total", results.length()).put("results", results).put("estimated", JSONArray())
        }
        fun hit(hex: String, callsign: String, reg: String, type: String, state: String, alt: Int?, gs: Double?, age: Double, via: String?) =
            JSONObject().put("icao", hex).put("callsign", callsign).put("reg", reg).put("type", type).put("category", "A5")
                .put("state", state).put("lat", 51.2).put("lon", -9.8).put("alt_ft", alt ?: JSONObject.NULL)
                .put("ground", alt == null).put("gs_kt", gs ?: JSONObject.NULL).put("track", 281.0)
                .put("fix_ms", now() - (age * 1000).toLong()).put("age_s", age).put("match", "exact").put("field", "callsign")
                .also { o -> via?.let { o.put("via", it) } }
                .also { o -> if (state == "parked") o.put("parked_since_ms", now() - min(200)) }
        val results = JSONArray()
            .put(hit(LONG_HAUL, "BAW117", "G-XWBA", "A35K", "live", 38_000, 471.0, 1.2, "BA"))
            .put(hit("400f02", "SHT117", "G-EUPH", "A319", "parked", null, null, 240.0, "BA"))
            .put(hit("406d8b", "BAW117C", "G-ZBKR", "B789", "quiet", 12_000, 290.0, 1_900.0, null))
        return JSONObject().put("now_ms", now()).put("q", q.uppercase(Locale.US).filter { it.isLetterOrDigit() })
            .put("tried", JSONArray(listOf("BA117", "BAW117", "SHT117")))
            .put(
                "airlines",
                JSONArray().put(
                    JSONObject().put("icao", "BAW").put("iata", "BA").put("name", "British Airways").put("live", 214)
                        .put("alphanumeric", 61).put("example", "BAW12KP"),
                ),
            )
            .put("total", 11).put("results", results).put("estimated", JSONArray())
    }

    private fun photoReply() = JSONObject().put(
        "photos",
        JSONArray().put(
            JSONObject()
                .put("id", "1")
                .put("thumbnail_large", JSONObject().put("src", "https://t.plnspttrs.net/placeholder.png").put("size", JSONObject().put("width", 420).put("height", 280)))
                .put("link", "https://www.planespotters.net/photo/placeholder")
                .put("photographer", "A. Photographer"),
        ),
    )

    /** `/v1/airports/{code}/weather`: a report 20 minutes old, so its day and hour always fit the moment the test runs. */
    private fun weather(icao: String): JSONObject {
        val stamp = SimpleDateFormat("ddHHmm", Locale.US).apply { timeZone = TimeZone.getTimeZone("UTC") }.format(Date(now() - min(20)))
        return JSONObject().put("now_ms", now()).put("airport", airport(icao)).put("fetched_ms", now() - min(2)).put("observed_ms", now() - min(20))
            .put("raw", "$icao ${stamp}Z 24012KT 9999 FEW035 SCT048 11/07 Q1018").put("conditions", "Scattered clouds")
            .put("temp_c", 11).put("dewpoint_c", 7).put("humidity_pct", 76)
            .put("wind", JSONObject().put("dir_deg", 240).put("variable", false).put("speed", 12).put("gust", JSONObject.NULL).put("unit", "kt"))
            .put("pressure", JSONObject().put("value", 1018.0).put("unit", "hPa"))
            .put("source", "NOAA Aviation Weather Center").put("source_url", "https://aviationweather.gov/")
    }

    companion object {
        /** Aer Lingus EIN154, Dublin to Heathrow, squawking 7700 over Wales. */
        const val HERO = "4ca7b5"

        /** BAW176A, which no feed hears: the backend lists it as estimated, never as an aircraft. */
        const val OCEANIC = "400773"

        /** British Airways BAW117, Heathrow to New York, out over the Atlantic. Nothing is wrong with it. */
        const val LONG_HAUL = "406d8a"

        /** KLM1023, last heard on its approach to Heathrow: in no list of aircraft, only its flight is held. */
        const val UNHEARD = "44cc41"

        /** EC-JEJ, parked in Madrid for two days: the search finds it, the lookup by address does not. */
        const val STOOD = "342189"

        /** Ryanair RYR205 over the Midlands, out of Heathrow though its published route leaves Stansted. */
        const val DIVERTED_START = "4ca4e5"

        private val AIRCRAFT = listOf(
            Craft(HERO, "EIN154", "EI-DVM", "A320", 52.60, -3.20, 14_200, 372.0, 118.0, "7700", "general", -1_408),
            Craft(LONG_HAUL, "BAW117", "G-XWBA", "A35K", 51.62, -12.40, 38_000, 471.0, 281.0, "2014", "none", 0),
            Craft("4ca4e5", "RYR205", "EI-DWE", "B738", 52.91, -2.10, 24_350, 388.0, 296.0, "6312", "none", 1_792),
            Craft("3c6593", "DLH903", "D-AIMS", "A388", 51.40, 0.90, 11_025, 301.0, 92.0, "5211", "none", 2_240),
            Craft("406b2a", "BAW472", "G-EUUR", "A320", 51.33, -0.61, 6_400, 262.0, 201.0, "4453", "none", 1_920),
            Craft("407994", "", "G-STBO", "B77W", 51.4749, -0.4708, null, 0.0, 90.0),
            Craft("4ca9cd", "EIN152", "EI-DEO", "A320", 51.4712, -0.4521, null, 14.0, 270.0),
            Craft("43bf95", "GABCD", "G-ABCD", "C172", 51.71, -0.82, 2_100, 96.0, 44.0, "7000", "none", null),
        )

        const val BACKEND_HOST = "skytrace.skylog.lat"

        /** One step of a playback. */
        const val STEP = 900_000L

        /** What VRS standing data lists for the callsigns of [AIRCRAFT], as of its snapshot of 24 October 2026. */
        private val PUBLISHED = mapOf(
            "EIN154" to "EIDW-EGLL",
            "EIN152" to "EIDW-EGLL",
            "BAW117" to "EGLL-KJFK",
            "BAW176A" to "KJFK-EGLL",
            "BAW472" to "EGLL-LEBL",
            "DLH903" to "EGLL-EDDF",
            "RYR205" to "EGSS-EIDW",
        )

        private val FIELDS = listOf(
            Field("EGSS", "STN", 51.885, 0.235),
            Field("EIDW", "DUB", 53.4213, -6.2701),
            Field("EGLL", "LHR", 51.4706, -0.4619),
            Field("EHAM", "AMS", 52.3086, 4.7639),
            Field("LFPG", "CDG", 49.0097, 2.5479),
            Field("EDDF", "FRA", 50.0333, 8.5706),
            Field("EGPH", "EDI", 55.95, -3.3725),
            Field("LEMD", "MAD", 40.4719, -3.5626),
            Field("LEBL", "BCN", 41.2971, 2.0785),
            Field("KJFK", "JFK", 40.6398, -73.7789),
        )
    }
}
