import { api } from "../src/api";
import { afterEach, beforeEach, expect, test } from "bun:test";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, useState } from "react";
import type { Root } from "react-dom/client";
import { OnboardingFlow } from "../src/Onboarding";
import { ConfirmModal, SettingsModal, type SettingsModalProps } from "../src/SettingsModal";
import { recordShortcut } from "../src/shortcuts";
import type { FileTransferDto, HotkeyPrefsDto, PeerDto, SpaceRoutingRuleDto } from "../src/types";

const HOTKEYS: HotkeyPrefsDto = {
  preset: "standard",
  copied_stack: "Alt+Shift+V",
  quick_shelf: "Ctrl+Shift+V",
  paste_next: "Ctrl+Alt+Shift+V",
  main_window: "Alt+Shift+U",
  bare_digits_fast_paste: false,
  experimental_auto_pop: false,
};
const RULE: SpaceRoutingRuleDto = {
  rule_id: "rule-1", match_kind: "domain", pattern: "linear.app", target_space: "work", priority: 10, enabled: false,
};
const peer = (id: string, name: string) => ({
  device_id: id, device_name: name, platform: "windows", connected: true, is_self: false, endpoints: [], color_slot: 1,
}) as unknown as PeerDto;

let win: Window;
let root: Root;
let calls: { command: string; args: Record<string, unknown> }[];
let answers: Record<string, unknown>;
let notes: string[];
const originals = new Map<string, PropertyDescriptor | undefined>();

beforeEach(async () => {
  win = new Window({ url: "https://unisync.test/" });
  const globals = {
    window: win, document: win.document, localStorage: win.localStorage, navigator: win.navigator,
    HTMLElement: win.HTMLElement, HTMLInputElement: win.HTMLInputElement,
    requestAnimationFrame: win.requestAnimationFrame.bind(win), isTauri: true, IS_REACT_ACT_ENVIRONMENT: true,
  };
  for (const [name, value] of Object.entries(globals)) {
    originals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
  }
  calls = [];
  answers = {};
  notes = [];
  mockWindows("main");
  mockIPC((command, args) => {
    calls.push({ command, args: args as Record<string, unknown> });
    const answer = answers[command];
    if (answer instanceof Error) throw answer.message;
    if (command === "set_hotkey_prefs") return (args as { prefs: HotkeyPrefsDto }).prefs;
    return answer ?? null;
  }, { shouldMockEvents: true });
  const { createRoot } = await import("react-dom/client");
  const container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  clearMocks();
  win.close();
  for (const [name, descriptor] of originals) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else Reflect.deleteProperty(globalThis, name);
  }
  originals.clear();
});

function Settings(props: Partial<SettingsModalProps> & { onHotkeys?: (next: HotkeyPrefsDto) => void }) {
  const [hotkeys, setHotkeys] = useState(HOTKEYS);
  return <SettingsModal {...{
    open: true,
    appearance: { theme: "dark", density: "comfortable", accent: "indigo" },
    onClose: () => notes.push("closed settings"),
    status: { platform: "windows", peers: [peer("a", "Studio"), peer("b", "Pixel 9")], excluded_apps: ["1Password"], circle_id: "" },
    spacesState: { enabled: true, device_roles: {}, routing_rules: [RULE] },
    hotkeyPrefs: hotkeys,
    onHotkeyPrefsChange: setHotkeys,
    onSpacesStateChange: () => {},
    transfers: [],
    plugins: [],
    run: async (task: () => Promise<unknown>) => {
      try { await task(); return true; } catch (error) { notes.push(`failed: ${error}`); return false; }
    },
    notify: (title: string, detail?: string) => notes.push([title, detail].filter(Boolean).join(" | ")),
    ...props,
  } as unknown as SettingsModalProps} />;
}

const mount = (props: Parameters<typeof Settings>[0]) => act(async () => root.render(<Settings {...props} />));
const button = (label: string) => [...document.querySelectorAll<HTMLButtonElement>("button")]
  .find(b => b.getAttribute("aria-label") === label || b.textContent?.trim() === label)!;
