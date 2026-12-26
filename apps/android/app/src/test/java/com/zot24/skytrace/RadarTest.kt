package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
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

    private fun alpha(pixel: Int) = radarInk(pixel) ushr 24

    /** The colours are RainViewer's own table for "Universal Blue", by dBZ. */
    @Test
    fun lightRainIsNearlyInvisibleAndHeavyRainClear() {
        // Echoes too weak to be rain, tan and translucent in the tile, and the snow table's like, are left out.
        assertEquals(0, radarInk(0x14636159))
        assertEquals(0, radarInk(0xBEDED097.toInt()))
        assertEquals(0, radarInk(0xF2BFFFFF.toInt()))
        assertEquals(0, radarInk(0))
        // Rain: 15, 20, 25, 30 and 34 dBZ. The tile has the lightest brightest; here it is the faintest.
        val rain = listOf(0xFF88DDEE, 0xFF00A3E0, 0xFF0077AA, 0xFF005588, 0xFF004768).map { alpha(it.toInt()) }
        assertEquals(rain.sorted(), rain)
        assertTrue("15 dBZ at ${rain[0]}", rain[0] in 10..20)
        assertTrue("20 dBZ at ${rain[1]}", rain[1] < 50)
        assertTrue("30 dBZ at ${rain[3]}", rain[3] > 128)
        assertEquals(179, rain[4])
        // The heaviest blue is repainted a blue that shows on a dark map, not the tile's navy.
        assertEquals(0x2E7DFF, radarInk(0xFF004768.toInt()) and 0xffffff)
        // 35 dBZ and up keeps its colour and is the clearest of all: yellow, red, magenta, white.
        for (heavy in listOf(0xFFFFEE00, 0xFFFF4400, 0xFFFF77FF, 0xFFFFFFFF)) {
            assertEquals(heavy.toInt() and 0xffffff, radarInk(heavy.toInt()) and 0xffffff)
            assertEquals(217, alpha(heavy.toInt()))
        }
        // The dark red of 54 dBZ would sink into a dark map.
        assertEquals(0xD00000, radarInk(0xFF5D0000.toInt()) and 0xffffff)
        // Snow: 10, 20 and 35 dBZ, in its own colours.
        val snow = listOf(0xFFBFFFFF, 0xFF7FBFFF, 0xFF3F7FFF).map { alpha(it.toInt()) }
        assertEquals(snow.sorted(), snow)
        assertTrue(snow[0] in 10..20)
        assertEquals(179, snow[2])
        assertEquals(0x7FBFFF, radarInk(0xFF7FBFFF.toInt()) and 0xffffff)
    }

    @Test
    fun onlyRadarTilesAreRepainted() {
        assertTrue(isRadarTile("tilecache.rainviewer.com", "/v2/radar/febd7304013b/256/5/9/11/2/1_1.png"))
        assertTrue(!isRadarTile("tilecache.rainviewer.com", "/v2/coverage/0/256/5/9/11/0/0_0.png"))
        assertTrue(!isRadarTile("api.rainviewer.com", "/public/weather-maps.json"))
        assertTrue(!isRadarTile("notrainviewer.com", "/v2/radar/x/256/5/9/11/2/1_1.png"))
        assertTrue(!isRadarTile("tiles.openfreemap.org", "/planet/5/9/11/2/1_1.png"))
    }

    /** Under the labels the base map ends with, so they read through rain; never under its roads and buildings. */
    @Test
    fun theRadarGoesUnderTheBaseMapsLabelsAndTheAppsOwnLayers() {
        val own = listOf("airports-large" to false, "airports-medium" to false, "airport-labels" to true, "planes" to true)
        // OpenFreeMap's dark style names the seas early, under its buildings and roads.
        val dark = listOf("background" to false, "water" to false, "water_name" to true, "building" to false, "highway_major" to false, "boundary" to false, "highway_name" to true, "place_city" to true)
        assertEquals("highway_name", radarGoesUnder(dark + own))
        // The satellite style has no labels: just under the airports.
        assertEquals("airports-large", radarGoesUnder(listOf("bg" to false, "eox" to false) + own))
        assertNull(radarGoesUnder(dark))
    }

    @Test
    fun onlyHttpsHostsAndPlainPathsAreUsed() {
        assertNull(parseRadar(index.replace("https://tilecache", "http://tilecache")))
        val odd = """{"host":"https://tilecache.rainviewer.com","radar":{"past":[{"time":5,"path":"/v2/{z}?x=1"},{"time":4,"path":"/v2/radar/ok"}]}}"""
        assertEquals(4L, parseRadar(odd)!!.timeS)
    }
}
