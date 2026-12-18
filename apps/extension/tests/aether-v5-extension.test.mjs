import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

import {
  buildNativeCopyMessage,
  buildNativeListMessage,
  clip,
  extractTabDomain,
  filterClipsBySpace,
  inferBrowserSpace,
  itemSpace,
  normalizeSpace,
  normalizeSpaceFilter,
} from "../clipboard.js";
import {
  buildSolarSpriteMarkup,
  LENS_SOLAR_SLUG,
  SOLAR_ICON_SLUGS,
  SOLAR_SYMBOLS,
} from "../icons.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const extDir = path.resolve(__dirname, "..");
const repoRoot = path.resolve(extDir, "..", "..");

function getExtensionUiFiles() {
  return fs
    .readdirSync(extDir)
    .filter((name) => /\.(html|js|css)$/.test(name))
    .map((name) => path.join(extDir, name));
}

test("design.css aligns 1:1 with design/tokens.json v5.1 --us-* tokens and retires legacy camelCase hover token", () => {
  const tokens = JSON.parse(
    fs.readFileSync(path.join(repoRoot, "design", "tokens.json"), "utf8"),
  );
  const designCss = fs.readFileSync(path.join(extDir, "design.css"), "utf8");

  // Default Obsidian Chrome Dark & Liquid Pearl Light voids
  assert.ok(designCss.includes(`--us-void: ${tokens.planes.plane4_glass_materials.dark.void};`));
  assert.ok(designCss.includes(`--us-void: ${tokens.planes.plane4_glass_materials.light.void};`));

  // Plane 1: Trust & Spaces (Personal Emerald, Work Cobalt, Team Cyan, Shield Amber, Danger Rose)
  const p1 = tokens.planes.plane1_trust_and_spaces;
  assert.ok(designCss.includes(`--us-sig-personal: ${p1.personal.dark.fg};`));
  assert.ok(designCss.includes(`--us-sig-personal: ${p1.personal.light.fg};`));
  assert.ok(designCss.includes(`--us-sig-work: ${p1.work.dark.fg};`));
  assert.ok(designCss.includes(`--us-sig-work: ${p1.work.light.fg};`));
  assert.ok(designCss.includes(`--us-sig-team: ${p1.team.dark.fg};`));
  assert.ok(designCss.includes(`--us-sig-team: ${p1.team.light.fg};`));
  assert.ok(designCss.includes(`--us-sig-amber: ${p1.shield_otp.dark.fg};`));
  assert.ok(designCss.includes(`--us-sig-amber: ${p1.shield_otp.light.fg};`));
  assert.ok(designCss.includes(`--us-sig-rose: ${p1.danger.dark.fg};`));
  assert.ok(designCss.includes(`--us-sig-rose: ${p1.danger.light.fg};`));

  // Plane 2: Content-Type Accents (Iris Indigo Images, Soft Violet Code, Signal Emerald URLs, Prism Rose Files, Amber 2FA)
  const p2 = tokens.planes.plane2_content_types;
  assert.ok(designCss.includes(`--us-content-image: ${p2.image.dark.fg};`));
  assert.ok(designCss.includes(`--us-content-image: ${p2.image.light.fg};`));
  assert.ok(designCss.includes(`--us-content-code: ${p2.code.dark.fg};`));
  assert.ok(designCss.includes(`--us-content-code: ${p2.code.light.fg};`));
  assert.ok(designCss.includes(`--us-content-url: ${p2.url.dark.fg};`));
  assert.ok(designCss.includes(`--us-content-file: ${p2.file.dark.fg};`));
  assert.ok(designCss.includes(`--us-content-otp: ${p2.otp.dark.fg};`));

  // Concentric radii & Solar Two-Register opacities
  for (const [key, val] of [
    ["xs", "5px"],
    ["sm", "8px"],
    ["md", "10px"],
    ["lg", "12px"],
    ["xl", "16px"],
    ["full", "9999px"],
  ]) {
    assert.ok(designCss.includes(`--us-radius-${key}: ${val};`), `missing radius ${key}`);
  }
  assert.ok(designCss.includes("--solar-secondary-opacity: 0.38;"));
  assert.ok(designCss.includes("--solar-secondary-opacity: 0.30;"));
  assert.ok(designCss.includes("--us-accent-solid-hover:"));

  // Zero legacy camelCase hover token anywhere in apps/extension/**
  const legacyHoverToken = ["--accent", "solidHover"].join("-");
  for (const filePath of getExtensionUiFiles()) {
    const content = fs.readFileSync(filePath, "utf8");
    assert.equal(
      content.includes(legacyHoverToken),
      false,
      `legacy camelCase hover token (${legacyHoverToken}) found in ${path.basename(filePath)}`,
    );
  }
});

