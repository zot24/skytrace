package com.zot24.skytrace

import android.content.Intent
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.Image
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal val SheetInk = Color(0xFF07090C)
internal val SheetPaper = Color(0xFFE8EEF6)
internal val SheetMuted = Color(0xFF93A1B3)
internal val SheetGold = Color(0xFFE6B15A)
/**
 * What every sheet, pill and dropped list is painted with. Opaque: aircraft icons and callsign labels are bright,
 * and through a panel that lets even a little of the map show they read as text among the panel's own.
 */
internal val SheetPanel = Color(0xFF080B10)
internal val SheetLine = Color(0x1FFFFFFF)
internal val SheetAlert = Color(0xFFFF6B5E)

/** A bottom card that closes on a downward swipe. Back is handled by the screen. */
@Composable
fun SwipeSheet(
    key: Any,
    onDismiss: () -> Unit,
    onExpand: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
    onHandle: (() -> Unit)? = onExpand,
    content: @Composable ColumnScope.() -> Unit,
) {
    // The gesture below outlives a recomposition, so it reads what a swipe does now, not what it did when it began listening.
    val dismiss by rememberUpdatedState(onDismiss)
    val expand by rememberUpdatedState(onExpand)
    Column(
        modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .background(SheetPanel)
            .border(1.dp, SheetLine, RoundedCornerShape(16.dp))
            .pointerInput(key) {
                var pulled = 0f
                detectVerticalDragGestures(
                    onDragStart = { pulled = 0f },
                    onDragEnd = {
                        if (pulled > 48.dp.toPx()) dismiss()
                        if (pulled < -48.dp.toPx()) expand?.invoke()
                    },
                ) { change, dy ->
                    change.consume()
                    pulled += dy
                }
            }
            .animateContentSize()
            .padding(16.dp),
    ) {
        Box(Modifier.align(Alignment.CenterHorizontally).clickable(enabled = onHandle != null) { onHandle?.invoke() }.padding(vertical = 4.dp).width(36.dp).height(4.dp).clip(RoundedCornerShape(2.dp)).background(SheetLine))
        Spacer(Modifier.height(8.dp))
        content()
    }
}

/**
 * The part of a sheet that gives way when the screen is short: it takes what the header, the sheet's fixed rows and
 * the credit line leave, at most [maxScreenFraction] of the screen, and scrolls when its content is taller. While
 * everything fits, or while it is not [scrollable], it does not scroll, so a swipe on it still moves the sheet.
 * Its bottom edge fades while there is more below, and its top edge while something has scrolled away above.
 */
@Composable
fun ColumnScope.SheetScroll(
    maxScreenFraction: Float = 1f,
    state: ScrollState = rememberScrollState(),
    scrollable: Boolean = true,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(
        Modifier
            .weight(1f, fill = false)
            .heightIn(max = (LocalConfiguration.current.screenHeightDp * maxScreenFraction).dp)
            .drawWithContent {
                drawContent()
                // What has scrolled up meets the title, or a banner pinned under it, at a hard edge: it fades there too.
                if (state.canScrollBackward) {
                    val fade = SHEET_TOP_FADE.toPx().coerceAtMost(size.height)
                    drawRect(Brush.verticalGradient(listOf(SheetPanel, Color.Transparent), 0f, fade), Offset.Zero, Size(size.width, fade))
                }
                if (state.canScrollForward) {
                    val fade = 28.dp.toPx().coerceAtMost(size.height)
                    drawRect(Brush.verticalGradient(listOf(Color.Transparent, SheetPanel), size.height - fade, size.height), Offset(0f, size.height - fade), Size(size.width, fade))
                }
            }
            .verticalScroll(state, enabled = scrollable && (state.canScrollForward || state.canScrollBackward)),
        content = content,
    )
}

/**
 * Where to scroll a body [viewport] pixels tall so that what begins at [at] shows: [want] pixels of it, or half
 * the body where that is shorter. Null when that much shows already at [now].
 */
fun revealScroll(at: Int, viewport: Int, want: Int, now: Int, max: Int): Int? =
    (at - (viewport - minOf(want, viewport / 2))).coerceAtMost(max).takeIf { it > now }

/** How much of a scrolled body fades under the title. No taller than the gap above the flight numbers, see [expandScroll]. */
val SHEET_TOP_FADE = 10.dp

/**
 * Where the flight sheet's body goes when it expands. Nowhere, null, while enough of the expanded part shows as it
 * is, see [revealScroll]. Otherwise always to the same place, [anchor]: the gap above the altitude and speed, so the
 * first line under the title is a whole one and not one cut in half by the fade. A body too short to scroll that
 * far stays where it is: it ends just below the fold, and its bottom fade says so.
 */
fun expandScroll(anchor: Int, at: Int, viewport: Int, want: Int, now: Int, max: Int): Int? {
    revealScroll(at, viewport, want, now, max) ?: return null
    return anchor.takeIf { it in (now + 1)..max }
}

@Composable
private fun SheetTitle(title: String, star: Boolean?, onStar: () -> Unit, onClose: () -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(title, color = SheetPaper, fontSize = 20.sp, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
        if (star != null) {
            Text(if (star) "★" else "☆", color = SheetGold, fontSize = 22.sp, modifier = Modifier.clickable { onStar() })
            Spacer(Modifier.width(12.dp))
        }
        Text("×", color = SheetMuted, fontSize = 26.sp, modifier = Modifier.clickable { onClose() })
    }
}

@Composable
fun SheetFact(label: String, value: String, valueColor: Color = SheetPaper) {
    Row(Modifier.fillMaxWidth().padding(vertical = 2.dp), horizontalArrangement = Arrangement.SpaceBetween) {
        Text(label, color = SheetMuted, fontSize = 13.sp)
        Text(value, color = valueColor, fontSize = 13.sp)
    }
}

