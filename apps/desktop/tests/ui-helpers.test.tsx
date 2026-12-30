import { pasteProblem, queuePasteNotice } from "../src/paste-queue";
import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, useRef } from "react";
import type { Root } from "react-dom/client";
import { chipsForWidth } from "../src/chip-room";
import { platformName } from "../src/clips";
import { createCoalescer } from "../src/coalesce";
import { useDialog } from "../src/dialog";
import { describeError, isFailureTitle } from "../src/errors";
import { isRunnableName, opensAsProgram } from "../src/file-safety";
import { resolveActiveId } from "../src/history";
import { useOtpMasking, type OtpMasking } from "../src/otp-mask";
import { describeOtherDevices } from "../src/presence";
import { clampPreview } from "../src/preview-text";
import { formatShortcut, isHeldAction, isPrimaryModifier, pressButtonsOnce } from "../src/shortcuts";
import { DEFAULT_OTP_CONFIG } from "../src/smart";
import { extensionLetters, languageName } from "../src/KindBadge";
import { resolveDeviceTintColor } from "../src/ShelfPopover";
import { moveClips } from "../src/space-moves";
import { ToastHost, trimToasts, useToasts, type Notify, type Toast } from "../src/toasts";
import type { PasteItemDto, PeerDto } from "../src/types";
import { rowOffsets, visibleRange, type VirtualEntry } from "../src/useVirtualRows";

describe("shortcuts", () => {
  test("a binding is written the way each system writes it", () => {
    expect(formatShortcut("Alt+Shift+V", "mac")).toBe("⌥⇧V");
    expect(formatShortcut("Command+Shift+V", "mac")).toBe("⇧⌘V");
    expect(formatShortcut("Shift+Ctrl+V", "windows")).toBe("Ctrl+Shift+V");
    expect(formatShortcut("Super+Shift+V", "linux")).toBe("Super+Shift+V");
    expect(formatShortcut("Mod+K", "mac")).toBe("⌘K");
    expect(formatShortcut("Mod+K", "windows")).toBe("Ctrl+K");
    expect(formatShortcut(null, "windows")).toBe("");
  });

  test("macOS keeps Ctrl+K for editing text and uses Command for the app", () => {
    expect(isPrimaryModifier({ ctrlKey: true, metaKey: false }, "mac")).toBe(false);
    expect(isPrimaryModifier({ ctrlKey: false, metaKey: true }, "mac")).toBe(true);
    expect(isPrimaryModifier({ ctrlKey: true, metaKey: false }, "windows")).toBe(true);
  });

  test("holding a key repeats moving and typing, never pasting, copying or deleting", () => {
    const held = (key: string, editing: boolean, more = {}) =>
      isHeldAction({ key, repeat: true, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, ...more }, editing);
    for (const key of ["ArrowDown", "ArrowUp", "PageDown", "Tab", "a"]) expect(held(key, false)).toBe(false);
    for (const key of ["Backspace", "Delete", " ", "x"]) expect(held(key, true)).toBe(false);
    expect(held("Backspace", true, { ctrlKey: true })).toBe(false);
    for (const key of ["Enter", "Delete", "Backspace"]) expect(held(key, false)).toBe(true);
    expect(held("Enter", true)).toBe(true);
    expect(held("1", true, { ctrlKey: true })).toBe(true);
    expect(held("Backspace", false, { metaKey: true })).toBe(true);
    expect(held("V", true, { ctrlKey: true, altKey: true, shiftKey: true })).toBe(true);
    expect(held("V", true, { altKey: true, shiftKey: true })).toBe(true);
    expect(held("i", true, { ctrlKey: true, shiftKey: true })).toBe(true);
    // AltGr and Option write characters in a text box.
    expect(held("@", true, { ctrlKey: true, altKey: true, getModifierState: (name: string) => name === "AltGraph" })).toBe(false);
    expect(held("é", true, { altKey: true })).toBe(false);
    expect(held("ArrowLeft", true, { ctrlKey: true, shiftKey: true })).toBe(false);
    expect(isHeldAction({ key: "Enter", repeat: false, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false }, false)).toBe(false);
  });
});

test("a steady stream of events cannot postpone a refresh for ever", async () => {
  let runs = 0;
  let events = 0;
  const refresh = createCoalescer(() => { runs += 1; }, { waitMs: 40, maxWaitMs: 100 });
  const stream = setInterval(() => { events += 1; refresh.schedule(); }, 10);
  // Events keep arriving until it has run twice, so a call that waits for quiet never gets there.
  const giveUp = Date.now() + 15_000;
  while (runs < 2 && Date.now() < giveUp) await Bun.sleep(20);
  clearInterval(stream);
  refresh.cancel();
  expect(runs).toBeGreaterThanOrEqual(2);
  expect(events).toBeGreaterThan(runs);
}, 20_000);

