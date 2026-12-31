package com.zot24.skytrace

import android.app.Application
import android.os.SystemClock
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.graphics.asImageBitmap
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.core.stringSetPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.Request
import java.util.Locale
import java.util.concurrent.TimeUnit
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.math.sin

/** The Skytrace backend. It fuses several feeds and keeps each aircraft's track and parked stops. */
const val DEFAULT_BASE = "https://skytrace.skylog.lat"
/** The name of the only source of aircraft there is, for the header: a Skytrace backend. */
const val SOURCE_NAME = "skytrace"
const val USER_AGENT = "skytrace-android (github.com/zot24/skytrace)"

private const val COUNT_TAG = "skytrace-count"

/** A thumbnail is tens of kilobytes; anything far larger is not one. */
private const val MAX_PHOTO_BYTES = 2 * 1024 * 1024

data class ViewBox(val south: Double, val north: Double, val west: Double, val east: Double)

/** A camera move. With [fit], the map works the zoom out itself, so that all of it shows between the header and the sheet. */
data class CameraJump(val lat: Double, val lon: Double, val zoom: Double, val fit: TrackBox? = null)

val BUSY_OPENING = CameraJump(40.72, -73.98, 6.0)

data class PlaneDetail(
    val hex: String,
    val title: String,
    val type: String,
    val reg: String,
    val altitude: String,
    val onGround: Boolean,
    val speed: String,
    val heading: String,
    val seen: String,
    val resting: Boolean = false,
    /** The position is the backend's reckoning; [altitude] and [speed] are the last ones heard. See [estimatedLabel]. */
    val estimated: Boolean = false,
    /** "within about 460 km · towards LHR" for an estimated aircraft, when the backend says. */
    val estimateNote: String? = null,
    /** "↑ 1,800 ft/min", "Level"; null when the feed row has no vertical rate. */
    val vertical: String? = null,
    val squawk: String? = null,
    /** Set for squawk 7500, 7600 or 7700, or a declared emergency. */
    val emergency: String? = null,
    val lat: Double = 0.0,
    val lon: Double = 0.0,
)

data class FramePicture(
    val planes: List<VisiblePlane>,
    val trails: List<List<TrailPoint>>,
    val total: Int,
    val inView: Int = planes.size,
    val pinsInView: Int = 0,
    val pinsDrawn: Int = 0,
    /** Great-circle segments of the selected flight's scheduled route. Empty when the route is unknown. */
    val route: List<List<Pair<Double, Double>>> = emptyList(),
    /** Great-circle lines over silences in the selected flight's track from the backend. */
    val gaps: List<List<Pair<Double, Double>>> = emptyList(),
    /** Changes when a history refetch brings new points, so the map redraws the trail. */
    val trackStamp: Int = 0,
    /** Parked aircraft drawn as markers and not as icons; see [collapseParked]. */
    val parked: List<ParkedMarker> = emptyList(),
    /** Airports where aircraft are taken to stand unheard: one hollow marker each. See [InferredAirport]. */
    val inferred: List<InferredAirport> = emptyList(),
)

/** A past flight ready to draw: its solid runs, the lines over its silences, and the aircraft to move along it. */
/** [text] says why the flight [legId] did not open for a replay. */
data class ReplayNote(val legId: String, val text: String)

class Replay(
    val leg: FlightLeg,
    val points: List<TimedPoint>,
    val runs: List<List<TrailPoint>>,
    val gaps: List<List<Pair<Double, Double>>>,
    val silhouette: Silhouette,
    val stamp: Int,
)

/** [track] ready to be drawn. [source] is what the list the flight was tapped in said of where it is from. */
fun replayOf(track: LegTrack, source: String, silhouette: Silhouette): Replay {
    val split = splitAtGaps(track.points)
    return Replay(
        // A backend whose flight reply does not name the archive still sent it in the list the row came from.
        leg = if (track.leg.source.isEmpty() && source.isNotEmpty() && source != SOURCE_NAME) track.leg.copy(source = source) else track.leg,
        points = track.points,
        runs = split.runs.flatMap { run -> splitAntimeridian(run.map { TrailPoint(it.lon, it.lat, it.altFt) }) },
        gaps = split.gaps.flatMap { (a, b) -> routeLine(listOf(a.lat to a.lon, b.lat to b.lon)) },
        silhouette = silhouette,
        stamp = track.points.size * 31 + track.leg.id.hashCode(),
    )
}

data class PickerRow(val hex: String, val callsign: String, val type: String, val altitude: String)

data class TrafficRow(val hex: String, val callsign: String, val type: String, val altitude: String, val distanceNm: Int)

data class AirportTraffic(val departures: List<TrafficRow>, val arrivals: List<TrafficRow>, val ground: List<TrafficRow>)

/**
 * Every request of this screen goes through [http], and [saved] is where the settings are read at the start. Both are
 * there before anything runs: the settings may be read before the constructor is done, and the first request with them.
 */
