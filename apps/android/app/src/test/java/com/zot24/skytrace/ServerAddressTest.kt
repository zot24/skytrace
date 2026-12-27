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
            assertEquals(feed, DEFAULT_BASE, serverFor(feed, null))
            // Not even a verdict that calls it a backend makes a feed's host the address.
            assertEquals(feed, DEFAULT_BASE, serverFor(feed, serverVerdict(feed, true)))
            assertEquals(feed, SavedServer.FEED, savedServer(feed, serverVerdict(feed, true)))
        }
        for (own in listOf(DEFAULT_BASE, "http://10.0.2.2:8787", "https://notadsb.lol.example", "https://skytrace.example/adsb.lol", "http://localhost:8787")) {
            assertFalse(own, isFeedHost(own))
            assertNull(own, feedRefusal(own))
            assertEquals(own, own, serverFor(own, serverVerdict(own, true)))
        }
        assertEquals(
            "api.adsb.lol is an ADS-B feed, not a Skytrace backend. Skytrace reads feeds only through its backend, so this address was not saved.",
            feedRefusal("https://api.adsb.lol"),
        )
    }

    @Test
    fun aSavedFeedAddressIsSetAsideAndSaidSo() {
        assertEquals(DEFAULT_BASE, serverFor(null, null))
        assertEquals(DEFAULT_BASE, serverFor(" ", null))
        assertNull(savedNote(null, null))
        assertNull(savedNote(DEFAULT_BASE, null))
        assertNull(savedNote("http://10.0.2.2:8787", "ok http://10.0.2.2:8787"))
        assertEquals(
            "The saved address api.adsb.lol is an ADS-B feed. Skytrace no longer reads feeds itself, so it uses skytrace.skylog.lat.",
            savedNote("https://api.adsb.lol", null),
        )
    }

    /** An earlier release saved any address typed. Such an address is used only once its /health said it is a backend. */
    @Test
    fun aSavedAddressIsUsedOnlyOnceItAnsweredAsABackend() {
        val own = "https://tracker.example"
        val health = """{"ok":true,"now_ms":1798376977720,"tracked":26871,"live":9055}"""
        // Saved by an earlier release: no verdict, so the default is asked until its one /health has answered.
        assertEquals(SavedServer.UNASKED, savedServer(own, null))
        assertEquals(DEFAULT_BASE, serverFor(own, null))
        assertEquals(
            "Asking the saved address tracker.example whether it is a Skytrace backend. Until it answers, Skytrace uses skytrace.skylog.lat.",
            savedNote(own, null),
        )
        // A verdict about another address says nothing about this one.
        assertEquals(SavedServer.UNASKED, savedServer(own, serverVerdict("https://other.example", true)))
        assertEquals(DEFAULT_BASE, serverFor(own, serverVerdict("https://other.example", true)))

        assertEquals("ok $own", savedVerdict(own, 200 to health))
        assertEquals(SavedServer.BACKEND, savedServer(own, "ok $own"))
        assertEquals(own, serverFor(own, "ok $own"))
        assertNull(savedNote(own, "ok $own"))

        // A web page, a feed-shaped reply, a 404: not a backend, kept, and the default from then on.
        for (reply in listOf(200 to "<!doctype html>", 200 to """{"ac":[],"now":1,"total":0}""", 404 to "not found", 403 to health)) {
            assertEquals(reply.toString(), "no $own", savedVerdict(own, reply))
        }
        assertEquals(SavedServer.NOT_BACKEND, savedServer(own, "no $own"))
        assertEquals(DEFAULT_BASE, serverFor(own, "no $own"))
        assertEquals(
            "The saved address tracker.example is not a Skytrace backend, so Skytrace uses skytrace.skylog.lat and asks tracker.example nothing more.",
            savedNote(own, "no $own"),
        )

        // Nothing answered, or the server failed: no verdict, the default for now, and asked again at the next start.
        assertNull(savedVerdict(own, null))
        assertNull(savedVerdict(own, 502 to "bad gateway"))
        assertEquals(
            "Nothing answered at the saved address tracker.example, so Skytrace uses skytrace.skylog.lat. It is asked again the next time the app starts.",
            savedSilentNote(own),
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
        assertTrue(FEED_LICENCES.contains("Earlier flights: adsb.lol globe_history (ODbL 1.0)"))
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
                "https://github.com/adsblol",
            ),
            FEED_LINKS.map { it.url },
        )
    }
}
