const extension = globalThis.browser ?? globalThis.chrome;
const $ = (id) => document.getElementById(id);
const accents = ["indigo", "teal", "sky", "violet", "emerald", "amber"];
const accentLabels = {
  indigo: "Cobalt",
  teal: "Teal",
  sky: "Sky",
  violet: "Violet",
  emerald: "Emerald",
  amber: "Amber",
};
const media = matchMedia("(prefers-color-scheme: dark)");
let pref = { theme: "system", accent: "indigo" };
let initialized = false;

function apply(instant = false) {
  const root = document.documentElement;
  const update = () => {
    root.dataset.theme =
      pref.theme === "system" ? (media.matches ? "dark" : "light") : pref.theme;
    root.dataset.accent = pref.accent;
    const themeSelect = $("theme");
    if (themeSelect) themeSelect.value = pref.theme;
    const accentsEl = $("accents");
    if (accentsEl) {
      for (const btn of accentsEl.children) {
        const chosen = btn.dataset.accent === pref.accent;
        btn.setAttribute("aria-pressed", String(chosen));
        btn.firstChild.textContent = chosen ? "✓" : "";
      }
    }
  };
  if (instant || !initialized) {
    update();
    initialized = true;
    return;
  }
  root.classList.add("theme-switching");
  update();
  requestAnimationFrame(() => {
    requestAnimationFrame(() => {
      root.classList.remove("theme-switching");
    });
  });
}

async function preference(fields) {
  pref = { ...pref, ...fields };
  apply(false);
  try {
    await extension.storage.local.set({ unisync_appearance: pref });
  } catch {
    localStorage.setItem("unisync.appearance", JSON.stringify(pref));
  }
}

const accentsEl = $("accents");
if (accentsEl) {
  for (const accent of accents) {
    const btn = document.createElement("button"),
      swatch = document.createElement("i");
    btn.type = "button";
    swatch.style.background = "var(--swatch-" + accent + ")";
    swatch.style.color = "var(--swatch-on-" + accent + ")";
    btn.dataset.accent = accent;
    btn.append(swatch, accentLabels[accent] || accent);
    btn.onclick = () => preference({ accent });
    accentsEl.append(btn);
  }
}

export async function initAppearance() {
  let saved;
  try {
    saved = (await extension.storage.local.get("unisync_appearance"))
      .unisync_appearance;
  } catch {}
  if (!saved) {
    try {
      saved = JSON.parse(localStorage.getItem("unisync.appearance"));
    } catch {}
  }
  if (
    saved &&
    accents.includes(saved.accent) &&
    ["dark", "light", "system"].includes(saved.theme)
  )
    pref = saved;
  apply(true);
}

const themeSelect = $("theme");
if (themeSelect) themeSelect.onchange = () => preference({ theme: themeSelect.value });
media.addEventListener("change", () => apply(false));

// Keep appearance live-synced between popup and options page.
extension.storage?.onChanged?.addListener((changes, area) => {
  if (area !== "local" || !changes.unisync_appearance?.newValue) return;
  const next = changes.unisync_appearance.newValue;
  if (
    accents.includes(next.accent) &&
    ["dark", "light", "system"].includes(next.theme)
  ) {
    pref = next;
    apply(false);
  }
});