class SkyViewModel internal constructor(
    app: Application,
    internal val http: OkHttpClient,
    private val saved: Flow<Preferences>,
) : AndroidViewModel(app) {
    /** What the screen makes. */
    constructor(app: Application) : this(app, OkHttpClient.Builder().callTimeout(20, TimeUnit.SECONDS).build(), app.skyStore.data)

    val fleet = Fleet()
    var source by mutableStateOf("connecting")
    var count by mutableIntStateOf(0)

    /** The aircraft in the view, for the header. */
    var shown by mutableStateOf(ShownCount(0, 0))

    /** No reply for a while: the header says "updating…" and keeps its counts. */
    var updating by mutableStateOf(false)
    private var lastAnswerMs = 0L

    /** Each airport's ground as the last area reply counted it, by ident. Null against a server that does not say. */
    private var groundCounts: Map<String, GroundAirport>? = null

    /** The airports of the last area reply where aircraft are taken to stand that nobody hears on the ground. */
    private var inferredGround: List<InferredAirport> = emptyList()

    /**
     * [groundCounts] while every aircraft on the ground is on the map. A type filter hides some of those the backend
     * counted, so under one the markers and the header count the rows again.
     */
    private fun countedGround(): Map<String, GroundAirport>? {
        val chips = typeChips.value
        // Until the airports are loaded nothing says which airport an aircraft stands at.
        return groundCounts.takeIf { airports.isNotEmpty() && typeFocus == null && (chips.isEmpty() || chips == setOf(TypeChip.GROUND)) }
    }
    var selected by mutableStateOf<String?>(null)
    var detail by mutableStateOf<PlaneDetail?>(null)
    /** Null while looking up; [routeLookedUp] tells "unknown" apart from "not asked yet". */
    var route by mutableStateOf<FlightRoute?>(null)
    var routeLookedUp by mutableStateOf(false)
    private var routeCallsign: String? = null
    private var routeResult: RouteResult? = null
    private var routeLineKey: List<String>? = null
    private var routeLineCache: List<List<Pair<Double, Double>>> = emptyList()
    /** The open flight's track from the backend. Null before the first reply, or when it keeps none. */
    private var flightTrack: FlightTrack? = null
    /** "Took off 14:02 · flying 2 h 14 min" and the like, under the route card. Null without a track. */
    var trackLine by mutableStateOf<String?>(null)
    /** The open flight's altitude and speed over time. Null without a track, so the chart is left out. */
    var profile by mutableStateOf<FlightProfile?>(null)
    /**
     * The open aircraft's flights as a Skytrace backend observed them, newest first. Null on a server without
     * the route, such as an older backend, and before the first reply: everything built on it is then left out.
     */
    var flights by mutableStateOf<List<FlightLeg>?>(null)
    var flightsHex by mutableStateOf<String?>(null)
    /**
     * The rows of the open aircraft's flight list, newest first: the first page, with the flights of adsb.lol's
     * archive among those the backend heard, then the earlier pages asked for. [flights] is what everything about
     * the aircraft now is built on, and holds no archive flight.
     */
    var flightRows by mutableStateOf<List<FlightLeg>>(emptyList())
    /** `before_ms` for the flights before the last of [flightRows]. Null when there are none, or the backend has no pages. */
    var flightsNextMs by mutableStateOf<Long?>(null)
    /** The earlier pages shown, which stay when the first page is asked again. */
    private var flightsEarlier: List<FlightLeg> = emptyList()
    /** The same cursor for [callsignFlights]. */
    var callsignFlightsNextMs by mutableStateOf<Long?>(null)
    /** True while a page of earlier flights is on its way, for either list. */
    var earlierLoading by mutableStateOf(false)
    /**
     * The aircraft whose flights a Skytrace backend was asked for and has answered about, or failed to. Until then
     * the schedule is held back: the flight may have left from somewhere the schedule does not, and the sheet
     * must not show a route for a moment that the answer then takes away.
     */
    private var flightsAsked by mutableStateOf<String?>(null)
    /** True while the route is still being worked out: the schedule's lookup, or the backend's word on the flight. */
    val routePending: Boolean get() = !routeLookedUp || (onSkytrace() && selected != null && flightsAsked != selected)
    /**
     * The legs flown under the open aircraft's callsign, newest first, the archive's among them, with the earlier
     * pages asked for. Null until asked for, and on a server without the route.
     */
    var callsignFlights by mutableStateOf<List<FlightLeg>?>(null)
    /** The callsign [callsignFlights] was asked for, letters and digits only. Null when nothing has been asked. */
    var callsignFlightsOf by mutableStateOf<String?>(null)
    /** A past flight drawn on the map for playback, in place of the open aircraft's live trail. Null when none is open. */
    var replay by mutableStateOf<Replay?>(null)
    /** Where the open replay stands. Changes every frame while it plays. */
    var playback by mutableStateOf<Playback?>(null)
    /** The map at a past moment. While it is active nothing live is asked for or drawn. */
    val past = PastPlayer(viewModelScope, ::getText) { baseUrl }
    /** The aircraft the map marks: the open one, or in the past the one picked there. */
    val marked: String? get() = if (past.active) past.hex else selected
    /** The id of the flight whose track is being fetched for a replay. */
    var replayLoading by mutableStateOf<String?>(null)
    /** Why the last flight tapped for a replay did not open. */
    var replayNote by mutableStateOf<ReplayNote?>(null)
    private var airportGrid = AirportGrid(emptyList())
    private val airportsByIcao by lazy { airports.associateBy { it.icao } }
    var baseUrl by mutableStateOf(DEFAULT_BASE)
    /** Why the address last typed in About was not taken, or that a saved one was set aside. Null when there is nothing to say. */
    var serverNote by mutableStateOf<String?>(null)
    /** True while a typed address is being asked for its `/health`. */
    var serverChecking by mutableStateOf(false)
    private var serverCheck: kotlinx.coroutines.Job? = null
    private var savedUrl: String? = null
    private var savedVerdictText: String? = null
    /** The saved address whose `/health` this start has asked, so it is asked once. */
    private var askedSaved: String? = null
    var planeSymbols: PlaneSymbols? = null
        set(value) {
            field = value
            applyLayerFilter()
        }
    var followHex by mutableStateOf<String?>(null)
    var detailExpanded by mutableStateOf(false)
    /** The sheet is put away but the aircraft stays selected, with its trail on the map. */
    var detailHidden by mutableStateOf(false)

    /** Pixels hidden behind the header and the bottom sheet; the camera centres and fits within what is left. */
    var mapInsets by mutableStateOf(MapInsets(0, 0))
    var styleCover by mutableStateOf<androidx.compose.ui.graphics.ImageBitmap?>(null)
    var styleLoading by mutableStateOf<MapStyle?>(null)
    /** The base map on the screen, whose credit is due: a style just picked can take a while to come. Null before the first. */
    var styleShown by mutableStateOf<MapStyle?>(null)
    var picker by mutableStateOf<List<PickerRow>>(emptyList())
    var airportSheet by mutableStateOf<Airport?>(null)
    /** The open airport's weather, from the backend. Null until it answers, and when it has none. */
    var weather by mutableStateOf<Weather?>(null)
    /**
     * The open airport's board from a Skytrace backend. Null on a server without one, and before the first reply:
     * the sheet then shows the traffic it infers from the live positions near the field.
     */
    var board by mutableStateOf<AirportBoard?>(null)
    /** Aircraft declaring an emergency anywhere the backend hears. Empty on a server without the route, so nothing is shown. */
    var emergencies by mutableStateOf<List<EmergencyRow>>(emptyList())
    /** A Skytrace backend's numbers for the card in About. Null on a server without the route, so the card is left out. */
    var stats by mutableStateOf<BackendStats?>(null)
    /** Said in the airport sheet when a board row's aircraft could not be found. */
    var boardNote by mutableStateOf<String?>(null)
    val mapStyle = MutableStateFlow(MapStyle.DARK)
    val typeChips = MutableStateFlow<Set<TypeChip>>(emptySet())
    /** Callsigns under airborne aircraft from [LABEL_ZOOM] in. On until turned off in the layers control. */
    val labelsOn = MutableStateFlow(true)
    /** The weather radar overlay, off until turned on in the layers control. See [RADAR_INDEX_URL] for its terms. */
    val radarOn = MutableStateFlow(false)
    /** The newest radar picture while the overlay is on. Null when it is off, or before the first reply. */
    var radarFrame by mutableStateOf<RadarFrame?>(null)
    private var radarAskedAt = 0L
    private var pendingLink: AppLink? = null
    /** The web link [pendingLink] came from, if it was one. */
    private var pendingWebLink: String? = null
    /** A link to the web app that this app cannot show, until the activity has passed it to a browser. */
    var browserLink by mutableStateOf<String?>(null)
    /** The aircraft a link named that has been asked for by address, so it is asked once. */
    private var linkAsked: String? = null
    private val weatherCache = HashMap<String, Pair<Long, Weather>>()
    var airports by mutableStateOf<List<Airport>>(emptyList())
    val favouriteAircraft = MutableStateFlow<Set<String>>(emptySet())
    val favouriteAirports = MutableStateFlow<Set<String>>(emptySet())
    val lastSeen = MutableStateFlow<Map<String, Sighting>>(emptyMap())
    /** Notifications when a starred aircraft takes off or lands. Off until turned on in About. */
    var alertsOn by mutableStateOf(false)
    /** Whether the background check is scheduled, as last told to WorkManager. Null before the settings are read. */
    private var alertsScheduled: Boolean? = null
    var aircraftHits by mutableStateOf<List<AircraftHit>>(emptyList())
    /** Set while the search box names a kind of aircraft, such as 737 or helicopter. */
    var typeFocusLabel by mutableStateOf<String?>(null)
    private var typeFocus: TypeMatch? = null
    private val moves = Channel<CameraJump>(Channel.CONFLATED)
    /**
     * Where the camera is to go. A move waits here until the map takes it, and only the newest does: a link can be
     * known before there is a map to move, as on a cold start.
     */
    val camera: Flow<CameraJump> = moves.receiveAsFlow()
    val opening = MutableStateFlow(BUSY_OPENING)

    private var box: ViewBox? = null
    private var boxZoom: Double? = null
    /** When to ask for the aircraft in view: polls, plus early requests when the camera settles somewhere new. */
    private val area = AreaFeed({ SystemClock.elapsedRealtime() })
    /** The refresh button's state. Its times are on [SystemClock.elapsedRealtime]. */
    val refreshState: StateFlow<RefreshState> get() = area.refresh
    var locate by mutableStateOf<LocateState>(LocateState.Idle)
    /** The phone's position from the last tap on the location button. In memory only: not saved, not sent. */
    var myFix by mutableStateOf<DeviceFix?>(null)
    private var locateJob: Job? = null
    private var locateNoteJob: Job? = null
    private val locator by lazy { Locator(getApplication()) }
    /** A quiet flight that a search pick put on the map at its last fix. It goes when the selection moves on. */
    private var searchRested: String? = null
    private var favAttempt = 0
    private var lastTrail = 0L
    private var lastSavedCamera: String? = null
    private var cameraWritable = false
    /** The time an open sheet counts ages from. The phone's clock; a test moves it on. */
    internal var wallClock: () -> Long = System::currentTimeMillis
    /** The open aircraft's photo and whose it is. Asked for only once the sheet is expanded. See [AircraftPhoto] for the terms. */
    var photo by mutableStateOf<AircraftPhoto?>(null)
    var photoHex by mutableStateOf<String?>(null)
    private val photoCache = PhotoCache()
    /** When the open aircraft was last looked up on its own; see [fetchFavourites]. */
    private var selectedLookupMs = 0L
    private val prefsLoaded = kotlinx.coroutines.CompletableDeferred<Unit>()

    /** Can run to its end before the constructor does, so every property it uses is declared above it. */
    init {
        viewModelScope.launch {
            val prefs = saved.first()
            applyPrefs(prefs[keyUrl], prefs[keyServerVerdict], prefs[keyAircraft], prefs[keyAirports], prefs[keyAlerts])
            mapStyle.value = prefs[keyStyle]?.let { name -> MapStyle.entries.firstOrNull { it.name == name } } ?: MapStyle.DARK
            setChips(prefs[keyChips].orEmpty().mapNotNull { name -> TypeChip.entries.firstOrNull { it.name == name } }.toSet(), save = false)
            labelsOn.value = prefs[keyLabels] ?: true
            radarOn.value = prefs[keyRadar] ?: false
            if (BuildConfig.DEBUG) {
                getApplication<Application>().skyStore.edit { it[keyDebugSynthetic] = SyntheticTraffic.planes }
            }
            WidgetSync.schedule(getApplication())
            val left = parseCamera(SyntheticTraffic.camera.takeIf { BuildConfig.DEBUG } ?: prefs[keyCamera])
            val cam = left ?: BUSY_OPENING
            lastSavedCamera = if (left != null) formatCamera(cam) else null
            cameraWritable = true
            opening.value = cam
            launch {
                saved.collect { next ->
                    applyPrefs(next[keyUrl], next[keyServerVerdict], next[keyAircraft], next[keyAirports], next[keyAlerts])
                    lastSeen.value = next.asMap().mapNotNull { (key, value) ->
                        val hex = key.name.removePrefix(SIGHTING_PREFIX)
                        if (hex == key.name || value !is String) null else decodeSighting(hex, value)?.let { hex to it }
                    }.toMap()
                }
            }
            prefsLoaded.complete(Unit)
        }
        viewModelScope.launch {
            snapshotFlow { selected }.collect { hex ->
                // A replay belongs to the aircraft it was opened from. It stays if that one only drops off the map.
                if (hex != null && replay?.leg?.hex != hex) closeReplay()
                if (hex == null) replayNote = null
                val rested = searchRested ?: return@collect
                if (hex == rested) return@collect
                searchRested = null
                if (rested !in favouriteAircraft.value) fleet.forgetResting(rested)
            }
        }
        viewModelScope.launch(Dispatchers.IO) {
            val text = getApplication<Application>().assets.open("airports.json").bufferedReader().use { it.readText() }
            val parsed = parseAirports(text)
            val grid = AirportGrid(parsed)
            withContext(Dispatchers.Main) {
                airports = parsed
                airportGrid = grid
                applyPendingLink()
            }
        }
    }

    /**
     * Takes a server address typed in About. It is saved only once it is known to be a Skytrace backend: an ADS-B
     * feed's host is refused unasked, and any other address must answer `/health` as a backend does. Until then,
     * and when it is refused, the app keeps the address it had, and [serverNote] says why.
     */
    fun saveBaseUrl(raw: String, onSaved: () -> Unit = {}) {
        val base = cleanServer(raw)
        serverCheck?.cancel()
        serverChecking = false
        serverNote = feedRefusal(base)
        if (serverNote != null) return
        serverCheck = viewModelScope.launch {
            if (base != DEFAULT_BASE) {
                serverChecking = true
                val refusal = healthRefusal(base, getText(healthUrl(base)))
                serverChecking = false
                if (refusal != null) {
                    serverNote = refusal
                    return@launch
                }
            }
            getApplication<Application>().skyStore.edit {
                it[keyUrl] = base
                it[keyServerVerdict] = serverVerdict(base, true)
            }
            onSaved()
        }
    }

    fun toggleAircraft(hex: String) = toggle(keyAircraft, hex)

    fun toggleAirport(icao: String) = toggle(keyAirports, icao)

    fun focusAirport(airport: Airport) {
        jump(CameraJump(airport.lat, airport.lon, 11.0))
        openAirport(airport.icao)
    }

    fun focusAircraft(hex: String, zoom: Double = 7.0) {
        if (past.active) {
            val then = past.planes().firstOrNull { it.hex == hex } ?: return
            past.pick(hex)
            jump(CameraJump(then.lat, then.lon, maxOf(boxZoom ?: zoom, zoom)))
            return
        }
        val plane = fleet.one(hex, System.currentTimeMillis()) ?: return
        detailExpanded = false
        detailHidden = false
        selected = hex
        detail = toDetail(plane)
        jump(CameraJump(plane.lat, plane.lon, zoom))
    }

    /**
     * Puts a search result on the map, selects it and moves there, wherever it is. A parked one rests at its stand. A
     * quiet one, too old for the map to draw as flying, rests at its last fix until the selection moves on. An
     * estimated one is drawn where the backend reckons it is, as the area replies' estimated aircraft are.
     */
    fun openResult(result: SearchResult) = openRow(result.row)

    private fun openRow(row: PlaneRow) {
        val now = System.currentTimeMillis()
        val drawable = row.parkedSinceMs > 0L || row.estimate != null || now - row.fixAtMs < DROP_MS
        val held = fleet.fixAt(row.hex)
        if (held == null || held < row.fixAtMs) {
            fleet.upsert(listOf(row), now, if (drawable) emptySet() else setOf(row.hex))
            if (!drawable && row.hex !in favouriteAircraft.value) searchRested = row.hex
        }
        focusAircraft(row.hex, if (rowOnGround(row)) 11.0 else 7.0)
    }

    /**
     * Opens the flight that brought [craft] down where nobody heard it land. It is not put on the map as an aircraft:
     * nothing measured where it is. When the flight's track is gone, the airport it landed at opens, which lists it.
     */
    fun openLanded(craft: InferredCraft) {
        airportSheet = null
        picker = emptyList()
        closeDetail()
        val airport = craft.airport?.let { at -> airports.firstOrNull { it.icao == at.icao } }
        if (flightUrl(baseUrl, craft.flightId) == null) {
            airport?.let(::focusAirport)
            return
        }
        openFlight(craft.flightId, craft.hex, "", fromBoard = false) { airport?.let(::focusAirport) }
    }

    fun onPlaneHit(hexes: List<String>, now: Long) {
        val planes = if (past.active) past.planes().filter { it.hex in hexes } else hexes.mapNotNull { fleet.one(it, now) }
        if (planes.isEmpty()) return
        airportSheet = null
        if (planes.size == 1) {
            picker = emptyList()
            pick(planes[0].hex)
            return
        }
        picker = planes.take(8).map { plane ->
            PickerRow(
                plane.hex,
                plane.callsign.ifBlank { plane.hex.uppercase(Locale.US) },
                plane.typeCode.ifBlank { "—" },
                if (isOnGround(plane.altFt, plane.gsKt)) "On ground" else "${numbers.format(plane.altFt.roundToInt())} ft",
            )
        }
    }

    fun pick(hex: String) {
        if (past.active) {
            picker = emptyList()
            past.pick(hex)
            past.plane()?.let(::bringOut)
            return
        }
        val plane = fleet.one(hex, System.currentTimeMillis()) ?: return
        picker = emptyList()
        airportSheet = null
        if (followHex != null && followHex != hex) followHex = null
        detailExpanded = false
        detailHidden = false
        selected = hex
        detail = toDetail(plane)
    }

    /** Moves the map when [plane] is in the lower part of it, which the sheet of a picked aircraft covers. */
    private fun bringOut(plane: VisiblePlane) {
        val view = box ?: return
        if ((plane.lat - view.south) / (view.north - view.south) < 0.55) boxZoom?.let { moves.trySend(CameraJump(plane.lat, plane.lon, it)) }
    }

    /** Puts away what is open about the present, as before the moment of a playback is chosen. */
    fun closeSheets() {
        picker = emptyList()
        airportSheet = null
        closeDetail()
    }

    /** Shows the map as it was at [at]. False when the backend has nothing to play back. */
    fun enterPast(at: Long, play: Boolean, hex: String? = null, place: CameraJump? = null): Boolean {
        val around = place?.let { viewForJump(box, boxZoom, it) } ?: box ?: opening.value.let { boxAround(it.lat, it.lon) }
        if (!past.enter(at, around, play, hex)) return false
        closeSheets()
        aircraftHits = emptyList()
        place?.let(::jump)
        return true
    }

    /** Back to the aircraft of now, which are asked for at once. */
    fun leavePast() {
        closeReplay()
        picker = emptyList()
        aircraftHits = emptyList()
        past.leave()
    }

    /** The replay of a flight from the past, from the moment the map stands at. The clock of the map waits meanwhile. */
    fun openPastFlight(leg: FlightLeg, source: String) {
        past.pause()
        openReplay(if (leg.source.isEmpty() && source != SOURCE_NAME) leg.copy(source = source) else leg)
    }

    /** The link to what the map shows now of the past. */
    fun momentLink(): String {
        val view = box
        val zoom = boxZoom
        val at = if (view == null || zoom == null) null else CameraJump((view.south + view.north) / 2.0, wrapLon(view.west + lonSpan(view) / 2.0), zoom)
        return momentWebLink(past.tMs, at, past.hex)
    }

    fun closePicker() {
        picker = emptyList()
    }

    fun toggleFollow() {
        val hex = selected ?: return
        followHex = if (followHex == hex) null else hex
    }

    fun stopFollow() {
        followHex = null
    }

    fun openAirport(icao: String) {
        // An airport's board and weather are of now.
        if (past.active) return
        val airport = airports.firstOrNull { it.icao == icao } ?: return
        picker = emptyList()
        selected = null
        detail = null
        followHex = null
        closeReplay()
        airportSheet = airport
        loadWeather(airport.icao)
    }

    /** A tap on a parked marker: its airport's sheet, with the aircraft on its ground, or else a closer look. */
    fun openParked(lat: Double, lon: Double, icao: String) {
        if (airports.any { it.icao == icao }) openAirport(icao) else jump(CameraJump(lat, lon, PARKED_EXPAND_ZOOM))
    }

    fun closeAirport() {
        airportSheet = null
    }

    fun setStyle(style: MapStyle) {
        mapStyle.value = style
        viewModelScope.launch { getApplication<Application>().skyStore.edit { it[keyStyle] = style.name } }
    }

    fun setLabels(on: Boolean) {
        labelsOn.value = on
        viewModelScope.launch { getApplication<Application>().skyStore.edit { it[keyLabels] = on } }
    }

    fun setRadar(on: Boolean) {
        radarOn.value = on
        viewModelScope.launch { getApplication<Application>().skyStore.edit { it[keyRadar] = on } }
    }

    /**
     * The radar index, asked for only while the overlay is on and the app is open, and at most every [RADAR_POLL_MS]:
     * coming back to the app inside that time keeps the frame it has. A failure keeps it too and tries again in a minute.
     */
    private suspend fun fetchRadar(): Long {
        val since = SystemClock.elapsedRealtime() - radarAskedAt
        if (radarFrame != null && radarAskedAt != 0L && since < RADAR_POLL_MS) return RADAR_POLL_MS - since
        val frame = withContext(Dispatchers.IO) {
            try {
                val request = Request.Builder().url(RADAR_INDEX_URL).header("Accept", "application/json").header("User-Agent", USER_AGENT).build()
                http.newCall(request).execute().use { response ->
                    if (response.isSuccessful) parseRadar(response.body?.string().orEmpty()) else null
                }
            } catch (_: Exception) {
                null
            }
        } ?: return 60_000L
        radarAskedAt = SystemClock.elapsedRealtime()
        if (radarOn.value && frame != radarFrame) radarFrame = frame
        return RADAR_POLL_MS
    }

    fun toggleChip(chip: TypeChip) {
        val next = typeChips.value.toMutableSet()
        if (!next.add(chip)) next.remove(chip)
        setChips(next, save = true)
    }

    fun clearChips() {
        if (typeChips.value.isEmpty()) return
        setChips(emptySet(), save = true)
    }

    private fun setChips(chips: Set<TypeChip>, save: Boolean) {
        typeChips.value = chips
        applyLayerFilter()
        if (save) {
            viewModelScope.launch { getApplication<Application>().skyStore.edit { it[keyChips] = chips.map { c -> c.name }.toSet() } }
        }
    }

    fun clearTypeFocus() {
        if (typeFocus == null && typeFocusLabel == null) return
        typeFocus = null
        typeFocusLabel = null
        applyLayerFilter()
    }

    private fun focusType(match: TypeMatch?) {
        if (typeFocus == match) return
        typeFocus = match
        typeFocusLabel = match?.label
        applyLayerFilter()
    }

    /** A type search replaces the chips until the query is cleared. The source itself is already limited to that type. */
    private fun applyLayerFilter() {
        val expression = if (typeFocus != null) null else planeFilterExpression(typeChips.value)
        planeSymbols?.setPlaneFilter(expression)
    }

    /** A `skytrace://` link from the widget, or a web app link from a shared flight. See [parseAppLink]. */
    fun openLink(uri: String?) {
        val link = parseAppLink(uri)
        if (link == null) {
            linkForBrowser(uri)?.let { browserLink = it }
            return
        }
        pendingLink = link
        pendingWebLink = uri?.trim()?.takeIf { it.startsWith("http", ignoreCase = true) }
        linkAsked = null
        applyPendingLink()
    }

    /**
     * An airport sheet or a picker on screen is drawn in place of the flight sheet, so a link to an aircraft
     * closes them, as tapping an aircraft does.
     */
    private fun showLinkedAircraft() {
        airportSheet = null
        picker = emptyList()
    }

    /**
     * Opens the waiting link once what it names is known. A shared aircraft is usually somewhere the map is not
     * showing, so it is asked for by address once; until that answers, or if it fails, the link waits for the
     * aircraft to turn up in the area feed, as a widget link always has.
     */
    private fun applyPendingLink() {
        when (val link = pendingLink ?: return) {
            is AppLink.PastLink -> {
                pendingLink = null
                val web = pendingWebLink
                viewModelScope.launch {
                    prefsLoaded.await()
                    if (past.period == null) past.offer()
                    if (pendingLink != null) return@launch
                    if (!enterPast(link.atMs, play = false, link.hex, link.place)) {
                        // This server has nothing to play back. The web app's own may.
                        browserLink = web
                        return@launch
                    }
                    link.flightId?.let { openFlight(it, it.substringBefore('-'), "", fromBoard = false, null) }
                }
            }
            is AppLink.AirportLink -> {
                past.leave()
                // A web link may name the airport by its IATA code.
                if (airports.isEmpty()) return
                val airport = airports.firstOrNull { it.icao == link.icao } ?: airports.firstOrNull { it.iata == link.icao }
                pendingLink = null
                if (airport == null) {
                    // The web app lists small fields this app's list leaves out.
                    browserLink = pendingWebLink
                    return
                }
                focusAirport(airport)
            }
            is AppLink.AircraftLink -> {
                past.leave()
                if (fleet.one(link.hex, System.currentTimeMillis()) != null) {
                    pendingLink = null
                    showLinkedAircraft()
                    focusAircraft(link.hex)
                    return
                }
                if (linkAsked == link.hex) return
                linkAsked = link.hex
                viewModelScope.launch {
                    prefsLoaded.await()
                    // A linked aircraft nobody hears now opens where the backend reckons it is.
                    val body = fetchFeed(hexesUrl(baseUrl, listOf(link.hex)))?.second
                    val row = body?.let { it.rows + it.estimated }?.firstOrNull { it.hex == link.hex }
                    if (pendingLink != link) return@launch
                    if (row != null) {
                        pendingLink = null
                        showLinkedAircraft()
                        openRow(row)
                        return@launch
                    }
                    if (!onSkytrace()) return@launch
                    // One that landed unheard is listed apart, with the flight that came down and no position of its own.
                    val landed = body?.landed?.firstOrNull { it.hex == link.hex }
                    if (landed == null) {
                        // An older backend's lookup by address lists only the aircraft heard lately. One parked for days is in the search.
                        val found = fetchSearch(link.hex)?.let { it.results + it.estimated }?.firstOrNull { it.row.hex == link.hex }
                        if (pendingLink != link) return@launch
                        if (found != null) {
                            pendingLink = null
                            showLinkedAircraft()
                            openResult(found)
                            return@launch
                        }
                    }
                    // What the backend holds of it is its flights. A link to a flight opens that one, and any other the last the aircraft flew.
                    val flight = link.flightId?.takeIf { flightUrl(baseUrl, it) != null } ?: landed?.flightId?.takeIf { flightUrl(baseUrl, it) != null }
                    val last = if (flight == null) lastFlight(link.hex) else null
                    if (pendingLink != link || (flight == null && last == null)) return@launch
                    pendingLink = null
                    showLinkedAircraft()
                    selected = null
                    detail = null
                    if (last != null) openReplay(last) else openFlight(flight!!, link.hex, "", fromBoard = false) { lastFlight(link.hex)?.let { openReplay(it) } }
                }
            }
        }
    }

    /** Looks up [hex]'s photo once per selection. The reply stays in memory for a day; nothing is written to storage. */
    fun loadPhoto(hex: String) {
        if (photoHex == hex) return
        photoHex = hex
        photo = null
        val url = photoUrl(hex, fleet.one(hex, System.currentTimeMillis())?.reg.orEmpty()) ?: return
        val cached = photoCache.get(url, System.currentTimeMillis())
        if (cached != null) {
            photo = (cached as? PhotoReply.Found)?.photo
            return
        }
        viewModelScope.launch {
            val reply = withContext(Dispatchers.IO) {
                try {
                    val request = Request.Builder().url(url).header("Accept", "application/json").header("User-Agent", PHOTO_USER_AGENT).build()
                    http.newCall(request).execute().use { response ->
                        if (response.isSuccessful) parsePhoto(response.body?.string().orEmpty()) else PhotoReply.Failed
                    }
                } catch (_: Exception) {
                    PhotoReply.Failed
                }
            }
            photoCache.put(url, reply, System.currentTimeMillis())
            if (photoHex != hex) return@launch
            photo = (reply as? PhotoReply.Found)?.photo
            // A failed lookup is asked again the next time the sheet is expanded.
            if (reply == PhotoReply.Failed) photoHex = null
        }
    }

    /**
     * The image itself, fetched by this phone straight from the URL the API returned. It goes from the network
     * into a bitmap in memory: this client has no cache, and the caller drops the bitmap when the photo leaves the screen.
     */
    suspend fun photoImage(photo: AircraftPhoto): androidx.compose.ui.graphics.ImageBitmap? = withContext(Dispatchers.IO) {
        try {
            val request = Request.Builder().url(photo.imageUrl).header("User-Agent", PHOTO_USER_AGENT).build()
            http.newCall(request).execute().use { response ->
                val bytes = if (response.isSuccessful) response.body?.bytes() else null
                if (bytes == null || bytes.size > MAX_PHOTO_BYTES) return@use null
                android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()
            }
        } catch (_: Exception) {
            null
        }
    }

    /**
     * The weather an airport's sheet opens with: the answer held for it, if it is under 10 minutes old, and else
     * none until [fetchWeather] has one.
     */
    private fun loadWeather(icao: String) {
        val cached = weatherUrl(baseUrl, icao)?.let { weatherCache[it] }
        weather = cached?.second?.takeIf { System.currentTimeMillis() - cached.first < WEATHER_KEEP_MS }
    }

    /**
     * The open airport's weather, asked of the backend, which fetches the METAR and keeps it for every client. An
     * answer is kept here for 10 minutes, under the backend it came from, and asked for again once it is that old,
     * for as long as the sheet stays open: a new report then replaces the one shown.
     */
    private suspend fun fetchWeather(icao: String): Long {
        val url = weatherUrl(baseUrl, icao)
        if (url == null || !onSkytrace()) return Long.MAX_VALUE
        val heldFor = weatherCache[url]?.let { System.currentTimeMillis() - it.first }
        if (heldFor != null && heldFor < WEATHER_KEEP_MS) return WEATHER_KEEP_MS - heldFor
        // A request that failed is made again in a minute. An airport without a report is asked again as rarely as one with.
        val reply = getText(url) ?: return BOARD_POLL_MS
        if (reply.first >= 500) return BOARD_POLL_MS
        val found = reply.takeIf { it.first in 200..299 }?.let { parseWeather(it.second) } ?: return WEATHER_KEEP_MS
        weatherCache[url] = System.currentTimeMillis() to found
        if (airportSheet?.icao == icao) weather = found
        return WEATHER_KEEP_MS
    }

    fun airportTraffic(airport: Airport, now: Long): AirportTraffic =
        classifyTraffic(airport, fleet.visible(now, airport.lat - 0.8, airport.lat + 0.8, airport.lon - 1.1, airport.lon + 1.1))

    fun rememberView(lat: Double, lon: Double, zoom: Double, pinned: Boolean) {
        if (!cameraWritable) return
        if (!pinned && !nearOpening(lat, lon, zoom)) return
        val encoded = formatCamera(CameraJump(lat, lon, zoom))
        if (encoded == lastSavedCamera) return
        lastSavedCamera = encoded
        viewModelScope.launch {
            getApplication<Application>().skyStore.edit { it[keyCamera] = encoded }
        }
    }

    /** Puts the sheet away to show the map. The aircraft stays selected. */
    fun hideDetail() {
        detailExpanded = false
        detailHidden = true
    }

    fun showDetail() {
        detailHidden = false
    }

    fun closeDetail() {
        detailExpanded = false
        detailHidden = false
        selected = null
        detail = null
        followHex = null
        closeReplay()
    }

    fun maintainSelection(now: Long) {
        recount(now)
        val hex = selected ?: return
        val plane = fleet.one(hex, now)
        if (plane == null) {
            selected = null
            detail = null
        } else {
            detail = toDetail(plane)
        }
        refreshTrackLine(now)
    }

    /** The backend's flight when it has one that fits, or else what the phone works out from the history. */
    private fun refreshTrackLine(now: Long) {
        val hex = selected
        val leg = hex?.let { fleet.one(it, now) }?.let { legFor(it, isOnGround(it.altFt, it.gsKt)) }
        trackLine = leg?.let { legLine(it, now) } ?: flightTrack?.takeIf { it.hex == hex }?.times?.let { flightLine(it, now) }
    }

    private fun legFor(plane: VisiblePlane, onGround: Boolean): FlightLeg? =
        currentLeg(flights.takeIf { flightsHex == plane.hex }, airborne = !onGround, quiet = plane.resting)

    fun prepareFrame(now: Long, view: ViewBox, zoom: Double): FramePicture {
        box = view
        boxZoom = zoom
        if (past.active) return pastFrame(view, zoom)
        area.viewDrawn(view)
        val hex = selected
        val padded = padView(view)
        val favourites = favouriteAircraft.value
        val held = HashSet<String>(2)
        hex?.let { held += it }
        followHex?.let { held += it }
        val pins = HashSet<String>(favourites.size + held.size)
        pins.addAll(favourites)
        pins.addAll(held)
        val inView = fleet.visible(now, padded.south, padded.north, padded.west, padded.east, hex ?: followHex)
        val chips = typeChips.value
        val kept = planesForFrame(inView, chips, typeFocus, held, favourites)
        val counted = countedGround()
        // The header says what the airports' markers say, where airports are markers.
        shown = countShown(kept, view, counted.takeIf { zoom < GROUND_ZOOM }, airportGrid)
        updating = replyIsLate(lastAnswerMs, now)
        val showGround = typeFocus == null && TypeChip.GROUND in chips
        // Parked aircraft are gathered before the crowd is thinned, so a marker's count is every aircraft it stands for.
        val ground = collapseParked(hideStrayGround(kept, zoom, pins, airportGrid, showGround), zoom, pins, airportGrid, counted)
        val live = spreadGround(thinCrowd(ground.planes, padded, zoom, pins), zoom)
        // A replay draws its own track in place of the live trail, and one more aircraft moving along it.
        val past = replay
        val ghost = past?.let { replayFrame() }
        val planes = if (past == null || ghost == null) {
            live
        } else {
            live + VisiblePlane(GHOST_HEX, "", "", "", ghost.altFt, ghost.gsKt, ghost.headingDeg, ghost.lat, ghost.lon, 0.85f, past.silhouette)
        }
        val track = flightTrack?.takeIf { it.hex == hex }
        // The live trail keeps being recorded under a replay, so it has no hole when the replay closes.
        val own = if (hex == null) {
            emptyList()
        } else {
            val plane = fleet.one(hex, now)
            // An estimated position is not a point the aircraft was heard at, so it is no part of its trail.
            if (plane != null && plane.estimate == null && now - lastTrail >= 1_000L) {
                fleet.noteTrail(hex, plane.lon, plane.lat, plane.altFt, now)
                lastTrail = now
            }
            if (past != null) emptyList() else fleet.trailSegments(hex, now, track)
        }
        val trails = past?.runs ?: own
        return FramePicture(
            planes,
            trails,
            fleet.tracked(now),
            inView = inView.size,
            pinsInView = inView.count { it.hex in pins },
            pinsDrawn = planes.count { it.hex in pins },
            route = if (past != null) emptyList() else selectedRoute(),
            gaps = if (past != null) past.gaps else track?.gaps.orEmpty() + estimateGap(hex?.let { fleet.one(it, now) }),
            trackStamp = past?.stamp ?: track?.stamp ?: 0,
            parked = ground.markers,
            inferred = inferredGround,
        )
    }

    /** What the map draws at a past moment: its aircraft and the flight of the picked one, or one flight's replay alone. */
    private fun pastFrame(view: ViewBox, zoom: Double): FramePicture {
        past.viewDrawn(view, SystemClock.elapsedRealtime())
        val open = replay
        val ghost = open?.let { replayFrame() }
        if (open != null && ghost != null) {
            // The other aircraft stand at the moment of the map's own clock, and would be wrong beside this one.
            val plane = VisiblePlane(GHOST_HEX, "", "", "", ghost.altFt, ghost.gsKt, ghost.headingDeg, ghost.lat, ghost.lon, 0.85f, open.silhouette)
            return FramePicture(listOf(plane), open.runs, 1, gaps = open.gaps, trackStamp = open.stamp)
        }
        val padded = padView(view)
        val held = setOfNotNull(past.hex)
        val pins = favouriteAircraft.value + held
        val all = past.planes()
        val chips = typeChips.value
        val near = planesForFrame(all.filter { inView(padded, it.lat, it.lon) }, chips, typeFocus, held, favouriteAircraft.value)
        if (past.shown != null) past.count = near.count { inView(view, it.lat, it.lon) }
        val showGround = typeFocus == null && TypeChip.GROUND in chips
        val drawn = spreadGround(thinCrowd(hideStrayGround(near, zoom, pins, airportGrid, showGround), padded, zoom, pins), zoom)
        val flight = past.flight
        return FramePicture(
            drawn,
            flight?.runs.orEmpty(),
            all.size,
            inView = near.size,
            pinsInView = near.count { it.hex in pins },
            pinsDrawn = drawn.count { it.hex in pins },
            gaps = flight?.gaps.orEmpty(),
            trackStamp = flight?.stamp ?: 0,
        )
    }

    private fun toggle(key: androidx.datastore.preferences.core.Preferences.Key<Set<String>>, id: String) {
        viewModelScope.launch {
            getApplication<Application>().skyStore.edit { prefs ->
                val cur = prefs[key]?.toMutableSet() ?: mutableSetOf()
                if (!cur.add(id)) {
                    cur.remove(id)
                    if (key == keyAircraft) prefs.remove(sightingKey(id))
                }
                prefs[key] = cur
            }
            WidgetSync.refresh(getApplication(), fleet.snapshotFor(fleet.snapshot().keys, System.currentTimeMillis()))
        }
    }

    /**
     * [url] is the saved address and [verdict] what its `/health` said. An address an earlier release saved has no
     * verdict: its `/health` is asked once, and until it answers as a Skytrace backend the default is used, so a
     * server that is not one gets that request and no other.
     */
    private fun applyPrefs(url: String?, verdict: String?, aircraft: Set<String>?, airports: Set<String>?, alerts: Boolean?) {
        baseUrl = serverFor(url, verdict)
        if (url != savedUrl || verdict != savedVerdictText) {
            savedUrl = url
            savedVerdictText = verdict
            if (!serverChecking) serverNote = savedNote(url, verdict)
        }
        if (url != null && url != askedSaved && savedServer(url, verdict) == SavedServer.UNASKED) {
            askedSaved = url
            viewModelScope.launch {
                val found = savedVerdict(url, getText(healthUrl(url)))
                if (found != null) {
                    getApplication<Application>().skyStore.edit { if (it[keyUrl] == url) it[keyServerVerdict] = found }
                } else if (savedUrl == url && !serverChecking) {
                    serverNote = savedSilentNote(url)
                }
            }
        }
        favouriteAircraft.value = aircraft ?: emptySet()
        favouriteAirports.value = airports ?: emptySet()
        fleet.keep(favouriteAircraft.value)
        alertsOn = alerts ?: false
        // The settings are written often, for every sighting. WorkManager is told only when the answer changes.
        val wanted = alertsWanted(alertsOn, favouriteAircraft.value)
        if (wanted != alertsScheduled) {
            alertsScheduled = wanted
            FavouriteAlerts.sync(getApplication(), wanted)
        }
    }

    /**
     * Turns favourite alerts on or off. Turning them off forgets what the last check saw, so turning them on
     * again starts from a clean first check instead of announcing whatever changed in between.
     */
    fun setAlerts(on: Boolean) {
        viewModelScope.launch {
            getApplication<Application>().skyStore.edit {
                it[keyAlerts] = on
                if (!on) it.remove(keyAlertMemory)
            }
        }
    }

    /** Runs [block] while the map is live, and stops it for as long as the map shows the past. */
    private suspend fun whileLive(block: suspend () -> Unit) = snapshotFlow { past.active }.collectLatest { if (!it) block() }

    /** Called from the screen, so planes and the in-app widget refresh run only while it is visible. */
    suspend fun poll(lifecycle: androidx.lifecycle.Lifecycle) = kotlinx.coroutines.coroutineScope {
        prefsLoaded.await()
        launch {
            whileLive {
                lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.STARTED) {
                    // Before the map reports its view, load the place the app opens on: the last one used.
                    area.run({ opening.value.let { boxAround(it.lat, it.lon) } }, ::fetchArea)
                }
            }
        }
        launch {
            // Asked again from scratch when the server address changes, as the emergencies are.
            var asked: String? = null
            snapshotFlow { baseUrl }.collectLatest { address ->
                if (asked != null) past.forget()
                asked = address
                pollWhileStarted(lifecycle) { if (onSkytrace()) past.offer() else Long.MAX_VALUE }
            }
        }
        launch {
            lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.STARTED) {
                try {
                    awaitCancellation()
                } finally {
                    stopLocating()
                }
            }
        }
        launch { whileLive { pollWhileStarted(lifecycle) { fetchFavourites() } } }
        launch {
            combine(radarOn, snapshotFlow { past.active }) { on, then -> on && !then }.collectLatest { on ->
                if (on) pollWhileStarted(lifecycle) { fetchRadar() } else radarFrame = null
            }
        }
        launch {
            snapshotFlow { selected }.collectLatest { hex ->
                flightTrack = null
                trackLine = null
                profile = null
                flights = null
                flightsHex = null
                flightsAsked = null
                flightRows = emptyList()
                flightsEarlier = emptyList()
                flightsNextMs = null
                callsignFlights = null
                callsignFlightsNextMs = null
                callsignFlightsOf = null
                if (hex != null) {
                    kotlinx.coroutines.coroutineScope {
                        launch { pollWhileStarted(lifecycle) { fetchHistory(hex) } }
                        launch { pollWhileStarted(lifecycle) { fetchFlights(hex) } }
                    }
                }
            }
        }
        launch {
            // Asked again from scratch when the server address changes: an older backend may not have the route.
            snapshotFlow { baseUrl }.collectLatest {
                emergencies = emptyList()
                whileLive { pollWhileStarted(lifecycle) { fetchEmergencies() } }
            }
        }
        launch {
            snapshotFlow { airportSheet?.icao }.collectLatest { icao ->
                board = null
                boardNote = null
                if (icao != null) {
                    kotlinx.coroutines.coroutineScope {
                        launch { pollWhileStarted(lifecycle) { fetchBoard(icao) } }
                        launch { pollWhileStarted(lifecycle) { fetchWeather(icao) } }
                    }
                }
            }
        }
        launch {
            pollWhileStarted(lifecycle) {
                delay(5_000L)
                WidgetSync.refresh(getApplication(), fleet.snapshotFor(fleet.snapshot().keys, System.currentTimeMillis()))
                115_000L
            }
        }
    }

    /** One request for the aircraft in [view]. [AreaFeed] decides when, and what comes next. */
    private suspend fun fetchArea(view: ViewBox): AreaResult {
        if (BuildConfig.DEBUG && SyntheticTraffic.planes > 0) {
            val now = System.currentTimeMillis()
            val rows = withContext(Dispatchers.Default) { SyntheticTraffic.rows(now) }
            acceptFresh(rows, now)
            groundCounts = null
            inferredGround = emptyList()
            applyPendingLink()
            source = "synthetic"
            lastAnswerMs = now
            recount(now)
            refreshDetail(now)
            logCount(rows.size, false)
            return AreaResult.Answered(0L)
        }
        val base = baseUrl
        val url = planesUrl(base, view.south, view.north, view.west, view.east)
        val fetched = withContext(Dispatchers.IO) {
            try {
                val request = Request.Builder().url(url).header("Accept", "application/json").header("User-Agent", USER_AGENT).build()
                http.newCall(request).execute().use { response ->
                    val text = response.body?.string().orEmpty()
                    val retryAfter = if (response.isSuccessful) 0L else parseRetryAfter(response.header("Retry-After"))
                    // An area reply without `airports` is not a Skytrace backend's, and nothing of it is drawn.
                    Triple(response.code, retryAfter, parseFeed(text)?.takeIf { it.ground != null })
                }
            } catch (_: Exception) {
                null
            }
        }
        val now = System.currentTimeMillis()
        if (fetched == null) {
            markStale(source, now)
            logCount(0, true)
            return AreaResult.Failed()
        }
        val (code, retryAfter, body) = fetched
        if (body == null) {
            markStale(source, now)
            logCount(0, true)
            return AreaResult.Failed(retryAfter)
        }
        val answered = code in 200..299 && !body.stale
        if (answered) {
            lastAnswerMs = now
            groundCounts = body.ground?.associateBy { it.icao }
            inferredGround = body.inferred
        }
        if (answered && body.src != "none" && (body.rows.isNotEmpty() || body.estimated.isNotEmpty())) {
            // Over an ocean a reply can hold estimated aircraft and nobody heard: it is an answer all the same.
            acceptFresh(body.rows + body.estimated, now)
            applyPendingLink()
            source = body.src
            recount(now)
            refreshDetail(now)
            recordFavourites(now)
            logCount(body.rows.size, false)
            return AreaResult.Answered(medianAgeMs(body.rows, now))
        }
        fleet.accept(body.rows, now, fresh = false)
        if (answered) fleet.forgetEstimates(favouriteAircraft.value + listOfNotNull(selected))
        // An answer that lists nobody is still the feed's answer: the place is empty, the feed is not down.
        val named = answered && body.src != "none"
        source = sourceAfterReply(answered, body.src, source, fleet.tracked(now))
        recount(now)
        refreshDetail(now)
        logCount(body.rows.size, !named)
        return if (answered) AreaResult.Empty else AreaResult.Failed(retryAfter)
    }

    /**
     * The open flight's track over the last day, refetched every minute while it stays open.
     * A 4xx or a body that is not a history reply means this server has no history, so it stops until
     * the next selection. A network or server error keeps what is drawn and retries.
     */
    private suspend fun fetchHistory(hex: String): Long {
        val url = historyUrl(baseUrl, hex, System.currentTimeMillis() - HISTORY_SPAN_MS) ?: return Long.MAX_VALUE
        val reply = withContext(Dispatchers.IO) {
            try {
                val request = Request.Builder().url(url).header("Accept", "application/json").header("User-Agent", USER_AGENT).build()
                http.newCall(request).execute().use { response ->
                    response.code to if (response.isSuccessful) parseHistory(response.body?.string().orEmpty()) else null
                }
            } catch (_: Exception) {
                null
            }
        } ?: return HISTORY_POLL_MS
        val (code, history) = reply
        if (code >= 500) return HISTORY_POLL_MS
        val track = history?.let { withContext(Dispatchers.Default) { flightTrack(hex, it) } }
        if (selected == hex) {
            flightTrack = track
            profile = track?.profile
            refreshTrackLine(System.currentTimeMillis())
        }
        return if (history == null) Long.MAX_VALUE else HISTORY_POLL_MS
    }

    /**
     * One GET of a Skytrace backend route: the status and the body. Null when the request itself failed. A route
     * an older backend lacks answers 404, which every caller takes as "not here" and hides what it would have shown.
     */
    private suspend fun getText(url: String): Pair<Int, String>? = withContext(Dispatchers.IO) {
        try {
            val request = Request.Builder().url(url).header("Accept", "application/json").header("User-Agent", USER_AGENT).build()
            http.newCall(request).execute().use { response -> response.code to response.body?.string().orEmpty() }
        } catch (_: Exception) {
            null
        }
    }

    /** False only under a debug build's synthetic traffic, which no backend knows: nothing is then asked about it. */
    private fun onSkytrace(): Boolean = !(BuildConfig.DEBUG && SyntheticTraffic.planes > 0)

    /**
     * The open aircraft's recent flights, asked again every minute while it stays open. A 4xx or a body that is
     * not a flights reply means this backend has no such route, so it stops until the next selection. A network
     * or server error keeps what is shown and retries.
     */
    private suspend fun fetchFlights(hex: String): Long {
        if (!onSkytrace()) return Long.MAX_VALUE
        val url = sheetFlightsUrl(baseUrl, hex)
        val reply = url?.let { getText(it) }
        val page = reply?.takeIf { it.first in 200..299 }?.let { parseFlightPage(it.second) }
        val legs = heardFlights(page?.legs)
        val retry = url != null && (reply == null || reply.first >= 500)
        if (selected == hex) {
            // A failed request keeps the flights shown. The first one leaves none, and the schedule stands alone.
            if (!retry) {
                flights = legs
                // The earlier pages on screen stay under the first page as it is now, with their own way on.
                if (flightsEarlier.isEmpty() || page?.nextBeforeMs == null) {
                    flightsEarlier = emptyList()
                    flightsNextMs = page?.nextBeforeMs
                }
                flightRows = joinFlights(page?.legs.orEmpty(), flightsEarlier)
                flightsHex = hex.takeIf { legs != null }
            }
            flightsAsked = hex
            val now = System.currentTimeMillis()
            refreshDetail(now)
            refreshTrackLine(now)
        }
        return if (legs == null && !retry) Long.MAX_VALUE else FLIGHTS_POLL_MS
    }

    /** The page of flights before those in [flightRows]: the rest the backend heard, then those of the archive. */
    fun loadEarlierFlights() {
        val hex = selected ?: return
        val from = flightsNextMs ?: return
        val url = sheetFlightsUrl(baseUrl, hex, from)?.takeIf { onSkytrace() && !earlierLoading } ?: return
        earlierLoading = true
        viewModelScope.launch {
            val reply = getText(url)
            earlierLoading = false
            if (selected != hex || flightsNextMs != from) return@launch
            // A request that failed leaves the button, to be tapped again.
            val page = reply?.takeIf { it.first in 200..299 }?.let { parseFlightPage(it.second) } ?: return@launch
            flightsEarlier = flightsEarlier + page.legs
            flightRows = joinFlights(flightRows, page.legs)
            // A backend that sent the same flights again knows no pages: there is no way on.
            flightsNextMs = page.nextBeforeMs?.takeIf { it < from }
        }
    }

    /** The same for the flights under the open aircraft's callsign. */
    fun loadEarlierCallsignFlights() {
        val key = callsignFlightsOf ?: return
        val shown = callsignFlights ?: return
        val from = callsignFlightsNextMs ?: return
        val url = sheetCallsignFlightsUrl(baseUrl, key, from)?.takeIf { onSkytrace() && !earlierLoading } ?: return
        earlierLoading = true
        viewModelScope.launch {
            val reply = getText(url)
            earlierLoading = false
            if (callsignFlightsOf != key || callsignFlightsNextMs != from) return@launch
            val page = reply?.takeIf { it.first in 200..299 }?.let { parseFlightPage(it.second) } ?: return@launch
            callsignFlights = joinFlights(shown, page.legs)
            callsignFlightsNextMs = page.nextBeforeMs?.takeIf { it < from }
        }
    }

    /**
     * Which aircraft declare an emergency, asked every minute while the app is open. A 4xx or a body that is not
     * the reply means this backend has no such route, so it stops and the indicator never shows. A network or
     * server error keeps the last list one more minute.
     */
    private suspend fun fetchEmergencies(): Long {
        if (!onSkytrace()) return Long.MAX_VALUE
        val (code, body) = getText(emergenciesUrl(baseUrl)) ?: return EMERGENCY_POLL_MS
        if (code >= 500) return EMERGENCY_POLL_MS
        val rows = if (code in 200..299) parseEmergencies(body) else null
        emergencies = rows?.let(::emergencyRows).orEmpty()
        return if (rows == null) Long.MAX_VALUE else EMERGENCY_POLL_MS
    }

    /**
     * The flights flown under the open aircraft's callsign over the days the backend keeps, by any aircraft. Asked
     * once per callsign, and only when the sheet is expanded. A 4xx, such as an older backend's 404, or a body that
     * is not the reply leaves [callsignFlights] null, so the list is not shown.
     */
    fun loadCallsignFlights(hex: String) {
        val callsign = fleet.one(hex, System.currentTimeMillis())?.callsign.orEmpty()
        val url = sheetCallsignFlightsUrl(baseUrl, callsign).takeIf { onSkytrace() }
        val key = url?.let { compactQuery(callsign) }
        if (key == callsignFlightsOf) return
        callsignFlightsOf = key
        callsignFlights = null
        callsignFlightsNextMs = null
        if (url == null) return
        viewModelScope.launch {
            val reply = getText(url)
            if (callsignFlightsOf != key) return@launch
            when {
                // A request that failed is asked again the next time the sheet is expanded.
                reply == null || reply.first >= 500 -> callsignFlightsOf = null
                reply.first in 200..299 -> {
                    val page = parseFlightPage(reply.second)
                    callsignFlights = page?.legs
                    callsignFlightsNextMs = page?.nextBeforeMs
                }
            }
        }
    }

    /** The newest flight the backend recorded for [hex] itself, or null when it has none or did not answer. */
    private suspend fun lastFlight(hex: String): FlightLeg? {
        val url = flightsUrl(baseUrl, hex, 1) ?: return null
        val reply = getText(url)?.takeIf { it.first in 200..299 } ?: return null
        return withContext(Dispatchers.Default) { parseFlights(reply.second) }?.firstOrNull()
    }

    /** Asked once each time About is opened. Anything but a stats reply, such as a 404, leaves the card out. */
    fun loadStats() {
        if (!onSkytrace()) {
            stats = null
            return
        }
        val base = baseUrl
        viewModelScope.launch {
            val reply = getText(statsUrl(base))
            if (base != baseUrl) return@launch
            // A request that failed keeps the numbers already shown. An answer that is not stats removes them.
            if (reply != null) stats = if (reply.first in 200..299) parseStats(reply.second) else null
        }
    }

    /** Puts an aircraft from the emergencies list on the map, selects it and moves there. */
    fun openEmergency(row: PlaneRow) {
        airportSheet = null
        picker = emptyList()
        openRow(row)
    }

    /**
     * The open airport's board, asked again every minute. A 4xx or a body that is not a board means this backend
     * has none, or does not know the airport, so it stops and the sheet keeps its own inferred lists.
     */
    private suspend fun fetchBoard(icao: String): Long {
        if (!onSkytrace()) return Long.MAX_VALUE
        val url = boardUrl(baseUrl, icao) ?: return Long.MAX_VALUE
        val (code, body) = getText(url) ?: return BOARD_POLL_MS
        if (code >= 500) return BOARD_POLL_MS
        val parsed = if (code in 200..299) withContext(Dispatchers.Default) { parseBoard(body, icao) } else null
        if (airportSheet?.icao == icao) board = parsed
        return if (parsed == null) Long.MAX_VALUE else BOARD_POLL_MS
    }

    /**
     * Opens what a board row names. A landing nobody heard has no aircraft to open, on the ground or anywhere: its
     * row opens the flight, as the web app does. Any other row opens its aircraft. One that left hours ago is
     * nowhere near the map's view, so it is asked for by address, as a shared link is, and when nobody hears it
     * now the row's flight is opened in its place.
     */
    fun openBoardRow(tapped: BoardRow) {
        boardNote = null
        val hex = tapped.hex
        val leg = tapped.leg
        if (tapped.inferred && leg != null) {
            openReplay(leg, fromBoard = true)
            return
        }
        val plane = fleet.one(hex, System.currentTimeMillis())
        if (plane != null) {
            airportSheet = null
            focusAircraft(hex, if (isOnGround(plane.altFt, plane.gsKt)) 11.0 else 7.0)
            return
        }
        val from = airportSheet?.icao
        viewModelScope.launch {
            val body = fetchFeed(hexesUrl(baseUrl, listOf(hex)))?.second
            val row = body?.rows?.firstOrNull { it.hex == hex }
            if (airportSheet?.icao != from) return@launch
            if (row == null) {
                // A row has its flight only while the backend holds it. The lookup still names the one that came down here unheard.
                val flight = body?.landed?.firstOrNull { it.hex == hex }?.flightId?.takeIf { flightUrl(baseUrl, it) != null }
                when {
                    leg != null -> openReplay(leg, fromBoard = true)
                    flight != null -> openFlight(flight, hex, "", fromBoard = true, null)
                    else -> boardNote = "That aircraft is not being heard right now."
                }
                return@launch
            }
            airportSheet = null
            openRow(row)
        }
    }

    /**
     * Fetches [leg]'s track, draws it and opens its replay, paused at the start. The camera moves to show the
     * whole flight. On an older backend, or for a flight whose track is gone, the row that was tapped says so, or
     * the board when the row was one of an airport's ([fromBoard]). An airport sheet is drawn in place of the
     * replay, so it closes once there is a replay to show.
     */
    fun openReplay(leg: FlightLeg, fromBoard: Boolean = false) = openFlight(leg.id, leg.hex, leg.source, fromBoard, null)

    /**
     * [openReplay] for a flight known by its [id] alone, as a link names it. [source] is what the list the flight
     * was tapped in said of where it is from. [orElse] runs in place of the note when there is no track to show.
     */
    private fun openFlight(id: String, hex: String, source: String, fromBoard: Boolean, orElse: (suspend () -> Unit)?) {
        val url = flightUrl(baseUrl, id) ?: return
        if (replayLoading == id) return
        replayLoading = id
        replayNote = null
        viewModelScope.launch {
            val reply = getText(url)
            if (replayLoading != id) return@launch
            replayLoading = null
            val track = reply?.takeIf { it.first in 200..299 }?.let { withContext(Dispatchers.Default) { parseLegTrack(it.second) } }
            val start = track?.let { playbackFor(it.points) }
            if (track == null || start == null) {
                val why = if (reply == null) "Couldn't load that flight. Try again." else "That flight's track is not available."
                when {
                    orElse != null -> orElse()
                    fromBoard -> boardNote = why
                    else -> replayNote = ReplayNote(id, why)
                }
                return@launch
            }
            airportSheet = null
            picker = emptyList()
            followHex = null
            replay = replayOf(track, source, fleet.one(hex, System.currentTimeMillis())?.silhouette ?: silhouetteFor(track.leg.type, ""))
            // From the past it goes on from the moment the map stands at.
            playback = if (past.active) start.copy(positionMs = past.tMs.coerceIn(start.startMs, start.endMs)) else start
            jumpToFit(track.points.map { it.lat to it.lon }, box, boxZoom)?.let { jump(it) }
        }
    }

    /** Back to the live aircraft and its own trail. */
    fun closeReplay() {
        replay = null
        playback = null
        replayLoading = null
    }

    fun replayToggle() {
        playback = playback?.toggle()
    }

    fun replaySeek(fraction: Float) {
        playback = playback?.seek(fraction)
    }

    fun replayFaster() {
        playback = playback?.faster()
    }

    /** [realMs] of real time passed while the replay sheet was on screen. */
    fun replayAdvance(realMs: Long) {
        val now = playback ?: return
        val next = now.advance(realMs)
        if (next != now) playback = next
    }

    /** Where the replayed aircraft is right now, for the sheet and the map. */
    fun replayFrame(): PlaybackFrame? {
        val open = replay ?: return null
        return frameAt(open.points, playback?.positionMs ?: return null)
    }

    /** The merge runs on Default. The main thread only copies the map and swaps the result in. */
    private suspend fun acceptFresh(rows: List<PlaneRow>, now: Long) {
        val t0 = android.os.SystemClock.elapsedRealtime()
        val base = fleet.snapshot()
        val rested = fleet.restingSnapshot()
        // The selected aircraft stays too: after a jump to it, the reply for the place the camera left can land first.
        val keep = favouriteAircraft.value + listOfNotNull(selected)
        val t1 = android.os.SystemClock.elapsedRealtime()
        val next = withContext(Dispatchers.Default) { merge(base, rows, now, keep, rested) }
        val t2 = android.os.SystemClock.elapsedRealtime()
        fleet.install(next.live, next.resting)
        val t3 = android.os.SystemClock.elapsedRealtime()
        Log.i("skytrace-perf", "accept rows=${rows.size} mainMs=${(t1 - t0) + (t3 - t2)} bgMs=${t2 - t1}")
    }

    /**
     * The header's counts between frames, and where no map draws any: the aircraft in the last view, or all of them
     * before there is one.
     */
    private fun recount(now: Long) {
        if (past.active) return
        count = fleet.freshCount(now)
        val view = box
        val held = setOfNotNull(selected, followHex)
        val all = if (view == null) fleet.visible(now) else fleet.visible(now, view.south, view.north, view.west, view.east, selected ?: followHex)
        val counted = countedGround().takeIf { view != null && (boxZoom ?: GROUND_ZOOM) < GROUND_ZOOM }
        shown = countShown(planesForFrame(all, typeChips.value, typeFocus, held, favouriteAircraft.value), view, counted, airportGrid)
        updating = replyIsLate(lastAnswerMs, now)
    }

    private fun logCount(rows: Int, stale: Boolean) {
        Log.i(COUNT_TAG, "total=$count rows=$rows stale=$stale")
    }

    private fun nearOpening(lat: Double, lon: Double, zoom: Double): Boolean {
        val target = opening.value
        return abs(target.lat - lat) < 1e-3 && abs(target.lon - lon) < 1e-3 && abs(target.zoom - zoom) < 0.02
    }

    private fun markStale(label: String, now: Long) {
        source = staleSource(label, fleet.tracked(now))
        recount(now)
        refreshDetail(now)
    }

    private fun refreshDetail(now: Long) {
        val hex = selected ?: return
        val plane = fleet.one(hex, now)
        if (plane == null) {
            selected = null
            detail = null
        } else {
            detail = toDetail(plane)
        }
    }

    private fun trackRoute(plane: VisiblePlane, onGround: Boolean) {
        val callsign = plane.callsign.trim()
        if (callsign != routeCallsign) {
            routeCallsign = callsign
            routeResult = null
            routeLookedUp = callsign.isEmpty()
            showRoute(plane, onGround)
            if (callsign.isEmpty()) return
            viewModelScope.launch {
                val found = withContext(Dispatchers.IO) { RouteSource.lookup(http, baseUrl, callsign) }
                if (routeCallsign != callsign) return@launch
                routeResult = found
                routeLookedUp = true
                showRoute(plane, onGround)
            }
            return
        }
        showRoute(plane, onGround)
    }

    /** The schedule's route, or the airports the backend saw this flight use where the two differ. See [flightRoute]. */
    private fun showRoute(plane: VisiblePlane, onGround: Boolean) {
        route = if (airports.isEmpty() || routePending) {
            null
        } else {
            flightRoute(routeResult, legFor(plane, onGround), airportsByIcao, plane, onGround, System.currentTimeMillis())
        }
    }

    /** The selected flight's airports, scheduled or observed, drawn only when every stop is in the airport list. */
    private fun selectedRoute(): List<List<Pair<Double, Double>>> {
        if (selected == null || airports.isEmpty()) return emptyList()
        val codes = route?.stops
        if (codes == null || codes.size < 2) return emptyList()
        if (codes == routeLineKey) return routeLineCache
        val stops = ArrayList<Pair<Double, Double>>(codes.size)
        for (code in codes) {
            val airport = airportsByIcao[code] ?: return emptyList()
            stops.add(airport.lat to airport.lon)
        }
        routeLineKey = codes
        routeLineCache = routeLine(stops)
        return routeLineCache
    }

    /** Favourites are written every [FAVOURITE_SIGHTING_EVERY_MS], and at once when they go quiet. */
    private suspend fun recordFavourites(now: Long, force: Set<String> = emptySet()) {
        val seen = lastSeen.value
        val due = favouriteAircraft.value.mapNotNull { hex ->
            // An estimated position is not a sighting: the one written when it was last heard stands.
            val plane = fleet.one(hex, now)?.takeIf { it.estimate == null } ?: return@mapNotNull null
            val at = fleet.fixAt(hex) ?: now
            val sighting = Sighting(hex, plane.callsign, plane.lat, plane.lon, plane.altFt, isOnGround(plane.altFt, plane.gsKt), at, null)
            sighting.takeIf { hex in force || shouldRecord(seen[hex], sighting, FAVOURITE_SIGHTING_EVERY_MS) }
        }
        if (due.isEmpty()) return
        val listed = withContext(Dispatchers.IO) {
            due.map { s -> s.callsign.takeIf { it.isNotBlank() }?.let { RouteSource.lookup(http, baseUrl, it) } }
        }
        val withDest = due.zip(listed) { s, found -> s.copy(dest = found?.let { sightingDest(it, s.hex) }) }
        getApplication<Application>().skyStore.edit { prefs ->
            withDest.forEach { prefs[sightingKey(it.hex)] = encodeSighting(it) }
        }
    }

    /**
     * Where a favourite's published route says it is going, for its last sighting. Only a route of one leg names
     * a destination, and for the open aircraft only one that fits what the backend saw of its flight: a flight
     * that left from somewhere else is not going where the schedule says. See [publishedLeg].
     */
    private fun sightingDest(found: RouteResult, hex: String): String? {
        val leg = flights?.takeIf { flightsHex == hex }?.firstOrNull()?.takeIf { it.status == LegStatus.AIRBORNE }
        return publishedLeg(found.airports, leg?.origin?.icao, null)?.takeIf { it.size == 2 }?.last()
    }

    fun lastSeenText(s: Sighting, now: Long): String =
        lastSeenLine(s, nearestAirport(airports, s.lat, s.lon), s.dest?.let { airportsByIcao[it] }, now)

    fun showLastSeen(s: Sighting) {
        closeDetail()
        jump(CameraJump(s.lat, s.lon, 11.0))
    }

    /** Moves the camera, and asks for the destination's aircraft at once instead of after the flight. */
    private fun jump(to: CameraJump) {
        if (locate is LocateState.Centred) locate = LocateState.Idle
        area.jumpTo(viewForJump(box, boxZoom, to))
        moves.trySend(to)
    }

    /** The camera stopped. A view that has moved somewhere new is fetched once it stays still [SETTLE_MS]. */
    fun cameraIdle(view: ViewBox, targetLat: Double, targetLon: Double) {
        area.cameraIdle(view)
        val fix = myFix
        if (locate is LocateState.Centred && (fix == null || !nearCentre(view, targetLat, targetLon, fix.lat, fix.lon))) {
            locate = LocateState.Idle
        }
    }

    fun cameraMoving(byUser: Boolean) {
        area.cameraMoving(byUser)
        if (byUser && locate is LocateState.Centred) locate = LocateState.Idle
    }

    /**
     * Finds the phone once and centres the map on it. The position only becomes the camera's target, so the
     * next area request is centred near it, as for any other view. Call with location permission granted.
     */
    fun locateMe() {
        if (locateJob?.isActive == true) return
        locateNoteJob?.cancel()
        locate = LocateState.Finding
        locateJob = viewModelScope.launch {
            when (val outcome = locator.locate()) {
                is LocateOutcome.Found -> {
                    val fix = outcome.fix
                    myFix = fix
                    jump(CameraJump(fix.lat, fix.lon, locateZoom(boxZoom)))
                    val minutes = ((SystemClock.elapsedRealtime() - fix.atElapsedMs) / 60_000L).toInt()
                    locate = LocateState.Centred(minutes)
                    if (minutes >= 2) {
                        // Not a child of this job, so a new tap is not blocked while the note shows.
                        locateNoteJob = viewModelScope.launch {
                            delay(LOCATE_NOTE_MS)
                            if (locate is LocateState.Centred) locate = LocateState.Centred()
                        }
                    }
                }
                LocateOutcome.NotAllowed -> showLocateNote(LocateState.NotAllowed)
                LocateOutcome.Off -> showLocateNote(LocateState.Off)
                LocateOutcome.NoFix -> showLocateNote(LocateState.NoFix)
            }
        }
    }

    /** The permission dialog was declined, or Android no longer shows it. Said once per tap. */
    fun locationRefused() = showLocateNote(LocateState.NotAllowed)

    private fun showLocateNote(state: LocateState) {
        locate = state
        locateNoteJob?.cancel()
        locateNoteJob = viewModelScope.launch {
            delay(LOCATE_NOTE_MS)
            if (locate == state) locate = LocateState.Idle
        }
    }

    /** Nothing asks for the phone's position while the app is in the background. */
    private fun stopLocating() {
        locateJob?.cancel()
        if (locate == LocateState.Finding) locate = LocateState.Idle
    }

    /** Asks for the aircraft in view now, unless the server asked to wait or is failing. */
    fun refresh() = area.refresh()

    /**
     * Favourites are one batched hex lookup, on a shorter period than the area feed.
     * A hex the feed no longer returns is parked at its last fix.
     *
     * The open aircraft rides along every [SELECTED_LOOKUP_MS] while the area replies do not vouch for it: they
     * stopped listing it, or it rests where the app last heard it on the ground. Its sheet is then the backend's
     * word. Without this a flight that took off while the app was away read "Resting" at its gate, under the
     * take-off time of the leg it was flying, until it was closed.
     */
    private suspend fun fetchFavourites(): Long {
        if (BuildConfig.DEBUG && SyntheticTraffic.planes > 0) return FAVOURITE_POLL_MS
        val ids = favouriteAircraft.value
        val asked = System.currentTimeMillis()
        val open = selected?.takeIf { it !in ids && asked - selectedLookupMs >= SELECTED_LOOKUP_MS && fleet.unconfirmed(it, asked) }
        if (ids.isEmpty() && open == null) return FAVOURITE_POLL_MS
        if (open != null) selectedLookupMs = asked
        val rows = ArrayList<PlaneRow>()
        for (chunk in (ids + listOfNotNull(open)).chunked(25)) {
            val fetched = fetchFeed(hexesUrl(baseUrl, chunk))
            val body = fetched?.second
            if (fetched == null || fetched.first !in 200..299 || body == null) {
                favAttempt += 1
                return nextPollDelay(false, favAttempt, 0L).coerceAtLeast(FAVOURITE_POLL_MS)
            }
            // The backend lists apart the ones it no longer hears and places by reckoning.
            rows.addAll(body.rows + body.estimated)
        }
        favAttempt = 0
        val now = System.currentTimeMillis()
        val heard = rows.map { it.hex }.toSet()
        // The open aircraft is taken only from an estimate or a fix new enough to draw. An older one leaves it as it is.
        val parked = fleet.upsert(rows.filter { it.hex != open || it.estimate != null || now - it.fixAtMs < DROP_MS }, now, ids - heard)
        if (open != null && open == selected) refreshDetail(now)
        recordFavourites(now, parked)
        return FAVOURITE_POLL_MS
    }

    private suspend fun fetchFeed(url: String): Pair<Int, FeedBody?>? = withContext(Dispatchers.IO) {
        try {
            val request = Request.Builder().url(url).header("Accept", "application/json").header("User-Agent", USER_AGENT).build()
            http.newCall(request).execute().use { response ->
                response.code to parseFeed(response.body?.string().orEmpty())
            }
        } catch (_: Exception) {
            null
        }
    }

    /** A Skytrace backend's search over every aircraft it holds. Null on any failure, such as a backend without it. */
    private suspend fun fetchSearch(query: String): SearchReply? = withContext(Dispatchers.IO) {
        try {
            val request = Request.Builder().url(searchUrl(baseUrl, query)).header("Accept", "application/json").header("User-Agent", USER_AGENT).build()
            http.newCall(request).execute().use { response ->
                if (response.isSuccessful) parseSearch(response.body?.string().orEmpty()) else null
            }
        } catch (_: Exception) {
            null
        }
    }

    /**
     * A type name such as 737 filters the map. Anything else is one search by the backend over every aircraft it
     * holds, which also reads a flight number such as FR1234. When that search fails, the matches are the aircraft
     * the phone already holds, across callsign, registration, hex, type code, and aircraft names.
     */
    suspend fun searchAircraft(query: String) {
        val needle = query.trim()
        if (needle.isEmpty()) {
            aircraftHits = emptyList()
            clearTypeFocus()
            return
        }
        val match = typeMatch(needle)
        focusType(match)
        if (past.active) {
            // Only the aircraft of the moment: the backend's search knows where they are now.
            aircraftHits = searchPlanes(past.planes(), needle).map { plane ->
                val facts = listOf(plane.typeCode, plane.reg, "at ${pastClock(past.tMs)}, ${pastDay(past.tMs)}")
                AircraftHit.Live(plane.hex, plane.callsign.ifBlank { plane.hex.uppercase(Locale.US) }, facts.filter { it.isNotBlank() }.joinToString(" · "))
            }
            return
        }
        if (match == null && onSkytrace() && backendSearchable(needle)) {
            val reply = fetchSearch(needle)
            if (reply != null) {
                val now = System.currentTimeMillis()
                val sightings = lastSeen.value.values
                    .filter { sightingScore(it, needle) > 0 }
                    .sortedByDescending { sightingScore(it, needle) }
                val hits = searchHits(needle, reply, searchPlanes(fleet.visible(now), needle), sightings, now) { lat, lon ->
                    nearestAirport(airports, lat, lon)
                }
                aircraftHits = hits
                // An address the search does not find may be an aircraft that landed unheard: its last flight says so.
                val leg = hexForLastFlight(needle, reply)?.takeIf { hits.none { it is AircraftHit.Live } }?.let { lastFlight(it) }
                if (leg != null) aircraftHits = listOf(lastFlightHit(leg, System.currentTimeMillis())) + hits.filterNot { it is AircraftHit.NotFound }
                return
            }
        }
        val spaceless = needle.replace(" ", "")
        val kind = if (match == null) lookupKind(spaceless) else null
        val now = System.currentTimeMillis()
        val planes = searchPlanes(fleet.visible(now), needle)
        val seenHex = planes.map { it.hex }.toSet()
        val history = lastSeen.value.values
            .filter { it.hex !in seenHex && sightingScore(it, needle) > 0 }
            .sortedByDescending { sightingScore(it, needle) }
        val hits = ArrayList<AircraftHit>(8)
        for (plane in planes) {
            if (hits.size >= 8) break
            val title = plane.callsign.ifBlank { plane.hex.uppercase(Locale.US) }
            hits.add(AircraftHit.Live(plane.hex, title, describeHit(plane)))
        }
        for (sighting in history) {
            if (hits.size >= 8) break
            hits.add(AircraftHit.LastSeen(sighting))
        }
        aircraftHits = if (hits.isEmpty() && (kind != null || match != null)) {
            listOf(AircraftHit.Unknown(needle))
        } else {
            hits
        }
    }

    private fun toDetail(plane: VisiblePlane): PlaneDetail {
        trackRoute(plane, isOnGround(plane.altFt, plane.gsKt))
        val heading = ((plane.trackDeg % 360.0) + 360.0) % 360.0
        return PlaneDetail(
            hex = plane.hex,
            title = plane.callsign.ifBlank { plane.hex.uppercase(Locale.US) },
            type = plane.typeCode.ifBlank { "—" },
            reg = plane.reg.ifBlank { "—" },
            altitude = "${numbers.format(plane.altFt.roundToInt())} ft",
            onGround = isOnGround(plane.altFt, plane.gsKt),
            speed = "${numbers.format(plane.gsKt.roundToInt())} kt",
            heading = "%03d°".format(Locale.US, heading.roundToInt() % 360),
            seen = if (plane.estimate != null) {
                estimatedLabel(plane.estimate.lastHeardMs, System.currentTimeMillis())
            } else if (plane.resting) {
                restingLine(plane.parkedSinceMs, fleet.fixAt(plane.hex), System.currentTimeMillis(), place = plane.place)
            } else {
                fleet.freshness(plane.hex, System.currentTimeMillis())?.let { seenLabel(it) }.orEmpty()
            },
            resting = plane.resting,
            estimated = plane.estimate != null,
            estimateNote = plane.estimate?.let { estimatedNote(it) },
            vertical = if (plane.resting || plane.estimate != null || isOnGround(plane.altFt, plane.gsKt)) null else verticalRateLabel(plane.vertRateFpm),
            squawk = if (plane.estimate != null) null else squawkLabel(plane.squawk),
            emergency = if (plane.estimate != null) null else emergencyBanner(plane.squawk, plane.emergency),
            lat = plane.lat,
            lon = plane.lon,
        )
    }

    private val numbers = java.text.NumberFormat.getIntegerInstance(Locale.US)
}

