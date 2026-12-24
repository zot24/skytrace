package com.zot24.skytrace

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val AltitudeInk = SheetGold
private val SpeedInk = Color(0xFF6FA8FF)
private val GridInk = Color(0x14FFFFFF)
private val Gutter = 30.dp
private val PlotHeight = 54.dp

/**
 * Altitude and ground speed over the flight so far: one small chart each, on the same time axis, because the two
 * do not share a scale. A touch or a sideways drag reads out the point under the finger.
 */
@Composable
fun ProfileChart(profile: FlightProfile, modifier: Modifier = Modifier) {
    var scrub by remember(profile.startMs) { mutableStateOf<Float?>(null) }
    val picked = scrub?.let { sampleAt(profile, it) }
    val measurer = rememberTextMeasurer()
    val label = TextStyle(color = SheetMuted, fontSize = 9.sp)
    Column(modifier.fillMaxWidth()) {
        Text(
            picked?.let { profileReadout(it) } ?: "Flight profile · touch to read a point",
            color = if (picked != null) SheetPaper else SheetMuted,
            fontSize = 11.sp,
        )
        val touch = Modifier.pointerInput(profile.startMs) {
            val gutter = Gutter.toPx()
            fun at(px: Float) = ((px - gutter) / (size.width - gutter).coerceAtLeast(1f)).coerceIn(0f, 1f)
            detectTapGestures(onPress = { scrub = at(it.x); tryAwaitRelease(); scrub = null })
        }.pointerInput(profile.startMs) {
            val gutter = Gutter.toPx()
            fun at(px: Float) = ((px - gutter) / (size.width - gutter).coerceAtLeast(1f)).coerceIn(0f, 1f)
            detectHorizontalDragGestures(
                onDragStart = { scrub = at(it.x) },
                onDragEnd = { scrub = null },
                onDragCancel = { scrub = null },
            ) { change, _ ->
                change.consume()
                scrub = at(change.position.x)
            }
        }
        Column(touch) {
            Plot("Altitude · ft", profile, profile.altAxis, AltitudeInk, fill = true, picked, measurer, label) { it.altFt }
            Plot("Ground speed · kt", profile, profile.speedAxis, SpeedInk, fill = false, picked, measurer, label) { it.gsKt }
            // The clock times both charts share.
            Canvas(Modifier.fillMaxWidth().height(12.dp)) {
                val left = Gutter.toPx()
                val width = size.width - left
                for (tick in profile.timeTicks) {
                    val text = measurer.measure(tick.label, label)
                    val x = (left + tick.x * width - text.size.width / 2f).coerceIn(left, size.width - text.size.width)
                    drawText(text, topLeft = Offset(x, 0f))
                }
            }
        }
    }
}

@Composable
private fun Plot(
    title: String,
    profile: FlightProfile,
    axis: Axis,
    ink: Color,
    fill: Boolean,
    picked: ProfileSample?,
    measurer: TextMeasurer,
    label: TextStyle,
    value: (ProfileSample) -> Double,
) {
    Row(Modifier.padding(top = 4.dp)) {
        Text(title, color = SheetMuted, fontSize = 10.sp)
    }
    Canvas(Modifier.fillMaxWidth().height(PlotHeight)) {
        val left = Gutter.toPx()
        val width = size.width - left
        val height = size.height
        fun px(sample: ProfileSample) = Offset(left + sample.x * width, height - axisShare(axis, value(sample)) * height)
        for (tick in axis.ticks) {
            val y = height - axisShare(axis, tick) * height
            drawLine(GridInk, Offset(left, y), Offset(size.width, y), 1.dp.toPx())
            val text = measurer.measure(axisLabel(tick), label)
            // The top and bottom labels sit inside the plot's height instead of spilling over its neighbours.
            val top = (y - text.size.height / 2f).coerceIn(0f, height - text.size.height)
            drawText(text, topLeft = Offset(left - text.size.width - 4.dp.toPx(), top))
        }
        for (run in profile.runs) drawRun(run.map(::px), ink, fill, height)
        if (picked != null) {
            val at = px(picked)
            drawLine(SheetMuted, Offset(at.x, 0f), Offset(at.x, height), 1.dp.toPx())
            drawCircle(SheetInk, 5.dp.toPx(), at)
            drawCircle(ink, 3.5.dp.toPx(), at)
        }
    }
}

private fun DrawScope.drawRun(points: List<Offset>, ink: Color, fill: Boolean, baseline: Float) {
    if (points.isEmpty()) return
    if (points.size == 1) {
        drawCircle(ink, 1.dp.toPx(), points[0])
        return
    }
    val line = Path().apply {
        moveTo(points[0].x, points[0].y)
        for (i in 1 until points.size) lineTo(points[i].x, points[i].y)
    }
    if (fill) {
        val area = Path().apply {
            addPath(line)
            lineTo(points.last().x, baseline)
            lineTo(points[0].x, baseline)
            close()
        }
        drawPath(area, ink.copy(alpha = 0.16f))
    }
    drawPath(line, ink, style = Stroke(2.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
}
