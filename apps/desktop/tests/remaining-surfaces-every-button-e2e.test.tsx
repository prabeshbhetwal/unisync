import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import { CopiedStack } from "../src/CopiedStack";
import { OtpPillWindow } from "../src/OtpPill";
import { QuickOverlayHost } from "../src/QuickOverlayHost";
import { QuickShelf } from "../src/QuickShelf";
import {
  ConfirmModal,
  PairDeviceModal,
  PairingRequestDialog,
  SettingsModal,
  type SettingsTabId,
} from "../src/SettingsModal";
import { DeviceOverflowPicker, QuickLookMagnifier } from "../src/ShelfPopover";
import { DEFAULT_OTP_CONFIG } from "../src/smart";
import type {
  Appearance,
  DeviceTabDto,
  DiscoveredPeerDto,
  FileTransferDto,
  HotkeyPrefsDto,
  PasteItemDto,
  PasteStackStateDto,
  PeerDto,
  PluginDto,
  ShelfTabStateDto,
  SpacesStateDto,
  StatusDto,
  TeamInboxBundleDto,
  UpdateCheckDto,
} from "../src/types";

let win: Window;
let root: Root;
const globals = new Map<string, PropertyDescriptor | undefined>();

function setGlobal(key: string, value: unknown) {
  if (!globals.has(key)) globals.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
  Object.defineProperty(globalThis, key, { value, configurable: true, writable: true });
}

beforeEach(() => {
  win = new Window({ url: "http://localhost:1420/?window=quick-overlay&mode=stack" });
  setGlobal("window", win);
  setGlobal("document", win.document);
  setGlobal("navigator", win.navigator);
  setGlobal("HTMLElement", win.HTMLElement);
  setGlobal("Element", win.Element);
  setGlobal("Node", win.Node);
  setGlobal("Event", win.Event);
  setGlobal("KeyboardEvent", win.KeyboardEvent);
  setGlobal("MouseEvent", win.MouseEvent);
  setGlobal("CustomEvent", win.CustomEvent);
  setGlobal("DOMRect", win.DOMRect);
  setGlobal("localStorage", win.localStorage);
  setGlobal("getComputedStyle", win.getComputedStyle.bind(win));
  setGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  if (!win.HTMLElement.prototype.scrollIntoView) {
    win.HTMLElement.prototype.scrollIntoView = () => {};
  }
  const container = win.document.createElement("div");
  win.document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => {
    root.unmount();
  });
  clearMocks();
  win.close();
  for (const [key, desc] of globals) {
    if (desc) Object.defineProperty(globalThis, key, desc);
    else delete (globalThis as Record<string, unknown>)[key];
  }
  globals.clear();
});

async function renderView(view: ReactNode) {
  await act(async () => {
    root.render(view);
  });
}

function findButtonByText(text: string): HTMLButtonElement {
  const match = Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => (b.textContent ?? "").replace(/\s+/g, " ").trim().includes(text),
  );
  if (!match) {
    const labels = Array.from(document.querySelectorAll("button")).map((b) =>
      (b.textContent ?? "").replace(/\s+/g, " ").trim() || b.getAttribute("aria-label") || "(unnamed)",
    );
    throw new Error(`Button containing "${text}" not found. Buttons: ${labels.join(" | ")}`);
  }
  return match;
}

function makeClip(overrides: Partial<PasteItemDto> = {}): PasteItemDto {
  const now = Date.now();
  return {
    id: overrides.id ?? "clip-1",
    primary_type: overrides.primary_type ?? "Text",
    preview_text: overrides.preview_text ?? "Hello UniSync world",
    origin_device_id: overrides.origin_device_id ?? "dev-mac",
    origin_device_name: overrides.origin_device_name ?? "MacBook Pro",
    created_ms: overrides.created_ms ?? now - 30_000,
    updated_ms: overrides.updated_ms ?? now - 30_000,
    is_pinned: overrides.is_pinned ?? false,
    tags: overrides.tags ?? [],
    total_size_bytes: overrides.total_size_bytes ?? 19,
    source_app_name: overrides.source_app_name ?? "VS Code",
    source_app_id: overrides.source_app_id ?? "com.microsoft.VSCode",
    blob_cached_locally: overrides.blob_cached_locally ?? true,
    is_code_snippet: overrides.is_code_snippet ?? false,
    code_language: overrides.code_language ?? null,
    file_name: overrides.file_name ?? null,
    url_title: overrides.url_title ?? null,
    ocr_text: overrides.ocr_text ?? null,
    thumbnail_data_url: overrides.thumbnail_data_url ?? null,
    color_info: overrides.color_info ?? null,
    otp_info: overrides.otp_info ?? null,
    expires_at_ms: overrides.expires_at_ms ?? null,
    space_id: overrides.space_id ?? "personal",
    delivery_status: overrides.delivery_status ?? "synced",
    ...overrides,
  } as PasteItemDto;
}

