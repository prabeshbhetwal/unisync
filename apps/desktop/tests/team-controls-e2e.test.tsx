import { DISMISS_UNDO_MS } from "../src/team-inbox";
import { afterEach, beforeEach, expect, mock, test } from "bun:test";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { TeamCircleModal, TeamsArea } from "../src/TeamPopover";
import { IncomingShare, TeamRequestDialog } from "../src/TeamRequests";
import { OtpSettingsSection } from "../src/OtpSettingsSection";
import { TeamInbox } from "../src/TeamInbox";
import { DEFAULT_OTP_CONFIG } from "../src/smart";
import type { TeamArrivalOfferDto, TeamCircleDto, TeamNearbyJoinRequestDto, TeamInboxBundleDto, OtpCaptureStatusDto } from "../src/types";

const circle = {
  team_circle_id: "circle", name: "Design", monogram: "DE", status: "active", local_role: "host",
  ttl_mode: "persistent", join_policy: "code_and_nearby", room_code: "123456", qr_uri: null,
  lan_only: true, expires_at_ms: null,
  members: [
    { user_id: "me", display_name: "Me", role: "host", is_self: true, devices: [] },
    { user_id: "alex", display_name: "Alex", role: "member", is_self: false, devices: [
      { device_id: "phone", device_name: "Phone", platform: "Android", online: true },
      { device_id: "pc", device_name: "PC", platform: "Windows", online: true },
    ] },
  ],
} as TeamCircleDto;
const offer = { dispatch_id: "offer", team_circle_id: "circle", team_circle_name: "Design",
  sender_display_name: "Alex", sender_device_name: "Phone", has_sensitive_items: true, items: [{}],
} as TeamArrivalOfferDto;
let win: Window;
let root: Root;
let calls: { command: string; args: unknown }[];
let rejected: string | null;
let captureStatus: unknown;
const globals = new Map<string, PropertyDescriptor | undefined>();

beforeEach(async () => {
  win = new Window({ url: "https://unisync.test/" });
  for (const [name, value] of Object.entries({ window: win, document: win.document, HTMLElement: win.HTMLElement,
    localStorage: win.localStorage, IS_REACT_ACT_ENVIRONMENT: true })) {
    globals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true });
  }
  calls = []; rejected = null; captureStatus = undefined;
  mockWindows("main");
  mockIPC((command, args) => {
    calls.push({ command, args });
    if (command === rejected) throw new Error("offline");
    if (command === "create_team_circle" || command === "join_team_circle_code") return circle;
    if (command === "respond_team_nearby_join") return "circle";
    if (command === "promote_team_item") return "saved-clip";
    if (command === "get_item") return { id: "saved-clip", preview_text: "the whole message" };
    if (command === "validate_otp_regex") {
      if ((args as { pattern: string }).pattern === "[") throw new Error("invalid pattern");
      return null;
    }
    if (command === "set_otp_config") return (args as { config: unknown }).config;
    if (command === "get_otp_config") return DEFAULT_OTP_CONFIG;
    if (command === "get_otp_capture_status") {
      if (!captureStatus) throw new Error("unavailable");
      return captureStatus;
    }
    if (command === "test_imap_otp") return { mailbox: "INBOX", unseen_count: 2, supports_idle: true };
    if (command === "configure_imap_otp") return (captureStatus as { imap_summary: unknown }).imap_summary;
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
async function mount(view: ReactNode) { await act(async () => root.render(view)); }
function button(label: string) {
  const found = Array.from(document.querySelectorAll("button")).find(b => b.textContent?.trim() === label || b.getAttribute("aria-label") === label);
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}
async function click(label: string) { await act(async () => button(label).click()); }
async function change(field: HTMLInputElement | HTMLSelectElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value")!.set!.call(field, value);
    field.dispatchEvent(new win.Event(field.tagName === "SELECT" ? "change" : "input", { bubbles: true }) as unknown as Event);
  });
}
const modalProps = () => ({ open: true, nearby: [], onRefreshNearby: mock(async () => {}),
  initialTab: "create" as const, circles: [circle], activeCircleId: "circle", onClose: mock(),
  onCircleCreatedOrJoined: mock(), notify: mock() });

