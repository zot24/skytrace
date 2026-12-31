package com.zot24.skytrace

import android.content.Context
import android.graphics.RectF
import android.os.SystemClock
import android.util.Log
import android.view.Choreographer
import android.view.MotionEvent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.viewinterop.AndroidView
import org.maplibre.geojson.Point
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import org.maplibre.android.camera.CameraUpdateFactory
import org.maplibre.android.geometry.LatLng
import org.maplibre.android.geometry.LatLngBounds
import org.maplibre.android.maps.MapLibreMap
import org.maplibre.android.maps.MapView
import org.maplibre.android.maps.Style
import org.maplibre.android.style.expressions.Expression
import org.maplibre.android.style.layers.CircleLayer
import org.maplibre.android.style.layers.LineLayer
import org.maplibre.android.style.layers.Property
import org.maplibre.android.style.layers.PropertyFactory
import org.maplibre.android.style.layers.RasterLayer
import org.maplibre.android.style.layers.SymbolLayer
import org.maplibre.android.style.layers.TransitionOptions
import org.maplibre.android.style.sources.GeoJsonSource
import org.maplibre.android.style.sources.RasterSource
import org.maplibre.android.style.sources.TileSet
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.Request
import java.io.File
import java.util.Locale
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlin.math.pow

/** How long the map takes over a change of paint, its own default. */
private const val FADE_MS = 300L
private const val EMPTY = """{"type":"FeatureCollection","features":[]}"""
private const val FPS_TAG = "skytrace-fps"
private const val STYLE_TAG = "skytrace-style"