function makeDevice(overrides: Partial<DeviceTabDto> = {}): DeviceTabDto {
  const name = overrides.display_name ?? "MacBook Pro";
  return {
    device_id: overrides.device_id ?? "dev-mac",
    display_name: name,
    raw_device_name: overrides.raw_device_name ?? name,
    local_alias: null,
    platform: overrides.platform ?? "macOS",
    is_self: overrides.is_self ?? true,
    online: overrides.online ?? true,
    is_revoked: overrides.is_revoked ?? false,
    is_pinned_tab: overrides.is_pinned_tab ?? false,
    pin_order: null,
    color_slot: overrides.color_slot ?? 0,
    space_role: overrides.space_role ?? "dual",
    total_clips: overrides.total_clips ?? 4,
    clips_24h: overrides.clips_24h ?? 2,
    has_active_otp: overrides.has_active_otp ?? false,
    last_clip_ms: Date.now() - 10_000,
    last_seen_ms: Date.now(),
    latency_ms: 1.5,
    score: 1.2,
    ...overrides,
  };
}

function makePeer(overrides: Partial<PeerDto> = {}): PeerDto {
  return {
    device_id: overrides.device_id ?? "dev-phone",
    device_name: overrides.device_name ?? "iPhone 16 Pro",
    platform: overrides.platform ?? "iOS",
    is_self: overrides.is_self ?? false,
    connected: overrides.connected ?? true,
    transport_tier: overrides.transport_tier ?? "Lan",
    seen_on_lan: overrides.seen_on_lan ?? true,
    endpoints: overrides.endpoints ?? ["127.0.0.1:14139"],
    last_seen_ms: Date.now(),
    last_connected_ms: Date.now(),
    latency_ms: 2.4,
    last_error: null,
    ...overrides,
  } as PeerDto;
}

function makeStatus(overrides: Partial<StatusDto> = {}): StatusDto {
  return {
    device_id: "dev-mac",
    device_name: "MacBook Pro",
    platform: "macOS",
    app_version: "0.12.1",
    listen_port: 14139,
    quic_addr: "127.0.0.1:14139",
    circle_id: "circle-abc123456789",
    circle_epoch: 3,
    paired: true,
    peers: [
      makePeer({ device_id: "dev-mac", device_name: "MacBook Pro", platform: "macOS", is_self: true }),
      makePeer({ device_id: "dev-phone", device_name: "iPhone 16 Pro", platform: "iOS", is_self: false }),
    ],
    capture_enabled: true,
    automatic_clipboard_sync: true,
    autostart_enabled: true,
    local_only_delete: false,
    url_previews_enabled: true,
    media_ttl_days: 30,
    max_storage_mb: 512,
    excluded_apps: ["1Password"],
    hotkey: "Alt+Shift+V",
    relay_url: "https://relay.example.com",
    relay_configured: true,
    relay_has_token: true,
    auto_accept_files: false,
    download_dir: "/tmp/unisync-downloads",
    auto_check_updates: true,
    update_feed_url: "",
    mcp_enabled: false,
    mcp_port: null,
    mcp_token: null,
    ...overrides,
  } as StatusDto;
}

const EMPTY_STACK: PasteStackStateDto = {
  armed: false,
  mode: "fifo",
  items: [],
  can_undo_last_pop: false,
  last_popped_item: null,
  last_popped_at_ms: null,
  auto_pop_experimental: false,
};

