// GENERATED FILE — DO NOT EDIT BY HAND.
// Source: design/tokens.json (DESIGN.md §3). Regenerate with: node apps/android/tools/generate-palette.mjs
package org.unisync.android.ui.theme

import androidx.compose.ui.graphics.Color

/** Opaque token `#RRGGBB`. */
private fun c(rgb: Long): Color = Color(0xFF000000L or rgb)

/** Translucent token: CSS `#RRGGBBAA` reordered to ARGB (see tokens.json meta.color_format). */
private fun ca(rgb: Long, alpha: Long): Color = Color((alpha shl 24) or rgb)

object UniSyncPalettes {

    private val darkMode = ModeTokens(
        surface = SurfaceTokens(
            sunken = c(0x08090D),
            canvas = c(0x0B0D12),
            base = c(0x10131A),
            raised = c(0x161A23),
            overlay = c(0x1D222D),
            floating = c(0x252B38)
        ),
        border = BorderTokens(
            subtle = c(0x1E232D),
            default = c(0x2A303D),
            strong = c(0x3A4252)
        ),
        text = TextTokens(
            primary = c(0xECEFF5),
            secondary = c(0xA8B0BF),
            tertiary = c(0x9099AA),
            disabled = c(0x4E5666),
            inverse = c(0x0B0D12)
        ),
        scrim = ca(0x030508, 0xB8),
        highlight = ca(0xFFFFFF, 0x0A),
        focusRingOffset = c(0x0B0D12),
        status = StatusTokens(
            success = StatusTone(fg = c(0x3DD69C), solid = c(0x1FAF76), onSolid = c(0x03231A)),
            warning = StatusTone(fg = c(0xF7C25A), solid = c(0xE9A23B), onSolid = c(0x2B1A02)),
            danger = StatusTone(fg = c(0xFF8585), solid = c(0xCF3B41), onSolid = c(0xFFFFFF)),
            info = StatusTone(fg = c(0x6BC0FA), solid = c(0x2F9BE8), onSolid = c(0x03192A))
        ),
        transport = TransportTokens(
            lan = c(0x3DD69C),
            meshVpn = c(0x6BC0FA),
            p2p = c(0xB49CFF),
            relay = c(0xF7C25A),
            offline = c(0x9099AA)
        ),
        contentType = ContentTypeTokens(
            text = c(0xA8B0BF),
            code = c(0x5CD3E8),
            url = c(0x6BC0FA),
            html = c(0xA9ACFF),
            rtf = c(0xA9ACFF),
            image = c(0xF28DCB),
            file = c(0xF2B33D),
            color = c(0xF79AB0)
        ),
        e2ee = E2eeTokens(
            online = ChipTone(fg = c(0x3DD69C), bg = c(0x172F2F), border = c(0x1A5644)),
            localOnly = ChipTone(fg = c(0xA8B0BF), bg = c(0x1D222D), border = c(0x2A303D)),
            syncing = ChipTone(fg = c(0x6BC0FA), bg = c(0x1A2C3F), border = c(0x204E72)),
            attention = ChipTone(fg = c(0xF7C25A), bg = c(0x342D26), border = c(0x6A502D))
        ),
        code = CodeTokens(
            bg = c(0x0D1016),
            fg = c(0xD7DCE6),
            comment = c(0x7E889A),
            keyword = c(0xC2A8FF),
            string = c(0x7FE0B4),
            number = c(0xF8CC6B),
            function = c(0x82D2FC),
            punctuation = c(0xA8B0BF)
        )
    )

