package com.zot24.skytrace

import android.Manifest
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.findRootCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import androidx.compose.ui.unit.sp
import androidx.lifecycle.viewmodel.compose.viewModel
import java.text.NumberFormat
import java.util.Locale
import kotlinx.coroutines.delay

private val Ink = Color(0xFF07090C)
private val Paper = Color(0xFFE8EEF6)
private val Muted = Color(0xFF93A1B3)
private val Gold = Color(0xFFE6B15A)
private val Panel = SheetPanel
private val Line = Color(0x1FFFFFFF)
private val Pill = RoundedCornerShape(14.dp)

/**
 * The whole screen. [map] draws what is under the header and the sheets: the live map in the app, and a plain
 * background in the screenshot tests, where MapLibre cannot run.
 */
@Composable
fun SkyScreen(
    vm: SkyViewModel = viewModel(),
    map: @Composable (modifier: Modifier, onFpsLine: ((String) -> Unit)?, onUserGesture: () -> Unit) -> Unit = { modifier, onFpsLine, onUserGesture ->
        SkyMap(vm, modifier, onFpsLine = onFpsLine, onUserGesture = onUserGesture)
    },
) {
    val favAircraft by vm.favouriteAircraft.collectAsState()
    val favAirports by vm.favouriteAirports.collectAsState()
    var query by remember { mutableStateOf("") }
    var focused by remember { mutableStateOf(false) }
    var resultsOpen by remember { mutableStateOf(false) }
    var about by remember { mutableStateOf(false) }
    var filterOpen by remember { mutableStateOf(false) }
    var layersOpen by remember { mutableStateOf(false) }
    /** The header's bottom edge in pixels with none of its lists open. */
    var headerRest by remember { mutableIntStateOf(0) }
    var emergenciesOpen by remember { mutableStateOf(false) }
    /** Choosing the moment a playback begins at. */
    var choosingPast by remember { mutableStateOf(false) }
    val inPast = vm.past.active
    var fpsLine by remember { mutableStateOf<String?>(null) }
    val hits = if (query.isBlank()) emptyList() else searchAirports(vm.airports, query)
    val showFavs = focused && query.isBlank()
    val searchOpen = focused || query.isNotBlank()
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    val hideResults = {
        keyboard?.hide()
        focusManager.clearFocus(force = true)
        resultsOpen = false
        filterOpen = false
    }
    val clearQuery = {
        hideResults()
        if (query.isNotEmpty()) query = ""
    }
    val goToAirport = { airport: Airport ->
        vm.focusAirport(airport)
        clearQuery()
    }
    // Any path that opens a sheet (search pick, favourite, widget link) closes the search dropdown first.
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(vm, lifecycle) { vm.poll(lifecycle) }
    LaunchedEffect(vm.airportSheet?.icao, vm.detail?.hex, inPast) {
        if (vm.airportSheet != null || vm.detail != null || inPast) hideResults()
        if (vm.airportSheet != null || vm.detail != null || inPast) choosingPast = false
    }
    LaunchedEffect(query, inPast) {
        if (query.isBlank()) {
            vm.aircraftHits = emptyList()
            vm.clearTypeFocus()
            return@LaunchedEffect
        }
        delay(250)
        vm.searchAircraft(query)
    }
    val chips by vm.typeChips.collectAsState()
    val mapStyle by vm.mapStyle.collectAsState()
    val labelsOn by vm.labelsOn.collectAsState()
    val radarOn by vm.radarOn.collectAsState()
    val showOverlay = BuildConfig.DEBUG && SyntheticTraffic.overlay
    val listOpen = resultsOpen || (focused && query.isBlank())
    // Who declares an emergency now is nothing of the past.
    val emergencies = if (inPast) emptyList() else vm.emergencies
    val emergencyList = emergenciesOpen && emergencies.isNotEmpty()
    BackHandler(enabled = about || emergencyList || layersOpen || filterOpen || searchOpen || vm.detail != null || vm.picker.isNotEmpty() || vm.airportSheet != null || vm.replay != null || choosingPast || inPast) {
        when {
            about -> about = false
            emergencyList -> emergenciesOpen = false
            layersOpen -> layersOpen = false
            filterOpen -> filterOpen = false
            listOpen -> clearQuery()
            choosingPast -> choosingPast = false
            vm.picker.isNotEmpty() -> vm.closePicker()
            vm.airportSheet != null -> vm.closeAirport()
            vm.replay != null -> vm.closeReplay()
            vm.detail != null -> if (vm.detailHidden) vm.closeDetail() else vm.hideDetail()
            inPast && query.isBlank() -> if (vm.past.hex != null) vm.past.pick(null) else vm.leavePast()
            else -> clearQuery()
        }
    }

    Box(Modifier.fillMaxSize().background(Ink)) {
        map(Modifier.fillMaxSize(), if (showOverlay) ({ fpsLine = it }) else null) { if (listOpen) hideResults() }
        vm.styleCover?.let { cover ->
            androidx.compose.foundation.Image(
                cover,
                contentDescription = null,
                modifier = Modifier.fillMaxSize(),
                contentScale = androidx.compose.ui.layout.ContentScale.FillBounds,
            )
        }
        // Round the whole screen, so no look at the map takes it for the live one.
        if (inPast) Box(Modifier.fillMaxSize().border(3.dp, Gold))
        // A list dropped from the header: the layers, the emergencies, the aircraft filter, the search results.
        val dropOpen = layersOpen || emergencyList || filterOpen || showFavs || resultsOpen
        Column(
            Modifier
                .fillMaxWidth()
                // A dropped list lies over the sheet for as long as it is open, as a menu does.
                .zIndex(if (dropOpen) 1f else 0f)
                .onGloballyPositioned {
                    val bottom = it.boundsInRoot().bottom.toInt()
                    vm.mapInsets = vm.mapInsets.copy(top = bottom)
                    if (!dropOpen || headerRest == 0) headerRest = bottom
                }
                .statusBarsPadding()
                .padding(horizontal = 12.dp, vertical = 10.dp),
        ) {
            Column(
                Modifier
                    .clip(Pill)
                    .background(Panel)
                    .border(1.dp, Line, Pill)
                    .padding(horizontal = 14.dp, vertical = 8.dp),
            ) {
                Text(
                    "skytrace",
                    color = Paper,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Bold,
                    letterSpacing = 1.6.sp,
                )
                Text(
                    if (inPast && vm.replay == null) {
                        pastHeader(vm.past.count, vm.past.tMs, vm.past.shown?.oneIn ?: 1)
                    } else {
                        headerLine(vm.shown, vm.source, vm.updating && !inPast, vm.replay?.leg?.let { it.callsign.ifBlank { it.reg } })
                    },
                    color = if (inPast) Gold else Muted,
                    fontSize = 12.sp,
                )
                if (showOverlay) {
                    fpsLine?.let { line ->
                        Text(line, color = Muted, fontSize = 11.sp)
                    }
                }
            }
            Spacer(Modifier.height(8.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                StyleSwitch(vm, mapStyle)
                Spacer(Modifier.width(8.dp))
                LayersButton(layersOpen) {
                    layersOpen = !layersOpen
                    if (layersOpen) {
                        hideResults()
                        emergenciesOpen = false
                    }
                }
                // Shown only while a Skytrace backend lists at least one aircraft declaring an emergency.
                if (emergencies.isNotEmpty()) {
                    Spacer(Modifier.width(8.dp))
                    EmergencyPill(emergencies.size, emergenciesOpen) {
                        emergenciesOpen = !emergenciesOpen
                        if (emergenciesOpen) {
                            hideResults()
                            layersOpen = false
                        }
                    }
                }
                vm.styleLoading?.let { loading ->
                    // The switch beside it shows which. One short line, and beside the emergencies there is room for a sign only.
                    val what = "Loading the ${loading.label.lowercase()} map"
                    Text(
                        if (emergencies.isEmpty()) "Loading…" else "…",
                        color = Muted,
                        fontSize = 11.sp,
                        maxLines = 1,
                        softWrap = false,
                        modifier = Modifier.semantics { contentDescription = what }.padding(start = 6.dp).clip(Pill).background(Panel).padding(horizontal = 6.dp, vertical = 5.dp),
                    )
                }
            }
            if (layersOpen) {
                LayersPanel(
                    listOfNotNull(
                        LayerChoice("Callsign labels", "Under aircraft in the air, once zoomed in", labelsOn, vm::setLabels),
                        // Today's rain over another day's aircraft would be read as that day's.
                        LayerChoice("Weather radar", "Rain and snow from RainViewer, updated every 10 minutes", radarOn, vm::setRadar).takeIf { !inPast },
                    ),
                )
            }
            if (emergencyList) {
                EmergencyPanel(emergencies) { picked ->
                    emergenciesOpen = false
                    vm.openEmergency(picked.row)
                }
            }
            Spacer(Modifier.height(8.dp))
            Row(
                Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(999.dp))
                    .background(Panel)
                    .border(1.dp, Line, RoundedCornerShape(999.dp))
                    .padding(horizontal = 14.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                BasicTextField(
                    value = query,
                    onValueChange = {
                        query = it
                        resultsOpen = it.isNotBlank()
                        if (it.isNotBlank()) filterOpen = false
                    },
                    textStyle = TextStyle(color = Paper, fontSize = 14.sp),
                    cursorBrush = SolidColor(Gold),
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search, autoCorrectEnabled = false),
                    keyboardActions = KeyboardActions(onSearch = { hits.firstOrNull()?.let(goToAirport) }),
                    modifier = Modifier
                        .weight(1f)
                        .onFocusChanged {
                            focused = it.isFocused
                            if (it.isFocused) {
                                filterOpen = false
                                if (query.isNotBlank()) resultsOpen = true
                            }
                        }
                        .padding(vertical = 4.dp),
                    decorationBox = { inner ->
                        if (query.isEmpty()) {
                            Text("Search airport, flight, registration, hex, type", color = Muted, fontSize = 14.sp)
                        }
                        inner()
                    },
                )
                hits.firstOrNull()?.let { airport ->
                    GoChip { goToAirport(airport) }
                }
                if (searchOpen) {
                    Text(
                        "×",
                        color = Muted,
                        fontSize = 20.sp,
                        modifier = Modifier.clickable { clearQuery() }.padding(start = 8.dp, top = 2.dp, bottom = 2.dp),
                    )
                }
            }
            vm.typeFocusLabel?.let { label ->
                Text(
                    "Showing $label on the map",
                    color = Gold,
                    fontSize = 12.sp,
                    modifier = Modifier.padding(start = 6.dp, top = 6.dp),
                )
            }
            Spacer(Modifier.height(8.dp))
            TypeFilter(
                chips,
                filterOpen,
                // One pick closes the list so the map shows the result. Open it again to add another kind.
                onToggle = {
                    vm.toggleChip(it)
                    filterOpen = false
                },
                onClear = vm::clearChips,
                onButton = {
                    val next = !filterOpen
                    filterOpen = next
                    if (next) {
                        keyboard?.hide()
                        focusManager.clearFocus(force = true)
                        resultsOpen = false
                    }
                },
            )
            val aircraftHits = vm.aircraftHits
            if ((showFavs || resultsOpen) && (hits.isNotEmpty() || showFavs || aircraftHits.isNotEmpty())) {
                Column(
                    Modifier
                        .padding(top = 6.dp)
                        .fillMaxWidth()
                        .clip(Pill)
                        .background(SheetPanel)
                        .border(1.dp, Line, Pill)
                        // Eight airports and as many aircraft are taller than a small phone: the list scrolls in place.
                        .heightIn(max = 300.dp)
                        .verticalScroll(rememberScrollState()),
                ) {
                    if (showFavs) {
                        FavouriteBlock(vm, favAirports, if (inPast) emptySet() else favAircraft) { hideResults() }
                    }
                    // A picked result is done with: the field empties, or the text would stay over the sheet it opened.
                    aircraftHits.forEach { hit -> AircraftHitRow(vm, hit, clearQuery) }
                    hits.forEach { airport ->
                        AirportRow(airport, favAirports.contains(airport.icao), { goToAirport(airport) }) {
                            vm.toggleAirport(airport.icao)
                        }
                    }
                }
            }
        }

        // The sheet and the credit line get the room under the header and no more: on a short phone a sheet's body
        // scrolls instead of covering the search box, and the credit line is measured first, so it is never pushed off.
        // The header is taken as it is at rest: a list dropped from it lies over the sheet and does not squeeze it.
        // Where the header leaves too little, as on a phone held sideways, the sheet covers part of the header instead.
        val headerRestDp = with(LocalDensity.current) { headerRest.toDp() }
        val headerBottom = sheetTop(headerRestDp, LocalConfiguration.current.screenHeightDp.dp)
        Column(
            Modifier
                .align(Alignment.BottomCenter)
                .padding(top = headerBottom)
                .fillMaxWidth()
                .onGloballyPositioned {
                    val hidden = it.findRootCoordinates().size.height - it.boundsInRoot().top
                    vm.mapInsets = vm.mapInsets.copy(bottom = hidden.toInt())
                }
                .navigationBarsPadding()
                .padding(12.dp),
        ) {
            val detail = vm.detail
            val airport = vm.airportSheet
            val replay = vm.replay
            val period = vm.past.period
            val sheet = Modifier.weight(1f, fill = false)
            when {
                vm.picker.isNotEmpty() -> PickerSheet(vm, sheet)
                airport != null -> AirportSheet(vm, airport, favAirports.contains(airport.icao), sheet)
                replay != null -> ReplaySheet(vm, replay, sheet)
                inPast -> PastSheet(vm, sheet)
                choosingPast && period != null -> PastChooser(period, remember { System.currentTimeMillis() }, { vm.enterPast(it, play = true) }, { choosingPast = false }, sheet)
                detail != null && vm.detailHidden -> SelectedPill(detail.title, vm::showDetail, vm::closeDetail)
                detail != null -> FlightSheet(vm, detail, favAircraft.contains(detail.hex), sheet)
            }
            Spacer(Modifier.height(8.dp))
            Credits(vm.styleShown ?: mapStyle, feedCredit(vm.source), FEED_LICENCES, FEED_LINKS, radarOn && !inPast, sheet) { about = true }
        }

        // Bottom right, where a thumb reaches, just above whatever the bottom column shows. They stay out of
        // the map insets, so the camera centres as before, and hide when the header and a tall sheet leave no room.
        val refresh by vm.refreshState.collectAsState()
        val context = LocalContext.current
        // Coarse only: a 2 km fix is plenty to centre a map of aircraft. Asked on the first tap, never on its own.
        val askLocation = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            if (granted) vm.locateMe() else vm.locationRefused()
        }
        val density = LocalDensity.current
        BoxWithConstraints(Modifier.fillMaxSize()) {
            val top = with(density) { vm.mapInsets.top.toDp() }
            val bottom = with(density) { vm.mapInsets.bottom.toDp() }
            val room = maxHeight - top - bottom
            val offered = vm.past.period != null && !inPast && !choosingPast
            if (room >= mapButtonsHeight(if (inPast) 1 else 2)) {
                MapButtons(
                    refresh,
                    // The past does not change: there is nothing to refresh.
                    onRefresh = if (inPast) null else vm::refresh,
                    onPast = {
                        hideResults()
                        vm.closeSheets()
                        choosingPast = true
                    }.takeIf { offered && room >= mapButtonsHeight(3) },
                    locate = vm.locate,
                    onLocate = {
                        if (hasLocationPermission(context)) vm.locateMe() else askLocation.launch(Manifest.permission.ACCESS_COARSE_LOCATION)
                    },
                    onLocateSettings = {
                        val intent = if (vm.locate == LocateState.Off) {
                            Intent(Settings.ACTION_LOCATION_SOURCE_SETTINGS)
                        } else {
                            Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null))
                        }
                        runCatching { context.startActivity(intent) }
                    },
                    modifier = Modifier.align(Alignment.BottomEnd).padding(end = 12.dp, bottom = bottom),
                )
            }
        }

        if (about) {
            AboutSheet(vm, favAircraft.isNotEmpty(), onSave = { vm.saveBaseUrl(it) { about = false } }, onClose = { about = false })
        }
    }
}

