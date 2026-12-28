import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

import {
  classifySmartLens,
  cleanUrl,
  clip,
  colorCssVar,
  deriveReceiptState,
  detectEntities,
  detectLocalOtp,
  formatOtpCode,
  getPrimaryQuickAction,
  isOtpExpired,
  maskOtpCode,
  prettifyJson,
  smartLenses,
  stripTrackingParams,
} from "../clipboard.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const extDir = path.resolve(__dirname, "..");

function loadContentOtpApi() {
  const source = fs.readFileSync(path.join(extDir, "content-otp.js"), "utf8");
  const prevTestFlag = globalThis.__UNISYNC_OTP_TEST_MODE__;
  const prevApi = globalThis.__UNISYNC_OTP_AUTOFILL__;
  globalThis.__UNISYNC_OTP_TEST_MODE__ = true;
  try {
    vm.runInThisContext(source, { filename: "content-otp.js" });
    return globalThis.__UNISYNC_OTP_AUTOFILL__;
  } finally {
    if (prevTestFlag === undefined) delete globalThis.__UNISYNC_OTP_TEST_MODE__;
    else globalThis.__UNISYNC_OTP_TEST_MODE__ = prevTestFlag;
    if (prevApi === undefined) delete globalThis.__UNISYNC_OTP_AUTOFILL__;
    else globalThis.__UNISYNC_OTP_AUTOFILL__ = prevApi;
  }
}

const otpApi = loadContentOtpApi();

/** Minimal DOM simulator supporting attributes, labels, Shadow DOM, classList, native value descriptor, and events. */
class MockElement {
  constructor(tagName, attrs = {}, doc = null) {
    this.tagName = tagName.toUpperCase();
    this._attrs = new Map();
    this._classes = new Set();
    this.children = [];
    this.parentElement = null;
    this.parentNode = null;
    this.ownerDocument = doc;
    this.style = {};
    this.listeners = new Map();
    this.dispatchedEvents = [];
    this._textContent = "";
    this.hidden = false;
    this.disabled = false;
    this.readOnly = false;
    this.focused = false;
    this.shadowRoot = null;
    this.classList = {
      add: (...names) => names.forEach((n) => this._classes.add(n)),
      remove: (...names) => names.forEach((n) => this._classes.delete(n)),
      contains: (name) => this._classes.has(name),
      toggle: (name, force) => {
        if (force === undefined) {
          if (this._classes.has(name)) {
            this._classes.delete(name);
            return false;
          }
          this._classes.add(name);
          return true;
        }
        if (force) this._classes.add(name);
        else this._classes.delete(name);
        return Boolean(force);
      },
    };
    for (const [k, v] of Object.entries(attrs)) {
      this.setAttribute(k, v);
    }
  }

  get className() {
    return Array.from(this._classes).join(" ");
  }

  set className(val) {
    this._classes = new Set(String(val || "").split(/\s+/).filter(Boolean));
  }

  setAttribute(name, value) {
    const key = name.toLowerCase();
    const str = String(value);
    this._attrs.set(key, str);
    if (key === "id") this.id = str;
    if (key === "name") this.name = str;
    if (key === "class") this.className = str;
    if (key === "type") this.type = str;
    if (key === "placeholder") this.placeholder = str;
    if (key === "maxlength") this.maxLength = Number(str);
    if (key === "size") this.size = Number(str);
    if (key === "disabled") this.disabled = true;
    if (key === "readonly") this.readOnly = true;
    if (key === "hidden") this.hidden = true;
  }

  removeAttribute(name) {
    this._attrs.delete(name.toLowerCase());
  }

  getAttribute(name) {
    const key = name.toLowerCase();
    return this._attrs.has(key) ? this._attrs.get(key) : null;
  }

  get textContent() {
    if (this._textContent) return this._textContent;
    return this.children.map((c) => c.textContent).join(" ");
  }

  set textContent(val) {
    this._textContent = String(val ?? "");
    if (val === "") this.children = [];
  }

  append(...nodes) {
    for (const node of nodes) this.appendChild(node);
  }

  appendChild(node) {
    if (typeof node === "string") {
      this._textContent += node;
      return node;
    }
    node.parentElement = this;
    node.parentNode = this;
    this.children.push(node);
    return node;
  }

  removeChild(node) {
    const idx = this.children.indexOf(node);
    if (idx >= 0) this.children.splice(idx, 1);
    node.parentElement = null;
    node.parentNode = null;
    return node;
  }

  get previousElementSibling() {
    if (!this.parentElement) return null;
    const idx = this.parentElement.children.indexOf(this);
    return idx > 0 ? this.parentElement.children[idx - 1] : null;
  }

  closest(selector) {
    const targetTag = selector.toUpperCase();
    let cur = this;
    while (cur) {
      if (cur.tagName === targetTag) return cur;
      cur = cur.parentElement;
    }
    return null;
  }

  contains(other) {
    let cur = other;
    while (cur) {
      if (cur === this) return true;
      cur = cur.parentNode;
    }
    return false;
  }