    private val lightMode = ModeTokens(
        surface = SurfaceTokens(
            sunken = c(0xEEEBE4),
            canvas = c(0xF6F4EF),
            base = c(0xFAF9F6),
            raised = c(0xFFFFFF),
            overlay = c(0xF2F0EA),
            floating = c(0xFFFFFF)
        ),
        border = BorderTokens(
            subtle = c(0xECE8E0),
            default = c(0xDEDAD0),
            strong = c(0xC8C2B6)
        ),
        text = TextTokens(
            primary = c(0x17191E),
            secondary = c(0x4B505B),
            tertiary = c(0x5D626E),
            disabled = c(0xA9ACB3),
            inverse = c(0xFFFFFF)
        ),
        scrim = ca(0x1A1C21, 0x66),
        highlight = ca(0xFFFFFF, 0xCC),
        focusRingOffset = c(0xFFFFFF),
        status = StatusTokens(
            success = StatusTone(fg = c(0x0D7A4F), solid = c(0x0E8656), onSolid = c(0xFFFFFF)),
            warning = StatusTone(fg = c(0x9A5300), solid = c(0xA65E00), onSolid = c(0xFFFFFF)),
            danger = StatusTone(fg = c(0xC42B31), solid = c(0xD13A3F), onSolid = c(0xFFFFFF)),
            info = StatusTone(fg = c(0x0A66A8), solid = c(0x0B72BC), onSolid = c(0xFFFFFF))
        ),
        transport = TransportTokens(
            lan = c(0x0D7A4F),
            meshVpn = c(0x0A66A8),
            p2p = c(0x6A3FD0),
            relay = c(0x9A5300),
            offline = c(0x5D626E)
        ),
        contentType = ContentTypeTokens(
            text = c(0x4B505B),
            code = c(0x0A6F80),
            url = c(0x0A66A8),
            html = c(0x4743C9),
            rtf = c(0x4743C9),
            image = c(0xB12F82),
            file = c(0x9A5300),
            color = c(0xB4335A)
        ),
        e2ee = E2eeTokens(
            online = ChipTone(fg = c(0x0D7A4F), bg = c(0xE9F4F0), border = c(0xABD5C4)),
            localOnly = ChipTone(fg = c(0x4B505B), bg = c(0xF2F0EA), border = c(0xDEDAD0)),
            syncing = ChipTone(fg = c(0x0A66A8), bg = c(0xE9F2F9), border = c(0xAACEE8)),
            attention = ChipTone(fg = c(0x9A5300), bg = c(0xF7F1E8), border = c(0xE0C7A6))
        ),
        code = CodeTokens(
            bg = c(0xF7F6F2),
            fg = c(0x23262D),
            comment = c(0x626773),
            keyword = c(0x6A2FD8),
            string = c(0x0A704F),
            number = c(0x9A4B04),
            function = c(0x0863A0),
            punctuation = c(0x4B505B)
        )
    )

    private val brand = BrandTokens(from = c(0x14B8A6), via = c(0x1C8FB8), to = c(0x4F46E5))

