package org.unisync.android.ui.theme

import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color

/*
 * Token containers for the "Encrypted Precision" design system (DESIGN.md §3, design/tokens.json).
 * The concrete values live in the generated file `UniSyncPalette.kt`
 * (run `node apps/android/tools/generate-palette.mjs` after editing design/tokens.json).
 */

@Immutable
class SurfaceTokens(
    val sunken: Color,
    val canvas: Color,
    val base: Color,
    val recess: Color,
    val raised: Color,
    val overlay: Color,
    val floating: Color
)

/** [strong] outlines floating surfaces. [control] is the 3:1 edge for checkboxes, radios and empty fields. */
@Immutable
class BorderTokens(val subtle: Color, val default: Color, val strong: Color, val control: Color)

@Immutable
class TextTokens(
    val primary: Color,
    val secondary: Color,
    val tertiary: Color,
    val disabled: Color,
    val inverse: Color
)

@Immutable
class StatusTone(val fg: Color, val solid: Color, val onSolid: Color)

@Immutable
class StatusTokens(
    val success: StatusTone,
    val warning: StatusTone,
    val danger: StatusTone,
    val info: StatusTone
)

@Immutable
class TransportTokens(
    val lan: Color,
    val meshVpn: Color,
    val p2p: Color,
    val relay: Color,
    val offline: Color
)

@Immutable
class ContentTypeTokens(
    val text: Color,
    val code: Color,
    val url: Color,
    val html: Color,
    val rtf: Color,
    val image: Color,
    val file: Color,
    val color: Color
)

@Immutable
class ChipTone(val fg: Color, val bg: Color, val border: Color)

@Immutable
class E2eeTokens(
    val online: ChipTone,
    val localOnly: ChipTone,
    val syncing: ChipTone,
    val attention: ChipTone
)

@Immutable
class CodeTokens(
    val bg: Color,
    val fg: Color,
    val comment: Color,
    val keyword: Color,
    val string: Color,
    val number: Color,
    val function: Color,
    val punctuation: Color
)

@Immutable
class AccentTokens(
    val solid: Color,
    val solidHover: Color,
    val solidPressed: Color,
    val onSolid: Color,
    val fg: Color,
    val subtle: Color,
    val subtleHover: Color,
    val subtleOnCanvas: Color,
    val border: Color,
    val ring: Color,
    val glow: Color
)

@Immutable
class ReceiptTone(
    val bg: Color,
    val ring: Color,
    val ink: Color,
    val bgHover: Color = bg
)

@Immutable
class ReceiptTokens(
    val local: ReceiptTone,
    val online: ReceiptTone,
    val limit: ReceiptTone,
    val all: ReceiptTone
)

/** Everything in one mode (dark or light) that does not depend on the accent. */
@Immutable
class ModeTokens(
    val surface: SurfaceTokens,
    val border: BorderTokens,
    val text: TextTokens,
    val scrim: Color,
    val highlight: Color,
    val focusRingOffset: Color,
    val status: StatusTokens,
    val transport: TransportTokens,
    val contentType: ContentTypeTokens,
    val e2ee: E2eeTokens,
    val receipt: ReceiptTokens,
    val code: CodeTokens
)

/** Brand gradient (mark + onboarding hero only; never a button or card fill). */
@Immutable
class BrandTokens(val from: Color, val via: Color, val to: Color)

/**
 * Extended UniSync colors exposed through [LocalUniSyncColors] / [UniSyncTheme.colors].
 * Material 3 roles are derived from the same tokens in `UniSyncTheme.kt`.
 */
@Immutable
class UniSyncExtendedColors(
    val isDark: Boolean,
    val accentName: AccentName,
    val surface: SurfaceTokens,
    val border: BorderTokens,
    val text: TextTokens,
    val scrim: Color,
    val highlight: Color,
    val focusRingOffset: Color,
    val status: StatusTokens,
    val transport: TransportTokens,
    val contentType: ContentTypeTokens,
    val e2ee: E2eeTokens,
    val receipt: ReceiptTokens,
    val code: CodeTokens,
    val accent: AccentTokens,
    val brand: BrandTokens
)

val LocalUniSyncColors = staticCompositionLocalOf<UniSyncExtendedColors> {
    UniSyncPalettes.extended(dark = true, accentName = AccentName.INDIGO)
}
