// Generates Aether v5.1 --us-* CSS tokens from design/tokens.json.
// Writes the web and extension token stylesheets and the extension’s on-page design assets.
// Pass --check to fail when an output is out of date instead of writing it.
import { readFile, writeFile } from "node:fs/promises";

const root = new URL("../../../", import.meta.url);
const at = (path) => new URL(path, root);
const tokens = JSON.parse(await readFile(at("design/tokens.json"), "utf8"));

function toKebab(key) {
  return String(key)
    .replace(/([a-z0-9])([A-Z])/g, "$1-$2")
    .replace(/_/g, "-")
    .toLowerCase();
}

function declarations(object, prefix = "us") {
  return Object.entries(object).flatMap(([name, value]) => {
    const segment = toKebab(name);
    const key = prefix ? `${prefix}-${segment}` : segment;
    return value !== null && typeof value === "object"
      ? declarations(value, key)
      : [`  --${key}: ${value};`];
  });
}

function buildModeVariables(mode) {
  const glass = tokens.planes.plane4_glass_materials[mode];
  const p1 = tokens.planes.plane1_trust_and_spaces;
  const p2 = tokens.planes.plane2_content_types;
  const p3 = tokens.planes.plane3_device_hardware_tints;
  const isDark = mode === "dark";

  const variables = [
    `  color-scheme: ${mode};`,
    `  --us-solar-secondary-opacity: ${isDark ? tokens.opacity.duotoneDark : tokens.opacity.duotoneLight};`,
    "",
    "  /* Plane 4 — Glass Surfaces & Specular Rims */",
    `  --us-void: ${glass.void};`,
    `  --us-surface-1: ${glass.surface1};`,
    `  --us-surface-2: ${glass.surface2};`,
    `  --us-surface-card: ${glass.surfaceCard};`,
    `  --us-surface-elev: ${glass.surfaceElev};`,
    `  --us-surface-well: ${glass.surfaceWell};`,
    `  --us-surface-bar: ${glass.surfaceBar};`,
    `  --us-rim: ${glass.rim};`,
    `  --us-rim-hi: ${glass.rimHi};`,
    `  --us-rim-lo: ${glass.rimLo};`,
    `  --us-rim-control: ${tokens.color[mode].border.control};`,
    `  --us-ink-1: ${glass.ink1};`,
    `  --us-ink-2: ${glass.ink2};`,
    `  --us-ink-3: ${glass.ink3};`,
    `  --us-sig-pearl: ${glass.pearl};`,
    `  --us-sig-pearl-ink: ${glass.pearlInk};`,
    "",
    "  /* Plane 1 — Trust, Security & Spaces Signals (Invariant) */",
    `  --us-sig-em: ${p1.personal[mode].fg};`,
    `  --us-sig-em-sub: ${p1.personal[mode].sub};`,
    `  --us-sig-em-bdr: ${p1.personal[mode].bdr};`,
    `  --us-sig-em-ink: ${p1.personal[mode].ink};`,
    `  --us-sig-work: ${p1.work[mode].fg};`,
    `  --us-sig-work-sub: ${p1.work[mode].sub};`,
    `  --us-sig-work-bdr: ${p1.work[mode].bdr};`,
    `  --us-sig-work-ink: ${p1.work[mode].ink};`,
    `  --us-sig-cyan: ${p1.team[mode].fg};`,
    `  --us-sig-cyan-sub: ${p1.team[mode].sub};`,
    `  --us-sig-cyan-bdr: ${p1.team[mode].bdr};`,
    `  --us-sig-cyan-ink: ${p1.team[mode].ink};`,
    `  --us-sig-amber: ${p1.shield_otp[mode].fg};`,
    `  --us-sig-amber-sub: ${p1.shield_otp[mode].sub};`,
    `  --us-sig-amber-bdr: ${p1.shield_otp[mode].bdr};`,
    `  --us-sig-rose: ${p1.danger[mode].fg};`,
    `  --us-sig-rose-sub: ${p1.danger[mode].sub};`,
    `  --us-sig-rose-bdr: ${p1.danger[mode].bdr};`,
    "",
    "  /* Plane 2 — Content-Type Accents (Zero Cyan Collision) */",
    `  --us-sig-iris: ${p2.image[mode].fg};`,
    `  --us-sig-iris-sub: ${p2.image[mode].sub};`,
    `  --us-sig-iris-bdr: ${p2.image[mode].bdr};`,
    `  --us-sig-violet: ${p2.code[mode].fg};`,
    `  --us-sig-violet-sub: ${p2.code[mode].sub};`,
    `  --us-sig-violet-bdr: ${p2.code[mode].bdr};`,
    "",
    "  /* Plane 3 — 8 Non-Colliding Personal Device Hardware Tints */",
    ...p3.map((entry) => `  --us-dev-tint-${entry.slot}: ${entry[mode]};`),
    "",
    "  /* Caustic Ambient & Split-Flap Surfaces */",
    `  --us-dot-off: ${isDark ? "rgba(255, 255, 255, 0.24)" : "rgba(17, 20, 27, 0.25)"};`,
    `  --us-caustic-a: ${isDark ? "rgba(47, 227, 154, 0.075)" : "rgba(255, 255, 255, 0.72)"};`,
    `  --us-caustic-b: ${isDark ? "rgba(103, 227, 249, 0.045)" : "rgba(7, 107, 68, 0.065)"};`,
    `  --us-flap-top: ${isDark ? "linear-gradient(180deg, #232833 0%, #151921 100%)" : "linear-gradient(180deg, #FFFFFF 0%, #EFECE5 100%)"};`,
    `  --us-flap-hinge: ${isDark ? "rgba(0, 0, 0, 0.46)" : "rgba(17, 20, 27, 0.14)"};`,
    "",
    "  /* Semantic Color Map */",
    ...declarations(tokens.color[mode], "us"),
    "",
    "  /* Accent Swatches */",
    ...Object.entries(tokens.accent.palettes).flatMap(([name, palette]) => [
      `  --us-swatch-${name}: ${palette[mode].solid};`,
      `  --us-swatch-on-${name}: ${palette[mode].onSolid};`,
    ]),
    "",
    "  /* Elevation & Specular Glass Shadows */",
    ...Object.entries(tokens.elevation.levels).map(
      ([level, def]) => `  --us-shadow-${toKebab(level)}: ${def.shadow[mode]};`,
    ),
    "  --us-shadow-card: var(--us-shadow-e1);",
    "  --us-shadow-glass: var(--us-shadow-e2);",
    "  --us-shadow-shell: var(--us-shadow-e4);",
    "",
    "  /* Aether Short Aliases (1:1 parity with desktop styles.css) */",
    "  --void: var(--us-void);",
    "  --surface-1: var(--us-surface-1);",
    "  --surface-2: var(--us-surface-2);",
    "  --surface-card: var(--us-surface-card);",
    "  --surface-elev: var(--us-surface-elev);",
    "  --surface-well: var(--us-surface-well);",
    "  --surface-bar: var(--us-surface-bar);",
    "  --rim: var(--us-rim);",
    "  --rim-hi: var(--us-rim-hi);",
    "  --rim-lo: var(--us-rim-lo);",
    "  --rim-control: var(--us-rim-control);",
    "  --ink-1: var(--us-ink-1);",
    "  --ink-2: var(--us-ink-2);",
    "  --ink-3: var(--us-ink-3);",
    "  --sig-pearl: var(--us-sig-pearl);",
    "  --sig-pearl-ink: var(--us-sig-pearl-ink);",
    "  --sig-em: var(--us-sig-em);",
    "  --sig-em-sub: var(--us-sig-em-sub);",
    "  --sig-em-bdr: var(--us-sig-em-bdr);",
    "  --sig-em-ink: var(--us-sig-em-ink);",
    "  --sig-work: var(--us-sig-work);",
    "  --sig-work-sub: var(--us-sig-work-sub);",
    "  --sig-work-bdr: var(--us-sig-work-bdr);",
    "  --sig-work-ink: var(--us-sig-work-ink);",
    "  --sig-cyan: var(--us-sig-cyan);",
    "  --sig-cyan-sub: var(--us-sig-cyan-sub);",
    "  --sig-cyan-bdr: var(--us-sig-cyan-bdr);",
    "  --sig-cyan-ink: var(--us-sig-cyan-ink);",
    "  --sig-amber: var(--us-sig-amber);",
    "  --sig-amber-sub: var(--us-sig-amber-sub);",
    "  --sig-amber-bdr: var(--us-sig-amber-bdr);",
    "  --sig-rose: var(--us-sig-rose);",
    "  --sig-rose-sub: var(--us-sig-rose-sub);",
    "  --sig-rose-bdr: var(--us-sig-rose-bdr);",
    "  --sig-iris: var(--us-sig-iris);",
    "  --sig-iris-sub: var(--us-sig-iris-sub);",
    "  --sig-iris-bdr: var(--us-sig-iris-bdr);",
    "  --sig-violet: var(--us-sig-violet);",
    "  --sig-violet-sub: var(--us-sig-violet-sub);",
    "  --sig-violet-bdr: var(--us-sig-violet-bdr);",
    "  --solar-secondary-opacity: var(--us-solar-secondary-opacity);",
  ];
  return variables;
}

