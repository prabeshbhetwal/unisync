import { afterEach, beforeEach, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { DEVICE_TINTS, screenItemLocally } from "../src/api";
import { getSafeContextMenuHeader } from "../src/clip-context-menu";
import { CopiedStack } from "../src/CopiedStack";
import { OtpSettingsSection } from "../src/OtpSettingsSection";
import { QuickShelf } from "../src/QuickShelf";
import { PairDeviceModal, SettingsModal } from "../src/SettingsModal";
import { DEFAULT_OTP_CONFIG, SMART_VIEWS } from "../src/smart";
import type {
  DeviceTabDto,
  HotkeyPrefsDto,
  PasteItemDto,
  PeerDto,
  ShelfTabStateDto,
  SpacesStateDto,
  StatusDto,
} from "../src/types";

const selfPeer: PeerDto = {
  device_id: "self-dev",
  device_name: "PraBookPro",
  platform: "macos",
  is_self: true,
  connected: true,
  online: true,
  transport_tier: "Lan",
  endpoints: [],
  color_slot: 0,
} as unknown as PeerDto;

const remotePeer: PeerDto = {
  device_id: "peer-1",
  device_name: "Pixel 9",
  platform: "android",
  is_self: false,
  connected: false,
  online: false,
  transport_tier: "Relay",
  endpoints: [],
  color_slot: 2,
} as unknown as PeerDto;

const baseStatus: StatusDto = {
  device_id: "self-dev",
  device_name: "PraBookPro",
  platform: "macos",
  circle_id: "c1",
  capture_enabled: true,
  auto_sync: true,
  setup_completed: true,
  native_clipboard: true,
  paste_permission_granted: true,
  autostart: false,
  hotkey: "Alt+Shift+V",
  hotkey_registered: true,
  max_sync_bytes: 50_000_000,
  download_dir: "/tmp/UniSync",
  auto_accept_files: false,
  excluded_apps: [],
  peers: [selfPeer, remotePeer],
  relay_url: null,
  relay_configured: false,
  media_ttl_days: 7,
  max_storage_mb: 2048,
  storage_used_bytes: 0,
  capture_now_available: true,
  delete_local_only_default: false,
  capture_unknown_source: true,
  notify_incoming_clips: false,
  fetch_link_titles: false,
  privacy_veil: false,
  clipboard_download_policy: {
    uses_shared: false,
    effective: { mode: "all", limit_bytes: 10_000_000 },
    local: { mode: "all", limit_bytes: 10_000_000 },
    shared: null,
  },
} as unknown as StatusDto;

const baseSpaces: SpacesStateDto = {
  enabled: true,
  active_scope: "personal",
  work_safe: false,
  device_roles: {},
  routing_rules: [],
} as unknown as SpacesStateDto;

const baseHotkeys: HotkeyPrefsDto = {
  preset: "standard",
  copied_stack: "Alt+Shift+V",
  quick_shelf: "Alt+Shift+S",
  paste_next: "Control+Shift+V",
  main_window: "",
  bare_digits_fast_paste: false,
} as unknown as HotkeyPrefsDto;

let win: Window;
let root: Root;
let calls: { command: string; args: unknown }[];
const globals = new Map<string, PropertyDescriptor | undefined>();

beforeEach(async () => {
  win = new Window({ url: "https://unisync.test/" });
  for (const [name, value] of Object.entries({
    window: win,
    document: win.document,
    HTMLElement: win.HTMLElement,
    HTMLInputElement: win.HTMLInputElement,
    HTMLTextAreaElement: win.HTMLTextAreaElement,
    localStorage: win.localStorage,
    IS_REACT_ACT_ENVIRONMENT: true,
  })) {
    globals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true });
  }
  calls = [];
  let savedAlias = "Pixel 9";
  let savedColorSlot = 2;
  mockWindows("main");
  mockIPC((command, args) => {
    calls.push({ command, args });
    if (command === "get_otp_config") return DEFAULT_OTP_CONFIG;
    if (command === "get_otp_capture_status") {
      return {
        platform: "macos",
        notification_access: "allowed",
        notification_detail: "",
        native_host_registered: false,
        native_host_browsers: [],
        native_host_binary: null,
        native_host_extension_ids: [],
        imap_running: false,
        imap_summary: {
          enabled: false,
          host: "",
          port: 993,
          username: "",
          has_password: false,
          mailbox: "INBOX",
          use_tls: true,
          use_idle: true,
          poll_interval_secs: 15,
          last_error: null,
        },
      };
    }
    if (command === "list_transfers") return [];
    if (command === "get_remote_control_state") {
      return { enabled: false, paired_controllers: [], pending_requests: [], active_session: null };
    }
    if (command === "set_device_tab_pref") {
      const update = (args as { update?: { local_alias?: string; color_slot?: number } })?.update;
      if (update?.local_alias) savedAlias = update.local_alias;
      if (typeof update?.color_slot === "number") savedColorSlot = update.color_slot;
      return null;
    }
    if (command === "get_shelf_tab_state") {
      return {
        spaces_enabled: true,
        devices: [
          {
            device_id: "peer-1",
            display_name: savedAlias,
            platform: "android",
            is_self: false,
            online: false,
            is_pinned_tab: false,
            color_slot: savedColorSlot,
          },
        ],
        zero_clip_devices: [],
        archived_devices: [],
        active_team_circles_count: 0,
        unread_team_inbox_count: 0,
      };
    }
    return null;
  }, { shouldMockEvents: true });
  const { createRoot } = await import("react-dom/client");
  root = createRoot(document.body.appendChild(document.createElement("div")));
});

