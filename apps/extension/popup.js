const extension = globalThis.browser ?? globalThis.chrome;
import {
  bytes,
  classify,
  copyClip,
  fileClip,
  formats,
  httpUrl,
  language,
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
  linked = false;
let toastTimer;
const el = (tag, css, text) => {
  const n = document.createElement(tag);
  if (css) n.className = css;
  if (text) n.textContent = text;
  return n;
};
function toast(message) {
  $("toast").textContent = message;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => ($("toast").textContent = ""), 3200);
}
function guard(fn) {
  return (...args) =>
    Promise.resolve()
      .then(() => fn(...args))
      .catch((err) => toast(err.message || String(err)));
}
async function message(type, extra = {}) {
  const r = await extension.runtime.sendMessage({ type, ...extra });
  if (!r || r.error) throw Error(r?.error || "Browser storage unavailable.");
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
function status() {
  $("status").textContent = linked
    ? "E2EE · Desktop linked"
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
  b.onclick = (e) => {
    e.stopPropagation();
    void guard(fn)();
  };
  return b;
}
async function copy(item, plainOnly = false) {
  const blob = item.data ? await (await fetch(item.data)).blob() : undefined;
  await copyClip({ ...item, blob }, plainOnly);
  window.close();
}
function updateUndo() {
  const item = all
    .filter((i) => i.removedUntil > Date.now())
    .sort((a, b) => b.removedUntil - a.removedUntil)[0];
  $("undo-bar").hidden = !item;
  if (item) {
    $("undo-bar").firstElementChild.textContent =
      "Clip removed · " +
      Math.ceil((item.removedUntil - Date.now()) / 1000) +
      "s";
    $("undo").onclick = guard(() => message("UNDO", { id: item.id }));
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
  for (const item of visible) {
    const li = el("li", "card" + (item.id === cursor ? " selected" : ""));
    li.dataset.id = item.id;
    li.tabIndex = item.id === cursor ? 0 : -1;
    li.setAttribute(
      "aria-label",
      item.kind +
        " from " +
        (item.source || "Browser") +
        ". " +
        item.text.slice(0, 80) +
        (item.pinned ? ". Pinned" : ""),
    );
    li.onclick = guard(() => copy(item));
    const meta = el("div", "meta"),
      icon = el("span", "", symbols[item.kind]);
    icon.style.color = "var(--contentType-" + item.kind + ")";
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
        new Date(item.createdAt).toLocaleTimeString([], {
          hour: "2-digit",
          minute: "2-digit",
        }),
      ),
    );
    if (item.pinned) meta.append(el("span", "", "Pinned"));
    const body = el("div", "preview " + item.kind);
    switch (item.kind) {
      case "color": {
        const swatch = el("i");
        swatch.style.backgroundColor = item.text;
        body.append(swatch, formats(item.text).HEX);
        break;
      }
      case "url":
        body.append(
          el("span", "domain", httpUrl(item.text)?.hostname),
          el("div", "", item.text),
        );
        break;
      case "image": {
        const img = el("img");
        img.src = item.data;
        img.alt = item.name || "Clipboard image";
        body.append(img, item.text);
        break;
      }
      case "file":
        body.textContent =
          item.text + " · " + bytes(item.size || 0) + " · Cached";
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
    actions.append(
      action("Copy", () => copy(item)),
      action(item.pinned ? "Unpin" : "Pin", () =>
        message("TOGGLE_PIN", { id: item.id }),
      ),
      action("Remove", () => message("DELETE_ITEM", { id: item.id })),
    );
    if (item.kind === "file")
      actions.prepend(
        action("Download", () => {
          const a = el("a");
          a.href = item.data;
          a.download = item.name || "clipboard-file";
          a.click();
        }),
      );
    foot.append(actions);
    li.append(meta, body, foot);
    fragment.append(li);
  }
  if (!visible.length)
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
  await message("SAVE_CLIP", { item: { ...meta, data, size: blob?.size } });
}
async function saveMany(items) {
  if (!items.length) throw Error("Clipboard is empty.");
  filter = "all";
  $("search").value = "";
  for (const item of items) await save(item);
  cursor =
    all.find((i) => !i.removedUntil && i.text === items.at(-1).text)?.id || "";
  render();
  toast("Captured in this browser");
}
$("capture").onclick = guard(async () => {
  if (linked) {
    const r = await message("CAPTURE_DESKTOP");
    linked = r.desktopActive;
    status();
    if (r.handled) {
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
$("import-file").onchange = guard(async (e) => {
  const input = e.target;
  const files = Array.from(input.files, (f) => fileClip(f, f.name));
  input.value = "";
  await saveMany(files);
});
$("choose-file").onkeydown = (e) => {
  if (["Enter", " "].includes(e.key)) {
    e.preventDefault();
    $("import-file").click();
  }
};
window.addEventListener("paste", (e) => {
  if (e.target.matches("input,select")) return;
  const clips = transferred(e.clipboardData);
  if (clips.length) {
    e.preventDefault();
    void guard(saveMany)(clips);
  }
});
$("search").oninput = render;
for (const [key, label] of Object.entries(filters)) {
  const b = el("button", "", label);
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
  if (
    (!input && e.key === "/") ||
    ((e.ctrlKey || e.metaKey) && e.key === "f")
  ) {
    e.preventDefault();
    $("search").focus();
    return;
  }
  const item = visible.find((i) => i.id === cursor);
  if (
    (e.ctrlKey || e.metaKey) &&
    e.key === "z" &&
    !input &&
    !$("undo-bar").hidden
  ) {
    e.preventDefault();
    $("undo").click();
    return;
  }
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
    cursor = visible[idx].id;
    render();
    const row = $("list").children[idx];
    row.focus({ preventScroll: true });
    row.scrollIntoView({ block: "nearest" });
    return;
  }
  if (e.key === "Enter" && !e.target.closest("button,label")) {
    e.preventDefault();
    void guard(copy)(item, e.shiftKey);
    return;
  }
  if (input || e.altKey) return;
  if (e.key.toLowerCase() === "p") {
    e.preventDefault();
    void guard(message)("TOGGLE_PIN", { id: item.id });
  }
  if (e.key === "Delete") {
    e.preventDefault();
    void guard(message)("DELETE_ITEM", { id: item.id });
  }
});
function renderUpdateBanner(info) {
  const banner = $("update-banner");
  if (!banner) return;
  if (info && info.updateAvailable && info.downloadUrl) {
    $("update-banner-text").textContent = `UniSync v${info.latestVersion} available${info.hasSparkleSignature ? " (Sparkle signed)" : ""}`;
    $("update-download-link").href = info.downloadUrl;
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
        const res = await new Promise((resolve) =>
          chrome.runtime.sendMessage({ type: "CHECK_UPDATES" }, resolve),
        );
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

void guard(async () => {
  await initAppearance();
  const state = await message("GET_STATE");
  renderUpdateBanner(state?.lastUpdateCheck);
  linked = (await message("PROBE_DESKTOP")).desktopActive;
  status();
})();
setInterval(updateUndo, 1000);