@Composable
private fun FavouriteBlock(vm: SkyViewModel, airports: Set<String>, aircraft: Set<String>, onLeave: () -> Unit) {
    val airportHits = vm.airports.filter { airports.contains(it.icao) }.take(8)
    val now = System.currentTimeMillis()
    val seen by vm.lastSeen.collectAsState()
    if (airportHits.isEmpty() && aircraft.isEmpty()) {
        Text("No favourites yet", color = Muted, fontSize = 13.sp, modifier = Modifier.padding(14.dp))
        return
    }
    aircraft.sorted().take(8).forEach { hex ->
        val plane = vm.fleet.one(hex, now)
        val sighting = seen[hex]
        when {
            plane != null -> AircraftRow(plane.callsign.ifBlank { hex.uppercase(Locale.US) }, null) { vm.focusAircraft(hex); onLeave() }
            sighting != null -> AircraftRow(sighting.callsign.ifBlank { hex.uppercase(Locale.US) }, vm.lastSeenText(sighting, now)) { vm.showLastSeen(sighting); onLeave() }
            else -> AircraftRow(hex.uppercase(Locale.US), "not seen on this phone yet") {}
        }
    }
    airportHits.forEach { airport ->
        AirportRow(airport, favourite = true, onPick = { vm.focusAirport(airport); onLeave() }) { vm.toggleAirport(airport.icao) }
    }
}

