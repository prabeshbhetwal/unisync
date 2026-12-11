import { useEffect, useRef, useState } from "react";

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
  const mounted = useRef(false);

  useEffect(() => {
    const media = matchMedia("(prefers-color-scheme: dark)");
    const apply = (instant: boolean) => {
      const root = document.documentElement;
      const update = () => {
        root.dataset.theme =
          preferences.theme === "system"
            ? media.matches
              ? "dark"
              : "light"
            : preferences.theme;
        root.dataset.accent = preferences.accent;
      };
      if (instant) {
        update();
        return;
      }
      root.classList.add("theme-switching");
      update();
      requestAnimationFrame(() => {
        requestAnimationFrame(() => {
          root.classList.remove("theme-switching");
        });
      });
    };
    apply(!mounted.current);
    mounted.current = true;
    try {
      localStorage.setItem("unisync.appearance", JSON.stringify(preferences));
    } catch {
      /* Session-only appearance */
    }
    const onMediaChange = () => apply(false);
    media.addEventListener("change", onMediaChange);
    return () => {
      media.removeEventListener("change", onMediaChange);
      document.documentElement.classList.remove("theme-switching");
    };
  }, [preferences]);
  return { ...preferences, set };
}
