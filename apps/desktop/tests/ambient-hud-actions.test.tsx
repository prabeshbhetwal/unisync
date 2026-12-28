import { afterEach, beforeEach, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { Window } from "happy-dom";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { OtpPillCard, OtpPillWindow, type OtpPillCardProps } from "../src/OtpPill";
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
  for (const label of ["Previous code", "Next code", "Show code", "Close code pill"]) await click(`[aria-label="${label}"]`);
  for (const text of ["Paste", "Copy", "Delete", "Not a code"]) await clickText(text);
  for (const callback of Object.values(callbacks)) expect(callback).toHaveBeenCalledTimes(1);
  await render(<OtpPillCard {...props} masked={false} copiedFeedback />);
  expect(document.querySelectorAll(".mini-flap")).toHaveLength(6);
  expect(document.body.textContent).toContain("Copied");
  expect(document.querySelector('[aria-label="Hide code"]')?.getAttribute("aria-pressed")).toBe("true");
  await render(<OtpPillCard {...props} nowMs={now + 180_001} />);
  expect(document.querySelector<HTMLButtonElement>(".otp-pill-actions button")?.disabled).toBe(true);
  const actions = document.querySelectorAll<HTMLButtonElement>(".otp-pill-actions button");
  expect([...actions].map(button => button.disabled)).toEqual([true, true, false, false]);
  expect(document.querySelector<HTMLElement>(".otp-pill-hud")?.dataset.expired).toBe("true");
});

test("paste stack buttons invoke distinct callbacks and joined separators", async () => {
  const callbacks = { onPasteNext: mock(), onToggleMode: mock(), onUndo: mock(), onCopyJoined: mock(), onDisarm: mock() };
  const stack = { armed: true, mode: "fifo", can_undo_last_pop: true, auto_pop_experimental: false, items: [
    { item_id: "a", preview_text: "first" }, { item_id: "b", preview_text: "second" },
  ] } as PasteStackStateDto;
  await render(<PasteStackHudPill stack={stack} {...callbacks} />);
  expect(document.body.textContent).toContain("first");
  await click('[aria-label="More queue actions"]'); await clickText("Reverse the order"); await clickText("Paste next"); await click('[aria-label="Put the last clip back"]');
  for (const [label, separator] of [["one per line", "\n"], ["split by tabs", "\t"], ["split by commas", ", "]] as const) {
    await click('[aria-label="More queue actions"]'); await clickText(label);
    expect(callbacks.onCopyJoined).toHaveBeenLastCalledWith(separator);
  }
  await click('[aria-label="Clear the paste queue"]');
  expect(callbacks.onPasteNext).toHaveBeenCalledTimes(1);
  expect(callbacks.onToggleMode).toHaveBeenCalledTimes(1);
  expect(callbacks.onUndo).toHaveBeenCalledTimes(1);
  expect(callbacks.onDisarm).toHaveBeenCalledTimes(1);
  await render(<PasteStackHudPill stack={{ ...stack, mode: "lifo" }} {...callbacks} />);
  expect(document.body.textContent).toContain("second");
});

test("a queue with one clip can still be reversed", async () => {
  const onToggleMode = mock();
  const stack = { armed: true, mode: "fifo", can_undo_last_pop: false, auto_pop_experimental: false, items: [{ item_id: "a", preview_text: "first" }] } as PasteStackStateDto;
  await render(<PasteStackHudPill stack={stack} onPasteNext={mock()} onToggleMode={onToggleMode} onUndo={mock()} onCopyJoined={mock()} onDisarm={mock()} />);
  await click('[aria-label="More queue actions"]');
  expect(document.body.textContent).not.toContain("Copy all");
  await clickText("Reverse the order");
  expect(onToggleMode).toHaveBeenCalledTimes(1);
});

