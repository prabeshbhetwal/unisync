const extension = globalThis.browser ?? globalThis.chrome;
import {
  bytes,
  captureDisplaySpace,
  classify,
  classifySmartLens,
  clipHeadline,
  colorContrast,
  colorCssVar,
  copyClip,
  copyDesktopText,
  decodeJwtPreview,
  deriveReceiptState,
  detectEntities,
  detectLocalOtp,
  download,
  extractTabDomain,
  fileClip,
  formatOtpCode,
  formatOtpCountdown,
  formats,
  getPrimaryQuickAction,
  httpUrl,
  inferBrowserSpace,
  isOtpExpired,
  itemSpace,
  language,
  maskOtpCode,
  middleTruncate,
  needsDesktopText,
  normalizeOtpInfo,
  normalizeSpace,
  normalizeSpaceFilter,
  plain,
  prettifyJson,
  readClipboard,
  stripTrackingParams,
  transferred,
} from "./clipboard.js";

import { initAppearance } from "./appearance.js";
import {
  createContentKindIcon,
  createSolarIcon,
  createSpaceGlyph,
  ensureSolarSprite,
} from "./icons.js";

const $ = (id) => document.getElementById(id);

const filters = {
  all: "All",
  codes: "Codes",
  text: "Text",
  url: "Links",
  image: "Images",
  file: "Files",
  code: "Code",
  color: "Colors",
};
const [primaryFilters, overflowFilters] = [
  Object.keys(filters).slice(0, 5),
  Object.keys(filters).slice(5),
];
const contentFilter = (item) =>
  (item.smartLens || classifySmartLens(item)) === "codes" ? "codes"
    : item.kind === "html" ? "text" : item.kind;

let filter = "all",
  pinnedOnly = false,
  spaceFilter = "all",
  spaceSettings = {
    browserProfileHint: "",
    defaultSpace: "auto",
    spaceFilter: "all",
  },
  activeTabDomain = "",
  localItems = [],
  desktopItems = [],
  desktopOtps = [],
  all = [],
  visible = [],
  cursor = "",
  expandedId = "",
  receiptOpenId = "",
  linked = false,
  desktopSpacesEnabled = null,
  desktopWorkSafe = null,
  hadActiveUndo = false,
  otpSettings = {
    enabled: true,
    burnAfterPaste: false,
    maskByDefault: false,
    mutedDomains: [],
  };

const revealedOtpIds = new Set();
const activeColorFmtById = new Map();
// Keep successful actions for this popup's lifetime. A late list can still
// contain useful, unrelated clips as well as the old OTP.
const desktopOtpActions = new Map();
let desktopListRequest = 0;
let desktopOtpRequest = 0;
let toastTimer, searchTimer;
let armedBurn = "";

function notice(id, text) {
  const node = $(id);
  if (!node) return;
  node.textContent = text;
  node.hidden = !text;
}

const el = (tag, css, text) => {
  const n = document.createElement(tag);
  if (css) n.className = css;
  if (text !== undefined && text !== null && text !== "") n.textContent = text;
  return n;
};

function makeReceiptSvg(state) {
  if (state === "limit") {
    return createSolarIcon("download-minimalistic", { size: 9, weight: "Linear" });
  }
  if (state === "local") {
    return createSolarIcon("check", { size: 9, weight: "Linear" });
  }
  return createSolarIcon("check-read", { size: 10, weight: "Linear" });
}

function formatAge(timestamp, now) {
  const mins = Math.max(0, Math.floor((now - timestamp) / 60000));
  if (mins < 1) return "now";
  if (mins < 60) return mins + "m";
  if (mins < 1440) return Math.floor(mins / 60) + "h";
  return new Date(timestamp).toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
  });
}

function announce(text) {
  const live = $("sr-live");
  if (!live) return;
  live.textContent = "";
  requestAnimationFrame(() => {
    live.textContent = text;
  });
}

function toast(message) {
  $("toast").textContent = message;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => ($("toast").textContent = ""), 3200);
}

function guard(fn) {
  return (...args) =>
    Promise.resolve()
      .then(() => fn(...args))
      .catch((err) => toast(err?.message || String(err)));
}

function sendRuntimeMessage(payload) {
  if (typeof globalThis.browser?.runtime?.sendMessage === "function") {
    return globalThis.browser.runtime.sendMessage(payload);
  }
  return new Promise((resolve, reject) => {
    extension.runtime.sendMessage(payload, (reply) => {
      const err = extension.runtime.lastError;
      if (err) reject(new Error(err.message || String(err)));
      else resolve(reply);
    });
  });
}

async function detectActiveTabDomain() {
  try {
    if (typeof globalThis.browser?.tabs?.query === "function") {
      const tabs = await globalThis.browser.tabs.query({ active: true, currentWindow: true });
      return extractTabDomain(tabs?.[0]?.url) || "";
    }
    if (typeof extension?.tabs?.query === "function") {
      const tabs = await new Promise((resolve) => {
        try {
          const maybePromise = extension.tabs.query(
            { active: true, currentWindow: true },
            (result) => {
              if (extension.runtime?.lastError) resolve([]);
              else resolve(Array.isArray(result) ? result : []);
            },
          );
          if (maybePromise && typeof maybePromise.then === "function") {
            maybePromise.then(
              (res) => resolve(Array.isArray(res) ? res : []),
              () => resolve([]),
            );
          }
        } catch {
          resolve([]);
        }
      });
      return extractTabDomain(tabs?.[0]?.url) || "";
    }
  } catch {
    /* activeTab unavailable */
  }
  return "";
}

function resolveCaptureContext() {
  const explicitSpace =
    spaceFilter === "personal" || spaceFilter === "work"
      ? spaceFilter
      : spaceSettings.defaultSpace === "personal" || spaceSettings.defaultSpace === "work"
        ? spaceSettings.defaultSpace
        : undefined;
  const inferredSpace = inferBrowserSpace({
    explicitSpace,
    defaultSpace: spaceSettings.defaultSpace,
    browserProfileHint: spaceSettings.browserProfileHint,
    tabDomain: activeTabDomain || undefined,
  });
  return {
    explicitSpace,
    inferredSpace,
    browserProfileHint: spaceSettings.browserProfileHint || undefined,
    tabDomain: activeTabDomain || undefined,
  };
}

function spacesVisible() {
  return !(linked && desktopSpacesEnabled === false);
}

function resolveBrowserSaveSpace(ctx = resolveCaptureContext()) {
  if (!spacesVisible()) return "personal";
  if (linked && desktopWorkSafe === true) return "work";
  return normalizeSpace(ctx.inferredSpace, "personal");
}

