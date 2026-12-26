package com.zot24.skytrace

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.location.Location
import android.location.LocationManager
import android.os.CancellationSignal
import android.os.SystemClock
import androidx.core.content.ContextCompat
import androidx.core.location.LocationManagerCompat
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.coroutines.resume
import kotlin.math.cos

/** Close enough to see what flies overhead and the approaches round it, about 30 by 60 nm on a phone. */
const val LOCATE_ZOOM = 9.0
/** Closer than this the map is kept at the user's zoom; further in, back to [LOCATE_ZOOM]. */
const val LOCATE_MAX_KEPT_ZOOM = 12.0
/** Network and fused fixes take a second or two. Past this the phone has no fix to give. */
const val LOCATE_TIMEOUT_MS = 15_000L
/** A last known fix this recent is used as it is. */
const val RECENT_FIX_MS = 60_000L
/** When no new fix comes, a last known one up to this old is used, and its age is shown. */
const val OLD_FIX_MS = 30 * 60_000L
const val LOCATE_NOTE_MS = 5_000L

/** Where the phone was, as the location button found it. Kept in memory only, never stored or sent. */
data class DeviceFix(val lat: Double, val lon: Double, val accuracyM: Float, val atElapsedMs: Long)

sealed interface LocateState {
    data object Idle : LocateState

    data object Finding : LocateState

    /** The map is centred on the phone. [minutesOld] is above 1 when only an older fix could be had. */
    data class Centred(val minutesOld: Int = 0) : LocateState

    data object NotAllowed : LocateState

    data object Off : LocateState

    data object NoFix : LocateState
}

sealed interface LocateOutcome {
    data class Found(val fix: DeviceFix) : LocateOutcome

    data object NotAllowed : LocateOutcome

    data object Off : LocateOutcome

    data object NoFix : LocateOutcome
}

/** Keeps a zoom the user chose near [LOCATE_ZOOM]; a wide view or a single apron goes to [LOCATE_ZOOM]. */
fun locateZoom(current: Double?): Double =
    if (current != null && current >= LOCATE_ZOOM && current <= LOCATE_MAX_KEPT_ZOOM) current else LOCATE_ZOOM

/** Providers to ask for a new fix, best first. Passive never fixes on its own. */
fun locateProviders(enabled: List<String>): List<String> = listOf("fused", "network", "gps").filter { it in enabled }

/** The newest fix at most [maxAgeMs] old, the more accurate of two at the same time. */
fun freshestFix(fixes: List<DeviceFix>, nowElapsedMs: Long, maxAgeMs: Long): DeviceFix? =
    fixes.filter { nowElapsedMs - it.atElapsedMs in 0..maxAgeMs }
        .maxWithOrNull(compareBy<DeviceFix> { it.atElapsedMs }.thenByDescending { it.accuracyM })

/** The note beside the location button and its action, or null for none. */
fun locateNote(state: LocateState): Pair<String, String?>? = when (state) {
    LocateState.Finding -> "Finding your location…" to null
    is LocateState.Centred -> if (state.minutesOld >= 2) "Last known position, ${state.minutesOld} min old" to null else null
    LocateState.NotAllowed -> "Location isn't allowed for skytrace" to "Settings"
    LocateState.Off -> "Location is off" to "Settings"
    LocateState.NoFix -> "No location fix yet. Try again in a moment." to null
    LocateState.Idle -> null
}

/**
 * Still centred while the camera's target is within a sixth of the view from the phone. The target, not the
 * view's middle, because the header and the sheet pad the camera. Fitting a flight or following one moves it away.
 */
fun nearCentre(view: ViewBox, targetLat: Double, targetLon: Double, lat: Double, lon: Double): Boolean {
    val dLat = kotlin.math.abs(lat - targetLat)
    val dLon = kotlin.math.abs(((lon - targetLon) % 360.0 + 540.0) % 360.0 - 180.0)
    return dLat <= (view.north - view.south) / 6.0 && dLon <= lonSpan(view) / 6.0
}

/** The accuracy circle's radius in map pixels at zoom 0. MapLibre's world is 512 pixels wide there. */
fun haloRadiusAtZoom0(accuracyM: Float, lat: Double): Double =
    accuracyM / (40_075_016.686 * cos(Math.toRadians(lat)).coerceAtLeast(0.01) / 512.0)

fun hasLocationPermission(context: Context): Boolean =
    ContextCompat.checkSelfPermission(context, Manifest.permission.ACCESS_COARSE_LOCATION) == PackageManager.PERMISSION_GRANTED ||
        ContextCompat.checkSelfPermission(context, Manifest.permission.ACCESS_FINE_LOCATION) == PackageManager.PERMISSION_GRANTED

/** One fix from Android's LocationManager, on request. Nothing keeps listening afterwards. */
class Locator(private val context: Context) {
    suspend fun locate(timeoutMs: Long = LOCATE_TIMEOUT_MS): LocateOutcome {
        if (!hasLocationPermission(context)) return LocateOutcome.NotAllowed
        val manager = context.getSystemService(LocationManager::class.java) ?: return LocateOutcome.NoFix
        if (!LocationManagerCompat.isLocationEnabled(manager)) return LocateOutcome.Off
        // Only the providers this app may use, so with coarse permission alone GPS is left out below Android 12.
        val enabled = try {
            manager.getProviders(true)
        } catch (_: SecurityException) {
            emptyList()
        }
        val known = enabled.mapNotNull { lastKnown(manager, it) }
        freshestFix(known, SystemClock.elapsedRealtime(), RECENT_FIX_MS)?.let { return LocateOutcome.Found(it) }
        val current = withTimeoutOrNull(timeoutMs) {
            var found: DeviceFix? = null
            for (provider in locateProviders(enabled)) {
                found = currentFix(manager, provider)
                if (found != null) break
            }
            found
        }
        val fix = current ?: freshestFix(known, SystemClock.elapsedRealtime(), OLD_FIX_MS)
        return if (fix != null) LocateOutcome.Found(fix) else LocateOutcome.NoFix
    }

    private fun lastKnown(manager: LocationManager, provider: String): DeviceFix? = try {
        manager.getLastKnownLocation(provider)?.toFix()
    } catch (_: SecurityException) {
        null
    } catch (_: IllegalArgumentException) {
        null
    }

    private suspend fun currentFix(manager: LocationManager, provider: String): DeviceFix? =
        suspendCancellableCoroutine { cont ->
            val signal = CancellationSignal()
            cont.invokeOnCancellation { signal.cancel() }
            try {
                LocationManagerCompat.getCurrentLocation(manager, provider, signal, ContextCompat.getMainExecutor(context)) { location ->
                    if (cont.isActive) cont.resume(location?.toFix())
                }
            } catch (_: SecurityException) {
                if (cont.isActive) cont.resume(null)
            } catch (_: IllegalArgumentException) {
                if (cont.isActive) cont.resume(null)
            }
        }
}

private fun Location.toFix(): DeviceFix =
    DeviceFix(latitude, longitude, if (hasAccuracy()) accuracy else 2_000f, elapsedRealtimeNanos / 1_000_000L)
