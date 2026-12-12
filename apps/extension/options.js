const extension = globalThis.browser ?? globalThis.chrome;
import { initAppearance } from "./appearance.js";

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

async function check(force = false) {
  const result = document.getElementById("bridge");
  result.textContent = "Checking UniSync Desktop…";
  try {
    const reply = await sendRuntimeMessage({ type: "PROBE_DESKTOP", force });
    result.textContent = reply?.desktopActive
      ? "Desktop active · Capture hands off to UniSync Desktop."
      : "Local only · Capture uses the browser clipboard.";
  } catch {
    result.textContent = "UniSync Desktop not detected.";
  }
}

async function refreshStorageCount() {
  const countEl = document.getElementById("count");
  try {
    const state = await sendRuntimeMessage({ type: "GET_STATE" });
    if (!state || state.error) {
      countEl.textContent = state?.error || "Browser storage unavailable.";
      return;
    }
    const activeCount = (state.items || []).filter((item) => !item.removedUntil).length;
    countEl.textContent =
      activeCount + (activeCount === 1 ? " clip stored locally." : " clips stored locally.");
  } catch (err) {
    countEl.textContent = err?.message || "Couldn’t read encrypted browser vault.";
  }
}

await initAppearance();
document.getElementById("test").onclick = () => void check(true);
extension.storage?.onChanged?.addListener((changes, area) => {
  if (area === "local" && changes.unisync_vault_updated_at) {
    void refreshStorageCount();
  }
});
await refreshStorageCount();
void check(false);
