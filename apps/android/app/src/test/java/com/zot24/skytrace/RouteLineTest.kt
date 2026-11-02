package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

class RouteLineTest {
    @Test
    fun aLongRouteBendsNorthAndKeepsItsEnds() {
        val line = routeLine(listOf(40.64 to -73.78, 51.47 to -0.45))
        assertEquals(1, line.size)
        val points = line[0]
        assertEquals(40.64, points.first().first, 1e-6)
        assertEquals(-73.78, points.first().second, 1e-6)
        assertEquals(51.47, points.last().first, 0.05)
        assertEquals(-0.45, points.last().second, 0.05)
        assertTrue(points.maxOf { it.first } > 52.5)
    }

    @Test
    fun aPacificRouteSplitsInsteadOfCrossingTheWorld() {
        val line = routeLine(listOf(35.55 to 139.78, 33.94 to -118.41))
        assertTrue(line.size >= 2)
        for (segment in line) {
            assertTrue(segment.size >= 2)
            for (index in 1 until segment.size) {
                assertTrue(abs(segment[index].second - segment[index - 1].second) <= 180.0)
            }
        }
    }

    @Test
    fun aSingleStopDrawsNothing() {
        assertTrue(routeLine(listOf(40.64 to -73.78)).isEmpty())
    }

    @Test
    fun twoLegsStayOneLineWhenTheyDoNotCrossTheDateLine() {
        val line = routeLine(listOf(40.64 to -73.78, 41.98 to -87.90, 33.94 to -118.41))
        assertEquals(1, line.size)
        assertTrue(line[0].size > 4)
    }
}
