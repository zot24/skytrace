package com.zot24.skytrace

import androidx.datastore.preferences.core.preferencesOf
import androidx.lifecycle.viewModelScope
import androidx.work.testing.WorkManagerTestInitHelper
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.flowOf
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * Settings that are in memory already can be read before the view model's constructor is done, as when the app is
 * opened again while its process still lives. That happens now and then, so here the settings are always that quick.
 * Run it on the release build too: a debug build writes a setting on the way, which lets the constructor finish first.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class StartOrderTest {
    @Test
    fun settingsReadBeforeTheConstructorIsDoneNeitherCrashTheStartNorAskAnyoneElse() {
        val app = RuntimeEnvironment.getApplication()
        WorkManagerTestInitHelper.initializeTestWorkManager(app)
        val asked = LinkedBlockingQueue<String>()
        val http = OkHttpClient.Builder().addInterceptor { chain ->
            asked += chain.request().url.toString()
            Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).code(404).message("no").body("".toResponseBody()).build()
        }.build()
        val failures = mutableListOf<Throwable>()
        val thread = Thread.currentThread()
        val before = thread.uncaughtExceptionHandler
        thread.setUncaughtExceptionHandler { _, e -> failures += e }
        val vm = try {
            SkyViewModel(app, http, flowOf(preferencesOf(keyUrl to "https://tracker.example")))
        } finally {
            thread.uncaughtExceptionHandler = before
        }
        try {
            assertEquals(emptyList<Throwable>(), failures)
            assertEquals("https://tracker.example/health", asked.poll(10, TimeUnit.SECONDS))
        } finally {
            vm.viewModelScope.cancel()
            // A debug build saved a setting at its start. Left unfinished, that write would hold up those of every later test.
            clearStore(app.skyStore)
        }
    }
}
