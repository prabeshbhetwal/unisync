import { describe, test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { webcrypto } from "node:crypto";
import { fileURLToPath } from "node:url";
import * as clipboard from "../clipboard.js";

const extRoot = fileURLToPath(new URL("../", import.meta.url));
const read = (rel) => fs.readFileSync(path.join(extRoot, rel), "utf8");

function createFakeIndexedDB() {
  const databases = new Map();
  function makeRequest(exec) {
    const req = { result: undefined, error: null, onsuccess: null, onerror: null, onupgradeneeded: null };
    queueMicrotask(() => {
      try {
        exec(req);
      } catch (err) {
        req.error = err;
        req.onerror?.({ target: req });
      }
    });
    return req;
  }
  function makeStore(dataMap, keyPath) {
    return {
      get(key) {
        return makeRequest((req) => {
          req.result = dataMap.has(key) ? dataMap.get(key) : undefined;
          req.onsuccess?.({ target: req });
        });
      },
      getAll() {
        return makeRequest((req) => {
          req.result = Array.from(dataMap.values());
          req.onsuccess?.({ target: req });
        });
      },
      put(value, explicitKey) {
        return makeRequest((req) => {
          const key = keyPath ? value[keyPath] : explicitKey;
          dataMap.set(key, value);
          req.result = key;
          req.onsuccess?.({ target: req });
        });
      },
      clear() {
        return makeRequest((req) => {
          dataMap.clear();
          req.result = undefined;
          req.onsuccess?.({ target: req });
        });
      },
    };
  }
  return {
    open(name) {
      const req = { result: null, error: null, onsuccess: null, onerror: null, onupgradeneeded: null };
      queueMicrotask(() => {
        let entry = databases.get(name);
        const isNew = !entry;
        if (!entry) {
          entry = { stores: new Map() };
          databases.set(name, entry);
        }
        const db = {
          objectStoreNames: { contains: (s) => entry.stores.has(s) },
          createObjectStore(s, opts = {}) {
            const storeData = { map: new Map(), keyPath: opts.keyPath || null };
            entry.stores.set(s, storeData);
            return makeStore(storeData.map, storeData.keyPath);
          },
          transaction() {
            const tx = {
              error: null,
              oncomplete: null,
              onabort: null,
              objectStore: (s) => makeStore(entry.stores.get(s).map, entry.stores.get(s).keyPath),
            };
            setTimeout(() => tx.oncomplete?.({ target: tx }), 0);
            return tx;
          },
          close() {},
        };
        req.result = db;
        if (isNew) req.onupgradeneeded?.({ target: req });
        req.onsuccess?.({ target: req });
      });
      return req;
    },
  };
}

function bootBackground(nativeHandler) {
  const localStore = {};
  const sessionStore = {};
  const listeners = [];
  const runtime = {
    id: "test-extension",
    getManifest: () => ({ version: "0.15.3" }),
    getURL: (p = "") => `chrome-extension://test-extension/${p}`,
    onMessage: { addListener: (fn) => listeners.push(fn) },
    onInstalled: { addListener() {} },
    onStartup: { addListener() {} },
    sendNativeMessage(host, msg, cb) {
      Promise.resolve(nativeHandler(host, msg)).then(
        (res) => cb(res),
        (err) => {
          runtime.lastError = err;
          cb(undefined);
          delete runtime.lastError;
        },
      );
    },
  };
  const chrome = {
    runtime,
    alarms: {
      get: (_name, cb) => { cb?.(null); return Promise.resolve(null); },
      create() {},
      onAlarm: { addListener() {} },
    },
    tabs: { query: (_q, cb) => cb([]) },
    storage: {
      local: {
        async get(keys) {
          if (!keys) return { ...localStore };
          if (typeof keys === "string") return { [keys]: localStore[keys] };
          return Object.fromEntries(keys.map((k) => [k, localStore[k]]));
        },
        async set(obj) { Object.assign(localStore, obj); },
        async remove(keys) { for (const k of Array.isArray(keys) ? keys : [keys]) delete localStore[k]; },
      },
      session: {
        async get(keys) {
          if (typeof keys === "string") return { [keys]: sessionStore[keys] };
          return Object.fromEntries((keys || []).map((k) => [k, sessionStore[k]]));
        },
        async set(obj) { Object.assign(sessionStore, obj); },
        async remove(keys) { for (const k of Array.isArray(keys) ? keys : [keys]) delete sessionStore[k]; },
      },
      onChanged: { addListener() {} },
    },
  };
  const sandbox = {
    chrome,
    globalThis: {},
    indexedDB: createFakeIndexedDB(),
    crypto: webcrypto,
    console,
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
    btoa,
    AbortSignal,
    setTimeout,
    clearTimeout,
    fetch: async () => ({ ok: false, status: 404, text: async () => "" }),
  };
  sandbox.globalThis = sandbox;
  vm.runInNewContext(read("psl.js"), sandbox);
  vm.runInNewContext(read("background.js"), sandbox, { filename: "background.js" });
  const send = (msg, sender = { id: runtime.id, url: "chrome-extension://test-extension/popup.html" }) =>
    new Promise((resolve) => {
      for (const fn of listeners) {
        fn(msg, sender, resolve);
      }
    });
  return { send, sessionStore };
}

function bootPopupHarness() {
  const source = read("popup.js");
  const body = source.slice(
    source.indexOf("const $ ="),
    source.indexOf('void sendRuntimeMessage({ type: "CHECK_UPDATES", automatic: true })'),
  );
  const elements = new Map();
  const makeNode = (tag = "div") => {
    const attrs = new Map();
    const classes = new Set();
    const children = [];
    const node = {
      tagName: tag.toUpperCase(),
      hidden: false,
      textContent: "",
      title: "",
      value: "",
      dataset: {},
      style: {},
      children,
      classList: {
        toggle(cls, force) {
          if (force === undefined) {
            if (classes.has(cls)) classes.delete(cls);
            else classes.add(cls);
          } else if (force) classes.add(cls);
          else classes.delete(cls);
        },
        add: (cls) => classes.add(cls),
        remove: (cls) => classes.delete(cls),
        contains: (cls) => classes.has(cls),
      },
      setAttribute(k, v) { attrs.set(k, String(v)); },
      getAttribute(k) { return attrs.get(k) ?? null; },
      matches: () => false,
      append(...nodes) { children.push(...nodes); },
      before() {},
      replaceChildren(...nodes) { children.length = 0; children.push(...nodes); },
      querySelector(sel) {
        if (sel === "span") {
          if (!node._span) node._span = makeNode("span");
          return node._span;
        }
        return null;
      },
      get firstElementChild() {
        return node.querySelector("span");
      },
      querySelectorAll: () => [],
      addEventListener() {},
      focus() {},
      blur() {},
    };
    return node;
  };
  const getEl = (id) => {
    if (!elements.has(id)) elements.set(id, makeNode());
    return elements.get(id);
  };
  const windowListeners = new Map();
  const sentMessages = [];
  const toasts = [];
  const sandbox = {
    ...clipboard,
    Blob,
    createSolarIcon: () => makeNode("svg"),
    createSpaceGlyph: () => makeNode("svg"),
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
    console,
    setTimeout: () => 0,
    clearTimeout() {},
    requestAnimationFrame: (fn) => fn(),
    document: {
      getElementById: getEl,
      createElement: (tag) => makeNode(tag),
      querySelectorAll: () => [],
      addEventListener() {},
    },
    window: {
      addEventListener(type, fn) {
        if (!windowListeners.has(type)) windowListeners.set(type, []);
        windowListeners.get(type).push(fn);
      },
    },
    navigator: { onLine: true, clipboard: { async writeText() {}, async readText() { return ""; } } },
    chrome: {
      runtime: {
        sendMessage: (msg, cb) => {
          sentMessages.push(msg);
          cb?.({ ok: true });
        },
      },
    },
  };
  const run = (expr) => vm.runInNewContext(expr, sandbox);
  run(body);
  sandbox.__recordToast = (m) => toasts.push(m);
  run(`
    const __origToast = toast;
    toast = (m) => { __recordToast(m); __origToast(m); };
    sendRuntimeMessage = async (msg) => {
      chrome.runtime.sendMessage(msg);
      return { ok: true, dismissed: true, items: [] };
    };
    render = () => {};
    announce = () => {};
  `);
  return {
    sandbox,
    run,
    getEl,
    toasts,
    sentMessages,
    dispatchKey(opts) {
      const event = {
        key: opts.key ?? "",
        code: opts.code ?? "",
        ctrlKey: Boolean(opts.ctrlKey),
        metaKey: Boolean(opts.metaKey),
        altKey: Boolean(opts.altKey),
        shiftKey: Boolean(opts.shiftKey),
        target: opts.target ?? { matches: () => false },
        defaultPrevented: false,
        preventDefault() { this.defaultPrevented = true; },
      };
      for (const fn of windowListeners.get("keydown") || []) fn(event);
      return event;
    },
  };
}

describe("PRO-239 Browser Extension UX regressions", () => {
  test("the setup guide gives the connection path on current and older desktop builds", () => {
    const optionsHtml = read("options.html");
    assert.match(optionsHtml, /Settings → Devices and transfers/);
    assert.match(optionsHtml, /Settings → Verification codes → Browser extension/);
    assert.match(optionsHtml, /Connect browsers/);
    assert.doesNotMatch(optionsHtml, /Place it beside the desktop app or on your PATH/);
  });

  test("[#19 + reconnect + privacy] background PROBE_DESKTOP and popup get_active_otps carry Desktop Space flags while content scripts do not", async () => {
    const nativeCalls = [];
    const { send } = bootBackground((_host, msg) => {
      nativeCalls.push(msg.op);
      if (msg.op === "ping") {
        return {
          ok: true,
          data: {
            desktop_active: true,
            status: { spaces_enabled: false, work_safe: false },
          },
        };
      }
      if (msg.op === "active_otps") {
        return { ok: true, data: [] };
      }
      return { ok: false };
    });

    const probe = await send({ type: "PROBE_DESKTOP", force: true });
    assert.equal(probe.desktopActive, true);
    assert.equal(probe.desktopSpacesEnabled, false);
    assert.equal(probe.desktopWorkSafe, false);

    // Fresh get_active_otps and cached get_active_otps for the popup preserve Desktop's Spaces/Work Safe state.
    const freshOtps = await send({ type: "get_active_otps", force: true });
    assert.equal(freshOtps.desktopActive, true);
    assert.equal(freshOtps.desktopSpacesEnabled, false);
    assert.equal(freshOtps.desktopWorkSafe, false);

    const cachedOtps = await send({ type: "get_active_otps", force: false });
    assert.equal(cachedOtps.cached, true);
    assert.equal(cachedOtps.desktopActive, true);
    assert.equal(cachedOtps.desktopSpacesEnabled, false);
    assert.equal(cachedOtps.desktopWorkSafe, false);

    // Content scripts on web pages must NOT receive desktopSpacesEnabled or desktopWorkSafe.
    const pageReply = await send(
      { type: "get_active_otps" },
      { id: "test-extension", tab: { id: 1 }, url: "https://example.com/login" },
    );
    assert.equal("desktopSpacesEnabled" in pageReply, false);
    assert.equal("desktopWorkSafe" in pageReply, false);
    assert.ok(nativeCalls.includes("ping"));
    assert.ok(nativeCalls.includes("active_otps"));
  });

  test("[#8, #19, #21, Spaces-off save] popup keyboard shortcuts, desktop-clip copy, undo/dismiss wording, and Space saving behaviour", async () => {
    const h = bootPopupHarness();
    h.getEl("preferences").hidden = true;
    h.run("linked = false; spaceFilter = 'all'; renderSpaceBar();");

    // #8: Meta+Backquote must NOT change Space; Ctrl+Backquote flips Space.
    h.dispatchKey({ key: "`", code: "Backquote", metaKey: true });
    assert.equal(h.run("spaceFilter"), "all");
    h.dispatchKey({ key: "`", code: "Backquote", ctrlKey: true });
    assert.equal(h.run("spaceFilter"), "work");
    h.dispatchKey({ key: "`", code: "Backquote", ctrlKey: true });
    assert.equal(h.run("spaceFilter"), "personal");

    // #19: P key on a desktop clip explains managing in UniSync Desktop instead of calling TOGGLE_PIN.
    h.run(`
      visible = [{ id: "desk-1", fromDesktop: true, text: "hello" }];
      cursor = "desk-1";
    `);
    h.sentMessages.length = 0;
    h.toasts.length = 0;
    h.dispatchKey({ key: "p" });
    assert.equal(h.toasts.at(-1), "Manage desktop clips in UniSync Desktop");
    assert.equal(h.sentMessages.some((m) => m.type === "TOGGLE_PIN"), false);

    // #19: Desktop clip expanded detail note explains managing pin/Space/delete in UniSync Desktop.
    const collectText = (node) =>
      !node
        ? ""
        : typeof node === "string"
          ? node
          : [node.textContent || "", ...(node.children || []).map(collectText)].join("");
    const receipt = { state: "online", summary: "On desktop", shortLabel: "Desktop", devices: [] };
    h.sandbox.__receipt = receipt;
    const expandedSpacesOn = h.run(`
      linked = true;
      desktopSpacesEnabled = true;
      buildExpandedBody({ id: "desk-1", fromDesktop: true, kind: "text", text: "hello", copiedAt: Date.now(), space: "work" }, __receipt, Date.now());
    `);
    assert.match(collectText(expandedSpacesOn), /Manage pin, Space, and delete in UniSync Desktop/);
    const expandedSpacesOff = h.run(`
      linked = true;
      desktopSpacesEnabled = false;
      buildExpandedBody({ id: "desk-1", fromDesktop: true, kind: "text", text: "hello", copiedAt: Date.now(), space: "personal" }, __receipt, Date.now());
    `);
    assert.match(collectText(expandedSpacesOff), /Manage pin and delete in UniSync Desktop/);

    // #21: Undo bar says "Deleted · " (never "Clip removed").
    h.run(`
      localItems = [{ id: "l-1", text: "temp", removedUntil: Date.now() + 30000 }];
      all = localItems;
      updateUndo();
    `);
    const undoText = collectText(h.getEl("undo-bar").firstElementChild);
    assert.match(undoText, /^Deleted · \d+s$/);
    assert.doesNotMatch(undoText, /Clip removed/);

    // #21: Dismissing a verification code says "Marked as not a code" (never "not an OTP").
    h.toasts.length = 0;
    await h.run(`dismissOtp({ id: "otp-1", fromDesktop: false, otpInfo: { code: "123456" } })`);
    assert.equal(h.toasts.at(-1), "Marked as not a code");

    // Spaces off on Desktop: browser-side capture on a work site saves as Personal (never silently Work).
    h.run(`
      linked = true;
      desktopSpacesEnabled = false;
      desktopWorkSafe = false;
      spaceSettings = { defaultSpace: "auto", spaceFilter: "all", browserProfileHint: "Work Profile" };
      activeTabDomain = "linear.app";
    `);
    assert.equal(h.run("resolveBrowserSaveSpace()"), "personal");

    // Work Safe on Desktop: browser-side capture under Personal filter saves as Work.
    h.run(`
      linked = true;
      desktopSpacesEnabled = true;
      desktopWorkSafe = true;
      spaceFilter = "personal";
    `);
    assert.equal(h.run("resolveBrowserSaveSpace()"), "work");

    // Header status uses short non-truncating visible text with full wording in title/aria-label.
    h.run("linked = true; status();");
    assert.equal(h.getEl("status").textContent, "Desktop");
    assert.equal(h.getEl("status").title, "Desktop connected");
    assert.equal(h.getEl("status").getAttribute("aria-label"), "Desktop connected");
    h.run("linked = false; status();");
    assert.equal(h.getEl("status").textContent, "Browser");
    assert.equal(h.getEl("status").title, "This browser");
    assert.equal(h.getEl("status").getAttribute("aria-label"), "This browser");
  });

  test("[#21] options.js reports verification code settings load errors without OTP jargon", () => {
    const optionsJs = read("options.js");
    assert.match(optionsJs, /Could not load verification code settings\./);
    assert.doesNotMatch(optionsJs, /Could not load OTP settings/);
  });

  test("capture previews use Work Safe and leave desktop automatic routing to Desktop", () => {
    const explicit = { explicitSpace: "personal", inferredSpace: "personal" };
    assert.equal(clipboard.captureDisplaySpace({ ...explicit, linked: true, desktopWorkSafe: true }), "work");
    assert.equal(clipboard.captureDisplaySpace({ ...explicit, linked: true, desktopWorkSafe: false }), "personal");
    assert.equal(clipboard.captureDisplaySpace({ ...explicit, linked: true, desktopWorkSafe: null }), "auto");
    const inferredSpace = clipboard.inferBrowserSpace({ browserProfileHint: "Work Profile" });
    assert.equal(clipboard.captureDisplaySpace({ linked: true, desktopWorkSafe: false, inferredSpace }), "auto");
    assert.equal(clipboard.captureDisplaySpace({ linked: false, inferredSpace }), "work");
  });
});
