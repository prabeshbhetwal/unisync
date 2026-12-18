import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import path from "node:path";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ts from "typescript";
import {
  canSubmitSpaceRoutingRule,
  SettingsModal,
  type SettingsModalProps,
} from "../src/SettingsModal";
import type { HotkeyPrefsDto, SpacesStateDto, StatusDto } from "../src/types";

const desktopDir = path.resolve(import.meta.dir, "..");
const srcDir = path.join(desktopDir, "src");
const repoRoot = path.resolve(desktopDir, "..", "..");

const stylesCss = readFileSync(path.join(srcDir, "styles.css"), "utf8");
const settingsModalSource = readFileSync(path.join(srcDir, "SettingsModal.tsx"), "utf8");
const designTokens = JSON.parse(readFileSync(path.join(repoRoot, "design", "tokens.json"), "utf8"));

// =============================================================================
// Lightweight Structural CSS Parser & Specificity Calculator
// =============================================================================

interface ParsedCssRule {
  selectors: string[];
  declarations: Map<string, string>;
  atRule: string | null;
}

function stripCssComments(css: string): string {
  return css.replace(/\/\*[\s\S]*?\*\//g, "");
}

function splitTopLevelCommas(input: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let current = "";
  for (const ch of input) {
    if (ch === "(" || ch === "[") depth += 1;
    else if (ch === ")" || ch === "]") depth = Math.max(0, depth - 1);
    if (ch === "," && depth === 0) {
      if (current.trim()) parts.push(current.trim());
      current = "";
    } else {
      current += ch;
    }
  }
  if (current.trim()) parts.push(current.trim());
  return parts;
}

function parseDeclarations(body: string): Map<string, string> {
  const map = new Map<string, string>();
  for (const raw of body.split(";")) {
    const colon = raw.indexOf(":");
    if (colon === -1) continue;
    const prop = raw.slice(0, colon).trim().toLowerCase();
    const val = raw.slice(colon + 1).trim().replace(/\s+/g, " ");
    if (prop && val) map.set(prop, val);
  }
  return map;
}

function parseCssRules(css: string, atRule: string | null = null): ParsedCssRule[] {
  const clean = stripCssComments(css);
  const rules: ParsedCssRule[] = [];
  let i = 0;

  while (i < clean.length) {
    while (i < clean.length && /\s/.test(clean[i])) i += 1;
    if (i >= clean.length) break;

    let headerEnd = i;
    while (headerEnd < clean.length && clean[headerEnd] !== "{" && clean[headerEnd] !== ";") {
      headerEnd += 1;
    }
    if (headerEnd >= clean.length) break;

    if (clean[headerEnd] === ";") {
      i = headerEnd + 1;
      continue;
    }

    const header = clean.slice(i, headerEnd).trim().replace(/\s+/g, " ");
    let depth = 1;
    let bodyEnd = headerEnd + 1;
    while (bodyEnd < clean.length && depth > 0) {
      if (clean[bodyEnd] === "{") depth += 1;
      else if (clean[bodyEnd] === "}") depth -= 1;
      bodyEnd += 1;
    }

    const inner = clean.slice(headerEnd + 1, bodyEnd - 1);
    if (header.startsWith("@media") || header.startsWith("@container") || header.startsWith("@supports")) {
      rules.push(...parseCssRules(inner, header));
    } else if (!header.startsWith("@")) {
      rules.push({
        selectors: splitTopLevelCommas(header).map((s) => s.replace(/\s+/g, " ")),
        declarations: parseDeclarations(inner),
        atRule,
      });
    }
    i = bodyEnd;
  }

  return rules;
}

const parsedRules = parseCssRules(stylesCss);

function findDeclarations(selector: string, atRule: string | null = null): Map<string, string> {
  const normalized = selector.trim().replace(/\s+/g, " ");
  const merged = new Map<string, string>();
  for (const rule of parsedRules) {
    if (rule.atRule !== atRule) continue;
    if (rule.selectors.includes(normalized)) {
      for (const [k, v] of rule.declarations) merged.set(k, v);
    }
  }
  return merged;
}

function findLastRuleIndex(selector: string, atRule: string | null = null): number {
  const normalized = selector.trim().replace(/\s+/g, " ");
  let lastIdx = -1;
  for (let idx = 0; idx < parsedRules.length; idx += 1) {
    const rule = parsedRules[idx];
    if (rule.atRule === atRule && rule.selectors.includes(normalized)) {
      lastIdx = idx;
    }
  }
  return lastIdx;
}

type Specificity = [number, number, number];

function computeSpecificity(selector: string): Specificity {
  let ids = 0;
  let classes = 0;
  let elements = 0;

  // Resolve :not(...) per W3C Selectors Level 4: adds specificity of inner selector list
  let s = selector;
  while (/:not\(([^()]+)\)/.test(s)) {
    s = s.replace(/:not\(([^()]+)\)/g, (_match, inner: string) => {
      const innerSpecs = splitTopLevelCommas(inner).map((part) => computeSpecificity(part));
      const maxSpec = innerSpecs.reduce<Specificity>(
        (best, cur) => (compareSpecificity(cur, best) > 0 ? cur : best),
        [0, 0, 0],
      );
      ids += maxSpec[0];
      classes += maxSpec[1];
      elements += maxSpec[2];
      return "";
    });
  }

  // Strip pseudo-elements (::placeholder, ::after, etc.) -> (0, 0, 1)
  s = s.replace(/::[a-zA-Z-]+/g, () => {
    elements += 1;
    return "";
  });

  // Strip attribute selectors ([type="checkbox"]) -> (0, 1, 0)
  s = s.replace(/\[[^\]]+\]/g, () => {
    classes += 1;
    return "";
  });

  // Strip IDs (#foo) -> (1, 0, 0)
  s = s.replace(/#[a-zA-Z0-9_-]+/g, () => {
    ids += 1;
    return "";
  });

  // Strip classes (.foo) -> (0, 1, 0)
  s = s.replace(/\.[a-zA-Z0-9_-]+/g, () => {
    classes += 1;
    return "";
  });

  // Strip pseudo-classes (:disabled, :focus-visible, :hover, etc.) -> (0, 1, 0)
  s = s.replace(/:[a-zA-Z-]+(\([^)]*\))?/g, () => {
    classes += 1;
    return "";
  });

  // Remaining type selectors (input, select, button, etc.) -> (0, 0, 1)
  for (const token of s.split(/[\s>+~]+/).filter(Boolean)) {
    if (token !== "*" && /^[a-zA-Z][a-zA-Z0-9-]*$/.test(token)) {
      elements += 1;
    }
  }

  return [ids, classes, elements];
}

