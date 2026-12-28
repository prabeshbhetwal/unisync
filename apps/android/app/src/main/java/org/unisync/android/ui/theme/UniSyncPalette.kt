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
            sunken = c(0x07090C),
            canvas = c(0x07090C),
            base = ca(0x0F1218, 0xE6),
            recess = ca(0x080A0E, 0xC2),
            raised = ca(0x151921, 0xF0),
            overlay = ca(0x1A1E27, 0xF2),
            floating = ca(0x1E232D, 0xF7)
        ),
        border = BorderTokens(
            subtle = ca(0xFFFFFF, 0x12),
            default = ca(0xFFFFFF, 0x1F),
            strong = ca(0xFFFFFF, 0x47),
            control = ca(0xFFFFFF, 0x61)
        ),
        text = TextTokens(
            primary = c(0xF3F5FA),
            secondary = c(0xA6AEBD),
            tertiary = c(0x8A94A6),
            disabled = c(0x4D5566),
            inverse = c(0x0A0C10)
        ),
        scrim = ca(0x040609, 0x99),
        highlight = ca(0xFFFFFF, 0x29),
        focusRingOffset = c(0x07090C),
        status = StatusTokens(
            success = StatusTone(fg = c(0x2FE39A), solid = c(0x2FE39A), onSolid = c(0x041F13)),
            warning = StatusTone(fg = c(0xF5B94E), solid = c(0xF5B94E), onSolid = c(0x2A1902)),
            danger = StatusTone(fg = c(0xF47E96), solid = c(0xCF3B58), onSolid = c(0xFFFFFF)),
            info = StatusTone(fg = c(0x67E3F9), solid = c(0x67E3F9), onSolid = c(0x051B22))
        ),
        transport = TransportTokens(
            lan = c(0x2FE39A),
            meshVpn = c(0x60A5FA),
            p2p = c(0xC49BFF),
            relay = c(0xF5B94E),
            offline = c(0x8A94A6)
        ),
        contentType = ContentTypeTokens(
            text = c(0xA6AEBD),
            code = c(0xC49BFF),
            url = c(0x2FE39A),
            html = c(0x93A8FF),
            rtf = c(0xA6AEBD),
            image = c(0x93A8FF),
            file = c(0xF47E96),
            color = c(0xF3F5FA)
        ),
        e2ee = E2eeTokens(
            online = ChipTone(fg = c(0x2FE39A), bg = ca(0x2FE39A, 0x21), border = ca(0x2FE39A, 0x61)),
            localOnly = ChipTone(fg = c(0xA6AEBD), bg = ca(0xFFFFFF, 0x0D), border = ca(0xFFFFFF, 0x1F)),
            syncing = ChipTone(fg = c(0x67E3F9), bg = ca(0x67E3F9, 0x1F), border = ca(0x67E3F9, 0x5C)),
            attention = ChipTone(fg = c(0xF5B94E), bg = ca(0xF5B94E, 0x21), border = ca(0xF5B94E, 0x61))
        ),
        receipt = ReceiptTokens(
            local = ReceiptTone(bg = ca(0x000000, 0x00), ring = ca(0xA6AEBD, 0x38), ink = ca(0xA6AEBD, 0x99)),
            online = ReceiptTone(bg = ca(0x000000, 0x00), ring = ca(0x2FE39A, 0x61), ink = c(0x2FE39A)),
            limit = ReceiptTone(bg = ca(0xF5B94E, 0x21), ring = ca(0xF5B94E, 0x61), ink = c(0xF5B94E)),
            all = ReceiptTone(bg = ca(0x2FE39A, 0x21), ring = ca(0x2FE39A, 0x61), ink = c(0x2FE39A), bgHover = ca(0x2FE39A, 0x38))
        ),
        code = CodeTokens(
            bg = ca(0x080A0E, 0xC2),
            fg = c(0xF3F5FA),
            comment = c(0x8A94A6),
            keyword = c(0xC49BFF),
            string = c(0x2FE39A),
            number = c(0xF5B94E),
            function = c(0x93A8FF),
            punctuation = c(0xA6AEBD)
        )
    )

    private val lightMode = ModeTokens(
        surface = SurfaceTokens(
            sunken = c(0xEBE9E4),
            canvas = c(0xEBE9E4),
            base = ca(0xFAF9F6, 0xED),
            recess = ca(0xE2E0DA, 0xA6),
            raised = ca(0xFFFFFF, 0xF7),
            overlay = ca(0xFAF9F6, 0xF5),
            floating = ca(0xFFFFFF, 0xFC)
        ),
        border = BorderTokens(
            subtle = ca(0x0F141E, 0x14),
            default = ca(0x0F141E, 0x21),
            strong = ca(0x0F141E, 0x42),
            control = ca(0x0F141E, 0x80)
        ),
        text = TextTokens(
            primary = c(0x11141B),
            secondary = c(0x4B5361),
            tertiary = c(0x565E6D),
            disabled = c(0x9CA3B2),
            inverse = c(0xF8F9FB)
        ),
        scrim = ca(0x141822, 0x52),
        highlight = ca(0xFFFFFF, 0xF5),
        focusRingOffset = c(0xEBE9E4),
        status = StatusTokens(
            success = StatusTone(fg = c(0x076B44), solid = c(0x076B44), onSolid = c(0xFFFFFF)),
            warning = StatusTone(fg = c(0x8C5006), solid = c(0x8C5006), onSolid = c(0xFFFFFF)),
            danger = StatusTone(fg = c(0xA92F4C), solid = c(0xA92F4C), onSolid = c(0xFFFFFF)),
            info = StatusTone(fg = c(0x0A6687), solid = c(0x0A6687), onSolid = c(0xFFFFFF))
        ),
        transport = TransportTokens(
            lan = c(0x076B44),
            meshVpn = c(0x1D4ED8),
            p2p = c(0x6D3CC9),
            relay = c(0x8C5006),
            offline = c(0x565E6D)
        ),
        contentType = ContentTypeTokens(
            text = c(0x4B5361),
            code = c(0x6D3CC9),
            url = c(0x076B44),
            html = c(0x3C4BCB),
            rtf = c(0x4B5361),
            image = c(0x3C4BCB),
            file = c(0xA92F4C),
            color = c(0x11141B)
        ),
        e2ee = E2eeTokens(
            online = ChipTone(fg = c(0x076B44), bg = ca(0x076B44, 0x1C), border = ca(0x076B44, 0x57)),
            localOnly = ChipTone(fg = c(0x4B5361), bg = ca(0x0F141E, 0x0D), border = ca(0x0F141E, 0x21)),
            syncing = ChipTone(fg = c(0x0A6687), bg = ca(0x0A6687, 0x1C), border = ca(0x0A6687, 0x57)),
            attention = ChipTone(fg = c(0x8C5006), bg = ca(0x8C5006, 0x1C), border = ca(0x8C5006, 0x57))
        ),
        receipt = ReceiptTokens(
            local = ReceiptTone(bg = ca(0x000000, 0x00), ring = ca(0x0F141E, 0x29), ink = ca(0x4B5361, 0xA6)),
            online = ReceiptTone(bg = ca(0x000000, 0x00), ring = ca(0x076B44, 0x57), ink = c(0x076B44)),
            limit = ReceiptTone(bg = ca(0x8C5006, 0x1C), ring = ca(0x8C5006, 0x57), ink = c(0x8C5006)),
            all = ReceiptTone(bg = ca(0x076B44, 0x1C), ring = ca(0x076B44, 0x57), ink = c(0x076B44), bgHover = ca(0x076B44, 0x2E))
        ),
        code = CodeTokens(
            bg = ca(0xE2E0DA, 0x8C),
            fg = c(0x11141B),
            comment = c(0x565E6D),
            keyword = c(0x6D3CC9),
            string = c(0x076B44),
            number = c(0x8C5006),
            function = c(0x3C4BCB),
            punctuation = c(0x4B5361)
        )
    )

    private val brand = BrandTokens(from = c(0xE8EEF8), via = c(0x2FE39A), to = c(0x67E3F9))

    /** accent -> (dark palette, light palette) */
    private val accents: Map<AccentName, Pair<AccentTokens, AccentTokens>> = mapOf(
        AccentName.INDIGO to Pair(
            AccentTokens(
                solid = c(0x60A5FA),
                solidHover = c(0x4D94F6),
                solidPressed = c(0x3B82F6),
                onSolid = c(0x04152D),
                fg = c(0x7BB8FF),
                subtle = ca(0x60A5FA, 0x26),
                subtleHover = ca(0x60A5FA, 0x38),
                subtleOnCanvas = ca(0x60A5FA, 0x17),
                border = ca(0x60A5FA, 0x75),
                ring = ca(0x60A5FA, 0xD9),
                glow = ca(0x60A5FA, 0x3D)
            ),
            AccentTokens(
                solid = c(0x1D4ED8),
                solidHover = c(0x1E40AF),
                solidPressed = c(0x1E3A8A),
                onSolid = c(0xFFFFFF),
                fg = c(0x1B46C2),
                subtle = ca(0x1D4ED8, 0x1C),
                subtleHover = ca(0x1D4ED8, 0x2B),
                subtleOnCanvas = ca(0x1D4ED8, 0x12),
                border = ca(0x1D4ED8, 0x6B),
                ring = ca(0x1D4ED8, 0xD1),
                glow = ca(0x1D4ED8, 0x24)
            )
        ),
        AccentName.TEAL to Pair(
            AccentTokens(
                solid = c(0x67E3F9),
                solidHover = c(0x4AD7F2),
                solidPressed = c(0x22C4E3),
                onSolid = c(0x051B22),
                fg = c(0x67E3F9),
                subtle = ca(0x67E3F9, 0x21),
                subtleHover = ca(0x67E3F9, 0x33),
                subtleOnCanvas = ca(0x67E3F9, 0x14),
                border = ca(0x67E3F9, 0x70),
                ring = ca(0x67E3F9, 0xD9),
                glow = ca(0x67E3F9, 0x38)
            ),
            AccentTokens(
                solid = c(0x0B7285),
                solidHover = c(0x095F6F),
                solidPressed = c(0x074E5C),
                onSolid = c(0xFFFFFF),
                fg = c(0x085E6E),
                subtle = ca(0x0B7285, 0x1C),
                subtleHover = ca(0x0B7285, 0x2B),
                subtleOnCanvas = ca(0x0B7285, 0x12),
                border = ca(0x0B7285, 0x6B),
                ring = ca(0x0B7285, 0xD9),
                glow = ca(0x0B7285, 0x24)
            )
        ),
        AccentName.SKY to Pair(
            AccentTokens(
                solid = c(0x38BDF8),
                solidHover = c(0x22B0F2),
                solidPressed = c(0x0EA5E9),
                onSolid = c(0x03192A),
                fg = c(0x5CCBFF),
                subtle = ca(0x38BDF8, 0x24),
                subtleHover = ca(0x38BDF8, 0x38),
                subtleOnCanvas = ca(0x38BDF8, 0x14),
                border = ca(0x38BDF8, 0x73),
                ring = ca(0x38BDF8, 0xD9),
                glow = ca(0x38BDF8, 0x38)
            ),
            AccentTokens(
                solid = c(0x0566B3),
                solidHover = c(0x045494),
                solidPressed = c(0x03457A),
                onSolid = c(0xFFFFFF),
                fg = c(0x045799),
                subtle = ca(0x0566B3, 0x1C),
                subtleHover = ca(0x0566B3, 0x2B),
                subtleOnCanvas = ca(0x0566B3, 0x12),
                border = ca(0x0566B3, 0x6B),
                ring = ca(0x0566B3, 0xD9),
                glow = ca(0x0566B3, 0x24)
            )
        ),
        AccentName.VIOLET to Pair(
            AccentTokens(
                solid = c(0xC49BFF),
                solidHover = c(0xB384FF),
                solidPressed = c(0x9F68FA),
                onSolid = c(0x190833),
                fg = c(0xCDA8FF),
                subtle = ca(0xC49BFF, 0x24),
                subtleHover = ca(0xC49BFF, 0x38),
                subtleOnCanvas = ca(0xC49BFF, 0x17),
                border = ca(0xC49BFF, 0x73),
                ring = ca(0xC49BFF, 0xD9),
                glow = ca(0xC49BFF, 0x3D)
            ),
            AccentTokens(
                solid = c(0x6D3CC9),
                solidHover = c(0x5B2EB1),
                solidPressed = c(0x4C2597),
                onSolid = c(0xFFFFFF),
                fg = c(0x5E32B5),
                subtle = ca(0x6D3CC9, 0x1A),
                subtleHover = ca(0x6D3CC9, 0x29),
                subtleOnCanvas = ca(0x6D3CC9, 0x12),
                border = ca(0x6D3CC9, 0x66),
                ring = ca(0x6D3CC9, 0xD1),
                glow = ca(0x6D3CC9, 0x24)
            )
        ),
        AccentName.EMERALD to Pair(
            AccentTokens(
                solid = c(0x2FE39A),
                solidHover = c(0x22D08A),
                solidPressed = c(0x15B876),
                onSolid = c(0x041F13),
                fg = c(0x3AE8A2),
                subtle = ca(0x2FE39A, 0x24),
                subtleHover = ca(0x2FE39A, 0x36),
                subtleOnCanvas = ca(0x2FE39A, 0x14),
                border = ca(0x2FE39A, 0x70),
                ring = ca(0x2FE39A, 0xD9),
                glow = ca(0x2FE39A, 0x38)
            ),
            AccentTokens(
                solid = c(0x0B7A4D),
                solidHover = c(0x096640),
                solidPressed = c(0x075434),
                onSolid = c(0xFFFFFF),
                fg = c(0x086640),
                subtle = ca(0x0B7A4D, 0x1C),
                subtleHover = ca(0x0B7A4D, 0x2B),
                subtleOnCanvas = ca(0x0B7A4D, 0x12),
                border = ca(0x0B7A4D, 0x6B),
                ring = ca(0x0B7A4D, 0xDB),
                glow = ca(0x0B7A4D, 0x24)
            )
        ),
        AccentName.AMBER to Pair(
            AccentTokens(
                solid = c(0xF5B94E),
                solidHover = c(0xF0A82C),
                solidPressed = c(0xD99116),
                onSolid = c(0x241400),
                fg = c(0xF7C363),
                subtle = ca(0xF5B94E, 0x24),
                subtleHover = ca(0xF5B94E, 0x38),
                subtleOnCanvas = ca(0xF5B94E, 0x17),
                border = ca(0xF5B94E, 0x70),
                ring = ca(0xF5B94E, 0xD9),
                glow = ca(0xF5B94E, 0x38)
            ),
            AccentTokens(
                solid = c(0x9A5506),
                solidHover = c(0x804604),
                solidPressed = c(0x6B3A03),
                onSolid = c(0xFFFFFF),
                fg = c(0x854904),
                subtle = ca(0x9A5506, 0x1C),
                subtleHover = ca(0x9A5506, 0x2B),
                subtleOnCanvas = ca(0x9A5506, 0x12),
                border = ca(0x9A5506, 0x6B),
                ring = ca(0x9A5506, 0xDB),
                glow = ca(0x9A5506, 0x24)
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
            receipt = m.receipt,
            code = m.code,
            accent = accent(accentName, dark),
            brand = brand
        )
    }
}

