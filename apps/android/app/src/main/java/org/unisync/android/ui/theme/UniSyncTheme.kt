package org.unisync.android.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.foundation.text.selection.TextSelectionColors
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.remember
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp

/** Corner radii — DESIGN.md §5 (`radius.platformMap.android_m3_shapes`). */
val UniSyncShapes = Shapes(
    extraSmall = RoundedCornerShape(4.dp),
    small = RoundedCornerShape(8.dp),
    medium = RoundedCornerShape(12.dp),
    large = RoundedCornerShape(16.dp),
    extraLarge = RoundedCornerShape(28.dp)
)

/** 4-pt spacing grid — DESIGN.md §5 (`spacing`). */
object UniSyncSpacing {
    val half = 2.dp
    val x1 = 4.dp
    val x1_5 = 6.dp
    val x2 = 8.dp
    val x3 = 12.dp
    val x4 = 16.dp
    val x5 = 20.dp
    val x6 = 24.dp
    val x8 = 32.dp
    val x10 = 40.dp
    val x12 = 48.dp
    val x16 = 64.dp

    /** Screen padding (mobile) = 16, card padding = 12, card gap (mobile) = 12. */
    val screen = x4
    val cardPadding = x3
    val cardGap = x3
    val sectionGap = x6
    val hitTarget = 48.dp
}

/** Accessors for the extended token set: `UniSyncTheme.colors.accent.solid`, etc. */
object UniSyncTheme {
    val colors: UniSyncExtendedColors
        @Composable
        @ReadOnlyComposable
        get() = LocalUniSyncColors.current
}

/**
 * Builds the Material 3 [ColorScheme] from the tokens — DESIGN.md §10.1.
 * Dynamic color (Material You) is intentionally NOT used so the 6 accents look
 * identical on every device.
 */
fun buildUniSyncColorScheme(c: UniSyncExtendedColors): ColorScheme {
    val s = c.surface
    val t = c.text
    val a = c.accent
    val danger = c.status.danger
    val info = c.e2ee.syncing
    return if (c.isDark) {
        darkColorScheme(
            primary = a.solid,
            onPrimary = a.onSolid,
            primaryContainer = a.subtle,
            onPrimaryContainer = a.fg,
            inversePrimary = a.fg,
            secondary = a.fg,
            onSecondary = s.canvas,
            secondaryContainer = a.subtle,
            onSecondaryContainer = a.fg,
            tertiary = info.fg,
            onTertiary = s.canvas,
            tertiaryContainer = info.bg,
            onTertiaryContainer = info.fg,
            background = s.canvas,
            onBackground = t.primary,
            surface = s.canvas,
            onSurface = t.primary,
            surfaceVariant = s.overlay,
            onSurfaceVariant = t.secondary,
            surfaceTint = Color.Transparent,
            inverseSurface = t.primary,
            inverseOnSurface = s.canvas,
            error = danger.solid,
            onError = danger.onSolid,
            errorContainer = s.overlay,
            onErrorContainer = danger.fg,
            outline = c.border.default,
            outlineVariant = c.border.subtle,
            scrim = c.scrim,
            surfaceBright = s.floating,
            surfaceDim = s.sunken,
            surfaceContainerLowest = s.sunken,
            surfaceContainerLow = s.base,
            surfaceContainer = s.raised,
            surfaceContainerHigh = s.overlay,
            surfaceContainerHighest = s.floating
        )
    } else {
        lightColorScheme(
            primary = a.solid,
            onPrimary = a.onSolid,
            primaryContainer = a.subtle,
            onPrimaryContainer = a.fg,
            inversePrimary = a.fg,
            secondary = a.fg,
            onSecondary = s.canvas,
            secondaryContainer = a.subtle,
            onSecondaryContainer = a.fg,
            tertiary = info.fg,
            onTertiary = s.raised,
            tertiaryContainer = info.bg,
            onTertiaryContainer = info.fg,
            background = s.canvas,
            onBackground = t.primary,
            surface = s.canvas,
            onSurface = t.primary,
            surfaceVariant = s.overlay,
            onSurfaceVariant = t.secondary,
            surfaceTint = Color.Transparent,
            inverseSurface = t.primary,
            inverseOnSurface = s.canvas,
            error = danger.solid,
            onError = danger.onSolid,
            errorContainer = s.overlay,
            onErrorContainer = danger.fg,
            outline = c.border.default,
            outlineVariant = c.border.subtle,
            scrim = c.scrim,
            surfaceBright = s.floating,
            surfaceDim = s.sunken,
            surfaceContainerLowest = s.sunken,
            surfaceContainerLow = s.base,
            surfaceContainer = s.raised,
            surfaceContainerHigh = s.overlay,
            surfaceContainerHighest = s.floating
        )
    }
}

/** Resolves [ThemeMode] against the system setting. */
@Composable
fun resolveDarkTheme(themeMode: ThemeMode): Boolean {
    val systemDark = isSystemInDarkTheme()
    return when (themeMode) {
        ThemeMode.SYSTEM -> systemDark
        ThemeMode.DARK -> true
        ThemeMode.LIGHT -> false
    }
}

/**
 * `UniSyncTheme(themeMode, accent)` — wraps [MaterialTheme] with the Encrypted Precision
 * color scheme, typography and shapes and provides [UniSyncExtendedColors].
 */
@Composable
fun UniSyncTheme(
    themeMode: ThemeMode,
    accent: AccentName,
    content: @Composable () -> Unit
) {
    val dark = resolveDarkTheme(themeMode)
    // PRO-86 Wave 2: Paper & Graphite neutral ramp over the generated Wave 1 tokens.
    val extended = remember(dark, accent) { PaperGraphite.apply(UniSyncPalettes.extended(dark = dark, accentName = accent)) }
    val scheme = remember(extended) { buildUniSyncColorScheme(extended) }
    val selection = remember(extended) {
        TextSelectionColors(
            handleColor = extended.accent.solid,
            backgroundColor = extended.accent.solid.copy(alpha = 0.32f)
        )
    }
    CompositionLocalProvider(
        LocalUniSyncColors provides extended,
        LocalTextSelectionColors provides selection
    ) {
        MaterialTheme(
            colorScheme = scheme,
            typography = UniSyncTypography,
            shapes = UniSyncShapes,
            content = content
        )
    }
}