test("zero raw Unicode symbol icons or emojis exist in apps/extension HTML, JS, and CSS", () => {
  const emojiPictographRe = /[\u{1F300}-\u{1FAFF}\u{1F1E6}-\u{1F1FF}]/gu;
  const bannedSymbolIcons = [
    "\u26A1", // lightning
    "\u25D0", // half circle
    "\u2699", // gear
    "\u25C8", // white diamond with black diamond
    "\u2605", // black star
    "\u2606", // white star
    "\u2713", // check mark
    "\u2715", // multiplication x
    "\u2716", // heavy multiplication x
    "\u2315", // telephone recorder / search
    "\u00B6", // pilcrow
    "\u2197", // northeast arrow
    "\u25A7", // square with diagonal fill
    "\u25A4", // square with horizontal fill
    "\u2304", // down arrowhead
    "\u25CF", // black circle
    "\u25A0", // black square
    "\u25C6", // black diamond
    "\u21B5", // carriage return arrow
    "\u3008", // left angle bracket
    "\u3009", // right angle bracket
  ];

  for (const filePath of getExtensionUiFiles()) {
    const name = path.basename(filePath);
    const content = fs.readFileSync(filePath, "utf8");
    const emojiMatches = content.match(emojiPictographRe) || [];
    assert.deepEqual(emojiMatches, [], `unexpected emoji in ${name}: ${emojiMatches.join(" ")}`);
    for (const sym of bannedSymbolIcons) {
      assert.equal(
        content.includes(sym),
        false,
        `unexpected raw Unicode symbol icon (U+${sym.codePointAt(0).toString(16).toUpperCase()}) in ${name}`,
      );
    }
  }
});

