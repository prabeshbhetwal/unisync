import { createSolarIcon, ensureSolarSprite } from "./icons.js";

const extension = globalThis.browser ?? globalThis.chrome;
const $ = (id) => document.getElementById(id);
const accents = ["indigo", "teal", "sky", "violet", "emerald", "amber"];
const accentLabels = {
  indigo: "Blue",
  teal: "Teal",
  sky: "Sky",
  violet: "Violet",
  emerald: "Green",
  amber: "Amber",
};
const mediaLight = matchMedia("(prefers-color-scheme: light)");
let pref = { theme: "system", accent: "indigo" };
let initialized = false;

function resolveTheme(theme) {
  if (theme === "dark" || theme === "light") return theme;
  return mediaLight.matches ? "light" : "dark";
}

function apply(instant = false) {
  const root = document.documentElement;
  const update = () => {
    root.dataset.theme = resolveTheme(pref.theme);
    root.dataset.accent = pref.accent;
    try {
      localStorage.setItem("unisync.appearance", JSON.stringify(pref));
    } catch {}
    root.classList.remove("appearance-loading");
    const themeSelect = $("theme");
    if (themeSelect) themeSelect.value = pref.theme;
    const accentsEl = $("accents");
    if (accentsEl) {
      for (const btn of accentsEl.children) {
        const chosen = btn.dataset.accent === pref.accent;
        btn.setAttribute("aria-pressed", String(chosen));
        const swatch = btn.firstChild;
        if (swatch) {
          swatch.textContent = "";
          if (chosen) {
            swatch.append(createSolarIcon("check", { size: 12, weight: "Linear" }));
          }
        }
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
  } catch {}
}

ensureSolarSprite();

const accentsEl = $("accents");
if (accentsEl) {
  for (const accent of accents) {
    const btn = document.createElement("button"),
      swatch = document.createElement("i");
    btn.type = "button";
    swatch.style.background = "var(--us-swatch-" + accent + ")";
    swatch.style.color = "var(--us-swatch-on-" + accent + ")";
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
mediaLight.addEventListener("change", () => apply(false));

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
