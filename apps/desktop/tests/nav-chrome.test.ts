import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { RailFooter, shouldOpenSettingsShortcut } from "../src/App";

const noop = () => {};

describe("desktop navigation chrome & settings placement", () => {
  test("RailFooter renders Device Circle and Settings with active state, gear icon, and shortcut hint", () => {
    const settingsActiveHtml = renderToStaticMarkup(
      React.createElement(RailFooter, {
        view: "settings",
        encryptedDetail: "End-to-end encrypted. 2 of 2 peers online",
        peerCount: 2,
        onlinePeers: 2,
        settingsShortcut: "⌘,",
        settingsKeyShortcuts: "Meta+,",
        onOpenCircle: noop,
        onOpenSettings: noop,
      }),
    );

    expect(settingsActiveHtml).toContain('class="rail-footer"');
    expect(settingsActiveHtml).toContain("Device Circle");
    expect(settingsActiveHtml).toContain("2 online");
    expect(settingsActiveHtml).toContain('class="is-online"');
    expect(settingsActiveHtml).toContain('class="circle-summary"');
    expect(settingsActiveHtml).not.toContain("circle-summary is-active");

    expect(settingsActiveHtml).toContain('class="nav-item rail-settings"');
    expect(settingsActiveHtml).toContain('title="Settings (⌘,)"');
    expect(settingsActiveHtml).toContain('aria-label="Settings"');
    expect(settingsActiveHtml).toContain('aria-keyshortcuts="Meta+,"');
    expect(settingsActiveHtml).toContain('aria-current="page"');
    expect(settingsActiveHtml).toContain("lucide-settings");
    expect(settingsActiveHtml).toContain("<kbd aria-hidden=\"true\">⌘,</kbd>");
  });

  test("RailFooter highlights Device Circle when active without duplicating aria-current and adapts to non-mac shortcuts", () => {
    const circleActiveHtml = renderToStaticMarkup(
      React.createElement(RailFooter, {
        view: "circle",
        encryptedDetail: "Clipboard history stays on this device",
        peerCount: 0,
        onlinePeers: 0,
        settingsShortcut: "Ctrl+,",
        settingsKeyShortcuts: "Control+,",
        onOpenCircle: noop,
        onOpenSettings: noop,
      }),
    );

    expect(circleActiveHtml).toContain('class="circle-summary is-active"');
    expect(circleActiveHtml).toContain("Local only");
    expect(circleActiveHtml).toContain('class="is-local"');
    expect(circleActiveHtml).toContain('title="Settings (Ctrl+,)"');
    expect(circleActiveHtml).toContain('aria-keyshortcuts="Control+,"');
    expect(circleActiveHtml).toContain("<kbd aria-hidden=\"true\">Ctrl+,</kbd>");
    expect(circleActiveHtml).not.toContain('aria-current="page"');
  });

  test("shouldOpenSettingsShortcut matches Cmd+, and Ctrl+, while ignoring plain comma, Alt combos, and IME composition", () => {
    expect(
      shouldOpenSettingsShortcut({
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        key: ",",
        isComposing: false,
      }),
    ).toBe(true);
    expect(
      shouldOpenSettingsShortcut({
        metaKey: false,
        ctrlKey: true,
        altKey: false,
        key: ",",
        isComposing: false,
      }),
    ).toBe(true);
    expect(
      shouldOpenSettingsShortcut({
        metaKey: false,
        ctrlKey: false,
        altKey: false,
        key: ",",
        isComposing: false,
      }),
    ).toBe(false);
    expect(
      shouldOpenSettingsShortcut({
        metaKey: true,
        ctrlKey: false,
        altKey: true,
        key: ",",
        isComposing: false,
      }),
    ).toBe(false);
    expect(
      shouldOpenSettingsShortcut({
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        key: ",",
        isComposing: true,
      }),
    ).toBe(false);
    expect(
      shouldOpenSettingsShortcut({
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        key: "k",
        isComposing: false,
      }),
    ).toBe(false);
  });

  test("App.tsx removes header appearance-indicator, moves Settings out of Workspace nav, and keeps Cmd/Ctrl+, global", () => {
    const appSrc = readFileSync(resolve(import.meta.dir, "../src/App.tsx"), "utf8");
    const cssSrc = readFileSync(resolve(import.meta.dir, "../src/styles.css"), "utf8");

    // Task 7: redundant top-right appearance indicator removed from JSX and CSS
    expect(appSrc).not.toContain("appearance-indicator");
    expect(appSrc).not.toContain('aria-label="Appearance settings"');
    expect(cssSrc).not.toContain(".appearance-indicator");

    // Task 8: Settings is NOT inside the Workspace `const nav = [...]` array
    const navMatch = appSrc.match(/const nav = \[([\s\S]*?)\];/);
    expect(navMatch).toBeTruthy();
    expect(navMatch![1]).not.toContain("Settings");
    expect(appSrc).toContain("<RailFooter");

    // Global Cmd+, / Ctrl+, shortcut runs before history-only and input guards
    const shortcutIdx = appSrc.indexOf("if (shouldOpenSettingsShortcut(event))");
    const historyGuardIdx = appSrc.indexOf('if (view !== "history") return;');
    const inputGuardIdx = appSrc.indexOf('if (input && !(searchInput && key === "enter")) return;');
    expect(shortcutIdx).toBeGreaterThan(-1);
    expect(historyGuardIdx).toBeGreaterThan(shortcutIdx);
    expect(inputGuardIdx).toBeGreaterThan(shortcutIdx);

    // Responsive & collapsed rail CSS rules keep footer Settings clean
    expect(cssSrc).toContain(".rail-scroll");
    expect(cssSrc).toContain(".rail-footer");
    expect(cssSrc).toContain(".rail-settings");
    expect(cssSrc).toContain(".rail-collapsed :is(.rail-heading > span, .nav-item > span, .nav-item > small, .rail-settings > kbd");
    expect(cssSrc).toContain(".rail :is(.rail-heading > span, .nav-item > span, .nav-item > small, .rail-settings > kbd");
  });

  test("apps/web removes redundant top-bar Appearance popover while keeping Settings in rail footer", () => {
    const webAppSrc = readFileSync(resolve(import.meta.dir, "../../web/src/App.tsx"), "utf8");
    const webCssSrc = readFileSync(resolve(import.meta.dir, "../../web/src/styles.css"), "utf8");

    expect(webAppSrc).not.toContain('aria-label="Appearance"');
    expect(webAppSrc).not.toContain('className="popover"');
    expect(webCssSrc).not.toContain(".popover");
    expect(webAppSrc).toContain('className="rail-end"');
    expect(webAppSrc).toContain("<Appearance value={appearance} />");
    expect(webAppSrc).toContain('if (mod && !e.altKey && e.key === ",")');
  });
});
