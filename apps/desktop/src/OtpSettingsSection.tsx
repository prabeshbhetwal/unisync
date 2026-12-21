import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "./api";
import {
  BellIcon,
  CheckIcon,
  CloseIcon,
  GlobeIcon,
  LockIcon,
  MailIcon,
  PlusIcon,
  RefreshIcon,
  ShieldCheckIcon,
  ShieldKeyholeIcon,
  TrashIcon,
} from "./icons";
import { DEFAULT_OTP_CONFIG } from "./smart";
import type {
  CustomOtpRuleDto,
  ImapTestResultDto,
  OtpCaptureStatusDto,
  OtpConfigDto,
} from "./types";

type Notify = (title: string, detail?: string) => void;
type Run = (task: () => Promise<unknown>, success?: string) => Promise<boolean>;

const TTL_PRESETS = [
  { secs: 120, label: "2m" },
  { secs: 300, label: "5m" },
  { secs: 600, label: "10m" },
] as const;
let fallbackRuleId = 0;

const MAX_CUSTOM_OTP_RULES = 64;
const MAX_CUSTOM_OTP_PATTERN_BYTES = 512;
const RUST_REGEX_FLAGS = new Set(["i", "m", "s", "U", "u", "x", "R"]);
const RUST_ESCAPE_LETTERS = new Set([
  "a", "f", "t", "n", "r", "v",
  "d", "D", "s", "S", "w", "W",
  "A", "z", "b", "B",
  "x", "u", "U", "p", "P",
]);
const RUST_CLASS_ESCAPE_LETTERS = new Set([
  "a", "f", "t", "n", "r", "v",
  "d", "D", "s", "S", "w", "W",
  "x", "u", "U", "p", "P",
]);
const RUST_ASCII_PUNCTUATION = new Set(Array.from("!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~"));
const RUST_CAPTURE_NAME_RE = /^[\p{L}_][\p{L}\p{N}_.[\]]*$/u;

function parseRustEscape(
  pattern: string,
  pos: number,
  inCharClass: boolean,
  extended: boolean,
): { end: number; jsFragment: string } | { error: string } {
  if (pos + 1 >= pattern.length) {
    return { error: inCharClass ? "Unclosed character class" : "Trailing backslash escape" };
  }
  const next = pattern[pos + 1];
  if (extended && /\s/.test(next)) {
    return { end: pos + 2, jsFragment: " " };
  }
  if (!inCharClass && next >= "1" && next <= "9") {
    return { error: "Backreferences are not supported by Rust regex" };
  }
  if (!inCharClass && next === "k") {
    return { error: "Named backreferences are not supported by Rust regex" };
  }
  if (next >= "0" && next <= "7") {
    return { error: "Octal escapes are not supported by Rust regex" };
  }
  if (next === "8" || next === "9") {
    return { error: `Unrecognized escape sequence "\\${next}"` };
  }
  if (RUST_ASCII_PUNCTUATION.has(next)) {
    return { end: pos + 2, jsFragment: `\\${next}` };
  }
  const allowedLetters = inCharClass ? RUST_CLASS_ESCAPE_LETTERS : RUST_ESCAPE_LETTERS;
  if (!allowedLetters.has(next)) {
    return { error: `Unrecognized escape sequence "\\${next}"` };
  }
  if (next === "x" || next === "u" || next === "U") {
    if (pattern[pos + 2] === "{") {
      const closeBrace = pattern.indexOf("}", pos + 3);
      if (closeBrace === -1) return { error: `Unclosed hex escape "\\${next}{...}"` };
      const hex = pattern.slice(pos + 3, closeBrace);
      if (!/^[0-9A-Fa-f]{1,6}$/.test(hex) || Number.parseInt(hex, 16) > 0x10ffff) {
        return { error: `Invalid Unicode scalar in "\\${next}{${hex}}"` };
      }
      return { end: closeBrace + 1, jsFragment: "a" };
    }
    const need = next === "x" ? 2 : next === "u" ? 4 : 8;
    const hex = pattern.slice(pos + 2, pos + 2 + need);
    if (hex.length !== need || !/^[0-9A-Fa-f]+$/.test(hex) || Number.parseInt(hex, 16) > 0x10ffff) {
      return { error: `Invalid hex escape "\\${next}"` };
    }
    return { end: pos + 2 + need, jsFragment: "a" };
  }
  if (next === "p" || next === "P") {
    if (pattern[pos + 2] === "{") {
      const closeBrace = pattern.indexOf("}", pos + 3);
      if (closeBrace === -1 || closeBrace === pos + 3) {
        return { error: `Invalid Unicode property escape "\\${next}"` };
      }
      return { end: closeBrace + 1, jsFragment: "\\w" };
    }
    if (pos + 2 < pattern.length && /[A-Za-z]/.test(pattern[pos + 2])) {
      return { end: pos + 3, jsFragment: "\\w" };
    }
    return { error: `Invalid Unicode property escape "\\${next}"` };
  }
  if (next === "a") return { end: pos + 2, jsFragment: "\\x07" };
  if (next === "A") return { end: pos + 2, jsFragment: "^" };
  if (next === "z") return { end: pos + 2, jsFragment: "$" };
  return { end: pos + 2, jsFragment: `\\${next}` };
}
const RUST_POSIX_CLASSES = new Set([
  "alnum",
  "alpha",
  "ascii",
  "blank",
  "cntrl",
  "digit",
  "graph",
  "lower",
  "print",
  "punct",
  "space",
  "upper",
  "word",
  "xdigit",
]);

