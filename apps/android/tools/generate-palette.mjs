// Generates apps/android/.../ui/theme/UniSyncPalette.kt from design/tokens.json (1:1, no hand-typed hex).
// Usage: node apps/android/tools/generate-palette.mjs
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const tokens = JSON.parse(readFileSync(resolve(here, "../../../design/tokens.json"), "utf8"));
const outPath = resolve(here, "../app/src/main/java/org/unisync/android/ui/theme/UniSyncPalette.kt");

function color(raw) {
  if (raw === "transparent") return "ca(0x000000, 0x00)";
  const rgba = /^rgba\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*([0-9.]+)\s*\)$/i.exec(raw);
  if (rgba) {
    const rgb = [rgba[1], rgba[2], rgba[3]]
      .map((n) => Math.max(0, Math.min(255, Number(n))).toString(16).padStart(2, "0"))
      .join("")
      .toUpperCase();
    const alpha = Math.max(0, Math.min(255, Math.round(Number(rgba[4]) * 255)))
      .toString(16)
      .padStart(2, "0")
      .toUpperCase();
    return `ca(0x${rgb}, 0x${alpha})`;
  }
  const h = raw.replace("#", "").toUpperCase();
  if (/^[0-9A-F]{6}$/.test(h)) return `c(0x${h})`;
  if (/^[0-9A-F]{8}$/.test(h)) return `ca(0x${h.slice(0, 6)}, 0x${h.slice(6)})`; // CSS #RRGGBBAA -> alpha separated
  throw new Error(`bad color ${raw}`);
}

const pad = (n) => " ".repeat(n);
function args(indent, entries) {
  return entries.map(([k, v]) => `${pad(indent)}${k} = ${v}`).join(",\n");
}
function tone(obj, keys, indent) {
  return keys.map((k) => [k, color(obj[k])]);
}

function mode(m, name) {
  const statusTone = (s) =>
    `StatusTone(fg = ${color(s.fg)}, solid = ${color(s.solid)}, onSolid = ${color(s.onSolid)})`;
  const chip = (s) =>
    `ChipTone(fg = ${color(s.fg)}, bg = ${color(s.bg)}, border = ${color(s.border)})`;
  const receiptTone = (s) =>
    s.bgHover
      ? `ReceiptTone(bg = ${color(s.bg)}, ring = ${color(s.ring)}, ink = ${color(s.ink)}, bgHover = ${color(s.bgHover)})`
      : `ReceiptTone(bg = ${color(s.bg)}, ring = ${color(s.ring)}, ink = ${color(s.ink)})`;
  const o = (k) => m[k];
  return `    private val ${name}Mode = ModeTokens(
        surface = SurfaceTokens(
${args(12, tone(m.surface, ["sunken", "canvas", "base", "recess", "raised", "overlay", "floating"]))}
        ),
        border = BorderTokens(
${args(12, tone(m.border, ["subtle", "default", "strong", "control"]))}
        ),
        text = TextTokens(
${args(12, tone(m.text, ["primary", "secondary", "tertiary", "disabled", "inverse"]))}
        ),
        scrim = ${color(o("scrim"))},
        highlight = ${color(o("highlight"))},
        focusRingOffset = ${color(o("focusRingOffset"))},
        status = StatusTokens(
            success = ${statusTone(m.status.success)},
            warning = ${statusTone(m.status.warning)},
            danger = ${statusTone(m.status.danger)},
            info = ${statusTone(m.status.info)}
        ),
        transport = TransportTokens(
${args(12, tone(m.transport, ["lan", "meshVpn", "p2p", "relay", "offline"]))}
        ),
        contentType = ContentTypeTokens(
${args(12, tone(m.contentType, ["text", "code", "url", "html", "rtf", "image", "file", "color"]))}
        ),
        e2ee = E2eeTokens(
            online = ${chip(m.e2ee.online)},
            localOnly = ${chip(m.e2ee.localOnly)},
            syncing = ${chip(m.e2ee.syncing)},
            attention = ${chip(m.e2ee.attention)}
        ),
        receipt = ReceiptTokens(
            local = ${receiptTone(m.receipt.local)},
            online = ${receiptTone(m.receipt.online)},
            limit = ${receiptTone(m.receipt.limit)},
            all = ${receiptTone(m.receipt.all)}
        ),
        code = CodeTokens(
${args(12, tone(m.code, ["bg", "fg", "comment", "keyword", "string", "number", "function", "punctuation"]))}
        )
    )
`;
}

const accentKeys = ["solid", "solidHover", "solidPressed", "onSolid", "fg", "subtle", "subtleHover", "subtleOnCanvas", "border", "ring", "glow"];
function accent(p) {
  return `AccentTokens(\n${args(16, tone(p, accentKeys))}\n            )`;
}

const order = tokens.accent.order;
const accentEntries = order
  .map(
    (n) => `        AccentName.${n.toUpperCase()} to Pair(
            ${accent(tokens.accent.palettes[n].dark)},
            ${accent(tokens.accent.palettes[n].light)}
        )`
  )
  .join(",\n");

const deviceTints = tokens.planes.plane3_device_hardware_tints
  .map((t) => `    ShelfDeviceTintSpec(${t.slot}, "${t.name}", Color(0xFF${t.dark.slice(1).toUpperCase()}), Color(0xFF${t.light.slice(1).toUpperCase()}))`)
  .join(",\n");

const b = tokens.brand.gradient;
const out = `// GENERATED FILE — DO NOT EDIT BY HAND.
// Source: design/tokens.json (DESIGN.md §3). Regenerate with: node apps/android/tools/generate-palette.mjs
package org.unisync.android.ui.theme

import androidx.compose.ui.graphics.Color

/** Opaque token \`#RRGGBB\`. */
private fun c(rgb: Long): Color = Color(0xFF000000L or rgb)

/** Translucent token: CSS \`#RRGGBBAA\` reordered to ARGB (see tokens.json meta.color_format). */
private fun ca(rgb: Long, alpha: Long): Color = Color((alpha shl 24) or rgb)

object UniSyncPalettes {

${mode(tokens.color.dark, "dark")}
${mode(tokens.color.light, "light")}
    private val brand = BrandTokens(from = ${color(b.from)}, via = ${color(b.via)}, to = ${color(b.to)})

    /** accent -> (dark palette, light palette) */
    private val accents: Map<AccentName, Pair<AccentTokens, AccentTokens>> = mapOf(
${accentEntries}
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

/** Deterministic 8-slot hardware tint palette matching desktop \`DEVICE_TINTS\` (\`CD-13\`). */
internal val SHELF_DEVICE_TINTS: List<ShelfDeviceTintSpec> = listOf(
${deviceTints}
)
`;
writeFileSync(outPath, out);
console.log(`wrote ${outPath} (${out.split("\n").length} lines)`);
