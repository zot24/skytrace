package com.zot24.skytrace

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/**
 * An airport's ground count comes from the backend, which counts every aircraft it holds. The rows of a point
 * query hold only the 200 parked aircraft nearest the centre of the view: around New York that was all of
 * Teterboro and a part of Kennedy that changed as the map moved.
 */
class GroundCountTest {
    private val jfk = Airport("KJFK", "JFK", "John F Kennedy", 40.6394, -73.7793, "L", "New York")
    private val teb = Airport("KTEB", "TEB", "Teterboro", 40.8501, -74.0608, "M", "Teterboro")
    private val lga = Airport("KLGA", "LGA", "LaGuardia", 40.7772, -73.8726, "L", "New York")
    private val airports = AirportGrid(listOf(jfk, teb, lga))
    private val counted = listOf(GroundAirport("KJFK", 40.6394, -73.7793, 260, 2), GroundAirport("KTEB", 40.8501, -74.0608, 30, 0)).associateBy { it.icao }
    private val nyc = ViewBox(40.4, 41.0, -74.4, -73.5)

    private fun parked(hex: String, lat: Double, lon: Double) =
        VisiblePlane(hex, "", "A320", "", 0.0, 0.0, 0.0, lat, lon, REST_OPACITY, Silhouette.NARROW_BODY, resting = true)

    private fun flying(hex: String, lat: Double, lon: Double) =
        VisiblePlane(hex, "", "A320", "", 3_000.0, 180.0, 0.0, lat, lon, 1f, Silhouette.NARROW_BODY)

    private fun apron(at: Airport, prefix: String, count: Int) = (0 until count).map {
        parked("$prefix%03d".format(it), at.lat + (it / 8) * 5.4e-4, at.lon + (it % 8) * 7.1e-4)
    }

    private fun counts(picture: GroundPicture) = picture.markers.associate { it.icao to it.count }

    @Test
    fun aReplyWithAirportsGivesEachAirportsGround() {
        val body = """{"now":5,"ac":[],"airports":[{"icao":"KJFK","lat":40.6394,"lon":-73.7793,"parked":260,"moving":2},
            {"icao":" KTEB ","lat":40.8501,"lon":-74.0608,"parked":30,"moving":0}]}"""
        val ground = parseFeed(body, 5L)!!.ground!!
        assertEquals(listOf(GroundAirport("KJFK", 40.6394, -73.7793, 260, 2), GroundAirport("KTEB", 40.8501, -74.0608, 30, 0)), ground)
        assertEquals(listOf(262, 30), ground.map { it.total })
        // Nobody on any ground is an answer, and not the same as a reply that does not say.
        assertEquals(emptyList<GroundAirport>(), parseFeed("""{"now":5,"ac":[],"airports":[]}""", 5L)!!.ground)
    }

    @Test
    fun aReplyWithoutAirportsFromAnOlderBackendOrAdsbLolSaysNothingOfTheGround() {
        assertNull(parseFeed("""{"now":5,"ac":[{"hex":"aaaaaa","lat":1,"lon":1}]}""", 5L)!!.ground)
        assertNull(parseFeed("""{"now":5,"ac":[],"airports":null}""", 5L)!!.ground)
        assertNull(parseGroundAirports(JSONObject("""{"airports":"KJFK"}""")))
    }

    @Test
    fun aRowThatIsNotAnAirportWithTwoCountsIsLeftOut() {
        val rows = """{"airports":[null,4,{"icao":"KLGA","lat":40.7,"lon":-73.9,"parked":3},{"icao":"","lat":1,"lon":1,"parked":1,"moving":1},
            {"icao":"KEWR","lat":"x","lon":-74,"parked":1,"moving":1},{"icao":"KBOS","lat":42.36,"lon":-71,"parked":-1,"moving":0},
            {"icao":"KPHL","lat":39.87,"lon":-75.24,"parked":4,"moving":0}]}"""
        assertEquals(listOf(GroundAirport("KPHL", 39.87, -75.24, 4, 0)), parseGroundAirports(JSONObject(rows)))
    }

