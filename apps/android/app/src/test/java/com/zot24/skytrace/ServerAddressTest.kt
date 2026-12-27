package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ServerAddressTest {
    @Test
    fun anAdsbFeedIsNeverTheServer() {
        for (feed in listOf(
            "https://api.adsb.lol",
            "https://api.adsb.lol:443/",
            "http://adsb.lol",
            "https://opendata.adsb.fi/api",
            "https://api.airplanes.live/v2",
            "https://api.adsb.one",
            "https://opensky-network.org/api",
            "https://api.flyitalyadsb.com",
            "https://user@API.ADSB.LOL/",
            "https://adsbexchange.com",
            "https://api.adsb.lol#x",
        )) {
            assertTrue(feed, isFeedHost(feed))
            assertNotNull(feed, feedRefusal(feed))
            assertEquals(feed, DEFAULT_BASE, serverFor(feed))
        }
        for (own in listOf(DEFAULT_BASE, "http://10.0.2.2:8787", "https://notadsb.lol.example", "https://skytrace.example/adsb.lol", "http://localhost:8787")) {
            assertFalse(own, isFeedHost(own))
            assertNull(own, feedRefusal(own))
            assertEquals(own, own, serverFor(own))
        }
        assertEquals(
            "api.adsb.lol is an ADS-B feed, not a Skytrace backend. Skytrace reads feeds only through its backend, so this address was not saved.",
            feedRefusal("https://api.adsb.lol"),
        )
    }

    @Test
    fun aSavedFeedAddressIsSetAsideAndSaidSo() {
        assertEquals(DEFAULT_BASE, serverFor(null))
        assertEquals(DEFAULT_BASE, serverFor(" "))
        assertNull(savedFeedNote(null))
        assertNull(savedFeedNote("http://10.0.2.2:8787"))
        assertEquals(
            "The saved address api.adsb.lol is an ADS-B feed. Skytrace no longer reads feeds itself, so it uses skytrace.skylog.lat.",
            savedFeedNote("https://api.adsb.lol"),
        )
    }

    @Test
    fun aTypedAddressGetsASchemeAndLosesItsSlash() {
        assertEquals(DEFAULT_BASE, cleanServer("  "))
        assertEquals("http://10.0.2.2:8787", cleanServer(" 10.0.2.2:8787/ "))
        assertEquals("https://sky.example", cleanServer("https://sky.example//"))
        assertEquals("https://sky.example/health", healthUrl("https://sky.example/"))
    }

    @Test
    fun onlyASkytraceHealthReplyMakesABackend() {
        // The first keys of the deployed backend's /health on 27 December 2026.
        val health = """{"ok":true,"now_ms":1798376977720,"tracked":26871,"live":9055,"stationary":15206,"ticking":true,"last_tick":{}}"""
        assertTrue(isSkytraceHealth(health))
        assertNull(healthRefusal("https://sky.example", 200 to health))
        // A backend that is up but not ticking is still a backend.
        assertTrue(isSkytraceHealth("""{"ok":false,"now_ms":1798376977720,"tracked":0,"live":0}"""))
        // An adsb.lol-shaped reply, another service's health, a web page.
        for (other in listOf(
            """{"ac":[],"msg":"No error","now":1798376977720,"total":0,"ctime":1798376977720,"ptime":0}""",
            """{"status":"ok"}""",
            """{"ok":true}""",
            """{"ok":"true","now_ms":1,"tracked":1,"live":1}""",
            "<!doctype html><title>hello</title>",
            "",
        )) {
            assertFalse(other, isSkytraceHealth(other))
            assertEquals(
                "sky.example is not a Skytrace backend: its /health is not a Skytrace reply. This address was not saved.",
                healthRefusal("https://sky.example:8443/", 200 to other),
            )
        }
        assertEquals(
            "sky.example is not a Skytrace backend: its /health answered HTTP 404. This address was not saved.",
            healthRefusal("https://sky.example", 404 to health),
        )
        assertEquals("Nothing answered at sky.example, so this address was not saved.", healthRefusal("https://sky.example", null))
    }

    @Test
    fun creditsEveryFeedBehindTheBackend() {
        assertEquals("adsb.fi · adsb.lol · FlyItalyADSB · OpenSky", feedCredit("skytrace"))
        assertEquals("adsb.fi · adsb.lol · FlyItalyADSB · OpenSky", feedCredit("skytrace · stale"))
        assertNull(feedCredit("synthetic"))
        assertNull(feedCredit("connecting"))
        assertTrue(FEED_LICENCES.contains("FlyItalyADSB (CC BY-SA 4.0)"))
    }

    @Test
    fun theCreditsLinkEveryFeedAndTheLicenceItsDataIsUnder() {
        assertEquals(
            listOf(
                "https://adsb.fi",
                "https://adsb.lol",
                "https://opendatacommons.org/licenses/odbl/1-0/",
                "https://flyitalyadsb.com",
                "https://creativecommons.org/licenses/by-sa/4.0/",
                "https://opensky-network.org",
            ),
            FEED_LINKS.map { it.url },
        )
    }
}
