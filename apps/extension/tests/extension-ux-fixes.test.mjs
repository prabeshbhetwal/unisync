import { describe, test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { webcrypto } from "node:crypto";
import { fileURLToPath } from "node:url";
import { captureDisplaySpace, inferBrowserSpace } from "../clipboard.js";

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
  const send = (msg) =>
    new Promise((resolve) => {
      for (const fn of listeners) {
        fn(msg, { id: runtime.id, url: "chrome-extension://test-extension/popup.html" }, resolve);
      }
    });
  return { send, sessionStore };
}

describe("PRO-239 Browser Extension UX regressions", () => {
  test("the setup guide gives the connection path on current and older desktop builds", () => {
    const optionsHtml = read("options.html");
    assert.match(optionsHtml, /Settings → Devices and transfers/);
    assert.match(optionsHtml, /Settings → Verification codes → Browser extension/);
    assert.match(optionsHtml, /Connect browsers/);
    assert.doesNotMatch(optionsHtml, /Place it beside the desktop app or on your PATH/);
  });

  test("[#19 + reconnect] background PROBE_DESKTOP and get_active_otps both carry desktopSpacesEnabled and desktopWorkSafe", async () => {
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

    // Fresh get_active_otps and cached get_active_otps both preserve Desktop's Spaces/Work Safe state.
    const freshOtps = await send({ type: "get_active_otps", force: true });
    assert.equal(freshOtps.desktopActive, true);
    assert.equal(freshOtps.desktopSpacesEnabled, false);
    assert.equal(freshOtps.desktopWorkSafe, false);

    const cachedOtps = await send({ type: "get_active_otps", force: false });
    assert.equal(cachedOtps.cached, true);
    assert.equal(cachedOtps.desktopActive, true);
    assert.equal(cachedOtps.desktopSpacesEnabled, false);
    assert.equal(cachedOtps.desktopWorkSafe, false);

    assert.ok(nativeCalls.includes("ping"));
    assert.ok(nativeCalls.includes("active_otps"));
  });

  test("capture previews use Work Safe and leave desktop automatic routing to Desktop", () => {
    const explicit = { explicitSpace: "personal", inferredSpace: "personal" };
    assert.equal(captureDisplaySpace({ ...explicit, linked: true, desktopWorkSafe: true }), "work");
    assert.equal(captureDisplaySpace({ ...explicit, linked: true, desktopWorkSafe: false }), "personal");
    assert.equal(captureDisplaySpace({ ...explicit, linked: true, desktopWorkSafe: null }), "auto");
    const inferredSpace = inferBrowserSpace({ browserProfileHint: "Work Profile" });
    assert.equal(captureDisplaySpace({ linked: true, desktopWorkSafe: false, inferredSpace }), "auto");
    assert.equal(captureDisplaySpace({ linked: false, inferredSpace }), "work");
  });
});