function renderSpaceBar() {
  const bar = $("space-bar");
  const showSpaces = spacesVisible();
  if (!showSpaces && spaceFilter !== "all") {
    spaceFilter = "all";
  }
  if (bar) {
    bar.hidden = !showSpaces;
    for (const btn of bar.querySelectorAll("[data-space]")) {
      const active = btn.dataset.space === spaceFilter;
      btn.setAttribute("aria-pressed", String(active));
    }
  }
  const workUse = $("space-work-icon")?.querySelector("use");
  if (workUse) {
    workUse.setAttribute(
      "href",
      spaceFilter === "work"
        ? "#solar-case-minimalistic-duotone"
        : "#solar-case-minimalistic-linear",
    );
  }
  const ctx = resolveCaptureContext();
  const targetSpace = captureDisplaySpace({ ...ctx, linked, desktopWorkSafe });
  const targetSpaceLabel = { personal: "Personal", work: "Work", auto: "Auto" }[targetSpace];
  const browserSpace = resolveBrowserSaveSpace(ctx);
  const browserSpaceLabel = browserSpace === "work" ? "Work" : "Personal";
  const captureBtn = $("capture");
  const captureBadge = $("capture-space-badge");
  if (captureBadge) {
    captureBadge.hidden = !showSpaces;
    captureBadge.textContent = targetSpaceLabel;
    captureBadge.classList.toggle("is-work", targetSpace === "work");
    captureBadge.classList.toggle("is-personal", targetSpace === "personal");
  }
  if (captureBtn) {
    const captureLabel = !showSpaces
      ? linked
        ? "Capture clipboard (text to Desktop; images in this browser)"
        : "Capture clipboard"
      : linked
        ? targetSpace === "auto"
          ? `Capture clipboard (text via Desktop routing; images to ${browserSpaceLabel} in this browser)`
          : `Capture clipboard to ${targetSpaceLabel} (text to Desktop; images in this browser)`
        : `Capture clipboard to ${browserSpaceLabel}`;
    captureBtn.title = captureLabel;
    captureBtn.setAttribute("aria-label", captureLabel);
  }
  const metaEl = $("space-context-meta");
  const labelEl = $("space-context-label");
  if (metaEl && labelEl) {
    metaEl.classList.toggle("ctx-work", ctx.inferredSpace === "work");
    metaEl.classList.toggle("ctx-personal", ctx.inferredSpace !== "work");
    const pieces = [];
    if (ctx.browserProfileHint) pieces.push(ctx.browserProfileHint);
    if (ctx.tabDomain) pieces.push(ctx.tabDomain);
    labelEl.textContent = pieces.length
      ? pieces.join(" · ")
      : targetSpaceLabel;
    const details = [
      `Capture Space: ${targetSpaceLabel}`,
      ctx.browserProfileHint ? `Profile hint: ${ctx.browserProfileHint}` : null,
      ctx.tabDomain ? `Tab domain: ${ctx.tabDomain}` : null,
    ]
      .filter(Boolean)
      .join(" | ");
    metaEl.title = details;
  }
}

/** CSP-safe data URL -> Blob decoder (no fetch("data:...") required). */
function dataUrlToBlob(dataUrl) {
  if (!dataUrl || typeof dataUrl !== "string") return undefined;
  const comma = dataUrl.indexOf(",");
  if (comma < 0) return undefined;
  const header = dataUrl.slice(0, comma);
  const body = dataUrl.slice(comma + 1);
  const mimeMatch = header.match(/^data:([^;]+)/i);
  const mime = mimeMatch ? mimeMatch[1] : "application/octet-stream";
  if (/;base64$/i.test(header)) {
    const raw = atob(body);
    const bytesArr = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) bytesArr[i] = raw.charCodeAt(i);
    return new Blob([bytesArr], { type: mime });
  }
  return new Blob([decodeURIComponent(body)], { type: mime });
}

function enrichItem(raw, fromDesktop = false) {
  const kind = raw.kind || classify(raw.text || raw.preview_text || "");
  const existingOtp = normalizeOtpInfo(raw.otpInfo || raw.otp_info);
  let otpInfo = existingOtp;
  let expiresAtMs = raw.expiresAtMs ?? raw.expires_at_ms;
  if (!otpInfo && !raw.otpDismissed && !fromDesktop && (kind === "text" || kind === "code")) {
    const detected = detectLocalOtp(raw.text || "", {
      channel: "clipboard",
      now: raw.createdAt ?? raw.created ?? Date.now(),
    });
    if (detected) {
      otpInfo = detected.otpInfo;
      expiresAtMs = expiresAtMs || detected.expiresAtMs;
    }
  }
  const createdAt = raw.createdAt ?? raw.created ?? raw.created_ms ?? Date.now();
  const updatedAt = raw.updatedAt ?? raw.updated ?? raw.updated_ms ?? createdAt;
  const normalized = {
    ...raw,
    kind: otpInfo ? "text" : kind,
    text: raw.text ?? raw.preview_text ?? otpInfo?.code ?? "",
    source: raw.source ?? raw.origin_device_name ?? (fromDesktop ? "UniSync Desktop" : "Browser"),
    space: itemSpace(raw),
    createdAt,
    updatedAt,
    copiedAt: raw.copied_ms ?? raw.copiedAt ?? createdAt,
    otpInfo: raw.otpDismissed ? undefined : otpInfo,
    expiresAtMs: raw.otpDismissed ? undefined : expiresAtMs,
    fromDesktop: Boolean(fromDesktop || raw.fromDesktop),
  };
  normalized.smartLens = classifySmartLens(normalized);
  return normalized;
}

function rebuildAllItems() {
  const now = Date.now();
  const merged = [];
  const seenIds = new Set();
  const seenOtpCodes = new Set();

  for (const desk of desktopOtps) {
    const item = enrichItem(desk, true);
    if (!item.otpInfo || isOtpExpired(item, now)) continue;
    if (seenIds.has(item.id)) continue;
    seenIds.add(item.id);
    if (item.otpInfo.normalizedCode) seenOtpCodes.add(item.otpInfo.normalizedCode);
    merged.push(item);
  }

  for (const deskClip of desktopItems) {
    const item = enrichItem(deskClip, true);
    if (seenIds.has(item.id)) continue;
    if (item.otpInfo) {
      if (isOtpExpired(item, now)) continue;
      if (item.otpInfo.normalizedCode && seenOtpCodes.has(item.otpInfo.normalizedCode)) continue;
      if (item.otpInfo.normalizedCode) seenOtpCodes.add(item.otpInfo.normalizedCode);
    }
    seenIds.add(item.id);
    merged.push(item);
  }

  for (const loc of localItems) {
    const item = enrichItem(loc, false);
    if (seenIds.has(item.id)) continue;
    if (item.otpInfo) {
      if (isOtpExpired(item, now)) continue;
      if (item.otpInfo.normalizedCode && seenOtpCodes.has(item.otpInfo.normalizedCode)) continue;
    }
    seenIds.add(item.id);
    merged.push(item);
  }

  merged.sort(
    (a, b) =>
      Number(Boolean(b.pinned)) - Number(Boolean(a.pinned)) ||
      b.copiedAt - a.copiedAt ||
      (b.copied_logical ?? 0) - (a.copied_logical ?? 0),
  );
  all = merged;
}

function reconcileDesktopOtps() {
  desktopOtps = desktopOtps.filter(item => !desktopOtpActions.has(item.id));
  desktopItems = desktopItems.filter(item => desktopOtpActions.get(item.id) !== "burn");
  desktopItems = desktopItems.map(item =>
    desktopOtpActions.get(item.id) === "dismiss"
      ? { ...item, otpInfo: undefined, otp_info: undefined, expiresAtMs: undefined, expires_at_ms: undefined, otpDismissed: true }
      : item,
  );
}

function recordOtpAction(item, action) {
  if (desktopOtpActions.get(item.id) !== "burn") desktopOtpActions.set(item.id, action);
  revealedOtpIds.delete(item.id);
  if (action === "burn" && expandedId === item.id) expandedId = "";
  reconcileDesktopOtps();
}

async function refreshDesktopOtps(force = false) {
  const request = ++desktopOtpRequest;
  try {
    const res = await sendRuntimeMessage({ type: "get_active_otps", force });
    if (request !== desktopOtpRequest) return;
    if (res?.settings) otpSettings = { ...otpSettings, ...res.settings };
    if (typeof res?.desktopActive === "boolean" && res.desktopActive !== linked) {
      updateDesktopConnection(res);
    }
    desktopOtps = Array.isArray(res?.items) ? res.items.filter((i) => i.fromDesktop) : [];
    reconcileDesktopOtps();
    rebuildAllItems();
    render();
  } catch {
    /* keep existing local state */
  }
}

