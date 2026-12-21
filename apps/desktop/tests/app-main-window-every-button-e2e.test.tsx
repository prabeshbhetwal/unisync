import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import App from "../src/App";
import { ClipContextMenu } from "../src/ClipContextMenu";
import { ImageViewer } from "../src/ImageViewer";
import { DEFAULT_OTP_CONFIG } from "../src/smart";
import type {
  ContextMenuSection,
  ClipContextActionId,
} from "../src/clip-context-menu";
import type {
  DiscoveredPeerDto,
  FileTransferDto,
  HistoryPageDto,
  HotkeyPrefsDto,
  PasteItemDto,
  PeerDto,
  PluginDto,
  SpacesStateDto,
  StatusDto,
  TeamCircleDto,
} from "../src/types";

let win: Window;
let root: Root;
const globals = new Map<string, PropertyDescriptor | undefined>();

function setGlobal(key: string, value: unknown) {
  if (!globals.has(key)) globals.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
  Object.defineProperty(globalThis, key, { value, configurable: true, writable: true });
}

beforeEach(async () => {
  win = new Window({ url: "http://localhost:1420/" });
  setGlobal("window", win);
  setGlobal("document", win.document);
  setGlobal("navigator", win.navigator);
  setGlobal("HTMLElement", win.HTMLElement);
  setGlobal("HTMLInputElement", win.HTMLInputElement);
  setGlobal("HTMLTextAreaElement", win.HTMLTextAreaElement);
  setGlobal("HTMLImageElement", win.HTMLImageElement);
  setGlobal("Element", win.Element);
  setGlobal("Node", win.Node);
  setGlobal("Event", win.Event);
  setGlobal("InputEvent", win.InputEvent);
  setGlobal("KeyboardEvent", win.KeyboardEvent);
  setGlobal("MouseEvent", win.MouseEvent);
  setGlobal("PointerEvent", win.MouseEvent);
  setGlobal("CustomEvent", win.CustomEvent);
  setGlobal("DOMRect", win.DOMRect);
  setGlobal("localStorage", win.localStorage);
  setGlobal("getComputedStyle", win.getComputedStyle.bind(win));
  setGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    cb(Date.now());
    return 1;
  });
  setGlobal("cancelAnimationFrame", () => {});
  setGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  if (!win.HTMLElement.prototype.scrollIntoView) {
    win.HTMLElement.prototype.scrollIntoView = () => {};
  }
  const { createRoot } = await import("react-dom/client");
  const container = win.document.createElement("div");
  win.document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => {
    root.unmount();
  });
  clearMocks();
  await win.happyDOM.close();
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
  await act(async () => {
    await new Promise((r) => setTimeout(r, 20));
  });
}

function findButton(matcher: (btn: HTMLButtonElement) => boolean, description: string): HTMLButtonElement {
  const buttons = Array.from(document.querySelectorAll<HTMLButtonElement>("button"));
  const found = buttons.find(matcher);
  if (!found) {
    const labels = buttons.map(
      (b) => (b.textContent ?? "").replace(/\s+/g, " ").trim() || b.getAttribute("aria-label") || "(unnamed)",
    );
    throw new Error(`Button "${description}" not found. Available: ${labels.join(" | ")}`);
  }
  return found;
}

function buttonByText(text: string): HTMLButtonElement {
  return findButton(
    (b) => (b.textContent ?? "").replace(/\s+/g, " ").trim().includes(text),
    text,
  );
}

function buttonByAria(label: string): HTMLButtonElement {
  return findButton((b) => b.getAttribute("aria-label") === label, `aria-label="${label}"`);
}

async function clickButton(btn: HTMLButtonElement) {
  await act(async () => {
    btn.click();
  });
  await act(async () => {
    await new Promise((r) => setTimeout(r, 10));
  });
}

async function setInputValue(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
  await act(async () => {
    const proto = el.tagName === "TEXTAREA" ? win.HTMLTextAreaElement.prototype : win.HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(el, value);
    el.dispatchEvent(new win.Event("input", { bubbles: true }) as unknown as Event);
  });
}

const MAIN_WINDOW_WALKTHROUGH_TIMEOUT_MS = 25_000;

