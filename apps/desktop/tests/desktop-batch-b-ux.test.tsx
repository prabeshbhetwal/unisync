import { afterEach, beforeEach, expect, mock, test } from "bun:test";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import App from "../src/App";
import { ClipRow } from "../src/ClipRow";
import { DEFAULT_OTP_CONFIG } from "../src/smart";
import { TeamDispatchStudio } from "../src/TeamDispatchStudio";
import type {
  PasteItemDto,
  PeerDto,
  SpacesStateDto,
  TeamCircleDto,
  TeamDispatchBatchReceiptDto,
  TeamDispatchPlanDto,
} from "../src/types";

const workClip: PasteItemDto = {
  id: "00000000-0000-4000-8000-000000000010",
  origin_device_id: "local",
  origin_device_name: "PraBookPro",
  primary_type: "Text",
  review_version: "1".repeat(64),
  preview_text: "Quarterly review notes",
  source_app_name: "Notes",
  created_ms: Date.now(),
  updated_ms: Date.now(),
  total_size_bytes: 22,
  blob_cached_locally: true,
  smart_lens: "notes",
  tags: [],
  file_entries: [],
  detected_entities: [],
  acked_peer_ids: [],
  mime_type: "text/plain",
  space_id: "work",
};

const secondWorkClip: PasteItemDto = {
  ...workClip,
  id: "00000000-0000-4000-8000-000000000011",
  preview_text: "Design handoff checklist",
};

const onlinePeer: PeerDto = {
  device_id: "peer-1",
  device_name: "Studio Mac",
  platform: "macOS",
  is_self: false,
  connected: true,
  transport: "Lan",
  last_seen_ms: Date.now(),
};

const offlinePeer: PeerDto = {
  device_id: "peer-2",
  device_name: "Pixel 9 Pro",
  platform: "Android",
  is_self: false,
  connected: false,
  transport: null,
  last_seen_ms: Date.now() - 60_000,
};

const circle: TeamCircleDto = {
  team_circle_id: "circle-1",
  status: "active",
  name: "Product",
  monogram: "PR",
  online_member_count: 1,
  epoch: 1,
  members: [
    { user_id: "me", display_name: "Me", initials: "ME", color_slot: 0, is_self: true, role: "host", devices: [{ device_id: "local", device_name: "PraBookPro", online: true, platform: "macOS" }] },
    {
      user_id: "alex",
      display_name: "Alex Rivera",
      initials: "AR",
      color_slot: 1,
      is_self: false,
      role: "member",
      devices: [{ device_id: "alex-pc", device_name: "Desk", online: true, platform: "Windows" }],
    },
    {
      user_id: "bo",
      display_name: "Bo Chen",
      initials: "BC",
      color_slot: 2,
      is_self: false,
      role: "member",
      devices: [{ device_id: "bo-mac", device_name: "Laptop", online: true, platform: "macOS" }],
    },
  ],
} as TeamCircleDto;

const appearance = { theme: "dark", density: "comfortable", accent: "indigo" };

let win: Window;
let root: Root;
let calls: Array<{ cmd: string; args: unknown }>;
let replies: Record<string, (args?: Record<string, unknown>) => unknown>;
const originals = new Map<string, PropertyDescriptor | undefined>();

function baseStatus(overrides: Record<string, unknown> = {}) {
  return {
    ...appearance,
    setup_completed: true,
    device_id: "local",
    device_name: "PraBookPro",
    platform: "macOS",
    quic_addr: "127.0.0.1:4242",
    circle_id: "0123456789abcdef0123456789abcdef",
    circle_epoch: 1,
    peers: [],
    remote_arrivals: true,
    capture_enabled: true,
    capture_now_available: true,
    excluded_apps: [],
    all_tags: [],
    clipboard_download_policy: { effective: { mode: "text_only", limit_bytes: 0 } },
    ...overrides,
  };
}

function baseSpaces(overrides: Partial<SpacesStateDto> = {}): SpacesStateDto {
  return {
    enabled: false,
    active_scope: "personal",
    work_safe: false,
    device_roles: {},
    routing_rules: [],
    auto_detect_app_space: false,
    require_biometric_personal_unlock: false,
    revision: 1,
    ...overrides,
  };
}