  querySelectorAll(selector) {
    const out = [];
    const visit = (node) => {
      for (const child of node.children || []) {
        if (matchesSimpleSelector(child, selector)) out.push(child);
        visit(child);
      }
    };
    visit(this);
    return out;
  }

  querySelector(selector) {
    return this.querySelectorAll(selector)[0] || null;
  }

  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(fn);
  }

  removeEventListener(type, fn) {
    const list = this.listeners.get(type);
    if (!list) return;
    const idx = list.indexOf(fn);
    if (idx >= 0) list.splice(idx, 1);
  }

  dispatchEvent(evt) {
    this.dispatchedEvents.push(evt);
    const list = this.listeners.get(evt.type) || [];
    for (const fn of list) fn(evt);
    return true;
  }

  focus() {
    this.focused = true;
    if (this.ownerDocument) this.ownerDocument.activeElement = this;
  }

  getBoundingClientRect() {
    return { left: 100, top: 120, right: 320, bottom: 160, width: 220, height: 40 };
  }

  attachShadow({ mode }) {
    const root = new MockElement("#shadow-root", { mode }, this.ownerDocument);
    this.shadowRoot = root;
    return root;
  }
}

class MockInputElement extends MockElement {
  constructor(attrs = {}, doc = null) {
    super("input", attrs, doc);
    this._nativeValue = attrs.value || "";
    this.nativeSetterCalls = 0;
  }
}

Object.defineProperty(MockInputElement.prototype, "value", {
  configurable: true,
  enumerable: true,
  get() {
    return this._nativeValue;
  },
  set(v) {
    this.nativeSetterCalls += 1;
    this._nativeValue = String(v);
  },
});

function matchesSimpleSelector(el, selector) {
  if (selector === "input") return el.tagName === "INPUT";
  if (selector === "[data-unisync-otp-host]") {
    return el.getAttribute("data-unisync-otp-host") !== null;
  }
  const labelFor = /^label\[for="(.+)"\]$/.exec(selector);
  if (labelFor) {
    return el.tagName === "LABEL" && el.getAttribute("for") === labelFor[1].replace(/\\(.)/g, "$1");
  }
  if (selector.startsWith(".")) {
    return String(el.className || "")
      .split(/\s+/)
      .includes(selector.slice(1));
  }
  return el.tagName === selector.toUpperCase();
}

function createMockDocument(hostname = "github.com") {
  const docListeners = new Map();
  const winListeners = new Map();
  const doc = {
    contentType: "text/html",
    activeElement: null,
    defaultView: {
      location: { hostname },
      HTMLInputElement: MockInputElement,
      Event: class MockEvent {
        constructor(type, init = {}) {
          this.type = type;
          this.defaultPrevented = false;
          Object.assign(this, init);
        }
        preventDefault() {
          this.defaultPrevented = true;
        }
      },
      InputEvent: class MockInputEvent {
        constructor(type, init = {}) {
          this.type = type;
          Object.assign(this, init);
        }
      },
      KeyboardEvent: class MockKeyboardEvent {
        constructor(type, init = {}) {
          this.type = type;
          Object.assign(this, init);
        }
      },
      innerWidth: 1280,
      innerHeight: 800,
      addEventListener(type, fn) {
        if (!winListeners.has(type)) winListeners.set(type, []);
        winListeners.get(type).push(fn);
      },
      removeEventListener(type, fn) {
        const list = winListeners.get(type);
        if (!list) return;
        const idx = list.indexOf(fn);
        if (idx >= 0) list.splice(idx, 1);
      },
    },
    addEventListener(type, fn) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const list = docListeners.get(type);
      if (!list) return;
      const idx = list.indexOf(fn);
      if (idx >= 0) list.splice(idx, 1);
    },
    dispatchEvent(evt) {
      for (const fn of docListeners.get(evt.type) || []) fn(evt);
    },
    createElement(tag) {
      return tag.toLowerCase() === "input"
        ? new MockInputElement({}, doc)
        : new MockElement(tag, {}, doc);
    },
    createElementNS(_ns, tag) {
      return new MockElement(tag, {}, doc);
    },
    getElementById(id) {
      const find = (node) => {
        if (node.id === id) return node;
        for (const c of node.children || []) {
          const hit = find(c);
          if (hit) return hit;
        }
        return null;
      };
      return find(doc.documentElement);
    },
    querySelectorAll(sel) {
      return doc.documentElement.querySelectorAll(sel);
    },
    querySelector(sel) {
      return doc.documentElement.querySelector(sel);
    },
  };
  doc.documentElement = new MockElement("html", {}, doc);
  doc.body = new MockElement("body", {}, doc);
  doc.documentElement.appendChild(doc.body);
  return doc;
}