async function refreshDesktopClips(force = false) {
  const request = ++desktopListRequest;
  if (!linked && !force) {
    desktopItems = [];
    return;
  }
  try {
    const res = await sendRuntimeMessage({
      type: "NATIVE_LIST",
      space: spaceFilter,
      limit: 50,
      force,
    });
    if (request !== desktopListRequest) return;
    notice(
      "desktop-notice",
      res?.listFailed
        ? "Couldn't load desktop clips. Open UniSync Desktop to see them."
        : res?.omitted
          ? `${res.omitted} more ${res.omitted === 1 ? "item is" : "items are"} in UniSync Desktop.`
          : res?.truncated
            ? "More items are in UniSync Desktop. Showing the newest here."
            : "",
    );
    if (Array.isArray(res?.items)) {
      desktopItems = res.items;
      reconcileDesktopOtps();
      rebuildAllItems();
      render();
    }
  } catch {
    /* keep existing items */
  }
}

async function message(type, extra = {}) {
  const r = await sendRuntimeMessage({ type, ...extra });
  if (r?.vaultCorrupted) {
    $("vault-recovery").hidden = false;
    $("vault-recovery-text").textContent =
      r.error || "Your saved clips could not be unlocked.";
    throw Error(r.error || "Encrypted vault unavailable.");
  }
  if (!r || r.error) throw Error(r?.error || "Browser storage unavailable.");
  $("vault-recovery").hidden = true;
  if (typeof r.corrupted === "number") {
    notice(
      "vault-notice",
      r.corrupted
        ? `${r.corrupted} saved ${r.corrupted === 1 ? "clip" : "clips"} could not be decrypted and ${r.corrupted === 1 ? "is" : "are"} not shown. Nothing was deleted.`
        : "",
    );
  }
  if (r.items) {
    localItems = r.items;
    rebuildAllItems();
    render();
  }
  return r;
}

function appearance(open, restoreFocus = true) {
  $("preferences").hidden = !open;
  $("appearance").setAttribute("aria-expanded", String(open));
  const useEl = $("appearance-icon")?.querySelector("use");
  if (useEl) {
    useEl.setAttribute("href", open ? "#solar-palette-duotone" : "#solar-palette-linear");
  }
  if (open) $("theme").focus();
  else if (restoreFocus) $("appearance").focus();
}
$("appearance").onclick = () => appearance($("preferences").hidden);
$("close-appearance").onclick = () => appearance(false);
$("open-options").onclick = () => {
  if (typeof extension.runtime.openOptionsPage === "function") {
    void extension.runtime.openOptionsPage();
  }
};
$("connect-desktop").onclick = () => {
  void extension.tabs.create({ url: extension.runtime.getURL("options.html#desktop-connection") });
};
$("reset-vault").onclick = guard(async () => {
  if (!window.confirm("Delete all clips saved in this browser?")) return;
  await message("RESET_VAULT");
  toast("Clips deleted");
});

function status() {
  const full = linked ? "Desktop connected" : navigator.onLine ? "This browser" : "Offline";
  const short = linked ? "Desktop" : navigator.onLine ? "Browser" : "Offline";
  const statusEl = $("status");
  statusEl.textContent = short;
  statusEl.title = full;
  statusEl.setAttribute("aria-label", full);
  statusEl.classList.toggle("linked", linked);
  $("host-notice").hidden = linked;
}
function updateDesktopConnection(probe) {
  const wasLinked = linked;
  linked = Boolean(probe?.desktopActive);
  if (!linked) {
    desktopSpacesEnabled = null;
    desktopWorkSafe = null;
  } else {
    if (typeof probe?.desktopSpacesEnabled === "boolean") {
      desktopSpacesEnabled = probe.desktopSpacesEnabled;
    } else if (probe && "desktopSpacesEnabled" in probe && probe.desktopSpacesEnabled === null) {
      desktopSpacesEnabled = null;
    }
    if (typeof probe?.desktopWorkSafe === "boolean") {
      desktopWorkSafe = probe.desktopWorkSafe;
    } else if (probe && "desktopWorkSafe" in probe && probe.desktopWorkSafe === null) {
      desktopWorkSafe = null;
    }
  }
  status();
  renderSpaceBar();
  if (linked && !wasLinked && typeof desktopSpacesEnabled !== "boolean") {
    void sendRuntimeMessage({ type: "PROBE_DESKTOP", force: true })
      .then((fresh) => {
        if (fresh && typeof fresh.desktopActive === "boolean") {
          updateDesktopConnection(fresh);
        }
      })
      .catch(() => {});
  }
}
window.addEventListener("offline", status);
window.addEventListener("online", status);

function setSpaceFilter(nextSpace) {
  const normalized = normalizeSpaceFilter(nextSpace);
  if (normalized === spaceFilter) return;
  spaceFilter = normalized;
  spaceSettings = { ...spaceSettings, spaceFilter: normalized };
  renderSpaceBar();
  render();
  void sendRuntimeMessage({
    type: "set_space_settings",
    settings: { spaceFilter: normalized },
  }).catch(() => {});
  if (linked) {
    void refreshDesktopClips(false);
  }
  announce(
    normalized === "all"
      ? "Showing Personal and Work spaces."
      : `Filtered to ${normalized === "work" ? "Work" : "Personal"} Space.`,
  );
}

for (const btn of document.querySelectorAll("#space-bar [data-space]")) {
  btn.addEventListener("click", () => setSpaceFilter(btn.dataset.space));
}

function chipAction(label, fn, extraClass = "") {
  const b = el("button", "chip-act" + (extraClass ? " " + extraClass : ""), label);
  b.type = "button";
  b.onclick = (e) => {
    e.stopPropagation();
    void guard(fn)();
  };
  return b;
}

function downloadItem(item) {
  const blob = dataUrlToBlob(item.data);
  download({ ...item, blob });
  toast("Download started");
}

async function copyRawValue(value, label, item, closeAfter = false) {
  await navigator.clipboard.writeText(value);
  if (item && !item.fromDesktop) {
    try {
      await message("PROMOTE_ITEM", { id: item.id });
    } catch {
      /* Clipboard write already succeeded. */
    }
  }
  toast(`${label} copied`);
  if (closeAfter) setTimeout(() => window.close(), 180);
}

async function copy(item, plainOnly = false, forceBurn = undefined) {
  if (item.desktopOnly) {
    toast(`Open UniSync Desktop to copy this ${item.kind}. The browser only receives its name.`);
    return;
  }
  if (!plainOnly && item.kind === "file") {
    downloadItem(item);
    return;
  }
  if (item.otpInfo && !item.otpDismissed) {
    const code = item.otpInfo.normalizedCode || item.otpInfo.code;
    const shouldBurn =
      typeof forceBurn === "boolean" ? forceBurn : Boolean(otpSettings.burnAfterPaste);
    await navigator.clipboard.writeText(code);
    cursor = item.id;
    let burnFailed = false;
    try {
      const res = await sendRuntimeMessage({
        type: "consume_otp",
        item_id: item.id,
        burn: shouldBurn,
        fromDesktop: Boolean(item.fromDesktop),
      });
      if (res?.items) localItems = res.items;
      if (!res?.ok || !res.consumed || (shouldBurn && !res.burned)) {
        burnFailed = shouldBurn;
      } else if (shouldBurn) {
        recordOtpAction(item, "burn");
      }
      rebuildAllItems();
      render();
    } catch {
      burnFailed = shouldBurn;
      /* Clipboard write succeeded */
    }
    toast(
      burnFailed
        ? "Code copied, but UniSync Desktop couldn’t delete it"
        : shouldBurn
          ? "Code copied and deleted"
          : "Verification code copied",
    );
    if (!burnFailed) setTimeout(() => window.close(), 220);
    return;
  }

  if (item.fromDesktop) {
    await copyDesktopText(item, sendRuntimeMessage);
  } else {
    const blob = dataUrlToBlob(item.data);
    await copyClip({ ...item, blob }, plainOnly);
  }
  cursor = item.id;
  if (!item.fromDesktop) {
    try {
      await message("PROMOTE_ITEM", { id: item.id });
    } catch {
      /* Clipboard write already succeeded. */
    }
  }
  toast(plainOnly ? "Copied plain text" : "Copied");
  setTimeout(() => window.close(), 180);
}

