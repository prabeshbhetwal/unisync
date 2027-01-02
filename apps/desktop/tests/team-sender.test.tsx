import { afterEach, beforeEach, expect, mock, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act } from "react";
import type { Root } from "react-dom/client";
import { api } from "../src/api";
import { TeamDispatchStudio } from "../src/TeamDispatchStudio";
import { needsReconfirmation, readUndoSeconds, selectedRoutes, teammates } from "../src/team-sender";
import type {
  PasteItemDto, TeamCircleDto, TeamDispatchBatchReceiptDto, TeamDispatchPlanDto, TeamDispatchState, TeamDispatchStudioProps,
} from "../src/types";

const clip = {
  id: "00000000-0000-4000-8000-000000000001", origin_device_id: "local",
  primary_type: "Text", review_version: "1".repeat(64), preview_text: "Test message", updated_ms: 1, space_id: "work",
  file_entries: [], total_size_bytes: 12, blob_cached_locally: true,
} as PasteItemDto;
const file = {
  ...clip, id: "00000000-0000-4000-8000-000000000002", primary_type: "File",
  file_name: "example.txt", preview_text: "example.txt",
} as PasteItemDto;
const circle = {
  team_circle_id: "one", status: "active", name: "Study", monogram: "ST", online_member_count: 1, epoch: 1,
  members: [
    { user_id: "me", display_name: "Me", is_self: true, devices: [{ device_id: "local" }] },
    { user_id: "alex", display_name: "Alex", initials: "A", color_slot: 1, devices: [
      { device_id: "pc", device_name: "Desk", online: true, platform: "Windows" },
      { device_id: "pad", device_name: "Tablet", online: false, platform: "Android" },
    ] },
    { user_id: "bo", display_name: "Bo", initials: "B", color_slot: 2, devices: [
      { device_id: "mac", device_name: "Laptop", online: true, platform: "macOS" },
    ] },
  ],
} as TeamCircleDto;

function batch(plan: TeamDispatchPlanDto, id: string, ...states: TeamDispatchState[]): TeamDispatchBatchReceiptDto {
  return {
    batch_id: id, team_circle_id: plan.team_circle_id, team_circle_name: circle.name, created_at_ms: 1,
    ttl_secs: plan.ttl_secs,
    device_receipts: plan.routes.map((route, i) => ({
      dispatch_id: id + "-" + i, recipient_user_id: route.recipient_user_id, recipient_user_name: "Alex",
      recipient_initials: "A", recipient_device_id: route.recipient_device_ids[0],
      recipient_device_name: route.recipient_device_ids[0], recipient_platform: "Windows",
      item_count: route.item_ids.length, accepted_item_count: states[i] === "AcceptedVerified" ? route.item_ids.length : 0,
      total_bytes: 12, transferred_bytes: 0, state: states[i] ?? "Offering",
      blake3_receipt: states[i] === "AcceptedVerified" ? "a".repeat(64) : null, error: null,
      updated_at_ms: states[i] === "Offering" ? 1 : 2,
    })),
  };
}

let win: Window;
let root: Root;
let props: TeamDispatchStudioProps;
let replies: Record<string, () => unknown>;
let plans: TeamDispatchPlanDto[];
let dispatch: (plan: TeamDispatchPlanDto) => unknown;
let timers: Map<number, { delay: number; fire: () => void }>;
const originals = new Map<string, PropertyDescriptor | undefined>();

