import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import App from "../src/App";
import { api } from "../src/api";
import { DEFAULT_OTP_CONFIG } from "../src/smart";
import type { HotkeyPrefsDto, SpacesStateDto } from "../src/types";

const SAMPLE_CLIP = {
  id: "clip-work-1",
  primary_type: "Text",
  preview_text: "Quarterly roadmap notes",
  source_app_name: "Linear",
  origin_device_id: "local",
  created_ms: 1_700_000_000_000,
  updated_ms: 1_700_000_000_000,
  total_size_bytes: 23,
  blob_cached_locally: true,
  smart_lens: "notes",
  space_id: "work",
  tags: [],
  file_entries: [],
  detected_entities: [],
  acked_peer_ids: [],
  mime_type: "text/plain",
};

const CONFIRMED_SPACES: SpacesStateDto = {
  enabled: true,
  active_scope: "work",
  work_safe: true,
  device_roles: {},
  routing_rules: [],
  auto_detect_app_space: true,
  require_biometric_personal_unlock: false,
};

const CONFIRMED_HOTKEYS: HotkeyPrefsDto = {
  preset: "plain_text_purist",
  copied_stack: "Alt+Shift+V",
  quick_shelf: "Alt+Shift+S",
  paste_next: "Ctrl+Alt+Shift+V",
  main_window: null,
  bare_digits_fast_paste: false,
  experimental_auto_pop: false,
};

const APPEARANCE = { theme: "dark", density: "comfortable", accent: "indigo" };
const STATUS = {
  ...APPEARANCE,
  setup_completed: true,
  device_id: "local",
  device_name: "Workstation",
  platform: "windows",
  peers: [],
  remote_arrivals: true,
  capture_enabled: true,
  excluded_apps: [],
  all_tags: [],
  clipboard_download_policy: { effective: { mode: "text_only", limit_bytes: 0 } },
};

let win: Window;
let root: Root;
let failSpacesRead: boolean;
let failHotkeysRead: boolean;
let spacesReadCalls: number;
let hotkeysReadCalls: number;
const originals = new Map<string, PropertyDescriptor | undefined>();

beforeEach(async () => {
  win = new Window({ url: "https://unisync.test/" });
  const globals = {
    window: win,
    document: win.document,
    localStorage: win.localStorage,
    HTMLElement: win.HTMLElement,
    isTauri: true,
    IS_REACT_ACT_ENVIRONMENT: true,
  };
  for (const [name, value] of Object.entries(globals)) {
    originals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true });
  }

  failSpacesRead = false;
  failHotkeysRead = false;
  spacesReadCalls = 0;
  hotkeysReadCalls = 0;

  mockWindows("main");
  mockIPC(
    async (cmd) => {
      if (cmd === "get_spaces_state") {
        spacesReadCalls += 1;
        if (failSpacesRead) {
          throw new Error("Native get_spaces_state IPC failure");
        }
        return structuredClone(CONFIRMED_SPACES);
      }
      if (cmd === "set_work_safe") {
        if (failSpacesRead) {
          throw new Error("Native set_work_safe IPC failure");
        }
        return structuredClone(CONFIRMED_SPACES);
      }
      if (cmd === "get_hotkey_prefs") {
        hotkeysReadCalls += 1;
        if (failHotkeysRead) {
          throw new Error("Native get_hotkey_prefs IPC failure");
        }
        return structuredClone(CONFIRMED_HOTKEYS);
      }
      if (cmd === "set_hotkey_prefs") {
        if (failHotkeysRead) {
          throw new Error("Native set_hotkey_prefs IPC failure");
        }
        return structuredClone(CONFIRMED_HOTKEYS);
      }
      if (cmd === "get_content_hidden") return false;
      if (cmd === "get_status") return structuredClone(STATUS);
      if (cmd === "get_appearance") return structuredClone(APPEARANCE);
      if (cmd === "search_items_page") {
        return { items: [SAMPLE_CLIP], next_cursor: null, has_more: false, total_count: 1 };
      }
      if (cmd === "search_items" || cmd === "list_items") return [SAMPLE_CLIP];
      if (cmd === "get_paste_stack_state") {
        return {
          armed: false,
          mode: "fifo",
          items: [],
          can_undo_last_pop: false,
          last_popped_item: null,
          last_popped_at_ms: null,
          auto_pop_experimental: false,
        };
      }
      if (cmd === "get_otp_config") return DEFAULT_OTP_CONFIG;
      if (cmd === "team_activity") return { requests: [], waiting: [], offers: [] };
      if (cmd === "list_remote_control_grants") return { grants: [], eligible_peers: [] };
      return [];
    },
    { shouldMockEvents: true },
  );

  const { createRoot } = await import("react-dom/client");
  root = createRoot(document.body.appendChild(document.createElement("div")));
});