afterEach(async () => {
  await act(async () => root.unmount());
  clearMocks();
  await win.happyDOM.close();
  for (const [name, descriptor] of globals) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else Reflect.deleteProperty(globalThis, name);
  }
  globals.clear();
});

async function mount(view: ReactNode) {
  await act(async () => root.render(view));
}

test("[PRO-239 #7] Browser extension connection lives in Devices and transfers, not Verification codes", async () => {
  await mount(<OtpSettingsSection run={async fn => { await fn(); return true; }} notify={mock()} />);
  expect(document.body.textContent).not.toContain("Browser extension");
  expect(document.body.textContent).not.toContain("Connect browsers");

  await mount(
    <SettingsModal
      open={true}
      initialTab="transfers"
      onClose={mock()}
      status={baseStatus}
      appearance={{ theme: "dark", density: "comfortable", accent: "indigo" }}
      changeAppearance={mock()}
      spacesState={baseSpaces}
      onSpacesStateChange={mock()}
      hotkeyPrefs={baseHotkeys}
      onHotkeyPrefsChange={mock()}
      onClipboardPolicyChange={mock()}
      transfers={[]}
      onRefreshTransfers={mock(async () => {})}
      plugins={[]}
      onRefreshPlugins={mock(async () => {})}
      updateInfo={null}
      updateProgress={null}
      checkingUpdate={false}
      installingUpdate={false}
      onCheckUpdates={mock(async () => {})}
      onInstallUpdate={mock(async () => {})}
      onOpenPairDevice={mock()}
      run={async fn => { await fn(); return true; }}
      notify={mock()}
      removeUnpinned={mock()}
    />,
  );

  expect(document.body.textContent).toContain("Browser extension");
  expect(document.body.textContent).toContain("Connect browsers");
  // [PRO-239 #22] Offline device pill in Send files includes text status beside the dot
  expect(document.body.textContent).toContain("(offline)");
});