beforeEach(async () => {
  win = new Window({ url: "https://unisync.test/" });
  const globals = {
    window: win, document: win.document, localStorage: win.localStorage, HTMLElement: win.HTMLElement,
    IS_REACT_ACT_ENVIRONMENT: true,
  };
  for (const [name, value] of Object.entries(globals)) {
    originals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true });
  }
  // Only virtualize the Undo deadline. Normal UI and event tasks run as usual.
  timers = new Map();
  const schedule = win.setTimeout.bind(win);
  const cancel = win.clearTimeout.bind(win);
  let next = -1;
  win.setTimeout = ((fn: () => void, delay: number) => {
    if (delay < 5000 || !delay) return schedule(fn, delay);
    timers.set(--next, { delay, fire: fn });
    return next;
  }) as typeof win.setTimeout;
  win.clearTimeout = id => { if (!timers.delete(Number(id))) cancel(id); };
  plans = [];
  props = {
    open: true, onClose: mock(() => {}), stagedItemIds: [clip.id], items: [clip],
    circles: [circle], activeCircleId: circle.team_circle_id, workSafe: false, onBatchCreated: mock(() => {}),
  };
  dispatch = plan => batch(plan, "first", "Offering");
  replies = {
    get_status: () => ({ peers: [] }), get_spaces_state: () => ({ enabled: false }),
    screen_items_shield: () => ({}), list_team_circles: () => props.circles,
    "plugin:dialog|open": () => ["/synthetic/example.txt"],
    "plugin:window|is_visible": () => true,
    cancel_team_dispatch: () => { throw new Error("Already finished"); },
  };
  mockWindows("main");
  mockIPC(async (cmd, args) => {
    if (cmd === "stage_team_files") {
      expect(args).toEqual({ paths: ["/synthetic/example.txt"] });
      return replies[cmd]?.() ?? [file];
    }
    if (cmd === "get_item") return replies[cmd]?.() ?? [...props.items, file].find(i => i.id === args?.itemId);
    if (cmd === "dispatch_team_batch") {
      const plan = args?.plan as TeamDispatchPlanDto;
      plans.push(plan);
      return dispatch(plan);
    }
    if (cmd in replies) return replies[cmd]();
    throw new Error("Unexpected IPC " + cmd);
  }, { shouldMockEvents: true });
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

async function render(edit: Partial<TeamDispatchStudioProps> = {}) {
  props = { ...props, ...edit };
  await act(async () => root.render(<TeamDispatchStudio {...props} />));
}

const text = () => document.body.textContent ?? "";
function button(label: string) {
  const target = [...document.querySelectorAll("button")].find(b =>
    b.textContent?.trim() === label || b.getAttribute("aria-label") === label);
  if (!target) throw new Error("Button missing: " + label + " in " + text());
  return target;
}
const click = (label: string) => act(async () => button(label).click());
const key = (key: string) => act(async () => {
  win.dispatchEvent(new win.KeyboardEvent("keydown", { key, ctrlKey: key === "Enter", cancelable: true }));
});
async function expire(delay = 10000) {
  expect(timers.size).toBe(1);
  const entry = [...timers.values()][0];
  expect(entry.delay).toBe(delay);
  await act(async () => entry.fire());
}
async function change(field: HTMLSelectElement | HTMLInputElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value")!.set!.call(field, value);
    field.dispatchEvent(new window.Event(field.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
  });
}
const update = (receipt: TeamDispatchBatchReceiptDto) => act(() => emit("unisync://team-receipt", receipt));

test("native Team failures propagate without using browser preview state", async () => {
  replies.list_team_circles = () => { throw new Error("unavailable"); };
  await expect(api.listTeamCircles()).rejects.toThrow("unavailable");
  await expect(api.joinTeamCircleCode("000000")).rejects.toThrow("Unexpected IPC");
  await expect(api.respondTeamOffer({ dispatchId: "none", action: "decline" })).rejects.toThrow("Unexpected IPC");
});

test("native rejection on an offline target preserves staged UUIDs and recipients without fake delivery", async () => {
  dispatch = () => { throw new Error("private native details"); };
  await render({ items: [], stagedItemIds: [] });
  await click("Add files");
  expect(text()).toContain("example.txt");
  await act(async () => document.querySelector<HTMLButtonElement>(".dev-chip.offline")!.click());
  await render({ circles: [structuredClone(circle)], stagedItemIds: [] });
  await click("Send to 1 device");
  expect(plans).toHaveLength(0);
  await expire();
  expect(plans[0].review_versions).toEqual({ [file.id]: file.review_version });
  expect(plans[0].routes).toEqual([{
    recipient_user_id: "alex", recipient_device_ids: ["pad"], item_ids: [file.id],
    note: null, overridden_secret_item_ids: [],
  }]);
  expect(text()).toContain("Send failed");
  expect(text()).not.toMatch(/private native details|Accepted|BLAKE3|Queued/);
  expect(props.onBatchCreated).not.toHaveBeenCalled();
  dispatch = plan => batch(plan, "queued", "QueuedOffline");
  await click("Send to 1 device");
  await expire();
  expect(plans[1]).toEqual(plans[0]);
  expect(text()).toContain("Sends when the device is online");
  await click("Cancel");
  expect(text()).toContain("Couldn't cancel");
  expect(text()).toContain("Sends when the device is online");
  expect(text()).not.toContain("Cancelled");
});

