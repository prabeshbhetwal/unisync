import { useEffect, useRef, useState } from "react";
import { api } from "./api";
import { CheckIcon, MonitorIcon, MoonIcon, SunIcon, type SolarIconComponent } from "./icons";
import type { Accent, Appearance, Density, Theme } from "./types";

export const APPEARANCE_STORAGE_KEY = "unisync.appearance.v1";

export const defaults: Appearance = { theme: "system", accent: "indigo", density: "comfortable" };

const VALID_THEMES: readonly Theme[] = ["system", "dark", "light"];
export const VALID_ACCENTS: readonly Accent[] = ["indigo", "teal", "sky", "violet", "emerald", "amber"];
const VALID_DENSITIES: readonly Density[] = ["comfortable", "compact"];

const themes: { value: Theme; name: string; subtitle: string; Icon: SolarIconComponent }[] = [
  { value: "system", name: "System", subtitle: "Match OS", Icon: MonitorIcon },
  { value: "dark", name: "Obsidian Dark", subtitle: "Obsidian Chrome", Icon: MoonIcon },
  { value: "light", name: "Liquid Pearl", subtitle: "Liquid Pearl", Icon: SunIcon },
];

export const accentLabels: Record<Accent, string> = {
  indigo: "Cobalt",
  teal: "Aether Cyan",
  sky: "Sky",
  violet: "Violet",
  emerald: "Emerald",
  amber: "Amber",
};

export const capitalize = (value: string) => (value ? value[0].toUpperCase() + value.slice(1) : "");

function isValidTheme(value: unknown): value is Theme {
  return typeof value === "string" && (VALID_THEMES as readonly string[]).includes(value);
}

function isValidAccent(value: unknown): value is Accent {
  return typeof value === "string" && (VALID_ACCENTS as readonly string[]).includes(value);
}

function isValidDensity(value: unknown): value is Density {
  return typeof value === "string" && (VALID_DENSITIES as readonly string[]).includes(value);
}

function sameAppearance(a: Appearance, b: Appearance): boolean {
  return a.theme === b.theme && a.accent === b.accent && a.density === b.density;
}

function defaultBrowserStorage(): Storage | null {
  try {
    return typeof window !== "undefined" ? window.localStorage : null;
  } catch {
    return null;
  }
}

function systemPrefersLight(): boolean {
  try {
    return (
      typeof window !== "undefined" &&
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-color-scheme: light)").matches
    );
  } catch {
    return false;
  }
}

export function normalizeAppearance(raw: unknown): Appearance {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return { ...defaults };
  }
  const record = raw as Record<string, unknown>;
  return {
    theme: isValidTheme(record.theme) ? record.theme : defaults.theme,
    accent: isValidAccent(record.accent) ? record.accent : defaults.accent,
    density: isValidDensity(record.density) ? record.density : defaults.density,
  };
}

export function readCachedAppearance(storage?: Pick<Storage, "getItem"> | null): Appearance {
  const target = storage === undefined ? defaultBrowserStorage() : storage;
  if (!target) return { ...defaults };
  try {
    const raw = target.getItem(APPEARANCE_STORAGE_KEY);
    if (!raw) return { ...defaults };
    return normalizeAppearance(JSON.parse(raw));
  } catch {
    return { ...defaults };
  }
}

export function writeCachedAppearance(
  appearance: Appearance,
  storage?: Pick<Storage, "setItem"> | null,
): void {
  const target = storage === undefined ? defaultBrowserStorage() : storage;
  if (!target) return;
  try {
    target.setItem(APPEARANCE_STORAGE_KEY, JSON.stringify(normalizeAppearance(appearance)));
  } catch {
    // ignore storage quota or privacy-mode errors
  }
}

export function resolveThemeMode(theme: Theme, prefersLight?: boolean): "light" | "dark" {
  if (theme === "dark" || theme === "light") return theme;
  return (prefersLight ?? systemPrefersLight()) ? "light" : "dark";
}

