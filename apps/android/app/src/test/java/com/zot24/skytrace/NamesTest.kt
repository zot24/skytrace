package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class NamesTest {
    @Test
    fun callsignPrefixBecomesTheAirlineAndARegistrationDoesNot() {
        assertEquals("Delta", airlineName("DAL404"))
        assertEquals("Delta", airlineName("dal 404"))
        assertEquals("Emirates", airlineName("UAE1"))
        assertEquals("Delta", airlineName("DAL"))
        assertNull(airlineName("N172SP"))
        assertNull(airlineName(""))
    }

    @Test
    fun typeCodeBecomesTheAircraftAndAShorterPrefixDoesNotWin() {
        assertEquals("Boeing 737-800", aircraftName("b738"))
        assertEquals("Boeing 737 MAX 8", aircraftName("B38M"))
        assertEquals("Airbus A320neo", aircraftName("A20N"))
        assertEquals("Cessna Citation V", aircraftName("C560"))
        assertEquals("Cessna Citation Excel", aircraftName("C56X"))
        assertEquals("Gulfstream G650", aircraftName("GLF6"))
        assertEquals("Embraer 175", aircraftName("E75L"))
        assertEquals("Cessna 172", aircraftName("C172"))
        assertNull(aircraftName("ZZZZ"))
        assertNull(aircraftName(""))
    }

    @Test
    fun subtitleNamesTheAirlineTheAircraftAndTheRegistration() {
        assertEquals("Delta · Boeing 737-800 · N33421", flightSubtitle("DAL404", "B738", "N33421"))
        assertEquals("Cessna 172", flightSubtitle("N172SP", "C172", "N172SP"))
        assertEquals("ZZZZ", flightSubtitle("N1", "ZZZZ", "—"))
        assertNull(flightSubtitle("ABCDEF", "—", "—"))
    }
}

class DescribeRouteTest {
    @Test
    fun theCardGetsBothEndsAndAProgressWhenThePlaneIsOnTheLeg() {
        val jfk = Airport("KJFK", "JFK", "John F Kennedy", 40.64, -73.78, "L", "New York")
        val lhr = Airport("EGLL", "LHR", "London Heathrow", 51.47, -0.45, "L", "London")
        val plane = VisiblePlane("abc", "DAL1", "B738", "N1", 35_000.0, 480.0, 50.0, 40.64, -73.78, 1f, Silhouette.NARROW_BODY)
        val route = describeRoute(RouteResult(listOf("KJFK", "EGLL"), RouteCredit.VRS), mapOf("KJFK" to jfk, "EGLL" to lhr), plane, false, 0L)
        assertEquals("JFK", route.from?.code)
        assertEquals("New York", route.from?.place)
        assertEquals("LHR", route.to?.code)
        assertEquals("London", route.to?.place)
        assertEquals(0, route.progressPct)
        assertTrue(route.progress!!.startsWith("0%"))
        assertTrue(route.eta!!.contains("at current speed"))
    }

    @Test
    fun aPlaneOnTheGroundKeepsTheEndsAndDropsTheProgress() {
        val jfk = Airport("KJFK", "JFK", "John F Kennedy", 40.64, -73.78, "L", "New York")
        val lhr = Airport("EGLL", "LHR", "London Heathrow", 51.47, -0.45, "L", "London")
        val plane = VisiblePlane("abc", "DAL1", "B738", "N1", 0.0, 0.0, 0.0, 40.64, -73.78, 1f, Silhouette.NARROW_BODY)
        val route = describeRoute(RouteResult(listOf("KJFK", "EGLL"), RouteCredit.VRS), mapOf("KJFK" to jfk, "EGLL" to lhr), plane, true, 0L)
        assertEquals("JFK", route.from?.code)
        assertEquals("LHR", route.to?.code)
        assertNull(route.progressPct)
        assertNull(route.eta)
    }
}
