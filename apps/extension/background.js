const extension = globalThis.browser ?? globalThis.chrome;
// Vault mutations serialize on `queue`; network update checks and desktop probes run independently so they never deadlock clipboard actions.
const hosts = ["org.unisync.host", "org.unisync.desktop"];
const limit = 250;
const PROBE_TTL_MS = 10_000;
const DEFAULT_APPCAST_URL =
  "https://github.com/prabeshbhetwal/unisync/releases/latest/download/appcast.xml";
let activeHost;
let lastProbeAt = 0;
let queue = Promise.resolve();
let vaultKeyPromise;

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

function validateHttpsUrl(raw) {
  try {
    const parsed = new URL(String(raw || "").trim());
    if (parsed.protocol === "https:") return parsed.href;
  } catch {
    /* Invalid URL */
  }
  return null;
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
    const safeUrl = validateHttpsUrl(urlMatch?.[1]);
    const sigMatch = attrs.match(/sparkle:edSignature="([^"]+)"/i);
    const shortVerMatch =
      block.match(/<sparkle:shortVersionString>([^<]+)<\/sparkle:shortVersionString>/i) ||
      attrs.match(/sparkle:shortVersionString="([^"]+)"/i);
    const verMatch =
      block.match(/<sparkle:version>([^<]+)<\/sparkle:version>/i) ||
      attrs.match(/sparkle:version="([^"]+)"/i);
    const version = (shortVerMatch?.[1] || verMatch?.[1] || "").trim();
    if (!version || !safeUrl) continue;

    if (!best || compareSemver(version, best.version) > 0) {
      best = {
        version,
        downloadUrl: safeUrl,
        edSignature: sigMatch?.[1] || null,
      };
    }
  }
  return best;
}

async function checkSparkleUpdates(customUrl) {
  const currentVersion = extension.runtime.getManifest().version;
  const feedUrl = customUrl ? validateHttpsUrl(customUrl) : DEFAULT_APPCAST_URL;
  if (!feedUrl) {
    return {
      ok: false,
      currentVersion,
      updateAvailable: false,
      error: "Update URL must use HTTPS.",
    };
  }
  try {
    const resp = await fetch(feedUrl, {
      cache: "no-store",
      signal: AbortSignal.timeout(10_000),
    });
    if (!resp.ok) {
      return {
        ok: false,
        currentVersion,
        updateAvailable: false,
        error: `Update server returned HTTP ${resp.status}`,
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
      error: err?.name === "TimeoutError" ? "Update check timed out." : String(err),
    };
  }
}

function native(host, message, timeoutMs = 900) {
  return new Promise((resolve) => {
    let settled = false;
    const finish = (val) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(val);
    };
    const timer = setTimeout(() => finish(null), timeoutMs);
    try {
      if (typeof globalThis.browser?.runtime?.sendNativeMessage === "function") {
        globalThis.browser.runtime
          .sendNativeMessage(host, message)
          .then((reply) => finish(reply ?? null))
          .catch(() => finish(null));
        return;
      }
      if (typeof extension?.runtime?.sendNativeMessage === "function") {
        extension.runtime.sendNativeMessage(host, message, (reply) => {
          const failed = extension.runtime.lastError;
          finish(failed ? null : (reply ?? null));
        });
        return;
      }
      finish(null);
    } catch {
      finish(null);
    }
  });
}

async function readCachedProbe() {
  if (Date.now() - lastProbeAt < PROBE_TTL_MS && lastProbeAt > 0) {
    return { activeHost, fresh: true };
  }
  try {
    if (extension.storage?.session) {
      const { unisync_desktop_probe: cached } =
        await extension.storage.session.get("unisync_desktop_probe");
      if (cached && Date.now() - cached.checkedAt < PROBE_TTL_MS) {
        activeHost = cached.activeHost || undefined;
        lastProbeAt = cached.checkedAt;
        return { activeHost, fresh: true };
      }
    }
  } catch {
    /* session storage optional */
  }
  return { activeHost: undefined, fresh: false };
}

async function saveCachedProbe(host) {
  activeHost = host || undefined;
  lastProbeAt = Date.now();
  try {
    if (extension.storage?.session) {
      await extension.storage.session.set({
        unisync_desktop_probe: { activeHost: activeHost || null, checkedAt: lastProbeAt },
      });
    }
  } catch {
    /* session storage optional */
  }
}

