// Run with node apps/ios/tools/generate-palette.mjs after editing design/tokens.json.
import { readFileSync, writeFileSync } from "node:fs";

const tokens = JSON.parse(readFileSync(new URL("../../../design/tokens.json", import.meta.url), "utf8"));
const output = new URL("../UniSyncShared/UniSyncPalette.swift", import.meta.url);

// Color(hex:) uses the CSS RRGGBBAA byte order. Round alpha the same way as Android.
function hex(value) {
  if (value === "transparent") return "#00000000";
  if (/^#[a-f0-9]{6}([a-f0-9]{2})?$/i.test(value)) return value.toUpperCase();
  const match = /^rgba\((\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\)$/.exec(value);
  if (!match) throw new Error("Unsupported color " + value);
  const [, r, g, b, alpha] = match;
  return "#" + [r, g, b, Math.round(Number(alpha) * 255)]
    .map(channel => Number(channel).toString(16).padStart(2, "0")).join("").toUpperCase();
}

function colors(group, indent, prefix = "") {
  return Object.entries(group).flatMap(([name, value]) => {
    const key = prefix + name;
    if (typeof value === "object") return colors(value, indent, key + ".");
    if (typeof value === "number") return []; // Shadow strengths are not colors.
    return [indent + '"' + key + '": "' + hex(value) + '",'];
  });
}

const lines = [
  "// Generated from design/tokens.json by apps/ios/tools/generate-palette.mjs.",
  "enum UniSyncTokens {",
];
for (const mode of ["dark", "light"]) {
  lines.push("    static let " + mode + ": [String: String] = [",
    ...colors(tokens.color[mode], "        "), "    ]", "");
}
lines.push("    static let accentLabels: [String: String] = [");
for (const name of tokens.accent.order) {
  lines.push('        "' + name + '": ' + JSON.stringify(tokens.accent.labels[name]) + ",");
}
lines.push("    ]", "", "    static let accents: [String: [String: [String: String]]] = [");
for (const name of tokens.accent.order) {
  lines.push('        "' + name + '": [');
  for (const mode of ["dark", "light"]) {
    lines.push('            "' + mode + '": [',
      ...colors(tokens.accent.palettes[name][mode], "                "), "            ],");
  }
  lines.push("        ],");
}
const source = [...lines, "    ]", "}", ""].join("\n");
if (process.argv.includes("--check")) {
  if (source !== readFileSync(output, "utf8").replaceAll("\r\n", "\n")) {
    throw new Error("Regenerate iOS colors with node apps/ios/tools/generate-palette.mjs");
  }
} else {
  writeFileSync(output, source);
}
