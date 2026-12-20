import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, useState, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import App from "../src/App";
import { SettingsModal, type SettingsModalProps } from "../src/SettingsModal";
import { api } from "../src/api";
import { DEFAULT_OTP_CONFIG } from "../src/smart";
import type { HotkeyPrefsDto, SpacesStateDto, StatusDto } from "../src/types";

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
let getHotkeyOverride: (() => Promise<HotkeyPrefsDto>) | null;
let setHotkeyPrefsOverride: ((prefs: HotkeyPrefsDto) => Promise<HotkeyPrefsDto>) | null;
let setHotkeyPrefsCalls: HotkeyPrefsDto[];
let legacySetHotkeyCalls: string[];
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
  getHotkeyOverride = null;
  setHotkeyPrefsOverride = null;
  setHotkeyPrefsCalls = [];
  legacySetHotkeyCalls = [];

  mockWindows("main");
  mockIPC(
    async (cmd, args) => {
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
        if (getHotkeyOverride) {
          return await getHotkeyOverride();
        }
        if (failHotkeysRead) {
          throw new Error("Native get_hotkey_prefs IPC failure");
        }
        return structuredClone(CONFIRMED_HOTKEYS);
      }
      if (cmd === "set_hotkey_prefs") {
        const payload = (args as { prefs: HotkeyPrefsDto }).prefs;
        setHotkeyPrefsCalls.push(structuredClone(payload));
        if (setHotkeyPrefsOverride) {
          return await setHotkeyPrefsOverride(payload);
        }
        if (failHotkeysRead) {
          throw new Error("Native set_hotkey_prefs IPC failure");
        }
        return structuredClone(payload);
      }
      if (cmd === "set_hotkey") {
        const hotkey = (args as { hotkey: string }).hotkey;
        legacySetHotkeyCalls.push(hotkey);
        return undefined;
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
    Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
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

  test("M-C: mounted App + SettingsModal handles rapid out-of-order remote-settings-changed hotkey updates so Stack Only wins over late Standard", async () => {
    const standardHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "standard",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "Ctrl+Shift+V",
      paste_next: "Ctrl+Alt+Shift+V",
    };
    const stackOnlyHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "stack_only",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "",
      paste_next: "Ctrl+Alt+Shift+V",
    };

    await mount(<App />);

    // Open Settings -> Hotkeys & Stack tab
    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });

    const openHotkeysTab = async () => {
      const btn = [...document.querySelectorAll("button")].find((b) =>
        b.textContent?.includes("Hotkeys & Stack"),
      );
      expect(btn).toBeDefined();
      await act(async () => {
        btn!.click();
      });
    };
    await openHotkeysTab();
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Plain-Text Purist",
    );

    // Intercept subsequent get_hotkey_prefs calls triggered by rapid remote-settings-changed events
    const deferredReads: Array<PromiseWithResolvers<HotkeyPrefsDto>> = [];
    getHotkeyOverride = () => {
      const deferred = Promise.withResolvers<HotkeyPrefsDto>();
      deferredReads.push(deferred);
      return deferred.promise;
    };

    // Emit two rapid remote-settings-changed events: Standard -> Stack Only
    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset", preset: "standard" });
      await emit("remote-settings-changed", { change: "hotkey_preset", preset: "stack_only" });
    });
    await act(async () => {
      await Promise.resolve();
    });

    // Single sequenced reader in App issues exactly 1 hotkey fetch per event (no duplicate SettingsModal fetch)
    expect(deferredReads).toHaveLength(2);

    // Newer Stack Only reply arrives first
    await act(async () => {
      deferredReads[1]!.resolve(structuredClone(stackOnlyHotkeys));
      await Promise.resolve();
    });

    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    const getQuickShelfKeycapText = () => {
      const row = [...document.querySelectorAll(".setting-row")].find((el) =>
        el.textContent?.includes("Quick Shelf (Bottom Visual Overlay)"),
      );
      return row?.querySelector("button")?.textContent?.trim();
    };
    expect(getQuickShelfKeycapText()).toBe("Unbound");

    // Stale Standard reply arrives late out-of-order and MUST NOT overwrite Stack Only
    await act(async () => {
      deferredReads[0]!.resolve(structuredClone(standardHotkeys));
      await Promise.resolve();
    });
    await act(async () => {
      await Bun.sleep(10);
    });

    const activePresetAfterLateReply =
      document.querySelector<HTMLButtonElement>(".dev-row.is-active");
    expect(activePresetAfterLateReply?.textContent).toContain("Stack Only");
    expect(activePresetAfterLateReply?.textContent).not.toContain("Standard (Recommended)");
    expect(getQuickShelfKeycapText()).toBe("Unbound");

    // Close and reopen SettingsModal to confirm App's source-of-truth state also retains Stack Only
    const closeBtn = document.querySelector<HTMLButtonElement>('button[aria-label="Close settings"]');
    expect(closeBtn).not.toBeNull();
    await act(async () => {
      closeBtn!.click();
    });
    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    await openHotkeysTab();

    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(getQuickShelfKeycapText()).toBe("Unbound");
  });

  test("M-F: local hotkey preset save calls set_hotkey_prefs without legacy set_hotkey and handles rejection without applying failed preset", async () => {
    await mount(<App />);

    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });

    const openHotkeysTab = async () => {
      const btn = [...document.querySelectorAll("button")].find((b) =>
        b.textContent?.includes("Hotkeys & Stack"),
      );
      expect(btn).toBeDefined();
      await act(async () => {
        btn!.click();
      });
    };
    await openHotkeysTab();

    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Plain-Text Purist",
    );

    const findPresetButton = (name: string) =>
      [...document.querySelectorAll<HTMLButtonElement>(".dev-row")].find((b) =>
        b.textContent?.includes(name),
      );

    // 1. Local save to Standard (which has a non-empty quick_shelf) calls set_hotkey_prefs ONLY,
    // NEVER legacy set_hotkey.
    const standardBtn = findPresetButton("Standard (Recommended)");
    expect(standardBtn).toBeDefined();
    await act(async () => {
      standardBtn!.click();
    });
    await act(async () => {
      await Promise.resolve();
    });

    expect(setHotkeyPrefsCalls).toHaveLength(1);
    expect(setHotkeyPrefsCalls[0]!.preset).toBe("standard");
    expect(setHotkeyPrefsCalls[0]!.quick_shelf.length).toBeGreaterThan(0);
    expect(legacySetHotkeyCalls).toEqual([]);
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Standard (Recommended)",
    );
    expect(document.querySelector('[data-testid="hotkey-error"]')).toBeNull();

    // 2. Interactive keycap recorder for Quick Shelf also calls set_hotkey_prefs ONLY, NEVER set_hotkey.
    const quickShelfButton = () => [...document.querySelectorAll(".setting-row")]
      .find((el) => el.textContent?.includes("Quick Shelf (Bottom Visual Overlay)"))
      ?.querySelector<HTMLButtonElement>("button");
    // The physical Control key is distinct from Command on macOS.
    const expectedShortcut = /Mac/i.test(navigator.platform || navigator.userAgent)
      ? "Control+Shift+K"
      : "Ctrl+Shift+K";
    const quickShelfBtn = quickShelfButton();
    expect(quickShelfBtn).not.toBeNull();
    await act(async () => {
      quickShelfBtn!.click();
    });
    await act(async () => {
      window.dispatchEvent(
        new win.KeyboardEvent("keydown", {
          key: "k",
          ctrlKey: true,
          shiftKey: true,
          bubbles: true,
          cancelable: true,
        }),
      );
      await Promise.resolve();
    });
    expect(setHotkeyPrefsCalls).toHaveLength(2);
    expect(setHotkeyPrefsCalls[1]!.quick_shelf).toBe(expectedShortcut);
    expect(legacySetHotkeyCalls).toEqual([]);

    // 3. Rejection (e.g., partial local registration failure rolled back in Rust) surfaces the error
    // cleanly and does NOT apply the failed preset to App or SettingsModal state.
    setHotkeyPrefsOverride = async () => {
      throw new Error("Partial hotkey registration failed for Quick Shelf (Alt+Shift+S); rolled back");
    };

    const puristBtn = findPresetButton("Plain-Text Purist");
    expect(puristBtn).toBeDefined();
    await act(async () => {
      puristBtn!.click();
    });
    await act(async () => {
      await Promise.resolve();
    });

    expect(setHotkeyPrefsCalls).toHaveLength(3);
    expect(setHotkeyPrefsCalls[2]!.preset).toBe("plain_text_purist");
    expect(legacySetHotkeyCalls).toEqual([]);

    const errorEl = document.querySelector<HTMLElement>('[data-testid="hotkey-error"]');
    expect(errorEl).not.toBeNull();
    expect(errorEl!.getAttribute("role")).toBe("alert");
    expect(errorEl!.textContent).toContain(
      "Partial hotkey registration failed for Quick Shelf (Alt+Shift+S); rolled back",
    );
    expect(document.body.textContent).toContain("Couldn't apply hotkey preset");

    // Active preset MUST remain Standard (never falsely switched to Plain-Text Purist)
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Standard (Recommended)",
    );
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).not.toContain(
      "Plain-Text Purist",
    );

    // Reopen Settings to confirm the Standard preset and recorded chord both survived rollback.
    const closeBtn = document.querySelector<HTMLButtonElement>('button[aria-label="Close settings"]');
    await act(async () => {
      closeBtn!.click();
    });
    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    await openHotkeysTab();

    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Standard (Recommended)",
    );
    expect(quickShelfButton()?.textContent?.trim()).toBe(expectedShortcut);
  });

  test("M-C (Ordering A): stale local Standard save ack arriving AFTER newer remote Stack Only read MUST NOT overwrite Stack Only", async () => {
    const standardHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "standard",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "Ctrl+Shift+V",
      paste_next: "Ctrl+Alt+Shift+V",
    };
    const stackOnlyHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "stack_only",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "",
      paste_next: "Ctrl+Alt+Shift+V",
    };

    await mount(<App />);

    const openHotkeysTab = async () => {
      const btn = [...document.querySelectorAll("button")].find((b) =>
        b.textContent?.includes("Hotkeys & Stack"),
      );
      expect(btn).toBeDefined();
      await act(async () => {
        btn!.click();
      });
    };
    const getQuickShelfKeycapText = () => {
      const row = [...document.querySelectorAll(".setting-row")].find((el) =>
        el.textContent?.includes("Quick Shelf (Bottom Visual Overlay)"),
      );
      return row?.querySelector("button")?.textContent?.trim();
    };
    const findPresetButton = (name: string) =>
      [...document.querySelectorAll<HTMLButtonElement>(".dev-row")].find((b) =>
        b.textContent?.includes(name),
      );

    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    await openHotkeysTab();
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Plain-Text Purist",
    );

    // Defer local Standard save ack and subsequent remote get_hotkey_prefs read
    const deferredLocalSave = Promise.withResolvers<HotkeyPrefsDto>();
    setHotkeyPrefsOverride = () => deferredLocalSave.promise;

    const deferredRemoteReads: Array<PromiseWithResolvers<HotkeyPrefsDto>> = [];
    getHotkeyOverride = () => {
      const d = Promise.withResolvers<HotkeyPrefsDto>();
      deferredRemoteReads.push(d);
      return d.promise;
    };

    // 1. Local Standard save starts (saveSeq captured before awaiting set_hotkey_prefs)
    const standardBtn = findPresetButton("Standard (Recommended)");
    expect(standardBtn).toBeDefined();
    await act(async () => {
      standardBtn!.click();
      await Promise.resolve();
    });
    expect(setHotkeyPrefsCalls).toHaveLength(1);
    expect(setHotkeyPrefsCalls[0]!.preset).toBe("standard");

    // 2. Newer remote Stack Only update arrives while local save ack is still in flight
    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset", preset: "stack_only" });
      await Promise.resolve();
    });
    expect(deferredRemoteReads).toHaveLength(1);

    // 3. Ordering A: remote Stack Only read finishes BEFORE delayed local Standard save ack returns
    await act(async () => {
      deferredRemoteReads[0]!.resolve(structuredClone(stackOnlyHotkeys));
      await Promise.resolve();
    });
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(getQuickShelfKeycapText()).toBe("Unbound");

    // 4. Delayed local Standard save ack now resolves late — MUST NOT overwrite Stack Only
    await act(async () => {
      deferredLocalSave.resolve(structuredClone(standardHotkeys));
      await Promise.resolve();
    });
    await act(async () => {
      await Bun.sleep(10);
    });

    const activeAfterLateAck = document.querySelector<HTMLButtonElement>(".dev-row.is-active");
    expect(activeAfterLateAck?.textContent).toContain("Stack Only");
    expect(activeAfterLateAck?.textContent).not.toContain("Standard (Recommended)");
    expect(getQuickShelfKeycapText()).toBe("Unbound");
    // Already applied latest seq -> no redundant refresh issued
    expect(deferredRemoteReads).toHaveLength(1);

    // 5. Close and reopen SettingsModal to confirm App retains Stack Only + Unbound
    const closeBtn = document.querySelector<HTMLButtonElement>('button[aria-label="Close settings"]');
    expect(closeBtn).not.toBeNull();
    await act(async () => {
      closeBtn!.click();
    });
    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    await openHotkeysTab();

    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(getQuickShelfKeycapText()).toBe("Unbound");
  });

  test("M-C (Ordering B): stale local Standard save ack arriving WHILE newer remote Stack Only read is pending MUST NOT invalidate or drop the pending Stack Only read", async () => {
    const standardHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "standard",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "Ctrl+Shift+V",
      paste_next: "Ctrl+Alt+Shift+V",
    };
    const stackOnlyHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "stack_only",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "",
      paste_next: "Ctrl+Alt+Shift+V",
    };

    await mount(<App />);

    const openHotkeysTab = async () => {
      const btn = [...document.querySelectorAll("button")].find((b) =>
        b.textContent?.includes("Hotkeys & Stack"),
      );
      expect(btn).toBeDefined();
      await act(async () => {
        btn!.click();
      });
    };
    const getQuickShelfKeycapText = () => {
      const row = [...document.querySelectorAll(".setting-row")].find((el) =>
        el.textContent?.includes("Quick Shelf (Bottom Visual Overlay)"),
      );
      return row?.querySelector("button")?.textContent?.trim();
    };
    const findPresetButton = (name: string) =>
      [...document.querySelectorAll<HTMLButtonElement>(".dev-row")].find((b) =>
        b.textContent?.includes(name),
      );

    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    await openHotkeysTab();
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Plain-Text Purist",
    );

    const deferredLocalSave = Promise.withResolvers<HotkeyPrefsDto>();
    setHotkeyPrefsOverride = () => deferredLocalSave.promise;

    const deferredRemoteReads: Array<PromiseWithResolvers<HotkeyPrefsDto>> = [];
    getHotkeyOverride = () => {
      const d = Promise.withResolvers<HotkeyPrefsDto>();
      deferredRemoteReads.push(d);
      return d.promise;
    };

    // 1. Local Standard save starts
    const standardBtn = findPresetButton("Standard (Recommended)");
    expect(standardBtn).toBeDefined();
    await act(async () => {
      standardBtn!.click();
      await Promise.resolve();
    });
    expect(setHotkeyPrefsCalls).toHaveLength(1);
    expect(setHotkeyPrefsCalls[0]!.preset).toBe("standard");

    // 2. Newer remote Stack Only event arrives; its get_hotkey_prefs read is now PENDING
    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset", preset: "stack_only" });
      await Promise.resolve();
    });
    expect(deferredRemoteReads).toHaveLength(1);

    // 3. Ordering B: delayed local Standard save ack returns WHILE remote read is still pending
    await act(async () => {
      deferredLocalSave.resolve(structuredClone(standardHotkeys));
      await Promise.resolve();
    });

    // Must NOT apply stale Standard ack and must NOT invalidate the pending remote read
    const activeBeforeRemoteResolves =
      document.querySelector<HTMLButtonElement>(".dev-row.is-active");
    expect(activeBeforeRemoteResolves?.textContent).not.toContain("Standard (Recommended)");
    expect(deferredRemoteReads).toHaveLength(1);

    // 4. Pending remote Stack Only read now settles — MUST apply cleanly
    await act(async () => {
      deferredRemoteReads[0]!.resolve(structuredClone(stackOnlyHotkeys));
      await Promise.resolve();
    });
    await act(async () => {
      await Bun.sleep(10);
    });

    const activeAfterRemoteSettles =
      document.querySelector<HTMLButtonElement>(".dev-row.is-active");
    expect(activeAfterRemoteSettles?.textContent).toContain("Stack Only");
    expect(activeAfterRemoteSettles?.textContent).not.toContain("Standard (Recommended)");
    expect(getQuickShelfKeycapText()).toBe("Unbound");

    // 5. Close and reopen SettingsModal to confirm App retains Stack Only + Unbound
    const closeBtn = document.querySelector<HTMLButtonElement>('button[aria-label="Close settings"]');
    expect(closeBtn).not.toBeNull();
    await act(async () => {
      closeBtn!.click();
    });
    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    await openHotkeysTab();

    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(getQuickShelfKeycapText()).toBe("Unbound");
  });

  test("M-C (recovery): stale local Standard save ack triggers authoritative refresh when newer remote read failed before ack returned", async () => {
    const standardHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "standard",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "Ctrl+Shift+V",
      paste_next: "Ctrl+Alt+Shift+V",
    };
    const stackOnlyHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "stack_only",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "",
      paste_next: "Ctrl+Alt+Shift+V",
    };

    await mount(<App />);

    const openHotkeysTab = async () => {
      const btn = [...document.querySelectorAll("button")].find((b) =>
        b.textContent?.includes("Hotkeys & Stack"),
      );
      expect(btn).toBeDefined();
      await act(async () => {
        btn!.click();
      });
    };
    const getQuickShelfKeycapText = () => {
      const row = [...document.querySelectorAll(".setting-row")].find((el) =>
        el.textContent?.includes("Quick Shelf (Bottom Visual Overlay)"),
      );
      return row?.querySelector("button")?.textContent?.trim();
    };
    const findPresetButton = (name: string) =>
      [...document.querySelectorAll<HTMLButtonElement>(".dev-row")].find((b) =>
        b.textContent?.includes(name),
      );

    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    await openHotkeysTab();

    const deferredLocalSave = Promise.withResolvers<HotkeyPrefsDto>();
    setHotkeyPrefsOverride = () => deferredLocalSave.promise;

    const deferredReads: Array<PromiseWithResolvers<HotkeyPrefsDto>> = [];
    getHotkeyOverride = () => {
      const d = Promise.withResolvers<HotkeyPrefsDto>();
      deferredReads.push(d);
      return d.promise;
    };

    // 1. Local Standard save starts
    await act(async () => {
      findPresetButton("Standard (Recommended)")!.click();
      await Promise.resolve();
    });

    // 2. Remote Stack Only arrives, its read transiently rejects before local ack resolves
    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset", preset: "stack_only" });
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(1);
    await act(async () => {
      deferredReads[0]!.reject(new Error("Transient IPC read failure"));
      await Promise.resolve();
    });

    // 3. Delayed local Standard save ack resolves — must NOT apply stale Standard, and MUST
    // trigger a fresh authoritative refresh because newer seq was neither pending nor applied
    await act(async () => {
      deferredLocalSave.resolve(structuredClone(standardHotkeys));
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(2);
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).not.toContain(
      "Standard (Recommended)",
    );

    // 4. Authoritative refresh returns Stack Only -> UI converges to Stack Only + Unbound
    await act(async () => {
      deferredReads[1]!.resolve(structuredClone(stackOnlyHotkeys));
      await Promise.resolve();
    });
    await act(async () => {
      await Bun.sleep(10);
    });

    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(getQuickShelfKeycapText()).toBe("Unbound");
  });

  test("M-C (recovery after post-ack read failure): stale local Standard save ack dropped while remote read is pending triggers one bounded retry that converges to Stack Only", async () => {
    const standardHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "standard",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "Ctrl+Shift+V",
      paste_next: "Ctrl+Alt+Shift+V",
    };
    const stackOnlyHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "stack_only",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "",
      paste_next: "Ctrl+Alt+Shift+V",
    };

    await mount(<App />);

    const openHotkeysTab = async () => {
      const btn = [...document.querySelectorAll("button")].find((b) =>
        b.textContent?.includes("Hotkeys & Stack"),
      );
      expect(btn).toBeDefined();
      await act(async () => {
        btn!.click();
      });
    };
    const getQuickShelfKeycapText = () => {
      const row = [...document.querySelectorAll(".setting-row")].find((el) =>
        el.textContent?.includes("Quick Shelf (Bottom Visual Overlay)"),
      );
      return row?.querySelector("button")?.textContent?.trim();
    };
    const findPresetButton = (name: string) =>
      [...document.querySelectorAll<HTMLButtonElement>(".dev-row")].find((b) =>
        b.textContent?.includes(name),
      );

    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    await openHotkeysTab();
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Plain-Text Purist",
    );

    const deferredLocalSave = Promise.withResolvers<HotkeyPrefsDto>();
    setHotkeyPrefsOverride = () => deferredLocalSave.promise;

    const deferredReads: Array<PromiseWithResolvers<HotkeyPrefsDto>> = [];
    getHotkeyOverride = () => {
      const d = Promise.withResolvers<HotkeyPrefsDto>();
      deferredReads.push(d);
      return d.promise;
    };
    const hotkeysCallsBefore = hotkeysReadCalls;

    // 1. Local Standard save starts
    await act(async () => {
      findPresetButton("Standard (Recommended)")!.click();
      await Promise.resolve();
    });
    expect(setHotkeyPrefsCalls).toHaveLength(1);
    expect(setHotkeyPrefsCalls[0]!.preset).toBe("standard");

    // 2. Remote remote-settings-changed arrives and starts a newer getHotkeyPrefs read (pending)
    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset", preset: "stack_only" });
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(1);

    // 3. Stale local Standard save ack resolves while the newer read is still pending (dropped)
    await act(async () => {
      deferredLocalSave.resolve(structuredClone(standardHotkeys));
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(1);
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Plain-Text Purist",
    );
    expect(
      document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent,
    ).not.toContain("Standard (Recommended)");

    // 4. Newer pending read rejects AFTER the stale save ack returned -> triggers 1 bounded retry
    await act(async () => {
      deferredReads[0]!.reject(new Error("Transient IPC read failure after ack"));
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(2);
    expect(hotkeysReadCalls - hotkeysCallsBefore).toBe(2);

    // 5. Bounded authoritative retry succeeds with Stack Only -> UI converges to Stack Only
    await act(async () => {
      deferredReads[1]!.resolve(structuredClone(stackOnlyHotkeys));
      await Promise.resolve();
    });
    await act(async () => {
      await Bun.sleep(10);
    });

    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(
      document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent,
    ).not.toContain("Standard (Recommended)");
    expect(getQuickShelfKeycapText()).toBe("Unbound");
    expect(hotkeysReadCalls - hotkeysCallsBefore).toBe(2);

    // Close and reopen SettingsModal to confirm App retains Stack Only + Unbound
    const closeBtn = document.querySelector<HTMLButtonElement>('button[aria-label="Close settings"]');
    expect(closeBtn).not.toBeNull();
    await act(async () => {
      closeBtn!.click();
    });
    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    await openHotkeysTab();

    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(getQuickShelfKeycapText()).toBe("Unbound");
  });

  test("M-C (bounded retry cap): if the bounded authoritative retry after post-ack read failure also rejects, stops cleanly without looping or reverting to Standard", async () => {
    const standardHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "standard",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "Ctrl+Shift+V",
      paste_next: "Ctrl+Alt+Shift+V",
    };

    await mount(<App />);

    const openHotkeysTab = async () => {
      const btn = [...document.querySelectorAll("button")].find((b) =>
        b.textContent?.includes("Hotkeys & Stack"),
      );
      expect(btn).toBeDefined();
      await act(async () => {
        btn!.click();
      });
    };
    const findPresetButton = (name: string) =>
      [...document.querySelectorAll<HTMLButtonElement>(".dev-row")].find((b) =>
        b.textContent?.includes(name),
      );

    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    await openHotkeysTab();
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Plain-Text Purist",
    );

    const deferredLocalSave = Promise.withResolvers<HotkeyPrefsDto>();
    setHotkeyPrefsOverride = () => deferredLocalSave.promise;

    const deferredReads: Array<PromiseWithResolvers<HotkeyPrefsDto>> = [];
    getHotkeyOverride = () => {
      const d = Promise.withResolvers<HotkeyPrefsDto>();
      deferredReads.push(d);
      return d.promise;
    };
    const hotkeysCallsBefore = hotkeysReadCalls;

    // 1. Local Standard save starts
    await act(async () => {
      findPresetButton("Standard (Recommended)")!.click();
      await Promise.resolve();
    });

    // 2. Remote event starts pending getHotkeyPrefs read
    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset", preset: "stack_only" });
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(1);

    // 3. Stale Standard save ack resolves while remote read is pending (dropped, arms 1 retry)
    await act(async () => {
      deferredLocalSave.resolve(structuredClone(standardHotkeys));
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(1);

    // 4. First remote read rejects -> triggers exactly one bounded retry
    await act(async () => {
      deferredReads[0]!.reject(new Error("Backend unavailable (1)"));
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(2);
    expect(hotkeysReadCalls - hotkeysCallsBefore).toBe(2);

    // 5. Bounded retry ALSO rejects -> must stop cleanly with NO further retries and NO revert to Standard
    await act(async () => {
      deferredReads[1]!.reject(new Error("Backend unavailable (2)"));
      await Promise.resolve();
    });
    await act(async () => {
      await Bun.sleep(20);
    });

    expect(deferredReads).toHaveLength(2);
    expect(hotkeysReadCalls - hotkeysCallsBefore).toBe(2);
    const activePreset = document.querySelector<HTMLButtonElement>(".dev-row.is-active");
    expect(activePreset?.textContent).toContain("Plain-Text Purist");
    expect(activePreset?.textContent).not.toContain("Standard (Recommended)");
    expect(document.body.textContent).toContain("Alt+Shift+S");
  });

  test("M-C (standalone SettingsModal): post-ack remote read failure triggers one bounded authoritative retry to Stack Only and never loops when retry also rejects", async () => {
    const standardHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "standard",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "Ctrl+Shift+V",
      paste_next: "Ctrl+Alt+Shift+V",
    };
    const stackOnlyHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "stack_only",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "",
      paste_next: "Ctrl+Alt+Shift+V",
    };

    const standaloneStatus = {
      ...structuredClone(STATUS),
      media_ttl_days: 30,
      max_storage_mb: 500,
    } as unknown as StatusDto;

    function StandaloneHost() {
      const [prefs, setPrefs] = useState<HotkeyPrefsDto>(() => structuredClone(CONFIRMED_HOTKEYS));
      const modalProps: SettingsModalProps = {
        open: true,
        initialTab: "hotkeys",
        onClose: () => {},
        status: standaloneStatus,
        appearance: { theme: "dark", accent: "indigo", density: "comfortable" },
        changeAppearance: () => {},
        spacesState: structuredClone(CONFIRMED_SPACES),
        onSpacesStateChange: () => {},
        hotkeyPrefs: prefs,
        onHotkeyPrefsChange: setPrefs,
        onClipboardPolicyChange: () => {},
        transfers: [],
        plugins: [],
        onRefreshPlugins: async () => {},
        updateInfo: null,
        updateProgress: null,
        checkingUpdate: false,
        installingUpdate: false,
        onCheckUpdates: async () => {},
        onInstallUpdate: async () => {},
        onOpenPairDevice: () => {},
        run: async (task) => {
          await task();
          return true;
        },
        notify: () => {},
        removeUnpinned: () => {},
      };
      return <SettingsModal {...modalProps} />;
    }

    await mount(<StandaloneHost />);

    const findPresetButton = (name: string) =>
      [...document.querySelectorAll<HTMLButtonElement>(".dev-row")].find((b) =>
        b.textContent?.includes(name),
      );
    const getQuickShelfKeycapText = () => {
      const row = [...document.querySelectorAll(".setting-row")].find((el) =>
        el.textContent?.includes("Quick Shelf (Bottom Visual Overlay)"),
      );
      return row?.querySelector("button")?.textContent?.trim();
    };

    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Plain-Text Purist",
    );

    // Phase 1: Post-ack read failure recovers on single bounded retry to Stack Only
    let deferredLocalSave = Promise.withResolvers<HotkeyPrefsDto>();
    setHotkeyPrefsOverride = () => deferredLocalSave.promise;

    const deferredReads: Array<PromiseWithResolvers<HotkeyPrefsDto>> = [];
    getHotkeyOverride = () => {
      const d = Promise.withResolvers<HotkeyPrefsDto>();
      deferredReads.push(d);
      return d.promise;
    };

    await act(async () => {
      findPresetButton("Standard (Recommended)")!.click();
      await Promise.resolve();
    });
    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset", preset: "stack_only" });
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(1);

    await act(async () => {
      deferredLocalSave.resolve(structuredClone(standardHotkeys));
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(1);
    expect(
      document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent,
    ).not.toContain("Standard (Recommended)");

    await act(async () => {
      deferredReads[0]!.reject(new Error("Standalone transient read failure"));
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(2);
    expect(hotkeysReadCalls).toBe(2);

    await act(async () => {
      deferredReads[1]!.resolve(structuredClone(stackOnlyHotkeys));
      await Promise.resolve();
    });
    await act(async () => {
      await Bun.sleep(10);
    });

    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(getQuickShelfKeycapText()).toBe("Unbound");

    // Phase 2: Bounded retry also rejects -> stops cleanly without looping or reverting to Standard
    deferredLocalSave = Promise.withResolvers<HotkeyPrefsDto>();
    await act(async () => {
      findPresetButton("Standard (Recommended)")!.click();
      await Promise.resolve();
    });
    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset", preset: "stack_only" });
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(3);

    await act(async () => {
      deferredLocalSave.resolve(structuredClone(standardHotkeys));
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(3);

    await act(async () => {
      deferredReads[2]!.reject(new Error("Standalone persistent failure (1)"));
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(4);
    expect(hotkeysReadCalls).toBe(4);

    await act(async () => {
      deferredReads[3]!.reject(new Error("Standalone persistent failure (2)"));
      await Promise.resolve();
    });
    await act(async () => {
      await Bun.sleep(20);
    });

    expect(deferredReads).toHaveLength(4);
    expect(hotkeysReadCalls).toBe(4);
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(
      document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent,
    ).not.toContain("Standard (Recommended)");
    expect(getQuickShelfKeycapText()).toBe("Unbound");
  });

  test("M-C (overlapping reads, mounted App + SettingsModal): newest read R2 rejecting while older read R1 is still pending still fires bounded retry R3 and converges to Stack Only while late R1 is discarded", async () => {
    const standardHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "standard",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "Ctrl+Shift+V",
      paste_next: "Ctrl+Alt+Shift+V",
    };
    const stackOnlyHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "stack_only",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "",
      paste_next: "Ctrl+Alt+Shift+V",
    };

    await mount(<App />);

    const openHotkeysTab = async () => {
      const btn = [...document.querySelectorAll("button")].find((b) =>
        b.textContent?.includes("Hotkeys & Stack"),
      );
      expect(btn).toBeDefined();
      await act(async () => {
        btn!.click();
      });
    };
    const findPresetButton = (name: string) =>
      [...document.querySelectorAll<HTMLButtonElement>(".dev-row")].find((b) =>
        b.textContent?.includes(name),
      );
    const getQuickShelfKeycapText = () => {
      const row = [...document.querySelectorAll(".setting-row")].find((el) =>
        el.textContent?.includes("Quick Shelf (Bottom Visual Overlay)"),
      );
      return row?.querySelector("button")?.textContent?.trim();
    };

    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    await openHotkeysTab();
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Plain-Text Purist",
    );

    const deferredLocalSave = Promise.withResolvers<HotkeyPrefsDto>();
    setHotkeyPrefsOverride = () => deferredLocalSave.promise;

    const deferredReads: Array<PromiseWithResolvers<HotkeyPrefsDto>> = [];
    getHotkeyOverride = () => {
      const d = Promise.withResolvers<HotkeyPrefsDto>();
      deferredReads.push(d);
      return d.promise;
    };
    const hotkeysCallsBefore = hotkeysReadCalls;

    // 1. Local Standard save starts
    await act(async () => {
      findPresetButton("Standard (Recommended)")!.click();
      await Promise.resolve();
    });
    expect(setHotkeyPrefsCalls).toHaveLength(1);
    expect(setHotkeyPrefsCalls[0]!.preset).toBe("standard");

    // 2. Older remote read R1 starts (stays pending)
    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset", preset: "standard" });
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(1);

    // 3. Newer remote read R2 starts while R1 is still pending
    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset", preset: "stack_only" });
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(2);

    // 4. Stale local Standard save ack resolves (dropped, arms one-shot flag)
    await act(async () => {
      deferredLocalSave.resolve(structuredClone(standardHotkeys));
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(2);
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Plain-Text Purist",
    );
    expect(
      document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent,
    ).not.toContain("Standard (Recommended)");

    // 5. Newest read R2 rejects while older read R1 is STILL pending -> bounded retry R3 fires
    await act(async () => {
      deferredReads[1]!.reject(new Error("Transient IPC failure on newest read R2"));
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(3);
    expect(hotkeysReadCalls - hotkeysCallsBefore).toBe(3);

    // 6. Bounded retry R3 resolves with Stack Only -> UI converges to Stack Only
    await act(async () => {
      deferredReads[2]!.resolve(structuredClone(stackOnlyHotkeys));
      await Promise.resolve();
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(getQuickShelfKeycapText()).toBe("Unbound");

    // 7. Older read R1 resolves late with stale Standard -> discarded; UI remains Stack Only
    await act(async () => {
      deferredReads[0]!.resolve(structuredClone(standardHotkeys));
      await Promise.resolve();
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    expect(deferredReads).toHaveLength(3);
    expect(hotkeysReadCalls - hotkeysCallsBefore).toBe(3);
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(
      document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent,
    ).not.toContain("Standard (Recommended)");
    expect(getQuickShelfKeycapText()).toBe("Unbound");

    // Close and reopen SettingsModal to confirm App retains Stack Only + Unbound
    const closeBtn = document.querySelector<HTMLButtonElement>('button[aria-label="Close settings"]');
    expect(closeBtn).not.toBeNull();
    await act(async () => {
      closeBtn!.click();
    });
    await act(async () => {
      await emit("unisync://picker-shown", "settings");
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    await openHotkeysTab();
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(getQuickShelfKeycapText()).toBe("Unbound");
  });

  test("M-C (overlapping reads, standalone SettingsModal): newest read R2 rejecting while older read R1 is still pending still fires bounded retry R3 and converges to Stack Only while late R1 is discarded", async () => {
    const standardHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "standard",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "Ctrl+Shift+V",
      paste_next: "Ctrl+Alt+Shift+V",
    };
    const stackOnlyHotkeys: HotkeyPrefsDto = {
      ...CONFIRMED_HOTKEYS,
      preset: "stack_only",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "",
      paste_next: "Ctrl+Alt+Shift+V",
    };

    const standaloneStatus = {
      ...structuredClone(STATUS),
      media_ttl_days: 30,
      max_storage_mb: 500,
    } as unknown as StatusDto;

    function StandaloneHost() {
      const [prefs, setPrefs] = useState<HotkeyPrefsDto>(() => structuredClone(CONFIRMED_HOTKEYS));
      const modalProps: SettingsModalProps = {
        open: true,
        initialTab: "hotkeys",
        onClose: () => {},
        status: standaloneStatus,
        appearance: { theme: "dark", accent: "indigo", density: "comfortable" },
        changeAppearance: () => {},
        spacesState: structuredClone(CONFIRMED_SPACES),
        onSpacesStateChange: () => {},
        hotkeyPrefs: prefs,
        onHotkeyPrefsChange: setPrefs,
        onClipboardPolicyChange: () => {},
        transfers: [],
        plugins: [],
        onRefreshPlugins: async () => {},
        updateInfo: null,
        updateProgress: null,
        checkingUpdate: false,
        installingUpdate: false,
        onCheckUpdates: async () => {},
        onInstallUpdate: async () => {},
        onOpenPairDevice: () => {},
        run: async (task) => {
          await task();
          return true;
        },
        notify: () => {},
        removeUnpinned: () => {},
      };
      return <SettingsModal {...modalProps} />;
    }

    await mount(<StandaloneHost />);

    const findPresetButton = (name: string) =>
      [...document.querySelectorAll<HTMLButtonElement>(".dev-row")].find((b) =>
        b.textContent?.includes(name),
      );
    const getQuickShelfKeycapText = () => {
      const row = [...document.querySelectorAll(".setting-row")].find((el) =>
        el.textContent?.includes("Quick Shelf (Bottom Visual Overlay)"),
      );
      return row?.querySelector("button")?.textContent?.trim();
    };

    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Plain-Text Purist",
    );

    const deferredLocalSave = Promise.withResolvers<HotkeyPrefsDto>();
    setHotkeyPrefsOverride = () => deferredLocalSave.promise;

    const deferredReads: Array<PromiseWithResolvers<HotkeyPrefsDto>> = [];
    getHotkeyOverride = () => {
      const d = Promise.withResolvers<HotkeyPrefsDto>();
      deferredReads.push(d);
      return d.promise;
    };

    // 1. Local Standard save starts
    await act(async () => {
      findPresetButton("Standard (Recommended)")!.click();
      await Promise.resolve();
    });
    expect(setHotkeyPrefsCalls).toHaveLength(1);
    expect(setHotkeyPrefsCalls[0]!.preset).toBe("standard");

    // 2. Older remote read R1 starts (stays pending)
    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset", preset: "standard" });
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(1);

    // 3. Newer remote read R2 starts while R1 is still pending
    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset", preset: "stack_only" });
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(2);

    // 4. Stale local Standard save ack resolves (dropped, arms one-shot flag)
    await act(async () => {
      deferredLocalSave.resolve(structuredClone(standardHotkeys));
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(2);
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Plain-Text Purist",
    );
    expect(
      document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent,
    ).not.toContain("Standard (Recommended)");

    // 5. Newest read R2 rejects while older read R1 is STILL pending -> bounded retry R3 fires
    await act(async () => {
      deferredReads[1]!.reject(new Error("Standalone transient IPC failure on newest read R2"));
      await Promise.resolve();
    });
    expect(deferredReads).toHaveLength(3);
    expect(hotkeysReadCalls).toBe(3);

    // 6. Bounded retry R3 resolves with Stack Only -> UI converges to Stack Only
    await act(async () => {
      deferredReads[2]!.resolve(structuredClone(stackOnlyHotkeys));
      await Promise.resolve();
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(getQuickShelfKeycapText()).toBe("Unbound");

    // 7. Older read R1 resolves late with stale Standard -> discarded; UI remains Stack Only
    await act(async () => {
      deferredReads[0]!.resolve(structuredClone(standardHotkeys));
      await Promise.resolve();
    });
    await act(async () => {
      await Bun.sleep(10);
    });
    expect(deferredReads).toHaveLength(3);
    expect(hotkeysReadCalls).toBe(3);
    expect(document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent).toContain(
      "Stack Only",
    );
    expect(
      document.querySelector<HTMLButtonElement>(".dev-row.is-active")?.textContent,
    ).not.toContain("Standard (Recommended)");
    expect(getQuickShelfKeycapText()).toBe("Unbound");
  });
});
