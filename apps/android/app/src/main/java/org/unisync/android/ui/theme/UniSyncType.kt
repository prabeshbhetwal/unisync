package org.unisync.android.ui.theme

import androidx.compose.material3.Typography
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp

/*
 * Typography — DESIGN.md §4 with the Android M3 mapping from tokens.json
 * `typography.platformMap.android_m3` (micro/caption 10–11 sp, footnote 12, body 14,
 * bodyLarge 16, label 14, titleSmall 14, title 16, titleLarge 22, display 24).
 * Tabular numbers (`tnum`) are enabled wherever digits change (time, size, PIN).
 */

private const val TNUM = "tnum"

/** `micro` — pills, kbd hints, tier badges (callers apply `.uppercase()`). */
val UniSyncMicro = TextStyle(
    fontSize = 10.sp,
    lineHeight = 14.sp,
    fontWeight = FontWeight.SemiBold,
    letterSpacing = 0.04.em
)

/** `micro` at a readable size, for section, device and connection status names. */
val UniSyncMicroName = UniSyncMicro.copy(fontSize = 12.sp, lineHeight = 16.sp)

/** `caption` — timestamps, source app, metadata. */
val UniSyncCaption = TextStyle(
    fontSize = 11.sp,
    lineHeight = 16.sp,
    fontWeight = FontWeight.Medium,
    letterSpacing = 0.01.em,
    fontFeatureSettings = TNUM
)

/** `code` — code cards & detail (mono). */
val UniSyncCode = TextStyle(
    fontFamily = FontFamily.Monospace,
    fontSize = 12.5.sp,
    lineHeight = 19.sp,
    fontWeight = FontWeight.Normal
)

/** `pin` — 6-digit pairing PIN (mono, tabular). */
val UniSyncPin = TextStyle(
    fontFamily = FontFamily.Monospace,
    fontSize = 34.sp,
    lineHeight = 40.sp,
    fontWeight = FontWeight.SemiBold,
    letterSpacing = 0.sp,
    fontFeatureSettings = TNUM
)

/** `display` — onboarding headline (Material `headlineSmall` slot). */
val UniSyncDisplay = TextStyle(
    fontSize = 24.sp,
    lineHeight = 32.sp,
    fontWeight = FontWeight.Bold,
    letterSpacing = (-0.022).em
)

val UniSyncTypography = Typography(
    headlineSmall = UniSyncDisplay,
    titleLarge = TextStyle(
        fontSize = 22.sp,
        lineHeight = 28.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.018).em
    ),
    titleMedium = TextStyle(
        fontSize = 16.sp,
        lineHeight = 24.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.014).em
    ),
    titleSmall = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.01).em
    ),
    bodyLarge = TextStyle(
        fontSize = 16.sp,
        lineHeight = 24.sp,
        fontWeight = FontWeight.Normal,
        letterSpacing = (-0.006).em
    ),
    bodyMedium = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.Normal,
        letterSpacing = (-0.003).em
    ),
    bodySmall = TextStyle(
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Normal
    ),
    labelLarge = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.Medium,
        letterSpacing = (-0.003).em
    ),
    labelMedium = TextStyle(
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Medium
    ),
    labelSmall = UniSyncCaption
)