test("team arrival gates sensitive previews and submits selected items or decline", async () => {
  const onRespond = mock();
  const offer = { dispatch_id: "d", team_circle_name: "Team", sender_display_name: "Alex", sender_initials: "A", sender_device_name: "Phone", total_bytes: 2, has_sensitive_items: true, items: [
    { item_id: "a", primary_type: "Text", preview_text: "one", total_size_bytes: 1, marked_sensitive: true },
    { item_id: "b", primary_type: "Text", preview_text: "two", total_size_bytes: 1, marked_sensitive: false },
  ] } as TeamArrivalOfferDto;
  await render(<TeamArrivalBladeCard offer={offer} privacyVeil={false} onRespond={onRespond} />);
  expect(document.body.textContent).toContain("previews are hidden");
  await clickText("Show"); await clickText("Choose items");
  await click('.blade-pick-list .dev-row');
  await click(".edge-blade label input");
  await clickText("Accept selected");
  expect(onRespond).toHaveBeenLastCalledWith({ dispatchId: "d", action: "accept_subset", acceptedItemIds: ["b"], autoAcceptSender: true });
  await clickText("Hide"); await clickText("Accept all");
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
  await clickText("Delete");
  expect(calls).toContainEqual({ command: "consume_otp", args: { itemId: "second", burn: true } });
  await clickText("Not a code");
  expect(calls).toContainEqual({ command: "dismiss_otp", args: { itemId: "otp", suppressSender: false } });
});

test("standalone OTP window pages, reveals, copies, pastes and consumes the selected code", async () => {
  const calls: { command: string; args: unknown }[] = [];
  const live = { ...item, origin_device_name: "Phone", created_ms: Date.now(), expires_at_ms: Date.now() + 180_000 };
  mockWindows("otp-pill");
  mockIPC((command, args) => {
    calls.push({ command, args });
    if (command === "list_active_otps") return [live, { ...live, id: "second" }];
    if (command === "get_otp_config") return { ...DEFAULT_OTP_CONFIG, mask_by_default: true };
    if (command === "get_content_hidden") return false;
    if (command === "get_appearance") return { theme: "dark", density: "comfortable", accent: "indigo" };
    return null;
  }, { shouldMockEvents: true });
  await render(<OtpPillWindow />);
  await click('[aria-label="Show code"]');
  expect(document.querySelector('[aria-label="Verification code 123456"]')).not.toBeNull();
  await clickText("Paste"); await clickText("Copy");
  expect(calls).toContainEqual({ command: "paste_otp_item", args: { itemId: "otp" } });
  expect(calls).toContainEqual({ command: "copy_otp_item", args: { itemId: "otp" } });
  await click('[aria-label="Next code"]'); await clickText("Delete");
  expect(calls).toContainEqual({ command: "consume_otp", args: { itemId: "second", burn: true } });
  await clickText("Not a code");
  expect(calls).toContainEqual({ command: "dismiss_otp", args: { itemId: "otp", suppressSender: false } });
  expect(calls.filter(call => call.command === "hide_otp_pill")).toEqual([{ command: "hide_otp_pill", args: { itemId: "otp" } }]);
});

