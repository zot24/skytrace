package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class RadarTest {
    /** The shape of api.rainviewer.com/public/weather-maps.json on 2026-12-24, cut to three frames. */
    private val index = """{"version":"2.0","generated":1798151130,"host":"https://tilecache.rainviewer.com","radar":{"past":[
        {"time":1798143600,"path":"/v2/radar/2abd2bff2ea9"},{"time":1798150200,"path":"/v2/radar/febd7304013b"},
        {"time":1798144200,"path":"/v2/radar/51cd3dfb3ccf"}],"nowcast":[{"time":1798150800,"path":"/v2/radar/nowcast_x"}]},
        "satellite":{"infrared":[]}}"""

    @Test
    fun theNewestPastFrameIsShownNotAForecast() {
        val frame = parseRadar(index)!!
        assertEquals(1798150200L, frame.timeS)
        assertEquals("https://tilecache.rainviewer.com/v2/radar/febd7304013b/256/{z}/{x}/{y}/2/1_1.png", frame.tiles)
    }

    @Test
    fun aBodyThatIsNotAnIndexGivesNoRadar() {
        assertNull(parseRadar(""))
        assertNull(parseRadar("<html>busy</html>"))
        assertNull(parseRadar("""{"host":"https://tilecache.rainviewer.com"}"""))
        assertNull(parseRadar("""{"host":"https://tilecache.rainviewer.com","radar":{"past":[]}}"""))
    }

    @Test
    fun onlyHttpsHostsAndPlainPathsAreUsed() {
        assertNull(parseRadar(index.replace("https://tilecache", "http://tilecache")))
        val odd = """{"host":"https://tilecache.rainviewer.com","radar":{"past":[{"time":5,"path":"/v2/{z}?x=1"},{"time":4,"path":"/v2/radar/ok"}]}}"""
        assertEquals(4L, parseRadar(odd)!!.timeS)
    }
}
