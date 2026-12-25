package com.zot24.skytrace

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.datastore.preferences.core.edit
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.Request
import java.util.concurrent.TimeUnit

/**
 * Notifications when a starred aircraft takes off or lands.
 *
 * WorkManager runs [AlertWorker] about every 15 minutes, the shortest period Android allows, and only with a
 * network connection. Android may hold a run back much longer in Doze, in battery saver, or when it restricts
 * the app's background work, so an alert is late by up to the gap between two runs. Each run asks the Skytrace
 * backend for each starred aircraft's flights, one small request each, and compares them with what the run
 * before saw; see [alertEvents]. No work is scheduled while the setting is off, nothing is starred, or the feed
 * is not a Skytrace backend. While Android blocks the app's notifications a run asks nothing; see [alertRun].
 */
object FavouriteAlerts {
    private const val WORK = "skytrace-alerts"
    private const val CHANNEL = "favourite-flights"

    /** Schedules the periodic check, or cancels it. Safe to call again with the same answer. */
    fun sync(context: Context, wanted: Boolean) {
        val work = WorkManager.getInstance(context)
        if (!wanted) {
            work.cancelUniqueWork(WORK)
            return
        }
        val request = PeriodicWorkRequestBuilder<AlertWorker>(15, TimeUnit.MINUTES)
            .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
            .build()
        work.enqueueUniquePeriodicWork(WORK, ExistingPeriodicWorkPolicy.KEEP, request)
    }

    /** True when a notification posted now would be shown: allowed for the app, and on Android 13 and later granted. */
    fun canNotify(context: Context): Boolean {
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return false
        }
        return NotificationManagerCompat.from(context).areNotificationsEnabled()
    }

    /** One check. Returns false only when the worker should stop being scheduled. */
    suspend fun check(context: Context): Boolean = withContext(Dispatchers.IO) {
        val prefs = context.skyStore.data.first()
        val favourites = prefs[keyAircraft].orEmpty()
        val base = prefs[keyUrl]?.ifBlank { null } ?: DEFAULT_BASE
        when (alertRun(alertsWanted(prefs[keyAlerts] ?: false, favourites, base), canNotify(context))) {
            AlertRun.STOP -> return@withContext false
            AlertRun.WAIT -> return@withContext true
            AlertRun.CHECK -> Unit
        }
        val client = OkHttpClient.Builder().callTimeout(20, TimeUnit.SECONDS).build()
        val replies = HashMap<String, List<FlightLeg>?>()
        for (hex in favourites.sorted().take(ALERT_FAVOURITES)) {
            val url = flightsUrl(base, hex, limit = 3) ?: continue
            val reply = try {
                client.newCall(Request.Builder().url(url).header("Accept", "application/json").header("User-Agent", USER_AGENT).build()).execute().use { response ->
                    response.code to if (response.isSuccessful) parseFlights(response.body?.string().orEmpty()) else null
                }
            } catch (_: Exception) {
                null
            }
            // No answer, or a backend without the route: the rest would fare the same, so they are not asked.
            if (reply == null || reply.first == 404) break
            replies[hex] = reply.second
        }
        val step = alertStep(favourites, decodeAlertMemory(prefs[keyAlertMemory]), replies, System.currentTimeMillis())
        context.skyStore.edit { it[keyAlertMemory] = encodeAlertMemory(step.memory) }
        if (step.events.isNotEmpty() && canNotify(context)) {
            val airports = runCatching {
                parseAirports(context.assets.open("airports.json").bufferedReader().use { it.readText() }).associateBy { it.icao }
            }.getOrDefault(emptyMap())
            for (event in step.events) post(context, event, airports)
        }
        true
    }

    private fun post(context: Context, event: AlertEvent, airports: Map<String, Airport>) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "Favourite aircraft", NotificationManager.IMPORTANCE_DEFAULT))
        val text = alertText(event) { end ->
            val known = airports[end.icao]
            if (known == null) end.code else "${known.city.ifBlank { known.name }} (${end.code})"
        }
        val hex = event.leg.hex
        val open = Intent(Intent.ACTION_VIEW, Uri.parse("skytrace://aircraft/$hex"), context, MainActivity::class.java)
        val tap = PendingIntent.getActivity(context, hex.hashCode(), open, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        val notification = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_ac_narrow_body)
            .setContentTitle(text.title)
            .setContentText(text.body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text.body))
            .setContentIntent(tap)
            .setAutoCancel(true)
            .setWhen(if (event is AlertEvent.TookOff) event.leg.startMs else event.leg.endMs)
            .build()
        // One notification per aircraft: its landing replaces its take-off.
        try {
            manager.notify(hex.hashCode(), notification)
        } catch (_: SecurityException) {
            // The permission was taken away between the check and the post.
        }
    }
}

class AlertWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result {
        // The app cancels this work when alerts are switched off. This covers a setting changed while it was not running.
        if (!FavouriteAlerts.check(applicationContext)) FavouriteAlerts.sync(applicationContext, false)
        return Result.success()
    }
}