async function probe(force = false) {
  if (!force) {
    const cached = await readCachedProbe();
    if (cached.fresh) return { ok: true, desktopActive: Boolean(cached.activeHost) };
  }
  const results = await Promise.all(
    hosts.map(async (host) => ((await native(host, { type: "ping" }))?.ok ? host : null)),
  );
  const found = results.find(Boolean) || undefined;
  await saveCachedProbe(found);
  return { ok: true, desktopActive: Boolean(found) };
}

function openVaultDb() {
  return new Promise((resolve, reject) => {
    const open = indexedDB.open("unisync-private", 2);
    open.onupgradeneeded = () => {
      const db = open.result;
      if (!db.objectStoreNames.contains("keys")) db.createObjectStore("keys");
      if (!db.objectStoreNames.contains("items")) {
        db.createObjectStore("items", { keyPath: "id" });
      }
    };
    open.onsuccess = () => resolve(open.result);
    open.onerror = () => reject(open.error);
  });
}

async function getKey() {
  if (!vaultKeyPromise) {
    vaultKeyPromise = (async () => {
      const database = await openVaultDb();
      try {
        const existing = await new Promise((resolve, reject) => {
          const tx = database.transaction("keys", "readonly");
          const read = tx.objectStore("keys").get("workspace");
          read.onsuccess = () => resolve(read.result || null);
          read.onerror = () => reject(read.error);
        });
        if (existing) return existing;
        const generated = await crypto.subtle.generateKey(
          { name: "AES-GCM", length: 256 },
          false,
          ["encrypt", "decrypt"],
        );
        return await new Promise((resolve, reject) => {
          const tx = database.transaction("keys", "readwrite");
          const store = tx.objectStore("keys");
          const read = store.get("workspace");
          let winner;
          read.onsuccess = () => {
            winner = read.result || generated;
            if (!read.result) store.put(winner, "workspace");
          };
          tx.oncomplete = () => resolve(winner);
          tx.onabort = () => reject(tx.error);
        });
      } finally {
        database.close();
      }
    })().catch((err) => {
      vaultKeyPromise = undefined;
      throw err;
    });
  }
  return vaultKeyPromise;
}

const from64 = (s) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));

async function encryptItem(item, cryptoKey) {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const data = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv, additionalData: new TextEncoder().encode(item.id) },
    cryptoKey,
    new TextEncoder().encode(JSON.stringify(item)),
  );
  return { id: item.id, iv, data };
}

async function decryptRow(row, cryptoKey) {
  const decrypted = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: row.iv, additionalData: new TextEncoder().encode(row.id) },
    cryptoKey,
    row.data,
  );
  return JSON.parse(new TextDecoder().decode(decrypted));
}

