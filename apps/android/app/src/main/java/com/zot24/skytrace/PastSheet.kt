package com.zot24.skytrace

import android.app.DatePickerDialog
import android.app.TimePickerDialog
import android.content.Context
import android.content.Intent
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Calendar
import java.util.Locale
import java.util.TimeZone

private const val HOUR_MS = 3_600_000L
private val Round = RoundedCornerShape(999.dp)

/** Opens the system's date picker, on the days that can be played. */
private fun pickDate(context: Context, period: PastPeriod, tMs: Long, onPicked: (Long) -> Unit) {
    val at = Calendar.getInstance().apply { timeInMillis = tMs }
    DatePickerDialog(
        context,
        android.R.style.Theme_DeviceDefault_Dialog_Alert,
        { _, year, month, day -> onPicked((at.clone() as Calendar).apply { set(year, month, day) }.timeInMillis) },
        at.get(Calendar.YEAR),
        at.get(Calendar.MONTH),
        at.get(Calendar.DAY_OF_MONTH),
    ).apply {
        datePicker.minDate = period.fromMs
        datePicker.maxDate = period.toMs - 1
    }.show()
}

private fun pickTime(context: Context, tMs: Long, onPicked: (Long) -> Unit) {
    val at = Calendar.getInstance().apply { timeInMillis = tMs }
    TimePickerDialog(
        context,
        android.R.style.Theme_DeviceDefault_Dialog_Alert,
        { _, hour, minute ->
            onPicked(
                (at.clone() as Calendar).apply {
                    set(Calendar.HOUR_OF_DAY, hour)
                    set(Calendar.MINUTE, minute)
                    set(Calendar.SECOND, 0)
                    set(Calendar.MILLISECOND, 0)
                }.timeInMillis,
            )
        },
        at.get(Calendar.HOUR_OF_DAY),
        at.get(Calendar.MINUTE),
        true,
    ).show()
}

private fun shareMoment(context: Context, vm: SkyViewModel) {
    val t = vm.past.tMs
    val moment = "${pastClock(t)}, ${pastDay(t)} (${TimeZone.getDefault().getDisplayName(TimeZone.getDefault().inDaylightTime(java.util.Date(t)), TimeZone.SHORT, Locale.US)})"
    val send = Intent(Intent.ACTION_SEND)
        .setType("text/plain")
        .putExtra(Intent.EXTRA_TEXT, "The map at $moment on Skytrace: ${vm.momentLink()}")
    runCatching { context.startActivity(Intent.createChooser(send, "Share this moment")) }
}