test("manifest.json is valid MV3 with Smart Web OTP content_scripts and required files", () => {
  const manifestPath = path.join(extDir, "manifest.json");
  const raw = fs.readFileSync(manifestPath, "utf8");
  const manifest = JSON.parse(raw);

  assert.equal(manifest.manifest_version, 3);
  assert.ok(Array.isArray(manifest.content_scripts));
  assert.equal(manifest.content_scripts.length, 1);

  const cs = manifest.content_scripts[0];
  assert.deepEqual(cs.matches, ["http://*/*", "https://*/*"]);
  assert.deepEqual(cs.js, ["otp-design.js", "content-otp.js"]);
  assert.equal(cs.run_at, "document_idle");
  assert.ok(manifest.permissions.includes("nativeMessaging"));
  assert.ok(manifest.permissions.includes("storage"));

  for (const rel of [
    "otp-design.js",
    "content-otp.js",
    "background.js",
    "popup.html",
    "popup.js",
    "options.html",
    "options.js",
    "clipboard.js",
  ]) {
    assert.ok(fs.existsSync(path.join(extDir, rel)), `missing ${rel}`);
  }
});

test("detects explicit autocomplete='one-time-code' and heuristic OTP/2FA inputs", () => {
  const doc = createMockDocument();

  const acInput = new MockInputElement({ type: "text", autocomplete: "one-time-code" }, doc);
  const acRes = otpApi.detectOtpTarget(acInput);
  assert.equal(acRes?.kind, "single");
  assert.equal(acRes?.reason, "autocomplete");

  const telAcInput = new MockInputElement({ type: "tel", autocomplete: "one-time-code" }, doc);
  assert.equal(otpApi.detectOtpTarget(telAcInput)?.reason, "autocomplete");

  const heuristics = [
    new MockInputElement({ name: "otp_code" }, doc),
    new MockInputElement({ id: "verificationCode" }, doc),
    new MockInputElement({ "aria-label": "Enter 2FA security code" }, doc),
    new MockInputElement({ placeholder: "6-digit passcode" }, doc),
    new MockInputElement({ name: "mfaToken", placeholder: "Auth code" }, doc),
    new MockInputElement({ name: "confirm_code" }, doc),
    new MockInputElement(
      { type: "tel", name: "sms_verification_code", placeholder: "SMS verification code" },
      doc,
    ),
  ];
  for (const input of heuristics) {
    const res = otpApi.detectOtpTarget(input);
    assert.equal(
      res?.kind,
      "single",
      `expected OTP detection for ${input.name || input.id || input.placeholder}`,
    );
    assert.equal(res?.reason, "heuristic");
  }

  // Nearby <label for="..."> detection
  const form = new MockElement("form", {}, doc);
  const label = new MockElement("label", { for: "code-field" }, doc);
  label.textContent = "One-time verification code";
  const labeledInput = new MockInputElement({ id: "code-field", type: "text" }, doc);
  form.append(label, labeledInput);
  doc.body.append(form);
  assert.equal(otpApi.detectOtpTarget(labeledInput)?.reason, "heuristic");
});

test("split boxes need code wording, and a code that does not fit is not filled", () => {
  const doc = createMockDocument();
  const row = (attrs) => {
    const grid = new MockElement("div", attrs, doc);
    const boxes = Array.from({ length: 4 }, () => new MockInputElement({ maxlength: "1" }, doc));
    grid.append(...boxes);
    doc.body.append(grid);
    return boxes;
  };
  for (const label of ["PIN", "Product licence key"]) {
    assert.equal(otpApi.detectOtpTarget(row({ "aria-label": label })[0]), null, label);
  }
  const boxes = row({ "aria-label": "Verification code" });
  const target = otpApi.detectOtpTarget(boxes[0]);
  assert.equal(target.kind, "grid");
  assert.equal(otpApi.fillOtpTarget(target, "482910").filled, false);
  assert.deepEqual(boxes.map((box) => box.value), ["", "", "", ""]);
});

test("nothing starts inside a frame from another origin", () => {
  const doc = createMockDocument();
  const bridge = { getActiveOtps: async () => ({ items: [] }) };
  const foreign = { ...doc.defaultView, location: { hostname: "a.example", origin: "https://a.example" } };
  foreign.top = { location: { origin: "https://b.example" } };
  assert.equal(otpApi.initContentOtp(doc, foreign, bridge), null);
  const blocked = { ...foreign, top: {} };
  assert.equal(otpApi.initContentOtp(doc, blocked, bridge), null);
});