function compareSpecificity(a: Specificity, b: Specificity): number {
  for (let idx = 0; idx < 3; idx += 1) {
    if (a[idx] !== b[idx]) return a[idx] - b[idx];
  }
  return 0;
}

function winsCascade(winnerSel: string, loserSel: string, atRule: string | null = null): boolean {
  const winnerIdx = findLastRuleIndex(winnerSel, atRule);
  const loserIdx = findLastRuleIndex(loserSel, atRule);
  if (winnerIdx === -1 || loserIdx === -1) return false;
  const specDiff = compareSpecificity(computeSpecificity(winnerSel), computeSpecificity(loserSel));
  return specDiff > 0 || (specDiff === 0 && winnerIdx > loserIdx);
}

// =============================================================================
// SettingsModal Test Fixture (SSR Smoke & Contract Verification)
// =============================================================================

function makeSettingsModalProps(overrides: Partial<SettingsModalProps> = {}): SettingsModalProps {
  const status: StatusDto = {
    theme: "dark",
    accent: "indigo",
    density: "comfortable",
    device_id: "dev-self",
    device_name: "PraBookPro",
    platform: "macOS",
    app_version: "0.8.0",
    circle_id: "circle-1234567890ab",
    circle_epoch: 1,
    quic_addr: "192.168.1.10:41833",
    iroh_node_id: null,
    capture_enabled: true,
    automatic_clipboard_sync: true,
    setup_completed: true,
    hotkey: "Command+Shift+V",
    local_only_delete: false,
    autostart: true,
    url_previews_enabled: true,
    incoming_sync_toasts: true,
    auto_accept_files: false,
    download_dir: "/Users/test/Downloads",
    media_ttl_days: 14,
    max_storage_mb: 2048,
    sparkle_backend: "sparkle",
    sparkle_feed_url: "",
    auto_check_updates: true,
    mcp_running: false,
    mcp_addr: null,
    mcp_token: null,
    relay_url: null,
    relay_token_configured: false,
    hotkey_registered: true,
    wayland_exclusion_limited: false,
    excluded_apps: [],
    all_tags: [],
    peers: [
      {
        device_id: "dev-self",
        device_name: "PraBookPro",
        platform: "macOS",
        is_self: true,
        connected: true,
        transport_tier: "Lan",
        iroh_node_id: null,
        endpoints: ["192.168.1.10:41833"],
        seen_on_lan: true,
        last_seen_ms: 1_750_000_000_000,
        last_connected_ms: 1_750_000_000_000,
        last_error: null,
        next_retry_ms: null,
        direct_lookup_ready: true,
        direct_close_reason: null,
        iroh_lookup_ready: true,
        iroh_close_reason: null,
        space_role: "dual",
        color_slot: 0,
        latency_ms: 0.4,
      },
    ],
    nearby_pairing: null,
    capture_now_available: true,
    native_clipboard: true,
    remote_arrivals: true,
    clipboard_download_policy: {
      local: { mode: "size_limit", limit_bytes: 50 * 1024 * 1024 },
      shared: null,
      effective: { mode: "size_limit", limit_bytes: 50 * 1024 * 1024 },
      uses_shared: false,
    },
  };

  const spacesState: SpacesStateDto = {
    enabled: true,
    active_scope: "both",
    work_safe: false,
    device_roles: { "dev-self": "dual" },
    routing_rules: [
      {
        rule_id: "rule-1",
        match_kind: "app_id",
        pattern: "Figma",
        target_space: "work",
        priority: 10,
        enabled: true,
      },
    ],
    auto_detect_app_space: true,
    require_biometric_personal_unlock: false,
  };

  const hotkeyPrefs: HotkeyPrefsDto = {
    preset: "standard",
    copied_stack: "Alt+Shift+V",
    quick_shelf: "Command+Shift+V",
    paste_next: "Control+Shift+V",
    main_window: null,
    bare_digits_fast_paste: false,
    experimental_auto_pop: false,
  };

  return {
    open: true,
    initialTab: "spaces",
    onClose: () => {},
    status,
    appearance: { theme: "dark", accent: "indigo", density: "comfortable" },
    changeAppearance: () => {},
    spacesState,
    onSpacesStateChange: () => {},
    hotkeyPrefs,
    onHotkeyPrefsChange: () => {},
    transfers: [],
    plugins: [],
    onRefreshPlugins: async () => {},
    updateInfo: null,
    updateProgress: null,
    checkingUpdate: false,
    installingUpdate: false,
    onCheckUpdates: async () => {},
    onInstallUpdate: async () => {},
    onOpenPairDevice: () => {},
    run: async () => true,
    notify: () => {},
    removeUnpinned: () => {},
    ...overrides,
  };
}