@Composable
fun SkyMap(
    vm: SkyViewModel,
    modifier: Modifier = Modifier,
    onFpsLine: ((String) -> Unit)? = null,
    onUserGesture: () -> Unit = {},
) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val mapView = remember { MapView(context).also { MapTouchRouter.view = it } }
    val holder = remember { MapHolder() }
    val onUserGestureState = rememberUpdatedState(onUserGesture)
    val geoExecutor = remember {
        Executors.newSingleThreadExecutor { runnable ->
            Thread(runnable, "skytrace-geo").apply { isDaemon = true }
        }
    }

    DisposableEffect(lifecycle, mapView) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_CREATE -> if (!holder.created) {
                    mapView.onCreate(null)
                    holder.created = true
                }
                Lifecycle.Event.ON_START -> mapView.onStart()
                Lifecycle.Event.ON_RESUME -> mapView.onResume()
                Lifecycle.Event.ON_PAUSE -> mapView.onPause()
                Lifecycle.Event.ON_STOP -> mapView.onStop()
                else -> Unit
            }
        }
        lifecycle.addObserver(observer)
        onDispose {
            holder.alive = false
            holder.frameListener?.let { mapView.removeOnDidFinishRenderingFrameListener(it) }
            holder.callback?.let { Choreographer.getInstance().removeFrameCallback(it) }
            geoExecutor.shutdownNow()
            vm.planeSymbols = null
            lifecycle.removeObserver(observer)
            mapView.onPause()
            mapView.onStop()
            if (MapTouchRouter.view === mapView) MapTouchRouter.view = null
            mapView.onDestroy()
        }
    }

    LaunchedEffect(mapView) {
        vm.opening.collect { jump ->
            holder.desired = jump
            holder.map?.let { applyOpening(it, holder) }
        }
    }

    val docs = remember { styleDocs(context.applicationContext) }
    LaunchedEffect(mapView) {
        vm.mapStyle.collectLatest { wanted -> showStyle(holder, vm, mapView, docs, wanted) }
    }

    LaunchedEffect(mapView) {
        // A move asked for before there is a map waits in the view model until this takes it.
        val map = holder.ready.await()
        vm.camera.collect { jump ->
            holder.followJump = true
            holder.jump = jump
            val to = CameraUpdateFactory.newLatLngZoom(LatLng(jump.lat, jump.lon), zoomFor(jump, mapView, vm.mapInsets))
            if (holder.appliedOpening) {
                holder.jumpEndsAtMs = SystemClock.elapsedRealtime() + JUMP_MS
                map.animateCamera(to, JUMP_MS.toInt())
            } else {
                // The app was opened on a link: the map opens there, not on the last view with a flight across to it.
                holder.jumpEndsAtMs = SystemClock.elapsedRealtime()
                holder.appliedOpening = true
                map.moveCamera(to)
            }
        }
    }

    LaunchedEffect(mapView) {
        snapshotFlow { vm.mapInsets }.collect { insets ->
            val map = holder.map ?: return@collect
            padTo(map, insets)
            // Setting the padding stops a camera move in flight. Picking a search result closes the
            // dropdown and opens a sheet, which both change the padding, so the jump is started again.
            val jump = holder.jump ?: return@collect
            val left = holder.jumpEndsAtMs - SystemClock.elapsedRealtime()
            if (left < -JUMP_SETTLE_MS) {
                holder.jump = null
                return@collect
            }
            // A sheet that has grown leaves a track less room, so its zoom is worked out again.
            map.animateCamera(
                CameraUpdateFactory.newLatLngZoom(LatLng(jump.lat, jump.lon), zoomFor(jump, mapView, insets)),
                left.coerceAtLeast(JUMP_MIN_MS).toInt(),
            )
        }
    }

    LaunchedEffect(mapView) {
        snapshotFlow { vm.myFix }.collect { fix -> holder.style?.let { showMe(it, fix) } }
    }

    LaunchedEffect(mapView) {
        snapshotFlow { vm.radarFrame }.collect { frame -> holder.style?.let { showRadar(it, holder, frame) } }
    }

    LaunchedEffect(mapView) {
        snapshotFlow { vm.selected to vm.detailExpanded }.collect { (hex, _) ->
            val map = holder.map
            // A replay has moved the camera to its own track, which the live aircraft may be far from.
            if (hex != null && map != null && vm.followHex == null && vm.replay == null) fitPlaneAndTrail(map, vm, hex, 48 * context.resources.displayMetrics.density)
        }
    }

    AndroidView(
        modifier = modifier,
        factory = {
            mapView.isFocusableInTouchMode = true
            mapView.setOnTouchListener { _, event ->
                if (event.actionMasked == android.view.MotionEvent.ACTION_DOWN) MapTouchRouter.mapSawDown = true
                val action = event.actionMasked
                if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_UP) {
                    holder.touchX = event.x
                    holder.touchY = event.y
                    holder.touchAtMs = SystemClock.elapsedRealtime()
                    holder.jump = null
                }
                false
            }
            warmIcons(mapView.context)
            mapView.getMapAsync { map ->
                SatellitePrefetch.setUpCache(mapView.context)
                holder.map = map
                holder.ready.complete(map)
                padTo(map, vm.mapInsets)
                map.addOnCameraMoveStartedListener { reason ->
                    vm.cameraMoving(byUser = reason == MapLibreMap.OnCameraMoveStartedListener.REASON_API_GESTURE)
                    if (reason == MapLibreMap.OnCameraMoveStartedListener.REASON_API_GESTURE) {
                        holder.userMoved = true
                        vm.stopFollow()
                        onUserGestureState.value.invoke()
                    }
                }
                map.addOnCameraIdleListener {
                    if (BuildConfig.DEBUG) {
                        val c = map.cameraPosition
                        Log.i("skytrace-cam", "idle zoom=%.2f bearing=%.1f tilt=%.1f".format(java.util.Locale.US, c.zoom, c.bearing, c.tilt))
                    }
                    if (!holder.appliedOpening) return@addOnCameraIdleListener
                    if (holder.loadedStyle == MapStyle.SATELLITE) SatellitePrefetch.maybePrefetch(mapView.context, map)
                    val target = map.cameraPosition.target ?: return@addOnCameraIdleListener
                    val bounds = map.projection.visibleRegion.latLngBounds
                    vm.cameraIdle(
                        ViewBox(bounds.latitudeSouth, bounds.latitudeNorth, bounds.longitudeWest, bounds.longitudeEast),
                        target.latitude,
                        target.longitude,
                    )
                    vm.rememberView(
                        target.latitude,
                        target.longitude,
                        map.cameraPosition.zoom,
                        holder.userMoved || holder.followJump,
                    )
                }
                // The map-level "finished rendering" event only fires when the map goes idle. The plane layer is
                // re-pushed every frame, so the map rarely goes idle and the cover used to wait for its timeout.
                // Each rendered frame reports whether every needed tile was drawn, so clear the cover on the first
                // fully drawn frame of the new style instead.
                mapView.addOnDidFinishRenderingFrameListener { fully, _, _ ->
                    // Not before the aircraft are on it: the still goes to show the new style with them.
                    if (!fully || holder.style == null || !holder.gate.holdsAircraft) return@addOnDidFinishRenderingFrameListener
                    uncover(holder, vm, holder.loadedStyle, "fully rendered")
                }
                if (BuildConfig.DEBUG) {
                    val frameListener = MapView.OnDidFinishRenderingFrameListener { _, _, _ ->
                        noteRenderedFrame(mapView, holder, onFpsLine)
                    }
                    holder.frameListener = frameListener
                    mapView.addOnDidFinishRenderingFrameListener(frameListener)
                }
                map.uiSettings.isLogoEnabled = false
                map.uiSettings.isAttributionEnabled = false
                val planeJson = StringBuilder(64 * 1024)
                val nameJson = StringBuilder(4 * 1024)
                val trailJson = StringBuilder(4 * 1024)
                val routeJson = StringBuilder(4 * 1024)
                val gapJson = StringBuilder(1024)
                val parkedJson = StringBuilder(1024)
                val inferredJson = StringBuilder(256)
                val labelMetrics = LabelMetrics.forDensity(mapView.resources.displayMetrics.density)
                holder.onStyleReady = {
                    if (holder.loadedStyle == MapStyle.SATELLITE) SatellitePrefetch.maybePrefetch(mapView.context, map)
                    if (holder.callback == null) {
                    val callback = object : Choreographer.FrameCallback {
                        override fun doFrame(frameTimeNanos: Long) {
                            if (!holder.alive) return
                            val clock = SystemClock.elapsedRealtime()
                            val zoom = map.cameraPosition.zoom
                            val interval = if (zoom < PLANE_CULL_ZOOM) LOW_ZOOM_PUSH_MS else HIGH_ZOOM_PUSH_MS
                            // Never on the first style: the aircraft do not wait for its tiles. See [StyleGate].
                            if (holder.pushBusy || holder.gate.holdsAircraft || clock - holder.lastPushMs < interval) {
                                Choreographer.getInstance().postFrameCallback(this)
                                return
                            }
                            holder.lastPushMs = clock
                            val bounds = map.projection.visibleRegion.latLngBounds
                            val view = ViewBox(
                                bounds.latitudeSouth,
                                bounds.latitudeNorth,
                                bounds.longitudeWest,
                                bounds.longitudeEast,
                            )
                            val style = holder.style
                            if (style == null) {
                                Choreographer.getInstance().postFrameCallback(this)
                                return
                            }
                            // The map knows a symbol again by its place. An aircraft of a playback is too far on at every
                            // push for that, so it would fade in anew each time and hardly be seen.
                            if (holder.fades == vm.past.active) {
                                holder.fades = !vm.past.active
                                style.transition = TransitionOptions(FADE_MS, 0L, holder.fades)
                            }
                            if (!holder.airportsSent && vm.airports.isNotEmpty()) {
                                style.getSourceAs<GeoJsonSource>("airports")?.setGeoJson(airportsJson(vm.airports))
                                style.getSourceAs<GeoJsonSource>(AIRPORT_NAMES)?.setGeoJson(airportsJson(vm.airports.filter { it.kind == "L" }))
                                holder.airportsSent = true
                            }
                            val follow = vm.followHex
                            if (follow != null && clock - holder.lastFollowMs >= 1_000L) {
                                holder.lastFollowMs = clock
                                vm.fleet.one(follow, System.currentTimeMillis())?.let { plane ->
                                    map.easeCamera(CameraUpdateFactory.newLatLng(LatLng(plane.lat, plane.lon)), 900)
                                }
                            }
                            val picture = vm.prepareFrame(System.currentTimeMillis(), view, zoom)
                            val selected = vm.marked
                            val favourites = vm.favouriteAircraft.value
                            val held = HashSet<String>(2)
                            selected?.let { held += it }
                            vm.followHex?.let { held += it }
                            // The replayed aircraft is pinned like the open one, so no type filter hides it.
                            if (vm.replay != null) held += GHOST_HEX
                            val pins = HashSet<String>(favourites.size + held.size)
                            pins.addAll(favourites)
                            pins.addAll(held)
                            // Chip and type-search changes have to rebuild the source even when nothing has moved.
                            val baseSignature = trailSignature(picture.trails) * 31 +
                                routeSignature(picture.route) +
                                routeSignature(picture.gaps) * 17 +
                                picture.trackStamp +
                                pins.hashCode() +
                                vm.typeChips.value.hashCode() +
                                (vm.typeFocusLabel?.hashCode() ?: 0) +
                                picture.parked.hashCode() * 13 +
                                picture.inferred.hashCode() * 7
                            projectPlanes(map, picture.planes, holder)
                            val labels = if (zoom >= LABEL_ZOOM && vm.labelsOn.value) {
                                placeLabels(labelSpots(picture.planes, holder.sx, holder.sy, selected, pins), labelMetrics)
                            } else {
                                emptySet()
                            }
                            // A label that comes or goes redraws the source even when no aircraft moved a pixel.
                            val signature = baseSignature * 31 + labels.hashCode()
                            if (holder.drawn.unchanged(picture.planes, holder.sx, holder.sy, selected, signature)) {
                                val maintained = SystemClock.elapsedRealtime()
                                if (maintained - holder.lastMaintainMs >= 1_000L) {
                                    holder.lastMaintainMs = maintained
                                    vm.maintainSelection(System.currentTimeMillis())
                                }
                                Choreographer.getInstance().postFrameCallback(this)
                                return
                            }
                            val screenX = holder.sx
                            val screenY = holder.sy
                            holder.pushBusy = true
                            try {
                                geoExecutor.execute {
                                    val built = try {
                                        appendPlaneJson(planeJson, picture.planes, selected, held, favourites)
                                        appendNameJson(nameJson, picture.planes, labels, zoom)
                                        val planeBody = planeJson.toString()
                                        appendTrailJson(trailJson, picture.trails)
                                        appendRouteJson(routeJson, picture.route)
                                        appendRouteJson(gapJson, picture.gaps)
                                        val parkedBody = if (picture.parked == holder.parkedSent) {
                                            null
                                        } else {
                                            appendParkedJson(parkedJson, picture.parked)
                                            parkedJson.toString()
                                        }
                                        val inferredBody = if (picture.inferred == holder.inferredSent) {
                                            null
                                        } else {
                                            appendInferredJson(inferredJson, picture.inferred)
                                            inferredJson.toString()
                                        }
                                        FrameJson(planeBody, nameJson.toString(), trailJson.toString(), routeJson.toString(), gapJson.toString(), parkedBody, inferredBody)
                                    } catch (error: Exception) {
                                        Log.e("skytrace-geo", "plane frame failed", error)
                                        null
                                    }
                                    val publish = Runnable {
                                        try {
                                            // A frame built for the style before this one is not this one's: the next is.
                                            if (holder.alive && built != null && holder.style === style) {
                                                // GeoJsonSource.setGeoJson requires the UI thread. The string was built on skytrace-geo.
                                                holder.planesSource?.setGeoJson(built.planes)
                                                holder.namesSource?.setGeoJson(built.names)
                                                if (!holder.gotAircraft && picture.planes.isNotEmpty()) {
                                                    holder.gotAircraft = true
                                                    Log.i(STYLE_TAG, "style=${holder.loadedStyle ?: "plain"} aircraftMs=${SystemClock.elapsedRealtime() - holder.styleStartedMs} count=${picture.planes.size}")
                                                }
                                                if (built.parked != null) {
                                                    holder.parkedSource?.setGeoJson(built.parked)
                                                    holder.parkedCountsSource?.setGeoJson(built.parked)
                                                    holder.parkedSent = picture.parked
                                                }
                                                if (built.inferred != null) {
                                                    holder.inferredSource?.setGeoJson(built.inferred)
                                                    holder.inferredCountsSource?.setGeoJson(built.inferred)
                                                    holder.inferredSent = picture.inferred
                                                }
                                                if (picture.trails.isNotEmpty() || !holder.trailClear) {
                                                    holder.trailSource?.setGeoJson(built.trail)
                                                    holder.trailClear = picture.trails.isEmpty()
                                                }
                                                if (picture.route.isNotEmpty() || !holder.routeClear) {
                                                    holder.routeSource?.setGeoJson(built.route)
                                                    holder.routeClear = picture.route.isEmpty()
                                                }
                                                if (picture.gaps.isNotEmpty() || !holder.gapClear) {
                                                    holder.gapSource?.setGeoJson(built.gaps)
                                                    holder.gapClear = picture.gaps.isEmpty()
                                                }
                                                holder.gate.aircraftPushed()
                                                holder.drawn.commit(picture.planes, screenX, screenY, selected, signature)
                                                holder.drawnPlanes = picture.planes.size
                                                holder.totalPlanes = picture.total
                                                holder.inViewPlanes = picture.inView
                                                holder.pinsInView = picture.pinsInView
                                                holder.pinsDrawn = picture.pinsDrawn
                                                val maintained = SystemClock.elapsedRealtime()
                                                if (maintained - holder.lastMaintainMs >= 1_000L) {
                                                    holder.lastMaintainMs = maintained
                                                    vm.maintainSelection(System.currentTimeMillis())
                                                }
                                            }
                                        } finally {
                                            holder.pushBusy = false
                                        }
                                    }
                                    if (!mapView.post(publish)) holder.pushBusy = false
                                }
                            } catch (_: RejectedExecutionException) {
                                holder.pushBusy = false
                            }
                            Choreographer.getInstance().postFrameCallback(this)
                        }
                    }
                    holder.callback = callback
                    Choreographer.getInstance().postFrameCallback(callback)
                    }
                }
                map.addOnMapClickListener { latLng ->
                    val half = HIT_HALF_DP * mapView.resources.displayMetrics.density
                    val age = SystemClock.elapsedRealtime() - holder.touchAtMs
                    val tapX: Float
                    val tapY: Float
                    if (holder.touchAtMs != 0L && age in 0L..500L) {
                        tapX = holder.touchX
                        tapY = holder.touchY
                    } else {
                        val screen = map.projection.toScreenLocation(latLng)
                        tapX = screen.x
                        tapY = screen.y
                    }
                    // queryRenderedFeatures divides by the map pixel ratio. The rect stays in view pixels.
                    val box = RectF(tapX - half, tapY - half, tapX + half, tapY + half)
                    val queried = ArrayList<PlaneHit>(4)
                    for (feature in map.queryRenderedFeatures(box, PLANE_LAYER_ID)) {
                        val hex = feature.getStringProperty("hex") ?: continue
                        if (hex.isEmpty()) continue
                        val point = feature.geometry() as? Point
                        val screen = if (point == null) {
                            null
                        } else {
                            map.projection.toScreenLocation(LatLng(point.latitude(), point.longitude()))
                        }
                        queried.add(PlaneHit(hex, screen?.x ?: tapX, screen?.y ?: tapY))
                    }
                    val rendered = ArrayList<PlaneHit>(holder.drawnPlanes)
                    holder.drawn.forEachGeo { hex, latitude, longitude ->
                        val screen = map.projection.toScreenLocation(LatLng(latitude, longitude))
                        rendered.add(PlaneHit(hex, screen.x, screen.y))
                    }
                    val hits = planesInHitBox(tapX, tapY, half, HIT_ON_ICON_DP * mapView.resources.displayMetrics.density, rendered, queried)
                    // An airport's dot and a parked marker's badge are targets too, and the nearest to the finger wins.
                    val marks = ArrayList<TapMark>(4)
                    for (feature in map.queryRenderedFeatures(box, "airports-large", "airports-medium")) {
                        val icao = feature.getStringProperty("icao")?.takeIf { it.isNotEmpty() } ?: continue
                        val at = feature.geometry() as? Point ?: continue
                        val screen = map.projection.toScreenLocation(LatLng(at.latitude(), at.longitude()))
                        marks.add(TapMark(screen.x, screen.y, icao, at.latitude(), at.longitude(), airport = true))
                    }
                    val badge = PARKED_BADGE_DP * mapView.resources.displayMetrics.density
                    for (feature in map.queryRenderedFeatures(box, PARKED_GROUPS_ID, PARKED_SINGLES_ID)) {
                        val at = feature.geometry() as? Point ?: continue
                        val screen = map.projection.toScreenLocation(LatLng(at.latitude(), at.longitude()))
                        // Several aircraft are a badge beside the place, one is a dot on it: see addParkedLayers.
                        val shift = if ((feature.getNumberProperty("n")?.toInt() ?: 1) > 1) badge else 0f
                        marks.add(TapMark(screen.x + shift, screen.y - shift, feature.getStringProperty("icao").orEmpty(), at.latitude(), at.longitude(), airport = false))
                    }
                    // The hollow marker of the aircraft taken to stand at an airport opens that airport, where they are listed.
                    for (feature in map.queryRenderedFeatures(box, INFERRED_LAYER_ID)) {
                        val icao = feature.getStringProperty("icao")?.takeIf { it.isNotEmpty() } ?: continue
                        val at = feature.geometry() as? Point ?: continue
                        val screen = map.projection.toScreenLocation(LatLng(at.latitude(), at.longitude()))
                        marks.add(TapMark(screen.x - badge, screen.y - badge, icao, at.latitude(), at.longitude(), airport = true))
                    }
                    when (val pick = pickTap(tapX, tapY, hits, marks)) {
                        is TapPick.Aircraft -> vm.onPlaneHit(pick.hexes, System.currentTimeMillis())
                        is TapPick.Mark -> {
                            val mark = pick.mark
                            if (mark.airport) vm.openAirport(mark.icao) else vm.openParked(mark.lat, mark.lon, mark.icao)
                        }
                        TapPick.Nothing -> Unit
                    }
                    onUserGestureState.value.invoke()
                    true
                }
            }
            mapView
        },
    )
}