@Composable
fun FlightSheet(vm: SkyViewModel, detail: PlaneDetail, favourite: Boolean, modifier: Modifier = Modifier) {
    val following = vm.followHex == detail.hex
    val expanded = vm.detailExpanded
    SwipeSheet(
        detail.hex,
        onDismiss = { if (expanded) vm.detailExpanded = false else vm.hideDetail() },
        onExpand = { vm.detailExpanded = true }.takeUnless { expanded },
        modifier = modifier,
        // The expanded sheet scrolls, so a swipe on its body no longer closes it. A tap on the handle does.
        onHandle = { vm.detailExpanded = !expanded },
    ) {
        SheetTitle(detail.title, favourite, { vm.toggleAircraft(detail.hex) }, { vm.hideDetail() })
        detail.emergency?.let { EmergencyBanner(it) }
        val scroll = rememberScrollState()
        // Where the expanded part begins in the body, in pixels.
        var moreAt by remember { mutableIntStateOf(0) }
        // Where the altitude and speed begin in the body, in pixels.
        var numbersAt by remember { mutableIntStateOf(0) }
        val want = with(LocalDensity.current) { 200.dp.roundToPx() }
        val fade = with(LocalDensity.current) { SHEET_TOP_FADE.roundToPx() }
        // Where the route card begins in the body, in pixels.
        var routeAt by remember { mutableIntStateOf(0) }
        // Once the route card starts to leave, its airports and progress stay on a strip under the title.
        val ends = routeEnds(vm.route).takeIf { expanded }
        val strip = if (ends != null) with(LocalDensity.current) { ROUTE_STRIP.roundToPx() } else 0
        val pinned by remember(ends != null) { derivedStateOf { ends != null && scroll.value > routeAt } }
        val scope = rememberCoroutineScope()
        // On a short screen the collapsed body already fills its room, and what expanding adds lies below the fold:
        // the body moves up to show it, or expanding would change nothing. It moves to one place, the altitude and
        // speed, so no line is left cut in half under the title. Folded, it starts from the top again.
        LaunchedEffect(expanded, detail.hex) {
            scroll.scrollTo(0)
            if (!expanded) return@LaunchedEffect
            withFrameNanos { }
            expandScroll(numbersAt - fade - strip, moreAt, scroll.viewportSize, want, scroll.value, scroll.maxValue)?.let { scroll.animateScrollTo(it) }
        }
        // Everything between the title and the buttons gives way on a short screen. It scrolls once expanded: folded,
        // a swipe up on it expands the sheet and a swipe down puts it away.
        Box(Modifier.weight(1f, fill = false)) {
            Column {
                SheetScroll(state = scroll, scrollable = expanded) {
                    flightSubtitle(detail.title, detail.type, detail.reg)?.let { line ->
                        Text(line, color = SheetPaper, fontSize = 13.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    }
                    Spacer(Modifier.height(8.dp))
                    Column(Modifier.onGloballyPositioned { routeAt = it.positionInParent().y.toInt() }) { RouteCard(vm.route, !vm.routePending, detail.title) }
                    vm.trackLine?.let { Text(it, color = SheetMuted, fontSize = 12.sp, modifier = Modifier.padding(top = 4.dp)) }
                    // This gap is what the top fade covers after [expandScroll], so it is as tall as the fade.
                    Spacer(Modifier.height(SHEET_TOP_FADE))
                    Box(Modifier.onGloballyPositioned { numbersAt = it.positionInParent().y.toInt() }) { FlightNumbers(detail) }
                    if (detail.seen.isNotEmpty()) {
                        Text(detail.seen, color = SheetMuted, fontSize = 12.sp, modifier = Modifier.padding(top = 6.dp))
                    }
                    detail.estimateNote?.let { Text(it, color = SheetMuted, fontSize = 12.sp, modifier = Modifier.padding(top = 2.dp)) }
                    if (expanded) {
                        Spacer(Modifier.onGloballyPositioned { moreAt = it.positionInParent().y.toInt() })
                        // Looked up only now, so a tap on an aircraft that is never expanded asks the photo API nothing.
                        LaunchedEffect(detail.hex) { vm.loadPhoto(detail.hex) }
                        // The same goes for the callsign's history: one request, when the sheet is expanded. A callsign heard late asks then.
                        LaunchedEffect(detail.hex, detail.title) { vm.loadCallsignFlights(detail.hex) }
                        Spacer(Modifier.height(8.dp))
                        vm.photo?.takeIf { vm.photoHex == detail.hex }?.let { photo ->
                            PhotoBlock(vm, photo)
                            Spacer(Modifier.height(8.dp))
                        }
                        vm.profile?.let { profile ->
                            ProfileChart(profile)
                            Spacer(Modifier.height(8.dp))
                        }
                        val recent = vm.flightRows.takeIf { vm.flightsHex == detail.hex && it.isNotEmpty() }
                        recent?.let { RecentFlights(vm, it) }
                        SheetFact("Type", detail.type)
                        SheetFact("Registration", detail.reg)
                        SheetFact("Heading", detail.heading)
                        detail.vertical?.let { SheetFact("Vertical rate", it) }
                        detail.squawk?.let { SheetFact("Squawk", it, if (detail.emergency != null) SheetAlert else SheetPaper) }
                        // Last of the lists, under the aircraft's own facts: it is about the flight number, not this airframe.
                        pastCallsignFlights(vm.callsignFlights, detail.hex)?.let { CallsignFlights(vm, vm.callsignFlightsOf ?: detail.title, it) }
                        vm.route?.let { route ->
                            if (route.label.count { it == '→' } > 1) SheetFact("Stops", route.label)
                            route.note?.let { Text(it, color = SheetMuted, fontSize = 11.sp) }
                            Text(route.credit.line, color = SheetMuted, fontSize = 10.sp, modifier = Modifier.padding(top = 2.dp))
                        }
                    }
                }
            }
            androidx.compose.animation.AnimatedVisibility(pinned, enter = fadeIn(), exit = fadeOut()) {
                vm.route?.let { route -> ends?.let { RouteStrip(route, it) { scope.launch { scroll.animateScrollTo(0) } } } }
            }
        }
        Spacer(Modifier.height(10.dp))
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                if (following) "Following · tap to stop" else "Follow",
                color = if (following) SheetInk else SheetGold,
                fontWeight = FontWeight.Bold,
                fontSize = 14.sp,
                modifier = Modifier
                    .clip(RoundedCornerShape(999.dp))
                    .background(if (following) SheetGold else Color.Transparent)
                    .border(1.dp, SheetGold, RoundedCornerShape(999.dp))
                    .clickable { vm.toggleFollow() }
                    .padding(horizontal = 16.dp, vertical = 8.dp),
            )
            Spacer(Modifier.width(8.dp))
            val context = LocalContext.current
            Text(
                "Share",
                color = SheetPaper,
                fontWeight = FontWeight.Bold,
                fontSize = 14.sp,
                modifier = Modifier
                    .clip(RoundedCornerShape(999.dp))
                    .border(1.dp, SheetLine, RoundedCornerShape(999.dp))
                    .clickable {
                        val send = Intent(Intent.ACTION_SEND)
                            .setType("text/plain")
                            .putExtra(Intent.EXTRA_SUBJECT, detail.title)
                            .putExtra(Intent.EXTRA_TEXT, shareText(detail, vm.route?.label))
                        runCatching { context.startActivity(Intent.createChooser(send, "Share ${detail.title}")) }
                    }
                    .padding(horizontal = 16.dp, vertical = 8.dp),
            )
        }
    }
}