function renderSpacesRoutingFormHtml(): string {
  const html = renderToStaticMarkup(
    React.createElement(SettingsModal, makeSettingsModalProps({ initialTab: "spaces" })),
  );
  const match = html.match(/<div class="routing-controls-wrap">[\s\S]*?<\/form><\/div>/);
  expect(match).not.toBeNull();
  return match![0];
}

function extractRoutingCssSection(): string {
  const start = stylesCss.indexOf("/* Spaces 4-Tier Auto-Routing Rule Controls */");
  const end = stylesCss.indexOf("/* Toggle Switch */", start);
  expect(start).toBeGreaterThan(-1);
  expect(end).toBeGreaterThan(start);
  return stylesCss.slice(start, end);
}

// =============================================================================
// 1. Height, Box-Sizing, Alignment Parity & CSS Specificity (Screenshot 7 Fix)
// =============================================================================

describe("Auto-Routing Controls — Height, Box-Sizing & Alignment Parity (PRO-64)", () => {
  const fieldControlSel = ".routing-controls-wrap .routing-controls-form .routing-field .routing-control";
  const addBtnSel = ".routing-controls-wrap .routing-controls-form button.routing-add-btn";

  test("App select, Pattern input, Work Space select, and Add button share identical 30px height, box-sizing, border, radius, and typography", () => {
    const formDecls = findDeclarations(".routing-controls-form");
    expect(formDecls.get("--routing-control-h")).toBe("30px");
    expect(formDecls.get("display")).toBe("grid");
    expect(formDecls.get("align-items")).toBe("center");
    expect(formDecls.get("width")).toBe("100%");
    expect(formDecls.get("min-width")).toBe("0");

    const selectWrapDecls = findDeclarations(".routing-controls-form .routing-select-wrap");
    expect(selectWrapDecls.get("display")).toBe("flex");
    expect(selectWrapDecls.get("align-items")).toBe("center");
    expect(selectWrapDecls.get("height")).toBe("var(--routing-control-h)");

    const fieldDecls = findDeclarations(fieldControlSel);
    const btnDecls = findDeclarations(addBtnSel);

    // Every shared geometric and typographic property MUST match identically across selects, input, and Add button
    const sharedContract: Record<string, string> = {
      height: "var(--routing-control-h)",
      "min-height": "var(--routing-control-h)",
      "box-sizing": "border-box",
      margin: "0",
      border: "var(--control-border)",
      "border-radius": "var(--us-radius-sm, 8px)",
      "font-family": "var(--font-sans)",
      "font-size": "var(--us-type-footnote-size, 11.5px)",
      "line-height": "var(--us-type-footnote-line, 16px)",
      "vertical-align": "middle",
    };

    for (const [prop, expected] of Object.entries(sharedContract)) {
      expect({ control: "field", prop, val: fieldDecls.get(prop) }).toEqual({
        control: "field",
        prop,
        val: expected,
      });
      expect({ control: "add-btn", prop, val: btnDecls.get(prop) }).toEqual({
        control: "add-btn",
        prop,
        val: expected,
      });
    }

    // Harmonizes with baseline SettingsModal input/select height (30px) while preventing the 24px .btn.sm deficit
    const baselineInputDecls = findDeclarations(
      '.settings-content input:not([type="checkbox"]):not([type="radio"])',
    );
    expect(baselineInputDecls.get("height")).toBe("30px");
    expect(formDecls.get("--routing-control-h")).toBe(baselineInputDecls.get("height"));
  });

  test("routing control CSS selectors strictly outrank global Settings input/select and button rules", () => {
    const globalInputSpec = computeSpecificity(
      '.settings-content input:not([type="checkbox"]):not([type="radio"])',
    );
    const globalSelectSpec = computeSpecificity(".settings-content select");
    const routingFieldSpec = computeSpecificity(fieldControlSel);

    expect(globalInputSpec).toEqual([0, 3, 1]);
    expect(globalSelectSpec).toEqual([0, 1, 1]);
    expect(routingFieldSpec).toEqual([0, 4, 0]);
    expect(compareSpecificity(routingFieldSpec, globalInputSpec)).toBeGreaterThan(0);
    expect(compareSpecificity(routingFieldSpec, globalSelectSpec)).toBeGreaterThan(0);

    const btnSpec = computeSpecificity(".btn");
    const btnSmSpec = computeSpecificity(".btn.sm");
    const routingAddBtnSpec = computeSpecificity(addBtnSel);

    expect(btnSpec).toEqual([0, 1, 0]);
    expect(btnSmSpec).toEqual([0, 2, 0]);
    expect(routingAddBtnSpec).toEqual([0, 3, 1]);
    expect(compareSpecificity(routingAddBtnSpec, btnSpec)).toBeGreaterThan(0);
    expect(compareSpecificity(routingAddBtnSpec, btnSmSpec)).toBeGreaterThan(0);

    const globalDisabledBtnSpec = computeSpecificity("button:disabled");
    const routingDisabledBtnSpec = computeSpecificity(`${addBtnSel}:disabled`);
    expect(globalDisabledBtnSpec).toEqual([0, 1, 1]);
    expect(routingDisabledBtnSpec).toEqual([0, 4, 1]);
    expect(compareSpecificity(routingDisabledBtnSpec, globalDisabledBtnSpec)).toBeGreaterThan(0);

    const globalFocusVisibleSel = ":focus-visible";
    const settingsInputFocusSel = ".settings-content input:focus";
    const fieldHoverSel = `${fieldControlSel}:hover:not(:disabled)`;
    const fieldFocusSel = `${fieldControlSel}:focus:not(:disabled)`;
    const fieldFocusVisibleSel = `${fieldControlSel}:focus-visible:not(:disabled)`;
    const btnHoverSel = `${addBtnSel}:hover:not(:disabled)`;
    const btnFocusVisibleSel = `${addBtnSel}:focus-visible:not(:disabled)`;

    expect(computeSpecificity(fieldHoverSel)).toEqual([0, 6, 0]);
    expect(computeSpecificity(fieldFocusSel)).toEqual([0, 6, 0]);
    expect(computeSpecificity(fieldFocusVisibleSel)).toEqual([0, 6, 0]);
    expect(computeSpecificity(btnHoverSel)).toEqual([0, 5, 1]);
    expect(computeSpecificity(btnFocusVisibleSel)).toEqual([0, 5, 1]);

    // Focus and focus-visible MUST beat or tie-and-follow :hover:not(:disabled) so hovering a focused control never resets its border
    expect(winsCascade(fieldFocusSel, fieldHoverSel)).toBe(true);
    expect(winsCascade(fieldFocusSel, settingsInputFocusSel)).toBe(true);
    expect(winsCascade(fieldFocusVisibleSel, fieldHoverSel)).toBe(true);
    expect(winsCascade(fieldFocusVisibleSel, fieldFocusSel)).toBe(true);
    expect(winsCascade(fieldFocusVisibleSel, globalFocusVisibleSel)).toBe(true);
    expect(winsCascade(fieldFocusVisibleSel, settingsInputFocusSel)).toBe(true);

    expect(winsCascade(btnFocusVisibleSel, btnHoverSel)).toBe(true);
    expect(winsCascade(btnFocusVisibleSel, globalFocusVisibleSel)).toBe(true);
  });

  test("rendered Add button drops .btn.sm/.btn.xs and shares .routing-control with App select, Pattern input, and Work Space select", () => {
    const formHtml = renderSpacesRoutingFormHtml();

    const kindSelect = formHtml.match(/<select[^>]*id="routing-rule-kind"[^>]*>/)?.[0] ?? "";
    const patternInput = formHtml.match(/<input[^>]*id="routing-rule-pattern"[^>]*>/)?.[0] ?? "";
    const targetSelect = formHtml.match(/<select[^>]*id="routing-rule-target"[^>]*>/)?.[0] ?? "";
    const addButton = formHtml.match(/<button[^>]*routing-add-btn[^>]*>/)?.[0] ?? "";

    expect(kindSelect).toContain('class="routing-control routing-select"');
    expect(patternInput).toContain('class="routing-control routing-input"');
    expect(targetSelect).toContain('class="routing-control routing-select"');
    expect(addButton).toContain('class="btn routing-control routing-add-btn"');

    // Regression guard: Add button must NEVER use .sm (24px) or .xs (21px)
    const addBtnClasses = (addButton.match(/class="([^"]+)"/)?.[1] ?? "").split(/\s+/);
    expect(addBtnClasses).not.toContain("sm");
    expect(addBtnClasses).not.toContain("xs");

    // Regression guard: no inline styles on the routing form or its 4 controls overriding CSS grid/height tokens
    expect(formHtml).not.toMatch(/<(?:form|select|input|button)\b[^>]*\bstyle=/i);
  });
});

