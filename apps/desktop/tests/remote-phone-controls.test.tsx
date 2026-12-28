import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, StrictMode, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { api } from "../src/api";
import {
  filterEligibleRemotePhones,
  REMOTE_CONTROL_SCOPE_OPTIONS,
  REMOTE_CONTROLS_SECURITY_NOTICE,
  RemotePhoneControlsCard,
  sanitizeRemoteControlLabel,
} from "../src/RemotePhoneControlsCard";
import { SettingsModal, type SettingsModalProps } from "../src/SettingsModal";
import type {
  EligibleRemoteControllerDto,
  HotkeyPrefsDto,
  PeerDto,
  RemoteControlGrantDto,
  RemoteControlGrantsStateDto,
  RemoteControlScope,
  StatusDto,
} from "../src/types";

const SELF_DESKTOP_PEER: PeerDto = {
  device_id: "self-desktop-001",
  device_name: "Workstation PC",
  platform: "windows",
  is_self: true,
  connected: true,
  transport_tier: null,
  iroh_node_id: null,
  endpoints: ["127.0.0.1:41833"],
  seen_on_lan: true,
  last_seen_ms: 1_700_000_000_000,
  last_connected_ms: 1_700_000_000_000,
  last_error: null,
  next_retry_ms: null,
  direct_lookup_ready: true,
  direct_close_reason: null,
  iroh_lookup_ready: false,
  iroh_close_reason: null,
};

const PERSONAL_IPHONE_PEER: PeerDto = {
  ...SELF_DESKTOP_PEER,
  device_id: "phone-ios-001",
  device_name: "  Alex's iPhone \u0007\n ",
  platform: "ios",
  is_self: false,
  connected: true,
  transport_tier: "Lan",
};

const PERSONAL_ANDROID_PEER: PeerDto = {
  ...SELF_DESKTOP_PEER,
  device_id: "phone-android-002",
  device_name: "Pixel 9 Pro",
  platform: "android",
  is_self: false,
  connected: false,
  last_seen_ms: Date.now() - 120_000,
};

const PERSONAL_MAC_PEER: PeerDto = {
  ...SELF_DESKTOP_PEER,
  device_id: "desktop-mac-003",
  device_name: "MacBook Pro",
  platform: "macos",
  is_self: false,
  connected: true,
};

const DEFAULT_HOTKEYS: HotkeyPrefsDto = {
  preset: "standard",
  copied_stack: "Alt+Shift+V",
  quick_shelf: "Ctrl+Shift+V",
  paste_next: "Ctrl+Alt+Shift+V",
  main_window: null,
  bare_digits_fast_paste: false,
  experimental_auto_pop: false,
};

function makeStatus(peers: PeerDto[]): StatusDto {
  return {
    theme: "dark",
    accent: "indigo",
    density: "comfortable",
    device_id: SELF_DESKTOP_PEER.device_id,
    device_name: SELF_DESKTOP_PEER.device_name,
    platform: "windows",
    app_version: "0.11.2",
    circle_id: "circle-personal-001",
    circle_epoch: 1,
    quic_addr: "127.0.0.1:41833",
    iroh_node_id: null,
    capture_enabled: true,
    automatic_clipboard_sync: true,
    setup_completed: true,
    hotkey: "Ctrl+Shift+V",
    local_only_delete: false,
    autostart: false,
    url_previews_enabled: true,
    incoming_sync_toasts: true,
    auto_accept_files: false,
    download_dir: "C:\\Downloads",
    media_ttl_days: 7,
    max_storage_mb: 2048,
    sparkle_backend: "none",
    sparkle_feed_url: "",
    auto_check_updates: false,
    mcp_running: false,
    mcp_addr: null,
    mcp_token: null,
    relay_url: null,
    excluded_apps: [],
    all_tags: [],
    peers,
    nearby_pairing: null,
    capture_now_available: true,
    native_clipboard: true,
    remote_arrivals: true,
    clipboard_download_policy: {
      local: { mode: "size_limit", limit_bytes: 100 * 1024 * 1024 },
      shared: null,
      effective: { mode: "size_limit", limit_bytes: 100 * 1024 * 1024 },
      uses_shared: false,
    },
  };
}

function makeEligible(
  peer: PeerDto,
  grant: RemoteControlGrantDto | null = null,
): EligibleRemoteControllerDto {
  return {
    device_id: peer.device_id,
    device_name: peer.device_name,
    platform: peer.platform,
    connected: peer.connected,
    last_seen_ms: peer.last_seen_ms,
    grant,
  };
}

let win: Window;
let root: Root;
let grantsState: RemoteControlGrantsStateDto;
let hotkeyReply: HotkeyPrefsDto;
let setGrantCalls: Array<{
  controllerDeviceId: string;
  grantedScopes: RemoteControlScope[];
  label: string;
}>;
let revokeGrantCalls: Array<{ controllerDeviceId: string }>;
let listGrantsCalls: number;
let getHotkeyCalls: number;
let transferCalls: Array<{ command: string; args: unknown }>;
let failSetGrantError: string | null;
let listGrantsOverride: (() => Promise<RemoteControlGrantsStateDto>) | null;
let setGrantOverride:
  | ((payload: {
      controllerDeviceId: string;
      grantedScopes: RemoteControlScope[];
      label: string;
    }) => Promise<RemoteControlGrantDto>)
  | null;
let getHotkeyOverride: (() => Promise<HotkeyPrefsDto>) | null;
const originals = new Map<string, PropertyDescriptor | undefined>();

beforeEach(async () => {
  win = new Window({ url: "https://unisync.test/" });
  const globals = {
    window: win,
    document: win.document,
    localStorage: win.localStorage,
    HTMLElement: win.HTMLElement,
    IS_REACT_ACT_ENVIRONMENT: true,
  };
  for (const [name, value] of Object.entries(globals)) {
    originals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true });
  }

  grantsState = {
    grants: [],
    eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, null)],
  };
  hotkeyReply = { ...DEFAULT_HOTKEYS };
  setGrantCalls = [];
  revokeGrantCalls = [];
  listGrantsCalls = 0;
  getHotkeyCalls = 0;
  transferCalls = [];
  failSetGrantError = null;
  listGrantsOverride = null;
  setGrantOverride = null;
  getHotkeyOverride = null;

  mockWindows("main");
  mockIPC(
    async (cmd, args) => {
      if (["plugin:dialog|open", "send_files", "set_transfer_prefs", "accept_transfer", "decline_transfer", "cancel_transfer", "clear_finished_transfers", "open_path", "reveal_path"].includes(cmd)) {
        transferCalls.push({ command: cmd, args });
        if (cmd === "plugin:dialog|open") return [transferCalls.filter(c => c.command === cmd).length === 1 ? "C:\\sample.txt" : "C:\\folder"];
        if (cmd === "send_files") return [];
        return null;
      }
      if (cmd === "list_remote_control_grants") {
        listGrantsCalls += 1;
        if (listGrantsOverride) {
          return await listGrantsOverride();
        }
        return structuredClone(grantsState);
      }
      if (cmd === "set_remote_control_grant") {
        const payload = args as {
          controllerDeviceId: string;
          grantedScopes: RemoteControlScope[];
          label: string;
        };
        setGrantCalls.push(payload);
        if (setGrantOverride) {
          return await setGrantOverride(payload);
        }
        if (failSetGrantError) {
          throw new Error(failSetGrantError);
        }
        const grant: RemoteControlGrantDto = {
          controller_device_id: payload.controllerDeviceId,
          granted_scopes: [...payload.grantedScopes],
          granted_at_ms: 1_700_000_123_456,
          label: payload.label,
        };
        grantsState = {
          grants: [
            ...grantsState.grants.filter(
              (g) => g.controller_device_id !== payload.controllerDeviceId,
            ),
            grant,
          ],
          eligible_peers: grantsState.eligible_peers.map((p) =>
            p.device_id === payload.controllerDeviceId ? { ...p, grant } : p,
          ),
        };
        return grant;
      }
      if (cmd === "revoke_remote_control_grant") {
        const payload = args as { controllerDeviceId: string };
        revokeGrantCalls.push(payload);
        const existed = grantsState.grants.some(
          (g) => g.controller_device_id === payload.controllerDeviceId,
        );
        grantsState = {
          grants: grantsState.grants.filter(
            (g) => g.controller_device_id !== payload.controllerDeviceId,
          ),
          eligible_peers: grantsState.eligible_peers.map((p) =>
            p.device_id === payload.controllerDeviceId ? { ...p, grant: null } : p,
          ),
        };
        return { revoked: existed };
      }
      if (cmd === "get_hotkey_prefs") {
        getHotkeyCalls += 1;
        if (getHotkeyOverride) {
          return await getHotkeyOverride();
        }
        return structuredClone(hotkeyReply);
      }
      throw new Error("Unexpected IPC " + cmd);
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
    await Promise.resolve();
  });
}

