export type DesktopOs = "mac" | "windows" | "linux";

export function detectOs(): DesktopOs {
  if (typeof navigator === "undefined") return "windows";
  const agent = `${navigator.platform ?? ""} ${navigator.userAgent ?? ""}`;
  if (/Mac/i.test(agent)) return "mac";
  return /Linux/i.test(agent) && !/Android/i.test(agent) ? "linux" : "windows";
}

const MODIFIERS: Record<string, { rank: number; mac: string; windows: string; linux: string }> = {
  control: { rank: 0, mac: "⌃", windows: "Ctrl", linux: "Ctrl" },
  alt: { rank: 1, mac: "⌥", windows: "Alt", linux: "Alt" },
  shift: { rank: 2, mac: "⇧", windows: "Shift", linux: "Shift" },
  super: { rank: 3, mac: "⌘", windows: "Win", linux: "Super" },
};
const MODIFIER_NAMES: Record<string, string> = {
  ctrl: "control", control: "control", alt: "alt", option: "alt", opt: "alt", shift: "shift",
  super: "super", meta: "super", cmd: "super", command: "super", win: "super",
};

/** Writes a stored binding such as `Ctrl+Shift+V` the way the current system shows shortcuts. */
export function formatShortcut(binding: string | null | undefined, os: DesktopOs = detectOs()): string {
  if (!binding?.trim()) return "";
  const modifiers: { rank: number; label: string }[] = [];
  let key = "";
  // A binding whose key is "+" ends in "++".
  for (const part of binding.trim().replace(/\+\+$/, "+Plus").split("+").map(value => value.trim())) {
    const lower = part.toLowerCase();
    const name = /^(cmdorctrl|commandorcontrol|mod)$/.test(lower) ? (os === "mac" ? "super" : "control") : MODIFIER_NAMES[lower];
    if (name) {
      modifiers.push({ rank: MODIFIERS[name].rank, label: MODIFIERS[name][os] });
    } else if (part) {
      key = lower === "plus" ? "+" : part.replace(/^(Key|Digit)(?=.$)/, "");
      if (key.length === 1) key = key.toUpperCase();
    }
  }
  // Windows and Linux put the system key first and otherwise read Ctrl, Alt, Shift.
  modifiers.sort((a, b) => os === "mac" ? a.rank - b.rank : (a.rank + 1) % 4 - (b.rank + 1) % 4);
  return [...modifiers.map(modifier => modifier.label), ...(key ? [key] : [])].join(os === "mac" ? "" : "+");
}

type ModifierState = Pick<KeyboardEvent, "metaKey" | "ctrlKey">;

/** Command on macOS and Ctrl elsewhere, so Ctrl+K, F and D keep editing text on a Mac. */
export function isPrimaryModifier(event: ModifierState, os: DesktopOs = detectOs()): boolean {
  return os === "mac" ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
}

/** True while an input method is choosing characters, when Enter and arrows belong to it. */
export function isComposing(event: Pick<KeyboardEvent, "isComposing" | "keyCode">): boolean {
  return event.isComposing || event.keyCode === 229;
}

export function isTextField(target: EventTarget | null): boolean {
  return target instanceof HTMLElement &&
    Boolean(target.isContentEditable || target.closest("input:not([type=checkbox]):not([type=radio]), textarea, select, [contenteditable]"));
}

/** True when the focused element handles Enter, Space or Delete itself. */
export function isFocusedControl(target: EventTarget | null): boolean {
  return target instanceof HTMLElement &&
    Boolean(target.closest('button, a[href], summary, input, select, textarea, [role="button"], [role="tab"], [role="menuitem"], [role="switch"]'));
}
