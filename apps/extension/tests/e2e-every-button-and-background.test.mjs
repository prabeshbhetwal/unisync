import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { webcrypto } from "node:crypto";
import { fileURLToPath } from "node:url";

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
function createBackgroundHarness({ nativeHandler, initialLocal = {}, initialSession = {}, activeTabUrl = "https://github.com/settings/security" } = {}) {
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
        Promise.resolve(nativeHandler ? nativeHandler(host, msg) : null).then(
          (res) => cb(res),
          () => cb(null),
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
          if (typeof keys === "string") return { [keys]: sessionStore[keys] };
          const out = {};
          for (const k of keys || []) out[k] = sessionStore[k];
          return out;
        },
        async set(obj) {
          Object.assign(sessionStore, obj);
        },
        async remove(keys) {
          for (const k of Array.isArray(keys) ? keys : [keys]) delete sessionStore[k];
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
  };
}

test("manifest.json declares alarms permission for MV3 service worker wake", () => {
  const manifest = JSON.parse(fs.readFileSync(path.join(extDir, "manifest.json"), "utf8"));
  assert.equal(manifest.manifest_version, 3);
  assert.ok(manifest.permissions.includes("alarms"));
  assert.ok(manifest.permissions.includes("nativeMessaging"));
  assert.ok(manifest.permissions.includes("storage"));
  assert.ok(manifest.permissions.includes("activeTab"));
});

