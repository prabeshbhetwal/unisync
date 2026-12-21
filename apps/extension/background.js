const extension = globalThis.browser ?? globalThis.chrome;
// Vault mutations serialize on `queue`; network update checks, OTP lookups, and desktop probes run independently so they never deadlock clipboard actions.
const hosts = ["org.unisync.host", "org.unisync.desktop"];
const limit = 250;
const PROBE_TTL_MS = 10_000;
const OTP_CACHE_TTL_MS = 3_000;
const BG_ALARM_NAME = "unisync-bg-sync";
const BG_ALARM_PERIOD_MIN = 1;
const DEFAULT_APPCAST_URL =
  "https://github.com/prabeshbhetwal/unisync/releases/latest/download/appcast.xml";
const DEFAULT_OTP_SETTINGS = Object.freeze({
  enabled: true,
  burnAfterPaste: false,
  maskByDefault: false,
  mutedDomains: [],
  defaultTtlSecs: 300,
});
const DEFAULT_SPACE_SETTINGS = Object.freeze({
  browserProfileHint: "",
  defaultSpace: "auto",
  spaceFilter: "all",
});

let activeHost;
let lastProbeAt = 0;
let queue = Promise.resolve();
let vaultKeyPromise;
let otpCache = { items: null, fetchedAt: 0, desktopActive: false, generation: 0, fetchSeq: 0 };
let otpCacheGeneration = 0;
let otpFetchSeq = 0;
const otpCacheInstanceId =
  typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
    ? crypto.randomUUID()
    : `sw-${Date.now()}-${Math.random().toString(36).slice(2)}`;
let otpLastInvalidatedAt = 0;
let otpSessionRemoveFailedAtGen = -1;
let otpSessionWriteQueue = Promise.resolve();
let otpSessionPending = 0;
let otpSettingsCache = null;
let spaceSettingsCache = null;
let maintenanceInFlight = null;

function parseRelease(value) {
  const match = String(value).trim().match(/^v?(\d+)\.(\d+)\.(\d+)(?:-([\w.-]+))?(?:\+[\w.-]+)?$/i);
  if (!match) return null;
  return { core: match.slice(1, 4).map(Number), pre: match[4]?.split(".") || [] };
}