for (const [ttlLabel, ttlMode] of [["4 hours", "ephemeral_4h"], ["12 hours", "today"], ["Until closed", "persistent"]] as const) {
  for (const [policyLabel, joinPolicy] of [["Invite or nearby", "code_and_nearby"], ["Invite only", "code_or_qr_only"], ["Nobody", "locked"]] as const) {
    test(`create circle sends ${ttlMode} and ${joinPolicy} with network switches`, async () => {
      const props = modalProps();
      await mount(<TeamCircleModal {...props} />);
      await change(document.querySelector<HTMLInputElement>('input[placeholder="e.g. Design Sprint"]')!, "  Design  ");
      await click(ttlLabel);
      await act(async () => document.querySelector<HTMLElement>("details summary")!.click());
      await click(policyLabel);
      const toggle = (text: string) => [...document.querySelectorAll("label")].find(label => label.textContent?.includes(text))!.querySelector<HTMLInputElement>('input[role="switch"]')!;
      await act(async () => { toggle("Allow a private network").click(); toggle("Hide this team nearby").click(); });
      await click("Create team");
      expect(calls).toContainEqual({ command: "create_team_circle", args: {
        name: "Design", monogram: null, ttlMode, joinPolicy, lanOnly: false, allowMeshVpn: true, stealthMdns: true,
      } });
      expect(props.onCircleCreatedOrJoined).toHaveBeenCalledWith(circle);
      expect(document.body.textContent).toContain("Invite code");
    });
  }
}

test("join by code or URI submits trimmed input and only closes after success", async () => {
  const props = modalProps();
  await mount(<TeamCircleModal {...props} initialTab="join" />);
  await change(document.querySelector<HTMLInputElement>('[aria-label="Team invite code or link"]')!, "  unisync://team/example  ");
  rejected = "join_team_circle_code";
  await click("Join");
  expect(document.querySelector('[role="alert"]')?.textContent).toContain("Couldn’t join");
  expect(props.onClose).not.toHaveBeenCalled();
  rejected = null;
  await click("Join");
  expect(calls).toContainEqual({ command: "join_team_circle_code", args: { codeOrQr: "unisync://team/example" } });
  expect(props.onCircleCreatedOrJoined).toHaveBeenCalledWith(circle);
  expect(props.onClose).toHaveBeenCalledWith(true);
});

test("nearby join requests target the selected device and scan again refreshes discovery", async () => {
  const props = modalProps();
  const nearby = [{ device_id: "nearby-phone", device_name: "Phone", platform: "Android" }] as Parameters<typeof TeamCircleModal>[0]["nearby"];
  await mount(<TeamCircleModal {...props} initialTab="join" nearby={nearby} />);
  expect(props.onRefreshNearby).toHaveBeenCalledTimes(1);
  await click("Look again");
  expect(props.onRefreshNearby).toHaveBeenCalledTimes(2);
  await click("Ask to join");
  expect(calls).toContainEqual({ command: "ask_to_join_team", args: { deviceId: "nearby-phone" } });
  expect(props.onClose).toHaveBeenCalledWith(true);
});

test("a failed circle creation preserves the entered name and permits retry", async () => {
  const props = modalProps();
  await mount(<TeamCircleModal {...props} />);
  const input = document.querySelector<HTMLInputElement>('input[placeholder="e.g. Design Sprint"]')!;
  await change(input, "Design");
  rejected = "create_team_circle";
  await click("Create team");
  expect(document.querySelector('[role="alert"]')?.textContent).toContain("Couldn’t create");
  expect(input.value).toBe("Design");
  expect(props.onCircleCreatedOrJoined).not.toHaveBeenCalled();
  rejected = null;
  await click("Create team");
  expect(props.onCircleCreatedOrJoined).toHaveBeenCalledWith(circle);
});

test("invite code copy invokes the clipboard bridge with the room code", async () => {
  const props = modalProps();
  await mount(<TeamCircleModal {...props} initialTab="invite" />);
  await click("Copy code");
  expect(calls).toContainEqual({ command: "copy_value", args: { value: "123456", promoteItemId: null } });
  expect(button("Copied")).toBeDefined();
});