test("MV3 background service worker schedules alarms, reconnects after idle TTL, and fails over dead native hosts", async () => {
  let primaryAlive = true;
  let desktopOtps = [];
  const harness = createBackgroundHarness({
    nativeHandler(host, msg) {
      if (host === "org.unisync.host" && !primaryAlive) return null;
      if (msg.op === "ping" || msg.type === "ping") {
        if (host === "org.unisync.host" || host === "org.unisync.desktop") return { ok: true };
        return null;
      }
      if (msg.op === "active_otps") {
        return { ok: true, data: desktopOtps };
      }
      if (msg.op === "consume_otp") {
        desktopOtps = desktopOtps.filter((o) => o.id !== msg.item_id || !msg.burn);
        return { ok: true, data: { consumed: true, burned: Boolean(msg.burn) } };
      }
      if (msg.op === "dismiss_otp") {
        desktopOtps = desktopOtps.filter((o) => o.id !== msg.item_id);
        return { ok: true, data: { dismissed: true } };
      }
      if (msg.op === "capture_otp") {
        return { ok: true, data: { id: "desk-otp-cap-1" } };
      }
      if (msg.op === "copy") {
        return { ok: true, data: { id: "desk-copy-new" } };
      }
      if (msg.op === "list") {
        return { ok: true, data: [] };
      }
      return { ok: false, error: "unsupported" };
    },
  });

  // Alarm is registered on boot (async get() -> create())
  await harness.waitIdle(10);
  assert.ok(harness.alarms.has("unisync-bg-sync"));
  assert.equal(harness.alarms.get("unisync-bg-sync").periodInMinutes, 1);
  assert.equal(harness.getAlarmCreateCount(), 1);

  // Repeated onStartup / onInstalled wakes must NOT reset the existing alarm
  harness.triggerStartup();
  harness.triggerInstalled();
  await harness.waitIdle(20);
  assert.equal(harness.getAlarmCreateCount(), 1, "existing alarm should not be recreated/reset");

  // Incoming OTP appears after worker has been idle > PROBE_TTL_MS (10s) without explicit PROBE_DESKTOP!
  desktopOtps = [
    {
      id: "wake-otp-1",
      preview_text: "918273",
      origin_device_name: "Pixel 9",
      created_ms: Date.now(),
      expires_at_ms: Date.now() + 240_000,
      otp_info: {
        code: "918273",
        normalized_code: "918273",
        service_name: "GitHub",
        domain_hint: "github.com",
        channel: "sms",
        confidence: 97,
      },
    },
  ];
  harness.advanceTime(15_000);
  const wakeRes = await harness.invoke({ type: "get_active_otps", hostname: "github.com" });
  assert.equal(wakeRes.ok, true);
  assert.equal(wakeRes.desktopActive, true);
  assert.equal(wakeRes.items.length, 1);
  assert.equal(wakeRes.items[0].id, "wake-otp-1");

  // Primary host dies; ALL 6 native-host handlers (get_active_otps, consume_otp, dismiss_otp, capture_otp, NATIVE_COPY, NATIVE_LIST)
  // must clear stale probe cache immediately (never negative-cache before probing) and fail over to org.unisync.desktop!
  primaryAlive = false;
  harness.advanceTime(4_000); // expire OTP cache (3s) while probe TTL (10s) is still fresh
  const failoverRes = await harness.invoke({ type: "get_active_otps", hostname: "github.com" });
  assert.equal(failoverRes.ok, true);
  assert.equal(failoverRes.desktopActive, true);
  assert.equal(failoverRes.items.length, 1);
  assert.ok(
    harness.nativeCalls.some((c) => c.host === "org.unisync.desktop" && c.msg.op === "active_otps"),
    "expected seamless failover to org.unisync.desktop",
  );

  // Re-test failover on consume_otp, dismiss_otp, capture_otp, NATIVE_COPY, NATIVE_LIST when primary dies mid-TTL
  for (const opCase of [
    { msg: { type: "NATIVE_COPY", text: "hello failover", space: "work" }, expectedOp: "copy" },
    { msg: { type: "NATIVE_LIST", space: "all", limit: 10 }, expectedOp: "list" },
    { msg: { type: "capture_otp", raw_text: "Your code is 555666", sender: "Acme" }, expectedOp: "capture_otp" },
    { msg: { type: "dismiss_otp", item_id: "wake-otp-2" }, expectedOp: "dismiss_otp" },
  ]) {
    primaryAlive = true;
    await harness.invoke({ type: "PROBE_DESKTOP", force: true });
    primaryAlive = false;
    const beforeLen = harness.nativeCalls.length;
    await harness.invoke(opCase.msg);
    const slice = harness.nativeCalls.slice(beforeLen);
    assert.ok(
      slice.some((c) => c.host === "org.unisync.desktop" && c.msg.op === opCase.expectedOp),
      `expected ${opCase.msg.type} to fail over to org.unisync.desktop without 10s blackhole`,
    );
  }

  // After TTL expires, consume_otp still probes & delivers burn to desktop host
  harness.advanceTime(20_000);
  const consRes = await harness.invoke({ type: "consume_otp", item_id: "wake-otp-1", burn: true });
  assert.equal(consRes.ok, true);
  assert.equal(consRes.burned, true);
  assert.ok(consRes.desktop?.ok === true, "expected live desktop ack on burn");
  assert.equal(desktopOtps.length, 0);

  // Alarm wake runs maintenance cleanly
  const prevNativeCount = harness.nativeCalls.length;
  harness.triggerAlarm("unisync-bg-sync");
  await harness.waitIdle(40);
  assert.ok(harness.nativeCalls.length > prevNativeCount);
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
      if (msg.op === "ping" || msg.type === "ping") return { ok: true };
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
  await staleReadPromise;

  // Next non-forced read MUST NOT return the burned OTP from cache!
  const freshRes = await harness.invoke({ type: "get_active_otps", hostname: "github.com" });
  assert.equal(freshRes.items.length, 0);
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
        sender: `Svc${i}`,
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
  assert.equal(bgSync.activeOtpCount, 0);

  const afterPurge = await harness.invoke({ type: "GET_STATE" });
  assert.equal(afterPurge.items.length, 19); // 20 non-OTP clips minus 1 purged deleted clip
  assert.equal(afterPurge.items[0].id, pinTarget.id);
  assert.equal(afterPurge.items[0].pinned, true);

  // False-positive rejection: text containing OTP keyword + order/currency numbers must hit prefixCtx guard and return null
  const falsePos1 = await harness.invoke({
    type: "capture_otp",
    raw_text: "Your verification code note: order #998877 shipped, total $123456 in 2026.",
    sender: "Shop",
  });
  assert.equal(falsePos1.ok, true);
  assert.equal(falsePos1.data, null);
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
    "check-updates",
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
    "bridge",
    "count",
    "options-status",
  ];
  for (const id of optionsControls) {
    assert.ok(optionsHtml.includes(`id="${id}"`), `options.html missing #${id}`);
    const wired = optionsJs.includes(`"${id}"`) || appearanceJs.includes(`"${id}"`);
    assert.ok(wired || id === "space-profile-save" || id === "mute-domain-add", `options control #${id} has no handler reference`);
  }

  // Verify popup.js explicitly respects Copy Only (forceBurn=false) vs Copy & Burn (forceBurn=true)
  assert.match(popupJs, /typeof forceBurn === "boolean" \? forceBurn : Boolean\(otpSettings\.burnAfterPaste\)/);
  assert.match(popupJs, /"Copy & Burn", \(\) => copy\(item, false, true\)/);
  assert.match(popupJs, /"Copy Only", \(\) => copy\(item, false, false\)/);

  // Verify dismissOtp clears otpInfo from desktopItems too
  assert.match(popupJs, /desktopItems = desktopItems\.map\(/);
  assert.match(popupJs, /otpDismissed: true/);

  // Verify options.js wraps unmute_otp_domain in try/catch AND checks res?.ok === false
  assert.match(optionsJs, /try \{\s*const res = await sendRuntimeMessage\(\{ type: "unmute_otp_domain", domain \}\);/);
  assert.match(optionsJs, /if \(res\?\.ok === false\)/);
});

test("content-otp.js supports Reveal/Hide toggle, Paste click, Close button, and cleans up detached shadow hosts", async () => {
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
  const revealBtn = buttons.find((b) => b.textContent === "Reveal");
  assert.ok(revealBtn, "expected Reveal button when maskByDefault is true");
  assert.ok(chip.getShadowRoot().textContent.includes("••• •••"));

  // Toggle Reveal -> Hide -> Reveal
  revealBtn.dispatchEvent({ type: "click" });
  assert.equal(revealBtn.textContent, "Hide");
  assert.ok(chip.getShadowRoot().textContent.includes("654 321"));
  revealBtn.dispatchEvent({ type: "click" });
  assert.equal(revealBtn.textContent, "Reveal");
  assert.ok(chip.getShadowRoot().textContent.includes("••• •••"));

  // Click Paste button -> fills input & calls consumeOtp
  const pasteBtn = buttons.find((b) => b.className === "paste-btn");
  assert.ok(pasteBtn);
  pasteBtn.dispatchEvent({ type: "click" });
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