private const val JUMP_MS = 1400L
/** The shortest restarted jump, so a late padding change still glides. */
private const val JUMP_MIN_MS = 400L
/** Layout keeps settling this long after a jump lands: the sheet grows as its weather loads. */
private const val JUMP_SETTLE_MS = 1500L

private fun padTo(map: MapLibreMap, insets: MapInsets) {
    map.moveCamera(CameraUpdateFactory.paddingTo(0.0, insets.top.toDouble(), 0.0, insets.bottom.toDouble()))
}

/** The zoom [jump] lands on with [insets] of the map covered. */
private fun zoomFor(jump: CameraJump, mapView: MapView, insets: MapInsets): Double =
    fitZoom(jump, mapView.width, mapView.height, insets, mapView.resources.displayMetrics.density)

/** Pans so the plane and its trail sit in the uncovered part of the map, zooming out only if they would not fit. */
private fun fitPlaneAndTrail(map: MapLibreMap, vm: SkyViewModel, hex: String, marginPx: Float) {
    val now = System.currentTimeMillis()
    val plane = vm.fleet.one(hex, now) ?: return
    val points = vm.fleet.trailSegments(hex, now).flatten().map { LatLng(it.lat, it.lon) } + LatLng(plane.lat, plane.lon)
    val bounds = LatLngBounds.Builder().includes(points + LatLng(plane.lat + 1e-4, plane.lon + 1e-4)).build()
    val m = marginPx.toInt()
    val insets = vm.mapInsets
    val fit = map.getCameraForLatLngBounds(bounds, intArrayOf(m, insets.top + m, m, insets.bottom + m)) ?: return
    val zoom = minOf(fit.zoom, map.cameraPosition.zoom)
    map.easeCamera(CameraUpdateFactory.newLatLngZoom(bounds.center, zoom), 700)
}

