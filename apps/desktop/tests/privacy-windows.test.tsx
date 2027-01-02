import { afterEach, beforeEach, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import App from "../src/App";
import { AmbientHudWindow } from "../src/AmbientHud";
import { OtpPillWindow } from "../src/OtpPill";
import { QuickOverlayHost } from "../src/QuickOverlayHost";
import { ShelfPopoverWindow } from "../src/ShelfPopover";
import { PairDeviceModal } from "../src/SettingsModal";
import { createPendingRemovalController, useHistory } from "../src/history";
import { DEFAULT_OTP_CONFIG } from "../src/smart";
import type { StatusDto } from "../src/types";

const clip = {
  id: "sample", primary_type: "Text", preview_text: "private clip", source_app_name: "Notes",
  origin_device_id: "local", created_ms: Date.now(), updated_ms: Date.now(), total_size_bytes: 12,
  blob_cached_locally: true, smart_lens: "notes", tags: [], file_entries: [], detected_entities: [],
  acked_peer_ids: [], mime_type: "text/plain",
};
const stack = { armed: true, mode: "fifo", items: [{ ...clip, item_id: clip.id, preview_text: "private queue" }] };
const appearance = { theme: "dark", density: "comfortable", accent: "indigo" };
const status = {
  ...appearance, setup_completed: true, device_id: "local", device_name: "Test", platform: "Windows",
  peers: [], remote_arrivals: true, capture_enabled: true, excluded_apps: [], all_tags: [],
  clipboard_download_policy: { effective: { mode: "text_only", limit_bytes: 0 } },
};
const replies: Record<string, unknown> = {
  team_activity: { requests: [], waiting: [], offers: [] },
  search_items_page: { items: [clip], next_cursor: null, has_more: false, total_count: 1 },
  get_status: status, get_appearance: appearance, search_items: [clip], list_items: [clip],
  get_paste_stack_state: stack, get_shelf_tab_state: null, get_otp_config: DEFAULT_OTP_CONFIG,
  get_hotkey_prefs: { preset: "standard" }, get_spaces_state: { active_scope: "personal", enabled: false },
};

let win: Window;
let root: Root;
let initialHidden: boolean | Promise<boolean>;
let rejectReveal: boolean;
let interruptApproval: boolean;
let onWorkAcknowledged: (() => void) | undefined;
let rejected: Record<string, string> = {};
const calls: string[] = [];
const callsWithArgs: { command: string; args: unknown }[] = [];
const responses: unknown[] = [];
const original = new Map<string, PropertyDescriptor | undefined>();

beforeEach(async () => {
  win = new Window({ url: "https://unisync.test/" });
  const globals = {
    window: win, document: win.document, localStorage: win.localStorage, HTMLElement: win.HTMLElement, HTMLInputElement: win.HTMLInputElement, HTMLTextAreaElement: win.HTMLTextAreaElement,
    isTauri: true, IS_REACT_ACT_ENVIRONMENT: true,
  };
  for (const [name, value] of Object.entries(globals)) {
    original.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true });
  }
  initialHidden = false;
  rejectReveal = false;
  interruptApproval = false;
  onWorkAcknowledged = undefined;
  calls.length = 0;
  callsWithArgs.length = 0;
  responses.length = 0;
  mockWindows("main");
  mockIPC(async (cmd, args) => {
    calls.push(cmd);
    callsWithArgs.push({ command: cmd, args });
    if (["respond_team_nearby_join", "respond_team_offer", "respond_to_nearby_pairing"].includes(cmd)) responses.push(args);
    if (cmd === "respond_team_nearby_join" && interruptApproval) {
      replies.team_activity = { waiting: [], requests: [], offers: [] };
      await emit("unisync://teams-changed");
      throw new Error("Guest disconnected");
    }
    if (cmd in rejected) throw new Error(rejected[cmd]);
    if (cmd === "acknowledge_work_overlay") onWorkAcknowledged?.();
    if (cmd === "get_content_hidden") return initialHidden;
    if (cmd === "set_content_hidden") {
      if (rejectReveal && !args?.hidden) throw new Error("Reveal failed");
      return emit("unisync://content-hidden", args?.hidden);
    }
    return cmd in replies ? replies[cmd] : [];
  }, { shouldMockEvents: true });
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

async function mount(view: ReactNode) {
  await act(async () => root.render(view));
  await act(async () => { await Bun.sleep(10); });
}

async function pressClipKeys() {
  for (const key of [" ", "Enter", "Delete", "p", "1", "y", "s", "e", "h", "d", "o"]) {
    await act(async () => {
      win.dispatchEvent(new win.KeyboardEvent("keydown", {
        key, ctrlKey: "1ysehdo".includes(key), shiftKey: "seh".includes(key), cancelable: true,
      }));
    });
  }
}

test("Work overlay stays Work-only and acknowledges a replayed open after committing its mode", async () => {
  const workClip = { ...clip, id: "work-fixture", preview_text: "Synthetic Work clip", space_id: "work" };
  replies.list_items = [clip, workClip];
  replies.pending_work_overlay = { id: 2, payload: { mode: "shelf" } };
  const committedModes: boolean[] = [];
  onWorkAcknowledged = () => {
    committedModes.push(Boolean(document.querySelector(".quick-overlay-root.mode-shelf")));
  };
  try {
    await mount(<QuickOverlayHost workOnly />);
    expect(document.body.textContent).toContain("Synthetic Work clip");
    expect(document.body.textContent).not.toContain("private clip");
    await act(() => emit("unisync://work-overlay-open", { id: 1, payload: { mode: "stack" } }));
    expect(callsWithArgs.filter(call => call.command === "acknowledge_work_overlay"))
      .toEqual([{ command: "acknowledge_work_overlay", args: { id: 2 } }]);
    expect(committedModes).toEqual([true]);
    expect(document.querySelector(".quick-overlay-root.mode-shelf")).not.toBeNull();
  } finally {
    replies.list_items = [clip];
    delete replies.pending_work_overlay;
  }
});

test("a delete in the ordinary overlay stays pending when opening Work Safe and can be undone there", async () => {
  const workClip = { ...clip, id: "work-fixture", preview_text: "Synthetic Work clip", space_id: "work" };
  replies.list_items = [workClip];
  replies.pending_work_overlay = null;
  const ordinaryOverlay = createPendingRemovalController();
  try {
    await mount(<QuickOverlayHost workOnly />);
    expect(document.body.textContent).toContain("Synthetic Work clip");
    ordinaryOverlay.enqueue([workClip.id]);
    // Deliver the open before the Work view has received a queued storage event.
    await act(() => emit("unisync://work-overlay-open", { id: 1, payload: { mode: "shelf" } }));
    expect(document.body.textContent).not.toContain("Synthetic Work clip");
    expect(document.body.textContent).toContain("Deleted 1 clip");
    expect(calls).not.toContain("delete_item");
    await clickButton("Undo");
    ordinaryOverlay.syncFromStorage();
    expect(ordinaryOverlay.getHiddenIds().size).toBe(0);
    expect(document.body.textContent).toContain("Synthetic Work clip");
  } finally {
    ordinaryOverlay.dispose();
    replies.list_items = [clip];
    delete replies.pending_work_overlay;
  }
});

test("reopening the main window refreshes history even if it missed the background change", async () => {
  await mount(<App />);
  expect(document.getElementById("clip-sample")).not.toBeNull();
  const previous = replies.search_items_page;
  const photo = {
    ...clip, id: "gallery", primary_type: "Image", preview_text: "Gallery photo",
    mime_type: "image/jpeg", origin_device_id: "android", total_size_bytes: 457 * 1024,
  };
  replies.search_items_page = { items: [photo, clip], next_cursor: null, has_more: false, total_count: 2 };
  try {
    expect(document.getElementById("clip-gallery")).toBeNull();
    await act(() => emit("unisync://picker-shown", "standard"));
    for (let attempt = 0; attempt < 50 && !document.getElementById("clip-gallery"); attempt++) {
      await act(async () => { await Bun.sleep(20); });
    }
    expect(document.getElementById("clip-gallery")).not.toBeNull();
  } finally {
    replies.search_items_page = previous;
  }
});

test("closing the devices panel with Escape returns focus to its button", async () => {
  await mount(<App />);
  const opener = document.querySelector<HTMLButtonElement>('[aria-expanded][title*="Ctrl+D"], [aria-expanded][title*="⌘D"]')!;
  await act(async () => opener.click());
  const search = document.querySelector<HTMLInputElement>('[aria-label="Search your devices"]')!;
  expect(document.activeElement).toBe(search);
  await act(async () => {
    search.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }) as unknown as Event);
    await Bun.sleep(10);
  });
  expect(document.querySelector(".device-popover")).toBeNull();
  expect(document.activeElement).toBe(opener);
});

test("the inspector sends an image to the chosen paired device and reports a transfer start", async () => {
  const previousStatus = replies.get_status;
  const previousHistory = replies.search_items_page;
  const photo = { ...clip, id: "photo", primary_type: "Image", mime_type: "image/png", blob_cached_locally: false };
  replies.get_status = {
    ...status,
    peers: [{ device_id: "mac", device_name: "Mac", platform: "MacOs", is_self: false, connected: true, endpoints: [] }],
  };
  replies.search_items_page = { items: [photo], next_cursor: null, has_more: false, total_count: 1 };
  replies.send_clips_to_peer = [{ status: "transfer_started" }];
  try {
    await mount(<App />);
    const send = [...document.querySelectorAll<HTMLButtonElement>(".quick-beam-strip button")]
      .find(button => button.textContent?.trim() === "Mac");
    expect(send).toBeDefined();
    await act(async () => send!.click());
    expect(callsWithArgs.filter(call => call.command === "send_clips_to_peer")).toEqual([
      { command: "send_clips_to_peer", args: { itemIds: [photo.id], deviceId: "mac" } },
    ]);
    expect(calls).not.toContain("sync_clip_to_peer");
    expect(document.querySelector(".toast-host")?.textContent).toContain("Transfer started to Mac");
  } finally {
    replies.get_status = previousStatus;
    replies.search_items_page = previousHistory;
    delete replies.send_clips_to_peer;
  }
});

test("Quick Shelf sends a mixed selection once and reports its partial result", async () => {
  const previousStatus = replies.get_status;
  const previousItems = replies.list_items;
  const file = { ...clip, id: "attachment", primary_type: "File", file_name: "sample.pdf" };
  replies.get_status = {
    ...status,
    peers: [{ device_id: "mac", device_name: "Mac", platform: "MacOs", is_self: false, connected: true, endpoints: [] }],
  };
  replies.list_items = [clip, file];
  replies.send_clips_to_peer = [{ status: "failed", error: "Clip unavailable" }, { status: "transfer_started" }];
  try {
    await mount(<QuickOverlayHost />);
    await act(() => emit("unisync://overlay-open", { mode: "shelf", privacy_veil: false }));
    for (const item of [clip, file]) {
      const card = document.querySelector(`[data-clip-id="${item.id}"]`)!;
      await act(async () => card.dispatchEvent(new win.MouseEvent("click", { bubbles: true, shiftKey: true }) as unknown as Event));
    }
    const tab = document.querySelector(".qs-dev[title^='Mac']")!;
    await act(async () => tab.dispatchEvent(new win.MouseEvent("contextmenu", { bubbles: true }) as unknown as Event));
    await clickButton("Send selection (2)");
    expect(callsWithArgs.filter(call => call.command === "send_clips_to_peer")).toEqual([
      { command: "send_clips_to_peer", args: { itemIds: [clip.id, file.id], deviceId: "mac" } },
    ]);
    expect(calls).not.toContain("sync_clip_to_peer");
    expect(document.querySelector(".qs-message")?.textContent).toContain("1 clip queued for transfer · 1 clip failed");
  } finally {
    replies.get_status = previousStatus;
    replies.list_items = previousItems;
    delete replies.send_clips_to_peer;
  }
});

