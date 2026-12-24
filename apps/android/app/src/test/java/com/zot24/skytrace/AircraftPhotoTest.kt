package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AircraftPhotoTest {
    /** The reply of api.planespotters.net/pub/photos/hex/4ca7b5 on 2026-12-24, as sent. */
    private val reply = """{"photos":[{"id":"1787965","thumbnail":{"src":"https:\/\/t.plnspttrs.net\/36399\/1787965_df6e0c7e16_t.jpg","size":{"width":200,"height":113}},"thumbnail_large":{"src":"https:\/\/t.plnspttrs.net\/36399\/1787965_df6e0c7e16_280.jpg","size":{"width":498,"height":280}},"link":"https:\/\/www.planespotters.net\/photo\/1787965\/ei-efz-ryanair-boeing-737-8as-wl?utm_source=api","photographer":"Radim Kobl\u00ed\u017eka"}]}"""

    @Test
    fun aReplyGivesTheLargeThumbnailItsLinkAndItsPhotographer() {
        val photo = (parsePhoto(reply) as PhotoReply.Found).photo
        assertEquals("https://t.plnspttrs.net/36399/1787965_df6e0c7e16_280.jpg", photo.imageUrl)
        assertEquals(498, photo.width)
        assertEquals(280, photo.height)
        // The link goes to the viewer exactly as the API sent it, tracking parameter and all.
        assertEquals("https://www.planespotters.net/photo/1787965/ei-efz-ryanair-boeing-737-8as-wl?utm_source=api", photo.link)
        assertEquals("© Radim Koblížka · Planespotters.net", photo.credit)
    }

    @Test
    fun theSmallThumbnailStandsInForAMissingLargeOne() {
        val small = reply.replace("thumbnail_large", "other")
        val photo = (parsePhoto(small) as PhotoReply.Found).photo
        assertEquals("https://t.plnspttrs.net/36399/1787965_df6e0c7e16_t.jpg", photo.imageUrl)
        assertEquals(200, photo.width)
    }

    @Test
    fun noPhotosIsAnAnswerAndAnErrorIsNot() {
        assertEquals(PhotoReply.None, parsePhoto("""{"photos":[]}"""))
        assertEquals(PhotoReply.Failed, parsePhoto("""{"error":"Unauthorized"}"""))
        assertEquals(PhotoReply.Failed, parsePhoto("<html>403</html>"))
        assertEquals(PhotoReply.Failed, parsePhoto(""))
    }

    @Test
    fun aPhotoThatCannotBeCreditedOrLinkedIsNotShown() {
        assertEquals(PhotoReply.None, parsePhoto(reply.replace("Radim Kobl\\u00ed\\u017eka", " ")))
        assertEquals(PhotoReply.None, parsePhoto(reply.replace("https:\\/\\/www.planespotters.net", "http:\\/\\/www.planespotters.net")))
        assertEquals(PhotoReply.None, parsePhoto(reply.replace("https:\\/\\/t.plnspttrs.net", "file:\\/\\/t.plnspttrs.net")))
    }

    @Test
    fun anAircraftIsLookedUpByAddressElseByRegistration() {
        assertEquals("https://api.planespotters.net/pub/photos/hex/4ca7b5", photoUrl("4CA7B5 ", "EI-EFZ"))
        assertEquals("https://api.planespotters.net/pub/photos/reg/EI-EFZ", photoUrl("~2a91c3", "ei-efz"))
        assertNull(photoUrl("~2a91c3", ""))
        assertNull(photoUrl("", "—"))
        assertNull(photoUrl("~2a91c3", "../x?y"))
    }

    @Test
    fun theUserAgentNamesTheAppAndAContact() {
        assertTrue(PHOTO_USER_AGENT.startsWith("skytrace-android/"))
        assertTrue(PHOTO_USER_AGENT.contains("(+https://"))
    }

    @Test
    fun aReplyIsKeptForADayAndNoLonger() {
        val cache = PhotoCache()
        val url = photoUrl("4ca7b5", "")!!
        assertNull(cache.get(url, 1_000L))
        cache.put(url, parsePhoto(reply), 1_000L)
        assertTrue(cache.get(url, 1_000L + PHOTO_JSON_KEEP_MS - 1) is PhotoReply.Found)
        assertNull(cache.get(url, 1_000L + PHOTO_JSON_KEEP_MS))
        // Dropped, not kept past its day.
        assertNull(cache.get(url, 2_000L))
    }

    @Test
    fun noPhotoIsRememberedAndAFailureIsAskedAgain() {
        val cache = PhotoCache()
        cache.put("a", PhotoReply.None, 0L)
        cache.put("b", PhotoReply.Failed, 0L)
        assertEquals(PhotoReply.None, cache.get("a", 5L))
        assertNull(cache.get("b", 5L))
    }

    @Test
    fun theCacheIsBounded() {
        val cache = PhotoCache(capacity = 2)
        cache.put("a", PhotoReply.None, 0L)
        cache.put("b", PhotoReply.None, 0L)
        cache.put("c", PhotoReply.None, 0L)
        assertNull(cache.get("a", 1L))
        assertEquals(PhotoReply.None, cache.get("c", 1L))
    }
}