interface RegexGroupScope {
  kind: "root" | "capture" | "named_capture" | "non_capture" | "scoped_flags";
  extended: boolean;
  hasContent: boolean;
}

function skipExtendedSpace(pattern: string, pos: number, extended: boolean): number {
  if (!extended) return pos;
  while (pos < pattern.length) {
    const ch = pattern[pos];
    if (ch === "#") {
      const nl = pattern.indexOf("\n", pos + 1);
      pos = nl === -1 ? pattern.length : nl + 1;
      continue;
    }
    if (/\s/.test(ch)) {
      pos++;
      continue;
    }
    break;
  }
  return pos;
}

function parseRustCharClass(
  pattern: string,
  start: number,
  extended: boolean,
): { end: number; jsClass: string } | { error: string } {
  // Mirrors regex-syntax `parse_set_class_open` + `parse_set_class`:
  // in `(?x)` mode, unescaped whitespace and `#...\n` comments are ignored
  // after `[`, after `^`, after leading `-`/leading `]`, and before each item
  // (never inside `[:posix:]` or immediately after `\`).
  let pos = skipExtendedSpace(pattern, start + 1, extended);
  if (pos >= pattern.length) {
    return { error: "Unclosed character class" };
  }

  let jsClass = "[";
  if (pattern[pos] === "^") {
    jsClass += "^";
    pos = skipExtendedSpace(pattern, pos + 1, extended);
    if (pos >= pattern.length) {
      return { error: "Unclosed character class" };
    }
  }

  let hasLeadingItems = false;
  while (pos < pattern.length && pattern[pos] === "-") {
    jsClass += "\\-";
    hasLeadingItems = true;
    pos = skipExtendedSpace(pattern, pos + 1, extended);
    if (pos >= pattern.length) {
      return { error: "Unclosed character class" };
    }
  }

  if (!hasLeadingItems && pattern[pos] === "]") {
    // Leading `]` right after `[` or `[^` (after extended space) is literal in Rust regex.
    jsClass += "\\]";
    hasLeadingItems = true;
    pos = skipExtendedSpace(pattern, pos + 1, extended);
    if (pos >= pattern.length) {
      return { error: "Unclosed character class" };
    }
  }

  let pendingSetOp = false;
  while (pos < pattern.length) {
    pos = skipExtendedSpace(pattern, pos, extended);
    if (pos >= pattern.length) {
      return { error: "Unclosed character class" };
    }
    const ch = pattern[pos];
    if (ch === "]") {
      if (pendingSetOp) {
        return { error: "Character class set operator missing right-hand side" };
      }
      return { end: pos + 1, jsClass: `${jsClass}]` };
    }
    // Rust regex-syntax class set binary operators: `--` (difference), `&&` (intersection), `~~` (symmetric difference).
    if (
      (ch === "-" && pattern[pos + 1] === "-") ||
      (ch === "&" && pattern[pos + 1] === "&") ||
      (ch === "~" && pattern[pos + 1] === "~")
    ) {
      if (pendingSetOp) {
        return { error: `Unexpected repeated class set operator "${ch}${ch}"` };
      }
      pendingSetOp = true;
      pos += 2;
      continue;
    }
    if (ch === "\\") {
      const esc = parseRustEscape(pattern, pos, true, extended);
      if ("error" in esc) return esc;
      jsClass += esc.jsFragment;
      pendingSetOp = false;
      pos = esc.end;
      continue;
    }
    if (ch === "[") {
      if (pattern[pos + 1] === ":") {
        const posixMatch = pattern.slice(pos).match(/^\[:([^[\]]*):\]/);
        if (posixMatch) {
          const rawName = posixMatch[1];
          const name = rawName.startsWith("^") ? rawName.slice(1) : rawName;
          if (!RUST_POSIX_CLASSES.has(name)) {
            return { error: `Invalid POSIX character class [:${rawName}:]` };
          }
          jsClass += "\\s";
          pendingSetOp = false;
          pos += posixMatch[0].length;
          continue;
        }
      }
      const nested = parseRustCharClass(pattern, pos, extended);
      if ("error" in nested) return nested;
      try {
        new RegExp(nested.jsClass);
      } catch (err) {
        return { error: err instanceof Error ? err.message : String(err) };
      }
      jsClass += "\\w";
      pendingSetOp = false;
      pos = nested.end;
      continue;
    }
    jsClass += ch;
    pendingSetOp = false;
    pos++;
  }
  return { error: "Unclosed character class" };
}

/**
 * Validates a custom OTP regex pattern against Rust `regex::RegexBuilder`
 * syntax (`crates/unisync-core/src/otp.rs`). Returns `null` when valid, or an
 * error message describing why the pattern would fail or be rejected.
 */