for (const satellite of ["stack", "offer"] as const) {
  test(`closing the OTP preserves the active ${satellite}`, async () => {
    const calls: { command: string; args: unknown }[] = [];
    const live = { ...item, origin_device_name: "Phone", created_ms: Date.now(), expires_at_ms: Date.now() + 180_000 };
    const stack = { armed: satellite === "stack", mode: "fifo", items: [], can_undo_last_pop: false, auto_pop_experimental: false };
    mockWindows("ambient-hud");
    mockIPC((command, args) => {
      calls.push({ command, args });
      if (command === "list_active_otps") return [live];
      if (command === "get_paste_stack_state") return stack;
      if (command === "get_otp_config") return DEFAULT_OTP_CONFIG;
      if (command === "get_content_hidden") return false;
      if (command === "get_appearance") return { theme: "dark", density: "comfortable", accent: "indigo" };
      return null;
    }, { shouldMockEvents: true });
    await render(<AmbientHudWindow />);
    await act(async () => { await Bun.sleep(20); });
    if (satellite === "offer") await act(async () => { await emit("unisync://team-offer", { dispatch_id: "offer", team_circle_name: "Team", sender_display_name: "Alex", sender_initials: "A", sender_device_name: "Phone", total_bytes: 0, has_sensitive_items: false, items: [] }); });
    await click('[aria-label="Close code pill"]');
    expect(calls).toContainEqual({ command: "hide_otp_pill", args: { itemId: "otp" } });
    expect(calls.map((c) => c.command)).not.toContain("dismiss_otp");
    expect(document.querySelector(".otp-pill-hud")).toBeNull();
    expect(document.querySelector(satellite === "stack" ? ".fifo-hud" : ".edge-blade")).not.toBeNull();

    // A subsequent backend refresh (unisync://changed or unisync://ambient-hud) must NOT resurrect the closed OTP.
    await act(async () => { await emit("unisync://changed"); });
    await act(async () => { await Bun.sleep(20); });
    expect(document.querySelector(".otp-pill-hud")).toBeNull();
    expect(document.querySelector(satellite === "stack" ? ".fifo-hud" : ".edge-blade")).not.toBeNull();

    // The native dismissal emits expiry before a delayed, stale HUD snapshot.
    await act(async () => { await emit("otp-expired", { item_id: "otp" }); });
    await act(async () => {
      await emit("unisync://ambient-hud", {
        active_otps: [], paste_stack: stack, pending_team_offers: [],
        privacy_veil: false, work_safe: false, mask_otp_by_default: true,
      });
    });
    await act(async () => {
      await emit("unisync://ambient-hud", {
        active_otps: [live],
        paste_stack: stack,
        pending_team_offers: satellite === "offer"
          ? [{ dispatch_id: "offer", team_circle_name: "Team", sender_display_name: "Alex", sender_initials: "A", sender_device_name: "Phone", total_bytes: 0, has_sensitive_items: false, items: [] }]
          : [],
        privacy_veil: false,
        work_safe: false,
        mask_otp_by_default: true,
      });
    });
    expect(document.querySelector(".otp-pill-hud")).toBeNull();

    // An explicit fresh otp-arrival clears the local closed latch and shows the code again.
    await act(async () => {
      await emit("otp-arrival", { item: live, origin_device_name: "Phone", auto_copied: false, mask_by_default: true });
    });
    expect(document.querySelector(".otp-pill-hud")).not.toBeNull();
  });
}

test("a refresh started before OTP dismissal cannot restore stale codes", async () => {
  const live = { ...item, origin_device_name: "Phone", created_ms: Date.now(), expires_at_ms: Date.now() + 180_000 };
  const stack = { armed: true, mode: "fifo", items: [], can_undo_last_pop: false, auto_pop_experimental: false };
  let finish!: (items: unknown[]) => void;
  const delayed = new Promise<unknown[]>(resolve => { finish = resolve; });
  let reads = 0;
  mockWindows("ambient-hud");
  mockIPC(command => {
    if (command === "list_active_otps") return ++reads === 1 ? [live] : delayed;
    if (command === "get_paste_stack_state") return stack;
    if (command === "get_otp_config") return DEFAULT_OTP_CONFIG;
    if (command === "get_content_hidden") return false;
    if (command === "get_appearance") return { theme: "dark", density: "comfortable", accent: "indigo" };
    return null;
  }, { shouldMockEvents: true });
  await render(<AmbientHudWindow />);
  await act(async () => { await emit("unisync://changed"); });
  expect(reads).toBeGreaterThan(1);
  await click('[aria-label="Close code pill"]');
  await act(async () => finish([live]));
  expect(document.querySelector(".otp-pill-hud")).toBeNull();
  expect(document.querySelector(".fifo-hud")).not.toBeNull();
});