test("sending to a chosen person starts with that person selected", async () => {
  await render({ initialRecipient: { teamId: circle.team_circle_id, userId: "alex" } });
  await click("Send to 1 device");
  await expire();
  expect(plans[0].routes).toMatchObject([{ recipient_user_id: "alex", recipient_device_ids: ["pc"], item_ids: [clip.id] }]);
  // Someone who isn't in this team is not selected, and nobody else is chosen instead.
  await render({ initialRecipient: { teamId: circle.team_circle_id, userId: "stranger" } });
  expect(text()).not.toContain("Send to 1 device");
});

test("a shortcut recipient shared by two teams is never reapplied on a team switch", async () => {
  const other = { ...circle, team_circle_id: "two", name: "Music" };
  const initialRecipient = { teamId: circle.team_circle_id, userId: "alex" };
  await render({ circles: [circle, other], initialRecipient });
  expect(button("Send to 1 device").disabled).toBe(false);
  await click("Clear recipients");
  await click("Study · 1 online");
  await click("Music1 online");
  expect(button("Send").disabled).toBe(true);
  expect(button("Clear recipients").disabled).toBe(true);
  await click("Select Alex");
  expect(button("Send to 1 device").disabled).toBe(false);
  await click("Music · 1 online");
  await click("Study1 online");
  expect(button("Send").disabled).toBe(true);

  await render({ open: false });
  await render({ open: true, activeCircleId: other.team_circle_id });
  expect(button("Send").disabled).toBe(true);
  await render({ activeCircleId: circle.team_circle_id });
  expect(button("Send").disabled).toBe(true);
});

test("failed or invalid file staging does not create a sendable placeholder", async () => {
  await render({ items: [], stagedItemIds: [] });
  for (const result of [() => { throw new Error("offline"); }, () => [{ ...file, id: "staged-file-0" }]]) {
    replies.stage_team_files = result;
    await click("Add files");
    expect(text()).toContain("Couldn't add");
    expect(button("Send").disabled).toBe(true);
  }
});

test("mixed receipts, early events, duplicate replies and retry events preserve independent rows", async () => {
  await render();
  await click("Select Alex");
  await act(async () => document.querySelector<HTMLButtonElement>(".dev-chip.offline")!.click());
  dispatch = async plan => {
    await emit("unisync://team-receipt", batch(plan, "first", "AcceptedVerified", "Failed"));
    return batch(plan, "first", "Offering", "Offering");
  };
  await key("Enter");
  await expire();
  expect(text()).toContain("1 accepted · 1 failed");
  expect(props.onBatchCreated).not.toHaveBeenCalled();
  await update(batch(plans[0], "first", "Offering", "Offering"));
  await click("Retry");
  await click("Undo");
  expect(timers.size).toBe(0);
  expect(plans).toHaveLength(1);
  dispatch = plan => batch(plan, "second", "Offering");
  await click("Retry");
  await expire();
  expect(plans[1].routes).toEqual([plans[0].routes[1]]);
  await update(batch(plans[0], "first", "Offering", "Failed"));
  await update({ ...batch(plans[1], "second", "Failed"), team_circle_id: "other" });
  expect(text()).toContain("1 accepted · 1 pending");
  await update(batch(plans[1], "second", "AcceptedVerified"));
  expect(text()).toContain("2 accepted");
  expect(text()).not.toContain("Retry");
});

test("minimized deliveries still receive live updates and reopen on the latest receipt", async () => {
  const minimize = mock(() => {});
  await render({ onMinimizeToBar: minimize });
  await click("Select Alex");
  await click("Send to 1 device");
  await expire();
  await click("Minimize");
  await render({ open: false });
  await update(batch(plans[0], "first", "AcceptedVerified"));
  expect(minimize).toHaveBeenLastCalledWith("1 accepted");
  await render({ open: true, circles: [structuredClone(circle)], stagedItemIds: [clip.id] });
  expect(text()).toContain("Delivered");
  expect(plans).toHaveLength(1);
});

