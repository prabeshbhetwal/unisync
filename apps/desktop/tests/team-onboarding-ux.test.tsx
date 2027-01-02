import { afterEach, beforeEach, expect, mock, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { OnboardingFlow } from "../src/Onboarding";
import { TeamCircleModal } from "../src/TeamPopover";
import type { StatusDto, TeamCircleDto } from "../src/types";

const baseStatus: StatusDto = {
  device_id: "self-dev",
  device_name: "PraBookPro",
  platform: "macos",
  circle_id: null,
  capture_enabled: true,
  auto_sync: true,
  setup_completed: false,
  native_clipboard: true,
  paste_permission_granted: true,
  autostart: false,
  hotkey: "Alt+Shift+V",
  hotkey_registered: true,
  max_sync_bytes: 50_000_000,
  download_dir: "/tmp",
  auto_accept_files: false,
  excluded_apps: [],
  peers: [],
  relay_url: null,
  relay_configured: false,
  retention_days: 7,
  retention_max_mb: 2048,
  storage_used_bytes: 0,
  capture_now_available: true,
  delete_local_only_default: false,
  capture_unknown_source: true,
  notify_incoming_clips: false,
  fetch_link_titles: false,
  privacy_veil: false,
} as unknown as StatusDto;

const makeCircle = (overrides: Partial<TeamCircleDto> = {}): TeamCircleDto => ({
  team_circle_id: "circle-1",
  name: "Design Sprint",
  monogram: "DS",
  status: "active",
  local_role: "host",
  ttl_mode: "persistent",
  join_policy: "code_and_nearby",
  room_code: "654321",
  qr_uri: "unisync://team/circle-1?token=abc",
  lan_only: true,
  expires_at_ms: null,
  members: [
    { user_id: "me", display_name: "Me", role: "host", is_self: true, devices: [] },
  ],
  ...overrides,
} as TeamCircleDto);

let win: Window;
let root: Root;
let calls: { command: string; args: unknown }[];
let mockedCircles: TeamCircleDto[];
let nextJoinCircle: TeamCircleDto;
const globals = new Map<string, PropertyDescriptor | undefined>();

beforeEach(async () => {
  win = new Window({ url: "https://unisync.test/" });
  for (const [name, value] of Object.entries({
    window: win,
    document: win.document,
    HTMLElement: win.HTMLElement,
    CustomEvent: win.CustomEvent,
    localStorage: win.localStorage,
    IS_REACT_ACT_ENVIRONMENT: true,
  })) {
    globals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true });
  }
  calls = [];
  mockedCircles = [];
  nextJoinCircle = makeCircle();
  mockWindows("main");
  mockIPC((command, args) => {
    calls.push({ command, args });
    if (command === "list_team_circles") return mockedCircles;
    if (command === "join_team_circle_code") return nextJoinCircle;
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

function findButton(label: string) {
  return Array.from(document.querySelectorAll("button")).find(
    b => b.textContent?.trim() === label || b.getAttribute("aria-label") === label,
  );
}

test("[PRO-239 #1] Onboarding advances to the device step on first join AND after Back + second team join", async () => {
  const baseProps = {
    status: baseStatus,
    nearby: [],
    onRefreshNearby: mock(async () => {}),
    onComplete: mock(async () => true),
    onOpenTeamJoin: mock(() => {}),
    onPaired: mock(() => {}),
    spacesEnabled: false,
  };

  const circle1 = makeCircle({ team_circle_id: "circle-1", name: "Design" });
  const circle2 = makeCircle({ team_circle_id: "circle-2", name: "Engineering" });
  const circle3 = makeCircle({ team_circle_id: "circle-3", name: "Ops" });

  await mount(<OnboardingFlow {...baseProps} teamReady={false} />);
  expect(document.body.textContent).toContain("Join someone else’s team");
  expect(findButton("Open Teams")).toBeUndefined();

  // First join: teamReady transitions false -> true and advances to step="device".
  mockedCircles = [circle1];
  await mount(<OnboardingFlow {...baseProps} teamReady={true} />);
  expect(document.body.textContent).toContain("This device");
  expect(findButton("Open Teams")).toBeDefined();

  // Navigate Back to Welcome — must not immediately jump back.
  await act(async () => findButton("Back")!.click());
  expect(document.body.textContent).toContain("Join someone else’s team");

  // Second join via TeamCircleModal code join while teamReady is already true: advances again!
  nextJoinCircle = circle2;
  await mount(
    <>
      <OnboardingFlow {...baseProps} teamReady={true} />
      <TeamCircleModal
        open={true}
        nearby={[]}
        onRefreshNearby={mock(async () => {})}
        initialTab="join"
        circles={[circle1]}
        activeCircleId={circle1.team_circle_id}
        onClose={mock()}
        onCircleCreatedOrJoined={mock()}
        notify={mock()}
      />
    </>,
  );
  const input = document.querySelector<HTMLInputElement>('[aria-label="Team invite code or link"]')!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")!.set!.call(input, "654321");
    input.dispatchEvent(new win.Event("input", { bubbles: true }) as unknown as Event);
  });
  await act(async () => findButton("Join")!.click());
  expect(findButton("Open Teams")).toBeDefined();

  // Navigate Back again, then simulate an async nearby-approval join via unisync://teams-changed.
  await act(async () => findButton("Back")!.click());
  expect(document.body.textContent).toContain("Join someone else’s team");
  mockedCircles = [circle1, circle2, circle3];
  await act(async () => {
    await emit("unisync://teams-changed");
  });
  expect(findButton("Open Teams")).toBeDefined();
});

test("[PRO-239 #6] Onboarding PIN pairing instructions point to the real Devices path", async () => {
  await mount(
    <OnboardingFlow
      status={baseStatus}
      nearby={[]}
      onRefreshNearby={mock(async () => {})}
      onComplete={mock(async () => true)}
      onOpenTeamJoin={mock(() => {})}
      onPaired={mock(() => {})}
      teamReady={false}
      spacesEnabled={false}
    />,
  );

  await act(async () => findButton("Set up my devices")!.click());
  await act(async () => findButton("Can't find it? Use a PIN")!.click());

  expect(document.body.textContent).toContain("Devices → Pair a device → Show PIN / QR");
  expect(document.body.textContent).not.toContain("open Settings, choose Devices");
});

test("[PRO-239 #2] Team Join tab refreshes nearby devices when reached via tabs and explains empty state", async () => {
  const onRefreshNearby = mock(async () => {});
  await mount(
    <TeamCircleModal
      open={true}
      nearby={[]}
      onRefreshNearby={onRefreshNearby}
      initialTab="create"
      circles={[]}
      activeCircleId={null}
      onClose={mock()}
      onCircleCreatedOrJoined={mock()}
      notify={mock()}
    />,
  );

  expect(onRefreshNearby).toHaveBeenCalledTimes(0);

  await act(async () => findButton("Join a team")!.click());
  expect(onRefreshNearby).toHaveBeenCalledTimes(1);

  const statusText = document.querySelector('[role="status"]')?.textContent ?? "";
  expect(statusText).toContain("No nearby devices found yet");
  expect(statusText).toContain("same network");
});

test("[PRO-239 #3] Invite tab offers Copy invite link for hosts/co-hosts and is hidden for members", async () => {
  const hostCircle = makeCircle({ local_role: "host", room_code: null });
  const notify = mock();
  await mount(
    <TeamCircleModal
      open={true}
      nearby={[]}
      onRefreshNearby={mock(async () => {})}
      initialTab="invite"
      circles={[hostCircle]}
      activeCircleId={hostCircle.team_circle_id}
      onClose={mock()}
      onCircleCreatedOrJoined={mock()}
      notify={notify}
    />,
  );

  const copyLinkBtn = findButton("Copy invite link");
  expect(copyLinkBtn).toBeDefined();
  await act(async () => copyLinkBtn!.click());
  expect(calls).toContainEqual({ command: "copy_value", args: { value: hostCircle.qr_uri, promoteItemId: null } });
  expect(notify).toHaveBeenCalledWith("Invite link copied");

  // Co-host also sees the Invite tab and can copy the invite link.
  const coHostCircle = makeCircle({
    team_circle_id: "circle-cohost",
    local_role: "co_host",
    qr_uri: "unisync://team/circle-cohost?token=xyz",
  });
  const coHostNotify = mock();
  await mount(
    <TeamCircleModal
      open={true}
      nearby={[]}
      onRefreshNearby={mock(async () => {})}
      initialTab="invite"
      circles={[coHostCircle]}
      activeCircleId={coHostCircle.team_circle_id}
      onClose={mock()}
      onCircleCreatedOrJoined={mock()}
      notify={coHostNotify}
    />,
  );
  expect(findButton("Invite")).toBeDefined();
  const coHostCopyLink = findButton("Copy invite link");
  expect(coHostCopyLink).toBeDefined();
  await act(async () => coHostCopyLink!.click());
  expect(calls).toContainEqual({
    command: "copy_value",
    args: { value: coHostCircle.qr_uri, promoteItemId: null },
  });
  expect(coHostNotify).toHaveBeenCalledWith("Invite link copied");

  // Regular member cannot see or land on the Invite tab.
  const memberCircle = makeCircle({ local_role: "member" });
  await mount(
    <TeamCircleModal
      open={true}
      nearby={[]}
      onRefreshNearby={mock(async () => {})}
      initialTab="invite"
      circles={[memberCircle]}
      activeCircleId={memberCircle.team_circle_id}
      onClose={mock()}
      onCircleCreatedOrJoined={mock()}
      notify={mock()}
    />,
  );

  expect(findButton("Invite")).toBeUndefined();
  expect(document.body.textContent).not.toContain("Copy invite link");
  expect(document.body.textContent).toContain("Join a team");
});
