package com.zot24.skytrace

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Steps kept in memory: a few either side of the moment. One over Europe holds about 2,400 tracks. */
private const val STEPS_KEPT = 6
/** The scrubber or the map has to rest this long before tracks are asked for. */
private const val REST_MS = 300L
private const val PERIOD_POLL_MS = 600_000L

/**
 * The clock of the map at a past moment, and the tracks it draws. While [active] the map shows the aircraft of [tMs]
 * and nothing live. One request runs at a time, for one step of 15 minutes; nothing is asked for while the clock
 * stands still and its step is here. The rules are in `Past.kt`.
 *
 * [get] is one GET of the backend: the status and the body, or null when nothing answered.
 */
class PastPlayer(
    private val scope: CoroutineScope,
    private val get: suspend (String) -> Pair<Int, String>?,
    private val base: () -> String,
) {
    /** What can be played. Null until the backend has said, and against one from before playback. */
    var period by mutableStateOf<PastPeriod?>(null)
        private set
    var active by mutableStateOf(false)
        private set
    var tMs by mutableLongStateOf(0L)
        private set
    var playing by mutableStateOf(false)
        private set
    var speed by mutableIntStateOf(DEFAULT_PAST_SPEED)
        private set
    /** The step the map draws. Null until the first is here. */
    var shown by mutableStateOf<PastStep?>(null)
        private set
    /** True while the tracks of the moment itself are on their way. */
    var waiting by mutableStateOf(false)
        private set
    var failing by mutableStateOf(false)
        private set
    /** What just happened to the clock, such as a hole it went over. It goes with the next touch of the controls. */
    var note by mutableStateOf<String?>(null)
        private set
    /** The aircraft picked on the map. */
    var hex by mutableStateOf<String?>(null)
        private set
    /** The whole flight the picked aircraft is on, once it is here. */
    var flight by mutableStateOf<Replay?>(null)
        private set
    /** The aircraft in the view, for the header. Null until the first step is here. */
    var count by mutableStateOf<Int?>(null)

    private val steps = LinkedHashMap<Long, PastStep>()
    private var box: PastBox? = null
    private var oneIn = 1
    private var view: ViewBox? = null
    private var movingTo: ViewBox? = null
    private var movedAtMs = 0L
    private var job: Job? = null
    private var asking = 0L
    private var failures = 0
    private var rest: Job? = null
    private var flightId: String? = null
    private var flightJob: Job? = null

    /** Asks what can be played. Returns when to ask again: never, for a backend without the route. */
    suspend fun offer(): Long {
        val (code, body) = get(playbackUrl(base())) ?: return 60_000L
        if (code >= 500) return 60_000L
        // While it plays the end of the period moves on, a step at a time.
        parsePeriod(body)?.let { period = it }
        return if (code in 200..299) PERIOD_POLL_MS else Long.MAX_VALUE
    }

    /** The server's address changed: what the one before could play says nothing about this one. */
    fun forget() {
        leave()
        period = null
    }

    /** Puts the clock on [at], or on the nearest moment that has something. [around] is what the map shows. False when there is nothing to play. */
    fun enter(at: Long, around: ViewBox, play: Boolean, picked: String? = null): Boolean {
        val period = period ?: return false
        val t = nearestMoment(period, at)
        if (!active) view = around
        active = true
        playing = false
        pick(picked)
        tMs = t
        note = "Nothing is recorded for that moment. This is the nearest.".takeIf { kotlin.math.abs(t - at) > 60_000L }
        draw()
        load()
        if (play) toggle()
        return true
    }

    fun leave() {
        active = false
        playing = false
        for (each in listOf(job, rest, flightJob)) each?.cancel()
        job = null
        steps.clear()
        shown = null
        count = null
        box = null
        note = null
        failing = false
        waiting = false
        failures = 0
        pick(null)
    }

    // ---------- the clock

    fun toggle() {
        val period = period ?: return
        note = null
        // Play at the end starts the last step over.
        if (!playing && tMs >= period.toMs - 1_000L) seek(period.toMs - period.stepMs)
        playing = !playing
        load()
    }

    fun pause() {
        playing = false
    }

    /** The next speed up, and back to the slowest after the fastest. */
    fun faster() {
        speed = PAST_SPEEDS.firstOrNull { it > speed } ?: PAST_SPEEDS.first()
    }

    /** The scrubber, a day's arrow or a picked date moved the clock. It stops while it is being moved. */
    fun seek(to: Long) {
        val period = period ?: return
        playing = false
        note = null
        tMs = nearestMoment(period, to)
        draw()
        rest?.cancel()
        rest = scope.launch {
            delay(REST_MS)
            load()
        }
    }

    /** [realMs] of real time went by with the controls on the screen. */
    fun advance(realMs: Long) {
        val period = period ?: return
        if (!playing) return
        val next = playOn(period, tMs, realMs, speed) { it in steps }
        tMs = next.tMs
        when (next.how) {
            PlayedHow.JUMPED -> note = "Nothing was recorded for a while. On to ${pastClock(next.tMs)}, ${pastDay(next.tMs)}."
            PlayedHow.ENDED -> {
                playing = false
                note = "This is the newest moment recorded."
            }
            else -> Unit
        }
        draw()
        load()
    }

    // ---------- the tracks

    /** The map draws [now]. Its tracks are asked for once it has stood still for [REST_MS]. */
    fun viewDrawn(now: ViewBox, clockMs: Long) {
        if (now != movingTo) {
            movingTo = now
            movedAtMs = clockMs
        } else if (now != view && clockMs - movedAtMs >= REST_MS) {
            view = now
            load()
        }
    }

    /** Asks for the first step that is wanted and not here. */
    private fun load() {
        val period = period ?: return
        val view = view ?: return
        if (!active) return
        if (box?.let { isStale(it, oneIn, view) } != false) {
            box = pastBox(view)
            oneIn = 1
            steps.clear()
            job?.cancel()
            job = null
        }
        val wanted = stepsWanted(period, tMs, playing, speed)
        waiting = wanted.first() !in steps
        val from = wanted.firstOrNull { it !in steps } ?: return
        if (job != null) {
            // A step nobody waits for any longer makes way for the one of the moment.
            if (asking == from || !waiting) return
            job?.cancel()
        }
        asking = from
        val asked = box ?: return
        job = scope.launch {
            // After a failure, or a "too many requests", a moment's rest that grows.
            if (failures > 0) delay(minOf(30_000L, 500L shl failures.coerceAtMost(6)))
            val reply = get(playbackStepUrl(base(), from, asked, oneIn))
            val step = reply?.takeIf { it.first in 200..299 }?.let { withContext(Dispatchers.Default) { parsePastStep(it.second) } }
            job = null
            when {
                step != null -> took(from, step)
                // Nothing is held of that quarter of an hour: an empty map is the answer.
                reply?.first == 404 -> took(from, PastStep(from, 1, emptyList(), false))
                else -> {
                    failures += 1
                    // "Too many requests" is no failing server: the next try is a second away.
                    failing = reply?.first != 429
                }
            }
            load()
        }
    }

    private fun took(from: Long, step: PastStep) {
        failures = 0
        failing = false
        steps[from] = step
        oneIn = maxOf(oneIn, step.oneIn)
        if (steps.size > STEPS_KEPT) steps.keys.maxByOrNull { kotlin.math.abs(it - tMs) }?.let { steps.remove(it) }
        draw()
    }

    private fun draw() {
        val period = period ?: return
        // The tracks of the last box stay on the map until those of the new one are here.
        shown = steps[stepAt(period, tMs)] ?: shown?.takeIf { tMs in it.fromMs..(it.fromMs + period.stepMs) }
        if (shown == null) count = null
        followFlight()
    }

    /** Every aircraft of the moment, wherever the tracks reach. */
    fun planes(): List<VisiblePlane> = shown?.let { planesAt(it, tMs) }.orEmpty()

    // ---------- one aircraft

    fun pick(picked: String?) {
        hex = picked
        flight = null
        flightId = null
        flightJob?.cancel()
        followFlight()
    }

    /** The picked aircraft at the moment. Null when no receiver heard it then. */
    fun plane(): VisiblePlane? = hex?.let { at -> track()?.let { planesAt(PastStep(shown!!.fromMs, 1, listOf(it), false), tMs).firstOrNull { plane -> plane.hex == at } } }

    fun track(): PastTrack? = hex?.let { shown?.trackOf(it, tMs) }

    /** Fetches the flight around the picked aircraft's track, again when it goes on to its next flight. */
    private fun followFlight() {
        val track = track() ?: return
        if (track.flight == flightId) return
        flightId = track.flight
        flight = null
        flightJob?.cancel()
        val url = flightUrl(base(), track.flight) ?: return
        flightJob = scope.launch {
            // Without it the card shows what the moment says, and the map no line.
            val body = get(url)?.takeIf { it.first in 200..299 }?.second ?: return@launch
            flight = withContext(Dispatchers.Default) { parseLegTrack(body)?.let { replayOf(it, track.source, track.silhouette) } }
        }
    }
}