function compareSemver(a, b) {
  const left = parseRelease(a);
  const right = parseRelease(b);
  if (!left || !right) return 0;
  for (let i = 0; i < 3; i++) {
    if (left.core[i] !== right.core[i]) return Math.sign(left.core[i] - right.core[i]);
  }
  if (!left.pre.length || !right.pre.length) return Math.sign(right.pre.length - left.pre.length);
  for (let i = 0; i < Math.min(left.pre.length, right.pre.length); i++) {
    const x = left.pre[i], y = right.pre[i];
    if (x === y) continue;
    const nx = /^\d+$/.test(x), ny = /^\d+$/.test(y);
    if (nx && ny) return Math.sign(Number(x) - Number(y));
    if (nx !== ny) return nx ? -1 : 1;
    return x > y ? 1 : -1;
  }
  return Math.sign(left.pre.length - right.pre.length);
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
    const release = parseRelease(version);
    if (!release || !safeUrl) continue;
    if (release.pre.length && !parseRelease(extension.runtime.getManifest().version)?.pre.length) continue;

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

// The popup can reopen many times a day. Keep network I/O off the vault queue.
async function automaticUpdateNotice() {
  const storage = extension.storage.local;
  const { unisync_last_update_check: last, unisync_update_attempt: attempt } =
    await storage.get(["unisync_last_update_check", "unisync_update_attempt"]);
  const current = extension.runtime.getManifest().version;
  const cached = last?.currentVersion === current && last.feedUrl === DEFAULT_APPCAST_URL
    ? last : null;
  let info = cached;
  const now = Date.now();
  if ((!cached || now - cached.checkedAt >= 86_400_000) &&
      (!attempt || now - attempt >= 3_600_000)) {
    await storage.set({ unisync_update_attempt: now });
    const result = await checkSparkleUpdates();
    if (result.ok) info = result;
  }
  const { unisync_dismissed_update: dismissed } = await storage.get("unisync_dismissed_update");
  return info?.updateAvailable && info.latestVersion !== dismissed ? info : null;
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
    const updateAvailable = !!latest && compareSemver(latest.version, currentVersion) > 0;
    const result = {
      ok: true,
      currentVersion,
      latestVersion: latest?.version ?? currentVersion,
      updateAvailable,
      downloadUrl: latest?.downloadUrl,
      hasSparkleSignature: Boolean(latest?.edSignature),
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

function normalizeSpace(raw, fallback = "personal") {
  if (raw === 1 || raw === "1") return "work";
  if (raw === 0 || raw === "0") return "personal";
  const s = String(raw || "").trim().toLowerCase();
  if (s === "work") return "work";
  if (s === "personal") return "personal";
  return fallback;
}

function normalizeSpaceFilter(raw) {
  const s = String(raw || "").trim().toLowerCase();
  if (s === "personal" || s === "work") return s;
  return "all";
}

function extractTabDomain(rawUrl) {
  if (!rawUrl || typeof rawUrl !== "string") return undefined;
  const trimmed = rawUrl.trim();
  if (!trimmed) return undefined;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return undefined;
    const host = parsed.hostname.toLowerCase().replace(/^\.+|\.+$/g, "").replace(/^www\./, "");
    return host || undefined;
  } catch {
    return undefined;
  }
}

function sanitizeSpaceSettings(raw) {
  const src = raw && typeof raw === "object" ? raw : {};
  const profileRaw = src.browserProfileHint ?? src.browser_profile_hint ?? "";
  const browserProfileHint = String(profileRaw || "").trim().slice(0, 128);
  const defRaw = String(src.defaultSpace ?? src.default_space ?? "auto").trim().toLowerCase();
  const defaultSpace = defRaw === "personal" || defRaw === "work" ? defRaw : "auto";
  const spaceFilter = normalizeSpaceFilter(src.spaceFilter ?? src.space_filter ?? "all");
  return {
    browserProfileHint,
    defaultSpace,
    spaceFilter,
  };
}

async function getSpaceSettings() {
  if (spaceSettingsCache) return spaceSettingsCache;
  try {
    const stored = await extension.storage.local.get([
      "unisync_space_settings",
      "browser_profile_hint",
    ]);
    const base =
      stored.unisync_space_settings && typeof stored.unisync_space_settings === "object"
        ? stored.unisync_space_settings
        : { browserProfileHint: stored.browser_profile_hint || "" };
    spaceSettingsCache = sanitizeSpaceSettings(base);
    return spaceSettingsCache;
  } catch {
    return { ...DEFAULT_SPACE_SETTINGS };
  }
}

async function setSpaceSettings(patch) {
  const current = await getSpaceSettings();
  const next = sanitizeSpaceSettings({ ...current, ...(patch || {}) });
  await extension.storage.local.set({
    unisync_space_settings: next,
    browser_profile_hint: next.browserProfileHint,
  });
  spaceSettingsCache = next;
  return spaceSettingsCache;
}

async function getActiveTabDomain() {
  try {
    if (typeof globalThis.browser?.tabs?.query === "function") {
      const tabs = await globalThis.browser.tabs.query({ active: true, currentWindow: true });
      return extractTabDomain(tabs?.[0]?.url);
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
      return extractTabDomain(tabs?.[0]?.url);
    }
  } catch {
    /* activeTab / tabs permission unavailable */
  }
  return undefined;
}

function buildNativeCopyPayload({ text, browser_profile_hint, browserProfileHint, tab_domain, tabDomain, space }) {
  const payload = {
    op: "copy",
    text: String(text ?? ""),
  };
  const hint = String(browser_profile_hint ?? browserProfileHint ?? "").trim();
  if (hint) payload.browser_profile_hint = hint.slice(0, 128);
  const rawDom = tab_domain ?? tabDomain;
  const dom =
    rawDom && String(rawDom).includes("://")
      ? extractTabDomain(String(rawDom))
      : normalizeHostname(rawDom);
  if (dom) payload.tab_domain = dom;
  const resolvedSpace = normalizeSpace(space, "");
  if (resolvedSpace === "personal" || resolvedSpace === "work") {
    payload.space = resolvedSpace;
  }
  return payload;
}

function buildNativeListPayload({ query, smart_lens, smartLens, pinned_only, pinnedOnly, limit, space }) {
  const payload = { op: "list" };
  if (typeof query === "string" && query.trim()) payload.query = query.trim();
  const lens = String(smart_lens ?? smartLens ?? "").trim();
  if (lens) payload.smart_lens = lens;
  if (Boolean(pinned_only ?? pinnedOnly)) payload.pinned_only = true;
  const lim = Number(limit);
  if (Number.isFinite(lim) && lim > 0) payload.limit = Math.max(1, Math.min(500, Math.round(lim)));
  if (space !== undefined && space !== null && String(space).trim() !== "") {
    payload.space = normalizeSpaceFilter(space);
  }
  return payload;
}

function normalizeWireClipItem(raw, fromDesktop = true) {
  if (!raw || typeof raw !== "object") return null;
  const otpNorm = raw.otp_info || raw.otpInfo ? normalizeWireOtpItem(raw, fromDesktop) : null;
  const createdMs =
    Number(raw.created_ms ?? raw.createdAt ?? raw.created ?? raw.updated_ms ?? raw.updatedAt ?? 0) ||
    Date.now();
  const updatedMs =
    Number(raw.updated_ms ?? raw.updatedAt ?? raw.updated ?? createdMs) || createdMs;
  const originName =
    raw.origin_device_name ||
    raw.source ||
    (fromDesktop ? "UniSync Desktop" : "Browser");
  const space = normalizeSpace(raw.space ?? raw.space_id ?? raw.spaceId, "personal");
  const kind = raw.kind || raw.paste_type || undefined;
  return {
    id: String(raw.id || crypto.randomUUID()),
    kind,
    text: String(raw.text ?? raw.preview_text ?? raw.preview ?? otpNorm?.otpInfo?.code ?? ""),
    name: raw.name || raw.file_name || undefined,
    size: Number(raw.size ?? raw.size_bytes ?? raw.sizeBytes ?? 0) || undefined,
    sizeBytes: Number(raw.size_bytes ?? raw.sizeBytes ?? raw.size ?? 0) || undefined,
    pinned: Boolean(raw.pinned),
    source: String(originName),
    origin_device_name: String(originName),
    createdAt: createdMs,
    updatedAt: updatedMs,
    created_ms: createdMs,
    updated_ms: updatedMs,
    space,
    space_id: space === "work" ? 1 : 0,
    smartLens: raw.smart_lens || raw.smartLens || undefined,
    fromDesktop: Boolean(fromDesktop),
    otpInfo: otpNorm?.otpInfo,
    otp_info: otpNorm?.otp_info,
    expiresAtMs: otpNorm?.expiresAtMs ?? (Number(raw.expires_at_ms ?? raw.expiresAtMs ?? 0) || undefined),
    expires_at_ms: otpNorm?.expires_at_ms ?? (Number(raw.expires_at_ms ?? raw.expiresAtMs ?? 0) || undefined),
  };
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
    space: normalizeSpace(raw.space ?? raw.space_id ?? raw.spaceId, "personal"),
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

function scheduleOtpSessionOp(op) {
  if (!extension.storage?.session) return Promise.resolve();
  const run = () => {
    try {
      return Promise.resolve(op());
    } catch {
      return Promise.resolve();
    }
  };
  const next = otpSessionPending === 0 ? run() : otpSessionWriteQueue.catch(() => {}).then(run);
  otpSessionPending += 1;
  const settled = next.catch(() => {}).finally(() => {
    otpSessionPending -= 1;
  });
  otpSessionWriteQueue = settled;
  return settled;
}

function invalidateOtpCache() {
  otpCacheGeneration += 1;
  const gen = otpCacheGeneration;
  otpLastInvalidatedAt = Math.max(otpLastInvalidatedAt, Date.now());
  otpSessionRemoveFailedAtGen = -1;
  otpCache = {
    items: null,
    fetchedAt: 0,
    desktopActive: Boolean(activeHost),
    generation: gen,
    fetchSeq: otpFetchSeq,
  };
  void scheduleOtpSessionOp(async () => {
    try {
      await extension.storage.session.remove("unisync_active_otps_cache");
    } catch {
      if (gen === otpCacheGeneration) {
        otpSessionRemoveFailedAtGen = gen;
      }
    }
  });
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

async function clearCachedProbe() {
  activeHost = undefined;
  lastProbeAt = 0;
  try {
    if (extension.storage?.session) {
      await extension.storage.session.remove("unisync_desktop_probe");
    }
  } catch {
    /* session storage optional */
  }
}

async function probeHosts(excludeSet = null) {
  const candidates = excludeSet ? hosts.filter((h) => !excludeSet.has(h)) : hosts;
  if (!candidates.length) return [];
  const results = await Promise.all(
    candidates.map(async (host) => ((await native(host, { op: "ping", type: "ping" }))?.ok ? host : null)),
  );
  return results.filter(Boolean);
}

async function probe(force = false) {
  if (!force) {
    const cached = await readCachedProbe();
    if (cached.fresh) return { ok: true, desktopActive: Boolean(cached.activeHost) };
  }
  const healthy = await probeHosts();
  const found = healthy[0] || undefined;
  await saveCachedProbe(found);
  return { ok: true, desktopActive: Boolean(found) };
}

async function resolveActiveHost(allowProbe = true, forceProbe = false) {
  const cached = await readCachedProbe();
  if (cached.activeHost) return cached.activeHost;
  if ((forceProbe || !cached.fresh) && allowProbe) {
    await probe(true);
    return activeHost;
  }
  return undefined;
}

function isNativeReplyFailure(reply, message = null) {
  if (reply === null || reply === undefined || typeof reply !== "object" || reply.ok === false) {
    return true;
  }
  const op = message?.op || message?.type;
  if (op === "consume_otp") {
    const data = reply.data && typeof reply.data === "object" ? reply.data : null;
    const consumed = data && "consumed" in data ? data.consumed : reply.consumed;
    const burned = data && "burned" in data ? data.burned : reply.burned;
    if (consumed === false) return true;
    if (message?.burn && burned === false) return true;
  } else if (op === "dismiss_otp") {
    const data = reply.data && typeof reply.data === "object" ? reply.data : null;
    const dismissed = data && "dismissed" in data ? data.dismissed : reply.dismissed;
    if (dismissed === false) return true;
  }
  return false;
}

async function nativeWithFailover(message, timeoutMs = 1200, { forceProbe = false } = {}) {
  const initialHost = await resolveActiveHost(true, forceProbe);
  if (!initialHost) {
    return { host: null, reply: null, desktopActive: false, attemptedHosts: [] };
  }

  const triedHosts = new Set([initialHost]);
  const initialReply = await native(initialHost, message, timeoutMs);
  if (!isNativeReplyFailure(initialReply, message)) {
    return {
      host: initialHost,
      reply: initialReply,
      desktopActive: true,
      attemptedHosts: [initialHost],
    };
  }

  // Primary host failed (null/timeout/disconnect, { ok: false }, or op-level non-execution).
  // Exclude already-failed hosts when probing alternates so a primary host that still answers `ping`
  // cannot be re-picked instead of trying the alternate healthy host.
  let lastErrorReply = initialReply && typeof initialReply === "object" ? initialReply : null;
  await clearCachedProbe();
  const alternateHealthy = await probeHosts(triedHosts);

  for (const altHost of alternateHealthy) {
    triedHosts.add(altHost);
    const altReply = await native(altHost, message, timeoutMs);
    if (!isNativeReplyFailure(altReply, message)) {
      await saveCachedProbe(altHost);
      return {
        host: altHost,
        reply: altReply,
        desktopActive: true,
        attemptedHosts: Array.from(triedHosts),
      };
    }
    if (altReply && typeof altReply === "object") {
      lastErrorReply = altReply;
    }
  }

  // Every reachable host failed this operation; clear cached probe so we never pin a failing host.
  await clearCachedProbe();
  return {
    host: null,
    reply: lastErrorReply,
    desktopActive: false,
    attemptedHosts: Array.from(triedHosts),
  };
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
  let explicitDomainHint;
  // WebOTP format: "@domain.com #123456"
  const webOtpMatch = /(?:^|\s)@([a-z0-9-]+(?:\.[a-z0-9-]+)+)\s+#([A-Za-z0-9]{4,8})\b/i.exec(trimmed);
  if (webOtpMatch) {
    explicitDomainHint = webOtpMatch[1].toLowerCase().replace(/^www\./, "");
    code = webOtpMatch[2];
    confidence = 97;
  } else if (/^(?:[A-Z]{1,2}-\d{6}|\d{6}|\d{3}[-\s]\d{3})$/.test(trimmed)) {
    code = trimmed;
    confidence = /^[A-Z]{1,2}-\d{6}$/.test(trimmed) ? 94 : 84;
  } else if (
    /\b(?:otp|one[\s-]?time|verification[\s-]?code|security[\s-]?code|2fa|mfa|passcode|auth(?:entication)?[\s-]?code|confirm(?:ation)?[\s-]?code|login[\s-]?code|sign[\s-]?in[\s-]?code)\b/i.test(
      trimmed,
    )
  ) {
    const codeRe =
      /(^|[\s:(\["'#=+$€£¥])(?:([A-Z]{1,3}-\d{4,8})|(\d{3}[-\s]\d{3})|(\d{4,8}))(?=$|[\s.,;!?\])"'])/g;
    let m;
    while ((m = codeRe.exec(trimmed)) !== null) {
      const lead = m[1] || "";
      const candidate = (m[2] || m[3] || m[4] || "").trim();
      const candidateStart = m.index + lead.length;
      const prefixCtx = trimmed
        .slice(Math.max(0, candidateStart - 32), candidateStart)
        .toLowerCase();
      if (
        /[$€£¥+]\s*$/.test(prefixCtx) ||
        /\b(?:order|invoice|receipt|account|acct|ref|reference|ticket|case|tracking|tel|phone|call)(?:\s+(?:no\.?|num(?:ber)?|id))?[\s:=#-]*$/i.test(
          prefixCtx,
        )
      ) {
        continue;
      }
      const suffixCtx = trimmed
        .slice(candidateStart + candidate.length, candidateStart + candidate.length + 16)
        .toLowerCase();
      if (
        /^\s*(?:minutes?|mins?|seconds?|secs?|hours?|hrs?|days?|usd|eur|gbp|aud)\b/.test(
          suffixCtx,
        )
      ) {
        continue;
      }
      const norm = normalizeOtpCode(candidate);
      if (norm.length < 4 || norm.length > 8 || /^(?:19|20)\d{2}$/.test(norm)) continue;
      code = candidate;
      confidence = 90;
      break;
    }
  }
  if (!code) return null;
  const normalizedCode = normalizeOtpCode(code);
  const combined = [meta.sender, meta.title, trimmed].filter(Boolean).join(" ");
  const domainMatch = /@([a-z0-9-]+(?:\.[a-z0-9-]+)+)/i.exec(combined);
  const domainHint =
    explicitDomainHint ||
    (domainMatch ? domainMatch[1].toLowerCase().replace(/^www\./, "") : undefined);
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

async function readSessionOtpCache(now, expectedGen = otpCacheGeneration) {
  if (expectedGen !== otpCacheGeneration) return null;
  if (
    otpCache.items !== null &&
    otpCache.generation === otpCacheGeneration &&
    now - otpCache.fetchedAt < OTP_CACHE_TTL_MS
  ) {
    return otpCache;
  }
  const genBeforeRead = expectedGen;
  const fetchSeqBeforeRead = otpFetchSeq;
  try {
    if (extension.storage?.session) {
      while (otpSessionPending > 0) {
        await otpSessionWriteQueue;
        if (genBeforeRead !== otpCacheGeneration) {
          return null;
        }
        if (otpCache.items !== null && otpCache.generation === otpCacheGeneration) {
          const checkNow = Date.now();
          return checkNow - otpCache.fetchedAt < OTP_CACHE_TTL_MS ? otpCache : null;
        }
      }
      if (otpSessionRemoveFailedAtGen === otpCacheGeneration) {
        return null;
      }
      const { unisync_active_otps_cache: cached } =
        await extension.storage.session.get("unisync_active_otps_cache");
      // Reject/discard any delayed storage.session read if otpCacheGeneration changed while awaiting
      // or if session cache removal failed for the current generation.
      if (genBeforeRead !== otpCacheGeneration || otpSessionRemoveFailedAtGen === otpCacheGeneration) {
        return null;
      }
      // Never overwrite an already-populated in-memory otpCache at the current generation with a delayed session read.
      if (otpCache.items !== null && otpCache.generation === otpCacheGeneration) {
        const checkNow = Date.now();
        return checkNow - otpCache.fetchedAt < OTP_CACHE_TTL_MS ? otpCache : null;
      }
      // Do not populate otpCache with older session data if a newer live fetch started while awaiting storage.session.get.
      if (fetchSeqBeforeRead !== otpFetchSeq) {
        return null;
      }
      const checkNow = Date.now();
      const staleByInstanceGen =
        cached &&
        cached.instanceId === otpCacheInstanceId &&
        cached.generation !== otpCacheGeneration;
      const staleByInvalidation =
        cached &&
        otpLastInvalidatedAt > 0 &&
        (!Number.isFinite(cached.fetchedAt) || cached.fetchedAt <= otpLastInvalidatedAt);
      if (
        cached &&
        !staleByInstanceGen &&
        !staleByInvalidation &&
        Array.isArray(cached.items) &&
        checkNow - cached.fetchedAt < OTP_CACHE_TTL_MS &&
        now - cached.fetchedAt < OTP_CACHE_TTL_MS
      ) {
        otpCache = {
          items: cached.items,
          fetchedAt: cached.fetchedAt,
          desktopActive: Boolean(cached.desktopActive),
          generation: otpCacheGeneration,
          fetchSeq: otpFetchSeq,
        };
        return otpCache;
      }
    }
  } catch {
    /* session storage optional */
  }
  return null;
}

async function saveSessionOtpCache(items, desktopActive, fetchedAt, expectedGen, expectedFetchSeq) {
  if (expectedGen !== undefined && expectedGen !== otpCacheGeneration) return false;
  if (
    expectedFetchSeq !== undefined &&
    otpCache.generation === otpCacheGeneration &&
    expectedFetchSeq < otpCache.fetchSeq
  ) {
    return false;
  }
  const nextCache = {
    items,
    fetchedAt,
    desktopActive,
    instanceId: otpCacheInstanceId,
    generation: otpCacheGeneration,
    fetchSeq: expectedFetchSeq ?? otpFetchSeq,
  };
  otpCache = nextCache;
  await scheduleOtpSessionOp(async () => {
    if (expectedGen !== undefined && expectedGen !== otpCacheGeneration) return;
    if (
      expectedFetchSeq !== undefined &&
      otpCache.generation === otpCacheGeneration &&
      expectedFetchSeq < otpCache.fetchSeq
    ) {
      return;
    }
    await extension.storage.session.set({
      unisync_active_otps_cache: nextCache,
    });
    if (otpCacheGeneration === nextCache.generation) {
      otpSessionRemoveFailedAtGen = -1;
    }
  });
  if (expectedGen !== undefined && expectedGen !== otpCacheGeneration) return false;
  if (
    expectedFetchSeq !== undefined &&
    otpCache.generation === otpCacheGeneration &&
    expectedFetchSeq < otpCache.fetchSeq
  ) {
    return false;
  }
  return true;
}

async function getActiveOtps(hostname = "", force = false) {
  const genBeforeSettings = otpCacheGeneration;
  const settings = await getOtpSettings();

  if (!force && genBeforeSettings === otpCacheGeneration) {
    const now = Date.now();
    const genBeforeSession = otpCacheGeneration;
    const cached = await readSessionOtpCache(now, genBeforeSession);
    if (cached && genBeforeSession === otpCacheGeneration) {
      const rankNow = Date.now();
      const ranked = rankOtpItems(cached.items, hostname, rankNow);
      return {
        ok: true,
        items: ranked,
        settings,
        desktopActive: cached.desktopActive,
        cached: true,
      };
    }
  }

  for (let attempt = 0; attempt < 3; attempt++) {
    const fetchNow = Date.now();
    const genAtStart = otpCacheGeneration;
    const fetchSeq = ++otpFetchSeq;
    const { reply, desktopActive } = await nativeWithFailover({ op: "active_otps" }, 450);
    const desktopItems = [];
    if (reply?.ok && Array.isArray(reply.data)) {
      for (const raw of reply.data) {
        const normalized = normalizeWireOtpItem(raw, true);
        if (normalized) desktopItems.push(normalized);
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

    // Reject/discard any fetch invalidated mid-flight by a burn/dismiss/capture/mutation and re-fetch fresh state.
    if (genAtStart !== otpCacheGeneration) {
      continue;
    }

    // Merge desktop + local OTPs, preferring desktop records when deduplicating by id or normalized_code
    const merged = [];
    const seenIds = new Set();
    const seenCodes = new Set();
    const filterNow = Date.now();
    for (const item of [...desktopItems, ...localItems]) {
      const exp = item.expires_at_ms ?? item.expiresAtMs;
      if (typeof exp === "number" && exp > 0 && exp <= filterNow) continue;
      const normCode = item.otp_info.normalized_code;
      if (seenIds.has(item.id)) continue;
      if (normCode && seenCodes.has(normCode)) continue;
      seenIds.add(item.id);
      if (normCode) seenCodes.add(normCode);
      merged.push(item);
    }

    // Never allow an older overlapping fetch to overwrite or shadow a newer committed snapshot.
    if (
      otpCache.items !== null &&
      otpCache.generation === otpCacheGeneration &&
      fetchSeq < otpCache.fetchSeq
    ) {
      return {
        ok: true,
        items: rankOtpItems(otpCache.items, hostname, filterNow),
        settings,
        desktopActive: otpCache.desktopActive,
        cached: false,
      };
    }

    const saved = await saveSessionOtpCache(merged, desktopActive, fetchNow, genAtStart, fetchSeq);
    if (!saved) {
      if (genAtStart !== otpCacheGeneration) {
        continue;
      }
      if (otpCache.items !== null && otpCache.generation === otpCacheGeneration) {
        return {
          ok: true,
          items: rankOtpItems(otpCache.items, hostname, Date.now()),
          settings,
          desktopActive: otpCache.desktopActive,
          cached: false,
        };
      }
    }

    return {
      ok: true,
      items: rankOtpItems(merged, hostname, filterNow),
      settings,
      desktopActive,
      cached: false,
    };
  }

  if (otpCache.items !== null && otpCache.generation === otpCacheGeneration) {
    return {
      ok: true,
      items: rankOtpItems(otpCache.items, hostname, Date.now()),
      settings,
      desktopActive: otpCache.desktopActive,
      cached: true,
    };
  }
  return {
    ok: true,
    items: [],
    settings,
    desktopActive: Boolean(activeHost),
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
  let handledLocal = false;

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
        space: normalizeSpace(item.space ?? item.space_id ?? previous?.space, "personal"),
        pinned: previous?.pinned || false,
        createdAt: previous?.createdAt || stamp,
        updatedAt: stamp,
      });
      changed = true;
      break;
    }
    case "SET_ITEM_SPACE": {
      const item = items.find((i) => i.id === msg.id);
      if (item) {
        item.space = normalizeSpace(msg.space, "personal");
        changed = true;
      }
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
        handledLocal = true;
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
        handledLocal = true;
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
  const normalizedKept = kept.map((entry) => ({
    ...entry,
    space: normalizeSpace(entry.space ?? entry.space_id, "personal"),
  }));
  return {
    ok: true,
    items: normalizedKept,
    corrupted,
    createdId,
    handledLocal,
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
  if (action === "CHECK_UPDATES") {
    return msg.automatic ? automaticUpdateNotice() : checkSparkleUpdates(msg.feedUrl);
  }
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
    if (!itemId) return { ok: false, consumed: false, burned: false, error: "missing item_id" };
    const settings = await getOtpSettings();
    const burn = typeof msg.burn === "boolean" ? msg.burn : Boolean(settings.burnAfterPaste);
    const explicitDesktop = Boolean(msg.fromDesktop ?? msg.from_desktop);
    invalidateOtpCache();

    const { reply: desktopReply, attemptedHosts } = await nativeWithFailover(
      { op: "consume_otp", item_id: itemId, burn },
      1200,
    );
    // Invalidate again after the native call so any in-flight get_active_otps cannot re-cache the pre-burn OTP.
    invalidateOtpCache();
    const localReply = await enqueueVault({
      type: "CONSUME_OTP_LOCAL",
      item_id: itemId,
      burn,
    }).catch(() => null);

    const desktopSucceeded = !isNativeReplyFailure(desktopReply, {
      op: "consume_otp",
      item_id: itemId,
      burn,
    });
    const localHandled = Boolean(localReply?.handledLocal);
    const desktopAttempted = attemptedHosts.length > 0;

    if (explicitDesktop ? !desktopSucceeded : !desktopSucceeded && !localHandled) {
      return {
        ok: false,
        consumed: false,
        burned: false,
        desktop: desktopReply,
        items: localReply?.items,
        error:
          desktopReply?.error ||
          (desktopAttempted
            ? "Desktop native host failed to consume verification code."
            : "Verification code could not be consumed (desktop unavailable and item not in local vault)."),
      };
    }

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
    if (!itemId) return { ok: false, dismissed: false, error: "missing item_id" };
    const suppressSender = Boolean(msg.suppress_sender ?? msg.suppressSender);
    const explicitDesktop = Boolean(msg.fromDesktop ?? msg.from_desktop);
    invalidateOtpCache();

    const { reply: desktopReply, attemptedHosts } = await nativeWithFailover(
      { op: "dismiss_otp", item_id: itemId, suppress_sender: suppressSender },
      1200,
    );
    invalidateOtpCache();
    const localReply = await enqueueVault({
      type: "DISMISS_OTP_LOCAL",
      item_id: itemId,
    }).catch(() => null);

    const desktopSucceeded = !isNativeReplyFailure(desktopReply, {
      op: "dismiss_otp",
      item_id: itemId,
      suppress_sender: suppressSender,
    });
    const localHandled = Boolean(localReply?.handledLocal);
    const desktopAttempted = attemptedHosts.length > 0;

    if (explicitDesktop ? !desktopSucceeded : !desktopSucceeded && !localHandled) {
      return {
        ok: false,
        dismissed: false,
        desktop: desktopReply,
        items: localReply?.items,
        error:
          desktopReply?.error ||
          (desktopAttempted
            ? "Desktop native host failed to dismiss verification code."
            : "Verification code could not be dismissed (desktop unavailable and item not in local vault)."),
      };
    }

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

    const { reply, desktopActive } = await nativeWithFailover(
      {
        op: "capture_otp",
        raw_text: rawText,
        title: msg.title,
        sender: msg.sender,
        channel: msg.channel || "clipboard",
      },
      1500,
    );
    invalidateOtpCache();
    if (reply?.ok) {
      return { ok: true, data: reply.data, desktopActive: true };
    }

    const settings = await getOtpSettings();
    const extracted = extractSimpleOtpFallback(
      rawText,
      { sender: msg.sender, title: msg.title, channel: msg.channel },
      Date.now(),
      settings.defaultTtlSecs,
    );
    if (!extracted) return { ok: true, data: null, desktopActive };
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
      desktopActive,
    };
  }

  if (action === "get_space_settings" || action === "GET_SPACE_SETTINGS") {
    const [settings, tabDomain] = await Promise.all([getSpaceSettings(), getActiveTabDomain()]);
    return {
      ok: true,
      settings,
      tab_domain: tabDomain || null,
    };
  }

  if (action === "set_space_settings" || action === "SET_SPACE_SETTINGS") {
    const patch = msg.settings && typeof msg.settings === "object" ? msg.settings : msg;
    const settings = await setSpaceSettings(patch);
    return { ok: true, settings };
  }

  if (action === "NATIVE_COPY" || action === "native_copy") {
    const text = String(msg.text ?? "");
    if (!text) return { ok: false, error: "missing text" };
    const [spaceSettings, detectedDomain] = await Promise.all([
      getSpaceSettings(),
      msg.tab_domain || msg.tabDomain ? Promise.resolve(undefined) : getActiveTabDomain(),
    ]);
    const explicitSpace = normalizeSpace(msg.space, "");
    const configuredSpace =
      spaceSettings.defaultSpace === "personal" || spaceSettings.defaultSpace === "work"
        ? spaceSettings.defaultSpace
        : "";
    const payload = buildNativeCopyPayload({
      text,
      browser_profile_hint: msg.browser_profile_hint ?? msg.browserProfileHint ?? spaceSettings.browserProfileHint,
      tab_domain: msg.tab_domain ?? msg.tabDomain ?? detectedDomain,
      space: explicitSpace || configuredSpace || undefined,
    });
    invalidateOtpCache();
    const { reply, desktopActive } = await nativeWithFailover(payload, 1800);
    invalidateOtpCache();
    if (reply?.ok) {
      return { ok: true, handled: true, desktopActive: true, data: reply.data, payload };
    }
    return {
      ok: true,
      handled: false,
      desktopActive,
      error: reply?.error,
      payload,
    };
  }

  if (action === "NATIVE_LIST" || action === "native_list") {
    const payload = buildNativeListPayload({
      query: msg.query,
      smart_lens: msg.smart_lens ?? msg.smartLens,
      pinned_only: msg.pinned_only ?? msg.pinnedOnly,
      limit: msg.limit ?? 50,
      space: msg.space ?? "all",
    });
    const { reply, desktopActive } = await nativeWithFailover(payload, 1200);
    if (reply?.ok && Array.isArray(reply.data)) {
      const normalized = reply.data
        .map((entry) => normalizeWireClipItem(entry, true))
        .filter(Boolean);
      return { ok: true, items: normalized, desktopActive: true, payload };
    }
    return {
      ok: true,
      items: [],
      desktopActive,
      payload,
    };
  }

  if (action === "CAPTURE_DESKTOP") {
    const [spaceSettings, detectedDomain] = await Promise.all([
      getSpaceSettings(),
      msg.tab_domain || msg.tabDomain ? Promise.resolve(undefined) : getActiveTabDomain(),
    ]);
    const hint = String(
      msg.browser_profile_hint ?? msg.browserProfileHint ?? spaceSettings.browserProfileHint ?? "",
    ).trim();
    const rawDom = msg.tab_domain ?? msg.tabDomain ?? detectedDomain;
    const dom =
      rawDom && String(rawDom).includes("://")
        ? extractTabDomain(String(rawDom))
        : normalizeHostname(rawDom);
    const explicitSpace = normalizeSpace(msg.space, "");
    const configuredSpace =
      spaceSettings.defaultSpace === "personal" || spaceSettings.defaultSpace === "work"
        ? spaceSettings.defaultSpace
        : "";
    const resolvedSpace = explicitSpace || configuredSpace || undefined;
    const nativeMsg =
      typeof msg.text === "string" && msg.text.length > 0
        ? buildNativeCopyPayload({
            text: msg.text,
            browser_profile_hint: hint,
            tab_domain: dom,
            space: resolvedSpace,
          })
        : {
            op: "capture_now",
            type: "capture_now",
            ...(hint ? { browser_profile_hint: hint.slice(0, 128) } : {}),
            ...(dom ? { tab_domain: dom } : {}),
            ...(resolvedSpace ? { space: resolvedSpace } : {}),
          };

    invalidateOtpCache();
    const { reply, desktopActive } = await nativeWithFailover(nativeMsg, 1800, { forceProbe: true });
    invalidateOtpCache();
    if (reply?.ok) {
      return { ok: true, handled: true, desktopActive: true, payload: nativeMsg };
    }
    return { ok: true, handled: false, desktopActive: Boolean(desktopActive) };
  }
  if (action === "BACKGROUND_SYNC") {
    return runBackgroundMaintenance(Boolean(msg.force));
  }
  return null;
}

function readExistingAlarm(name) {
  if (typeof extension.alarms?.get !== "function") return Promise.resolve(null);
  return new Promise((resolve) => {
    try {
      const maybePromise = extension.alarms.get(name, (alarm) => {
        if (extension.runtime?.lastError) resolve(null);
        else resolve(alarm || null);
      });
      if (maybePromise && typeof maybePromise.then === "function") {
        maybePromise.then(
          (alarm) => resolve(alarm || null),
          () => resolve(null),
        );
      }
    } catch {
      resolve(null);
    }
  });
}

async function ensureBackgroundAlarm() {
  try {
    if (typeof extension.alarms?.create !== "function") return;
    // Check for an existing alarm before creating so frequent SW wakes never reset the 1-min schedule.
    const existing = await readExistingAlarm(BG_ALARM_NAME);
    if (existing) return;
    extension.alarms.create(BG_ALARM_NAME, {
      periodInMinutes: BG_ALARM_PERIOD_MIN,
    });
  } catch {
    /* alarms permission optional in older environments/tests */
  }
}

async function runBackgroundMaintenance(force = false) {
  if (maintenanceInFlight) return maintenanceInFlight;
  maintenanceInFlight = (async () => {
    let purged = false;
    try {
      await enqueueVault({ type: "PURGE_EXPIRED" });
      purged = true;
    } catch {
      /* vault may be locked or unavailable during startup */
    }
    const probeRes = await probe(force);
    const otpRes = await getActiveOtps("", Boolean(force || probeRes.desktopActive));
    return {
      ok: true,
      purged,
      desktopActive: Boolean(probeRes.desktopActive),
      activeOtpCount: Array.isArray(otpRes?.items) ? otpRes.items.length : 0,
      checkedAt: Date.now(),
    };
  })().finally(() => {
    maintenanceInFlight = null;
  });
  return maintenanceInFlight;
}

extension.runtime?.onInstalled?.addListener(() => {
  void ensureBackgroundAlarm();
  void runBackgroundMaintenance(true).catch(() => {});
});

extension.runtime?.onStartup?.addListener(() => {
  void ensureBackgroundAlarm();
  void runBackgroundMaintenance(true).catch(() => {});
});

extension.alarms?.onAlarm?.addListener((alarm) => {
  if (alarm?.name === BG_ALARM_NAME) {
    void runBackgroundMaintenance(false).catch(() => {});
  }
});

void ensureBackgroundAlarm();

extension.storage?.onChanged?.addListener((changes, area) => {
  if (area !== "local") return;
  if (changes.unisync_otp_settings || changes.unisync_appearance) {
    otpSettingsCache = null;
  }
  if (changes.unisync_space_settings || changes.browser_profile_hint) {
    spaceSettingsCache = null;
  }
});

const ASYNC_ACTIONS = new Set([
  "CHECK_UPDATES",
  "PROBE_DESKTOP",
  "CAPTURE_DESKTOP",
  "NATIVE_COPY",
  "native_copy",
  "NATIVE_LIST",
  "native_list",
  "get_space_settings",
  "GET_SPACE_SETTINGS",
  "set_space_settings",
  "SET_SPACE_SETTINGS",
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
  "BACKGROUND_SYNC",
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