test("main history search and content tabs send their active filters and clear correctly", async () => {
  await mount(<App />);
  const input = document.querySelector<HTMLInputElement>('[aria-label="Search clipboard history"]')!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")!.set!.call(input, "meeting");
    input.dispatchEvent(new win.Event("input", { bubbles: true }) as unknown as Event);
  });
  for (let i = 0; i < 40 && !callsWithArgs.some(c => c.command === "search_items_page" && (c.args as { query?: string }).query === "meeting"); i++) {
    await act(async () => { await Bun.sleep(20); });
  }
  expect(callsWithArgs.some(c => c.command === "search_items_page" && (c.args as { query?: string }).query === "meeting")).toBe(true);
  const beforeClear = callsWithArgs.length;
  await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="Clear search"]')!.click());
  expect(input.value).toBe("");
  for (let i = 0; i < 40 && !callsWithArgs.slice(beforeClear).some(c => c.command === "search_items_page" && (c.args as { query: string | null }).query === null); i++) {
    await act(async () => { await Bun.sleep(20); });
  }
  expect(callsWithArgs.slice(beforeClear).some(c => c.command === "search_items_page" && (c.args as { query: string | null }).query === null)).toBe(true);
  await clickButton("Images");
  await act(async () => { await Bun.sleep(30); });
  expect(callsWithArgs.some(c => c.command === "search_items_page" && (c.args as { kind?: string }).kind === "Image")).toBe(true);
  await clickButton("All");
  await act(async () => { await Bun.sleep(30); });
  const searches = callsWithArgs.filter(c => c.command === "search_items_page");
  expect((searches.at(-1)!.args as { kind: string | null }).kind).toBeNull();
});

test("More filter keys move menu focus without changing the selected clip", async () => {
  win.happyDOM.setViewport({ width: 800 });
  const previous = replies.search_items_page;
  replies.search_items_page = {
    items: [clip, { ...clip, id: "another" }],
    next_cursor: null, has_more: false, total_count: 2,
  };
  try {
    await mount(<App />);
    const selectedClip = () => document.querySelector('.master-scroll [aria-selected="true"]')?.id;
    const selected = selectedClip();
    expect(selected).toBeDefined();
    const trigger = document.querySelector<HTMLButtonElement>('.filter-strip [aria-haspopup="menu"]')!;
    await clickButton("More");
    const items = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]')];
    expect(items.length).toBeGreaterThan(1);
    expect(document.activeElement === items[0]).toBe(true);
    await press("ArrowDown");
    expect(document.activeElement === items[1]).toBe(true);
    await press("ArrowUp");
    expect(document.activeElement === items[0]).toBe(true);
    expect(selectedClip()).toBe(selected);

    // Shift+Tab can put focus on the trigger while the menu stays open.
    await act(async () => trigger.focus());
    expect(trigger.getAttribute("aria-expanded")).toBe("true");
    await press("ArrowDown");
    expect(document.activeElement === items[0]).toBe(true);
    expect(selectedClip()).toBe(selected);

    // A nonfocusable gap can leave the open menu without a focused item.
    await act(async () => { items[0].blur(); });
    await press("ArrowUp");
    expect(document.activeElement === items.at(-1)).toBe(true);
    expect(selectedClip()).toBe(selected);
    await press("Escape");
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement === trigger).toBe(true);
    await clickButton("More");
    await act(async () => document.querySelector<HTMLButtonElement>('[role="menuitemradio"]')!.click());
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement === trigger).toBe(true);
  } finally {
    replies.search_items_page = previous;
  }
});

test("More closes when focus leaves its button, so search keeps its own keys", async () => {
  win.happyDOM.setViewport({ width: 800 });
  await mount(<App />);
  const trigger = document.querySelector<HTMLButtonElement>('.filter-strip [aria-haspopup="menu"]')!;
  const search = document.querySelector<HTMLInputElement>('input[type="text"], input[type="search"]')!;
  await clickButton("More");
  await act(async () => trigger.focus());
  expect(trigger.getAttribute("aria-expanded")).toBe("true");
  await act(async () => search.focus());
  expect(trigger.getAttribute("aria-expanded")).toBe("false");
  expect(document.activeElement === search).toBe(true);
  expect((await press("Home")).defaultPrevented).toBe(false);
  expect(document.activeElement === search).toBe(true);
});

test("More closes before clipboard and device search shortcuts move focus from the page", async () => {
  win.happyDOM.setViewport({ width: 800 });
  await mount(<App />);
  const trigger = document.querySelector<HTMLButtonElement>('.filter-strip [aria-haspopup="menu"]')!;
  const shortcuts = [
    { key: "k", label: "Search clipboard history", editKey: "Home" },
    { key: "d", label: "Search your devices", editKey: "ArrowDown" },
  ];
  for (const { key, label, editKey } of shortcuts) {
    await clickButton("More");
    await act(async () => { (document.activeElement as HTMLElement).blur(); });
    expect(document.activeElement === document.body).toBe(true);
    expect(trigger.getAttribute("aria-expanded")).toBe("true");
    await press(key, { ctrlKey: true });
    await act(async () => { await Bun.sleep(25); });
    const search = document.querySelector<HTMLInputElement>(`[aria-label="${label}"]`)!;
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement === search).toBe(true);
    expect((await press(editKey)).defaultPrevented).toBe(false);
    expect(document.activeElement === search).toBe(true);
  }
});

test("bulk move offers only destinations that change the selected clips", async () => {
  const previous = { history: replies.search_items_page, spaces: replies.get_spaces_state };
  replies.get_spaces_state = { enabled: true, active_scope: "personal", work_safe: false, device_roles: {}, routing_rules: [] };
  const items = [
    { ...clip, id: "work-one", space_id: "work" },
    { ...clip, id: "work-two", space_id: "work" },
    { ...clip, id: "personal-one", space_id: "personal" },
  ];
  replies.search_items_page = { items, next_cursor: null, has_more: false, total_count: items.length };
  const bulkMoves = () => [...document.querySelectorAll<HTMLButtonElement>("button")]
    .filter(button => button.classList.contains("sm") && button.textContent?.trim().startsWith("Move to "));
  const select = async (id: string) => {
    await act(async () => document.querySelector<HTMLButtonElement>(`#clip-${id} .row-chk`)!.click());
  };
  try {
    await mount(<App />);
    await clickButton("Both");
    await act(async () => { await Bun.sleep(20); });
    await select("work-one");
    await select("work-two");
    expect(bulkMoves().map(button => button.textContent?.trim())).toEqual(["Move to Personal"]);
    await select("personal-one");
    expect(bulkMoves().map(button => button.textContent?.trim())).toEqual(["Move to Work", "Move to Personal"]);
    await act(async () => bulkMoves()[0]!.click());
    expect(callsWithArgs.filter(call => call.command === "set_clip_space")).toEqual([
      { command: "set_clip_space", args: { itemId: "personal-one", spaceId: "work" } },
    ]);
  } finally {
    replies.search_items_page = previous.history;
    replies.get_spaces_state = previous.spaces;
  }
});

test("bulk move in Work Safe never offers Personal or a no-op move to Work", async () => {
  const previous = { history: replies.search_items_page, spaces: replies.get_spaces_state };
  replies.get_spaces_state = { enabled: true, active_scope: "work", work_safe: true, device_roles: {}, routing_rules: [] };
  const items = [
    { ...clip, id: "work-one", space_id: "work" },
    { ...clip, id: "work-two", space_id: "work" },
    { ...clip, id: "personal-bridge", space_id: "personal", is_bridged: true },
  ];
  replies.search_items_page = { items, next_cursor: null, has_more: false, total_count: items.length };
  const bulkMoves = () => [...document.querySelectorAll<HTMLButtonElement>("button")]
    .filter(button => button.classList.contains("sm") && button.textContent?.trim().startsWith("Move to "));
  const select = async (id: string) => {
    await act(async () => document.querySelector<HTMLButtonElement>(`#clip-${id} .row-chk`)!.click());
  };
  try {
    await mount(<App />);
    await select("work-one");
    await select("work-two");
    expect(bulkMoves().map(button => button.textContent?.trim())).toEqual([]);
    await select("personal-bridge");
    expect(bulkMoves().map(button => button.textContent?.trim())).toEqual(["Move to Work"]);
  } finally {
    replies.search_items_page = previous.history;
    replies.get_spaces_state = previous.spaces;
  }
});

test("main inspector copy, pin and undo use separate native actions", async () => {
  replies.paste_item = null;
  replies.set_pinned = true;
  try {
  await mount(<App />);
  const copy = [...document.querySelectorAll(".detail-actions button")].find(b => b.textContent?.includes("Copy"));
  expect(copy).toBeDefined();
  await act(async () => copy!.click());
  expect(callsWithArgs).toContainEqual({ command: "paste_item", args: { itemId: "sample", plainTextOnly: false, autoPaste: false, promote: true } });
  await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="Pin"]')!.click());
  expect(callsWithArgs).toContainEqual({ command: "set_pinned", args: { itemId: "sample", pinned: true } });
  await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="Delete clip"]')!.click());
  expect(document.getElementById("clip-sample")).toBeNull();
  expect(calls).not.toContain("delete_item");
  const undo = [...document.querySelectorAll("button")].find(b => b.textContent?.includes("Undo (1)"));
  expect(undo).toBeDefined();
  await act(async () => undo!.click());
  expect(document.getElementById("clip-sample")).not.toBeNull();
  expect(calls).not.toContain("delete_item");
  } finally {
    delete replies.paste_item;
    delete replies.set_pinned;
  }
});

test("Work Safe invokes its own command and locks the Personal scope", async () => {
  const previous = replies.get_spaces_state;
  const spaces = { enabled: true, active_scope: "personal", work_safe: false, device_roles: {}, routing_rules: [], auto_detect_app_space: true, require_biometric_personal_unlock: false };
  replies.get_spaces_state = spaces;
  replies.set_work_safe = { ...spaces, active_scope: "work", work_safe: true };
  try {
    await mount(<App />);
    await clickButton("Work Safe");
    expect(callsWithArgs).toContainEqual({ command: "set_work_safe", args: { enabled: true } });
    expect(document.body.textContent).toContain("Work Safe on");
    await clickButton("Personal");
    expect(document.body.textContent).toContain("Personal clips are hidden");
  } finally {
    replies.get_spaces_state = previous;
    delete replies.set_work_safe;
  }
});

test("an older Spaces answer never shows Work Safe as on after it was turned off", async () => {
  const previous = replies.get_spaces_state;
  const spaces = (work_safe: boolean, revision: number) =>
    ({ active_scope: "personal", enabled: true, work_safe, device_roles: {}, routing_rules: [], revision });
  const shown = () => document.body.textContent!.includes("Work Safe on");
  replies.get_spaces_state = spaces(true, 5);
  try {
    await mount(<App />);
    expect(shown()).toBe(true);
    await act(() => emit("unisync://spaces-changed", spaces(false, 6)));
    expect(shown()).toBe(false);
    await act(() => emit("unisync://spaces-changed", spaces(true, 5)));
    expect(shown()).toBe(false);
    await act(() => emit("unisync://spaces-changed", spaces(true, 7)));
    expect(shown()).toBe(true);
  } finally {
    replies.get_spaces_state = previous;
  }
});

test("hiding removes stale arrivals and gates actions until an explicit reveal", async () => {
  await mount(<App />);
  expect(document.body.textContent).toContain("private clip");
  await act(() => emit("unisync://item-arrived", { preview: "private arrival", origin_device_name: "sender" }));
  expect(document.body.textContent).toContain("private arrival");
  await act(async () => document.querySelector<HTMLButtonElement>('footer [aria-label="Hide content"]')!.click());
  expect(document.activeElement?.textContent).toBe("Content hidden");
  expect(document.body.textContent).not.toContain("private");
  expect(document.querySelector('[role="status"]')?.textContent).toContain("hidden across UniSync");
  await act(() => emit("unisync://open-team-dispatch", { itemIds: [clip.id] }));
  await act(() => emit("unisync://team-offer", { dispatch_id: "offer", sender_display_name: "private sender" }));
  await pressClipKeys();
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  expect(document.body.textContent).toContain("1 Team arrival waiting");
  expect(document.body.textContent).not.toContain("private");
  await act(async () => document.querySelector<HTMLButtonElement>('#privacyVeilCard button')!.click());
  expect(document.activeElement?.textContent).toBe("Hide content");
  expect(document.body.textContent).toContain("private clip");
  expect(document.body.textContent).not.toContain("private arrival");
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  expect(calls.filter(c => /^(set_|paste_|delete_|copy_|load_paste)/.test(c))).toEqual([
    "set_content_hidden", "set_content_hidden",
  ]);
});