test("[PRO-239 #20] Settings Devices and transfers exposes device alias and color controls", async () => {
  await mount(
    <SettingsModal
      open={true}
      initialTab="transfers"
      onClose={mock()}
      status={baseStatus}
      appearance={{ theme: "dark", density: "comfortable", accent: "indigo" }}
      changeAppearance={mock()}
      spacesState={baseSpaces}
      onSpacesStateChange={mock()}
      hotkeyPrefs={baseHotkeys}
      onHotkeyPrefsChange={mock()}
      onClipboardPolicyChange={mock()}
      transfers={[]}
      onRefreshTransfers={mock(async () => {})}
      plugins={[]}
      onRefreshPlugins={mock(async () => {})}
      updateInfo={null}
      updateProgress={null}
      checkingUpdate={false}
      installingUpdate={false}
      onCheckUpdates={mock(async () => {})}
      onInstallUpdate={mock(async () => {})}
      onOpenPairDevice={mock()}
      run={async fn => { await fn(); return true; }}
      notify={mock()}
      removeUnpinned={mock()}
    />,
  );

  const customizeBtn = document.querySelector<HTMLButtonElement>('button[aria-label="Customize Pixel 9"]');
  expect(customizeBtn).not.toBeNull();
  await act(async () => customizeBtn!.click());

  const aliasInput = document.querySelector<HTMLInputElement>('input[aria-label="Alias for Pixel 9"]');
  expect(aliasInput).not.toBeNull();
  await act(async () => {
    Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")!.set!.call(aliasInput, "Work Phone");
    aliasInput!.dispatchEvent(new win.Event("input", { bubbles: true }) as unknown as Event);
  });
  const saveBtn = Array.from(document.querySelectorAll("button")).find(b => b.textContent?.trim() === "Save name")!;
  await act(async () => saveBtn.click());
  expect(calls).toContainEqual({
    command: "set_device_tab_pref",
    args: { update: { device_id: "peer-1", local_alias: "Work Phone" } },
  });

  const tintChoice = DEVICE_TINTS[3];
  const colorBtn = document.querySelector<HTMLButtonElement>(`button[aria-label="Use ${tintChoice.name} for Work Phone"]`);
  expect(colorBtn).not.toBeNull();
  await act(async () => colorBtn!.click());
  expect(calls).toContainEqual({
    command: "set_device_tab_pref",
    args: { update: { device_id: "peer-1", color_slot: tintChoice.slot } },
  });

  // Closing and reopening Customize preserves the saved alias instead of reverting to original device_name
  const doneBtn = document.querySelector<HTMLButtonElement>('button[aria-label="Customize Work Phone"]');
  expect(doneBtn).not.toBeNull();
  await act(async () => doneBtn!.click());
  const reopenBtn = document.querySelector<HTMLButtonElement>('button[aria-label="Customize Work Phone"]');
  expect(reopenBtn).not.toBeNull();
  await act(async () => reopenBtn!.click());
  const reopenedInput = document.querySelector<HTMLInputElement>('input[aria-label="Alias for Work Phone"]');
  expect(reopenedInput?.value).toBe("Work Phone");
});

