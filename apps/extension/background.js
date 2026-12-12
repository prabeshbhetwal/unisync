const extension = globalThis.browser ?? globalThis.chrome;
// Vault mutations serialize on `queue`; network update checks, OTP lookups, and desktop probes run independently so they never deadlock clipboard actions.
const hosts = ["org.unisync.host", "org.unisync.desktop"];
const limit = 250;
const PROBE_TTL_MS = 10_000;
const OTP_CACHE_TTL_MS = 3_000;
const DEFAULT_APPCAST_URL =
  "https://github.com/prabeshbhetwal/unisync/releases/latest/download/appcast.xml";
const DEFAULT_OTP_SETTINGS = Object.freeze({
  enabled: true,
  burnAfterPaste: false,
  maskByDefault: false,
  mutedDomains: [],
  defaultTtlSecs: 300,
});

let activeHost;
let lastProbeAt = 0;
let queue = Promise.resolve();
let vaultKeyPromise;
let otpCache = { items: null, fetchedAt: 0, desktopActive: false };
let otpSettingsCache = null;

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

function normalizeHostname(raw) {
  if (!raw) return "";
  let host = String(raw).trim().toLowerCase();
  if (host.includes("://")) {
    try {
      host = new URL(host).hostname.toLowerCase();
    } catch {
      /* keep raw */
    }
  }
  host = host.split(/[/?#:]/)[0].replace(/^\.+|\.+$/g, "");
  return host.replace(/^www\./, "");
}

function normalizeOtpCode(raw) {
  const trimmed = String(raw || "").trim();
  const dashIdx = trimmed.indexOf("-");
  if (dashIdx > 0 && dashIdx <= 3) {
    const prefix = trimmed.slice(0, dashIdx);
    const restCompact = trimmed.slice(dashIdx + 1).replace(/[\s-\u00A0]/g, "");
    if (/^[A-Za-z]{1,3}$/.test(prefix) && /^\d{4,8}$/.test(restCompact)) {
      return restCompact;
    }
  }
  return trimmed.replace(/[\s-\u00A0]/g, "");
}

function normalizeOtpChannel(raw) {
  const s = String(raw || "")
    .trim()
    .toLowerCase();
  if (s === "sms" || s === "text" || s === "messages") return "sms";
  if (s === "email" || s === "mail") return "email";
  if (s === "notification" || s === "notif") return "notification";
  if (s === "imap") return "imap";
  if (s === "shortcut" || s === "shortcuts") return "shortcut";
  return "clipboard";
}

function domainMatchScore(pageHostname, domainHint, serviceName) {
  const host = normalizeHostname(pageHostname);
  if (!host) return 0;
  const hint = normalizeHostname(domainHint);
  if (hint) {
    if (host === hint) return 300;
    if (host.endsWith("." + hint) || hint.endsWith("." + host)) return 200;
    const hintStem = hint.split(".")[0];
    if (hintStem && hintStem.length >= 3 && host.split(".").includes(hintStem)) {
      return 120;
    }
  }
  if (serviceName) {
    const svc = String(serviceName)
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9]/g, "");
    if (svc.length >= 3) {
      const hostCompact = host.replace(/[^a-z0-9.]/g, "");
      if (hostCompact.split(".").some((part) => part === svc || part.includes(svc))) {
        return 100;
      }
    }
  }
  return 0;
}

function sanitizeOtpSettings(raw) {
  const src = raw && typeof raw === "object" ? raw : {};
  const mutedRaw = Array.isArray(src.mutedDomains) ? src.mutedDomains : [];
  const mutedSet = new Set();
  for (const entry of mutedRaw) {
    const h = normalizeHostname(entry);
    if (h) mutedSet.add(h);
  }
  const ttlRaw = Number(src.defaultTtlSecs);
  const defaultTtlSecs = Number.isFinite(ttlRaw)
    ? Math.max(60, Math.min(3600, Math.round(ttlRaw)))
    : DEFAULT_OTP_SETTINGS.defaultTtlSecs;
  return {
    enabled: src.enabled !== false,
    burnAfterPaste: Boolean(src.burnAfterPaste),
    maskByDefault: Boolean(src.maskByDefault),
    mutedDomains: Array.from(mutedSet),
    defaultTtlSecs,
  };
}

