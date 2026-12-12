const extension = globalThis.browser ?? globalThis.chrome;
import {
  bytes,
  classify,
  classifySmartLens,
  colorContrast,
  copyClip,
  detectEntities,
  detectLocalOtp,
  download,
  fileClip,
  formatOtpCode,
  formatOtpCountdown,
  formats,
  httpUrl,
  isOtpExpired,
  language,
  maskOtpCode,
  middleTruncate,
  normalizeOtpInfo,
  plain,
  readClipboard,
  transferred,
} from "./clipboard.js";

import { initAppearance } from "./appearance.js";

const $ = (id) => document.getElementById(id);

const filters = {
  all: "All",
  pinned: "Pinned",
  codes: "Codes",
  notes: "Notes",
  web_contacts: "Web",
  dev_design: "Dev",
  media: "Media",
  files: "Files",
};

const lensSymbols = {
  codes: "◈",
  notes: "T",
  web_contacts: "↗",
  dev_design: "〈〉",
  media: "▧",
  files: "▤",
};

const lensColors = {
  codes: "var(--accent-fg)",
  notes: "var(--contentType-text)",
  web_contacts: "var(--contentType-url)",
  dev_design: "var(--contentType-code)",
  media: "var(--contentType-image)",
  files: "var(--contentType-file)",
};

let filter = "all",
  localItems = [],
  desktopOtps = [],
  all = [],
  visible = [],
  cursor = "",
  linked = false,
  hadActiveUndo = false,
  otpSettings = {
    enabled: true,
    burnAfterPaste: false,
    maskByDefault: false,
    mutedDomains: [],
  };

const revealedOtpIds = new Set();
let toastTimer, searchTimer;

const el = (tag, css, text) => {
  const n = document.createElement(tag);
  if (css) n.className = css;
  if (text !== undefined && text !== null && text !== "") n.textContent = text;
  return n;
};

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
  const normalized = {
    ...raw,
    kind: otpInfo ? "text" : kind,
    text: raw.text ?? raw.preview_text ?? otpInfo?.code ?? "",
    source: raw.source ?? raw.origin_device_name ?? (fromDesktop ? "UniSync Desktop" : "Browser"),
    createdAt: raw.createdAt ?? raw.created ?? raw.created_ms ?? Date.now(),
    updatedAt: raw.updatedAt ?? raw.updated ?? raw.updated_ms ?? raw.createdAt ?? Date.now(),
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
      (b.updatedAt ?? b.createdAt) - (a.updatedAt ?? a.createdAt),
  );
  all = merged;
}

async function refreshDesktopOtps(force = false) {
  try {
    const res = await sendRuntimeMessage({ type: "get_active_otps", force });
    if (res?.settings) otpSettings = { ...otpSettings, ...res.settings };
    desktopOtps = Array.isArray(res?.items) ? res.items.filter((i) => i.fromDesktop) : [];
    rebuildAllItems();
    render();
  } catch {
    /* keep existing local state */
  }
}

async function message(type, extra = {}) {
  const r = await sendRuntimeMessage({ type, ...extra });
  if (r?.vaultCorrupted) {
    $("vault-recovery").hidden = false;
    $("vault-recovery-text").textContent =
      r.error || "Encrypted browser vault could not be unlocked.";
    throw Error(r.error || "Encrypted vault unavailable.");
  }
  if (!r || r.error) throw Error(r?.error || "Browser storage unavailable.");
  $("vault-recovery").hidden = true;
  if (r.items) {
    localItems = r.items;
    rebuildAllItems();
    render();
  }
  return r;
}

function appearance(open) {
  $("preferences").hidden = !open;
  $("appearance").setAttribute("aria-expanded", String(open));
  if (open) $("theme").focus();
  else $("appearance").focus();
}
$("appearance").onclick = () => appearance($("preferences").hidden);
$("close-appearance").onclick = () => appearance(false);
$("open-options").onclick = () => {
  if (typeof extension.runtime.openOptionsPage === "function") {
    void extension.runtime.openOptionsPage();
  }
};
$("reset-vault").onclick = guard(async () => {
  await message("RESET_VAULT");
  toast("Encrypted browser vault reset");
});

