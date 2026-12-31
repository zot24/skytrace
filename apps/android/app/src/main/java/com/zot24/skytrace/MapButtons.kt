package com.zot24.skytrace

import android.os.SystemClock
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.sin

/** Room [buttons] of the map's buttons need between the header and the bottom sheet, margins included. */
fun mapButtonsHeight(buttons: Int): Dp = 48.dp * buttons + 10.dp * (buttons - 1) + 16.dp

/** How long a failure note stays up. The button keeps its gold ring until a reply comes. */
private const val NOTE_MS = 5_000L

/** The line beside the refresh button, or null for none. [nowMs] is on [SystemClock.elapsedRealtime]. */
fun refreshNote(state: RefreshState, nowMs: Long): String? = when (state) {
    is RefreshState.Held -> {
        val seconds = (state.atMs - nowMs + 999L) / 1_000L
        if (seconds > 0L) "Retrying in $seconds s" else "Retrying…"
    }
    RefreshState.Failed -> "Couldn't load aircraft"
    else -> null
}

/**
 * Round buttons over the map, bottom right, above whatever sheet is open. The location button is nearest the thumb.
 * [onRefresh] and [onPast] are null where there is nothing live to refresh, or no past to play back.
 */
@Composable
fun MapButtons(
    refresh: RefreshState,
    onRefresh: (() -> Unit)?,
    onPast: (() -> Unit)?,
    locate: LocateState,
    onLocate: () -> Unit,
    onLocateSettings: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Column(modifier, horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(10.dp)) {
        if (onPast != null) ButtonRow(null, null, null) { RoundButton("Playback", null, SheetLine, onPast) { pastGlyph(SheetPaper) } }
        if (onRefresh != null) RefreshRow(refresh, onRefresh)
        LocateRow(locate, onLocate, onLocateSettings)
    }
}

@Composable
private fun LocateRow(state: LocateState, onLocate: () -> Unit, onSettings: () -> Unit) {
    val note = locateNote(state)
    val centred = state is LocateState.Centred
    val alpha = if (state == LocateState.Finding) pulse() else 1f
    ButtonRow(note?.first, note?.second, onSettings.takeIf { note?.second != null }) {
        RoundButton(
            description = "Show my location",
            state = when (state) {
                LocateState.Finding -> "Finding"
                is LocateState.Centred -> "Centred"
                LocateState.NotAllowed -> "Not allowed"
                LocateState.Off -> "Location off"
                LocateState.NoFix -> "No fix"
                LocateState.Idle -> null
            },
            ring = if (centred) SheetGold else SheetLine,
            onClick = onLocate,
        ) {
            val tint = when (state) {
                is LocateState.Centred -> SheetGold
                LocateState.Finding -> SheetPaper.copy(alpha = alpha)
                LocateState.Idle -> SheetPaper
                else -> SheetMuted
            }
            locateGlyph(tint, filled = centred)
        }
    }
}

/** Composed only while something runs, so an idle button asks for no frames. */
@Composable
private fun spin(): Float {
    val transition = rememberInfiniteTransition(label = "spin")
    val angle by transition.animateFloat(0f, 360f, infiniteRepeatable(tween(900, easing = LinearEasing)), label = "spin-angle")
    return angle
}

@Composable
private fun pulse(): Float {
    val transition = rememberInfiniteTransition(label = "pulse")
    val alpha by transition.animateFloat(1f, 0.3f, infiniteRepeatable(tween(600), RepeatMode.Reverse), label = "pulse-alpha")
    return alpha
}

@Composable
private fun RefreshRow(state: RefreshState, onRefresh: () -> Unit) {
    var now by remember { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    var failedNote by remember { mutableStateOf(false) }
    LaunchedEffect(state) {
        if (state == RefreshState.Failed) {
            failedNote = true
            delay(NOTE_MS)
            failedNote = false
        }
        while (state is RefreshState.Held) {
            now = SystemClock.elapsedRealtime()
            delay(250L)
        }
    }
    val note = refreshNote(state, now)?.takeIf { state != RefreshState.Failed || failedNote }
    val busy = state == RefreshState.Busy
    val angle = if (busy) spin() else 0f
    val failed = state == RefreshState.Failed
    ButtonRow(note, null, null) {
        RoundButton(
            description = "Refresh aircraft",
            state = when (state) {
                RefreshState.Busy -> "Loading"
                is RefreshState.Held -> "Waiting"
                RefreshState.Failed -> "Failed"
                RefreshState.Idle -> null
            },
            ring = if (failed) SheetGold else SheetLine,
            onClick = onRefresh,
        ) {
            val tint = when {
                busy || failed -> SheetGold
                state is RefreshState.Held -> SheetMuted
                else -> SheetPaper
            }
            if (busy) rotate(angle) { refreshGlyph(tint) } else refreshGlyph(tint)
        }
    }
}

/** A note pill, with an optional action, to the left of a button. */
@Composable
internal fun ButtonRow(note: String?, action: String?, onAction: (() -> Unit)?, button: @Composable () -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        if (note != null) {
            Row(
                Modifier
                    .widthIn(max = 260.dp)
                    .clip(RoundedCornerShape(999.dp))
                    .background(SheetPanel)
                    .border(1.dp, SheetLine, RoundedCornerShape(999.dp))
                    .padding(horizontal = 12.dp, vertical = 7.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(note, color = SheetPaper, fontSize = 12.sp, maxLines = 2, modifier = Modifier.weight(1f, fill = false))
                if (action != null && onAction != null) {
                    Text(
                        action,
                        color = SheetGold,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Bold,
                        modifier = Modifier
                            .padding(start = 4.dp)
                            .clip(RoundedCornerShape(999.dp))
                            .clickable(onClick = onAction)
                            .padding(horizontal = 6.dp, vertical = 4.dp),
                    )
                }
            }
            Spacer(Modifier.width(8.dp))
        }
        button()
    }
}

@Composable
internal fun RoundButton(
    description: String,
    state: String?,
    ring: Color,
    onClick: () -> Unit,
    glyph: DrawScope.() -> Unit,
) {
    Box(
        Modifier
            .size(48.dp)
            .clip(CircleShape)
            .background(SheetPanel)
            .border(1.dp, ring, CircleShape)
            .clickable(onClick = onClick)
            .semantics {
                contentDescription = description
                role = Role.Button
                if (state != null) stateDescription = state
            },
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.size(24.dp)) { glyph() }
    }
}

