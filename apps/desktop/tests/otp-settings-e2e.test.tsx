import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { OtpSettingsSection, validateRustOtpRegex } from "../src/OtpSettingsSection";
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

describe("validateRustOtpRegex — Rust regex::RegexBuilder parity", () => {
  const REJECT_CASES: readonly [string, string][] = [
    // Empty scoped flag groups & empty / flag-only / comment-only patterns
    ["(?i:)", "empty scoped (?i:)"],
    ["(?-i:)", "empty negated scoped (?-i:)"],
    ["(?x:)", "empty extended scoped (?x:)"],
    ["(?i-m:)", "empty mixed scoped (?i-m:)"],
    ["(?x:   # comment\n )", "extended scoped with only whitespace/comment"],
    ["(?i:)code(\\d{6})", "empty scoped flag group before body"],
    ["(?i)", "flag-only pattern"],
    ["(?i)(?m)", "chained flag-only pattern"],
    ["(?x)   # only comment", "extended comment-only pattern"],
    ["   ", "whitespace-only pattern"],
    // Lookarounds (not supported by Rust regex)
    ["(?<=code:\\s)(\\d{6})", "positive lookbehind"],
    ["(?<!bar)(\\d{6})", "negative lookbehind"],
    ["(?=code)(\\d{6})", "positive lookahead"],
    ["(?!000000)(\\d{6})", "negative lookahead"],
    // Backreferences (not supported by Rust regex)
    ["(\\d)\\1{5}", "numeric backreference \\1"],
    ["(a)(b)\\2", "numeric backreference \\2"],
    ["(?P<d>\\d)\\k<d>", "named backreference with (?P<name>)"],
    ["(?<d>\\d)\\k<d>", "named backreference with (?<name>)"],
    // Invalid flag syntax, duplicates, unsupported flags, unclosed groups/classes
    ["(?g)code(\\d{6})", "unsupported JS flag g"],
    ["(?y)code(\\d{6})", "unsupported JS flag y"],
    ["(?-)code(\\d{6})", "bare negation (?-"],
    ["(?-:code)", "bare negation in scoped group"],
    ["(?i-)code(\\d{6})", "dangling negation (?i-)"],
    ["(?i-m-s)code(\\d{6})", "repeated negation operator"],
    ["(?)code(\\d{6})", "empty flag directive (?)"],
    ["(?ii)code(\\d{6})", "duplicate positive flag"],
    ["(?-ii)code(\\d{6})", "duplicate negated flag"],
    ["(?i-i)code(\\d{6})", "flag both enabled and negated in same group"],
    ["(?i", "unclosed flag directive"],
    ["(?i:code(\\d{6})", "unclosed scoped flag group"],
    ["code(\\d{6}", "unclosed capture group"],
    ["code(\\d{6}))", "unmatched closing parenthesis"],
    ["[abc", "unclosed character class"],
    ["[]", "unclosed class with leading ]"],
    ["[^]", "unclosed negated class with leading ]"],
    ["[[:space:]", "unclosed outer class around POSIX class"],
    ["[[:bogus:]](\\d{6})", "unknown POSIX character class"],
    ["(?x: code # swallows closing paren)", "unclosed extended group due to comment"],
    // Rust regex (?x) ignores whitespace & # comments inside [...] character classes
    ["(?x)[ ]", "extended mode strips space inside [ ] leaving leading ] unclosed"],
    ["(?x)[ ](\\d{6})", "extended mode strips space inside [ ] before capture"],
    ["(?x)[^ ]", "extended mode strips space inside [^ ] leaving leading ] unclosed"],
    ["(?x)[a#b]", "extended mode treats #b] inside class as comment swallowing ]"],
    ["(?x)[a#b]\\s*(\\d{6})", "extended mode treats #b]... inside class as comment"],
    ["(?x)[ # comment\n ]", "extended mode comment before ] leaves class unclosed"],
    ["(?x)[a\\]#b](\\d{6})", "extended mode # after escaped \\] swallows closing ]"],
    // Invalid named captures & flag quantifier errors
    ["(?P<>\\d{6})", "empty (?P<>) name"],
    ["(?P<1bad>\\d{6})", "invalid (?P<name>) starting with digit"],
    ["(?P=code)", "Python named backreference (?P=name)"],
    ["(?P<d>\\d)(?P<d>\\d)", "duplicate capture group name"],
    ["(?i)+", "quantifier directly following flag directive"],
    ["a(?i)+", "quantifier separated by flag directive"],
    ["code\\", "trailing backslash escape"],
    ["é".repeat(257), "exceeds 512-byte Rust backend limit"],
  ];

  for (const [pattern, label] of REJECT_CASES) {
    test(`rejects ${label}: ${JSON.stringify(pattern)}`, () => {
      const error = validateRustOtpRegex(pattern);
      expect(error).not.toBeNull();
    });
  }

  const ACCEPT_CASES: readonly [string, string][] = [
    // Negated flags
    ["(?-i)CODE(\\d{6})", "negated case-insensitive flag"],
    ["(?i-m)code(\\d{6})", "mixed positive/negated flags"],
    // Swap-greed flag U and combinations
    ["(?U)code\\s+(\\d{6})", "swap-greed flag (?U)"],
    ["(?-U)code\\s+(\\d{6})", "negated swap-greed flag (?-U)"],
    ["(?iU)code\\s+(\\d{6})", "combined (?iU)"],
    ["(?U:code\\s+(\\d{6}))", "scoped swap-greed (?U:...)"],
    // Chained flag groups
    ["(?i)(?m)^code:\\s*(\\d{6})", "chained (?i)(?m) flag groups"],
    ["(?i)(?-i)CODE(\\d{6})", "chained flag toggle (?i)(?-i)"],
    // Scoped flags & extended-mode scoping
    ["(?i:code)(\\d{6})", "scoped (?i:...)"],
    ["(?-i:CODE)(\\d{6})", "scoped (?-i:...)"],
    ["(?i-m:^code:\\s*(\\d{6}))", "scoped (?i-m:...)"],
    ["(?x:code\\s+(\\d{6}))", "scoped extended (?x:...)"],
    ["(?x: code # comment\n \\s+ (\\d{6}) )", "scoped (?x:...) with comment and newline"],
    ["(?x)(?-x: )(\\d{6})", "negated extended scope preserves literal space"],
    ["(?x) code (?-x) #literal (\\d{6})", "inline (?-x) restores literal whitespace and #"],
    // Rust / Python named capture groups
    ["(?P<code>\\d{6})", "Rust/Python named capture (?P<name>...)"],
    ["(?P<bank_code>[A-Z0-9]{6})", "Rust/Python named capture with underscore"],
    ["(?<code>\\d{6})", "named capture (?<name>...)"],
    // Character classes under (?x) and non-extended mode (matching regex-syntax 0.8)
    ["(?x)[\\ ](\\d{6})", "extended mode accepts escaped space inside character class"],
    ["(?x)[a\\#b]\\s*(\\d{6})", "extended mode accepts escaped # inside character class"],
    ["(?x)[a # comment\n b](\\d{6})", "extended mode accepts # comment ending at newline inside class"],
    ["(?x)[ a b ](\\d{6})", "extended mode ignores spaces around items in class"],
    ["(?x)[ ^ a ](\\d{6})", "extended mode ignores spaces around ^ in negated class"],
    ["(?x)[ - ](\\d{6})", "extended mode accepts leading literal - with spaces"],
    ["(?x)[ ] a ](\\d{6})", "extended mode accepts leading literal ] followed by item and closing ]"],
    ["(?x)[a\\] b](\\d{6})", "extended mode accepts escaped \\] inside class"],
    ["(?x)[a\\\\] # comment\n (\\d{6})", "escaped \\\\ before ] closes class so # starts comment"],
    ["(?x)[[:space:]](\\d{6})", "nested POSIX character class under (?x)"],
    ["(?x)[ [:space:] ](\\d{6})", "nested POSIX character class with surrounding spaces under (?x)"],
    ["(?x)[[:space:](](\\d{6})", "nested POSIX class followed by literal ("],
    ["[a#b](\\d{6})", "non-extended mode keeps # literal inside class"],
    ["[ ](\\d{6})", "non-extended mode keeps space literal inside class"],
    ["(?x)(?-x:[a#b])(\\d{6})", "negated extended scope keeps # literal inside class"],
    ["(?x)(?-x:[ ])(\\d{6})", "negated extended scope keeps space literal inside class"],
    ["[]# ](\\d{6})", "non-extended leading ] is literal inside character class"],
    ["[^]# ](\\d{6})", "non-extended leading ] after ^ is literal inside negated class"],
    ["[a\\]#b](\\d{6})", "non-extended escaped \\] does not close character class"],
    ["(?i)netcode[:\\s]+(\\d{6})", "top-level character class beginning with :"],
    // Literal / escaped constructs that must NOT falsely trip lookaround or backreference guards
    ["[(?=code)](\\d{6})", "lookahead tokens inside character class are literal"],
    ["\\(?=code\\)(\\d{6})", "escaped parenthesis before ?= is not a lookaround"],
    ["\\\\1(\\d{6})", "escaped backslash before 1 is not a backreference"],
    // Additional valid Rust regex flags R and u
    ["(?mR)^code:\\s*(\\d{6})$", "CRLF flag R"],
    ["(?u)\\d{6}", "Unicode flag u"],
  ];

  for (const [pattern, label] of ACCEPT_CASES) {
    test(`accepts ${label}: ${JSON.stringify(pattern)}`, () => {
      const error = validateRustOtpRegex(pattern);
      expect(error).toBeNull();
    });
  }
});