test("the shortcut only hides, and a failed reveal leaves every view hidden", async () => {
  await mount(<><App /><QuickOverlayHost /><AmbientHudWindow /></>);
  expect(document.body.textContent).toContain("private queue");
  const mac = /Mac/i.test(navigator.platform || navigator.userAgent);
  const hide = () => act(async () => {
    win.dispatchEvent(new win.KeyboardEvent("keydown", {
      key: "H", ctrlKey: !mac, metaKey: mac, shiftKey: true, cancelable: true,
    }));
  });
  await hide();
  await hide();
  expect(document.body.textContent).not.toContain("private");
  expect(calls.filter(cmd => cmd === "set_content_hidden")).toHaveLength(1);
  rejectReveal = true;
  await act(async () => document.querySelector<HTMLButtonElement>('footer [aria-label="Show content"]')!.click());
  expect(document.querySelector('[role="alert"]')?.textContent).toContain("Couldn’t show content");
  expect(document.body.textContent).not.toContain("private");
  rejectReveal = false;
  await act(async () => document.querySelector<HTMLButtonElement>('[role="alert"] button')!.click());
  expect(document.querySelector('[aria-label="Hide content"]')).not.toBeNull();
});

for (const mode of ["stack", "shelf"]) {
  test(`${mode} stays hidden across refreshes, with no dock, peek or keyboard actions`, async () => {
    await mount(<QuickOverlayHost />);
    await act(() => emit("unisync://overlay-open", { mode, privacy_veil: true, initial_query: "private query" }));
    await act(() => emit("unisync://changed"));
    await pressClipKeys();
    expect(document.body.textContent).toContain("Content hidden");
    expect(document.body.textContent).not.toContain("private");
    expect(document.querySelector("input")).toBeNull();
    expect(calls.filter(c => /^(set_|paste_|delete_|copy_|load_paste)/.test(c))).toEqual([]);
    await act(() => emit("unisync://content-hidden", true));
    await act(() => emit("unisync://overlay-open", { mode, privacy_veil: false }));
    expect(document.body.textContent).toContain("Content hidden");
  });
}

test("a delayed initial read cannot reveal a hidden HUD, OTP or Quick Look window", async () => {
  const pending = Promise.withResolvers<boolean>();
  initialHidden = pending.promise;
  await mount(<><AmbientHudWindow /><OtpPillWindow /><ShelfPopoverWindow /></>);
  expect(document.body.textContent).toBe("");
  await act(() => emit("unisync://content-hidden", true));
  await act(async () => pending.resolve(false));
  await act(() => emit("unisync://shelf-popover", { kind: "quick-look", item_id: clip.id, item: clip }));
  await act(() => emit("unisync://ambient-hud", {
    privacy_veil: false, active_otps: [], paste_stack: stack, pending_team_offers: [],
  }));
  await act(() => emit("otp-arrival", {
    origin_device_name: "Private phone", mask_by_default: false,
    item: {
      ...clip, id: "otp", expires_at_ms: Date.now() + 60000,
      otp_info: { service_name: "Private service", code: "392674", channel: "sms" },
    },
  }));
  await pressClipKeys();
  expect(document.body.querySelector("main")).toBeNull();
  expect(calls).not.toContain("paste_item");
  expect(calls).not.toContain("focus_main_item");
  await act(() => emit("unisync://content-hidden", false));
  expect(document.body.textContent).toContain("private queue");
  expect(document.querySelector(".otp-pill-host")?.textContent).toContain("Private service");
  await act(() => emit("unisync://shelf-popover", { kind: "quick-look", item_id: clip.id, item: clip }));
  expect(document.querySelector(".shelf-popover-root")?.textContent).toContain("private clip");
  await act(() => emit("unisync://content-hidden", true));
  await pressClipKeys();
  expect(document.body.textContent).toBe("");
  expect(calls).not.toContain("paste_item");
  expect(calls).not.toContain("focus_main_item");
});

async function clickButton(label: string) {
  const button = [...document.querySelectorAll("button")].find(b => b.textContent?.trim() === label);
  expect(button).toBeDefined();
  await act(async () => button!.click());
}

const teamA = {
  team_circle_id: "1".repeat(32), name: "Alpha", local_role: "host", join_policy: "code_and_nearby",
  members: [{ display_name: "Ana", user_id: "ana", role: "member",
    devices: [{ device_id: "ana-phone", device_name: "Ana’s phone", platform: "Android", online: true }] }],
};
const teamB = { ...teamA, team_circle_id: "2".repeat(32), name: "Beta", members: [] };

for (const role of ["host", "co_host", "member"]) {
  test(`People only offers device removal to a permitted ${role}`, async () => {
    const member = teamA.members[0]!;
    const devices = [...member.devices, { ...member.devices[0], device_id: "ana-mac" }];
    replies.list_team_circles = [{ ...teamA, local_role: role, members: [
      { ...member, role, is_self: true, devices: [{ ...devices[0], is_self: true }, devices[1]] },
      { ...member, user_id: "sam", role: "co_host", display_name: "Sam",
        devices: devices.map(d => ({ ...d, device_id: "sam-" + d.device_id })) },
      { ...member, user_id: "pat", display_name: "Pat",
        devices: devices.map(d => ({ ...d, device_id: "pat-" + d.device_id })) },
    ] }];
    try {
      await mount(<App />);
      await act(async () => document.querySelector<HTMLButtonElement>('[aria-label^="Teams"]')!.click());
      await clickButton("People (3)");
      const counts = [...document.querySelectorAll(".team-member")].map(s =>
        [...s.querySelectorAll("button")].filter(b => b.textContent === "Remove device").length);
      expect(counts).toEqual(role === "host" ? [1, 2, 2] : role === "co_host" ? [0, 0, 2] : [0, 0, 0]);
    } finally {
      delete replies.list_team_circles;
    }
  });
}

test("Quick Shelf won't copy or save a hidden Team item by click, Enter or the action menu", async () => {
  replies.list_team_inbox = [{
    team_circle_id: teamA.team_circle_id, team_circle_name: "Alpha", dispatch_id: "received",
    sender_display_name: "Ana", received_at_ms: Date.now(), items: [{
      team_item_id: "hidden", primary_type: "Text", preview_text: "private text", marked_sensitive: true,
      received_at_ms: Date.now(), total_size_bytes: 12,
    }],
  }];
  try {
    await mount(<QuickOverlayHost />);
    await act(() => emit("unisync://overlay-open", { mode: "shelf", privacy_veil: false }));
    await act(async () => document.querySelector<HTMLButtonElement>(".team-tab")!.click());
    const card = document.querySelector<HTMLElement>('[data-clip-id="hidden"]')!;
    await act(async () => { card.focus(); card.click(); });
    await act(async () => {
      win.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Enter", cancelable: true }));
    });
    expect(card.querySelector<HTMLButtonElement>("button")?.disabled).toBe(true);
    await act(async () => {
      card.dispatchEvent(new win.MouseEvent("contextmenu", { bubbles: true }) as unknown as Event);
    });
    expect(document.body.textContent).toContain("Reveal sensitive preview");
    expect(document.body.textContent).not.toContain("Copy preview");
    expect(document.body.textContent).not.toContain("private text");
    expect(calls).not.toContain("copy_value");
    expect(calls).not.toContain("promote_team_item");
  } finally {
    delete replies.list_team_inbox;
  }
});

test("onboarding asks for a Team without calling personal pairing or syncing history", async () => {
  replies.get_status = { ...status, setup_completed: false };
  replies.get_discovered_peers = [{ device_id: "mac", device_name: "Nearby Mac", platform: "macOS" }];
  try {
    await mount(<App />);
    await clickButton("Set up my devices");
    await clickButton("Sharing with someone else? Use Teams");
    await clickButton("Ask to join");
    expect(calls).toContain("ask_to_join_team");
    expect(calls).not.toContain("request_nearby_pairing");
    expect(calls).not.toContain("pair_with_pin");
    expect(calls).not.toContain("complete_setup");
  } finally {
    replies.get_status = status;
    delete replies.get_discovered_peers;
  }
});

async function type(selector: string, value: string) {
  const input = document.querySelector<HTMLInputElement>(selector)!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new win.Event("input", { bubbles: true }) as unknown as Event);
  });
  return input;
}

test("setup shows a failed PIN, and finishes only from the device step with what was chosen", async () => {
  replies.get_status = { ...status, setup_completed: false };
  replies.pairing_join_details = { device_name: "Desk", expired: false, leaves_circle: false, other_circle_members: 0, circle: null };
  rejected = { pair_with_pin: "Invalid PIN", complete_setup: "Database is locked" };
  try {
    await mount(<App />);
    await clickButton("Set up my devices");
    await clickButton("Can't find it? Use a PIN");
    await type('.setup-pin input:not([inputmode="numeric"])', "192.0.2.10:4242");
    await type('.setup-pin input[inputmode="numeric"]', "123456");
    await act(async () => document.querySelector<HTMLButtonElement>('.setup-pin button[type="submit"]')!.click());
    // Nothing is joined before the device and the change have been read.
    expect(calls).not.toContain("pair_with_pin");
    expect(document.body.textContent).toContain("Join the device at 192.0.2.10:4242?");
    await clickButton("Join");
    expect(document.querySelector('[role="alert"]')?.textContent).toContain("That PIN didn't work");
    await clickButton("Back");
    await clickButton("Just this device");
    expect(calls).not.toContain("complete_setup");
    await act(async () => document.querySelector<HTMLButtonElement>('form button[type="submit"]')!.click());
    expect(callsWithArgs.find(call => call.command === "complete_setup")?.args).toMatchObject({ deviceName: "Test" });
    expect(document.querySelector('.toast-host [role="alert"]')?.textContent).toContain("Couldn't finish setup");
  } finally {
    delete replies.pairing_join_details;
    replies.get_status = status;
    rejected = {};
  }
});

test("unticking Spaces before trying setup again turns them off", async () => {
  replies.get_status = { ...status, setup_completed: false };
  replies.set_spaces_enabled = { active_scope: "all", enabled: true };
  rejected = { complete_setup: "Database is locked" };
  try {
    await mount(<App />);
    await clickButton("Just this device");
    const spaces = () => [...document.querySelectorAll("label")].find(label => label.textContent?.includes("Keep Personal and Work apart"))!.querySelector("input")!;
    const finish = () => act(async () => { document.querySelector<HTMLButtonElement>('form button[type="submit"]')!.click(); await Bun.sleep(5); });
    await act(async () => spaces().click());
    await finish();
    expect(spaces().checked).toBe(true);
    await act(async () => spaces().click());
    await finish();
    expect(callsWithArgs.filter(call => call.command === "set_spaces_enabled").map(call => call.args)).toEqual([{ enabled: true }, { enabled: false }]);
  } finally {
    delete replies.set_spaces_enabled;
    replies.get_status = status;
    rejected = {};
  }
});