test("closing a code while the queue notice shows closes that code only", async () => {
  const calls: { command: string; args: unknown }[] = [];
  const live = { ...item, origin_device_name: "Phone", created_ms: Date.now(), expires_at_ms: Date.now() + 180_000 };
  const activeStack = {
    armed: true,
    mode: "fifo" as const,
    items: [{ item_id: "a", preview_text: "first" }],
    can_undo_last_pop: false,
    auto_pop_experimental: false,
  };
  const emptyStack = {
    armed: false,
    mode: "fifo" as const,
    items: [],
    can_undo_last_pop: true,
    auto_pop_experimental: false,
  };
  let currentStack: PasteStackStateDto = activeStack as PasteStackStateDto;

  const doneCallbacks: (() => void)[] = [];
  const origSetTimeout = win.setTimeout.bind(win);
  win.setTimeout = ((fn: TimerHandler, delay?: number, ...rest: unknown[]) => {
    if (delay === 1200 && typeof fn === "function") {
      doneCallbacks.push(fn as () => void);
      return doneCallbacks.length;
    }
    return origSetTimeout(fn, delay, ...rest);
  }) as typeof win.setTimeout;

  mockWindows("ambient-hud");
  mockIPC((command, args) => {
    calls.push({ command, args });
    if (command === "list_active_otps") return [live];
    if (command === "get_paste_stack_state") return currentStack;
    if (command === "get_otp_config") return DEFAULT_OTP_CONFIG;
    if (command === "get_content_hidden") return false;
    if (command === "get_appearance") return { theme: "dark", density: "comfortable", accent: "indigo" };
    return null;
  }, { shouldMockEvents: true });

  await render(<AmbientHudWindow />);
  await act(async () => { await Bun.sleep(20); });
  expect(calls.map((c) => c.command)).not.toContain("hide_otp_pill");

  // Completing the last queued item starts the 1.2s stackJustDone toast.
  currentStack = emptyStack as PasteStackStateDto;
  await act(async () => { await emit("unisync://paste-stack-changed", emptyStack); });
  expect(document.body.textContent).toContain("Queue finished");
  expect(doneCallbacks).toHaveLength(1);

  // Closing the OTP while stackJustDone is visible dismisses the OTP but keeps the toast alive.
  await click('[aria-label="Close code pill"]');
  expect(calls).toContainEqual({ command: "hide_otp_pill", args: { itemId: "otp" } });
  expect(document.querySelector(".fifo-hud")).not.toBeNull();

  // An empty strip is hidden by the program. A call without a code would also dismiss one that just arrived.
  await act(async () => { doneCallbacks[0]!(); });
  expect(calls.filter((c) => c.command === "hide_otp_pill")).toEqual([{ command: "hide_otp_pill", args: { itemId: "otp" } }]);
  expect(document.querySelector(".fifo-hud")).toBeNull();
  expect(document.querySelector(".otp-pill-hud")).toBeNull();
});