/** A crosshair: a ring with four ticks, and a dot in it once the map is centred on the phone. */
private fun DrawScope.locateGlyph(tint: Color, filled: Boolean) {
    val stroke = 2.dp.toPx()
    drawCircle(tint, radius = 6.5.dp.toPx(), center = center, style = Stroke(stroke))
    val inner = 8.5.dp.toPx()
    val outer = 11.dp.toPx()
    for (k in 0 until 4) {
        val a = k * PI / 2.0
        val dx = cos(a).toFloat()
        val dy = sin(a).toFloat()
        drawLine(tint, Offset(center.x + dx * inner, center.y + dy * inner), Offset(center.x + dx * outer, center.y + dy * outer), stroke, StrokeCap.Round)
    }
    if (filled) drawCircle(tint, radius = 3.dp.toPx(), center = center)
}

/** A clock whose rim runs backwards: the arrow is at its left end. */
private fun DrawScope.pastGlyph(tint: Color) {
    val r = 8.dp.toPx()
    val stroke = Stroke(2.dp.toPx(), cap = StrokeCap.Round)
    drawArc(tint, startAngle = 200f, sweepAngle = 310f, useCenter = false, topLeft = Offset(center.x - r, center.y - r), size = androidx.compose.ui.geometry.Size(2 * r, 2 * r), style = stroke)
    val tip = Offset(center.x + r * cos(Math.toRadians(200.0)).toFloat(), center.y + r * sin(Math.toRadians(200.0)).toFloat())
    val head = 4.dp.toPx()
    drawLine(tint, tip, Offset(tip.x - head * 0.5f, tip.y - head), 2.dp.toPx(), StrokeCap.Round)
    drawLine(tint, tip, Offset(tip.x + head, tip.y - head * 0.35f), 2.dp.toPx(), StrokeCap.Round)
    drawLine(tint, center, Offset(center.x, center.y - 4.5.dp.toPx()), 2.dp.toPx(), StrokeCap.Round)
    drawLine(tint, center, Offset(center.x + 3.5.dp.toPx(), center.y + 1.5.dp.toPx()), 2.dp.toPx(), StrokeCap.Round)
}

/** A circular arrow, open at the top right. */
private fun DrawScope.refreshGlyph(tint: Color) {
    val r = 7.dp.toPx()
    val stroke = 2.dp.toPx()
    val start = 30f
    val sweep = 290f
    drawArc(
        tint,
        startAngle = start,
        sweepAngle = sweep,
        useCenter = false,
        topLeft = Offset(center.x - r, center.y - r),
        size = androidx.compose.ui.geometry.Size(2 * r, 2 * r),
        style = Stroke(stroke, cap = StrokeCap.Round),
    )
    val end = Math.toRadians((start + sweep).toDouble())
    val tip = Offset(center.x + r * cos(end).toFloat(), center.y + r * sin(end).toFloat())
    // Clockwise along the arc, and out from the centre.
    val along = Offset(-sin(end).toFloat(), cos(end).toFloat())
    val out = Offset(cos(end).toFloat(), sin(end).toFloat())
    val head = 3.6.dp.toPx()
    val arrow = Path().apply {
        moveTo(tip.x + along.x * head, tip.y + along.y * head)
        lineTo(tip.x + out.x * head - along.x * head * 0.2f, tip.y + out.y * head - along.y * head * 0.2f)
        lineTo(tip.x - out.x * head - along.x * head * 0.2f, tip.y - out.y * head - along.y * head * 0.2f)
        close()
    }
    drawPath(arrow, tint)
}
