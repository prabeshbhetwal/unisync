const extension = globalThis.browser ?? globalThis.chrome;
import {
  bytes,
  classify,
  copyClip,
  download,
  fileClip,
  formats,
  httpUrl,
  language,
  middleTruncate,
  plain,
  readClipboard,
  transferred,
} from "./clipboard.js";

import { initAppearance } from "./appearance.js";
const $ = (id) => document.getElementById(id);
const filters = {
  all: "All",
  pinned: "Pinned",
  text: "Text",
  url: "Links",
  code: "Code",
  color: "Colors",
  image: "Images",
  file: "Files",
  html: "Rich",
};
const symbols = {
  text: "T",
  url: "↗",
  code: "〈〉",
  color: "◧",
  image: "▧",
  file: "▤",
  html: "✧",
};

let filter = "all",
  all = [],
  visible = [],
  cursor = "",
  linked = false,
  hadActiveUndo = false;
let toastTimer, searchTimer;

const el = (tag, css, text) => {
  const n = document.createElement(tag);
  if (css) n.className = css;
  if (text) n.textContent = text;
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
    all = r.items.map((i) => ({ ...i, kind: i.kind || classify(i.text) }));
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

function action(label, fn) {
  const b = el("button", "", label);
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
  const blob = dataUrlToBlob(item.data);
  await copyClip({ ...item, blob }, plainOnly);
  cursor = item.id;
  try {
    await message("PROMOTE_ITEM", { id: item.id });
  } catch {
    /* Clipboard write already succeeded. */
  }
  toast(plainOnly ? "Copied plain text" : "Copied");
  setTimeout(() => window.close(), 180);
}

function updateUndo() {
  const item = all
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

function render() {
  const query = $("search").value.toLowerCase();
  visible = all.filter(
    (i) =>
      !i.removedUntil &&
      (filter === "all" ||
        (filter === "pinned" ? i.pinned : i.kind === filter)) &&
      (i.text + " " + (i.source || "Browser")).toLowerCase().includes(query),
  );
  if (!visible.some((i) => i.id === cursor)) cursor = visible[0]?.id || "";
  const fragment = document.createDocumentFragment();
  for (let index = 0; index < visible.length; index++) {
    const item = visible[index];
    const isSelected = item.id === cursor;
    const li = el("li", "card" + (isSelected ? " selected" : ""));
    li.dataset.id = item.id;

    // Dedicated overlay button prevents invalid nested <button> inside interactive <li>.
    const hit = el("button", "card-hit");
    hit.type = "button";
    hit.tabIndex = isSelected ? 0 : -1;
    hit.setAttribute("aria-pressed", String(isSelected));
    hit.setAttribute(
      "aria-label",
      item.kind +
        " from " +
        (item.source || "Browser") +
        ". " +
        item.text.slice(0, 80) +
        (item.pinned ? ". Pinned" : ""),
    );
    hit.onclick = guard(() => {
      updateSelectionInPlace(item.id);
      return copy(item);
    });
    li.append(hit);

    const meta = el("div", "meta"),
      icon = el("span", "", symbols[item.kind]);
    icon.style.color = "var(--contentType-" + item.kind + ")";
    icon.setAttribute("aria-hidden", "true");
    const title =
      item.kind === "url"
        ? "Link"
        : item.kind === "html"
          ? "Rich HTML"
          : item.kind;
    meta.append(
      icon,
      el("b", "", title),
      el(
        "time",
        "",
        new Date(item.updatedAt ?? item.createdAt).toLocaleTimeString([], {
          hour: "2-digit",
          minute: "2-digit",
        }),
      ),
    );
    if (item.pinned) meta.append(el("span", "", "Pinned"));

    const body = el("div", "preview " + item.kind);
    switch (item.kind) {
      case "color": {
        const c = formats(item.text);
        const wrap = el("span", "swatch-wrap checker");
        const swatch = el("i");
        swatch.style.backgroundColor = c.RGB;
        wrap.append(swatch);
        body.append(wrap, c.HEX);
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
      default:
        body.textContent = item.text.slice(0, 1200);
    }

    const foot = el("div", "card-foot"),
      actions = el("div", "actions");
    foot.append(el("span", "source", item.source || "Browser"));
    if (item.kind === "code") foot.append(language(item.text));
    if (index < 9) {
      const slot = el("kbd", "slot-hint", (navigator.platform.includes("Mac") ? "⌘" : "Ctrl+") + (index + 1));
      foot.append(slot);
    }
    if (item.kind === "file" || (item.kind === "image" && item.data)) {
      actions.append(action("Download", () => downloadItem(item)));
    }
    if (item.kind !== "file") {
      actions.append(action("Copy", () => copy(item)));
    } else {
      actions.append(action("Copy name", () => copy(item, true)));
    }
    actions.append(
      action(item.pinned ? "Unpin" : "Pin", () =>
        message("TOGGLE_PIN", { id: item.id }),
      ),
      action("Remove", async () => {
        await message("DELETE_ITEM", { id: item.id });
        announce("Clip removed. Undo available for 60 seconds.");
      }),
    );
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
            : "No " + filters[filter].toLowerCase() + " clips.",
      ),
    );
  }
  $("list").replaceChildren(fragment);
  for (const btn of $("filters").children)
    btn.setAttribute("aria-pressed", String(btn.dataset.filter === filter));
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
  if (e.key.toLowerCase() === "p") {
    e.preventDefault();
    void guard(message)("TOGGLE_PIN", { id: item.id });
  }
  if (e.key === "Delete" || e.key === "Backspace") {
    e.preventDefault();
    void guard(async () => {
      await message("DELETE_ITEM", { id: item.id });
      announce("Clip removed. Undo available for 60 seconds.");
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
    $("update-banner-text").textContent = `UniSync v${info.latestVersion} available${info.hasSparkleSignature ? " (Sparkle signed)" : ""}`;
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
  if (area === "local" && changes.unisync_vault_updated_at) {
    void message("GET_STATE").catch(() => {});
  }
});

void guard(async () => {
  await initAppearance();
  const state = await message("GET_STATE");
  renderUpdateBanner(state?.lastUpdateCheck);
  linked = Boolean(state?.desktopActive);
  status();
  const probeRes = await sendRuntimeMessage({ type: "PROBE_DESKTOP" });
  linked = Boolean(probeRes?.desktopActive);
  status();
})();
setInterval(updateUndo, 1000);
