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

function setOtpStatus(msg) {
  const el = document.getElementById("otp-status");
  if (el) el.textContent = msg;
}

function renderOtpSettings(settings) {
  const enabledEl = document.getElementById("otp-enabled");
  const burnEl = document.getElementById("otp-burn");
  const maskEl = document.getElementById("otp-mask");
  const listEl = document.getElementById("muted-domains-list");
  if (enabledEl) enabledEl.checked = settings.enabled !== false;
  if (burnEl) burnEl.checked = Boolean(settings.burnAfterPaste);
  if (maskEl) maskEl.checked = Boolean(settings.maskByDefault);
  if (!listEl) return;

  listEl.textContent = "";
  const domains = Array.isArray(settings.mutedDomains) ? settings.mutedDomains : [];
  if (!domains.length) {
    const empty = document.createElement("li");
    empty.className = "muted-empty";
    empty.textContent = "No muted websites.";
    listEl.appendChild(empty);
    return;
  }
  for (const domain of domains) {
    const li = document.createElement("li");
    li.className = "muted-row";
    const span = document.createElement("span");
    span.textContent = domain;
    const btn = document.createElement("button");
    btn.type = "button";
    btn.textContent = "Unmute";
    btn.onclick = async () => {
      const res = await sendRuntimeMessage({ type: "unmute_otp_domain", domain });
      if (res?.settings) {
        renderOtpSettings(res.settings);
        setOtpStatus(`Unmuted ${domain}`);
      }
    };
    li.append(span, btn);
    listEl.appendChild(li);
  }
}

async function refreshOtpSettings() {
  try {
    const res = await sendRuntimeMessage({ type: "get_otp_settings" });
    if (res?.settings) renderOtpSettings(res.settings);
  } catch (err) {
    setOtpStatus(err?.message || "Could not load OTP settings.");
  }
}

async function saveOtpPatch(patch, confirmation) {
  try {
    const res = await sendRuntimeMessage({ type: "set_otp_settings", settings: patch });
    if (res?.settings) {
      renderOtpSettings(res.settings);
      if (confirmation) setOtpStatus(confirmation);
    }
  } catch (err) {
    setOtpStatus(err?.message || "Failed to update settings.");
  }
}

async function check(force = false) {
  const result = document.getElementById("bridge");
  const statusChip = document.getElementById("options-status");
  result.textContent = "Checking UniSync Desktop…";
  try {
    const reply = await sendRuntimeMessage({ type: "PROBE_DESKTOP", force });
    const active = Boolean(reply?.desktopActive);
    result.textContent = active
      ? "Desktop active · Capture hands off to UniSync Desktop."
      : "Local only · Capture uses the browser clipboard.";
    if (statusChip) {
      statusChip.textContent = active ? "Desktop active" : "Local only";
      statusChip.classList.toggle("linked", active);
    }
  } catch {
    result.textContent = "UniSync Desktop not detected.";
    if (statusChip) {
      statusChip.textContent = "Local only";
      statusChip.classList.remove("linked");
    }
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

document.getElementById("otp-enabled")?.addEventListener("change", (e) => {
  void saveOtpPatch(
    { enabled: e.target.checked },
    e.target.checked ? "Web OTP Auto-Fill enabled." : "Web OTP Auto-Fill paused.",
  );
});

document.getElementById("otp-burn")?.addEventListener("change", (e) => {
  void saveOtpPatch(
    { burnAfterPaste: e.target.checked },
    e.target.checked ? "Codes will be burned after pasting." : "Codes stay available until expiry.",
  );
});

document.getElementById("otp-mask")?.addEventListener("change", (e) => {
  void saveOtpPatch(
    { maskByDefault: e.target.checked },
    e.target.checked ? "Codes masked by default." : "Codes revealed by default.",
  );
});

document.getElementById("mute-domain-form")?.addEventListener("submit", async (e) => {
  e.preventDefault();
  const input = document.getElementById("mute-domain-input");
  const domain = String(input?.value || "").trim();
  if (!domain) return;
  try {
    const res = await sendRuntimeMessage({ type: "mute_otp_domain", domain });
    if (res?.settings) {
      renderOtpSettings(res.settings);
      input.value = "";
      setOtpStatus(`Muted ${domain}`);
    }
  } catch (err) {
    setOtpStatus(err?.message || "Could not mute domain.");
  }
});

document.getElementById("test").onclick = () => void check(true);

extension.storage?.onChanged?.addListener((changes, area) => {
  if (area !== "local") return;
  if (changes.unisync_vault_updated_at) {
    void refreshStorageCount();
  }
  if (changes.unisync_otp_settings?.newValue) {
    renderOtpSettings(changes.unisync_otp_settings.newValue);
  }
});

await Promise.all([refreshOtpSettings(), refreshStorageCount()]);
void check(false);
