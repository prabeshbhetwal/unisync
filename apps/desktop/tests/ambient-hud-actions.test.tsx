import { afterEach, beforeEach, expect, mock, test } from "bun:test";
import { Window } from "happy-dom";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { OtpPillCard, type OtpPillCardProps } from "../src/OtpPill";
import { AmbientHudWindow, PasteStackHudPill, TeamArrivalBladeCard } from "../src/AmbientHud";
import { DEFAULT_OTP_CONFIG } from "../src/smart";
import type { PasteItemDto, PasteStackStateDto, TeamArrivalOfferDto } from "../src/types";

let win: Window;
let root: Root;
const globals = new Map<string, PropertyDescriptor | undefined>();
beforeEach(async () => {
  win = new Window({ url: "https://unisync.test/" });
  for (const [name, value] of Object.entries({ window: win, document: win.document, HTMLElement: win.HTMLElement, IS_REACT_ACT_ENVIRONMENT: true })) {
    globals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true });
  }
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
async function render(view: ReactNode) { await act(async () => root.render(view)); }
async function click(selector: string) {
  const button = document.querySelector<HTMLElement>(selector);
  expect(button).not.toBeNull();
  await act(async () => button!.click());
}
async function clickText(text: string) {
  const button = Array.from(document.querySelectorAll("button")).find(b => b.textContent?.includes(text));
  expect(button).toBeDefined();
  await act(async () => button!.click());
}

const now = 1_750_000_000_000;
const item = {
  id: "otp", created_ms: now, expires_at_ms: now + 180_000,
  otp_info: { code: "123456", normalized_code: "123456", service_name: "Link", channel: "sms", confidence: 1 },
} as PasteItemDto;

test("OTP controls dispatch their own actions, show pager, mask and expiry states", async () => {
  const callbacks = { onToggleMask: mock(), onPaste: mock(), onCopy: mock(), onBurn: mock(), onDismiss: mock(), onClose: mock(), onPrev: mock(), onNext: mock() };
  const props: OtpPillCardProps = { item, originDeviceName: "A very long device name", autoCopied: true, masked: true, nowMs: now, index: 0, total: 2, ...callbacks };
  await render(<OtpPillCard {...props} />);
  expect(document.querySelector(".otp-pill-head .otp-pill-title")).not.toBeNull();
  expect(document.querySelector(".otp-pill-head .otp-pill-head-right")).not.toBeNull();
  expect(document.querySelector(".otp-pill-code-row .otp-pill-code-meta")).not.toBeNull();
  expect(document.querySelector(".otp-pill-progress-fill")?.getAttribute("style")).toContain("100%");
  expect(document.body.textContent).toContain("1/2");
  expect(document.querySelector('[aria-label="Verification code hidden"]')).not.toBeNull();
  for (const label of ["Previous code", "Next code", "Reveal code", "Close code pill"]) await click(`[aria-label="${label}"]`);
  for (const text of ["Paste", "Copy", "Burn", "Not OTP"]) await clickText(text);
  for (const callback of Object.values(callbacks)) expect(callback).toHaveBeenCalledTimes(1);
  await render(<OtpPillCard {...props} masked={false} copiedFeedback />);
  expect(document.querySelectorAll(".mini-flap")).toHaveLength(6);
  expect(document.body.textContent).toContain("Copied");
  expect(document.querySelector('[aria-label="Mask code"]')?.getAttribute("aria-pressed")).toBe("true");
  await render(<OtpPillCard {...props} nowMs={now + 180_001} />);
  expect(document.querySelector<HTMLButtonElement>(".otp-pill-actions button")?.disabled).toBe(true);
  const actions = document.querySelectorAll<HTMLButtonElement>(".otp-pill-actions button");
  expect([...actions].map(button => button.disabled)).toEqual([true, true, false, false]);
  expect(document.querySelector<HTMLElement>(".otp-pill-hud")?.dataset.expired).toBe("true");
});

test("paste stack buttons invoke distinct callbacks and joined separators", async () => {
  const callbacks = { onPasteNext: mock(), onToggleMode: mock(), onUndo: mock(), onPasteAllJoined: mock(), onDisarm: mock() };
  const stack = { armed: true, mode: "fifo", can_undo_last_pop: true, auto_pop_experimental: false, items: [
    { item_id: "a", preview_text: "first" }, { item_id: "b", preview_text: "second" },
  ] } as PasteStackStateDto;
  await render(<PasteStackHudPill stack={stack} {...callbacks} />);
  expect(document.body.textContent).toContain("first");
  await clickText("FIFO"); await clickText("Paste Next"); await click('[aria-label="Undo Last Pop"]');
  for (const [label, separator] of [["Newline", "\n"], ["Tab", "\t"], ["Comma", ", "]] as const) {
    await click('[aria-label="More queue actions"]'); await clickText(label);
    expect(callbacks.onPasteAllJoined).toHaveBeenLastCalledWith(separator);
  }
  await click('[aria-label="Disarm Paste Stack"]');
  expect(callbacks.onPasteNext).toHaveBeenCalledTimes(1);
  expect(callbacks.onToggleMode).toHaveBeenCalledTimes(1);
  expect(callbacks.onUndo).toHaveBeenCalledTimes(1);
  expect(callbacks.onDisarm).toHaveBeenCalledTimes(1);
  await render(<PasteStackHudPill stack={{ ...stack, mode: "lifo" }} {...callbacks} />);
  expect(document.body.textContent).toContain("second");
});