private fun formatCamera(jump: CameraJump): String {
    return String.format(Locale.US, "%.5f,%.5f,%.2f", jump.lat, jump.lon, jump.zoom)
}

private fun parseCamera(raw: String?): CameraJump? {
    val parts = raw?.split(',') ?: return null
    if (parts.size != 3) return null
    val lat = parts[0].toDoubleOrNull() ?: return null
    val lon = parts[1].toDoubleOrNull() ?: return null
    val zoom = parts[2].toDoubleOrNull() ?: return null
    if (lat !in -85.0..85.0 || lon !in -180.0..180.0 || zoom !in 0.5..18.0) return null
    return CameraJump(lat, lon, zoom)
}

/**
 * A type query replaces the chips. The open flight and a flight being followed stay on the map.
 * A favourite stays only when no type filter is on, or the Favourites choice is on, or it matches the type.
 */
internal fun planesForFrame(
    inView: List<VisiblePlane>,
    chips: Set<TypeChip>,
    focus: TypeMatch?,
    held: Set<String>,
    favourites: Set<String>,
): List<VisiblePlane> = when {
    focus != null -> inView.filter { it.hex in held || planeMatchesType(it, focus) }
    chips.isEmpty() -> inView
    else -> inView.filter {
        it.hex in held || keepsPlane(chips, it.silhouette, it.hex in favourites, isGrounded(it))
    }
}