@Composable
private fun AircraftHitRow(vm: SkyViewModel, hit: AircraftHit, dismissSearch: () -> Unit) {
    when (hit) {
        is AircraftHit.Live -> AircraftRow(hit.title, hit.line) { vm.focusAircraft(hit.hex); dismissSearch() }
        is AircraftHit.LastSeen -> AircraftRow(
            hit.sighting.callsign.ifBlank { hit.sighting.hex.uppercase(Locale.US) },
            vm.lastSeenText(hit.sighting, System.currentTimeMillis()),
        ) { vm.showLastSeen(hit.sighting); dismissSearch() }
        is AircraftHit.Unknown -> AircraftRow(hit.query.uppercase(Locale.US), "not live right now, and this phone hasn't seen it") {}
        is AircraftHit.Found -> AircraftRow(hit.title, hit.line) { vm.openResult(hit.result); dismissSearch() }
        is AircraftHit.LastFlight -> AircraftRow(hit.title, hit.line) { vm.openReplay(hit.leg); dismissSearch() }
        is AircraftHit.Landed -> AircraftRow(hit.title, hit.line) { vm.openLanded(hit.craft); dismissSearch() }
        is AircraftHit.NotFound -> NoteRow(hit.title, hit.hint)
        is AircraftHit.More -> NoteRow(null, moreLine(hit.count))
    }
}