beforeEach(async () => {
  win = new Window({ url: "https://unisync.test/" });
  const globals = {
    window: win,
    document: win.document,
    localStorage: win.localStorage,
    HTMLElement: win.HTMLElement,
    HTMLInputElement: win.HTMLInputElement,
    HTMLTextAreaElement: win.HTMLTextAreaElement,
    CustomEvent: win.CustomEvent,
    isTauri: true,
    IS_REACT_ACT_ENVIRONMENT: true,
  };
  for (const [name, value] of Object.entries(globals)) {
    originals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true });
  }
  calls = [];
  replies = {
    get_status: () => baseStatus(),
    get_appearance: () => appearance,
    get_spaces_state: () => baseSpaces(),
    get_otp_config: () => DEFAULT_OTP_CONFIG,
    get_hotkey_prefs: () => ({
      preset: "standard",
      copied_stack: "Mod+Shift+V",
      quick_shelf: "Mod+Shift+H",
    }),
    get_content_hidden: () => false,
    get_paste_stack_state: () => ({ armed: false, mode: "fifo", items: [] }),
    get_shelf_tab_state: () => null,
    search_items_page: () => ({ items: [workClip], next_cursor: null, has_more: false, total_count: 1 }),
    search_items: () => [workClip],
    list_items: () => [workClip],
    list_team_circles: () => [],
    list_team_inbox: () => [],
    list_transfers: () => [],
    list_plugins: () => [],
    team_activity: () => ({ requests: [], waiting: [], offers: [] }),
    discover_nearby_team_peers: () => [],
    get_pairing_qr: () => ({ qr_svg: "<svg></svg>", pairing_code: "123456", expires_in_secs: 300 }),
    get_nearby_pairing_peers: () => [],
    capture_now: () => true,
    "plugin:window|is_visible": () => true,
  };
  mockWindows("main");
  mockIPC(
    async (cmd, args) => {
      calls.push({ cmd, args });
      if (cmd in replies) return replies[cmd](args as Record<string, unknown> | undefined);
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
  await act(async () => root.render(node));
  await act(async () => {
    await Bun.sleep(20);
  });
}

function findButton(label: string): HTMLButtonElement {
  const btn = [...document.querySelectorAll("button")].find(
    (b) => b.textContent?.trim() === label || b.getAttribute("aria-label") === label,
  );
  if (!btn) {
    throw new Error(`Button "${label}" not found in: ${document.body.textContent ?? ""}`);
  }
  return btn;
}

async function clickButton(label: string) {
  const btn = findButton(label);
  await act(async () => {
    btn.click();
  });
  await act(async () => {
    await Bun.sleep(10);
  });
}

test("[4] Work Safe explains Both click and disables Move to Personal and Share once in detail pane", async () => {
  replies.get_spaces_state = () => baseSpaces({ enabled: true, active_scope: "work", work_safe: true });
  await mount(<App />);

  const bothBtn = findButton("Both");
  expect(bothBtn.classList.contains("locked-tab")).toBe(true);
  expect(bothBtn.getAttribute("title")).toBe("Hidden while Work Safe is on");
  await clickButton("Both");
  expect(document.body.textContent).toContain("Personal clips are hidden");
  expect(document.body.textContent).toContain("Turn off Work Safe to see them");
  expect(bothBtn.getAttribute("aria-pressed")).toBe("false");

  const moveBtn = findButton("Move to Personal");
  const shareOnceBtn = findButton("Share once for 15 min");
  expect(moveBtn.disabled).toBe(true);
  expect(moveBtn.getAttribute("title")).toBe("Turn off Work Safe to move clips to Personal");
  expect(shareOnceBtn.disabled).toBe(true);
  expect(shareOnceBtn.getAttribute("title")).toBe("Turn off Work Safe to share clips to Personal");

  await act(async () => {
    moveBtn.click();
    shareOnceBtn.click();
  });
  expect(calls.some((c) => c.cmd === "set_clip_space" || c.cmd === "bridge_clip_once")).toBe(false);
});

test("[5] TeamDispatchStudio keeps Send enabled with ticked rows, labels tick workflow, and shows key hints", async () => {
  const plans: TeamDispatchPlanDto[] = [];
  replies.screen_items_shield = () => ({});
  replies.get_item = (args) => [workClip, secondWorkClip].find((i) => i.id === args?.itemId);
  replies.list_team_circles = () => [circle];
  replies.dispatch_team_batch = (args) => {
    const plan = args?.plan as TeamDispatchPlanDto;
    plans.push(plan);
    return {
      batch_id: "b1",
      team_circle_id: plan.team_circle_id,
      team_circle_name: circle.name,
      created_at_ms: 1,
      ttl_secs: plan.ttl_secs,
      device_receipts: plan.routes.map((route, i) => ({
        dispatch_id: `d-${i}`,
        recipient_user_id: route.recipient_user_id,
        recipient_user_name: "Alex Rivera",
        recipient_initials: "AR",
        recipient_device_id: route.recipient_device_ids[0],
        recipient_device_name: "Desk",
        recipient_platform: "Windows",
        item_count: route.item_ids.length,
        accepted_item_count: 0,
        total_bytes: 22,
        transferred_bytes: 0,
        state: "Offering",
        blake3_receipt: null,
        error: null,
        updated_at_ms: 1,
      })),
    } satisfies TeamDispatchBatchReceiptDto;
  };

  await mount(
    <TeamDispatchStudio
      open
      onClose={mock(() => {})}
      stagedItemIds={[workClip.id, secondWorkClip.id]}
      items={[workClip, secondWorkClip]}
      circles={[circle]}
      activeCircleId={circle.team_circle_id}
      workSafe={false}
    />,
  );

  expect(document.body.textContent).toContain("Tick items to assign · 1–9 for ticked, Shift+1–9 for remaining");
  const keyBadgesBefore = [...document.querySelectorAll(".person-card .kbd")].map((el) => el.textContent?.trim());
  expect(keyBadgesBefore).toEqual(["⇧1", "⇧2"]);

  // Assign items to Alex first, then tick the second row without unassigning.
  await clickButton("Select Alex");
  const rows = [...document.querySelectorAll<HTMLDivElement>(".pool-row")];
  const checkboxes = [...document.querySelectorAll<HTMLElement>('.pool-row [role="checkbox"]')];
  expect(checkboxes).toHaveLength(2);
  expect(checkboxes[1].getAttribute("aria-checked")).toBe("false");

  await act(async () => {
    rows[1].click();
  });

  expect(checkboxes[1].getAttribute("aria-checked")).toBe("true");
  expect(document.body.textContent).toContain("1 ticked to assign — pick a teammate or press 1–9");
  expect(document.body.textContent).toContain("1 ticked to assign · 2 of 2 ready to send");
  const keyBadgesTicked = [...document.querySelectorAll(".person-card .kbd")].map((el) => el.textContent?.trim());
  expect(keyBadgesTicked).toEqual(["1", "2"]);

  const sendBtn = findButton("Send to 1 device");
  expect(sendBtn.disabled).toBe(false);

  // Clear selection button clears ticked rows cleanly.
  await clickButton("Clear selection");
  expect(checkboxes[1].getAttribute("aria-checked")).toBe("false");
  expect(document.body.textContent).not.toContain("Clear selection");
});

test("[12] Main footer keeps Copied Stack and Quick Shelf buttons visible down to 760 px", async () => {
  await mount(<App />);

  const stackBtn = [...document.querySelectorAll("footer.bottom-bar button.foot-link")].find((b) =>
    b.textContent?.includes("Copied Stack"),
  );
  const shelfBtn = [...document.querySelectorAll("footer.bottom-bar button.foot-link")].find((b) =>
    b.textContent?.includes("Quick Shelf"),
  );
  expect(stackBtn).toBeTruthy();
  expect(shelfBtn).toBeTruthy();
  expect(stackBtn!.closest(".hide-md")).toBeNull();
  expect(shelfBtn!.closest(".hide-md")).toBeNull();
  expect(stackBtn!.querySelector(".kbd.hide-md")).not.toBeNull();
  expect(shelfBtn!.querySelector(".kbd.hide-md")).not.toBeNull();
});

test("[13] Closing PairDeviceModal returns to Settings only when opened from Settings", async () => {
  await mount(<App />);

  // Path 1: Settings -> Devices and transfers -> Pair a device -> Close returns to Settings.
  await clickButton("Settings");
  expect(document.querySelector('[role="dialog"][aria-label="UniSync Settings"]')).not.toBeNull();
  await clickButton("Devices and transfers");
  const settingsPairBtn = [...document.querySelectorAll('[role="dialog"][aria-label="UniSync Settings"] button')].find(
    (b) => b.textContent?.trim() === "Pair a device",
  );
  expect(settingsPairBtn).toBeTruthy();
  await act(async () => {
    settingsPairBtn!.click();
  });
  await act(async () => {
    await Bun.sleep(10);
  });
  expect(document.querySelector('[role="dialog"][aria-label="Sync my own devices"]')).not.toBeNull();
  expect(document.querySelector('[role="dialog"][aria-label="UniSync Settings"]')).toBeNull();

  await clickButton("Close pairing dialog");
  expect(document.querySelector('[role="dialog"][aria-label="Sync my own devices"]')).toBeNull();
  expect(document.querySelector('[role="dialog"][aria-label="UniSync Settings"]')).not.toBeNull();

  // Close Settings so we can test Path 2 from the main detail strip.
  await clickButton("Close settings");
  expect(document.querySelector('[role="dialog"][aria-label="UniSync Settings"]')).toBeNull();

  // Path 2: Detail pane "Pair a device" -> Close stays on main window (does not reopen Settings).
  await clickButton("Pair a device");
  expect(document.querySelector('[role="dialog"][aria-label="Sync my own devices"]')).not.toBeNull();
  await clickButton("Close pairing dialog");
  expect(document.querySelector('[role="dialog"][aria-label="Sync my own devices"]')).toBeNull();
  expect(document.querySelector('[role="dialog"][aria-label="UniSync Settings"]')).toBeNull();
});

test("[17] ClipRow exposes keyboard-reachable selection checkbox on the active row", async () => {
  const toggle = mock(() => {});
  const handlers = {
    open: mock(() => {}),
    copy: mock(() => {}),
    menu: mock(() => {}),
    toggle,
  };
  await mount(
    <div role="listbox">
      <ClipRow
        item={workClip}
        title="Quarterly review notes"
        detail="PraBookPro · Just now"
        active
        checked={false}
        selecting={false}
        menuTarget={false}
        work
        showSpace={false}
        sensitive={false}
        markKind={null}
        markGlyph=""
        markLabel=""
        position={1}
        total={2}
        handlers={handlers}
      />
      <ClipRow
        item={secondWorkClip}
        title="Design handoff checklist"
        detail="PraBookPro · 1m ago"
        active={false}
        checked={false}
        selecting={false}
        menuTarget={false}
        work
        showSpace={false}
        sensitive={false}
        markKind={null}
        markGlyph=""
        markLabel=""
        position={2}
        total={2}
        handlers={handlers}
      />
    </div>,
  );

  const checks = [...document.querySelectorAll<HTMLButtonElement>("button.row-chk")];
  expect(checks).toHaveLength(2);
  expect(checks[0].tabIndex).toBe(0);
  expect(checks[1].tabIndex).toBe(-1);

  await act(async () => {
    checks[0].click();
  });
  expect(toggle).toHaveBeenCalledTimes(1);
});

test("[18] Paused banner renders Save now beside Resume when available and calls capture_now", async () => {
  replies.get_status = () => baseStatus({ capture_enabled: false, capture_now_available: true });
  await mount(<App />);

  const notice = document.querySelector(".list-notice.amb");
  expect(notice?.textContent).toContain("Capture is paused");
  expect(notice?.textContent).toContain("Save now");
  expect(notice?.textContent).toContain("Resume");

  await clickButton("Save now");
  expect(calls.some((c) => c.cmd === "capture_now")).toBe(true);
  expect(document.body.textContent).toContain("Clipboard saved");

  // When capture_now_available is false, Save now is omitted while Resume stays.
  await act(async () => root.unmount());
  const { createRoot } = await import("react-dom/client");
  root = createRoot(document.body.appendChild(document.createElement("div")));
  replies.get_status = () => baseStatus({ capture_enabled: false, capture_now_available: false });
  await mount(<App />);
  const noticeUnavailable = document.querySelector(".list-notice.amb");
  expect(noticeUnavailable?.textContent).toContain("Resume");
  expect(noticeUnavailable?.textContent).not.toContain("Save now");
});

test("[22 + Send to] Detail pane separates Your devices and Teammates with visible labels and offline text", async () => {
  replies.get_status = () => baseStatus({ peers: [onlinePeer, offlinePeer] });
  replies.list_team_circles = () => [circle];
  await mount(<App />);

  const devicesGroup = document.querySelector('.quick-beam-strip [role="group"][aria-label="Your devices"]');
  const teammatesGroup = document.querySelector('.quick-beam-strip [role="group"][aria-label="Teammates"]');
  expect(devicesGroup).not.toBeNull();
  expect(teammatesGroup).not.toBeNull();

  expect(devicesGroup!.querySelector(".caps")?.textContent?.trim()).toBe("Your devices");
  expect(teammatesGroup!.querySelector(".caps")?.textContent?.trim()).toBe("Teammates");

  const devicePills = [...devicesGroup!.querySelectorAll("button.qb-pill")].map((b) => b.textContent?.trim());
  expect(devicePills).toEqual(["Studio Mac", "Pixel 9 Pro (offline)"]);
  const offlineDot = devicesGroup!.querySelector(".dot.off");
  expect(offlineDot?.getAttribute("aria-hidden")).toBe("true");

  const teammatePills = [...teammatesGroup!.querySelectorAll("button.qb-pill")].map((b) => b.textContent?.trim());
  expect(teammatePills).toEqual(["Alex", "Bo", "Send to team…"]);
});