describe("long lists", () => {
  const entries: VirtualEntry[] = Array.from({ length: 5000 }, (_, index) => ({ key: `k${index}`, kind: index % 100 ? "row" : "header" }));
  const offsets = rowOffsets(entries, { header: 28, row: 48 });

  test("only the rows near the viewport are drawn, however long the list is", () => {
    const [start, end] = visibleRange(offsets, 100_000, 600, 480);
    expect(end - start).toBeLessThan(40);
    expect(offsets[start]).toBeLessThanOrEqual(100_000 - 480);
    expect(offsets[end]).toBeGreaterThanOrEqual(100_000 + 600 + 480);
  });

  test("the last row is reached at the end and an empty list draws nothing", () => {
    expect(visibleRange(offsets, 10_000_000, 600)[1]).toBe(entries.length);
    expect(visibleRange(rowOffsets([], { header: 28, row: 48 }), 0, 600)).toEqual([0, 0]);
  });

  test("filters keep their number between width steps", () => {
    expect(chipsForWidth(760)).toBe(chipsForWidth(800));
    expect(chipsForWidth(1400)).toBeGreaterThan(chipsForWidth(760));
  });
});

test("when the selected clip goes, its neighbour is selected instead of the newest clip", () => {
  const pick = (activeId: string | null, ids: string[], previousIds: string[]) => resolveActiveId({ activeId, ids, previousIds });
  expect(pick("b", ["new", "a", "b", "c"], ["a", "b", "c"])).toBe("b");
  expect(pick("b", ["new", "a", "c"], ["a", "b", "c"])).toBe("c");
  expect(pick("c", ["new", "a", "b"], ["a", "b", "c"])).toBe("b");
  expect(pick("b", ["x", "y"], [])).toBe("x");
  expect(pick("b", [], ["a", "b"])).toBeNull();
  // An expired code is never picked in place of another clip.
  const beside = (activeId: string | null, ids: string[]) =>
    resolveActiveId({ activeId, ids, previousIds: ["a", "b", "old-code", "c"], expiredIds: new Set(["old-code"]) });
  expect(beside(null, ["old-code", "c"])).toBe("c");
  expect(beside("b", ["a", "old-code", "c"])).toBe("c");
  expect(beside("old-code", ["old-code", "c"])).toBe("old-code");
  expect(beside(null, ["old-code"])).toBeNull();
});

test("other devices never include this one", () => {
  const peer = (device_id: string, connected: boolean, is_self = false) => ({ device_id, device_name: device_id, connected, is_self }) as PeerDto;
  expect(describeOtherDevices([peer("This PC", true, true)]).label).toBe("Only this device");
  expect(describeOtherDevices([peer("This PC", true, true), peer("Phone", false)]).label).toBe("Phone offline");
  expect(describeOtherDevices([peer("This PC", true, true), peer("Phone", true), peer("Mac", false)]).label).toBe("1 of 2 other devices online");
});

test("programs and scripts are recognised, documents and folders of files are not", () => {
  for (const name of ["setup.exe", "RUN.BAT", "invoice.pdf.lnk", "tool.command", "install.sh", "macro.docm", "a.exe. "]) {
    expect(isRunnableName(name)).toBe(true);
  }
  for (const name of ["photo.jpg", "report.pdf", "notes.txt", "README"]) expect(isRunnableName(name)).toBe(false);
  const file = (paths: string[], name: string | null = null) => ({
    file_name: name, file_entries: paths.map(relative_path => ({ relative_path })),
  }) as unknown as PasteItemDto;
  expect(opensAsProgram(file(["setup.exe"]))).toBe(true);
  expect(opensAsProgram(file(["Photos/one.jpg", "Photos/two.jpg"]))).toBe(false);
});

test("a very long clip is cut for the screen and says so", () => {
  expect(clampPreview("short")).toEqual({ text: "short", note: null });
  const cut = clampPreview("x".repeat(250), 100);
  expect(cut.text).toHaveLength(100);
  expect(cut.note).toContain("Copy still copies everything");
});

