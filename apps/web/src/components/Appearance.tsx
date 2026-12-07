import { Check, Monitor, Moon, Sun } from "lucide-react";
import { accents, themes, type useAppearance } from "../tokens";

export function Appearance({
  value,
}: {
  value: ReturnType<typeof useAppearance>;
}) {
  return (
    <section className="appearance">
      <h3>Appearance</h3>
      <div className="segment" aria-label="Theme">
        {themes.map((theme, i) => {
          const Icon = [Monitor, Moon, Sun][i];
          return (
            <button
              key={theme}
              aria-pressed={value.theme === theme}
              onClick={() => value.set({ ...value, theme })}
            >
              <Icon />
              {theme}
            </button>
          );
        })}
      </div>
      <h4>Accent color</h4>
      <div className="swatches">
        {accents.map((accent) => (
          <button
            key={accent}
            aria-pressed={value.accent === accent}
            onClick={() => value.set({ ...value, accent })}
          >
            <i style={{ background: "var(--swatch-" + accent + ")" }}>
              {value.accent === accent && <Check />}
            </i>
            {accent}
          </button>
        ))}
      </div>
    </section>
  );
}