/**
 * The aircraft's photo from Planespotters.net, shown the way its Photo API terms ask: the photographer is credited in
 * text right under it, and a tap on the photo opens its page there, at the link the API gave. The bitmap lives in this
 * composable only, so it is dropped as soon as the photo is off screen, and fetched again the next time.
 */
@Composable
private fun PhotoBlock(vm: SkyViewModel, photo: AircraftPhoto) {
    val context = LocalContext.current
    val image by produceState<ImageBitmap?>(null, photo.imageUrl) { value = vm.photoImage(photo) }
    val shown = image ?: return
    val open = { runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(photo.link))) }; Unit }
    Image(
        shown,
        contentDescription = "Photo of this aircraft by ${photo.photographer}. Opens it on Planespotters.net.",
        contentScale = ContentScale.FillWidth,
        modifier = Modifier
            .fillMaxWidth()
            .aspectRatio(photo.width.toFloat() / photo.height.toFloat())
            .clip(RoundedCornerShape(10.dp))
            .tapOnly("Open on Planespotters.net", open),
    )
    Text(
        "${photo.credit} · tap the photo to open it",
        color = SheetMuted,
        fontSize = 11.sp,
        maxLines = 2,
        modifier = Modifier.tapOnly("Open on Planespotters.net", open).padding(top = 3.dp),
    )
}

/**
 * Whether a finger that went down at [down] and came up at [up] tapped, having moved no further than [slop], all in
 * pixels.
 */
fun isTap(down: Offset, up: Offset, slop: Float): Boolean = (up - down).getDistance() <= slop

/**
 * Calls [onTap] for a tap and for nothing else. `clickable` takes any press that ends without having been dragged
 * away, and a swipe whose moves are lost or late, as on a slow phone, ends that way: it has a start and an end far
 * apart and nothing between. Here the two ends are compared, so a swipe that began on a link never opens it.
 */
fun Modifier.tapOnly(label: String, onTap: () -> Unit): Modifier = this
    .semantics { onClick(label) { onTap(); true } }
    .pointerInput(onTap) {
        awaitEachGesture {
            val down = awaitFirstDown()
            val up = waitForUpOrCancellation() ?: return@awaitEachGesture
            if (isTap(down.position, up.position, viewConfiguration.touchSlop)) {
                up.consume()
                onTap()
            }
        }
    }

/** Squawk 7500, 7600 or 7700, or an emergency the aircraft declared. Shown whether or not the sheet is expanded. */
@Composable
private fun EmergencyBanner(text: String) {
    Text(
        text,
        color = SheetInk,
        fontSize = 13.sp,
        fontWeight = FontWeight.Bold,
        modifier = Modifier
            .padding(top = 6.dp, bottom = 6.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(8.dp))
            .background(SheetAlert)
            .padding(horizontal = 10.dp, vertical = 6.dp),
    )
}