const click = (label: string) => act(async () => button(label).click());
const field = (label: string) => document.querySelector<HTMLInputElement>(`[aria-label="${label}"]`)!;
const type = (label: string, value: string) => act(async () => {
  const input = field(label);
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")!.set!.call(input, value);
  input.dispatchEvent(new win.Event("input", { bubbles: true }) as unknown as Event);
});
const press = (init: Record<string, unknown>) => act(async () => {
  (document.activeElement ?? document.body).dispatchEvent(
    new win.KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }) as unknown as Event,
  );
});

test("opening or navigating to Transfers refreshes the list", async () => {
  let refreshes = 0;
  const onRefreshTransfers = async () => { refreshes++; };
  await mount({ onRefreshTransfers });
  expect(refreshes).toBe(0);
  await click("Devices and transfers");
  expect(refreshes).toBe(1);
  await mount({ open: false, onRefreshTransfers });
  await mount({ initialTab: "transfers", onRefreshTransfers });
  expect(refreshes).toBe(2);
});

test("an interrupted incoming file can be cancelled without clearing its resume data by accident", async () => {
  const incoming: FileTransferDto = {
    transfer_id: "interrupted", direction: "incoming", status: "failed", peer_device_name: "Phone",
    total_files: 1, total_bytes: 1200, transferred_bytes: 120, saved_paths: [], save_dir: "D:/Downloads",
    peer_device_id: "a", entries: [], completed_files: 0, bytes_per_sec: 0, eta_secs: null,
    current_file: null, note: null, error: "Offline", created_at_ms: 10, updated_at_ms: 20,
  };
  await mount({ initialTab: "transfers", transfers: [incoming] });
  expect(document.body.textContent).not.toContain("Clear finished");
  await click("Cancel");
  expect(calls.some(c => c.command === "cancel_transfer" && c.args.transferId === "interrupted")).toBe(true);
});

test("a backup needs a long passphrase typed the same way twice", async () => {
  await mount({ initialTab: "updates" });
  await click("Save a backup…");
  await type("Backup passphrase", "short");
  await type("Repeat backup passphrase", "short");
  expect(button("Save backup…").disabled).toBe(true);
  await type("Backup passphrase", "correct horse battery");
  await type("Repeat backup passphrase", "correct horse batery");
  expect(document.body.textContent).toContain("don't match");
  expect(button("Save backup…").disabled).toBe(true);
  await type("Repeat backup passphrase", "correct horse battery");
  expect(button("Save backup…").disabled).toBe(false);
  expect(document.body.textContent).toContain("can't recover this passphrase");
});

test("a backup that fails to save keeps what was typed", async () => {
  answers["plugin:dialog|save"] = "D:/backup.unisync";
  answers.export_backup = new Error("no space left on device");
  await mount({ initialTab: "updates" });
  await click("Save a backup…");
  await type("Backup passphrase", "correct horse battery");
  await type("Repeat backup passphrase", "correct horse battery");
  await click("Save backup…");
  expect(calls.some(c => c.command === "export_backup")).toBe(true);
  expect(field("Backup passphrase").value).toBe("correct horse battery");
  answers.export_backup = [{ itemId: "x", fileName: "film.mov", reason: "too_large" }];
  await click("Save backup…");
  expect(field("Backup passphrase")).toBeNull();
});

test("Escape or a click outside a confirmation leaves Settings open", async () => {
  await mount({ initialTab: "transfers" });
  const remove = button("Remove Studio");
  remove.focus();
  await click("Remove Studio");
  expect(document.activeElement?.textContent).toBe("Cancel");
  await press({ key: "Escape" });
  expect(document.querySelector('[role="alertdialog"]')).toBeNull();
  expect(document.activeElement).toBe(remove);
  await click("Remove Studio");
  await act(async () => document.querySelector<HTMLElement>('[role="alertdialog"]')!.click());
  expect(document.querySelector('[role="alertdialog"]')).toBeNull();
  expect(notes).toEqual([]);
  await press({ key: "Escape" });
  expect(notes).toEqual(["closed settings"]);
});

test("a confirmation keeps Tab inside itself", async () => {
  await act(async () => root.render(
    <><button type="button">Behind</button><ConfirmModal title="Remove?" description="…" action="Remove" confirm={() => {}} cancel={() => {}} /></>,
  ));
  button("Remove").focus();
  await press({ key: "Tab" });
  expect(document.activeElement).toBe(button("Cancel"));
  await press({ key: "Tab", shiftKey: true });
  expect(document.activeElement).toBe(button("Remove"));
});