internal data class ShelfDeviceTintSpec(
    val slot: Int,
    val name: String,
    val dark: Color,
    val light: Color
)

/** Deterministic 8-slot hardware tint palette matching desktop `DEVICE_TINTS` (`CD-13`). */
internal val SHELF_DEVICE_TINTS: List<ShelfDeviceTintSpec> = listOf(
    ShelfDeviceTintSpec(0, "Periwinkle", Color(0xFF8EA0FF), Color(0xFF3F4CD3)),
    ShelfDeviceTintSpec(1, "Coral Copper", Color(0xFFFB9A65), Color(0xFFB84B14)),
    ShelfDeviceTintSpec(2, "Orchid Violet", Color(0xFFC49BFF), Color(0xFF6D3CC9)),
    ShelfDeviceTintSpec(3, "Sage Mint", Color(0xFF7CE8B4), Color(0xFF1F7A52)),
    ShelfDeviceTintSpec(4, "Warm Gold", Color(0xFFE8C66A), Color(0xFF8F6A08)),
    ShelfDeviceTintSpec(5, "Blush Pink", Color(0xFFF59CC0), Color(0xFFB0356B)),
    ShelfDeviceTintSpec(6, "Sky Glacier", Color(0xFF8AC4FF), Color(0xFF2563EB)),
    ShelfDeviceTintSpec(7, "Titanium Slate", Color(0xFFA6B3C7), Color(0xFF475569))
)
