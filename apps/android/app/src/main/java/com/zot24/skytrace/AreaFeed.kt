package com.zot24.skytrace

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.math.PI
import kotlin.math.atan
import kotlin.math.exp
import kotlin.math.ln
import kotlin.math.pow
import kotlin.math.tan

/** The camera has to stay still this long after it stops before a new place is fetched, so a fling or a pinch asks once. */
const val SETTLE_MS = 400L
/** Requests asked for early (a new place, a jump, the refresh button) start at least this long after the last one. */
const val MIN_GAP_MS = 1_000L
/** While the server is failing, the refresh button can start a request at most this often. */
const val FAILING_REFRESH_GAP_MS = 5_000L
/** A view counts as a new place when more than this share of what it would ask for was not in the last request. */
const val NEW_AREA_SHARE = 0.15
/** A first reply for a place whose median position is older than this is asked again soon. */
const val STALE_MEDIAN_MS = 15_000L
/** Waits before asking a new place again while its replies stay stale or empty. Then the usual cadence. */
val STALE_REFETCH_MS = longArrayOf(2_000L, 3_000L)
/** The refresh button shows a countdown only when its request is held back longer than this. */
const val HELD_SHOW_MS = 1_500L
/** A jump's destination stands in for the drawn view this long at most, in case the camera never reports landing. */
const val JUMP_VIEW_MS = 3_000L

/** How one area request went, as far as the schedule cares. */
sealed interface AreaResult {
    /**
     * A 2xx reply with aircraft. [medianAgeMs] is over the flying ones, or null when every row is parked:
     * a Skytrace backend lists parked aircraft from its own store, even for a place it has not polled yet.
     */
    data class Answered(val medianAgeMs: Long?) : AreaResult

    /** A 2xx reply with no aircraft: an empty place, or one the backend has only started to watch. */
    data object Empty : AreaResult

    /** No reply, an unreadable one, or an error status. */
    data class Failed(val retryAfterMs: Long = 0L) : AreaResult
}

sealed interface RefreshState {
    data object Idle : RefreshState

    /** The asked-for request is running, or starts within about a second. */
    data object Busy : RefreshState

    /** The server asked for a pause, or is failing: the asked-for request starts at [atMs] on the feed's clock. */
    data class Held(val atMs: Long) : RefreshState

    /** The asked-for request failed. Cleared by the next reply that is not an error. */
    data object Failed : RefreshState
}

/**
 * When to ask the backend for the aircraft in view, and for which view.
 *
 * Routine polls follow [tickDelay]: about every 5 s, backing off after errors or as Retry-After says.
 * On top of that, a request starts early when the camera settles on a new place, when a jump starts,
 * or when the refresh button is tapped. Early requests keep [MIN_GAP_MS] apart. While the server is failing,
 * a new place waits for the backoff, and the refresh button can ask at most every [FAILING_REFRESH_GAP_MS].
 * Nothing starts before a Retry-After has passed.
 *
 * The first reply for a new place can be stale or empty, because the backend only starts to watch a place
 * when someone asks for it. Such a place is asked again after [STALE_REFETCH_MS].
 *
 * Every method is called on one thread: the main thread in the app, the test thread in tests.
 */