async function getOtpSettings() {
  if (otpSettingsCache) return otpSettingsCache;
  try {
    const stored = await extension.storage.local.get([
      "unisync_otp_settings",
      "unisync_appearance",
    ]);
    const sanitized = sanitizeOtpSettings(stored.unisync_otp_settings);
    const theme = stored.unisync_appearance?.theme;
    otpSettingsCache = {
      ...sanitized,
      theme: theme === "dark" || theme === "light" ? theme : "system",
    };
    return otpSettingsCache;
  } catch {
    return { ...DEFAULT_OTP_SETTINGS, theme: "system" };
  }
}

async function setOtpSettings(patch) {
  const current = await getOtpSettings();
  const next = sanitizeOtpSettings({ ...current, ...(patch || {}) });
  await extension.storage.local.set({ unisync_otp_settings: next });
  otpSettingsCache = { ...next, theme: current.theme || "system" };
  return otpSettingsCache;
}

function normalizeWireOtpItem(raw, fromDesktop = false) {
  if (!raw || typeof raw !== "object") return null;
  const info = raw.otp_info || raw.otpInfo;
  if (!info || typeof info !== "object") return null;
  const code = String(info.code || info.normalized_code || info.normalizedCode || "").trim();
  const normalizedCode = String(
    info.normalized_code || info.normalizedCode || normalizeOtpCode(code),
  ).trim();
  if (!normalizedCode) return null;
  const expiresAtMs = Number(raw.expires_at_ms ?? raw.expiresAtMs ?? 0) || undefined;
  const createdMs =
    Number(raw.created_ms ?? raw.createdAt ?? raw.created ?? raw.updated_ms ?? raw.updatedAt ?? 0) ||
    Date.now();
  const updatedMs =
    Number(raw.updated_ms ?? raw.updatedAt ?? raw.updated ?? createdMs) || createdMs;
  const serviceName = info.service_name || info.serviceName || undefined;
  const domainHint = info.domain_hint || info.domainHint || undefined;
  const senderLabel = info.sender_label || info.senderLabel || undefined;
  const channel = normalizeOtpChannel(info.channel);
  const confidence = Number.isFinite(Number(info.confidence))
    ? Math.max(0, Math.min(100, Math.round(Number(info.confidence))))
    : 85;
  const consumedAtMs = Number(info.consumed_at_ms ?? info.consumedAtMs ?? 0) || undefined;
  const originName =
    raw.origin_device_name ||
    raw.source ||
    (fromDesktop ? "UniSync Desktop" : "Browser");

  return {
    id: String(raw.id || crypto.randomUUID()),
    preview_text: String(raw.preview_text ?? raw.preview ?? raw.text ?? code),
    origin_device_name: String(originName),
    source: String(originName),
    created_ms: createdMs,
    updated_ms: updatedMs,
    createdAt: createdMs,
    updatedAt: updatedMs,
    expires_at_ms: expiresAtMs,
    expiresAtMs,
    smart_lens: "codes",
    fromDesktop: Boolean(fromDesktop),
    otp_info: {
      code: code || normalizedCode,
      normalized_code: normalizedCode,
      service_name: serviceName,
      domain_hint: domainHint,
      channel,
      sender_label: senderLabel,
      confidence,
      consumed_at_ms: consumedAtMs,
    },
    otpInfo: {
      code: code || normalizedCode,
      normalizedCode,
      serviceName,
      domainHint,
      channel,
      senderLabel,
      confidence,
      consumedAtMs,
    },
  };
}

function rankOtpItems(items, hostname, now = Date.now()) {
  const scored = [];
  for (const item of items || []) {
    const exp = item.expires_at_ms ?? item.expiresAtMs;
    if (typeof exp === "number" && exp > 0 && exp <= now) continue;
    const info = item.otp_info || item.otpInfo;
    if (!info) continue;
    const score = domainMatchScore(
      hostname,
      info.domain_hint || info.domainHint,
      info.service_name || info.serviceName,
    );
    const ts = item.updated_ms ?? item.created_ms ?? 0;
    const conf = Number(info.confidence) || 0;
    scored.push({ item, score, ts, conf });
  }
  scored.sort((a, b) => b.score - a.score || b.ts - a.ts || b.conf - a.conf);
  return scored.map((entry) => entry.item);
}

function invalidateOtpCache() {
  otpCache = { items: null, fetchedAt: 0, desktopActive: Boolean(activeHost) };
  try {
    if (extension.storage?.session) {
      void extension.storage.session.remove("unisync_active_otps_cache");
    }
  } catch {
    /* session storage optional */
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
    hosts.map(async (host) => ((await native(host, { op: "ping", type: "ping" }))?.ok ? host : null)),
  );
  const found = results.find(Boolean) || undefined;
  await saveCachedProbe(found);
  return { ok: true, desktopActive: Boolean(found) };
}