test("host confirms device removal and circle closing with distinct payloads", async () => {
  const refresh = mock(async () => {});
  await mount(<TeamsArea circles={[circle]} activeCircleId="circle" offers={[]} onSelectCircle={mock()} onOpenCircleModal={mock()}
    onSend={mock()} onRefresh={refresh} notify={mock()}><div>Inbox</div></TeamsArea>);
  await click("People (2)");
  await click("Remove device");
  expect(calls).not.toContainEqual(expect.objectContaining({ command: "revoke_team_member" }));
  await click("Confirm removal");
  expect(calls).toContainEqual({ command: "revoke_team_member", args: { teamCircleId: "circle", userId: "alex", deviceId: "phone" } });
  await click("Close this team"); await click("Close for everyone");
  expect(calls).toContainEqual({ command: "leave_team_circle", args: { teamCircleId: "circle", dissolve: true } });
  expect(refresh).toHaveBeenCalledTimes(2);
});

test("request approval chooses an eligible circle and decline never approves", async () => {
  const request = { request_id: "request", team_circle_id: "0".repeat(32), display_name: "Alex", device_name: "Phone", verification_code: "123456" } as TeamNearbyJoinRequestDto;
  const decision = mock();
  await mount(<TeamRequestDialog request={request} circles={[circle]} onDecision={decision} onFailure={mock()} />);
  expect(button("Add to team").disabled).toBe(true);
  await change(document.querySelector<HTMLSelectElement>('[aria-label="Choose a team"]')!, "circle");
  await click("Add to team");
  expect(calls).toContainEqual({ command: "respond_team_nearby_join", args: { requestId: "request", approve: true, verificationCode: "123456", teamCircleId: "circle" } });
  expect(decision).toHaveBeenCalledWith("circle");
  await click("Decline");
  expect(calls).toContainEqual({ command: "respond_team_nearby_join", args: { requestId: "request", approve: false, verificationCode: "123456", teamCircleId: null } });
});

test("sensitive incoming share requires confirmation and native failures remain visible", async () => {
  const refresh = mock(async () => {});
  await mount(<IncomingShare offer={offer} refresh={refresh} />);
  await click("Accept");
  expect(calls).not.toContainEqual(expect.objectContaining({ command: "respond_team_offer" }));
  rejected = "respond_team_offer";
  await click("Accept anyway");
  expect(document.querySelector('[role="alert"]')).not.toBeNull();
  expect(refresh).not.toHaveBeenCalled();
  rejected = null;
  await click("Accept anyway");
  expect(calls).toContainEqual({ command: "respond_team_offer", args: { dispatchId: "offer", action: "accept_all", acceptedItemIds: null, autoAcceptSender: false } });
  await click("Decline");
  expect(calls).toContainEqual({ command: "respond_team_offer", args: { dispatchId: "offer", action: "decline", acceptedItemIds: null, autoAcceptSender: false } });
  expect(refresh).toHaveBeenCalledTimes(2);
});

test("OTP settings switches, expiry and suppression removal send the updated configuration", async () => {
  const config = { ...DEFAULT_OTP_CONFIG, enabled: true, suppressed_senders: ["sender"], suppressed_apps: ["app"] };
  await mount(<OtpSettingsSection initialConfig={config} run={async task => { await task(); return true; }} notify={mock()} />);
  for (const [label, field] of [
    ["Auto-copy incoming codes", "auto_copy_incoming"],
    ["Clear the clipboard when a code expires", "auto_clear_clipboard_on_expiry"],
    ["Delete codes after pasting", "burn_after_paste"],
    ["Hide codes until you show them", "mask_by_default"],
  ] as const) {
    const input = document.querySelector<HTMLInputElement>(`[aria-label="${label}"]`)!;
    const next = !input.checked;
    await act(async () => input.click());
    const save = calls.filter(c => c.command === "set_otp_config").at(-1)!;
    expect((save.args as { config: Record<string, unknown> }).config[field]).toBe(next);
  }
  await click("10m");
  expect((calls.filter(c => c.command === "set_otp_config").at(-1)!.args as { config: { default_ttl_secs: number } }).config.default_ttl_secs).toBe(600);
  await click("Stop ignoring sender"); await click("Stop ignoring the app app");
  const saved = (calls.filter(c => c.command === "set_otp_config").at(-1)!.args as { config: typeof config }).config;
  expect(saved.suppressed_senders).toEqual([]); expect(saved.suppressed_apps).toEqual([]);
  await act(async () => document.querySelector<HTMLInputElement>('[aria-label="Find verification codes"]')!.click());
  expect(document.querySelector<HTMLInputElement>('[aria-label="Hide codes until you show them"]')!.disabled).toBe(true);
});

