package com.zot24.skytrace

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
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
import androidx.compose.runtime.remember
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * The controls of a replayed flight: where the aircraft was at the scrubber's moment, the scrubber, play or
 * pause, and the speed. The track and the moving aircraft are on the map. Closing it brings the live sheet back.
 */
@Composable
fun ReplaySheet(vm: SkyViewModel, replay: Replay, modifier: Modifier = Modifier) {
    val play = vm.playback ?: return
    val leg = replay.leg
    // The clock runs only while playing and while this sheet is on screen: see playedMs for the app in the background.
    LaunchedEffect(leg.id, play.playing) {
        if (!play.playing) return@LaunchedEffect
        var last = withFrameNanos { it }
        while (true) {
            val now = withFrameNanos { it }
            val ms = (now - last) / 1_000_000L
            // Whole milliseconds are handed over and the rest is kept, so the speed does not drift.
            last += ms * 1_000_000L
            vm.replayAdvance(playedMs(ms))
        }
    }
    val summary = remember(leg.id) { legSummary(leg, System.currentTimeMillis()) }
    val frame = vm.replayFrame()
    val readout = frame?.let { playbackReadout(it) }
    val clock = remember { SimpleDateFormat("HH:mm", Locale.US) }
    SwipeSheet("replay-${leg.id}", onDismiss = { vm.closeReplay() }, modifier = modifier) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                "Replay · ${leg.callsign.ifBlank { leg.reg.ifBlank { leg.hex.uppercase(Locale.US) } }}",
                color = SheetPaper,
                fontSize = 20.sp,
                fontWeight = FontWeight.Bold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Text("×", color = SheetMuted, fontSize = 26.sp, modifier = Modifier.clickable { vm.closeReplay() }.semantics { contentDescription = "Close replay" })
        }
        Text(
            "${summary.route} · ${summary.date} · ${summary.duration} · ${summary.status}" + if (leg.archived) " · ${leg.source}" else "",
            color = SheetPaper,
            fontSize = 13.sp,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        // How the flight is known, where that is not by Skytrace hearing it: a landing nobody heard, a flight from the archive.
        landingNotice(leg)?.let { Text(it, color = SheetGold, fontSize = 11.sp, modifier = Modifier.padding(top = 2.dp)) }
        if (leg.archived) Text(ARCHIVE_REPLAY_NOTE, color = SheetMuted, fontSize = 10.sp, lineHeight = 13.sp, modifier = Modifier.padding(top = 2.dp))
        Spacer(Modifier.height(10.dp))
        Row(Modifier.fillMaxWidth()) {
            ReplayNumber(Modifier.weight(1f), "Time", readout?.time ?: "—", TextAlign.Start)
            ReplayNumber(Modifier.weight(1f), "Altitude", readout?.altitude ?: "—", TextAlign.Center)
            ReplayNumber(Modifier.weight(1f), "Ground speed", readout?.speed ?: "—", TextAlign.End)
        }
        Slider(
            value = play.fraction,
            onValueChange = vm::replaySeek,
            colors = SliderDefaults.colors(thumbColor = SheetGold, activeTrackColor = SheetGold, inactiveTrackColor = Color(0x33FFFFFF)),
            modifier = Modifier.fillMaxWidth().semantics { contentDescription = "Position in the flight" },
        )
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(clock.format(Date(play.startMs)), color = SheetMuted, fontSize = 11.sp)
            Text(clock.format(Date(play.endMs)), color = SheetMuted, fontSize = 11.sp)
        }
        readout?.note?.let { Text(it, color = SheetMuted, fontSize = 11.sp, modifier = Modifier.padding(top = 2.dp)) }
        Spacer(Modifier.height(10.dp))
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                when {
                    play.playing -> "Pause"
                    play.atEnd -> "Play again"
                    else -> "Play"
                },
                color = SheetInk,
                fontWeight = FontWeight.Bold,
                fontSize = 14.sp,
                modifier = Modifier
                    .clip(RoundedCornerShape(999.dp))
                    .background(SheetGold)
                    .clickable { vm.replayToggle() }
                    .padding(horizontal = 20.dp, vertical = 8.dp),
            )
            Spacer(Modifier.width(8.dp))
            Text(
                "${play.speed}× speed",
                color = SheetPaper,
                fontWeight = FontWeight.Bold,
                fontSize = 14.sp,
                modifier = Modifier
                    .clip(RoundedCornerShape(999.dp))
                    .border(1.dp, SheetLine, RoundedCornerShape(999.dp))
                    .clickable { vm.replayFaster() }
                    .semantics { contentDescription = "Playback speed ${play.speed} times. Tap to change." }
                    .padding(horizontal = 16.dp, vertical = 8.dp),
            )
        }
    }
}

@Composable
internal fun ReplayNumber(modifier: Modifier, label: String, value: String, align: TextAlign) {
    val side = when (align) {
        TextAlign.End -> Alignment.End
        TextAlign.Center -> Alignment.CenterHorizontally
        else -> Alignment.Start
    }
    Column(modifier, horizontalAlignment = side) {
        Text(value, color = SheetPaper, fontSize = 18.sp, fontWeight = FontWeight.Bold, textAlign = align, maxLines = 1)
        Text(label, color = SheetMuted, fontSize = 11.sp, textAlign = align)
    }
}