test("OTP header CSS and DOM keep channel pill contained without colliding with pager", async () => {
  const styles = readFileSync(resolve(import.meta.dir, "../src/styles.css"), "utf8");
  expect(styles).toMatch(/\.otp-pill-title\s*\{[^}]*min-width:\s*0;[^}]*overflow:\s*hidden;/);
  expect(styles).toMatch(/\.otp-pill-title\s+strong\s*\{[^}]*min-width:\s*0;[^}]*flex:\s*0\s+1\s+auto;/);
  expect(styles).not.toMatch(/\.otp-pill-title\s+strong\s*\{[^}]*flex:\s*0\s+0\s+auto;/);
  expect(styles).toMatch(/\.otp-pill-origin\s*\{[^}]*flex:\s*0\s+10\s+auto;/);
  expect(styles).toMatch(/\.otp-pill-hud\s+\.otp-channel-pill\s*\{\s*flex:\s*none;\s*\}/);

  // Light-theme hover border fix covers all Ambient HUD satellites (.fifo-hud, .edge-blade) and standalone OTP pill.
  expect(styles).toMatch(
    /\.ambient-hud-stack\s+\.btn:not\(\.pri\):hover:not\(:disabled\),\s*\.otp-pill-hud\s+\.btn:not\(\.pri\):hover:not\(:disabled\)/,
  );

  for (const [channel, expectedLabel] of [
    ["shortcut", "Shortcut"],
    ["clipboard", "Clipboard"],
    ["notification", "Notification"],
  ] as const) {
    const longDefaultItem = {
      ...item,
      otp_info: { code: "654321", normalized_code: "654321", service_name: null, channel, confidence: 1 },
    } as unknown as PasteItemDto;
    const callbacks = { onToggleMask: mock(), onPaste: mock(), onCopy: mock(), onBurn: mock(), onDismiss: mock(), onClose: mock(), onPrev: mock(), onNext: mock() };
    await render(
      <OtpPillCard
        item={longDefaultItem}
        originDeviceName="Prabesh's MacBook Pro"
        autoCopied={false}
        masked={false}
        nowMs={now}
        index={0}
        total={2}
        {...callbacks}
      />,
    );
    const title = document.querySelector(".otp-pill-head .otp-pill-title");
    const headRight = document.querySelector(".otp-pill-head .otp-pill-head-right");
    expect(title).not.toBeNull();
    expect(headRight).not.toBeNull();
    expect(title!.querySelector(".otp-pill-badge")).not.toBeNull();
    expect(title!.querySelector("strong.trunc")?.textContent).toBe("Verification code");
    expect(title!.querySelector(".otp-channel-pill")?.textContent).toBe(expectedLabel);
    expect(title!.querySelector(".otp-pill-origin.trunc")?.textContent).toBe("Prabesh's MacBook Pro");
    expect(headRight!.querySelector(".otp-pill-pager")).not.toBeNull();
    expect(headRight!.querySelector(".otp-countdown-pill")).not.toBeNull();
    expect(headRight!.querySelector('[aria-label="Close code pill"]')).not.toBeNull();
  }
});

test("Paste Stack menu opens downward above Team Arrival Blades when no OTP is shown, upward with OTP, and pluralizes extra offers", async () => {
  const twoItemStack: PasteStackStateDto = {
    armed: true,
    mode: "fifo",
    can_undo_last_pop: false,
    auto_pop_experimental: false,
    items: [
      { item_id: "a", preview_text: "first" },
      { item_id: "b", preview_text: "second" },
    ],
  } as PasteStackStateDto;
  const makeOffer = (id: string): TeamArrivalOfferDto => ({
    dispatch_id: id,
    team_circle_name: "Team",
    sender_display_name: "Alex",
    sender_initials: "A",
    sender_device_name: "Phone",
    total_bytes: 12,
    has_sensitive_items: false,
    items: [],
  }) as unknown as TeamArrivalOfferDto;

  mockWindows("ambient-hud");
  mockIPC((command) => {
    if (command === "list_active_otps") return [];
    if (command === "get_paste_stack_state") return twoItemStack;
    if (command === "get_otp_config") return DEFAULT_OTP_CONFIG;
    if (command === "get_content_hidden") return false;
    if (command === "get_appearance") return { theme: "dark", density: "comfortable", accent: "indigo" };
    return null;
  }, { shouldMockEvents: true });

  await render(<AmbientHudWindow />);
  await act(async () => { await Bun.sleep(20); });

  // No OTP + 3 pending offers -> 2 blades visible + "+1 more offer" (singular) and downward menu with elevated z-index.
  await act(async () => {
    await emit("unisync://ambient-hud", {
      active_otps: [],
      paste_stack: twoItemStack,
      pending_team_offers: [makeOffer("o1"), makeOffer("o2"), makeOffer("o3")],
      privacy_veil: false,
      work_safe: false,
      mask_otp_by_default: true,
    });
  });
  expect(document.body.textContent).toContain("+1 more offer");
  expect(document.body.textContent).not.toContain("+1 more offers");

  await click('[aria-label="More queue actions"]');
  const downMenu = document.querySelector<HTMLElement>(".fifo-hud .dropdown-menu");
  const fifoHud = document.querySelector<HTMLElement>(".fifo-hud");
  expect(downMenu).not.toBeNull();
  expect(downMenu!.dataset.placement).toBe("down");
  expect(downMenu!.style.top).toBe("calc(100% + 6px)");
  expect(downMenu!.style.bottom).toBe("auto");
  expect(Number(downMenu!.style.zIndex)).toBeGreaterThanOrEqual(60);
  expect(fifoHud!.classList.contains("is-menu-open")).toBe(true);
  expect(Number(fifoHud!.style.zIndex)).toBeGreaterThanOrEqual(60);

  // 4 pending offers -> "+2 more offers" (plural); adding an active OTP switches dropdown placement upward.
  const live = { ...item, origin_device_name: "Phone", created_ms: Date.now(), expires_at_ms: Date.now() + 180_000 };
  await act(async () => {
    await emit("unisync://ambient-hud", {
      active_otps: [live],
      paste_stack: twoItemStack,
      pending_team_offers: [makeOffer("o1"), makeOffer("o2"), makeOffer("o3"), makeOffer("o4")],
      privacy_veil: false,
      work_safe: false,
      mask_otp_by_default: true,
    });
  });
  expect(document.body.textContent).toContain("+2 more offers");
  const upMenu = document.querySelector<HTMLElement>(".fifo-hud .dropdown-menu");
  expect(upMenu).not.toBeNull();
  expect(upMenu!.dataset.placement).toBe("up");
  expect(upMenu!.style.bottom).toBe("calc(100% + 6px)");
  expect(upMenu!.style.top).toBe("auto");
});

