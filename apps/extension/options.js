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

function setSpaceStatus(msg) {
  const el = document.getElementById("space-status");
  if (el) el.textContent = msg;
}

function renderSpaceSettings(settings) {
  const hintInput = document.getElementById("space-profile-hint");
  const defaultSelect = document.getElementById("space-default");
  if (hintInput) hintInput.value = settings.browserProfileHint || "";
  if (defaultSelect) defaultSelect.value = settings.defaultSpace || "auto";
}

async function refreshSpaceSettings() {
  try {
    const res = await sendRuntimeMessage({ type: "get_space_settings" });
    if (res?.ok === false) {
      setSpaceStatus(res.error || "Could not load Space context settings.");
      return;
    }
    if (res?.settings) renderSpaceSettings(res.settings);
  } catch (err) {
    setSpaceStatus(err?.message || "Could not load Space context settings.");
  }
}

async function saveSpacePatch(patch, confirmation) {
  try {
    const res = await sendRuntimeMessage({ type: "set_space_settings", settings: patch });
    if (res?.ok === false) {
      setSpaceStatus(res.error || "Failed to update Space context settings.");
      return;
    }
    if (res?.settings) {
      renderSpaceSettings(res.settings);
      if (confirmation) setSpaceStatus(confirmation);
    }
  } catch (err) {
    setSpaceStatus(err?.message || "Failed to update Space context settings.");
  }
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
      try {
        const res = await sendRuntimeMessage({ type: "unmute_otp_domain", domain });
        if (res?.ok === false) {
          setOtpStatus(res.error || `Could not unmute ${domain}.`);
          return;
        }
        if (res?.settings) {
          renderOtpSettings(res.settings);
          setOtpStatus(`Unmuted ${domain}`);
        }
      } catch (err) {
        setOtpStatus(err?.message || `Could not unmute ${domain}.`);
      }
    };
    li.append(span, btn);
    listEl.appendChild(li);
  }
}

async function refreshOtpSettings() {
  try {
    const res = await sendRuntimeMessage({ type: "get_otp_settings" });
    if (res?.ok === false) {
      setOtpStatus(res.error || "Could not load OTP settings.");
      return;
    }
    if (res?.settings) renderOtpSettings(res.settings);
  } catch (err) {
    setOtpStatus(err?.message || "Could not load OTP settings.");
  }
}

async function saveOtpPatch(patch, confirmation) {
  try {
    const res = await sendRuntimeMessage({ type: "set_otp_settings", settings: patch });
    if (res?.ok === false) {
      setOtpStatus(res.error || "Failed to update settings.");
      return;
    }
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
      ? "Desktop active · Capture hands off to UniSync Desktop with browser Space context."
      : reply?.hostProblem === "unregistered"
        ? "Not connected. Install the unisync command-line tool from the UniSync release, then press Register Host in UniSync Desktop (steps below)."
        : reply?.hostProblem === "not-started"
          ? "The browser helper didn't start. Install the unisync command-line tool from the UniSync release on your PATH, then press Register Host again."
          : "Local only · Capture uses the encrypted browser vault.";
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
    countEl.textContent = err?.message || "Couldn't read encrypted browser vault.";
  }
}

await initAppearance();

// Chromium browsers need this ID registered by the desktop app. Firefox uses
// the fixed ID from the manifest, which the desktop already knows.
const extensionId = extension.runtime.id || "";
const idNode = document.getElementById("extension-id");
if (idNode) idNode.textContent = extensionId;
const copyId = document.getElementById("copy-extension-id");
if (copyId) {
  copyId.onclick = async () => {
    const status = document.getElementById("connect-status");
    try {
      await navigator.clipboard.writeText(extensionId);
      status.textContent = "Extension ID copied.";
    } catch {
      status.textContent = "Couldn't copy. Select the ID and copy it by hand.";
    }
  };
}

document.getElementById("space-profile-form")?.addEventListener("submit", (e) => {
  e.preventDefault();
  const input = document.getElementById("space-profile-hint");
  const hint = String(input?.value || "").trim();
  void saveSpacePatch(
    { browserProfileHint: hint },
    hint ? `Browser profile hint saved: "${hint}"` : "Browser profile hint cleared.",
  );
});

for (const presetBtn of document.querySelectorAll("[data-profile-preset]")) {
  presetBtn.addEventListener("click", () => {
    const val = presetBtn.getAttribute("data-profile-preset") || "";
    void saveSpacePatch(
      { browserProfileHint: val },
      val ? `Browser profile hint set to "${val}".` : "Browser profile hint cleared.",
    );
  });
}

document.getElementById("space-default")?.addEventListener("change", (e) => {
  const val = e.target.value;
  const label =
    val === "work" ? "Work Space" : val === "personal" ? "Personal Space" : "Auto-route";
  void saveSpacePatch({ defaultSpace: val }, `Default capture Space set to ${label}.`);
});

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
  if (!/^(?:https?:\/\/)?(?:[\p{L}\p{N}-]+\.)+[\p{L}\p{N}-]{2,}(?:[/?#:]|$)/u.test(domain) && domain !== "localhost") {
    setOtpStatus("Enter a website address such as example.com.");
    return;
  }
  try {
    const res = await sendRuntimeMessage({ type: "mute_otp_domain", domain });
    if (res?.ok === false) {
      setOtpStatus(res.error || "Could not mute domain.");
      return;
    }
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
  if (changes.unisync_space_settings?.newValue) {
    renderSpaceSettings(changes.unisync_space_settings.newValue);
  }
});

await Promise.all([refreshSpaceSettings(), refreshOtpSettings(), refreshStorageCount()]);
void check(false);