test("setup leaves the saved Spaces setting alone unless its switch was used", async () => {
  const saved = replies.get_spaces_state;
  const finish = () => act(async () => { document.querySelector<HTMLButtonElement>('form button[type="submit"]')!.click(); await Bun.sleep(5); });
  const setups = () => calls.filter(call => call === "complete_setup").length;
  replies.get_status = { ...status, setup_completed: false };
  replies.set_spaces_enabled = { active_scope: "all", enabled: false };
  try {
    // The saved setting can't be read, then hasn't been read yet.
    rejected = { get_spaces_state: "Database is locked" };
    await mount(<App />);
    await clickButton("Just this device");
    await finish();
    expect(setups()).toBe(1);
    rejected = {};
    replies.get_spaces_state = new Promise(() => {});
    await mount(<div />);
    await mount(<App />);
    await clickButton("Just this device");
    await finish();
    expect(setups()).toBe(2);
    expect(calls).not.toContain("set_spaces_enabled");
    // A choice made by the person is saved, even while the old one is unknown.
    const spaces = [...document.querySelectorAll("label")].find(label => label.textContent?.includes("Keep Personal and Work apart"))!.querySelector("input")!;
    await act(async () => spaces.click());
    await finish();
    expect(callsWithArgs.filter(call => call.command === "set_spaces_enabled").map(call => call.args)).toEqual([{ enabled: true }]);
  } finally {
    rejected = {};
    replies.get_spaces_state = saved;
    replies.get_status = status;
    delete replies.set_spaces_enabled;
  }
});

test("setup joins with the address and PIN that were reviewed", async () => {
  const answers: ((value: unknown) => void)[] = [];
  const details = { device_name: "Desk", expired: false, leaves_circle: false, other_circle_members: 0, circle: null };
  replies.get_status = { ...status, setup_completed: false };
  replies.pair_with_pin = "Desk";
  Object.defineProperty(replies, "pairing_join_details", { configurable: true, enumerable: true, get: () => new Promise(resolve => answers.push(resolve)) });
  try {
    await mount(<App />);
    await clickButton("Set up my devices");
    await clickButton("Can't find it? Use a PIN");
    const address = '.setup-pin input:not([inputmode="numeric"])';
    await type(address, "192.0.2.10:4242");
    await type('.setup-pin input[inputmode="numeric"]', "123456");
    const submit = () => act(async () => document.querySelector<HTMLButtonElement>('.setup-pin button[type="submit"]')!.click());
    await submit();
    // The answer is about what was typed before this change, so it is dropped.
    await type(address, "192.0.2.20:4242");
    await act(async () => { answers[0](details); await Bun.sleep(5); });
    expect(document.body.textContent).not.toContain("Join the device at");
    await submit();
    await act(async () => { answers[1](details); await Bun.sleep(5); });
    expect(document.body.textContent).toContain("Join the device at 192.0.2.20:4242?");
    await clickButton("Join");
    expect(JSON.stringify(callsWithArgs.filter(call => call.command === "pair_with_pin").map(call => call.args))).toContain("192.0.2.20:4242");
  } finally {
    delete replies.pairing_join_details;
    delete replies.pair_with_pin;
    replies.get_status = status;
  }
});

test("holding a shortcut opens or switches once, in the main window and in the Shelf", async () => {
  const press = (key: string, repeat: boolean, more: object) => act(async () => {
    const target = document.activeElement ?? document.body;
    target.dispatchEvent(new win.KeyboardEvent("keydown", { key, repeat, bubbles: true, cancelable: true, ...more }) as unknown as Event);
  });
  await mount(<App />);
  // The Team Inbox and the clip list each have a button that shows which one is open.
  const pressed = () => [...document.querySelectorAll('[aria-pressed="true"]')].map(button => button.textContent?.trim()).join("|");
  const closed = pressed();
  const teamInbox = { ctrlKey: true, shiftKey: true };
  await press("I", false, teamInbox);
  const opened = pressed();
  expect(opened).not.toBe(closed);
  for (let i = 0; i < 3; i++) await press("I", true, teamInbox);
  expect(pressed()).toBe(opened);

  await mount(<QuickOverlayHost />);
  await act(() => emit("unisync://overlay-open", { mode: "shelf", privacy_veil: false }));
  await act(async () => { await Bun.sleep(20); });
  const swap = { altKey: true, shiftKey: true };
  for (let i = 0; i < 3; i++) await press("V", true, swap);
  expect(calls).not.toContain("switch_quick_overlay_mode");
  await press("V", false, swap);
  expect(calls.filter(call => call === "switch_quick_overlay_mode")).toHaveLength(1);
});

test("a paste that fails after switching view does not bring the old view back", async () => {
  let fail!: (error: unknown) => void;
  replies.paste_item = new Promise((_, reject) => { fail = reject; });
  try {
    await mount(<QuickOverlayHost />);
    await act(() => emit("unisync://overlay-open", { mode: "shelf", privacy_veil: false }));
    await act(async () => { await Bun.sleep(20); });
    const press = (key: string, more: object = {}) => act(async () => {
      win.dispatchEvent(new win.KeyboardEvent("keydown", { key, cancelable: true, ...more }));
    });
    await press("Enter");
    expect(calls).toContain("paste_item");
    await press("V", { altKey: true, shiftKey: true });
    expect(calls).toContain("switch_quick_overlay_mode");
    await act(async () => { fail(new Error("no target")); await Bun.sleep(5); });
    expect(calls).not.toContain("open_quick_overlay");
  } finally {
    delete replies.paste_item;
  }
});

test("Enter in search copies the first result, and Backspace never removes a clip", async () => {
  replies.paste_item = clip;
  await mount(<App />);
  const search = document.querySelector<HTMLInputElement>('[aria-label="Search clipboard history"]')!;
  search.focus();
  const press = (key: string, ctrlKey = false) => act(async () => {
    search.dispatchEvent(new win.KeyboardEvent("keydown", { key, ctrlKey, bubbles: true, cancelable: true }) as unknown as Event);
  });
  await press("Backspace", true);
  await press("Delete");
  expect(document.getElementById("clip-sample")).not.toBeNull();
  await press("Enter");
  expect(callsWithArgs.find(call => call.command === "paste_item")?.args).toMatchObject({ itemId: "sample" });
  delete replies.paste_item;
});

test("Enter straight after typing in the main window never copies a clip from the list before", async () => {
  await mount(<App />);
  const search = document.querySelector<HTMLInputElement>('[aria-label="Search clipboard history"]')!;
  search.focus();
  try {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: false, configurable: true });
    Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")!.set!.call(search, "meeting");
    search.dispatchEvent(new win.Event("input", { bubbles: true }) as unknown as Event);
    await Promise.resolve();
    search.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }) as unknown as Event);
    await Bun.sleep(20);
    expect(calls).not.toContain("paste_item");
  } finally {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true, configurable: true });
  }
});

const otpInfo = { code: "482913", normalized_code: "482913", service_name: "GitHub", channel: "clipboard", confidence: 1 };

test("the main window copies the whole text of a note with a code, and refuses an expired clip", async () => {
  const previous = replies.search_items_page;
  const text = "Notes for Monday. The door code is 482913, ask at the desk.";
  const show = (more: object) => {
    replies.search_items_page = { items: [{ ...clip, id: "note", preview_text: text, ...more }], next_cursor: null, has_more: false, total_count: 1 };
  };
  const enter = (shiftKey = false) => act(async () => {
    const search = document.querySelector<HTMLInputElement>('[aria-label="Search clipboard history"]')!;
    search.focus();
    search.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Enter", shiftKey, bubbles: true, cancelable: true }) as unknown as Event);
    await Bun.sleep(5);
  });
  const copies = () => callsWithArgs.filter(call => call.command === "paste_item").map(call => call.args);
  replies.paste_item = clip;
  try {
    // The badge is live, then has run out. Neither says anything about the note itself.
    for (const badge of [Date.now() + 60_000, Date.now() - 60_000]) {
      show({ otp_info: { ...otpInfo, badge_expires_at_ms: badge } });
      callsWithArgs.length = 0;
      await mount(<div />);
      await mount(<App />);
      await enter();
      await enter(true);
      expect(copies()).toEqual([
        { itemId: "note", plainTextOnly: false, autoPaste: false, promote: true },
        { itemId: "note", plainTextOnly: true, autoPaste: false, promote: true },
      ]);
    }
    // This clip runs out while it is on screen.
    show({ otp_info: otpInfo, expires_at_ms: Date.now() + 400 });
    callsWithArgs.length = 0;
    await mount(<div />);
    await mount(<App />);
    expect(Boolean(document.getElementById("clip-note"))).toBe(true);
    await act(async () => { await Bun.sleep(450); });
    await enter();
    expect(document.body.textContent).toContain("Couldn't copy clip");
    expect(document.body.textContent).toContain("It has expired.");
    expect(copies()).toEqual([]);
    expect(calls).not.toContain("copy_otp_item");
  } finally {
    replies.search_items_page = previous;
    delete replies.paste_item;
  }
});

test("cutting several clips leaves an expired one out and says so", async () => {
  const previous = replies.search_items_page;
  const live = [{ ...clip, id: "a", preview_text: "first" }, { ...clip, id: "b", preview_text: "second 482913", otp_info: { ...otpInfo, badge_expires_at_ms: Date.now() - 1 } }];
  const expired = { ...clip, id: "old", preview_text: "Your code is 111222", otp_info: otpInfo, expires_at_ms: Date.now() - 1 };
  replies.search_items_page = { items: [...live, expired], next_cursor: null, has_more: false, total_count: 3 };
  const notices: string[] = [];
  let refreshes = 0;
  let history!: ReturnType<typeof useHistory>;
  const refresh = () => { refreshes += 1; };
  const notify = (title: string) => { notices.push(title); };
  const confirm = () => {};
  function Harness() {
    history = useHistory({ enabled: true, version: 0, localOnly: false, nativeClipboard: true, refresh, notify, confirm });
    return null;
  }
  const cut = (items: unknown[]) => act(async () => { history.actions.remove(items as Parameters<typeof history.actions.remove>[0], true); await Bun.sleep(5); });
  try {
    await mount(<Harness />);
    await cut([expired]);
    expect(notices).toEqual(["Couldn't cut clip"]);
    expect(calls).not.toContain("paste_item");
    await cut([...live, expired]);
    expect(callsWithArgs.filter(call => call.command === "copy_value").map(call => (call.args as { value: string }).value)).toEqual(["first\nsecond 482913"]);
    expect(notices).toEqual(["Couldn't cut clip", "1 expired clip was left out"]);
    expect(refreshes).toBe(2);
    expect(history.items.map(item => item.id)).toEqual(["old"]);
  } finally {
    replies.search_items_page = previous;
  }
});

test("holding Enter or Delete acts once and never reaches the next clip", async () => {
  const previous = replies.search_items_page;
  replies.search_items_page = { items: [clip, { ...clip, id: "next" }, { ...clip, id: "third" }], next_cursor: null, has_more: false, total_count: 3 };
  let finish!: (value: unknown) => void;
  replies.paste_item = new Promise(resolve => { finish = resolve; });
  try {
    await mount(<App />);
    const press = (key: string, repeat: boolean) => act(async () => {
      document.body.dispatchEvent(new win.KeyboardEvent("keydown", { key, repeat, bubbles: true, cancelable: true }) as unknown as Event);
    });
    await press("Enter", false);
    await press("Enter", true);
    // A second press waits for the first copy.
    await press("Enter", false);
    expect(calls.filter(call => call === "paste_item")).toHaveLength(1);
    await act(async () => finish(clip));
    await press("Delete", false);
    for (let i = 0; i < 5; i++) await press("Delete", true);
    await act(async () => { await Bun.sleep(20); });
    expect(Boolean(document.getElementById("clip-sample"))).toBe(false);
    expect(document.getElementById("clip-next")).not.toBeNull();
    expect(document.getElementById("clip-third")).not.toBeNull();
  } finally {
    replies.search_items_page = previous;
    delete replies.paste_item;
  }
});

test("a slow overlay paste runs once and leaves a later opening alone", async () => {
  const finish: ((value: unknown) => void)[] = [];
  const fail: ((error: unknown) => void)[] = [];
  Object.defineProperty(replies, "paste_item", { configurable: true, enumerable: true, get: () => new Promise((resolve, reject) => { finish.push(resolve); fail.push(reject); }) });
  try {
    await mount(<QuickOverlayHost />);
    const open = () => act(() => emit("unisync://overlay-open", { mode: "stack", privacy_veil: false }));
    const enter = (repeat = false) => act(async () => {
      win.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Enter", repeat, cancelable: true }));
    });
    await open();
    await act(async () => { await Bun.sleep(20); });
    await enter(); await enter(true); await enter();
    expect(finish).toHaveLength(1);
    // The window is opened again before the first paste answers, so that answer must not touch it.
    await open();
    await act(async () => { finish[0](null); await Bun.sleep(5); });
    expect(calls).not.toContain("hide_quick_overlay");
    await enter();
    expect(finish).toHaveLength(2);
    await open();
    await act(async () => { fail[1](new Error("no target")); await Bun.sleep(5); });
    expect(calls).not.toContain("open_quick_overlay");
    await enter();
    await act(async () => { finish[2](null); await Bun.sleep(5); });
    expect(calls.filter(call => call === "hide_quick_overlay")).toHaveLength(1);
  } finally {
    delete replies.paste_item;
  }
});