function getCard(deviceId: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(`[data-device-id="${deviceId}"]`);
  if (!el) throw new Error(`Phone card missing for ${deviceId}`);
  return el;
}

function getScopeCheckbox(deviceId: string, scope: RemoteControlScope): HTMLInputElement {
  const box = getCard(deviceId).querySelector<HTMLInputElement>(
    `input[type="checkbox"][data-scope="${scope}"]`,
  );
  if (!box) throw new Error(`Scope checkbox missing: ${scope}`);
  return box;
}

function getButtonInCard(deviceId: string, label: string): HTMLButtonElement | undefined {
  return [...getCard(deviceId).querySelectorAll("button")].find(
    (b) => b.textContent?.trim() === label,
  );
}

describe("RemotePhoneControlsCard pure helpers", () => {
  test("sanitizeRemoteControlLabel trims, strips control chars, and enforces <= 128 UTF-8 bytes", () => {
    expect(sanitizeRemoteControlLabel("  Alex's iPhone \u0007\n\t\u001F ")).toBe("Alex's iPhone");
    expect(sanitizeRemoteControlLabel("\u0000\u001B   ")).toBe("Phone");

    const longAscii = "A".repeat(200);
    const boundedAscii = sanitizeRemoteControlLabel(longAscii);
    expect(new TextEncoder().encode(boundedAscii).length).toBe(128);

    // 50 CJK characters = 150 UTF-8 bytes -> max 42 full characters (126 bytes <= 128)
    const longUtf8 = "中".repeat(50);
    const boundedUtf8 = sanitizeRemoteControlLabel(longUtf8);
    const utf8Bytes = new TextEncoder().encode(boundedUtf8).length;
    expect(utf8Bytes).toBeLessThanOrEqual(128);
    expect(utf8Bytes).toBe(126);
    expect(boundedUtf8).toBe("中".repeat(42));
  });

  test("filterEligibleRemotePhones strictly excludes Team-only peers, self, and desktop peers", () => {
    const teamPhoneTagged = {
      ...makeEligible(PERSONAL_ANDROID_PEER, null),
      device_id: "team-phone-tagged",
      device_name: "Colleague Phone",
      is_team_only: true,
    } as EligibleRemoteControllerDto;
    const teamPhoneUnlisted: EligibleRemoteControllerDto = {
      device_id: "team-phone-unlisted",
      device_name: "External Team iPhone",
      platform: "ios",
      connected: true,
      last_seen_ms: null,
      grant: null,
    };
    const desktopPeer = makeEligible(PERSONAL_MAC_PEER, null);
    const selfPeer = {
      ...makeEligible(SELF_DESKTOP_PEER, null),
      platform: "ios",
      is_self: true,
    } as EligibleRemoteControllerDto;
    const validIos = makeEligible(PERSONAL_IPHONE_PEER, null);
    const validAndroid = makeEligible(PERSONAL_ANDROID_PEER, null);

    const personalIds = new Set([
      PERSONAL_IPHONE_PEER.device_id,
      PERSONAL_ANDROID_PEER.device_id,
      PERSONAL_MAC_PEER.device_id,
    ]);

    const filtered = filterEligibleRemotePhones(
      [validIos, validAndroid, desktopPeer, selfPeer, teamPhoneTagged, teamPhoneUnlisted],
      { personalPeerIds: personalIds },
    );

    expect(filtered.map((p) => p.device_id)).toEqual([
      PERSONAL_IPHONE_PEER.device_id,
      PERSONAL_ANDROID_PEER.device_id,
    ]);
  });

  test("API fallback starts with empty grants (opt-in default off)", async () => {
    clearMocks();
    Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
    const state = await api.listRemoteControlGrants();
    expect(state.grants).toEqual([]);
    expect(state.eligible_peers).toEqual([]);
  });

  test("a built browser preview works while packaged app origins require a native bridge", async () => {
    clearMocks();
    Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
    const previousProd = process.env.PROD;
    process.env.PROD = "true";
    try {
      win.happyDOM.setURL("http://localhost:4173/");
      expect((await api.listRemoteControlGrants()).grants).toEqual([]);
      for (const url of ["tauri://localhost/", "http://tauri.localhost/", "https://tauri.localhost/"]) {
        win.happyDOM.setURL(url);
        await expect(api.listRemoteControlGrants()).rejects.toThrow();
        await expect(api.setRemoteControlGrant("phone", ["startup"], "Phone")).rejects.toThrow();
        await expect(api.revokeRemoteControlGrant("phone")).rejects.toThrow();
      }
    } finally {
      if (previousProd === undefined) delete process.env.PROD;
      else process.env.PROD = previousProd;
    }
  });
});