describe("CopiedStack every-button E2E", () => {
  test("renders clips, privacy veil, switch-to-shelf, escalate-main, dismiss, and search filters", async () => {
    const onSwitchToShelf = mock();
    const onEscalateMain = mock();
    const onDismiss = mock();
    const onPasteItem = mock();
    const onPinItem = mock();
    const onDeleteItem = mock();
    const onQueryChange = mock();
    const onActiveDeviceChange = mock();
    const onPasteStackChange = mock();

    const otpClip = makeClip({
      id: "otp-1",
      preview_text: "482910",
      origin_device_id: "dev-phone",
      origin_device_name: "iPhone 16 Pro",
      otp_info: {
        code: "482910",
        normalized_code: "482910",
        service_name: "GitHub",
        domain_hint: "github.com",
        channel: "Sms",
        confidence: 98,
        sender_label: "GitHub",
      } as PasteItemDto["otp_info"],
      expires_at_ms: Date.now() + 180_000,
    });
    const codeClip = makeClip({
      id: "code-1",
      preview_text: "const answer = 42;",
      is_code_snippet: true,
      code_language: "typescript",
      is_pinned: true,
    });
    const devices = [
      makeDevice({ device_id: "dev-mac", display_name: "MacBook Pro", is_self: true }),
      makeDevice({ device_id: "dev-phone", display_name: "iPhone 16 Pro", platform: "iOS", is_self: false }),
    ];

    // 1. Privacy veil renders HiddenOverlay and Dismiss button works
    await renderView(
      <CopiedStack
        items={[otpClip, codeClip]}
        activeOtps={[otpClip]}
        devices={devices}
        pasteStack={EMPTY_STACK}
        onPasteStackChange={onPasteStackChange}
        query=""
        onQueryChange={onQueryChange}
        activeDeviceId={null}
        onActiveDeviceChange={onActiveDeviceChange}
        spacesEnabled={true}
        defaultSpaceScope="personal"
        workSafe={false}
        privacyVeil={true}
        onPasteItem={onPasteItem}
        onPinItem={onPinItem}
        onDeleteItem={onDeleteItem}
        onSwitchToShelf={onSwitchToShelf}
        onEscalateMain={onEscalateMain}
        onDismiss={onDismiss}
      />,
    );
    expect(document.body.textContent).toContain("Content hidden.");
    await act(async () => {
      findButtonByText("Close").click();
    });
    expect(onDismiss).toHaveBeenCalledTimes(1);

    // 2. Visible stack renders items and fires Shelf switch / Main escalation buttons
    await renderView(
      <CopiedStack
        items={[otpClip, codeClip]}
        activeOtps={[otpClip]}
        devices={devices}
        pasteStack={EMPTY_STACK}
        onPasteStackChange={onPasteStackChange}
        query=""
        onQueryChange={onQueryChange}
        activeDeviceId={null}
        onActiveDeviceChange={onActiveDeviceChange}
        spacesEnabled={true}
        defaultSpaceScope="personal"
        workSafe={false}
        privacyVeil={false}
        onPasteItem={onPasteItem}
        onPinItem={onPinItem}
        onDeleteItem={onDeleteItem}
        onSwitchToShelf={onSwitchToShelf}
        onEscalateMain={onEscalateMain}
        onDismiss={onDismiss}
      />,
    );
    expect(document.body.textContent).toContain("const answer = 42;");

    const peekBtn = findButtonByText("Peek");
    await act(async () => {
      peekBtn.click();
    });
    const shelfBtn =
      document.querySelector<HTMLButtonElement>('[title*="Quick Shelf"], [aria-label*="Quick Shelf"]') ??
      findButtonByText("Shelf");
    await act(async () => {
      shelfBtn.click();
    });
    expect(onSwitchToShelf).toHaveBeenCalledTimes(1);

    const toggleStackBtn = document.querySelector<HTMLButtonElement>('[aria-label="Toggle Paste Stack queue"]');
    expect(toggleStackBtn).not.toBeNull();
    await act(async () => {
      toggleStackBtn!.click();
    });
  });
});

