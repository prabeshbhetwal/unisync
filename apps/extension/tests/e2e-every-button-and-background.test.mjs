import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { webcrypto } from "node:crypto";
import { fileURLToPath } from "node:url";
import * as clipboard from "../clipboard.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const extDir = path.resolve(__dirname, "..");

/** Lightweight in-memory IndexedDB fake compatible with background.js vault encryption. */
function createFakeIndexedDB() {
  const databases = new Map();

  function makeRequest(exec) {
    const req = {
      result: undefined,
      error: null,
      onsuccess: null,
      onerror: null,
      onupgradeneeded: null,
    };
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
          req.result = dataMap.has(key) ? structuredClone(dataMap.get(key)) : undefined;
          req.onsuccess?.({ target: req });
        });
      },
      getAll() {
        return makeRequest((req) => {
          req.result = Array.from(dataMap.values()).map((v) =>
            // CryptoKey cannot be structuredClone-copied if passed through generic JSON; preserve CryptoKey refs
            v && typeof v === "object" && "type" in v && "algorithm" in v ? v : v,
          );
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
    open(name, _version) {
      const req = {
        result: null,
        error: null,
        onsuccess: null,
        onerror: null,
        onupgradeneeded: null,
      };
      queueMicrotask(() => {
        let entry = databases.get(name);
        const isNew = !entry;
        if (!entry) {
          entry = { stores: new Map() };
          databases.set(name, entry);
        }
        const db = {
          objectStoreNames: {
            contains: (storeName) => entry.stores.has(storeName),
          },
          createObjectStore(storeName, opts = {}) {
            const storeData = { map: new Map(), keyPath: opts.keyPath || null };
            entry.stores.set(storeName, storeData);
            return makeStore(storeData.map, storeData.keyPath);
          },
          transaction(storeNames, _mode) {
            const names = Array.isArray(storeNames) ? storeNames : [storeNames];
            const tx = {
              error: null,
              oncomplete: null,
              onabort: null,
              objectStore(storeName) {
                const s = entry.stores.get(storeName);
                return makeStore(s.map, s.keyPath);
              },
            };
            // Resolve tx.oncomplete after microtask queue drains pending store operations
            setTimeout(() => {
              tx.oncomplete?.({ target: tx });
            }, 0);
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

/** Create a complete mocked MV3 background.js runtime environment. */
function createBackgroundHarness({
  nativeHandler,
  sessionGetHook,
  sessionSetHook,
  sessionRemoveHook,
  initialLocal = {},
  initialSession = {},
  activeTabUrl = "https://github.com/settings/security",
} = {}) {
  const localStore = { ...initialLocal };
  const sessionStore = { ...initialSession };
  // Alarm mock supporting get() + tracking create() calls
  const alarms = new Map();
  let alarmCreateCount = 0;
  const nativeCalls = [];
  const storageChangedListeners = [];
  let messageListener = null;
  let onInstalledListener = null;
  let onStartupListener = null;
  let onAlarmListener = null;
  let fakeNow = Date.now();

  const FakeDate = class extends Date {
    constructor(...args) {
      if (args.length === 0) super(fakeNow);
      else super(...args);
    }
    static now() {
      return fakeNow;
    }
  };

  const mockChrome = {
    runtime: {
      id: "unisync-e2e-ext",
      lastError: null,
      getManifest: () => ({ version: "0.12.1" }),
      onMessage: {
        addListener(fn) {
          messageListener = fn;
        },
      },
      onInstalled: {
        addListener(fn) {
          onInstalledListener = fn;
        },
      },
      onStartup: {
        addListener(fn) {
          onStartupListener = fn;
        },
      },
      sendNativeMessage(host, msg, cb) {
        nativeCalls.push({ host, msg: { ...msg } });
        const runtime = this;
        new Promise((resolve) => resolve(nativeHandler ? nativeHandler(host, msg) : null)).then(
          (res) => cb(res),
          (error) => {
            // As the browser does: the reason is readable during the callback only.
            runtime.lastError = error;
            cb(undefined);
            delete runtime.lastError;
          },
        );
      },
    },
    alarms: {
      get(name, cb) {
        const val = alarms.get(name) || null;
        if (typeof cb === "function") cb(val);
        return Promise.resolve(val);
      },
      create(name, info) {
        alarmCreateCount += 1;
        alarms.set(name, { name, ...info });
      },
      onAlarm: {
        addListener(fn) {
          onAlarmListener = fn;
        },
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
          if (!keys) return { ...localStore };
          if (typeof keys === "string") return { [keys]: localStore[keys] };
          const out = {};
          for (const k of keys) out[k] = localStore[k];
          return out;
        },
        async set(obj) {
          const changes = {};
          for (const [k, v] of Object.entries(obj)) {
            changes[k] = { oldValue: localStore[k], newValue: v };
            localStore[k] = v;
          }
          for (const fn of storageChangedListeners) fn(changes, "local");
        },
        async remove(keys) {
          for (const k of Array.isArray(keys) ? keys : [keys]) delete localStore[k];
        },
      },
      session: {
        async get(keys) {
          const readNow = () => {
            if (typeof keys === "string") return { [keys]: sessionStore[keys] };
            const out = {};
            for (const k of keys || []) out[k] = sessionStore[k];
            return out;
          };
          if (typeof sessionGetHook === "function") {
            return sessionGetHook(keys, readNow);
          }
          return readNow();
        },
        async set(obj) {
          const writeNow = () => {
            Object.assign(sessionStore, obj);
          };
          if (typeof sessionSetHook === "function") {
            return sessionSetHook(obj, writeNow);
          }
          writeNow();
        },
        async remove(keys) {
          const removeNow = () => {
            for (const k of Array.isArray(keys) ? keys : [keys]) delete sessionStore[k];
          };
          if (typeof sessionRemoveHook === "function") {
            return sessionRemoveHook(keys, removeNow);
          }
          removeNow();
        },
      },
      onChanged: {
        addListener(fn) {
          storageChangedListeners.push(fn);
        },
      },
    },
  };

  const fakeIndexedDB = createFakeIndexedDB();
  const bgSource = fs.readFileSync(path.join(extDir, "background.js"), "utf8");
  const sandbox = {
    chrome: mockChrome,
    globalThis: {},
    indexedDB: fakeIndexedDB,
    crypto: webcrypto,
    console,
    URL,
    Date: FakeDate,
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
  vm.runInNewContext(fs.readFileSync(path.join(extDir, "psl.js"), "utf8"), sandbox);
  vm.runInNewContext(bgSource, sandbox, { filename: "background.js" });

  return {
    sandbox,
    alarms,
    getAlarmCreateCount: () => alarmCreateCount,
    nativeCalls,
    localStore,
    sessionStore,
    advanceTime(ms) {
      fakeNow += ms;
    },
    invokeFrom(sender, msg) {
      return new Promise((resolve) => {
        messageListener(msg, { id: "unisync-e2e-ext", ...sender }, resolve);
      });
    },
    invoke(msg) {
      return new Promise((resolve) => {
        const handled = messageListener(msg, { id: "unisync-e2e-ext" }, resolve);
        assert.equal(handled, true, `message ${msg.type} should return true for async response`);
      });
    },
    triggerInstalled() {
      onInstalledListener?.();
    },
    triggerStartup() {
      onStartupListener?.();
    },
    triggerAlarm(name) {
      onAlarmListener?.({ name });
    },
    async waitIdle(ms = 30) {
      await new Promise((r) => setTimeout(r, ms));
    },
    async waitFor(condition, description) {
      const deadline = Date.now() + 5000;
      while (!condition()) {
        assert.ok(Date.now() < deadline, `Timed out waiting for ${description}`);
        await this.waitIdle(1);
      }
    },
  };
}

test("desktop copy uses full UTF-8 text and refuses an unsupported host's preview", async () => {
  const text = "é".repeat(50_000);
  const preview = text.slice(0, 4096);
  let desktopReply = { ok: true, data: { text } };
  const harness = createBackgroundHarness({
    nativeHandler(_host, msg) {
      if (msg.op === "ping") return { ok: true, data: { desktop_active: true } };
      if (msg.op === "list") {
        return { ok: true, data: [
          { id: "large", type: "Text", preview, size_bytes: 100_000 },
          { id: "short", type: "Text", preview: "café", size_bytes: 5 },
        ] };
      }
      if (msg.op === "get_text") return desktopReply;
      throw Error(`Unexpected op: ${msg.op}`);
    },
  });
  const writes = [];
  const navigatorDescriptor = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: { clipboard: { writeText: async (value) => writes.push(value) } },
  });
  try {
    const { items: [large, short] } = await harness.invoke({ type: "NATIVE_LIST" });
    assert.equal(clipboard.getPrimaryQuickAction(large).label, "Copy full text");
    assert.equal(harness.nativeCalls.some(({ msg }) => msg.op === "get_text"), false);
    await clipboard.copyDesktopText(large, harness.invoke);
    assert.deepEqual(writes, [text]);
    assert.deepEqual(harness.nativeCalls.at(-1).msg, { op: "get_text", item_id: "large" });

    desktopReply = { ok: false, error: "unsupported native-host op 'get_text'" };
    await assert.rejects(clipboard.copyDesktopText(large, harness.invoke), /Copy this clip in UniSync Desktop/);
    assert.deepEqual(writes, [text]);
    const calls = harness.nativeCalls.length;
    await clipboard.copyDesktopText(short, harness.invoke);
    assert.deepEqual(writes, [text, "café"]);
    assert.equal(harness.nativeCalls.length, calls);

    const denied = await harness.invokeFrom({ url: "https://example.invalid" }, {
      type: "NATIVE_GET_TEXT", item_id: "large",
    });
    assert.equal(denied.ok, false);
    assert.equal(harness.nativeCalls.length, calls);
  } finally {
    if (navigatorDescriptor) Object.defineProperty(globalThis, "navigator", navigatorDescriptor);
    else delete globalThis.navigator;
  }
});

test("manifest.json declares alarms permission for MV3 service worker wake", () => {
  const manifest = JSON.parse(fs.readFileSync(path.join(extDir, "manifest.json"), "utf8"));
  assert.equal(manifest.manifest_version, 3);
  assert.ok(manifest.permissions.includes("alarms"));
  assert.ok(manifest.permissions.includes("nativeMessaging"));
  assert.ok(manifest.permissions.includes("storage"));
  assert.ok(manifest.permissions.includes("activeTab"));
});

test("desktop Spaces and Work Safe survive warm probes, popup reads and a worker restart", async () => {
  const host = createBackgroundHarness({
    nativeHandler: () => ({ ok: true, data: { desktop_active: true, status: { spaces_enabled: false, work_safe: false } } }),
  });
  const responses = [
    await host.invoke({ type: "PROBE_DESKTOP", force: true }),
    await host.invoke({ type: "GET_STATE" }),
    await host.invoke({ type: "PROBE_DESKTOP" }),
  ];
  const restarted = createBackgroundHarness({
    initialSession: host.sessionStore,
    nativeHandler: () => null,
  });
  responses.push(await restarted.invoke({ type: "PROBE_DESKTOP" }));
  for (const response of responses) {
    assert.equal(response.desktopActive, true);
    assert.equal(response.desktopSpacesEnabled, false);
    assert.equal(response.desktopWorkSafe, false);
  }
});

test("the worker reaches the desktop on demand and wakes only when something expires", async () => {
  let alive = true;
  const harness = createBackgroundHarness({
    nativeHandler(host, msg) {
      assert.equal(host, "org.unisync.host");
      if (!alive) return null;
      if (msg.op === "ping") return { ok: true, data: { desktop_active: true } };
      if (msg.op === "active_otps") return { ok: true, data: [] };
      return { ok: false };
    },
  });
  await harness.waitIdle(20);
  assert.equal(harness.getAlarmCreateCount(), 0, "no periodic alarm");
  harness.triggerStartup();
  await harness.waitIdle(40);
  assert.equal(harness.nativeCalls.length, 0, "startup maintenance starts no native process");

  const up = await harness.invoke({ type: "get_active_otps" });
  assert.equal(up.desktopActive, true);
  alive = false;
  harness.advanceTime(20_000);
  const down = await harness.invoke({ type: "get_active_otps", force: true });
  assert.equal(down.desktopActive, false);

  const saved = await harness.invoke({
    type: "capture_otp",
    raw_text: "Your verification code is: 824610",
    sender: "GitHub",
  });
  assert.ok(saved.data.id);
  assert.equal(harness.alarms.get("unisync-bg-sync").when, saved.data.expires_at_ms);
  assert.equal(harness.alarms.get("unisync-bg-sync").periodInMinutes, undefined);
});

test("in-flight get_active_otps cannot re-cache a burned desktop OTP after concurrent consume_otp completes", async () => {
  let releaseGetOtp;
  const otpGate = new Promise((resolve) => {
    releaseGetOtp = resolve;
  });
  let otps = [
    {
      id: "race-otp-1",
      preview_text: "424242",
      origin_device_name: "Phone",
      created_ms: Date.now(),
      expires_at_ms: Date.now() + 240_000,
      otp_info: { code: "424242", normalized_code: "424242", domain_hint: "github.com", service_name: "GitHub" },
    },
  ];
  const harness = createBackgroundHarness({
    async nativeHandler(host, msg) {
      if (host !== "org.unisync.host") return null;
      if (msg.op === "ping" || msg.type === "ping") return { ok: true, data: { desktop_active: true } };
      if (msg.op === "active_otps") {
        const snapshot = [...otps];
        await otpGate;
        return { ok: true, data: snapshot };
      }
      if (msg.op === "consume_otp") {
        otps = otps.filter((o) => o.id !== msg.item_id);
        return { ok: true, data: { consumed: true, burned: true } };
      }
      return { ok: false };
    },
  });

  await harness.invoke({ type: "PROBE_DESKTOP", force: true });
  // Start stale get_active_otps, burn concurrently, then let stale read finish
  const staleReadPromise = harness.invoke({ type: "get_active_otps", hostname: "github.com", force: true });
  await harness.waitIdle(10);
  await harness.invoke({ type: "consume_otp", item_id: "race-otp-1", burn: true });
  releaseGetOtp();
  const staleRes = await staleReadPromise;
  assert.equal(staleRes.items.length, 0, "invalidated in-flight fetch must not return burned OTP");

  // Next non-forced read MUST NOT return the burned OTP from cache!
  const freshRes = await harness.invoke({ type: "get_active_otps", hostname: "github.com" });
  assert.equal(freshRes.items.length, 0);
});

test("delayed storage.session.get resolving after consume_otp burn does not restore burned OTP into cache", async () => {
  let releaseSessionGet;
  const sessionGate = new Promise((resolve) => {
    releaseSessionGet = resolve;
  });
  let delayedOnce = false;
  const now = Date.now();
  const burnedOtp = {
    id: "sess-burned-1",
    preview_text: "731942",
    origin_device_name: "Pixel 9",
    created_ms: now - 1_000,
    updated_ms: now - 1_000,
    expires_at_ms: now + 240_000,
    fromDesktop: true,
    otp_info: {
      code: "731942",
      normalized_code: "731942",
      domain_hint: "github.com",
      service_name: "GitHub",
      channel: "sms",
      confidence: 96,
    },
  };
  let desktopOtps = [burnedOtp];

  const harness = createBackgroundHarness({
    initialSession: {
      unisync_active_otps_cache: {
        items: [burnedOtp],
        fetchedAt: now,
        desktopActive: true,
      },
    },
    async sessionGetHook(keys, readNow) {
      if (keys === "unisync_active_otps_cache" && !delayedOnce) {
        delayedOnce = true;
        // Snapshot pre-burn session payload before burn deletes it, then stall until burn completes
        const staleSnapshot = readNow();
        await sessionGate;
        return staleSnapshot;
      }
      return readNow();
    },
    nativeHandler(host, msg) {
      if (host !== "org.unisync.host") return null;
      if (msg.op === "ping" || msg.type === "ping") return { ok: true, data: { desktop_active: true } };
      if (msg.op === "active_otps") return { ok: true, data: [...desktopOtps] };
      if (msg.op === "consume_otp") {
        desktopOtps = desktopOtps.filter((o) => o.id !== msg.item_id);
        return { ok: true, data: { consumed: true, burned: true } };
      }
      return { ok: false };
    },
  });

  await harness.invoke({ type: "PROBE_DESKTOP", force: true });

  // Kick off non-forced get_active_otps; its storage.session.get stalls with the pre-burn cached OTP
  const pendingRead = harness.invoke({ type: "get_active_otps", hostname: "github.com" });
  await harness.waitIdle(15);

  // Burn the OTP while storage.session.get is still in flight
  const burnRes = await harness.invoke({ type: "consume_otp", item_id: "sess-burned-1", burn: true });
  assert.equal(burnRes.ok, true);
  assert.equal(burnRes.burned, true);

  // Now let the delayed pre-burn storage.session.get resolve
  releaseSessionGet();
  const pendingRes = await pendingRead;
  assert.equal(pendingRes.items.length, 0, "delayed session read must be discarded and return fresh post-burn state");

  // Subsequent non-forced read must NEVER observe the burned OTP restored into in-memory otpCache
  const afterRes = await harness.invoke({ type: "get_active_otps", hostname: "github.com" });
  assert.equal(afterRes.items.length, 0);
  const cachedSessionItems = harness.sessionStore.unisync_active_otps_cache?.items || [];
  assert.equal(cachedSessionItems.length, 0);
});

test("overlapping get_active_otps fetches never let an older snapshot overwrite or shadow a newer snapshot", async () => {
  const makeOtp = (id, code, tsOffset = 0) => ({
    id,
    preview_text: code,
    origin_device_name: "Pixel 9",
    created_ms: Date.now() + tsOffset,
    expires_at_ms: Date.now() + 240_000,
    otp_info: {
      code,
      normalized_code: code,
      domain_hint: "github.com",
      service_name: "GitHub",
    },
  });

  // Order A: older fetch starts first, newer fetch finishes first, older fetch finishes second
  {
    let releaseFirst;
    const firstGate = new Promise((resolve) => {
      releaseFirst = resolve;
    });
    let callNum = 0;
    const harness = createBackgroundHarness({
      async nativeHandler(host, msg) {
        if (host !== "org.unisync.host") return null;
        if (msg.op === "ping" || msg.type === "ping") return { ok: true, data: { desktop_active: true } };
        if (msg.op === "active_otps") {
          callNum += 1;
          if (callNum === 1) {
            await firstGate;
            return { ok: true, data: [makeOtp("otp-older", "111111")] };
          }
          return { ok: true, data: [makeOtp("otp-newer", "222222", 100)] };
        }
        return { ok: false };
      },
    });
    await harness.invoke({ type: "PROBE_DESKTOP", force: true });

    const pOlder = harness.invoke({ type: "get_active_otps", hostname: "github.com", force: true });
    await harness.waitIdle(10);
    const newerRes = await harness.invoke({ type: "get_active_otps", hostname: "github.com", force: true });
    assert.equal(newerRes.items[0].id, "otp-newer");

    releaseFirst();
    const olderRes = await pOlder;
    assert.equal(olderRes.items[0].id, "otp-newer", "stale older fetch should not shadow already-committed newer snapshot");

    const cachedRes = await harness.invoke({ type: "get_active_otps", hostname: "github.com" });
    assert.equal(cachedRes.cached, true);
    assert.equal(cachedRes.items[0].id, "otp-newer");
    assert.equal(harness.sessionStore.unisync_active_otps_cache.items[0].id, "otp-newer");
  }

  // Order B: older fetch starts first and finishes first, newer overlapping fetch finishes second
  {
    let releaseFirst;
    let releaseSecond;
    const firstGate = new Promise((resolve) => {
      releaseFirst = resolve;
    });
    const secondGate = new Promise((resolve) => {
      releaseSecond = resolve;
    });
    let callNum = 0;
    const harness = createBackgroundHarness({
      async nativeHandler(host, msg) {
        if (host !== "org.unisync.host") return null;
        if (msg.op === "ping" || msg.type === "ping") return { ok: true, data: { desktop_active: true } };
        if (msg.op === "active_otps") {
          callNum += 1;
          if (callNum === 1) {
            await firstGate;
            return { ok: true, data: [makeOtp("otp-older-b", "333333")] };
          }
          await secondGate;
          return { ok: true, data: [makeOtp("otp-newer-b", "444444", 100)] };
        }
        return { ok: false };
      },
    });
    await harness.invoke({ type: "PROBE_DESKTOP", force: true });

    const pOlder = harness.invoke({ type: "get_active_otps", hostname: "github.com", force: true });
    await harness.waitIdle(10);
    const pNewer = harness.invoke({ type: "get_active_otps", hostname: "github.com", force: true });
    await harness.waitIdle(10);

    // Older fetch finishes first, then newer fetch finishes second — cache MUST retain the newer snapshot!
    releaseFirst();
    const olderRes = await pOlder;
    assert.equal(olderRes.items[0].id, "otp-older-b");

    releaseSecond();
    const newerRes = await pNewer;
    assert.equal(newerRes.items[0].id, "otp-newer-b");

    const cachedRes = await harness.invoke({ type: "get_active_otps", hostname: "github.com" });
    assert.equal(cachedRes.cached, true);
    assert.equal(cachedRes.items[0].id, "otp-newer-b");
    assert.equal(harness.sessionStore.unisync_active_otps_cache.items[0].id, "otp-newer-b");
  }
});

test("delayed storage.session.get cannot clobber otpCache committed by an already-in-flight live fetch", async () => {
  let releaseNative;
  let releaseSessionGet;
  const nativeGate = new Promise((resolve) => {
    releaseNative = resolve;
  });
  const sessionGetGate = new Promise((resolve) => {
    releaseSessionGet = resolve;
  });
  const now = Date.now();
  const staleOtp = {
    id: "stale-1",
    preview_text: "101010",
    origin_device_name: "Pixel 9",
    created_ms: now - 2_000,
    updated_ms: now - 2_000,
    expires_at_ms: now + 240_000,
    fromDesktop: true,
    otp_info: {
      code: "101010",
      normalized_code: "101010",
      domain_hint: "github.com",
      service_name: "GitHub",
      channel: "sms",
      confidence: 95,
    },
  };
  const freshOtp = {
    id: "fresh-2",
    preview_text: "202020",
    origin_device_name: "Pixel 9",
    created_ms: now,
    updated_ms: now,
    expires_at_ms: now + 240_000,
    fromDesktop: true,
    otp_info: {
      code: "202020",
      normalized_code: "202020",
      domain_hint: "github.com",
      service_name: "GitHub",
      channel: "sms",
      confidence: 97,
    },
  };
  let delayedGetOnce = false;

  const harness = createBackgroundHarness({
    initialSession: {
      unisync_active_otps_cache: {
        items: [staleOtp],
        fetchedAt: now,
        desktopActive: true,
      },
    },
    async sessionGetHook(keys, readNow) {
      if (keys === "unisync_active_otps_cache" && !delayedGetOnce) {
        delayedGetOnce = true;
        const staleSnapshot = readNow();
        await sessionGetGate;
        return staleSnapshot;
      }
      return readNow();
    },
    async nativeHandler(host, msg) {
      if (host !== "org.unisync.host") return null;
      if (msg.op === "ping" || msg.type === "ping") return { ok: true, data: { desktop_active: true } };
      if (msg.op === "active_otps") {
        await nativeGate;
        return { ok: true, data: [freshOtp] };
      }
      return { ok: false };
    },
  });

  await harness.invoke({ type: "PROBE_DESKTOP", force: true });

  // Caller A starts a forced live fetch first (increments otpFetchSeq to 1) and waits on nativeGate
  const callerAPromise = harness.invoke({ type: "get_active_otps", hostname: "github.com", force: true });
  await harness.waitIdle(15);

  // Caller B starts non-forced get_active_otps while Caller A is in flight (sees same otpFetchSeq = 1)
  // and stalls on storage.session.get holding [stale-1]
  const callerBPromise = harness.invoke({ type: "get_active_otps", hostname: "github.com", force: false });
  await harness.waitIdle(15);

  // Caller A finishes first and commits [fresh-2] to otpCache & storage.session
  releaseNative();
  const callerARes = await callerAPromise;
  assert.deepEqual(Array.from(callerARes.items, (i) => i.id), ["fresh-2"]);

  // Now Caller B's stale storage.session.get resolves — it MUST NOT clobber otpCache with [stale-1]
  releaseSessionGet();
  const callerBRes = await callerBPromise;
  assert.deepEqual(Array.from(callerBRes.items, (i) => i.id), ["fresh-2"]);

  // Subsequent non-forced read MUST still see [fresh-2], never [stale-1]
  const followupRes = await harness.invoke({ type: "get_active_otps", hostname: "github.com" });
  assert.equal(followupRes.cached, true);
  assert.deepEqual(Array.from(followupRes.items, (i) => i.id), ["fresh-2"]);
});

test("delayed storage.session.set racing with consume_otp invalidation never leaves burned OTP readable in storage.session", async () => {
  let releaseSet1;
  let releaseSet2;
  const setGate1 = new Promise((resolve) => {
    releaseSet1 = resolve;
  });
  const setGate2 = new Promise((resolve) => {
    releaseSet2 = resolve;
  });
  let setCallNum = 0;
  const now = Date.now();
  const burnedOtp = {
    id: "burned-set-race-1",
    preview_text: "909090",
    origin_device_name: "Pixel 9",
    created_ms: now,
    updated_ms: now,
    expires_at_ms: now + 240_000,
    fromDesktop: true,
    otp_info: {
      code: "909090",
      normalized_code: "909090",
      domain_hint: "github.com",
      service_name: "GitHub",
      channel: "sms",
      confidence: 96,
    },
  };
  let desktopOtps = [burnedOtp];

  const harness = createBackgroundHarness({
    async sessionSetHook(obj, writeNow) {
      if ("unisync_active_otps_cache" in obj) {
        setCallNum += 1;
        if (setCallNum === 1) {
          // Stall Fetch #1's storage.session.set([burned-1]) until after burn + Fetch #2 queue up
          await setGate1;
          writeNow();
          return;
        }
        if (setCallNum === 2) {
          // Stall Fetch #2's storage.session.set([]) behind invalidateOtpCache()'s removes
          await setGate2;
          writeNow();
          return;
        }
      }
      writeNow();
    },
    nativeHandler(host, msg) {
      if (host !== "org.unisync.host") return null;
      if (msg.op === "ping" || msg.type === "ping") return { ok: true, data: { desktop_active: true } };
      if (msg.op === "active_otps") return { ok: true, data: [...desktopOtps] };
      if (msg.op === "consume_otp") {
        desktopOtps = desktopOtps.filter((o) => o.id !== msg.item_id);
        return { ok: true, data: { consumed: true, burned: true } };
      }
      return { ok: false };
    },
  });

  await harness.invoke({ type: "PROBE_DESKTOP", force: true });

  // Fetch #1 fetches [burned-set-race-1] and stalls inside storage.session.set
  const fetch1Promise = harness.invoke({ type: "get_active_otps", hostname: "github.com", force: true });
  await harness.waitFor(() => setCallNum === 1, "the pre-burn write to start");

  // Burn the OTP while Fetch #1's set is still stalled -> queues invalidateOtpCache removes behind setGate1
  const burnRes = await harness.invoke({ type: "consume_otp", item_id: "burned-set-race-1", burn: true });
  assert.equal(burnRes.ok, true);
  assert.equal(burnRes.burned, true);

  // Concurrent non-forced reader starts while otpSessionPending > 0 (waits for queue drain)
  const concurrentReaderPromise = harness.invoke({ type: "get_active_otps", hostname: "github.com", force: false });

  // Fetch #2 (forced) finishes native with [], updates in-memory otpCache = [], and queues delayed set([]) behind removes
  const fetch2Promise = harness.invoke({ type: "get_active_otps", hostname: "github.com", force: true });
  await harness.waitFor(
    () => vm.runInNewContext("otpCache.fetchSeq === 2 && otpCache.items?.length === 0", harness.sandbox),
    "the post-burn snapshot to queue behind the first write",
  );

  // Release Fetch #1's stale set([burned-1]): queued removes MUST execute (never skip!) and wipe [burned-1] from storage.session
  releaseSet1();
  await harness.waitFor(() => setCallNum === 2, "the post-burn write to reach its gate");
  assert.equal(
    harness.sessionStore.unisync_active_otps_cache,
    undefined,
    "queued invalidateOtpCache remove must wipe delayed stale set([burned-1]) before set([]) runs",
  );

  // Release Fetch #2's set([]) and verify every caller & cache sees empty post-burn state
  releaseSet2();
  const [fetch1Res, fetch2Res, readerRes] = await Promise.all([
    fetch1Promise,
    fetch2Promise,
    concurrentReaderPromise,
  ]);
  assert.equal(fetch1Res.items.length, 0);
  assert.equal(fetch2Res.items.length, 0);
  assert.equal(readerRes.items.length, 0);

  const afterRes = await harness.invoke({ type: "get_active_otps", hostname: "github.com" });
  assert.equal(afterRes.items.length, 0);
  assert.deepEqual(Array.from(harness.sessionStore.unisync_active_otps_cache?.items || []), []);
});

test("consume_otp and dismiss_otp surface desktop failures honestly", async () => {
  // A desktop that does not carry out the operation must not be reported as done
  for (const reply of [
    null,
    { ok: false, error: "desktop daemon disconnected" },
    { ok: true, data: { consumed: false, burned: false, dismissed: false } },
  ]) {
    const harness = createBackgroundHarness({
      nativeHandler(_host, msg) {
        if (msg.op === "ping") return { ok: true, data: { desktop_active: true } };
        return reply;
      },
    });
    await harness.invoke({ type: "PROBE_DESKTOP", force: true });
    const burn = await harness.invoke({ type: "consume_otp", item_id: "desk-only", burn: true });
    assert.equal(burn.ok, false);
    assert.equal(burn.burned, false);
    const dismiss = await harness.invoke({ type: "dismiss_otp", item_id: "desk-only" });
    assert.equal(dismiss.ok, false);
    assert.equal(dismiss.dismissed, false);
  }

  // Case 4: Local-only OTPs still burn and dismiss cleanly with ok:true when no desktop host is available
  {
    const harness = createBackgroundHarness({
      nativeHandler() {
        return null;
      },
    });
    const cap1 = await harness.invoke({
      type: "capture_otp",
      raw_text: "Your verification code is: 824610",
      sender: "GitHub",
    });
    const cap2 = await harness.invoke({
      type: "capture_otp",
      raw_text: "Your login code is #519204",
      sender: "Stripe",
    });
    assert.ok(cap1.data?.id);
    assert.ok(cap2.data?.id);

    const localBurn = await harness.invoke({ type: "consume_otp", item_id: cap1.data.id, burn: true });
    assert.equal(localBurn.ok, true);
    assert.equal(localBurn.consumed, true);
    assert.equal(localBurn.burned, true);
    assert.equal(localBurn.desktop, null);

    const localDismiss = await harness.invoke({ type: "dismiss_otp", item_id: cap2.data.id });
    assert.equal(localDismiss.ok, true);
    assert.equal(localDismiss.dismissed, true);
    assert.equal(localDismiss.desktop, null);

    const remaining = await harness.invoke({ type: "get_active_otps", force: true });
    assert.equal(remaining.items.length, 0);
  }
});

test("encrypted IndexedDB vault handles heavy incoming bursts without dropping OTPs and purges expired items on BACKGROUND_SYNC", async () => {
  const harness = createBackgroundHarness({
    nativeHandler() {
      return null; // Local-only vault mode
    },
  });

  // Burst of 20 clips + 10 WebOTP/verification codes concurrently
  const burstPromises = [];
  for (let i = 0; i < 20; i++) {
    burstPromises.push(
      harness.invoke({
        type: "SAVE_CLIP",
        item: {
          kind: "text",
          text: `Burst clip #${i}`,
          space: i % 2 === 0 ? "work" : "personal",
        },
      }),
    );
  }
  for (let i = 0; i < 10; i++) {
    const code = String(100000 + i);
    burstPromises.push(
      harness.invoke({
        type: "capture_otp",
        raw_text: `Your login code is #${code} @svc${i}.example.com #${code}`,
        sender: "Example",
        channel: "sms",
      }),
    );
  }
  const results = await Promise.all(burstPromises);
  assert.ok(results.every((r) => r.ok === true));

  // Verify encrypted IndexedDB vault persisted all 30 items intact with zero loss
  const state = await harness.invoke({ type: "GET_STATE" });
  assert.equal(state.ok, true);
  assert.equal(state.items.length, 30);

  // Verify get_active_otps returns all 10 OTPs and WebOTP domain hints extracted accurately
  const otps = await harness.invoke({ type: "get_active_otps", hostname: "svc7.example.com", force: true });
  assert.equal(otps.ok, true);
  assert.equal(otps.items.length, 10);
  assert.equal(otps.items[0].otp_info.normalized_code, "100007");
  assert.equal(otps.items[0].otp_info.domain_hint, "svc7.example.com");

  // Save a clip and mark it deleted, then advance past expiry (OTP TTL = 300s, undo = 60s)
  const pinTarget = state.items.find((i) => !i.otpInfo);
  await harness.invoke({ type: "TOGGLE_PIN", id: pinTarget.id });
  const delTarget = state.items.find((i) => !i.otpInfo && i.id !== pinTarget.id);
  await harness.invoke({ type: "DELETE_ITEM", id: delTarget.id });

  // Advance 305s so all 10 OTPs and the removed item expire
  harness.advanceTime(305_000);
  const bgSync = await harness.invoke({ type: "BACKGROUND_SYNC", force: true });
  assert.equal(bgSync.ok, true);
  assert.equal(bgSync.purged, true);

  const afterPurge = await harness.invoke({ type: "GET_STATE" });
  assert.equal(afterPurge.items.length, 19); // 20 non-OTP clips minus 1 purged deleted clip
  assert.equal(afterPurge.items[0].id, pinTarget.id);
  assert.equal(afterPurge.items[0].pinned, true);

  // Authentic prefixCtx false-positive rejections (no calendar year crutch — candidates actually hit prefixCtx guard)
  for (const falsePosText of [
    "verification code note: order: 998877",
    "verification code note: order #998877",
    "verification code note: total $123456",
    "Your verification code note: order: 998877",
    "Your verification code note: order #998877",
    "Your verification code note: order: #998877",
    "Your verification code note: total $123456",
    "Your verification code note: total €123456",
    "Your verification code note: invoice: 445566",
    "Your verification code note: receipt #445566",
    "Your verification code note: ref: 778899",
    "Your verification code note: call +123456",
  ]) {
    const falsePos = await harness.invoke({
      type: "capture_otp",
      raw_text: falsePosText,
      sender: "Shop",
    });
    assert.equal(falsePos.ok, true);
    assert.equal(falsePos.data, null, `expected prefixCtx guard to reject: ${falsePosText}`);
  }

  // Authentic positive controls must still extract real OTPs accurately
  const positiveCases = [
    { raw: "Your verification code is: 998877", expected: "998877" },
    { raw: "OTP: 482910", expected: "482910" },
    { raw: "Your login code is #100001", expected: "100001" },
    { raw: "G-123456", expected: "123456" },
    { raw: "123-456", expected: "123456" },
    { raw: "@domain.com #123456", expected: "123456", expectedDomain: "domain.com" },
    { raw: "Your verification code note: order: 998877, code: 654321", expected: "654321" },
  ];
  for (const tc of positiveCases) {
    const pos = await harness.invoke({
      type: "capture_otp",
      raw_text: tc.raw,
      sender: "Auth",
    });
    assert.equal(pos.ok, true);
    assert.ok(pos.data?.otp_info, `expected OTP extraction for: ${tc.raw}`);
    assert.equal(pos.data.otp_info.normalizedCode, tc.expected, `wrong code for: ${tc.raw}`);
    if (tc.expectedDomain) {
      assert.equal(pos.data.otp_info.domainHint, tc.expectedDomain);
    }
  }
});

test("every button/control ID in popup.html and options.html is wired to a handler in JS", () => {
  const popupHtml = fs.readFileSync(path.join(extDir, "popup.html"), "utf8");
  const popupJs = fs.readFileSync(path.join(extDir, "popup.js"), "utf8");
  const appearanceJs = fs.readFileSync(path.join(extDir, "appearance.js"), "utf8");
  const optionsHtml = fs.readFileSync(path.join(extDir, "options.html"), "utf8");
  const optionsJs = fs.readFileSync(path.join(extDir, "options.js"), "utf8");

  const popupButtons = [
    "capture",
    "appearance",
    "close-appearance",
    "open-options",
    "space-all",
    "space-personal",
    "space-work",
    "dismiss-update",
    "reset-vault",
    "undo",
    "connect-desktop",
    "more-filters",
    "pinned-filter",
    "choose-file",
    "import-file",
    "search",
    "theme",
    "accents",
  ];
  for (const id of popupButtons) {
    assert.ok(popupHtml.includes(`id="${id}"`), `popup.html missing #${id}`);
    const wired =
      popupJs.includes(`"${id}"`) ||
      appearanceJs.includes(`"${id}"`) ||
      (id.startsWith("space-") && popupJs.includes("#space-bar [data-space]"));
    assert.ok(wired, `popup button/control #${id} has no handler reference`);
  }

  const optionsControls = [
    "space-profile-form",
    "space-profile-hint",
    "space-profile-save",
    "space-default",
    "otp-enabled",
    "otp-burn",
    "otp-mask",
    "mute-domain-form",
    "mute-domain-input",
    "mute-domain-add",
    "muted-domains-list",
    "theme",
    "accents",
    "test",
    "check-updates",
    "clear-clips",
    "clear-dialog",
    "bridge",
    "count",
    "options-status",
  ];
  for (const id of optionsControls) {
    assert.ok(optionsHtml.includes(`id="${id}"`), `options.html missing #${id}`);
    const wired = optionsJs.includes(`"${id}"`) || appearanceJs.includes(`"${id}"`);
    assert.ok(wired || id === "space-profile-save" || id === "mute-domain-add", `options control #${id} has no handler reference`);
  }

  // Verify popup.js explicitly respects Copy only (forceBurn=false) vs Copy and delete (forceBurn=true)
  assert.match(popupJs, /typeof forceBurn === "boolean" \? forceBurn : Boolean\(otpSettings\.burnAfterPaste\)/);
  assert.match(popupJs, /"Copy and delete", \(\) => copy\(item, false, true\)/);
  assert.match(popupJs, /"Copy only", \(\) => copy\(item, false, false\)/);

  // Verify options.js wraps unmute_otp_domain in try/catch AND checks res?.ok === false
  assert.match(optionsJs, /try \{\s*const res = await sendRuntimeMessage\(\{ type: "unmute_otp_domain", domain \}\);/);
  assert.match(optionsJs, /if \(res\?\.ok === false\)/);
});

test("content-otp.js supports Reveal/Hide toggle, Paste click, Close button, and cleans up detached shadow hosts", async (t) => {
  const source = fs.readFileSync(path.join(extDir, "content-otp.js"), "utf8");
  const prevTestFlag = globalThis.__UNISYNC_OTP_TEST_MODE__;
  const prevApi = globalThis.__UNISYNC_OTP_AUTOFILL__;
  globalThis.__UNISYNC_OTP_TEST_MODE__ = true;
  let api;
  try {
    vm.runInThisContext(source, { filename: "content-otp.js" });
    api = globalThis.__UNISYNC_OTP_AUTOFILL__;
  } finally {
    if (prevTestFlag === undefined) delete globalThis.__UNISYNC_OTP_TEST_MODE__;
    else globalThis.__UNISYNC_OTP_TEST_MODE__ = prevTestFlag;
    if (prevApi === undefined) delete globalThis.__UNISYNC_OTP_AUTOFILL__;
    else globalThis.__UNISYNC_OTP_AUTOFILL__ = prevApi;
  }

  // Lightweight node harness
  class El {
    constructor(tag, attrs = {}) {
      this.tagName = tag.toUpperCase();
      this.attrs = new Map(Object.entries(attrs));
      this.children = [];
      this.parentNode = null;
      this.parentElement = null;
      this.style = {};
      this.listeners = new Map();
      this._text = "";
      this.value = "";
      this.classList = {
        add() {},
        remove() {},
        toggle() {},
        contains: () => false,
      };
    }
    setAttribute(k, v) {
      this.attrs.set(k.toLowerCase(), String(v));
    }
    getAttribute(k) {
      return this.attrs.get(k.toLowerCase()) ?? null;
    }
    removeAttribute(k) {
      this.attrs.delete(k.toLowerCase());
    }
    get textContent() {
      return this._text || this.children.map((c) => c.textContent).join(" ");
    }
    set textContent(v) {
      this._text = String(v ?? "");
      if (v === "") this.children = [];
    }
    append(...nodes) {
      for (const n of nodes) this.appendChild(n);
    }
    appendChild(n) {
      n.parentNode = this;
      n.parentElement = this;
      this.children.push(n);
      return n;
    }
    removeChild(n) {
      this.children = this.children.filter((c) => c !== n);
      n.parentNode = null;
      n.parentElement = null;
      return n;
    }
    attachShadow() {
      this.shadowRoot = new El("#shadow");
      return this.shadowRoot;
    }
    addEventListener(type, fn) {
      if (!this.listeners.has(type)) this.listeners.set(type, []);
      this.listeners.get(type).push(fn);
    }
    removeEventListener() {}
    dispatchEvent(evt) {
      for (const fn of this.listeners.get(evt.type) || []) fn(evt);
    }
    focus() {}
    getBoundingClientRect() {
      return { left: 20, top: 40, right: 220, bottom: 80, width: 200, height: 40 };
    }
    querySelectorAll(sel) {
      const out = [];
      const walk = (n) => {
        for (const c of n.children || []) {
          if (c.tagName === sel.toUpperCase() || (sel.startsWith(".") && c.className === sel.slice(1))) {
            out.push(c);
          }
          walk(c);
        }
      };
      walk(this);
      return out;
    }
    querySelector(sel) {
      return this.querySelectorAll(sel)[0] || null;
    }
    contains(other) {
      let cur = other;
      while (cur) {
        if (cur === this) return true;
        cur = cur.parentNode;
      }
      return false;
    }
    closest() {
      return null;
    }
  }

  const root = new El("html");
  const body = new El("body");
  root.appendChild(body);
  const input = new El("input", { type: "text", autocomplete: "one-time-code" });
  body.appendChild(input);

  const doc = {
    contentType: "text/html",
    documentElement: root,
    body,
    activeElement: input,
    createElement: (tag) => new El(tag),
    createElementNS: (_ns, tag) => new El(tag),
    addEventListener() {},
    removeEventListener() {},
    querySelector: (sel) => root.querySelector(sel),
    querySelectorAll: (sel) => root.querySelectorAll(sel),
  };
  const win = {
    location: { hostname: "stripe.com" },
    innerWidth: 1024,
    innerHeight: 768,
    addEventListener() {},
    removeEventListener() {},
  };

  let consumed = [];
  const chip = api.createChipController(doc, win, {
    async consumeOtp(id, burn) {
      consumed.push({ id, burn });
    },
    async dismissOtp() {},
    async muteCurrentSite() {},
  });

  t.after(() => chip.hide());
  const target = api.detectOtpTarget(input);
  chip.render(
    target,
    {
      id: "otp-stripe-1",
      expires_at_ms: Date.now() + 120_000,
      otp_info: { code: "654321", normalized_code: "654321", service_name: "Stripe", domain_hint: "stripe.com" },
    },
    { enabled: true, burnAfterPaste: false, maskByDefault: true, mutedDomains: [] },
  );

  const buttons = chip.getShadowRoot().querySelectorAll("button");
  const revealBtn = buttons.find((b) => b.textContent === "Show");
  assert.ok(revealBtn, "expected Reveal button when maskByDefault is true");
  assert.ok(chip.getShadowRoot().textContent.includes("••• •••"));

  // Toggle Reveal -> Hide -> Reveal
  revealBtn.dispatchEvent({ type: "click" });
  assert.equal(revealBtn.textContent, "Hide");
  assert.ok(chip.getShadowRoot().textContent.includes("654 321"));
  const pasteLabel = () => buttons.find((b) => b.className === "paste-btn").getAttribute("aria-label");
  assert.equal(pasteLabel(), "Paste code 654 321");
  revealBtn.dispatchEvent({ type: "click" });
  assert.equal(revealBtn.textContent, "Show");
  assert.equal(pasteLabel(), "Paste code");
  assert.ok(chip.getShadowRoot().textContent.includes("••• •••"));

  // Click Paste button -> fills input & calls consumeOtp
  const pasteBtn = buttons.find((b) => b.className === "paste-btn");
  assert.ok(pasteBtn);
  pasteBtn.dispatchEvent({ type: "click", isTrusted: false });
  assert.equal(input.value, "");
  assert.equal(chip.isVisible(), true);
  pasteBtn.dispatchEvent({ type: "click", isTrusted: true });
  await Promise.resolve();
  assert.equal(input.value, "654321");
  assert.equal(chip.isVisible(), false);
  assert.deepEqual(consumed, [{ id: "otp-stripe-1", burn: false }]);

  // Re-render and click Close button
  chip.render(
    target,
    {
      id: "otp-stripe-2",
      expires_at_ms: Date.now() + 120_000,
      otp_info: { code: "112233", normalized_code: "112233", service_name: "Stripe", domain_hint: "stripe.com" },
    },
    { enabled: true, burnAfterPaste: false, maskByDefault: false, mutedDomains: [] },
  );
  assert.equal(chip.isVisible(), true);
  const closeBtn = chip.getShadowRoot().querySelectorAll("button").find((b) => b.getAttribute("aria-label") === "Close UniSync auto-fill");
  assert.ok(closeBtn);
  closeBtn.dispatchEvent({ type: "click" });
  assert.equal(chip.isVisible(), false);

  // Re-render and simulate external SPA DOM removal of host node -> next render() MUST re-attach cleanly without crashing!
  chip.render(
    target,
    {
      id: "otp-stripe-3",
      expires_at_ms: Date.now() + 120_000,
      otp_info: { code: "445566", normalized_code: "445566", service_name: "Stripe", domain_hint: "stripe.com" },
    },
    { enabled: true, burnAfterPaste: false, maskByDefault: false, mutedDomains: [] },
  );
  const hostEl = chip.getHostElement();
  assert.ok(hostEl);
  root.removeChild(hostEl);
  assert.equal(chip.isVisible(), false);

  // Re-rendering after external detachment must recreate/re-attach the host and stay visible
  chip.render(
    target,
    {
      id: "otp-stripe-4",
      expires_at_ms: Date.now() + 120_000,
      otp_info: { code: "778899", normalized_code: "778899", service_name: "Stripe", domain_hint: "stripe.com" },
    },
    { enabled: true, burnAfterPaste: false, maskByDefault: false, mutedDomains: [] },
  );
  assert.equal(chip.isVisible(), true);
  assert.ok(chip.getShadowRoot().textContent.includes("778 899"));

  // Rendering an already-expired OTP must return cleanly without throwing or leaving chip visible
  chip.render(
    target,
    {
      id: "otp-stripe-expired",
      expires_at_ms: Date.now() - 10_000,
      otp_info: { code: "000111", normalized_code: "000111", service_name: "Stripe", domain_hint: "stripe.com" },
    },
    { enabled: true, burnAfterPaste: false, maskByDefault: false, mutedDomains: [] },
  );
  assert.equal(chip.isVisible(), false);
  chip.hide();
});

test("a stale session snapshot cannot survive a failed removal and a worker restart", async () => {
  for (const type of ["consume_otp", "dismiss_otp"]) {
    const item = { id: "desktop", otp_info: { code: "123456" } };
    let items = [item];
    const nativeHandler = (_host, msg) => {
      if (msg.op === "active_otps") return { ok: true, data: items };
      if (msg.op === type) {
        items = [];
        return { ok: true, data: { consumed: true, burned: true, dismissed: true } };
      }
      return { ok: true, data: { desktop_active: true } };
    };
    const first = createBackgroundHarness({
      nativeHandler,
      sessionRemoveHook() { throw Error("session storage unavailable"); },
    });
    await first.invoke({ type: "get_active_otps", force: true });
    // Simulate a restore from the last persisted snapshot even if the
    // invalidation fallback succeeds before this worker goes away.
    const stale = structuredClone(first.sessionStore);
    const result = await first.invoke({ type, item_id: item.id, burn: true, fromDesktop: true });
    assert.equal(result.ok, true);
    assert.equal(first.sessionStore.unisync_active_otps_cache, null);
    const restarted = createBackgroundHarness({ initialSession: stale, nativeHandler });
    const next = await restarted.invoke({ type: "get_active_otps" });
    assert.equal(next.items.length, 0, type);
    assert.equal(next.cached, false);
  }
});

test("failed storage.session.remove and delayed session writes cannot restore obsolete OTPs", async () => {
  const now = Date.now();
  const otpOld = {
    id: "otp-stale-rem-1",
    preview_text: "717171",
    origin_device_name: "Pixel 9",
    created_ms: now,
    updated_ms: now,
    expires_at_ms: now + 240_000,
    fromDesktop: true,
    otp_info: {
      code: "717171",
      normalized_code: "717171",
      domain_hint: "github.com",
      service_name: "GitHub",
      channel: "sms",
      confidence: 95,
    },
  };
  const otpNew = {
    ...otpOld,
    id: "otp-newer-2",
    preview_text: "828282",
    otp_info: { ...otpOld.otp_info, code: "828282", normalized_code: "828282" },
  };

  // Case 1: storage.session.remove throws during consume_otp -> stale session entry MUST be rejected on next non-forced read
  {
    let desktopOtps = [otpOld];
    const harness = createBackgroundHarness({
      sessionSetHook(obj, writeNow) {
        if (obj.unisync_active_otps_cache === null) throw Error("session write failure");
        writeNow();
      },
      sessionRemoveHook(keys, removeNow) {
        if (keys === "unisync_active_otps_cache") {
          return Promise.reject(new Error("session remove quota failure"));
        }
        removeNow();
      },
      nativeHandler(host, msg) {
        if (host !== "org.unisync.host") return null;
        if (msg.op === "ping" || msg.type === "ping") return { ok: true, data: { desktop_active: true } };
        if (msg.op === "active_otps") return { ok: true, data: [...desktopOtps] };
        if (msg.op === "consume_otp") {
          desktopOtps = desktopOtps.filter((o) => o.id !== msg.item_id);
          return { ok: true, data: { consumed: true, burned: true } };
        }
        return { ok: false };
      },
    });
    await harness.invoke({ type: "PROBE_DESKTOP", force: true });
    const initial = await harness.invoke({ type: "get_active_otps", hostname: "github.com", force: true });
    assert.equal(initial.items.length, 1);
    assert.ok(harness.sessionStore.unisync_active_otps_cache, "session cache populated");

    const burned = await harness.invoke({ type: "consume_otp", item_id: "otp-stale-rem-1", burn: true });
    assert.equal(burned.ok, true);
    assert.equal(burned.burned, true);
    // Both invalidation writes failed, so the stale entry is still present.
    assert.equal(harness.sessionStore.unisync_active_otps_cache.items.length, 1);

    const after = await harness.invoke({ type: "get_active_otps", hostname: "github.com", force: false });
    assert.equal(after.items.length, 0, "stale session cache after failed remove must NOT restore burned OTP");
  }

  // Case 2: Fetch #1 stalls during storage.session.set while Fetch #2 commits newer snapshot in same generation
  {
    let releaseSet1;
    const setGate1 = new Promise((resolve) => {
      releaseSet1 = resolve;
    });
    let setCalls = 0;
    let activeCalls = 0;
    let signalFirstSet;
    const firstSetStarted = new Promise(resolve => { signalFirstSet = resolve; });
    const harness = createBackgroundHarness({
      async sessionSetHook(obj, writeNow) {
        if ("unisync_active_otps_cache" in obj) {
          setCalls += 1;
          if (setCalls === 1) {
            signalFirstSet();
            await setGate1;
          }
        }
        writeNow();
      },
      nativeHandler(host, msg) {
        if (host !== "org.unisync.host") return null;
        if (msg.op === "ping" || msg.type === "ping") return { ok: true, data: { desktop_active: true } };
        if (msg.op === "active_otps") {
          activeCalls += 1;
          return { ok: true, data: activeCalls === 1 ? [otpOld] : [otpNew] };
        }
        return { ok: false };
      },
    });
    await harness.invoke({ type: "PROBE_DESKTOP", force: true });
    const p1 = harness.invoke({ type: "get_active_otps", hostname: "github.com", force: true });
    await firstSetStarted;
    const p2 = harness.invoke({ type: "get_active_otps", hostname: "github.com", force: true });
    // Wait for the second in-memory publication, independent of machine speed.
    await harness.waitFor(
      () => vm.runInNewContext("otpCache.fetchSeq >= 2", harness.sandbox),
      "the newer in-memory OTP snapshot",
    );
    const visible = await harness.invoke({ type: "get_active_otps" });
    releaseSet1();
    assert.equal(visible.items[0].id, "otp-newer-2");
    const [r1, r2] = await Promise.all([p1, p2]);
    assert.equal(r2.items[0].id, "otp-newer-2");
    assert.equal(r1.items[0].id, "otp-newer-2", "delayed Fetch #1 must not return older snapshot after Fetch #2 committed");
  }
});

test("desktop OTPs require a positive operation acknowledgement from a reachable host", async () => {
  for (const [type, data] of [
    ["consume_otp", { consumed: false, burned: true }],
    ["consume_otp", { consumed: true, burned: false }],
    ["consume_otp", { consumed: true }],
    ["consume_otp", {}],
    ["dismiss_otp", {}],
  ]) {
    const h = createBackgroundHarness({
      nativeHandler: (_host, msg) => msg.op === "ping" ? { ok: true, data: { desktop_active: true } } : { ok: true, data },
    });
    const result = await h.invoke({ type, burn: true, item_id: "desktop", fromDesktop: true });
    assert.equal(result.ok, false, JSON.stringify(data));
    assert.equal(result.burned ?? result.dismissed, false);
    assert.deepEqual(h.nativeCalls.filter(c => c.msg.op === type).map(c => c.host),
      ["org.unisync.host"]);
  }
});

test("popup keeps unrelated clips and ignores pre-action OTPs after burn, copy-and-burn or dismissal", async () => {
  const source = fs.readFileSync(path.join(extDir, "popup.js"), "utf8");
  // Exercise the popup handlers with real clipboard helpers and a deferred runtime bridge.
  const body = source.slice(source.indexOf("const $ ="), source.indexOf('void sendRuntimeMessage({ type: "CHECK_UPDATES", automatic: true })'));
  for (const action of ["burnOtp", "copy", "dismissOtp"]) {
    const item = { id: "desktop", fromDesktop: true, otpInfo: { code: "123456" } };
    const other = { id: "other", text: "unrelated" };
    const pending = new Map();
    const sandbox = {
      ...clipboard,
      document: {
        getElementById: () => ({ append() {}, before() {} }),
        createElement: () => ({ dataset: {} }),
        querySelectorAll: () => [],
        addEventListener() {},
      },
      window: { addEventListener() {} },
      navigator: { clipboard: { async writeText() {} } },
      setTimeout() {},
      item,
      bridge: ({ type }) => {
        if (type === "NATIVE_LIST" || type === "get_active_otps") {
          return new Promise(resolve => pending.set(type, resolve));
        }
        return Promise.resolve({ ok: true, consumed: true, burned: true, dismissed: true });
      },
    };
    const run = expr => vm.runInNewContext(expr, sandbox);
    run(body + `
      sendRuntimeMessage = bridge;
      render = status = announce = toast = () => {};
      linked = true;
      desktopOtps = [item];
      rebuildAllItems();
    `);
    assert.equal(run("all.length"), 1);
    const invoke = action === "copy" ? "copy(item, false, true)" : action + "(item)";
    const notices = [];
    sandbox.report = message => notices.push(message);
    run("toast = report; sendRuntimeMessage = async () => ({ ok: false, error: 'offline' })");
    if (action === "copy") {
      await run(invoke);
      assert.match(notices.at(-1), /couldn’t delete it/);
    } else {
      await assert.rejects(run(invoke), /offline/);
    }
    assert.equal(run("all.some(i => i.otpInfo)"), true);
    run("sendRuntimeMessage = bridge");
    const refresh = run("Promise.all([refreshDesktopOtps(true), refreshDesktopClips()])");
    await run(invoke);
    pending.get("NATIVE_LIST")({ items: [item, other] });
    pending.get("get_active_otps")({ items: [item] });
    await refresh;
    assert.equal(run("all.some(i => i.otpInfo)"), false, action);
    assert.equal(run("all.some(i => i.id === 'other')"), true, action);
    assert.equal(run("all.some(i => i.id === item.id && i.otpDismissed)"), action === "dismissOtp");
  }
});

const SITE_OTPS = [
  ["github", "GitHub", { service_name: "GitHub", domain_hint: "github.com", sender_label: "GitHub" }],
  ["mail", "mail sender", { service_name: "GitHub", domain_hint: "github.com", sender_label: "noreply@github.com" }],
  // The message named a merchant's site; the sender is the bank.
  ["bank", "merchant in text", { service_name: "Chase", domain_hint: "shop.example", sender_label: "22395" }],
  ["named", "other sender", { service_name: "Shop", domain_hint: "shop.example", sender_label: "My Bank" }],
  ["pages", "shared host", { service_name: "Alice", domain_hint: "alice.github.io", sender_label: "Alice" }],
  ["none", "no domain", { sender_label: "22395" }],
].map(([id, , info], index) => ({
  id,
  created_ms: Date.now() - 1000 * (index + 1),
  expires_at_ms: Date.now() + 240_000,
  otp_info: { code: `10000${index}`, normalized_code: `10000${index}`, ...info },
}));

function siteHarness() {
  return createBackgroundHarness({
    nativeHandler(_host, msg) {
      if (msg.op === "ping") return { ok: true, data: { desktop_active: true } };
      if (msg.op === "active_otps") return { ok: true, data: SITE_OTPS };
      if (msg.op === "consume_otp") return { ok: true, data: { consumed: true, burned: true } };
      return { ok: false };
    },
  });
}

const page = (url, extra = {}) => ({ url, tab: { url }, frameId: 0, ...extra });

test("a web page is given only codes whose sender matches its site", async () => {
  const harness = siteHarness();
  const offered = async (sender) =>
    [...(await harness.invokeFrom(sender, { type: "get_active_otps", hostname: "github.com" })).items]
      .map((item) => item.id)
      .sort();

  assert.deepEqual(await offered(page("https://github.com/login")), ["github", "mail"]);
  assert.deepEqual(await offered(page("https://gist.github.com/")), ["github", "mail"]);
  assert.deepEqual(await offered(page("https://alice.github.io/")), ["pages"]);
  for (const url of [
    "https://mallory.github.io/",
    "https://github.com.evil.example/",
    "https://github-login.evil.example/",
    "https://evilgithub.com/",
    "http://github.com/login",
    "https://shop.example/pay",
  ]) {
    assert.deepEqual(await offered(page(url)), [], url);
  }
  // A frame from another origin than the tab gets nothing.
  assert.deepEqual(
    await offered(page("https://github.com/x", { frameId: 3, tab: { url: "https://news.example/" } })),
    [],
  );

  // The popup still lists every code, so the user can pick one by hand.
  const popup = await harness.invoke({ type: "get_active_otps" });
  assert.equal(popup.items.length, SITE_OTPS.length);
});

test("web pages get a short action list, scoped to their own codes", async () => {
  const harness = siteHarness();
  const evil = page("https://evil.example/");
  for (const type of ["GET_STATE", "RESET_VAULT", "CHECK_UPDATES", "NATIVE_LIST", "set_otp_settings", "capture_otp"]) {
    const reply = await harness.invokeFrom(evil, { type, feedUrl: "https://evil.example/feed" });
    assert.equal(reply.ok, false, type);
    assert.equal(reply.items, undefined, type);
  }
  const stolen = await harness.invokeFrom(evil, { type: "consume_otp", item_id: "github", burn: true });
  assert.equal(stolen.ok, false);
  assert.equal(harness.nativeCalls.some((c) => c.msg.op === "consume_otp"), false);

  const own = await harness.invokeFrom(page("https://github.com/"), { type: "consume_otp", item_id: "github" });
  assert.equal(own.ok, true);

  const muted = await harness.invokeFrom(evil, { type: "mute_otp_domain", domain: "github.com" });
  assert.deepEqual([...muted.settings.mutedDomains], ["evil.example"]);
});

test("a host that says UniSync is closed is not shown as desktop active", async () => {
  const harness = createBackgroundHarness({
    nativeHandler: () => ({ ok: true, data: { pong: true, desktop_active: false } }),
  });
  assert.equal((await harness.invoke({ type: "PROBE_DESKTOP", force: true })).desktopActive, false);
});

test("desktop images and files are marked as not copyable, and large lists are retried smaller", async () => {
  const harness = createBackgroundHarness({
    nativeHandler(_host, msg) {
      if (msg.op === "ping") return { ok: true, data: { desktop_active: true } };
      // The real host exits instead of answering with more than 1 MiB.
      if (msg.op === "list" && msg.limit > 10) return null;
      return {
        ok: true,
        data: [
          { id: "i", type: "Image", preview: "scan.png" },
          { id: "f", type: "File", preview: "report.pdf" },
          { id: "r", type: "Html", preview: "Bold words" },
          { id: "u", type: "Url", preview: "https://example.com/" },
        ],
      };
    },
  });
  const res = await harness.invoke({ type: "NATIVE_LIST" });
  assert.equal(res.truncated, true);
  assert.deepEqual(res.items.map((i) => [i.kind, i.desktopOnly, i.richOnDesktop]), [
    ["image", true, false],
    ["file", true, false],
    [undefined, false, true],
    ["url", false, false],
  ]);
  assert.equal(clipboard.getPrimaryQuickAction(res.items[0]).label, "On desktop");
});

test("undo and unpin keep old clips at their original dates in a full vault", async () => {
  const harness = createBackgroundHarness({ nativeHandler: () => null });
  const items = Array.from({ length: 251 }, (_, index) => ({
    id: String(index), text: "clip " + index, pinned: index === 0,
    createdAt: index + 1, updatedAt: index + 1,
  }));
  await harness.sandbox.putEncryptedItems(items);
  const unpinned = await harness.invoke({ type: "TOGGLE_PIN", id: "0" });
  assert.equal(unpinned.items.at(-1)?.id, "0");
  assert.equal(unpinned.items.at(-1)?.updatedAt, 1);
  await harness.invoke({ type: "DELETE_ITEM", id: "0" });
  const restored = await harness.invoke({ type: "UNDO", id: "0" });
  assert.equal(restored.items.at(-1)?.id, "0");
  assert.equal(restored.items.at(-1)?.updatedAt, 1);
  const reopened = await harness.invoke({ type: "GET_STATE" });
  assert.equal(reopened.items.length, 251);
  assert.equal(reopened.items.at(-1)?.id, "0");
  const captured = await harness.invoke({ type: "SAVE_CLIP", text: "new capture" });
  assert.equal(captured.items.length, 250);
  assert.equal(captured.items[0].text, "new capture");
  assert.equal(captured.items.at(-1)?.id, "2");
});

test("metadata changes do not reorder desktop codes or vault items, but recopy does", async () => {
  const harness = createBackgroundHarness({ nativeHandler: () => null });
  const items = [
    { id: "old", text: "old", createdAt: 10, copied_ms: 15, updatedAt: 90, tags: ["keep"] },
    { id: "new", text: "new", createdAt: 30, updatedAt: 30 },
    { id: "legacy", text: "legacy", createdAt: 5, updatedAt: 99 },
  ];
  await harness.sandbox.putEncryptedItems(items);
  const initial = await harness.invoke({ type: "GET_STATE" });
  assert.deepEqual(Array.from(initial.items, (i) => i.id), ["new", "old", "legacy"]);
  const otp = { domain_hint: "example.org", code: "123456" };
  const ranked = harness.sandbox.rankOtpItems(
    items.map((i) => ({ ...i, updated_ms: i.updatedAt, otp_info: otp })), "example.org",
  );
  assert.deepEqual(Array.from(ranked, (i) => i.id), ["new", "old", "legacy"]);
  const promoted = await harness.invoke({ type: "PROMOTE_ITEM", id: "old" });
  assert.equal(promoted.items[0].id, "old");
  assert.equal(promoted.items[0].createdAt, 10);
  assert.ok(promoted.items[0].copiedAt > 30);
  await harness.invoke({ type: "TOGGLE_PIN", id: "old" });
  const recaptured = await harness.invoke({ type: "SAVE_CLIP", text: "old" });
  assert.equal(recaptured.items[0].id, "old");
  assert.equal(recaptured.items[0].pinned, true);
  assert.deepEqual(Array.from(recaptured.items[0].tags), ["keep"]);
  assert.ok(recaptured.items[0].copiedAt > promoted.items[0].copiedAt);
});

test("copy times stay separate from edit times in extension helpers and wire items", () => {
  const { sandbox } = createBackgroundHarness({ nativeHandler: () => null });
  const otpInfo = { normalizedCode: "123456", domainHint: "example.org" };
  const clips = [
    { id: "old", created: 10, updated: 90, otpInfo },
    { id: "new", created: 5, copied: 20, updated: 30, otpInfo },
  ];
  assert.equal(clipboard.clipTimestamp(clips[0]), 10);
  assert.equal(clipboard.rankOtpsForHostname(clips, "example.org")[0].id, "new");
  const promoted = clipboard.promoteClipInList(clips, "old", 19);
  assert.equal(promoted[0].id, "old");
  assert.equal(clipboard.clipTimestamp(promoted[0]), 21);
  assert.equal(promoted[0].updated, 90);
  for (const normalize of [sandbox.normalizeWireClipItem, sandbox.normalizeWireOtpItem]) {
    const raw = { ...clips[0], copied_ms: "invalid", copied_logical: "invalid" };
    const legacy = normalize(raw);
    assert.equal(legacy.copied_ms, 10);
    assert.equal(legacy.copied_logical, 0);
    const valid = normalize({ ...raw, copied_ms: 42, copied_logical: 7 });
    assert.equal(valid.copied_ms, 42);
    assert.equal(valid.copied_logical, 7);
  }
});

test("an unreadable vault row survives later writes", async () => {
  const harness = createBackgroundHarness({ nativeHandler: () => null });
  await harness.invoke({ type: "SAVE_CLIP", text: "kept" });
  const db = await new Promise((resolve) => {
    const open = harness.sandbox.indexedDB.open("unisync-private", 2);
    open.onsuccess = () => resolve(open.result);
  });
  const store = () => db.transaction("items", "readwrite").objectStore("items");
  await new Promise((resolve) => {
    store().put({ id: "broken", iv: new Uint8Array(12), data: new Uint8Array(32) }).onsuccess = resolve;
  });
  const after = await harness.invoke({ type: "SAVE_CLIP", text: "second" });
  assert.equal(after.corrupted, 1);
  assert.equal(after.items.length, 2);
  const rows = await new Promise((resolve) => {
    const req = store().getAll();
    req.onsuccess = () => resolve(req.result);
  });
  assert.ok(rows.some((row) => row.id === "broken"), "row must not be deleted");
});

test("a shortened desktop list reports how many items were left out", async () => {
  let extra = { truncated: true, omitted: 7 };
  const harness = createBackgroundHarness({
    nativeHandler(_host, msg) {
      if (msg.op === "ping") return { ok: true, data: { desktop_active: true } };
      return { ok: true, data: [{ id: "u", type: "Url", preview: "https://example.com/" }], ...extra };
    },
  });
  const short = await harness.invoke({ type: "NATIVE_LIST" });
  assert.deepEqual([short.truncated, short.omitted, short.items.length], [true, 7, 1]);

  // Older hosts send neither field.
  extra = {};
  const full = await harness.invoke({ type: "NATIVE_LIST" });
  assert.deepEqual([full.truncated, full.omitted], [false, 0]);
});

test("a missing or broken native host is named, so the popup can say what to install", async () => {
  for (const [message, expected] of [
    ["Specified native messaging host not found.", "unregistered"],
    ["Native host has exited.", "not-started"],
  ]) {
    const harness = createBackgroundHarness({
      nativeHandler() {
        throw new Error(message);
      },
    });
    const res = await harness.invoke({ type: "PROBE_DESKTOP", force: true });
    assert.deepEqual([res.desktopActive, res.hostProblem], [false, expected]);
  }
});