test("strictly excludes password, credit card, CVV, postal, search, and phone inputs", () => {
  const doc = createMockDocument();

  const excluded = [
    new MockInputElement({ type: "password", name: "password" }, doc),
    new MockInputElement({ type: "password", autocomplete: "one-time-code" }, doc),
    new MockInputElement({ type: "text", name: "current_password", autocomplete: "current-password" }, doc),
    new MockInputElement({ type: "text", name: "cvv", placeholder: "CVV" }, doc),
    new MockInputElement({ type: "text", autocomplete: "cc-csc", placeholder: "Security code" }, doc),
    new MockInputElement({ type: "text", name: "cardNumber", autocomplete: "cc-number" }, doc),
    new MockInputElement({ type: "text", name: "postalCode", autocomplete: "postal-code", placeholder: "ZIP code" }, doc),
    new MockInputElement({ type: "search", name: "q", placeholder: "Search" }, doc),
    new MockInputElement({ type: "text", name: "searchQuery", placeholder: "Search verification" }, doc),
    new MockInputElement({ type: "tel", name: "phone", placeholder: "Phone number" }, doc),
    new MockInputElement({ type: "tel", autocomplete: "tel", placeholder: "Mobile number" }, doc),
    new MockInputElement({ type: "email", name: "email" }, doc),
  ];

  for (const input of excluded) {
    assert.equal(
      otpApi.detectOtpTarget(input),
      null,
      `should strictly exclude ${input.type}:${input.name || input.placeholder}`,
    );
  }

  // "Security code" inside a payment form alongside cc-number must be excluded as CVV!
  const paymentForm = new MockElement("form", {}, doc);
  const ccInput = new MockInputElement({ name: "cc", autocomplete: "cc-number", placeholder: "Card number" }, doc);
  const secCode = new MockInputElement({ name: "sec", placeholder: "Security code" }, doc);
  paymentForm.append(ccInput, secCode);
  doc.body.append(paymentForm);
  assert.equal(otpApi.detectOtpTarget(secCode), null);
});

test("detects 4-box, 6-box, and 8-box split multi-box OTP grids and rejects non-OTP groups", () => {
  const doc = createMockDocument();

  for (const count of [4, 6, 8]) {
    const grid = new MockElement("div", { class: "otp-grid" }, doc);
    const boxes = [];
    for (let i = 0; i < count; i++) {
      const box = new MockInputElement(
        {
          type: "text",
          inputmode: "numeric",
          maxlength: "1",
          ...(i === 0 ? { autocomplete: "one-time-code" } : {}),
        },
        doc,
      );
      boxes.push(box);
      grid.append(box);
    }
    doc.body.append(grid);

    // Focusing box 0 (which has autocomplete="one-time-code") must still return the full split grid!
    const fromFirst = otpApi.detectOtpTarget(boxes[0]);
    assert.equal(fromFirst?.kind, "grid");
    assert.equal(fromFirst?.inputs.length, count);
    assert.equal(fromFirst?.reason, "split-grid");

    // Focusing an inner box must return the exact same grid
    const fromMid = otpApi.detectOtpTarget(boxes[Math.floor(count / 2)]);
    assert.equal(fromMid?.kind, "grid");
    assert.equal(fromMid?.inputs.length, count);
  }

  // 6 numeric inputmode boxes inside an OTP container without maxlength="1"
  const numericGrid = new MockElement("div", { "aria-label": "Verification code inputs" }, doc);
  const numericBoxes = Array.from({ length: 6 }, () =>
    new MockInputElement({ type: "tel", inputmode: "numeric" }, doc),
  );
  numericGrid.append(...numericBoxes);
  doc.body.append(numericGrid);
  assert.equal(otpApi.detectOtpTarget(numericBoxes[0])?.kind, "grid");
  assert.equal(otpApi.detectOtpTarget(numericBoxes[0])?.inputs.length, 6);

  // 3-box group should NOT match (not 4/6/7/8)
  const threeGrid = new MockElement("div", {}, doc);
  const threeBoxes = Array.from({ length: 3 }, () => new MockInputElement({ maxlength: "1" }, doc));
  threeGrid.append(...threeBoxes);
  doc.body.append(threeGrid);
  assert.equal(otpApi.detectOtpTarget(threeBoxes[0]), null);
});

test("the page offers only a code the background matched to its site, in its order", () => {
  const now = 1_750_000_000_000;
  const item = (id, extra) => ({
    id,
    created_ms: now - 5_000,
    expires_at_ms: now + 200_000,
    site_match: true,
    otp_info: { code: "482910", normalized_code: "482910" },
    ...extra,
  });
  const target = { kind: "single", length: 1 };
  const grid4 = { kind: "grid", length: 4 };

  assert.equal(otpApi.pickOtp([item("unmatched", { site_match: false })], target, now), null);
  assert.equal(otpApi.pickOtp([item("unmarked", { site_match: undefined })], target, now), null);
  assert.equal(otpApi.pickOtp([item("expired", { expires_at_ms: now - 1 })], target, now), null);
  assert.equal(
    otpApi.pickOtp([item("unmatched", { site_match: false }), item("best"), item("next")], target, now).id,
    "best",
  );
  assert.equal(otpApi.pickOtp([item("six digits")], grid4, now), null);

  // Muted domain matches exact and subdomains
  assert.equal(otpApi.isDomainMuted("login.example.com", ["example.com"]), true);
  assert.equal(otpApi.isDomainMuted("example.com", ["www.example.com"]), true);
  assert.equal(otpApi.isDomainMuted("otherexample.com", ["example.com"]), false);
});