function status() {
  $("status").textContent = linked
    ? "Desktop active"
    : navigator.onLine
      ? "Local only"
      : "Offline";
  $("status").classList.toggle("linked", linked);
  $("handoff").hidden = !linked;
}
window.addEventListener("offline", status);
window.addEventListener("online", status);

function action(label, fn, extraClass = "") {
  const b = el("button", extraClass, label);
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

async function copy(item, plainOnly = false) {
  if (!plainOnly && item.kind === "file") {
    downloadItem(item);
    return;
  }
  if (item.otpInfo && !item.otpDismissed) {
    const code = item.otpInfo.normalizedCode || item.otpInfo.code;
    await navigator.clipboard.writeText(code);
    cursor = item.id;
    try {
      const res = await sendRuntimeMessage({
        type: "consume_otp",
        item_id: item.id,
        burn: Boolean(otpSettings.burnAfterPaste),
      });
      if (res?.items) {
        localItems = res.items;
      }
      if (otpSettings.burnAfterPaste) {
        desktopOtps = desktopOtps.filter((o) => o.id !== item.id);
      }
      rebuildAllItems();
      render();
    } catch {
      /* Clipboard write succeeded */
    }
    toast(otpSettings.burnAfterPaste ? "Code copied & burned" : "Verification code copied");
    setTimeout(() => window.close(), 220);
    return;
  }

  const blob = dataUrlToBlob(item.data);
  await copyClip({ ...item, blob }, plainOnly);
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

async function burnOtp(item) {
  const res = await sendRuntimeMessage({
    type: "consume_otp",
    item_id: item.id,
    burn: true,
  });
  if (res?.items) localItems = res.items;
  desktopOtps = desktopOtps.filter((o) => o.id !== item.id);
  revealedOtpIds.delete(item.id);
  rebuildAllItems();
  render();
  announce("Verification code burned.");
  toast("Code burned");
}

async function dismissOtp(item) {
  const res = await sendRuntimeMessage({
    type: "dismiss_otp",
    item_id: item.id,
    suppress_sender: false,
  });
  if (res?.items) localItems = res.items;
  desktopOtps = desktopOtps.filter((o) => o.id !== item.id);
  revealedOtpIds.delete(item.id);
  rebuildAllItems();
  render();
  announce("Dismissed as not an OTP.");
  toast("Marked as not an OTP");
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
    span.append("Clip removed · ");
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
    if (hit) {
      hit.tabIndex = isSel ? 0 : -1;
      hit.setAttribute("aria-pressed", String(isSel));
    }
  }
}

function isOtpMasked(itemId) {
  const revealed = revealedOtpIds.has(itemId);
  return otpSettings.maskByDefault ? !revealed : revealed;
}

function renderFilterCounts() {
  const now = Date.now();
  const activeItems = all.filter((i) => !i.removedUntil && !(i.otpInfo && isOtpExpired(i, now)));
  const counts = {
    all: activeItems.length,
    pinned: 0,
    codes: 0,
    notes: 0,
    web_contacts: 0,
    dev_design: 0,
    media: 0,
    files: 0,
  };
  for (const item of activeItems) {
    if (item.pinned) counts.pinned += 1;
    const lens = item.smartLens || classifySmartLens(item);
    if (lens in counts) counts[lens] += 1;
  }
  for (const btn of $("filters").children) {
    const key = btn.dataset.filter;
    btn.setAttribute("aria-pressed", String(key === filter));
    const count = counts[key] || 0;
    btn.textContent = "";
    btn.append(filters[key]);
    if (count > 0 && key !== "all") {
      btn.append(el("span", "filter-count" + (key === "codes" ? " otp-dot" : ""), String(count)));
    }
  }
}

function render() {
  const now = Date.now();
  const query = $("search").value.toLowerCase();
  visible = all.filter((i) => {
    if (i.removedUntil) return false;
    if (i.otpInfo && isOtpExpired(i, now)) return false;
    const lens = i.smartLens || classifySmartLens(i);
    const matchesFilter =
      filter === "all" ||
      (filter === "pinned" ? Boolean(i.pinned) : lens === filter);
    if (!matchesFilter) return false;
    if (!query) return true;
    const searchable = [
      i.text,
      i.source || "Browser",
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
  const fragment = document.createDocumentFragment();

  for (let index = 0; index < visible.length; index++) {
    const item = visible[index];
    const lens = item.smartLens || classifySmartLens(item);
    const isOtp = Boolean(item.otpInfo && !item.otpDismissed);
    const isSelected = item.id === cursor;
    const li = el(
      "li",
      "card" + (isSelected ? " selected" : "") + (isOtp ? " otp-card" : ""),
    );
    li.dataset.id = item.id;

    // Dedicated overlay button prevents invalid nested <button> inside interactive <li>.
    const hit = el("button", "card-hit");
    hit.type = "button";
    hit.tabIndex = isSelected ? 0 : -1;
    hit.setAttribute("aria-pressed", String(isSelected));
    hit.setAttribute(
      "aria-label",
      (isOtp
        ? "Verification code " + (item.otpInfo.serviceName || "")
        : filters[lens] + " from " + (item.source || "Browser") + ". " + item.text.slice(0, 80)) +
        (item.pinned ? ". Pinned" : ""),
    );
    hit.onclick = guard(() => {
      updateSelectionInPlace(item.id);
      return copy(item);
    });
    li.append(hit);

    const meta = el("div", "meta");
    const icon = el("span", "", lensSymbols[lens] || "T");
    icon.style.color = lensColors[lens] || "var(--text-secondary)";
    icon.setAttribute("aria-hidden", "true");

    if (isOtp) {
      const svc = item.otpInfo.serviceName || "Verification code";
      const ch = (item.otpInfo.channel || "clipboard").toUpperCase();
      meta.append(
        icon,
        el("b", "", svc),
        el("span", "pill otp-channel", ch),
      );
      if (item.expiresAtMs) {
        const remaining = item.expiresAtMs - now;
        const badge = el(
          "span",
          "pill otp-countdown" + (remaining < 60_000 ? " urgent" : ""),
          formatOtpCountdown(item.expiresAtMs, now),
        );
        badge.dataset.otpExpires = String(item.expiresAtMs);
        meta.append(badge);
      }
    } else {
      const title =
        item.kind === "html"
          ? "Note"
          : item.kind === "url"
            ? "Web"
            : item.kind === "color"
              ? "Color"
              : filters[lens];
      meta.append(icon, el("b", "", title));
      if (item.kind === "html") {
        meta.append(el("span", "pill fidelity", "Rich + Plain"));
      }
      meta.append(
        el(
          "time",
          "",
          new Date(item.updatedAt ?? item.createdAt).toLocaleTimeString([], {
            hour: "2-digit",
            minute: "2-digit",
          }),
        ),
      );
      if (item.pinned) meta.append(el("span", "pill", "Pinned"));
    }

    const body = el("div", "preview " + (isOtp ? "otp" : item.kind));
    if (isOtp) {
      const masked = isOtpMasked(item.id);
      const rawCode = item.otpInfo.normalizedCode || item.otpInfo.code;
      const codeEl = el(
        "span",
        "otp-code" + (masked ? " masked" : ""),
        masked ? maskOtpCode(rawCode) : formatOtpCode(rawCode),
      );
      body.append(codeEl);
      if (item.otpInfo.domainHint) {
        body.append(el("span", "domain", item.otpInfo.domainHint));
      }
    } else {
      const entities = detectEntities(item, now);
      switch (item.kind) {
        case "color": {
          const c = formats(item.text);
          const contrast = colorContrast(item.text);
          const wrap = el("span", "swatch-wrap checker");
          const swatch = el("i");
          swatch.style.backgroundColor = c.RGB;
          wrap.append(swatch);
          const colorInfo = el("div", "color-meta");
          colorInfo.append(
            el("strong", "", c.HEX),
            el("small", "", `${c.OKLCH} · ${contrast.vsWhite}:1`),
          );
          body.append(wrap, colorInfo);
          break;
        }
        case "url":
          body.append(
            el("span", "domain", httpUrl(item.text)?.hostname || "Link"),
            el("div", "", middleTruncate(item.text, 54)),
          );
          break;
        case "image": {
          if (item.data) {
            const img = el("img");
            img.src = item.data;
            img.alt = item.name || "Clipboard image";
            body.append(img);
          } else {
            body.append(el("span", "img-fallback", "▧"));
          }
          body.append(middleTruncate(item.text, 34));
          break;
        }
        case "file":
          body.textContent =
            middleTruncate(item.text, 34) + " · " + bytes(item.size || 0) + " · Cached";
          break;
        case "html":
          body.textContent = plain(item);
          break;
        default: {
          body.textContent = item.text.slice(0, 1200);
          const chipEntities = entities
            .filter((e) =>
              ["jwt", "json", "uuid", "email", "phone", "tracking_number"].includes(e.kind),
            )
            .slice(0, 2);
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
            body.append(chips);
          }
        }
      }
    }

    const foot = el("div", "card-foot"),
      actions = el("div", "actions" + (isOtp ? " always-visible" : ""));
    foot.append(el("span", "source", item.source || "Browser"));
    if (!isOtp && item.kind === "code") foot.append(el("span", "pill", language(item.text)));
    if (index < 9 && !isOtp) {
      const slot = el(
        "kbd",
        "slot-hint",
        (navigator.platform.includes("Mac") ? "⌘" : "Ctrl+") + (index + 1),
      );
      foot.append(slot);
    }

    if (isOtp) {
      const masked = isOtpMasked(item.id);
      actions.append(
        action("Copy", () => copy(item), "primary-chip"),
        action(masked ? "Reveal" : "Mask", () => {
          if (revealedOtpIds.has(item.id)) revealedOtpIds.delete(item.id);
          else revealedOtpIds.add(item.id);
          render();
        }),
        action("Burn", () => burnOtp(item)),
        action("Not an OTP", () => dismissOtp(item)),
      );
    } else {
      if (item.kind === "file" || (item.kind === "image" && item.data)) {
        actions.append(action("Download", () => downloadItem(item)));
      }
      if (item.kind === "html") {
        actions.append(action("Plain", () => copy(item, true)));
      }
      if (item.kind !== "file") {
        actions.append(action("Copy", () => copy(item)));
      } else {
        actions.append(action("Copy name", () => copy(item, true)));
      }
      if (!item.fromDesktop) {
        actions.append(
          action(item.pinned ? "Unpin" : "Pin", () =>
            message("TOGGLE_PIN", { id: item.id }),
          ),
          action("Remove", async () => {
            await message("DELETE_ITEM", { id: item.id });
            announce("Clip removed. Undo available for 60 seconds.");
          }),
        );
      }
    }

    foot.append(actions);
    li.append(meta, body, foot);
    fragment.append(li);
  }

  if (!visible.length) {
    fragment.append(
      el(
        "li",
        "empty",
        query
          ? "No matching clips."
          : filter === "all"
            ? "Capture your clipboard, paste here, or add a file."
            : filter === "codes"
              ? "No active verification codes."
              : "No " + filters[filter].toLowerCase() + " clips.",
      ),
    );
  }
  $("list").replaceChildren(fragment);
  renderFilterCounts();
  updateUndo();
}

async function save(item) {
  const { blob, ...meta } = item;
  if (blob && blob.size > 3 * 1024 * 1024)
    throw Error("This attachment exceeds the popup’s 3 MB limit.");
  const data = blob
    ? await new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(reader.result);
        reader.onerror = () => reject(reader.error);
        reader.readAsDataURL(blob);
      })
    : undefined;
  return message("SAVE_CLIP", { item: { ...meta, data, size: blob?.size } });
}

async function saveMany(items) {
  if (!items.length) throw Error("Clipboard is empty.");
  filter = "all";
  $("search").value = "";
  let lastId = "";
  for (const item of items) {
    const res = await save(item);
    if (res?.createdId) lastId = res.createdId;
  }
  if (lastId) cursor = lastId;
  render();
  toast("Captured in this browser");
}

$("capture").onclick = guard(async () => {
  const probeRes = await sendRuntimeMessage({ type: "PROBE_DESKTOP" });
  linked = Boolean(probeRes?.desktopActive);
  status();
  if (linked) {
    const r = await sendRuntimeMessage({ type: "CAPTURE_DESKTOP" });
    linked = Boolean(r?.desktopActive);
    status();
    if (r?.handled) {
      await refreshDesktopOtps(true);
      toast("Captured by desktop");
      return;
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

$("search").oninput = () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(render, 120);
};

for (const [key, label] of Object.entries(filters)) {
  const b = el("button", "", label);
  b.type = "button";
  b.dataset.filter = key;
  b.onclick = () => {
    filter = key;
    render();
  };
  $("filters").append(b);
}

window.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    if (!$("preferences").hidden) appearance(false);
    else if ($("search").value) {
      $("search").value = "";
      render();
    } else $("search").blur();
    return;
  }
  if (!$("preferences").hidden || e.target.matches("select")) return;
  const input = e.target === $("search");
  const mod = e.ctrlKey || e.metaKey;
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
  const interactive = !isCardHit && Boolean(e.target.closest?.("button,label,a"));
  if (e.key === "Enter" && !interactive) {
    e.preventDefault();
    void guard(copy)(item, e.shiftKey);
    return;
  }
  if (input || e.altKey || interactive) return;
  if (e.key.toLowerCase() === "p" && !item.fromDesktop) {
    e.preventDefault();
    void guard(message)("TOGGLE_PIN", { id: item.id });
  }
  if ((e.key === "Delete" || e.key === "Backspace") && !item.fromDesktop) {
    e.preventDefault();
    void guard(async () => {
      if (item.otpInfo && !item.otpDismissed) {
        await burnOtp(item);
      } else {
        await message("DELETE_ITEM", { id: item.id });
        announce("Clip removed. Undo available for 60 seconds.");
      }
    })();
  }
});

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
    banner.hidden = false;
  } else {
    banner.hidden = true;
  }
}

