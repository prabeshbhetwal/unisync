import { useCallback, useEffect, useState } from "react";
import {
  Bell,
  Check,
  Chrome,
  KeyRound,
  Lock,
  Mail,
  Plus,
  RefreshCw,
  ShieldCheck,
  Trash2,
  X,
} from "lucide-react";
import { api } from "./api";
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

  // Custom rule draft
  const [ruleName, setRuleName] = useState("");
  const [rulePattern, setRulePattern] = useState("");
  const [ruleServiceHint, setRuleServiceHint] = useState("");
  const [ruleError, setRuleError] = useState("");

  // Browser native host
  const [extIdsText, setExtIdsText] = useState(
    () => initialStatus?.native_host_extension_ids.join(", ") ?? "",
  );
  const [registeringHost, setRegisteringHost] = useState(false);
  const [requestingNotif, setRequestingNotif] = useState(false);
  const [nativeHostHint, setNativeHostHint] = useState("");

  // Local IMAP Email OTP Bridge form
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
    if (initialConfig) return;
    let active = true;
    void api.getOtpConfig().then(
      cfg => {
        if (active) setConfig(cfg);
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
    setSavingConfig(true);
    setConfig(next);
    try {
      const updated = await api.setOtpConfig(next);
      setConfig(updated);
      if (message) notify(message);
      void api.getOtpCaptureStatus().then(syncFromStatus, () => {});
    } catch (error) {
      notify("Couldn’t update OTP settings", String(error));
      void api.getOtpConfig().then(setConfig, () => {});
    } finally {
      setSavingConfig(false);
    }
  }

  function addCustomRule() {
    const name = ruleName.trim();
    const pattern = rulePattern.trim();
    const hint = ruleServiceHint.trim();
    if (!name || !pattern) {
      setRuleError("Enter both a rule name and regex pattern.");
      return;
    }
    try {
      new RegExp(pattern);
    } catch (err) {
      setRuleError(`Invalid regex pattern: ${String(err)}`);
      return;
    }
    setRuleError("");
    const rule: CustomOtpRuleDto = {
      id: `rule-${Date.now().toString(36)}`,
      name,
      pattern,
      service_hint: hint || null,
      enabled: true,
    };
    const next: OtpConfigDto = {
      ...config,
      custom_rules: [...config.custom_rules, rule],
    };
    setRuleName("");
    setRulePattern("");
    setRuleServiceHint("");
    void saveConfig(next, `Added rule “${name}”`);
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
      `Removed “${sender}” from suppressed senders`,
    );
  }

  function removeSuppressedApp(app: string) {
    void saveConfig(
      {
        ...config,
        suppressed_apps: config.suppressed_apps.filter(a => a !== app),
      },
      `Removed “${app}” from suppressed apps`,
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
      notify("Couldn’t request notification access", String(error));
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
      notify("Couldn’t register browser native host", msg);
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
      notify("Couldn’t update IMAP OTP bridge", String(error));
    } finally {
      setImapSaving(false);
    }
  }

  const notifStatus = captureStatus?.notification_access ?? "unspecified";
  const notifPillClass =
    notifStatus === "allowed"
      ? "cached"
      : notifStatus === "denied"
        ? "danger-pill"
        : "paused";
  const notifLabel =
    notifStatus === "allowed"
      ? "Active"
      : notifStatus === "denied"
        ? "Denied"
        : notifStatus === "unspecified"
          ? "Needs access"
          : "Unavailable";

  return (
    <section id="settings-otp" className="section">
      <div className="ws-section-head">
        <h2>
          <KeyRound size={17} aria-hidden="true" />
          OTP &amp; Verification Codes
        </h2>
        <div className="ws-section-meta">
          <span className={config.enabled ? "pill cached" : "pill paused"}>
            {config.enabled ? "Smart OTP on" : "Disabled"}
          </span>
        </div>
      </div>

      <div className="section-body">
        <label className="setting-row">
          <span>
            Enable smart OTP sync
            <small style={{ display: "block" }}>
              Detect ephemeral 2FA codes locally and sync only the code (never full messages) across your Circle.
            </small>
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
          <span>
            Auto-copy incoming codes to clipboard
            <small style={{ display: "block" }}>
              Writes incoming codes ephemerally (excluded from Windows Win+V history) alongside the floating OTP pill.
            </small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Auto-copy incoming codes to clipboard"
            disabled={savingConfig || !config.enabled}
            checked={config.auto_copy_incoming}
            onChange={e =>
              void saveConfig({ ...config, auto_copy_incoming: e.target.checked })
            }
          />
        </label>

        <label className="setting-row">
          <span>
            Auto-clear clipboard on expiry
            <small style={{ display: "block" }}>
              Clears the OS clipboard when a code expires or is burned — only if it still holds that exact code.
            </small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Auto-clear clipboard on expiry"
            disabled={savingConfig || !config.enabled}
            checked={config.auto_clear_clipboard_on_expiry}
            onChange={e =>
              void saveConfig({
                ...config,
                auto_clear_clipboard_on_expiry: e.target.checked,
              })
            }
          />
        </label>

        <label className="setting-row">
          <span>
            Burn after paste across Circle
            <small style={{ display: "block" }}>
              Deletes the verification code from all paired devices right after you paste it.
            </small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Burn after paste across Circle"
            disabled={savingConfig || !config.enabled}
            checked={config.burn_after_paste}
            onChange={e =>
              void saveConfig({ ...config, burn_after_paste: e.target.checked })
            }
          />
        </label>

        <label className="setting-row">
          <span>
            Mask codes by default (screen-share safe)
            <small style={{ display: "block" }}>
              Displays codes as ••• ••• until you click the reveal eye toggle.
            </small>
          </span>
          <input
            className="switch"
            type="checkbox"
            role="switch"
            aria-label="Mask codes by default"
            disabled={savingConfig || !config.enabled}
            checked={config.mask_by_default}
            onChange={e =>
              void saveConfig({ ...config, mask_by_default: e.target.checked })
            }
          />
        </label>

        <div className="setting-row">
          <span>
            Default expiry window
            <small style={{ display: "block" }}>
              Codes are automatically purged when they expire.
            </small>
          </span>
          <div className="segments" role="group" aria-label="Default OTP expiry">
            {TTL_PRESETS.map(preset => (
              <button
                key={preset.secs}
                type="button"
                aria-pressed={config.default_ttl_secs === preset.secs}
                disabled={savingConfig || !config.enabled}
                onClick={() =>
                  void saveConfig({ ...config, default_ttl_secs: preset.secs })
                }
              >
                <span data-text={preset.label}>{preset.label}</span>
              </button>
            ))}
          </div>
        </div>

        {/* OS Notification / Messages OTP Bridge & Browser Extension Native Messaging */}
        <div className="stack ws-settings-divider">
          <div className="setting-row">
            <div className="row">
              <Bell size={15} aria-hidden="true" />
              <strong>
                {captureStatus?.platform === "macos"
                  ? "macOS Messages OTP Bridge"
                  : captureStatus?.platform === "linux"
                    ? "Desktop OTP Capture Bridge"
                    : "Windows Notification OTP Bridge"}
              </strong>
            </div>
            <span className={"pill " + notifPillClass}>{notifLabel}</span>
          </div>
          <small>
            {captureStatus?.notification_detail ||
              "Watches incoming SMS and email OTP alerts locally without storing raw message bodies."}
          </small>
          {(captureStatus?.platform === "windows" ||
            captureStatus?.platform === "macos" ||
            !captureStatus) &&
            notifStatus !== "allowed" && (
              <div className="row wrap-row">
                <button
                  type="button"
                  className="button secondary"
                  disabled={requestingNotif}
                  onClick={() => void handleRequestNotificationAccess()}
                >
                  <Bell size={14} aria-hidden="true" />
                  {requestingNotif
                    ? "Checking access…"
                    : captureStatus?.platform === "macos"
                      ? "Open Full Disk Access Settings"
                      : "Request Notification Access"}
                </button>
              </div>
            )}

          <div className="setting-row" style={{ marginTop: 6 }}>
            <div className="row">
              <Chrome size={15} aria-hidden="true" />
              <strong>Browser Extension Native Messaging</strong>
            </div>
            <span
              className={
                captureStatus?.native_host_registered ? "pill cached" : "pill"
              }
            >
              {captureStatus?.native_host_registered
                ? `Registered (${captureStatus.native_host_browsers.length})`
                : "Not set up"}
            </span>
          </div>
          <small>
            Registers <code className="mono">org.unisync.host</code> so the UniSync Chrome, Edge, Brave, and Firefox extension autofills active OTPs directly from this desktop app.
          </small>
          <div className="row wrap-row">
            <input
              className="grow mono"
              value={extIdsText}
              onChange={e => setExtIdsText(e.target.value)}
              placeholder="Optional Chrome/Edge/Brave Extension ID (32 chars a–p)"
              aria-label="Chromium Extension IDs"
            />
            <button
              type="button"
              className="button secondary"
              disabled={registeringHost}
              onClick={() => void handleRegisterNativeHost()}
            >
              <ShieldCheck size={14} aria-hidden="true" />
              {registeringHost ? "Registering…" : "Register Native Host"}
            </button>
          </div>
          {nativeHostHint && <small role="status">{nativeHostHint}</small>}
        </div>

        {/* Custom Regex / Keyword Rules & Suppressed Senders */}
        <div className="stack ws-settings-divider">
          <strong>Custom OTP extraction rules ({config.custom_rules.length})</strong>
          <small>
            Add custom regex rules with a capture group for regional banks or enterprise SSO formats.
          </small>
          {config.custom_rules.length > 0 && (
            <div className="stack otp-rules-list">
              {config.custom_rules.map(rule => (
                <div className="otp-rule-row" key={rule.id}>
                  <input
                    className="switch"
                    type="checkbox"
                    role="switch"
                    aria-label={`Toggle rule ${rule.name}`}
                    checked={rule.enabled}
                    onChange={() => toggleCustomRule(rule.id)}
                  />
                  <div className="grow overflow">
                    <strong>{rule.name}</strong>
                    {rule.service_hint && (
                      <span className="pill" style={{ marginInlineStart: 6 }}>
                        {rule.service_hint}
                      </span>
                    )}
                    <small className="mono single-line" title={rule.pattern}>
                      {rule.pattern}
                    </small>
                  </div>
                  <button
                    type="button"
                    className="icon-button danger-text"
                    aria-label={`Remove rule ${rule.name}`}
                    onClick={() => removeCustomRule(rule.id)}
                  >
                    <Trash2 size={14} />
                  </button>
                </div>
              ))}
            </div>
          )}
          <form
            className="stack"
            onSubmit={e => {
              e.preventDefault();
              addCustomRule();
            }}
          >
            <div className="ws-field-grid">
              <label>
                Rule name
                <input
                  value={ruleName}
                  onChange={e => setRuleName(e.target.value)}
                  placeholder="e.g. Regional Bank"
                />
              </label>
              <label>
                Service hint (optional)
                <input
                  value={ruleServiceHint}
                  onChange={e => setRuleServiceHint(e.target.value)}
                  placeholder="e.g. CommBank"
                />
              </label>
            </div>
            <div className="row">
              <input
                className="grow mono"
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
                className="button secondary"
                disabled={!ruleName.trim() || !rulePattern.trim()}
              >
                <Plus size={14} aria-hidden="true" />
                Add rule
              </button>
            </div>
            {ruleError && (
              <small role="alert" className="danger-text">
                {ruleError}
              </small>
            )}
          </form>

          {(config.suppressed_senders.length > 0 ||
            config.suppressed_apps.length > 0) && (
            <div className="stack" style={{ marginTop: 4 }}>
              <strong>Suppressed senders &amp; apps</strong>
              <div className="pills wrap-row">
                {config.suppressed_senders.map(sender => (
                  <button
                    type="button"
                    key={`sender:${sender}`}
                    className="pill removable"
                    aria-label={`Unsuppress sender ${sender}`}
                    onClick={() => removeSuppressedSender(sender)}
                  >
                    {sender}
                    <X size={12} aria-hidden="true" />
                  </button>
                ))}
                {config.suppressed_apps.map(app => (
                  <button
                    type="button"
                    key={`app:${app}`}
                    className="pill removable"
                    aria-label={`Unsuppress app ${app}`}
                    onClick={() => removeSuppressedApp(app)}
                  >
                    App: {app}
                    <X size={12} aria-hidden="true" />
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>

        {/* Optional Local-Only IMAP Email OTP Bridge */}
        <div className="stack ws-settings-divider">
          <div className="setting-row">
            <div className="row">
              <Mail size={15} aria-hidden="true" />
              <strong>Local IMAP Email OTP Bridge (opt-in)</strong>
            </div>
            <span
              className={
                captureStatus?.imap_running ? "pill cached" : "pill"
              }
            >
              {captureStatus?.imap_running ? "Watching" : imapEnabled ? "Configured" : "Off"}
            </span>
          </div>
          <small>
            Connects directly over TLS using read-only <code className="mono">BODY.PEEK</code> — unread flags are never touched, zero email bodies are stored or synced, and credentials stay sealed in your OS credential vault.
          </small>

          <form
            className="stack"
            onSubmit={e => {
              e.preventDefault();
              void handleSaveImap(true);
            }}
          >
            <div className="ws-field-grid">
              <label>
                IMAP Host
                <input
                  value={imapHost}
                  onChange={e => setImapHost(e.target.value)}
                  placeholder="imap.gmail.com"
                />
              </label>
              <label>
                Port
                <input
                  type="number"
                  min={1}
                  max={65535}
                  value={imapPort}
                  onChange={e => setImapPort(e.target.value)}
                />
              </label>
            </div>
            <div className="ws-field-grid">
              <label>
                Email / Username
                <input
                  value={imapUser}
                  onChange={e => setImapUser(e.target.value)}
                  placeholder="you@example.com"
                />
              </label>
              <label>
                <span>
                  App Password{" "}
                  {imapHasSavedPassword && (
                    <span className="pill cached" style={{ marginInlineStart: 6 }}>
                      <Lock size={10} aria-hidden="true" />
                      In OS vault
                    </span>
                  )}
                </span>
                <input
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
              <label>
                Mailbox
                <input
                  value={imapMailbox}
                  onChange={e => setImapMailbox(e.target.value)}
                  placeholder="INBOX"
                />
              </label>
              <div className="row wrap-row" style={{ alignSelf: "end", paddingBottom: 4 }}>
                <label className="row">
                  <input
                    type="checkbox"
                    checked={imapUseTls}
                    onChange={e => setImapUseTls(e.target.checked)}
                  />
                  <span>TLS</span>
                </label>
                <label className="row">
                  <input
                    type="checkbox"
                    checked={imapUseIdle}
                    onChange={e => setImapUseIdle(e.target.checked)}
                  />
                  <span>IMAP IDLE</span>
                </label>
              </div>
            </div>

            <div className="row wrap-row">
              <button
                type="button"
                className="button secondary"
                disabled={imapTesting || !imapHost.trim() || !imapUser.trim()}
                onClick={() => void handleTestImap()}
              >
                <RefreshCw
                  size={14}
                  className={imapTesting ? "ws-spin" : undefined}
                  aria-hidden="true"
                />
                {imapTesting ? "Testing…" : "Test Connection"}
              </button>
              <button
                type="submit"
                className="button primary"
                disabled={imapSaving || !imapHost.trim() || !imapUser.trim()}
              >
                <Check size={14} aria-hidden="true" />
                {imapSaving
                  ? "Saving…"
                  : imapEnabled
                    ? "Save & Restart Bridge"
                    : "Enable IMAP Bridge"}
              </button>
              {imapEnabled && (
                <button
                  type="button"
                  className="button ghost danger-text"
                  disabled={imapSaving}
                  onClick={() => void handleSaveImap(false)}
                >
                  Disable Bridge
                </button>
              )}
            </div>

            {imapTestResult && (
              <small className="cached pill" role="status">
                <Check size={12} aria-hidden="true" />
                Connected to {imapTestResult.mailbox} ({imapTestResult.unseen_count} unread ·{" "}
                {imapTestResult.supports_idle ? "IDLE ready" : "Polling"})
              </small>
            )}
            {imapError && (
              <small role="alert" className="danger-text">
                {imapError}
              </small>
            )}
          </form>
        </div>
      </div>
    </section>
  );
}