test("inline Solar Icons SVG sprite matches design/icons/manifest.json and all <use> refs resolve", () => {
  const iconManifest = JSON.parse(
    fs.readFileSync(path.join(repoRoot, "design", "icons", "manifest.json"), "utf8"),
  );
  const manifestSlugs = new Set(iconManifest.icons.map((entry) => entry.solarSlug));

  assert.ok(SOLAR_ICON_SLUGS.length >= 20);
  for (const slug of SOLAR_ICON_SLUGS) {
    assert.ok(manifestSlugs.has(slug), `Solar slug "${slug}" not listed in design/icons/manifest.json`);
    assert.ok(SOLAR_SYMBOLS[slug].linear.includes('stroke-width="1.75"'));
    assert.ok(SOLAR_SYMBOLS[slug].duotone.includes("--solar-secondary-opacity"));
  }

  for (const slug of Object.values(LENS_SOLAR_SLUG)) {
    assert.ok(manifestSlugs.has(slug), `Lens Solar slug "${slug}" missing from manifest`);
  }

  const spriteMarkup = buildSolarSpriteMarkup();
  for (const markId of [
    "us-brand-prism",
    "us-team-diamond",
    "us-space-personal-pip",
    "us-space-work-pip",
    "us-space-both-pip",
    "solar-case-minimalistic-linear",
    "solar-case-minimalistic-duotone",
  ]) {
    assert.ok(spriteMarkup.includes(`id="${markId}"`), `missing sprite symbol ${markId}`);
  }

  // Every <use href="#..."> in popup.html and options.html must resolve to a local <symbol id="...">
  for (const htmlFile of ["popup.html", "options.html"]) {
    const html = fs.readFileSync(path.join(extDir, htmlFile), "utf8");
    const symbolIds = new Set([...html.matchAll(/<symbol\s+id="([^"]+)"/g)].map((m) => m[1]));
    const useRefs = [...html.matchAll(/<use\s+href="#([^"]+)"/g)].map((m) => m[1]);
    assert.ok(symbolIds.has("us-brand-prism"), `${htmlFile} missing BrandPrismMark symbol`);
    assert.ok(symbolIds.has("us-team-diamond"), `${htmlFile} missing TeamDiamondMark symbol`);
    assert.ok(symbolIds.has("us-space-personal-pip"), `${htmlFile} missing Personal SpaceGlyph symbol`);
    assert.ok(symbolIds.has("solar-case-minimalistic-linear"), `${htmlFile} missing Work briefcase symbol`);
    for (const ref of useRefs) {
      assert.ok(symbolIds.has(ref), `broken SVG <use href="#${ref}"> in ${htmlFile}`);
    }
  }
});

test("Space helpers extract tab_domain, filter clips with legacy personal default, and build Native Messaging payloads", () => {
  assert.equal(extractTabDomain("https://www.Linear.app/team/PRO/issues?q=1"), "linear.app");
  assert.equal(extractTabDomain("http://docs.github.com:8443/en/rest"), "docs.github.com");
  assert.equal(extractTabDomain("chrome://extensions/"), undefined);
  assert.equal(extractTabDomain("about:blank"), undefined);
  assert.equal(extractTabDomain("file:///tmp/test.html"), undefined);
  assert.equal(extractTabDomain(""), undefined);

  assert.equal(normalizeSpace("work"), "work");
  assert.equal(normalizeSpace(1), "work");
  assert.equal(normalizeSpace(0), "personal");
  assert.equal(normalizeSpace(undefined), "personal");
  assert.equal(normalizeSpaceFilter("work"), "work");
  assert.equal(normalizeSpaceFilter("both"), "all");
  assert.equal(normalizeSpaceFilter(""), "all");

  const legacyClip = { id: "legacy-1", text: "Old v1 clip" };
  const workClip = clip("Q4 roadmap", "text", "Browser", false, "work");
  const personalClip = clip("Dinner recipe", "text", "Browser", false, "personal");
  assert.equal(itemSpace(legacyClip), "personal");
  assert.equal(itemSpace(workClip), "work");
  assert.deepEqual(
    filterClipsBySpace([legacyClip, workClip, personalClip], "personal").map((c) => c.id),
    ["legacy-1", personalClip.id],
  );
  assert.deepEqual(
    filterClipsBySpace([legacyClip, workClip, personalClip], "work").map((c) => c.id),
    [workClip.id],
  );
  assert.equal(filterClipsBySpace([legacyClip, workClip, personalClip], "all").length, 3);

  assert.equal(
    inferBrowserSpace({ browserProfileHint: "Work Profile", tabDomain: "example.com" }),
    "work",
  );
  assert.equal(
    inferBrowserSpace({ browserProfileHint: "", tabDomain: "linear.app" }),
    "work",
  );
  assert.equal(
    inferBrowserSpace({ explicitSpace: "personal", browserProfileHint: "Work Profile" }),
    "personal",
  );

  assert.deepEqual(
    buildNativeCopyMessage({
      text: "Release notes",
      browserProfileHint: "Work Profile",
      tabDomain: "https://www.linear.app/pro",
      space: "work",
    }),
    {
      op: "copy",
      text: "Release notes",
      browser_profile_hint: "Work Profile",
      tab_domain: "linear.app",
      space: "work",
    },
  );

  // Auto/all space omits explicit space so Desktop's 4-tier auto-router runs
  assert.deepEqual(
    buildNativeCopyMessage({
      text: "Hello",
      browserProfileHint: "  ",
      tabDomain: "chrome://newtab",
      space: "all",
    }),
    {
      op: "copy",
      text: "Hello",
    },
  );

  assert.deepEqual(
    buildNativeListMessage({ query: "api", smartLens: "dev_design", limit: 25, space: "work" }),
    {
      op: "list",
      query: "api",
      smart_lens: "dev_design",
      limit: 25,
      space: "work",
    },
  );
});

test("background.js propagates browser_profile_hint, tab_domain, and space over Native Messaging op:copy and op:list", async () => {
  const bgSource = fs.readFileSync(path.join(extDir, "background.js"), "utf8");
  const localStore = {};
  const sessionStore = {};
  const nativeCalls = [];
  let messageListener = null;
  let activeTabUrl = "https://www.linear.app/unisync/issue/PRO-46";

  const mockChrome = {
    runtime: {
      id: "unisync-test-ext",
      lastError: null,
      getManifest: () => ({ version: "0.7.1" }),
      onMessage: {
        addListener(fn) {
          messageListener = fn;
        },
      },
      sendNativeMessage(host, msg, cb) {
        nativeCalls.push({ host, msg });
        if (msg.op === "ping" || msg.type === "ping") {
          cb(host === "org.unisync.host" ? { ok: true, data: { pong: true } } : null);
          return;
        }
        if (msg.op === "copy") {
          cb({ ok: true, data: { id: "desk-copy-1", space: msg.space || "work" } });
          return;
        }
        if (msg.op === "list") {
          cb({
            ok: true,
            data: [
              {
                id: "desk-work-1",
                preview_text: "Sprint backlog",
                origin_device_name: "Work MacBook",
                space: "work",
                created_ms: Date.now() - 1000,
              },
              {
                id: "desk-legacy-1",
                preview_text: "Legacy clip without space field",
                origin_device_name: "PrabeshPC",
                created_ms: Date.now() - 2000,
              },
            ],
          });
          return;
        }
        if (msg.op === "capture_now") {
          cb({ ok: true, data: { captured: true } });
          return;
        }
        cb({ ok: false, error: "unsupported" });
      },
    },
    tabs: {
      query(_queryInfo, cb) {
        cb(activeTabUrl ? [{ url: activeTabUrl }] : []);
      },
    },
    storage: {
      local: {
        async get(keys) {
          if (typeof keys === "string") return { [keys]: localStore[keys] };
          const out = {};
          for (const k of keys || []) out[k] = localStore[k];
          return out;
        },
        async set(obj) {
          Object.assign(localStore, obj);
        },
        async remove(keys) {
          for (const k of Array.isArray(keys) ? keys : [keys]) delete localStore[k];
        },
      },
      session: {
        async get(key) {
          return { [key]: sessionStore[key] };
        },
        async set(obj) {
          Object.assign(sessionStore, obj);
        },
        async remove(key) {
          delete sessionStore[key];
        },
      },
      onChanged: {
        addListener() {},
      },
    },
  };

  const sandbox = {
    chrome: mockChrome,
    globalThis: {},
    console,
    crypto,
    URL,
    Date,
    Math,
    Number,
    String,
    Array,
    Set,
    Map,
    Object,
    RegExp,
    Error,
    Promise,
    Uint8Array,
    TextEncoder,
    TextDecoder,
    atob,
    setTimeout,
    clearTimeout,
  };
  sandbox.globalThis = sandbox;
  vm.runInNewContext(bgSource, sandbox, { filename: "background.js" });

  const invoke = (msg) =>
    new Promise((resolve) => {
      messageListener(msg, { id: "unisync-test-ext" }, resolve);
    });

  await invoke({ type: "PROBE_DESKTOP", force: true });

  // Persist browser_profile_hint and verify get_space_settings returns live tab_domain
  const saved = await invoke({
    type: "set_space_settings",
    settings: { browserProfileHint: "Work Profile", defaultSpace: "auto", spaceFilter: "work" },
  });
  assert.equal(saved.ok, true);
  assert.equal(saved.settings.browserProfileHint, "Work Profile");
  assert.equal(localStore.browser_profile_hint, "Work Profile");

  const fetched = await invoke({ type: "get_space_settings" });
  assert.equal(fetched.ok, true);
  assert.equal(fetched.tab_domain, "linear.app");
  assert.equal(fetched.settings.browserProfileHint, "Work Profile");

  // NATIVE_COPY sends op:"copy" with browser_profile_hint, tab_domain, and explicit space
  const copyRes = await invoke({
    type: "NATIVE_COPY",
    text: "Ship Aether v5.1",
    space: "work",
  });
  assert.equal(copyRes.ok, true);
  assert.equal(copyRes.handled, true);
  const copyCall = nativeCalls.find((c) => c.msg.op === "copy");
  assert.ok(copyCall);
  assert.deepEqual({ ...copyCall.msg }, {
    op: "copy",
    text: "Ship Aether v5.1",
    browser_profile_hint: "Work Profile",
    tab_domain: "linear.app",
    space: "work",
  });

  // NATIVE_LIST sends op:"list" with space filter and defaults legacy items to "personal"
  const listRes = await invoke({ type: "NATIVE_LIST", space: "all", limit: 30 });
  assert.equal(listRes.ok, true);
  const listCall = nativeCalls.find((c) => c.msg.op === "list");
  assert.ok(listCall);
  assert.equal(listCall.msg.space, "all");
  assert.equal(listCall.msg.limit, 30);
  assert.equal(listRes.items.length, 2);
  assert.equal(listRes.items[0].space, "work");
  assert.equal(listRes.items[1].space, "personal");

  // Non-HTTP active tab URL safely omits tab_domain
  activeTabUrl = "chrome://settings";
  const settingsRes = await invoke({ type: "get_space_settings" });
  assert.equal(settingsRes.tab_domain, null);

  const captureRes = await invoke({ type: "CAPTURE_DESKTOP" });
  assert.equal(captureRes.handled, true);
  const captureCall = nativeCalls.find((c) => c.msg.op === "capture_now");
  assert.ok(captureCall);
  assert.equal(captureCall.msg.browser_profile_hint, "Work Profile");
  assert.equal("tab_domain" in captureCall.msg, false);
});

test("automatic update checks respect a dismissed version, upgrades and manual review", async () => {
  let version = "0.7.1";
  let latest = "0.8.0";
  let requests = 0;
  const data = {};
  const chrome = {
    runtime: { getManifest: () => ({ version }), onMessage: { addListener() {} } },
    storage: {
      onChanged: { addListener() {} },
      local: { get: async () => data, set: async values => Object.assign(data, values) },
    },
  };
  const sandbox = {
    chrome, URL, AbortSignal,
    fetch: async () => {
      requests++;
      return { ok: true, text: async () =>
        `<item><sparkle:version>${latest}</sparkle:version><enclosure sparkle:os="browser" url="https://example.test/build.zip" /></item>` };
    },
  };
  vm.runInNewContext(fs.readFileSync(path.join(extDir, "background.js"), "utf8"), sandbox);
  assert.ok(sandbox.compareSemver("v0.8.0", "0.8.0-beta.2") > 0);
  assert.ok(sandbox.compareSemver("0.8.0-rc.1", "0.8.0") < 0);
  assert.ok(sandbox.compareSemver("0.8.0-beta.10", "0.8.0-beta.2") > 0);
  assert.equal(sandbox.compareSemver("0.8.0+45", "0.8.0"), 0);
  assert.equal(sandbox.parseAppcastForBrowser(
    '<item><sparkle:version>1.0.0-rc.1</sparkle:version><enclosure sparkle:os="browser" url="https://example.test/beta.zip"/></item>'
  ), null);
  const automatic = () => sandbox.dispatchAsync({ type: "CHECK_UPDATES", automatic: true });
  assert.equal((await automatic()).latestVersion, "0.8.0");
  data.unisync_dismissed_update = "0.8.0";
  assert.equal(await automatic(), null);
  assert.equal(requests, 1);
  assert.equal((await sandbox.dispatchAsync({ type: "CHECK_UPDATES" })).updateAvailable, true);
  latest = "0.8.1";
  data.unisync_last_update_check.checkedAt = 0;
  data.unisync_update_attempt = 0;
  assert.equal((await automatic()).latestVersion, latest);
  version = latest;
  assert.equal(await automatic(), null);
});