test("only the devices that failed stay selected for another try", async () => {
  answers["plugin:dialog|open"] = ["C:/notes.txt"];
  answers.send_files = [{ peer_device_id: "a", error: null }, { peer_device_id: "b", error: "connection refused" }];
  await mount({ initialTab: "transfers" });
  if (button("Studio").getAttribute("aria-pressed") !== "true") await click("Studio");
  if (button("Pixel 9").getAttribute("aria-pressed") !== "true") await click("Pixel 9");
  await click("Add files…");
  await click("Send (1)");
  expect(notes.at(-1)).toContain("Couldn't send to Pixel 9");
  expect(notes.at(-1)).toContain("Offered to Studio");
  expect(button("Studio").getAttribute("aria-pressed")).toBe("false");
  await click("Send (1)");
  const sends = calls.filter(c => c.command === "send_files");
  expect(sends[0].args.peerIds).toEqual(expect.arrayContaining(["a", "b"]));
  expect(sends[1].args.peerIds).toEqual(["b"]);
});

test("a shortcut can be removed, and Escape while recording changes nothing", async () => {
  await mount({ initialTab: "hotkeys" });
  await click("Open the main window: Alt+Shift+U");
  await press({ key: "Escape", code: "Escape" });
  expect(notes).toEqual([]);
  expect(calls.some(c => c.command === "set_hotkey_prefs")).toBe(false);
  await click("Open the main window: Alt+Shift+U");
  await press({ key: "c", code: "KeyC", ctrlKey: true });
  expect(document.querySelector('[role="alert"]')?.textContent).toContain("used by other apps");
  expect(calls.some(c => c.command === "set_hotkey_prefs")).toBe(false);
  await press({ key: "Backspace", code: "Backspace" });
  expect((calls.find(c => c.command === "set_hotkey_prefs")!.args.prefs as HotkeyPrefsDto).main_window).toBe("");
  expect(button("Open the main window: not set")).toBeDefined();
});

test("recorded shortcuts use the physical key and need a real modifier", () => {
  const event = (key: string, code: string, held: string[] = []) => ({
    key, code, ctrlKey: held.includes("ctrl"), altKey: held.includes("alt"), shiftKey: held.includes("shift"), metaKey: held.includes("meta"),
  });
  expect(recordShortcut(event("Shift", "ShiftLeft", ["shift"]), "windows")).toBeNull();
  expect(recordShortcut(event("A", "KeyA", ["shift"]), "windows")).toHaveProperty("problem");
  expect(recordShortcut(event("ß", "KeyS", ["alt"]), "mac")).toEqual({ binding: "Alt+S" });
  expect(recordShortcut(event("!", "Digit1", ["ctrl", "shift"]), "windows")).toEqual({ binding: "Ctrl+Shift+1" });
  expect(recordShortcut(event("c", "KeyC", ["meta"]), "mac")).toHaveProperty("problem");
  expect(recordShortcut(event("q", "KeyQ", ["ctrl"]), "mac")).toHaveProperty("problem");
  expect(recordShortcut(event("F4", "F4", ["alt"]), "windows")).toHaveProperty("problem");
  expect(recordShortcut(event(" ", "Space", ["ctrl", "alt"]), "linux")).toEqual({ binding: "Ctrl+Alt+Space" });
});

test("editing a routing rule keeps its identity, order and on/off state", async () => {
  answers.upsert_space_routing_rule = { enabled: true, device_roles: {}, routing_rules: [] };
  await mount({ initialTab: "spaces" });
  await click("Edit the rule for linear.app");
  expect(field("Routing match pattern").value).toBe("linear.app");
  await type("Routing match pattern", "github.com");
  await click("Save");
  expect(calls.find(c => c.command === "upsert_space_routing_rule")!.args.rule).toEqual({ ...RULE, pattern: "github.com" });
});

test("saving an edited rule keeps it off when it was switched off meanwhile", async () => {
  const on = { ...RULE, enabled: true };
  const spaces = (rule: SpaceRoutingRuleDto) => ({ enabled: true, device_roles: {}, routing_rules: [rule] }) as unknown as SettingsModalProps["spacesState"];
  answers.upsert_space_routing_rule = spaces(RULE);
  await mount({ initialTab: "spaces", spacesState: spaces(on) });
  await click("Edit the rule for linear.app");
  await mount({ initialTab: "spaces", spacesState: spaces(RULE) });
  await type("Routing match pattern", "github.com");
  await click("Save");
  expect(calls.find(c => c.command === "upsert_space_routing_rule")!.args.rule).toEqual({ ...RULE, pattern: "github.com" });
});

