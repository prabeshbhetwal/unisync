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

const KEY_LABELS: Record<string, string> = {
  plus: "+", backquote: "`", minus: "-", equal: "=", bracketleft: "[", bracketright: "]", backslash: "\\", semicolon: ";",
  quote: "'", comma: ",", period: ".", slash: "/", arrowup: "↑", arrowdown: "↓", arrowleft: "←", arrowright: "→",
  pageup: "Page Up", pagedown: "Page Down",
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
      key = KEY_LABELS[lower] ?? part.replace(/^(Key|Digit)(?=.$)/, "");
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

/** Shortcuts a text box repeats by itself: deleting, pasting, undoing and the like. */
const TEXT_REPEATS = ["backspace", "delete", "a", "c", "v", "x", "y", "z"];

/**
 * True when a key held down would run an action again. Moving, typing and editing text may repeat.
 * Pasting, copying, deleting and switching happen once for each press.
 */
export function isHeldAction(
  event: Pick<KeyboardEvent, "repeat" | "key" | "ctrlKey" | "metaKey" | "altKey" | "shiftKey"> & Partial<Pick<KeyboardEvent, "getModifierState">>,
  editing: boolean,
): boolean {
  if (!event.repeat || /^(Arrow|Page|Home|End|Tab)/.test(event.key)) return false;
  const key = event.key.toLowerCase();
  if (key === "enter") return true;
  // AltGr writes characters such as @, and Windows reports it as Ctrl+Alt.
  if (editing && key.length === 1 && key !== "v" && event.getModifierState?.("AltGraph")) return false;
  if (event.ctrlKey || event.metaKey) {
    return !editing || event.altKey || (event.shiftKey && key === "v") || !TEXT_REPEATS.includes(key);
  }
  // In a text box Alt writes accents and symbols, which may repeat.
  if (event.altKey) return !editing || (event.shiftKey && key === "v");
  return !editing && ["backspace", "delete", " "].includes(key);
}

/** Holding Enter on a button presses it once, not again and again. Returns a function that stops this. */
export function pressButtonsOnce(target: Window): () => void {
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== "Enter" || !event.repeat || !isFocusedControl(event.target) || isTextField(event.target)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
  };
  target.addEventListener("keydown", onKeyDown, true);
  return () => target.removeEventListener("keydown", onKeyDown, true);
}

/** Everyday shortcuts that a system-wide binding would take away from every other app. */
const EVERYDAY_KEYS = "ACFNOPQRSTVWXYZ";
const MODIFIER_KEYS = ["Control", "Shift", "Alt", "Meta", "AltGraph", "OS"];

export type RecordedShortcut = { binding: string } | { problem: string } | null;

/**
 * Turns a key press into a system-wide binding, or says why it can't be one.
 * Returns null while only modifiers are held.
 */
export function recordShortcut(
  event: Pick<KeyboardEvent, "key" | "code" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey">,
  os: DesktopOs = detectOs(),
): RecordedShortcut {
  if (MODIFIER_KEYS.includes(event.key)) return null;
  // The physical key: Option turns "S" into "ß" on macOS, and Shift turns "1" into "!".
  const key = (event.code || event.key.toUpperCase()).replace(/^(Key|Digit)(?=.$)/, "");
  const command = os === "mac" ? "⌘" : os === "windows" ? "Win" : "Super";
  if (!event.ctrlKey && !event.altKey && !event.metaKey) {
    return { problem: `Hold ${os === "mac" ? "⌘, ⌥ or ⌃" : `Ctrl, Alt or ${command}`} as well, so typing isn't interrupted.` };
  }
  const binding = [
    event.metaKey && (os === "mac" ? "Command" : "Super"),
    event.ctrlKey && (os === "mac" ? "Control" : "Ctrl"),
    event.altKey && "Alt",
    event.shiftKey && "Shift",
    key,
  ].filter(Boolean).join("+");
  if (!/^([A-Z0-9]|F\d{1,2}|Space|Tab|Enter|Backspace|Delete|Insert|Home|End|Page(Up|Down)|Arrow(Up|Down|Left|Right)|Backquote|Minus|Equal|Bracket(Left|Right)|Backslash|Semicolon|Quote|Comma|Period|Slash|Pause)$/.test(key)) {
    return { problem: "That key can't be used. Try a letter, a number or a function key." };
  }
  const everyday = !event.altKey && !event.shiftKey && EVERYDAY_KEYS.includes(key) && isPrimaryModifier(event, os);
  const closes = key === "F4" && event.altKey && !event.ctrlKey && !event.shiftKey && !event.metaKey;
  const quits = key === "Q" && !event.altKey && !event.shiftKey;
  if (everyday || closes || quits) {
    return { problem: `${formatShortcut(binding, os)} is used by other apps. Add another key, such as Shift.` };
  }
  return { binding };
}