async function runQuickAction(item) {
  const qa = getPrimaryQuickAction(item);
  switch (qa.id) {
    case "copy-burn-otp":
      return copy(item, false, true);
    case "copy-clean-url": {
      const clean = stripTrackingParams(item.text);
      return copyRawValue(clean.url, "Clean URL", item, true);
    }
    case "copy-hex": {
      const c = formats(item.text);
      activeColorFmtById.set(item.id, "HEX");
      return copyRawValue(c.HEX, "HEX", item, true);
    }
    case "download":
      downloadItem(item);
      return;
    case "copy-json-pretty": {
      const pretty = prettifyJson(item.text);
      if (pretty) return copyRawValue(pretty, "Prettified JSON", item, true);
      return copy(item);
    }
    case "copy-plain":
      return copy(item, true);
    default:
      return copy(item);
  }
}

async function burnOtp(item) {
  const res = await sendRuntimeMessage({
    type: "consume_otp",
    item_id: item.id,
    burn: true,
    fromDesktop: Boolean(item.fromDesktop),
  });
  if (res?.items) localItems = res.items;
  if (!res?.ok || !res.consumed || !res.burned) {
    rebuildAllItems();
    render();
    throw Error(res?.error || "UniSync Desktop couldn’t delete the code.");
  }
  recordOtpAction(item, "burn");
  rebuildAllItems();
  render();
  announce("Verification code deleted.");
  toast("Code deleted");
}

async function dismissOtp(item) {
  const res = await sendRuntimeMessage({
    type: "dismiss_otp",
    item_id: item.id,
    suppress_sender: false,
    fromDesktop: Boolean(item.fromDesktop),
  });
  if (res?.items) localItems = res.items;
  if (!res?.ok || !res.dismissed) {
    rebuildAllItems();
    render();
    throw Error(res?.error || "Could not dismiss verification code on desktop.");
  }
  recordOtpAction(item, "dismiss");
  rebuildAllItems();
  render();
  announce("Marked as not a code.");
  toast("Marked as not a code");
}

function updateUndo() {
  const item = localItems
    .filter((i) => i.removedUntil > Date.now())
    .sort((a, b) => b.removedUntil - a.removedUntil)[0];
  $("undo-bar").hidden = !item;
  if (item) {
    hadActiveUndo = true;
    const secs = Math.max(0, Math.ceil((item.removedUntil - Date.now()) / 1000));
    const span = $("undo-bar").firstElementChild;
    span.textContent = "";
    span.append("Deleted · ");
    const secNode = el("span", "", secs + "s");
    secNode.setAttribute("aria-hidden", "true");
    span.append(secNode);
    $("undo").onclick = guard(async () => {
      await message("UNDO", { id: item.id });
      announce("Clip restored.");
    });
  } else if (hadActiveUndo) {
    hadActiveUndo = false;
    void message("PURGE_EXPIRED").catch(() => {});
  }
}

function tickOtpCountdowns() {
  const now = Date.now();
  let expiredAny = false;
  for (const item of all) {
    if (item.otpInfo && isOtpExpired(item, now)) {
      expiredAny = true;
      break;
    }
  }
  if (expiredAny) {
    rebuildAllItems();
    render();
    return;
  }
  for (const badge of document.querySelectorAll("[data-otp-expires]")) {
    const exp = Number(badge.dataset.otpExpires);
    if (!exp) continue;
    const remaining = exp - now;
    if (remaining <= 0) {
      rebuildAllItems();
      render();
      return;
    }
    badge.textContent = formatOtpCountdown(exp, now);
    badge.classList.toggle("urgent", remaining < 60_000);
  }
}

function updateSelectionInPlace(nextId) {
  cursor = nextId;
  const list = $("list");
  for (const li of list.children) {
    const isSel = li.dataset.id === cursor;
    li.classList.toggle("selected", isSel);
    const hit = li.querySelector(".card-hit");
    if (hit) hit.tabIndex = isSel ? 0 : -1;
  }
}

function toggleExpanded(id) {
  cursor = id;
  receiptOpenId = "";
  expandedId = expandedId === id ? "" : id;
  render();
}

function isOtpMasked(itemId) {
  const revealed = revealedOtpIds.has(itemId);
  return otpSettings.maskByDefault ? !revealed : revealed;
}

function matchesSpaceFilter(item) {
  if (spaceFilter === "all") return true;
  return itemSpace(item) === spaceFilter;
}

function renderFilterCounts() {
  const now = Date.now();
  const activeItems = all.filter(
    (i) => !i.removedUntil && !(i.otpInfo && isOtpExpired(i, now)) && matchesSpaceFilter(i),
  );
  const counts = {};
  for (const item of activeItems) {
    const key = contentFilter(item);
    counts[key] = (counts[key] ?? 0) + 1;
  }
  for (const btn of $("filters").querySelectorAll("[data-filter]")) {
    const key = btn.dataset.filter;
    btn.setAttribute("aria-pressed", String(key === filter));
    btn.setAttribute("aria-label", filters[key]);
    btn.textContent = filters[key];
    if (counts[key]) btn.append(el("span", "filter-count", String(counts[key])));
  }
  $("pinned-filter").setAttribute("aria-pressed", String(pinnedOnly));
  const more = $("more-filters");
  const label = overflowFilters.includes(filter) ? filters[filter] : "";
  more.textContent = label || "More";
  more.setAttribute("aria-label", label ? "More filters, " + label + " selected" : "More filters");
  more.classList.toggle("has-selection", Boolean(label));
}

function buildReceiptWidget(item, receipt) {
  const wrap = el("div", "receipt-wrap");
  wrap.onclick = (e) => e.stopPropagation();

  const btn = el("button", `tick-circle rc-${receipt.state}`);
  btn.type = "button";
  btn.title = `${receipt.label} - ${receipt.detail}`;
  btn.setAttribute("aria-label", `Delivery receipt: ${receipt.label}. ${receipt.detail}`);
  const isOpen = receiptOpenId === item.id;
  btn.setAttribute("aria-expanded", String(isOpen));
  btn.append(makeReceiptSvg(receipt.state));
  btn.onclick = (e) => {
    e.stopPropagation();
    receiptOpenId = receiptOpenId === item.id ? "" : item.id;
    render();
  };
  wrap.append(btn);

  if (isOpen) {
    const fly = el("div", "receipt-flyout");
    fly.setAttribute("role", "group");
    fly.setAttribute("aria-label", "Delivery details");
    const head = el("div", "rp-head");
    head.append(el("strong", "", receipt.label), el("span", "", receipt.shortLabel));
    const rows = el("div", "rp-rows");
    for (const dev of receipt.devices) {
      const row = el("div", "rp-row");
      const left = el("span", "rp-l");
      const badge = el("span", `tick-circle tick-static rc-${dev.state}`);
      badge.setAttribute("aria-hidden", "true");
      badge.append(makeReceiptSvg(dev.state));
      left.append(badge, el("span", "", dev.name));
      row.append(left, el("span", "rp-r", dev.status));
      rows.append(row);
    }
    const foot = el("div", "rp-foot", receipt.detail);
    fly.append(head, rows, foot);
    $("receipt-layer").append(fly);
  }
  return wrap;
}

function buildSpaceBadge(space) {
  const norm = normalizeSpace(space, "personal");
  const badge = el("span", `pill space-badge-${norm}`);
  badge.append(
    createSpaceGlyph(norm, {
      size: norm === "work" ? 11 : 8,
      variant: norm === "work" ? "icon" : "pip",
      active: true,
    }),
    el("span", "", norm === "work" ? "Work" : "Personal"),
  );
  return badge;
}