test("unexpected targets or missing verification cannot show successful delivery", async () => {
  dispatch = plan => ({ ...batch(plan, "bad", "AcceptedVerified"), team_circle_id: "wrong" });
  await render();
  await click("Select Alex");
  await key("Enter");
  await expire();
  expect(text()).toContain("Incomplete delivery receipt");
  dispatch = plan => {
    const result = batch(plan, "partial", "AcceptedVerified");
    result.device_receipts[0].blake3_receipt = null;
    return result;
  };
  await key("Enter");
  await expire();
  expect(text()).toContain("Delivery unconfirmed");
  expect(text()).not.toContain("Accepted");
  expect(props.onBatchCreated).not.toHaveBeenCalled();
});

test("closing, replacing a selection or changing teams invalidates a pending send", async () => {
  await render();
  await click("Select Alex");
  await key("Enter");
  await click("Close");
  expect(timers.size).toBe(0);
  expect(props.onClose).toHaveBeenCalled();
  await key("Enter");
  await render({ stagedItemIds: [file.id], items: [file] });
  expect(timers.size).toBe(0);
  expect(button("Send").disabled).toBe(true);
  await click("Select Alex");
  await key("Enter");
  await render({ activeCircleId: "two", circles: [{ ...circle, team_circle_id: "two" }] });
  expect(timers.size).toBe(0);
  expect(button("Send").disabled).toBe(true);
  expect(plans).toHaveLength(0);
});

test("a native close that only hides the desktop window still cancels the send", async () => {
  await render();
  await click("Select Alex");
  await key("Enter");
  replies["plugin:window|is_visible"] = () => false;
  await expire();
  expect(text()).toContain("Nothing sent");
  expect(plans).toHaveLength(0);
});

test("failed and partial deliveries do not report full progress when minimized", async () => {
  const minimize = mock(() => {});
  await render({ onMinimizeToBar: minimize, items: [clip, file], stagedItemIds: [clip.id, file.id] });
  await click("Select Alex");
  await act(async () => document.querySelector<HTMLButtonElement>(".dev-chip.offline")!.click());
  dispatch = plan => {
    const result = batch(plan, "mixed", "AcceptedVerified", "Failed");
    result.device_receipts[0].accepted_item_count = 1;
    return result;
  };
  await key("Enter");
  await expire();
  expect(text()).toContain("1 partial · 1 failed");
  await click("Minimize");
  expect(minimize).toHaveBeenLastCalledWith("1 partial · 1 failed");
});

test("a checked item sent to a specific device stays exclusive on retry", async () => {
  await render({ stagedItemIds: [clip.id, file.id], items: [clip, file] });
  await click("Select Alex");
  await act(async () => document.querySelectorAll<HTMLDivElement>(".pool-row")[1].click());
  await act(async () => document.querySelector<HTMLButtonElement>(".dev-chip.offline")!.click());
  dispatch = plan => batch(plan, "split", "AcceptedVerified", "Failed");
  await click("Send to 2 devices");
  await expire();
  expect(plans[0].routes.map(route => route.item_ids)).toEqual([[clip.id], [file.id]]);
  await click("Retry");
  dispatch = plan => batch(plan, "retry", "QueuedOffline");
  await expire();
  expect(plans[1].routes).toEqual([plans[0].routes[1]]);
  expect(text()).toContain("1 accepted · 1 pending");
});

test("Undo defaults to ten seconds, persists the allowed choices and cancels keyboard sends", async () => {
  expect(readUndoSeconds()).toBe(10);
  await render();
  await click("Select Alex");
  for (const delay of [5, 15, 10]) {
    await change(document.querySelectorAll("select")[1], String(delay));
    expect(readUndoSeconds()).toBe(delay);
    await key("Enter");
    await key("Enter");
    expect([...timers.values()].map(t => t.delay)).toEqual([delay * 1000]);
    await key("Escape");
    expect(timers.size).toBe(0);
  }
  await key("Enter");
  await render({ open: false });
  expect(timers.size).toBe(0);
  expect(plans).toHaveLength(0);
  await render({ open: true });
  expect(button("Send").disabled).toBe(true);
});

test("Undo also invalidates an in-flight safety check", async () => {
  const gate = Promise.withResolvers<PasteItemDto>();
  await render();
  await click("Select Alex");
  replies.get_item = () => gate.promise;
  await click("Send to 1 device");
  await expire();
  await click("Undo");
  await act(async () => { gate.resolve(clip); });
  expect(plans).toHaveLength(0);
});

