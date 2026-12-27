import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { OtpSettingsSection } from "../src/OtpSettingsSection";
import { DEFAULT_OTP_CONFIG } from "../src/smart";
import type { OtpConfigDto } from "../src/types";

interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (reason?: unknown) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

let win: Window;
let root: Root;
const globals = new Map<string, PropertyDescriptor | undefined>();

beforeEach(async () => {
  win = new Window({ url: "https://unisync.test/" });
  for (const [name, value] of Object.entries({
    window: win,
    document: win.document,
    HTMLElement: win.HTMLElement,
    localStorage: win.localStorage,
    IS_REACT_ACT_ENVIRONMENT: true,
  })) {
    globals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true });
  }
  mockWindows("main");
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
  await act(async () => {
    root.render(view);
  });
}

function button(label: string): HTMLButtonElement {
  const found = Array.from(document.querySelectorAll("button")).find(
    b => b.textContent?.trim() === label || b.getAttribute("aria-label") === label,
  );
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}

function inputByLabel(ariaLabel: string): HTMLInputElement {
  const found = document.querySelector<HTMLInputElement>(`[aria-label="${ariaLabel}"]`);
  if (!found) throw new Error(`Missing input: ${ariaLabel}`);
  return found;
}

async function changeInput(field: HTMLInputElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value")!.set!.call(field, value);
    field.dispatchEvent(new win.Event("input", { bubbles: true }) as unknown as Event);
  });
}

async function flushMicrotasks() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await new Promise(resolve => setTimeout(resolve, 0));
  });
}

