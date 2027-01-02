import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "./api";
import { describeError } from "./errors";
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
export interface OtpSettingsSectionProps {
  initialConfig?: OtpConfigDto;
  initialStatus?: OtpCaptureStatusDto | null;
  run: Run;
  notify: Notify;
}

export function OtpSettingsSection({
  initialConfig,
  initialStatus = null,
  run: _run,
  notify,
}: OtpSettingsSectionProps) {
  const [config, setConfig] = useState<OtpConfigDto>(initialConfig ?? DEFAULT_OTP_CONFIG);
  const [captureStatus, setCaptureStatus] = useState<OtpCaptureStatusDto | null>(initialStatus);
  // Until the saved settings are read, the values on screen are only defaults and must not be saved.
  const [configLoaded, setConfigLoaded] = useState(Boolean(initialConfig));
  const [loadError, setLoadError] = useState("");
  const [statusFailed, setStatusFailed] = useState(false);
  const [loadAttempt, setLoadAttempt] = useState(0);
  const [savingConfig, setSavingConfig] = useState(false);
  const locked = savingConfig || !configLoaded;
  const imapEditedRef = useRef(false);
  const savingConfigRef = useRef(false);
  const validatingRuleRef = useRef(false);
  const ruleRevisionRef = useRef(0);
  const [validatingRule, setValidatingRule] = useState(false);
  const configRequestGenRef = useRef(0);
  const mountedRef = useRef(true);

  const [ruleName, setRuleName] = useState("");
  const [rulePattern, setRulePattern] = useState("");
  const [ruleServiceHint, setRuleServiceHint] = useState("");
  const [ruleError, setRuleError] = useState("");

  const [requestingNotif, setRequestingNotif] = useState(false);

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
    setImapEnabled(st.imap_summary.enabled);
    setImapHasSavedPassword(st.imap_summary.has_password);
    // Saving another option refreshes this too; it must not undo account details still being typed.
    if (imapEditedRef.current) return;
    setImapHost(st.imap_summary.host);
    setImapPort(String(st.imap_summary.port || 993));
    setImapUser(st.imap_summary.username);
    setImapMailbox(st.imap_summary.mailbox || "INBOX");
    setImapUseTls(st.imap_summary.use_tls);
    setImapUseIdle(st.imap_summary.use_idle);
  }, []);

  // While email is being watched, keep its running state and last problem current.
  useEffect(() => {
    if (!imapEnabled) return;
    let active = true;
    const timer = window.setInterval(() => {
      void api.getOtpCaptureStatus().then(status => { if (active) setCaptureStatus(status); }, () => {});
    }, 3_000);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [imapEnabled]);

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
          setConfigLoaded(true);
          setLoadError("");
        }
      },
      error => {
        if (active && reqGen === configRequestGenRef.current) setLoadError(describeError(error).message);
      },
    );
    return () => {
      active = false;
    };
  }, [initialConfig, loadAttempt]);

  useEffect(() => {
    if (initialStatus !== null) return;
    let active = true;
    void api.getOtpCaptureStatus().then(
      st => {
        if (active) syncFromStatus(st);
      },
      () => { if (active) setStatusFailed(true); },
    );
    return () => {
      active = false;
    };
  }, [initialStatus, syncFromStatus, loadAttempt]);

  async function saveConfig(next: OtpConfigDto, message?: string) {
    if (savingConfigRef.current || !configLoaded) return false;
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
      notify("Couldn't save the change", describeError(error).message);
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
    if (!configLoaded || savingConfigRef.current || validatingRuleRef.current) return;
    const name = ruleName.trim();
    const pattern = rulePattern.trim();
    const hint = ruleServiceHint.trim();
    if (!name || !pattern) {
      setRuleError("Enter a name and a pattern.");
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
    const revision = ruleRevisionRef.current;
    const configRevision = configRequestGenRef.current;
    validatingRuleRef.current = true;
    setValidatingRule(true);
    try {
      await api.validateOtpRegex(pattern);
    } catch (error) {
      if (mountedRef.current && revision === ruleRevisionRef.current && configRevision === configRequestGenRef.current) {
        setRuleError(`This pattern doesn't work: ${describeError(error).message}`);
      }
      return;
    } finally {
      validatingRuleRef.current = false;
      if (mountedRef.current) setValidatingRule(false);
    }
    if (!mountedRef.current || revision !== ruleRevisionRef.current || configRevision !== configRequestGenRef.current || savingConfigRef.current) return;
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
    void saveConfig(next, "Rule removed");
  }

  function removeSuppressedSender(sender: string) {
    void saveConfig(
      {
        ...config,
        suppressed_senders: config.suppressed_senders.filter(s => s !== sender),
      },
      `Removed "${sender}" from ignored senders`,
    );
  }

  function removeSuppressedApp(app: string) {
    void saveConfig(
      {
        ...config,
        suppressed_apps: config.suppressed_apps.filter(a => a !== app),
      },
      `Removed "${app}" from ignored apps`,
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
            ? "UniSync can read codes from Messages"
            : "UniSync can read codes from notifications"
          : isMac
            ? "Opened Full Disk Access settings"
            : "Access checked",
        updated.notification_detail,
      );
    } catch (error) {
      notify("Couldn't ask for access", describeError(error).message);
    } finally {
      setRequestingNotif(false);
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
        "Email connection works",
        `${result.mailbox} · ${result.unseen_count} unread`,
      );
    } catch (error) {
      setImapError(describeError(error).message);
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
      imapEditedRef.current = false;
      notify(
        summary.enabled ? "Watching your email for codes" : "Stopped watching your email",
        summary.enabled ? `${summary.host}:${summary.port} (${summary.mailbox})` : undefined,
      );
      const refreshed = await api.getOtpCaptureStatus();
      syncFromStatus(refreshed);
    } catch (error) {
      setImapError(describeError(error).message);
      notify("Couldn't save the email settings", describeError(error).message);
    } finally {
      setImapSaving(false);
    }
  }

  const unknownStatus = captureStatus ? null : statusFailed ? "Couldn't check" : "Checking…";
  const notifStatus = captureStatus?.notification_access;
  const notifLabel = unknownStatus ??
    (notifStatus === "allowed"
      ? "On"
      : notifStatus === "denied"
        ? "Not allowed"
        : notifStatus === "unspecified"
          ? "Needs access"
          : "Not available");

  return (
    <section id="settings-otp" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
          <ShieldKeyholeIcon size={16} active color="var(--sig-amber)" aria-hidden="true" />
          <h3>Verification codes</h3>
        </div>
        <span className={`btn xs ${config.enabled ? "em" : ""}`} style={{ cursor: "default" }}>
          {!configLoaded ? (loadError ? "Not loaded" : "Loading…") : config.enabled ? "On" : "Off"}
        </span>
      </div>

      {loadError && !configLoaded && (
        <div className="settings-card" role="alert">
          <strong style={{ fontSize: 12 }}>Couldn&apos;t load your saved settings</strong>
          <small>{loadError} The options below can be changed once they load.</small>
          <button
            type="button"
            className="btn sm"
            style={{ alignSelf: "flex-start" }}
            onClick={() => { setLoadError(""); setLoadAttempt(attempt => attempt + 1); }}
          >
            <RefreshIcon size={12} aria-hidden="true" /> Try again
          </button>
        </div>
      )}

      <div className="settings-card">
        <label className="setting-row">
          <span className="setting-label">
            <strong>Find verification codes</strong>
            <small>Finds sign-in codes on this device and sends only the code to your other devices.</small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Find verification codes"
            disabled={locked}
            checked={config.enabled}
            onChange={e => void saveConfig({ ...config, enabled: e.target.checked })}
          />
        </label>

        <label className="setting-row">
          <span className="setting-label">
            <strong>Auto-copy incoming codes</strong>
            <small>Puts a new code on the clipboard and shows it on screen. {captureStatus?.platform === "windows" ? "It stays out of Windows clipboard history." : ""}</small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Auto-copy incoming codes"
            disabled={locked || !config.enabled}
            checked={config.auto_copy_incoming}
            onChange={e => void saveConfig({ ...config, auto_copy_incoming: e.target.checked })}
          />
        </label>

        <label className="setting-row">
          <span className="setting-label">
            <strong>Clear the clipboard when a code expires</strong>
            <small>Only if the clipboard still holds that code.</small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Clear the clipboard when a code expires"
            disabled={locked || !config.enabled}
            checked={config.auto_clear_clipboard_on_expiry}
            onChange={e =>
              void saveConfig({ ...config, auto_clear_clipboard_on_expiry: e.target.checked })
            }
          />
        </label>

        <label className="setting-row">
          <span className="setting-label">
            <strong>Delete codes after pasting</strong>
            <small>Removes the code from all your devices once you paste it.</small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Delete codes after pasting"
            disabled={locked || !config.enabled}
            checked={config.burn_after_paste}
            onChange={e => void saveConfig({ ...config, burn_after_paste: e.target.checked })}
          />
        </label>

        <label className="setting-row">
          <span className="setting-label">
            <strong>Hide codes until you show them</strong>
            <small>Shows ••• ••• until you choose Show. Use it when you share your screen.</small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Hide codes until you show them"
            disabled={locked || !config.enabled}
            checked={config.mask_by_default}
            onChange={e => void saveConfig({ ...config, mask_by_default: e.target.checked })}
          />
        </label>

        <div className="setting-row">
          <span className="setting-label">
            <strong>Keep codes for</strong>
            <small>Codes are deleted after this time.</small>
          </span>
          <div className="seg" role="group" aria-label="Keep codes for">
            {TTL_PRESETS.map(preset => (
              <button
                key={preset.secs}
                type="button"
                className={config.default_ttl_secs === preset.secs ? "on" : ""}
                aria-pressed={config.default_ttl_secs === preset.secs}
                disabled={locked || !config.enabled}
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
                ? "Codes from Messages"
                : captureStatus?.platform === "linux"
                  ? "Codes from notifications"
                  : "Codes from Windows notifications"}
            </strong>
          </div>
          <span
            className="ws-section-meta"
            style={{ color: notifStatus === "allowed" ? "var(--sig-em)" : notifStatus === "denied" ? "var(--sig-rose)" : undefined }}
          >
            {notifLabel}
          </span>
        </div>
        <small style={{ color: "var(--ink-3)", fontSize: 12 }}>
          {captureStatus?.notification_detail ||
            "Reads codes from incoming alerts on this device. The messages themselves are not saved."}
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
                    ? "Open Full Disk Access settings"
                    : "Allow access to notifications"}
              </button>
            </div>
          )}
      </div>

      {/* Custom Regex Rules & Suppressed Senders */}
      <div className="settings-card">
        <div className="setting-row">
          <strong>Your own rules ({config.custom_rules.length})</strong>
        </div>
        <small style={{ color: "var(--ink-3)", fontSize: 12 }}>
          For codes UniSync misses. Each rule is a regular expression with one group around the code, for people who know them.
        </small>
        {config.custom_rules.length > 0 && (
          <div className="dev-list">
            {config.custom_rules.map(rule => (
              <div className="dev-row" key={rule.id}>
                <input
                  className="switch"
                  type="checkbox"
                  role="switch"
                  aria-label={`Toggle rule ${rule.name}`}
                  disabled={locked}
                  checked={rule.enabled}
                  onChange={() => toggleCustomRule(rule.id)}
                />
                <div style={{ flex: 1, minWidth: 0 }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                    <strong style={{ fontSize: 12 }}>{rule.name}</strong>
                    {rule.service_hint && (
                      <span className="ws-section-meta">{rule.service_hint}</span>
                    )}
                  </div>
                  <div className="mono trunc" style={{ fontSize: 12, color: "var(--ink-3)" }} title={rule.pattern}>
                    {rule.pattern}
                  </div>
                </div>
                <button
                  type="button"
                  className="btn xs icon-only"
                  title="Delete this rule"
                  aria-label={`Delete rule ${rule.name}`}
                  disabled={locked}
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
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12, color: "var(--ink-2)" }}>
              <span>Rule name</span>
              <input
                style={{ width: "100%" }}
                value={ruleName}
                onChange={e => { ++ruleRevisionRef.current; setRuleName(e.target.value); }}
                placeholder="e.g. Regional Bank"
              />
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12, color: "var(--ink-2)" }}>
              <span>Service name (optional)</span>
              <input
                style={{ width: "100%" }}
                value={ruleServiceHint}
                onChange={e => { ++ruleRevisionRef.current; setRuleServiceHint(e.target.value); }}
                placeholder="e.g. CommBank"
              />
            </label>
          </div>
          <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
            <input
              className="mono" style={{ flex: 1, minWidth: 0 }}
              value={rulePattern}
              onChange={e => {
                ++ruleRevisionRef.current;
                setRulePattern(e.target.value);
                if (ruleError) setRuleError("");
              }}
              placeholder="For example (?i)netcode[:\s]+(\d{6})"
              aria-label="Rule pattern"
            />
            <button
              type="submit"
              className="btn sm"
              disabled={locked || validatingRule || !ruleName.trim() || !rulePattern.trim()}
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
            <strong style={{ fontSize: 12 }}>Ignored senders and apps</strong>
            <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
              {config.suppressed_senders.map(sender => (
                <button
                  type="button"
                  key={`sender:${sender}`}
                  className="btn xs"
                  aria-label={`Stop ignoring ${sender}`}
                  disabled={locked}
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
                  aria-label={`Stop ignoring the app ${app}`}
                  disabled={locked}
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
            <strong>Codes from email (IMAP)</strong>
          </div>
          <span
            className="ws-section-meta"
          >
            {captureStatus?.imap_running ? "Watching" : unknownStatus ?? (imapEnabled ? "Set up, not watching" : "Off")}
          </span>
        </div>
        <small style={{ color: "var(--ink-3)", fontSize: 12 }}>
          Connects straight to your mail server to look for codes. Emails stay unread and are not saved or synced. Your password is kept in this computer&apos;s password store.
        </small>

        <form
          style={{ display: "flex", flexDirection: "column", gap: 8 }}
          onSubmit={e => {
            e.preventDefault();
            void handleSaveImap(true);
          }}
        >
          <div className="ws-field-grid">
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12, color: "var(--ink-2)" }}>
              <span>Mail server</span>
              <input
                style={{ width: "100%" }}
                value={imapHost}
                onChange={e => { imapEditedRef.current = true; setImapHost(e.target.value); }}
                placeholder="imap.gmail.com"
              />
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12, color: "var(--ink-2)" }}>
              <span>Port</span>
              <input
                style={{ flex: 1, minWidth: 0 }}
                type="number"
                min={1}
                max={65535}
                value={imapPort}
                onChange={e => { imapEditedRef.current = true; setImapPort(e.target.value); }}
              />
            </label>
          </div>
          <div className="ws-field-grid">
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12, color: "var(--ink-2)" }}>
              <span>Email or username</span>
              <input
                style={{ width: "100%" }}
                value={imapUser}
                onChange={e => { imapEditedRef.current = true; setImapUser(e.target.value); }}
                placeholder="you@example.com"
              />
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12, color: "var(--ink-2)" }}>
              <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                App password
                {imapHasSavedPassword && (
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 4, color: "var(--sig-em)" }}>
                    <LockIcon size={10} aria-hidden="true" />
                    Saved
                  </span>
                )}
              </span>
              <input
                style={{ width: "100%" }}
                type="password"
                autoComplete="off"
                value={imapPassword}
                onChange={e => { imapEditedRef.current = true; setImapPassword(e.target.value); }}
                placeholder={
                  imapHasSavedPassword
                    ? "Leave blank to keep the saved password"
                    : "App-specific password"
                }
              />
            </label>
          </div>
          <div className="ws-field-grid">
            <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12, color: "var(--ink-2)" }}>
              <span>Mailbox</span>
              <input
                style={{ width: "100%" }}
                value={imapMailbox}
                onChange={e => { imapEditedRef.current = true; setImapMailbox(e.target.value); }}
                placeholder="INBOX"
              />
            </label>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignSelf: "end", minHeight: 30, alignItems: "center", fontSize: 12 }}>
              <label style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <input
                  type="checkbox"
                  checked={imapUseTls}
                  onChange={e => { imapEditedRef.current = true; setImapUseTls(e.target.checked); }}
                />
                <span>Secure connection (TLS)</span>
              </label>
              <label style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <input
                  type="checkbox"
                  checked={imapUseIdle}
                  onChange={e => { imapEditedRef.current = true; setImapUseIdle(e.target.checked); }}
                />
                <span>Check instantly</span>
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
              <RefreshIcon size={13} aria-hidden="true" />
              {imapTesting ? "Testing…" : "Test connection"}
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
                  ? "Save"
                  : "Start watching"}
            </button>
            {imapEnabled && (
              <button
                type="button"
                className="btn sm rose"
                disabled={imapSaving}
                onClick={() => void handleSaveImap(false)}
              >
                Stop watching
              </button>
            )}
          </div>

          {imapTestResult && (
            <small style={{ color: "var(--sig-em)", display: "inline-flex", alignItems: "center", gap: 5 }} role="status">
              <CheckIcon size={12} aria-hidden="true" />
              Connected to {imapTestResult.mailbox} ({imapTestResult.unseen_count} unread ·{" "}
              {imapTestResult.supports_idle ? "instant updates" : "checks regularly"})
            </small>
          )}
          {(imapError || captureStatus?.imap_summary.last_error) && (
            <small role="alert" style={{ color: "var(--sig-rose)" }}>
              {imapError || describeError(captureStatus?.imap_summary.last_error).message}
            </small>
          )}
        </form>
      </div>
    </section>
  );
}