/** A line of text in the results that is not a link. */
@Composable
private fun NoteRow(title: String?, line: String?) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 8.dp)) {
        title?.let { Text(it, color = Paper, fontSize = 13.sp, fontWeight = FontWeight.Bold) }
        line?.let { Text(it, color = Muted, fontSize = 12.sp, lineHeight = 16.sp) }
    }
}

@Composable
private fun AircraftRow(title: String, line: String?, onPick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onPick).padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, color = Paper, fontSize = 13.sp, fontWeight = FontWeight.Bold)
            line?.let { Text(it, color = Muted, fontSize = 12.sp) }
        }
        Text("✈", color = Gold, fontSize = 14.sp)
    }
}

@Composable
private fun AirportRow(airport: Airport, favourite: Boolean, onPick: () -> Unit, onStar: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(onClick = onPick)
            .padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(
                listOf(airport.iata, airport.icao).filter { it.isNotBlank() }.joinToString(" · "),
                color = Gold,
                fontSize = 12.sp,
                fontWeight = FontWeight.Bold,
            )
            Text(
                if (airport.city.isBlank()) airport.name else "${airport.name} · ${airport.city}",
                color = Paper,
                fontSize = 13.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        GoChip(onPick)
        Text(
            if (favourite) "★" else "☆",
            color = Gold,
            fontSize = 18.sp,
            modifier = Modifier.clickable(onClick = onStar).padding(8.dp),
        )
    }
}