class AreaFeed(
    private val clock: () -> Long,
    private val tickDelay: (fresh: Boolean, attempt: Int, retryAfterMs: Long) -> Long = ::nextPollDelay,
) {
    private val wake = Channel<Unit>(Channel.CONFLATED)
    private val refreshFlow = MutableStateFlow<RefreshState>(RefreshState.Idle)
    val refresh: StateFlow<RefreshState> = refreshFlow.asStateFlow()

    /** The view on screen, updated as the map draws. */
    private var view: ViewBox? = null
    /** A jump's destination, asked for before the camera gets there. Dropped once the camera settles. */
    private var jumpView: ViewBox? = null
    private var jumpUntilMs = 0L
    /** What the last request asked for. */
    private var asked: AreaCircle? = null
    private var lastStartMs: Long? = null
    private var nextTickMs = 0L
    private var retryAfterUntilMs = 0L
    private var attempt = 0
    private var failing = false
    private var settleAtMs: Long? = null
    private var settledView: ViewBox? = null
    private var earlyWanted = false
    private var refreshWanted = false
    private var refreshRunning = false
    /** The next reply is the first for its place, so a stale one is asked again soon. */
    private var probeNext = true
    private var staleRetries = 0
    /** Counts new places, so a reply that comes back after the user moved on is not taken for the new place's. */
    private var place = 0

    fun viewDrawn(view: ViewBox) {
        this.view = view
    }

    /** The camera started to move. A move by the user's hand also cancels a jump still being fetched. */
    fun cameraMoving(byUser: Boolean) {
        settleAtMs = null
        if (byUser) jumpView = null
    }

    fun cameraIdle(view: ViewBox) {
        this.view = view
        settledView = view
        settleAtMs = clock() + SETTLE_MS
        wake.trySend(Unit)
    }

    /** A search pick, a favourite or the location button is moving the camera to [destination]. */
    fun jumpTo(destination: ViewBox) {
        jumpView = destination
        jumpUntilMs = clock() + JUMP_VIEW_MS
        settleAtMs = null
        newPlace()
    }

    fun refresh() {
        val state = refreshFlow.value
        if (state == RefreshState.Busy || state is RefreshState.Held) return
        refreshWanted = true
        showRefresh(clock())
        wake.trySend(Unit)
    }

    /**
     * Polls until cancelled; the caller cancels when the screen stops. Returning to the screen asks at once,
     * as a new place, since the backend may have stopped watching it meanwhile.
     */
    suspend fun run(fallback: () -> ViewBox, fetch: suspend (ViewBox) -> AreaResult) {
        probeNext = true
        staleRetries = 0
        nextTickMs = maxOf(clock(), gapFloor(), retryAfterUntilMs)
        while (true) {
            val now = clock()
            settle(now)
            val at = nextStartAt()
            if (at > now) {
                withTimeoutOrNull(at - now) { wake.receive() }
                continue
            }
            val target = jumpView?.takeIf { now < jumpUntilMs } ?: view ?: fallback()
            val probe = probeNext
            val askedPlace = place
            probeNext = false
            earlyWanted = false
            if (refreshWanted) {
                refreshWanted = false
                refreshRunning = true
                refreshFlow.value = RefreshState.Busy
            }
            lastStartMs = now
            asked = requestCircle(target)
            val result = try {
                fetch(target)
            } catch (stop: CancellationException) {
                // The screen stopped mid-request. Whatever was owed is asked when it returns.
                if (refreshRunning) {
                    refreshRunning = false
                    refreshWanted = true
                }
                throw stop
            }
            finish(clock(), result, probe && askedPlace == place)
        }
    }

    private fun newPlace() {
        place += 1
        earlyWanted = true
        probeNext = true
        staleRetries = 0
        wake.trySend(Unit)
    }

    private fun settle(now: Long) {
        val at = settleAtMs ?: return
        if (at > now) return
        settleAtMs = null
        val settled = settledView ?: return
        jumpView = null
        if (isNewArea(asked, settled)) newPlace()
    }

    private fun nextStartAt(): Long {
        var at = nextTickMs
        settleAtMs?.let { at = minOf(at, it) }
        if (earlyWanted) at = minOf(at, earlyAt())
        if (refreshWanted) at = minOf(at, refreshAt())
        return at
    }

    private fun gapFloor(): Long = lastStartMs?.let { it + MIN_GAP_MS } ?: Long.MIN_VALUE

    /** A new place waits out the backoff while the server is failing: that is the next routine poll. */
    private fun earlyAt(): Long = maxOf(gapFloor(), retryAfterUntilMs, if (failing) nextTickMs else Long.MIN_VALUE)

    private fun refreshAt(): Long {
        val failingFloor = if (failing) lastStartMs?.let { it + FAILING_REFRESH_GAP_MS } ?: Long.MIN_VALUE else Long.MIN_VALUE
        return maxOf(gapFloor(), retryAfterUntilMs, failingFloor)
    }

    private fun showRefresh(now: Long) {
        if (!refreshWanted) return
        val at = minOf(refreshAt(), nextTickMs)
        refreshFlow.value = if (at - now > HELD_SHOW_MS) RefreshState.Held(at) else RefreshState.Busy
    }

    private fun finish(now: Long, result: AreaResult, probe: Boolean) {
        if (result is AreaResult.Failed) {
            failing = true
            retryAfterUntilMs = if (result.retryAfterMs > 0L) now + result.retryAfterMs else 0L
        } else {
            failing = false
            retryAfterUntilMs = 0L
        }
        attempt = if (result is AreaResult.Answered) 0 else attempt + 1
        val stale = result is AreaResult.Empty ||
            (result is AreaResult.Answered && (result.medianAgeMs == null || result.medianAgeMs > STALE_MEDIAN_MS))
        val wait = when {
            probe && stale && staleRetries < STALE_REFETCH_MS.size -> {
                probeNext = true
                STALE_REFETCH_MS[staleRetries++]
            }
            result is AreaResult.Answered -> tickDelay(true, 0, 0L)
            result is AreaResult.Failed -> {
                // The place has had no answer yet, so the first reply that comes is still its first.
                if (probe) probeNext = true
                tickDelay(false, attempt, result.retryAfterMs)
            }
            else -> tickDelay(false, attempt, 0L)
        }
        nextTickMs = now + wait
        if (refreshRunning) {
            refreshRunning = false
            refreshFlow.value = if (result is AreaResult.Failed) RefreshState.Failed else RefreshState.Idle
        } else if (refreshFlow.value == RefreshState.Failed && result !is AreaResult.Failed) {
            refreshFlow.value = RefreshState.Idle
        }
        showRefresh(now)
    }
}

