package com.zot24.skytrace

import android.os.Looper
import androidx.datastore.preferences.core.PreferenceDataStoreFactory
import androidx.datastore.preferences.core.edit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/**
 * How the screenshot tests used to hang in `tearDown`, and that [clearStore] does not: a write the view model asked
 * for from the main thread is still on its way when the test clears the saved settings.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class StoreResetTest {
    @get:Rule
    val guard = StallGuard(60_000L)

    @get:Rule
    val folder = TemporaryFolder()

    @Test
    fun clearingTheSettingsDoesNotWaitForAWriteThatWaitsForTheMainThread() {
        // Settings of its own: writes to the app's wait behind any that an earlier test left unfinished.
        val saving = CoroutineScope(Dispatchers.IO)
        val store = PreferenceDataStoreFactory.create(scope = saving) { folder.root.resolve("settings.preferences_pb") }
        val main = shadowOf(Looper.getMainLooper())
        main.idle()
        // As the view model saves a switch: asked from the main thread, at once. Its block is posted back to the main
        // thread, where it waits its turn. Were the looper run here to start it, the block could run in the same go.
        val model = CoroutineScope(Dispatchers.Main)
        model.launch(start = CoroutineStart.UNDISPATCHED) { store.edit { it[keyLabels] = false } }
        val posted = System.nanoTime() + 20_000_000_000L
        while (main.isIdle && System.nanoTime() < posted) Thread.sleep(1L)
        assertTrue("the write's block is waiting for the main thread", !main.isIdle)

        // Blocking the main thread on a second write, as tearDown did, finishes neither: it would wait for ever.
        assertNull(runBlocking { withTimeoutOrNull(1_500L) { store.edit { it.clear() } } })

        clearStore(store)
        assertEquals(emptyMap<Any, Any>(), runBlocking { store.data.first() }.asMap())
        model.cancel()
        saving.cancel()
    }
}
