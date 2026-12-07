const extension = globalThis.browser ?? globalThis.chrome;
// The worker owns mutations so overlapping popup requests cannot lose clips.
const hosts = ["org.unisync.host", "org.unisync.desktop"];
const limit = 250;
const DEFAULT_APPCAST_URL =
  "https://github.com/prabeshbhetwal/unisync/releases/latest/download/appcast.xml";
let activeHost;
let queue = Promise.resolve();
let vaultKey;

function compareSemver(a, b) {
  const pa = String(a || "0.0.0")
    .replace(/^v/i, "")
    .split(".")
    .map((n) => parseInt(n, 10) || 0);
  const pb = String(b || "0.0.0")
    .replace(/^v/i, "")
    .split(".")
    .map((n) => parseInt(n, 10) || 0);
  const len = Math.max(pa.length, pb.length);
  for (let i = 0; i < len; i++) {
    const da = pa[i] || 0;
    const db = pb[i] || 0;
    if (da !== db) return da > db ? 1 : -1;
  }
  return 0;
}

function parseAppcastForBrowser(xmlText) {
  const itemMatches = xmlText.match(/<item\b[\s\S]*?<\/item>/gi) || [];
  let best = null;
  for (const block of itemMatches) {
    const encMatch = block.match(/<enclosure\b([^>]*?)\/?>/i);
    if (!encMatch) continue;
    const attrs = encMatch[1];
    const osMatch = attrs.match(/sparkle:os="([^"]+)"/i);
    const osVal = (osMatch ? osMatch[1] : "").toLowerCase();
    if (osVal && osVal !== "browser" && osVal !== "extension" && osVal !== "chrome") {
      continue;
    }
    const urlMatch = attrs.match(/\burl="([^"]+)"/i);
    const sigMatch = attrs.match(/sparkle:edSignature="([^"]+)"/i);
    const shortVerMatch =
      block.match(/<sparkle:shortVersionString>([^<]+)<\/sparkle:shortVersionString>/i) ||
      attrs.match(/sparkle:shortVersionString="([^"]+)"/i);
    const verMatch =
      block.match(/<sparkle:version>([^<]+)<\/sparkle:version>/i) ||
      attrs.match(/sparkle:version="([^"]+)"/i);
    const version = (shortVerMatch?.[1] || verMatch?.[1] || "").trim();
    if (!version || !urlMatch?.[1]) continue;

    if (!best || compareSemver(version, best.version) > 0) {
      best = {
        version,
        downloadUrl: urlMatch[1],
        edSignature: sigMatch?.[1] || null,
      };
    }
  }
  return best;
}

async function checkSparkleUpdates(customUrl) {
  const currentVersion = extension.runtime.getManifest().version;
  const feedUrl = customUrl || DEFAULT_APPCAST_URL;
  try {
    const resp = await fetch(feedUrl, { cache: "no-store" });
    if (!resp.ok) {
      return {
        ok: false,
        currentVersion,
        updateAvailable: false,
        error: `Appcast HTTP ${resp.status}`,
      };
    }
    const xml = await resp.text();
    const latest = parseAppcastForBrowser(xml);
    if (!latest) {
      return {
        ok: true,
        currentVersion,
        latestVersion: currentVersion,
        updateAvailable: false,
        feedUrl,
      };
    }
    const updateAvailable = compareSemver(latest.version, currentVersion) > 0;
    const result = {
      ok: true,
      currentVersion,
      latestVersion: latest.version,
      updateAvailable,
      downloadUrl: latest.downloadUrl,
      hasSparkleSignature: Boolean(latest.edSignature),
      checkedAt: Date.now(),
      feedUrl,
    };
    await extension.storage.local.set({ unisync_last_update_check: result });
    return result;
  } catch (err) {
    return {
      ok: false,
      currentVersion,
      updateAvailable: false,
      error: String(err),
    };
  }
}

function native(host, message) {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(null), 1800);
    try {
      chrome.runtime.sendNativeMessage(host, message, (reply) => {
        const failed = chrome.runtime.lastError;
        clearTimeout(timer);
        resolve(failed ? null : reply);
      });
    } catch {
      clearTimeout(timer);
      resolve(null);
    }
  });
}

async function probe() {
  activeHost = undefined;
  for (const host of hosts) {
    if ((await native(host, { type: "ping" }))?.ok) {
      activeHost = host;
      break;
    }
  }
  return { desktopActive: Boolean(activeHost) };
}