private fun padView(view: ViewBox): ViewBox {
    val latSpan = (view.north - view.south).coerceAtLeast(0.01)
    val crosses = view.west > view.east
    val lonSpan = if (crosses) 360.0 - view.west + view.east else view.east - view.west
    val latM = max(0.3, latSpan * 0.15)
    val lonM = max(0.3, lonSpan.coerceAtLeast(0.01) * 0.15)
    val south = (view.south - latM).coerceAtLeast(-85.0)
    val north = (view.north + latM).coerceAtMost(85.0)
    if (lonSpan + lonM * 2 >= 360.0) return ViewBox(south, north, -180.0, 180.0)
    return ViewBox(south, north, wrapLon(view.west - lonM), wrapLon(view.east + lonM))
}

internal fun wrapLon(lon: Double): Double {
    var value = lon
    while (value > 180.0) value -= 360.0
    while (value < -180.0) value += 360.0
    return value
}

/**
 * Below [GROUND_ZOOM], an aircraft on the ground is hidden unless it is near an airport. Anything flying stays,
 * however low and slow. The On ground chip turns that hiding off, so aircraft waiting on the ground stay on the map.
 * Helicopters and aircraft that have stopped emitting stay visible: a helicopter is low and slow away from big airports,
 * and a resting fix is the place the flight shut down.
 * Below [PLANE_CULL_ZOOM], a crowded view keeps one plane per grid cell. Pinned planes and helicopters always stay.
 */