describe("OtpSettingsSection UI validation, saving disable, and recovery sequencing", () => {
  test("UI rejects Rust-invalid patterns and accepts valid Rust regex constructs via Add rule form", async () => {
    const savedConfigs: OtpConfigDto[] = [];
    mockIPC((command, args) => {
      if (command === "set_otp_config") {
        const cfg = (args as { config: OtpConfigDto }).config;
        savedConfigs.push(cfg);
        return cfg;
      }
      if (command === "get_otp_config") return DEFAULT_OTP_CONFIG;
      if (command === "get_otp_capture_status") throw new Error("unavailable");
      return null;
    }, { shouldMockEvents: true });

    await mount(
      <OtpSettingsSection
        initialConfig={{ ...DEFAULT_OTP_CONFIG, enabled: true, custom_rules: [] }}
        run={async task => {
          await task();
          return true;
        }}
        notify={mock()}
      />,
    );

    const nameInput = document.querySelector<HTMLInputElement>('input[placeholder="e.g. Regional Bank"]')!;
    const patternInput = inputByLabel("Custom OTP regex pattern");

    for (const invalid of [
      "(?i:)",
      "(?-i:)",
      "(?<=code:\\s)(\\d{6})",
      "(?!000000)(\\d{6})",
      "(?=code)(\\d{6})",
      "(?<!bar)(\\d{6})",
      "(\\d)\\1{5}",
      "(?P<d>\\d)\\k<d>",
      "(?ii)code(\\d{6})",
      "(?-)code(\\d{6})",
      "(?x)[ ]",
      "(?x)[ ](\\d{6})",
      "(?x)[^ ]",
      "(?x)[a#b]",
      "(?x)[a#b]\\s*(\\d{6})",
    ]) {
      await changeInput(nameInput, "BadRule");
      await changeInput(patternInput, invalid);
      await act(async () => button("Add rule").click());
      expect(document.querySelector('[role="alert"]')?.textContent).toContain("Invalid regex");
    }
    expect(savedConfigs).toHaveLength(0);

    const validPatterns = [
      "(?-i)CODE(\\d{6})",
      "(?U)code\\s+(\\d{6})",
      "(?i)(?m)^code:\\s*(\\d{6})",
      "(?x:code\\s+(\\d{6}))",
      "(?P<code>\\d{6})",
      "(?x)[\\ ](\\d{6})",
      "(?x)[a\\#b]\\s*(\\d{6})",
      "(?x)[ a b ](\\d{6})",
      "(?x)[ ^ a ](\\d{6})",
      "(?x)(?-x:[a#b])(\\d{6})",
    ];

    for (const [idx, valid] of validPatterns.entries()) {
      await changeInput(nameInput, `Rule ${idx + 1}`);
      await changeInput(patternInput, valid);
      await act(async () => button("Add rule").click());
      expect(document.querySelector('[role="alert"]')?.textContent ?? null).toBeNull();
    }

    expect(savedConfigs).toHaveLength(validPatterns.length);
    expect(savedConfigs.at(-1)!.custom_rules.map(r => r.pattern)).toEqual(validPatterns);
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
    const unsuppressSenderBtn = button("Unsuppress sender PromoAlerts");
    const unsuppressAppBtn = button("Unsuppress app com.example.noisy");
    const maskSwitch = inputByLabel("Mask codes by default");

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

    const burnSwitch = inputByLabel("Burn after paste across Circle");
    const maskSwitch = inputByLabel("Mask codes by default");

    // 1. Trigger save #1 which fails and starts slow error-recovery getOtpConfig()
    await act(async () => {
      burnSwitch.click();
    });
    await flushMicrotasks();

    expect(setCalls).toBe(1);
    expect(notify).toHaveBeenCalledWith("Couldn't update OTP settings", expect.stringContaining("disk busy"));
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

  test("slow initial mount getOtpConfig does NOT clobber an early user save", async () => {
    const slowInitialLoad = deferred<OtpConfigDto>();

    mockIPC((command, args) => {
      if (command === "get_otp_config") {
        return slowInitialLoad.promise;
      }
      if (command === "set_otp_config") {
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

    const maskSwitch = inputByLabel("Mask codes by default");
    expect(maskSwitch.checked).toBe(false);

    // User immediately saves before initial mount fetch completes
    await act(async () => {
      maskSwitch.click();
    });
    await flushMicrotasks();
    expect(maskSwitch.checked).toBe(true);

    // Slow initial fetch resolves afterwards with stale false
    slowInitialLoad.resolve({
      ...DEFAULT_OTP_CONFIG,
      mask_by_default: false,
    });
    await flushMicrotasks();

    // User's save MUST remain intact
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

    const maskSwitch = inputByLabel("Mask codes by default");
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

  test("Wave 2 polish: validateRustOtpRegex matches Rust regex-syntax on unrecognized escapes, dotted capture names, and class set operators", () => {
    // Rejected by Rust regex-syntax (JS RegExp wrongly accepts these as identity escapes)
    expect(validateRustOtpRegex("OTP\\q(\\d{6})")).not.toBeNull();
    expect(validateRustOtpRegex("code\\e(\\d{6})")).not.toBeNull();
    expect(validateRustOtpRegex("code\\0(\\d{6})")).not.toBeNull();
    expect(validateRustOtpRegex("[\\q]")).not.toBeNull();
    expect(validateRustOtpRegex("[a--]")).not.toBeNull();

    // Accepted by Rust regex-syntax (JS RegExp wrongly rejects these)
    expect(validateRustOtpRegex("(?P<otp.code>\\d{6})")).toBeNull();
    expect(validateRustOtpRegex("(?<otp.code>\\d{6})")).toBeNull();
    expect(validateRustOtpRegex("[a--b](\\d{6})")).toBeNull();
    expect(validateRustOtpRegex("[a-z&&[^m-n]](\\d{6})")).toBeNull();
    expect(validateRustOtpRegex("[a~~b](\\d{6})")).toBeNull();
    expect(validateRustOtpRegex("\\AOTP[:\\s]+(\\d{6})\\z")).toBeNull();
  });
});