async function key() {
  if (vaultKey) return vaultKey;
  const database = await new Promise((resolve, reject) => {
    const open = indexedDB.open("unisync-private", 1);
    open.onupgradeneeded = () => open.result.createObjectStore("keys");
    open.onsuccess = () => resolve(open.result);
    open.onerror = () => reject(open.error);
  });
  try {
    const generated = await crypto.subtle.generateKey(
      { name: "AES-GCM", length: 256 },
      false,
      ["encrypt", "decrypt"],
    );
    vaultKey = await new Promise((resolve, reject) => {
      const tx = database.transaction("keys", "readwrite"),
        store = tx.objectStore("keys"),
        read = store.get("workspace");
      let winner;
      read.onsuccess = () => {
        winner = read.result || generated;
        if (!read.result) store.add(winner, "workspace");
      };
      tx.oncomplete = () => resolve(winner);
      tx.onabort = () => reject(tx.error);
    });
    return vaultKey;
  } finally {
    database.close();
  }
}

function encode64(buffer) {
  const bytes = new Uint8Array(buffer),
    parts = [];
  for (let i = 0; i < bytes.length; i += 16384)
    parts.push(String.fromCharCode(...bytes.subarray(i, i + 16384)));
  return btoa(parts.join(""));
}
const from64 = (s) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));

async function storeItems(items) {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const data = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv },
    await key(),
    new TextEncoder().encode(JSON.stringify(items)),
  );
  await extension.storage.local.set({
    unisync_vault: { iv: encode64(iv), data: encode64(data) },
  });
}

async function getItems() {
  const { unisync_vault: vault, unisync_items: legacy } =
    await extension.storage.local.get(["unisync_vault", "unisync_items"]);
  if (!vault) {
    const items = Array.isArray(legacy) ? legacy : [];
    if (legacy) {
      await storeItems(items);
      await extension.storage.local.remove("unisync_items");
    }
    return items;
  }
  const decrypted = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: from64(vault.iv) },
    await key(),
    from64(vault.data),
  );
  if (legacy) await extension.storage.local.remove("unisync_items");
  return JSON.parse(new TextDecoder().decode(decrypted));
}

async function dispatch(msg) {
  if (msg.type === "CHECK_UPDATES") return checkSparkleUpdates(msg.feedUrl);
  if (msg.type === "PROBE_DESKTOP") return probe();
  if (msg.type === "CAPTURE_DESKTOP") {
    if (!activeHost) await probe();
    if (activeHost && (await native(activeHost, { type: "capture_now" }))?.ok)
      return { handled: true, desktopActive: true };
    return { handled: false, ...(await probe()) };
  }
  const stored = await getItems();
  const items = stored.filter(
    (i) => !i.removedUntil || i.removedUntil > Date.now(),
  );
  let changed = stored.length !== items.length;
  switch (msg.type) {
    case "GET_STATE":
      break;
    case "SAVE_CLIP": {
      const item = msg.item || { text: msg.text };
      if (!item.text && !item.data) throw Error("Clipboard is empty.");
      const existing = items.findIndex(
        (i) =>
          !i.removedUntil &&
          i.text === item.text &&
          i.data === item.data &&
          (i.kind || "text") === (item.kind || "text"),
      );
      const previous = existing >= 0 ? items.splice(existing, 1)[0] : null;
      items.unshift({
        ...item,
        id: previous?.id || crypto.randomUUID(),
        pinned: previous?.pinned || false,
        createdAt: Date.now(),
      });
      changed = true;
      break;
    }
    case "TOGGLE_PIN":
    case "DELETE_ITEM":
    case "UNDO": {
      const item = items.find((i) => i.id === msg.id);
      if (item) {
        if (msg.type === "DELETE_ITEM") item.removedUntil = Date.now() + 60000;
        else if (msg.type === "UNDO") delete item.removedUntil;
        else item.pinned = !item.pinned;
        changed = true;
      }
      break;
    }
    default:
      throw Error("Unknown clipboard action.");
  }
  items.sort(
    (a, b) => Number(b.pinned) - Number(a.pinned) || b.createdAt - a.createdAt,
  );
  let recent = 0;
  const kept = items.filter(
    (i) => i.pinned || i.removedUntil || ++recent <= limit,
  );
  if (changed) await storeItems(kept);
  const extra = await extension.storage.local.get(["unisync_last_update_check"]);
  return {
    ok: true,
    items: kept,
    desktopActive: Boolean(activeHost),
    version: extension.runtime.getManifest().version,
    lastUpdateCheck: extra.unisync_last_update_check || null,
  };
}

chrome.runtime.onMessage.addListener((msg, sender, respond) => {
  if (sender.id !== chrome.runtime.id) return false;
  const next = queue.then(() => dispatch(msg));
  queue = next.catch(() => {});
  next.then(respond, (e) =>
    respond({ ok: false, error: e.message || String(e) }),
  );
  return true;
});