function buildExpandedBody(item, receipt, now) {
  const body = el("div", "acc-body");
  const isOtp = Boolean(item.otpInfo && !item.otpDismissed);
  const clipSpace = itemSpace(item);
  const jwt = !isOtp && (item.kind === "text" || item.kind === "code")
    ? decodeJwtPreview(item.text, now)
    : undefined;
  const prettyJson = !isOtp && !jwt && (item.kind === "code" || item.kind === "text")
    ? prettifyJson(item.text)
    : undefined;
  const cleanUrlInfo = item.kind === "url" ? stripTrackingParams(item.text) : null;
  const entities = isOtp ? [] : detectEntities(item, now);

  // 1. Recessed Preview
  const preview = el("div", "preview " + (isOtp ? "otp" : jwt || prettyJson ? "code" : item.kind));
  if (isOtp) {
    const masked = isOtpMasked(item.id);
    const rawCode = item.otpInfo.normalizedCode || item.otpInfo.code;
    preview.append(
      el(
        "span",
        "otp-code" + (masked ? " masked" : ""),
        masked ? maskOtpCode(rawCode) : formatOtpCode(rawCode),
      ),
    );
    const pills = el("div", "inline-actions");
    pills.append(
      buildSpaceBadge(clipSpace),
      el("span", "pill fidelity", (item.otpInfo.channel || "clipboard").toUpperCase()),
    );
    if (item.otpInfo.domainHint) pills.append(el("span", "domain", `For ${item.otpInfo.domainHint}`));
    const from = [item.otpInfo.senderLabel, item.source].filter(Boolean).join(" · ");
    if (from) pills.append(el("span", "domain", `From ${from}`));
    preview.append(pills);
  } else if (jwt) {
    const headRow = el("div", "inline-actions");
    headRow.append(
      buildSpaceBadge(clipSpace),
      el("span", "pill", `JWT · ${jwt.alg}`),
      el(
        "span",
        "pill " + (jwt.expired ? "jwt-expired" : "fidelity"),
        jwt.expired === true ? "Expired" : jwt.expired === false ? "Active" : "Decoded locally",
      ),
    );
    body.append(headRow);
    preview.textContent = JSON.stringify(jwt.payload, null, 2);
  } else if (prettyJson) {
    const headRow = el("div", "inline-actions");
    headRow.append(buildSpaceBadge(clipSpace), el("span", "pill", "JSON"));
    body.append(headRow);
    preview.textContent = prettyJson;
  } else {
    switch (item.kind) {
      case "color": {
        const c = formats(item.text);
        const contrast = colorContrast(item.text);
        const wrap = el("span", "swatch-wrap checker");
        const swatch = el("i");
        swatch.style.backgroundColor = c.RGB;
        wrap.append(swatch);
        const info = el("div", "color-meta");
        info.append(
          el("strong", "", c.HEX),
          el("small", "", c.OKLCH),
          el(
            "small",
            "",
            `White ${contrast.vsWhite}:1 (${contrast.whiteGrade}) · Dark ${contrast.vsDark}:1 (${contrast.darkGrade})`,
          ),
        );
        preview.append(wrap, info);
        break;
      }
      case "url": {
        const parsed = httpUrl(item.text);
        const headRow = el("div", "inline-actions");
        headRow.append(buildSpaceBadge(clipSpace), el("span", "domain", parsed?.hostname || "Link"));
        if (cleanUrlInfo?.cleaned) {
          headRow.append(
            el(
              "span",
              "pill clean-badge",
              `Strips ${cleanUrlInfo.removedCount} tracking ${cleanUrlInfo.removedCount === 1 ? "param" : "params"}`,
            ),
          );
        }
        body.append(headRow);
        preview.textContent = item.text;
        if (cleanUrlInfo?.cleaned) {
          preview.append(
            el("div", "url-clean-note", "Clean: " + middleTruncate(cleanUrlInfo.url, 56)),
          );
        }
        break;
      }
      case "image": {
        if (item.data) {
          const img = el("img");
          img.src = item.data;
          img.alt = item.name || "Clipboard image";
          preview.append(img);
        } else {
          const fallback = el("span", "img-fallback");
          fallback.append(createSolarIcon("gallery", { size: 18, weight: "BoldDuotone" }));
          preview.append(fallback);
        }
        preview.append(
          el(
            "div",
            "color-meta",
            middleTruncate(item.name || item.text || "Clipboard image", 34),
          ),
        );
        break;
      }
      case "file":
        preview.textContent =
          middleTruncate(item.name || item.text, 44) +
          " · " +
          bytes(item.size || item.sizeBytes || 0) +
          " · Cached";
        break;
      case "html":
        preview.textContent = plain(item);
        break;
      default: {
        preview.textContent = item.text.slice(0, 1400);
        const chipEntities = entities
          .filter((e) => ["uuid", "email", "phone", "tracking_number"].includes(e.kind))
          .slice(0, 3);
        if (chipEntities.length) {
          const chips = el("div", "entity-chips");
          for (const ent of chipEntities) {
            if (ent.actionUrl) {
              const a = el("a", "entity-chip", ent.label);
              a.href = ent.actionUrl;
              a.target = "_blank";
              a.rel = "noreferrer";
              a.onclick = (e) => e.stopPropagation();
              chips.append(a);
            } else {
              chips.append(el("span", "entity-chip", ent.label));
            }
          }
          preview.append(chips);
        }
      }
    }
  }
  body.append(preview);

  // 2. Dynamic Per-Type Smart Action Chips
  const acts = el("div", "inline-actions");
  if (item.desktopOnly) {
    acts.append(el("span", "desktop-only", `Open UniSync Desktop to copy this ${item.kind}.`));
  } else if (isOtp) {
    const masked = isOtpMasked(item.id);
    acts.append(
      chipAction("Copy and delete", () => copy(item, false, true), "primary-chip"),
      chipAction("Copy only", () => copy(item, false, false)),
      chipAction(masked ? "Show" : "Hide", () => {
        if (revealedOtpIds.has(item.id)) revealedOtpIds.delete(item.id);
        else revealedOtpIds.add(item.id);
        render();
      }),
      chipAction("Not a code", () => dismissOtp(item)),
    );
  } else if (needsDesktopText(item)) {
    acts.append(chipAction("Copy full text", () => copy(item, true), "primary-chip"));
  } else if (item.kind === "url") {
    const parsed = httpUrl(item.text);
    if (cleanUrlInfo?.cleaned) {
      acts.append(
        chipAction(
          `Copy Clean URL (-${cleanUrlInfo.removedCount})`,
          () => copyRawValue(cleanUrlInfo.url, "Clean URL", item, true),
          "primary-chip",
        ),
        chipAction("Copy Original", () => copy(item)),
      );
    } else {
      acts.append(chipAction("Copy URL", () => copy(item), "primary-chip"));
    }
    if (parsed) {
      const openLink = el("a", "chip-act");
      openLink.href = cleanUrlInfo?.cleaned ? cleanUrlInfo.url : parsed.href;
      openLink.target = "_blank";
      openLink.rel = "noreferrer";
      openLink.onclick = (e) => e.stopPropagation();
      openLink.append(
        el("span", "", "Open"),
        createSolarIcon("arrow-right-up", { size: 11, weight: "Linear" }),
      );
      acts.append(openLink);
    }
  } else if (item.kind === "color") {
    const c = formats(item.text);
    const activeFmt = activeColorFmtById.get(item.id) || "HEX";
    for (const [label, val] of [
      ["HEX", c.HEX],
      ["OKLCH", c.OKLCH],
      ["RGB", c.RGB],
      ["CSS Var", colorCssVar(item.text)],
    ]) {
      acts.append(
        chipAction(
          label,
          () => {
            activeColorFmtById.set(item.id, label);
            render();
            return copyRawValue(val, label, item, false);
          },
          activeFmt === label ? "active-fmt" : "",
        ),
      );
    }
  } else if (jwt) {
    acts.append(
      chipAction(
        "Copy Payload",
        () => copyRawValue(JSON.stringify(jwt.payload, null, 2), "JWT payload", item, true),
        "primary-chip",
      ),
      chipAction("Copy Header", () =>
        copyRawValue(JSON.stringify(jwt.header, null, 2), "JWT header", item, false),
      ),
      chipAction("Copy Token", () => copy(item)),
    );
  } else if (prettyJson) {
    acts.append(
      chipAction(
        "Copy Prettified",
        () => copyRawValue(prettyJson, "Prettified JSON", item, true),
        "primary-chip",
      ),
      chipAction("Copy Raw", () => copy(item)),
    );
  } else if (item.kind === "code") {
    const lang = language(item.text);
    acts.append(
      chipAction(`Copy ${lang}`, () => copy(item), "primary-chip"),
      chipAction("Markdown Fence", () => {
        const fence = "```" + (lang === "code" ? "" : lang) + "\n" + item.text + "\n```";
        return copyRawValue(fence, "Markdown fence", item, true);
      }),
    );
  } else if (item.kind === "file") {
    acts.append(
      chipAction("Download", () => downloadItem(item), "primary-chip"),
      chipAction("Copy Name", () => copy(item, true)),
    );
  } else if (item.kind === "image") {
    acts.append(chipAction("Copy PNG", () => copy(item), "primary-chip"));
    if (item.data) acts.append(chipAction("Download", () => downloadItem(item)));
  } else if (item.kind === "html") {
    acts.append(
      chipAction("Copy Rich", () => copy(item), "primary-chip"),
      chipAction("Copy Plain", () => copy(item, true)),
    );
  } else {
    acts.append(chipAction("Copy", () => copy(item), "primary-chip"));
  }

  if (!item.fromDesktop && !isOtp) {
    if (spacesVisible()) {
      const nextSpace = clipSpace === "work" ? "personal" : "work";
      const moveBtn = el("button", `chip-act space-move-${nextSpace}`);
      moveBtn.type = "button";
      moveBtn.append(
        createSpaceGlyph(nextSpace, {
          size: nextSpace === "work" ? 11 : 8,
          variant: nextSpace === "work" ? "icon" : "pip",
        }),
        el("span", "", nextSpace === "work" ? "Move to Work" : "Move to Personal"),
      );
      moveBtn.onclick = (e) => {
        e.stopPropagation();
        void guard(async () => {
          await message("SET_ITEM_SPACE", { id: item.id, space: nextSpace });
          toast(`Moved to ${nextSpace === "work" ? "Work" : "Personal"} Space`);
        })();
      };
      acts.append(moveBtn);
    }
    acts.append(
      chipAction(item.pinned ? "Unpin" : "Pin", () =>
        message("TOGGLE_PIN", { id: item.id }),
      ),
      chipAction(
        "Delete",
        async () => {
          if (expandedId === item.id) expandedId = "";
          await message("DELETE_ITEM", { id: item.id });
          announce("Clip deleted. Undo available for 60 seconds.");
        },
        "danger-chip",
      ),
    );
  } else if (item.fromDesktop && !isOtp) {
    acts.append(
      el(
        "span",
        "desktop-clip-note",
        spacesVisible()
          ? "Manage pin, Space, and delete in UniSync Desktop"
          : "Manage pin and delete in UniSync Desktop",
      ),
    );
  }
  body.append(acts);

  // 3. Single-Line Metadata & Receipt Strip
  const meta = el("div", "inline-meta");
  const rcBtn = el("button", "meta-receipt-btn");
  rcBtn.type = "button";
  const rcDot = el("span", `tick-circle tick-static rc-${receipt.state}`);
  rcDot.setAttribute("aria-hidden", "true");
  rcDot.append(makeReceiptSvg(receipt.state));
  rcBtn.append(rcDot, receipt.shortLabel);
  rcBtn.onclick = (e) => {
    e.stopPropagation();
    receiptOpenId = receiptOpenId === item.id ? "" : item.id;
    render();
  };
  const sz = bytes(item.size || item.sizeBytes || new Blob([item.text]).size);
  const spaceTag = clipSpace === "work" ? "Work" : "Personal";
  const rich = item.richOnDesktop ? " · Plain text only; formatting stays on desktop" : "";
  meta.append(rcBtn, el("span", "", `${spaceTag} · ${item.source || "Browser"} · ${sz}${rich}`));
  body.append(meta);

  return body;
}