/** GeoJSON bodies built on skytrace-geo for one frame. */
private class FrameJson(val planes: String, val names: String, val trail: String, val route: String, val gaps: String, val parked: String?, val inferred: String?)

private class MapHolder {
    var map: MapLibreMap? = null
    /** [map], for what has to wait until there is one. */
    val ready = CompletableDeferred<MapLibreMap>()
    var style: Style? = null
    var planesSource: GeoJsonSource? = null
    var namesSource: GeoJsonSource? = null
    var trailSource: GeoJsonSource? = null
    var routeSource: GeoJsonSource? = null
    var gapSource: GeoJsonSource? = null
    var parkedSource: GeoJsonSource? = null
    var parkedCountsSource: GeoJsonSource? = null
    /** Whether symbols fade in and out, which each new style does. */
    var fades = true
    /** The markers last sent to [parkedSource], so an unchanged apron is not sent again. */
    var parkedSent: List<ParkedMarker>? = null
    var inferredSource: GeoJsonSource? = null
    var inferredCountsSource: GeoJsonSource? = null
    /** The airports last sent to [inferredSource]. */
    var inferredSent: List<InferredAirport>? = null
    /** The radar source and layer on the loaded style, named after their frame. Null when none is drawn. */
    var radarId: String? = null
    /** The base map on the screen. Null before the first, and while [plainStyle] stands in for it. */
    var loadedStyle: MapStyle? = null
    var onStyleReady: (() -> Unit)? = null
    var lastFollowMs: Long = 0L
    var styleStartedMs: Long = 0L
    val gate = StyleGate()
    /** The style on the map has been handed aircraft. */
    var gotAircraft: Boolean = false
    var inViewPlanes: Int = 0
    var pinsInView: Int = 0
    var pinsDrawn: Int = 0
    var callback: Choreographer.FrameCallback? = null
    var frameListener: MapView.OnDidFinishRenderingFrameListener? = null
    var created: Boolean = false
    var airportsSent: Boolean = false
    var drawnPlanes: Int = 0
    var totalPlanes: Int = 0
    var lastPushMs: Long = 0L
    var lastMaintainMs: Long = 0L
    var pushBusy: Boolean = false
    var alive: Boolean = true
    var appliedOpening: Boolean = false
    var userMoved: Boolean = false
    var followJump: Boolean = false
    /** The search jump still owed to the user, until it lands or they touch the map. */
    var jump: CameraJump? = null
    var jumpEndsAtMs: Long = 0L
    var trailClear: Boolean = true
    var routeClear: Boolean = true
    var gapClear: Boolean = true
    var desired: CameraJump = BUSY_OPENING
    var touchX: Float = 0f
    var touchY: Float = 0f
    var touchAtMs: Long = 0L
    val drawn = DrawnIndex()
    var latLon = DoubleArray(0)
    var xy = DoubleArray(0)
    var sx = FloatArray(0)
    var sy = FloatArray(0)
    val renderedFrames = AtomicInteger(0)
    val frameWindowStartMs = AtomicLong(0L)
}

/**
 * Puts [wanted] on the map. Its document may not have arrived: the first one is then stood in for by its plain
 * background, so the aircraft are on the map as soon as the backend answers, and on a switch the old style stays, with
 * its aircraft moving. Cancelled when another style is picked.
 */
private suspend fun showStyle(holder: MapHolder, vm: SkyViewModel, mapView: MapView, docs: StyleDocs, wanted: MapStyle) = coroutineScope {
    if (holder.loadedStyle == wanted) {
        vm.styleLoading = null
        return@coroutineScope
    }
    val saved = docs.saved(wanted)
    // Asked for while the map is still being made, so on a good connection it is here first.
    val fetched = if (saved == null) async { docs.fetched(wanted) } else null
    val map = holder.ready.await()
    if (fetched != null && !fetched.isCompleted) {
        vm.styleLoading = wanted
        if (holder.style == null) applyStyle(map, holder, vm, mapView, wanted, plainStyle(wanted), plain = true)
    }
    val document = saved ?: fetched!!.await()
    if (holder.loadedStyle != null) {
        // Keep a still of the old style on screen while the new one draws its tiles.
        val t0 = SystemClock.elapsedRealtime()
        val still = suspendCancellableCoroutine { next -> map.snapshot { if (next.isActive) next.resume(it) } }
        if (!holder.alive) return@coroutineScope
        vm.styleCover = still.asImageBitmap()
        vm.styleLoading = wanted
        Log.i(STYLE_TAG, "style=$wanted snapshotMs=${SystemClock.elapsedRealtime() - t0}")
    }
    applyStyle(map, holder, vm, mapView, wanted, document, plain = false)
    if (vm.styleCover == null) vm.styleLoading = null
    docs.refresh(wanted)
}