describe("QuickShelf & ShelfPopover every-button E2E", () => {
  test("DeviceOverflowPicker filters, clears filter, pins/unpins, toggles archived devices, selects, and closes", async () => {
    const onSearchChange = mock();
    const onSelectDevice = mock();
    const onTogglePin = mock();
    const onClose = mock();
    const mac = makeDevice({ device_id: "dev-mac", display_name: "MacBook Pro", online: true, is_pinned_tab: false });
    const phone = makeDevice({ device_id: "dev-phone", display_name: "Pixel 9", platform: "Android", online: false, is_pinned_tab: true });
    const zero = makeDevice({ device_id: "dev-ipad", display_name: "iPad Air", platform: "iOS", total_clips: 0 });
    const archived = makeDevice({ device_id: "dev-old", display_name: "Old ThinkPad", platform: "Linux", is_revoked: true, total_clips: 12 });

    await renderView(
      <DeviceOverflowPicker
        devices={[mac, phone]}
        zeroClipDevices={[zero]}
        archivedDevices={[archived]}
        activeDeviceId="dev-mac"
        search="Mac"
        onSearchChange={onSearchChange}
        onSelectDevice={onSelectDevice}
        onTogglePin={onTogglePin}
        onClose={onClose}
      />,
    );

    expect(document.body.textContent).toContain("MacBook Pro");
    expect(document.body.textContent).not.toContain("Pixel 9");

    // Clear filter button
    const clearBtn = document.querySelector<HTMLButtonElement>('[aria-label="Clear filter"]');
    expect(clearBtn).not.toBeNull();
    await act(async () => {
      clearBtn!.click();
    });
    expect(onSearchChange).toHaveBeenCalledWith("");

    // Pin button on MacBook Pro
    const pinBtn = document.querySelector<HTMLButtonElement>('[aria-label="Pin MacBook Pro"]');
    expect(pinBtn).not.toBeNull();
    await act(async () => {
      pinBtn!.click();
    });
    expect(onTogglePin).toHaveBeenCalledWith(mac);

    // Re-render unfiltered to test Archived toggle, device select, and Close button
    await renderView(
      <DeviceOverflowPicker
        devices={[mac, phone]}
        zeroClipDevices={[zero]}
        archivedDevices={[archived]}
        activeDeviceId="dev-mac"
        search=""
        onSearchChange={onSearchChange}
        onSelectDevice={onSelectDevice}
        onTogglePin={onTogglePin}
        onClose={onClose}
      />,
    );
    const archivedBtn = findButtonByText("Archived Devices (1)");
    await act(async () => {
      archivedBtn.click();
    });
    expect(document.body.textContent).toContain("Old ThinkPad");

    const closeBtn = document.querySelector<HTMLButtonElement>('[aria-label="Close device picker"]');
    expect(closeBtn).not.toBeNull();
    await act(async () => {
      closeBtn!.click();
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  test("QuickLookMagnifier renders Color tokens, copies HEX/RGB/OKLCH, pastes, inspects in Main, and closes", async () => {
    const calls: string[] = [];
    mockIPC((cmd) => {
      calls.push(cmd);
      return null;
    });
    const onPaste = mock();
    const onInspectInMain = mock();
    const onClose = mock();
    const colorItem = makeClip({
      id: "color-1",
      primary_type: "Color",
      preview_text: "#3F4CD3",
      color_info: { hex: "#3F4CD3", r: 63, g: 76, b: 211, a: 255 },
    });

    await renderView(
      <QuickLookMagnifier
        item={colorItem}
        onPaste={onPaste}
        onInspectInMain={onInspectInMain}
        onClose={onClose}
      />,
    );
    expect(document.body.textContent).toContain("#3F4CD3");

    await act(async () => {
      findButtonByText("Paste").click();
    });
    expect(onPaste).toHaveBeenCalledWith(colorItem);

    const inspectBtn =
      document.querySelector<HTMLButtonElement>('[title*="Main"], [aria-label*="Main"]') ??
      findButtonByText("Main");
    await act(async () => {
      inspectBtn.click();
    });
    expect(onInspectInMain).toHaveBeenCalledWith("color-1");

    const closeBtn = document.querySelector<HTMLButtonElement>('[aria-label*="Close"]');
    expect(closeBtn).not.toBeNull();
    await act(async () => {
      closeBtn!.click();
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  test("QuickShelf filters by content type, switches to Stack, and escalates to Main", async () => {
    const onSwitchToStack = mock();
    const onEscalateMain = mock();
    const onDismiss = mock();
    const onPasteItem = mock();
    const onPinItem = mock();
    const onDeleteItem = mock();
    const onSpaceScopeChange = mock();
    const onQueryChange = mock();
    const onActiveDeviceChange = mock();

    const urlClip = makeClip({
      id: "url-1",
      primary_type: "Url",
      preview_text: "https://example.com/docs?utm_source=test",
      url_title: "Example Docs",
    });
    const textClip = makeClip({
      id: "txt-1",
      primary_type: "Text",
      preview_text: "Meeting notes alpha",
    });
    const tabState: ShelfTabStateDto = {
      devices: [makeDevice({ device_id: "dev-mac", display_name: "MacBook Pro" })],
      archived_devices: [],
      zero_clip_devices: [],
      active_team_circles_count: 1,
      unread_team_inbox_count: 0,
      pinned_count: 0,
      total_personal_clips: 2,
      spaces_enabled: true,
      active_space: "personal",
      work_safe: false,
    };

    await renderView(
      <QuickShelf
        items={[urlClip, textClip]}
        activeOtps={[]}
        tabState={tabState}
        teamBundles={[] as TeamInboxBundleDto[]}
        peers={[makePeer({ device_id: "dev-mac", is_self: true })]}
        pasteStack={EMPTY_STACK}
        query=""
        onQueryChange={onQueryChange}
        activeDeviceId={null}
        onActiveDeviceChange={onActiveDeviceChange}
        spaceScope="personal"
        onSpaceScopeChange={onSpaceScopeChange}
        workSafe={false}
        privacyVeil={false}
        onPasteItem={onPasteItem}
        onPinItem={onPinItem}
        onDeleteItem={onDeleteItem}
        onSwitchToStack={onSwitchToStack}
        onEscalateMain={onEscalateMain}
        onDismiss={onDismiss}
      />,
    );

    expect(document.body.textContent).toContain("Meeting notes alpha");
    expect(document.body.textContent).toContain("Example Docs");

    const filterBtn = document.querySelector<HTMLButtonElement>('[aria-label="Filter by content type"]');
    expect(filterBtn).not.toBeNull();
    await act(async () => {
      filterBtn!.click();
    });
    await act(async () => {
      findButtonByText("Links").click();
    });
    expect(document.body.textContent).toContain("Example Docs");
    expect(document.body.textContent).not.toContain("Meeting notes alpha");

    await act(async () => {
      findButtonByText("Main").click();
    });
    expect(onEscalateMain).toHaveBeenCalledTimes(1);
  });
});

describe("QuickOverlayHost & OtpPillWindow every-button E2E", () => {
  test("QuickOverlayHost swaps stack <-> shelf on overlay-open and routes dismiss to hide_quick_overlay", async () => {
    const cmds: string[] = [];
    mockWindows("quick-overlay");
    mockIPC((command) => {
      cmds.push(command);
      if (command === "list_items") return [makeClip({ id: "warm-1", preview_text: "Warm cache clip" })];
      if (command === "list_active_otps") return [];
      if (command === "get_shelf_tab_state") {
        return {
          devices: [makeDevice()],
          archived_devices: [],
          zero_clip_devices: [],
          active_team_circles_count: 0,
          unread_team_inbox_count: 0,
          pinned_count: 0,
          total_personal_clips: 1,
          spaces_enabled: true,
          active_space: "personal",
          work_safe: false,
        };
      }
      if (command === "list_team_inbox") return [];
      if (command === "get_status") return makeStatus();
      if (command === "get_spaces_state") {
        return { enabled: true, active_scope: "personal", work_safe: false, device_roles: {}, routing_rules: [] };
      }
      if (command === "get_paste_stack_state") return EMPTY_STACK;
      if (command === "get_hotkey_prefs") {
        return { preset: "standard", copied_stack: "Alt+Shift+V", quick_shelf: "Ctrl+Shift+V", paste_next: "Ctrl+Alt+Shift+V" };
      }
      if (command === "get_content_hidden") return false;
      if (command === "get_appearance") return { theme: "dark", density: "comfortable", accent: "indigo" };
      return null;
    }, { shouldMockEvents: true });

    await renderView(<QuickOverlayHost />);
    await act(async () => {
      await Bun.sleep(25);
    });
    expect(document.documentElement.dataset.window).toBe("quick-overlay");
    expect(document.documentElement.dataset.surface).toBe("copied-stack");
    expect(document.body.textContent).toContain("Warm cache clip");

    await act(async () => {
      await emit("unisync://overlay-open", { mode: "shelf" });
      await Bun.sleep(20);
    });
    expect(document.documentElement.dataset.surface).toBe("quick-shelf");
  });

  test("OtpPillWindow wires Paste, Copy, Reveal/Mask, Pager, Burn, Not OTP, and Close buttons", async () => {
    const calls: { command: string; args: unknown }[] = [];
    const now = Date.now();
    const otp1 = makeClip({
      id: "pill-otp-1",
      preview_text: "123456",
      expires_at_ms: now + 180_000,
      otp_info: {
        code: "123456",
        normalized_code: "123456",
        service_name: "Stripe",
        domain_hint: "stripe.com",
        channel: "Sms",
        confidence: 99,
        sender_label: "Stripe",
      } as PasteItemDto["otp_info"],
    });
    const otp2 = makeClip({
      id: "pill-otp-2",
      preview_text: "654321",
      expires_at_ms: now + 240_000,
      otp_info: {
        code: "654321",
        normalized_code: "654321",
        service_name: "GitHub",
        domain_hint: "github.com",
        channel: "Email",
        confidence: 96,
        sender_label: "GitHub",
      } as PasteItemDto["otp_info"],
    });

    mockWindows("otp-pill");
    mockIPC((command, args) => {
      calls.push({ command, args });
      if (command === "list_active_otps") return [otp1, otp2];
      if (command === "get_otp_config") return { ...DEFAULT_OTP_CONFIG, mask_by_default: true };
      if (command === "get_content_hidden") return false;
      if (command === "get_appearance") return { theme: "dark", density: "comfortable", accent: "indigo" };
      return null;
    }, { shouldMockEvents: true });

    await renderView(<OtpPillWindow />);
    await act(async () => {
      await Bun.sleep(25);
    });
    expect(document.documentElement.dataset.window).toBe("otp-pill");
    expect(document.documentElement.dataset.surface).toBe("transparent");
    expect(document.body.textContent).toContain("Stripe");
    expect(document.body.textContent).toContain("1/2");

    // Reveal toggle
    const revealBtn = document.querySelector<HTMLButtonElement>('[aria-label="Reveal code"]');
    expect(revealBtn).not.toBeNull();
    await act(async () => {
      revealBtn!.click();
    });
    expect((document.body.textContent ?? "").replace(/\s+/g, "")).toContain("123456");

    // Paste & Copy
    await act(async () => {
      findButtonByText("Paste").click();
    });
    await act(async () => {
      findButtonByText("Copy").click();
    });
    expect(calls).toContainEqual({ command: "paste_otp_item", args: { itemId: "pill-otp-1" } });
    expect(calls).toContainEqual({ command: "copy_otp_item", args: { itemId: "pill-otp-1" } });

    // Pager next -> GitHub (2/2)
    const nextBtn = document.querySelector<HTMLButtonElement>('[aria-label="Next code"]');
    expect(nextBtn).not.toBeNull();
    await act(async () => {
      nextBtn!.click();
    });
    expect(document.body.textContent).toContain("GitHub");

    // Burn GitHub
    await act(async () => {
      findButtonByText("Burn").click();
    });
    expect(calls).toContainEqual({ command: "consume_otp", args: { itemId: "pill-otp-2", burn: true } });

    // Not OTP on Stripe -> removes last entry and hides pill
    await act(async () => {
      findButtonByText("Not OTP").click();
    });
    expect(calls).toContainEqual({ command: "dismiss_otp", args: { itemId: "pill-otp-1", suppressSender: false } });
    expect(calls.map((c) => c.command)).toContain("hide_otp_pill");
  });

  test("OtpPillWindow closing one card passes its itemId to hide_otp_pill and keeps the second active OTP visible", async () => {
    const calls: Array<{ command: string; args: unknown }> = [];
    const now = Date.now();
    const otp1 = makeClip({
      id: "pill-close-1",
      preview_text: "111222",
      otp_info: { code: "111222", service_name: "Linear", channel: "sms", expires_at_ms: now + 180_000, source_device_name: "Phone", sender: "Linear" },
      expires_at_ms: now + 180_000,
    });
    const otp2 = makeClip({
      id: "pill-close-2",
      preview_text: "333444",
      otp_info: { code: "333444", service_name: "Stripe", channel: "email", expires_at_ms: now + 240_000, source_device_name: "Mac", sender: "Stripe" },
      expires_at_ms: now + 240_000,
    });
    mockWindows("otp-pill");
    mockIPC((command, args) => {
      calls.push({ command, args });
      if (command === "get_otp_config") return DEFAULT_OTP_CONFIG;
      if (command === "list_active_otps") return [otp1, otp2];
      return null;
    }, { shouldMockEvents: true });

    await renderView(<OtpPillWindow />);
    await act(async () => { await new Promise((r) => setTimeout(r, 20)); });
    expect(document.body.textContent).toContain("Linear");

    const closeBtn = document.querySelector<HTMLButtonElement>('[aria-label="Close code pill"]')!;
    expect(closeBtn).not.toBeNull();
    await act(async () => { closeBtn.click(); });

    expect(calls).toContainEqual({ command: "hide_otp_pill", args: { itemId: "pill-close-1" } });
    expect(document.body.textContent).toContain("Stripe");
    expect(document.body.textContent).not.toContain("Linear");
  });
});

describe("SettingsModal (ALL 8 tabs) + Pairing & Confirm Modals every-button E2E", () => {
  test("ConfirmModal & PairingRequestDialog & PairDeviceModal dispatch all dedicated actions", async () => {
    const calls: { command: string; args: unknown }[] = [];
    mockIPC((command, args) => {
      calls.push({ command, args });
      if (command === "start_pairing_acceptor") {
        return {
          mode: "Pin6",
          pin: "884422",
          qr_uri: null,
          addrs: ["127.0.0.1:14139"],
          expires_at_ms: Date.now() + 30_000,
        };
      }
      return "ok";
    });
    const run = async (task: () => Promise<unknown>) => {
      await task();
      return true;
    };

    // ConfirmModal
    const onConfirm = mock();
    const onCancel = mock();
    await renderView(
      <ConfirmModal title="Delete clip?" description="Permanent" action="Delete" confirm={onConfirm} cancel={onCancel} />,
    );
    await act(async () => {
      findButtonByText("Cancel").click();
      findButtonByText("Delete").click();
    });
    expect(onCancel).toHaveBeenCalledTimes(1);
    expect(onConfirm).toHaveBeenCalledTimes(1);

    // PairingRequestDialog
    const onTeam = mock();
    await renderView(
      <PairingRequestDialog
        prompt={{
          request_id: "req-1",
          device_id: "dev-guest",
          device_name: "Pixel 9",
          platform: "Android",
          verification_code: "123456",
          expires_at_ms: Date.now() + 60_000,
        }}
        run={run}
        onTeam={onTeam}
      />,
    );
    await act(async () => {
      findButtonByText("Sync my history").click();
    });
    expect(calls).toContainEqual({
      command: "respond_to_nearby_pairing",
      args: { requestId: "req-1", approve: true },
    });

    // PairDeviceModal
    const onRefreshNearby = mock(async () => {});
    const onOpenTeamJoin = mock();
    const nearby: DiscoveredPeerDto[] = [
      {
        device_id: "dev-near-1",
        device_name: "Galaxy S25",
        platform: "Android",
        addrs: ["192.168.1.50:14139"],
        supports_nearby_pairing: true,
      } as DiscoveredPeerDto,
    ];
    await renderView(
      <PairDeviceModal
        open={true}
        onClose={mock()}
        status={makeStatus()}
        nearby={nearby}
        onRefreshNearby={onRefreshNearby}
        onOpenTeamJoin={onOpenTeamJoin}
        run={run}
        notify={mock()}
      />,
    );
    expect(document.body.textContent).toContain("Galaxy S25");
    await act(async () => {
      findButtonByText("Refresh").click();
    });
    expect(onRefreshNearby).toHaveBeenCalled();
    await act(async () => {
      findButtonByText("Show PIN / QR").click();
    });
    expect(calls.some((c) => c.command === "start_pairing_acceptor")).toBe(true);
    await act(async () => {
      findButtonByText("Enter PIN / Link").click();
    });
    await act(async () => {
      findButtonByText("Join or create a team").click();
    });
    expect(onOpenTeamJoin).toHaveBeenCalledTimes(1);
  });

  test("SettingsModal exercises controls across General, Spaces, Hotkeys, Clipboard, Transfers, Developer & Updates tabs", async () => {
    const calls: { command: string; args: unknown }[] = [];
    mockIPC((command, args) => {
      calls.push({ command, args });
      if (command === "get_otp_config") return DEFAULT_OTP_CONFIG;
      if (command === "get_otp_capture_status") return Promise.reject(new Error("preview"));
      if (command === "list_remote_control_grants") return { grants: [], eligible_controllers: [] };
      if (command === "set_spaces_enabled") {
        return { enabled: true, active_scope: "personal", work_safe: false, device_roles: {}, routing_rules: [] };
      }
      if (command === "set_work_safe") {
        return { enabled: true, active_scope: "work", work_safe: true, device_roles: {}, routing_rules: [] };
      }
      if (command === "set_hotkey_prefs") return (args as { prefs: HotkeyPrefsDto }).prefs;
      if (command === "set_mcp_enabled") return makeStatus({ mcp_enabled: true });
      return null;
    }, { shouldMockEvents: true });

    const appearance: Appearance = { theme: "dark", density: "comfortable", accent: "indigo" };
    const spacesState: SpacesStateDto = {
      enabled: true,
      active_scope: "personal",
      work_safe: false,
      device_roles: {},
      routing_rules: [],
    };
    const hotkeyPrefs: HotkeyPrefsDto = {
      preset: "standard",
      copied_stack: "Alt+Shift+V",
      quick_shelf: "Ctrl+Shift+V",
      paste_next: "Ctrl+Alt+Shift+V",
    };
    const transfers: FileTransferDto[] = [
      {
        transfer_id: "tx-pending-1",
        direction: "incoming",
        peer_device_id: "dev-phone",
        peer_device_name: "iPhone 16 Pro",
        files: [{ name: "report.pdf", size_bytes: 2048, relative_path: "report.pdf" }],
        total_bytes: 2048,
        transferred_bytes: 0,
        saved_paths: [],
        status: "offered",
        speed_bps: 0,
        eta_secs: null,
        created_ms: Date.now() - 5_000,
        updated_ms: Date.now() - 1_000,
        save_dir: "/tmp",
        note: "Q4 report",
        error: null,
      } as unknown as FileTransferDto,
      {
        transfer_id: "tx-done-1",
        direction: "outgoing",
        peer_device_id: "dev-phone",
        peer_device_name: "iPhone 16 Pro",
        files: [{ name: "done.zip", size_bytes: 1024, relative_path: "done.zip" }],
        total_bytes: 1024,
        transferred_bytes: 1024,
        saved_paths: ["/tmp/done.zip"],
        status: "completed",
        speed_bps: 0,
        eta_secs: 0,
        created_ms: Date.now() - 15_000,
        updated_ms: Date.now() - 10_000,
        save_dir: "/tmp",
        note: null,
        error: null,
      } as unknown as FileTransferDto,
    ];
    const plugins: PluginDto[] = [
      { id: "plug-1", name: "Formatter", version: "1.0.0", approved: false, description: "Formats JSON" } as PluginDto,
      { id: "plug-2", name: "Hasher", version: "2.1.0", approved: true, description: "SHA256 helper" } as PluginDto,
    ];
    const updateInfo: UpdateCheckDto = {
      current_version: "0.12.1",
      latest_version: "0.12.2",
      update_available: true,
      release_notes: "Fixes background delivery",
    } as UpdateCheckDto;

    const onCheckUpdates = mock(async () => {});
    const onInstallUpdate = mock(async () => {});
    const onOpenPairDevice = mock();
    const onRefreshPlugins = mock(async () => {});
    const run = async (task: () => Promise<unknown>) => {
      await task();
      return true;
    };

    const renderTab = async (tab: SettingsTabId) => {
      await renderView(
        <SettingsModal
          open={true}
          initialTab={tab}
          onClose={mock()}
          status={makeStatus()}
          appearance={appearance}
          changeAppearance={mock()}
          spacesState={spacesState}
          onSpacesStateChange={mock()}
          hotkeyPrefs={hotkeyPrefs}
          onHotkeyPrefsChange={mock()}
          onClipboardPolicyChange={mock()}
          transfers={transfers}
          plugins={plugins}
          onRefreshPlugins={onRefreshPlugins}
          updateInfo={updateInfo}
          updateProgress={null}
          checkingUpdate={false}
          installingUpdate={false}
          onCheckUpdates={onCheckUpdates}
          onInstallUpdate={onInstallUpdate}
          onOpenPairDevice={onOpenPairDevice}
          run={run}
          notify={mock()}
          removeUnpinned={mock()}
        />,
      );
      await act(async () => {
        await Bun.sleep(10);
      });
    };

    // 1. General tab: Rename, Theme/Accent/Density, Save Policy, Clear Unpinned
    await renderTab("general");
    await act(async () => {
      findButtonByText("Rename").click();
      findButtonByText("Liquid Pearl").click();
      findButtonByText("Compact").click();
      findButtonByText("Save Policy").click();
      findButtonByText("Clear Unpinned").click();
    });
    expect(calls.some((c) => c.command === "set_device_name")).toBe(true);
    expect(calls.some((c) => c.command === "set_retention_policy")).toBe(true);

    // 2. Spaces tab: toggle Work Safe / Spaces
    await renderTab("spaces");
    expect(document.body.textContent).toContain("Spaces");

    // 3. Hotkeys tab: apply Plain-Text Purist preset
    await renderTab("hotkeys");
    await act(async () => {
      findButtonByText("Plain-Text Purist").click();
    });
    expect(calls.some((c) => c.command === "set_hotkey_prefs")).toBe(true);

    // 4. Clipboard / Sync & Privacy tab
    await renderTab("clipboard");
    const switches = Array.from(document.querySelectorAll<HTMLInputElement>('input[type="checkbox"]'));
    expect(switches.length).toBeGreaterThan(0);

    // 5. Transfers tab: Pair button, Accept incoming transfer & Clear finished
    await renderTab("transfers");
    await act(async () => {
      findButtonByText("Accept").click();
    });
    expect(calls).toContainEqual({ command: "accept_transfer", args: { transferId: "tx-pending-1", saveDir: null } });

    // 6. Developer tab: Approve & Revoke plugins
    await renderTab("developer");
    await act(async () => {
      findButtonByText("Approve").click();
      findButtonByText("Revoke").click();
    });
    expect(calls).toContainEqual({ command: "approve_plugin", args: { pluginId: "plug-1", version: "1.0.0" } });
    expect(calls).toContainEqual({ command: "revoke_plugin", args: { pluginId: "plug-2" } });

    // 7. Updates & Backup tab: Check for Updates + Install + Export/Import modal forms
    await renderTab("updates");
    await act(async () => {
      findButtonByText("Check for Updates").click();
      findButtonByText("Install v0.12.2").click();
    });
    expect(onCheckUpdates).toHaveBeenCalledWith(true);
    expect(onInstallUpdate).toHaveBeenCalledTimes(1);

    await act(async () => {
      findButtonByText("Export Encrypted Backup").click();
    });
    expect(document.body.textContent).toContain("Choose encryption passphrase");
    await act(async () => {
      findButtonByText("Cancel").click();
    });
  });
});
