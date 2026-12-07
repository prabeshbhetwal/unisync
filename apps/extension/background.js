/**
 * UniSync MV3 Background Service Worker.
 *
 * - Stores local clipboard items in chrome.storage.local (Chromebook / browser-only mode).
 * - Automatically detects a running UniSync Desktop app via Native Messaging host
 *   (`org.unisync.desktop`) and yields capture authority to avoid duplicate captures.
 * - Checks the signed Sparkle 2.0 Appcast (`appcast.xml`) for browser extension updates.
 */

const NATIVE_HOST = "org.unisync.desktop";
const MAX_LOCAL_ITEMS = 250;
const DEFAULT_APPCAST_URL =
  "https://github.com/prabeshbhetwal/unisync/releases/latest/download/appcast.xml";

let desktopActive = false;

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
  const currentVersion = chrome.runtime.getManifest().version;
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
    await chrome.storage.local.set({ unisync_last_update_check: result });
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

async function probeDesktopHost() {
  try {
    await new Promise((resolve) => {
      chrome.runtime.sendNativeMessage(NATIVE_HOST, { type: "ping" }, (resp) => {
        if (chrome.runtime.lastError || !resp?.ok) {
          desktopActive = false;
        } else {
          desktopActive = true;
        }
        resolve();
      });
    });
  } catch {
    desktopActive = false;
  }
  await chrome.storage.local.set({ unisync_desktop_active: desktopActive });
  return desktopActive;
}

chrome.runtime.onInstalled.addListener(() => {
  probeDesktopHost();
});

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  (async () => {
    if (msg.type === "GET_STATE") {
      const data = await chrome.storage.local.get([
        "unisync_items",
        "unisync_desktop_active",
        "unisync_last_update_check",
      ]);
      sendResponse({
        items: data.unisync_items || [],
        desktopActive: Boolean(data.unisync_desktop_active),
        version: chrome.runtime.getManifest().version,
        lastUpdateCheck: data.unisync_last_update_check || null,
      });
      return;
    }

    if (msg.type === "CHECK_UPDATES") {
      const res = await checkSparkleUpdates(msg.feedUrl);
      sendResponse(res);
      return;
    }

    if (msg.type === "PROBE_DESKTOP") {
      const active = await probeDesktopHost();
      sendResponse({ desktopActive: active });
      return;
    }

    if (msg.type === "SAVE_CLIP") {
      const text = (msg.text || "").trim();
      if (!text) {
        sendResponse({ ok: false });
        return;
      }
      const data = await chrome.storage.local.get(["unisync_items"]);
      const items = (data.unisync_items || []).filter((i) => i.text !== text);
      items.unshift({
        id: crypto.randomUUID(),
        text,
        pinned: false,
        tags: [],
        createdAt: Date.now(),
      });
      const pinned = items.filter((i) => i.pinned);
      const unpinned = items.filter((i) => !i.pinned).slice(0, MAX_LOCAL_ITEMS);
      const merged = [...pinned, ...unpinned].sort((a, b) =>
        a.pinned === b.pinned ? b.createdAt - a.createdAt : a.pinned ? -1 : 1
      );
      await chrome.storage.local.set({ unisync_items: merged });
      sendResponse({ ok: true, items: merged });
      return;
    }

    if (msg.type === "TOGGLE_PIN") {
      const data = await chrome.storage.local.get(["unisync_items"]);
      const items = (data.unisync_items || []).map((i) =>
        i.id === msg.id ? { ...i, pinned: !i.pinned } : i
      );
      items.sort((a, b) =>
        a.pinned === b.pinned ? b.createdAt - a.createdAt : a.pinned ? -1 : 1
      );
      await chrome.storage.local.set({ unisync_items: items });
      sendResponse({ ok: true, items });
      return;
    }

    if (msg.type === "DELETE_ITEM") {
      const data = await chrome.storage.local.get(["unisync_items"]);
      const items = (data.unisync_items || []).filter((i) => i.id !== msg.id);
      await chrome.storage.local.set({ unisync_items: items });
      sendResponse({ ok: true, items });
      return;
    }
  })();
  return true;
});