/** Hands [document] to the map and puts the app's own layers on it. [plain] when it only stands in for [wanted]. */
private fun applyStyle(map: MapLibreMap, holder: MapHolder, vm: SkyViewModel, mapView: MapView, wanted: MapStyle, document: String, plain: Boolean) {
    holder.style = null
    holder.loadedStyle = wanted.takeUnless { plain }
    holder.gotAircraft = false
    val started = SystemClock.elapsedRealtime()
    holder.styleStartedMs = started
    val covered = vm.styleCover != null
    holder.gate.begin(wanted, covered)
    if (covered) mapView.postDelayed({ if (holder.styleStartedMs == started) uncover(holder, vm, wanted, "cover timeout") }, StyleGate.COVER_MS)
    map.setStyle(Style.Builder().fromJson(document)) { style ->
        Log.i(STYLE_TAG, "style=${if (plain) "plain" else wanted} styleLoadedMs=${SystemClock.elapsedRealtime() - started}")
        if (holder.styleStartedMs != started || !holder.alive) return@setStyle
        if (wanted == MapStyle.TERRAIN && !plain) addTerrain(style)
        vm.planeSymbols = install(style, vm.airports, mapView.context)
        if (!plain) vm.styleShown = wanted
        holder.radarId = null
        showRadar(style, holder, vm.radarFrame)
        showMe(style, vm.myFix)
        holder.airportsSent = vm.airports.isNotEmpty()
        holder.planesSource = style.getSourceAs("planes")
        holder.namesSource = style.getSourceAs(PLANE_NAMES)
        holder.trailSource = style.getSourceAs("trail")
        holder.routeSource = style.getSourceAs("route")
        holder.gapSource = style.getSourceAs("trail-gap")
        holder.parkedSource = style.getSourceAs("parked")
        holder.parkedCountsSource = style.getSourceAs(PARKED_COUNTS)
        holder.parkedSent = null
        holder.inferredSource = style.getSourceAs("inferred")
        holder.inferredCountsSource = style.getSourceAs(INFERRED_COUNTS)
        holder.inferredSent = null
        holder.trailClear = false
        holder.routeClear = false
        holder.gapClear = false
        holder.fades = true
        holder.drawn.reset()
        // The aircraft are owed to the new style now, not a push interval from now.
        holder.lastPushMs = 0L
        holder.style = style
        if (!holder.appliedOpening) applyOpening(map, holder)
        holder.onStyleReady?.invoke()
    }
}

/** Takes the still of the old style away, once [style] has drawn its tiles or its time is up. */
private fun uncover(holder: MapHolder, vm: SkyViewModel, style: MapStyle?, why: String) {
    if (!holder.gate.lift(style)) return
    Log.i(STYLE_TAG, "style=$style $why ms=${SystemClock.elapsedRealtime() - holder.styleStartedMs}")
    vm.styleCover = null
    vm.styleLoading = null
}

private fun applyOpening(map: MapLibreMap, holder: MapHolder) {
    // A link's or a search's move says where to look: the last view is not put back over it.
    if (holder.userMoved || holder.followJump) return
    val jump = holder.desired
    map.moveCamera(CameraUpdateFactory.newLatLngZoom(LatLng(jump.lat, jump.lon), jump.zoom))
    holder.appliedOpening = true
}

/** The style documents of this phone. The hosts are the tile hosts the map itself asks. */
private fun styleDocs(app: Context): StyleDocs {
    val client = OkHttpClient.Builder().callTimeout(30, TimeUnit.SECONDS).build()
    return StyleDocs(File(app.filesDir, "styles"), { name -> app.assets.open(name).bufferedReader().use { it.readText() } }) { url ->
        withContext(Dispatchers.IO) {
            try {
                client.newCall(Request.Builder().url(url).header("Accept", "application/json").header("User-Agent", USER_AGENT).build()).execute().use { response ->
                    if (response.isSuccessful) response.body?.string() else null
                }
            } catch (_: Exception) {
                null
            }
        }
    }
}

private fun noteRenderedFrame(
    mapView: MapView,
    holder: MapHolder,
    onFpsLine: ((String) -> Unit)?,
) {
    val now = SystemClock.elapsedRealtime()
    val start = holder.frameWindowStartMs.get()
    if (start == 0L) {
        holder.frameWindowStartMs.compareAndSet(0L, now)
        holder.renderedFrames.incrementAndGet()
        return
    }
    holder.renderedFrames.incrementAndGet()
    val elapsed = now - start
    if (elapsed < 1_000L) return
    if (!holder.frameWindowStartMs.compareAndSet(start, now)) return
    val counted = holder.renderedFrames.getAndSet(0)
    val fps = counted * 1000.0 / elapsed.toDouble()
    val drawn = holder.drawnPlanes
    val total = holder.totalPlanes
    val inView = holder.inViewPlanes
    val pins = "${holder.pinsDrawn}/${holder.pinsInView}"
    val zoom = holder.map?.cameraPosition?.zoom ?: 0.0
    mapView.post {
        if (!holder.alive) return@post
        val line = formatFpsLine(fps, drawn, total) + String.format(Locale.US, " inview=%d pins=%s z=%.1f", inView, pins, zoom)
        Log.i(FPS_TAG, line)
        onFpsLine?.invoke(line)
    }
}

private fun formatFpsLine(fps: Double, drawn: Int, total: Int): String {
    return String.format(Locale.US, "fps=%.1f drawn=%d total=%d", fps, drawn, total)
}

private fun projectPlanes(map: MapLibreMap, planes: List<VisiblePlane>, holder: MapHolder) {
    val count = planes.size
    val coords = count * 2
    if (holder.latLon.size != coords) {
        holder.latLon = DoubleArray(coords)
        holder.xy = DoubleArray(coords)
    }
    if (holder.sx.size != count) {
        holder.sx = FloatArray(count)
        holder.sy = FloatArray(count)
    }
    if (count == 0) return
    var cursor = 0
    for (plane in planes) {
        holder.latLon[cursor] = plane.lat
        holder.latLon[cursor + 1] = plane.lon
        cursor += 2
    }
    map.projection.toScreenLocations(holder.latLon, holder.xy)
    for (index in 0 until count) {
        holder.sx[index] = holder.xy[index * 2].toFloat()
        holder.sy[index] = holder.xy[index * 2 + 1].toFloat()
    }
}

/**
 * The names and counts drawn beside the airports, the aircraft and the markers, each apart from what it names. The map
 * shows nothing of a source's tile until the fonts of every text in it have arrived from the tile host, so an icon
 * that shares a source with a label is not drawn until then.
 */
private const val AIRPORT_NAMES = "airport-names"
private const val PLANE_NAMES = "plane-names"
private const val PARKED_COUNTS = "parked-counts"
private const val INFERRED_COUNTS = "inferred-counts"