afterEach(async () => {
  await act(async () => root.unmount());
  clearMocks();
  await win.happyDOM.close();
  for (const [name, descriptor] of originals) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else Reflect.deleteProperty(globalThis, name);
  }
});

async function mount(node: ReactNode) {
  await act(async () => {
    root.render(node);
  });
  await act(async () => {
    await Bun.sleep(15);
  });
}

describe("M3: Native Tauri IPC error propagation vs non-Tauri browser preview", () => {
  test("M3: getSpacesState and getHotkeyPrefs reject on native Tauri IPC errors and only use preview defaults when !isTauri()", async () => {
    failSpacesRead = true;
    failHotkeysRead = true;

    await expect(api.getSpacesState()).rejects.toThrow("Native get_spaces_state IPC failure");
    await expect(api.setWorkSafe(false)).rejects.toThrow("Native set_work_safe IPC failure");
    await expect(api.getHotkeyPrefs()).rejects.toThrow("Native get_hotkey_prefs IPC failure");
    await expect(api.setHotkeyPrefs(CONFIRMED_HOTKEYS)).rejects.toThrow(
      "Native set_hotkey_prefs IPC failure",
    );

    // Switch to genuine non-Tauri browser-preview mode (!isTauri() and no native invoke)
    clearMocks();
    Object.defineProperty(globalThis, "isTauri", { value: false, configurable: true });

    const previewSpaces = await api.getSpacesState();
    const previewHotkeys = await api.getHotkeyPrefs();
    expect(previewSpaces.work_safe).toBe(false);
    expect(previewSpaces.active_scope).toBe("personal");
    expect(previewHotkeys.preset).toBe("standard");
  });

  test("M3: App remote-settings-changed preserves confirmed work_safe=true and custom hotkey preset when native IPC reads fail", async () => {
    await mount(<App />);

    // Confirm initial native security settings loaded into App state
    expect(document.body.textContent).toContain("Work Safe ON");

    // Open Settings -> Hotkeys & Stack tab to verify the confirmed custom preset is active
    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });

    const hotkeysTabBtn = [...document.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("Hotkeys & Stack"),
    );
    expect(hotkeysTabBtn).toBeDefined();
    await act(async () => {
      hotkeysTabBtn!.click();
    });

    const activePresetBefore = document.querySelector<HTMLButtonElement>(".dev-row.is-active");
    expect(activePresetBefore?.textContent).toContain("Plain-Text Purist");
    expect(document.body.textContent).toContain("Alt+Shift+S");

    // Now fail native IPC reads and trigger remote-settings-changed
    const spacesCallsBefore = spacesReadCalls;
    const hotkeysCallsBefore = hotkeysReadCalls;
    failSpacesRead = true;
    failHotkeysRead = true;

    await act(async () => {
      await emit("remote-settings-changed", { change: "work_safe" });
    });
    await act(async () => {
      await Bun.sleep(15);
    });

    // Confirm both handlers actually attempted native IPC reads and hit errors
    expect(spacesReadCalls).toBeGreaterThan(spacesCallsBefore);
    expect(hotkeysReadCalls).toBeGreaterThan(hotkeysCallsBefore);

    // Confirmed Work Safe ON and custom hotkey preset MUST remain intact (never reset to preview defaults)
    expect(document.body.textContent).toContain("Work Safe ON");
    const activePresetAfter = document.querySelector<HTMLButtonElement>(".dev-row.is-active");
    expect(activePresetAfter?.textContent).toContain("Plain-Text Purist");
    expect(activePresetAfter?.textContent).not.toContain("Standard (Recommended)");
    expect(document.body.textContent).toContain("Alt+Shift+S");
  });
});
