const extension = globalThis.browser ?? globalThis.chrome;
const $ = (id) => document.getElementById(id);
const accents = ["indigo", "teal", "sky", "violet", "emerald", "amber"];
const media = matchMedia("(prefers-color-scheme: dark)");
let pref = { theme: "system", accent: "indigo" };
function apply() {
  document.documentElement.dataset.theme =
    pref.theme === "system" ? (media.matches ? "dark" : "light") : pref.theme;
  document.documentElement.dataset.accent = pref.accent;
  $("theme").value = pref.theme;
  for (const btn of $("accents").children) {
    const chosen = btn.dataset.accent === pref.accent;
    btn.setAttribute("aria-pressed", String(chosen));
    btn.firstChild.textContent = chosen ? "✓" : "";
  }
}
async function preference(fields) {
  pref = { ...pref, ...fields };
  apply();
  try {
    await extension.storage.local.set({ unisync_appearance: pref });
  } catch {
    localStorage.setItem("unisync.appearance", JSON.stringify(pref));
  }
}
for (const accent of accents) {
  const btn = document.createElement("button"),
    swatch = document.createElement("i");
  swatch.style.background = "var(--swatch-" + accent + ")";
  btn.dataset.accent = accent;
  btn.append(swatch, accent);
  btn.onclick = () => preference({ accent });
  $("accents").append(btn);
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
  apply();
}

$("theme").onchange = () => preference({ theme: $("theme").value });
media.addEventListener("change", apply);