/**
 * The share of what a request for [view] would cover that [asked] did not cover, from 0 to 1,
 * sampled on a 9 by 9 grid. Points outside the new request's own circle do not count: when the view is
 * wider than the 250 nm cap, no request covers them, so the grid shrinks to the circle's extent.
 */
fun uncoveredShare(asked: AreaCircle, view: ViewBox): Double {
    val next = requestCircle(view)
    val latHalf = minOf((view.north - view.south) / 2.0, next.radiusNm / 60.0)
    val lonHalf = minOf(lonSpan(view) / 2.0, next.radiusNm / (60.0 * kotlin.math.cos(Math.toRadians(next.lat)).coerceAtLeast(0.01)))
    var counted = 0
    var outside = 0
    for (i in 0 until GRID) {
        val lat = next.lat - latHalf + 2.0 * latHalf * (i + 0.5) / GRID
        for (j in 0 until GRID) {
            val lon = wrapLon(next.lon - lonHalf + 2.0 * lonHalf * (j + 0.5) / GRID)
            if (distanceNm(next.lat, next.lon, lat, lon) > next.radiusNm) continue
            counted += 1
            if (distanceNm(asked.lat, asked.lon, lat, lon) > asked.radiusNm) outside += 1
        }
    }
    return if (counted == 0) 0.0 else outside.toDouble() / counted
}

private const val GRID = 9

fun isNewArea(asked: AreaCircle?, view: ViewBox): Boolean = asked == null || uncoveredShare(asked, view) > NEW_AREA_SHARE

/** The box the app asks for before the map has drawn: wide enough for any opening zoom up to the 250 nm cap. */
fun boxAround(lat: Double, lon: Double): ViewBox = ViewBox(lat - 4.0, lat + 4.0, lon - 5.0, lon + 5.0)

/**
 * Roughly what the map will show once a jump lands: today's view scaled by the change in zoom, around the
 * destination. Web Mercator, so latitude is scaled in projected units. Without a drawn view, [boxAround].
 */
fun viewForJump(current: ViewBox?, currentZoom: Double?, jump: CameraJump): ViewBox {
    if (current == null || currentZoom == null) return boxAround(jump.lat, jump.lon)
    val scale = 2.0.pow(currentZoom - jump.zoom)
    val yHalf = (mercatorY(current.north) - mercatorY(current.south)) * scale / 2.0
    val y = mercatorY(jump.lat)
    val south = latitudeOf(y - yHalf).coerceAtLeast(-85.0)
    val north = latitudeOf(y + yHalf).coerceAtMost(85.0)
    val lonWidth = lonSpan(current) * scale
    if (lonWidth >= 360.0) return ViewBox(south, north, -180.0, 180.0)
    return ViewBox(south, north, wrapLon(jump.lon - lonWidth / 2.0), wrapLon(jump.lon + lonWidth / 2.0))
}

private fun mercatorY(lat: Double): Double = ln(tan(PI / 4.0 + Math.toRadians(lat.coerceIn(-85.0, 85.0)) / 2.0))

private fun latitudeOf(y: Double): Double = Math.toDegrees(2.0 * atan(exp(y)) - PI / 2.0)

/**
 * The median age of the positions in a reply, leaving out parked aircraft, or null when none is left.
 * A parked aircraft's position can be hours old and still right, and it never fades, so it says nothing
 * about how fresh the reply is.
 */
fun medianAgeMs(rows: List<PlaneRow>, receivedAt: Long): Long? {
    val ages = rows.filter { it.parkedSinceMs <= 0L }.map { (receivedAt - it.fixAtMs).coerceAtLeast(0L) }.sorted()
    return if (ages.isEmpty()) null else ages[ages.size / 2]
}

/** Retry-After in its seconds form, capped at 10 minutes. The date form is rare for APIs and is ignored. */
fun parseRetryAfter(value: String?): Long {
    val seconds = value?.trim()?.toLongOrNull() ?: return 0L
    if (seconds <= 0L) return 0L
    return seconds.coerceAtMost(600L) * 1_000L
}
