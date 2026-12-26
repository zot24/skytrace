package com.zot24.skytrace

import android.os.Looper
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.edit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import org.robolectric.Shadows.shadowOf

/**
 * Empties the saved settings from the main thread while the main thread goes on working.
 *
 * DataStore writes one at a time, and runs the block of a write in the context of whoever asked for it. The view
 * model asks from the main thread, so its block waits for the main thread, and every later write waits behind it.
 * A test that blocks the main thread on a write of its own, as `runBlocking { store.edit { } }` does, then waits
 * for a write that waits for the thread it blocks: neither ever runs. So the clearing is asked from another
 * thread, and the main thread runs what is posted to it until the clearing is done.
 */
fun clearStore(store: DataStore<Preferences>, limitMs: Long = 60_000L) {
    check(Looper.myLooper() == Looper.getMainLooper()) { "clearStore is for the main thread" }
    val cleared = CoroutineScope(Dispatchers.IO).async { store.edit { it.clear() } }
    val deadline = System.nanoTime() + limitMs * 1_000_000L
    while (!cleared.isCompleted) {
        shadowOf(Looper.getMainLooper()).idle()
        check(System.nanoTime() < deadline) { "the saved settings were not cleared in ${limitMs / 1000} s" }
        Thread.sleep(1L)
    }
    // Done already: this only hands on a failure.
    runBlocking { cleared.await() }
}