function render() {
  const now = Date.now();
  const query = $("search").value.toLowerCase();
  visible = all.filter((i) => {
    if (i.removedUntil) return false;
    if (i.otpInfo && isOtpExpired(i, now)) return false;
    if (!matchesSpaceFilter(i)) return false;
    if ((filter !== "all" && contentFilter(i) !== filter) || (pinnedOnly && !i.pinned)) return false;
    if (!query) return true;
    const searchable = [
      i.text,
      i.source || "Browser",
      itemSpace(i),
      i.tabDomain,
      i.otpInfo?.serviceName,
      i.otpInfo?.domainHint,
      i.otpInfo?.code,
      i.otpInfo?.channel,
    ]
      .filter(Boolean)
      .join(" ")
      .toLowerCase();
    return searchable.includes(query);
  });

  if (!visible.some((i) => i.id === cursor)) cursor = visible[0]?.id || "";
  if (expandedId && !visible.some((i) => i.id === expandedId)) expandedId = "";
  if (receiptOpenId && !visible.some((i) => i.id === receiptOpenId)) receiptOpenId = "";

  const fragment = document.createDocumentFragment();
  $("receipt-layer").replaceChildren();

  for (let index = 0; index < visible.length; index++) {
    const item = visible[index];
    const lens = item.smartLens || classifySmartLens(item);
    const clipSpace = itemSpace(item);
    const isOtp = Boolean(item.otpInfo && !item.otpDismissed);
    const isSelected = item.id === cursor;
    const isExpanded = item.id === expandedId;
    const receipt = deriveReceiptState(item, {
      desktopActive: linked,
      localDeviceName: "This browser",
    });

    const li = el(
      "li",
      "clip-item" + (isSelected ? " selected" : "") + (isOtp ? " otp-card" : ""),
    );
    li.dataset.id = item.id;
    li.dataset.space = clipSpace;
    li.dataset.expanded = String(isExpanded);

    const head = el("div", "clip-head");
    const hit = el("button", "card-hit");
    hit.type = "button";
    hit.tabIndex = isSelected ? 0 : -1;
    hit.setAttribute("aria-expanded", String(isExpanded));
    hit.setAttribute(
      "aria-label",
      (isExpanded ? "Collapse " : "Expand ") +
        (isOtp
          ? "Verification code " + (item.otpInfo.serviceName || "")
          : (filters[contentFilter(item)] || "Clip") + " from " + (item.source || "Browser") + ": " + clipHeadline(item)),
    );
    hit.onclick = () => toggleExpanded(item.id);
    head.append(hit);

    const rowL = el("div", "row-l");
    if (item.kind === "color") {
      const dot = el("span", "color-dot");
      dot.style.backgroundColor = formats(item.text).RGB;
      dot.setAttribute("aria-hidden", "true");
      rowL.append(dot);
    } else {
      const glyph = el("span", `row-glyph lens-${lens}`);
      glyph.append(createContentKindIcon(lens, { size: 12, active: isExpanded || isOtp }));
      glyph.setAttribute("aria-hidden", "true");
      rowL.append(glyph);
    }
    const headlineText =
      isOtp && isOtpMasked(item.id)
        ? `${maskOtpCode(item.otpInfo.normalizedCode || item.otpInfo.code)} · ${item.otpInfo.serviceName || "Verification code"}`
        : clipHeadline(item);
    rowL.append(el("span", "row-title", headlineText));

    if (spaceFilter === "all") {
      const spaceMark = el("span", "row-space");
      spaceMark.title = clipSpace === "work" ? "Work Space" : "Personal Space";
      spaceMark.setAttribute("aria-label", clipSpace === "work" ? "Work Space" : "Personal Space");
      spaceMark.append(
        createSpaceGlyph(clipSpace, {
          size: clipSpace === "work" ? 11 : 7,
          variant: clipSpace === "work" ? "icon" : "pip",
          active: false,
        }),
      );
      rowL.append(spaceMark);
    }

    if (item.pinned) {
      const pinMark = el("span", "row-pin");
      pinMark.title = "Pinned";
      pinMark.setAttribute("aria-label", "Pinned");
      pinMark.append(createSolarIcon("pin", { size: 11, weight: "BoldDuotone" }));
      rowL.append(pinMark);
    }

    const rowR = el("div", "row-r");
    const qa = getPrimaryQuickAction(item);
    const quickBtn = el("button", "row-quick-act");
    quickBtn.type = "button";
    quickBtn.title = qa.label;
    quickBtn.setAttribute("aria-label", qa.label);
    const quickIcon = qa.id === "download" ? "download-minimalistic"
      : qa.id === "desktop-only" ? "monitor" : "copy";
    quickBtn.append(createSolarIcon(quickIcon, { size: 14, weight: "Linear" }));
    quickBtn.onclick = (e) => {
      e.stopPropagation();
      void guard(runQuickAction)(item);
    };
    rowR.append(quickBtn);

    if (isOtp && item.expiresAtMs) {
      const remaining = item.expiresAtMs - now;
      const tBadge = el(
        "span",
        "row-t live-otp" + (remaining < 60_000 ? " urgent" : ""),
        formatOtpCountdown(item.expiresAtMs, now),
      );
      tBadge.dataset.otpExpires = String(item.expiresAtMs);
      rowR.append(tBadge);
    } else {
      rowR.append(el("time", "row-t", formatAge(item.copiedAt, now)));
    }

    rowR.append(buildReceiptWidget(item, receipt));

    const chev = el("button", "row-chev");
    chev.type = "button";
    chev.setAttribute("aria-label", isExpanded ? "Collapse clip" : "Expand clip");
    chev.setAttribute("aria-expanded", String(isExpanded));
    chev.onclick = () => toggleExpanded(item.id);
    chev.append(createSolarIcon("alt-arrow-down", { size: 12, weight: "Linear" }));
    rowR.append(chev);

    head.append(rowL, rowR);
    li.append(head);

    const accWrap = el("div", "acc-wrap");
    accWrap.setAttribute("aria-hidden", String(!isExpanded));
    const accInner = el("div", "acc-inner");
    if (isExpanded) {
      accInner.append(buildExpandedBody(item, receipt, now));
    }
    accWrap.append(accInner);
    li.append(accWrap);

    fragment.append(li);
  }

  if (!visible.length) {
    const spacePrefix =
      spaceFilter === "work" ? "Work " : spaceFilter === "personal" ? "Personal " : "";
    fragment.append(
      el(
        "li",
        "empty",
        query
          ? "No matching clips."
          : filter === "all"
            ? spacePrefix
              ? `No ${spacePrefix.toLowerCase()}clips yet. Capture or switch Space.`
              : "Capture your clipboard, paste here, or add a file."
            : filter === "codes"
              ? "No active verification codes."
              : "No " + filters[filter].toLowerCase() + " clips.",
      ),
    );
  }
  const list = $("list");
  const active = document.activeElement;
  const row = active?.closest?.("li.clip-item");
  const held = row
    ? { id: row.dataset.id, index: [...row.querySelectorAll("button, a")].indexOf(active) }
    : null;
  list.replaceChildren(fragment);
  if (held) {
    const next = [...list.children].find((li) => li.dataset.id === held.id);
    const target =
      next?.querySelectorAll("button, a")[held.index] ??
      (next ?? list).querySelector(".card-hit");
    target?.focus({ preventScroll: true });
  }
  renderFilterCounts();
  updateUndo();
}

