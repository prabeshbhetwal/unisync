import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import path from "node:path";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  APPEARANCE_STORAGE_KEY,
  AppearanceControls,
  VALID_ACCENTS,
  accentLabels,
  applyAppearanceToRoot,
  defaults,
  hydrateAppearanceBeforeRender,
  normalizeAppearance,
  readCachedAppearance,
  resolveThemeMode,
  useSyncedAppearance,
  writeCachedAppearance,
} from "../src/appearance";
import type { Accent, Appearance, Density, Theme } from "../src/types";

const desktopDir = path.resolve(import.meta.dir, "..");
const srcDir = path.join(desktopDir, "src");

const EXPECTED_ACCENTS: readonly Accent[] = [
  "indigo",
  "teal",
  "sky",
  "violet",
  "emerald",
  "amber",
];

const REQUIRED_ACCENT_TOKENS = [
  "--us-accent-solid",
  "--us-accent-solid-hover",
  "--us-accent-solid-pressed",
  "--us-accent-on-solid",
  "--us-accent-fg",
  "--us-accent-subtle",
  "--us-accent-subtle-hover",
  "--us-accent-subtle-on-canvas",
  "--us-accent-border",
  "--us-accent-ring",
  "--us-accent-glow",
] as const;

type AccentTokenName = (typeof REQUIRED_ACCENT_TOKENS)[number];

interface RgbaColor {
  r: number;
  g: number;
  b: number;
  a: number;
}

interface ParsedCssRule {
  index: number;
  media: string | null;
  selectors: string[];
  body: string;
  declarations: Record<string, string>;
}

interface ParsedStylesheet {
  rules: ParsedCssRule[];
  themeInlineDeclarations: Record<string, string>;
}

function createMemoryStorage(initial: Record<string, string> = {}): Pick<Storage, "getItem" | "setItem"> & {
  map: Map<string, string>;
} {
  const map = new Map<string, string>(Object.entries(initial));
  return {
    map,
    getItem(key: string) {
      return map.has(key) ? map.get(key)! : null;
    },
    setItem(key: string, value: string) {
      map.set(key, String(value));
    },
  };
}

function restoreGlobalProperty(key: string, descriptor: PropertyDescriptor | undefined) {
  if (descriptor) {
    Object.defineProperty(globalThis, key, descriptor);
  } else {
    delete (globalThis as Record<string, unknown>)[key];
  }
}

function splitTopLevel(input: string, delimiter: string): string[] {
  const out: string[] = [];
  let parenDepth = 0;
  let bracketDepth = 0;
  let quote: string | null = null;
  let start = 0;

  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    if (quote) {
      if (ch === "\\" && i + 1 < input.length) {
        i++;
      } else if (ch === quote) {
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === "(") {
      parenDepth++;
    } else if (ch === ")") {
      parenDepth = Math.max(0, parenDepth - 1);
    } else if (ch === "[") {
      bracketDepth++;
    } else if (ch === "]") {
      bracketDepth = Math.max(0, bracketDepth - 1);
    } else if (ch === delimiter && parenDepth === 0 && bracketDepth === 0) {
      out.push(input.slice(start, i));
      start = i + 1;
    }
  }
  out.push(input.slice(start));
  return out;
}

function normalizeSelector(selector: string): string {
  return selector.replace(/\s+/g, " ").trim();
}

function parseDeclarations(body: string): Record<string, string> {
  const decls: Record<string, string> = {};
  for (const part of splitTopLevel(body, ";")) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    const colon = trimmed.indexOf(":");
    if (colon === -1) continue;
    const prop = trimmed.slice(0, colon).trim().toLowerCase();
    const val = trimmed.slice(colon + 1).trim();
    if (prop) {
      decls[prop] = val;
    }
  }
  return decls;
}