@Composable
private fun GoChip(onGo: () -> Unit) {
    Text(
        "Go",
        color = Ink,
        fontSize = 12.sp,
        fontWeight = FontWeight.Bold,
        modifier = Modifier
            .padding(start = 8.dp)
            .clip(RoundedCornerShape(999.dp))
            .background(Gold)
            .clickable(onClick = onGo)
            .padding(horizontal = 10.dp, vertical = 4.dp),
    )
}

@Composable
private fun Fact(label: String, value: String) {
    Row(Modifier.fillMaxWidth().padding(vertical = 2.dp), horizontalArrangement = Arrangement.SpaceBetween) {
        Text(label, color = Muted, fontSize = 13.sp)
        Text(value, color = Paper, fontSize = 13.sp)
    }
}

/** What the backend tracks right now, flights today, and whether each of its feeds is working. */
@Composable
private fun StatsCard(stats: BackendStats) {
    Column(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(Color(0xFF07090C))
            .border(1.dp, Line, RoundedCornerShape(12.dp))
            .padding(12.dp),
    ) {
        Text("This backend, right now", color = Gold, fontSize = 12.sp, fontWeight = FontWeight.Bold)
        Spacer(Modifier.height(4.dp))
        for (line in statsLines(stats)) {
            Row(Modifier.fillMaxWidth().padding(vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                if (line.ok != null) {
                    // Colour is doubled by the words "working" and "failing" beside it.
                    Text("●", color = if (line.ok) Color(0xFF7CF29A) else SheetAlert, fontSize = 9.sp, modifier = Modifier.padding(end = 6.dp))
                }
                Text(line.label, color = Muted, fontSize = 13.sp, modifier = Modifier.weight(1f))
                Text(line.value, color = if (line.ok == false) SheetAlert else Paper, fontSize = 13.sp)
            }
        }
        // How often "expected" was right, as the backend measured it on the flights it heard land.
        stats.accuracy?.let(::accuracyText)?.let { measured ->
            Spacer(Modifier.height(6.dp))
            Text(measured, color = Muted, fontSize = 12.sp, lineHeight = 16.sp)
        }
        // And how often a flight number listed at an airport as usually leaving did.
        stats.habits?.let(::habitTallyText)?.let { held ->
            Spacer(Modifier.height(6.dp))
            Text(held, color = Muted, fontSize = 12.sp, lineHeight = 16.sp)
        }
    }
}

/**
 * The switch for favourite alerts. The notification permission of Android 13 and later is asked for here, when
 * the switch is turned on, and nowhere else. The text says how late an alert can be and what it costs.
 */
@Composable
private fun AlertSetting(vm: SkyViewModel, hasFavourites: Boolean) {
    val context = LocalContext.current
    var refused by remember { mutableStateOf(false) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        refused = !granted
        if (granted) vm.setAlerts(true)
    }
    val on = vm.alertsOn
    Row(
        Modifier.fillMaxWidth().clickable {
            when {
                on -> vm.setAlerts(false)
                FavouriteAlerts.canNotify(context) -> {
                    refused = false
                    vm.setAlerts(true)
                }
                android.os.Build.VERSION.SDK_INT >= 33 -> ask.launch(Manifest.permission.POST_NOTIFICATIONS)
                else -> refused = true
            }
        },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("Favourite alerts", color = Paper, fontSize = 14.sp, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
        Text(
            if (on) "On" else "Off",
            color = if (on) Ink else Paper,
            fontSize = 12.sp,
            fontWeight = FontWeight.Bold,
            modifier = Modifier
                .clip(RoundedCornerShape(999.dp))
                .background(if (on) Gold else Color.Transparent)
                .border(1.dp, if (on) Gold else Line, RoundedCornerShape(999.dp))
                .padding(horizontal = 14.dp, vertical = 5.dp),
        )
    }
    Text(
        "A notification when a starred aircraft takes off or lands, as the Skytrace backend observes it. " +
            "Android checks in the background about every 15 minutes at best, so an alert is usually up to 15 minutes late. " +
            "In battery saver, when the phone is idle, or if Android restricts this app's background use, it can be hours late or not come at all. " +
            "A flight that takes off and lands between two checks gives one alert, for the landing. " +
            "Each check is one small request per starred aircraft, 20 at most, and needs a network connection. " +
            "Nothing runs while this is off or nothing is starred.",
        color = Muted,
        fontSize = 12.sp,
        lineHeight = 16.sp,
        modifier = Modifier.padding(top = 4.dp),
    )
    val note = when {
        refused -> "Notifications are not allowed for Skytrace. Allow them in Android's settings, then turn this on."
        on && !FavouriteAlerts.canNotify(context) -> "On, but notifications are blocked for Skytrace in Android's settings, so none will show."
        on && !hasFavourites -> "On. Star an aircraft to get alerts for it."
        else -> null
    }
    note?.let { Text(it, color = Gold, fontSize = 12.sp, lineHeight = 16.sp, modifier = Modifier.padding(top = 4.dp)) }
}

@Composable
private fun AboutSheet(vm: SkyViewModel, hasFavourites: Boolean, onSave: (String) -> Unit, onClose: () -> Unit) {
    val baseUrl = vm.baseUrl
    var draft by remember(baseUrl) { mutableStateOf(baseUrl) }
    val serverNote = vm.serverNote
    val checking = vm.serverChecking
    LaunchedEffect(baseUrl) { vm.loadStats() }
    Box(Modifier.fillMaxSize().background(Color(0xCC000000)).clickable { onClose() }) {
        Column(
            Modifier
                .align(Alignment.Center)
                .padding(24.dp)
                .clip(RoundedCornerShape(16.dp))
                .background(Color(0xFF10141B))
                .border(1.dp, Line, RoundedCornerShape(16.dp))
                .clickable { }
                .verticalScroll(rememberScrollState())
                .padding(18.dp),
        ) {
            Text("About", color = Paper, fontSize = 18.sp, fontWeight = FontWeight.Bold)
            Spacer(Modifier.height(8.dp))
            vm.stats?.let { stats ->
                StatsCard(stats)
                Spacer(Modifier.height(12.dp))
            }
            AlertSetting(vm, hasFavourites)
            Spacer(Modifier.height(12.dp))
            Text(
                "Aircraft icons based on Pinhead by Quincy Morgan (CC0 1.0), https://github.com/waysidemapping/pinhead",
                color = Paper,
                fontSize = 13.sp,
                lineHeight = 18.sp,
            )
            Spacer(Modifier.height(8.dp))
            Text(
                "Wide-body, narrow-body, regional jet, bizjet, turboprop, light piston, and light, medium, and heavy helicopter silhouettes come from the ICAO type code. If the type is missing or unknown, the ADS-B emitter category is used. A7 is drawn as a medium helicopter because the category does not carry a weight class.",
                color = Muted,
                fontSize = 13.sp,
                lineHeight = 18.sp,
            )
            Spacer(Modifier.height(12.dp))
            Text("Skytrace backend address", color = Muted, fontSize = 12.sp)
            BasicTextField(
                value = draft,
                onValueChange = { draft = it },
                textStyle = TextStyle(color = Paper, fontSize = 14.sp),
                singleLine = true,
                cursorBrush = SolidColor(Gold),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(top = 6.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(Color(0xFF07090C))
                    .padding(10.dp),
            )
            Text(
                when {
                    checking -> "Asking this address whether it is a Skytrace backend…"
                    serverNote != null -> serverNote
                    else -> "Every aircraft comes from the Skytrace backend, which reads and caches the ADS-B feeds. " +
                        "The app asks no feed itself. Another address is taken only if a Skytrace backend answers there."
                },
                color = if (serverNote != null && !checking) Gold else Muted,
                fontSize = 12.sp,
                lineHeight = 16.sp,
                modifier = Modifier.padding(top = 6.dp),
            )
            Spacer(Modifier.height(12.dp))
            Row(horizontalArrangement = Arrangement.End, modifier = Modifier.fillMaxWidth()) {
                Text("Close", color = Muted, modifier = Modifier.clickable { onClose() }.padding(8.dp))
                Spacer(Modifier.width(8.dp))
                Text("Save", color = Gold, fontWeight = FontWeight.Bold, modifier = Modifier.clickable { onSave(draft) }.padding(8.dp))
            }
        }
    }
}

/** What a sheet and the credit line always get, however tall the header: a title, a few lines and the buttons. */
val SHEET_MIN_ROOM: Dp = 300.dp

/**
 * How far from the top of a [screen] the room for the sheet begins: under the [header], unless that leaves less
 * than [SHEET_MIN_ROOM], and then as far down as leaves it.
 */
fun sheetTop(header: Dp, screen: Dp): Dp = minOf(header, screen - SHEET_MIN_ROOM).coerceAtLeast(0.dp)