async function save(item) {
  const { blob, ...meta } = item;
  if (blob && blob.size > 3 * 1024 * 1024)
    throw Error("This attachment exceeds the popup's 3 MB limit.");
  const data = blob
    ? await new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(reader.result);
        reader.onerror = () => reject(reader.error);
        reader.readAsDataURL(blob);
      })
    : undefined;
  const ctx = resolveCaptureContext();
  const targetSpace = resolveBrowserSaveSpace(ctx);
  return message("SAVE_CLIP", {
    item: {
      ...meta,
      data,
      size: blob?.size,
      space: targetSpace,
      tabDomain: ctx.tabDomain,
      browserProfileHint: ctx.browserProfileHint,
    },
  });
}

async function saveMany(items) {
  if (!items.length) throw Error("Clipboard is empty.");
  filter = "all";
  pinnedOnly = false;
  $("search").value = "";
  let lastId = "";
  for (const item of items) {
    const res = await save(item);
    if (res?.createdId) lastId = res.createdId;
  }
  if (lastId) {
    cursor = lastId;
    expandedId = lastId;
  }
  render();
  const ctx = resolveCaptureContext();
  const savedSpace = resolveBrowserSaveSpace(ctx);
  if (!spacesVisible()) {
    toast("Captured in this browser");
  } else if (linked) {
    toast(`Captured in ${savedSpace === "work" ? "Work" : "Personal"} Space in this browser`);
  } else {
    toast(`Captured in ${savedSpace === "work" ? "Work" : "Personal"} Space`);
  }
}

$("capture").onclick = guard(async () => {
  const detectedDomain = await detectActiveTabDomain();
  if (detectedDomain) {
    activeTabDomain = detectedDomain;
  }
  const probeRes = await sendRuntimeMessage({ type: "PROBE_DESKTOP", force: linked });
  updateDesktopConnection(probeRes);
  const ctx = resolveCaptureContext();
  if (linked) {
    let clipboardText = "";
    try {
      if (navigator.clipboard?.readText) {
        clipboardText = await navigator.clipboard.readText();
      }
    } catch {
      /* fall back to desktop OS capture */
    }
    if (clipboardText) {
      const copyRes = await sendRuntimeMessage({
        type: "NATIVE_COPY",
        text: clipboardText,
        browser_profile_hint: ctx.browserProfileHint,
        tab_domain: ctx.tabDomain,
        space: ctx.explicitSpace,
      });
      if (copyRes?.handled) {
        await Promise.all([refreshDesktopOtps(true), refreshDesktopClips(false)]);
        const savedSpace = normalizeSpace(copyRes.data?.space, "");
        toast(savedSpace && spacesVisible()
          ? `Captured in ${savedSpace === "work" ? "Work" : "Personal"} Space on Desktop`
          : "Captured to UniSync Desktop");
        return;
      }
    }
  }
  try {
    await saveMany(await readClipboard());
  } catch (e) {
    if (e.name === "NotAllowedError")
      throw Error("Clipboard access denied. Paste here to capture.");
    throw e;
  }
});

$("choose-file").onclick = () => $("import-file").click();
$("import-file").onchange = guard(async (e) => {
  const input = e.target;
  const files = Array.from(input.files, (f) => fileClip(f, f.name));
  input.value = "";
  await saveMany(files);
});

window.addEventListener("paste", (e) => {
  if (e.target.matches("input,select")) return;
  const clips = transferred(e.clipboardData);
  if (clips.length) {
    e.preventDefault();
    void guard(saveMany)(clips);
  }
});