for (const outcome of ["finishes", "fails"]) {
  test(`a paste that ${outcome} after the other overlay window took over leaves that window alone`, async () => {
    let settle!: () => void;
    replies.paste_item = new Promise((resolve, reject) => {
      settle = () => outcome === "finishes" ? resolve(null) : reject(new Error("no target"));
    });
    try {
      await mount(<QuickOverlayHost />);
      await act(() => emit("unisync://overlay-open", { mode: "stack", privacy_veil: false }));
      await act(async () => { await Bun.sleep(20); });
      await act(async () => {
        win.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Enter", cancelable: true }));
      });
      expect(calls).toContain("paste_item");
      await act(() => emit("unisync://overlay-replaced", null));
      await act(async () => { settle(); await Bun.sleep(5); });
      expect(calls).not.toContain("hide_quick_overlay");
      expect(calls).not.toContain("open_quick_overlay");
    } finally {
      delete replies.paste_item;
    }
  });
}

test("a click or Enter on a shortened Team text saves nothing, and the named action does", async () => {
  replies.list_team_inbox = [{
    team_circle_id: teamA.team_circle_id, team_circle_name: "Alpha", dispatch_id: "received",
    sender_display_name: "Ana", received_at_ms: Date.now(), items: [{
      team_item_id: "long", primary_type: "Text", preview_text: "a".repeat(160), marked_sensitive: false,
      received_at_ms: Date.now(), total_size_bytes: 900,
    }],
  }];
  replies.promote_team_item = "saved";
  try {
    await mount(<QuickOverlayHost />);
    await act(() => emit("unisync://overlay-open", { mode: "shelf", privacy_veil: false }));
    await act(async () => document.querySelector<HTMLButtonElement>(".team-tab")!.click());
    const card = document.querySelector<HTMLElement>('[data-clip-id="long"]')!;
    await act(async () => { card.focus(); card.click(); });
    await act(async () => { win.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Enter", cancelable: true })); });
    expect(calls.filter(call => ["promote_team_item", "paste_item", "copy_value"].includes(call))).toEqual([]);
    expect(document.body.textContent).toContain("choose Save and copy all");
    await act(async () => { card.dispatchEvent(new win.MouseEvent("contextmenu", { bubbles: true }) as unknown as Event); });
    await act(async () => [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find(entry => entry.textContent?.includes("Save and copy all"))!.click());
    await act(async () => { await Bun.sleep(5); });
    expect(calls.filter(call => ["promote_team_item", "paste_item"].includes(call))).toEqual(["promote_team_item", "paste_item"]);
  } finally {
    delete replies.list_team_inbox;
    delete replies.promote_team_item;
  }
});

test("Quick Shelf shows the chosen team save space and keeps saved labels tied to the saved clip", async () => {
  const previous = replies.get_spaces_state;
  replies.get_spaces_state = { enabled: true, active_scope: "personal", work_safe: false, device_roles: {}, routing_rules: [] };
  const teamItem = { primary_type: "Text", preview_text: "Relayed text", received_at_ms: Date.now(), total_size_bytes: 12 };
  replies.list_team_inbox = [{
    team_circle_id: teamA.team_circle_id, team_circle_name: "Alpha", dispatch_id: "received", sender_display_name: "Ana",
    items: [
      { ...teamItem, team_item_id: "saved", promoted_paste_id: "personal-clip", promoted_space_id: "personal" },
      { ...teamItem, team_item_id: "short" },
      { ...teamItem, team_item_id: "long", preview_text: "a".repeat(160), total_size_bytes: 900 },
    ],
  }];
  replies.promote_team_item = "workspace-clip";
  try {
    await openOverlay("shelf");
    await act(async () => document.querySelector<HTMLButtonElement>(".qs-space-btn.personal")!.click());
    expect(document.querySelector(".qs-space-btn.both")).not.toBeNull();
    await act(async () => document.querySelector<HTMLButtonElement>(".team-tab")!.click());
    const destination = document.querySelector<HTMLSelectElement>(".qs-row3 select")!;
    expect(destination.value).toBe("personal");
    await act(async () => {
      destination.value = "work";
      destination.dispatchEvent(new win.Event("change", { bubbles: true }) as unknown as Event);
    });

    const cardButton = (id: string) => document.querySelector<HTMLButtonElement>(`[data-clip-id="${id}"] footer button`)!;
    expect(cardButton("saved").textContent?.trim()).toBe("Saved to Personal");
    expect(cardButton("short").textContent?.trim()).toBe("Save to Work");
    await act(async () => cardButton("short").click());
    expect(document.body.textContent).toContain("Saved to Work");

    const long = document.querySelector('[data-clip-id="long"]')!;
    await act(async () => long.dispatchEvent(new win.MouseEvent("contextmenu", { bubbles: true }) as unknown as Event));
    const copyAll = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')]
      .find(entry => entry.textContent?.includes("Save to Work and copy all"));
    expect(copyAll).toBeDefined();
    await act(async () => copyAll!.click());
    expect(callsWithArgs.filter(call => call.command === "promote_team_item")).toEqual([
      { command: "promote_team_item", args: { teamItemId: "short", targetSpace: "work" } },
      { command: "promote_team_item", args: { teamItemId: "long", targetSpace: "work" } },
    ]);
    expect(document.body.textContent).toContain("Saved to Work and copied");

    const choosePersonal = async () => {
      const picker = document.querySelector<HTMLSelectElement>(".qs-row3 select")!;
      await act(async () => {
        picker.value = "personal";
        picker.dispatchEvent(new win.Event("change", { bubbles: true }) as unknown as Event);
      });
      expect(cardButton("short").textContent?.trim()).toBe("Save to Personal");
    };
    await choosePersonal();
    await act(async () => document.querySelector<HTMLButtonElement>(".qs-space-btn.both")!.click());
    await act(async () => document.querySelector<HTMLButtonElement>(".team-tab")!.click());
    expect(cardButton("short").textContent?.trim()).toBe("Save to Work");

    await choosePersonal();
    await act(() => emit("unisync://overlay-open", { mode: "shelf", initial_space: "work", privacy_veil: false }));
    if (!document.querySelector(".team-tab.on")) {
      await act(async () => document.querySelector<HTMLButtonElement>(".team-tab")!.click());
    }
    expect(cardButton("short").textContent?.trim()).toBe("Save to Work");
  } finally {
    replies.get_spaces_state = previous;
    delete replies.list_team_inbox;
    delete replies.promote_team_item;
  }
});

test("sending from the overlay does not reuse an earlier teammate shortcut", async () => {
  const other = { ...clip, id: "other", preview_text: "another clip" };
  const previous = replies.search_items_page;
  replies.search_items_page = { items: [clip, other], next_cursor: null, has_more: false, total_count: 2 };
  replies.list_team_circles = [{
    ...teamA, status: "active", expires_at_ms: null,
    members: teamA.members.map(member => ({ ...member, is_self: false, color_slot: 1 })),
  }];
  const chosen = () => [...document.querySelectorAll("button")].some(b => b.textContent?.trim() === "Send to 1 device");
  try {
    await mount(<App />);
    await act(async () => document.querySelector<HTMLButtonElement>('[title="Send to Ana"]')!.click());
    expect(chosen()).toBe(true);
    await act(() => emit("unisync://open-team-dispatch", { itemIds: [other.id] }));
    expect(document.querySelector('[role="dialog"]')).not.toBeNull();
    expect(chosen()).toBe(false);
  } finally {
    replies.search_items_page = previous;
    delete replies.list_team_circles;
  }
});

test("Quick Shelf saves a team item once when Save is pressed again before it finishes", async () => {
  replies.list_team_inbox = [{
    team_circle_id: teamA.team_circle_id, team_circle_name: "Alpha", dispatch_id: "received", sender_display_name: "Ana",
    items: ["one", "two"].map(id => ({ team_item_id: id, primary_type: "Text", preview_text: "Relayed text", received_at_ms: Date.now(), total_size_bytes: 12 })),
  }];
  replies.promote_team_item = "saved";
  const save = (id: string) => document.querySelector<HTMLButtonElement>(`[data-clip-id="${id}"] footer button`)!.click();
  const saved = () => callsWithArgs.filter(call => call.command === "promote_team_item")
    .map(call => (call.args as { teamItemId: string }).teamItemId);
  try {
    await openOverlay("shelf");
    await act(async () => document.querySelector<HTMLButtonElement>(".team-tab")!.click());
    await act(async () => { save("one"); save("one"); save("two"); });
    expect(saved()).toEqual(["one", "two"]);
  } finally {
    delete replies.list_team_inbox;
    delete replies.promote_team_item;
  }
});

test("Quick Shelf leaves arrows and letters to the focused save space list", async () => {
  const previous = replies.get_spaces_state;
  replies.get_spaces_state = { enabled: true, active_scope: "personal", work_safe: false, device_roles: {}, routing_rules: [] };
  replies.list_team_inbox = [{
    team_circle_id: teamA.team_circle_id, team_circle_name: "Alpha", dispatch_id: "received", sender_display_name: "Ana",
    items: [{ team_item_id: "short", primary_type: "Text", preview_text: "Relayed text", received_at_ms: Date.now(), total_size_bytes: 12 }],
  }];
  try {
    const search = await openOverlay("shelf");
    await act(async () => document.querySelector<HTMLButtonElement>(".team-tab")!.click());
    const destination = document.querySelector<HTMLSelectElement>(".qs-row3 select")!;
    destination.focus();
    for (const key of ["ArrowDown", "ArrowUp", "w"]) {
      expect((await press(key, {}, destination)).defaultPrevented).toBe(false);
      expect(document.activeElement === destination).toBe(true);
    }
    expect(search.value).toBe("");
  } finally {
    replies.get_spaces_state = previous;
    delete replies.list_team_inbox;
  }
});

test("the delivery dialog keeps its clip and closes when that clip is gone", async () => {
  const previous = replies.search_items_page;
  const newer = { ...clip, id: "newer", preview_text: "newer clip", created_ms: Date.now() + 1000, updated_ms: Date.now() + 1000 };
  try {
    await mount(<App />);
    await act(async () => document.querySelector<HTMLButtonElement>(".meta-link")!.click());
    const dialog = () => [...document.querySelectorAll('[role="dialog"]')].find(d => d.textContent?.includes("private clip"));
    expect(Boolean(dialog())).toBe(true);
    const reload = async (items: unknown[]) => {
      replies.search_items_page = { items, next_cursor: null, has_more: false, total_count: items.length };
      await act(() => emit("unisync://picker-shown", "standard"));
      await act(async () => { await Bun.sleep(400); });
    };
    await reload([newer, clip]);
    expect(document.getElementById("clip-newer")).not.toBeNull();
    expect(Boolean(dialog())).toBe(true);
    await reload([newer]);
    expect(Boolean(document.getElementById("clip-sample"))).toBe(false);
    expect(Boolean(document.querySelector('[role="dialog"]'))).toBe(false);
  } finally {
    replies.search_items_page = previous;
  }
});

test("Delete leaves the clip alone while a toolbar button has focus", async () => {
  await mount(<App />);
  const button = document.querySelector<HTMLButtonElement>(".fchip")!;
  button.focus();
  await act(async () => {
    button.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Delete", bubbles: true, cancelable: true }) as unknown as Event);
  });
  expect(document.getElementById("clip-sample")).not.toBeNull();
});

test("a paused capture is shown in the main window and can be resumed there", async () => {
  replies.get_status = { ...status, capture_enabled: false };
  try {
    await mount(<App />);
    expect(document.querySelector("footer")?.textContent).toContain("Capture paused");
    await clickButton("Resume");
    expect(callsWithArgs).toContainEqual({ command: "set_capture_enabled", args: { enabled: true } });
  } finally {
    replies.get_status = status;
  }
});

test("a verification code stays hidden in the list and heading until it is asked for", async () => {
  const previous = replies.search_items_page;
  const code = {
    ...clip, id: "code", preview_text: "Your code is 392674", expires_at_ms: Date.now() + 60_000,
    otp_info: { service_name: "Sample Bank", code: "392674", normalized_code: "392674", channel: "Sms", confidence: 1 },
  };
  replies.search_items_page = { items: [code], next_cursor: null, has_more: false, total_count: 1 };
  replies.get_otp_config = { ...DEFAULT_OTP_CONFIG, mask_by_default: true };
  try {
    await mount(<App />);
    expect(document.getElementById("clip-code")?.textContent).toContain("Sample Bank");
    expect(document.body.textContent?.replace(/\s/g, "")).not.toContain("392674");
  } finally {
    replies.search_items_page = previous;
    replies.get_otp_config = DEFAULT_OTP_CONFIG;
  }
});

test("incoming Team approval requires choosing an eligible circle before adding anyone", async () => {
  const previous = replies.team_activity;
  replies.list_team_circles = [teamA, { ...teamB, join_policy: "locked" }];
  replies.team_activity = { waiting: [], offers: [], requests: [{
    request_id: "ask", device_name: "Nearby Mac", display_name: "Alex",
    verification_code: "123456", team_circle_id: "0".repeat(32),
  }] };
  try {
    await mount(<App />);
    const select = document.querySelector<HTMLSelectElement>('[aria-label="Choose a team"]')!;
    expect(select.textContent).toContain("Alpha");
    expect(select.textContent).not.toContain("Beta");
    expect(select.textContent).toContain("Create a new team");
    await clickButton("Add to team");
    expect(responses).toEqual([]);
    await act(async () => {
      select.value = teamA.team_circle_id;
      select.dispatchEvent(new win.Event("change", { bubbles: true }) as unknown as Event);
    });
    await clickButton("Add to team");
    expect(responses).toEqual([{ requestId: "ask", approve: true, verificationCode: "123456", teamCircleId: teamA.team_circle_id }]);
    expect(calls).not.toContain("respond_to_nearby_pairing");
  } finally {
    replies.team_activity = previous;
    delete replies.list_team_circles;
  }
});

test("Teams includes empty circles, their people and devices, and only their own incoming shares", async () => {
  const previous = replies.team_activity;
  replies.list_team_circles = [teamA, teamB];
  replies.team_activity = { waiting: [], requests: [], offers: [{
    dispatch_id: "offer-B", team_circle_id: teamB.team_circle_id, team_circle_name: "Beta",
    sender_display_name: "Bill", sender_device_name: "Bill’s phone", items: [{}],
  }] };
  try {
    await mount(<App />);
    await act(async () => document.querySelector<HTMLButtonElement>('[aria-label^="Teams"]')!.click());
    await clickButton("People (1)");
    expect(document.body.textContent).toContain("Ana’s phone");
    expect(document.body.textContent).not.toContain("Bill’s phone");
    const select = document.querySelector<HTMLSelectElement>('[aria-label="Active team"]')!;
    await act(async () => {
      select.value = teamB.team_circle_id;
      select.dispatchEvent(new win.Event("change", { bubbles: true }) as unknown as Event);
    });
    expect(document.body.textContent).not.toContain("Ana’s phone");
    expect(document.body.textContent).toContain("Bill’s phone");
    expect(calls).not.toContain("respond_team_offer");
    await clickButton("Accept");
    expect(responses).toEqual([{ dispatchId: "offer-B", action: "accept_all", acceptedItemIds: null, autoAcceptSender: false }]);
    expect(calls).not.toContain("promote_team_item");
  } finally {
    replies.team_activity = previous;
    delete replies.list_team_circles;
  }
});

test("choosing Teams on a personal pairing prompt declines history access first", async () => {
  replies.get_status = { ...status, nearby_pairing: {
    incoming: true, request_id: "personal", device_name: "Other Mac", platform: "macOS", verification_code: "123456",
  } };
  try {
    await mount(<App />);
    expect(document.body.textContent).toContain("including past items");
    await clickButton("Invite to Teams instead");
    expect(responses).toEqual([{ requestId: "personal", approve: false }]);
    expect(document.querySelector('[aria-label="Team setup"]')).toBeTruthy();
    expect(calls).not.toContain("create_team_circle");
    expect(calls).not.toContain("respond_team_nearby_join");
  } finally {
    replies.get_status = status;
  }
});

test("the requesting device confirms the code before pairing goes on", async () => {
  const prompt = {
    incoming: false, request_id: "mine", device_name: "Desk", platform: "macOS", verification_code: "123456", approved: false,
  };
  replies.get_status = { ...status, nearby_pairing: prompt };
  try {
    await mount(<App />);
    const dialog = document.querySelector('[aria-label="Confirm pairing"]')!;
    expect(dialog.querySelector('[aria-label="Verification code 1 2 3 4 5 6"]')).toBeTruthy();
    expect(dialog.textContent).not.toContain("Invite to Teams instead");
    await clickButton("Sync my history");
    expect(responses).toEqual([{ requestId: "mine", approve: true }]);
  } finally {
    replies.get_status = status;
  }
});

test("an expired pairing request hides its code and can't be approved", async () => {
  replies.get_status = { ...status, nearby_pairing: {
    incoming: true, request_id: "late", device_name: "Desk", platform: "macOS", verification_code: "123456",
    expires_at_ms: Date.now() - 1000, approved: false,
  } };
  try {
    await mount(<App />);
    const dialog = document.querySelector('[aria-label="Incoming pairing request"]')!;
    expect(dialog.querySelectorAll(".flap-digit").length).toBe(0);
    expect(dialog.textContent).toContain("This request has expired");
    expect([...dialog.querySelectorAll("button")].find(b => b.textContent?.includes("Sync my history"))?.disabled).toBe(true);
  } finally {
    replies.get_status = status;
  }
});

test("an expired PIN or QR code is neither shown nor copied", async () => {
  const offer = { mode: "Pin6", pin6: "482913", qr_uri: "unisync://pair/v1/x", expires_at_ms: Date.now() + 2100, listen_addr: "192.0.2.10:4242" };
  replies.start_pairing_acceptor = offer;
  const notices: string[] = [];
  try {
    await mount(<PairDeviceModal open onClose={() => {}} status={status as unknown as StatusDto} nearby={[]}
      onRefreshNearby={async () => {}} onOpenTeamJoin={() => {}} notify={title => notices.push(title)}
      run={async task => { await task(); return true; }} />);
    await clickButton("Show PIN / QR");
    await act(async () => { await Bun.sleep(20); });
    expect(document.querySelectorAll(".flap-digit").length).toBe(6);
    // The next offer is out of date as well, so nothing valid can be on screen.
    replies.start_pairing_acceptor = { ...offer, expires_at_ms: Date.now() - 1 };
    await act(async () => { await Bun.sleep(3300); });
    expect(document.querySelectorAll(".flap-digit").length).toBe(0);
    expect(document.body.textContent).not.toContain("Copy PIN");
    expect(calls).not.toContain("copy_value");
  } finally {
    delete replies.start_pairing_acceptor;
  }
});

test("a device that used the PIN or QR code is named without an empty code", async () => {
  replies.get_status = { ...status, nearby_pairing: {
    incoming: true, request_id: "joiner", device_name: "Tablet", platform: "Android", verification_code: "", approved: false,
  } };
  try {
    await mount(<App />);
    const dialog = document.querySelector('[aria-label="Incoming pairing request"]')!;
    expect(dialog.textContent).toContain("Is Tablet your own device?");
    expect(dialog.textContent).toContain("used your PIN or QR code");
    expect(dialog.querySelector(".split-flap-row")).toBeNull();
  } finally {
    replies.get_status = status;
  }
});

test("a pairing link is joined only after the device and the change are confirmed", async () => {
  replies.pairing_join_details = {
    device_name: "Desk", expired: false, leaves_circle: true, other_circle_members: 2, circle: "abc",
  };
  replies.pair_with_qr_uri = "Desk";
  try {
    await mount(<PairDeviceModal open onClose={() => {}} status={status as unknown as StatusDto} nearby={[]}
      onRefreshNearby={async () => {}} onOpenTeamJoin={() => {}} notify={() => {}}
      run={async task => { await task(); return true; }} />);
    await clickButton("Enter PIN / Link");
    await clickButton("Pairing Link");
    const input = document.querySelector<HTMLInputElement>('[aria-label="Pairing link"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")!.set!.call(input, "unisync://pair/v1/x");
      input.dispatchEvent(new win.Event("input", { bubbles: true }) as unknown as Event);
    });
    await clickButton("Continue");
    expect(calls).not.toContain("pair_with_qr_uri");
    expect(document.body.textContent).toContain("Join “Desk”?");
    expect(document.body.textContent).toContain("stop syncing with 2 other devices");
    await clickButton("Leave and join");
    expect(callsWithArgs.find(c => c.command === "pair_with_qr_uri")?.args)
      .toEqual({ uri: "unisync://pair/v1/x", replaceCircle: true, circle: "abc" });
  } finally {
    delete replies.pairing_join_details;
    delete replies.pair_with_qr_uri;
  }
});

test("only the pairing link that was reviewed is joined, and a changed or closed form drops the review", async () => {
  const answers: ((value: unknown) => void)[] = [];
  const details = (device_name: string) => ({ device_name, expired: false, leaves_circle: false, other_circle_members: 0, circle: null });
  Object.defineProperty(replies, "pairing_join_details", { configurable: true, enumerable: true, get: () => new Promise(resolve => answers.push(resolve)) });
  replies.pair_with_qr_uri = "Desk";
  const modal = (open: boolean) => <PairDeviceModal open={open} onClose={() => {}} status={status as unknown as StatusDto} nearby={[]}
    onRefreshNearby={async () => {}} onOpenTeamJoin={() => {}} notify={() => {}}
    run={async task => { await task(); return true; }} />;
  const answer = (index: number, name: string) => act(async () => { answers[index](details(name)); await Bun.sleep(5); });
  const reviewing = () => Boolean(document.body.textContent?.includes("Join “"));
  const link = '[aria-label="Pairing link"]';
  try {
    await mount(modal(true));
    await clickButton("Enter PIN / Link");
    await clickButton("Pairing Link");
    await type(link, "unisync://pair/v1/first");
    await clickButton("Continue");
    await type(link, "unisync://pair/v1/second");
    await answer(0, "First");
    expect(reviewing()).toBe(false);
    await clickButton("Continue");
    await mount(modal(false));
    await answer(1, "Second");
    await mount(modal(true));
    expect(reviewing()).toBe(false);
    if (!document.querySelector(link)) {
      await clickButton("Enter PIN / Link");
      await clickButton("Pairing Link");
    }
    await type(link, "unisync://pair/v1/second");
    await clickButton("Continue");
    await answer(2, "Second");
    expect(document.body.textContent).toContain("Join “Second”?");
    await clickButton("Join");
    expect(callsWithArgs.filter(call => call.command === "pair_with_qr_uri").map(call => (call.args as { uri: string }).uri))
      .toEqual(["unisync://pair/v1/second"]);
  } finally {
    delete replies.pairing_join_details;
    delete replies.pair_with_qr_uri;
  }
});

test("declining a withdrawn request leaves no approval error behind", async () => {
  const previous = replies.team_activity;
  replies.team_activity = { waiting: [], offers: [], requests: [{
    request_id: "withdrawn", device_name: "Nearby Mac", display_name: "Alex",
    verification_code: "104 278", team_circle_id: "0".repeat(32),
  }] };
  interruptApproval = true;
  try {
    await mount(<App />);
    await clickButton("Decline");
    expect(document.querySelector('[aria-label="Team request"]')).toBeNull();
    expect(responses[0]).toMatchObject({ requestId: "withdrawn", approve: false });
    expect(document.body.textContent).not.toContain("Couldn’t complete this request");
    expect(document.body.textContent).not.toContain("Couldn’t decline");
  } finally {
    replies.team_activity = previous;
  }
});

test("an interrupted approval stays visible after the native request closes", async () => {
  const previous = replies.team_activity;
  replies.list_team_circles = [teamA];
  replies.team_activity = { waiting: [], offers: [], requests: [{
    request_id: "interrupted", device_name: "Nearby Mac", display_name: "Alex",
    verification_code: "104 278", team_circle_id: teamA.team_circle_id,
  }] };
  interruptApproval = true;
  try {
    await mount(<App />);
    await clickButton("Add to team");
    expect(document.querySelector('[aria-label="Team request"]')).toBeNull();
    expect(document.body.textContent).toContain("Couldn’t complete this request");
    expect(document.body.textContent).not.toContain("Guest disconnected");
  } finally {
    replies.team_activity = previous;
    delete replies.list_team_circles;
  }
});

test("the completed request selects the host’s circle even if another appeared first", async () => {
  const previous = replies.team_activity;
  replies.list_team_circles = [];
  replies.team_activity = { requests: [], offers: [], waiting: [{
    request_id: "waiting", peer_device_id: "ana-phone", device_name: "Ana’s phone",
    verification_code: "123456", team_circle_id: "0".repeat(32),
  }] };
  try {
    await mount(<App />);
    replies.list_team_circles = [teamB, teamA];
    replies.team_activity = { waiting: [], requests: [], offers: [] };
    await act(async () => { await emit("unisync://teams-changed"); });
    expect(document.body.textContent).toContain("Joined Alpha.");
    expect(document.body.textContent).not.toContain("Joined Beta.");
  } finally {
    replies.team_activity = previous;
    delete replies.list_team_circles;
  }
});

test("cancelling a Team request clears the wait without a failure message", async () => {
  const previous = replies.team_activity;
  replies.team_activity = { requests: [], offers: [], waiting: [{
    request_id: "cancel", device_name: "Nearby Mac", verification_code: "123456",
  }] };
  try {
    await mount(<App />);
    expect(document.body.textContent).toContain("Waiting for Nearby Mac");
    replies.team_activity = { waiting: [], requests: [], offers: [] };
    await clickButton("Cancel");
    expect(responses).toEqual([{ requestId: "cancel", approve: false }]);
    expect(document.body.textContent).toContain("Request cancelled.");
    expect(document.body.textContent).not.toContain("Request ended.");
  } finally {
    replies.team_activity = previous;
  }
});

test("the host can create a new circle while approving a Team-only request", async () => {
  const previous = replies.team_activity;
  replies.respond_team_nearby_join = teamA.team_circle_id;
  replies.team_activity = { waiting: [], offers: [], requests: [{
    request_id: "new", device_name: "Nearby Mac", display_name: "Alex",
    verification_code: "104 278", team_circle_id: "0".repeat(32),
  }] };
  try {
    await mount(<App />);
    const select = document.querySelector<HTMLSelectElement>('[aria-label="Choose a team"]')!;
    await act(async () => {
      select.value = "new";
      select.dispatchEvent(new win.Event("change", { bubbles: true }) as unknown as Event);
    });
    await clickButton("Create and add");
    expect(calls).not.toContain("create_team_circle");
    const input = document.querySelector<HTMLInputElement>('[aria-label="New team name"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")!.set!.call(input, "Alpha");
      input.dispatchEvent(new win.Event("input", { bubbles: true }) as unknown as Event);
    });
    await clickButton("Create and add");
    expect(calls).not.toContain("create_team_circle");
    expect(responses).toEqual([{
      requestId: "new", approve: true, verificationCode: "104 278", teamCircleId: null, newCircleName: "Alpha",
    }]);
    expect(calls).not.toContain("respond_to_nearby_pairing");
  } finally {
    replies.team_activity = previous;
    delete replies.respond_team_nearby_join;
  }
});

test("private incoming items require confirmation, and remain hidden until revealed", async () => {
  const previous = replies.team_activity;
  replies.list_team_circles = [teamA];
  replies.team_activity = { waiting: [], requests: [], offers: [{
    dispatch_id: "private", team_circle_id: teamA.team_circle_id, team_circle_name: "Alpha",
    sender_display_name: "Ana", sender_device_name: "Phone", has_sensitive_items: true, items: [{}],
  }] };
  replies.list_team_inbox = [{
    team_circle_id: teamA.team_circle_id, team_circle_name: "Alpha", dispatch_id: "received",
    note: "hidden note", received_at_ms: Date.now(), items: [{
      team_item_id: "received-item", primary_type: "Text", preview_text: "hidden text",
      marked_sensitive: true, received_at_ms: Date.now(), total_size_bytes: 11,
    }],
  }];
  try {
    await mount(<App />);
    await act(async () => document.querySelector<HTMLButtonElement>('[aria-label^="Teams"]')!.click());
    await clickButton("Accept");
    expect(responses).toEqual([]);
    await clickButton("Accept anyway");
    expect(responses).toHaveLength(1);
    expect(document.body.textContent).not.toContain("hidden note");
    expect(document.body.textContent).not.toContain("hidden text");
    expect(document.body.textContent).not.toContain("Copy Preview");
    await clickButton("Save all");
    expect(calls).not.toContain("promote_team_item");
    await clickButton("Reveal item");
    expect(document.body.textContent).toContain("hidden text");
    expect(document.body.textContent).toContain("hidden note");
    expect(document.body.textContent).not.toContain("Verified");
  } finally {
    replies.team_activity = previous;
    delete replies.list_team_circles;
    delete replies.list_team_inbox;
  }
});

test("transparent overlay windows mark data-surface=transparent and styles.css binds transparent html/body background", async () => {
  const styles = readFileSync(resolve(import.meta.dir, "../src/styles.css"), "utf8");
  expect(styles).toMatch(
    /html\[data-surface="transparent"\],\s*html\[data-surface="transparent"\]\s+body[\s\S]*?background:\s*transparent\s*!important;/,
  );
  const mainEntry = readFileSync(resolve(import.meta.dir, "../src/main.tsx"), "utf8");
  expect(mainEntry).toContain('document.documentElement.dataset.surface = "transparent"');

  await mount(<AmbientHudWindow />);
  expect(document.documentElement.dataset.window).toBe("ambient-hud");
  expect(document.documentElement.dataset.surface).toBe("transparent");

  await mount(<OtpPillWindow />);
  expect(document.documentElement.dataset.window).toBe("otp-pill");
  expect(document.documentElement.dataset.surface).toBe("transparent");
});

async function press(key: string, options: KeyboardEventInit = {}, target: EventTarget = document.activeElement ?? document.body) {
  const event = new win.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...options }) as unknown as KeyboardEvent;
  await act(async () => { target.dispatchEvent(event); await Bun.sleep(5); });
  return event;
}
const lastCopy = Date.now();
const clips = [
  { ...clip, id: "newest", preview_text: "newest note", copied_ms: lastCopy, updated_ms: lastCopy },
  { ...clip, id: "meeting", preview_text: "meeting notes", copied_ms: lastCopy - 1000, updated_ms: lastCopy - 1000 },
  // A recent pin/undo on the oldest match must not change which item Enter pastes.
  { ...clip, id: "older", preview_text: "\n\n  older meeting\nsecond line", copied_ms: lastCopy - 2000, updated_ms: lastCopy + 1000 },
];
async function openOverlay(mode: "shelf" | "stack", more: object = {}) {
  await mount(<QuickOverlayHost />);
  await act(async () => { await emit("unisync://overlay-open", { mode, privacy_veil: false, can_auto_paste: true, ...more }); await Bun.sleep(20); });
  return document.querySelector<HTMLInputElement>('input[type="text"], input[type="search"]')!;
}
const pasted = () => callsWithArgs.filter(call => call.command === "paste_item").map(call => (call.args as { itemId: string }).itemId);