test("OTP rules accept the advertised Rust case-insensitive syntax, reject malformed patterns and support removal", async () => {
  await mount(<OtpSettingsSection initialConfig={{ ...DEFAULT_OTP_CONFIG, enabled: true, custom_rules: [] }}
    run={async task => { await task(); return true; }} notify={mock()} />);
  await change(document.querySelector<HTMLInputElement>('input[placeholder="e.g. Regional Bank"]')!, "Bank");
  const pattern = document.querySelector<HTMLInputElement>('[aria-label="Rule pattern"]')!;
  await change(pattern, "["); await click("Add rule");
  expect(document.querySelector('[role="alert"]')?.textContent).toContain("This pattern doesn't work");
  expect(calls.filter(c => c.command === "set_otp_config")).toHaveLength(0);
  await change(pattern, "(?i)netcode[:\\s]+(\\d{6})"); await click("Add rule");
  const saved = (calls.filter(c => c.command === "set_otp_config").at(-1)!.args as { config: { custom_rules: { name: string; pattern: string; enabled: boolean }[] } }).config;
  expect(saved.custom_rules).toHaveLength(1);
  expect(saved.custom_rules[0]).toMatchObject({ name: "Bank", pattern: "(?i)netcode[:\\s]+(\\d{6})", enabled: true });
  await act(async () => document.querySelector<HTMLInputElement>('[aria-label="Toggle rule Bank"]')!.click());
  expect((calls.filter(c => c.command === "set_otp_config").at(-1)!.args as { config: typeof saved }).config.custom_rules[0].enabled).toBe(false);
  await click("Delete rule Bank");
  expect((calls.filter(c => c.command === "set_otp_config").at(-1)!.args as { config: typeof saved }).config.custom_rules).toEqual([]);
});

test("OTP rules retain a draft after validation or save failure", async () => {
  await mount(<OtpSettingsSection initialConfig={{ ...DEFAULT_OTP_CONFIG, enabled: true }} run={async task => { await task(); return true; }} notify={mock()} />);
  const name = document.querySelector<HTMLInputElement>('input[placeholder="e.g. Regional Bank"]')!;
  const pattern = document.querySelector<HTMLInputElement>('[aria-label="Rule pattern"]')!;
  await change(name, "Bank"); await change(pattern, "["); await click("Add rule");
  expect(document.querySelector('[role="alert"]')?.textContent).toContain("This pattern doesn't work");
  expect(calls.filter(c => c.command === "set_otp_config")).toHaveLength(0);
  await change(pattern, "(?im)code[0-9]+");
  rejected = "set_otp_config";
  await click("Add rule");
  expect(name.value).toBe("Bank"); expect(pattern.value).toBe("(?im)code[0-9]+");
  rejected = null;
  await click("Add rule");
  expect(name.value).toBe(""); expect(pattern.value).toBe("");
});

for (const prefix of ["(?i)", "(?m)", "(?s)", "(?im)", "(?x)"]) {
  test(`OTP rule permits native inline flag ${prefix}`, async () => {
    await mount(<OtpSettingsSection initialConfig={{ ...DEFAULT_OTP_CONFIG, enabled: true, custom_rules: [] }} run={async task => { await task(); return true; }} notify={mock()} />);
    await change(document.querySelector<HTMLInputElement>('input[placeholder="e.g. Regional Bank"]')!, "Bank");
    await change(document.querySelector<HTMLInputElement>('[aria-label="Rule pattern"]')!, `${prefix}code([0-9]+)`);
    await click("Add rule");
    expect(calls.filter(c => c.command === "set_otp_config")).toHaveLength(1);
  });
}

test("OTP rules enforce the native pattern byte limit", async () => {
  const initial = { ...DEFAULT_OTP_CONFIG, enabled: true, custom_rules: [] };
  const section = (config: typeof initial) => <OtpSettingsSection initialConfig={config} run={async task => { await task(); return true; }} notify={mock()} />;
  await mount(section(initial));
  await change(document.querySelector<HTMLInputElement>('input[placeholder="e.g. Regional Bank"]')!, "Bank");
  await change(document.querySelector<HTMLInputElement>('[aria-label="Rule pattern"]')!, "é".repeat(257));
  await click("Add rule");
  expect(document.querySelector('[role="alert"]')?.textContent).toContain("512 bytes");
  expect(calls.filter(c => c.command === "set_otp_config")).toHaveLength(0);
});