private fun install(style: Style, airports: List<Airport>, context: Context): PlaneSymbols {
    for (kind in Silhouette.entries) {
        style.addImage(kind.name, iconCache.getOrPut(kind) { aircraftIcon(context, kind) }, true)
        style.addImage(HOLLOW_PREFIX + kind.name, outlineIcon(context, kind), false)
    }
    style.addSource(GeoJsonSource("airports", airportsJson(airports)))
    style.addSource(GeoJsonSource(AIRPORT_NAMES, airportsJson(airports.filter { it.kind == "L" })))
    style.addSource(GeoJsonSource("route", EMPTY))
    style.addSource(GeoJsonSource("trail-gap", EMPTY))
    style.addSource(GeoJsonSource("trail", EMPTY))
    style.addSource(GeoJsonSource("me", EMPTY))
    for (id in listOf("planes", PLANE_NAMES, "parked", PARKED_COUNTS, "inferred", INFERRED_COUNTS)) style.addSource(GeoJsonSource(id, EMPTY))

    val large = CircleLayer("airports-large", "airports").withFilter(
        Expression.eq(Expression.get("k"), Expression.literal("L")),
    ).withProperties(
        PropertyFactory.circleColor("#e4b15a"),
        PropertyFactory.circleOpacity(0.92f),
        PropertyFactory.circleStrokeWidth(1f),
        PropertyFactory.circleStrokeColor("rgba(0,0,0,0.5)"),
        PropertyFactory.circleRadius(
            Expression.interpolate(
                Expression.linear(),
                Expression.zoom(),
                Expression.stop(1.5, 1.7),
                Expression.stop(4, 3.2),
                Expression.stop(8, 5.5),
            ),
        ),
    )
    val medium = CircleLayer("airports-medium", "airports").withFilter(
        Expression.eq(Expression.get("k"), Expression.literal("M")),
    ).withProperties(
        PropertyFactory.circleColor("#8ea0b5"),
        PropertyFactory.circleOpacity(0.8f),
        PropertyFactory.circleStrokeWidth(0.6f),
        PropertyFactory.circleStrokeColor("rgba(0,0,0,0.45)"),
        PropertyFactory.circleRadius(
            Expression.interpolate(
                Expression.linear(),
                Expression.zoom(),
                Expression.stop(4, 1.6),
                Expression.stop(7, 3),
                Expression.stop(11, 4.5),
            ),
        ),
    )
    medium.minZoom = 4f
    val labels = SymbolLayer("airport-labels", AIRPORT_NAMES).withProperties(
        PropertyFactory.textField(
            Expression.switchCase(
                Expression.neq(Expression.get("iata"), Expression.literal("")),
                Expression.get("iata"),
                Expression.get("icao"),
            ),
        ),
        PropertyFactory.textSize(11f),
        PropertyFactory.textFont(arrayOf("Noto Sans Regular")),
        PropertyFactory.textOffset(arrayOf(0f, 0.7f)),
        PropertyFactory.textAnchor(Property.TEXT_ANCHOR_TOP),
        PropertyFactory.textColor("#e7eef6"),
        PropertyFactory.textHaloColor("#0c1016"),
        PropertyFactory.textHaloWidth(1.2f),
        PropertyFactory.textAllowOverlap(false),
    )
    labels.minZoom = 6f

    fun line(id: String, color: Expression, opacity: Float, blur: Float, vararg stops: Expression.Stop): LineLayer {
        return LineLayer(id, "trail").withProperties(
            PropertyFactory.lineColor(color),
            PropertyFactory.lineOpacity(opacity),
            PropertyFactory.lineBlur(blur),
            PropertyFactory.lineCap(Property.LINE_CAP_ROUND),
            PropertyFactory.lineJoin(Property.LINE_JOIN_ROUND),
            PropertyFactory.lineWidth(
                Expression.interpolate(Expression.linear(), Expression.zoom(), *stops),
            ),
        )
    }

    val planes = SymbolLayer(PLANE_LAYER_ID, "planes").withProperties(
        PropertyFactory.iconImage(Expression.get("icon")),
        PropertyFactory.iconRotate(Expression.get("hdg")),
        PropertyFactory.iconRotationAlignment(Property.ICON_ROTATION_ALIGNMENT_MAP),
        PropertyFactory.iconPitchAlignment(Property.ICON_PITCH_ALIGNMENT_MAP),
        PropertyFactory.iconAllowOverlap(true),
        PropertyFactory.iconIgnorePlacement(true),
        // Where icons overlap, the higher key is on top: the selected aircraft, then those in the air, then those
        // taxiing, then the parked. Without it the one lower on the screen won, so an apron could cover a departure.
        PropertyFactory.symbolSortKey(
            Expression.switchCase(
                Expression.eq(Expression.get("sel"), true), Expression.literal(3f),
                Expression.eq(Expression.get("pk"), true), Expression.literal(0f),
                Expression.eq(Expression.get("gnd"), true), Expression.literal(1f),
                Expression.literal(2f),
            ),
        ),
        PropertyFactory.iconOpacity(Expression.get("op")),
        PropertyFactory.iconColor(
            Expression.switchCase(
                Expression.eq(Expression.get("sel"), true),
                Expression.color(SELECTED_AMBER),
                // A parked aircraft is part of the airport, not of the traffic: muted, and smaller below.
                Expression.eq(Expression.get("pk"), true),
                Expression.color(PARKED_GREY),
                altitudeColor(),
            ),
        ),
        PropertyFactory.iconHaloColor("rgba(4,6,10,0.9)"),
        PropertyFactory.iconHaloWidth(1.6f),
        PropertyFactory.iconSize(
            Expression.interpolate(
                Expression.linear(),
                Expression.zoom(),
                scaledStop(1.0, 0.22),
                scaledStop(2.0, 0.36),
                scaledStop(6.0, 0.58),
                scaledStop(GROUND_ZOOM, 0.78, taxi = TAXI_ICON_SCALE),
                scaledStop(PARKED_EXPAND_ZOOM, 1.0),
            ),
        ),
    )
    val routeLine = LineLayer("route-line", "route").withProperties(
        PropertyFactory.lineColor(Expression.color(0xFFE4B15A.toInt())),
        PropertyFactory.lineOpacity(0.9f),
        PropertyFactory.lineCap(Property.LINE_CAP_BUTT),
        PropertyFactory.lineJoin(Property.LINE_JOIN_ROUND),
        PropertyFactory.lineDasharray(arrayOf(1.4f, 1.1f)),
        PropertyFactory.lineWidth(
            Expression.interpolate(
                Expression.linear(),
                Expression.zoom(),
                Expression.stop(1, 1.2),
                Expression.stop(6, 1.8),
                Expression.stop(11, 2.6),
            ),
        ),
    )
    // Where the backend heard nothing for over 10 minutes: thin and dashed, under the solid trail.
    val trailGap = LineLayer("trail-gap", "trail-gap").withProperties(
        PropertyFactory.lineColor(Expression.color(0xFFB8C4D2.toInt())),
        PropertyFactory.lineOpacity(0.8f),
        PropertyFactory.lineCap(Property.LINE_CAP_BUTT),
        PropertyFactory.lineJoin(Property.LINE_JOIN_ROUND),
        PropertyFactory.lineDasharray(arrayOf(1.2f, 1.6f)),
        PropertyFactory.lineWidth(
            Expression.interpolate(
                Expression.linear(),
                Expression.zoom(),
                Expression.stop(1, 1.0),
                Expression.stop(6, 1.4),
                Expression.stop(11, 2.0),
            ),
        ),
    )
    style.addLayer(large)
    style.addLayer(medium)
    style.addLayer(labels)
    style.addLayer(routeLine)
    style.addLayer(trailGap)
    style.addLayer(line("trail-glow", altitudeColor(), 0.35f, 1.5f, Expression.stop(1, 10), Expression.stop(6, 14), Expression.stop(10, 18), Expression.stop(14, 24)))
    style.addLayer(line("trail-casing", Expression.color(0xFF1A1004.toInt()), 0.95f, 0f, Expression.stop(1, 6), Expression.stop(6, 8), Expression.stop(10, 11), Expression.stop(14, 15)))
    style.addLayer(line("trail-core", altitudeColor(), 1f, 0f, Expression.stop(1, 3), Expression.stop(6, 4), Expression.stop(10, 5.5), Expression.stop(14, 7.5)))
    val groundLabels = SymbolLayer("ground-labels", PLANE_NAMES).withFilter(Expression.eq(Expression.get("gnd"), true)).withProperties(
        PropertyFactory.textField(Expression.get("cs")),
        PropertyFactory.textFont(arrayOf("Noto Sans Regular")),
        PropertyFactory.textSize(10f),
        PropertyFactory.textColor("#E8ECF2"),
        PropertyFactory.textHaloColor("rgba(4,6,10,0.9)"),
        PropertyFactory.textHaloWidth(1.4f),
        PropertyFactory.textAnchor(Property.TEXT_ANCHOR_TOP),
        PropertyFactory.textOffset(arrayOf(0f, 1.2f)),
        PropertyFactory.textAllowOverlap(false),
        PropertyFactory.textOptional(true),
    )
    groundLabels.minZoom = GROUND_ZOOM.toFloat()
    // Airborne callsigns. [placeLabels] picks which, so the selected aircraft and favourites win a crowded spot and no
    // label lands on another aircraft; the map's own collision check stays on behind it.
    val airLabels = SymbolLayer("air-labels", PLANE_NAMES).withFilter(Expression.neq(Expression.get("gnd"), true)).withProperties(
        PropertyFactory.textField(Expression.get("cs")),
        PropertyFactory.textFont(arrayOf("Noto Sans Regular")),
        PropertyFactory.textSize(10f),
        PropertyFactory.textColor("#E8ECF2"),
        PropertyFactory.textHaloColor("rgba(4,6,10,0.9)"),
        PropertyFactory.textHaloWidth(1.4f),
        PropertyFactory.textAnchor(Property.TEXT_ANCHOR_TOP),
        PropertyFactory.textOffset(arrayOf(0f, 1.2f)),
        PropertyFactory.textAllowOverlap(false),
        PropertyFactory.textOptional(true),
    )
    airLabels.minZoom = LABEL_ZOOM.toFloat()
    // The phone's position under the aircraft: a blue dot in a white ring, in a halo as wide as the fix is uncertain.
    style.addLayer(
        CircleLayer(ME_HALO_ID, "me").withProperties(
            PropertyFactory.circleColor(ME_BLUE),
            PropertyFactory.circleOpacity(0.14f),
            PropertyFactory.circleStrokeColor(ME_BLUE),
            PropertyFactory.circleStrokeOpacity(0.45f),
            PropertyFactory.circleStrokeWidth(1f),
            PropertyFactory.circlePitchAlignment(Property.CIRCLE_PITCH_ALIGNMENT_MAP),
        ),
    )
    style.addLayer(
        CircleLayer("me-dot", "me").withProperties(
            PropertyFactory.circleColor(ME_BLUE),
            PropertyFactory.circleRadius(6f),
            PropertyFactory.circleStrokeColor("#FFFFFF"),
            PropertyFactory.circleStrokeWidth(2f),
        ),
    )
    addParkedLayers(style)
    addInferredLayers(style)
    style.addLayer(planes)
    style.addLayer(groundLabels)
    style.addLayer(airLabels)
    return PlaneSymbols(planes)
}

