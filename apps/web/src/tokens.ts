import { useEffect, useState } from "react";

export const accents = [
  "indigo",
  "teal",
  "sky",
  "violet",
  "emerald",
  "amber",
] as const;
export const themes = ["system", "dark", "light"] as const;
type Accent = (typeof accents)[number];
type Theme = (typeof themes)[number];

export function useAppearance() {
  const [preferences, set] = useState<{ theme: Theme; accent: Accent }>(() => {
    try {
      const value = JSON.parse(
        localStorage.getItem("unisync.appearance") || "{}",
      );
      return {
        theme: themes.includes(value.theme) ? value.theme : "system",
        accent: accents.includes(value.accent) ? value.accent : "indigo",
      };
    } catch {
      return { theme: "system", accent: "indigo" };
    }
  });
  useEffect(() => {
    const media = matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      document.documentElement.dataset.theme =
        preferences.theme === "system"
          ? media.matches
            ? "dark"
            : "light"
          : preferences.theme;
      document.documentElement.dataset.accent = preferences.accent;
    };
    apply();
    try {
      localStorage.setItem("unisync.appearance", JSON.stringify(preferences));
    } catch {
      /* Session-only appearance */
    }
    media.addEventListener("change", apply);
    return () => media.removeEventListener("change", apply);
  }, [preferences]);
  return { ...preferences, set };
}
