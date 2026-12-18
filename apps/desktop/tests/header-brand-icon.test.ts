import { describe, expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import BrandDefault, { APP_ICON_URL, Brand, BrandPrismMark as BrandPrismMarkFromBrand } from "../src/brand";
import { BrandPrismMark } from "../src/icons";

const desktopDir = path.resolve(import.meta.dir, "..");
const srcDir = path.join(desktopDir, "src");
const webAssetPath = path.join(srcDir, "assets", "app-icon.png");
const packagedIconPath = path.join(desktopDir, "src-tauri", "icons", "128x128@2x.png");

function sha256(buf: Buffer): string {
  return createHash("sha256").update(buf).digest("hex");
}

function readPngDimensions(buf: Buffer): { width: number; height: number } {
  // Standard 8-byte PNG signature + IHDR chunk width/height at offsets 16 and 20
  const pngSig = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  expect(buf.subarray(0, 8).equals(pngSig)).toBe(true);
  expect(buf.subarray(12, 16).toString("ascii")).toBe("IHDR");
  return {
    width: buf.readUInt32BE(16),
    height: buf.readUInt32BE(20),
  };
}

describe("Official Desktop App Icon Asset", () => {
  test("apps/desktop/src/assets/app-icon.png is a valid 256x256 PNG byte-identical to src-tauri/icons/128x128@2x.png", () => {
    expect(existsSync(webAssetPath)).toBe(true);
    expect(existsSync(packagedIconPath)).toBe(true);

    const webAsset = readFileSync(webAssetPath);
    const packagedIcon = readFileSync(packagedIconPath);

    expect(readPngDimensions(webAsset)).toEqual({ width: 256, height: 256 });
    expect(webAsset.byteLength).toBe(packagedIcon.byteLength);
    expect(sha256(webAsset)).toBe(sha256(packagedIcon));
  });

  test("index.html links the official desktop app icon as the page favicon", () => {
    const html = readFileSync(path.join(desktopDir, "index.html"), "utf8");
    expect(html).toContain('<link rel="icon" type="image/png" href="/src/assets/app-icon.png" />');
  });
});

describe("Brand & BrandPrismMark Components", () => {
  const sizes = [16, 20, 24, 28, 32, 48, 52] as const;
  const legacyArtifacts = [
    "<svg",
    "M16 7L24 16",
    "M16 9.2L22.8 16",
    "brand-prism-void",
    "brand-prism-mark",
  ];

  test("default export matches named Brand export and exposes official asset URL", () => {
    expect(BrandDefault).toBe(Brand);
    expect(typeof APP_ICON_URL).toBe("string");
    expect(APP_ICON_URL.length).toBeGreaterThan(0);
    expect(APP_ICON_URL).toContain("app-icon");
  });

  test("Brand renders official <img> across small and large sizes with exact dimensions and no legacy SVG", () => {
    for (const size of sizes) {
      const html = renderToStaticMarkup(React.createElement(Brand, { size }));
      expect(html).toContain("<img");
      expect(html).toContain(`src="${APP_ICON_URL}"`);
      expect(html).toContain(`width="${size}"`);
      expect(html).toContain(`height="${size}"`);
      expect(html).toContain(`width:${size}px;height:${size}px`);
      expect(html).toContain('class="brand-mark"');
      expect(html).toContain('draggable="false"');
      expect(html).toContain('decoding="async"');
      for (const forbidden of legacyArtifacts) {
        expect(html).not.toContain(forbidden);
      }
    }
  });

  test("Brand defaults to size 24 and forwards custom className and style cleanly", () => {
    const html = renderToStaticMarkup(
      React.createElement(Brand, {
        className: "header-custom-mark",
        style: { opacity: 0.9 },
      }),
    );
    expect(html).toContain('width="24"');
    expect(html).toContain('height="24"');
    expect(html).toContain("width:24px;height:24px;opacity:0.9");
    expect(html).toContain('class="brand-mark header-custom-mark"');
  });

  test("BrandPrismMark from icons.tsx and brand.tsx delegate to official artwork with size 20 default", () => {
    for (const Component of [BrandPrismMark, BrandPrismMarkFromBrand]) {
      const defaultHtml = renderToStaticMarkup(React.createElement(Component));
      expect(defaultHtml).toContain("<img");
      expect(defaultHtml).toContain(`src="${APP_ICON_URL}"`);
      expect(defaultHtml).toContain('width="20"');
      expect(defaultHtml).toContain('height="20"');
      expect(defaultHtml).toContain('class="brand-mark"');
      expect(defaultHtml).toContain('draggable="false"');

      for (const size of sizes) {
        const html = renderToStaticMarkup(
          React.createElement(Component, { size, className: "compat-mark" }),
        );
        expect(html).toContain(`width="${size}"`);
        expect(html).toContain(`height="${size}"`);
        expect(html).toContain('class="brand-mark compat-mark"');
        for (const forbidden of legacyArtifacts) {
          expect(html).not.toContain(forbidden);
        }
      }
    }
  });

  test("Brand and BrandPrismMark support decorative default and standalone labeled accessibility modes", () => {
    for (const Component of [Brand, BrandPrismMark]) {
      const decorativeDefault = renderToStaticMarkup(React.createElement(Component, { size: 20 }));
      expect(decorativeDefault).toContain('alt=""');
      expect(decorativeDefault).toContain('aria-hidden="true"');

      const decorativeExplicit = renderToStaticMarkup(
        React.createElement(Component, { size: 20, decorative: true, label: "Ignored" }),
      );
      expect(decorativeExplicit).toContain('alt=""');
      expect(decorativeExplicit).toContain('aria-hidden="true"');

      const standaloneDefault = renderToStaticMarkup(
        React.createElement(Component, { size: 20, decorative: false }),
      );
      expect(standaloneDefault).toContain('alt="UniSync"');
      expect(standaloneDefault).not.toContain("aria-hidden");

      const standaloneCustom = renderToStaticMarkup(
        React.createElement(Component, { size: 20, decorative: false, label: "UniSync Desktop" }),
      );
      expect(standaloneCustom).toContain('alt="UniSync Desktop"');
      expect(standaloneCustom).not.toContain("aria-hidden");
    }
  });
});

describe("Desktop Header Layouts & Brand Call Sites", () => {
  const appSource = readFileSync(path.join(srcDir, "App.tsx"), "utf8");
  const iconsSource = readFileSync(path.join(srcDir, "icons.tsx"), "utf8");
  const errorBoundarySource = readFileSync(path.join(srcDir, "ErrorBoundary.tsx"), "utf8");
  const settingsModalSource = readFileSync(path.join(srcDir, "SettingsModal.tsx"), "utf8");

  test("App.tsx imports Brand from ./brand and removes legacy BrandPrismMark usage", () => {
    expect(appSource).toContain('import { Brand } from "./brand";');
    expect(appSource).not.toContain("BrandPrismMark");
    expect(iconsSource).not.toContain("M16 9.2L22.8 16");
    expect(iconsSource).not.toContain("brand-prism-mark");
  });

  test("Onboarding top bar and Main Split top bar both render <Brand size={20} /> with SR-safe wordmark", () => {
    // Header Layout 1: Onboarding top bar
    expect(appSource).toMatch(
      /<header className="top-bar">[\s\S]*?<div className="brand">\s*<Brand size=\{20\} \/>\s*<span>UniSync<\/span>\s*<\/div>/,
    );

    // Header Layout 2: Main Split top bar uses .brand-wordmark (SR-accessible at <=727px) rather than hide-sm
    expect(appSource).toMatch(
      /<div className="brand">\s*<Brand size=\{20\} \/>\s*<span className="brand-wordmark">UniSync<\/span>\s*<\/div>/,
    );
    expect(appSource).not.toMatch(/<span className="hide-sm">UniSync<\/span>/);
  });

  test("Onboarding welcome hero, startup splash, ErrorBoundary, and SettingsModal all use Brand", () => {
    expect(appSource).toMatch(
      /<div className="prism-monolith" aria-hidden="true">\s*<Brand size=\{52\} \/>\s*<\/div>/,
    );
    expect(appSource).toContain(
      '<div className="prism-monolith" aria-hidden="true"><Brand size={48} /></div>',
    );
    expect(errorBoundarySource).toContain("<Brand size={28} />");
    expect(settingsModalSource).toContain("<Brand size={20} />");
  });
});

describe("Brand Theme, Responsive & Accessibility CSS Contracts", () => {
  const styles = readFileSync(path.join(srcDir, "styles.css"), "utf8");

  test("styles.css defines anti-Preflight .brand-mark sizing and silhouette-safe drop-shadow framing", () => {
    const brandMarkBlock = styles.match(/\.brand-mark\s*\{[^}]+\}/)?.[0] ?? "";
    expect(brandMarkBlock).toContain("display: block;");
    expect(brandMarkBlock).toContain("flex-shrink: 0;");
    expect(brandMarkBlock).toContain("max-width: none;");
    expect(brandMarkBlock).toContain("object-fit: contain;");
    expect(brandMarkBlock).toContain("user-select: none;");
    expect(brandMarkBlock).toContain("-webkit-user-drag: none;");
    expect(brandMarkBlock).toContain("background: transparent;");
    expect(brandMarkBlock).toContain("border: 0;");
    expect(brandMarkBlock).toContain("filter: var(--brand-mark-filter);");
  });

  test("styles.css tunes brand icon framing across dark, light, and system light themes", () => {
    expect(styles).toMatch(/:root,\s*:root\[data-theme="dark"\]\s*\{[\s\S]*?--brand-mark-filter:\s*drop-shadow\(/);
    expect(styles).toMatch(/:root\[data-theme="light"\]\s*\{[\s\S]*?--brand-mark-filter:\s*drop-shadow\(/);
    expect(styles).toMatch(
      /@media\s*\(prefers-color-scheme:\s*light\)\s*\{\s*:root\[data-theme="system"\]\s*\{[\s\S]*?--brand-mark-filter:\s*drop-shadow\(/,
    );
  });

  test("styles.css keeps .brand-wordmark screen-reader accessible at <=727px via sr-only geometry", () => {
    const narrowMediaBlock = styles.match(/@media\s*\(max-width:\s*727px\)\s*\{[\s\S]*$/m)?.[0] ?? "";
    const wordmarkRule = narrowMediaBlock.match(/\.brand-wordmark\s*\{[^}]+\}/)?.[0] ?? "";
    expect(wordmarkRule).toContain("position: absolute;");
    expect(wordmarkRule).toContain("width: 1px;");
    expect(wordmarkRule).toContain("height: 1px;");
    expect(wordmarkRule).toContain("overflow: hidden;");
    expect(wordmarkRule).toContain("clip: rect(0, 0, 0, 0);");
    expect(wordmarkRule).not.toContain("display: none");
  });

  test("styles.css handles prefers-contrast: more, forced-colors: active, reduced motion, and light monolith", () => {
    expect(styles).toMatch(/@media\s*\(prefers-contrast:\s*more\)\s*\{[\s\S]*?--brand-mark-filter:\s*drop-shadow\(/);
    expect(styles).toMatch(
      /@media\s*\(forced-colors:\s*active\)\s*\{[\s\S]*?\.brand-mark\s*\{[\s\S]*?forced-color-adjust:\s*none;[\s\S]*?drop-shadow\([^)]*CanvasText\)/,
    );
    expect(styles).toMatch(
      /@media\s*\(prefers-reduced-motion:\s*reduce\)\s*\{[\s\S]*?\.prism-monolith:hover\s*\{\s*transform:\s*none;\s*\}/,
    );
    expect(styles).toMatch(/:root\[data-theme="light"\]\s*\.prism-monolith\s*\{[\s\S]*?border:\s*1px solid var\(--rim\);/);
    expect(styles).toMatch(
      /@media\s*\(prefers-color-scheme:\s*light\)\s*\{\s*:root\[data-theme="system"\]\s*\.prism-monolith\s*\{[\s\S]*?border:\s*1px solid var\(--rim\);/,
    );
  });
});