const quietStack = { armed: false, mode: "fifo", items: [], can_undo_last_pop: false, auto_pop_experimental: false };
/** Opens the window with a backend that refuses the named commands. */
async function openHud(answers: Record<string, unknown>, refused: Record<string, string>) {
  const calls: { command: string; args: unknown }[] = [];
  mockWindows("ambient-hud");
  mockIPC((command, args) => {
    calls.push({ command, args });
    if (command in refused) throw refused[command];
    if (command in answers) return answers[command];
    if (command === "list_active_otps") return [];
    if (command === "get_paste_stack_state") return quietStack;
    if (command === "get_otp_config") return DEFAULT_OTP_CONFIG;
    if (command === "get_content_hidden") return false;
    if (command === "get_appearance") return { theme: "dark", density: "comfortable", accent: "indigo" };
    return null;
  }, { shouldMockEvents: true });
  await render(<AmbientHudWindow />);
  await act(async () => { await Bun.sleep(20); });
  return calls;
}

test("a refused code action keeps the code and says why", async () => {
  const live = { ...item, origin_device_name: "Phone", created_ms: Date.now(), expires_at_ms: Date.now() + 180_000 };
  await openHud({ list_active_otps: [live] }, { consume_otp: "database is locked", dismiss_otp: "database is locked", paste_otp_item: "no target" });
  for (const [button, message] of [["Delete", "Couldn't delete the code"], ["Not a code", "Couldn't save that"], ["Paste", "Couldn't paste"]] as const) {
    await clickText(button);
    await act(async () => { await Bun.sleep(5); });
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(message);
    expect(document.querySelector(".otp-pill-hud")).not.toBeNull();
  }
});

test("a copied code that stays in the history does not offer to be deleted everywhere", async () => {
  await openHud({ list_active_otps: [{ ...item, origin_device_name: "Laptop", expires_at_ms: null }] }, {});
  expect(document.querySelector(".otp-pill-hud")).not.toBeNull();
  expect([...document.querySelectorAll(".otp-pill-actions button")].map(b => b.textContent)).toEqual(["Paste", "Copy", "Not a code"]);
});

test("a code that was kept is not reported as deleted", async () => {
  const live = { ...item, origin_device_name: "Phone", created_ms: Date.now(), expires_at_ms: Date.now() + 180_000 };
  await openHud({ list_active_otps: [live], consume_otp: false }, {});
  await clickText("Delete");
  await act(async () => { await Bun.sleep(5); });
  expect(document.querySelector('[role="alert"]')?.textContent).toContain("still in your history");
  expect(document.querySelector(".otp-pill-hud")).not.toBeNull();
});

