package com.zot24.skytrace

import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SheetRoomTest {
    @Test
    fun theSheetStartsUnderTheHeaderWhereThatLeavesItRoom() {
        assertEquals(192.dp, sheetTop(192.dp, 640.dp))
        assertEquals(192.dp, sheetTop(192.dp, 800.dp))
    }

    /** A phone held sideways, or a header that has wrapped: the sheet covers part of the header instead of vanishing. */
    @Test
    fun aTallHeaderOnAShortScreenStillLeavesTheSheetItsLeast() {
        assertEquals(60.dp, sheetTop(192.dp, 360.dp))
        assertEquals(340.dp, sheetTop(510.dp, 640.dp))
        assertEquals(0.dp, sheetTop(192.dp, 240.dp))
    }

    @Test
    fun expandingShowsWhatItAddsWhenThatLiesBelowTheFold() {
        // The folded body fills its 400 px, and the expanded part begins right under it: 200 px of it come into view.
        assertEquals(200, revealScroll(at = 400, viewport = 400, want = 200, now = 0, max = 2000))
        // A short body gives the new part half of itself, so the last folded lines stay on screen.
        assertEquals(350, revealScroll(at = 400, viewport = 100, want = 200, now = 0, max = 2000))
        // Never past the end.
        assertEquals(120, revealScroll(at = 400, viewport = 400, want = 200, now = 0, max = 120))
    }

    @Test
    fun aBodyThatAlreadyShowsItStaysPut() {
        assertNull(revealScroll(at = 300, viewport = 900, want = 200, now = 0, max = 500))
        assertNull(revealScroll(at = 400, viewport = 400, want = 200, now = 200, max = 2000))
        assertNull(revealScroll(at = 400, viewport = 400, want = 200, now = 0, max = 0))
    }

    /** Expanding moves the body to one place, the gap above the altitude and speed, so the first line shown is whole. */
    @Test
    fun expandingScrollsToTheFlightNumbersAndNowhereElse() {
        assertEquals(260, expandScroll(anchor = 260, at = 400, viewport = 400, want = 200, now = 0, max = 2000))
        assertEquals(260, expandScroll(anchor = 260, at = 400, viewport = 100, want = 200, now = 0, max = 2000))
    }

    @Test
    fun expandingLeavesTheBodyAloneWhenTheNewPartShowsOrTheAnchorIsOutOfReach() {
        // Enough of the expanded part shows already.
        assertNull(expandScroll(anchor = 260, at = 300, viewport = 900, want = 200, now = 0, max = 500))
        // The body ends before the anchor could reach the top: scrolling to its end would cut a line in half.
        assertNull(expandScroll(anchor = 260, at = 400, viewport = 400, want = 200, now = 0, max = 120))
        // Already there.
        assertNull(expandScroll(anchor = 260, at = 400, viewport = 400, want = 200, now = 260, max = 2000))
    }

    /** A swipe that starts on the photo ends far from where it began, even when no move between was seen. */
    @Test
    fun onlyAFingerThatStayedPutIsATap() {
        val down = androidx.compose.ui.geometry.Offset(360f, 900f)
        assertEquals(true, isTap(down, down, 16f))
        assertEquals(true, isTap(down, androidx.compose.ui.geometry.Offset(366f, 910f), 16f))
        assertEquals(false, isTap(down, androidx.compose.ui.geometry.Offset(360f, 650f), 16f))
        assertEquals(false, isTap(down, androidx.compose.ui.geometry.Offset(380f, 900f), 16f))
    }
}