test("Settings text has no ticket codes or code names", async () => {
  for (const tab of ["general", "spaces", "hotkeys", "clipboard", "transfers", "developer", "updates"] as const) {
    await mount({ initialTab: tab });
    expect(document.body.textContent).not.toMatch(/\b(CD|PRO)-\d|Aether|Obsidian|Emerald Personal|FIFO|LIFO|mutex|SQLCipher|BLAKE3|QUIC|Ed25519/);
  }
  await mount({ initialTab: "clipboard" });
  expect(button("Stop ignoring 1Password")).toBeDefined();
});

test("the automatic queue switch is off with a reason, and other shortcut changes still save", async () => {
  await mount({ initialTab: "hotkeys" });
  const row = [...document.querySelectorAll("label.setting-row")].find(label => label.textContent?.includes("moves to the next queued clip"))!;
  expect(row.textContent).toContain("Not available.");
  const box = row.querySelector<HTMLInputElement>('input[role="switch"]')!;
  expect([box.disabled, box.checked]).toEqual([true, false]);
  // An older version may have saved it on. Sending it back would make the whole change fail.
  await api.setHotkeyPrefs({ main_window: "Alt+U", experimental_auto_pop: true } as HotkeyPrefsDto);
  expect(calls.find(c => c.command === "set_hotkey_prefs")!.args.prefs).toEqual({ main_window: "Alt+U", experimental_auto_pop: false });
});

test("saving copies from unknown apps is offered only where Wayland hides the app", async () => {
  const label = "Save copies when the app is unknown";
  const show = (extra: Record<string, unknown>) => mount({
    initialTab: "clipboard",
    status: { platform: "linux", peers: [], excluded_apps: ["1Password"], circle_id: "", ...extra } as unknown as SettingsModalProps["status"],
  });
  const toggle = () => [...document.querySelectorAll("label")].find(l => l.textContent?.includes(label))?.querySelector<HTMLInputElement>('input[role="switch"]');

  // Windows, macOS and X11 report the setting but are never limited.
  await show({ wayland_exclusion_limited: false, wayland_capture_unknown_source: false });
  expect(document.body.textContent).toContain("Ignored apps (1)");
  expect(toggle()).toBeUndefined();
  // An older program has no such setting.
  await show({ wayland_exclusion_limited: true });
  expect(toggle()).toBeUndefined();

  await show({ wayland_exclusion_limited: true, wayland_capture_unknown_source: false });
  expect(toggle()!.checked).toBe(false);
  expect(document.body.textContent).toContain("nothing you copy on this computer is saved");
  await act(async () => toggle()!.click());
  expect(calls.find(c => c.command === "set_wayland_capture_unknown_source")?.args).toEqual({ enabled: true });

  await show({ wayland_exclusion_limited: true, wayland_capture_unknown_source: true });
  expect(toggle()!.checked).toBe(true);
  expect(document.body.textContent).toContain("Copies from these apps are saved too.");
});

test("a deleted routing rule can be brought back unchanged", async () => {
  answers.delete_space_routing_rule = { enabled: true, device_roles: {}, routing_rules: [] };
  answers.upsert_space_routing_rule = { enabled: true, device_roles: {}, routing_rules: [RULE] };
  await mount({ initialTab: "spaces" });
  await click("Delete the rule for linear.app");
  expect(calls.find(c => c.command === "delete_space_routing_rule")!.args).toEqual({ ruleId: RULE.rule_id });
  // Undo is inside Settings and has focus, so the keyboard can reach it.
  expect(document.querySelector('.settings-modal [role="status"]')!.textContent).toContain("linear.app");
  expect(document.activeElement).toBe(button("Undo"));
  await click("Undo");
  expect(calls.find(c => c.command === "upsert_space_routing_rule")!.args.rule).toEqual(RULE);
  expect(button("Undo")).toBeUndefined();
  expect(document.activeElement).toBe(field("Routing match pattern"));
});

