package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class MapButtonsTest {
    @Test
    fun refreshSaysWhyItWaitsAndWhenItFailed() {
        assertNull(refreshNote(RefreshState.Idle, 0L))
        assertNull(refreshNote(RefreshState.Busy, 0L))
        assertEquals("Retrying in 12 s", refreshNote(RefreshState.Held(12_000L), 0L))
        assertEquals("Retrying in 1 s", refreshNote(RefreshState.Held(12_000L), 11_200L))
        assertEquals("Retrying…", refreshNote(RefreshState.Held(12_000L), 12_000L))
        assertEquals("Couldn't load aircraft", refreshNote(RefreshState.Failed, 0L))
    }
}