export function validateRustOtpRegex(rawPattern: string): string | null {
  const pattern = rawPattern.trim();
  if (!pattern) return "Pattern cannot be empty";
  if (new TextEncoder().encode(pattern).length > MAX_CUSTOM_OTP_PATTERN_BYTES) {
    return `Pattern exceeds ${MAX_CUSTOM_OTP_PATTERN_BYTES} bytes`;
  }

  const scopes: RegexGroupScope[] = [{ kind: "root", extended: false, hasContent: false }];
  const captureNames = new Set<string>();
  let jsOutput = "";
  let pos = 0;
  let lastWasFlagDirective = false;

  while (pos < pattern.length) {
    const scope = scopes[scopes.length - 1];
    const ch = pattern[pos];

    if (scope.extended) {
      const nextPos = skipExtendedSpace(pattern, pos, true);
      if (nextPos !== pos) {
        pos = nextPos;
        continue;
      }
    }

    if (ch === "\\") {
      const esc = parseRustEscape(pattern, pos, false, scope.extended);
      if ("error" in esc) return esc.error;
      jsOutput += esc.jsFragment;
      scope.hasContent = true;
      lastWasFlagDirective = false;
      pos = esc.end;
      continue;
    }

    if (ch === "[") {
      const parsedClass = parseRustCharClass(pattern, pos, scope.extended);
      if ("error" in parsedClass) return parsedClass.error;
      jsOutput += parsedClass.jsClass;
      scope.hasContent = true;
      lastWasFlagDirective = false;
      pos = parsedClass.end;
      continue;
    }

    if (ch === "(") {
      if (pattern[pos + 1] !== "?") {
        scopes.push({ kind: "capture", extended: scope.extended, hasContent: false });
        jsOutput += "(";
        lastWasFlagDirective = false;
        pos++;
        continue;
      }

      if (pos + 2 >= pattern.length) {
        return "Unclosed group";
      }
      const marker = pattern[pos + 2];

      if (marker === ":") {
        scopes.push({ kind: "non_capture", extended: scope.extended, hasContent: false });
        jsOutput += "(?:";
        lastWasFlagDirective = false;
        pos += 3;
        continue;
      }

      if (marker === "=" || marker === "!") {
        return "Lookarounds are not supported by Rust regex";
      }

      if (marker === "<") {
        const next = pattern[pos + 3];
        if (next === "=" || next === "!") {
          return "Lookarounds are not supported by Rust regex";
        }
        const closeAngle = pattern.indexOf(">", pos + 3);
        if (closeAngle === -1) return "Unclosed named capture group";
        const name = pattern.slice(pos + 3, closeAngle);
        if (!RUST_CAPTURE_NAME_RE.test(name)) {
          return `Invalid named capture group "${name}"`;
        }
        if (captureNames.has(name)) {
          return `Duplicate capture group name "${name}"`;
        }
        captureNames.add(name);
        scopes.push({ kind: "named_capture", extended: scope.extended, hasContent: false });
        jsOutput += "(";
        lastWasFlagDirective = false;
        pos = closeAngle + 1;
        continue;
      }

      if (marker === "P") {
        if (pattern[pos + 3] !== "<") {
          return "Unsupported (?P...) syntax; use (?P<name>...) for named captures";
        }
        const closeAngle = pattern.indexOf(">", pos + 4);
        if (closeAngle === -1) return "Unclosed named capture group";
        const name = pattern.slice(pos + 4, closeAngle);
        if (!RUST_CAPTURE_NAME_RE.test(name)) {
          return `Invalid named capture group "${name}"`;
        }
        if (captureNames.has(name)) {
          return `Duplicate capture group name "${name}"`;
        }
        captureNames.add(name);
        scopes.push({ kind: "named_capture", extended: scope.extended, hasContent: false });
        jsOutput += "(";
        lastWasFlagDirective = false;
        pos = closeAngle + 1;
        continue;
      }

      // Inline flag directive `(?flags)` or scoped flag group `(?flags:...)`.
      let fPos = pos + 2;
      const seen = new Set<string>();
      let negated = false;
      let positiveCount = 0;
      let negativeCount = 0;
      let nextExtended = scope.extended;

      while (fPos < pattern.length) {
        const fCh = pattern[fPos];
        if (fCh === ")" || fCh === ":") break;
        if (fCh === "-") {
          if (negated) return "Repeated negation in flag group";
          negated = true;
          fPos++;
          continue;
        }
        if (!RUST_REGEX_FLAGS.has(fCh)) {
          return `Unsupported regex flag "${fCh}"`;
        }
        if (seen.has(fCh)) {
          return `Duplicate flag "${fCh}" in flag group`;
        }
        seen.add(fCh);
        if (negated) {
          negativeCount++;
          if (fCh === "x") nextExtended = false;
        } else {
          positiveCount++;
          if (fCh === "x") nextExtended = true;
        }
        fPos++;
      }

      if (fPos >= pattern.length) {
        return "Unclosed flag group";
      }
      if (negated && negativeCount === 0) {
        return "Flag negation requires at least one flag";
      }
      if (positiveCount === 0 && negativeCount === 0) {
        return "Empty flag group";
      }

      if (pattern[fPos] === ")") {
        scope.extended = nextExtended;
        lastWasFlagDirective = true;
        pos = fPos + 1;
        continue;
      }

      scopes.push({ kind: "scoped_flags", extended: nextExtended, hasContent: false });
      jsOutput += "(?:";
      lastWasFlagDirective = false;
      pos = fPos + 1;
      continue;
    }

    if (ch === ")") {
      if (scopes.length === 1) {
        return "Unmatched closing parenthesis";
      }
      const closed = scopes.pop()!;
      if (closed.kind === "scoped_flags" && !closed.hasContent) {
        return "Scoped flag group cannot be empty";
      }
      if (closed.hasContent) {
        scopes[scopes.length - 1].hasContent = true;
      }
      jsOutput += ")";
      lastWasFlagDirective = false;
      pos++;
      continue;
    }

    if (
      lastWasFlagDirective &&
      (ch === "*" ||
        ch === "+" ||
        ch === "?" ||
        (ch === "{" && /^\{\d+(?:,\d*)?\}/.test(pattern.slice(pos))))
    ) {
      return "Quantifier cannot follow a flag directive";
    }

    jsOutput += ch;
    if (ch !== "|") {
      scope.hasContent = true;
    }
    lastWasFlagDirective = false;
    pos++;
  }

  if (scopes.length > 1) {
    return "Unclosed group";
  }
  if (!scopes[0].hasContent) {
    return "Pattern cannot be empty";
  }

  try {
    new RegExp(jsOutput);
  } catch (err) {
    return err instanceof Error ? err.message : String(err);
  }
  return null;
}