export function applyAppearanceToRoot(
  root: Pick<HTMLElement, "dataset"> & { style?: Partial<Pick<CSSStyleDeclaration, "colorScheme">> },
  appearance: Appearance,
  prefersLight?: boolean,
): void {
  const normalized = normalizeAppearance(appearance);
  const resolved = resolveThemeMode(normalized.theme, prefersLight);
  root.dataset.theme = resolved;
  root.dataset.themePreference = normalized.theme;
  root.dataset.accent = normalized.accent;
  root.dataset.density = normalized.density;
  if (root.style) {
    root.style.colorScheme = resolved;
  }
}

export function hydrateAppearanceBeforeRender(): Appearance {
  const cached = readCachedAppearance();
  if (typeof document !== "undefined" && document.documentElement) {
    applyAppearanceToRoot(document.documentElement, cached);
  }
  return cached;
}

export function useAppearance({ theme, accent, density }: Appearance) {
  const initialized = useRef(false);

  useEffect(() => {
    if (typeof document === "undefined" || !document.documentElement) return;
    const root = document.documentElement;
    const current: Appearance = { theme, accent, density };
    const apply = (prefersLight: boolean, instant: boolean) => {
      if (instant) {
        applyAppearanceToRoot(root, current, prefersLight);
        return;
      }
      root.classList.add("theme-switching");
      applyAppearanceToRoot(root, current, prefersLight);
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
    let cleanup = apply(systemPrefersLight(), isFirst);

    if (theme !== "system" || typeof window === "undefined" || typeof window.matchMedia !== "function") {
      return cleanup;
    }

    const mq = window.matchMedia("(prefers-color-scheme: light)");
    const onChange = (event: MediaQueryListEvent) => {
      cleanup?.();
      cleanup = apply(event.matches, false);
    };
    mq.addEventListener("change", onChange);
    return () => {
      cleanup?.();
      mq.removeEventListener("change", onChange);
    };
  }, [theme, accent, density]);
}

// The main window owns the cache. Its optimistic selection can be newer than
// a native save acknowledgement received by an overlay.
export function overlayAppearance(raw: unknown, storage: Pick<Storage, "getItem"> | null = defaultBrowserStorage()): Appearance {
  try {
    const cached = storage?.getItem(APPEARANCE_STORAGE_KEY);
    if (cached) return normalizeAppearance(JSON.parse(cached));
  } catch {
    // A window without shared storage can still use native events.
  }
  return normalizeAppearance(raw);
}

export function useSyncedAppearance(): Appearance {
  const [appearance, setAppearance] = useState<Appearance>(() => readCachedAppearance());

  useAppearance(appearance);

  useEffect(() => {
    let disposed = false;
    let receivedLiveUpdate = false;

    const applyIncoming = (raw: unknown, isLive: boolean) => {
      if (disposed) return;
      const normalized = overlayAppearance(raw);
      if (isLive) {
        receivedLiveUpdate = true;
      } else if (receivedLiveUpdate) {
        return;
      }
      setAppearance((prev) => (sameAppearance(prev, normalized) ? prev : normalized));
    };

    const unlistenPromise = api.onAppearanceChanged((next) => {
      applyIncoming(next, true);
    });
    void unlistenPromise.catch(() => {});

    void api.getAppearance().then(
      (current) => applyIncoming(current, false),
      () => {},
    );

    const onStorage = (event: StorageEvent) => {
      if (event.key !== APPEARANCE_STORAGE_KEY) return;
      applyIncoming(readCachedAppearance(), true);
    };
    if (typeof window !== "undefined") {
      window.addEventListener("storage", onStorage);
    }

    return () => {
      disposed = true;
      void unlistenPromise.then((unlisten) => unlisten(), () => {});
      if (typeof window !== "undefined") {
        window.removeEventListener("storage", onStorage);
      }
    };
  }, []);

  return appearance;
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
          {VALID_ACCENTS.map((accent) => {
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
