package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Test

/** The departures, arrivals and ground lists an airport sheet infers from live positions when the backend has no board. */
class TrafficTest {
    private val jfk = Airport("KJFK", "JFK", "John F Kennedy Intl", 40.6413, -73.7781, "L", "New York")

    private fun plane(hex: String, lat: Double, lon: Double, altFt: Double, gsKt: Double, trackDeg: Double) =
        VisiblePlane(hex, hex.uppercase(), "A320", "", altFt, gsKt, trackDeg, lat, lon, 1f, Silhouette.NARROW_BODY)

    /** LaGuardia is 9 nm north-west of JFK. An aircraft parked or taxiing there points somewhere, sometimes away from JFK. */
    @Test
    fun anAircraftOnTheGroundAtAnotherFieldIsNoneOfThisOnesTraffic() {
        val parkedAway = plane("lga1", 40.7772, -73.8726, altFt = 0.0, gsKt = 0.0, trackDeg = 330.0)
        val taxiingToward = plane("lga2", 40.7772, -73.8726, altFt = 25.0, gsKt = 18.0, trackDeg = 150.0)
        val traffic = classifyTraffic(jfk, listOf(parkedAway, taxiingToward))
        assertEquals(emptyList<TrafficRow>(), traffic.departures)
        assertEquals(emptyList<TrafficRow>(), traffic.arrivals)
        assertEquals(emptyList<TrafficRow>(), traffic.ground)
    }

    @Test
    fun aircraftHereOnTheGroundOrInTheAirNearbyAreStillListed() {
        val parked = plane("gate", 40.6440, -73.7820, altFt = 0.0, gsKt = 0.0, trackDeg = 90.0)
        val climbingOut = plane("dep", 40.7772, -73.8726, altFt = 4_000.0, gsKt = 250.0, trackDeg = 330.0)
        val onApproach = plane("arr", 40.7772, -73.8726, altFt = 3_000.0, gsKt = 180.0, trackDeg = 150.0)
        val traffic = classifyTraffic(jfk, listOf(parked, climbingOut, onApproach))
        assertEquals(listOf("gate"), traffic.ground.map { it.hex })
        assertEquals(listOf("dep"), traffic.departures.map { it.hex })
        assertEquals(listOf("arr"), traffic.arrivals.map { it.hex })
    }
}