function makeClip(overrides: Partial<PasteItemDto>): PasteItemDto {
  const now = Date.now();
  return {
    id: overrides.id ?? "clip-1",
    primary_type: overrides.primary_type ?? "Text",
    preview_text: overrides.preview_text ?? "Default clip text",
    html_content: overrides.html_content ?? null,
    origin_device_id: overrides.origin_device_id ?? "dev-self",
    origin_device_name: overrides.origin_device_name ?? "PraBookPro",
    created_ms: overrides.created_ms ?? now - 20_000,
    updated_ms: overrides.updated_ms ?? now - 20_000,
    is_pinned: overrides.is_pinned ?? false,
    tags: overrides.tags ?? [],
    total_size_bytes: overrides.total_size_bytes ?? 42,
    source_app_name: overrides.source_app_name ?? "VS Code",
    source_app_id: overrides.source_app_id ?? "com.microsoft.VSCode",
    blob_cached_locally: overrides.blob_cached_locally ?? true,
    kept_offline: overrides.kept_offline ?? false,
    is_code_snippet: overrides.is_code_snippet ?? false,
    code_language: overrides.code_language ?? null,
    file_name: overrides.file_name ?? null,
    file_entries: overrides.file_entries ?? [],
    url_title: overrides.url_title ?? null,
    ocr_text: overrides.ocr_text ?? null,
    ocr_status: overrides.ocr_status ?? null,
    thumbnail_data_url: overrides.thumbnail_data_url ?? null,
    color_info: overrides.color_info ?? null,
    otp_info: overrides.otp_info ?? null,
    expires_at_ms: overrides.expires_at_ms ?? null,
    space_id: overrides.space_id ?? "personal",
    delivery_status: overrides.delivery_status ?? "synced",
    ...overrides,
  } as PasteItemDto;
}

function makeStatus(overrides: Partial<StatusDto> = {}): StatusDto {
  const peers: PeerDto[] = [
    {
      device_id: "dev-self",
      device_name: "PraBookPro",
      platform: "macos",
      is_self: true,
      connected: true,
      transport: "Lan",
      endpoints: ["192.168.1.10:4242"],
      last_seen_ms: Date.now(),
      latency_ms: 1,
      space_role: "dual",
    },
    {
      device_id: "dev-pc",
      device_name: "PrabeshPC",
      platform: "windows",
      is_self: false,
      connected: true,
      transport: "Lan",
      endpoints: ["192.168.1.20:4242"],
      last_seen_ms: Date.now(),
      latency_ms: 3,
      space_role: "dual",
    },
    {
      device_id: "dev-phone",
      device_name: "Galaxy S24",
      platform: "android",
      is_self: false,
      connected: false,
      transport: "OfflineRelay",
      endpoints: [],
      last_seen_ms: Date.now() - 300_000,
      latency_ms: null,
      space_role: "personal",
    },
  ];
  return {
    device_id: "dev-self",
    device_name: "PraBookPro",
    platform: "macos",
    circle_id: "circle-personal",
    quic_addr: "192.168.1.10:4242",
    peers,
    setup_completed: true,
    capture_enabled: true,
    automatic_clipboard_sync: true,
    remote_arrivals: true,
    autostart: true,
    local_only_delete: false,
    url_previews_enabled: true,
    native_clipboard: true,
    mcp_enabled: false,
    auto_check_updates: false,
    excluded_apps: [],
    hotkey: "Command+Shift+V",
    retention_days: 30,
    max_items: 500,
    relay_url: "https://relay.unisync.test",
    relay_connected: true,
    transfer_auto_accept: false,
    transfer_download_dir: "/Users/test/Downloads",
    clipboard_download_policy: {
      local: { mode: "size_limit", limit_bytes: 25 * 1024 * 1024 },
      shared: null,
      effective: { mode: "size_limit", limit_bytes: 25 * 1024 * 1024 },
      uses_shared: false,
    },
    nearby_pairing: null,
    ...overrides,
  } as StatusDto;
}

