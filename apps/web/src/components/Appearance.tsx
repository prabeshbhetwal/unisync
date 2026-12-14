import { Check, Monitor, Moon, Sun } from "lucide-react";
import { accents, themes, type useAppearance } from "../tokens";

const accentLabels: Record<(typeof accents)[number], string> = {
  indigo: "Cobalt",
  teal: "Teal",
  sky: "Sky",
  violet: "Violet",
  emerald: "Emerald",
  amber: "Amber",
};

export function Appearance({
  value,
}: {
  value: ReturnType<typeof useAppearance>;
}) {
  return (
    <section className="appearance">
      <h3>Appearance</h3>
      <div className="segment" role="group" aria-label="Theme">
        {themes.map((theme, i) => {
          const Icon = [Monitor, Moon, Sun][i];
          return (
            <button
              type="button"
              key={theme}
              aria-pressed={value.theme === theme}
              onClick={() => value.set({ ...value, theme })}
            >
              <Icon aria-hidden="true" />
              <span data-text={theme}>{theme}</span>
            </button>
          );
        })}
      </div>
      <h4>Accent color</h4>
      <div className="swatches" role="group" aria-label="Accent color">
        {accents.map((accent) => (
          <button
            type="button"
            key={accent}
            aria-pressed={value.accent === accent}
            onClick={() => value.set({ ...value, accent })}
          >
            <i
              style={{
                background: "var(--swatch-" + accent + ")",
                color: "var(--swatch-on-" + accent + ")",
              }}
            >
              {value.accent === accent && <Check aria-hidden="true" />}
            </i>
            {accentLabels[accent]}
          </button>
        ))}
      </div>
    </section>
  );
}