fun declutter(planes: List<VisiblePlane>, view: ViewBox, zoom: Double, pins: Set<String>, airports: AirportGrid, showGround: Boolean = false): List<VisiblePlane> =
    thinCrowd(hideStrayGround(planes, zoom, pins, airports, showGround), view, zoom, pins)

/** The first half of [declutter]: ground traffic away from any airport goes, below [GROUND_ZOOM]. */
fun hideStrayGround(planes: List<VisiblePlane>, zoom: Double, pins: Set<String>, airports: AirportGrid, showGround: Boolean = false): List<VisiblePlane> =
    if (zoom < GROUND_ZOOM && !showGround) {
        planes.filter { it.hex in pins || it.resting || isHelicopter(it.silhouette) || !isGrounded(it) || airports.near(it.lat, it.lon, AIRPORT_TRAFFIC_NM) }
    } else {
        planes
    }

/** The second half of [declutter]: one plane per grid cell in a crowded view below [PLANE_CULL_ZOOM]. */
fun thinCrowd(planes: List<VisiblePlane>, view: ViewBox, zoom: Double, pins: Set<String>): List<VisiblePlane> =
    if (zoom < PLANE_CULL_ZOOM && planes.size >= THIN_FROM_PLANES) thin(planes, view, pins) else planes