test("framework-safe filling populates single inputs and 4/6-box split grids via native setter + events + paste fallback", () => {
  const doc = createMockDocument();

  // Single controlled React-like input with _valueTracker
  const single = new MockInputElement({ type: "text", autocomplete: "one-time-code" }, doc);
  let trackedValue = null;
  single._valueTracker = {
    setValue(v) {
      trackedValue = v;
    },
  };
  const singleRes = otpApi.fillOtpTarget(otpApi.detectOtpTarget(single), "G-482 910");
  assert.equal(singleRes.filled, true);
  assert.equal(singleRes.value, "482910");
  assert.equal(single.value, "482910");
  assert.equal(single.nativeSetterCalls, 1);
  assert.equal(trackedValue, "");
  assert.deepEqual(
    single.dispatchedEvents.map((e) => e.type),
    ["input", "change"],
  );
  assert.equal(single.dispatchedEvents[0].bubbles, true);

  // 6-box split OTP grid
  const grid6 = new MockElement("div", { "aria-label": "Verification code" }, doc);
  const boxes6 = Array.from({ length: 6 }, () => new MockInputElement({ maxlength: "1" }, doc));
  grid6.append(...boxes6);
  doc.body.append(grid6);

  const target6 = otpApi.detectOtpTarget(boxes6[0]);
  const res6 = otpApi.fillOtpTarget(target6, "482-910");
  assert.equal(res6.filled, true);
  assert.equal(res6.count, 6);
  assert.deepEqual(
    boxes6.map((b) => b.value),
    ["4", "8", "2", "9", "1", "0"],
  );
  for (const box of boxes6) {
    assert.deepEqual(
      box.dispatchedEvents.map((e) => e.type),
      ["input", "change", "keyup"],
    );
  }
  assert.equal(doc.activeElement, boxes6[5]);

  // 4-box split OTP grid
  const grid4 = new MockElement("div", { "aria-label": "Verification code" }, doc);
  const boxes4 = Array.from({ length: 4 }, () => new MockInputElement({ maxlength: "1" }, doc));
  grid4.append(...boxes4);
  doc.body.append(grid4);

  const res4 = otpApi.fillOtpTarget(otpApi.detectOtpTarget(boxes4[0]), "9042");
  assert.equal(res4.filled, true);
  assert.equal(res4.count, 4);
  assert.deepEqual(
    boxes4.map((b) => b.value),
    ["9", "0", "4", "2"],
  );
  assert.equal(doc.activeElement, boxes4[3]);

  // Paste-only custom grid fallback when box 1 rejects direct value assignment
  const pasteGrid = new MockElement("div", { "aria-label": "Verification code" }, doc);
  const pasteBoxes = Array.from({ length: 4 }, () => new MockInputElement({ maxlength: "1" }, doc));
  pasteBoxes[1].addEventListener("input", () => {
    pasteBoxes[1]._nativeValue = ""; // simulate framework reverting direct box set
  });
  let pastedText = "";
  pasteBoxes[0].addEventListener("paste", (evt) => {
    pastedText = evt.clipboardData?.getData("text/plain") || "";
  });
  pasteGrid.append(...pasteBoxes);
  doc.body.append(pasteGrid);

  otpApi.fillOtpTarget(otpApi.detectOtpTarget(pasteBoxes[0]), "1357");
  assert.equal(pastedText, "1357");
});

test("a delayed countdown cannot fill an expired code", async () => {
  const doc = createMockDocument("github.com");
  const input = new MockInputElement({ type: "text", autocomplete: "one-time-code" }, doc);
  doc.body.append(input);
  const otp = { id: "expiring", expires_at_ms: Date.now() + 60_000, otp_info: { code: "482910" } };
  let consumed = false;
  const chip = otpApi.createChipController(doc, doc.defaultView, {
    consumeOtp: async () => { consumed = true; },
  });
  try {
    chip.render(otpApi.detectOtpTarget(input), otp, {});
    assert.equal(chip.isVisible(), true);
    otp.expires_at_ms = Date.now() - 1;
    await chip.acceptOtp();
    assert.equal(chip.isVisible(), false);
    assert.equal(input.value, "");
    assert.equal(consumed, false);
  } finally {
    chip.hide();
  }
});