// Names the extension's stylesheets use for the same tokens.
function buildExtensionAliases(mode) {
  const glass = tokens.planes.plane4_glass_materials[mode];
  const p1 = tokens.planes.plane1_trust_and_spaces;
  const signal = (name, token) => [
    `  --us-sig-${name}: ${token.fg};`,
    `  --us-sig-${name}-sub: ${token.sub};`,
    `  --us-sig-${name}-bdr: ${token.bdr};`,
    `  --us-sig-${name}-ink: ${token.ink};`,
  ];
  return [
    "",
    "  /* Extension names */",
    ...signal("personal", p1.personal[mode]),
    ...signal("team", p1.team[mode]),
    `  --us-rim-hover: ${mode === "dark" ? "rgba(255, 255, 255, 0.24)" : "rgba(15, 20, 30, 0.24)"};`,
    `  --us-focus-ring-offset: ${glass.void};`,
    ...Object.entries(tokens.color[mode].contentType).map(([type, value]) => `  --us-content-${type}: ${value};`),
  ];
}

const rootStatic = [
  ":root {",
  `  --us-font-sans: ${tokens.typography.family.sans.web};`,
  `  --us-font-mono: ${tokens.typography.family.mono.web};`,
  `  --us-font-features: ${tokens.typography.features.sansFeatureSettings};`,
  `  --us-solar-stroke-width: 1.75;`,
  `  --us-radius-none: ${tokens.radius.none}px;`,
  `  --us-radius-xs: ${tokens.radius.xs}px;`,
  `  --us-radius-sm: ${tokens.radius.sm}px;`,
  `  --us-radius-md: ${tokens.radius.md}px;`,
  `  --us-radius-lg: ${tokens.radius.lg}px;`,
  `  --us-radius-xl: ${tokens.radius.xl}px;`,
  `  --us-radius-2xl: ${tokens.radius["2xl"]}px;`,
  `  --us-radius-shell: ${tokens.radius.shell}px;`,
  `  --us-radius-full: ${tokens.radius.full}px;`,
  `  --us-motion-snap: ${tokens.motion.duration.snap}ms;`,
  `  --us-motion-fast: ${tokens.motion.duration.fast}ms;`,
  `  --us-motion-normal: ${tokens.motion.duration.normal}ms;`,
  `  --us-motion-slow: ${tokens.motion.duration.slow}ms;`,
  `  --us-motion-spring: ${tokens.motion.duration.spring}ms;`,
  `  --us-ease-out: ${tokens.motion.easing.out};`,
  `  --us-ease-spring: ${tokens.motion.easing.spring};`,
  `  --us-top-bar-h: ${tokens.layout.mainSplit.topBarHeight}px;`,
  `  --us-toolbar-h: ${tokens.layout.mainSplit.toolbarHeight}px;`,
  `  --us-status-bar-h: ${tokens.layout.mainSplit.statusBarHeight}px;`,
  `  --us-opacity-disabled: ${tokens.opacity.disabled};`,
  `  --us-opacity-offline-icon: ${tokens.opacity.offlineIcon};`,
  "}",
];

