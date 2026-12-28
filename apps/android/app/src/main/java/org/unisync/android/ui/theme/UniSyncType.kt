package org.unisync.android.ui.theme

import androidx.compose.material3.Typography
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

/** Android typography and tabular figures for changing numbers. */
private const val TNUM = "tnum"

/** `micro` — pills, kbd hints, tier badges. */
val UniSyncMicro = TextStyle(
    fontSize = 12.sp,
    lineHeight = 16.sp,
    fontWeight = FontWeight.SemiBold
)

/** `micro` at a readable size, for section, device and connection status names. */
val UniSyncMicroName = UniSyncMicro

/** `caption` — timestamps, source app, metadata. */
val UniSyncCaption = TextStyle(
    fontSize = 12.sp,
    lineHeight = 16.sp,
    fontWeight = FontWeight.Medium,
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
    fontWeight = FontWeight.SemiBold
)

val UniSyncTypography = Typography(
    headlineSmall = UniSyncDisplay,
    headlineMedium = UniSyncDisplay.copy(fontSize = 28.sp, lineHeight = 34.sp),
    headlineLarge = UniSyncDisplay.copy(fontSize = 32.sp, lineHeight = 40.sp),
    titleLarge = TextStyle(
        fontSize = 22.sp,
        lineHeight = 28.sp,
        fontWeight = FontWeight.SemiBold
    ),
    titleMedium = TextStyle(
        fontSize = 16.sp,
        lineHeight = 24.sp,
        fontWeight = FontWeight.SemiBold
    ),
    titleSmall = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.SemiBold
    ),
    bodyLarge = TextStyle(
        fontSize = 16.sp,
        lineHeight = 24.sp,
        fontWeight = FontWeight.Normal
    ),
    bodyMedium = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.Normal
    ),
    bodySmall = TextStyle(
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Normal
    ),
    labelLarge = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.Medium
    ),
    labelMedium = TextStyle(
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Medium
    ),
    labelSmall = UniSyncCaption
)