internal fun isHelicopter(kind: Silhouette): Boolean =
    kind == Silhouette.HELI_LIGHT || kind == Silhouette.HELI_MEDIUM || kind == Silhouette.HELI_HEAVY

internal fun describeHit(plane: VisiblePlane): String {
    val state = when {
        plane.estimate != null -> "estimated position"
        plane.resting -> "resting"
        isHelicopter(plane.silhouette) -> "helicopter"
        else -> "live"
    }
    val id = listOf(plane.typeCode, plane.reg).filter { it.isNotBlank() }.joinToString(" · ")
    return if (id.isEmpty()) state else "$id · $state"
}

private fun thin(planes: List<VisiblePlane>, view: ViewBox, pins: Set<String>): List<VisiblePlane> {
    val latSpan = (view.north - view.south).coerceAtLeast(0.5)
    val crosses = view.west > view.east
    val lonSpan = (if (crosses) 360.0 - view.west + view.east else view.east - view.west).coerceAtLeast(0.5)
    val latCell = latSpan / 12.0
    val lonCell = lonSpan / 24.0
    val cells = HashMap<Long, VisiblePlane>(288)
    val pinned = ArrayList<VisiblePlane>(4)
    for (plane in planes) {
        if (plane.hex in pins || isHelicopter(plane.silhouette)) {
            pinned.add(plane)
            continue
        }
        val row = floor((plane.lat - view.south) / latCell).toLong()
        val lon0 = if (crosses && plane.lon < view.west) plane.lon + 360.0 else plane.lon
        val col = floor((lon0 - view.west) / lonCell).toLong()
        val key = (row shl 32) xor (col and 0xffffffffL)
        val prev = cells[key]
        if (prev == null || plane.hex < prev.hex) cells[key] = plane
    }
    val out = ArrayList<VisiblePlane>(cells.size + pinned.size)
    out.addAll(cells.values)
    out.addAll(pinned)
    return out
}

