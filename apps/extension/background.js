/**
 * UniSync MV3 Background Service Worker.
 *
 * - Stores local clipboard items in chrome.storage.local (Chromebook / browser-only mode).
 * - Automatically detects a running UniSync Desktop app via Native Messaging host
 *   (`org.unisync.desktop`) and yields capture authority to avoid duplicate captures.
 */

const NATIVE_HOST = "org.unisync.desktop";
const MAX_LOCAL_ITEMS = 250;

let desktopActive = false;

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
      const data = await chrome.storage.local.get(["unisync_items", "unisync_desktop_active"]);
      sendResponse({
        items: data.unisync_items || [],
        desktopActive: Boolean(data.unisync_desktop_active),
      });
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
        createdAt: Date.now(),
      });
      // Keep all pinned items plus up to MAX_LOCAL_ITEMS recent items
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