export interface OtpSettingsSectionProps {
  initialConfig?: OtpConfigDto;
  initialStatus?: OtpCaptureStatusDto | null;
  run: Run;
  notify: Notify;
}

export function OtpSettingsSection({
  initialConfig,
  initialStatus = null,
  run,
  notify,
}: OtpSettingsSectionProps) {
  const [config, setConfig] = useState<OtpConfigDto>(initialConfig ?? DEFAULT_OTP_CONFIG);
  const [captureStatus, setCaptureStatus] = useState<OtpCaptureStatusDto | null>(initialStatus);
  const [savingConfig, setSavingConfig] = useState(false);
  const savingConfigRef = useRef(false);
  const configRequestGenRef = useRef(0);
  const mountedRef = useRef(true);

  const [ruleName, setRuleName] = useState("");
  const [rulePattern, setRulePattern] = useState("");
  const [ruleServiceHint, setRuleServiceHint] = useState("");
  const [ruleError, setRuleError] = useState("");

  const [extIdsText, setExtIdsText] = useState(
    () => initialStatus?.native_host_extension_ids.join(", ") ?? "",
  );
  const [registeringHost, setRegisteringHost] = useState(false);
  const [requestingNotif, setRequestingNotif] = useState(false);
  const [nativeHostHint, setNativeHostHint] = useState("");

  const [imapHost, setImapHost] = useState(initialStatus?.imap_summary.host ?? "");
  const [imapPort, setImapPort] = useState(String(initialStatus?.imap_summary.port ?? 993));
  const [imapUser, setImapUser] = useState(initialStatus?.imap_summary.username ?? "");
  const [imapPassword, setImapPassword] = useState("");
  const [imapMailbox, setImapMailbox] = useState(initialStatus?.imap_summary.mailbox ?? "INBOX");
  const [imapUseTls, setImapUseTls] = useState(initialStatus?.imap_summary.use_tls ?? true);
  const [imapUseIdle, setImapUseIdle] = useState(initialStatus?.imap_summary.use_idle ?? true);
  const [imapEnabled, setImapEnabled] = useState(initialStatus?.imap_summary.enabled ?? false);
  const [imapHasSavedPassword, setImapHasSavedPassword] = useState(
    initialStatus?.imap_summary.has_password ?? false,
  );
  const [imapTesting, setImapTesting] = useState(false);
  const [imapSaving, setImapSaving] = useState(false);
  const [imapTestResult, setImapTestResult] = useState<ImapTestResultDto | null>(null);
  const [imapError, setImapError] = useState("");

  const syncFromStatus = useCallback((st: OtpCaptureStatusDto) => {
    setCaptureStatus(st);
    setExtIdsText(st.native_host_extension_ids.join(", "));
    setImapHost(st.imap_summary.host);
    setImapPort(String(st.imap_summary.port || 993));
    setImapUser(st.imap_summary.username);
    setImapMailbox(st.imap_summary.mailbox || "INBOX");
    setImapUseTls(st.imap_summary.use_tls);
    setImapUseIdle(st.imap_summary.use_idle);
    setImapEnabled(st.imap_summary.enabled);
    setImapHasSavedPassword(st.imap_summary.has_password);
    if (st.imap_summary.last_error) {
      setImapError(st.imap_summary.last_error);
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (initialConfig) return;
    let active = true;
    const reqGen = ++configRequestGenRef.current;
    void api.getOtpConfig().then(
      cfg => {
        if (active && reqGen === configRequestGenRef.current) {
          setConfig(cfg);
        }
      },
      () => {},
    );
    return () => {
      active = false;
    };
  }, [initialConfig]);

  useEffect(() => {
    if (initialStatus !== null) return;
    let active = true;
    void api.getOtpCaptureStatus().then(
      st => {
        if (active) syncFromStatus(st);
      },
      () => {},
    );
    return () => {
      active = false;
    };
  }, [initialStatus, syncFromStatus]);

  async function saveConfig(next: OtpConfigDto, message?: string) {
    if (savingConfigRef.current) return false;
    const previousConfig = config;
    const reqGen = ++configRequestGenRef.current;
    savingConfigRef.current = true;
    setSavingConfig(true);
    setConfig(next);
    try {
      const updated = await api.setOtpConfig(next);
      if (mountedRef.current && reqGen === configRequestGenRef.current) {
        setConfig(updated);
      }
      if (message) notify(message);
      void api.getOtpCaptureStatus().then(
        st => {
          if (mountedRef.current) syncFromStatus(st);
        },
        () => {},
      );
      return true;
    } catch (error) {
      if (mountedRef.current && reqGen === configRequestGenRef.current) {
        setConfig(previousConfig);
      }
      notify("Couldn't update OTP settings", String(error));
      void api.getOtpConfig().then(
        recovered => {
          if (mountedRef.current && reqGen === configRequestGenRef.current) {
            setConfig(recovered);
          }
        },
        () => {},
      );
      return false;
    } finally {
      savingConfigRef.current = false;
      if (mountedRef.current) {
        setSavingConfig(false);
      }
    }
  }

  async function addCustomRule() {
    if (savingConfigRef.current) return;
    const name = ruleName.trim();
    const pattern = rulePattern.trim();
    const hint = ruleServiceHint.trim();
    if (!name || !pattern) {
      setRuleError("Enter both a rule name and regex pattern.");
      return;
    }
    if (
      config.custom_rules.length >= MAX_CUSTOM_OTP_RULES ||
      new TextEncoder().encode(pattern).length > MAX_CUSTOM_OTP_PATTERN_BYTES
    ) {
      setRuleError(
        `Use at most ${MAX_CUSTOM_OTP_RULES} rules and ${MAX_CUSTOM_OTP_PATTERN_BYTES} bytes per pattern.`,
      );
      return;
    }
    const validationError = validateRustOtpRegex(pattern);
    if (validationError) {
      setRuleError(`Invalid regex pattern: ${validationError}`);
      return;
    }
    setRuleError("");
    let id = `rule-${globalThis.crypto?.randomUUID?.() ?? `local-${++fallbackRuleId}`}`;
    while (config.custom_rules.some(existing => existing.id === id)) id = `rule-local-${++fallbackRuleId}`;
    const rule: CustomOtpRuleDto = {
      id,
      name,
      pattern,
      service_hint: hint || null,
      enabled: true,
    };
    const next: OtpConfigDto = {
      ...config,
      custom_rules: [...config.custom_rules, rule],
    };
    if (await saveConfig(next, `Added rule "${name}"`)) {
      setRuleName(current => current.trim() === name ? "" : current);
      setRulePattern(current => current.trim() === pattern ? "" : current);
      setRuleServiceHint(current => current.trim() === hint ? "" : current);
    }
  }

  function toggleCustomRule(id: string) {
    const next: OtpConfigDto = {
      ...config,
      custom_rules: config.custom_rules.map(rule =>
        rule.id === id ? { ...rule, enabled: !rule.enabled } : rule,
      ),
    };
    void saveConfig(next);
  }

  function removeCustomRule(id: string) {
    const next: OtpConfigDto = {
      ...config,
      custom_rules: config.custom_rules.filter(rule => rule.id !== id),
    };
    void saveConfig(next, "Custom OTP rule removed");
  }

  function removeSuppressedSender(sender: string) {
    void saveConfig(
      {
        ...config,
        suppressed_senders: config.suppressed_senders.filter(s => s !== sender),
      },
      `Removed "${sender}" from suppressed senders`,
    );
  }

  function removeSuppressedApp(app: string) {
    void saveConfig(
      {
        ...config,
        suppressed_apps: config.suppressed_apps.filter(a => a !== app),
      },
      `Removed "${app}" from suppressed apps`,
    );
  }

  async function handleRequestNotificationAccess() {
    setRequestingNotif(true);
    try {
      const updated = await api.requestNotificationAccess();
      syncFromStatus(updated);
      const isMac = updated.platform === "macos";
      notify(
        updated.notification_access === "allowed"
          ? isMac
            ? "macOS Messages OTP access enabled"
            : "Windows notification access enabled"
          : isMac
            ? "Opened Full Disk Access settings"
            : "Notification access status updated",
        updated.notification_detail,
      );
    } catch (error) {
      notify("Couldn't request notification access", String(error));
    } finally {
      setRequestingNotif(false);
    }
  }

  async function handleRegisterNativeHost() {
    setRegisteringHost(true);
    setNativeHostHint("");
    try {
      const ids = extIdsText
        .split(/[\s,]+/)
        .map(s => s.trim())
        .filter(Boolean);
      const res = await api.registerBrowserNativeHost(ids);
      setNativeHostHint(
        res.warning ||
          `Registered ${res.host_name} for ${res.registered_browsers.join(", ")}.`,
      );
      notify(
        "Browser Native Messaging host registered",
        res.registered_browsers.join(", "),
      );
      await run(async () => {
        const refreshed = await api.getOtpCaptureStatus();
        syncFromStatus(refreshed);
      });
    } catch (error) {
      const msg = String(error);
      setNativeHostHint(msg);
      notify("Couldn't register browser native host", msg);
    } finally {
      setRegisteringHost(false);
    }
  }

  function buildImapPayload(enabledOverride: boolean, clearPassword = false) {
    const parsedPort = Number(imapPort);
    return {
      enabled: enabledOverride,
      host: imapHost.trim(),
      port: Number.isFinite(parsedPort) && parsedPort > 0 ? Math.round(parsedPort) : 993,
      username: imapUser.trim(),
      password: imapPassword.length > 0 ? imapPassword : null,
      clear_password: clearPassword,
      mailbox: imapMailbox.trim() || "INBOX",
      poll_interval_secs: captureStatus?.imap_summary.poll_interval_secs ?? 15,
      use_idle: imapUseIdle,
      use_tls: imapUseTls,
    };
  }

  async function handleTestImap() {
    setImapTesting(true);
    setImapError("");
    setImapTestResult(null);
    try {
      const result = await api.testImapOtp(buildImapPayload(true));
      setImapTestResult(result);
      notify(
        "IMAP connection verified",
        `${result.mailbox} · ${result.unseen_count} unread · IDLE ${result.supports_idle ? "supported" : "polling"}`,
      );
    } catch (error) {
      setImapError(String(error));
    } finally {
      setImapTesting(false);
    }
  }

  async function handleSaveImap(enabledOverride: boolean, clearPassword = false) {
    setImapSaving(true);
    setImapError("");
    try {
      const summary = await api.configureImapOtp(buildImapPayload(enabledOverride, clearPassword));
      setImapEnabled(summary.enabled);
      setImapHasSavedPassword(summary.has_password);
      setImapPassword("");
      notify(
        summary.enabled ? "Local IMAP OTP bridge enabled" : "Local IMAP OTP bridge disabled",
        summary.enabled ? `${summary.host}:${summary.port} (${summary.mailbox})` : undefined,
      );
      const refreshed = await api.getOtpCaptureStatus();
      syncFromStatus(refreshed);
    } catch (error) {
      setImapError(String(error));
      notify("Couldn't update IMAP OTP bridge", String(error));
    } finally {
      setImapSaving(false);
    }
  }

  const notifStatus = captureStatus?.notification_access ?? "unspecified";
  const notifLabel =
    notifStatus === "allowed"
      ? "Active"
      : notifStatus === "denied"
        ? "Denied"
        : notifStatus === "unspecified"
          ? "Needs access"
          : "Unavailable";

  return (
    <section id="settings-otp" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
          <ShieldKeyholeIcon size={16} active color="var(--sig-amber)" aria-hidden="true" />
          <h3>OTP &amp; 2FA Verification Codes</h3>
        </div>
        <span className={`btn xs ${config.enabled ? "em" : ""}`} style={{ cursor: "default" }}>
          {config.enabled ? "Smart OTP on" : "Disabled"}
        </span>
      </div>

      <div className="settings-card">
        <label className="setting-row">
          <span className="setting-label">
            <strong>Enable smart OTP sync</strong>
            <small>Detect ephemeral 2FA codes locally and sync only the code across your Personal Circle.</small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Enable smart OTP sync"
            disabled={savingConfig}
            checked={config.enabled}
            onChange={e => void saveConfig({ ...config, enabled: e.target.checked })}
          />
        </label>

        <label className="setting-row">
          <span className="setting-label">
            <strong>Auto-copy incoming codes</strong>
            <small>Writes incoming codes ephemerally (excluded from Windows Win+V history) alongside the Ambient HUD pill.</small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Auto-copy incoming codes to clipboard"
            disabled={savingConfig || !config.enabled}
            checked={config.auto_copy_incoming}
            onChange={e => void saveConfig({ ...config, auto_copy_incoming: e.target.checked })}
          />
        </label>

        <label className="setting-row">
          <span className="setting-label">
            <strong>Auto-clear clipboard on expiry</strong>
            <small>Clears the OS clipboard when a code expires or is burned — only if it still holds that exact code.</small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Auto-clear clipboard on expiry"
            disabled={savingConfig || !config.enabled}
            checked={config.auto_clear_clipboard_on_expiry}
            onChange={e =>
              void saveConfig({ ...config, auto_clear_clipboard_on_expiry: e.target.checked })
            }
          />
        </label>

        <label className="setting-row">
          <span className="setting-label">
            <strong>Burn after paste across Circle</strong>
            <small>Deletes the verification code from all paired devices right after you paste it.</small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Burn after paste across Circle"
            disabled={savingConfig || !config.enabled}
            checked={config.burn_after_paste}
            onChange={e => void saveConfig({ ...config, burn_after_paste: e.target.checked })}
          />
        </label>

        <label className="setting-row">
          <span className="setting-label">
            <strong>Mask codes by default (screen-share safe)</strong>
            <small>Displays codes as ••• ••• until you click the reveal eye toggle.</small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Mask codes by default"
            disabled={savingConfig || !config.enabled}
            checked={config.mask_by_default}
            onChange={e => void saveConfig({ ...config, mask_by_default: e.target.checked })}
          />
        </label>

        <div className="setting-row">
          <span className="setting-label">
            <strong>Default expiry window</strong>
            <small>Codes are automatically purged when they expire.</small>
          </span>
          <div className="seg" role="group" aria-label="Default OTP expiry">
            {TTL_PRESETS.map(preset => (
              <button
                key={preset.secs}
                type="button"
                className={config.default_ttl_secs === preset.secs ? "on" : ""}
                aria-pressed={config.default_ttl_secs === preset.secs}
                disabled={savingConfig || !config.enabled}
                onClick={() => void saveConfig({ ...config, default_ttl_secs: preset.secs })}
              >
                {preset.label}
              </button>
            ))}
          </div>
        </div>
      </div>

      {/* OS Notification / Messages Bridge & Browser Extension Native Messaging */}
      <div className="settings-card">
        <div className="setting-row">
          <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
            <BellIcon size={14} aria-hidden="true" />
            <strong>
              {captureStatus?.platform === "macos"
                ? "macOS Messages OTP Bridge"
                : captureStatus?.platform === "linux"
                  ? "Desktop OTP Capture Bridge"
                  : "Windows Notification OTP Bridge"}
            </strong>
          </div>
          <span
            className={`btn xs ${notifStatus === "allowed" ? "em" : notifStatus === "denied" ? "rose" : "amb"}`}
            style={{ cursor: "default" }}
          >
            {notifLabel}
          </span>
        </div>
        <small style={{ color: "var(--ink-3)", fontSize: 10.5 }}>
          {captureStatus?.notification_detail ||
            "Watches incoming SMS and email OTP alerts locally without storing raw message bodies."}
        </small>
        {(captureStatus?.platform === "windows" ||
          captureStatus?.platform === "macos" ||
          !captureStatus) &&
          notifStatus !== "allowed" && (
            <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
              <button
                type="button"
                className="btn sm"
                disabled={requestingNotif}
                onClick={() => void handleRequestNotificationAccess()}
              >
                <BellIcon size={13} aria-hidden="true" />
                {requestingNotif
                  ? "Checking access…"
                  : captureStatus?.platform === "macos"
                    ? "Open Full Disk Access Settings"
                    : "Request Notification Access"}
              </button>
            </div>
          )}

        <div className="ws-settings-divider" />

        <div className="setting-row">
          <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
            <GlobeIcon size={14} aria-hidden="true" />
            <strong>Browser Extension Native Messaging</strong>
          </div>
          <span
            className={`btn xs ${captureStatus?.native_host_registered ? "em" : ""}`}
            style={{ cursor: "default" }}
          >
            {captureStatus?.native_host_registered
              ? `Registered (${captureStatus.native_host_browsers.length})`
              : "Not set up"}
          </span>
        </div>
        <small style={{ color: "var(--ink-3)", fontSize: 10.5 }}>
          Registers <code className="mono">org.unisync.host</code> so the UniSync Chrome, Edge, Brave, and Firefox extension autofills active OTPs directly from this desktop app.
        </small>
        <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
          <input
            className="mono" style={{ flex: 1, minWidth: 0 }}
            value={extIdsText}
            onChange={e => setExtIdsText(e.target.value)}
            placeholder="Optional Chromium Extension IDs (comma-separated)"
            aria-label="Chromium Extension IDs"
          />
          <button
            type="button"
            className="btn sm"
            disabled={registeringHost}
            onClick={() => void handleRegisterNativeHost()}
          >
            <ShieldCheckIcon size={13} aria-hidden="true" />
            {registeringHost ? "Registering…" : "Register Host"}
          </button>
        </div>
        {nativeHostHint && <small style={{ color: "var(--ink-3)", fontSize: 10.5 }} role="status">{nativeHostHint}</small>}
      </div>

      {/* Custom Regex Rules & Suppressed Senders */}
      <div className="settings-card">
        <div className="setting-row">
          <strong>Custom OTP extraction rules ({config.custom_rules.length})</strong>
        </div>
        <small style={{ color: "var(--ink-3)", fontSize: 10.5 }}>
          Add custom regex rules with a capture group for regional banks or enterprise SSO formats.
        </small>
        {config.custom_rules.length > 0 && (
          <div className="settings-list">
            {config.custom_rules.map(rule => (
              <div className="dev-row" key={rule.id}>
                <input
                  className="switch"
                  type="checkbox"
                  role="switch"
                  aria-label={`Toggle rule ${rule.name}`}
                  disabled={savingConfig}
                  checked={rule.enabled}
                  onChange={() => toggleCustomRule(rule.id)}
                />
                <div style={{ flex: 1, minWidth: 0 }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                    <strong style={{ fontSize: 11.5 }}>{rule.name}</strong>
                    {rule.service_hint && (
                      <span className="kbd">{rule.service_hint}</span>
                    )}
                  </div>
                  <div className="mono trunc" style={{ fontSize: 9.5, color: "var(--ink-3)" }} title={rule.pattern}>
                    {rule.pattern}
                  </div>
                </div>
                <button
                  type="button"
                  className="btn xs rose icon-only"
                  aria-label={`Remove rule ${rule.name}`}
                  disabled={savingConfig}
                  onClick={() => removeCustomRule(rule.id)}
                >
                  <TrashIcon size={12} />
                </button>
              </div>
            ))}
          </div>
        )}
        <form
          style={{ display: "flex", flexDirection: "column", gap: 8 }}
          onSubmit={e => {
            e.preventDefault();
            void addCustomRule();
          }}
        >
          <div className="ws-field-grid">
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 11, color: "var(--ink-2)" }}>
              <span>Rule name</span>
              <input
                style={{ width: "100%" }}
                value={ruleName}
                onChange={e => setRuleName(e.target.value)}
                placeholder="e.g. Regional Bank"
              />
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 11, color: "var(--ink-2)" }}>
              <span>Service hint (optional)</span>
              <input
                style={{ width: "100%" }}
                value={ruleServiceHint}
                onChange={e => setRuleServiceHint(e.target.value)}
                placeholder="e.g. CommBank"
              />
            </label>
          </div>
          <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
            <input
              className="mono" style={{ flex: 1, minWidth: 0 }}
              value={rulePattern}
              onChange={e => {
                setRulePattern(e.target.value);
                if (ruleError) setRuleError("");
              }}
              placeholder="Regex with capture group, e.g. (?i)netcode[:\s]+(\d{6})"
              aria-label="Custom OTP regex pattern"
            />
            <button
              type="submit"
              className="btn sm"
              disabled={savingConfig || !ruleName.trim() || !rulePattern.trim()}
            >
              <PlusIcon size={13} aria-hidden="true" />
              Add rule
            </button>
          </div>
          {ruleError && (
            <small role="alert" style={{ color: "var(--sig-rose)" }}>
              {ruleError}
            </small>
          )}
        </form>

        {(config.suppressed_senders.length > 0 || config.suppressed_apps.length > 0) && (
          <div style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 6 }}>
            <strong style={{ fontSize: 11 }}>Suppressed senders &amp; apps</strong>
            <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
              {config.suppressed_senders.map(sender => (
                <button
                  type="button"
                  key={`sender:${sender}`}
                  className="btn xs"
                  aria-label={`Unsuppress sender ${sender}`}
                  disabled={savingConfig}
                  onClick={() => removeSuppressedSender(sender)}
                >
                  <span>{sender}</span>
                  <CloseIcon size={11} aria-hidden="true" />
                </button>
              ))}
              {config.suppressed_apps.map(app => (
                <button
                  type="button"
                  key={`app:${app}`}
                  className="btn xs"
                  aria-label={`Unsuppress app ${app}`}
                  disabled={savingConfig}
                  onClick={() => removeSuppressedApp(app)}
                >
                  <span>App: {app}</span>
                  <CloseIcon size={11} aria-hidden="true" />
                </button>
              ))}
            </div>
          </div>
        )}
      </div>

      {/* Optional Local-Only IMAP Email OTP Bridge */}
      <div className="settings-card">
        <div className="setting-row">
          <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
            <MailIcon size={14} aria-hidden="true" />
            <strong>Local IMAP Email OTP Bridge (opt-in)</strong>
          </div>
          <span
            className={`btn xs ${captureStatus?.imap_running ? "em" : ""}`}
            style={{ cursor: "default" }}
          >
            {captureStatus?.imap_running ? "Watching" : imapEnabled ? "Configured" : "Off"}
          </span>
        </div>
        <small style={{ color: "var(--ink-3)", fontSize: 10.5 }}>
          Connects directly over TLS using read-only <code className="mono">BODY.PEEK</code> — unread flags are never touched, zero email bodies are stored or synced, and credentials stay sealed in your OS credential vault.
        </small>

        <form
          style={{ display: "flex", flexDirection: "column", gap: 8 }}
          onSubmit={e => {
            e.preventDefault();
            void handleSaveImap(true);
          }}
        >
          <div className="ws-field-grid">
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 11, color: "var(--ink-2)" }}>
              <span>IMAP Host</span>
              <input
                style={{ width: "100%" }}
                value={imapHost}
                onChange={e => setImapHost(e.target.value)}
                placeholder="imap.gmail.com"
              />
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 11, color: "var(--ink-2)" }}>
              <span>Port</span>
              <input
                className="mono" style={{ flex: 1, minWidth: 0 }}
                type="number"
                min={1}
                max={65535}
                value={imapPort}
                onChange={e => setImapPort(e.target.value)}
              />
            </label>
          </div>
          <div className="ws-field-grid">
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 11, color: "var(--ink-2)" }}>
              <span>Email / Username</span>
              <input
                style={{ width: "100%" }}
                value={imapUser}
                onChange={e => setImapUser(e.target.value)}
                placeholder="you@example.com"
              />
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 11, color: "var(--ink-2)" }}>
              <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                App Password
                {imapHasSavedPassword && (
                  <span className="btn xs em" style={{ height: 17, cursor: "default" }}>
                    <LockIcon size={10} aria-hidden="true" />
                    In OS vault
                  </span>
                )}
              </span>
              <input
                style={{ width: "100%" }}
                type="password"
                autoComplete="off"
                value={imapPassword}
                onChange={e => setImapPassword(e.target.value)}
                placeholder={
                  imapHasSavedPassword
                    ? "Leave blank to keep vaulted password"
                    : "App-specific password"
                }
              />
            </label>
          </div>
          <div className="ws-field-grid">
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 11, color: "var(--ink-2)" }}>
              <span>Mailbox</span>
              <input
                style={{ width: "100%" }}
                value={imapMailbox}
                onChange={e => setImapMailbox(e.target.value)}
                placeholder="INBOX"
              />
            </label>
            <div className="settings-actions-row" style={{ alignSelf: "end", paddingBottom: 4 }}>
              <label className="settings-check-inline">
                <input
                  type="checkbox"
                  checked={imapUseTls}
                  onChange={e => setImapUseTls(e.target.checked)}
                />
                <span>TLS</span>
              </label>
              <label className="settings-check-inline">
                <input
                  type="checkbox"
                  checked={imapUseIdle}
                  onChange={e => setImapUseIdle(e.target.checked)}
                />
                <span>IMAP IDLE</span>
              </label>
            </div>
          </div>

          <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
            <button
              type="button"
              className="btn sm"
              disabled={imapTesting || !imapHost.trim() || !imapUser.trim()}
              onClick={() => void handleTestImap()}
            >
              <RefreshIcon size={13} className={imapTesting ? "aether-spin" : undefined} aria-hidden="true" />
              {imapTesting ? "Testing…" : "Test Connection"}
            </button>
            <button
              type="submit"
              className="btn sm pri"
              disabled={imapSaving || !imapHost.trim() || !imapUser.trim()}
            >
              <CheckIcon size={13} aria-hidden="true" />
              {imapSaving
                ? "Saving…"
                : imapEnabled
                  ? "Save & Restart Bridge"
                  : "Enable IMAP Bridge"}
            </button>
            {imapEnabled && (
              <button
                type="button"
                className="btn sm rose"
                disabled={imapSaving}
                onClick={() => void handleSaveImap(false)}
              >
                Disable Bridge
              </button>
            )}
          </div>

          {imapTestResult && (
            <small style={{ color: "var(--sig-em)", display: "inline-flex", alignItems: "center", gap: 5 }} role="status">
              <CheckIcon size={12} aria-hidden="true" />
              Connected to {imapTestResult.mailbox} ({imapTestResult.unseen_count} unread ·{" "}
              {imapTestResult.supports_idle ? "IDLE ready" : "Polling"})
            </small>
          )}
          {imapError && (
            <small role="alert" style={{ color: "var(--sig-rose)" }}>
              {imapError}
            </small>
          )}
        </form>
      </div>
    </section>
  );
}