test("codes stay hidden until the masking setting is known, and when it is on", async () => {
  const live = { ...item, origin_device_name: "Phone", created_ms: Date.now(), expires_at_ms: Date.now() + 180_000 };
  await openHud({ list_active_otps: [live], get_otp_config: { ...DEFAULT_OTP_CONFIG, mask_by_default: true } }, {});
  expect(document.querySelector(".otp-pill-code")?.textContent).not.toContain("123");
  await click('[aria-label="Show code"]');
  expect(document.querySelector(".otp-pill-code")?.textContent).toContain("123456");
});

test("an offer stays until the answer is sent, and closing its card is not an answer", async () => {
  const offer = { dispatch_id: "d", team_circle_name: "Team", sender_display_name: "Alex", sender_initials: "A", sender_device_name: "Phone", total_bytes: 1, has_sensitive_items: false,
    items: [{ item_id: "a", primary_type: "Text", preview_text: "one", total_size_bytes: 1, marked_sensitive: false }] };
  const refused: Record<string, string> = { respond_team_offer: "connection refused" };
  const calls = await openHud({}, refused);
  await act(async () => { await emit("unisync://team-offer", offer); });
  await click('[aria-label="Shrink offer"]');
  expect(calls.some(call => call.command === "respond_team_offer")).toBe(false);
  await click('[aria-label="Show the offer from Alex"]');
  await clickText("Accept all");
  await act(async () => { await Bun.sleep(5); });
  expect(document.querySelector('.edge-blade [role="alert"]')?.textContent).toContain("Your answer wasn't sent");
  delete refused.respond_team_offer;
  await clickText("Accept all");
  await act(async () => { await Bun.sleep(5); });
  expect(document.querySelector(".edge-blade")).toBeNull();
});

test("joining the queue copies whole text clips and leaves codes and files queued", async () => {
  const queued = (item_id: string, more: object) => ({ item_id, preview_text: "short", primary_type: "Text", origin_device_name: "Mac", is_otp: false, enqueued_at_ms: 1, ...more });
  const items = [queued("a", {}), queued("code", { is_otp: true, preview_text: "482913" }), queued("b", {}), queued("file", { primary_type: "File" })];
  const stack = { ...quietStack, armed: true, items } as PasteStackStateDto;
  const added = queued("new", { enqueued_at_ms: 2 });
  const calls = await openHud({ get_paste_stack_state: stack, copy_paste_stack_joined: { copied: 3, state: { ...stack, items: [items[1], items[3], added] } } }, {});
  const { copyQueueAsOneText, joinedMessage } = await import("../src/paste-queue");
  const result = await copyQueueAsOneText("\n");
  // The program reads the whole clips and removes only those. A clip added meanwhile stays.
  expect(calls.find(call => call.command === "copy_paste_stack_joined")?.args).toEqual({ separator: "\n" });
  expect(calls.some(call => ["copy_value", "clear_paste_stack", "dequeue_paste_stack"].includes(call.command))).toBe(false);
  // The number is what the program copied, even when this window had not seen every clip yet.
  expect(result).toMatchObject({ copied: 3, left: 3 });
  expect(joinedMessage(result)).toContain("Copied 3 clips");
  expect(joinedMessage({ copied: 0, left: 0 })).toBe("The queue is empty");
  expect(result.state.items.map(item => item.item_id)).toEqual(["code", "file", "new"]);
  await render(<PasteStackHudPill stack={{ ...stack, items: [items[1]] } as PasteStackStateDto} onPasteNext={mock()} onToggleMode={mock()} onUndo={mock()} onDisarm={mock()} />);
  expect(document.body.textContent).toContain("Verification code");
  expect(document.body.textContent).not.toContain("482913");
});