/** Where a playback begins: a few moments one tap away, or a date and a time in the phone's own zone. */
@Composable
fun PastChooser(period: PastPeriod, now: Long, onPlay: (Long) -> Unit, onClose: () -> Unit, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    var at by remember { mutableLongStateOf(nearestMoment(period, now - HOUR_MS)) }
    SwipeSheet("past-chooser", onDismiss = onClose, modifier = modifier) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("Playback", color = SheetPaper, fontSize = 20.sp, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
            Text("×", color = SheetMuted, fontSize = 26.sp, modifier = Modifier.clickable(onClick = onClose).semantics { contentDescription = "Close playback" })
        }
        Text("The map as it was, played on from a moment you choose. Times are this phone's.", color = SheetPaper, fontSize = 13.sp, lineHeight = 18.sp)
        Spacer(Modifier.height(12.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Field("Date", pastDay(at), Modifier.weight(1.5f)) { pickDate(context, period, at) { at = it } }
            Field("Time", pastClock(at), Modifier.weight(1f)) { pickTime(context, at) { at = it } }
            Pill("Play", filled = true, Modifier.align(Alignment.CenterVertically)) { onPlay(at) }
        }
        Spacer(Modifier.height(10.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Pill("1 hour ago", small = true) { onPlay(now - HOUR_MS) }
            Pill("Yesterday", small = true) { onPlay(daysOn(now, -1)) }
            Pill("A week ago", small = true) { onPlay(daysOn(now, -7)) }
        }
        Spacer(Modifier.height(12.dp))
        SheetScroll {
            Text(periodText(period), color = SheetMuted, fontSize = 11.sp, lineHeight = 15.sp)
            if (period.archived) Text(ARCHIVE_CAPTION, color = SheetMuted, fontSize = 10.sp, lineHeight = 13.sp, modifier = Modifier.padding(top = 4.dp))
        }
    }
}

/** The controls of the past, over the map that shows it, with the picked aircraft above them. */
@Composable
fun PastSheet(vm: SkyViewModel, modifier: Modifier = Modifier) {
    val past = vm.past
    val period = past.period ?: return
    val context = LocalContext.current
    // The clock runs only while playing and while these controls are on the screen: see playedMs for the app in the background.
    LaunchedEffect(past.playing) {
        if (!past.playing) return@LaunchedEffect
        var last = withFrameNanos { it }
        while (true) {
            val now = withFrameNanos { it }
            val ms = (now - last) / 1_000_000L
            last += ms * 1_000_000L
            past.advance(playedMs(ms))
        }
    }
    val t = past.tMs
    val day = dayOf(t)
    Column(
        modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .background(SheetPanel)
            .border(1.dp, SheetGold, RoundedCornerShape(16.dp))
            .padding(horizontal = 16.dp, vertical = 12.dp),
    ) {
        if (past.hex != null) PastAircraft(vm)
        Row(verticalAlignment = Alignment.CenterVertically) {
            // At a minute a second the seconds are a blur.
            Text(
                pastClock(t, seconds = !past.playing || past.speed < 60),
                color = SheetPaper,
                fontSize = 26.sp,
                fontWeight = FontWeight.Bold,
                maxLines = 1,
                modifier = Modifier.clickable(onClickLabel = "Choose a time") { pickTime(context, t, past::seek) },
            )
            Column(Modifier.weight(1f).padding(start = 10.dp)) {
                Text(
                    "PLAYBACK",
                    color = SheetInk,
                    fontSize = 10.sp,
                    lineHeight = 12.sp,
                    fontWeight = FontWeight.Bold,
                    letterSpacing = 1.sp,
                    modifier = Modifier.clip(RoundedCornerShape(3.dp)).background(SheetGold).padding(horizontal = 5.dp, vertical = 1.dp),
                )
                Text(
                    pastDay(t),
                    color = SheetPaper,
                    fontSize = 13.sp,
                    maxLines = 1,
                    softWrap = false,
                    modifier = Modifier.clickable(onClickLabel = "Choose a date") { pickDate(context, period, t, past::seek) }.padding(top = 2.dp),
                )
            }
            Pill("Back to live", bright = true, small = true) { vm.leavePast() }
        }
        val minutes = ((day.toMs - day.fromMs) / 60_000L).toInt()
        val scrubber = @Composable { place: Modifier ->
            Slider(
                value = ((t - day.fromMs).toFloat() / (day.toMs - day.fromMs)).coerceIn(0f, 1f),
                onValueChange = { past.seek(day.fromMs + (it * (minutes - 1)).toLong() * 60_000L) },
                colors = SliderDefaults.colors(thumbColor = SheetGold, activeTrackColor = SheetGold, inactiveTrackColor = Color(0x33FFFFFF)),
                modifier = place.semantics {
                    contentDescription = "Time of the day"
                    stateDescription = "${pastClock(t)}, ${pastDay(t)}"
                },
            )
        }
        val play = @Composable { Pill(if (past.playing) "Pause" else "Play", filled = true) { past.toggle() } }
        if (past.hex != null) {
            // An aircraft's card takes room: the controls keep what a playback needs, and the map stays in sight.
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                play()
                scrubber(Modifier.weight(1f))
            }
        } else {
            scrubber(Modifier.fillMaxWidth())
            RecordedStrip(period, day)
            Row(Modifier.fillMaxWidth().padding(top = 2.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                for (hour in listOf("00", "06", "12", "18", "24")) Text(hour, color = SheetMuted, fontSize = 10.sp, lineHeight = 12.sp)
            }
            Spacer(Modifier.height(8.dp))
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                play()
                Pill("${past.speed}×", label = "Playback speed ${past.speed} times. Tap to change.") { past.faster() }
                Spacer(Modifier.weight(1f))
                Pill("‹", label = "The day before", enabled = day.fromMs > period.fromMs) { past.seek(daysOn(t, -1)) }
                Pill("›", label = "The day after", enabled = day.toMs < period.toMs) { past.seek(daysOn(t, 1)) }
                Pill("Share") { shareMoment(context, vm) }
            }
        }
        val said = when {
            past.failing -> "The server is not answering. Trying again."
            past.note != null -> past.note
            past.waiting -> "Loading the tracks…"
            else -> sampleText(past.shown?.oneIn ?: 1)
        }
        // Its line is kept while it says nothing, so the sheet does not jump as tracks come and go.
        // Opened by a link, nothing before this has said whose tracks these are. A picked aircraft's card says it itself.
        val archived = past.shown?.archived == true
        if (said != null || past.hex == null) Text(said ?: if (archived) ARCHIVE_NOTICE else "", color = SheetMuted, fontSize = 11.sp, lineHeight = 14.sp, minLines = if (archived) 2 else 1, modifier = Modifier.padding(top = 6.dp))
    }
}

