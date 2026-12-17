import { useEffect, useRef, useState } from "react";

export const accents = [
  "indigo",
  "teal",
  "sky",
  "violet",
  "emerald",
  "amber",
] as const;

export const accentLabels: Record<(typeof accents)[number], string> = {
  indigo: "Cobalt",
  teal: "Aether Cyan",
  sky: "Sky",
  violet: "Violet",
  emerald: "Emerald",
  amber: "Amber",
};

export const themes = ["system", "dark", "light"] as const;
export const themeLabels: Record<(typeof themes)[number], string> = {
  system: "System",
  dark: "Obsidian Dark",
  light: "Liquid Pearl",
};

export type Accent = (typeof accents)[number];
export type Theme = (typeof themes)[number];

function resolveThemeMode(theme: Theme): "dark" | "light" {
  if (theme === "dark" || theme === "light") return theme;
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    return window.matchMedia("(prefers-color-scheme: light)").matches
      ? "light"
      : "dark";
  }
  return "dark";
}

export function useAppearance() {
  const [preferences, set] = useState<{ theme: Theme; accent: Accent }>(() => {
    try {
      const value = JSON.parse(
        localStorage.getItem("unisync.appearance") || "{}",
      );
      return {
        // Default to Obsidian Chrome Dark per design/tokens.json v5.1
        theme: themes.includes(value.theme) ? value.theme : "dark",
        accent: accents.includes(value.accent) ? value.accent : "indigo",
      };
    } catch {
      return { theme: "dark", accent: "indigo" };
    }
  });
  const mounted = useRef(false);

  useEffect(() => {
    const media =
      typeof window !== "undefined" && typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-color-scheme: light)")
        : null;

    const apply = (instant: boolean) => {
      const root = document.documentElement;
      const resolved = resolveThemeMode(preferences.theme);
      const update = () => {
        root.dataset.theme = resolved;
        root.dataset.themePreference = preferences.theme;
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
    if (!media) return;
    const onMediaChange = () => {
      if (preferences.theme === "system") apply(false);
    };
    media.addEventListener("change", onMediaChange);
    return () => {
      media.removeEventListener("change", onMediaChange);
      document.documentElement.classList.remove("theme-switching");
    };
  }, [preferences]);

  return { ...preferences, set };
}
