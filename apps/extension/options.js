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
      setOtpStatus(res.error || "Could not load verification code settings.");
      return;
    }
    if (res?.settings) renderOtpSettings(res.settings);
  } catch (err) {
    setOtpStatus(err?.message || "Could not load verification code settings.");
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
      ? "Connected. Captures are sent to UniSync Desktop."
      : reply?.hostProblem === "unregistered"
        ? "Desktop disconnected. UniSync Desktop is not set up for this browser yet. Follow the steps below."
        : reply?.hostProblem === "not-started"
          ? "Desktop disconnected. The unisync command-line tool did not start. Reinstall it, then turn on the connection again in UniSync Desktop."
          : "Desktop disconnected. You can still capture clips in this browser.";
    if (statusChip) {
      statusChip.textContent = active ? "Desktop connected" : "This browser";
      statusChip.classList.toggle("linked", active);
    }
  } catch {
    result.textContent = "UniSync Desktop not detected.";
    if (statusChip) {
      statusChip.textContent = "This browser";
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

const connection = document.getElementById("desktop-connection");
if (location.hash === "#desktop-connection") connection.focus();

const clearDialog = document.getElementById("clear-dialog");
const clearClips = document.getElementById("clear-clips");
clearClips.onclick = () => {
  clearDialog.returnValue = "";
  clearDialog.showModal();
};
clearDialog.addEventListener("close", async () => {
  if (clearDialog.returnValue !== "delete") return;
  const status = document.getElementById("clear-status");
  clearClips.disabled = true;
  try {
    const result = await sendRuntimeMessage({ type: "RESET_VAULT" });
    if (!result?.ok) throw new Error();
    await refreshStorageCount();
    status.textContent = "Clips saved in this browser deleted.";
  } catch {
    status.textContent = "Could not delete stored clips. Try again.";
  } finally {
    clearClips.disabled = false;
    clearClips.focus();
  }
});

const updateButton = document.getElementById("check-updates");
updateButton.onclick = async () => {
  const status = document.getElementById("update-status");
  const download = document.getElementById("update-download-link");
  updateButton.disabled = true;
  download.hidden = true;
  status.textContent = "Checking for updates…";
  try {
    const result = await sendRuntimeMessage({ type: "CHECK_UPDATES" });
    if (!result?.ok) throw new Error();
    status.textContent = result.updateAvailable
      ? "Update available: " + result.latestVersion
      : "You’re up to date.";
    if (result.updateAvailable && result.downloadUrl) {
      const url = new URL(result.downloadUrl);
      if (url.protocol === "https:") {
        download.href = url.href;
        download.hidden = false;
      }
    }
  } catch {
    status.textContent = "Could not check for updates. Try again.";
  } finally {
    updateButton.disabled = false;
  }
};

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
    hint ? `Browser profile name saved: "${hint}"` : "Browser profile name cleared.",
  );
});

for (const presetBtn of document.querySelectorAll("[data-profile-preset]")) {
  presetBtn.addEventListener("click", () => {
    const val = presetBtn.getAttribute("data-profile-preset") || "";
    void saveSpacePatch(
      { browserProfileHint: val },
      val ? `Browser profile name set to "${val}".` : "Browser profile name cleared.",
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
    e.target.checked ? "Verification code autofill is on." : "Verification code autofill is off.",
  );
});

document.getElementById("otp-burn")?.addEventListener("change", (e) => {
  void saveOtpPatch(
    { burnAfterPaste: e.target.checked },
    e.target.checked ? "Codes will be deleted after pasting." : "Codes stay available until expiry.",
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
