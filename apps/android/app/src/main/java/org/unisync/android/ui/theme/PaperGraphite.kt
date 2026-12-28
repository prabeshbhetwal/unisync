package org.unisync.android.ui.theme

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp

/*
 * PRO-86 Wave 2 — Paper & Graphite neutrals.
 *
 * `design/tokens.json` is locked to the verified Wave 1 contract (the static audit enforces
 * exact hex parity with the generated `UniSyncPalette.kt`), so the Wave 2 "Paper & Graphite"
 * neutral ramp lives here as the theme-mapping layer instead of new palette entries:
 * 90–95% of chrome stays quiet neutral monochrome while accent color is spent surgically on
 * active switches, trust states and clip previews. Material You dynamic color stays OFF
 * (see `buildUniSyncColorScheme`).
 *
 * Paper (light):  canvas #F6F5F2 · card #FFFFFF · well #EEEDE9 · ink #14161A
 * Graphite (dark): canvas #111317 · card #191C22 · well #22262F · ink #F2F4F8
 */
object PaperGraphite {
    val PaperCanvas = Color(0xFFF6F5F2)
    val PaperCard = Color(0xFFFFFFFF)
    val PaperWell = Color(0xFFEEEDE9)
    val PaperInk = Color(0xFF14161A)

    val GraphiteCanvas = Color(0xFF111317)
    val GraphiteCard = Color(0xFF191C22)
    val GraphiteWell = Color(0xFF22262F)
    val GraphiteInk = Color(0xFFF2F4F8)

    /** Paper & Graphite surface ramp mapped onto the token surface roles. */
    fun surfaces(dark: Boolean): SurfaceTokens =
        if (dark) {
            SurfaceTokens(
                sunken = GraphiteCanvas,
                canvas = GraphiteCanvas,
                base = lerp(GraphiteCanvas, GraphiteCard, 0.55f),
                recess = lerp(GraphiteCanvas, GraphiteCard, 0.25f),
                raised = GraphiteCard,
                overlay = lerp(GraphiteCard, GraphiteWell, 0.5f),
                floating = GraphiteWell
            )
        } else {
            SurfaceTokens(
                sunken = PaperWell,
                canvas = PaperCanvas,
                base = lerp(PaperCanvas, PaperCard, 0.35f),
                recess = PaperWell,
                raised = lerp(PaperCanvas, PaperCard, 0.75f),
                overlay = lerp(PaperWell, PaperCanvas, 0.4f),
                floating = PaperCard
            )
        }

    /** Paper & Graphite ink ramp mapped onto the token text roles. */
    fun text(dark: Boolean, fallback: TextTokens): TextTokens =
        TextTokens(
            primary = if (dark) GraphiteInk else PaperInk,
            secondary = fallback.secondary,
            tertiary = fallback.tertiary,
            disabled = fallback.disabled,
            inverse = fallback.inverse
        )

    /**
     * Re-skins the generated token set with the Paper & Graphite neutrals, keeping every
     * signal, status, accent and content-type token untouched (restrained monochrome craft).
     */
    fun apply(base: UniSyncExtendedColors): UniSyncExtendedColors =
        UniSyncExtendedColors(
            isDark = base.isDark,
            accentName = base.accentName,
            surface = surfaces(base.isDark),
            border = base.border,
            text = text(base.isDark, base.text),
            scrim = base.scrim,
            highlight = base.highlight,
            focusRingOffset = base.focusRingOffset,
            status = base.status,
            transport = base.transport,
            contentType = base.contentType,
            e2ee = base.e2ee,
            receipt = base.receipt,
            code = base.code,
            accent = base.accent,
            brand = base.brand
        )
}
