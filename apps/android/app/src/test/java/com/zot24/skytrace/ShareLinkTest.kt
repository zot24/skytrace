package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ShareLinkTest {
    private val detail = PlaneDetail(
        hex = "4ca7b5", title = "RYR1AB", type = "B738", reg = "EI-EFZ", altitude = "34,000 ft", onGround = false,
        speed = "452 kt", heading = "090°", seen = "", lat = 51.23456, lon = -0.12344,
    )

    @Test
    fun aSharedFlightSaysWhatWhereAndHowToOpenIt() {
        assertEquals(
            "RYR1AB · EI-EFZ · B738\nDUB → STN\nAt 51.2346, -0.1234 · 34,000 ft · 452 kt\nTrack it on Skytrace: https://skytrace.skylog.lat/#7.00/51.2346/-0.1234/ac/4ca7b5",
            shareText(detail, "DUB → STN"),
        )
    }

    @Test
    fun unknownsAreLeftOut() {
        val bare = detail.copy(title = "4CA7B5", type = "—", reg = "—")
        assertEquals("4CA7B5\nAt 51.2346, -0.1234 · 34,000 ft · 452 kt\nTrack it on Skytrace: https://skytrace.skylog.lat/#7.00/51.2346/-0.1234/ac/4ca7b5", shareText(bare, null))
        assertEquals(3, shareText(detail, "  ").lines().size)
    }

    @Test
    fun anAircraftOnTheGroundOrRestingSaysSo() {
        assertEquals("On the ground at 51.2346, -0.1234", shareText(detail.copy(onGround = true), null).lines()[1])
        assertEquals("Last heard at 51.2346, -0.1234", shareText(detail.copy(onGround = true, resting = true), null).lines()[1])
        assertTrue(shareText(detail.copy(onGround = true), null).endsWith("https://skytrace.skylog.lat/#11.00/51.2346/-0.1234/ac/4ca7b5"))
    }

    @Test
    fun theSharedLinkOpensTheSameAircraft() {
        val link = shareText(detail, null).lines().last().substringAfter(": ")
        assertEquals(AppLink.AircraftLink("4ca7b5"), parseAppLink(link))
    }

    @Test
    fun theWidgetsLinksStillOpen() {
        assertEquals(AppLink.AirportLink("EGLL"), parseAppLink("skytrace://airport/EGLL"))
        assertEquals(AppLink.AircraftLink("40649f"), parseAppLink("skytrace://aircraft/40649f"))
    }

    @Test
    fun aLinkThatPassedThroughOtherAppsIsForgiven() {
        assertEquals(AppLink.AircraftLink("4ca7b5"), parseAppLink(" SKYTRACE://Aircraft/4CA7B5/?utm=x "))
        assertEquals(AppLink.AirportLink("EGLL"), parseAppLink("skytrace://airport/egll#top"))
        assertEquals(AppLink.AircraftLink("~2a91c3"), parseAppLink("skytrace://aircraft/~2a91c3"))
    }

    @Test
    fun anythingElseIsNotALink() {
        assertNull(parseAppLink(null))
        assertNull(parseAppLink(""))
        assertNull(parseAppLink("https://example.com/aircraft/4ca7b5"))
        assertNull(parseAppLink("skytrace://aircraft/"))
        assertNull(parseAppLink("skytrace://aircraft/4ca7b5/extra"))
        assertNull(parseAppLink("skytrace://aircraft/4ca7b5,4ca7b6"))
        assertNull(parseAppLink("skytrace://aircraft/../../v1"))
        assertNull(parseAppLink("skytrace://settings/x"))
    }

    @Test
    fun anAddressThatIsNotOneHasNoLink() {
        assertNull(aircraftLink("nope"))
        assertEquals("skytrace://aircraft/4ca7b5", aircraftLink(" 4CA7B5"))
    }

    /**
     * `contract/links.json`, which the web app's `test/contract.test.ts` reads too: what a share sends is what
     * the web app writes for the same aircraft and place, and each link opens here what it names there.
     */
    @Test
    fun linksAreWrittenAndReadAsTheWebAppWritesAndReadsThem() {
        var dir: java.io.File? = java.io.File(System.getProperty("user.dir")!!).absoluteFile
        while (dir != null && !java.io.File(dir, "contract/links.json").isFile) dir = dir.parentFile
        val links = org.json.JSONObject(java.io.File(dir!!, "contract/links.json").readText())
        assertEquals(WEB_HOST, links.getString("host"))
        val shared = links.getJSONArray("shared")
        for (i in 0 until shared.length()) {
            val s = shared.getJSONObject(i)
            val url = "https://$WEB_HOST/" + s.getString("hash")
            assertEquals(url, aircraftWebLink(s.getString("hex"), s.getDouble("lat"), s.getDouble("lon"), s.getDouble("zoom")))
            assertEquals(AppLink.AircraftLink(s.getString("hex")), parseAppLink(url))
        }
        val opens = links.getJSONArray("opens")
        for (i in 0 until opens.length()) {
            val o = opens.getJSONObject(i)
            val link = o.getJSONObject("link")
            // The app has an aircraft and an airport to open. A flight opens the aircraft that flew it, and
            // the web app's other views open nothing here.
            // A past moment opens whatever else the link names, and with the place it names.
            val moment = link.takeIf { it.has("at") }?.let { at ->
                AppLink.PastLink(
                    at.getLong("at"),
                    hex = at.optString("aircraft").ifEmpty { null },
                    flightId = at.optString("flight").ifEmpty { null },
                    place = if (at.has("zoom")) CameraJump(at.getDouble("lat"), at.getDouble("lon"), at.getDouble("zoom")) else null,
                )
            }
            val expected = moment ?: when {
                link.has("aircraft") -> AppLink.AircraftLink(link.getString("aircraft"))
                link.has("flight") -> link.getString("flight").let { AppLink.AircraftLink(it.substringBefore('-'), it) }
                link.has("airport") -> AppLink.AirportLink(link.getString("airport"))
                else -> null
            }
            assertEquals(o.getString("hash"), expected, parseAppLink("https://$WEB_HOST/" + o.getString("hash")))
        }
        assertTrue(shared.length() >= 4 && opens.length() >= 20)
    }

    @Test
    fun aMomentIsSharedAsTheWebAppWritesIt() {
        val view = CameraJump(50.0, 8.0, 5.0)
        assertEquals("https://$WEB_HOST/#5.00/50.0000/8.0000/at/2026-12-17T14:05Z", momentWebLink(1_797_516_300_000L, view, null))
        assertEquals("https://$WEB_HOST/#5.00/50.0000/8.0000/at/2026-12-17T14:05:30Z/ac/4ca7b5", momentWebLink(1_797_516_330_400L, view, "4CA7B5"))
        assertEquals("https://$WEB_HOST/#/at/2026-12-17T14:05Z", momentWebLink(1_797_516_300_000L, null, null))
        assertEquals(AppLink.PastLink(1_797_516_330_000L, "4ca7b5", null, view), parseAppLink(momentWebLink(1_797_516_330_400L, view, "4ca7b5")))
    }

    /** The scheme of the web app's `src/link.ts`, with the examples of its README and its tests. */
    @Test
    fun aWebAppLinkOpensWhatItNames() {
        assertEquals(AppLink.AircraftLink("3420cc"), parseAppLink("https://skytrace.skylog.lat/#11.00/41.3000/2.0800/ac/3420cc"))
        assertEquals(AppLink.AircraftLink("3420cc"), parseAppLink("https://skytrace.skylog.lat/#9.50/41.3000/2.0800/ac/3420CC"))
        assertEquals(AppLink.AirportLink("LEBL"), parseAppLink("https://skytrace.skylog.lat/#11.00/41.3000/2.0800/apt/LEBL"))
        assertEquals(AppLink.AirportLink("BCN"), parseAppLink("https://skytrace.skylog.lat/#/apt/bcn"))
        assertEquals(AppLink.AircraftLink("~2a91c3"), parseAppLink("https://skytrace.skylog.lat/#/ac/~2a91c3"))
        assertEquals(AppLink.AircraftLink("4ca7b5"), parseAppLink("HTTPS://Skytrace.Skylog.Lat/?utm=x#7.00/51.2346/-0.1234/ac/4ca7b5"))
        assertEquals(AppLink.AircraftLink("4ca7b5"), parseAppLink("http://skytrace.skylog.lat#ac/4ca7b5"))
        assertEquals(AppLink.AircraftLink("4ca6fb", "4ca6fb-1800000000000"), parseAppLink("https://skytrace.skylog.lat/#6.00/46.4/0.8/flight/4ca6fb-1800000000000"))
    }

    @Test
    fun aWebAppLinkToSomethingTheAppHasNoneOfOpensNothingHere() {
        assertNull(parseAppLink("https://skytrace.skylog.lat/"))
        assertNull(parseAppLink("https://skytrace.skylog.lat/#9.50/41.3000/2.0800"))
        assertNull(parseAppLink("https://skytrace.skylog.lat/#/stats"))
        assertNull(parseAppLink("https://skytrace.skylog.lat/#/cs/BAW117"))
        assertNull(parseAppLink("https://skytrace.skylog.lat/#/ac/nothex"))
        assertNull(parseAppLink("https://skytrace.skylog.lat/#/ac/4ca7b5,4ca7b6"))
        assertNull(parseAppLink("https://skytrace.skylog.lat/#/apt/../../v1"))
    }

    /** The manifest cannot tell these from a shared flight, so the app is handed them and has to pass them on. */
    @Test
    fun aWebAppLinkTheAppCannotShowIsOneForTheBrowser() {
        for (hash in listOf("#9.50/41.3000/2.0800", "#/stats", "#/alerts", "#11.00/41.3000/2.0800/cs/ba117", "#/ac/nothex", "#/settings/x")) {
            val link = "https://skytrace.skylog.lat/$hash"
            assertEquals(link, linkForBrowser(" $link "))
        }
        // One the app opens, one that names nothing, and text that is no link to the web app.
        assertNull(linkForBrowser("https://skytrace.skylog.lat/#7.00/51.2346/-0.1234/ac/4ca7b5"))
        assertNull(linkForBrowser("https://skytrace.skylog.lat/#/apt/LGW"))
        assertNull(linkForBrowser("https://skytrace.skylog.lat/"))
        assertNull(linkForBrowser("https://skytrace.skylog.lat"))
        assertNull(linkForBrowser("https://skytrace.skylog.lat/#/"))
        assertNull(linkForBrowser("skytrace://aircraft/zz"))
        assertNull(linkForBrowser("https://example.com/#/stats"))
        assertNull(linkForBrowser(null))
    }

    @Test
    fun anotherSitesLinkIsNotOurs() {
        assertNull(parseAppLink("https://example.com/#7.00/51.2/-0.1/ac/4ca7b5"))
        assertNull(parseAppLink("https://skytrace.skylog.lat.example.com/#/ac/4ca7b5"))
        assertNull(parseAppLink("https://example.com/?next=https://skytrace.skylog.lat/#/ac/4ca7b5"))
        assertNull(parseAppLink("ftp://skytrace.skylog.lat/#/ac/4ca7b5"))
    }

    @Test
    fun aWebLinkNeedsARealAddressAndPosition() {
        assertNull(aircraftWebLink("nope", 51.0, 0.0, 7.0))
        assertNull(aircraftWebLink("4ca7b5", Double.NaN, 0.0, 7.0))
        assertEquals("https://skytrace.skylog.lat/#7.00/-33.9000/151.2000/ac/7c6d2f", aircraftWebLink(" 7C6D2F", -33.9, 151.2, 7.0))
    }
}
