import { describe, expect, test } from "bun:test";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { shouldOpenSettingsShortcut } from "../src/App";

const desktopDir = path.resolve(import.meta.dir, "..");
const srcDir = path.join(desktopDir, "src");
const repoRoot = path.resolve(desktopDir, "..", "..");

function walkSourceFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walkSourceFiles(full));
    } else if (/\.(ts|tsx|css)$/.test(entry.name)) {
      out.push(full);
    }
  }
  return out;
}

describe("Aether v5.1 Design Tokens & Icon Manifest Contracts (CD-13, CD-16)", () => {
  test("design/tokens.json defines canonical 4-Plane color+shape tokens and 8 hardware tints", () => {
    const tokensPath = path.join(repoRoot, "design", "tokens.json");
    expect(existsSync(tokensPath)).toBe(true);
    const tokens = JSON.parse(readFileSync(tokensPath, "utf8"));

    expect(tokens.meta.version).toBe("5.1.0");
    expect(tokens.meta.canonical_decisions).toContain("CD-19");

    // Plane 1: Trust & Spaces (shape + color double-encoding, CD-16 / CD-17)
    const p1 = tokens.planes.plane1_trust_and_spaces;
    expect(p1.personal.dark.fg).toBe("#2FE39A");
    expect(p1.personal.light.fg).toBe("#076B44");
    expect(p1.personal.glyph).toBe("●");

    expect(p1.work.dark.fg).toBe("#60A5FA");
    expect(p1.work.light.fg).toBe("#1D4ED8");
    expect(p1.work.glyph).toBe("■");

    expect(p1.team.dark.fg).toBe("#67E3F9");
    expect(p1.team.light.fg).toBe("#0A6687");
    expect(p1.team.glyph).toBe("◆");
    expect(p1.team.invariant).toBe(true);

    // Plane 2: Content Types
    const p2 = tokens.planes.plane2_content_types;
    expect(p2.image.dark.fg).toBe("#93A8FF");
    expect(p2.image.light.fg).toBe("#3C4BCB");
    expect(p2.code.dark.fg).toBe("#C49BFF");
    expect(p2.code.light.fg).toBe("#6D3CC9");

    // Plane 3: 8 non-colliding hardware tints (CD-13)
    const p3: Array<{ slot: number; name: string; dark: string; light: string }> =
      tokens.planes.plane3_device_hardware_tints;
    expect(p3).toHaveLength(8);
    expect(new Set(p3.map((t) => t.slot)).size).toBe(8);
    expect(new Set(p3.map((t) => t.dark.toUpperCase())).size).toBe(8);
    expect(new Set(p3.map((t) => t.light.toUpperCase())).size).toBe(8);

    // Must not collide with Plane 1 Personal Emerald, Work Cobalt, or Team Aether Cyan
    const plane1DarkReserved = new Set(["#2FE39A", "#60A5FA", "#67E3F9"]);
    for (const tint of p3) {
      expect(plane1DarkReserved.has(tint.dark.toUpperCase())).toBe(false);
    }

    // Plane 4: Glass materials (Obsidian Chrome Dark & Liquid Pearl Light)
    expect(tokens.planes.plane4_glass_materials.dark.void).toBe("#07090C");
    expect(tokens.planes.plane4_glass_materials.light.void).toBe("#EBE9E4");
  });

  test("text colors reach 4.5:1 and control edges 3:1 on their surfaces and tints", () => {
    type Rgba = [number, number, number, number];
    const parse = (value: string): Rgba => {
      if (value.startsWith("#")) {
        return [1, 3, 5].map((at) => parseInt(value.slice(at, at + 2), 16)).concat(1) as Rgba;
      }
      const [r, g, b, a = 1] = (value.match(/[\d.]+/g) ?? []).map(Number);
      return [r, g, b, a];
    };
    const over = ([r, g, b, a]: Rgba, under: Rgba): Rgba =>
      [r * a + under[0] * (1 - a), g * a + under[1] * (1 - a), b * a + under[2] * (1 - a), 1];
    const luminance = (color: Rgba) => {
      const [r, g, b] = color.slice(0, 3).map((channel) => {
        const c = channel / 255;
        return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    const contrast = (a: Rgba, b: Rgba) => {
      const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
      return (hi + 0.05) / (lo + 0.05);
    };

    const tokens = JSON.parse(readFileSync(path.join(repoRoot, "design", "tokens.json"), "utf8"));
    const failures: string[] = [];
    const expectRatio = (name: string, fg: Rgba, bg: Rgba, minimum: number) => {
      const ratio = contrast(over(fg, bg), bg);
      if (ratio < minimum) failures.push(`${name} is ${ratio.toFixed(2)}:1`);
    };
    for (const mode of ["dark", "light"] as const) {
      const color = tokens.color[mode];
      const canvas = parse(color.surface.canvas);
      const surfaces = ["canvas", "base", "raised", "recess", "floating"]
        .map((name) => [name, over(parse(color.surface[name]), canvas)] as const);
      for (const [surface, bg] of surfaces) {
        for (const text of ["primary", "secondary", "tertiary"]) {
          expectRatio(`${mode} text.${text} on ${surface}`, parse(color.text[text]), bg, 4.5);
        }
        expectRatio(`${mode} border.control on ${surface}`, parse(color.border.control), bg, 3);
      }
      const planes = { ...tokens.planes.plane1_trust_and_spaces, ...tokens.planes.plane2_content_types };
      for (const [name, plane] of Object.entries<any>(planes)) {
        for (const [surface, bg] of surfaces.filter(([key]) => key !== "recess")) {
          expectRatio(`${mode} ${name} on its tint over ${surface}`, parse(plane[mode].fg), over(parse(plane[mode].sub), bg), 4.5);
        }
      }
      for (const [name, tone] of Object.entries<any>(color.status)) {
        expectRatio(`${mode} status.${name}.onSolid`, parse(tone.onSolid), parse(tone.solid), 4.5);
      }
      for (const [name, palette] of Object.entries<any>(tokens.accent.palettes)) {
        const accent = palette[mode];
        expectRatio(`${mode} accent.${name}.onSolid`, parse(accent.onSolid), parse(accent.solid), 4.5);
        expectRatio(`${mode} accent.${name}.fg`, parse(accent.fg), canvas, 4.5);
      }
    }
    expect(failures).toEqual([]);
  });

  test("the short names in styles.css match design/tokens.json", () => {
    const tokens = JSON.parse(readFileSync(path.join(repoRoot, "design", "tokens.json"), "utf8"));
    const css = readFileSync(path.join(srcDir, "styles.css"), "utf8");
    const p1 = tokens.planes.plane1_trust_and_spaces;
    const p2 = tokens.planes.plane2_content_types;
    for (const mode of ["dark", "light"] as const) {
      const start = css.indexOf(`:root[data-theme="${mode}"] {`);
      const block = css.slice(start, css.indexOf("\n}", start));
      const glass = tokens.planes.plane4_glass_materials[mode];
      const expected: Record<string, string> = {
        "--rim": glass.rim, "--rim-hi": glass.rimHi, "--rim-lo": glass.rimLo,
        "--rim-control": tokens.color[mode].border.control,
        "--ink-1": glass.ink1, "--ink-2": glass.ink2, "--ink-3": glass.ink3,
        "--sig-em": p1.personal[mode].fg, "--sig-work": p1.work[mode].fg, "--sig-cyan": p1.team[mode].fg,
        "--sig-amber": p1.shield_otp[mode].fg, "--sig-rose": p1.danger[mode].fg,
        "--sig-iris": p2.image[mode].fg, "--sig-violet": p2.code[mode].fg,
      };
      for (const [name, value] of Object.entries(expected)) {
        expect(block).toContain(`${name}: ${value};`);
      }
      for (const [accent, palette] of Object.entries<any>(tokens.accent.palettes)) {
        const at = css.indexOf(`:root[data-theme="${mode}"][data-accent="${accent}"]`);
        const accentBlock = css.slice(at, css.indexOf("}", at));
        for (const [name, value] of Object.entries<string>(palette[mode])) {
          const variable = name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);
          expect(accentBlock).toContain(`--us-accent-${variable}: ${value};`);
        }
      }
    }
  });

  test("design/icons/manifest.json & Solar CC-BY-4.0 attribution artifacts are complete", () => {
    const manifestPath = path.join(repoRoot, "design", "icons", "manifest.json");
    expect(existsSync(manifestPath)).toBe(true);
    const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));

    expect(manifest.schema).toBe("unisync-icon-manifest/v5.1");
    expect(manifest.pack.package).toBe("@solar-icons/react");
    expect(manifest.pack.license).toBe("CC-BY-4.0");
    expect(manifest.twoRegisterGrammar.resting.weight).toBe("Linear");
    expect(manifest.twoRegisterGrammar.active.weight).toBe("BoldDuotone");
    expect(Array.isArray(manifest.icons)).toBe(true);
    expect(manifest.icons.length).toBeGreaterThanOrEqual(80);

    const customMarkNames = Object.keys(manifest.customMarks as Record<string, unknown>);
    expect(customMarkNames).toEqual(
      expect.arrayContaining([
        "BrandPrismMark",
        "TeamDiamondMark",
        "SpaceGlyph",
        "VerificationMotif",
      ]),
    );

    const noticePath = path.join(repoRoot, "NOTICE");
    const licensePath = path.join(repoRoot, "LICENSE-SOLAR-CC-BY-4.0.txt");
    expect(existsSync(noticePath)).toBe(true);
    expect(existsSync(licensePath)).toBe(true);
    expect(readFileSync(noticePath, "utf8")).toMatch(/Solar/i);
    expect(readFileSync(licensePath, "utf8")).toMatch(/CC-BY-4\.0|Creative Commons/i);
  });
});

