package com.zot24.skytrace

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.em

private val scheme = darkColorScheme(
    background = Color(0xFF07090C),
    surface = Color(0xFF080B10),
    primary = Color(0xFFE6B15A),
    onBackground = Color(0xFFE8EEF6),
    onSurface = Color(0xFFE8EEF6),
)

/**
 * Text that names no style takes Material's body style, whose lines are 24 sp apart whatever the font size. The app
 * sets its own sizes, mostly 10 to 14 sp, so a two-line caption came out with a blank line's worth of air between
 * its lines and every sheet stood taller than it needed to. Here the line height follows the font size instead.
 */
private val type = Typography().let { it.copy(bodyLarge = it.bodyLarge.copy(lineHeight = 1.4.em)) }

@Composable
fun SkytraceTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = scheme, typography = type, content = content)
}
