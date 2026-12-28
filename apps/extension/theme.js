(() => {
  const root = document.documentElement;
  let saved;
  try {
    saved = JSON.parse(localStorage.getItem("unisync.appearance"));
  } catch {}
  const theme = saved?.theme;
  root.dataset.theme = theme === "dark" || theme === "light"
    ? theme
    : matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  if (["indigo", "teal", "sky", "violet", "emerald", "amber"].includes(saved?.accent)) {
    root.dataset.accent = saved.accent;
  }
  // On first open after updating, the preference may only exist in browser storage.
  if (!saved) root.classList.add("appearance-loading");
})();