function makeTeamCircle(): TeamCircleDto {
  return {
    team_circle_id: "team-sprint",
    name: "Design Sprint",
    monogram: "DS",
    local_role: "host",
    ttl_mode: "persistent",
    expires_at_ms: null,
    join_policy: "code_and_nearby",
    lan_only: true,
    allow_mesh_vpn: true,
    allow_self_device_addition: true,
    stealth_mdns: false,
    auto_accept_policy: "ask_every_time",
    room_code: "654 321",
    qr_uri: "unisync://team/654321",
    epoch: 1,
    status: "active",
    members: [
      {
        user_id: "u-self",
        display_name: "Prabesh",
        initials: "PB",
        fingerprint_short: "a1b2",
        avatar_seed: "self",
        role: "host",
        color_slot: 0,
        is_self: true,
        devices: [
          {
            device_id: "dev-self",
            device_name: "PraBookPro",
            platform: "macos",
            online: true,
            latency_ms: 1,
            color_slot: 0,
            is_self: true,
          },
        ],
      },
      {
        user_id: "u-alex",
        display_name: "Alex Rivera",
        initials: "AR",
        fingerprint_short: "c3d4",
        avatar_seed: "alex",
        role: "member",
        color_slot: 1,
        is_self: false,
        devices: [
          {
            device_id: "dev-alex",
            device_name: "Alex Mac",
            platform: "macos",
            online: true,
            latency_ms: 4,
            color_slot: 1,
          },
        ],
      },
    ],
    pending_join_requests: [],
    online_member_count: 2,
    online_device_count: 2,
    created_at_ms: Date.now() - 60_000,
  };
}

function installAppIpcHarness(opts: {
  status?: StatusDto;
  items?: PasteItemDto[];
  spaces?: SpacesStateDto;
  nearby?: DiscoveredPeerDto[];
  plugins?: PluginDto[];
  transfers?: FileTransferDto[];
  circles?: TeamCircleDto[];
}) {
  const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
  let currentStatus = opts.status ?? makeStatus();
  let currentItems = [...(opts.items ?? [])];
  let currentSpaces: SpacesStateDto = opts.spaces ?? {
    enabled: true,
    active_scope: "both",
    work_safe: false,
    device_roles: { "dev-self": "dual", "dev-pc": "dual", "dev-phone": "personal" },
    routing_rules: [],
    auto_detect_app_space: true,
    require_biometric_personal_unlock: false,
  };
  const hotkeys: HotkeyPrefsDto = {
    preset: "standard",
    copied_stack: "Alt+Shift+V",
    quick_shelf: "Command+Shift+V",
    paste_next: "Control+Shift+V",
    main_window: null,
    bare_digits_fast_paste: false,
    experimental_auto_pop: false,
  };

  mockWindows("main");
  mockIPC(
    (cmd, rawArgs) => {
      const args = (rawArgs ?? {}) as Record<string, unknown>;
      calls.push({ cmd, args });
      switch (cmd) {
        case "get_status":
          return currentStatus;
        case "get_appearance":
          return { theme: "dark", accent: "indigo", density: "comfortable" };
        case "get_spaces_state":
          return currentSpaces;
        case "get_hotkey_prefs":
          return hotkeys;
        case "get_otp_config":
          return DEFAULT_OTP_CONFIG;
        case "get_otp_capture_status":
          return {
            notification_access_granted: true,
            imap_summary: null,
            active_otp_count: currentItems.filter((i) => i.otp_info).length,
          };
        case "team_activity":
          return { requests: [], waiting: [], offers: [] };
        case "list_team_circles":
          return opts.circles ?? [makeTeamCircle()];
        case "list_team_inbox":
          return [];
        case "list_transfers":
          return opts.transfers ?? [];
        case "list_plugins":
          return opts.plugins ?? [];
        case "get_discovered_peers":
          return opts.nearby ?? [];
        case "list_active_otps":
          return currentItems.filter((i) => i.otp_info);
        case "list_remote_control_grants":
          return { grants: [], eligible_controllers: [] };
        case "history_summary":
          return {
            total: currentItems.length,
            pinned: currentItems.filter((i) => i.is_pinned).length,
          };
        case "search_items_page": {
          const query = String(args.query ?? "").toLowerCase();
          const spaceId = args.spaceId as string | null | undefined;
          const filtered = currentItems.filter((it) => {
            if (spaceId && it.space_id !== spaceId) return false;
            if (query && !it.preview_text.toLowerCase().includes(query) && !(it.file_name ?? "").toLowerCase().includes(query)) {
              return false;
            }
            return true;
          });
          const page: HistoryPageDto = {
            items: filtered,
            next_cursor: null,
            has_more: false,
            total_matches: filtered.length,
          };
          return page;
        }
        case "search_items":
        case "list_items":
          return currentItems;
        case "complete_setup":
          currentStatus = { ...currentStatus, setup_completed: true };
          return currentStatus;
        case "pair_with_pin":
          return "Paired Mac Studio";
        case "set_work_safe":
          currentSpaces = { ...currentSpaces, work_safe: Boolean(args.enabled) };
          return currentSpaces;
        case "set_clip_space":
          currentItems = currentItems.map((it) =>
            it.id === args.itemId ? { ...it, space_id: args.spaceId as "personal" | "work" } : it,
          );
          return null;
        case "bridge_clip_once":
          return { expires_at_ms: Date.now() + 15 * 60_000 };
        case "set_pinned":
          currentItems = currentItems.map((it) =>
            it.id === args.itemId ? { ...it, is_pinned: Boolean(args.pinned) } : it,
          );
          return true;
        case "set_tags":
          currentItems = currentItems.map((it) =>
            it.id === args.itemId ? { ...it, tags: (args.tags as string[]) ?? [] } : it,
          );
          return true;
        case "edit_text":
          currentItems = currentItems.map((it) =>
            it.id === args.itemId ? { ...it, preview_text: String(args.newText ?? "") } : it,
          );
          return true;
        case "keep_clipboard_item_offline":
          currentItems = currentItems.map((it) =>
            it.id === args.itemId ? { ...it, kept_offline: true, blob_cached_locally: true } : it,
          );
          return currentItems.find((it) => it.id === args.itemId) ?? null;
        case "run_ocr":
          return "Extracted invoice #4482";
        case "run_plugin_on_item":
          return "Formatted cleanly";
        case "delete_item":
          currentItems = currentItems.filter((it) => it.id !== args.itemId);
          return null;
        case "restore_item":
          return null;
        case "load_paste_stack":
          return { armed: true, mode: "fifo", items: [], can_undo_last_pop: false, auto_pop_experimental: false };
        case "screen_items_shield":
          return {};
        case "get_image":
          return "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";
        default:
          return null;
      }
    },
    { shouldMockEvents: true },
  );

  return { calls };
}