describe("Aether v5.1 Static Hygiene & Window Routing (CD-01 through CD-19)", () => {
  const sourceFiles = walkSourceFiles(srcDir);

  test("zero lucide-react references in package.json, bun.lock, and apps/desktop/src", () => {
    const pkg = readFileSync(path.join(desktopDir, "package.json"), "utf8");
    expect(pkg).not.toContain("lucide-react");
    expect(pkg).toContain("@solar-icons/react");

    const lockfilePath = path.join(desktopDir, "bun.lock");
    if (existsSync(lockfilePath)) {
      expect(readFileSync(lockfilePath, "utf8")).not.toContain("lucide-react");
    }

    for (const file of sourceFiles) {
      expect(readFileSync(file, "utf8")).not.toContain("lucide-react");
    }
  });

  test("zero Unicode emojis anywhere in apps/desktop/src", () => {
    // Emoji pictographs / emoticons / transport / supplemental symbols
    const emojiRe = /[\u{1F300}-\u{1FAFF}\u{1F1E6}-\u{1F1FF}\u{2600}-\u{26FF}\u{2700}-\u{27BF}]/u;
    // Allowlist technical/editorial UI symbols in the Dingbats/Misc Symbols block (e.g., ✓ ✕ ⚙ ⌘ ⌥)
    const allowedTechnical = new Set([
      "✓",
      "✕",
      "✖",
      "⚙",
      "⚠",
      "⚡",
      "★",
      "☆",
      "✦",
      "✧",
      "•",
      "●",
      "■",
      "◆",
    ]);

    for (const file of sourceFiles) {
      const content = readFileSync(file, "utf8");
      const matches = content.match(new RegExp(emojiRe.source, "gu")) ?? [];
      const forbidden = matches.filter((ch) => !allowedTechnical.has(ch));
      expect({ file: path.relative(desktopDir, file), forbidden }).toEqual({
        file: path.relative(desktopDir, file),
        forbidden: [],
      });
    }
  });

  test("zero reserved Quit shortcut conflicts (⌘Q / Ctrl+Q) anywhere in apps/desktop/src (CD-04)", () => {
    const bannedQuitRe = /⌘Q|Ctrl\+Q|Command\+Q|Cmd\+Q|CommandOrControl\+Q/i;
    for (const file of sourceFiles) {
      const content = readFileSync(file, "utf8");
      expect({
        file: path.relative(desktopDir, file),
        match: content.match(bannedQuitRe)?.[0] ?? null,
      }).toEqual({
        file: path.relative(desktopDir, file),
        match: null,
      });
    }
  });

  test("legacy pre-v5.1 files are deleted and never referenced", () => {
    const deletedFiles = [
      "workspace.css",
      "shelf.tsx",
      "workspace.tsx",
      "inline-stream.tsx",
    ];
    for (const rel of deletedFiles) {
      expect(existsSync(path.join(srcDir, rel))).toBe(false);
    }

    const legacyImportRe =
      /SurfaceSwitcher|workspace\.css|["']\.\/(shelf|workspace|inline-stream)["']/;
    for (const file of sourceFiles) {
      const content = readFileSync(file, "utf8");
      expect({
        file: path.relative(desktopDir, file),
        match: content.match(legacyImportRe)?.[0] ?? null,
      }).toEqual({
        file: path.relative(desktopDir, file),
        match: null,
      });
    }
  });

  test("main.tsx routes every overlay surface and the main window (CD-12)", () => {
    const mainSource = readFileSync(path.join(srcDir, "main.tsx"), "utf8");
    expect(mainSource).toContain('case "quick-overlay":');
    expect(mainSource).toContain("<QuickOverlayHost />");
    expect(mainSource).toContain('case "quick-overlay-work":');
    expect(mainSource).toContain("<QuickOverlayHost workOnly />");
    expect(mainSource).toContain('case "ambient-hud":');
    expect(mainSource).toContain("<AmbientHudWindow />");
    expect(mainSource).toContain('case "shelf-popover":');
    expect(mainSource).toContain("<ShelfPopoverWindow />");
    expect(mainSource).toContain('case "otp-pill":');
    expect(mainSource).toContain("<OtpPillWindow />");
    expect(mainSource).toContain("<App />");
  });

  test("shouldOpenSettingsShortcut matches ⌘, / Ctrl+, and ignores plain comma, Alt, and IME", () => {
    expect(shouldOpenSettingsShortcut({ key: ",", metaKey: true, ctrlKey: false, altKey: false })).toBe(true);
    expect(shouldOpenSettingsShortcut({ key: ",", metaKey: false, ctrlKey: true, altKey: false })).toBe(true);
    expect(shouldOpenSettingsShortcut({ key: ",", metaKey: false, ctrlKey: false, altKey: false })).toBe(false);
    expect(shouldOpenSettingsShortcut({ key: ",", metaKey: true, ctrlKey: false, altKey: true })).toBe(false);
    expect(
      shouldOpenSettingsShortcut({
        key: ",",
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        isComposing: true,
      }),
    ).toBe(false);
    expect(shouldOpenSettingsShortcut({ key: "k", metaKey: true, ctrlKey: false, altKey: false })).toBe(false);
  });
});