test("IMAP test and enable send the current connection settings and clear the password field", async () => {
  const summary = { enabled: true, host: "imap.example.com", port: 993, username: "person@example.com", mailbox: "INBOX", use_tls: true, use_idle: true, has_password: true, poll_interval_secs: 15 };
  captureStatus = { platform: "linux", notification_access: "allowed", native_host_extension_ids: [], native_host_browsers: [], imap_summary: summary };
  const initialStatus = { ...(captureStatus as object), imap_summary: { ...summary, enabled: false, host: "", username: "", has_password: false } } as OtpCaptureStatusDto;
  await mount(<OtpSettingsSection initialConfig={DEFAULT_OTP_CONFIG} initialStatus={initialStatus} run={async task => { await task(); return true; }} notify={mock()} />);
  await change(document.querySelector<HTMLInputElement>('input[placeholder="imap.gmail.com"]')!, " imap.example.com ");
  await change(document.querySelector<HTMLInputElement>('input[placeholder="you@example.com"]')!, " person@example.com ");
  await change(document.querySelector<HTMLInputElement>('input[type="password"]')!, "test-password");
  const payload = { enabled: true, host: "imap.example.com", port: 993, username: "person@example.com", password: "test-password", clear_password: false, mailbox: "INBOX", poll_interval_secs: 15, use_idle: true, use_tls: true };
  await click("Test connection");
  expect(calls).toContainEqual({ command: "test_imap_otp", args: { config: payload } });
  await click("Start watching");
  expect(calls).toContainEqual({ command: "configure_imap_otp", args: { config: payload } });
  expect(document.querySelector<HTMLInputElement>('input[type="password"]')!.value).toBe("");
  expect(document.body.textContent).toContain("Stop watching");
});

test("an incoming share names what is offered and stays accepted when the list cannot refresh", async () => {
  const items = [
    { file_name: "plan.pdf", preview_text: "File item" }, { preview_text: "secret words", marked_sensitive: true },
    { preview_text: "third" }, { preview_text: "fourth" },
  ];
  const share = { ...offer, has_sensitive_items: false, items } as unknown as TeamArrivalOfferDto;
  await mount(<IncomingShare offer={share} refresh={async () => { throw new Error("offline"); }} />);
  expect(document.body.textContent).toContain("plan.pdf, Private item and 2 more");
  expect(document.body.textContent).not.toContain("secret words");
  await click("Accept");
  expect(calls.filter(c => c.command === "respond_team_offer")).toHaveLength(1);
  expect(document.querySelector('[role="alert"]')).toBeNull();
  expect(button("Accept").disabled).toBe(true);
});