for (const mode of ["shelf", "stack"] as const) {
  test(`${mode}: asks for the Mac paste permission only when it is missing`, async () => {
    await openOverlay(mode, { can_auto_paste: false, needs_paste_permission: false });
    expect(document.body.textContent).not.toContain("Turn on pasting");
    await openOverlay(mode, { can_auto_paste: false, needs_paste_permission: true });
    expect(document.body.textContent).toContain("Turn on pasting");
  });

  test(`${mode}: typing then Enter pastes the match, and editing the search never deletes`, async () => {
    replies.list_items = clips;
    replies.paste_item = clip;
    try {
      const search = await openOverlay(mode);
      await type('input[type="text"], input[type="search"]', "meeting");
      search.focus();
      await press("Backspace", { ctrlKey: true });
      await press("Delete", { shiftKey: true });
      expect(document.querySelector('[role="alertdialog"]')).toBeNull();
      expect(document.body.textContent).not.toContain("Deleted 1 clip");
      await press("Enter", { isComposing: true });
      expect(pasted()).toEqual([]);
      await press("Enter");
      expect(pasted()).toEqual(["meeting"]);
      await press("ArrowDown");
      await press("Enter");
      expect(pasted()).toEqual(["meeting", "older"]);
    } finally {
      replies.list_items = [clip];
      delete replies.paste_item;
    }
  });

  test(`${mode}: Enter straight after typing pastes a match, never a clip from the list before`, async () => {
    replies.list_items = clips;
    replies.paste_item = clip;
    try {
      const search = await openOverlay(mode);
      search.focus();
      // Without act, only the work React does before the next key has been done when Enter comes.
      Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: false, configurable: true });
      Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")!.set!.call(search, "meeting");
      search.dispatchEvent(new win.Event("input", { bubbles: true }) as unknown as Event);
      await Promise.resolve();
      search.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }) as unknown as Event);
      await Bun.sleep(20);
      expect(pasted()).toEqual(["meeting"]);
    } finally {
      Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true, configurable: true });
      replies.list_items = [clip];
      delete replies.paste_item;
    }
  });

  test(`${mode}: search results that arrive late don't move the row chosen with the arrows`, async () => {
    let answer!: (items: unknown) => void;
    replies.list_items = clips;
    replies.paste_item = clip;
    replies.search_items = new Promise(resolve => { answer = resolve; });
    try {
      const search = await openOverlay(mode);
      await type('input[type="text"], input[type="search"]', "meeting");
      search.focus();
      await press("ArrowDown");
      for (let i = 0; i < 100 && !calls.includes("search_items"); i++) await act(async () => { await Bun.sleep(5); });
      expect(calls).toContain("search_items");
      await act(async () => { answer([{ ...clip, id: "archived", preview_text: "archived meeting", created_ms: 1, updated_ms: 1 }]); await Bun.sleep(5); });
      expect(document.body.textContent).toContain("archived meeting");
      await press("Enter");
      expect(pasted()).toEqual(["older"]);
    } finally {
      replies.list_items = [clip];
      replies.search_items = [clip];
      delete replies.paste_item;
    }
  });

  test(`${mode}: the chosen clip keeps its place in view, and Enter does nothing once it is gone`, async () => {
    const many = Array.from({ length: 8 }, (_, i) => ({ ...clip, id: `c${i}`, preview_text: `clip ${i}`, created_ms: 1000 - i, updated_ms: 1000 - i }));
    const arrive = (list: unknown[]) => act(async () => {
      replies.list_items = list;
      await emit("unisync://changed");
      await Bun.sleep(150);
    });
    replies.list_items = many;
    replies.paste_item = clip;
    try {
      await openOverlay(mode);
      for (let i = 0; i < 7; i++) await press("ArrowDown");
      // Newer clips push the chosen one past the last row.
      const added = [1, 2, 3].map(i => ({ ...clip, id: `n${i}`, preview_text: `new ${i}`, created_ms: 2000 + i, updated_ms: 2000 + i }));
      await arrive([...added, ...many]);
      expect(document.body.textContent).toContain("new 3");
      expect(document.body.textContent).toContain("clip 7");
      await press("Enter");
      expect(pasted()).toEqual(["c7"]);
      await arrive([...added, ...many.slice(0, 7)]);
      expect(document.body.textContent).not.toContain("clip 7");
      await press("Enter");
      expect(pasted()).toEqual(["c7"]);
      // Choosing again starts at the first row.
      await press("ArrowDown");
      await press("Enter");
      expect(pasted()).toEqual(["c7", "n3"]);
    } finally {
      replies.list_items = [clip];
      delete replies.paste_item;
    }
  });

  test(`${mode}: a clip arriving does not move the choice`, async () => {
    replies.list_items = clips.slice(1);
    replies.paste_item = clip;
    try {
      await openOverlay(mode);
      await press("ArrowDown");
      replies.list_items = clips;
      await act(async () => { await Bun.sleep(720); await emit("unisync://changed"); await Bun.sleep(700); });
      expect(document.body.textContent).toContain("newest note");
      await press("Enter");
      expect(pasted()).toEqual(["older"]);
    } finally {
      replies.list_items = [clip];
      delete replies.paste_item;
    }
  });

  test(`${mode}: a failed paste comes back with the reason`, async () => {
    rejected = { paste_item: "Accessibility permission is missing" };
    try {
      await openOverlay(mode);
      calls.length = 0;
      await press("Enter");
      expect(document.body.textContent).toContain("Couldn't paste");
      expect(document.body.textContent).toContain("needs Accessibility permission");
      expect(calls).toContain("open_quick_overlay");
      expect(calls).not.toContain("hide_quick_overlay");
    } finally {
      rejected = {};
    }
  });

  test(`${mode}: codes follow the masking setting`, async () => {
    const code = { ...clip, id: "code", preview_text: "Your code is 482913", expires_at_ms: Date.now() + 60_000,
      otp_info: { code: "482913", normalized_code: "482913", service_name: "GitHub", channel: "sms", confidence: 1 } };
    replies.list_items = [code];
    const config = replies.get_otp_config;
    replies.get_otp_config = { ...DEFAULT_OTP_CONFIG, mask_by_default: true };
    const digits = () => document.body.textContent!.replace(/\s/g, "");
    try {
      await openOverlay(mode);
      expect(digits()).toContain("GitHub");
      expect(digits()).not.toContain("482913");
      await act(async () => { await emit("unisync://otp-config-changed", DEFAULT_OTP_CONFIG); await emit("otp-config-changed", DEFAULT_OTP_CONFIG); });
    } finally {
      replies.list_items = [clip];
      replies.get_otp_config = config;
    }
  });
}