test("screen failures, changing Shield results and changed native items cannot bypass review", async () => {
  replies.screen_items_shield = () => { throw new Error("screen rejected"); };
  await render();
  await click("Select Alex");
  await key("Enter");
  expect(timers.size).toBe(0);
  expect(text()).toContain("Safety check failed");
  replies.screen_items_shield = () => ({});
  await click("Check again");
  for (const edit of [
    { screen_items_shield: () => { throw new Error("screen rejected"); } },
    { screen_items_shield: () => ({ [clip.id]: [{ item_id: clip.id, severity: "block", overridable: true }] }) },
    { get_item: () => ({ ...clip, review_version: "2".repeat(64) }) },
    { get_item: () => ({ ...clip, updated_ms: 2 }), screen_items_shield: () => ({}) },
    { get_item: () => clip, list_team_circles: () => [{ ...circle, epoch: 2 }] },
  ]) {
    Object.assign(replies, edit);
    await key("Enter");
    await expire();
    expect(text()).toContain("Nothing sent");
    expect(plans).toHaveLength(0);
  }
});

test("a circle switch clears notes and routes, and membership or item changes cancel the countdown", async () => {
  const other = { ...circle, team_circle_id: "two", name: "Music" };
  await render({ circles: [circle, other] });
  await click("Select Alex");
  await change(document.querySelector<HTMLInputElement>(".person-card input")!, "A note");
  await click("Study · 1 online");
  await click("Music1 online");
  expect(button("Send").disabled).toBe(true);
  expect(document.querySelector<HTMLInputElement>(".person-card input")!.value).toBe("");
  await click("Select Alex");
  await key("Enter");
  await render({ circles: [circle, { ...other, members: other.members.slice(0, 1) }] });
  expect(timers.size).toBe(0);
  expect(text()).not.toContain("Select Me");
  await render({ circles: [circle, other] });
  await click("Select Alex");
  await key("Enter");
  await render({ items: [{ ...clip, updated_ms: 2 }] });
  expect(timers.size).toBe(0);
  expect(plans).toHaveLength(0);
});

test("OTP overrides require fresh confirmation on send and retry, without showing the code", async () => {
  dispatch = plan => batch(plan, "otp", "Failed");
  const item = { ...clip, preview_text: "123456", otp_info: { code: "123456" } } as PasteItemDto;
  await render({ items: [item] });
  await click("1 Secret left out · Review");
  await click("Include anyway");
  await click("Include sensitive item?");
  await click("Select Alex");
  await key("Enter");
  await key("Enter");
  expect(text()).not.toContain("123456");
  expect(timers.size).toBe(0);
  await click("Confirm send");
  await expire();
  expect(plans[0].ttl_secs).toBe(900);
  expect(plans[0].routes[0].overridden_secret_item_ids).toEqual([item.id]);
  await click("Retry");
  expect(text()).toContain("Check for private keys or codes");
  expect(timers.size).toBe(0);
});

test("an embedded key or code and private notes require an extra decision", async () => {
  for (const preview_text of ["Use 2345", "key=example", "Your code is A-BC", "AB123C", "QFJS-PWNA"]) {
    expect(needsReconfirmation({ ...clip, preview_text }, [])).toBe(true);
  }
  await render();
  await click("Select Alex");
  await change(document.querySelector<HTMLInputElement>(".person-card input")!, "Use 2345");
  await click("Send to 1 device");
  expect(text()).toContain("Check for private keys or codes");
  expect(text()).not.toContain("2345");
  await click("Go back");
  expect(timers.size).toBe(0);
});

test("per-device routes combine pinned and shared items without widening a retry or sending to self", () => {
  const recipients = teammates(circle);
  expect(recipients.map(r => r.user_id)).toEqual(["alex", "bo"]);
  const selection = {
    recipients, routable: [clip, file], routes: { [clip.id]: ["alex"], [file.id]: ["alex"] },
    pins: { [file.id]: { alex: "pc" } }, devices: { alex: ["pc", "pad"] }, notes: { bo: "excluded" }, overrides: [file.id],
  };
  const routes = selectedRoutes(selection)!;
  expect(routes.map(r => [r.recipient_device_ids, r.item_ids, r.note, r.overridden_secret_item_ids])).toEqual([
    [["pc"], [clip.id, file.id], null, [file.id]], [["pad"], [clip.id], null, []],
  ]);
  expect(selectedRoutes({ ...selection, devices: { alex: ["mac"] } })).toBeNull();
  expect(selectedRoutes({ ...selection, devices: { alex: [] } })).toBeNull();
});