/**
 * Draws [frame] as a raster layer, or clears it. It goes under the labels the base map ends with, so the names of
 * towns and roads stay readable through rain, and so under the airports, trails and aircraft, which are all added
 * after the base map. A base map without labels, the satellite one, has it just under the airports.
 * Each frame gets its own source, since a source's tiles cannot be changed in place.
 */
private fun showRadar(style: Style, holder: MapHolder, frame: RadarFrame?) {
    val wanted = frame?.let { "radar-${it.timeS}" }
    if (wanted == holder.radarId) return
    holder.radarId?.let { old ->
        style.removeLayer(old)
        style.removeSource(old)
    }
    holder.radarId = null
    if (frame == null || wanted == null) return
    val tiles = TileSet("2.2.0", frame.tiles)
    tiles.minZoom = 0f
    tiles.maxZoom = RADAR_MAX_ZOOM.toFloat()
    style.addSource(RasterSource(wanted, tiles, 256))
    // The tiles carry their own transparency, see [radarInk]. Stretched from zoom 7, they are smoothed, not blocks.
    val layer = RasterLayer(wanted, wanted).withProperties(PropertyFactory.rasterResampling(Property.RASTER_RESAMPLING_LINEAR))
    val under = radarGoesUnder(style.layers.map { it.id to (it is SymbolLayer) })
    if (under != null) style.addLayerBelow(layer, under) else style.addLayer(layer)
    holder.radarId = wanted
}

/**
 * The layer the radar is put under: the lowest of the labels the base map ends with, or the app's first layer
 * where the base map ends with none. A label lower down, with roads or buildings drawn over it, does not count:
 * under that one the radar would be under the buildings too. [layers] are a style's layers from the bottom up,
 * each with whether it is a symbol layer. Null when the app's layers are not in the style.
 */
internal fun radarGoesUnder(layers: List<Pair<String, Boolean>>): String? {
    var at = layers.indexOfFirst { it.first == FIRST_OWN_LAYER }
    if (at < 0) return null
    while (at > 0 && layers[at - 1].second) at--
    return layers[at].first
}

/** The first layer [install] puts on a base map. */
internal const val FIRST_OWN_LAYER = "airports-large"

private const val ME_HALO_ID = "me-halo"
private const val ME_BLUE = "#4C8DF6"

/** Draws [fix] on [style], or clears it. The halo's radius follows the zoom, so it covers the same ground. */
private fun showMe(style: Style, fix: DeviceFix?) {
    val source = style.getSourceAs<GeoJsonSource>("me") ?: return
    if (fix == null) {
        source.setGeoJson(EMPTY)
        return
    }
    source.setGeoJson(
        "{\"type\":\"FeatureCollection\",\"features\":[{\"type\":\"Feature\",\"properties\":{}," +
            "\"geometry\":{\"type\":\"Point\",\"coordinates\":[${fix.lon},${fix.lat}]}}]}",
    )
    val r0 = haloRadiusAtZoom0(fix.accuracyM, fix.lat)
    style.getLayerAs<CircleLayer>(ME_HALO_ID)?.setProperties(
        PropertyFactory.circleRadius(
            Expression.interpolate(
                Expression.exponential(2),
                Expression.zoom(),
                Expression.stop(0, r0),
                Expression.stop(22, r0 * 2.0.pow(22)),
            ),
        ),
    )
}

class PlaneSymbols(private val layer: SymbolLayer) {
    fun setPlaneFilter(filter: Expression?) {
        layer.setFilter(filter ?: Expression.literal(true))
    }
}

private fun iconScaleExpression(): Expression {
    val stops = mutableListOf<Expression.Stop>()
    for (kind in Silhouette.entries) {
        val scale = iconScale(kind)
        if (scale != 1.0) {
            stops += Expression.stop(kind.name, scale)
        }
    }
    return Expression.match(Expression.get("icon"), Expression.literal(1.0), *stops.toTypedArray())
}

/** Green near the ground, through cyan and blue, to violet at cruise. Planes and trails share it. */
private fun altitudeColor(): Expression = Expression.interpolate(
    Expression.linear(),
    Expression.get("alt"),
    Expression.stop(0, Expression.color(0xFF7CF29A.toInt())),
    Expression.stop(10_000, Expression.color(0xFF35D6F0.toInt())),
    Expression.stop(25_000, Expression.color(0xFF6FA8FF.toInt())),
    Expression.stop(40_000, Expression.color(0xFFD08CFF.toInt())),
)

private const val SELECTED_AMBER = 0xFFFFB020.toInt()
private const val PARKED_GREY = 0xFF7F9A8B.toInt()
/** A parked icon against a flying one of the same type. */
private const val PARKED_ICON_SCALE = 0.7
const val PARKED_GROUPS_ID = "parked-groups"
const val PARKED_SINGLES_ID = "parked-singles"