describe("App Main Window — Onboarding Every-Button E2E", () => {
  test("Welcome -> Pair -> Manual PIN -> Back -> Start using UniSync dispatches dedicated IPCs", async () => {
    const { calls } = installAppIpcHarness({
      status: makeStatus({ setup_completed: false, peers: [makeStatus().peers[0]] }),
      nearby: [
        {
          device_id: "nearby-iphone",
          device_name: "iPhone 16 Pro",
          platform: "ios",
          addr: "192.168.1.44:4242",
          already_paired: false,
        } as DiscoveredPeerDto,
      ],
    });

    await renderView(<App />);

    // Welcome step controls
    expect(document.body.textContent).toContain("UniSync");
    await clickButton(buttonByText("Sync my devices"));

    // Pair step controls: Scan + Manual PIN + Submit PIN + Back + Open UniSync/Teams
    await clickButton(buttonByText("Scan"));
    expect(calls.some((c) => c.cmd === "get_discovered_peers")).toBe(true);

    await clickButton(buttonByText("Manual PIN"));
    const inputs = Array.from(document.querySelectorAll<HTMLInputElement>("input"));
    const addrInput = inputs.find((i) => (i.placeholder ?? "").includes("IP:port"));
    const pinInput = inputs.find((i) => i.maxLength === 6);
    expect(addrInput).toBeTruthy();
    expect(pinInput).toBeTruthy();
    await setInputValue(addrInput!, "192.168.1.55:4242");
    await setInputValue(pinInput!, "123456");

    const pairSubmit = document.querySelector<HTMLButtonElement>('button[type="submit"]')!;
    expect(pairSubmit.disabled).toBe(false);
    await clickButton(pairSubmit);
    expect(calls.some((c) => c.cmd === "pair_with_pin" && c.args.pin === "123456")).toBe(true);

    await clickButton(buttonByText("Back"));
    await clickButton(buttonByText("Open Teams"));
    expect(calls.some((c) => c.cmd === "complete_setup")).toBe(true);
  }, MAIN_WINDOW_WALKTHROUGH_TIMEOUT_MS);
});

