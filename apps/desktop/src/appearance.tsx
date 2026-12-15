import { useEffect, useRef } from "react";
import { Check, Monitor, Moon, Sun } from "lucide-react";
import type { Accent, Appearance, Theme } from "./types";

export const defaults: Appearance = { theme: "system", accent: "indigo", density: "comfortable" };
const themes: { value: Theme; name: string; Icon: typeof Sun }[] = [
  { value: "system", name: "System", Icon: Monitor },
  { value: "light", name: "Light", Icon: Sun },
  { value: "dark", name: "Dark", Icon: Moon },
];
const accents: Accent[] = ["indigo", "teal", "sky", "violet", "emerald", "amber"];
export const accentLabels: Record<Accent, string> = {
  indigo: "Cobalt",
  teal: "Teal",
  sky: "Sky",
  violet: "Violet",
  emerald: "Emerald",
  amber: "Amber",
};
export const capitalize = (value: string) => value[0]?.toUpperCase() + value.slice(1);

export function useAppearance({ theme, accent, density }: Appearance) {
  const initialized = useRef(false);
  useEffect(() => {
    const root = document.documentElement;
    if (!initialized.current) {
      initialized.current = true;
      Object.assign(root.dataset, { theme, accent, density });
      return;
    }
    root.classList.add("theme-switching");
    Object.assign(root.dataset, { theme, accent, density });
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
  }, [theme, accent, density]);
}

export function AppearanceControls({ value, change, compact }: {
  value: Appearance;
  change: (value: Appearance) => void;
  compact?: boolean;
}) {
  return <div className="appearance-controls">
    <div className="setting-row">
      <span>Theme</span>
      <div className="segments" role="group" aria-label="Theme">
        {themes.map(({ value: theme, name, Icon }) =>
          <button key={theme} type="button" aria-pressed={value.theme === theme} onClick={() => change({ ...value, theme })}>
            <Icon size={14} aria-hidden="true" /><span data-text={name}>{name}</span>
          </button>)}
      </div>
    </div>
    <div className="setting-row">
      <span>Accent color</span>
      <div className="swatches" role="group" aria-label="Accent color">
        {accents.map(accent => <button key={accent} type="button" className="swatch-choice" aria-pressed={value.accent === accent}
          onClick={() => change({ ...value, accent })} data-swatch={accent}>
          <span className="accent-dot">{value.accent === accent && <Check size={14} aria-hidden="true" />}</span>
          <span>{accentLabels[accent]}</span>
        </button>)}
      </div>
    </div>
    {!compact && <div className="setting-row">
      <span>Density</span>
      <div className="segments" role="group" aria-label="Density">
        {(["comfortable", "compact"] as const).map(density => {
          const label = capitalize(density);
          return <button key={density} type="button" aria-pressed={value.density === density} onClick={() => change({ ...value, density })}>
            <span data-text={label}>{label}</span>
          </button>;
        })}
      </div>
    </div>}
  </div>;
}