document.addEventListener("click", (e) => {
  if (!$("preferences").hidden && !e.target.closest?.("#preferences, #appearance")) {
    appearance(false, false);
  }
  if (!$("overflow-filters").hidden && !e.target.closest?.("#more-wrap")) {
    toggleMore(false);
  }
  if (receiptOpenId && !e.target.closest?.(".receipt-wrap, .receipt-flyout, .meta-receipt-btn")) {
    receiptOpenId = "";
    render();
  }
});

$("search").oninput = () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(render, 120);
};

function toggleMore(open) {
  $("overflow-filters").hidden = !open;
  $("more-filters").setAttribute("aria-expanded", String(open));
}

for (const [key, label] of Object.entries(filters)) {
  const b = el("button", "", label);
  b.type = "button";
  b.dataset.filter = key;
  b.onclick = () => {
    filter = key;
    if (overflowFilters.includes(key)) {
      toggleMore(false);
      $("more-filters").focus();
    }
    render();
  };
  if (primaryFilters.includes(key)) $("more-wrap").before(b);
  else $("overflow-filters").append(b);
}

$("more-filters").onclick = () => toggleMore($("overflow-filters").hidden);
$("pinned-filter").onclick = () => {
  pinnedOnly = !pinnedOnly;
  render();
};

window.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    if (receiptOpenId) {
      receiptOpenId = "";
      render();
    } else if (!$("preferences").hidden) {
      appearance(false);
    } else if (!$("overflow-filters").hidden) {
      toggleMore(false);
      $("more-filters").focus();
    } else if ($("search").value) {
      $("search").value = "";
      render();
    } else if (expandedId) {
      expandedId = "";
      render();
    } else {
      $("search").blur();
    }
    return;
  }
  if (!$("preferences").hidden || e.target.matches("select")) return;
  const input = e.target === $("search");
  const mod = e.ctrlKey || e.metaKey;

  // CD-18: Ctrl+` flips Personal <-> Work Space cleanly (never hijack macOS ⌘` window cycling)
  if (spacesVisible() && e.ctrlKey && !e.metaKey && !e.altKey && (e.key === "`" || e.code === "Backquote")) {
    e.preventDefault();
    setSpaceFilter(spaceFilter === "work" ? "personal" : "work");
    return;
  }

  if ((!input && e.key === "/") || (mod && e.key.toLowerCase() === "f")) {
    e.preventDefault();
    $("search").focus();
    return;
  }
  if (mod && e.key.toLowerCase() === "z" && !input && !$("undo-bar").hidden) {
    e.preventDefault();
    $("undo").click();
    return;
  }
  if (mod && /^[1-9]$/.test(e.key) && !input) {
    const slotItem = visible[Number(e.key) - 1];
    if (slotItem) {
      e.preventDefault();
      void guard(copy)(slotItem, e.shiftKey);
    }
    return;
  }
  const item = visible.find((i) => i.id === cursor);
  if (!item) return;
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    const idx = Math.max(
      0,
      Math.min(
        visible.length - 1,
        visible.indexOf(item) + (e.key === "ArrowDown" ? 1 : -1),
      ),
    );
    updateSelectionInPlace(visible[idx].id);
    const row = $("list").children[idx];
    if (!input) {
      row?.querySelector(".card-hit")?.focus({ preventScroll: true });
    }
    row?.scrollIntoView({ block: "nearest" });
    return;
  }
  const isCardHit = e.target.matches?.(".card-hit");
  // The card button's own click expands or collapses it.
  if (isCardHit && e.key === " ") return;
  const interactive = !isCardHit && Boolean(e.target.closest?.("button,label,a"));
  if (e.key === "Enter" && !interactive) {
    e.preventDefault();
    void guard(copy)(item, e.shiftKey);
    return;
  }
  if (input || e.altKey || interactive) return;
  if (e.key === " ") {
    e.preventDefault();
    toggleExpanded(item.id);
    return;
  }
  if (e.key.toLowerCase() === "p") {
    e.preventDefault();
    if (item.fromDesktop) {
      toast("Manage desktop clips in UniSync Desktop");
    } else {
      void guard(message)("TOGGLE_PIN", { id: item.id });
    }
  }
  if (e.key === "Delete" || e.key === "Backspace") {
    if (item.otpInfo && !item.otpDismissed) {
      e.preventDefault();
      if (e.repeat) return;
      if (armedBurn !== item.id) {
        armedBurn = item.id;
        toast("Press Delete again to delete this code. You can’t undo this.");
        setTimeout(() => {
          if (armedBurn === item.id) armedBurn = "";
        }, 3200);
        return;
      }
      armedBurn = "";
      void guard(async () => {
        await burnOtp(item);
      })();
      return;
    }
    if (!item.fromDesktop) {
      e.preventDefault();
      void guard(async () => {
        if (expandedId === item.id) expandedId = "";
        await message("DELETE_ITEM", { id: item.id });
        announce("Clip deleted. Undo available for 60 seconds.");
      })();
    }
  }
});

let updateRequest = 0;

function renderUpdateBanner(info) {
  const banner = $("update-banner");
  if (!banner) return;
  let safeHref = null;
  if (info?.downloadUrl) {
    try {
      const parsed = new URL(info.downloadUrl);
      if (parsed.protocol === "https:") safeHref = parsed.href;
    } catch {}
  }
  if (info && info.updateAvailable && safeHref) {
    $("update-banner-text").textContent = `UniSync v${info.latestVersion} available`;
    $("update-download-link").href = safeHref;
    $("dismiss-update").onclick = () => {
      updateRequest++;
      banner.hidden = true;
      void extension.storage.local.set({ unisync_dismissed_update: info.latestVersion }).catch(() => {});
    };
    banner.hidden = false;
  } else {
    banner.hidden = true;
  }
}

void sendRuntimeMessage({ type: "CHECK_UPDATES", automatic: true })
  .then((info) => { if (updateRequest === 0) renderUpdateBanner(info); })
  .catch(() => {});

extension.storage?.onChanged?.addListener((changes, area) => {
  if (area !== "local") return;
  if (changes.unisync_vault_updated_at) {
    void message("GET_STATE").catch(() => {});
  }
  if (changes.unisync_otp_settings?.newValue) {
    otpSettings = { ...otpSettings, ...changes.unisync_otp_settings.newValue };
    render();
  }
  if (changes.unisync_space_settings?.newValue) {
    spaceSettings = { ...spaceSettings, ...changes.unisync_space_settings.newValue };
    spaceFilter = normalizeSpaceFilter(spaceSettings.spaceFilter);
    renderSpaceBar();
    render();
  }
});

void guard(async () => {
  ensureSolarSprite();
  await initAppearance();
  const [settingsRes, spaceRes, directDomain] = await Promise.all([
    sendRuntimeMessage({ type: "get_otp_settings" }).catch(() => null),
    sendRuntimeMessage({ type: "get_space_settings" }).catch(() => null),
    detectActiveTabDomain(),
  ]);
  if (settingsRes?.settings) otpSettings = { ...otpSettings, ...settingsRes.settings };
  if (spaceRes?.settings) {
    spaceSettings = { ...spaceSettings, ...spaceRes.settings };
    spaceFilter = normalizeSpaceFilter(spaceSettings.spaceFilter);
  }
  activeTabDomain = directDomain || spaceRes?.tab_domain || "";
  renderSpaceBar();
  let state = null;
  try {
    state = await message("GET_STATE");
  } finally {
    const probeRes = await sendRuntimeMessage({
      type: "PROBE_DESKTOP",
      force: Boolean(state?.desktopActive),
    }).catch(() => null);
    if (probeRes) updateDesktopConnection(probeRes);
  }
  render();
  await Promise.all([refreshDesktopOtps(linked), refreshDesktopClips(false)]);
})();

setInterval(() => {
  updateUndo();
  tickOtpCountdowns();
}, 1000);