test("[PRO-239 #22] PairDeviceModal tabs support arrow/Home/End navigation and associate tabpanel", async () => {
  await mount(
    <PairDeviceModal
      open={true}
      onClose={mock()}
      status={baseStatus}
      nearby={[]}
      onRefreshNearby={mock(async () => {})}
      run={async fn => { await fn(); return true; }}
      notify={mock()}
    />,
  );

  const tablist = document.querySelector<HTMLElement>('[role="tablist"]')!;
  const tabs = Array.from(tablist.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
  expect(tabs.length).toBe(3);
  expect(tabs[0].getAttribute("aria-selected")).toBe("true");
  expect(tabs[0].tabIndex).toBe(0);
  expect(tabs[1].tabIndex).toBe(-1);

  for (const button of tabs) {
    const panel = document.getElementById(button.getAttribute("aria-controls")!);
    expect(panel?.getAttribute("aria-labelledby")).toBe(button.id);
    expect(panel?.hidden).toBe(button !== tabs[0]);
  }
  const activePanel = () => document.querySelector<HTMLElement>('[role="tabpanel"]:not([hidden])');
  expect(activePanel()?.id).toBe(tabs[0].getAttribute("aria-controls"));
  expect(activePanel()?.getAttribute("aria-labelledby")).toBe(tabs[0].id);

  // ArrowRight moves selection and focus to tab 2 and swaps tabpanel association.
  tabs[0].focus();
  await act(async () => {
    tabs[0].dispatchEvent(new win.KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }) as unknown as Event);
  });
  expect(tabs[1].getAttribute("aria-selected")).toBe("true");
  expect(document.activeElement).toBe(tabs[1]);
  expect(activePanel()?.id).toBe(tabs[1].getAttribute("aria-controls"));
  expect(activePanel()?.getAttribute("aria-labelledby")).toBe(tabs[1].id);

  // End jumps to the last tab; Home jumps back to the first tab; ArrowLeft wraps to last.
  await act(async () => {
    tabs[1].dispatchEvent(new win.KeyboardEvent("keydown", { key: "End", bubbles: true }) as unknown as Event);
  });
  expect(tabs[2].getAttribute("aria-selected")).toBe("true");
  expect(document.activeElement).toBe(tabs[2]);
  expect(activePanel()?.id).toBe(tabs[2].getAttribute("aria-controls"));

  await act(async () => {
    tabs[2].dispatchEvent(new win.KeyboardEvent("keydown", { key: "Home", bubbles: true }) as unknown as Event);
  });
  expect(tabs[0].getAttribute("aria-selected")).toBe("true");
  expect(document.activeElement).toBe(tabs[0]);

  await act(async () => {
    tabs[0].dispatchEvent(new win.KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }) as unknown as Event);
  });
  expect(tabs[2].getAttribute("aria-selected")).toBe("true");
  expect(document.activeElement).toBe(tabs[2]);
});

test("[PRO-239 #8 & #20] QuickShelf uses Ctrl+` (never Cmd+`) on macOS and anchors device context menu to tab", async () => {
  const prevPlatform = Object.getOwnPropertyDescriptor(globalThis.navigator, "platform");
  Object.defineProperty(globalThis.navigator, "platform", { value: "MacIntel", configurable: true });
  try {
    const onSpaceScopeChange = mock();
    const deviceTab: DeviceTabDto = {
      device_id: "peer-1",
      display_name: "Pixel 9",
      platform: "android",
      is_self: false,
      online: true,
      is_pinned_tab: true,
      color_slot: 2,
      space_role: "dual",
      total_clips: 1,
      clips_24h: 1,
      score: 1,
    } as unknown as DeviceTabDto;
    const tabState: ShelfTabStateDto = {
      spaces_enabled: true,
      devices: [deviceTab],
      zero_clip_devices: [],
      archived_devices: [],
      active_team_circles_count: 0,
      unread_team_inbox_count: 0,
    };

    await mount(
      <QuickShelf
        items={[]}
        activeOtps={[]}
        peers={[selfPeer, remotePeer]}
        tabState={tabState}
        teamBundles={[]}
        query=""
        onQueryChange={mock()}
        activeDeviceId={null}
        onActiveDeviceChange={mock()}
        spacesEnabled={true}
        spaceScope="personal"
        onSpaceScopeChange={onSpaceScopeChange}
        workSafe={false}
        privacyVeil={false}
        targetAppName="Notes"
        targetIsElevated={false}
        canAutoPaste={true}
        needsPastePermission={false}
        bareDigitsFastPaste={false}
        sessionNonce={1}
        isDeleteConfirmOpen={false}
        onPasteItem={mock()}
        onPinItem={mock()}
        onPinItems={mock()}
        onDeleteItem={mock()}
        onDeleteItems={mock()}
        onSwitchToStack={mock()}
        onEscalateMain={mock()}
        onDismiss={mock()}
        onRefresh={mock()}
      />,
    );

    const spaceBtn = document.querySelector<HTMLButtonElement>(".qs-space-btn");
    expect(spaceBtn?.title).toContain("⌃`");
    expect(spaceBtn?.title).not.toContain("⌘`");

    // Cmd+` must NOT switch Space on macOS (macOS reserves it for window cycling)
    await act(async () => {
      win.dispatchEvent(new win.KeyboardEvent("keydown", { key: "`", code: "Backquote", metaKey: true, bubbles: true }) as unknown as Event);
    });
    expect(onSpaceScopeChange).toHaveBeenCalledTimes(0);

    // Ctrl+` DOES switch Space on macOS
    await act(async () => {
      win.dispatchEvent(new win.KeyboardEvent("keydown", { key: "`", code: "Backquote", ctrlKey: true, bubbles: true }) as unknown as Event);
    });
    expect(onSpaceScopeChange).toHaveBeenCalledTimes(1);

    // Device context menu anchors to the tab's bottom rect rather than hardcoded top: 8
    const tabBtn = Array.from(document.querySelectorAll<HTMLButtonElement>("button.qs-tab")).find(b => b.textContent?.includes("Pixel 9"))!;
    tabBtn.getBoundingClientRect = () => ({ left: 140, top: 10, right: 240, bottom: 44, width: 100, height: 34, x: 140, y: 10, toJSON: () => ({}) });
    await act(async () => {
      tabBtn.dispatchEvent(new win.MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 160, clientY: 20 }) as unknown as Event);
    });
    const menu = document.querySelector<HTMLElement>('[role="menu"]');
    expect(menu).not.toBeNull();
    expect(menu!.getAttribute("style")).toContain("48px");
  } finally {
    if (prevPlatform) Object.defineProperty(globalThis.navigator, "platform", prevPlatform);
  }
});

