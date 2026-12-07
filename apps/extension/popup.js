const searchEl = document.getElementById("search");
const listEl = document.getElementById("list");
const badgeEl = document.getElementById("status-badge");
const captureBtn = document.getElementById("capture-btn");
const updateBtn = document.getElementById("update-btn");
const versionLabel = document.getElementById("version-label");
const updateBanner = document.getElementById("update-banner");
const updateBannerText = document.getElementById("update-banner-text");
const updateDownloadLink = document.getElementById("update-download-link");

let allItems = [];

function showUpdateState(res) {
  if (!res) return;
  if (res.ok && res.updateAvailable && res.downloadUrl) {
    updateBanner.style.display = "flex";
    updateBannerText.textContent = `UniSync v${res.latestVersion} available (Sparkle)`;
    updateDownloadLink.href = res.downloadUrl;
  } else {
    updateBanner.style.display = "none";
  }
}

function render() {
  const q = (searchEl.value || "").trim().toLowerCase();
  const filtered = q
    ? allItems.filter((i) => i.text.toLowerCase().includes(q))
    : allItems;

  listEl.innerHTML = "";
  if (filtered.length === 0) {
    const empty = document.createElement("div");
    empty.className = "empty";
    empty.textContent = q ? "No matching clips." : "Click Capture to save your current clipboard.";
    listEl.appendChild(empty);
    return;
  }

  for (const item of filtered) {
    const li = document.createElement("li");
    const preview = document.createElement("div");
    preview.className = "preview";
    preview.textContent = item.text;

    const meta = document.createElement("div");
    meta.className = "meta";
    const ts = document.createElement("span");
    ts.textContent = `${item.pinned ? "Pinned • " : ""}${new Date(item.createdAt).toLocaleTimeString()}`;

    const actions = document.createElement("div");
    actions.className = "actions";

    const pinBtn = document.createElement("button");
    pinBtn.className = "ghost";
    pinBtn.textContent = item.pinned ? "Unpin" : "Pin";
    pinBtn.onclick = (ev) => {
      ev.stopPropagation();
      chrome.runtime.sendMessage({ type: "TOGGLE_PIN", id: item.id }, (resp) => {
        if (resp?.items) {
          allItems = resp.items;
          render();
        }
      });
    };

    const delBtn = document.createElement("button");
    delBtn.className = "ghost";
    delBtn.textContent = "Delete";
    delBtn.onclick = (ev) => {
      ev.stopPropagation();
      chrome.runtime.sendMessage({ type: "DELETE_ITEM", id: item.id }, (resp) => {
        if (resp?.items) {
          allItems = resp.items;
          render();
        }
      });
    };

    actions.append(pinBtn, delBtn);
    meta.append(ts, actions);
    li.append(preview, meta);
    li.onclick = async () => {
      await navigator.clipboard.writeText(item.text);
      window.close();
    };
    listEl.appendChild(li);
  }
}

captureBtn.onclick = async () => {
  try {
    const text = await navigator.clipboard.readText();
    chrome.runtime.sendMessage({ type: "SAVE_CLIP", text }, (resp) => {
      if (resp?.items) {
        allItems = resp.items;
        render();
      }
    });
  } catch (err) {
    badgeEl.textContent = "Clipboard denied";
  }
};

updateBtn.onclick = () => {
  updateBtn.textContent = "Checking…";
  chrome.runtime.sendMessage({ type: "CHECK_UPDATES" }, (resp) => {
    if (resp?.ok && resp.updateAvailable) {
      updateBtn.textContent = `v${resp.latestVersion} ready`;
      showUpdateState(resp);
    } else if (resp?.ok) {
      updateBtn.textContent = "Up to date ✓";
      setTimeout(() => {
        updateBtn.textContent = "Check Updates";
      }, 2500);
    } else {
      updateBtn.textContent = "Check failed";
      setTimeout(() => {
        updateBtn.textContent = "Check Updates";
      }, 2500);
    }
  });
};

searchEl.oninput = render;

chrome.runtime.sendMessage({ type: "GET_STATE" }, (resp) => {
  allItems = resp?.items || [];
  badgeEl.textContent = resp?.desktopActive ? "Desktop Linked" : "Browser Mode";
  if (resp?.version) {
    versionLabel.textContent = `v${resp.version} · Sparkle Appcast`;
  }
  showUpdateState(resp?.lastUpdateCheck);
  render();
});