/** What is known of the picked aircraft at the moment, and the way to its flight. */
@Composable
private fun ColumnScope.PastAircraft(vm: SkyViewModel) {
    val past = vm.past
    val hex = past.hex ?: return
    val plane = past.plane()
    val track = past.track()
    val leg = past.flight?.leg
    val context = LocalContext.current
    Row(verticalAlignment = Alignment.CenterVertically) {
        val name = listOf(plane?.callsign, leg?.callsign, plane?.reg, leg?.reg).firstOrNull { !it.isNullOrBlank() } ?: hex.uppercase(Locale.US)
        Text(name, color = SheetPaper, fontSize = 20.sp, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        if (track != null && leg != null) {
            Text("Share", color = SheetPaper, fontSize = 13.sp, fontWeight = FontWeight.Bold, modifier = Modifier.clickable { shareMoment(context, vm) }.padding(horizontal = 8.dp, vertical = 6.dp))
            Text(
                "Its flight ▶",
                color = SheetGold,
                fontSize = 13.sp,
                fontWeight = FontWeight.Bold,
                modifier = Modifier.clickable { vm.openPastFlight(leg, track.source) }.padding(horizontal = 12.dp, vertical = 6.dp),
            )
        }
        Text("×", color = SheetMuted, fontSize = 26.sp, modifier = Modifier.clickable { past.pick(null) }.semantics { contentDescription = "Close aircraft" })
    }
    SheetScroll(0.22f) {
        val facts = listOf(plane?.typeCode ?: leg?.type, plane?.reg?.ifBlank { leg?.reg } ?: leg?.reg, hex.uppercase(Locale.US), track?.source?.takeIf { it != SOURCE_NAME })
        Text(facts.filter { !it.isNullOrBlank() }.joinToString(" · "), color = SheetPaper, fontSize = 13.sp)
        leg?.let {
            val summary = legSummary(it, System.currentTimeMillis())
            Text("${summary.route} · ${summary.date} · ${summary.duration}", color = SheetPaper, fontSize = 13.sp)
        }
        if (plane == null) {
            Text(if (past.shown == null) "Loading…" else "No receiver heard it at this moment.", color = SheetGold, fontSize = 13.sp, modifier = Modifier.padding(vertical = 8.dp))
        } else {
            Row(Modifier.fillMaxWidth().padding(vertical = 8.dp)) {
                val feet = java.text.NumberFormat.getIntegerInstance(Locale.US).format(plane.altFt.toLong())
                ReplayNumber(Modifier.weight(1f), "Altitude", if (plane.ground) "On ground" else "$feet ft", TextAlign.Start)
                ReplayNumber(Modifier.weight(1f), "Ground speed", "${plane.gsKt.toInt()} kt", TextAlign.Center)
                ReplayNumber(Modifier.weight(1f), "Heading", courseText(plane), TextAlign.End)
            }
        }
        if (track != null && track.source == ARCHIVE_NAME) Text(ARCHIVE_CAPTION, color = SheetMuted, fontSize = 10.sp, lineHeight = 13.sp)
    }
    Spacer(Modifier.height(8.dp))
    Spacer(Modifier.fillMaxWidth().height(1.dp).background(SheetLine))
    Spacer(Modifier.height(8.dp))
}

/** Under the scrubber: the part of its day that was recorded. */
@Composable
private fun RecordedStrip(period: PastPeriod, day: PastSpan) {
    Canvas(Modifier.fillMaxWidth().height(3.dp).semantics { contentDescription = "Gold where something was recorded" }) {
        val round = CornerRadius(size.height / 2)
        fun x(t: Long) = size.width * ((t.coerceIn(day.fromMs, day.toMs) - day.fromMs).toFloat() / (day.toMs - day.fromMs))
        fun bar(from: Long, to: Long, color: Color) {
            if (x(to) > x(from)) drawRoundRect(color, Offset(x(from), 0f), Size(x(to) - x(from), size.height), round)
        }
        bar(day.fromMs, day.toMs, Color(0x22FFFFFF))
        // The recorded stretches are what the holes leave.
        var from = period.fromMs
        for (hole in period.holes.sortedBy { it.fromMs } + PastSpan(period.toMs, period.toMs)) {
            bar(from, hole.fromMs, SheetGold.copy(alpha = 0.7f))
            from = hole.toMs
        }
    }
}

@Composable
private fun Field(label: String, value: String, modifier: Modifier, onClick: () -> Unit) {
    Column(
        modifier
            .clip(RoundedCornerShape(10.dp))
            .border(1.dp, SheetLine, RoundedCornerShape(10.dp))
            .clickable(onClickLabel = "Choose the ${label.lowercase(Locale.US)}", onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 7.dp),
    ) {
        Text(label, color = SheetMuted, fontSize = 11.sp, lineHeight = 13.sp)
        Text(value, color = SheetPaper, fontSize = 16.sp, fontWeight = FontWeight.Bold, maxLines = 1)
    }
}

@Composable
private fun Pill(
    text: String,
    filled: Boolean = false,
    modifier: Modifier = Modifier,
    label: String? = null,
    bright: Boolean = false,
    enabled: Boolean = true,
    small: Boolean = false,
    onClick: () -> Unit,
) {
    val shape = modifier.clip(Round).let { if (filled) it.background(SheetGold) else it.border(1.dp, if (bright) SheetGold else SheetLine, Round) }
    Text(
        text,
        color = if (filled) SheetInk else if (enabled) SheetPaper else SheetMuted.copy(alpha = 0.5f),
        fontSize = if (small) 13.sp else 14.sp,
        fontWeight = FontWeight.Bold,
        maxLines = 1,
        modifier = shape
            .clickable(enabled = enabled, onClick = onClick)
            .let { if (label == null) it else it.semantics { contentDescription = label } }
            .padding(horizontal = if (filled) 20.dp else if (small) 12.dp else 14.dp, vertical = 8.dp),
    )
}
