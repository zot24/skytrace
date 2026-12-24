package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ShareLinkTest {
    private val detail = PlaneDetail(
        hex = "4ca7b5", title = "RYR1AB", type = "B738", reg = "EI-EFZ", altitude = "34,000 ft", onGround = false,
        speed = "452 kt", heading = "090°", seen = "", lat = 51.23456, lon = -0.12344,
    )

    @Test
    fun aSharedFlightSaysWhatWhereAndHowToOpenIt() {
        assertEquals(
            "RYR1AB · EI-EFZ · B738\nDUB → STN\nAt 51.2346, -0.1234 · 34,000 ft · 452 kt\nOpen in Skytrace: skytrace://aircraft/4ca7b5",
            shareText(detail, "DUB → STN"),
        )
    }

    @Test
    fun unknownsAreLeftOut() {
        val bare = detail.copy(title = "4CA7B5", type = "—", reg = "—")
        assertEquals("4CA7B5\nAt 51.2346, -0.1234 · 34,000 ft · 452 kt\nOpen in Skytrace: skytrace://aircraft/4ca7b5", shareText(bare, null))
        assertEquals(3, shareText(detail, "  ").lines().size)
    }

    @Test
    fun anAircraftOnTheGroundOrRestingSaysSo() {
        assertEquals("On the ground at 51.2346, -0.1234", shareText(detail.copy(onGround = true), null).lines()[1])
        assertEquals("Last heard at 51.2346, -0.1234", shareText(detail.copy(onGround = true, resting = true), null).lines()[1])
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
}
