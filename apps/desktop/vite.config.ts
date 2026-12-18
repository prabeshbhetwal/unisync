import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import tokens from "../../design/tokens.json";

function declarations(values: object, prefix = "--us"): string {
  return Object.entries(values).map(([key, value]) => {
    const name = `${prefix}-${key.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`)}`;
    return typeof value === "object" && value !== null
      ? declarations(value, name)
      : `${name}: ${value};`;
  }).join("\n");
}

function theme(mode: "light" | "dark", selector: string) {
  return `${selector} { color-scheme: ${mode}; ${declarations(tokens.color[mode])}
    ${declarations(Object.fromEntries(Object.entries(tokens.elevation.levels)
      .map(([level, value]) => [level, value.shadow[mode]])), "--us-elevation")}
    ${declarations(tokens.accent.palettes.indigo[mode], "--us-accent")} }
    ${Object.entries(tokens.accent.palettes).map(([name, palette]) =>
      `${selector}[data-accent="${name}"], ${selector} [data-swatch="${name}"] {
        ${declarations(palette[mode], "--us-accent")} }`,
    ).join("\n")}`;
}

const px = (values: Record<string, number>) => Object.fromEntries(
  Object.entries(values).map(([name, value]) => [name, `${value}px`]),
);

const palette = `:root {
  ${declarations({ space: px(tokens.spacing), brand: tokens.brand.gradient })}
  ${declarations(Object.fromEntries(Object.entries(tokens.radius)
    .filter(([, value]) => typeof value === "number")
    .map(([name, value]) => [name, `${value}px`])), "--us-radius")}
  ${declarations(Object.fromEntries(Object.entries(tokens.motion.duration)
    .map(([name, value]) => [name, `${value}ms`])), "--us-time")}
  ${declarations(Object.fromEntries(Object.entries(tokens.motion.easing)
    .filter(([, value]) => typeof value === "string" && value.startsWith("cubic-bezier"))), "--us-easing")}
  ${declarations(tokens.opacity, "--us-opacity")}
  ${declarations(px(tokens.size.control), "--us-control")}
  ${declarations(px(tokens.size.icon), "--us-icon")}
  --us-size-receipt-circle: ${tokens.size.receiptCircle}px;
  --us-size-receipt-hit-target: ${tokens.size.receiptHitTarget}px;
  --us-size-peer-avatar-compact: ${tokens.size.peerAvatarCompact}px;
  --us-size-peer-avatar-beam: ${tokens.size.peerAvatarBeam}px;
  ${declarations(Object.fromEntries(Object.entries(tokens.typography.scale).map(([name, style]) => [name, {
    size: `${style.size}px`, line: `${style.lineHeight}px`, weight: style.weight, tracking: `${style.tracking}em`,
  }])), "--us-type")}
  --us-font-sans: ${tokens.typography.family.sans.web};
  --us-font-mono: ${tokens.typography.family.mono.web};
}
${theme("dark", ":root")}
@media (prefers-color-scheme: light) { ${theme("light", ':root:not([data-theme="dark"])')} }
${theme("light", ':root[data-theme="light"]')}`;

const host = process.env.TAURI_DEV_HOST;

function insertAfterLeadingImports(source: string, injected: string): string {
  const leading = /^(?:(?:\s|\/\*[\s\S]*?\*\/)*(?:@charset\s+[^;]+;|@import\s+[^;]+;))+/;
  const match = source.match(leading);
  if (!match) return `${injected}\n${source}`;
  const idx = match[0].length;
  return `${source.slice(0, idx)}\n${injected}\n${source.slice(idx)}`;
}

export default defineConfig({
  plugins: [{
    name: "unisync-design-tokens",
    enforce: "pre",
    transform(source, id) {
      const cleanId = id.split("?")[0].replace(/\\/g, "/");
      if (cleanId.endsWith("/src/styles.css")) return insertAfterLeadingImports(source, palette);
    },
  }, react(), tailwindcss()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
});