    /** accent -> (dark palette, light palette) */
    private val accents: Map<AccentName, Pair<AccentTokens, AccentTokens>> = mapOf(
        AccentName.INDIGO to Pair(
            AccentTokens(
                solid = c(0x5F63F2),
                solidHover = c(0x5458E8),
                solidPressed = c(0x4A4ED8),
                onSolid = c(0xFFFFFF),
                fg = c(0xA3A6FF),
                subtle = c(0x202440),
                subtleHover = c(0x25294C),
                subtleOnCanvas = c(0x171931),
                border = c(0x35397A),
                ring = ca(0x5F63F2, 0x8C),
                glow = ca(0x5F63F2, 0x38)
            ),
            AccentTokens(
                solid = c(0x4B48E0),
                solidHover = c(0x3F3CCB),
                solidPressed = c(0x3633B5),
                onSolid = c(0xFFFFFF),
                fg = c(0x4340D2),
                subtle = c(0xEFEFFC),
                subtleHover = c(0xE6E5FB),
                subtleOnCanvas = c(0xE7E5EE),
                border = c(0xBBB9F3),
                ring = ca(0x4B48E0, 0x73),
                glow = ca(0x4B48E0, 0x00)
            )
        ),
        AccentName.TEAL to Pair(
            AccentTokens(
                solid = c(0x2CC5B4),
                solidHover = c(0x4AD6C6),
                solidPressed = c(0x20AE9F),
                onSolid = c(0x04211D),
                fg = c(0x5EE3D2),
                subtle = c(0x193237),
                subtleHover = c(0x1A3C40),
                subtleOnCanvas = c(0x102729),
                border = c(0x1F6260),
                ring = ca(0x2CC5B4, 0x8C),
                glow = ca(0x2CC5B4, 0x38)
            ),
            AccentTokens(
                solid = c(0x0E7C72),
                solidHover = c(0x0B6A62),
                solidPressed = c(0x095A53),
                onSolid = c(0xFFFFFF),
                fg = c(0x0C7067),
                subtle = c(0xE9F3F2),
                subtleHover = c(0xDDEDEB),
                subtleOnCanvas = c(0xE1E9E4),
                border = c(0xA3CDC9),
                ring = ca(0x0E7C72, 0x73),
                glow = ca(0x0E7C72, 0x00)
            )
        ),
        AccentName.SKY to Pair(
            AccentTokens(
                solid = c(0x3BB4F5),
                solidHover = c(0x5CC4F8),
                solidPressed = c(0x249EE0),
                onSolid = c(0x03192A),
                fg = c(0x82D2FC),
                subtle = c(0x1B3040),
                subtleHover = c(0x1D394D),
                subtleOnCanvas = c(0x122432),
                border = c(0x265B7B),
                ring = ca(0x3BB4F5, 0x8C),
                glow = ca(0x3BB4F5, 0x38)
            ),
            AccentTokens(
                solid = c(0x0A6DAA),
                solidHover = c(0x085D92),
                solidPressed = c(0x074F7C),
                onSolid = c(0xFFFFFF),
                fg = c(0x0863A0),
                subtle = c(0xE9F2F7),
                subtleHover = c(0xDDEBF3),
                subtleOnCanvas = c(0xE1E8E9),
                border = c(0xA2C8DF),
                ring = ca(0x0A6DAA, 0x73),
                glow = ca(0x0A6DAA, 0x00)
            )
        ),
        AccentName.VIOLET to Pair(
            AccentTokens(
                solid = c(0x7F55EE),
                solidHover = c(0x7447E6),
                solidPressed = c(0x683CD6),
                onSolid = c(0xFFFFFF),
                fg = c(0xC2A8FF),
                subtle = c(0x25223F),
                subtleHover = c(0x2B264C),
                subtleOnCanvas = c(0x1B1731),
                border = c(0x423378),
                ring = ca(0x7F55EE, 0x8C),
                glow = ca(0x7F55EE, 0x38)
            ),
            AccentTokens(
                solid = c(0x7438E6),
                solidHover = c(0x6529D0),
                solidPressed = c(0x5822B8),
                onSolid = c(0xFFFFFF),
                fg = c(0x6A2FD8),
                subtle = c(0xF2EDFD),
                subtleHover = c(0xECE3FC),
                subtleOnCanvas = c(0xEAE3EE),
                border = c(0xCAB3F6),
                ring = ca(0x7438E6, 0x73),
                glow = ca(0x7438E6, 0x00)
            )
        ),
        AccentName.EMERALD to Pair(
            AccentTokens(
                solid = c(0x22C384),
                solidHover = c(0x3FD298),
                solidPressed = c(0x18AB72),
                onSolid = c(0x03231A),
                fg = c(0x63E3AE),
                subtle = c(0x183231),
                subtleHover = c(0x183C36),
                subtleOnCanvas = c(0x0E2622),
                border = c(0x1B614C),
                ring = ca(0x22C384, 0x8C),
                glow = ca(0x22C384, 0x38)
            ),
            AccentTokens(
                solid = c(0x0B7A55),
                solidHover = c(0x08684A),
                solidPressed = c(0x06583E),
                onSolid = c(0xFFFFFF),
                fg = c(0x0A704F),
                subtle = c(0xE9F3F0),
                subtleHover = c(0xDDECE7),
                subtleOnCanvas = c(0xE1E9E1),
                border = c(0xA2CCBE),
                ring = ca(0x0B7A55, 0x73),
                glow = ca(0x0B7A55, 0x00)
            )
        ),
        AccentName.AMBER to Pair(
            AccentTokens(
                solid = c(0xF2B33D),
                solidHover = c(0xF6C35E),
                solidPressed = c(0xDE9F2A),
                onSolid = c(0x2B1A02),
                fg = c(0xF8CC6B),
                subtle = c(0x352F27),
                subtleHover = c(0x423928),
                subtleOnCanvas = c(0x2B2418),
                border = c(0x725A2E),
                ring = ca(0xF2B33D, 0x8C),
                glow = ca(0xF2B33D, 0x38)
            ),
            AccentTokens(
                solid = c(0xB45A06),
                solidHover = c(0x9C4D05),
                solidPressed = c(0x854104),
                onSolid = c(0xFFFFFF),
                fg = c(0x9A4B04),
                subtle = c(0xF8F0E9),
                subtleHover = c(0xF5E8DC),
                subtleOnCanvas = c(0xF0E6DA),
                border = c(0xE3C0A0),
                ring = ca(0xB45A06, 0x73),
                glow = ca(0xB45A06, 0x00)
            )
        )
    )

    fun mode(dark: Boolean): ModeTokens = if (dark) darkMode else lightMode

    fun accent(name: AccentName, dark: Boolean): AccentTokens {
        val pair = accents.getValue(name)
        return if (dark) pair.first else pair.second
    }

    fun extended(dark: Boolean, accentName: AccentName): UniSyncExtendedColors {
        val m = mode(dark)
        return UniSyncExtendedColors(
            isDark = dark,
            accentName = accentName,
            surface = m.surface,
            border = m.border,
            text = m.text,
            scrim = m.scrim,
            highlight = m.highlight,
            focusRingOffset = m.focusRingOffset,
            status = m.status,
            transport = m.transport,
            contentType = m.contentType,
            e2ee = m.e2ee,
            code = m.code,
            accent = accent(accentName, dark),
            brand = brand
        )
    }
}