describe("OtpSettingsSection UI validation, saving disable, and recovery sequencing", () => {
  test("uses native validation and keeps invalid drafts without saving", async () => {
    const validations: string[] = [];
    const saved: OtpConfigDto[] = [];
    mockIPC((command, args) => {
      if (command === "validate_otp_regex") {
        const pattern = (args as { pattern: string }).pattern;
        validations.push(pattern);
        if (pattern === "OTP\\q(\\d{6})") throw new Error("invalid escape");
        return null;
      }
      if (command === "set_otp_config") { const config = (args as { config: OtpConfigDto }).config; saved.push(config); return config; }
      if (command === "get_otp_capture_status") throw new Error("unavailable");
      return null;
    }, { shouldMockEvents: true });
    await mount(<OtpSettingsSection initialConfig={{ ...DEFAULT_OTP_CONFIG, enabled: true, custom_rules: [] }} run={async task => { await task(); return true; }} notify={mock()} />);
    const name = document.querySelector<HTMLInputElement>('input[placeholder="e.g. Regional Bank"]')!;
    const pattern = inputByLabel("Rule pattern");
    await changeInput(name, "Bank");
    await changeInput(pattern, "OTP\\q(\\d{6})");
    await act(async () => button("Add rule").click());
    expect(document.querySelector('[role="alert"]')?.textContent).toContain("invalid escape");
    expect(saved).toHaveLength(0);
    for (const valid of ["(?P<otp.code>\\d{6})", "[a--b]"]) {
      await changeInput(name, "Bank"); await changeInput(pattern, valid);
      await act(async () => button("Add rule").click());
    }
    expect(validations).toEqual(["OTP\\q(\\d{6})", "(?P<otp.code>\\d{6})", "[a--b]"]);
    expect(saved.at(-1)!.custom_rules.map(rule => rule.pattern)).toEqual(["(?P<otp.code>\\d{6})", "[a--b]"]);
  });

  test("ignores stale validation when the rule draft changes", async () => {
    const pending = deferred<void>();
    const commands: string[] = [];
    mockIPC((command) => {
      commands.push(command);
      if (command === "validate_otp_regex") return pending.promise;
      if (command === "get_otp_capture_status") throw new Error("unavailable");
      return null;
    }, { shouldMockEvents: true });
    await mount(<OtpSettingsSection initialConfig={{ ...DEFAULT_OTP_CONFIG, enabled: true }} run={async task => { await task(); return true; }} notify={mock()} />);
    await changeInput(document.querySelector<HTMLInputElement>('input[placeholder="e.g. Regional Bank"]')!, "Bank");
    const pattern = inputByLabel("Rule pattern");
    await changeInput(pattern, "old");
    await act(async () => button("Add rule").click());
    await changeInput(pattern, "new");
    await act(async () => pending.resolve());
    expect(commands).not.toContain("set_otp_config");
    expect(pattern.value).toBe("new");
  });

  test("disables custom rule toggle/remove and unsuppress sender/app buttons while savingConfig is true, then re-enables", async () => {
    const pendingSave = deferred<OtpConfigDto>();
    let savedPayload: OtpConfigDto | null = null;
    mockIPC((command, args) => {
      if (command === "set_otp_config") {
        savedPayload = (args as { config: OtpConfigDto }).config;
        return pendingSave.promise;
      }
      if (command === "get_otp_config") return DEFAULT_OTP_CONFIG;
      if (command === "get_otp_capture_status") throw new Error("unavailable");
      return null;
    }, { shouldMockEvents: true });

    const initialConfig: OtpConfigDto = {
      ...DEFAULT_OTP_CONFIG,
      enabled: true,
      custom_rules: [
        {
          id: "rule-bank",
          name: "Regional Bank",
          pattern: "(?i)netcode[:\\s]+(\\d{6})",
          service_hint: "CommBank",
          enabled: true,
        },
      ],
      suppressed_senders: ["PromoAlerts"],
      suppressed_apps: ["com.example.noisy"],
    };

    await mount(
      <OtpSettingsSection
        initialConfig={initialConfig}
        run={async task => {
          await task();
          return true;
        }}
        notify={mock()}
      />,
    );

    const toggleRuleSwitch = inputByLabel("Toggle rule Regional Bank");
    const removeRuleBtn = button("Remove rule Regional Bank");
    const unsuppressSenderBtn = button("Stop ignoring PromoAlerts");
    const unsuppressAppBtn = button("Stop ignoring the app com.example.noisy");
    const maskSwitch = inputByLabel("Hide codes until you show them");

    // Enabled before saving starts
    expect(toggleRuleSwitch.disabled).toBe(false);
    expect(removeRuleBtn.disabled).toBe(false);
    expect(unsuppressSenderBtn.disabled).toBe(false);
    expect(unsuppressAppBtn.disabled).toBe(false);

    // Start an in-flight config save (without awaiting resolution yet)
    await act(async () => {
      maskSwitch.click();
    });

    // All config-mutating controls must visibly reflect savingConfig=true
    expect(toggleRuleSwitch.disabled).toBe(true);
    expect(removeRuleBtn.disabled).toBe(true);
    expect(unsuppressSenderBtn.disabled).toBe(true);
    expect(unsuppressAppBtn.disabled).toBe(true);
    expect(maskSwitch.disabled).toBe(true);
    expect(button("10m").disabled).toBe(true);

    // Resolve save and confirm controls re-enable
    pendingSave.resolve(savedPayload!);
    await flushMicrotasks();

    expect(toggleRuleSwitch.disabled).toBe(false);
    expect(removeRuleBtn.disabled).toBe(false);
    expect(unsuppressSenderBtn.disabled).toBe(false);
    expect(unsuppressAppBtn.disabled).toBe(false);
    expect(maskSwitch.disabled).toBe(false);
    expect(button("10m").disabled).toBe(false);
  });

  test("slow error-recovery getOtpConfig from a failed save does NOT clobber a subsequent newer save", async () => {
    const staleRecovery = deferred<OtpConfigDto>();
    let setCalls = 0;
    const notify = mock();

    mockIPC((command, args) => {
      if (command === "set_otp_config") {
        setCalls++;
        if (setCalls === 1) {
          return Promise.reject(new Error("disk busy"));
        }
        return Promise.resolve((args as { config: OtpConfigDto }).config);
      }
      if (command === "get_otp_config") {
        return staleRecovery.promise;
      }
      if (command === "get_otp_capture_status") {
        return Promise.reject(new Error("unavailable"));
      }
      return null;
    }, { shouldMockEvents: true });

    const initialConfig: OtpConfigDto = {
      ...DEFAULT_OTP_CONFIG,
      enabled: true,
      burn_after_paste: false,
      mask_by_default: false,
    };

    await mount(
      <OtpSettingsSection
        initialConfig={initialConfig}
        run={async task => {
          await task();
          return true;
        }}
        notify={notify}
      />,
    );

    const burnSwitch = inputByLabel("Delete codes after pasting");
    const maskSwitch = inputByLabel("Hide codes until you show them");

    // 1. Trigger save #1 which fails and starts slow error-recovery getOtpConfig()
    await act(async () => {
      burnSwitch.click();
    });
    await flushMicrotasks();

    expect(setCalls).toBe(1);
    expect(notify).toHaveBeenCalledWith("Couldn't save the change", expect.stringContaining("disk busy"));
    expect(burnSwitch.checked).toBe(false);
    expect(maskSwitch.disabled).toBe(false);

    // 2. Before staleRecovery resolves, trigger save #2 which succeeds
    await act(async () => {
      maskSwitch.click();
    });
    await flushMicrotasks();

    expect(setCalls).toBe(2);
    expect(maskSwitch.checked).toBe(true);

    // 3. Now resolve the slow stale error-recovery read from save #1 with old config
    staleRecovery.resolve({
      ...initialConfig,
      burn_after_paste: false,
      mask_by_default: false,
    });
    await flushMicrotasks();

    // Newer save #2 state MUST remain intact!
    expect(maskSwitch.checked).toBe(true);
    expect(burnSwitch.checked).toBe(false);
  });

  test("options stay locked while the saved settings are loading, so defaults are never saved over them", async () => {
    const saves: OtpConfigDto[] = [];
    const slowInitialLoad = deferred<OtpConfigDto>();

    mockIPC((command, args) => {
      if (command === "get_otp_config") {
        return slowInitialLoad.promise;
      }
      if (command === "set_otp_config") {
        saves.push((args as { config: OtpConfigDto }).config);
        return Promise.resolve((args as { config: OtpConfigDto }).config);
      }
      if (command === "get_otp_capture_status") {
        return Promise.reject(new Error("unavailable"));
      }
      return null;
    }, { shouldMockEvents: true });

    // Mount WITHOUT initialConfig so mount useEffect invokes api.getOtpConfig()
    await mount(
      <OtpSettingsSection
        run={async task => {
          await task();
          return true;
        }}
        notify={mock()}
      />,
    );

    const maskSwitch = inputByLabel("Hide codes until you show them");
    expect(maskSwitch.checked).toBe(false);

    expect(maskSwitch.disabled).toBe(true);
    await act(async () => maskSwitch.click());
    expect(saves).toEqual([]);

    slowInitialLoad.resolve({ ...DEFAULT_OTP_CONFIG, enabled: true, default_ttl_secs: 120, mask_by_default: false });
    await flushMicrotasks();
    expect(maskSwitch.disabled).toBe(false);
    await act(async () => maskSwitch.click());
    await flushMicrotasks();
    expect(saves).toHaveLength(1);
    expect(saves[0]!.mask_by_default).toBe(true);
    expect(saves[0]!.default_ttl_secs).toBe(120);
    expect(maskSwitch.checked).toBe(true);
  });

  test("error-recovery getOtpConfig still restores authoritative backend config when no newer save occurred", async () => {
    const recovery = deferred<OtpConfigDto>();
    mockIPC(command => {
      if (command === "set_otp_config") {
        return Promise.reject(new Error("save rejected"));
      }
      if (command === "get_otp_config") {
        return recovery.promise;
      }
      if (command === "get_otp_capture_status") {
        return Promise.reject(new Error("unavailable"));
      }
      return null;
    }, { shouldMockEvents: true });

    const initialConfig: OtpConfigDto = {
      ...DEFAULT_OTP_CONFIG,
      enabled: true,
      default_ttl_secs: 300,
      mask_by_default: false,
    };

    await mount(
      <OtpSettingsSection
        initialConfig={initialConfig}
        run={async task => {
          await task();
          return true;
        }}
        notify={mock()}
      />,
    );

    const maskSwitch = inputByLabel("Hide codes until you show them");
    await act(async () => {
      maskSwitch.click();
    });
    await flushMicrotasks();

    // Backend recovery returns authoritative config (e.g. TTL changed externally to 600s)
    recovery.resolve({
      ...initialConfig,
      default_ttl_secs: 600,
      mask_by_default: false,
    });
    await flushMicrotasks();

    expect(maskSwitch.checked).toBe(false);
    expect(button("10m").getAttribute("aria-pressed")).toBe("true");
  });

  test("settings that can't be read are not shown as the user's own and can't be saved over", async () => {
    const commands: string[] = [];
    let readable = false;
    mockIPC((command) => {
      commands.push(command);
      if (command === "get_otp_config") {
        if (!readable) throw new Error("database is locked");
        return { ...DEFAULT_OTP_CONFIG, enabled: true, mask_by_default: false };
      }
      if (command === "get_otp_capture_status") throw new Error("unavailable");
      return null;
    }, { shouldMockEvents: true });
    await mount(<OtpSettingsSection run={async task => { await task(); return true; }} notify={mock()} />);
    await flushMicrotasks();
    expect(document.querySelector('[role="alert"]')?.textContent).toContain("Couldn't load your saved settings");
    const mask = inputByLabel("Hide codes until you show them");
    expect(mask.disabled).toBe(true);
    await act(async () => mask.click());
    expect(commands).not.toContain("set_otp_config");
    readable = true;
    await act(async () => button("Try again").click());
    await flushMicrotasks();
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(inputByLabel("Hide codes until you show them").disabled).toBe(false);
    expect(inputByLabel("Hide codes until you show them").checked).toBe(false);
  });

  test("changing an option keeps email account details that are still being typed", async () => {
    const status = {
      platform: "windows", notification_access: "allowed", notification_detail: "", native_host_registered: false,
      native_host_browsers: [], native_host_extension_ids: [], imap_running: false,
      imap_summary: { enabled: false, host: "", port: 993, username: "", mailbox: "INBOX", use_tls: true, use_idle: true, has_password: false, poll_interval_secs: 15 },
    };
    mockIPC((command, args) => {
      if (command === "set_otp_config") return (args as { config: OtpConfigDto }).config;
      if (command === "get_otp_capture_status") return status;
      return null;
    }, { shouldMockEvents: true });
    await mount(<OtpSettingsSection initialConfig={{ ...DEFAULT_OTP_CONFIG, enabled: true }} run={async task => { await task(); return true; }} notify={mock()} />);
    await flushMicrotasks();
    const host = () => document.querySelector<HTMLInputElement>('input[placeholder="imap.gmail.com"]')!;
    await changeInput(host(), "mail.example.com");
    await act(async () => inputByLabel("Hide codes until you show them").click());
    await flushMicrotasks();
    expect(host().value).toBe("mail.example.com");
  });
});