/** What is left of the flight sheet once it is put away: tap to bring it back, × to let the aircraft go. */
@Composable
fun SelectedPill(title: String, onOpen: () -> Unit, onClose: () -> Unit) {
    Row(
        Modifier
            .clip(RoundedCornerShape(999.dp))
            .background(SheetPanel)
            .border(1.dp, SheetGold, RoundedCornerShape(999.dp))
            .clickable(onClick = onOpen)
            .padding(start = 14.dp, end = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(title, color = SheetPaper, fontSize = 14.sp, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text("▴", color = SheetGold, fontSize = 12.sp, modifier = Modifier.padding(start = 8.dp))
        Text(
            "×",
            color = SheetMuted,
            fontSize = 22.sp,
            modifier = Modifier.clickable(onClick = onClose).padding(horizontal = 10.dp, vertical = 4.dp),
        )
    }
}

/**
 * The two airports the route card shows, or null when it shows none. An observed route can have one end nobody saw,
 * and so can an expected one. It is drawn as unknown, not left to the schedule.
 */
fun routeEnds(route: FlightRoute?): Pair<RouteEnd, RouteEnd>? {
    val unknown = RouteEnd("?", "not observed").takeIf { route?.observed == true || route?.expected == true }
    val from = route?.from ?: unknown ?: return null
    val to = route?.to ?: unknown ?: return null
    return from to to
}

/** How tall [RouteStrip] is, the fade under it left out. */
val ROUTE_STRIP = 40.dp

/**
 * The route card in one line, laid over the top of the expanded flight sheet's body once the card itself has
 * scrolled away: the two airports, how far along the flight is, and when it is expected. On a short screen the body
 * is only a few lines tall, and without this the sheet showed altitude, speed and a photo with no word of where
 * the flight is going. A tap goes back to the whole card. An expected airport is in gold here too.
 */
@Composable
private fun RouteStrip(route: FlightRoute, ends: Pair<RouteEnd, RouteEnd>, onTap: () -> Unit) {
    Column(Modifier.fillMaxWidth().clickable(onClickLabel = "Show the route", onClick = onTap)) {
        Column(Modifier.fillMaxWidth().height(ROUTE_STRIP).background(SheetPanel)) {
            Row(Modifier.fillMaxWidth().height(26.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    buildAnnotatedString {
                        append(ends.first.code)
                        withStyle(SpanStyle(color = SheetGold, fontWeight = FontWeight.Normal)) { append("  ✈  ") }
                        withStyle(SpanStyle(color = if (route.expected) SheetGold else SheetPaper)) { append(ends.second.code) }
                    },
                    color = SheetPaper,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.Bold,
                    maxLines = 1,
                )
                (route.eta ?: route.progress)?.let {
                    Text(it, color = if (route.eta != null) SheetGold else SheetMuted, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.End, modifier = Modifier.weight(1f).padding(start = 12.dp))
                }
            }
            route.progressPct?.let { pct ->
                Spacer(Modifier.height(5.dp))
                Box(Modifier.fillMaxWidth().height(3.dp).clip(RoundedCornerShape(2.dp)).background(Color(0x33FFFFFF))) {
                    Box(Modifier.fillMaxWidth((pct / 100f).coerceIn(0f, 1f)).height(3.dp).background(SheetGold))
                }
            }
        }
        // What scrolls under the strip fades into it, as it does under the title.
        Box(Modifier.fillMaxWidth().height(SHEET_TOP_FADE).background(Brush.verticalGradient(listOf(SheetPanel, Color.Transparent))))
    }
}

@Composable
private fun RouteCard(route: FlightRoute?, lookedUp: Boolean, callsign: String) {
    val ends = routeEnds(route)
    val expected = route?.expected == true
    val from = ends?.first
    val to = ends?.second
    if (route == null || from == null || to == null) {
        if (route != null && route.label.isNotBlank()) {
            Text(route.label, color = SheetPaper, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            return
        }
        if (airlineName(callsign) == null) return
        Text(
            if (lookedUp) "Route unknown" else "Looking up route…",
            color = SheetMuted,
            fontSize = 12.sp,
        )
        return
    }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(from.code, color = SheetPaper, fontSize = 22.sp, fontWeight = FontWeight.Bold)
            Text(from.place, color = SheetMuted, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Text("✈", color = SheetGold, fontSize = 16.sp, modifier = Modifier.padding(horizontal = 8.dp))
        Column(Modifier.weight(1f), horizontalAlignment = Alignment.End) {
            // An expected airport is in gold and says so under its code: it is not where the flight was seen to go.
            Text(to.code, color = if (expected) SheetGold else SheetPaper, fontSize = 22.sp, fontWeight = FontWeight.Bold, textAlign = TextAlign.End)
            Text(
                if (expected) listOf("expected", to.place).filter { it.isNotBlank() }.joinToString(" · ") else to.place,
                color = SheetMuted,
                fontSize = 12.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                textAlign = TextAlign.End,
            )
        }
    }
    route.progressPct?.let { pct ->
        Spacer(Modifier.height(8.dp))
        Box(
            Modifier
                .fillMaxWidth()
                .height(3.dp)
                .clip(RoundedCornerShape(2.dp))
                .background(Color(0x33FFFFFF)),
        ) {
            Box(
                Modifier
                    .fillMaxWidth((pct / 100f).coerceIn(0f, 1f))
                    .height(3.dp)
                    .background(SheetGold),
            )
        }
    }
    route.progress?.let { Text(it, color = SheetMuted, fontSize = 12.sp, modifier = Modifier.padding(top = 4.dp)) }
    route.eta?.let { Text(it, color = SheetGold, fontSize = 12.sp, modifier = Modifier.padding(top = 2.dp)) }
    // Says whether the airports above are the schedule's or the ones the flight was seen to use.
    route.basis?.let {
        Text(it, color = if (route.observed || expected) SheetGold else SheetMuted, fontSize = 11.sp, maxLines = 3, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = 4.dp))
    }
}

/**
 * The aircraft's last flights as the backend observed them. A tap draws that flight's track and opens its replay.
 * Left out on a server that has no such list.
 */
@Composable
private fun RecentFlights(vm: SkyViewModel, legs: List<FlightLeg>) {
    LegList(
        vm,
        "Recent flights",
        legs,
        "Observed take-offs and landings. Tap one to replay its track.",
        withAircraft = false,
        earlier = vm.flightsNextMs?.let { { vm.loadEarlierFlights() } },
    )
}

/**
 * The flights flown under this callsign on other days and by other aircraft, as the backend observed them: the
 * history of a flight number. Each row names the aircraft that flew it. Left out on a server without the route.
 */
@Composable
private fun CallsignFlights(vm: SkyViewModel, callsign: String, legs: List<FlightLeg>) {
    LegList(
        vm,
        "Past flights of $callsign",
        legs,
        "Flights observed under this callsign in the last 30 days, by any aircraft. Tap one to replay its track.",
        withAircraft = true,
        earlier = vm.callsignFlightsNextMs?.let { { vm.loadEarlierCallsignFlights() } },
    )
}

/**
 * A list of flights, newest first. One from adsb.lol's archive, from before the backend recorded, is among the
 * others with its source in its row, and the list then ends with the notice the archive's licence asks for. A tap
 * replays any of them. [earlier] asks for the page of flights before these: null when there is none.
 */
@Composable
private fun LegList(vm: SkyViewModel, title: String, legs: List<FlightLeg>, caption: String, withAircraft: Boolean, earlier: (() -> Unit)? = null) {
    val now = System.currentTimeMillis()
    Text(title, color = SheetMuted, fontSize = 12.sp, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = 6.dp))
    for (leg in legs) {
        val summary = legSummary(leg, now)
        Row(
            Modifier.fillMaxWidth().clickable { vm.openReplay(leg) }.padding(vertical = 7.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Row {
                    Text(summary.route, color = SheetGold, fontSize = 13.sp, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                    Text("  ${summary.date}", color = SheetPaper, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                // Why a tap opened no replay is said in the row that was tapped, so it is on screen wherever the row is.
                val note = vm.replayNote?.takeIf { it.legId == leg.id }?.text
                Text(
                    note ?: ("${summary.duration} · ${summary.status}" + (if (withAircraft) " · ${legAircraft(leg)}" else "") + if (leg.archived) " · ${leg.source}" else ""),
                    color = if (note != null) SheetAlert else SheetMuted,
                    fontSize = 12.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(if (vm.replayLoading == leg.id) "…" else "▶", color = SheetGold, fontSize = 14.sp, modifier = Modifier.padding(start = 8.dp))
        }
    }
    earlier?.let {
        Text(
            if (vm.earlierLoading) "Loading earlier flights…" else "Show earlier flights",
            color = SheetGold,
            fontSize = 13.sp,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.fillMaxWidth().clickable(enabled = !vm.earlierLoading, onClick = it).padding(vertical = 7.dp),
        )
    }
    Text(if (legs.any { it.archived }) "$caption $ARCHIVE_CAPTION" else caption, color = SheetMuted, fontSize = 10.sp)
    Spacer(Modifier.height(8.dp))
}

@Composable
private fun FlightNumbers(detail: PlaneDetail) {
    Row(Modifier.fillMaxWidth()) {
        FlightNumber(
            Modifier.weight(1f),
            if (detail.estimated) "Altitude · as last heard" else "Altitude",
            when {
                detail.resting -> "Resting"
                detail.onGround -> "On ground"
                else -> detail.altitude
            },
        )
        FlightNumber(Modifier.weight(1f), if (detail.estimated) "Ground speed · as last heard" else "Ground speed", detail.speed, TextAlign.End)
    }
}

@Composable
private fun FlightNumber(modifier: Modifier, label: String, value: String, align: TextAlign = TextAlign.Start) {
    Column(modifier, horizontalAlignment = if (align == TextAlign.End) Alignment.End else Alignment.Start) {
        Text(value, color = SheetPaper, fontSize = 20.sp, fontWeight = FontWeight.Bold, textAlign = align, maxLines = 1)
        Text(label, color = SheetMuted, fontSize = 11.sp, textAlign = align)
    }
}

@Composable
fun PickerSheet(vm: SkyViewModel, modifier: Modifier = Modifier) {
    SwipeSheet("picker", onDismiss = { vm.closePicker() }, modifier = modifier) {
        SheetTitle("${vm.picker.size} aircraft here", null, {}, { vm.closePicker() })
        Spacer(Modifier.height(6.dp))
        SheetScroll {
            for (row in vm.picker) {
                Row(
                    Modifier.fillMaxWidth().clickable { vm.pick(row.hex) }.padding(vertical = 9.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(row.callsign, color = SheetGold, fontSize = 15.sp, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
                    Text(row.type, color = SheetPaper, fontSize = 13.sp, modifier = Modifier.width(64.dp))
                    Text(row.altitude, color = SheetMuted, fontSize = 13.sp)
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AirportSheet(vm: SkyViewModel, airport: Airport, favourite: Boolean, modifier: Modifier = Modifier) {
    var tab by remember(airport.icao) { mutableIntStateOf(0) }
    var tick by remember { mutableIntStateOf(0) }
    LaunchedEffect(airport.icao) {
        while (true) {
            delay(2_000L)
            tick += 1
        }
    }
    val traffic = remember(airport.icao, tick) { vm.airportTraffic(airport, System.currentTimeMillis()) }
    // The backend's board when it has one for this airport, or else what the live positions near the field suggest.
    val board = vm.board?.takeIf { it.icao == airport.icao }
    SwipeSheet(airport.icao, onDismiss = { vm.closeAirport() }, modifier = modifier) {
        SheetTitle(
            listOf(airport.iata, airport.icao).filter { it.isNotBlank() }.joinToString(" · "),
            favourite,
            { vm.toggleAirport(airport.icao) },
            { vm.closeAirport() },
        )
        // The weather and the lists scroll together under the title, so the sheet never pushes the header or the credit line away.
        SheetScroll(0.6f) {
            Text(if (airport.city.isBlank()) airport.name else "${airport.name} · ${airport.city}", color = SheetPaper, fontSize = 13.sp)
            Text(
                if (airport.kind == "L") "Large airport" else "Medium airport",
                color = SheetGold,
                fontSize = 12.sp,
                fontWeight = FontWeight.Bold,
            )
            Spacer(Modifier.height(6.dp))
            // The report's age is counted from the clock again at every tick, so it grows while the sheet is open.
            WeatherBlock(vm.weather, remember(tick) { vm.wallClock() })
            Spacer(Modifier.height(8.dp))
            val tabs = if (board != null) {
                listOf(
                    "Departures ${board.departureCount}",
                    countLabel("Arrivals", board.arrivalMeasuredCount, board.arrivalInferredCount),
                    countLabel("Ground", board.groundCount, board.groundInferredCount),
                )
            } else {
                listOf("Departures ${traffic.departures.size}", "Arrivals ${traffic.arrivals.size}", "Ground ${traffic.ground.size}")
            }
            // The three counts wrap onto a second line when they are wider than the sheet: none is cut off at its edge.
            FlowRow(verticalArrangement = Arrangement.spacedBy(5.dp)) {
                tabs.forEachIndexed { index, label ->
                    Text(
                        label,
                        color = if (tab == index) SheetInk else SheetPaper,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Bold,
                        modifier = Modifier
                            .padding(end = 5.dp)
                            .clip(RoundedCornerShape(999.dp))
                            .background(if (tab == index) SheetGold else Color(0x22FFFFFF))
                            .clickable { tab = index }
                            .padding(horizontal = 9.dp, vertical = 6.dp),
                    )
                }
            }
            Spacer(Modifier.height(4.dp))
            if (board != null) {
                BoardList(vm, board, tab)
                return@SheetScroll
            }
            val rows = when (tab) {
                0 -> traffic.departures
                1 -> traffic.arrivals
                else -> traffic.ground
            }
            if (rows.isEmpty()) Text("Nothing right now", color = SheetMuted, fontSize = 13.sp, modifier = Modifier.padding(vertical = 6.dp))
            for (row in rows.take(5)) {
                Row(Modifier.fillMaxWidth().clickable { vm.pick(row.hex) }.padding(vertical = 7.dp)) {
                    Text(row.callsign, color = SheetGold, fontSize = 13.sp, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
                    Text(row.type, color = SheetPaper, fontSize = 13.sp, modifier = Modifier.width(56.dp))
                    Text(row.altitude, color = SheetMuted, fontSize = 13.sp, modifier = Modifier.width(80.dp))
                    Text("${row.distanceNm} nm", color = SheetMuted, fontSize = 13.sp)
                }
            }
            Text("Inferred from live positions near the field. No schedule data.", color = SheetMuted, fontSize = 10.sp)
        }
    }
}


/** One list of the backend's board: observed flights with their times, or the aircraft on the ground now. */
@Composable
private fun ColumnScope.BoardList(vm: SkyViewModel, board: AirportBoard, tab: Int) {
    val now = System.currentTimeMillis()
    // Under Arrivals, the flights expected here come first, marked as expected, then the landings that were observed.
    val inbound = if (tab == 1) board.inbound.mapNotNull { inboundRow(it) } else emptyList()
    // Under Ground, the aircraft heard on the ground come first, then those taken to stand here that nobody heard.
    val measured = if (tab == 2) board.ground.size else 0
    val unheard = if (tab == 2) board.groundInferred.map { inferredGroundRow(it, now) } else emptyList()
    val rows = inbound + when (tab) {
        0 -> board.departures.map { departureRow(it) }
        1 -> board.arrivals.map { arrivalRow(it) }
        else -> board.ground.map { groundRow(it, now) } + unheard
    }
    val total = when (tab) {
        0 -> board.departureCount
        1 -> board.arrivalCount + board.inboundCount
        else -> board.groundCount + board.groundInferredCount
    }
    val hours = board.windowMs / 3_600_000L
    // What usually leaves or arrives stands between what is expected and what was heard, or first where nothing is expected.
    val usual = board.usual.takeIf { tab != 2 }
    if (rows.isEmpty()) {
        usual?.let {
            UsualList(it, board.icao, tab == 1, now)
            BoardHeading(if (tab == 1) "Landed · 0" else "Departed · 0", "observed")
        }
        Text(if (tab == 2) "Nothing heard on the ground, and nobody last seen landing here" else "None observed in the last $hours h", color = SheetMuted, fontSize = 13.sp, modifier = Modifier.padding(vertical = 6.dp))
    }
    // The rows scroll with the rest of the sheet, in its one scroll, so the note under them is never drawn over a row.
    run {
        if (inbound.isNotEmpty()) BoardHeading("Expected · ${board.inboundCount}", "predictions, not a schedule")
        rows.forEachIndexed { index, row ->
            if (index == inbound.size) usual?.let { UsualList(it, board.icao, tab == 1, now) }
            if (tab == 0 && index == 0 && usual != null) BoardHeading("Departed · ${board.departureCount}", "observed")
            if (tab == 1 && index == inbound.size && (inbound.isNotEmpty() || usual != null)) {
                BoardHeading(
                    "Landed · ${board.arrivalCount}",
                    if (board.arrivalInferredCount > 0) "${board.arrivalMeasuredCount} observed, ${board.arrivalInferredCount} inferred" else "observed",
                )
            }
            if (unheard.isNotEmpty() && index == measured) {
                if (measured == 0) Text("Nothing heard on the ground", color = SheetMuted, fontSize = 13.sp, modifier = Modifier.padding(vertical = 6.dp))
                BoardHeading("Last seen landing here · ${board.groundInferredCount}", "not heard on the ground")
            }
            Row(Modifier.fillMaxWidth().clickable { vm.openBoardRow(row) }.padding(vertical = 7.dp), verticalAlignment = Alignment.CenterVertically) {
                row.kind?.let { HollowIcon(it) }
                Text(row.title, color = if (row.expected) SheetPaper else SheetGold, fontSize = 13.sp, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.width(84.dp))
                Text(row.type, color = SheetPaper, fontSize = 13.sp, maxLines = 1, modifier = Modifier.width(48.dp))
                // What an expectation rests on is never cut off: a line that names one may take a second line.
                Text(row.line, color = SheetMuted, fontSize = 13.sp, maxLines = if (row.leg?.habit != null) Int.MAX_VALUE else if ("expected" in row.line || row.expected || row.inferred) 3 else 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f).padding(end = 6.dp))
                Text(row.time, color = SheetPaper, fontSize = 13.sp, maxLines = 1)
            }
        }
        // Flights are expected here and none was heard to land: the list that would stand before the landings ends this one.
        if (inbound.isNotEmpty() && inbound.size == rows.size) usual?.let { UsualList(it, board.icao, tab == 1, now) }
    }
    vm.boardNote?.let { Text(it, color = SheetAlert, fontSize = 11.sp) }
    val more = if (total > rows.size) "Showing ${rows.size} of $total. " else ""
    Text(
        more + if (tab == 2) {
            if (unheard.isEmpty()) {
                "Aircraft heard on the ground here. No schedule data."
            } else {
                "Aircraft heard on the ground here. Those last seen landing here were not heard on the ground: the landing is inferred from their last fixes in the air, and they may have left unheard. No schedule data."
            }
        } else {
            when {
                !board.predicts -> "Take-offs and landings observed in the last $hours h. No schedule data: a flight on its way here is not listed."
                tab == 1 -> "Expected: where a flight number usually landed before (with how often, in %), or its published route. A prediction, not a schedule. Landings were observed in the last $hours h."
                else -> "Take-offs observed in the last $hours h. A destination is known once the flight has landed: until then \"expected\" is a prediction, not a schedule."
            }
        },
        color = SheetMuted,
        fontSize = 10.sp,
    )
}

/** How many usual flights are shown before the line that shows the rest: the flights heard are under them. */
private const val USUAL_FIRST = 6

/**
 * The flight numbers that usually leave here, or arrive, in the next hours. Habit from the days before, and not
 * tappable: there is no aircraft and no flight yet to open.
 */
@Composable
private fun ColumnScope.UsualList(usual: Usual, icao: String, arrivals: Boolean, now: Long) {
    var all by remember(icao, arrivals) { mutableStateOf(false) }
    val list = if (arrivals) usual.arrivals else usual.departures
    val count = if (arrivals) usual.arrivalCount else usual.departureCount
    val shown = if (all) list else list.take(USUAL_FIRST)
    BoardHeading("${if (arrivals) "Usually arrives" else "Usually leaves"} · $count", "habit, not a schedule")
    Text(
        if (list.isEmpty()) usualEmpty(usual, arrivals) else usualNote(usual, arrivals),
        color = SheetMuted,
        fontSize = 11.sp,
        lineHeight = 15.sp,
        modifier = Modifier.padding(bottom = 4.dp),
    )
    for (row in shown) {
        Column(Modifier.fillMaxWidth().padding(vertical = 6.dp)) {
            Row(Modifier.fillMaxWidth()) {
                Text(row.callsign, color = if (row.late) SheetMuted else SheetPaper, fontSize = 13.sp, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
                Text(usualTime(row), color = SheetPaper, fontSize = 13.sp, maxLines = 1)
            }
            Text(usualLine(row, arrivals, now), color = SheetMuted, fontSize = 12.sp, lineHeight = 16.sp)
        }
    }
    if (shown.size < list.size) {
        Text(
            "Show ${list.size - shown.size} more",
            color = SheetGold,
            fontSize = 13.sp,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.clickable { all = true }.padding(vertical = 10.dp),
        )
    } else if (count > list.size) {
        Text("and ${count - list.size} more", color = SheetMuted, fontSize = 12.sp, modifier = Modifier.padding(vertical = 6.dp))
    }
}

/** The outline of an aircraft that is not measured on the ground here: a helicopter's for a helicopter. */
@Composable
private fun HollowIcon(kind: Silhouette) {
    val context = LocalContext.current
    val bitmap = remember(kind) { outlineIcon(context, kind).asImageBitmap() }
    Image(
        bitmap = bitmap,
        contentDescription = if (kind.name.startsWith("HELI")) "helicopter, not heard on the ground" else "aircraft, not heard on the ground",
        modifier = Modifier.padding(end = 4.dp).width(18.dp).height(18.dp),
    )
}

/** A heading inside a board list, with what kind of rows follow it. */
@Composable
private fun BoardHeading(title: String, kind: String) {
    Row(Modifier.fillMaxWidth().padding(top = 6.dp, bottom = 2.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(title, color = SheetGold, fontSize = 11.sp, fontWeight = FontWeight.Bold)
        Text("  $kind", color = SheetMuted, fontSize = 11.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/** One control for aircraft kinds. The list can grow without becoming a horizontal scroll. */
@Composable
fun TypeFilter(
    active: Set<TypeChip>,
    open: Boolean,
    onToggle: (TypeChip) -> Unit,
    onClear: () -> Unit,
    onButton: () -> Unit,
) {
    val selected = active.isNotEmpty()
    val summary = if (active.isEmpty()) "All aircraft" else active.joinToString { it.label }
    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(999.dp))
            .background(if (selected) SheetGold else SheetPanel)
            .border(1.dp, if (selected) SheetGold else SheetLine, RoundedCornerShape(999.dp))
            .clickable(onClick = onButton)
            .padding(horizontal = 12.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            summary,
            color = if (selected) SheetInk else SheetPaper,
            fontSize = 12.sp,
            fontWeight = FontWeight.Bold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Text(
            if (open) "▴" else "▾",
            color = if (selected) SheetInk else SheetPaper,
            fontSize = 12.sp,
            fontWeight = FontWeight.Bold,
        )
    }
    if (!open) return
    Column(
        Modifier
            .padding(top = 6.dp)
            .fillMaxWidth()
            .heightIn(max = 320.dp)
            .clip(RoundedCornerShape(14.dp))
            .background(SheetPanel)
            .border(1.dp, SheetLine, RoundedCornerShape(14.dp))
            .verticalScroll(rememberScrollState()),
    ) {
        Text(
            if (selected) "Several choices show all of them." else "Nothing selected shows every aircraft.",
            color = SheetMuted,
            fontSize = 12.sp,
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
        )
        for (chip in TypeChip.entries) {
            val on = chip in active
            Row(
                Modifier
                    .fillMaxWidth()
                    .clickable { onToggle(chip) }
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f)) {
                    Text(chip.label, color = if (on) SheetGold else SheetPaper, fontSize = 14.sp, fontWeight = FontWeight.Bold)
                    Text(chip.detail, color = SheetMuted, fontSize = 12.sp)
                }
                Text(if (on) "✓" else "", color = SheetGold, fontSize = 16.sp, fontWeight = FontWeight.Bold, modifier = Modifier.padding(start = 8.dp))
            }
        }
        if (selected) {
            Text(
                "Show all aircraft",
                color = SheetGold,
                fontSize = 13.sp,
                fontWeight = FontWeight.Bold,
                modifier = Modifier.clickable(onClick = onClear).padding(horizontal = 12.dp, vertical = 10.dp),
            )
        }
    }
}

@Composable
fun StyleSwitch(vm: SkyViewModel, current: MapStyle) {
    Row(
        Modifier.clip(RoundedCornerShape(999.dp)).background(SheetPanel).border(1.dp, SheetLine, RoundedCornerShape(999.dp)),
    ) {
        for (style in MapStyle.entries) {
            val on = style == current
            Text(
                style.label,
                color = if (on) SheetInk else SheetPaper,
                fontSize = 12.sp,
                fontWeight = FontWeight.Bold,
                modifier = Modifier
                    .clip(RoundedCornerShape(999.dp))
                    .background(if (on) SheetGold else Color.Transparent)
                    .clickable { vm.setStyle(style) }
                    .padding(horizontal = 10.dp, vertical = 6.dp),
            )
        }
    }
}

/** Opens the list of what is drawn over the map besides the base style. */
@Composable
fun LayersButton(open: Boolean, onClick: () -> Unit) {
    Text(
        if (open) "Layers ▴" else "Layers ▾",
        color = SheetPaper,
        fontSize = 12.sp,
        fontWeight = FontWeight.Bold,
        modifier = Modifier
            .clip(RoundedCornerShape(999.dp))
            .background(SheetPanel)
            .border(1.dp, if (open) SheetGold else SheetLine, RoundedCornerShape(999.dp))
            .clickable(onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 6.dp),
    )
}

/** One switch in the layers list. */
class LayerChoice(val label: String, val detail: String, val on: Boolean, val onToggle: (Boolean) -> Unit)

@Composable
fun LayersPanel(choices: List<LayerChoice>) {
    Column(
        Modifier
            .padding(top = 6.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(SheetPanel)
            .border(1.dp, SheetLine, RoundedCornerShape(14.dp)),
    ) {
        for (choice in choices) {
            Row(
                Modifier.fillMaxWidth().clickable { choice.onToggle(!choice.on) }.padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f)) {
                    Text(choice.label, color = if (choice.on) SheetGold else SheetPaper, fontSize = 14.sp, fontWeight = FontWeight.Bold)
                    Text(choice.detail, color = SheetMuted, fontSize = 12.sp)
                }
                Text(if (choice.on) "✓" else "", color = SheetGold, fontSize = 16.sp, fontWeight = FontWeight.Bold, modifier = Modifier.padding(start = 8.dp))
            }
        }
    }
}

/** A small mark beside the layers button while any aircraft declares an emergency. It opens the list. */
@Composable
fun EmergencyPill(count: Int, open: Boolean, onClick: () -> Unit) {
    Text(
        "⚠ $count",
        color = if (open) SheetInk else SheetAlert,
        fontSize = 12.sp,
        fontWeight = FontWeight.Bold,
        modifier = Modifier
            .clip(RoundedCornerShape(999.dp))
            .background(if (open) SheetAlert else SheetPanel)
            .border(1.dp, SheetAlert, RoundedCornerShape(999.dp))
            .clickable(onClick = onClick)
            .semantics { contentDescription = if (count == 1) "1 aircraft declaring an emergency" else "$count aircraft declaring an emergency" }
            .padding(horizontal = 10.dp, vertical = 6.dp),
    )
}

/** The aircraft declaring an emergency. A tap goes to one, wherever it is. */
@Composable
fun EmergencyPanel(rows: List<EmergencyRow>, onPick: (EmergencyRow) -> Unit) {
    Column(
        Modifier
            .padding(top = 6.dp)
            .fillMaxWidth()
            .heightIn(max = 280.dp)
            .clip(RoundedCornerShape(14.dp))
            .background(SheetPanel)
            .border(1.dp, SheetLine, RoundedCornerShape(14.dp))
            .verticalScroll(rememberScrollState()),
    ) {
        Text(
            "Declaring an emergency now, by transponder code or status",
            color = SheetMuted,
            fontSize = 12.sp,
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
        )
        for (row in rows) {
            Column(Modifier.fillMaxWidth().clickable { onPick(row) }.padding(horizontal = 12.dp, vertical = 8.dp)) {
                Row {
                    Text(row.title, color = SheetPaper, fontSize = 14.sp, fontWeight = FontWeight.Bold)
                    Text("  ${row.what}", color = SheetAlert, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Text(row.line, color = SheetMuted, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        Text(
            "Codes are shown as received. A code set by mistake or in a ground test is listed too.",
            color = SheetMuted,
            fontSize = 10.sp,
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
        )
    }
}

/** One short credit line. The (i) opens every credit. */
@Composable
fun Credits(style: MapStyle, feed: String?, feedLicences: String, feedLinks: List<CreditLink>, radar: Boolean, modifier: Modifier = Modifier, onAbout: () -> Unit) {
    var open by remember { mutableStateOf(false) }
    val context = LocalContext.current
    BackHandler(enabled = open) { open = false }
    if (open) {
        SwipeSheet("credits", onDismiss = { open = false }, modifier = modifier) {
            SheetTitle("Credits", null, {}, { open = false })
            Spacer(Modifier.height(4.dp))
            SheetScroll {
                val lines = listOf(
                    "Map: ${style.credit}" + if (style == MapStyle.SATELLITE) " · CC BY-NC-SA 4.0, non-commercial" else "",
                    feedLicences,
                    "Routes: VRS standing data (CC0), served by the Skytrace backend" + RouteSource.snapshotLabel.let { if (it.isBlank()) "" else ", snapshot $it" },
                    "Expected destinations and landing times: predictions by the Skytrace backend, from flights it heard before under the same flight number and from VRS standing data (CC0). Not a schedule",
                    "Airline codes for flight numbers: VRS standing data (CC0)",
                    "Airports: OurAirports (public domain)",
                    "Weather: METAR from the NOAA Aviation Weather Center (public domain), fetched and decoded by the Skytrace backend",
                    "Aircraft photos: Planespotters.net photo API. Each photo is © its photographer, named under it; tap a photo to open it there",
                    "Aircraft icons based on Pinhead by Quincy Morgan (CC0 1.0)",
                )
                for (line in lines) {
                    Text(line, color = SheetPaper, fontSize = 12.sp, lineHeight = 17.sp, modifier = Modifier.padding(vertical = 3.dp))
                    if (line != feedLicences) continue
                    // Under the feeds: each one's site and the licence its data is under, to open.
                    for (link in feedLinks) {
                        Text(
                            "${link.label} ↗",
                            color = SheetGold,
                            fontSize = 12.sp,
                            lineHeight = 17.sp,
                            modifier = Modifier
                                .clickable(onClickLabel = "Open ${link.label}") { runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(link.url))) } }
                                .padding(start = 10.dp, top = 2.dp, bottom = 2.dp),
                        )
                    }
                }
                // RainViewer asks for this credit with a link back to its site.
                Text(
                    "Weather radar: $RADAR_CREDIT · rainviewer.com ↗ · free for personal and educational use",
                    color = SheetGold,
                    fontSize = 12.sp,
                    lineHeight = 17.sp,
                    modifier = Modifier
                        .clickable { runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(RADAR_SITE))) } }
                        .padding(vertical = 3.dp),
                )
            }
            Spacer(Modifier.height(6.dp))
            Text("About and server address", color = SheetGold, fontSize = 13.sp, fontWeight = FontWeight.Bold, modifier = Modifier.clickable { open = false; onAbout() }.padding(vertical = 6.dp))
        }
    } else {
        val satellite = style == MapStyle.SATELLITE
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = if (satellite) 6.dp else 0.dp)
                .clip(RoundedCornerShape(14.dp))
                .background(SheetPanel)
                .clickable { open = true }
                .padding(start = 12.dp, top = if (satellite) 6.dp else 4.dp, bottom = if (satellite) 6.dp else 4.dp),
        ) {
            Text(
                style.credit.substringBefore(" · ") + (feed?.let { " · $it" } ?: "") + (if (radar) " · $RADAR_CREDIT" else ""),
                color = Color(0xC7E8EEF6),
                fontSize = if (style == MapStyle.SATELLITE) 10.sp else 11.sp,
                lineHeight = 13.sp,
                // Every credit stays readable: EOX requires its full attribution whenever the imagery is shown, and a
                // feed's name must not be cut off on a narrow phone. The line wraps as far as it needs.
                modifier = Modifier.weight(1f),
            )
            Text(
                "ⓘ",
                color = SheetPaper,
                fontSize = 18.sp,
                modifier = Modifier.clickable { open = true }.padding(horizontal = 8.dp, vertical = 2.dp),
            )
        }
    }
}

@Composable
private fun WeatherBlock(weather: Weather?, now: Long) {
    if (weather == null) return
    Row(verticalAlignment = Alignment.Bottom) {
        Text(weather.temperatureC?.let { "$it°C" } ?: "—", color = SheetPaper, fontSize = 26.sp, fontWeight = FontWeight.Bold)
        Spacer(Modifier.width(10.dp))
        Column {
            Text(weather.conditions, color = SheetPaper, fontSize = 14.sp, fontWeight = FontWeight.Bold)
            Text("Report ${ageText(weather.ageMin(now))}", color = SheetMuted, fontSize = 11.sp)
        }
    }
    Spacer(Modifier.height(4.dp))
    SheetFact("Wind", weather.wind)
    weather.pressure?.let { SheetFact("Pressure", it) }
    if (weather.dewPointC != null) {
        SheetFact("Dew point", "${weather.dewPointC}°C" + (weather.humidityPct?.let { " · $it% humidity" } ?: ""))
    }
    Spacer(Modifier.height(4.dp))
    Text(weather.raw, color = SheetMuted, fontSize = 10.sp, fontFamily = FontFamily.Monospace, lineHeight = 13.sp)
    Text(weatherCredit(weather), color = SheetMuted, fontSize = 10.sp, lineHeight = 13.sp, modifier = Modifier.padding(top = 2.dp))
}