describe("App Main Window — Every Clip Type, Top Bar, Devices Popover, Selection Dock & Bottom Bar", () => {
  test("Text clip actions: Copy, Edit, Space Move, Bridge Once, Tag add/remove, Pin, Proof modal, Quick Beam, Plugin, Delete", async () => {
    const textClip = makeClip({
      id: "clip-text-1",
      primary_type: "Text",
      preview_text: "Quarterly release checklist",
      tags: ["ops"],
      space_id: "personal",
    });
    const secondClip = makeClip({
      id: "clip-text-2",
      primary_type: "Text",
      preview_text: "Second stack item",
      space_id: "personal",
    });
    const plugin: PluginDto = {
      id: "plug-fmt",
      name: "Format Notes",
      description: "Formats release text",
      approved: true,
      needs_reapproval: false,
      supported_types: ["Text"],
      command: "fmt",
    } as unknown as PluginDto;

    const { calls } = installAppIpcHarness({
      items: [textClip, secondClip],
      plugins: [plugin],
      transfers: [
        {
          transfer_id: "tr-in-1",
          direction: "incoming",
          status: "offered",
          peer_device_id: "dev-pc",
          peer_device_name: "PrabeshPC",
          files: [{ name: "deck.pdf", size_bytes: 1024 }],
          file_names: ["deck.pdf"],
          saved_paths: [],
          save_dir: "/Users/test/Downloads",
          total_bytes: 1024,
          transferred_bytes: 0,
          created_ms: Date.now(),
        } as unknown as FileTransferDto,
      ],
    });

    await renderView(<App />);

    // Detail pane Copy
    await clickButton(buttonByText("Copy"));
    expect(calls.some((c) => c.cmd === "paste_item" || c.cmd === "copy_value")).toBe(true);

    // Edit -> Save Changes
    await clickButton(buttonByText("Edit"));
    const ta = document.querySelector<HTMLTextAreaElement>("textarea.inline-edit-textarea")!;
    expect(ta).toBeTruthy();
    await setInputValue(ta, "Quarterly release checklist v2");
    await clickButton(buttonByText("Save Changes"));
    expect(calls.some((c) => c.cmd === "edit_text" && c.args.newText === "Quarterly release checklist v2")).toBe(true);

    // Space Move + Bridge Once (15m)
    await clickButton(buttonByText("Move to Work"));
    expect(calls.some((c) => c.cmd === "set_clip_space" && c.args.spaceId === "work")).toBe(true);

    await clickButton(buttonByText("Bridge Once (15m)"));
    expect(calls.some((c) => c.cmd === "bridge_clip_once" && c.args.itemId === "clip-text-1")).toBe(true);

    // Tag remove & add
    await clickButton(buttonByText("ops ×"));
    expect(calls.some((c) => c.cmd === "set_tags" && Array.isArray(c.args.tags) && c.args.tags.length === 0)).toBe(true);

    const tagInput = document.querySelector<HTMLInputElement>('input[aria-label="Add tag"]')!;
    await setInputValue(tagInput, "urgent");
    await act(async () => {
      tagInput.form!.dispatchEvent(new win.Event("submit", { bubbles: true, cancelable: true }) as unknown as Event);
    });
    expect(calls.some((c) => c.cmd === "set_tags" && (c.args.tags as string[]).includes("urgent"))).toBe(true);

    // Approved Plugin run
    await clickButton(buttonByText("Format Notes"));
    expect(calls.some((c) => c.cmd === "run_plugin_on_item" && c.args.pluginId === "plug-fmt")).toBe(true);

    // Quick Beam peer pill
    await clickButton(buttonByText("PrabeshPC"));
    expect(calls.some((c) => c.cmd === "sync_clip_to_peer" && c.args.deviceId === "dev-pc")).toBe(true);

    // Pin toggle
    await clickButton(buttonByAria("Pin"));
    expect(calls.some((c) => c.cmd === "set_pinned" && c.args.itemId === "clip-text-1" && c.args.pinned === true)).toBe(true);

    // BLAKE3 Proof Modal open & close
    await clickButton(findButton((b) => (b.textContent ?? "").includes("b3:") && (b.textContent ?? "").includes("▸"), "BLAKE3 integrity button"));
    expect(document.querySelector('[aria-label="BLAKE3-256 Delivery Proof"]')).toBeTruthy();
    await clickButton(buttonByAria("Close proof modal"));
    expect(document.querySelector('[aria-label="BLAKE3-256 Delivery Proof"]')).toBeNull();

    // Devices popover: filter tabs + Beam + Close
    await clickButton(buttonByText("Devices"));
    expect(document.querySelector('[aria-label="Personal Circle Devices"]')).toBeTruthy();
    await clickButton(buttonByText("Online ("));
    await clickButton(buttonByText("Offline ("));
    await clickButton(buttonByText("All ("));
    await clickButton(buttonByText("Beam"));
    await clickButton(buttonByAria("Close devices"));

    // Privacy veil toggle hide & reveal
    await clickButton(buttonByText("Hide content"));
    const revealVeil = findButton(
      (b) => (b.textContent ?? "").includes("Show content") || (b.textContent ?? "").includes("Reveal"),
      "Reveal privacy veil",
    );
    await clickButton(revealVeil);

    // Top bar Work Safe toggle & Space scope switching (Work -> Both)
    await clickButton(buttonByText("Work Safe"));
    expect(calls.some((c) => c.cmd === "set_work_safe" && c.args.enabled === true)).toBe(true);
    await clickButton(buttonByText("Work Safe"));
    await clickButton(buttonByText("Both"));

    // Bottom bar Stack & Shelf overlays + incoming files pill
    await clickButton(buttonByText("Stack"));
    await clickButton(buttonByText("Shelf"));
    expect(calls.filter((c) => c.cmd === "open_quick_overlay").length).toBeGreaterThanOrEqual(2);
    await clickButton(buttonByText("1 incoming file"));
    expect(document.querySelector('[aria-label="Settings"]')).toBeTruthy();
    await clickButton(buttonByAria("Close settings"));

    // Multi-select Selection Dock: Select -> Clear -> Select All -> Load Stack
    const selectButtons = Array.from(document.querySelectorAll<HTMLButtonElement>('button[aria-label^="Select "]'));
    expect(selectButtons.length).toBeGreaterThanOrEqual(2);
    await clickButton(selectButtons[0]);
    expect(document.querySelector('[aria-label="Multi-select action dock"]')).toBeTruthy();
    await clickButton(buttonByText("Clear"));
    expect(document.querySelector('[aria-label="Multi-select action dock"]')).toBeNull();
    await clickButton(buttonByText("Select 2"));
    expect(document.querySelector('[aria-label="Multi-select action dock"]')).toBeTruthy();
    await clickButton(buttonByText("Load Stack"));
    expect(calls.some((c) => c.cmd === "load_paste_stack")).toBe(true);
    expect(document.querySelector('[aria-label="Multi-select action dock"]')).toBeNull();

    // Search + Clear Search
    const searchInput = document.querySelector<HTMLInputElement>('input[aria-label="Search clipboard history"]')!;
    await setInputValue(searchInput, "Quarterly");
    await clickButton(buttonByAria("Clear search"));
    expect(searchInput.value).toBe("");

    // Teams split scope switch & back to Clips
    await clickButton(buttonByAria("Teams"));
    await clickButton(buttonByText("Clips"));

    // Delete pinned clip -> ConfirmModal -> Undo restoration
    await clickButton(buttonByAria("Delete clip"));
    expect(document.body.textContent).toContain("Remove pinned clip?");
    await clickButton(buttonByText("Remove"));
    const removedRow = '[data-clip-id="clip-text-1"]';
    expect(document.querySelector(removedRow)).toBeNull();
    expect(document.body.textContent).toContain("Undo");
    await clickButton(buttonByText("Undo"));
    expect(document.querySelector(removedRow)).not.toBeNull();
    expect(calls.some((c) => c.cmd === "delete_item")).toBe(false);
  }, MAIN_WINDOW_WALKTHROUGH_TIMEOUT_MS);

  test("Specialized clip types: File, URL (UTM strip), Color swatches, JSON Pretty/Minify, JWT Decode, Image OCR Lens & OTP Hero", async () => {
    const jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJ1c2VyLTQifQ.signature123456";
    const items: PasteItemDto[] = [
      makeClip({
        id: "clip-file",
        primary_type: "File",
        file_name: "architecture.pdf",
        preview_text: "architecture.pdf",
        total_size_bytes: 204800,
        blob_cached_locally: false,
        kept_offline: false,
        file_entries: [{ relative_path: "architecture.pdf", size_bytes: 204800, is_dir: false }],
      }),
      makeClip({
        id: "clip-url",
        primary_type: "Url",
        preview_text: "https://unisync.dev/release?utm_source=twitter&utm_medium=social&ref=1",
        url_title: "UniSync Release Notes",
      }),
      makeClip({
        id: "clip-color",
        primary_type: "Color",
        preview_text: "#3F4CD3",
        color_info: { hex: "#3F4CD3", r: 63, g: 76, b: 211, a: 255 },
      }),
      makeClip({
        id: "clip-json",
        primary_type: "Text",
        is_code_snippet: true,
        code_language: "json",
        preview_text: '{"status":"ok","count":42}',
      }),
      makeClip({
        id: "clip-jwt",
        primary_type: "Text",
        is_code_snippet: true,
        preview_text: jwt,
      }),
      makeClip({
        id: "clip-img",
        primary_type: "Image",
        file_name: "receipt.png",
        preview_text: "receipt.png",
        thumbnail_data_url:
          "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=",
      }),
      makeClip({
        id: "clip-otp",
        primary_type: "Text",
        preview_text: "849201",
        otp_info: {
          code: "849201",
          service_name: "GitHub",
          channel: "sms",
          expires_at_ms: Date.now() + 180_000,
          source_device_name: "Galaxy S24",
          sender: "GitHub",
        },
        expires_at_ms: Date.now() + 180_000,
      }),
    ];

    const { calls } = installAppIpcHarness({ items });
    await renderView(<App />);

    // Helper to select a clip row by its data-clip-id
    const selectRow = async (clipId: string) => {
      const row = document.querySelector<HTMLElement>(`[data-clip-id="${clipId}"]`)!;
      expect(row).toBeTruthy();
      await act(async () => {
        row.click();
      });
      await act(async () => {
        await new Promise((r) => setTimeout(r, 15));
      });
    };

    // 1. File clip
    await selectRow("clip-file");
    await clickButton(buttonByText("Open"));
    await clickButton(buttonByText("Download"));
    await clickButton(buttonByText("Keep Offline"));
    expect(calls.some((c) => c.cmd === "file_item_action" && c.args.action === "open")).toBe(true);
    expect(calls.some((c) => c.cmd === "file_item_action" && c.args.action === "download")).toBe(true);
    expect(calls.some((c) => c.cmd === "keep_clipboard_item_offline" && c.args.itemId === "clip-file")).toBe(true);

    // 2. URL clip
    await selectRow("clip-url");
    await clickButton(buttonByText("Copy Clean URL"));
    expect(
      calls.some(
        (c) =>
          c.cmd === "copy_value" &&
          String(c.args.value).startsWith("https://unisync.dev/release") &&
          !String(c.args.value).includes("utm_source"),
      ),
    ).toBe(true);
    await clickButton(buttonByText("Open"));
    expect(calls.some((c) => c.cmd === "open_link" && c.args.itemId === "clip-url")).toBe(true);

    // 3. Color clip
    await selectRow("clip-color");
    await clickButton(buttonByText("#3F4CD3"));
    expect(calls.some((c) => c.cmd === "copy_value" && c.args.value === "#3F4CD3")).toBe(true);

    // 4. JSON clip
    await selectRow("clip-json");
    await clickButton(buttonByText("Minify"));
    expect(document.body.textContent).toContain('{"status":"ok","count":42}');
    await clickButton(buttonByText("Pretty"));

    // 5. JWT clip
    await selectRow("clip-jwt");
    await clickButton(buttonByText("Decode JWT"));
    expect(document.body.textContent).toContain('"sub": "user-4"');
    await clickButton(buttonByText("Raw Token"));

    // 6. Image clip -> OCR Lens -> Copy OCR -> Close Lens
    await selectRow("clip-img");
    await clickButton(buttonByText("OCR Lens"));
    expect(calls.some((c) => c.cmd === "run_ocr" && c.args.itemId === "clip-img")).toBe(true);
    await clickButton(buttonByText("Copy OCR"));
    expect(calls.some((c) => c.cmd === "copy_value" && c.args.value === "Extracted invoice #4482")).toBe(true);
    await clickButton(buttonByText("Close Lens"));

    // 7. OTP Split-Flap Hero: Reveal/Mask, Auto-Paste & Fill, Copy Only, Burn Everywhere, Not OTP
    await selectRow("clip-otp");
    const revealBtn = findButton(
      (b) => b.getAttribute("aria-label") === "Reveal code" || b.getAttribute("aria-label") === "Mask code",
      "Reveal/Mask code",
    );
    await clickButton(revealBtn);
    await clickButton(buttonByText("Auto-Paste & Fill"));
    await clickButton(buttonByText("Copy Only"));
    await clickButton(buttonByText("Burn Everywhere"));
    await clickButton(buttonByText("Not OTP"));
    expect(calls.some((c) => c.cmd === "paste_otp_item" && c.args.itemId === "clip-otp")).toBe(true);
    expect(calls.some((c) => c.cmd === "copy_otp_item" && c.args.itemId === "clip-otp")).toBe(true);
    expect(calls.some((c) => c.cmd === "consume_otp" && c.args.itemId === "clip-otp")).toBe(true);
    expect(calls.some((c) => c.cmd === "dismiss_otp" && c.args.itemId === "clip-otp")).toBe(true);
  }, MAIN_WINDOW_WALKTHROUGH_TIMEOUT_MS);
});