    /** The defect: 200 parked rows, Teterboro's 30 and 170 of Kennedy's 260, or none of Teterboro's from another centre. */
    @Test
    fun anAirportsMarkerSaysTheBackendsCountWhicheverRowsTheReplyHeld() {
        val nearTeterboro = apron(teb, "t", 30) + apron(jfk, "j", 170)
        val nearKennedy = apron(jfk, "j", 200)
        assertEquals(mapOf("KTEB" to 30, "KJFK" to 170), counts(collapseParked(nearTeterboro, 8.0, emptySet(), airports)))
        assertEquals(mapOf("KJFK" to 200), counts(collapseParked(nearKennedy, 8.0, emptySet(), airports)))
        for (rows in listOf(nearTeterboro, nearKennedy, emptyList())) {
            val out = collapseParked(rows + flying("fly", jfk.lat, jfk.lon), 8.0, emptySet(), airports, counted)
            assertEquals(mapOf("KJFK" to 262, "KTEB" to 30), counts(out))
            assertEquals(listOf("fly"), out.planes.map { it.hex })
            // The marker sits on the airport, not on the middle of the rows that happened to be listed.
            val marker = out.markers.first { it.icao == "KJFK" }
            assertEquals(listOf(jfk.lat, jfk.lon), listOf(marker.lat, marker.lon))
        }
    }

    @Test
    fun anAirportTheBackendDidNotCountKeepsTheCountOfItsRows() {
        // LaGuardia is not in the backend's list: twelve rows are twelve. An older backend sends no list at all.
        val rows = apron(lga, "l", 12) + apron(jfk, "j", 40)
        assertEquals(mapOf("KLGA" to 12, "KJFK" to 262, "KTEB" to 30), counts(collapseParked(rows, 8.0, emptySet(), airports, counted)))
        assertEquals(mapOf("KLGA" to 12, "KJFK" to 40), counts(collapseParked(rows, 8.0, emptySet(), airports, null)))
        assertEquals(mapOf("KLGA" to 12, "KJFK" to 40), counts(collapseParked(rows, 8.0, emptySet(), airports, emptyMap())))
    }

    @Test
    fun pinnedAircraftAreIconsAndComeOffTheirAirportsCount() {
        val out = collapseParked(apron(jfk, "j", 40), 8.0, setOf("j007", "j008"), airports, counted)
        assertEquals(listOf("j007", "j008"), out.planes.map { it.hex })
        assertEquals(mapOf("KJFK" to 260, "KTEB" to 30), counts(out))
        // A count that has not caught up with the rows still leaves a marker for the aircraft folded into it.
        val stale = mapOf("KJFK" to GroundAirport("KJFK", jfk.lat, jfk.lon, 1, 0))
        assertEquals(mapOf("KJFK" to 1), counts(collapseParked(apron(jfk, "j", 3), 8.0, setOf("j000"), airports, stale)))
        assertEquals(emptyMap<String, Int>(), counts(collapseParked(listOf(parked("j000", jfk.lat, jfk.lon)), 8.0, setOf("j000"), airports, stale)))
    }

    @Test
    fun anAircraftTheBackendCountedAtAnAirportIsNotADotBesideItToo() {
        // 3.4 nm from Kennedy: past the app's own 3 nm, inside the backend's 7 km.
        val far = parked("edge", jfk.lat + 3.4 / 60.0, jfk.lon)
        assertEquals(listOf(ParkedMarker(far.lat, far.lon, 1, "")), collapseParked(listOf(far), 8.0, emptySet(), airports).markers)
        assertEquals(mapOf("KJFK" to 262, "KTEB" to 30), counts(collapseParked(listOf(far), 8.0, emptySet(), airports, counted)))
        assertEquals(3.0, groundReachNm(null), 0.0)
        assertEquals(7.0 / 1.852, groundReachNm(counted), 0.0)
    }

    @Test
    fun closerInTheAircraftAreIconsAndTheCountsAreNotDrawn() {
        val rows = apron(jfk, "j", 40)
        assertEquals(emptyList<ParkedMarker>(), collapseParked(rows, 12.0, emptySet(), airports, counted).markers)
        assertEquals(rows, collapseParked(rows, PARKED_EXPAND_ZOOM, emptySet(), airports, counted).planes)
    }

    @Test
    fun theHeaderCountsTheGroundAsTheMarkersDo() {
        val rows = apron(teb, "t", 30) + apron(jfk, "j", 170) + apron(lga, "l", 12) + flying("fly", 40.7, -73.9) + parked("strip", 40.5, -74.3)
        // Without the backend's counts: the rows. With them: Kennedy's 262 and Teterboro's 30, LaGuardia's 12 rows, and the one at no airport.
        assertEquals(ShownCount(flying = 1, ground = 213), countShown(rows, nyc))
        assertEquals(ShownCount(flying = 1, ground = 262 + 30 + 12 + 1), countShown(rows, nyc, counted, airports))
        // An airport outside the view adds nothing, and neither do its rows.
        val manhattan = ViewBox(40.7, 41.0, -74.4, -73.5)
        assertEquals(ShownCount(flying = 1, ground = 30 + 12), countShown(rows, manhattan, counted, airports))
        // No view yet: everything held.
        assertEquals(ShownCount(flying = 1, ground = 305), countShown(rows, null, counted, airports))
    }
}