/**
 * The markers of [collapseParked], under the aircraft. One parked aircraft is a dim dot where it stands. Several are
 * a small dark badge with their count, set up and to the right so it sits beside the airport's own dot and not on it.
 * Both are quieter than any aircraft icon.
 */
private fun addParkedLayers(style: Style) {
    val several = Expression.gt(Expression.get("n"), Expression.literal(1))
    style.addLayer(
        CircleLayer(PARKED_SINGLES_ID, "parked").withFilter(Expression.not(several)).withProperties(
            PropertyFactory.circleColor(PARKED_GREY),
            PropertyFactory.circleOpacity(0.7f),
            PropertyFactory.circleRadius(2.2f),
            PropertyFactory.circleStrokeWidth(0.6f),
            PropertyFactory.circleStrokeColor("rgba(4,6,10,0.8)"),
        ),
    )
    val badge = arrayOf(PARKED_BADGE_DP, -PARKED_BADGE_DP)
    style.addLayer(
        CircleLayer(PARKED_GROUPS_ID, "parked").withFilter(several).withProperties(
            PropertyFactory.circleColor("#0E141B"),
            PropertyFactory.circleOpacity(0.9f),
            PropertyFactory.circleStrokeColor(PARKED_GREY),
            PropertyFactory.circleStrokeOpacity(0.8f),
            PropertyFactory.circleStrokeWidth(1f),
            PropertyFactory.circleTranslate(badge),
            PropertyFactory.circleRadius(
                Expression.step(
                    Expression.zoom(),
                    Expression.literal(3f),
                    Expression.stop(
                        PARKED_COUNT_ZOOM,
                        Expression.step(Expression.get("n"), Expression.literal(7f), Expression.stop(10, 8.5f), Expression.stop(100, 10.5f)),
                    ),
                ),
            ),
        ),
    )
    val counts = SymbolLayer("parked-counts", PARKED_COUNTS).withFilter(several).withProperties(
        PropertyFactory.textField(Expression.toString(Expression.get("n"))),
        PropertyFactory.textFont(arrayOf("Noto Sans Regular")),
        PropertyFactory.textSize(9.5f),
        PropertyFactory.textColor("#B4CCBE"),
        PropertyFactory.textTranslate(badge),
        PropertyFactory.textAllowOverlap(true),
        PropertyFactory.textIgnorePlacement(true),
    )
    counts.minZoom = PARKED_COUNT_ZOOM.toFloat()
    style.addLayer(counts)
}
const val INFERRED_LAYER_ID = "inferred-ground"
private const val INFERRED_GREY = 0xFFB4CCBE.toInt()

/**
 * The aircraft the backend takes to stand at an airport without anyone hearing them on its ground: one hollow
 * outline per airport, up and to the left of its dot, where the parked badge is up and to the right. The outline is
 * of the one last heard, a helicopter's for a helicopter, and several carry their count. Nothing here is a measured
 * position, so it is never an aircraft icon and never filled.
 */
private fun addInferredLayers(style: Style) {
    val offset = arrayOf(-PARKED_BADGE_DP, -PARKED_BADGE_DP)
    val layer = SymbolLayer(INFERRED_LAYER_ID, "inferred").withProperties(
        PropertyFactory.iconImage(Expression.get("kind")),
        PropertyFactory.iconSize(0.36f),
        PropertyFactory.iconOpacity(0.9f),
        PropertyFactory.iconTranslate(offset),
        PropertyFactory.iconAllowOverlap(true),
        PropertyFactory.iconIgnorePlacement(true),
    )
    val several = Expression.gt(Expression.get("n"), Expression.literal(1))
    val counts = SymbolLayer("inferred-counts", INFERRED_COUNTS).withFilter(several).withProperties(
        PropertyFactory.textField(Expression.toString(Expression.get("n"))),
        PropertyFactory.textFont(arrayOf("Noto Sans Regular")),
        PropertyFactory.textSize(9f),
        PropertyFactory.textColor(Expression.color(INFERRED_GREY)),
        PropertyFactory.textHaloColor("rgba(4,6,10,0.9)"),
        PropertyFactory.textHaloWidth(1f),
        PropertyFactory.textTranslate(arrayOf(-PARKED_BADGE_DP * 2.1f, -PARKED_BADGE_DP * 1.9f)),
        PropertyFactory.textAllowOverlap(true),
        PropertyFactory.textIgnorePlacement(true),
    )
    for (part in listOf(layer, counts)) {
        part.minZoom = PARKED_COUNT_ZOOM.toFloat()
        style.addLayer(part)
    }
}

private val outlineCache = java.util.concurrent.ConcurrentHashMap<Silhouette, android.graphics.Bitmap>()

/** The hollow icon of [kind], for an aircraft that is not measured where it is drawn. */
fun outlineIcon(context: Context, kind: Silhouette): android.graphics.Bitmap =
    outlineCache.getOrPut(kind) { aircraftOutline(context.applicationContext, kind, INFERRED_GREY) }

private val iconCache = java.util.concurrent.ConcurrentHashMap<Silhouette, android.graphics.Bitmap>()

/** Builds the icon SDFs off the main thread, so the first style load only has to add them. */
private fun warmIcons(context: Context) {
    val app = context.applicationContext
    Thread({
        for (kind in Silhouette.entries) {
            iconCache.getOrPut(kind) { aircraftIcon(app, kind) }
            outlineIcon(app, kind)
        }
    }, "skytrace-icons").start()
}

/** The icon size at [zoom]: [size], by the type's own scale, less for a parked aircraft and by [taxi] for a taxiing one. */
private fun scaledStop(zoom: Double, size: Double, taxi: Double = 1.0): Expression.Stop {
    val parked = Expression.switchCase(
        Expression.all(Expression.eq(Expression.get("pk"), true), Expression.neq(Expression.get("sel"), true)),
        Expression.literal(PARKED_ICON_SCALE),
        Expression.literal(1.0),
    )
    val taxiing = Expression.switchCase(
        Expression.all(Expression.eq(Expression.get("gnd"), true), Expression.neq(Expression.get("pk"), true), Expression.neq(Expression.get("sel"), true)),
        Expression.literal(taxi),
        Expression.literal(1.0),
    )
    return Expression.stop(zoom, Expression.product(Expression.literal(size), iconScaleExpression(), parked, taxiing))
}

private fun airportsJson(airports: List<Airport>): String {
    val sb = StringBuilder(airports.size * 96)
    sb.append("{\"type\":\"FeatureCollection\",\"features\":[")
    airports.forEachIndexed { index, airport ->
        if (index > 0) sb.append(',')
        sb.append("{\"type\":\"Feature\",\"properties\":{\"k\":\"")
        sb.append(airport.kind)
        sb.append("\",\"iata\":\"")
        sb.append(jsonEscape(airport.iata))
        sb.append("\",\"icao\":\"")
        sb.append(jsonEscape(airport.icao))
        sb.append("\"},\"geometry\":{\"type\":\"Point\",\"coordinates\":[")
        sb.append(airport.lon)
        sb.append(',')
        sb.append(airport.lat)
        sb.append("]}}")
    }
    sb.append("]}")
    return sb.toString()
}

private fun jsonEscape(value: String): String {
    return value.replace("\\", "\\\\").replace("\"", "\\\"")
}