describe("ClipContextMenu & ImageViewer — Live DOM Button & Keyboard E2E", () => {
  test("ClipContextMenu activates clicked items, ignores disabled entries, handles Escape and privacyVeil", async () => {
    const onSelect = mock();
    const onClose = mock();
    const sections: ContextMenuSection<ClipContextActionId>[] = [
      {
        id: "primary",
        label: "Primary",
        entries: [
          { id: "copy", label: "Copy Clip", icon: "copy", shortcut: "↵" },
          { id: "edit", label: "Edit Clip", icon: "edit", disabled: true },
          { id: "pin", label: "Pin Clip", icon: "pin" },
        ],
      },
    ];

    await renderView(
      <ClipContextMenu
        open
        anchor={{ kind: "point", x: 100, y: 120 }}
        sections={sections}
        header={{ title: "Test clip", subtitle: "VS Code" }}
        onSelect={onSelect}
        onClose={onClose}
      />,
    );

    // Disabled item must not trigger onSelect
    await clickButton(buttonByText("Edit Clip"));
    expect(onSelect).not.toHaveBeenCalled();

    // Enabled item triggers onSelect + onClose("select")
    await clickButton(buttonByText("Copy Clip"));
    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledWith("select");

    // Escape key closes menu
    await act(async () => {
      window.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Escape", bubbles: true }) as unknown as Event);
    });
    expect(onClose).toHaveBeenCalledWith("escape");

    // Privacy veil immediately closes menu
    await renderView(
      <ClipContextMenu
        open
        privacyVeil
        anchor={{ kind: "point", x: 100, y: 120 }}
        sections={sections}
        onSelect={onSelect}
        onClose={onClose}
      />,
    );
    expect(onClose).toHaveBeenCalledWith("privacy-veil");
  });

  test("ImageViewer toolbar buttons control zoom, tools, keyboard region, OCR drawer, and close", async () => {
    const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
    mockWindows("main");
    mockIPC(
      (cmd, rawArgs) => {
        const args = (rawArgs ?? {}) as Record<string, unknown>;
        calls.push({ cmd, args });
        if (cmd === "run_ocr") return "Receipt Total $42.00";
        return null;
      },
      { shouldMockEvents: true },
    );

    const onClose = mock();
    const onNotify = mock();

    await renderView(
      <ImageViewer
        image="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII="
        itemId="img-viewer-1"
        title="Invoice.png"
        onClose={onClose}
        onNotify={onNotify}
      />,
    );

    // Simulate stage measurement & image load
    const stage = document.querySelector<HTMLElement>(".img-viewer-stage")!;
    Object.defineProperty(stage, "getBoundingClientRect", {
      value: () => ({ left: 0, top: 0, width: 800, height: 600, right: 800, bottom: 600 }),
    });
    await act(async () => {
      window.dispatchEvent(new win.Event("resize") as unknown as Event);
    });

    const img = document.querySelector<HTMLImageElement>("img.img-viewer-image")!;
    Object.defineProperty(img, "naturalWidth", { value: 1600, configurable: true });
    Object.defineProperty(img, "naturalHeight", { value: 1200, configurable: true });
    await act(async () => {
      img.dispatchEvent(new win.Event("load") as unknown as Event);
    });

    // Zoom & View buttons
    await clickButton(buttonByAria("Zoom in"));
    await clickButton(buttonByAria("Zoom out"));
    await clickButton(buttonByText("100%"));
    await clickButton(buttonByText("Fit"));

    // Select tool -> New Region -> Clear
    await clickButton(buttonByText("Select"));
    await clickButton(buttonByText("New Region"));
    expect(document.body.textContent).toContain("Copy Crop");
    await clickButton(buttonByText("Clear"));

    // Full-image OCR -> Copy Text -> Collapse -> Dismiss
    await clickButton(buttonByText("Copy Text (OCR)"));
    expect(calls.some((c) => c.cmd === "run_ocr" && c.args.itemId === "img-viewer-1")).toBe(true);
    expect(document.body.textContent).toContain("Receipt Total $42.00");
    await clickButton(buttonByAria("Collapse extracted text"));
    await clickButton(buttonByAria("Expand extracted text"));
    await clickButton(buttonByAria("Dismiss extracted text"));

    // Close viewer
    await clickButton(buttonByAria("Close image viewer"));
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
