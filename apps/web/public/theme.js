(() => {
  let saved;
  try {
    saved = JSON.parse(localStorage.getItem("unisync.appearance"));
  } catch {}
  const root = document.documentElement;
  const theme = saved?.theme;
  root.dataset.theme = theme === "light" || theme === "dark"
    ? theme
    : matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  if (["indigo", "teal", "sky", "violet", "emerald", "amber"].includes(saved?.accent)) {
    root.dataset.accent = saved.accent;
  }
})();