for (const mode of ["shelf", "stack"] as const) {
  test(`${mode}: opening while Work Safe is on never shows the personal clips it still holds`, async () => {
    const previous = { ...replies };
    const spaces = (work_safe: boolean, revision: number) =>
      ({ enabled: true, active_scope: "both", work_safe, device_roles: {}, routing_rules: [], revision });
    replies.get_spaces_state = spaces(false, 1);
    replies.list_items = [{ ...clip, id: "w", preview_text: "work clip", space_id: "work" }, { ...clip, id: "p", preview_text: "home clip", space_id: "personal" }];
    try {
      await openOverlay(mode);
      expect(document.body.textContent).toContain("home clip");
      // The refresh never finishes and no Spaces event arrives. The opening itself has to be enough.
      replies.get_spaces_state = new Promise(() => {});
      await act(() => emit("unisync://overlay-open", { mode, privacy_veil: false, can_auto_paste: true, initial_space: "personal", spaces: spaces(true, 2) }));
      expect(document.body.textContent).not.toContain("home clip");
      expect(document.body.textContent).toContain("work clip");
      // An opening that was sent earlier can't take it back.
      await act(() => emit("unisync://overlay-open", { mode, privacy_veil: false, can_auto_paste: true, spaces: spaces(false, 1) }));
      expect(document.body.textContent).not.toContain("home clip");
    } finally {
      Object.assign(replies, previous);
    }
  });
}