if ($("check-updates")) {
  $("check-updates").onclick = () => {
    void guard(async () => {
      const btn = $("check-updates");
      btn.disabled = true;
      btn.textContent = "Checking…";
      try {
        const res = await sendRuntimeMessage({ type: "CHECK_UPDATES" });
        renderUpdateBanner(res);
        if (!res?.ok) {
          toast(`Update check: ${res?.error || "failed"}`);
        } else if (res.updateAvailable) {
          toast(`Update available: v${res.latestVersion}`);
        } else {
          toast(`Up to date (v${res.currentVersion})`);
        }
      } finally {
        btn.disabled = false;
        btn.textContent = "Updates";
      }
    })();
  };
}

extension.storage?.onChanged?.addListener((changes, area) => {
  if (area !== "local") return;
  if (changes.unisync_vault_updated_at) {
    void message("GET_STATE").catch(() => {});
  }
  if (changes.unisync_otp_settings?.newValue) {
    otpSettings = { ...otpSettings, ...changes.unisync_otp_settings.newValue };
    render();
  }
});

void guard(async () => {
  await initAppearance();
  const settingsRes = await sendRuntimeMessage({ type: "get_otp_settings" }).catch(() => null);
  if (settingsRes?.settings) otpSettings = { ...otpSettings, ...settingsRes.settings };
  const state = await message("GET_STATE");
  renderUpdateBanner(state?.lastUpdateCheck);
  linked = Boolean(state?.desktopActive);
  status();
  const probeRes = await sendRuntimeMessage({ type: "PROBE_DESKTOP" });
  linked = Boolean(probeRes?.desktopActive);
  status();
  await refreshDesktopOtps(linked);
})();

setInterval(() => {
  updateUndo();
  tickOtpCountdowns();
}, 1000);