test("Shadow DOM floating inline chip renders isolated UI, leaves Enter to the page, fills on Paste, and handles Dismiss/Mute", async (t) => {
  const doc = createMockDocument("github.com");
  const input = new MockInputElement({ type: "text", autocomplete: "one-time-code" }, doc);
  doc.body.append(input);

  const consumed = [];
  const dismissed = [];
  let mutedCount = 0;

  const otp = {
    id: "otp-gh-1",
    site_match: true,
    origin_device_name: "Galaxy S24",
    expires_at_ms: Date.now() + 240_000,
    otp_info: {
      code: "482910",
      normalized_code: "482910",
      service_name: "GitHub",
      domain_hint: "github.com",
    },
  };

  let settings = {
    enabled: true,
    burnAfterPaste: true,
    maskByDefault: false,
    mutedDomains: [],
  };

  const session = otpApi.initContentOtp(doc, doc.defaultView, {
    async getActiveOtps() {
      return { ok: true, items: [otp], settings };
    },
    async consumeOtp(id, burn) {
      consumed.push({ id, burn });
    },
    async dismissOtp(id, suppress) {
      dismissed.push({ id, suppress });
    },
    async muteCurrentSite() {
      mutedCount += 1;
      settings = { ...settings, mutedDomains: ["github.com"] };
    },
  });

  t.after(() => session.destroy());
  await session.handleTargetInteraction(input);
  assert.equal(session.chip.isVisible(), true);
  const shadow = session.chip.getShadowRoot();
  assert.ok(shadow);
  assert.ok(shadow.textContent.includes("482 910"));
  assert.ok(shadow.textContent.includes("Code for github.com · GitHub · from Galaxy S24"));

  // Escape closes the chip cleanly
  doc.dispatchEvent({ type: "keydown", key: "Escape", target: input, preventDefault() {} });
  assert.equal(session.chip.isVisible(), false);

  // Enter in an empty code field belongs to the page's own form.
  await session.handleTargetInteraction(input);
  assert.equal(session.chip.isVisible(), true);
  let prevented = false;
  doc.dispatchEvent({ type: "keydown", key: "Enter", target: input, isTrusted: true, preventDefault() { prevented = true; } });
  await Promise.resolve();
  assert.equal(prevented, false);
  assert.equal(input.value, "");
  assert.deepEqual(consumed, []);

  // The down arrow moves focus to the chip's Paste button.
  const paste = session.chip
    .getShadowRoot()
    .querySelectorAll("button")
    .find((b) => b.className === "paste-btn");
  doc.dispatchEvent({ type: "keydown", key: "ArrowDown", target: input, preventDefault() {} });
  assert.equal(doc.activeElement, paste);
  paste.dispatchEvent({ type: "click", isTrusted: true });
  await Promise.resolve();
  assert.equal(input.value, "482910");
  assert.equal(session.chip.isVisible(), false);
  assert.deepEqual(consumed, [{ id: "otp-gh-1", burn: true }]);
  input.value = "";

  // Mask mode + Not a code dismiss
  settings = { enabled: true, burnAfterPaste: false, maskByDefault: true, mutedDomains: [] };
  await session.handleTargetInteraction(input);
  assert.ok(session.chip.getShadowRoot().textContent.includes("••• •••"));
  const notOtpBtn = session.chip
    .getShadowRoot()
    .querySelectorAll("button")
    .find((b) => b.textContent === "Not a code");
  assert.ok(notOtpBtn);
  notOtpBtn.dispatchEvent({ type: "click" });
  await Promise.resolve();
  assert.equal(session.chip.isVisible(), false);
  assert.deepEqual(dismissed, [{ id: "otp-gh-1", suppress: false }]);

  // Mute site prevents subsequent chip popups on that hostname
  await session.handleTargetInteraction(input);
  const muteBtn = session.chip
    .getShadowRoot()
    .querySelectorAll("button")
    .find((b) => b.textContent === "Mute site");
  assert.ok(muteBtn);
  muteBtn.dispatchEvent({ type: "click" });
  await Promise.resolve();
  assert.equal(mutedCount, 1);
  await session.handleTargetInteraction(input);
  assert.equal(session.chip.isVisible(), false);

  session.destroy();
});

