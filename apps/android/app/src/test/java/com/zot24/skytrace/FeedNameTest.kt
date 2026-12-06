package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Test

class FeedNameTest {
    @Test
    fun namesTheServerByItsHost() {
        assertEquals("skytrace", feedName(DEFAULT_BASE))
        assertEquals("adsb.lol", feedName("https://api.adsb.lol"))
        assertEquals("adsb.lol", feedName("https://api.adsb.lol:443/"))
        assertEquals("skytrace", feedName("http://10.0.2.2:8787"))
        assertEquals("skytrace", feedName("https://notadsb.lol.example"))
    }

    @Test
    fun creditsEveryFeedBehindTheBackend() {
        assertEquals("adsb.fi · adsb.lol · FlyItalyADSB · OpenSky", feedCredit("skytrace"))
        assertEquals("adsb.fi · adsb.lol · FlyItalyADSB · OpenSky", feedCredit("skytrace · stale"))
        assertEquals("adsb.lol", feedCredit("adsb.lol"))
        assertEquals(true, feedLicences("skytrace").contains("FlyItalyADSB (CC BY-SA 4.0)"))
        assertEquals("ADS-B: © adsb.lol contributors (ODbL)", feedLicences("adsb.lol · stale"))
    }
}