async function resolveActiveHost(allowProbe = false) {
  const cached = await readCachedProbe();
  if (cached.activeHost) return cached.activeHost;
  if (!cached.fresh && allowProbe) {
    await probe(true);
    return activeHost;
  }
  return undefined;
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
  invalidateOtpCache();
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
  invalidateOtpCache();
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

function isVaultItemExpiredOtp(item, now) {
  const exp = item?.expiresAtMs ?? item?.expires_at_ms;
  return Boolean(item?.otpInfo && !item?.otpDismissed && typeof exp === "number" && exp > 0 && exp <= now);
}

function extractSimpleOtpFallback(rawText, meta = {}, now = Date.now(), ttlSecs = 300) {
  const trimmed = String(rawText || "").trim();
  if (!trimmed || trimmed.length > 2048) return null;
  let code = "";
  let confidence = 85;
  if (/^(?:[A-Z]{1,2}-\d{6}|\d{6}|\d{3}[-\s]\d{3})$/.test(trimmed)) {
    code = trimmed;
    confidence = /^[A-Z]{1,2}-\d{6}$/.test(trimmed) ? 94 : 84;
  } else if (
    /\b(?:otp|one[\s-]?time|verification[\s-]?code|security[\s-]?code|2fa|mfa|passcode|auth[\s-]?code|confirm[\s-]?code)\b/i.test(
      trimmed,
    )
  ) {
    const m = /(?:^|[\s:(])([A-Z]{1,3}-\d{4,8}|\d{3}[-\s]\d{3}|\d{4,8})(?=$|[\s.,;!?)])/.exec(
      trimmed,
    );
    if (m) {
      code = m[1];
      confidence = 90;
    }
  }
  if (!code) return null;
  const normalizedCode = normalizeOtpCode(code);
  const combined = [meta.sender, meta.title, trimmed].filter(Boolean).join(" ");
  const domainMatch = /@([a-z0-9-]+(?:\.[a-z0-9-]+)+)/i.exec(combined);
  const domainHint = domainMatch ? domainMatch[1].toLowerCase().replace(/^www\./, "") : undefined;
  const serviceName = meta.sender ? String(meta.sender).trim().slice(0, 48) : undefined;
  const ttl = Math.max(60, Math.min(3600, Number(ttlSecs) || 300));
  return {
    otpInfo: {
      code,
      normalizedCode,
      serviceName,
      domainHint,
      channel: normalizeOtpChannel(meta.channel || "clipboard"),
      senderLabel: serviceName,
      confidence,
    },
    expiresAtMs: now + ttl * 1000,
  };
}

async function readSessionOtpCache(now) {
  if (otpCache.items && now - otpCache.fetchedAt < OTP_CACHE_TTL_MS) {
    return otpCache;
  }
  try {
    if (extension.storage?.session) {
      const { unisync_active_otps_cache: cached } =
        await extension.storage.session.get("unisync_active_otps_cache");
      if (cached && Array.isArray(cached.items) && now - cached.fetchedAt < OTP_CACHE_TTL_MS) {
        otpCache = cached;
        return otpCache;
      }
    }
  } catch {
    /* session storage optional */
  }
  return null;
}

async function saveSessionOtpCache(items, desktopActive, fetchedAt) {
  otpCache = { items, fetchedAt, desktopActive };
  try {
    if (extension.storage?.session) {
      await extension.storage.session.set({
        unisync_active_otps_cache: otpCache,
      });
    }
  } catch {
    /* session storage optional */
  }
}

async function getActiveOtps(hostname = "", force = false) {
  const now = Date.now();
  const settings = await getOtpSettings();

  if (!force) {
    const cached = await readSessionOtpCache(now);
    if (cached) {
      const ranked = rankOtpItems(cached.items, hostname, now);
      return {
        ok: true,
        items: ranked,
        settings,
        desktopActive: cached.desktopActive,
        cached: true,
      };
    }
  }

  const host = await resolveActiveHost(force);
  const desktopItems = [];
  let desktopActive = Boolean(host);

  if (host) {
    const reply = await native(host, { op: "active_otps" }, 450);
    if (reply?.ok && Array.isArray(reply.data)) {
      for (const raw of reply.data) {
        const normalized = normalizeWireOtpItem(raw, true);
        if (normalized) desktopItems.push(normalized);
      }
    } else if (reply === null) {
      desktopActive = false;
    }
  }

  const localItems = [];
  try {
    const { items: stored } = await getItems();
    for (const item of stored) {
      if (item.removedUntil || item.otpDismissed || !item.otpInfo) continue;
      const normalized = normalizeWireOtpItem(item, false);
      if (normalized) localItems.push(normalized);
    }
  } catch {
    /* vault unavailable; still return desktop OTPs */
  }

  // Merge desktop + local OTPs, preferring desktop records when deduplicating by id or normalized_code
  const merged = [];
  const seenIds = new Set();
  const seenCodes = new Set();
  for (const item of [...desktopItems, ...localItems]) {
    const exp = item.expires_at_ms ?? item.expiresAtMs;
    if (typeof exp === "number" && exp > 0 && exp <= now) continue;
    const normCode = item.otp_info.normalized_code;
    if (seenIds.has(item.id)) continue;
    if (normCode && seenCodes.has(normCode)) continue;
    seenIds.add(item.id);
    if (normCode) seenCodes.add(normCode);
    merged.push(item);
  }

  await saveSessionOtpCache(merged, desktopActive, now);
  return {
    ok: true,
    items: rankOtpItems(merged, hostname, now),
    settings,
    desktopActive,
    cached: false,
  };
}

async function dispatchVault(msg) {
  if (msg.type === "RESET_VAULT") return resetVault();
  const { items: stored, corrupted } = await getItems();
  const now = Date.now();
  const items = stored.filter(
    (i) => (!i.removedUntil || i.removedUntil > now) && !isVaultItemExpiredOtp(i, now),
  );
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
    case "CONSUME_OTP_LOCAL": {
      const idx = items.findIndex((i) => i.id === msg.item_id);
      if (idx >= 0) {
        if (msg.burn) {
          items.splice(idx, 1);
        } else if (items[idx].otpInfo) {
          items[idx] = {
            ...items[idx],
            otpInfo: {
              ...items[idx].otpInfo,
              consumedAtMs: Date.now(),
            },
          };
        }
        changed = true;
      }
      break;
    }
    case "DISMISS_OTP_LOCAL": {
      const idx = items.findIndex((i) => i.id === msg.item_id);
      if (idx >= 0) {
        const nextItem = { ...items[idx], otpDismissed: true };
        delete nextItem.otpInfo;
        delete nextItem.expiresAtMs;
        items[idx] = nextItem;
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

function enqueueVault(msg) {
  const next = queue.then(() => dispatchVault(msg));
  queue = next.catch(() => {});
  return next;
}

async function dispatchAsync(msg) {
  const action = String(msg?.type || "");
  if (action === "CHECK_UPDATES") return checkSparkleUpdates(msg.feedUrl);
  if (action === "PROBE_DESKTOP") return probe(Boolean(msg.force));

  if (action === "get_active_otps" || action === "GET_ACTIVE_OTPS") {
    return getActiveOtps(msg.hostname || "", Boolean(msg.force));
  }

  if (action === "get_otp_settings" || action === "GET_OTP_SETTINGS") {
    const settings = await getOtpSettings();
    return { ok: true, settings };
  }

  if (action === "set_otp_settings" || action === "SET_OTP_SETTINGS") {
    const patch = msg.settings && typeof msg.settings === "object" ? msg.settings : msg;
    const settings = await setOtpSettings(patch);
    return { ok: true, settings };
  }

  if (action === "mute_otp_domain") {
    const host = normalizeHostname(msg.domain);
    const current = await getOtpSettings();
    const nextDomains = host
      ? Array.from(new Set([...(current.mutedDomains || []), host]))
      : current.mutedDomains;
    const settings = await setOtpSettings({ mutedDomains: nextDomains });
    return { ok: true, settings };
  }

  if (action === "unmute_otp_domain") {
    const host = normalizeHostname(msg.domain);
    const current = await getOtpSettings();
    const nextDomains = (current.mutedDomains || []).filter((d) => d !== host);
    const settings = await setOtpSettings({ mutedDomains: nextDomains });
    return { ok: true, settings };
  }

  if (action === "consume_otp" || action === "CONSUME_OTP") {
    const itemId = String(msg.item_id || msg.itemId || "").trim();
    if (!itemId) return { ok: false, error: "missing item_id" };
    const settings = await getOtpSettings();
    const burn = typeof msg.burn === "boolean" ? msg.burn : Boolean(settings.burnAfterPaste);
    invalidateOtpCache();

    let desktopReply = null;
    const host = await resolveActiveHost(false);
    if (host) {
      desktopReply = await native(
        host,
        { op: "consume_otp", item_id: itemId, burn },
        1200,
      );
    }
    const localReply = await enqueueVault({
      type: "CONSUME_OTP_LOCAL",
      item_id: itemId,
      burn,
    }).catch(() => null);
    return {
      ok: true,
      consumed: true,
      burned: burn,
      desktop: desktopReply,
      items: localReply?.items,
    };
  }

  if (action === "dismiss_otp" || action === "DISMISS_OTP") {
    const itemId = String(msg.item_id || msg.itemId || "").trim();
    if (!itemId) return { ok: false, error: "missing item_id" };
    const suppressSender = Boolean(msg.suppress_sender ?? msg.suppressSender);
    invalidateOtpCache();

    let desktopReply = null;
    const host = await resolveActiveHost(false);
    if (host) {
      desktopReply = await native(
        host,
        { op: "dismiss_otp", item_id: itemId, suppress_sender: suppressSender },
        1200,
      );
    }
    const localReply = await enqueueVault({
      type: "DISMISS_OTP_LOCAL",
      item_id: itemId,
    }).catch(() => null);
    return {
      ok: true,
      dismissed: true,
      desktop: desktopReply,
      items: localReply?.items,
    };
  }

  if (action === "capture_otp" || action === "CAPTURE_OTP") {
    const rawText = String(msg.raw_text || msg.text || "");
    if (!rawText.trim()) return { ok: false, error: "missing raw_text" };
    invalidateOtpCache();

    const host = await resolveActiveHost(false);
    if (host) {
      const reply = await native(
        host,
        {
          op: "capture_otp",
          raw_text: rawText,
          title: msg.title,
          sender: msg.sender,
          channel: msg.channel || "clipboard",
        },
        1500,
      );
      if (reply?.ok) {
        return { ok: true, data: reply.data, desktopActive: true };
      }
    }

    const settings = await getOtpSettings();
    const extracted = extractSimpleOtpFallback(
      rawText,
      { sender: msg.sender, title: msg.title, channel: msg.channel },
      Date.now(),
      settings.defaultTtlSecs,
    );
    if (!extracted) return { ok: true, data: null, desktopActive: Boolean(host) };
    const saved = await enqueueVault({
      type: "SAVE_CLIP",
      item: {
        kind: "text",
        text: rawText,
        source: msg.sender || "Browser",
        otpInfo: extracted.otpInfo,
        expiresAtMs: extracted.expiresAtMs,
      },
    });
    return {
      ok: true,
      data: {
        id: saved.createdId,
        otp_info: extracted.otpInfo,
        expires_at_ms: extracted.expiresAtMs,
      },
      desktopActive: Boolean(host),
    };
  }

  if (action === "CAPTURE_DESKTOP") {
    const cached = await readCachedProbe();
    let host = cached.activeHost;
    if (!host) {
      await probe(true);
      host = activeHost;
    }
    if (host && (await native(host, { op: "capture_now", type: "capture_now" }, 1800))?.ok) {
      invalidateOtpCache();
      return { ok: true, handled: true, desktopActive: true };
    }
    const fresh = await probe(true);
    return { ok: true, handled: false, desktopActive: fresh.desktopActive };
  }
  return null;
}

extension.storage?.onChanged?.addListener((changes, area) => {
  if (area !== "local") return;
  if (changes.unisync_otp_settings || changes.unisync_appearance) {
    otpSettingsCache = null;
  }
});

const ASYNC_ACTIONS = new Set([
  "CHECK_UPDATES",
  "PROBE_DESKTOP",
  "CAPTURE_DESKTOP",
  "get_active_otps",
  "GET_ACTIVE_OTPS",
  "consume_otp",
  "CONSUME_OTP",
  "dismiss_otp",
  "DISMISS_OTP",
  "capture_otp",
  "CAPTURE_OTP",
  "get_otp_settings",
  "GET_OTP_SETTINGS",
  "set_otp_settings",
  "SET_OTP_SETTINGS",
  "mute_otp_domain",
  "unmute_otp_domain",
]);

extension.runtime.onMessage.addListener((msg, sender, respond) => {
  if (sender.id !== extension.runtime.id) return false;
  if (ASYNC_ACTIONS.has(msg?.type)) {
    dispatchAsync(msg).then(respond, (e) =>
      respond({ ok: false, error: e?.message || String(e) }),
    );
    return true;
  }
  enqueueVault(msg).then(respond, (e) =>
    respond({
      ok: false,
      vaultCorrupted: Boolean(e?.vaultCorrupted),
      error: e?.message || String(e),
    }),
  );
  return true;
});