test("[PRO-239 #8] CopiedStack ignores Cmd+` on macOS and responds to Ctrl+`", async () => {
  const prevPlatform = Object.getOwnPropertyDescriptor(globalThis.navigator, "platform");
  Object.defineProperty(globalThis.navigator, "platform", { value: "MacIntel", configurable: true });
  try {
    await mount(
      <CopiedStack
        items={[]}
        activeOtps={[]}
        devices={[]}
        peers={[selfPeer]}
        pasteStack={{ armed: false, mode: "fifo", items: [] }}
        query=""
        onQueryChange={mock()}
        activeDeviceId={null}
        onActiveDeviceChange={mock()}
        spacesEnabled={true}
        spaceScope="personal"
        workSafe={false}
        privacyVeil={false}
        targetAppName="Notes"
        targetIsElevated={false}
        canAutoPaste={true}
        needsPastePermission={false}
        bareDigitsFastPaste={false}
        sessionNonce={1}
        isDeleteConfirmOpen={false}
        onPasteItem={mock()}
        onPinItem={mock()}
        onDeleteItem={mock()}
        onSwitchToShelf={mock()}
        onEscalateMain={mock()}
        onDismiss={mock()}
        onStackMutated={mock()}
      />,
    );

    const peekBtn = () =>
      Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find(b =>
        b.title.includes("clips until the next paste"),
      );
    expect(peekBtn()?.title).toContain("⌃`");
    expect(peekBtn()?.textContent).toContain("Personal");

    // Cmd+` must NOT trigger Cross-Space Peek on macOS
    await act(async () => {
      win.dispatchEvent(new win.KeyboardEvent("keydown", { key: "`", code: "Backquote", metaKey: true, bubbles: true }) as unknown as Event);
    });
    expect(peekBtn()?.textContent).toContain("Personal");

    // Ctrl+` toggles Cross-Space Peek on macOS
    await act(async () => {
      win.dispatchEvent(new win.KeyboardEvent("keydown", { key: "`", code: "Backquote", ctrlKey: true, bubbles: true }) as unknown as Event);
    });
    expect(peekBtn()?.textContent).toContain("Work");
  } finally {
    if (prevPlatform) Object.defineProperty(globalThis.navigator, "platform", prevPlatform);
  }
});

