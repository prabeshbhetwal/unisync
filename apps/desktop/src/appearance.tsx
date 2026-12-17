import { useEffect, useRef } from "react";
import { CheckIcon, MonitorIcon, MoonIcon, SunIcon, type SolarIconComponent } from "./icons";
import type { Accent, Appearance, Theme } from "./types";

export const defaults: Appearance = { theme: "system", accent: "indigo", density: "comfortable" };

const themes: { value: Theme; name: string; subtitle: string; Icon: SolarIconComponent }[] = [
  { value: "system", name: "System", subtitle: "Match OS", Icon: MonitorIcon },
  { value: "dark", name: "Obsidian Dark", subtitle: "Obsidian Chrome", Icon: MoonIcon },
  { value: "light", name: "Liquid Pearl", subtitle: "Liquid Pearl", Icon: SunIcon },
];

const accents: Accent[] = ["indigo", "teal", "sky", "violet", "emerald", "amber"];

export const accentLabels: Record<Accent, string> = {
  indigo: "Cobalt",
  teal: "Aether Cyan",
  sky: "Sky",
  violet: "Violet",
  emerald: "Emerald",
  amber: "Amber",
};

export const capitalize = (value: string) => (value ? value[0].toUpperCase() + value.slice(1) : "");

function resolveThemeMode(theme: Theme): "dark" | "light" {
  if (theme === "dark" || theme === "light") return theme;
  if (typeof window !== "undefined" && window.matchMedia) {
    return window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  }
  return "dark";
}

export function useAppearance({ theme, accent, density }: Appearance) {
  const initialized = useRef(false);

  useEffect(() => {
    const root = document.documentElement;
    const apply = (resolved: "dark" | "light", instant: boolean) => {
      if (instant) {
        Object.assign(root.dataset, {
          theme: resolved,
          themePreference: theme,
          accent,
          density,
        });
        return;
      }
      root.classList.add("theme-switching");
      Object.assign(root.dataset, {
        theme: resolved,
        themePreference: theme,
        accent,
        density,
      });
      let frame2 = 0;
      const frame1 = window.requestAnimationFrame(() => {
        frame2 = window.requestAnimationFrame(() => {
          root.classList.remove("theme-switching");
        });
      });
      return () => {
        window.cancelAnimationFrame(frame1);
        window.cancelAnimationFrame(frame2);
        root.classList.remove("theme-switching");
      };
    };

    const isFirst = !initialized.current;
    initialized.current = true;
    const cleanup = apply(resolveThemeMode(theme), isFirst);

    if (theme !== "system" || typeof window === "undefined" || !window.matchMedia) {
      return cleanup;
    }

    const mq = window.matchMedia("(prefers-color-scheme: light)");
    const onChange = (event: MediaQueryListEvent) => {
      apply(event.matches ? "light" : "dark", false);
    };
    mq.addEventListener("change", onChange);
    return () => {
      cleanup?.();
      mq.removeEventListener("change", onChange);
    };
  }, [theme, accent, density]);
}

export function AppearanceControls({
  value,
  change,
  compact,
}: {
  value: Appearance;
  change: (value: Appearance) => void;
  compact?: boolean;
}) {
  return (
    <div className="appearance-controls">
      <div className="setting-row">
        <div className="setting-label">
          <span>Material Polarity</span>
          {!compact && <small>Obsidian Chrome Dark or Liquid Pearl Light</small>}
        </div>
        <div className="seg" role="group" aria-label="Theme">
          {themes.map(({ value: theme, name, Icon }) => {
            const active = value.theme === theme;
            return (
              <button
                key={theme}
                type="button"
                className={active ? "on" : ""}
                aria-pressed={active}
                onClick={() => change({ ...value, theme })}
              >
                <Icon size={13} active={active} />
                <span>{compact && theme !== "system" ? capitalize(theme) : name}</span>
              </button>
            );
          })}
        </div>
      </div>

      <div className="setting-row">
        <div className="setting-label">
          <span>Highlight Accent</span>
          {!compact && <small>Personal Emerald, Work Cobalt, and Team Cyan stay invariant</small>}
        </div>
        <div className="swatches" role="group" aria-label="Accent color">
          {accents.map((accent) => {
            const active = value.accent === accent;
            return (
              <button
                key={accent}
                type="button"
                className={`swatch-choice ${active ? "on" : ""}`}
                aria-pressed={active}
                onClick={() => change({ ...value, accent })}
                data-swatch={accent}
              >
                <span className="accent-dot">
                  {active && <CheckIcon size={11} weight="BoldDuotone" />}
                </span>
                <span>{accentLabels[accent]}</span>
              </button>
            );
          })}
        </div>
      </div>

      {!compact && (
        <div className="setting-row">
          <div className="setting-label">
            <span>List Density</span>
            <small>Controls Master Stream and Inspector spacing</small>
          </div>
          <div className="seg" role="group" aria-label="Density">
            {(["comfortable", "compact"] as const).map((density) => {
              const active = value.density === density;
              const label = capitalize(density);
              return (
                <button
                  key={density}
                  type="button"
                  className={active ? "on" : ""}
                  aria-pressed={active}
                  onClick={() => change({ ...value, density })}
                >
                  <span>{label}</span>
                </button>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