async function putEncryptedItems(items) {
  const cryptoKey = await getKey();
  const rows = await Promise.all(items.map((item) => encryptItem(item, cryptoKey)));
  const db = await openVaultDb();
  try {
    await new Promise((resolve, reject) => {
      const tx = db.transaction("items", "readwrite");
      const store = tx.objectStore("items");
      store.clear();
      for (const row of rows) store.put(row);
      tx.oncomplete = () => resolve();
      tx.onabort = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
  await extension.storage.local.set({ unisync_vault_updated_at: Date.now() });
}

async function migrateLegacyStorage(cryptoKey) {
  const { unisync_vault: legacyVault, unisync_items: legacyItems } =
    await extension.storage.local.get(["unisync_vault", "unisync_items"]);
  if (!legacyVault && !legacyItems) return null;
  let migrated = [];
  if (legacyVault) {
    const decrypted = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: from64(legacyVault.iv) },
      cryptoKey,
      from64(legacyVault.data),
    );
    const parsed = JSON.parse(new TextDecoder().decode(decrypted));
    migrated = Array.isArray(parsed) ? parsed : [];
  } else if (Array.isArray(legacyItems)) {
    migrated = legacyItems;
  }
  const normalized = migrated.map((item) => ({
    ...item,
    id: item.id || crypto.randomUUID(),
  }));
  await putEncryptedItems(normalized);
  await extension.storage.local.remove(["unisync_vault", "unisync_items"]);
  return normalized;
}

async function getItems() {
  const cryptoKey = await getKey();
  const migrated = await migrateLegacyStorage(cryptoKey);
  if (migrated !== null) return { items: migrated, corrupted: 0 };

  const db = await openVaultDb();
  let rows;
  try {
    rows = await new Promise((resolve, reject) => {
      const tx = db.transaction("items", "readonly");
      const req = tx.objectStore("items").getAll();
      req.onsuccess = () => resolve(req.result || []);
      req.onerror = () => reject(req.error);
    });
  } finally {
    db.close();
  }
  if (!rows.length) return { items: [], corrupted: 0 };
  const settled = await Promise.allSettled(rows.map((row) => decryptRow(row, cryptoKey)));
  const items = [];
  let corrupted = 0;
  for (const res of settled) {
    if (res.status === "fulfilled") items.push(res.value);
    else corrupted += 1;
  }
  if (items.length === 0 && corrupted > 0) {
    const err = new Error("Encrypted browser vault key does not match stored clips.");
    err.vaultCorrupted = true;
    throw err;
  }
  return { items, corrupted };
}

async function resetVault() {
  const db = await openVaultDb();
  try {
    await new Promise((resolve, reject) => {
      const tx = db.transaction(["keys", "items"], "readwrite");
      tx.objectStore("items").clear();
      tx.objectStore("keys").clear();
      tx.oncomplete = () => resolve();
      tx.onabort = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
  vaultKeyPromise = undefined;
  await extension.storage.local.remove(["unisync_vault", "unisync_items"]);
  await extension.storage.local.set({ unisync_vault_updated_at: Date.now() });
  return {
    ok: true,
    items: [],
    corrupted: 0,
    desktopActive: Boolean(activeHost),
    version: extension.runtime.getManifest().version,
  };
}

async function dispatchVault(msg) {
  if (msg.type === "RESET_VAULT") return resetVault();
  const { items: stored, corrupted } = await getItems();
  const now = Date.now();
  const items = stored.filter((i) => !i.removedUntil || i.removedUntil > now);
  let changed = stored.length !== items.length;
  let createdId = null;

  switch (msg.type) {
    case "GET_STATE":
    case "PURGE_EXPIRED":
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
      const id = previous?.id || crypto.randomUUID();
      const stamp = Date.now();
      createdId = id;
      items.unshift({
        ...item,
        id,
        pinned: previous?.pinned || false,
        createdAt: previous?.createdAt || stamp,
        updatedAt: stamp,
      });
      changed = true;
      break;
    }
    case "PROMOTE_ITEM": {
      const item = items.find((i) => i.id === msg.id && !i.removedUntil);
      if (item) {
        const maxTs = items.reduce(
          (max, entry) => Math.max(max, entry.updatedAt ?? entry.createdAt ?? 0),
          0,
        );
        item.updatedAt = Math.max(Date.now(), maxTs + 1);
        changed = true;
      }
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
    (a, b) =>
      Number(b.pinned) - Number(a.pinned) ||
      (b.updatedAt ?? b.createdAt) - (a.updatedAt ?? a.createdAt),
  );
  let recent = 0;
  const kept = items.filter(
    (i) => i.pinned || i.removedUntil || ++recent <= limit,
  );
  if (changed) await putEncryptedItems(kept);
  const cachedProbe = await readCachedProbe();
  const extra = await extension.storage.local.get(["unisync_last_update_check"]);
  return {
    ok: true,
    items: kept,
    corrupted,
    createdId,
    desktopActive: Boolean(cachedProbe.activeHost),
    version: extension.runtime.getManifest().version,
    lastUpdateCheck: extra.unisync_last_update_check || null,
  };
}

async function dispatchAsync(msg) {
  if (msg.type === "CHECK_UPDATES") return checkSparkleUpdates(msg.feedUrl);
  if (msg.type === "PROBE_DESKTOP") return probe(Boolean(msg.force));
  if (msg.type === "CAPTURE_DESKTOP") {
    const cached = await readCachedProbe();
    let host = cached.activeHost;
    if (!host) {
      await probe(true);
      host = activeHost;
    }
    if (host && (await native(host, { type: "capture_now" }, 1800))?.ok) {
      return { ok: true, handled: true, desktopActive: true };
    }
    const fresh = await probe(true);
    return { ok: true, handled: false, desktopActive: fresh.desktopActive };
  }
  return null;
}

extension.runtime.onMessage.addListener((msg, sender, respond) => {
  if (sender.id !== extension.runtime.id) return false;
  if (["CHECK_UPDATES", "PROBE_DESKTOP", "CAPTURE_DESKTOP"].includes(msg?.type)) {
    dispatchAsync(msg).then(respond, (e) =>
      respond({ ok: false, error: e?.message || String(e) }),
    );
    return true;
  }
  const next = queue.then(() => dispatchVault(msg));
  queue = next.catch(() => {});
  next.then(respond, (e) =>
    respond({
      ok: false,
      vaultCorrupted: Boolean(e?.vaultCorrupted),
      error: e?.message || String(e),
    }),
  );
  return true;
});