test("team arrival gates sensitive previews and submits selected items or decline", async () => {
  const onRespond = mock();
  const offer = { dispatch_id: "d", team_circle_name: "Team", sender_display_name: "Alex", sender_initials: "A", sender_device_name: "Phone", total_bytes: 2, has_sensitive_items: true, items: [
    { item_id: "a", primary_type: "Text", preview_text: "one", total_size_bytes: 1, marked_sensitive: true },
    { item_id: "b", primary_type: "Text", preview_text: "two", total_size_bytes: 1, marked_sensitive: false },
  ] } as TeamArrivalOfferDto;
  await render(<TeamArrivalBladeCard offer={offer} privacyVeil={false} onRespond={onRespond} />);
  expect(document.body.textContent).toContain("previews blurred");
  await clickText("Inspect"); await clickText("Pick Items");
  await click('.blade-pick-list .dev-row');
  await click(".edge-blade label");
  await clickText("Accept Selected");
  expect(onRespond).toHaveBeenLastCalledWith({ dispatchId: "d", action: "accept_subset", acceptedItemIds: ["b"], autoAcceptSender: true });
  await clickText("Hide"); await clickText("Accept All");
  expect(onRespond).toHaveBeenLastCalledWith({ dispatchId: "d", action: "accept_all", acceptedItemIds: ["a", "b"], autoAcceptSender: true });
  await clickText("Decline");
  expect(onRespond).toHaveBeenLastCalledWith({ dispatchId: "d", action: "decline" });
  await render(<TeamArrivalBladeCard offer={offer} privacyVeil onRespond={onRespond} />);
  expect(document.querySelector(".edge-blade")).toBeNull();
});

test("ambient OTP actions send the selected item to their dedicated IPC commands", async () => {
  const calls: { command: string; args: unknown }[] = [];
  const live = { ...item, origin_device_name: "Phone", created_ms: Date.now(), expires_at_ms: Date.now() + 180_000 };
  const stack = { armed: false, mode: "fifo", items: [], can_undo_last_pop: false, auto_pop_experimental: false };
  mockWindows("ambient-hud");
  mockIPC((command, args) => {
    calls.push({ command, args });
    if (command === "list_active_otps") return [live, { ...live, id: "second" }];
    if (command === "get_paste_stack_state") return stack;
    if (command === "get_otp_config") return DEFAULT_OTP_CONFIG;
    if (command === "get_content_hidden") return false;
    if (command === "get_appearance") return { theme: "dark", density: "comfortable", accent: "indigo" };
    return null;
  }, { shouldMockEvents: true });
  await render(<AmbientHudWindow />);
  await act(async () => { await Bun.sleep(20); });
  await clickText("Paste");
  await clickText("Copy");
  expect(calls).toContainEqual({ command: "paste_otp_item", args: { itemId: "otp" } });
  expect(calls).toContainEqual({ command: "copy_otp_item", args: { itemId: "otp" } });
  await click('[aria-label="Next code"]');
  await clickText("Burn");
  expect(calls).toContainEqual({ command: "consume_otp", args: { itemId: "second", burn: true } });
  await clickText("Not OTP");
  expect(calls).toContainEqual({ command: "dismiss_otp", args: { itemId: "otp", suppressSender: false } });
});

for (const satellite of ["stack", "offer"] as const) {
  test(`closing the OTP preserves the active ${satellite}`, async () => {
    const calls: string[] = [];
    const live = { ...item, origin_device_name: "Phone", created_ms: Date.now(), expires_at_ms: Date.now() + 180_000 };
    const stack = { armed: satellite === "stack", mode: "fifo", items: [], can_undo_last_pop: false, auto_pop_experimental: false };
    mockWindows("ambient-hud");
    mockIPC((command) => {
      calls.push(command);
      if (command === "list_active_otps") return [live];
      if (command === "get_paste_stack_state") return stack;
      if (command === "get_otp_config") return DEFAULT_OTP_CONFIG;
      if (command === "get_content_hidden") return false;
      if (command === "get_appearance") return { theme: "dark", density: "comfortable", accent: "indigo" };
      return null;
    }, { shouldMockEvents: true });
    await render(<AmbientHudWindow />);
    if (satellite === "offer") await act(async () => { await emit("unisync://team-offer", { dispatch_id: "offer", team_circle_name: "Team", sender_display_name: "Alex", sender_initials: "A", sender_device_name: "Phone", total_bytes: 0, has_sensitive_items: false, items: [] }); });
    await click('[aria-label="Close code pill"]');
    expect(calls).not.toContain("hide_otp_pill");
    expect(document.querySelector(satellite === "stack" ? ".fifo-hud" : ".edge-blade")).not.toBeNull();
  });
}