test("background.js handles get_active_otps caching, domain ranking, consume_otp, dismiss_otp, and OTP settings", async () => {
  const bgSource = fs.readFileSync(path.join(extDir, "background.js"), "utf8");
  const localStore = {};
  const sessionStore = {};
  const nativeCalls = [];
  let messageListener = null;

  const mockChrome = {
    runtime: {
      id: "unisync-test-ext",
      lastError: null,
      getManifest: () => ({ version: "0.5.2" }),
      onMessage: {
        addListener(fn) {
          messageListener = fn;
        },
      },
      sendNativeMessage(host, msg, cb) {
        nativeCalls.push({ host, msg });
        if (msg.op === "ping" || msg.type === "ping") {
          cb(host === "org.unisync.host" ? { ok: true, data: { pong: true, desktop_active: true } } : null);
          return;
        }
        if (msg.op === "active_otps") {
          cb({
            ok: true,
            data: [
              {
                id: "desk-otp-1",
                preview_text: "482910",
                origin_device_name: "Galaxy S24",
                created_ms: Date.now() - 2000,
                expires_at_ms: Date.now() + 240_000,
                otp_info: {
                  code: "482910",
                  normalized_code: "482910",
                  service_name: "GitHub",
                  domain_hint: "github.com",
                  channel: "sms",
                  confidence: 96,
                },
                smart_lens: "codes",
              },
              {
                id: "desk-otp-expired",
                preview_text: "000000",
                origin_device_name: "Galaxy S24",
                created_ms: Date.now() - 500_000,
                expires_at_ms: Date.now() - 10_000,
                otp_info: {
                  code: "000000",
                  normalized_code: "000000",
                  service_name: "Old",
                  domain_hint: "github.com",
                  channel: "sms",
                  confidence: 90,
                },
                smart_lens: "codes",
              },
            ],
          });
          return;
        }
        if (msg.op === "consume_otp") {
          cb({ ok: true, data: { consumed: true, burned: Boolean(msg.burn) } });
          return;
        }
        if (msg.op === "dismiss_otp") {
          cb({ ok: true, data: { dismissed: true } });
          return;
        }
        cb({ ok: false, error: "unsupported" });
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
  vm.runInNewContext(fs.readFileSync(path.join(extDir, "psl.js"), "utf8"), sandbox);
  vm.runInNewContext(bgSource, sandbox, { filename: "background.js" });

  const invoke = (msg) =>
    new Promise((resolve) => {
      messageListener(msg, { id: "unisync-test-ext" }, resolve);
    });

  // Probe desktop host first
  const probeRes = await invoke({ type: "PROBE_DESKTOP", force: true });
  assert.equal(probeRes.desktopActive, true);

  // First get_active_otps queries native host & filters expired OTP
  const first = await invoke({ type: "get_active_otps", hostname: "github.com" });
  assert.equal(first.ok, true);
  assert.equal(first.cached, false);
  assert.equal(first.items.length, 1);
  assert.equal(first.items[0].id, "desk-otp-1");
  assert.equal(first.items[0].otp_info.normalized_code, "482910");

  // Second get_active_otps within TTL hits fast in-memory cache (< 20ms, zero native host round-trip)
  const nativeCountBefore = nativeCalls.length;
  const t0 = performance.now();
  const second = await invoke({ type: "get_active_otps", hostname: "login.github.com" });
  const elapsedMs = performance.now() - t0;
  assert.equal(second.cached, true);
  assert.equal(nativeCalls.length, nativeCountBefore);
  assert.ok(elapsedMs < 20, `expected <20ms cached response, got ${elapsedMs}ms`);

  // Settings persistence + mute/unmute domain
  const updated = await invoke({
    type: "set_otp_settings",
    settings: { enabled: true, burnAfterPaste: true, maskByDefault: true },
  });
  assert.equal(updated.settings.burnAfterPaste, true);
  assert.equal(updated.settings.maskByDefault, true);

  const muted = await invoke({ type: "mute_otp_domain", domain: "https://www.Example.COM/login" });
  assert.deepEqual([...muted.settings.mutedDomains], ["example.com"]);
  const unmuted = await invoke({ type: "unmute_otp_domain", domain: "example.com" });
  assert.deepEqual([...unmuted.settings.mutedDomains], []);

  // consume_otp & dismiss_otp forward to native host and invalidate cache
  const cons = await invoke({ type: "consume_otp", item_id: "desk-otp-1", burn: true });
  assert.equal(cons.ok, true);
  assert.equal(cons.burned, true);
  assert.ok(nativeCalls.some((c) => c.msg.op === "consume_otp" && c.msg.burn === true));

  const dism = await invoke({ type: "dismiss_otp", item_id: "desk-otp-1", suppress_sender: true });
  assert.equal(dism.ok, true);
  assert.ok(nativeCalls.some((c) => c.msg.op === "dismiss_otp" && c.msg.suppress_sender === true));
});

test("extension clipboard.js classifies all 6 Smart Views and local OTPs accurately", () => {
  assert.deepEqual(
    [...smartLenses],
    ["codes", "notes", "web_contacts", "dev_design", "media", "files"],
  );

  const otpClip = clip("Your GitHub verification code is 519284. Valid for 10 minutes.");
  assert.equal(classifySmartLens(otpClip), "codes");
  assert.equal(otpClip.otpInfo?.normalizedCode, "519284");
  assert.equal(otpClip.otpInfo?.serviceName, "GitHub");
  assert.equal(otpClip.otpInfo?.domainHint, "github.com");
  assert.equal(formatOtpCode(otpClip.otpInfo.normalizedCode), "519 284");
  assert.equal(maskOtpCode(otpClip.otpInfo.normalizedCode), "••• •••");
  assert.equal(isOtpExpired(otpClip, Date.now()), false);

  const noteClip = clip("Meeting agenda for tomorrow");
  assert.equal(classifySmartLens(noteClip), "notes");

  const richClip = clip("<p><strong>Formatted</strong> note</p>", "html");
  assert.equal(classifySmartLens(richClip), "notes");

  const linkClip = clip("https://unisync.org/docs");
  assert.equal(classifySmartLens(linkClip), "web_contacts");

  const emailClip = clip("Contact alice@unisync.org for access");
  assert.equal(classifySmartLens(emailClip), "web_contacts");
  assert.ok(
    detectEntities(emailClip).some(
      (e) => e.kind === "email" && e.actionUrl === "mailto:alice@unisync.org",
    ),
  );

  const colorClip = clip("#4B48E0");
  assert.equal(classifySmartLens(colorClip), "dev_design");

  const uuidClip = clip("550e8400-e29b-41d4-a716-446655440000");
  assert.equal(classifySmartLens(uuidClip), "dev_design");

  const imgClip = clip("screenshot.png", "image");
  assert.equal(classifySmartLens(imgClip), "media");

  const fClip = clip("report.pdf", "file");
  assert.equal(classifySmartLens(fClip), "files");

  // Reject hex colors and dollar amounts from OTP detector
  assert.equal(detectLocalOtp("#482910"), undefined);
  assert.equal(detectLocalOtp("$482910"), undefined);
});

test("clean URL strips ?utm_* and tracking params while preserving functional query params and hash", () => {
  const dirty =
    "https://linear.app/changelog?utm_source=newsletter&utm_medium=email&utm_campaign=v2&fbclid=abc123&page=2&sort=recent#release-notes";
  const res = stripTrackingParams(dirty);
  assert.equal(res.cleaned, true);
  assert.equal(res.removedCount, 4);
  assert.deepEqual(res.removedParams, ["utm_source", "utm_medium", "utm_campaign", "fbclid"]);
  assert.equal(res.url, "https://linear.app/changelog?page=2&sort=recent#release-notes");
  assert.equal(cleanUrl(dirty), "https://linear.app/changelog?page=2&sort=recent#release-notes");

  // Clean URL with no tracking params stays untouched
  const alreadyClean = "https://github.com/prabeshbhetwal/unisync?tab=readme#top";
  const unchanged = stripTrackingParams(alreadyClean);
  assert.equal(unchanged.cleaned, false);
  assert.equal(unchanged.removedCount, 0);
  assert.equal(unchanged.url, alreadyClean);

  // URL with only tracking params removes '?' cleanly
  const onlyTracking = "https://unisync.org/docs?utm_source=twitter&gclid=xyz999";
  assert.equal(cleanUrl(onlyTracking), "https://unisync.org/docs");

  // Non-HTTP input returns safely without throwing
  const nonHttp = stripTrackingParams("not a url");
  assert.equal(nonHttp.cleaned, false);
  assert.equal(nonHttp.url, "not a url");

  // Quick action switches dynamically for dirty vs clean URLs, colors, JSON, and OTPs
  assert.equal(getPrimaryQuickAction(clip(dirty)).id, "copy-clean-url");
  assert.equal(getPrimaryQuickAction(clip(alreadyClean)).id, "copy");
  assert.equal(getPrimaryQuickAction(clip("#245EE2")).id, "copy-hex");
  assert.equal(colorCssVar("#245EE2"), "--color-swatch: #245EE2;");
  assert.equal(prettifyJson('{"a":1,"b":[2,3]}'), '{\n  "a": 1,\n  "b": [\n    2,\n    3\n  ]\n}');
});

test("receipt badge state derivation covers local, online, limit, and all Circle states", () => {
  // 1. Local only
  const localItem = clip("Local scratch note", "text", "Browser", false);
  const localReceipt = deriveReceiptState(localItem, {
    relayConnected: false,
    desktopActive: false,
  });
  assert.equal(localReceipt.state, "local");
  assert.equal(localReceipt.shortLabel, "This browser");
  assert.equal(localReceipt.devices.length, 1);

  // 2. Online peers acked, sleeping device queued
  const partialAck = {
    ...localItem,
    ackedPeerIds: ["MacBook Pro", "Pixel 9"],
    circlePeerCount: 4,
  };
  const onlineReceipt = deriveReceiptState(partialAck);
  assert.equal(onlineReceipt.state, "online");
  assert.equal(onlineReceipt.shortLabel, "2/4 online");
  assert.ok(onlineReceipt.detail.includes("2 not yet confirmed"));

  // 3. Held above auto-sync limit (lazy metadata-only file)
  const lazyFile = {
    ...clip("release-notes-v2.4.pdf", "file", "Circle · PrabeshPC", false),
    lazy: true,
    sizeBytes: 14_200_000,
  };
  const limitReceipt = deriveReceiptState(lazyFile, { relayConnected: true });
  assert.equal(limitReceipt.state, "limit");
  assert.ok(limitReceipt.shortLabel.includes("Lazy"));
  assert.ok(limitReceipt.devices.some((d) => d.state === "limit"));

  // 4. 100% of Circle confirmed receipt
  const fullAck = {
    ...localItem,
    ackedPeerIds: ["MacBook Pro", "PrabeshPC", "Pixel 9"],
    circlePeerCount: 3,
  };
  const allReceipt = deriveReceiptState(fullAck);
  assert.equal(allReceipt.state, "all");
  assert.equal(allReceipt.shortLabel, "3/3 Circle");

  // 5. A clip read from the desktop is only known to be on the desktop
  const desktopOtp = {
    ...clip("Your GitHub verification code is 842910"),
    fromDesktop: true,
  };
  const deskReceipt = deriveReceiptState(desktopOtp, { desktopActive: true });
  assert.equal(deskReceipt.label, "Held by UniSync Desktop");
  assert.equal(deskReceipt.state, "online");
});