/**
 * Parked planes closer than [GROUND_SPREAD_DP] on screen are fanned out on a small ring around their centre,
 * so aircraft on one stand show as separate icons. Further out than [PARKED_EXPAND_ZOOM] they stay on the real
 * position, where [collapseParked] thins them or gathers them into a marker.
 * No icon is drawn further from where the aircraft stands than [GROUND_SPREAD_DP] on screen or
 * [GROUND_SPREAD_MAX_M] on the ground, whichever is less: a ring for a whole terminal would be wide enough to put
 * aircraft on the far side of a runway, or in the bay beside it. Where that bound is small against the icons, as
 * it is until the map is zoomed well into the airport, the icons overlap and a tap lists them.
 */
fun spreadGround(planes: List<VisiblePlane>, zoom: Double): List<VisiblePlane> {
    if (zoom < PARKED_EXPAND_ZOOM) return planes
    val parked = planes.filter { isParked(it) }.sortedBy { it.hex }
    if (parked.size < 2) return planes
    val gapM = GROUND_SPREAD_DP * 40_075_016.686 * cos(Math.toRadians(parked[0].lat)) / (512.0 * 2.0.pow(zoom))
    val groups = ArrayList<MutableList<VisiblePlane>>()
    for (plane in parked) {
        val group = groups.firstOrNull { metres(it[0], plane) < gapM }
        if (group == null) groups += mutableListOf(plane) else group += plane
    }
    val moved = HashMap<String, VisiblePlane>()
    for (group in groups) {
        if (group.size < 2) continue
        val lat = group.sumOf { it.lat } / group.size
        val lon = group.sumOf { it.lon } / group.size
        val radiusM = gapM / (2 * sin(PI / group.size))
        group.forEachIndexed { i, plane ->
            val angle = 2 * PI * i / group.size
            val dLat = radiusM * cos(angle) / 111_320.0
            val dLon = radiusM * sin(angle) / (111_320.0 * cos(Math.toRadians(lat)).coerceAtLeast(0.2))
            moved[plane.hex] = towards(plane, lat + dLat, lon + dLon, minOf(gapM, GROUND_SPREAD_MAX_M))
        }
    }
    return if (moved.isEmpty()) planes else planes.map { moved[it.hex] ?: it }
}