const FIGMA: SpaceRoutingRuleDto = { ...RULE, rule_id: "rule-2", match_kind: "app_id", pattern: "Figma" };
type Spaces = SettingsModalProps["spacesState"];
const spacesWith = (routing_rules: SpaceRoutingRuleDto[], revision: number) =>
  ({ enabled: true, work_safe: false, device_roles: {}, routing_rules, revision }) as unknown as Spaces;

/** Settings with Spaces kept by its owner, the way the main window does it. */
function LiveSettings({ start }: { start: Spaces }) {
  const [spaces, setSpaces] = useState(start);
  return <Settings initialTab="spaces" spacesState={spaces} onSpacesStateChange={setSpaces} />;
}

test("a rule can't be switched, edited or deleted again while it is being deleted", async () => {
  let finish!: (next: unknown) => void;
  answers.delete_space_routing_rule = new Promise(done => { finish = done; });
  await act(async () => root.render(<LiveSettings start={spacesWith([RULE, FIGMA], 1)} />));
  await click("Edit the rule for linear.app");
  await click("Delete the rule for linear.app");
  // Its form closes too, so Save can't bring it back.
  expect(field("Routing match pattern").value).toBe("");
  expect(field("Use the rule for linear.app").disabled).toBe(true);
  expect(button("Edit the rule for linear.app").disabled).toBe(true);
  expect(button("Delete the rule for linear.app").disabled).toBe(true);
  expect(field("Use the rule for Figma").disabled).toBe(false);
  await act(async () => { finish(spacesWith([FIGMA], 2)); await Bun.sleep(5); });
  expect(field("Use the rule for linear.app")).toBeNull();
  expect(calls.some(c => c.command === "upsert_space_routing_rule")).toBe(false);
});

test("each deleted rule keeps its own Undo", async () => {
  await act(async () => root.render(<LiveSettings start={spacesWith([RULE, FIGMA], 1)} />));
  answers.delete_space_routing_rule = spacesWith([FIGMA], 2);
  await click("Delete the rule for linear.app");
  answers.delete_space_routing_rule = spacesWith([], 3);
  await click("Delete the rule for Figma");
  expect(document.activeElement).toBe(button("Undo deleting the rule for Figma"));
  answers.upsert_space_routing_rule = spacesWith([FIGMA], 4);
  await click("Undo deleting the rule for Figma");
  answers.upsert_space_routing_rule = spacesWith([FIGMA, RULE], 5);
  await click("Undo deleting the rule for linear.app");
  expect(calls.filter(c => c.command === "upsert_space_routing_rule").map(c => c.args.rule)).toEqual([FIGMA, RULE]);
  expect(button("Undo")).toBeUndefined();
});

test("a late answer is not announced in Settings when something newer is shown", async () => {
  answers.set_work_safe = { ...spacesWith([RULE], 2), work_safe: true };
  await mount({ initialTab: "spaces", spacesState: spacesWith([RULE], 1), onSpacesStateChange: () => spacesWith([RULE], 3) });
  const box = [...document.querySelectorAll("label.setting-row")].find(l => l.textContent?.startsWith("Work Safe"))!.querySelector("input")!;
  await act(async () => box.click());
  expect(calls.some(c => c.command === "set_work_safe")).toBe(true);
  expect(notes).toEqual([]);
});

test("switching a rule right after editing it keeps the edit", async () => {
  let finish!: (next: unknown) => void;
  answers.upsert_space_routing_rule = new Promise(done => { finish = done; });
  await act(async () => root.render(<LiveSettings start={spacesWith([RULE], 1)} />));
  await click("Edit the rule for linear.app");
  await type("Routing match pattern", "github.com");
  await click("Save");
  await act(async () => field("Use the rule for linear.app").click());
  await act(async () => { finish(spacesWith([{ ...RULE, pattern: "github.com" }], 2)); await Bun.sleep(5); });
  expect(calls.filter(c => c.command === "upsert_space_routing_rule").at(-1)!.args.rule)
    .toEqual({ ...RULE, pattern: "github.com", enabled: true });
});