test("[PRO-239 #14 & #21] QuickShelf renders compact hit-target controls backed by >=24px CSS rules and removes OTP jargon", async () => {
  const css = readFileSync(resolve(import.meta.dir, "../src/styles.css"), "utf8");
  const styleEl = document.createElement("style");
  styleEl.textContent = css;
  document.head.appendChild(styleEl);

  const sampleClip: PasteItemDto = {
    id: "clip-1",
    primary_type: "Text",
    preview_text: "hello world",
    origin_device_id: "self-dev",
    origin_device_name: "PraBookPro",
    created_ms: Date.now(),
    updated_ms: Date.now(),
    total_size_bytes: 11,
    blob_cached_locally: true,
    is_pinned: false,
    smart_lens: "notes",
    tags: [],
    file_entries: [],
    detected_entities: [],
    acked_peer_ids: [],
    mime_type: "text/plain",
  } as unknown as PasteItemDto;

  const teamBundle = {
    dispatch_id: "disp-1",
    team_circle_id: "circle-1",
    team_circle_name: "Design",
    sender_display_name: "Alex",
    created_ms: Date.now(),
    items: [
      {
        team_item_id: "t-1",
        primary_type: "Text",
        preview_text: "Shared spec",
        file_name: null,
        total_size_bytes: 11,
        has_sensitive_findings: false,
        promoted_paste_id: null,
      },
    ],
  } as unknown as Parameters<typeof QuickShelf>[0]["teamBundles"][number];

  await mount(
    <QuickShelf
      items={[sampleClip]}
      activeOtps={[]}
      peers={[selfPeer]}
      tabState={{
        spaces_enabled: false,
        devices: [],
        zero_clip_devices: [],
        archived_devices: [],
        active_team_circles_count: 1,
        unread_team_inbox_count: 1,
      }}
      teamBundles={[teamBundle]}
      query=""
      onQueryChange={mock()}
      activeDeviceId={null}
      onActiveDeviceChange={mock()}
      spacesEnabled={false}
      spaceScope="personal"
      onSpaceScopeChange={mock()}
      workSafe={false}
      privacyVeil={false}
      targetAppName="Notes"
      targetIsElevated={false}
      canAutoPaste={true}
      needsPastePermission={false}
      bareDigitsFastPaste={false}
      sessionNonce={1}
      isDeleteConfirmOpen={false}
      onPasteItem={mock()}
      onPinItem={mock()}
      onPinItems={mock()}
      onDeleteItem={mock()}
      onDeleteItems={mock()}
      onSwitchToStack={mock()}
      onEscalateMain={mock()}
      onDismiss={mock()}
      onRefresh={mock()}
    />,
  );

  // Helper to read border-box dimensions & ::after hit-box expansion from the applied stylesheet
  const ruleBlock = (selector: string) => {
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const m = css.match(new RegExp(`${escaped}\\s*\\{([^}]+)\\}`));
    return m ? m[1] : "";
  };
  const pxVal = (block: string, prop: string) => {
    const m = block.match(new RegExp(`(?:^|;|\\s)${prop}\\s*:\\s*([\\d.]+)px`));
    return m ? Number(m[1]) : 0;
  };
  const borderWidth = (block: string) => {
    const m = block.match(/border\s*:\s*([\d.]+)px/);
    return m ? Number(m[1]) : 0;
  };
  const afterInset = (selector: string): [number, number] => {
    const block = ruleBlock(`${selector}::after`);
    const m = block.match(/inset\s*:\s*(-?[\d.]+)px(?:\s+(-?[\d.]+)px)?/);
    if (!m) return [0, 0];
    const v = Math.abs(Number(m[1]));
    const h = m[2] !== undefined ? Math.abs(Number(m[2])) : v;
    return [v, h];
  };

  // Rendered Quick Shelf checkbox & preview button keep compact computed visual size while ::after hit-box expands to >=24x24
  const ordChk = document.querySelector<HTMLElement>(".qs-ord-chk");
  expect(ordChk).not.toBeNull();
  const ordStyle = win.getComputedStyle(ordChk!);
  const ordW = parseFloat(ordStyle.width) || pxVal(ruleBlock(".qs-ord-chk"), "width");
  const ordH = parseFloat(ordStyle.height) || pxVal(ruleBlock(".qs-ord-chk"), "height");
  const ordBorder = parseFloat(ordStyle.borderTopWidth) || borderWidth(ruleBlock(".qs-ord-chk"));
  const [ordInsetV, ordInsetH] = afterInset(".qs-ord-chk");
  expect(ordW).toBe(18);
  expect(ordH).toBe(18);
  expect(ordW - 2 * ordBorder + 2 * ordInsetH).toBeGreaterThanOrEqual(24);
  expect(ordH - 2 * ordBorder + 2 * ordInsetV).toBeGreaterThanOrEqual(24);

  const previewBtn = document.querySelector<HTMLButtonElement>(".qs-preview-btn");
  expect(previewBtn).not.toBeNull();
  const prevStyle = win.getComputedStyle(previewBtn!);
  const prevW = parseFloat(prevStyle.width) || pxVal(ruleBlock(".qs-preview-btn"), "width");
  const prevH = parseFloat(prevStyle.height) || pxVal(ruleBlock(".qs-preview-btn"), "height");
  const [prevInsetV, prevInsetH] = afterInset(".qs-preview-btn");
  expect(prevW).toBe(18);
  expect(prevH).toBe(18);
  expect(prevW + 2 * prevInsetH).toBeGreaterThanOrEqual(24);
  expect(prevH + 2 * prevInsetV).toBeGreaterThanOrEqual(24);

  // Switch to Team tab and verify rendered Save button keeps visual height 18px with >=24px hit height
  const teamTab = document.querySelector<HTMLButtonElement>('button[aria-label*="Team Inbox"]')!;
  await act(async () => teamTab.click());
  const teamSaveBtn = document.querySelector<HTMLButtonElement>(".qs-team-save-btn");
  expect(teamSaveBtn).not.toBeNull();
  const saveStyle = win.getComputedStyle(teamSaveBtn!);
  const saveH = parseFloat(saveStyle.height) || pxVal(ruleBlock(".qs-team-save-btn"), "height");
  const [saveInsetV] = afterInset(".qs-team-save-btn");
  expect(saveH).toBe(18);
  expect(saveH - 2 + 2 * saveInsetV).toBeGreaterThanOrEqual(24);

  // Row checkbox visual 16x16 with >=24x24 clickable area
  const rowBlock = ruleBlock(".row-chk");
  const rowBorder = borderWidth(rowBlock);
  const [rowInsetV, rowInsetH] = afterInset(".row-chk");
  expect(pxVal(rowBlock, "width") - 2 * rowBorder + 2 * rowInsetH).toBeGreaterThanOrEqual(24);
  expect(pxVal(rowBlock, "height") - 2 * rowBorder + 2 * rowInsetV).toBeGreaterThanOrEqual(24);

  const codesView = SMART_VIEWS.find(v => v.id === "codes");
  expect(codesView?.name).toBe("Verification codes");
  expect(codesView?.name).not.toContain("OTP");

  const otpItem = {
    id: "otp-1",
    primary_type: "Text",
    preview_text: "482910",
    otp_info: { code: "482910", service_name: "Acme", channel: "sms" },
    expires_at_ms: Date.now() + 60_000,
    tags: [],
    file_entries: [],
    detected_entities: [],
    acked_peer_ids: [],
  } as unknown as PasteItemDto;

  const findings = screenItemLocally(otpItem, { spacesEnabled: false });
  expect(findings.every(f => !/\bOTP\b/.test(f.label))).toBe(true);
  const header = getSafeContextMenuHeader([otpItem]);
  expect(header.shieldLabel).not.toContain("OTP");
});