test("Paste next is off while a paste runs and works again afterwards", async () => {
  const items = ["a", "b"].map(item_id => ({ item_id, preview_text: item_id, primary_type: "Text", enqueued_at_ms: 1 }));
  const stack = { ...quietStack, armed: true, items } as unknown as PasteStackStateDto;
  let finish!: (value: unknown) => void;
  const calls = await openHud({ get_paste_stack_state: stack, paste_stack_next: new Promise(resolve => { finish = resolve; }) }, {});
  const next = () => [...document.querySelectorAll("button")].find(b => b.textContent?.includes("Paste next"))!;
  await act(async () => { next().click(); next().click(); });
  expect(next().disabled).toBe(true);
  expect(calls.filter(call => call.command === "paste_stack_next")).toHaveLength(1);
  await act(async () => finish({ popped: items[0], state: { ...stack, items: [items[1]] }, outcome: "pasted" }));
  expect(next().disabled).toBe(false);
  await act(async () => next().click());
  expect(calls.filter(call => call.command === "paste_stack_next")).toHaveLength(2);
});

test("a queue paste that was refused says the clip was copied and keeps the queue", async () => {
  const stack = { armed: true, mode: "fifo", items: [{ item_id: "a", preview_text: "first" }], can_undo_last_pop: false, auto_pop_experimental: false };
  const refused = { outcome: "copied_only", message: "Copied to the clipboard. Accessibility permission is needed for automatic paste. Use Command+V." };
  mockWindows("ambient-hud");
  mockIPC(command => {
    if (command === "list_active_otps") return [];
    if (command === "get_paste_stack_state") return stack;
    if (command === "paste_stack_next") return { popped: null, state: stack, ...refused };
    if (command === "get_content_hidden") return false;
    if (command === "get_appearance") return { theme: "dark", density: "comfortable", accent: "indigo" };
    return null;
  }, { shouldMockEvents: true });
  await render(<AmbientHudWindow />);
  const notice = "Copied, paste it yourself. UniSync needs Accessibility permission to paste for you. Turn it on in System Settings, then try again.";
  await clickText("Paste next");
  expect(document.querySelector('[role="alert"]')?.textContent).toBe(notice);
  // The shortcut pastes without this window asking, so the result also arrives as an event.
  await render(<div />);
  await render(<AmbientHudWindow />);
  expect(document.querySelector('[role="alert"]')).toBeNull();
  await act(async () => { await emit("unisync://paste-stack-result", refused); });
  expect(document.querySelector('[role="alert"]')?.textContent).toBe(notice);
});

test("a queue whose codes ran out says so instead of finished", async () => {
  const base = { armed: true, mode: "fifo", can_undo_last_pop: false, auto_pop_experimental: false };
  const code = (expires: number) => ({ item_id: "a", preview_text: "", is_otp: true, expires_at_ms: expires });
  let queue: unknown = { ...base, items: [code(Date.now() - 1_000)] };
  const empty = { ...base, armed: false, items: [] };
  mockWindows("ambient-hud");
  mockIPC(async command => {
    if (command === "list_active_otps") return [];
    if (command === "get_paste_stack_state") return queue;
    if (command === "paste_stack_next") {
      await emit("unisync://paste-stack-changed", empty);
      return { popped: null, state: empty, outcome: "empty", message: null };
    }
    if (command === "get_content_hidden") return false;
    if (command === "get_appearance") return { theme: "dark", density: "comfortable", accent: "indigo" };
    return null;
  }, { shouldMockEvents: true });
  await render(<AmbientHudWindow />);
  await clickText("Paste next");
  expect(document.body.textContent).toContain("Those codes have expired");
  expect(document.body.textContent).not.toContain("Queue finished");
  // A code that was still good left the queue because it was pasted.
  await render(<div />);
  queue = { ...base, items: [code(Date.now() + 60_000)] };
  await render(<AmbientHudWindow />);
  await act(async () => { await emit("unisync://paste-stack-changed", empty); });
  expect(document.body.textContent).toContain("Queue finished");
});
