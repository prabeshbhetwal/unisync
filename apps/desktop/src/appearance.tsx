import { useEffect } from "react";
import { Check, Monitor, Moon, Sun } from "lucide-react";
import type { Accent, Appearance, Theme } from "./types";

export const defaults: Appearance = { theme: "system", accent: "indigo", density: "comfortable" };
const themes: { value: Theme; name: string; Icon: typeof Sun }[] = [
  { value: "system", name: "System", Icon: Monitor },
  { value: "light", name: "Light", Icon: Sun },
  { value: "dark", name: "Dark", Icon: Moon },
];
const accents: Accent[] = ["indigo", "teal", "sky", "violet", "emerald", "amber"];
export const capitalize = (value: string) => value[0]?.toUpperCase() + value.slice(1);

export function useAppearance({ theme, accent, density }: Appearance) {
  useEffect(() => {
    Object.assign(document.documentElement.dataset, { theme, accent, density });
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
          <button key={theme} aria-pressed={value.theme === theme} onClick={() => change({ ...value, theme })}>
            <Icon size={14} />{name}
          </button>)}
      </div>
    </div>
    <div className="setting-row">
      <span>Accent color</span>
      <div className="swatches" role="group" aria-label="Accent color">
        {accents.map(accent => <button key={accent} className="swatch-choice" aria-pressed={value.accent === accent}
          onClick={() => change({ ...value, accent })} data-swatch={accent}>
          <span className="accent-dot">{value.accent === accent && <Check size={14} />}</span>
          <span>{capitalize(accent)}</span>
        </button>)}
      </div>
    </div>
    {!compact && <div className="setting-row">
      <span>Density</span>
      <div className="segments" role="group" aria-label="Density">
        {(["comfortable", "compact"] as const).map(density =>
          <button key={density} aria-pressed={value.density === density} onClick={() => change({ ...value, density })}>
            {capitalize(density)}
          </button>)}
      </div>
    </div>}
  </div>;
}