test("every setting can be found by the name it shows", async () => {
  const tabs = ["general", "transfers", "clipboard", "hotkeys", "spaces", "otp", "updates", "developer"] as const;
  answers.get_otp_config = {
    enabled: true, auto_copy_incoming: true, auto_clear_clipboard_on_expiry: true, burn_after_paste: true, mask_by_default: true, default_ttl_secs: 300,
    dedup_window_secs: 5, suppressed_senders: [], suppressed_apps: [], allowlist_senders: [], custom_rules: [],
  };
  answers.get_otp_capture_status = {
    platform: "windows", notification_access: "allowed", native_host_browsers: [], native_host_extension_ids: [],
    imap_summary: { enabled: false, has_password: false, host: "", port: 993, username: "", mailbox: "INBOX", use_tls: true, use_idle: true },
  };
  const missing: string[] = [];
  for (const tab of tabs) {
    await act(async () => root.render(<Settings key={tab} initialTab={tab} />));
    const name = document.querySelector('.settings-nav-item[aria-current]')!.textContent!;
    const labels = [...document.querySelectorAll(".settings-card strong, .settings-card .setting-label > span:first-child")]
      .map(label => label.textContent!.trim());
    expect(labels.length).toBeGreaterThan(0);
    for (const label of labels) {
      await type("Find a setting", label.replace(/\s*\(.*?\)/g, ""));
      const found = [...document.querySelectorAll(".settings-nav-item")].map(item => item.textContent);
      if (!found.includes(name)) missing.push(`${tab}: ${label}`);
    }
  }
  expect(missing).toEqual([]);
});

test("finding a setting looks past tab names and says when nothing matches", async () => {
  await mount({});
  const tabs = () => [...document.querySelectorAll(".settings-nav-item")].map(item => item.textContent);
  await type("Find a setting", "backup");
  expect(tabs()).toEqual(["Updates and backup"]);
  await type("Find a setting", "accent");
  expect(tabs()).toEqual(["General"]);
  await type("Find a setting", "zzz");
  expect(tabs()).toEqual([]);
  expect(document.querySelector('.settings-sidebar [role="status"]')!.textContent).toContain("zzz");
});

test("macOS Shortcuts shows Accessibility permission status, opens settings, and re-checks on focus", async () => {
  answers.check_paste_permission = false;
  answers.request_paste_permission = false;
  await mount({
    initialTab: "hotkeys",
    status: {
      platform: "macos",
      paste_permission_granted: false,
      peers: [peer("a", "Studio")],
      excluded_apps: [],
      circle_id: "",
    } as unknown as SettingsModalProps["status"],
  });
  const row = document.querySelector('[data-testid="macos-paste-permission"]')!;
  expect(row.textContent).toContain("Allow automatic paste on Mac");
  expect(button("Turn on pasting")).toBeTruthy();

  await click("Turn on pasting");
  expect(calls.some(c => c.command === "request_paste_permission")).toBe(true);

  answers.check_paste_permission = true;
  await act(async () => {
    window.dispatchEvent(new win.Event("focus") as unknown as Event);
    await Bun.sleep(5);
  });
  expect(document.querySelector('[data-testid="macos-paste-permission"]')!.textContent).toContain(
    "Automatic paste is allowed",
  );
  expect(button("Turn on pasting")).toBeUndefined();
});

test("Windows Shortcuts hides the macOS Accessibility permission row", async () => {
  await mount({ initialTab: "hotkeys" });
  expect(document.querySelector('[data-testid="macos-paste-permission"]')).toBeNull();
});

test("macOS Onboarding shows a non-blocking Accessibility permission CTA on the device step", async () => {
  answers.check_paste_permission = false;
  answers.request_paste_permission = true;
  await act(async () => root.render(
    <OnboardingFlow
      status={{
        platform: "macos",
        device_name: "MacBook Pro",
        native_clipboard: true,
        paste_permission_granted: false,
        peers: [],
      } as unknown as SettingsModalProps["status"]}
      nearby={[]}
      onRefreshNearby={async () => {}}
      onComplete={async () => true}
      onOpenTeamJoin={() => {}}
      onPaired={() => {}}
      teamReady={false}
      spacesEnabled={false}
    />,
  ));
  await click("Just this device");
  expect(document.querySelector('[data-testid="macos-paste-permission"]')!.textContent).toContain(
    "Allow automatic paste on Mac",
  );
  expect(button("Start using UniSync").disabled).toBe(false);
  await click("Turn on pasting");
  expect(calls.some(c => c.command === "request_paste_permission")).toBe(true);
  expect(document.querySelector('[data-testid="macos-paste-permission"]')!.textContent).toContain(
    "Automatic paste is allowed",
  );
});