function findMatchingBrace(css: string, openBraceIndex: number): number {
  let depth = 0;
  let quote: string | null = null;
  for (let i = openBraceIndex; i < css.length; i++) {
    const ch = css[i];
    if (quote) {
      if (ch === "\\" && i + 1 < css.length) {
        i++;
      } else if (ch === quote) {
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === "{") {
      depth++;
    } else if (ch === "}") {
      depth--;
      if (depth === 0) return i;
    }
  }
  throw new Error(`Unbalanced CSS brace starting at offset ${openBraceIndex}`);
}

function parseStylesheet(rawCss: string): ParsedStylesheet {
  const css = rawCss.replace(/\/\*[\s\S]*?\*\//g, "");
  const rules: ParsedCssRule[] = [];
  const themeInlineDeclarations: Record<string, string> = {};
  let nextIndex = 0;

  function parseBlock(source: string, media: string | null) {
    let i = 0;
    const len = source.length;
    while (i < len) {
      while (i < len && /\s/.test(source[i])) i++;
      if (i >= len) break;

      let preludeEnd = i;
      let quote: string | null = null;
      while (preludeEnd < len) {
        const ch = source[preludeEnd];
        if (quote) {
          if (ch === "\\" && preludeEnd + 1 < len) {
            preludeEnd += 2;
            continue;
          }
          if (ch === quote) quote = null;
          preludeEnd++;
          continue;
        }
        if (ch === '"' || ch === "'") {
          quote = ch;
          preludeEnd++;
          continue;
        }
        if (ch === "{" || ch === ";") break;
        preludeEnd++;
      }

      if (preludeEnd >= len) break;
      const prelude = source.slice(i, preludeEnd).trim();

      if (source[preludeEnd] === ";") {
        i = preludeEnd + 1;
        continue;
      }

      const closeBrace = findMatchingBrace(source, preludeEnd);
      const inner = source.slice(preludeEnd + 1, closeBrace);
      i = closeBrace + 1;

      if (/^@media\b/i.test(prelude)) {
        const condition = prelude.replace(/^@media\s+/i, "").replace(/\s+/g, " ").trim();
        parseBlock(inner, media ? `${media} and ${condition}` : condition);
      } else if (/^@theme\b/i.test(prelude)) {
        Object.assign(themeInlineDeclarations, parseDeclarations(inner));
      } else if (prelude.startsWith("@")) {
        // Ignore @keyframes / @supports / other non-selector at-rules.
        continue;
      } else {
        const selectors = splitTopLevel(prelude, ",")
          .map(normalizeSelector)
          .filter(Boolean);
        rules.push({
          index: nextIndex++,
          media,
          selectors,
          body: inner,
          declarations: parseDeclarations(inner),
        });
      }
    }
  }

  parseBlock(css, null);
  return { rules, themeInlineDeclarations };
}

function getMergedDeclarations(
  rules: ParsedCssRule[],
  selector: string,
  media: string | null = null,
): Record<string, string> {
  const target = normalizeSelector(selector);
  const merged: Record<string, string> = {};
  for (const rule of rules) {
    if (rule.media !== media) continue;
    if (rule.selectors.includes(target)) {
      Object.assign(merged, rule.declarations);
    }
  }
  return merged;
}

function getLastRuleIndex(
  rules: ParsedCssRule[],
  selector: string,
  media: string | null = null,
): number {
  const target = normalizeSelector(selector);
  let last = -1;
  for (const rule of rules) {
    if (rule.media !== media) continue;
    if (rule.selectors.includes(target)) {
      last = rule.index;
    }
  }
  return last;
}

function parseColor(raw: string): RgbaColor {
  const trimmed = raw.trim();
  const hex6 = trimmed.match(/^#([0-9a-f]{6})$/i);
  if (hex6) {
    const n = Number.parseInt(hex6[1], 16);
    return { r: (n >> 16) & 255, g: (n >> 8) & 255, b: n & 255, a: 1 };
  }
  const hex3 = trimmed.match(/^#([0-9a-f]{3})$/i);
  if (hex3) {
    const [r, g, b] = hex3[1].split("").map((ch) => Number.parseInt(ch + ch, 16));
    return { r, g, b, a: 1 };
  }
  const rgba = trimmed.match(
    /^rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)(?:\s*,\s*([\d.]+))?\s*\)$/i,
  );
  if (rgba) {
    return {
      r: Number(rgba[1]),
      g: Number(rgba[2]),
      b: Number(rgba[3]),
      a: rgba[4] !== undefined ? Number(rgba[4]) : 1,
    };
  }
  throw new Error(`Unsupported CSS color value: ${raw}`);
}

function extractColorsFromValue(raw: string): RgbaColor[] {
  const matches = raw.match(/rgba?\([^)]+\)|#[0-9a-f]{6}\b|#[0-9a-f]{3}\b/gi) ?? [];
  return matches.map(parseColor);
}

function compositeOver(fg: RgbaColor, bg: RgbaColor): RgbaColor {
  const alpha = fg.a;
  return {
    r: fg.r * alpha + bg.r * (1 - alpha),
    g: fg.g * alpha + bg.g * (1 - alpha),
    b: fg.b * alpha + bg.b * (1 - alpha),
    a: 1,
  };
}

function relativeLuminance(color: RgbaColor): number {
  const channel = (v: number) => {
    const c = v / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b);
}

function contrastRatio(a: RgbaColor, b: RgbaColor): number {
  const l1 = relativeLuminance(a);
  const l2 = relativeLuminance(b);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

function rgbHueDegrees(color: RgbaColor): number {
  const r = color.r / 255;
  const g = color.g / 255;
  const b = color.b / 255;
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const delta = max - min;
  if (delta === 0) return 0;
  let h: number;
  if (max === r) {
    h = ((g - b) / delta) % 6;
  } else if (max === g) {
    h = (b - r) / delta + 2;
  } else {
    h = (r - g) / delta + 4;
  }
  const degrees = h * 60;
  return degrees < 0 ? degrees + 360 : degrees;
}

function circularHueDistance(h1: number, h2: number): number {
  const diff = Math.abs(h1 - h2) % 360;
  return Math.min(diff, 360 - diff);
}

// =============================================================================
// 1. appearance.tsx Unit & SSR Tests
// =============================================================================

describe("Appearance State, Storage, Hydration & Swatch Controls (appearance.tsx)", () => {
  test("exports canonical storage key, all 6 accents, labels, and useSyncedAppearance hook", () => {
    expect(APPEARANCE_STORAGE_KEY).toBe("unisync.appearance.v1");
    expect([...VALID_ACCENTS]).toEqual([...EXPECTED_ACCENTS]);
    expect(typeof useSyncedAppearance).toBe("function");
    expect(defaults).toEqual({
      theme: "system",
      accent: "indigo",
      density: "comfortable",
    });

    for (const accent of EXPECTED_ACCENTS) {
      expect(typeof accentLabels[accent]).toBe("string");
      expect(accentLabels[accent].trim().length).toBeGreaterThan(0);
    }
    expect(accentLabels).toEqual({
      indigo: "Cobalt",
      teal: "Aether Cyan",
      sky: "Sky",
      violet: "Violet",
      emerald: "Emerald",
      amber: "Amber",
    });
  });

  test("normalizeAppearance preserves all valid combinations and recovers gracefully from invalid inputs", () => {
    const themes: readonly Theme[] = ["system", "dark", "light"];
    const densities: readonly Density[] = ["comfortable", "compact"];

    for (const theme of themes) {
      for (const accent of EXPECTED_ACCENTS) {
        for (const density of densities) {
          expect(normalizeAppearance({ theme, accent, density })).toEqual({
            theme,
            accent,
            density,
          });
        }
      }
    }

    // Non-object / empty inputs fall back completely to defaults
    for (const bad of [null, undefined, "", "emerald", 42, true, [], {}]) {
      expect(normalizeAppearance(bad)).toEqual(defaults);
    }

    // Field-by-field recovery preserves valid sibling properties
    expect(normalizeAppearance({ theme: "light", accent: "cobalt", density: "compact" })).toEqual({
      theme: "light",
      accent: defaults.accent,
      density: "compact",
    });
    expect(normalizeAppearance({ theme: "midnight", accent: "emerald", density: "compact" })).toEqual({
      theme: defaults.theme,
      accent: "emerald",
      density: "compact",
    });
    expect(normalizeAppearance({ theme: "dark", accent: "amber", density: "cozy" })).toEqual({
      theme: "dark",
      accent: "amber",
      density: defaults.density,
    });
    expect(normalizeAppearance({ theme: 1, accent: null, density: false })).toEqual(defaults);
    expect(normalizeAppearance({ theme: "dark", accent: "EMERALD", density: "comfortable" })).toEqual({
      theme: "dark",
      accent: defaults.accent,
      density: "comfortable",
    });
  });

  test("readCachedAppearance and writeCachedAppearance round-trip all 6 accents and survive corrupt/unavailable storage", () => {
    const storage = createMemoryStorage();

    // Missing key falls back to defaults
    expect(readCachedAppearance(storage)).toEqual(defaults);

    // Round-trip all 6 accents
    const themes: readonly Theme[] = ["system", "dark", "light"];
    EXPECTED_ACCENTS.forEach((accent, idx) => {
      const value: Appearance = {
        theme: themes[idx % themes.length],
        accent,
        density: idx % 2 === 0 ? "comfortable" : "compact",
      };
      writeCachedAppearance(value, storage);
      const rawStored = storage.getItem(APPEARANCE_STORAGE_KEY);
      expect(rawStored).not.toBeNull();
      expect(JSON.parse(rawStored!)).toEqual(value);
      expect(readCachedAppearance(storage)).toEqual(value);
    });

    // Corrupt / malformed / partially invalid JSON recovers cleanly
    for (const raw of ["{not-json", "", "null", "123", '"amber"']) {
      const corrupt = createMemoryStorage({ [APPEARANCE_STORAGE_KEY]: raw });
      expect(readCachedAppearance(corrupt)).toEqual(defaults);
    }

    const partialInvalid = createMemoryStorage({
      [APPEARANCE_STORAGE_KEY]: JSON.stringify({
        theme: "light",
        accent: "unknown-color",
        density: "compact",
      }),
    });
    expect(readCachedAppearance(partialInvalid)).toEqual({
      theme: "light",
      accent: defaults.accent,
      density: "compact",
    });

    // Null or throwing storage never throws
    expect(readCachedAppearance(null)).toEqual(defaults);
    expect(() => writeCachedAppearance(defaults, null)).not.toThrow();

    const throwingStorage: Pick<Storage, "getItem" | "setItem"> = {
      getItem() {
        throw new Error("SecurityError: storage blocked");
      },
      setItem() {
        throw new Error("QuotaExceededError");
      },
    };
    expect(readCachedAppearance(throwingStorage)).toEqual(defaults);
    expect(() => writeCachedAppearance({ theme: "dark", accent: "violet", density: "compact" }, throwingStorage)).not.toThrow();
  });

  test("resolveThemeMode honors explicit themes and tracks prefersLight for system", () => {
    expect(resolveThemeMode("dark", false)).toBe("dark");
    expect(resolveThemeMode("dark", true)).toBe("dark");
    expect(resolveThemeMode("light", false)).toBe("light");
    expect(resolveThemeMode("light", true)).toBe("light");
    expect(resolveThemeMode("system", false)).toBe("dark");
    expect(resolveThemeMode("system", true)).toBe("light");
  });

  test("applyAppearanceToRoot updates dataset and colorScheme across all 6 accents x light/dark/system", () => {
    const themes: readonly Theme[] = ["dark", "light", "system"];
    const densities: readonly Density[] = ["comfortable", "compact"];

    for (const accent of EXPECTED_ACCENTS) {
      for (const theme of themes) {
        for (const prefersLight of [false, true]) {
          const density = densities[prefersLight ? 1 : 0];
          const root = {
            dataset: {} as DOMStringMap,
            style: { colorScheme: "" },
          };
          const expectedResolved = resolveThemeMode(theme, prefersLight);

          applyAppearanceToRoot(root, { theme, accent, density }, prefersLight);

          expect(root.dataset.theme).toBe(expectedResolved);
          expect(root.dataset.themePreference).toBe(theme);
          expect(root.dataset.accent).toBe(accent);
          expect(root.dataset.density).toBe(density);
          expect(root.style.colorScheme).toBe(expectedResolved);
        }
      }
    }

    // Works cleanly when style is omitted
    const stylelessRoot = { dataset: {} as DOMStringMap };
    expect(() =>
      applyAppearanceToRoot(stylelessRoot, { theme: "light", accent: "teal", density: "compact" }, false),
    ).not.toThrow();
    expect(stylelessRoot.dataset.theme).toBe("light");
    expect(stylelessRoot.dataset.themePreference).toBe("light");
    expect(stylelessRoot.dataset.accent).toBe("teal");
    expect(stylelessRoot.dataset.density).toBe("compact");
  });

  test("hydrateAppearanceBeforeRender synchronously reads cached appearance and applies it to documentElement", () => {
    const prevDoc = Object.getOwnPropertyDescriptor(globalThis, "document");
    const prevWin = Object.getOwnPropertyDescriptor(globalThis, "window");
    const prevStorage = Object.getOwnPropertyDescriptor(globalThis, "localStorage");

    const runHydration = (cached: Appearance | null, prefersLight: boolean) => {
      const storage = createMemoryStorage(
        cached ? { [APPEARANCE_STORAGE_KEY]: JSON.stringify(cached) } : {},
      );
      const root = {
        dataset: { theme: "system", accent: "indigo", density: "comfortable" } as DOMStringMap,
        style: { colorScheme: "" },
      };

      Object.defineProperty(globalThis, "document", {
        configurable: true,
        writable: true,
        value: { documentElement: root },
      });
      Object.defineProperty(globalThis, "localStorage", {
        configurable: true,
        writable: true,
        value: storage,
      });
      Object.defineProperty(globalThis, "window", {
        configurable: true,
        writable: true,
        value: {
          localStorage: storage,
          matchMedia: (query: string) => ({
            matches: query === "(prefers-color-scheme: light)" ? prefersLight : false,
            media: query,
            addEventListener: () => {},
            removeEventListener: () => {},
          }),
        },
      });

      return { returned: hydrateAppearanceBeforeRender(), root };
    };

    try {
      const systemLightAmber = runHydration(
        { theme: "system", accent: "amber", density: "compact" },
        true,
      );
      expect(systemLightAmber.returned).toEqual({
        theme: "system",
        accent: "amber",
        density: "compact",
      });
      expect(systemLightAmber.root.dataset.theme).toBe("light");
      expect(systemLightAmber.root.dataset.themePreference).toBe("system");
      expect(systemLightAmber.root.dataset.accent).toBe("amber");
      expect(systemLightAmber.root.dataset.density).toBe("compact");
      expect(systemLightAmber.root.style.colorScheme).toBe("light");

      const explicitDarkEmerald = runHydration(
        { theme: "dark", accent: "emerald", density: "comfortable" },
        true,
      );
      expect(explicitDarkEmerald.returned).toEqual({
        theme: "dark",
        accent: "emerald",
        density: "comfortable",
      });
      expect(explicitDarkEmerald.root.dataset.theme).toBe("dark");
      expect(explicitDarkEmerald.root.dataset.themePreference).toBe("dark");
      expect(explicitDarkEmerald.root.dataset.accent).toBe("emerald");
      expect(explicitDarkEmerald.root.style.colorScheme).toBe("dark");

      const fallbackEmpty = runHydration(null, false);
      expect(fallbackEmpty.returned).toEqual(defaults);
      expect(fallbackEmpty.root.dataset.theme).toBe("dark");
      expect(fallbackEmpty.root.dataset.accent).toBe("indigo");
    } finally {
      restoreGlobalProperty("document", prevDoc);
      restoreGlobalProperty("window", prevWin);
      restoreGlobalProperty("localStorage", prevStorage);
    }
  });

  test("AppearanceControls SSR renders all 6 data-swatch choices, labels, and active aria-pressed state", () => {
    for (const activeAccent of EXPECTED_ACCENTS) {
      const html = renderToStaticMarkup(
        React.createElement(AppearanceControls, {
          value: { theme: "dark", accent: activeAccent, density: "comfortable" },
          change: () => {},
        }),
      );

      for (const accent of EXPECTED_ACCENTS) {
        expect(html).toContain(`data-swatch="${accent}"`);
        expect(html).toContain(accentLabels[accent]);
      }

      const swatchTags = [...html.matchAll(/<button\b[^>]*\bdata-swatch="([^"]+)"[^>]*>/g)];
      expect(swatchTags).toHaveLength(EXPECTED_ACCENTS.length);
      expect(swatchTags.map((m) => m[1])).toEqual([...EXPECTED_ACCENTS]);

      for (const [tag, swatchName] of swatchTags) {
        const expectedPressed = swatchName === activeAccent ? "true" : "false";
        expect(tag).toContain(`aria-pressed="${expectedPressed}"`);
        if (swatchName === activeAccent) {
          expect(tag).toMatch(/\bclass="[^"]*\bswatch-choice\b[^"]*\bon\b[^"]*"/);
        } else {
          expect(tag).not.toMatch(/\bclass="[^"]*\bon\b[^"]*"/);
        }
      }
    }

    // Compact variant still renders all 6 swatches cleanly
    const compactHtml = renderToStaticMarkup(
      React.createElement(AppearanceControls, {
        value: { theme: "light", accent: "violet", density: "compact" },
        change: () => {},
        compact: true,
      }),
    );
    expect([...compactHtml.matchAll(/data-swatch="([^"]+)"/g)].map((m) => m[1])).toEqual([
      ...EXPECTED_ACCENTS,
    ]);
  });
});

// =============================================================================
// 2. Live CSS & WCAG 2.1 AA Contrast Verification (Parsed Directly from styles.css)
// =============================================================================

describe("Live CSS Accent Palettes & WCAG 2.1 AA Contrast (apps/desktop/src/styles.css)", () => {
  const stylesPath = path.join(srcDir, "styles.css");
  const stylesSource = readFileSync(stylesPath, "utf8");
  const parsed = parseStylesheet(stylesSource);
  const systemLightMedia = "(prefers-color-scheme: light)";

  function readAccentPalette(
    accent: Accent,
    themeScope: "dark" | "light" | "system-light",
  ): Record<AccentTokenName, string> {
    const selector =
      themeScope === "dark"
        ? `:root[data-theme="dark"][data-accent="${accent}"]`
        : themeScope === "light"
          ? `:root[data-theme="light"][data-accent="${accent}"]`
          : `:root:not([data-theme="dark"])[data-accent="${accent}"]`;
    const media = themeScope === "system-light" ? systemLightMedia : null;
    const decls = getMergedDeclarations(parsed.rules, selector, media);

    const palette = {} as Record<AccentTokenName, string>;
    for (const token of REQUIRED_ACCENT_TOKENS) {
      expect({ accent, themeScope, token, value: decls[token] ?? null }).toEqual({
        accent,
        themeScope,
        token,
        value: expect.any(String),
      });
      palette[token] = decls[token];
    }
    return palette;
  }

  function readThemeSurfaces(mode: "dark" | "light") {
    const selector = mode === "dark" ? ':root[data-theme="dark"]' : ':root[data-theme="light"]';
    const decls = getMergedDeclarations(parsed.rules, selector, null);
    const voidBg = parseColor(decls["--void"]);
    const surface1 = compositeOver(parseColor(decls["--surface-1"]), voidBg);
    const surface2 = compositeOver(parseColor(decls["--surface-2"]), voidBg);
    const elevStops = extractColorsFromValue(decls["--surface-elev"]).map((c) =>
      compositeOver(c, voidBg),
    );
    expect(elevStops.length).toBeGreaterThan(0);

    const surfaceWellOn1 = compositeOver(parseColor(decls["--surface-well"]), surface1);

    // Worst-case surface reduces contrast against accent foreground:
    // - Dark mode: lightest elevated surface (highest luminance)
    // - Light mode: darkest recessed well surface (lowest luminance)
    const allSurfaces = [voidBg, surface1, surface2, surfaceWellOn1, ...elevStops];
    const worst =
      mode === "dark"
        ? allSurfaces.reduce((a, b) => (relativeLuminance(b) > relativeLuminance(a) ? b : a))
        : allSurfaces.reduce((a, b) => (relativeLuminance(b) < relativeLuminance(a) ? b : a));

    return { voidBg, surface1, surface2, surfaceWellOn1, elevStops, base: surface2, worst };
  }

  test("all 6 accents define all 11 --us-accent-* tokens across dark, system-light, explicit-light, and [data-swatch] scopes", () => {
    // @theme inline exposes all 6 Tailwind accent aliases
    expect(parsed.themeInlineDeclarations["--color-accent-solid"]).toBe("var(--us-accent-solid)");
    expect(parsed.themeInlineDeclarations["--color-accent-on-solid"]).toBe("var(--us-accent-on-solid)");
    expect(parsed.themeInlineDeclarations["--color-accent-fg"]).toBe("var(--us-accent-fg)");
    expect(parsed.themeInlineDeclarations["--color-accent-subtle"]).toBe("var(--us-accent-subtle)");
    expect(parsed.themeInlineDeclarations["--color-accent-border"]).toBe("var(--us-accent-border)");
    expect(parsed.themeInlineDeclarations["--color-accent-ring"]).toBe("var(--us-accent-ring)");

    for (const accent of EXPECTED_ACCENTS) {
      const darkPalette = readAccentPalette(accent, "dark");
      const lightPalette = readAccentPalette(accent, "light");
      const systemLightPalette = readAccentPalette(accent, "system-light");

      // System light and explicit light stay in lockstep
      expect(systemLightPalette).toEqual(lightPalette);

      // Default (unqualified) and [data-swatch] selectors resolve to identical palettes
      const defaultDarkDecls = getMergedDeclarations(parsed.rules, `:root[data-accent="${accent}"]`, null);
      const darkSwatchDecls = getMergedDeclarations(
        parsed.rules,
        `:root[data-theme="dark"] [data-swatch="${accent}"]`,
        null,
      );
      const lightSwatchDecls = getMergedDeclarations(
        parsed.rules,
        `:root[data-theme="light"] [data-swatch="${accent}"]`,
        null,
      );
      const systemLightSwatchDecls = getMergedDeclarations(
        parsed.rules,
        `:root:not([data-theme="dark"]) [data-swatch="${accent}"]`,
        systemLightMedia,
      );

      for (const token of REQUIRED_ACCENT_TOKENS) {
        expect(defaultDarkDecls[token]).toBe(darkPalette[token]);
        expect(darkSwatchDecls[token]).toBe(darkPalette[token]);
        expect(lightSwatchDecls[token]).toBe(lightPalette[token]);
        expect(systemLightSwatchDecls[token]).toBe(lightPalette[token]);
      }
    }

    // Default :root / :root[data-theme="light"] fallbacks match indigo
    const rootDefault = getMergedDeclarations(parsed.rules, ":root", null);
    const indigoDark = readAccentPalette("indigo", "dark");
    const lightDefault = getMergedDeclarations(parsed.rules, ':root[data-theme="light"]', null);
    const indigoLight = readAccentPalette("indigo", "light");
    for (const token of REQUIRED_ACCENT_TOKENS) {
      expect(rootDefault[token]).toBe(indigoDark[token]);
      expect(lightDefault[token]).toBe(indigoLight[token]);
    }
  });

  test("all 6 accents have distinct solid colors and clearly separated hues in both dark and light themes", () => {
    for (const mode of ["dark", "light"] as const) {
      const solids = EXPECTED_ACCENTS.map((accent) => {
        const palette = readAccentPalette(accent, mode);
        const color = parseColor(palette["--us-accent-solid"]);
        return {
          accent,
          raw: palette["--us-accent-solid"].toUpperCase(),
          hue: rgbHueDegrees(color),
        };
      });

      expect(new Set(solids.map((s) => s.raw)).size).toBe(EXPECTED_ACCENTS.length);

      for (let i = 0; i < solids.length; i++) {
        for (let j = i + 1; j < solids.length; j++) {
          const separation = circularHueDistance(solids[i].hue, solids[j].hue);
          const minHueSeparation = mode === "light" ? 15 : 8;
          expect({
            mode,
            pair: `${solids[i].accent}/${solids[j].accent}`,
            separation: Number(separation.toFixed(2)),
            ok: separation >= minHueSeparation,
          }).toEqual({
            mode,
            pair: `${solids[i].accent}/${solids[j].accent}`,
            separation: Number(separation.toFixed(2)),
            ok: true,
          });
        }
      }
    }
  });

  test("every accent x dark/light theme satisfies WCAG 2.1 AA contrast ratios against live styles.css surfaces", () => {
    for (const mode of ["dark", "light"] as const) {
      const surfaces = readThemeSurfaces(mode);

      for (const accent of EXPECTED_ACCENTS) {
        const palette = readAccentPalette(accent, mode);
        const solid = parseColor(palette["--us-accent-solid"]);
        const solidHover = parseColor(palette["--us-accent-solid-hover"]);
        const solidPressed = parseColor(palette["--us-accent-solid-pressed"]);
        const onSolid = parseColor(palette["--us-accent-on-solid"]);
        const fg = parseColor(palette["--us-accent-fg"]);
        const subtle = parseColor(palette["--us-accent-subtle"]);
        const subtleHover = parseColor(palette["--us-accent-subtle-hover"]);
        const ring = parseColor(palette["--us-accent-ring"]);

        const textChecks: Array<{ label: string; ratio: number }> = [
          { label: "on-solid / solid", ratio: contrastRatio(onSolid, solid) },
          { label: "on-solid / solid-hover", ratio: contrastRatio(onSolid, solidHover) },
          { label: "on-solid / solid-pressed", ratio: contrastRatio(onSolid, solidPressed) },
          { label: "fg / base surface", ratio: contrastRatio(fg, surfaces.base) },
          { label: "fg / worst surface", ratio: contrastRatio(fg, surfaces.worst) },
          { label: "fg / subtle over base", ratio: contrastRatio(fg, compositeOver(subtle, surfaces.base)) },
          { label: "fg / subtle over worst", ratio: contrastRatio(fg, compositeOver(subtle, surfaces.worst)) },
          {
            label: "fg / subtle-hover over base",
            ratio: contrastRatio(fg, compositeOver(subtleHover, surfaces.base)),
          },
          {
            label: "fg / subtle-hover over worst",
            ratio: contrastRatio(fg, compositeOver(subtleHover, surfaces.worst)),
          },
        ];

        for (const check of textChecks) {
          expect({
            mode,
            accent,
            check: check.label,
            ratio: Number(check.ratio.toFixed(2)),
            passesAA: check.ratio >= 4.5,
          }).toEqual({
            mode,
            accent,
            check: check.label,
            ratio: Number(check.ratio.toFixed(2)),
            passesAA: true,
          });
        }

        const nonTextChecks: Array<{ label: string; ratio: number }> = [
          { label: "solid / base surface", ratio: contrastRatio(solid, surfaces.base) },
          { label: "solid / worst surface", ratio: contrastRatio(solid, surfaces.worst) },
          {
            label: "ring composited / base surface",
            ratio: contrastRatio(compositeOver(ring, surfaces.base), surfaces.base),
          },
          {
            label: "ring composited / worst surface",
            ratio: contrastRatio(compositeOver(ring, surfaces.worst), surfaces.worst),
          },
        ];

        for (const check of nonTextChecks) {
          expect({
            mode,
            accent,
            check: check.label,
            ratio: Number(check.ratio.toFixed(2)),
            passesNonTextAA: check.ratio >= 3.0,
          }).toEqual({
            mode,
            accent,
            check: check.label,
            ratio: Number(check.ratio.toFixed(2)),
            passesNonTextAA: true,
          });
        }
      }
    }
  });
});

// =============================================================================
// 3. CSS Interactive Binding & Semantic Preservation Contracts
// =============================================================================

describe("CSS Interactive Accent Bindings & Semantic Preservation Contracts", () => {
  const stylesSource = readFileSync(path.join(srcDir, "styles.css"), "utf8");
  const viteConfigSource = readFileSync(path.join(desktopDir, "vite.config.ts"), "utf8");
  const parsed = parseStylesheet(stylesSource);

  test("vite.config.ts inserts generated design tokens after leading @import so styles.css palettes win", () => {
    expect(stylesSource.trimStart().startsWith('@import "tailwindcss";')).toBe(true);
    expect(viteConfigSource).toContain('name: "unisync-design-tokens"');
    expect(viteConfigSource).toContain('enforce: "pre"');
    expect(viteConfigSource).toContain("function insertAfterLeadingImports");
    expect(viteConfigSource).toMatch(
      /if\s*\(cleanId\.endsWith\("\/src\/styles\.css"\)\)\s*return\s+insertAfterLeadingImports\(source,\s*palette\);/,
    );
    expect(viteConfigSource).not.toContain("`${source}\\n${palette}`");
  });

  test("styles.css binds interactive selection, focus, active controls, toggles, swatches, lists, and overlays to --us-accent-*", () => {
    const requiredBindings: Array<{
      selector: string;
      props: Array<{ prop: string; token: string }>;
    }> = [
      {
        selector: "::selection",
        props: [
          { prop: "background", token: "--us-accent-solid" },
          { prop: "color", token: "--us-accent-on-solid" },
        ],
      },
      {
        selector: ":focus-visible",
        props: [{ prop: "outline", token: "--us-accent-ring" }],
      },
      {
        selector: "input",
        props: [{ prop: "accent-color", token: "--us-accent-solid" }],
      },
      {
        selector: "progress",
        props: [{ prop: "accent-color", token: "--us-accent-solid" }],
      },
      {
        selector: ".accent-text",
        props: [{ prop: "color", token: "--us-accent-fg" }],
      },
      {
        selector: ".seg button.on",
        props: [
          { prop: "background", token: "--us-accent-solid" },
          { prop: "color", token: "--us-accent-on-solid" },
        ],
      },
      {
        selector: '.segments button[aria-pressed="true"]',
        props: [
          { prop: "background", token: "--us-accent-solid" },
          { prop: "color", token: "--us-accent-on-solid" },
        ],
      },
      {
        selector: ".btn.pri",
        props: [
          { prop: "background", token: "--us-accent-solid" },
          { prop: "color", token: "--us-accent-on-solid" },
          { prop: "border-color", token: "--us-accent-solid" },
        ],
      },
      {
        selector: ".btn.pri:hover:not(:disabled)",
        props: [{ prop: "background", token: "--us-accent-solid-hover" }],
      },
      {
        selector: ".btn.pri:active:not(:disabled)",
        props: [{ prop: "background", token: "--us-accent-solid-pressed" }],
      },
      {
        selector: ".btn.accent",
        props: [
          { prop: "background", token: "--us-accent-subtle" },
          { prop: "border-color", token: "--us-accent-border" },
          { prop: "color", token: "--us-accent-fg" },
        ],
      },
      {
        selector: ".dot.accent",
        props: [{ prop: "background", token: "--us-accent-solid" }],
      },
      {
        selector: ".dropdown-item.on",
        props: [
          { prop: "background", token: "--us-accent-subtle" },
          { prop: "color", token: "--us-accent-fg" },
        ],
      },
      {
        selector: ".search-box:focus-within",
        props: [
          { prop: "border-color", token: "--us-accent-border" },
          { prop: "box-shadow", token: "--us-accent-subtle" },
        ],
      },
      {
        selector: ".fchip.on",
        props: [
          { prop: "background", token: "--us-accent-subtle" },
          { prop: "color", token: "--us-accent-fg" },
          { prop: "border-color", token: "--us-accent-border" },
        ],
      },
      {
        selector: ".list-row.on",
        props: [
          { prop: "background", token: "--us-accent-subtle" },
          { prop: "border-color", token: "--us-accent-border" },
        ],
      },
      {
        selector: ".list-row.on::before",
        props: [
          { prop: "background", token: "--us-accent-solid" },
          { prop: "box-shadow", token: "--us-accent-glow" },
        ],
      },
      {
        selector: ".list-row.checked",
        props: [
          { prop: "background", token: "--us-accent-subtle-hover" },
          { prop: "border-color", token: "--us-accent-border" },
        ],
      },
      {
        selector: ".row-chk",
        props: [{ prop: "color", token: "--us-accent-on-solid" }],
      },
      {
        selector: ".row-chk.on",
        props: [
          { prop: "background", token: "--us-accent-solid" },
          { prop: "border-color", token: "--us-accent-solid" },
        ],
      },
      {
        selector: ".selection-dock",
        props: [
          { prop: "border", token: "--us-accent-border" },
          { prop: "box-shadow", token: "--us-accent-glow" },
        ],
      },
      {
        selector: ".detail-hero-card::before",
        props: [{ prop: "background", token: "--us-accent-subtle-on-canvas" }],
      },
      {
        selector: ".qb-pill:hover",
        props: [
          { prop: "border-color", token: "--us-accent-border" },
          { prop: "background", token: "--us-accent-subtle" },
        ],
      },
      {
        selector: ".inline-edit-textarea",
        props: [{ prop: "border", token: "--us-accent-border" }],
      },
      {
        selector: ".focusable-input:focus",
        props: [
          { prop: "border-color", token: "--us-accent-border" },
          { prop: "box-shadow", token: "--us-accent-subtle" },
        ],
      },
      {
        selector: ".dev-row.is-active",
        props: [
          { prop: "background", token: "--us-accent-subtle" },
          { prop: "border-color", token: "--us-accent-border" },
        ],
      },
      {
        selector: ".settings-nav-item.on",
        props: [
          { prop: "background", token: "--us-accent-subtle" },
          { prop: "color", token: "--us-accent-fg" },
          { prop: "border-color", token: "--us-accent-border" },
        ],
      },
      {
        selector: ".settings-content input:focus",
        props: [
          { prop: "border-color", token: "--us-accent-border" },
          { prop: "box-shadow", token: "--us-accent-subtle" },
        ],
      },
      {
        selector: ".switch:checked",
        props: [
          { prop: "background", token: "--us-accent-solid" },
          { prop: "border-color", token: "--us-accent-solid" },
        ],
      },
      {
        selector: ".switch:checked::after",
        props: [{ prop: "background", token: "--us-accent-on-solid" }],
      },
      {
        selector: ".swatch-choice.on",
        props: [
          { prop: "border-color", token: "--us-accent-border" },
          { prop: "color", token: "--us-accent-fg" },
          { prop: "background", token: "--us-accent-subtle" },
        ],
      },
      {
        selector: ".accent-dot",
        props: [
          { prop: "background", token: "--us-accent-solid" },
          { prop: "color", token: "--us-accent-on-solid" },
        ],
      },
      {
        selector: ".qs-tab.on",
        props: [
          { prop: "background", token: "--us-accent-subtle" },
          { prop: "color", token: "--us-accent-fg" },
          { prop: "border-color", token: "--us-accent-border" },
        ],
      },
      {
        selector: ".qs-tab.drag-target",
        props: [
          { prop: "border-color", token: "--us-accent-solid" },
          { prop: "background", token: "--us-accent-subtle" },
        ],
      },
      {
        selector: ".qs-search:focus-within",
        props: [
          { prop: "border-color", token: "--us-accent-border" },
          { prop: "box-shadow", token: "--us-accent-subtle" },
        ],
      },
      {
        selector: ".qs-card.focused",
        props: [
          { prop: "border-color", token: "--us-accent-solid" },
          { prop: "box-shadow", token: "--us-accent-ring" },
        ],
      },
      {
        selector: ".qs-card.selected",
        props: [
          { prop: "border-color", token: "--us-accent-solid" },
          { prop: "box-shadow", token: "--us-accent-ring" },
        ],
      },
      {
        selector: ".qs-ord-chk.on",
        props: [
          { prop: "background", token: "--us-accent-solid" },
          { prop: "border-color", token: "--us-accent-solid" },
        ],
      },
      {
        selector: ".qs-row3.morph-sel",
        props: [
          { prop: "border-top", token: "--us-accent-border" },
          { prop: "background", token: "--us-accent-subtle" },
        ],
      },
      {
        selector: ".stack-qbar",
        props: [
          { prop: "border-bottom", token: "--us-accent-border" },
          { prop: "background", token: "--us-accent-subtle" },
        ],
      },
      {
        selector: ".stack-row.on",
        props: [
          { prop: "background", token: "--us-accent-subtle" },
          { prop: "border-color", token: "--us-accent-border" },
        ],
      },
      {
        selector: ".stack-row.on::before",
        props: [
          { prop: "background", token: "--us-accent-solid" },
          { prop: "box-shadow", token: "--us-accent-glow" },
        ],
      },
      {
        selector: ".fifo-hud",
        props: [
          { prop: "border", token: "--us-accent-border" },
          { prop: "box-shadow", token: "--us-accent-glow" },
        ],
      },
    ];

    for (const { selector, props } of requiredBindings) {
      const decls = getMergedDeclarations(parsed.rules, selector, null);
      for (const { prop, token } of props) {
        expect({ selector, prop, value: decls[prop] ?? "" }).toEqual({
          selector,
          prop,
          value: expect.stringContaining(token),
        });
      }
    }
  });

  test("Plane 1 spaces/trust/status, Plane 2 content types, and semantic overrides stay invariant and never use --us-accent-*", () => {
    const darkTokens = getMergedDeclarations(parsed.rules, ':root[data-theme="dark"]', null);
    const lightTokens = getMergedDeclarations(parsed.rules, ':root[data-theme="light"]', null);

    // Plane 1 & Plane 2 invariant palette tokens
    expect(darkTokens["--sig-em"]).toBe("#2FE39A");
    expect(darkTokens["--sig-work"]).toBe("#60A5FA");
    expect(darkTokens["--sig-cyan"]).toBe("#67E3F9");
    expect(darkTokens["--sig-amber"]).toBe("#F5B94E");
    expect(darkTokens["--sig-rose"]).toBe("#F47E96");
    expect(darkTokens["--sig-iris"]).toBe("#93A8FF");
    expect(darkTokens["--sig-violet"]).toBe("#C49BFF");

    expect(lightTokens["--sig-em"]).toBe("#0E8A58");
    expect(lightTokens["--sig-work"]).toBe("#1D4ED8");
    expect(lightTokens["--sig-cyan"]).toBe("#0D799E");
    expect(lightTokens["--sig-amber"]).toBe("#A66109");
    expect(lightTokens["--sig-rose"]).toBe("#BE3B58");
    expect(lightTokens["--sig-iris"]).toBe("#4353D8");
    expect(lightTokens["--sig-violet"]).toBe("#6D3CC9");

    const semanticRules: Array<{ selector: string; mustContain: string[] }> = [
      { selector: ".seg button.on-em", mustContain: ["--sig-em"] },
      { selector: ".seg button.on-work", mustContain: ["--sig-work"] },
      { selector: ".seg button.on-cyan", mustContain: ["--sig-cyan"] },
      { selector: ".btn.em", mustContain: ["--sig-em"] },
      { selector: ".btn.work", mustContain: ["--sig-work"] },
      { selector: ".btn.cyan", mustContain: ["--sig-cyan"] },
      { selector: ".btn.cyan-pri", mustContain: ["--sig-cyan", "--sig-cyan-ink"] },
      { selector: ".btn.amb", mustContain: ["--sig-amber"] },
      { selector: ".btn.rose", mustContain: ["--sig-rose"] },
      { selector: ".button.danger", mustContain: ["--sig-rose"] },
      { selector: ".space-pip.personal", mustContain: ["--sig-em"] },
      { selector: ".space-pip.work", mustContain: ["--sig-work"] },
      { selector: ".dot", mustContain: ["--sig-em"] },
      { selector: ".dot.amb", mustContain: ["--sig-amber"] },
      { selector: ".dot.cyan", mustContain: ["--sig-cyan"] },
      { selector: ".dot.rose", mustContain: ["--sig-rose"] },
      { selector: ".dot.work", mustContain: ["--sig-work"] },
      { selector: ".kind-badge.k-otp", mustContain: ["--sig-amber"] },
      { selector: ".kind-badge.k-image", mustContain: ["--sig-iris"] },
      { selector: ".kind-badge.k-pdf", mustContain: ["--sig-rose"] },
      { selector: ".kind-badge.k-file", mustContain: ["--sig-rose"] },
      { selector: ".kind-badge.k-code", mustContain: ["--sig-violet"] },
      { selector: ".kind-badge.k-link", mustContain: ["--sig-em"] },
      { selector: ".kind-badge.k-url", mustContain: ["--sig-em"] },
      { selector: ".list-row.on.work-on::before", mustContain: ["--sig-work"] },
      { selector: ".list-row.team-row.on::before", mustContain: ["--sig-cyan"] },
      { selector: ".stack-row.work-on.on::before", mustContain: ["--sig-work"] },
      { selector: ".dispatch-shell .row-chk", mustContain: ["--sig-cyan-ink"] },
      { selector: ".edge-blade .row-chk", mustContain: ["--sig-cyan-ink"] },
      { selector: ".dispatch-shell .row-chk.on", mustContain: ["--sig-cyan"] },
      { selector: ".edge-blade .row-chk.on", mustContain: ["--sig-cyan"] },
      { selector: ".qs-tab.team-tab.on", mustContain: ["--sig-cyan"] },
      { selector: ".qb-pill.team-qb", mustContain: ["--sig-cyan"] },
      { selector: ".fchip.otp-chip", mustContain: ["--sig-amber"] },
      { selector: ".fchip.otp-chip.on", mustContain: ["--sig-amber"] },
      { selector: ".otp-pill-hud", mustContain: ["--sig-amber-bdr"] },
      { selector: ".edge-blade", mustContain: ["--sig-cyan-bdr"] },
      { selector: ".dispatch-shell", mustContain: ["--sig-cyan-bdr"] },
      { selector: ".shield-drawer", mustContain: ["--sig-amber-bdr"] },
      { selector: ".danger-text", mustContain: ["--sig-rose"] },
      { selector: ".error-recovery-detail", mustContain: ["--sig-rose"] },
      { selector: ".receipt-state-badge.st-verified", mustContain: ["--sig-em"] },
      { selector: ".receipt-state-badge.st-streaming", mustContain: ["--sig-cyan"] },
      { selector: ".receipt-state-badge.st-queued", mustContain: ["--sig-amber"] },
      { selector: ".receipt-state-badge.st-failed", mustContain: ["--sig-rose"] },
    ];

    for (const { selector, mustContain } of semanticRules) {
      const decls = getMergedDeclarations(parsed.rules, selector, null);
      const serialized = Object.values(decls).join(" ");
      expect({ selector, hasDeclarations: serialized.length > 0 }).toEqual({
        selector,
        hasDeclarations: true,
      });
      for (const expectedToken of mustContain) {
        expect({ selector, expectedToken, serialized }).toEqual({
          selector,
          expectedToken,
          serialized: expect.stringContaining(expectedToken),
        });
      }
      expect({ selector, leaksAccent: serialized.includes("--us-accent-") }).toEqual({
        selector,
        leaksAccent: false,
      });
    }

    // Cascade order: semantic overrides must appear AFTER accent-bound base rules
    expect(getLastRuleIndex(parsed.rules, ".list-row.on.work-on::before")).toBeGreaterThan(
      getLastRuleIndex(parsed.rules, ".list-row.on::before"),
    );
    expect(getLastRuleIndex(parsed.rules, ".list-row.team-row.on::before")).toBeGreaterThan(
      getLastRuleIndex(parsed.rules, ".list-row.on::before"),
    );
    expect(getLastRuleIndex(parsed.rules, ".stack-row.work-on.on::before")).toBeGreaterThan(
      getLastRuleIndex(parsed.rules, ".stack-row.on::before"),
    );
    expect(getLastRuleIndex(parsed.rules, ".dispatch-shell .row-chk.on")).toBeGreaterThan(
      getLastRuleIndex(parsed.rules, ".row-chk.on"),
    );
    expect(getLastRuleIndex(parsed.rules, ".edge-blade .row-chk.on")).toBeGreaterThan(
      getLastRuleIndex(parsed.rules, ".row-chk.on"),
    );
    expect(getLastRuleIndex(parsed.rules, ".qs-tab.team-tab.on")).toBeGreaterThan(
      getLastRuleIndex(parsed.rules, ".qs-tab.on"),
    );
    expect(getLastRuleIndex(parsed.rules, ".fchip.otp-chip.on")).toBeGreaterThan(
      getLastRuleIndex(parsed.rules, ".fchip.on"),
    );

    // Cascade order: layout/style modifiers must not clobber accent or semantic variant colors
    const btnIconOnlyDecls = getMergedDeclarations(parsed.rules, ".btn.icon-only", null);
    expect(btnIconOnlyDecls["width"]).toBeDefined();
    expect(btnIconOnlyDecls["height"]).toBeDefined();
    expect(btnIconOnlyDecls["background"]).toBeUndefined();
    expect(btnIconOnlyDecls["background-color"]).toBeUndefined();
    expect(btnIconOnlyDecls["border"]).toBeUndefined();
    expect(btnIconOnlyDecls["border-color"]).toBeUndefined();
    expect(btnIconOnlyDecls["color"]).toBeUndefined();

    const iconButtonDecls = getMergedDeclarations(parsed.rules, ".icon-button", null);
    expect(iconButtonDecls["color"]).toBe("var(--ink-2)");
    expect(iconButtonDecls["border"]).toContain("transparent");

    const qsTabEphemeralDecls = getMergedDeclarations(parsed.rules, ".qs-tab.ephemeral", null);
    const qsTabOnDecls = getMergedDeclarations(parsed.rules, ".qs-tab.on", null);
    expect(qsTabEphemeralDecls["border-style"]).toBe("dashed");
    expect(qsTabOnDecls["border-style"]).toBeUndefined();
    expect(getLastRuleIndex(parsed.rules, ".qs-tab.on")).toBeGreaterThan(
      getLastRuleIndex(parsed.rules, ".qs-tab.ephemeral"),
    );
  });
});

// =============================================================================
// 4. Multi-Window Live Sync & CSP Wiring Contracts
// =============================================================================

describe("Multi-Window Appearance Sync & CSP Wiring Contracts", () => {
  test("main.tsx hydrates cached appearance synchronously before ReactDOM.createRoot", () => {
    const mainSource = readFileSync(path.join(srcDir, "main.tsx"), "utf8");
    expect(mainSource).toMatch(
      /import\s*\{[^}]*\bhydrateAppearanceBeforeRender\b[^}]*\}\s*from\s*["']\.\/appearance["']/,
    );
    const hydrateCallIdx = mainSource.indexOf("hydrateAppearanceBeforeRender()");
    const createRootIdx = mainSource.indexOf("createRoot(");
    expect(hydrateCallIdx).toBeGreaterThan(-1);
    expect(createRootIdx).toBeGreaterThan(-1);
    expect(hydrateCallIdx).toBeLessThan(createRootIdx);
  });

  test("index.html defaults to data-theme=\"system\" and stays CSP-clean with zero inline scripts", () => {
    const htmlSource = readFileSync(path.join(desktopDir, "index.html"), "utf8");
    const htmlTagMatch = htmlSource.match(/<html\b[^>]*>/i);
    expect(htmlTagMatch).not.toBeNull();
    const htmlTag = htmlTagMatch![0];
    expect(htmlTag).toContain('data-theme="system"');
    expect(htmlTag).not.toContain('data-theme="dark"');
    expect(htmlTag).toContain('data-accent="indigo"');
    expect(htmlTag).toContain('data-density="comfortable"');

    const scripts = [...htmlSource.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/gi)];
    expect(scripts.length).toBeGreaterThan(0);
    for (const [, attrs, body] of scripts) {
      expect(attrs).toMatch(/\bsrc\s*=\s*["'][^"']+["']/);
      expect(body.trim()).toBe("");
    }
  });

  test("api.ts exposes appearance persistence commands and listens to unisync://appearance-changed", () => {
    const apiSource = readFileSync(path.join(srcDir, "api.ts"), "utf8");
    expect(apiSource).toMatch(/getAppearance\s*:.*["']get_appearance["']/);
    expect(apiSource).toMatch(/setAppearance\s*:.*["']set_appearance["']/);
    expect(apiSource).toMatch(/onAppearanceChanged\s*:[\s\S]*?["']unisync:\/\/appearance-changed["']/);
  });

  test("all 5 desktop window roots wire live appearance synchronization", () => {
    const appearanceSource = readFileSync(path.join(srcDir, "appearance.tsx"), "utf8");
    expect(appearanceSource).toContain("export function useSyncedAppearance");
    expect(appearanceSource).toContain("onAppearanceChanged");
    expect(appearanceSource).toMatch(/["']storage["']/);
    expect(appearanceSource).toContain("APPEARANCE_STORAGE_KEY");

    const appSource = readFileSync(path.join(srcDir, "App.tsx"), "utf8");
    expect(appSource).toContain("readCachedAppearance");
    expect(appSource).toContain("writeCachedAppearance");
    expect(appSource).toContain("useAppearance");
    expect(appSource).toContain("api.getAppearance()");
    expect(appSource).toContain("api.onAppearanceChanged(");

    const auxiliaryRoots = [
      "QuickOverlayHost.tsx",
      "AmbientHud.tsx",
      "ShelfPopover.tsx",
      "OtpPill.tsx",
    ];
    for (const file of auxiliaryRoots) {
      const source = readFileSync(path.join(srcDir, file), "utf8");
      expect({ file, importsHook: /\buseSyncedAppearance\b/.test(source) }).toEqual({
        file,
        importsHook: true,
      });
      expect({ file, callsHook: source.includes("useSyncedAppearance()") }).toEqual({
        file,
        callsHook: true,
      });
    }
  });
});


test("a late save acknowledgement cannot roll back the latest overlay accent", async () => {
  const { overlayAppearance, defaults } = await import("../src/appearance");
  const newer = { ...defaults, accent: "violet" };
  const older = { ...defaults, accent: "amber" };
  const storage = { getItem: () => JSON.stringify(newer) };
  expect(overlayAppearance(older, storage)).toEqual(newer);
  expect(overlayAppearance(older, null)).toEqual(older);
});