const defaultTheme = tokens.meta.default_theme || "dark";
const defaultAccent = tokens.accent.default || "indigo";
const orderedModes = defaultTheme === "dark" ? ["dark", "light"] : ["light", "dark"];

function buildStylesheet({ rootVariables = [], modeVariables = () => [] } = {}) {
  const blocks = [
    "/* Generated from design/tokens.json by apps/web/scripts/sync-design.mjs. Do not edit. */",
    [...rootStatic.slice(0, -1), ...rootVariables, "}"].join("\n"),
  ];
  for (const mode of orderedModes) {
    const isDefault = mode === defaultTheme;
    const selector = `[data-theme="${mode}"]`;
    const variables = [...buildModeVariables(mode), ...modeVariables(mode)];
    blocks.push(
      `${isDefault ? `:root,\n:root${selector}` : `:root${selector}`} {\n${variables.join("\n")}\n}`,
    );
    if (mode === "light") {
      blocks.push(
        `@media (prefers-color-scheme: light) {\n  :root[data-theme="system"] {\n${variables
          .map((line) => (line ? `  ${line}` : ""))
          .join("\n")}\n  }\n}`,
      );
    }
    for (const [name, palette] of Object.entries(tokens.accent.palettes)) {
      const accentDecls = declarations(palette[mode], "us-accent");
      const isDefaultAccent = isDefault && name === defaultAccent;
      const accentSelector = isDefaultAccent
        ? `:root,\n:root${selector}[data-accent="${name}"],\n:root[data-theme="system"][data-accent="${name}"]`
        : `:root${selector}[data-accent="${name}"]`;
      blocks.push(`${accentSelector} {\n${accentDecls.join("\n")}\n}`);
      if (mode === "light") {
        blocks.push(
          `@media (prefers-color-scheme: light) {\n  :root[data-theme="system"][data-accent="${name}"] {\n${accentDecls
            .map((line) => `  ${line}`)
            .join("\n")}\n  }\n}`,
        );
      }
    }
  }
  return blocks.join("\n\n") + "\n";
}