test("Team Inbox hides private previews until reveal and dispatches copy, save and dismiss", async () => {
  const inboxItem = { team_item_id: "private-item", dispatch_id: "dispatch", team_circle_id: "circle", team_circle_name: "Design", sender_display_name: "Alex", sender_device_name: "Phone", received_at_ms: Date.now(), primary_type: "Text", preview_text: "private text", total_size_bytes: 12, marked_sensitive: true, promoted_paste_id: null };
  const bundle = { dispatch_id: "dispatch", team_circle_id: "circle", team_circle_name: "Design", sender_display_name: "Alex", sender_device_name: "Phone", items: [inboxItem], unread: true } as TeamInboxBundleDto;
  const refresh = mock(async () => {}), history = mock();
  await mount(<TeamInbox bundles={[bundle]} spacesEnabled defaultPromoteSpace="work" onRefreshInbox={refresh} onRefreshHistory={history} onBackToMyClips={mock()} notify={mock()} />);
  const list = document.querySelector('[role="list"][aria-label="Clips from Alex"]');
  expect(list?.querySelectorAll('[role="listitem"]')).toHaveLength(1);
  const unsavedBadge = list?.parentElement?.querySelector<HTMLElement>(".inbox-unsaved-badge");
  expect(unsavedBadge?.textContent).toBe("Not saved");
  expect(unsavedBadge?.closest(".trunc")).toBeNull();
  expect(unsavedBadge?.style.flexShrink).toBe("0");
  expect(list?.parentElement?.textContent).not.toContain("Unread");
  expect(document.body.textContent).not.toContain("private text");
  expect(button("Save all to Work").disabled).toBe(true);
  await click("Reveal item");
  expect(document.body.textContent).toContain("private text");
  await click("Copy");
  expect(calls).toContainEqual({ command: "copy_value", args: { value: "private text", promoteItemId: null } });
  await click("Save to Work");
  expect(calls).toContainEqual({ command: "promote_team_item", args: { teamItemId: "private-item", targetSpace: "work" } });
  let finish = () => {};
  const realTimeout = window.setTimeout;
  window.setTimeout = ((run: () => void, delay?: number) => {
    if (delay !== DISMISS_UNDO_MS) return realTimeout.call(window, run, delay);
    finish = run;
    return -1;
  }) as typeof window.setTimeout;
  await click("Dismiss");
  window.setTimeout = realTimeout;
  expect(document.body.textContent).not.toContain("private text");
  expect(calls.some(c => c.command === "dismiss_team_inbox_item")).toBe(false);
  // The dismissal still finishes when the person has left the inbox by then.
  await act(async () => root.render(null));
  expect(calls.some(c => c.command === "dismiss_team_inbox_item")).toBe(false);
  await act(async () => finish());
  expect(calls).toContainEqual({ command: "dismiss_team_inbox_item", args: { teamItemId: "private-item" } });
  expect(refresh).toHaveBeenCalledTimes(2); expect(history).toHaveBeenCalledTimes(1);
});

const teamItem = { team_item_id: "item", dispatch_id: "dispatch", team_circle_id: "circle", team_circle_name: "Design", sender_display_name: "Alex", sender_device_name: "Phone", received_at_ms: Date.now(), expires_at_ms: null as number | null, primary_type: "Text", preview_text: "Lunch at one", total_size_bytes: 12, marked_sensitive: false, promoted_paste_id: null as string | null };
const teamBundle = (...items: object[]) => ({ dispatch_id: "dispatch", team_circle_id: "circle", team_circle_name: "Design", sender_display_name: "Alex", sender_device_name: "Phone", items }) as TeamInboxBundleDto;

test("dismissing a Team Inbox item can be undone and is then never sent", async () => {
  const notify = mock((_title: string, _detail?: string, _options?: { onAction?: () => void }) => {});
  const inbox = () => <TeamInbox bundles={[teamBundle(teamItem)]} spacesEnabled={false} defaultPromoteSpace="personal" onRefreshInbox={mock(async () => {})} onRefreshHistory={mock()} onBackToMyClips={mock()} notify={notify} />;
  await mount(inbox());
  await click("Dismiss");
  expect(document.body.textContent).not.toContain("Lunch at one");
  // The notice outlives the inbox, so Undo has to work after changing tabs too.
  await act(async () => root.render(null));
  await act(async () => notify.mock.calls[0][2]!.onAction!());
  await act(async () => root.render(inbox()));
  expect(document.body.textContent).toContain("Lunch at one");
  await act(async () => root.render(null));
  expect(calls.some(c => c.command === "dismiss_team_inbox_item")).toBe(false);
});

test("Team Inbox says when text is cut short and copies all of it from the saved clip", async () => {
  const cut = { ...teamItem, preview_text: "a".repeat(160), total_size_bytes: 500, expires_at_ms: Date.now() + 3 * 3_600_000 + 5_000 };
  const notify = mock();
  const inbox = (item: object) => <TeamInbox bundles={[teamBundle(item)]} spacesEnabled={false} defaultPromoteSpace="personal" onRefreshInbox={mock(async () => {})} onRefreshHistory={mock()} onBackToMyClips={mock()} notify={notify} />;
  await mount(inbox(cut));
  expect(document.body.textContent).toContain("This is only the beginning");
  expect(document.body.textContent).toContain("Expires in 3 h");
  await click("Save and copy all");
  const used = calls.filter(c => ["promote_team_item", "paste_item", "copy_value"].includes(c.command));
  expect(used).toEqual([
    { command: "promote_team_item", args: { teamItemId: "item", targetSpace: null } },
    { command: "paste_item", args: { itemId: "saved-clip", plainTextOnly: false, autoPaste: false, promote: true } },
  ]);
  expect(notify).toHaveBeenCalledWith("Saved to My Clips and copied", "From Alex");
  await act(async () => root.render(inbox({ ...cut, promoted_paste_id: "saved-clip" })));
  expect(document.body.textContent).toContain("the whole message");
  expect(document.body.textContent).not.toContain("only the beginning");
});