// =============================================================================
// 2. Existing Design Tokens, Padding, Typography & Custom Select Chrome
// =============================================================================

describe("Auto-Routing Controls — Design Tokens, Padding & Typography Consistency", () => {
  test("Auto-Routing CSS relies strictly on existing design tokens with zero hardcoded colors or transition: all", () => {
    const section = stripCssComments(extractRoutingCssSection());

    // No off-system raw colors anywhere in the routing controls section
    expect(section).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(section).not.toMatch(/\brgba?\s*\(/i);
    expect(section).not.toMatch(/\bhsla?\s*\(/i);

    // No blanket `transition: all`
    expect(section).not.toMatch(/transition\s*:\s*all\b/i);

    // Every var(--token) without a fallback MUST be defined in styles.css
    const definedCustomProps = new Set(
      Array.from(stylesCss.matchAll(/(--[a-zA-Z0-9_-]+)\s*:/g), (m) => m[1]),
    );
    const varRefs = Array.from(section.matchAll(/var\(\s*(--[a-zA-Z0-9_-]+)\s*(,([^)]+))?\)/g));
    expect(varRefs.length).toBeGreaterThan(10);

    for (const [, tokenName, hasFallback] of varRefs) {
      if (!hasFallback) {
        expect({ tokenName, defined: definedCustomProps.has(tokenName) }).toEqual({
          tokenName,
          defined: true,
        });
      }
    }

    // Fallback literals for --us-* design-system variables must match canonical design/tokens.json values
    const formDecls = findDeclarations(".routing-controls-form");
    const fieldDecls = findDeclarations(
      ".routing-controls-wrap .routing-controls-form .routing-field .routing-control",
    );
    const btnDecls = findDeclarations(
      ".routing-controls-wrap .routing-controls-form button.routing-add-btn",
    );
    const disabledBtnDecls = findDeclarations(
      ".routing-controls-wrap .routing-controls-form button.routing-add-btn:disabled",
    );

    expect(formDecls.get("gap")).toBe(`var(--us-space-1_5, ${designTokens.spacing["1_5"]}px)`);
    expect(fieldDecls.get("border-radius")).toBe(`var(--us-radius-sm, ${designTokens.radius.sm}px)`);
    expect(fieldDecls.get("font-size")).toBe(
      `var(--us-type-footnote-size, ${designTokens.typography.scale.footnote.size}px)`,
    );
    expect(fieldDecls.get("line-height")).toBe(
      `var(--us-type-footnote-line, ${designTokens.typography.scale.footnote.lineHeight}px)`,
    );
    expect(btnDecls.get("font-weight")).toBe(
      `var(--us-type-label-weight, ${designTokens.typography.scale.label.weight})`,
    );
    expect(disabledBtnDecls.get("opacity")).toBe(
      `var(--us-opacity-disabled, ${designTokens.opacity.disabled})`,
    );
  });

  test("selects, input, and Add button have consistent padding, truncation, and custom Solar chevron chrome", () => {
    const selectDecls = findDeclarations(
      ".routing-controls-wrap .routing-controls-form .routing-field .routing-select",
    );
    const inputDecls = findDeclarations(
      ".routing-controls-wrap .routing-controls-form .routing-field .routing-input",
    );
    const placeholderDecls = findDeclarations(
      ".routing-controls-wrap .routing-controls-form .routing-field .routing-input::placeholder",
    );
    const optionDecls = findDeclarations(
      ".routing-controls-wrap .routing-controls-form .routing-field .routing-select option",
    );
    const chevronDecls = findDeclarations(
      ".routing-controls-wrap .routing-controls-form .routing-select-chevron",
    );
    const btnDecls = findDeclarations(
      ".routing-controls-wrap .routing-controls-form button.routing-add-btn",
    );

    // Input horizontal padding & placeholder token
    expect(inputDecls.get("padding")).toBe("0 10px");
    expect(inputDecls.get("background")).toBe("var(--surface-well)");
    expect(inputDecls.get("color")).toBe("var(--ink-1)");
    expect(placeholderDecls.get("color")).toBe("var(--ink-3)");

    // Select custom chrome: removes native macOS/Windows dropdown drift & clears space for chevron
    expect(selectDecls.get("appearance")).toBe("none");
    expect(selectDecls.get("-webkit-appearance")).toBe("none");
    expect(selectDecls.get("padding")).toBe("0 28px 0 10px");
    expect(selectDecls.get("white-space")).toBe("nowrap");
    expect(selectDecls.get("overflow")).toBe("hidden");
    expect(selectDecls.get("text-overflow")).toBe("ellipsis");
    expect(selectDecls.get("cursor")).toBe("pointer");

    // Dropdown <option> uses theme surface/ink tokens for dark + light readability
    expect(optionDecls.get("background")).toBe("var(--void)");
    expect(optionDecls.get("color")).toBe("var(--ink-1)");

    // Solar chevron is vertically centered and non-blocking for pointer clicks
    expect(chevronDecls.get("position")).toBe("absolute");
    expect(chevronDecls.get("right")).toBe("8px");
    expect(chevronDecls.get("top")).toBe("50%");
    expect(chevronDecls.get("transform")).toBe("translateY(-50%)");
    expect(chevronDecls.get("pointer-events")).toBe("none");

    // Add button alignment and balanced horizontal padding
    expect(btnDecls.get("display")).toBe("inline-flex");
    expect(btnDecls.get("align-items")).toBe("center");
    expect(btnDecls.get("justify-content")).toBe("center");
    expect(btnDecls.get("padding")).toBe("0 12px");
    expect(btnDecls.get("white-space")).toBe("nowrap");
    expect(btnDecls.get("flex-shrink")).toBe("0");
  });
});

// =============================================================================
// 3. Focus-Visible, Disabled Styling & Functional Disabled Gating
// =============================================================================

describe("Auto-Routing Controls — Focus-Visible & Disabled Behavior", () => {
  test("canSubmitSpaceRoutingRule gates submission on trimmed non-empty pattern and non-adding state", () => {
    // Empty and whitespace-only patterns MUST keep Add disabled
    expect(canSubmitSpaceRoutingRule("")).toBe(false);
    expect(canSubmitSpaceRoutingRule(" ")).toBe(false);
    expect(canSubmitSpaceRoutingRule("   \t\n  ")).toBe(false);
    expect(canSubmitSpaceRoutingRule("\u00A0  ")).toBe(false);

    // Valid non-empty patterns (including surrounding spaces) enable Add
    expect(canSubmitSpaceRoutingRule("Figma")).toBe(true);
    expect(canSubmitSpaceRoutingRule("  linear.app  ")).toBe(true);
    expect(canSubmitSpaceRoutingRule("Office-WiFi")).toBe(true);
    expect(canSubmitSpaceRoutingRule("0")).toBe(true);

    // In-flight submission disables Add even when pattern is valid
    expect(canSubmitSpaceRoutingRule("Figma", true)).toBe(false);
    expect(canSubmitSpaceRoutingRule("linear.app", true)).toBe(false);
    expect(canSubmitSpaceRoutingRule("Figma", false)).toBe(true);
    expect(canSubmitSpaceRoutingRule("", false)).toBe(false);
  });

  test("Add button renders disabled by default with empty pattern and clear disabled title", () => {
    const formHtml = renderSpacesRoutingFormHtml();
    const addButtonMatch = formHtml.match(/<button[^>]*routing-add-btn[^>]*>[\s\S]*?<\/button>/);
    expect(addButtonMatch).not.toBeNull();
    const addButtonHtml = addButtonMatch![0];

    expect(addButtonHtml).toContain('type="submit"');
    expect(addButtonHtml).toMatch(/\bdisabled(?:=""|(?=\s|>))/);
    expect(addButtonHtml).toContain('title="Enter a pattern to add a routing rule"');
    expect(addButtonHtml).toContain("<span>Add</span>");
  });

  test("disabled Add button preserves exact --routing-control-h height with clear non-interactive styling", () => {
    const disabledDecls = findDeclarations(
      ".routing-controls-wrap .routing-controls-form button.routing-add-btn:disabled",
    );
    expect(disabledDecls.get("height")).toBe("var(--routing-control-h)");
    expect(disabledDecls.get("min-height")).toBe("var(--routing-control-h)");
    expect(disabledDecls.get("background")).toBe("var(--surface-well)");
    expect(disabledDecls.get("border-color")).toBe("var(--rim)");
    expect(disabledDecls.get("color")).toBe("var(--ink-1)");
    expect(disabledDecls.get("opacity")).toBe("var(--us-opacity-disabled, 0.45)");
    expect(disabledDecls.get("cursor")).toBe("not-allowed");
    expect(disabledDecls.get("transform")).toBe("none");

    // Hover and active feedback must NOT fire while disabled
    const hoverDecls = findDeclarations(
      ".routing-controls-wrap .routing-controls-form button.routing-add-btn:hover:not(:disabled)",
    );
    const activeDecls = findDeclarations(
      ".routing-controls-wrap .routing-controls-form button.routing-add-btn:active:not(:disabled)",
    );
    expect(hoverDecls.get("border-color")).toBe("var(--sig-em-bdr)");
    expect(activeDecls.get("transform")).toBe("scale(0.98)");
  });

  test("all four controls share a unified :focus-visible ring with emerald signal tokens that wins over :hover", () => {
    const fieldFocus = findDeclarations(
      ".routing-controls-wrap .routing-controls-form .routing-field .routing-control:focus:not(:disabled)",
    );
    const fieldFocusVisible = findDeclarations(
      ".routing-controls-wrap .routing-controls-form .routing-field .routing-control:focus-visible:not(:disabled)",
    );
    const btnFocusVisible = findDeclarations(
      ".routing-controls-wrap .routing-controls-form button.routing-add-btn:focus-visible:not(:disabled)",
    );

    expect(fieldFocus.get("background")).toBe("var(--surface-2)");
    expect(fieldFocus.get("border-color")).toBe("var(--sig-em-bdr)");

    const expectedRing: Record<string, string> = {
      "border-color": "var(--sig-em)",
      outline: "1.5px solid var(--sig-em)",
      "outline-offset": "2px",
      "box-shadow": "0 0 0 2px var(--sig-em-sub)",
    };

    for (const [prop, expected] of Object.entries(expectedRing)) {
      expect(fieldFocusVisible.get(prop)).toBe(expected);
      expect(btnFocusVisible.get(prop)).toBe(expected);
    }

    // Focus-visible does not clobber the Add button's hover background while winning border-color
    expect(btnFocusVisible.has("background")).toBe(false);
  });
});

// =============================================================================
// 4. Responsive Layout Rules (Desktop, Narrow Modal/Viewport, Ultra-Narrow)
// =============================================================================

describe("Auto-Routing Controls — Responsive Layout Rules", () => {
  test("container query wrapper and desktop 4-column single-row grid prevent overflow", () => {
    const wrapDecls = findDeclarations(".routing-controls-wrap");
    expect(wrapDecls.get("container-type")).toBe("inline-size");
    expect(wrapDecls.get("container-name")).toBe("routing-controls");
    expect(wrapDecls.get("width")).toBe("100%");
    expect(wrapDecls.get("min-width")).toBe("0");

    const formDecls = findDeclarations(".routing-controls-form");
    expect(formDecls.get("grid-template-columns")).toBe(
      "minmax(118px, max-content) minmax(160px, 1fr) minmax(136px, max-content) auto",
    );
    expect(formDecls.get("align-items")).toBe("center");

    // All flex/grid children set min-width: 0 so long values/options never blow out grid tracks
    expect(findDeclarations(".routing-controls-form .routing-field").get("min-width")).toBe("0");
    expect(findDeclarations(".routing-controls-form .routing-select-wrap").get("min-width")).toBe("0");
    expect(
      findDeclarations(".routing-controls-wrap .routing-controls-form .routing-field .routing-select").get("min-width"),
    ).toBe("0");
    expect(
      findDeclarations(".routing-controls-wrap .routing-controls-form .routing-field .routing-input").get("min-width"),
    ).toBe("0");
  });

  test("narrow viewport (@media <= 760px) and narrow container (@container <= 520px) wrap into aligned 2-row grid", () => {
    for (const atRule of ["@media (max-width: 760px)", "@container routing-controls (max-width: 520px)"]) {
      expect(findDeclarations(".routing-controls-form", atRule).get("grid-template-columns")).toBe(
        "minmax(112px, max-content) minmax(0, 1fr) auto",
      );
      expect(
        findDeclarations(".routing-controls-form .routing-field-kind", atRule).get("grid-column"),
      ).toBe("1 / 2");
      expect(
        findDeclarations(".routing-controls-form .routing-field-pattern", atRule).get("grid-column"),
      ).toBe("2 / -1");
      expect(
        findDeclarations(".routing-controls-form .routing-field-target", atRule).get("grid-column"),
      ).toBe("1 / 3");
      expect(
        findDeclarations(".routing-controls-form button.routing-add-btn", atRule).get("grid-column"),
      ).toBe("3 / 4");
    }
  });

  test("ultra-narrow container (@container <= 320px) stacks all 4 controls full-width cleanly", () => {
    const atRule = "@container routing-controls (max-width: 320px)";
    expect(findDeclarations(".routing-controls-form", atRule).get("grid-template-columns")).toBe(
      "minmax(0, 1fr)",
    );

    for (const sel of [
      ".routing-controls-form .routing-field-kind",
      ".routing-controls-form .routing-field-pattern",
      ".routing-controls-form .routing-field-target",
      ".routing-controls-form button.routing-add-btn",
    ]) {
      const decls = findDeclarations(sel, atRule);
      expect(decls.get("grid-column")).toBe("1 / -1");
      expect(decls.get("width")).toBe("100%");
    }
  });
});

// =============================================================================
// 5. Keyboard Accessibility, Labels & Enter Submission
// =============================================================================

describe("Auto-Routing Controls — Keyboard Accessibility & Submission Semantics", () => {
  test("SSR markup exposes accessible labels, logical 1->2->3->4 DOM tab order, all options, and aria-hidden icons", () => {
    const formHtml = renderSpacesRoutingFormHtml();

    expect(formHtml).toContain('<form class="routing-controls-form" aria-label="Add auto-routing rule">');

    // Paired sr-only <label for="..."> + explicit aria-label on all 3 input/select controls
    expect(formHtml).toContain('<label class="sr-only" for="routing-rule-kind">Routing match type</label>');
    expect(formHtml).toContain('id="routing-rule-kind"');
    expect(formHtml).toContain('aria-label="Routing match type"');

    expect(formHtml).toContain('<label class="sr-only" for="routing-rule-pattern">Routing match pattern</label>');
    expect(formHtml).toContain('type="text"');
    expect(formHtml).toContain('id="routing-rule-pattern"');
    expect(formHtml).toContain('aria-label="Routing match pattern"');

    expect(formHtml).toContain('<label class="sr-only" for="routing-rule-target">Target space</label>');
    expect(formHtml).toContain('id="routing-rule-target"');
    expect(formHtml).toContain('aria-label="Target space"');

    expect(formHtml).toContain('aria-label="Add auto-routing rule"');

    // All 6 match-kind options and both target-space options render
    for (const opt of ["app_id", "domain", "browser_profile", "wifi_ssid", "os_focus", "schedule"]) {
      expect(formHtml).toContain(`value="${opt}"`);
    }
    expect(formHtml).toContain('value="work"');
    expect(formHtml).toContain('value="personal"');

    // Strict DOM / keyboard Tab order: App select -> Pattern input -> Work Space select -> Add button
    const idxKind = formHtml.indexOf('id="routing-rule-kind"');
    const idxPattern = formHtml.indexOf('id="routing-rule-pattern"');
    const idxTarget = formHtml.indexOf('id="routing-rule-target"');
    const idxAdd = formHtml.indexOf('routing-add-btn');
    expect(idxKind).toBeGreaterThan(-1);
    expect(idxPattern).toBeGreaterThan(idxKind);
    expect(idxTarget).toBeGreaterThan(idxPattern);
    expect(idxAdd).toBeGreaterThan(idxTarget);

    // No positive tabIndex overrides disrupting natural keyboard traversal
    expect(formHtml).not.toMatch(/tabindex="[1-9]/i);

    // Decorative select chevrons (2) + Add button plus icon (1) are hidden from assistive tech
    const chevronSvgs = formHtml.match(/<svg[^>]*routing-select-chevron[^>]*>/g) ?? [];
    expect(chevronSvgs).toHaveLength(2);
    for (const svg of chevronSvgs) {
      expect(svg).toContain('aria-hidden="true"');
    }
    const addBtnSvg = formHtml.match(/<button[^>]*routing-add-btn[^>]*>[\s\S]*?(<svg[^>]*>)/)?.[1] ?? "";
    expect(addBtnSvg).toContain('aria-hidden="true"');
  });

  test("AST verification: form submit, Enter-key select submission, IME/modifier guards, and in-flight lock are wired cleanly", () => {
    const sf = ts.createSourceFile("SettingsModal.tsx", settingsModalSource, ts.ScriptTarget.Latest, true);

    let addSpaceRuleFnText = "";
    let selectKeyDownFnText = "";
    let routingFormJsxText = "";
    const selectOnKeyDownIds: string[] = [];
    let addBtnDisabledExpr = "";

    function visit(node: ts.Node) {
      if (ts.isFunctionDeclaration(node) && node.name?.text === "handleAddSpaceRule") {
        addSpaceRuleFnText = node.getText(sf);
      } else if (ts.isFunctionDeclaration(node) && node.name?.text === "handleRoutingSelectKeyDown") {
        selectKeyDownFnText = node.getText(sf);
      } else if (ts.isJsxElement(node)) {
        const tag = node.openingElement.tagName.getText(sf);
        const text = node.getText(sf);
        if (tag === "form" && text.includes("routing-controls-form")) {
          routingFormJsxText = text;
        }
        if (tag === "select") {
          const attrs = node.openingElement.attributes.properties;
          let idVal = "";
          let hasKeyDown = false;
          for (const prop of attrs) {
            if (!ts.isJsxAttribute(prop)) continue;
            const attrName = prop.name.getText(sf);
            if (attrName === "id" && prop.initializer && ts.isStringLiteral(prop.initializer)) {
              idVal = prop.initializer.text;
            }
            if (attrName === "onKeyDown" && prop.initializer?.getText(sf).includes("handleRoutingSelectKeyDown")) {
              hasKeyDown = true;
            }
          }
          if (idVal.startsWith("routing-rule-") && hasKeyDown) {
            selectOnKeyDownIds.push(idVal);
          }
        }
        if (tag === "button" && text.includes("routing-add-btn")) {
          for (const prop of node.openingElement.attributes.properties) {
            if (ts.isJsxAttribute(prop) && prop.name.getText(sf) === "disabled" && prop.initializer) {
              addBtnDisabledExpr = prop.initializer.getText(sf);
            }
          }
        }
      }
      ts.forEachChild(node, visit);
    }
    visit(sf);

    // handleAddSpaceRule gates with canSubmitSpaceRoutingRule, trims pattern, and releases lock in finally
    expect(addSpaceRuleFnText).toContain("canSubmitSpaceRoutingRule(rulePattern, addingRule)");
    expect(addSpaceRuleFnText).toContain("setAddingRule(true)");
    expect(addSpaceRuleFnText).toContain("pattern: rulePattern.trim()");
    expect(addSpaceRuleFnText).toContain("api.upsertSpaceRoutingRule(rule)");
    expect(addSpaceRuleFnText).toContain('setRulePattern("")');
    expect(addSpaceRuleFnText).toContain("finally");
    expect(addSpaceRuleFnText).toContain("setAddingRule(false)");

    // Form handles Enter submission cleanly via onSubmit + preventDefault
    expect(routingFormJsxText).toContain("onSubmit=");
    expect(routingFormJsxText).toContain("e.preventDefault()");
    expect(routingFormJsxText).toContain("handleAddSpaceRule()");

    // Both selects submit on plain Enter (ignoring IME composition & modifiers) only when canAddRule is true
    expect(selectOnKeyDownIds).toEqual(["routing-rule-kind", "routing-rule-target"]);
    expect(selectKeyDownFnText).toContain('e.key === "Enter"');
    expect(selectKeyDownFnText).toContain("!e.nativeEvent.isComposing");
    expect(selectKeyDownFnText).toContain("!e.altKey");
    expect(selectKeyDownFnText).toContain("!e.ctrlKey");
    expect(selectKeyDownFnText).toContain("!e.metaKey");
    expect(selectKeyDownFnText).toContain("if (!canAddRule) return");
    expect(selectKeyDownFnText).toContain("e.preventDefault()");
    expect(selectKeyDownFnText).toContain("handleAddSpaceRule()");

    // Add button disabled attribute is driven directly by !canAddRule
    expect(addBtnDisabledExpr).toBe("{!canAddRule}");
  });
});

// =============================================================================
// 6. Scope Hygiene — Storage Settings Untouched (Item #9 Isolation)
// =============================================================================

describe("Auto-Routing Controls — Scope Hygiene (Storage Settings Untouched)", () => {
  test("Vault Retention & Storage settings on General tab are untouched and isolated from routing control styles", () => {
    const generalHtml = renderToStaticMarkup(
      React.createElement(SettingsModal, makeSettingsModalProps({ initialTab: "general" })),
    );

    expect(generalHtml).toContain("Vault Retention &amp; Storage");
    expect(generalHtml).toContain("Keep media (days)");
    expect(generalHtml).toContain("Storage limit (MB)");
    expect(generalHtml).toContain('class="ws-field-grid"');
    expect(generalHtml).toContain('<button type="submit" class="btn sm">Save Policy</button>');
    expect(generalHtml).toContain("Clear Unpinned");

    // Routing control classes MUST NOT leak into Storage / General tab
    expect(generalHtml).not.toContain("routing-controls-wrap");
    expect(generalHtml).not.toContain("routing-controls-form");
    expect(generalHtml).not.toContain("routing-control");
    expect(generalHtml).not.toContain("routing-add-btn");

    // Global baseline primitives used by Storage and other Settings sections remain intact
    expect(findDeclarations(".ws-field-grid").get("display")).toBe("grid");
    expect(findDeclarations(".btn.sm").get("height")).toBe("24px");
    expect(
      findDeclarations('.settings-content input:not([type="checkbox"]):not([type="radio"])').get("height"),
    ).toBe("30px");
  });
});