// Content scripts keep their styles and logo inside a closed shadow root.
const otpBrand = await readFile(at("assets/icon.svg"), "utf8");
const otpAccentTokens = Object.fromEntries(
  Object.entries(tokens.accent.palettes).map(([accent, palette]) => [
    accent,
    Object.fromEntries(orderedModes.map((mode) => {
      const { solid, onSolid, solidHover, ring } = palette[mode];
      return [mode, { solid, onSolid, solidHover, ring }];
    })),
  ]),
);
const otpDesign = [
  "// Generated by apps/web/scripts/sync-design.mjs. Do not edit.",
  "globalThis.UNISYNC_OTP_DESIGN = " + JSON.stringify({ logo: otpBrand, accents: otpAccentTokens }, null, 2) + ";",
  "",
].join("\n");

const outputs = {
  "apps/extension/otp-design.js": otpDesign,
  "apps/web/src/design.css": buildStylesheet(),
  "apps/extension/design.css": buildStylesheet({
    rootVariables: [
      `  --us-font-feature-sans: ${tokens.typography.features.sansFeatureSettings};`,
      "  --solar-stroke-width: 1.75;",
      `  --us-opacity-duotone-dark: ${tokens.opacity.duotoneDark};`,
      `  --us-opacity-duotone-light: ${tokens.opacity.duotoneLight};`,
    ],
    modeVariables: buildExtensionAliases,
  }),
};

const check = process.argv.includes("--check");
for (const [path, css] of Object.entries(outputs)) {
  if (!check) {
    await writeFile(at(path), css);
    console.log(`Updated ${path}`);
  } else if ((await readFile(at(path), "utf8")).replace(/\r\n/g, "\n") !== css) {
    console.error(`${path} is out of date. Run: node apps/web/scripts/sync-design.mjs`);
    process.exitCode = 1;
  }
}