test("known failures say what to do and keep the original text", () => {
  expect(describeError("Error: Invalid PIN")).toEqual({
    message: "That PIN didn't work. Check the code on the other device and try again.", raw: "Error: Invalid PIN",
  });
  expect(describeError(new Error("something odd")).message).toBe("something odd");
  const timeout = describeError("pairing via Direct(192.0.2.1:1234) timed out");
  expect(timeout.message).toContain("Local Network");
  expect(timeout.message).not.toContain("192.0.2.1");
  expect(describeError("download timed out").message).not.toContain("Pairing");
  expect(describeError(undefined).message).toBe("Something went wrong. Try again.");
  expect(isFailureTitle("Couldn't copy")).toBe(true);
  expect(isFailureTitle("Copied")).toBe(false);
});

test("a passing message makes room before an unread error does", () => {
  const toast = (id: number, tone: Toast["tone"]) => ({ id, title: `${id}`, tone });
  expect(trimToasts([toast(1, "error"), toast(2, "em"), toast(3, "em"), toast(4, "em")]).map(item => item.id)).toEqual([1, 3, 4]);
});

describe("in a window", () => {
  let win: Window;
  let root: Root;
  let ipc: Record<string, (args: Record<string, unknown>) => unknown>;
  const original = new Map<string, PropertyDescriptor | undefined>();

  beforeEach(async () => {
    win = new Window({ url: "https://unisync.test/" });
    const globals = {
      window: win, document: win.document, localStorage: win.localStorage, HTMLElement: win.HTMLElement,
      isTauri: true, IS_REACT_ACT_ENVIRONMENT: true,
    };
    for (const [name, value] of Object.entries(globals)) {
      original.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
      Object.defineProperty(globalThis, name, { value, configurable: true });
    }
    ipc = {};
    mockWindows("main");
    mockIPC((cmd, args) => ipc[cmd]?.(args as Record<string, unknown>), { shouldMockEvents: true });
    const { createRoot } = await import("react-dom/client");
    root = createRoot(document.body.appendChild(document.createElement("div")));
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    clearMocks();
    await win.happyDOM.close();
    for (const [key, descriptor] of original) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    }
  });

  const press = (key: string, init = {}) => act(async () => {
    (document.activeElement ?? document.body).dispatchEvent(
      new win.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init }) as unknown as Event,
    );
  });

  test("errors stay until closed and can hand over the original text", async () => {
    let notify!: Notify;
    const copied: unknown[] = [];
    ipc.copy_value = args => { copied.push(args); };
    ipc.copy_text = ipc.copy_value;
    function Harness() {
      const toasts = useToasts(() => false);
      notify = toasts.notify;
      return <ToastHost toasts={toasts.toasts} onDismiss={toasts.dismiss} />;
    }
    await act(async () => root.render(<Harness />));
    await act(async () => { notify("Copied"); notify("Couldn't send", "connection refused (os error 10061)"); });
    await act(async () => { await Bun.sleep(3600); });
    expect(document.body.textContent).not.toContain("Copied");
    const alert = document.querySelector('[role="alert"]')!;
    expect(alert.textContent).toContain("can't be reached");
    expect(alert.textContent).toContain("Copy details");
    await act(async () => { alert.querySelector<HTMLButtonElement>('[aria-label="Dismiss"]')!.click(); });
    expect(document.querySelector('[role="alert"]')).toBeNull();
  });

  test("no message is kept or shown while content is hidden", async () => {
    let hidden = false;
    let api!: ReturnType<typeof useToasts>;
    function Harness() {
      api = useToasts(() => hidden);
      return <ToastHost toasts={api.toasts} onDismiss={api.dismiss} />;
    }
    await act(async () => root.render(<Harness />));
    await act(async () => api.notify("Saved to Downloads", "/home/sample/private.pdf"));
    expect(document.body.textContent).toContain("private.pdf");
    hidden = true;
    await act(async () => { api.clear(); api.notify("Copied from Laptop", "secret"); });
    expect(document.body.textContent).toBe("");
    hidden = false;
    await act(async () => root.render(<Harness />));
    expect(document.body.textContent).toBe("");
  });

  test("codes are hidden until the setting is known, and a shown code belongs to one clip", async () => {
    let answer!: (config: typeof DEFAULT_OTP_CONFIG) => void;
    ipc.get_otp_config = () => new Promise(resolve => { answer = resolve; });
    let masking!: OtpMasking;
    function Harness() { masking = useOtpMasking(); return null; }
    await act(async () => root.render(<Harness />));
    expect(masking.isMasked("a")).toBe(true);
    await act(async () => { answer({ ...DEFAULT_OTP_CONFIG, mask_by_default: true }); });
    await act(async () => masking.toggle("a"));
    expect(masking.isMasked("a")).toBe(false);
    expect(masking.isMasked("b")).toBe(true);
  });

  test("turning masking on hides a code that was shown before", async () => {
    ipc.get_otp_config = () => ({ ...DEFAULT_OTP_CONFIG, mask_by_default: false });
    let masking!: OtpMasking;
    function Harness() { masking = useOtpMasking(); return null; }
    await act(async () => root.render(<Harness />));
    await act(async () => { await Bun.sleep(5); });
    expect(masking.isMasked("a")).toBe(false);
    await act(async () => masking.toggle("a"));
    await act(async () => masking.toggle("a"));
    expect(masking.isMasked("a")).toBe(false);
    await act(async () => { await emit("otp-config-changed", { ...DEFAULT_OTP_CONFIG, mask_by_default: true }); });
    expect(masking.isMasked("a")).toBe(true);
  });

  test("holding Enter on a button presses it once", () => {
    const stop = pressButtonsOnce(window);
    const button = document.body.appendChild(document.createElement("button"));
    const seen: boolean[] = [];
    button.addEventListener("keydown", event => { seen.push(event.repeat); });
    const enter = (repeat: boolean) => {
      const event = new (window as unknown as { KeyboardEvent: typeof KeyboardEvent }).KeyboardEvent("keydown", { key: "Enter", repeat, bubbles: true, cancelable: true });
      button.dispatchEvent(event);
      return event.defaultPrevented;
    };
    expect(enter(false)).toBe(false);
    expect(enter(true)).toBe(true);
    expect(seen).toEqual([false]);
    stop();
    button.remove();
  });

  test("Escape closes only the dialog on top, and focus returns to what opened it", async () => {
    const closed: string[] = [];
    function Dialog({ name, children }: { name: string; children?: React.ReactNode }) {
      const ref = useRef<HTMLDivElement>(null);
      useDialog(ref, { onClose: () => closed.push(name) });
      return <div ref={ref} role="dialog"><button data-autofocus id={name}>{name}</button>{children}</div>;
    }
    const opener = document.body.appendChild(document.createElement("button"));
    opener.focus();
    await act(async () => root.render(<Dialog name="outer" />));
    expect(document.activeElement?.id).toBe("outer");
    await act(async () => root.render(<Dialog name="outer"><Dialog name="inner" /></Dialog>));
    await press("Escape");
    expect(closed).toEqual(["inner"]);
    await act(async () => root.render(<Dialog name="outer" />));
    await press("Escape");
    expect(closed).toEqual(["inner", "outer"]);
    await act(async () => root.render(null));
    expect(document.activeElement).toBe(opener);
  });

  test("a batch move reports only what moved", async () => {
    ipc.set_clip_space = args => {
      if (JSON.stringify(args).includes("bad")) throw new Error("Database is locked");
      return null;
    };
    const result = await moveClips([{ id: "one" }, { id: "bad" }, { id: "two" }] as PasteItemDto[], "work");
    expect(result.moved.map(item => item.id)).toEqual(["one", "two"]);
    expect(String(result.error)).toContain("locked");
  });
});