test("Team Inbox shows the chosen save destination and limits both save actions to Work in Work Safe", async () => {
  const cut = { ...teamItem, preview_text: "a".repeat(160), total_size_bytes: 500 };
  const notify = mock();
  const inbox = (workSafe: boolean, item: object = cut) => <TeamInbox
    bundles={[teamBundle(item)]} spacesEnabled defaultPromoteSpace="work" workSafe={workSafe}
    onRefreshInbox={mock(async () => {})} onRefreshHistory={mock()} onBackToMyClips={mock()} notify={notify}
  />;
  await mount(inbox(false));
  const destination = document.querySelector("select")!;
  expect(destination.value).toBe("work");
  expect(document.querySelector('[role="note"]')?.textContent).toContain("Save it to Work");
  await change(destination, "personal");
  expect(button("Save to Personal and copy all")).toBeDefined();
  await click("Save to Personal");
  expect(calls).toContainEqual({ command: "promote_team_item", args: { teamItemId: "item", targetSpace: "personal" } });
  expect(notify).toHaveBeenCalledWith("Saved to Personal");

  await mount(inbox(true));
  expect([...destination.options].map(option => option.value)).toEqual(["work"]);
  expect(destination.disabled).toBe(true);
  await click("Save to Work and copy all");
  expect(calls.filter(c => ["promote_team_item", "paste_item"].includes(c.command)).slice(-2)).toEqual([
    { command: "promote_team_item", args: { teamItemId: "item", targetSpace: "work" } },
    { command: "paste_item", args: { itemId: "saved-clip", plainTextOnly: false, autoPaste: false, promote: true } },
  ]);
  expect(notify).toHaveBeenCalledWith("Saved to Work and copied", "From Alex");
  await mount(inbox(false, { ...cut, promoted_paste_id: "saved-clip", promoted_space_id: "work" }));
  expect(destination.value).toBe("personal");
  expect(button("Saved to Work").disabled).toBe(true);
  await click("Dismiss");
  expect(notify).toHaveBeenCalledWith("Dismissed from Team Inbox", "Your saved copy stays in Work", expect.any(Object));
});

test("Team Inbox Save all promotes each item into Personal and preserves history on native failure", async () => {
  const item = { team_item_id: "first", dispatch_id: "dispatch", team_circle_id: "circle", team_circle_name: "Design", sender_display_name: "Alex", sender_device_name: "Phone", received_at_ms: Date.now(), primary_type: "Text", preview_text: "one", total_size_bytes: 3, marked_sensitive: false, promoted_paste_id: null };
  const bundle = { dispatch_id: "dispatch", team_circle_id: "circle", team_circle_name: "Design", sender_display_name: "Alex", sender_device_name: "Phone", items: [item, { ...item, team_item_id: "second", preview_text: "two" }] } as TeamInboxBundleDto;
  const refresh = mock(async () => {}), history = mock(), notify = mock();
  await mount(<TeamInbox bundles={[bundle]} spacesEnabled defaultPromoteSpace="personal" onRefreshInbox={refresh} onRefreshHistory={history} onBackToMyClips={mock()} notify={notify} />);
  rejected = "promote_team_item";
  await click("Save all to Personal");
  expect(history).not.toHaveBeenCalled();
  expect(notify).toHaveBeenCalledWith("Couldn't save these items", expect.any(String));
  rejected = null;
  await click("Save all to Personal");
  const promotions = calls.filter(c => c.command === "promote_team_item").slice(-2);
  expect(promotions).toEqual([
    { command: "promote_team_item", args: { teamItemId: "first", targetSpace: "personal" } },
    { command: "promote_team_item", args: { teamItemId: "second", targetSpace: "personal" } },
  ]);
  expect(refresh).toHaveBeenCalledTimes(1); expect(history).toHaveBeenCalledTimes(1);
});