test("a late answer never announces Work Safe after it was turned off again", async () => {
  const previous = replies.get_spaces_state;
  const spaces = (work_safe: boolean, revision: number) =>
    ({ active_scope: "personal", enabled: true, work_safe, device_roles: {}, routing_rules: [], revision });
  let answer!: (next: unknown) => void;
  replies.get_spaces_state = spaces(false, 1);
  replies.set_work_safe = new Promise(done => { answer = done; });
  try {
    await mount(<App />);
    await clickButton("Work Safe");
    await act(() => emit("unisync://spaces-changed", spaces(false, 3)));
    await act(async () => { answer(spaces(true, 2)); await Bun.sleep(5); });
    expect(document.body.textContent).not.toContain("Work Safe is on");
    expect(document.body.textContent).not.toContain("Work Safe on");
    expect(document.body.textContent).not.toContain("Personal clips are hidden");
  } finally {
    replies.get_spaces_state = previous;
    delete replies.set_work_safe;
  }
});

test("the Space chosen in the Shelf survives unrelated changes", async () => {
  const previous = replies.get_spaces_state;
  const spaces = { enabled: true, active_scope: "personal", work_safe: false, device_roles: {}, routing_rules: [] };
  replies.get_spaces_state = spaces;
  replies.get_shelf_tab_state = { spaces_enabled: true, devices: [], zero_clip_devices: [], archived_devices: [], active_team_circles_count: 0, unread_team_inbox_count: 0 };
  replies.list_items = [{ ...clip, id: "w", preview_text: "work clip", space_id: "work" }, { ...clip, id: "p", preview_text: "home clip", space_id: "personal" }];
  try {
    await openOverlay("shelf");
    expect(document.body.textContent).toContain("home clip");
    await press("`", { ctrlKey: true });
    expect(document.body.textContent).toContain("work clip");
    await act(async () => {
      await emit("unisync://spaces-changed", { ...spaces, routing_rules: [{ id: "r" }] });
      await emit("unisync://changed");
      await Bun.sleep(700);
    });
    expect(document.body.textContent).toContain("work clip");
  } finally {
    replies.get_spaces_state = previous;
    replies.get_shelf_tab_state = null;
    replies.list_items = [clip];
  }
});

test("a failed read keeps what an overlay already shows", async () => {
  await openOverlay("stack");
  expect(document.body.textContent).toContain("private clip");
  rejected = { list_items: "database is locked", list_active_otps: "database is locked" };
  try {
    await act(async () => { await emit("unisync://changed"); await Bun.sleep(700); });
    expect(document.body.textContent).toContain("private clip");
  } finally {
    rejected = {};
  }
});

test("overlay search also finds clips beyond the recent ones", async () => {
  replies.search_items = [{ ...clip, id: "ancient", preview_text: "ancient invoice", created_ms: 1, updated_ms: 1 }];
  try {
    await openOverlay("stack");
    expect(document.body.textContent).not.toContain("ancient invoice");
    await type('input[type="text"]', "invoice");
    await act(async () => { await Bun.sleep(200); });
    expect(document.body.textContent).toContain("ancient invoice");
  } finally {
    replies.search_items = [clip];
  }
});

test("the stack reports a pin the engine refused even if refreshing the list fails", async () => {
  replies.set_pinned = false;
  try {
    await openOverlay("stack");
    const row = document.querySelector<HTMLElement>('[data-clip-id="sample"]')!;
    await act(async () => row.focus());
    rejected = { list_items: "Offline" };
    await press("p", { ctrlKey: true }, row);
    expect(callsWithArgs).toContainEqual({ command: "set_pinned", args: { itemId: "sample", pinned: true } });
    expect(document.body.textContent).toContain("Couldn't pin the clip");
    expect(document.body.textContent).not.toContain("Pinned clip");
    // Retrying still requests a pin. The row must not display the unconfirmed state.
    await press("p", { ctrlKey: true }, row);
    expect(callsWithArgs.filter(c => c.command === "set_pinned").at(-1)?.args).toEqual({ itemId: "sample", pinned: true });
  } finally {
    rejected = {};
    delete replies.set_pinned;
  }
});

test("Quick Shelf does not report a successful batch when a pin is refused", async () => {
  replies.list_items = clips;
  replies.set_pinned = false;
  try {
    await openOverlay("shelf");
    const row = document.querySelector<HTMLElement>('[data-clip-id="newest"]')!;
    await act(async () => row.focus());
    await press("a", { ctrlKey: true }, row);
    await act(async () => document.querySelector<HTMLButtonElement>('[title="Pin or unpin selected clips"]')!.click());
    expect(callsWithArgs.filter(c => c.command === "set_pinned")).toHaveLength(clips.length);
    expect(document.body.textContent).toContain("Couldn't pin 3 of 3 clips");
    expect(document.body.textContent).not.toContain("Pinned 3 clips");
  } finally {
    replies.list_items = [clip];
    delete replies.set_pinned;
  }
});

test("the delete question starts on Cancel", async () => {
  replies.list_items = [{ ...clip, is_pinned: true }];
  try {
    await openOverlay("stack");
    const row = document.querySelector<HTMLElement>('[data-clip-id="sample"]')!;
    row.focus();
    await press("Backspace", { ctrlKey: true }, row);
    expect(document.querySelector('[role="alertdialog"]')).not.toBeNull();
    await act(async () => { await Bun.sleep(30); });
    expect(document.activeElement?.textContent).toContain("Cancel");
  } finally {
    replies.list_items = [clip];
  }
});

test("the main window reads startup notices once, shows each one and lets it be dismissed", async () => {
  replies.take_startup_notices = ["Your settings were restored from a backup.", "The Quick Shelf shortcut is in use by another app."];
  try {
    await mount(<App />);
    const notices = () => [...document.querySelectorAll('.toast-host [role="alert"]')];
    expect(notices().map(notice => notice.textContent).join(" ")).toContain("restored from a backup");
    expect(notices().map(notice => notice.textContent).join(" ")).toContain("in use by another app");
    await act(() => emit("unisync://picker-shown", "standard"));
    await act(async () => { await Bun.sleep(20); });
    expect(calls.filter(call => call === "take_startup_notices")).toHaveLength(1);
    const before = notices().length;
    await act(async () => document.querySelector<HTMLButtonElement>('.toast-host button[aria-label^="Dismiss"]')!.click());
    await act(async () => { await Bun.sleep(400); });
    expect(notices().length).toBe(before - 1);
  } finally {
    delete replies.take_startup_notices;
  }
});

test("startup notices wait until hidden content is shown", async () => {
  initialHidden = true;
  await mount(<App />);
  expect(calls).not.toContain("take_startup_notices");
});

test("startup notices that arrive while content is being hidden are still shown afterwards", async () => {
  let answer!: (notices: string[]) => void;
  replies.take_startup_notices = new Promise<string[]>(resolve => { answer = resolve; });
  try {
    await mount(<App />);
    await act(() => emit("unisync://content-hidden", true));
    // The program has already forgotten them, so the window has to keep them.
    await act(async () => answer(["Your settings were restored from a backup."]));
    replies.take_startup_notices = [];
    await act(() => emit("unisync://content-hidden", false));
    await act(async () => { await Bun.sleep(20); });
    expect(document.querySelector('.toast-host [role="alert"]')?.textContent).toContain("restored from a backup");
    await act(() => emit("unisync://content-hidden", true));
    await act(() => emit("unisync://content-hidden", false));
    await act(async () => { await Bun.sleep(20); });
    expect(document.querySelector('.toast-host [role="alert"]')?.textContent).toContain("restored from a backup");
  } finally {
    delete replies.take_startup_notices;
  }
});

test("Retry on an out-of-date list also asks for the counts again", async () => {
  rejected = { history_summary: "busy" };
  try {
    await mount(<App />);
    await act(async () => { await Bun.sleep(250); });
    expect(document.body.textContent).toContain("This list may be out of date");
    rejected = {};
    await clickButton("Retry");
    await act(async () => { await Bun.sleep(300); });
    expect(document.body.textContent).not.toContain("This list may be out of date");
  } finally {
    rejected = {};
  }
});