describe("Trusted Phone Controls (Opt-In) UI", () => {
  test("opt-in default off: newly paired phone shows Not authorized, 5 unchecked scopes, no Revoke Access button", async () => {
    await mount(
      <RemotePhoneControlsCard
        personalPeers={[SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER]}
      />,
    );

    const card = getCard(PERSONAL_IPHONE_PEER.device_id);
    expect(document.body.textContent).toContain("Trusted Phone Controls (Opt-In)");
    expect(card.textContent).toContain("Not authorized");
    expect(card.textContent).toContain("iOS");
    expect(card.textContent).toContain("Online");
    expect(getButtonInCard(PERSONAL_IPHONE_PEER.device_id, "Revoke Access")).toBeUndefined();

    const authorizeBtn = getButtonInCard(PERSONAL_IPHONE_PEER.device_id, "Authorize Phone");
    expect(authorizeBtn).toBeDefined();
    expect(authorizeBtn!.disabled).toBe(true);

    const checkboxes = [...card.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')];
    expect(checkboxes).toHaveLength(5);
    expect(checkboxes.map((b) => b.dataset.scope)).toEqual([
      "startup",
      "hotkeys",
      "work_safe",
      "sync_policy",
      "diagnostics_read",
    ]);
    for (const box of checkboxes) {
      expect(box.checked).toBe(false);
    }

    for (const opt of REMOTE_CONTROL_SCOPE_OPTIONS) {
      expect(card.textContent).toContain(opt.label);
    }
  });

  test("renders verbatim security notice and zero local-only capability setters", async () => {
    await mount(
      <RemotePhoneControlsCard
        personalPeers={[SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER]}
      />,
    );

    const bodyText = document.body.textContent ?? "";
    expect(bodyText).toContain(REMOTE_CONTROLS_SECURITY_NOTICE);

    const allScopes = [
      ...document.querySelectorAll<HTMLInputElement>('input[type="checkbox"]'),
    ].map((el) => el.dataset.scope);

    for (const forbidden of [
      "os_accessibility",
      "mcp_server_auth",
      "script_plugin_approval",
      "quick_save_folder",
      "backup_passphrase",
      "os_permissions",
    ]) {
      expect(allScopes).not.toContain(forbidden);
      expect(bodyText).not.toContain(forbidden);
    }
    expect(allScopes).toHaveLength(5);
  });

  test("selecting scopes and authorizing sends exact IPC args with sanitized label and transitions to Authorized", async () => {
    const notify = mock(() => {});
    await mount(
      <RemotePhoneControlsCard
        personalPeers={[SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER]}
        notify={notify}
      />,
    );

    await act(async () => {
      getScopeCheckbox(PERSONAL_IPHONE_PEER.device_id, "startup").click();
      getScopeCheckbox(PERSONAL_IPHONE_PEER.device_id, "hotkeys").click();
      getScopeCheckbox(PERSONAL_IPHONE_PEER.device_id, "work_safe").click();
    });

    const authorizeBtn = getButtonInCard(PERSONAL_IPHONE_PEER.device_id, "Authorize Phone")!;
    expect(authorizeBtn.disabled).toBe(false);

    await act(async () => {
      authorizeBtn.click();
    });

    expect(setGrantCalls).toEqual([
      {
        controllerDeviceId: PERSONAL_IPHONE_PEER.device_id,
        grantedScopes: ["startup", "hotkeys", "work_safe"],
        label: "Alex's iPhone",
      },
    ]);

    const card = getCard(PERSONAL_IPHONE_PEER.device_id);
    expect(card.textContent).toContain("Authorized · 3 permissions");
    expect(card.textContent).not.toContain("Not authorized");
    expect(getButtonInCard(PERSONAL_IPHONE_PEER.device_id, "Save Permissions")).toBeDefined();
    expect(getButtonInCard(PERSONAL_IPHONE_PEER.device_id, "Revoke Access")).toBeDefined();
    expect(notify).toHaveBeenCalled();
  });

  test("updating existing scopes and one-click Revoke Access returns cleanly to Not authorized", async () => {
    const existingGrant: RemoteControlGrantDto = {
      controller_device_id: PERSONAL_ANDROID_PEER.device_id,
      granted_scopes: ["startup", "sync_policy"],
      granted_at_ms: 1_700_000_000_000,
      label: "Pixel 9 Pro",
    };
    grantsState = {
      grants: [existingGrant],
      eligible_peers: [makeEligible(PERSONAL_ANDROID_PEER, existingGrant)],
    };

    await mount(
      <RemotePhoneControlsCard
        personalPeers={[SELF_DESKTOP_PEER, PERSONAL_ANDROID_PEER]}
      />,
    );

    const id = PERSONAL_ANDROID_PEER.device_id;
    expect(getCard(id).textContent).toContain("Authorized · 2 permissions");
    expect(getScopeCheckbox(id, "startup").checked).toBe(true);
    expect(getScopeCheckbox(id, "sync_policy").checked).toBe(true);
    expect(getScopeCheckbox(id, "diagnostics_read").checked).toBe(false);

    // Update scopes: uncheck startup, check diagnostics_read -> ["sync_policy", "diagnostics_read"]
    await act(async () => {
      getScopeCheckbox(id, "startup").click();
      getScopeCheckbox(id, "diagnostics_read").click();
    });

    await act(async () => {
      getButtonInCard(id, "Save Permissions")!.click();
    });

    expect(setGrantCalls).toEqual([
      {
        controllerDeviceId: id,
        grantedScopes: ["sync_policy", "diagnostics_read"],
        label: "Pixel 9 Pro",
      },
    ]);
    expect(getCard(id).textContent).toContain("Authorized · 2 permissions");

    // One-click Revoke Access
    await act(async () => {
      getButtonInCard(id, "Revoke Access")!.click();
    });

    expect(revokeGrantCalls).toEqual([{ controllerDeviceId: id }]);
    expect(getCard(id).textContent).toContain("Not authorized");
    expect(getButtonInCard(id, "Revoke Access")).toBeUndefined();
    expect(getButtonInCard(id, "Authorize Phone")!.disabled).toBe(true);
    for (const opt of REMOTE_CONTROL_SCOPE_OPTIONS) {
      expect(getScopeCheckbox(id, opt.scope).checked).toBe(false);
    }
  });

  test("excludes Team-only peers and desktop peers from rendered list even if injected into state", async () => {
    const teamOnlyPhone: EligibleRemoteControllerDto = {
      device_id: "team-member-phone-999",
      device_name: "Teammate Galaxy",
      platform: "android",
      connected: true,
      last_seen_ms: null,
      grant: null,
    };
    grantsState = {
      grants: [],
      eligible_peers: [
        makeEligible(PERSONAL_IPHONE_PEER, null),
        makeEligible(PERSONAL_MAC_PEER, null),
        teamOnlyPhone,
      ],
    };

    await mount(
      <RemotePhoneControlsCard
        personalPeers={[SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER, PERSONAL_MAC_PEER]}
      />,
    );

    const text = document.body.textContent ?? "";
    expect(text).toContain("Alex's iPhone");
    expect(text).not.toContain("Teammate Galaxy");
    expect(text).not.toContain("MacBook Pro");
    expect(document.querySelectorAll("[data-device-id]")).toHaveLength(1);
  });

  test("renders clear empty state when no personal phones are paired", async () => {
    grantsState = {
      grants: [],
      eligible_peers: [makeEligible(PERSONAL_MAC_PEER, null)],
    };

    await mount(
      <RemotePhoneControlsCard
        personalPeers={[SELF_DESKTOP_PEER, PERSONAL_MAC_PEER]}
      />,
    );

    expect(document.querySelector('[data-testid="remote-phone-empty"]')).not.toBeNull();
    expect(document.body.textContent).toContain("No paired personal phones yet");
  });

  test("propagates native backend save failure without faking an authorized grant", async () => {
    failSetGrantError = "Device is no longer in Personal Circle";

    await mount(
      <RemotePhoneControlsCard
        personalPeers={[SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER]}
      />,
    );

    const id = PERSONAL_IPHONE_PEER.device_id;
    await act(async () => {
      getScopeCheckbox(id, "startup").click();
    });
    await act(async () => {
      getButtonInCard(id, "Authorize Phone")!.click();
    });

    expect(getCard(id).textContent).toContain("Not authorized");
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(
      "Device is no longer in Personal Circle",
    );
  });

  function settingsProps(): SettingsModalProps {
    return {
      open: true,
      initialTab: "transfers",
      onClose: () => {},
      status: makeStatus([SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER, PERSONAL_MAC_PEER]),
      appearance: { theme: "dark", accent: "indigo", density: "comfortable" },
      changeAppearance: () => {},
      spacesState: {
        enabled: false,
        active_scope: "personal",
        work_safe: false,
        device_roles: {},
        routing_rules: [],
        auto_detect_app_space: true,
        require_biometric_personal_unlock: false,
      },
      onSpacesStateChange: () => {},
      hotkeyPrefs: DEFAULT_HOTKEYS,
      onHotkeyPrefsChange: mock(() => {}),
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
  }

  test("file transfer selects multiple peers, sends picked files and dispatches incoming actions", async () => {
    const props = settingsProps();
    props.status = makeStatus([SELF_DESKTOP_PEER, PERSONAL_MAC_PEER, PERSONAL_ANDROID_PEER]);
    props.transfers = [
      { transfer_id: "incoming", direction: "incoming", status: "offered", peer_device_name: "Phone", total_files: 1, total_bytes: 12, transferred_bytes: 0, saved_paths: [], save_dir: null },
      { transfer_id: "outgoing", direction: "outgoing", status: "transferring", peer_device_name: "Mac", total_files: 1, total_bytes: 12, transferred_bytes: 2, saved_paths: [], save_dir: null },
    ] as SettingsModalProps["transfers"];
    await mount(<SettingsModal {...props} />);
    const click = async (label: string) => {
      const target = [...document.querySelectorAll("button")].find(b => b.textContent?.trim() === label);
      expect(target).toBeDefined();
      await act(async () => target!.click());
    };
    await click("MacBook Pro");
    expect([...document.querySelectorAll("button")].find(b => b.textContent?.trim() === "MacBook Pro")?.className).not.toContain("accent");
    await click("MacBook Pro"); await click("Pixel 9 Pro");
    await click("Add files…"); await click("Add folder…");
    const note = document.querySelector<HTMLInputElement>('input[placeholder="Add a note (optional)"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(Object.getPrototypeOf(note), "value")!.set!.call(note, "  Example note  ");
      note.dispatchEvent(new window.Event("input", { bubbles: true }));
    });
    await click("Send (2)");
    expect(transferCalls).toContainEqual({ command: "send_files", args: { peerIds: ["desktop-mac-003", "phone-android-002"], paths: ["C:\\sample.txt", "C:\\folder"], note: "Example note" } });
    expect(document.body.textContent).toContain("Send (0)");
    await click("Accept"); await click("Decline"); await click("Cancel");
    expect(transferCalls).toContainEqual({ command: "accept_transfer", args: { transferId: "incoming", saveDir: null } });
    expect(transferCalls).toContainEqual({ command: "decline_transfer", args: { transferId: "incoming", reason: "Declined" } });
    expect(transferCalls).toContainEqual({ command: "cancel_transfer", args: { transferId: "outgoing", reason: "Cancelled" } });
    const quickSave = [...document.querySelectorAll("label")].find(label => label.textContent?.includes("Save incoming files without asking"))!.querySelector<HTMLInputElement>("input")!;
    await act(async () => quickSave.click());
    expect(transferCalls).toContainEqual({ command: "set_transfer_prefs", args: { autoAcceptFiles: true, downloadDir: props.status.download_dir } });
  });

  test("a remote policy refresh preserves an unsaved size limit until the modal closes", async () => {
    const props = settingsProps();
    props.initialTab = "clipboard";
    await mount(<SettingsModal {...props} />);
    const input = () => document.querySelector<HTMLInputElement>('[aria-label="Custom limit in MB"]')!;
    expect(input().value).toBe("100");
    await act(async () => {
      const field = input();
      const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value")!.set!;
      setter.call(field, "37.5");
      field.dispatchEvent(new window.Event("input", { bubbles: true }));
    });
    expect(input().value).toBe("37.5");
    const next = makeStatus([]);
    next.clipboard_download_policy!.effective.limit_bytes = 50 * 1024 * 1024;
    await mount(<SettingsModal {...props} status={next} />);
    expect(input().value).toBe("37.5");
    expect(document.body.textContent).toContain("Text + attachments up to 50 MB");
    await mount(<SettingsModal {...props} status={next} open={false} />);
    await mount(<SettingsModal {...props} status={next} />);
    expect(input().value).toBe("50");
  });

  test("the login switch follows OS status and identifies an unavailable probe", async () => {
    const props = settingsProps();
    const toggle = () => [...document.querySelectorAll("label")]
      .find(label => label.textContent?.includes("Launch at login"))!.querySelector("input")!;
    for (const autostart of [true, false, null]) {
      await mount(<SettingsModal {...props} initialTab="general" status={{ ...props.status, autostart }} />);
      expect(toggle().checked).toBe(autostart === true);
      expect(toggle().disabled).toBe(autostart === null);
    }
    expect(document.body.textContent).toContain("Login status unavailable");
  });

  test("SettingsModal renders Trusted Phone Controls in Devices & Transfers tab and refreshes on remote-settings-changed", async () => {
    const modalProps = settingsProps();
    const { onHotkeyPrefsChange } = modalProps;

    // Static markup check verifies tab placement right between Personal Circle Devices and File Transfers
    const ssrHtml = renderToStaticMarkup(<SettingsModal {...modalProps} />);
    const personalIdx = ssrHtml.indexOf("Your devices (");
    const remoteIdx = ssrHtml.indexOf("Trusted Phone Controls (Opt-In)");
    const transfersIdx = ssrHtml.indexOf("Send files to your devices");
    expect(personalIdx).toBeGreaterThan(-1);
    expect(remoteIdx).toBeGreaterThan(personalIdx);
    expect(transfersIdx).toBeGreaterThan(remoteIdx);

    // Mounted interactive & live-event check
    await mount(<SettingsModal {...modalProps} />);
    expect(document.body.textContent).toContain("Trusted Phone Controls (Opt-In)");
    expect(document.body.textContent).toContain(REMOTE_CONTROLS_SECURITY_NOTICE);
    expect(listGrantsCalls).toBe(1);

    const updatedHotkeys: HotkeyPrefsDto = {
      ...DEFAULT_HOTKEYS,
      preset: "plain_text_purist",
      quick_shelf: "Alt+Shift+S",
    };
    hotkeyReply = updatedHotkeys;
    grantsState = {
      grants: [
        {
          controller_device_id: PERSONAL_IPHONE_PEER.device_id,
          granted_scopes: ["hotkeys"],
          granted_at_ms: 1_700_000_200_000,
          label: "Alex's iPhone",
        },
      ],
      eligible_peers: [
        makeEligible(PERSONAL_IPHONE_PEER, {
          controller_device_id: PERSONAL_IPHONE_PEER.device_id,
          granted_scopes: ["hotkeys"],
          granted_at_ms: 1_700_000_200_000,
          label: "Alex's iPhone",
        }),
      ],
    };

    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset" });
    });
    await act(async () => {
      await Promise.resolve();
    });

    expect(listGrantsCalls).toBe(2);
    expect(getHotkeyCalls).toBe(1);
    expect(onHotkeyPrefsChange).toHaveBeenCalledWith(updatedHotkeys);
    expect(getCard(PERSONAL_IPHONE_PEER.device_id).textContent).toContain("Authorized · 1 permission");
  });

  test("React.StrictMode updates checkbox .checked state on external grant update and revocation", async () => {
    const id = PERSONAL_IPHONE_PEER.device_id;
    const peers = [SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER];

    await mount(
      <StrictMode>
        <RemotePhoneControlsCard personalPeers={peers} refreshSignal={0} />
      </StrictMode>,
    );

    expect(getCard(id).textContent).toContain("Not authorized");
    for (const opt of REMOTE_CONTROL_SCOPE_OPTIONS) {
      expect(getScopeCheckbox(id, opt.scope).checked).toBe(false);
    }

    // External grant update (e.g. from another window or backend)
    const externalGrant: RemoteControlGrantDto = {
      controller_device_id: id,
      granted_scopes: ["hotkeys", "work_safe"],
      granted_at_ms: 1_700_000_300_000,
      label: "Alex's iPhone",
    };
    grantsState = {
      grants: [externalGrant],
      eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, externalGrant)],
    };

    await mount(
      <StrictMode>
        <RemotePhoneControlsCard personalPeers={peers} refreshSignal={1} />
      </StrictMode>,
    );

    expect(getCard(id).textContent).toContain("Authorized · 2 permissions");
    expect(getScopeCheckbox(id, "startup").checked).toBe(false);
    expect(getScopeCheckbox(id, "hotkeys").checked).toBe(true);
    expect(getScopeCheckbox(id, "work_safe").checked).toBe(true);
    expect(getScopeCheckbox(id, "sync_policy").checked).toBe(false);
    expect(getScopeCheckbox(id, "diagnostics_read").checked).toBe(false);

    // External revocation
    grantsState = {
      grants: [],
      eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, null)],
    };

    await mount(
      <StrictMode>
        <RemotePhoneControlsCard personalPeers={peers} refreshSignal={2} />
      </StrictMode>,
    );

    expect(getCard(id).textContent).toContain("Not authorized");
    for (const opt of REMOTE_CONTROL_SCOPE_OPTIONS) {
      expect(getScopeCheckbox(id, opt.scope).checked).toBe(false);
    }
  });

  test("stale in-flight loadGrants cannot clobber committed save or revoke state", async () => {
    const id = PERSONAL_IPHONE_PEER.device_id;
    const peers = [SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER];

    await mount(<RemotePhoneControlsCard personalPeers={peers} />);
    expect(getCard(id).textContent).toContain("Not authorized");

    // Trigger a slow refresh returning stale unauthorized state while user authorizes
    const staleLoadBeforeSave = Promise.withResolvers<RemoteControlGrantsStateDto>();
    listGrantsOverride = () => staleLoadBeforeSave.promise;

    const refreshBtn = document.querySelector<HTMLButtonElement>(
      'button[aria-label="Refresh trusted phones"]',
    )!;
    await act(async () => {
      refreshBtn.click();
    });

    await act(async () => {
      getScopeCheckbox(id, "startup").click();
      getScopeCheckbox(id, "work_safe").click();
    });
    await act(async () => {
      getButtonInCard(id, "Authorize Phone")!.click();
    });

    // Stale pre-save load now resolves with grant: null
    await act(async () => {
      staleLoadBeforeSave.resolve({
        grants: [],
        eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, null)],
      });
      await Promise.resolve();
    });

    expect(getCard(id).textContent).toContain("Authorized · 2 permissions");
    expect(getScopeCheckbox(id, "startup").checked).toBe(true);
    expect(getScopeCheckbox(id, "work_safe").checked).toBe(true);
    expect(refreshBtn.disabled).toBe(false);

    // Now trigger a slow refresh returning stale authorized state while user revokes
    const staleGrant: RemoteControlGrantDto = {
      controller_device_id: id,
      granted_scopes: ["startup", "work_safe"],
      granted_at_ms: 1_700_000_123_456,
      label: "Alex's iPhone",
    };
    const staleLoadBeforeRevoke = Promise.withResolvers<RemoteControlGrantsStateDto>();
    listGrantsOverride = () => staleLoadBeforeRevoke.promise;

    await act(async () => {
      refreshBtn.click();
    });
    await act(async () => {
      getButtonInCard(id, "Revoke Access")!.click();
    });

    await act(async () => {
      staleLoadBeforeRevoke.resolve({
        grants: [staleGrant],
        eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, staleGrant)],
      });
      await Promise.resolve();
    });

    expect(getCard(id).textContent).toContain("Not authorized");
    expect(getScopeCheckbox(id, "startup").checked).toBe(false);
    expect(getScopeCheckbox(id, "work_safe").checked).toBe(false);
    expect(refreshBtn.disabled).toBe(false);
  });

  test("orphaned grants in state.grants are surfaced read-only, counted, and revocable in one click", async () => {
    const orphanId = "orphan-phone-device-777";
    const orphanGrant: RemoteControlGrantDto = {
      controller_device_id: orphanId,
      granted_scopes: ["startup", "diagnostics_read"],
      granted_at_ms: 1_700_000_050_000,
      label: "Old Travel Phone",
    };
    grantsState = {
      grants: [orphanGrant],
      eligible_peers: [],
    };

    await mount(<RemotePhoneControlsCard personalPeers={[SELF_DESKTOP_PEER]} />);

    expect(document.querySelector('[data-testid="remote-phone-empty"]')).toBeNull();
    const cardEl = document.querySelector<HTMLElement>(
      '[data-testid="remote-phone-controls-card"]',
    )!;
    expect(cardEl.textContent).toContain("1 authorized");
    expect(cardEl.textContent).not.toContain("Default off");

    const orphanEl = document.querySelector<HTMLElement>(
      `[data-orphan-grant-id="${orphanId}"]`,
    )!;
    expect(orphanEl).not.toBeNull();
    expect(orphanEl.textContent).toContain("Old Travel Phone");
    expect(orphanEl.textContent).toContain("Authorized · 2 permissions");
    expect(orphanEl.textContent).toContain("Startup");
    expect(orphanEl.textContent).toContain("Read-only diagnostics");
    // No scope-granting checkboxes or Authorize/Save button on orphaned grants
    expect(orphanEl.querySelectorAll('input[type="checkbox"]')).toHaveLength(0);

    const revokeBtn = [...orphanEl.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Revoke Access",
    )!;
    expect(revokeBtn).toBeDefined();

    await act(async () => {
      revokeBtn.click();
    });

    expect(revokeGrantCalls).toEqual([{ controllerDeviceId: orphanId }]);
    expect(document.querySelector(`[data-orphan-grant-id="${orphanId}"]`)).toBeNull();
    expect(cardEl.textContent).toContain("Default off");
    expect(document.querySelector('[data-testid="remote-phone-empty"]')).not.toBeNull();
  });

  test("unchecking all scopes on an authorized phone disables Save and guides user to Revoke Access", async () => {
    const id = PERSONAL_IPHONE_PEER.device_id;
    const grant: RemoteControlGrantDto = {
      controller_device_id: id,
      granted_scopes: ["startup"],
      granted_at_ms: 1_700_000_000_000,
      label: "Alex's iPhone",
    };
    grantsState = {
      grants: [grant],
      eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, grant)],
    };

    await mount(
      <RemotePhoneControlsCard personalPeers={[SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER]} />,
    );

    await act(async () => {
      getScopeCheckbox(id, "startup").click();
    });

    expect(getButtonInCard(id, "Save Permissions")!.disabled).toBe(true);
    expect(getCard(id).textContent).toContain(
      "Nothing changes until you save. Choose at least one, or choose Revoke Access.",
    );
  });

  test("ticks that are not saved yet never look like permissions the phone has", async () => {
    const id = PERSONAL_IPHONE_PEER.device_id;
    const grant: RemoteControlGrantDto = {
      controller_device_id: id, label: "Phone", granted_at_ms: 1, granted_scopes: ["startup"],
    };
    grantsState = { grants: [grant], eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, grant)] };
    await mount(<RemotePhoneControlsCard personalPeers={[SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER]} />);
    expect(getCard(id).textContent).not.toContain("Not saved yet");

    await act(async () => { getScopeCheckbox(id, "hotkeys").click(); });
    expect(getCard(id).textContent).toContain("Not saved yet. This phone still has its earlier permissions.");
    expect(getCard(id).textContent).toContain("Authorized · 1 permission");

    await act(async () => { getButtonInCard(id, "Save Permissions")!.click(); });
    expect(getCard(id).textContent).not.toContain("Not saved yet");
    expect(getCard(id).textContent).toContain("Authorized · 2 permissions");
  });

  test("a partially initialized Tauri bridge cannot simulate a grant or a revocation", async () => {
    clearMocks();
    expect("__TAURI_INTERNALS__" in window).toBe(true);
    const id = PERSONAL_IPHONE_PEER.device_id;
    await expect(api.listRemoteControlGrants()).rejects.toThrow();
    await expect(api.setRemoteControlGrant(id, ["startup"], "Phone")).rejects.toThrow();
    await expect(api.revokeRemoteControlGrant(id)).rejects.toThrow();
  });

  test("an incomplete permission response never reports default off", async () => {
    listGrantsOverride = async () => ({ eligible_peers: [] } as unknown as RemoteControlGrantsStateDto);
    await mount(<RemotePhoneControlsCard />);
    expect(document.body.textContent).toContain("incomplete permissions list");
    expect(document.body.textContent).not.toContain("Default off");
  });

  test("a mismatched save or missing revocation receipt cannot change confirmed permissions", async () => {
    const id = PERSONAL_IPHONE_PEER.device_id;
    const grant: RemoteControlGrantDto = {
      controller_device_id: id, label: "Phone", granted_at_ms: 1, granted_scopes: ["startup"],
    };
    mockIPC(async (command) => {
      if (command === "list_remote_control_grants") {
        return { grants: [grant], eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, grant)] };
      }
      if (command === "set_remote_control_grant") return grant;
      if (command === "revoke_remote_control_grant") return {};
      throw new Error("Unexpected command");
    });
    await mount(<RemotePhoneControlsCard />);
    await act(async () => { getScopeCheckbox(id, "hotkeys").click(); });
    await act(async () => { getButtonInCard(id, "Save Permissions")!.click(); });
    expect(document.body.textContent).toContain("did not confirm the requested permissions");
    expect(getCard(id).textContent).toContain("Authorized · 1 permission");
    await act(async () => { getButtonInCard(id, "Revoke Access")!.click(); });
    expect(document.body.textContent).toContain("did not confirm revocation");
    expect(getCard(id).textContent).toContain("Authorized · 1 permission");
  });

  test("native Tauri missing-command rejection is never replaced with fake in-memory security grants", async () => {
    mockIPC(async (cmd) => {
      throw new Error(`Command ${cmd} not found`);
    });

    await expect(api.listRemoteControlGrants()).rejects.toThrow("not found");
    await expect(
      api.setRemoteControlGrant(PERSONAL_IPHONE_PEER.device_id, ["startup"], "Alex's iPhone"),
    ).rejects.toThrow("not found");
    await expect(
      api.revokeRemoteControlGrant(PERSONAL_IPHONE_PEER.device_id),
    ).rejects.toThrow("not found");
  });

  test("M1: revoking phone A while a list refresh carrying phone B's active grant is in flight preserves phone B's grant", async () => {
    const phoneA = PERSONAL_IPHONE_PEER;
    const phoneB = PERSONAL_ANDROID_PEER;
    const grantA: RemoteControlGrantDto = {
      controller_device_id: phoneA.device_id,
      granted_scopes: ["startup"],
      granted_at_ms: 1_700_000_010_000,
      label: "Alex's iPhone",
    };
    const grantB: RemoteControlGrantDto = {
      controller_device_id: phoneB.device_id,
      granted_scopes: ["hotkeys", "work_safe"],
      granted_at_ms: 1_700_000_020_000,
      label: "Pixel 9 Pro",
    };

    grantsState = {
      grants: [grantA],
      eligible_peers: [makeEligible(phoneA, grantA), makeEligible(phoneB, null)],
    };

    await mount(
      <RemotePhoneControlsCard personalPeers={[SELF_DESKTOP_PEER, phoneA, phoneB]} />,
    );

    expect(getCard(phoneA.device_id).textContent).toContain("Authorized · 1 permission");
    expect(getCard(phoneB.device_id).textContent).toContain("Not authorized");

    // Start an authoritative refresh that will arrive carrying phone B's active grant
    const inFlightRefresh = Promise.withResolvers<RemoteControlGrantsStateDto>();
    listGrantsOverride = () => inFlightRefresh.promise;

    const refreshBtn = document.querySelector<HTMLButtonElement>(
      'button[aria-label="Refresh trusted phones"]',
    )!;
    await act(async () => {
      refreshBtn.click();
    });

    // While the refresh is in flight, revoke phone A and let the revoke complete first
    await act(async () => {
      getButtonInCard(phoneA.device_id, "Revoke Access")!.click();
    });

    expect(revokeGrantCalls).toEqual([{ controllerDeviceId: phoneA.device_id }]);
    expect(getCard(phoneA.device_id).textContent).toContain("Not authorized");

    // Now the in-flight refresh finishes carrying phone B's active grant (and pre-revoke phone A)
    await act(async () => {
      inFlightRefresh.resolve({
        grants: [grantA, grantB],
        eligible_peers: [makeEligible(phoneA, grantA), makeEligible(phoneB, grantB)],
      });
      await Promise.resolve();
    });

    const cardRoot = document.querySelector<HTMLElement>(
      '[data-testid="remote-phone-controls-card"]',
    )!;
    // Phone A stays revoked; phone B's active grant is preserved and NOT dropped to "Default off"
    expect(getCard(phoneA.device_id).textContent).toContain("Not authorized");
    expect(getScopeCheckbox(phoneA.device_id, "startup").checked).toBe(false);
    expect(getButtonInCard(phoneA.device_id, "Revoke Access")).toBeUndefined();

    expect(getCard(phoneB.device_id).textContent).toContain("Authorized · 2 permissions");
    expect(getScopeCheckbox(phoneB.device_id, "hotkeys").checked).toBe(true);
    expect(getScopeCheckbox(phoneB.device_id, "work_safe").checked).toBe(true);
    expect(getButtonInCard(phoneB.device_id, "Revoke Access")).toBeDefined();

    expect(cardRoot.textContent).toContain("1 authorized");
    expect(cardRoot.textContent).not.toContain("Default off");
    expect(refreshBtn.disabled).toBe(false);
  });

  test("M1: authorizing phone A during an in-flight refresh preserves phone B's grant, guards overlapping refreshes, and blocks double-clicks", async () => {
    const phoneA = PERSONAL_IPHONE_PEER;
    const phoneB = PERSONAL_ANDROID_PEER;
    const grantB: RemoteControlGrantDto = {
      controller_device_id: phoneB.device_id,
      granted_scopes: ["sync_policy"],
      granted_at_ms: 1_700_000_030_000,
      label: "Pixel 9 Pro",
    };

    grantsState = {
      grants: [],
      eligible_peers: [makeEligible(phoneA, null), makeEligible(phoneB, null)],
    };

    await mount(
      <RemotePhoneControlsCard personalPeers={[SELF_DESKTOP_PEER, phoneA, phoneB]} />,
    );

    const refreshWithPhoneB = Promise.withResolvers<RemoteControlGrantsStateDto>();
    listGrantsOverride = () => refreshWithPhoneB.promise;

    const refreshBtn = document.querySelector<HTMLButtonElement>(
      'button[aria-label="Refresh trusted phones"]',
    )!;
    await act(async () => {
      refreshBtn.click();
    });

    // Gate set_remote_control_grant to verify double-click protection
    const pendingSave = Promise.withResolvers<RemoteControlGrantDto>();
    setGrantOverride = () => pendingSave.promise;

    await act(async () => {
      getScopeCheckbox(phoneA.device_id, "startup").click();
    });

    const authBtn = getButtonInCard(phoneA.device_id, "Authorize Phone")!;
    await act(async () => {
      // Two synchronous clicks in the same tick must send only one IPC call
      authBtn.click();
      authBtn.click();
    });
    expect(setGrantCalls).toHaveLength(1);

    const savedGrantA: RemoteControlGrantDto = {
      controller_device_id: phoneA.device_id,
      granted_scopes: ["startup"],
      granted_at_ms: 1_700_000_040_000,
      label: "Alex's iPhone",
    };
    await act(async () => {
      pendingSave.resolve(savedGrantA);
      await Promise.resolve();
    });

    // Resolve the in-flight refresh carrying phone B's grant and stale null for phone A
    await act(async () => {
      refreshWithPhoneB.resolve({
        grants: [grantB],
        eligible_peers: [makeEligible(phoneA, null), makeEligible(phoneB, grantB)],
      });
      await Promise.resolve();
    });

    expect(getCard(phoneA.device_id).textContent).toContain("Authorized · 1 permission");
    expect(getCard(phoneB.device_id).textContent).toContain("Authorized · 1 permission");
    expect(
      document.querySelector('[data-testid="remote-phone-status-badge"]')?.textContent,
    ).toBe("2 authorized");

    // Overlapping refreshes: newer refresh #2 finishes first; slower older refresh #1 must not clobber #2
    const olderRefresh = Promise.withResolvers<RemoteControlGrantsStateDto>();
    const newerRefresh = Promise.withResolvers<RemoteControlGrantsStateDto>();
    let overlapCount = 0;
    listGrantsOverride = () => {
      overlapCount += 1;
      return overlapCount === 1 ? olderRefresh.promise : newerRefresh.promise;
    };

    await mount(
      <RemotePhoneControlsCard
        personalPeers={[SELF_DESKTOP_PEER, phoneA, phoneB]}
        refreshSignal={1}
      />,
    );
    await mount(
      <RemotePhoneControlsCard
        personalPeers={[SELF_DESKTOP_PEER, phoneA, phoneB]}
        refreshSignal={2}
      />,
    );

    const updatedGrantB: RemoteControlGrantDto = {
      ...grantB,
      granted_scopes: ["hotkeys", "sync_policy", "diagnostics_read"],
      granted_at_ms: 1_700_000_050_000,
    };
    await act(async () => {
      newerRefresh.resolve({
        grants: [savedGrantA, updatedGrantB],
        eligible_peers: [makeEligible(phoneA, savedGrantA), makeEligible(phoneB, updatedGrantB)],
      });
      await Promise.resolve();
    });
    await act(async () => {
      olderRefresh.resolve({
        grants: [],
        eligible_peers: [makeEligible(phoneA, null), makeEligible(phoneB, null)],
      });
      await Promise.resolve();
    });

    expect(getCard(phoneA.device_id).textContent).toContain("Authorized · 1 permission");
    expect(getCard(phoneB.device_id).textContent).toContain("Authorized · 3 permissions");
  });

  test("M2: initial list failure shows Authorization status unavailable + Retry and never renders Default off or empty state", async () => {
    listGrantsOverride = async () => {
      throw new Error("Remote control store locked");
    };

    await mount(
      <RemotePhoneControlsCard
        personalPeers={[SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER]}
      />,
    );

    const cardRoot = document.querySelector<HTMLElement>(
      '[data-testid="remote-phone-controls-card"]',
    )!;
    const unavailableEl = document.querySelector<HTMLElement>(
      '[data-testid="remote-phone-unavailable"]',
    );

    expect(unavailableEl).not.toBeNull();
    expect(unavailableEl!.getAttribute("role")).toBe("alert");
    expect(cardRoot.textContent).toContain("Authorization status unavailable");
    expect(cardRoot.textContent).toContain("Remote control store locked");
    expect(cardRoot.textContent).not.toContain("Default off");
    expect(cardRoot.textContent).not.toContain("No paired personal phones yet");
    expect(document.querySelector('[data-testid="remote-phone-empty"]')).toBeNull();
    expect(
      document.querySelector('[data-testid="remote-phone-status-badge"]')?.textContent,
    ).toBe("Status unavailable");

    const retryBtn = [...unavailableEl!.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Retry",
    );
    expect(retryBtn).toBeDefined();
    expect(retryBtn!.disabled).toBe(false);

    // Clicking Retry after native service recovers loads verified grant state cleanly
    const grant: RemoteControlGrantDto = {
      controller_device_id: PERSONAL_IPHONE_PEER.device_id,
      granted_scopes: ["work_safe"],
      granted_at_ms: 1_700_000_060_000,
      label: "Alex's iPhone",
    };
    grantsState = {
      grants: [grant],
      eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, grant)],
    };
    listGrantsOverride = null;

    await act(async () => {
      retryBtn!.click();
    });

    expect(document.querySelector('[data-testid="remote-phone-unavailable"]')).toBeNull();
    expect(
      document.querySelector('[data-testid="remote-phone-status-badge"]')?.textContent,
    ).toBe("1 authorized");
    expect(getCard(PERSONAL_IPHONE_PEER.device_id).textContent).toContain(
      "Authorized · 1 permission",
    );
  });

  test("M2: subsequent refresh failure after verified load preserves verified grants marked stale/unverified + Retry", async () => {
    const grant: RemoteControlGrantDto = {
      controller_device_id: PERSONAL_IPHONE_PEER.device_id,
      granted_scopes: ["startup", "work_safe"],
      granted_at_ms: 1_700_000_070_000,
      label: "Alex's iPhone",
    };
    grantsState = {
      grants: [grant],
      eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, grant)],
    };

    await mount(
      <RemotePhoneControlsCard
        personalPeers={[SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER]}
      />,
    );

    expect(
      document.querySelector('[data-testid="remote-phone-status-badge"]')?.textContent,
    ).toBe("1 authorized");
    expect(document.querySelector('[data-testid="remote-phone-stale-banner"]')).toBeNull();

    // Trigger a subsequent refresh failure
    listGrantsOverride = async () => {
      throw new Error("IPC transport reset");
    };
    const refreshBtn = document.querySelector<HTMLButtonElement>(
      'button[aria-label="Refresh trusted phones"]',
    )!;
    await act(async () => {
      refreshBtn.click();
    });

    const staleBanner = document.querySelector<HTMLElement>(
      '[data-testid="remote-phone-stale-banner"]',
    );
    expect(staleBanner).not.toBeNull();
    expect(staleBanner!.getAttribute("role")).toBe("alert");
    expect(staleBanner!.textContent).toContain("unverified / stale");
    expect(staleBanner!.textContent).toContain("IPC transport reset");

    expect(
      document.querySelector('[data-testid="remote-phone-status-badge"]')?.textContent,
    ).toBe("1 authorized · Unverified");
    expect(document.querySelector('.remote-phone-list[data-stale="true"]')).not.toBeNull();

    // Previously verified phone permissions remain visible and intact
    const phoneCard = getCard(PERSONAL_IPHONE_PEER.device_id);
    expect(phoneCard.textContent).toContain("Authorized · 2 permissions");
    expect(getScopeCheckbox(PERSONAL_IPHONE_PEER.device_id, "startup").checked).toBe(true);
    expect(getScopeCheckbox(PERSONAL_IPHONE_PEER.device_id, "work_safe").checked).toBe(true);

    const retryBtn = [...staleBanner!.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Retry",
    );
    expect(retryBtn).toBeDefined();

    // Retrying after recovery clears stale markers
    listGrantsOverride = null;
    await act(async () => {
      retryBtn!.click();
    });

    expect(document.querySelector('[data-testid="remote-phone-stale-banner"]')).toBeNull();
    expect(document.querySelector('.remote-phone-list[data-stale="true"]')).toBeNull();
    expect(
      document.querySelector('[data-testid="remote-phone-status-badge"]')?.textContent,
    ).toBe("1 authorized");
  });

  test("M1/M2: slower older refresh resolving after a newer refresh fails cannot clear stale/unverified state or apply stale grants", async () => {
    const grant: RemoteControlGrantDto = {
      controller_device_id: PERSONAL_IPHONE_PEER.device_id,
      granted_scopes: ["startup"],
      granted_at_ms: 1_700_000_080_000,
      label: "Alex's iPhone",
    };
    grantsState = {
      grants: [grant],
      eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, grant)],
    };
    const peers = [SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER];

    await mount(<RemotePhoneControlsCard personalPeers={peers} refreshSignal={0} />);
    expect(getCard(PERSONAL_IPHONE_PEER.device_id).textContent).toContain("Authorized · 1 permission");

    const olderRefresh = Promise.withResolvers<RemoteControlGrantsStateDto>();
    const newerRefresh = Promise.withResolvers<RemoteControlGrantsStateDto>();
    let refreshAttempt = 0;
    listGrantsOverride = () => {
      refreshAttempt += 1;
      return refreshAttempt === 1 ? olderRefresh.promise : newerRefresh.promise;
    };

    // Start slower older refresh (#1), then newer refresh (#2)
    await mount(<RemotePhoneControlsCard personalPeers={peers} refreshSignal={1} />);
    await mount(<RemotePhoneControlsCard personalPeers={peers} refreshSignal={2} />);

    // Newer refresh (#2) fails first -> marks last verified state stale/unverified
    await act(async () => {
      newerRefresh.reject(new Error("Backend disconnected"));
      await Promise.resolve();
    });

    const staleBanner = document.querySelector<HTMLElement>(
      '[data-testid="remote-phone-stale-banner"]',
    );
    expect(staleBanner).not.toBeNull();
    expect(staleBanner!.textContent).toContain("Backend disconnected");
    expect(
      document.querySelector('[data-testid="remote-phone-status-badge"]')?.textContent,
    ).toBe("1 authorized · Unverified");

    // Slower older refresh (#1) resolves afterwards with stale unauthorized data
    await act(async () => {
      olderRefresh.resolve({
        grants: [],
        eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, null)],
      });
      await Promise.resolve();
    });

    // Older refresh MUST be ignored: stale banner, Retry, and last verified grant stay intact
    const staleBannerAfter = document.querySelector<HTMLElement>(
      '[data-testid="remote-phone-stale-banner"]',
    );
    expect(staleBannerAfter).not.toBeNull();
    expect(staleBannerAfter!.textContent).toContain("Backend disconnected");
    expect(
      [...staleBannerAfter!.querySelectorAll("button")].find(
        (b) => b.textContent?.trim() === "Retry",
      ),
    ).toBeDefined();
    expect(document.querySelector('.remote-phone-list[data-stale="true"]')).not.toBeNull();
    expect(
      document.querySelector('[data-testid="remote-phone-status-badge"]')?.textContent,
    ).toBe("1 authorized · Unverified");
    expect(getCard(PERSONAL_IPHONE_PEER.device_id).textContent).toContain("Authorized · 1 permission");
  });

  test("M3: SettingsModal remote-settings-changed preserves confirmed hotkey prefs when native get_hotkey_prefs fails", async () => {
    const customHotkeys: HotkeyPrefsDto = {
      ...DEFAULT_HOTKEYS,
      preset: "plain_text_purist",
      quick_shelf: "Alt+Shift+S",
    };
    const onHotkeyPrefsChange = mock(() => {});
    const modalProps: SettingsModalProps = {
      open: true,
      initialTab: "transfers",
      onClose: () => {},
      status: makeStatus([SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER]),
      appearance: { theme: "dark", accent: "indigo", density: "comfortable" },
      changeAppearance: () => {},
      spacesState: {
        enabled: true,
        active_scope: "work",
        work_safe: true,
        device_roles: {},
        routing_rules: [],
        auto_detect_app_space: true,
        require_biometric_personal_unlock: false,
      },
      onSpacesStateChange: () => {},
      hotkeyPrefs: customHotkeys,
      onHotkeyPrefsChange,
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

    await mount(<SettingsModal {...modalProps} />);

    getHotkeyOverride = async () => {
      throw new Error("Native hotkey store busy");
    };

    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset" });
    });
    await act(async () => {
      await Promise.resolve();
    });

    expect(getHotkeyCalls).toBe(1);
    expect(onHotkeyPrefsChange).not.toHaveBeenCalled();
  });

  test("M-B: busy save failing while an authoritative refresh arrives reconciles draft scopes cleanly across subsequent refreshes", async () => {
    const id = PERSONAL_IPHONE_PEER.device_id;
    const peers = [SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER];
    grantsState = {
      grants: [],
      eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, null)],
    };

    await mount(<RemotePhoneControlsCard personalPeers={peers} refreshSignal={0} />);

    expect(getCard(id).textContent).toContain("Not authorized");
    expect(getScopeCheckbox(id, "startup").checked).toBe(false);
    expect(getScopeCheckbox(id, "sync_policy").checked).toBe(false);

    // User selects Startup and clicks Authorize Phone, keeping the save in flight
    const pendingSave = Promise.withResolvers<RemoteControlGrantDto>();
    setGrantOverride = () => pendingSave.promise;

    await act(async () => {
      getScopeCheckbox(id, "startup").click();
    });
    expect(getScopeCheckbox(id, "startup").checked).toBe(true);

    await act(async () => {
      getButtonInCard(id, "Authorize Phone")!.click();
    });
    expect(setGrantCalls).toHaveLength(1);

    // While the device is busy saving Startup, an authoritative refresh arrives
    // carrying backend grant with Sync Policy active and NOT Startup
    const backendSyncGrant: RemoteControlGrantDto = {
      controller_device_id: id,
      granted_scopes: ["sync_policy"],
      granted_at_ms: 1_700_000_500_000,
      label: "Alex's iPhone",
    };
    grantsState = {
      grants: [backendSyncGrant],
      eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, backendSyncGrant)],
    };

    await mount(<RemotePhoneControlsCard personalPeers={peers} refreshSignal={1} />);
    expect(getCard(id).textContent).toContain("Authorized · 1 permission");

    // Now the in-flight save of Startup fails
    await act(async () => {
      pendingSave.reject(new Error("Save rejected: grant updated concurrently"));
      await Promise.resolve();
    });

    // Error is surfaced AND draft immediately reconciles to authoritative backend scopes
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(
      "Save rejected: grant updated concurrently",
    );
    expect(getCard(id).textContent).toContain("Authorized · 1 permission");
    expect(getScopeCheckbox(id, "sync_policy").checked).toBe(true);
    expect(getScopeCheckbox(id, "startup").checked).toBe(false);

    // Subsequent identical refresh clears the action error and MUST keep Sync Policy checked
    // and Startup unchecked (never leaving Startup falsely checked with no error)
    await mount(<RemotePhoneControlsCard personalPeers={peers} refreshSignal={2} />);
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(getCard(id).textContent).toContain("Authorized · 1 permission");
    expect(getScopeCheckbox(id, "sync_policy").checked).toBe(true);
    expect(getScopeCheckbox(id, "startup").checked).toBe(false);

    // Explicit Refresh button click with identical backend grant remains accurate
    const refreshBtn = document.querySelector<HTMLButtonElement>(
      'button[aria-label="Refresh trusted phones"]',
    )!;
    await act(async () => {
      refreshBtn.click();
    });
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(getScopeCheckbox(id, "sync_policy").checked).toBe(true);
    expect(getScopeCheckbox(id, "startup").checked).toBe(false);
  });

  test("M-B: failed save against unchanged backend grant reconciles stale draft on subsequent refresh", async () => {
    const id = PERSONAL_IPHONE_PEER.device_id;
    const peers = [SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER];
    const backendSyncGrant: RemoteControlGrantDto = {
      controller_device_id: id,
      granted_scopes: ["sync_policy"],
      granted_at_ms: 1_700_000_510_000,
      label: "Alex's iPhone",
    };
    grantsState = {
      grants: [backendSyncGrant],
      eligible_peers: [makeEligible(PERSONAL_IPHONE_PEER, backendSyncGrant)],
    };

    await mount(<RemotePhoneControlsCard personalPeers={peers} refreshSignal={0} />);
    expect(getScopeCheckbox(id, "sync_policy").checked).toBe(true);
    expect(getScopeCheckbox(id, "startup").checked).toBe(false);

    // User adds Startup and starts Save Permissions
    const pendingSave = Promise.withResolvers<RemoteControlGrantDto>();
    setGrantOverride = () => pendingSave.promise;

    await act(async () => {
      getScopeCheckbox(id, "startup").click();
    });
    await act(async () => {
      getButtonInCard(id, "Save Permissions")!.click();
    });

    // While busy, authoritative refresh confirms backend still only has Sync Policy
    await mount(<RemotePhoneControlsCard personalPeers={peers} refreshSignal={1} />);

    // Save rejects
    await act(async () => {
      pendingSave.reject(new Error("Remote control store write failed"));
      await Promise.resolve();
    });
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(
      "Remote control store write failed",
    );

    // Subsequent identical refresh clears the error and reconciles the failed draft
    await mount(<RemotePhoneControlsCard personalPeers={peers} refreshSignal={2} />);
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(getCard(id).textContent).toContain("Authorized · 1 permission");
    expect(getScopeCheckbox(id, "sync_policy").checked).toBe(true);
    expect(getScopeCheckbox(id, "startup").checked).toBe(false);
  });

  test("M-C: standalone SettingsModal sequences rapid remote-settings-changed hotkey fetches so Stack Only wins over late Standard", async () => {
    const standardHotkeys: HotkeyPrefsDto = {
      ...DEFAULT_HOTKEYS,
      preset: "standard",
      quick_shelf: "Ctrl+Shift+V",
    };
    const stackOnlyHotkeys: HotkeyPrefsDto = {
      ...DEFAULT_HOTKEYS,
      preset: "stack_only",
      quick_shelf: "",
    };

    const onHotkeyPrefsChange = mock(() => {});
    const modalProps: SettingsModalProps = {
      open: true,
      initialTab: "hotkeys",
      onClose: () => {},
      status: makeStatus([SELF_DESKTOP_PEER, PERSONAL_IPHONE_PEER]),
      appearance: { theme: "dark", accent: "indigo", density: "comfortable" },
      changeAppearance: () => {},
      spacesState: {
        enabled: true,
        active_scope: "personal",
        work_safe: false,
        device_roles: {},
        routing_rules: [],
        auto_detect_app_space: true,
        require_biometric_personal_unlock: false,
      },
      onSpacesStateChange: () => {},
      hotkeyPrefs: DEFAULT_HOTKEYS,
      onHotkeyPrefsChange,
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

    await mount(<SettingsModal {...modalProps} />);

    const replyStandard = Promise.withResolvers<HotkeyPrefsDto>();
    const replyStackOnly = Promise.withResolvers<HotkeyPrefsDto>();
    let fetchIndex = 0;
    getHotkeyOverride = () => {
      fetchIndex += 1;
      return fetchIndex === 1 ? replyStandard.promise : replyStackOnly.promise;
    };

    await act(async () => {
      await emit("remote-settings-changed", { change: "hotkey_preset" });
      await emit("remote-settings-changed", { change: "hotkey_preset" });
    });

    expect(getHotkeyCalls).toBe(2);

    // Newer Stack Only resolves first, then stale Standard resolves late
    await act(async () => {
      replyStackOnly.resolve(stackOnlyHotkeys);
      await Promise.resolve();
    });
    await act(async () => {
      replyStandard.resolve(standardHotkeys);
      await Promise.resolve();
    });

    expect(onHotkeyPrefsChange).toHaveBeenCalledTimes(1);
    expect(onHotkeyPrefsChange).toHaveBeenCalledWith(stackOnlyHotkeys);
  });
});