/** [plane] drawn at [lat], [lon], or as far that way as [maxM] metres from where it is. */
private fun towards(plane: VisiblePlane, lat: Double, lon: Double, maxM: Double): VisiblePlane {
    val there = plane.copy(lat = lat, lon = lon)
    val far = metres(plane, there)
    if (far <= maxM) return there
    val part = maxM / far
    return plane.copy(lat = plane.lat + (lat - plane.lat) * part, lon = plane.lon + (lon - plane.lon) * part)
}

private fun metres(a: VisiblePlane, b: VisiblePlane): Double {
    val dy = (a.lat - b.lat) * 111_320.0
    val dx = (a.lon - b.lon) * 111_320.0 * cos(Math.toRadians(a.lat))
    return hypot(dx, dy)
}

internal fun distanceNm(lat1: Double, lon1: Double, lat2: Double, lon2: Double): Double {
    val p1 = Math.toRadians(lat1)
    val p2 = Math.toRadians(lat2)
    val dp = p2 - p1
    val dl = Math.toRadians(lon2 - lon1)
    val a = kotlin.math.sin(dp / 2) * kotlin.math.sin(dp / 2) + kotlin.math.cos(p1) * kotlin.math.cos(p2) * kotlin.math.sin(dl / 2) * kotlin.math.sin(dl / 2)
    return 2 * 3440.065 * kotlin.math.atan2(kotlin.math.sqrt(a), kotlin.math.sqrt(1 - a))
}

internal fun bearing(lat1: Double, lon1: Double, lat2: Double, lon2: Double): Double {
    val p1 = Math.toRadians(lat1)
    val p2 = Math.toRadians(lat2)
    val dl = Math.toRadians(lon2 - lon1)
    val y = kotlin.math.sin(dl) * kotlin.math.cos(p2)
    val x = kotlin.math.cos(p1) * kotlin.math.sin(p2) - kotlin.math.sin(p1) * kotlin.math.cos(p2) * kotlin.math.cos(dl)
    return (Math.toDegrees(kotlin.math.atan2(y, x)) + 360.0) % 360.0
}

private fun angleGap(a: Double, b: Double): Double {
    val d = abs(((a - b) % 360.0 + 540.0) % 360.0 - 180.0)
    return d
}

/**
 * What the live positions [near] an [airport] suggest, where the backend has no board for it. On its ground: slow
 * or low within 4 nm. Arriving or departing: in the air within 40 nm and below 14,000 ft, heading to or from it.
 */
fun classifyTraffic(airport: Airport, near: List<VisiblePlane>): AirportTraffic {
    val numbers = java.text.NumberFormat.getIntegerInstance(Locale.US)
    val departures = ArrayList<TrafficRow>()
    val arrivals = ArrayList<TrafficRow>()
    val ground = ArrayList<TrafficRow>()
    for (plane in near) {
        // An estimated aircraft is at cruise somewhere the backend reckons, and no traffic of any field.
        if (plane.estimate != null) continue
        val nm = distanceNm(airport.lat, airport.lon, plane.lat, plane.lon)
        val row = TrafficRow(
            plane.hex,
            plane.callsign.ifBlank { plane.hex.uppercase(Locale.US) },
            plane.typeCode.ifBlank { "—" },
            if (isOnGround(plane.altFt, plane.gsKt)) "On ground" else "${numbers.format(plane.altFt.roundToInt())} ft",
            nm.roundToInt(),
        )
        if (nm < 4.0 && (plane.altFt < 300 || plane.gsKt < 60)) {
            ground += row
            continue
        }
        // On the ground and not here: it stands at another field, LaGuardia seen from JFK, and is none of this one's traffic.
        if (isOnGround(plane.altFt, plane.gsKt)) continue
        if (nm > 40.0 || plane.altFt > 14_000) continue
        val toField = bearing(plane.lat, plane.lon, airport.lat, airport.lon)
        if (angleGap(plane.trackDeg, toField) < 50.0) arrivals += row
        else if (angleGap(plane.trackDeg, (toField + 180.0) % 360.0) < 50.0) departures += row
    }
    return AirportTraffic(
        departures.sortedBy { it.distanceNm },
        arrivals.sortedBy { it.distanceNm },
        ground.sortedBy { it.distanceNm },
    )
}


fun isOnGround(altFt: Double, gsKt: Double): Boolean = altFt < 50 || (altFt < 300 && gsKt < 50)

/** An aircraft standing still reports a knot or two of noise; taxiing starts well above this. */
const val PARKED_MAX_KT = 3.0

/**
 * On the ground: the backend holds it parked, the feed says so, or it stopped emitting there. Without any of those,
 * what [isOnGround] makes of its height and speed.
 */
fun isGrounded(plane: VisiblePlane): Boolean =
    plane.resting || plane.parkedSinceMs > 0L || plane.ground || isOnGround(plane.altFt, plane.gsKt)

/**
 * Standing at an airport, as opposed to taxiing, rolling or flying low over it. The backend's parked state and a
 * resting fix settle it. Otherwise the feed's ground flag with next to no speed, and where the feed gives no flag,
 * a height under 50 ft with next to no speed. An aircraft on short final or just off the runway is low but fast,
 * so it is never parked.
 */
fun isParked(plane: VisiblePlane): Boolean = when {
    plane.resting || plane.parkedSinceMs > 0L -> true
    plane.gsKt >= PARKED_MAX_KT -> false
    else -> plane.ground || plane.altFt < 50
}

/**
 * The feeds the backend reads, for the line under the map. The app reads none itself. Credit only what is on
 * screen: none for synthetic traffic or before any data.
 */
fun feedCredit(source: String): String? =
    if (source.removeSuffix(" · stale") == SOURCE_NAME) "adsb.fi · adsb.lol · FlyItalyADSB · OpenSky" else null

/** The same feeds with their licences, for the credits sheet. */
const val FEED_LICENCES =
    "ADS-B: adsb.fi open data (https://adsb.fi) · © adsb.lol contributors (ODbL 1.0, https://adsb.lol) · " +
        "FlyItalyADSB (CC BY-SA 4.0), flyitalyadsb.com · The OpenSky Network (https://opensky-network.org): " +
        "Schäfer, Strohmeier, Lenders, Martinovic and Wilhelm, “Bringing Up OpenSky: A Large-scale ADS-B Sensor " +
        "Network for Research”, IPSN 2014 · Earlier flights: adsb.lol globe_history (ODbL 1.0), not heard by Skytrace"

/** A link the credits sheet opens: a feed's own site, or the licence its data is under. */
data class CreditLink(val label: String, val url: String)

/**
 * Where the backend's feeds and their licences are read. A licence's name alone is not a link to it, and ODbL and
 * CC BY-SA both ask for one. The app opens these in a browser; it asks none of them for data.
 */
val FEED_LINKS: List<CreditLink> = listOf(
    CreditLink("adsb.fi", "https://adsb.fi"),
    CreditLink("adsb.lol", "https://adsb.lol"),
    CreditLink("Open Database License (ODbL) 1.0", "https://opendatacommons.org/licenses/odbl/1-0/"),
    CreditLink("FlyItalyADSB", "https://flyitalyadsb.com"),
    CreditLink("CC BY-SA 4.0", "https://creativecommons.org/licenses/by-sa/4.0/"),
    CreditLink("The OpenSky Network", "https://opensky-network.org"),
    CreditLink("adsb.lol globe_history", "https://github.com/adsblol"),
)

data class MapInsets(val top: Int, val bottom: Int)
