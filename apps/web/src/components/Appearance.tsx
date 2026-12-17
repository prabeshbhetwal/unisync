import {
  CheckIcon,
  MonitorIcon,
  MoonIcon,
  SunIcon,
  type SolarIconComponent,
} from "../icons";
import {
  accentLabels,
  accents,
  themeLabels,
  themes,
  type Theme,
  type useAppearance,
} from "../tokens";

const themeIcons: Record<Theme, SolarIconComponent> = {
  system: MonitorIcon,
  dark: MoonIcon,
  light: SunIcon,
};

export function Appearance({
  value,
}: {
  value: ReturnType<typeof useAppearance>;
}) {
  return (
    <section className="appearance">
      <h3>Appearance</h3>
      <p className="muted" style={{ marginBottom: 12 }}>
        Switch between Obsidian Chrome Dark and Liquid Pearl Light. Plane-1
        Space &amp; Security signals stay invariant for WCAG 1.4.1 clarity.
      </p>
      <div className="seg appearance-seg" role="group" aria-label="Theme">
        {themes.map((theme) => {
          const Icon = themeIcons[theme];
          const isActive = value.theme === theme;
          return (
            <button
              type="button"
              key={theme}
              className={isActive ? "on" : ""}
              aria-pressed={isActive}
              onClick={() => value.set({ ...value, theme })}
            >
              <Icon size={13} active={isActive} />
              <span data-text={themeLabels[theme]}>{themeLabels[theme]}</span>
            </button>
          );
        })}
      </div>
      <h4>Highlight accent</h4>
      <div className="swatches" role="group" aria-label="Accent color">
        {accents.map((accent) => {
          const isActive = value.accent === accent;
          return (
            <button
              type="button"
              key={accent}
              aria-pressed={isActive}
              onClick={() => value.set({ ...value, accent })}
            >
              <i
                style={{
                  background: `var(--us-swatch-${accent})`,
                  color: `var(--us-swatch-on-${accent})`,
                }}
              >
                {isActive && <CheckIcon size={12} weight="BoldDuotone" />}
              </i>
              {accentLabels[accent]}
            </button>
          );
        })}
      </div>
    </section>
  );
}