test("a refused paste says whether the clip reached the clipboard", () => {
  expect(pasteProblem("Copied to the clipboard. Use your system paste shortcut.")).toEqual({
    title: "Copied, paste it yourself", detail: "Use your system paste shortcut.", copied: true,
  });
  expect(pasteProblem("This clip is gone.")).toMatchObject({ title: "Couldn't paste", copied: false });
  expect(queuePasteNotice({ outcome: "empty", message: null })).toBeNull();
  expect(queuePasteNotice({ outcome: "missing", message: "This clip is gone." })?.title).toBe("Couldn't paste");
  // Versions before this reply existed send neither field.
  expect(queuePasteNotice({})).toBeNull();
});

test("badges and names read the way people write them", () => {
  expect(["windows", "macos", "ios", "android", "Haiku"].map(platformName)).toEqual(["Windows", "macOS", "iOS", "Android", "Haiku"]);
  expect([languageName("typescript"), languageName("sql"), languageName("zig"), languageName(null)]).toEqual(["TypeScript", "SQL", "Zig", "Code"]);
  expect(["Budget.xlsx", "photo.JPEG", "notes.md", "archive.numbers", "README", null].map(extensionLetters))
    .toEqual(["XLS", "JPG", "MD", null, null, null]);
});

test("a device color follows the theme by itself", () => {
  expect(resolveDeviceTintColor(3)).toBe("var(--us-device-tint-slot3)");
});