export function BrowserExtensionCard({
  initialStatus = null,
  run,
  notify,
}: {
  initialStatus?: OtpCaptureStatusDto | null;
  run: Run;
  notify: Notify;
}) {
  const [captureStatus, setCaptureStatus] = useState<OtpCaptureStatusDto | null>(initialStatus);
  const [statusFailed, setStatusFailed] = useState(false);
  const [extIdsText, setExtIdsText] = useState(
    () => initialStatus?.native_host_extension_ids.join(", ") ?? "",
  );
  const [registeringHost, setRegisteringHost] = useState(false);
  const [nativeHostHint, setNativeHostHint] = useState("");
  const extIdsEditedRef = useRef(false);

  const syncStatus = useCallback((st: OtpCaptureStatusDto | null | undefined) => {
    if (!st) {
      setStatusFailed(true);
      return;
    }
    setCaptureStatus(st);
    setStatusFailed(false);
    if (!extIdsEditedRef.current) setExtIdsText((st.native_host_extension_ids ?? []).join(", "));
  }, []);

  useEffect(() => {
    let active = true;
    void api.getOtpCaptureStatus().then(
      st => {
        if (active) syncStatus(st);
      },
      () => {
        if (active) setStatusFailed(true);
      },
    );
    return () => {
      active = false;
    };
  }, [syncStatus]);

  async function handleRegisterNativeHost() {
    setRegisteringHost(true);
    setNativeHostHint("");
    try {
      const ids = extIdsText
        .split(/[\s,]+/)
        .map(s => s.trim())
        .filter(Boolean);
      const res = await api.registerBrowserNativeHost(ids);
      extIdsEditedRef.current = false;
      setNativeHostHint(
        res.warning ||
          `Connected to ${res.registered_browsers.join(", ")}.`,
      );
      notify(
        "Browser connected",
        res.registered_browsers.join(", "),
      );
      await run(async () => {
        const refreshed = await api.getOtpCaptureStatus();
        syncStatus(refreshed);
      });
    } catch (error) {
      const msg = describeError(error).message;
      setNativeHostHint(msg);
      notify("Couldn't connect the browser", msg);
    } finally {
      setRegisteringHost(false);
    }
  }

  const unknownStatus = captureStatus ? null : statusFailed ? "Unavailable" : "Checking…";

  return (
    <div className="settings-card">
      <div className="setting-row">
        <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
          <GlobeIcon size={14} aria-hidden="true" />
          <strong>Browser extension</strong>
        </div>
        <span className="ws-section-meta">
          {captureStatus?.native_host_registered
            ? `Connected (${captureStatus.native_host_browsers.length})`
            : unknownStatus ?? "Not set up"}
        </span>
      </div>
      <small style={{ color: "var(--ink-3)", fontSize: 12 }}>
        Connects the UniSync extension for Chrome, Edge, Brave and Firefox so it shares clipboard history and verification codes with this app.
      </small>
      <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
        <input
          className="mono"
          style={{ flex: 1, minWidth: 0 }}
          value={extIdsText}
          onChange={e => {
            extIdsEditedRef.current = true;
            setExtIdsText(e.target.value);
          }}
          placeholder="Extension IDs, separated by commas (optional)"
          aria-label="Extension IDs"
        />
        <button
          type="button"
          className="btn sm"
          disabled={registeringHost}
          onClick={() => void handleRegisterNativeHost()}
        >
          <ShieldCheckIcon size={13} aria-hidden="true" />
          {registeringHost ? "Connecting…" : "Connect browsers"}
        </button>
      </div>
      {nativeHostHint && (
        <small style={{ color: "var(--ink-3)", fontSize: 12 }} role="status">
          {nativeHostHint}
        </small>
      )}
    </div>
  );
}
