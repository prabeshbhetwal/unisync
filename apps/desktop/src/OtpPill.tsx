import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Check,
  ChevronLeft,
  ChevronRight,
  ClipboardPaste,
  Copy,
  Eye,
  EyeOff,
  Flame,
  KeyRound,
  ShieldOff,
  X,
} from "lucide-react";
import { api } from "./api";
import { defaults, useAppearance } from "./appearance";
import {
  computeOtpCountdown,
  DEFAULT_OTP_CONFIG,
  formatOtpDisplay,
  otpChannelLabel,
} from "./smart";
import type { Appearance, OtpConfigDto, PasteItemDto } from "./types";

export interface OtpPillCardProps {
  item: PasteItemDto;
  originDeviceName: string;
  autoCopied: boolean;
  masked: boolean;
  nowMs: number;
  index: number;
  total: number;
  busyAction?: "paste" | "copy" | "burn" | "dismiss" | null;
  copiedFeedback?: boolean;
  onToggleMask: () => void;
  onPaste: () => void;
  onCopy: () => void;
  onBurn: () => void;
  onDismiss: () => void;
  onClose: () => void;
  onPrev?: () => void;
  onNext?: () => void;
}

/** Pure, SSR-testable presentation surface for UniSync's always-on-top Floating OTP Pill. */
export function OtpPillCard({
  item,
  originDeviceName,
  autoCopied,
  masked,
  nowMs,
  index,
  total,
  busyAction = null,
  copiedFeedback = false,
  onToggleMask,
  onPaste,
  onCopy,
  onBurn,
  onDismiss,
  onClose,
  onPrev,
  onNext,
}: OtpPillCardProps) {
  const otp = item.otp_info;
  if (!otp) return null;

  const service = otp.service_name || otp.domain_hint || "Verification Code";
  const channel = otpChannelLabel(otp.channel);
  const displayCode = formatOtpDisplay(otp.code, masked);
  const countdown = computeOtpCountdown(item.expires_at_ms, nowMs, item.created_ms);
  const busy = busyAction !== null;

  return (
    <section
      className={"otp-pill-surface" + (countdown.urgent ? " is-urgent" : "")}
      aria-label={`${service} verification code from ${originDeviceName}`}
      data-expired={countdown.expired ? "true" : "false"}
    >
      <header className="otp-pill-head">
        <div className="otp-pill-title">
          <span className="otp-pill-badge" aria-hidden="true">
            <KeyRound size={13} />
          </span>
          <strong className="single-line" title={service}>
            {service}
          </strong>
          <span className="pill otp-channel-pill">{channel}</span>
          <span className="otp-pill-origin single-line" title={`From ${originDeviceName}`}>
            {originDeviceName}
          </span>
        </div>
        <div className="otp-pill-head-right">
          {total > 1 && (
            <div className="otp-pill-pager" role="group" aria-label="Switch active codes">
              <button
                type="button"
                className="icon-button otp-pill-mini-btn"
                aria-label="Previous code"
                onClick={onPrev}
              >
                <ChevronLeft size={13} />
              </button>
              <small className="mono">
                {index + 1}/{total}
              </small>
              <button
                type="button"
                className="icon-button otp-pill-mini-btn"
                aria-label="Next code"
                onClick={onNext}
              >
                <ChevronRight size={13} />
              </button>
            </div>
          )}
          <span
            className={"pill otp-countdown-pill" + (countdown.urgent ? " is-urgent" : "")}
            aria-label={countdown.label}
          >
            {countdown.shortLabel}
          </span>
          <button
            type="button"
            className="icon-button otp-pill-mini-btn"
            aria-label="Close code pill"
            title="Dismiss popup"
            onClick={onClose}
          >
            <X size={14} />
          </button>
        </div>
      </header>

      <div className="otp-pill-code-row">
        <div
          className={"otp-pill-code mono" + (masked ? " is-masked" : "")}
          aria-label={masked ? "Verification code hidden" : `Verification code ${otp.code}`}
          dir="ltr"
        >
          {displayCode}
        </div>
        <div className="otp-pill-code-meta">
          {(autoCopied || copiedFeedback) && (
            <span className="pill cached otp-copied-pill">
              <Check size={11} aria-hidden="true" />
              {copiedFeedback ? "Copied" : "Ready"}
            </span>
          )}
          <button
            type="button"
            className="icon-button otp-pill-mini-btn"
            aria-label={masked ? "Reveal code" : "Mask code"}
            aria-pressed={!masked}
            title={masked ? "Reveal verification code" : "Mask verification code"}
            onClick={onToggleMask}
          >
            {masked ? <Eye size={14} /> : <EyeOff size={14} />}
          </button>
        </div>
      </div>

      <footer className="otp-pill-actions">
        <button
          type="button"
          className="button primary otp-pill-btn"
          disabled={busy || countdown.expired}
          onClick={onPaste}
        >
          <ClipboardPaste size={13} aria-hidden="true" />
          <span>{busyAction === "paste" ? "Pasting…" : "Paste"}</span>
        </button>
        <button
          type="button"
          className="button secondary otp-pill-btn"
          disabled={busy || countdown.expired}
          onClick={onCopy}
        >
          {copiedFeedback ? (
            <Check size={13} aria-hidden="true" />
          ) : (
            <Copy size={13} aria-hidden="true" />
          )}
          <span>{copiedFeedback ? "Copied" : "Copy"}</span>
        </button>
        <button
          type="button"
          className="button ghost danger-text otp-pill-btn"
          disabled={busy}
          title="Burn code across your Device Circle and clear clipboard"
          onClick={onBurn}
        >
          <Flame size={13} aria-hidden="true" />
          <span>Burn</span>
        </button>
        <button
          type="button"
          className="button ghost otp-pill-btn otp-pill-not-otp"
          disabled={busy}
          title="Mark as not a verification code"
          onClick={onDismiss}
        >
          <ShieldOff size={13} aria-hidden="true" />
          <span>Not OTP</span>
        </button>
      </footer>

      <div className="otp-pill-progress-track" aria-hidden="true">
        <div
          className="otp-pill-progress-fill"
          style={{ width: `${Math.round(countdown.progress * 100)}%` }}
        />
      </div>
    </section>
  );
}

interface PillEntry {
  item: PasteItemDto;
  originDeviceName: string;
  autoCopied: boolean;
}

/** Root route rendered when `window.location.search` includes `window=otp-pill`. */
export function OtpPillWindow() {
  const [appearance, setAppearance] = useState<Appearance>(defaults);
  const [config, setConfig] = useState<OtpConfigDto>(DEFAULT_OTP_CONFIG);
  const [entries, setEntries] = useState<PillEntry[]>([]);
  const [activeIndex, setActiveIndex] = useState(0);
  const [maskOverride, setMaskOverride] = useState<Record<string, boolean>>({});
  const [busyAction, setBusyAction] = useState<"paste" | "copy" | "burn" | "dismiss" | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const copyTimer = useRef(0);

  useAppearance(appearance);

  useEffect(() => {
    document.documentElement.dataset.surface = "otp-pill";
    return () => {
      delete document.documentElement.dataset.surface;
      window.clearTimeout(copyTimer.current);
    };
  }, []);

  const refreshActive = useCallback(async () => {
    try {
      const active = await api.listActiveOtps();
      setEntries(prev => {
        const prevMap = new Map(prev.map(entry => [entry.item.id, entry]));
        return active
          .filter(item => Boolean(item.otp_info))
          .map(item => {
            const existing = prevMap.get(item.id);
            return {
              item,
              originDeviceName: existing?.originDeviceName || item.origin_device_name,
              autoCopied: existing?.autoCopied ?? false,
            };
          });
      });
    } catch {
      // Non-fatal in non-Tauri preview
    }
  }, []);

  useEffect(() => {
    void api.getAppearance().then(setAppearance, () => {});
    void api.getOtpConfig().then(setConfig, () => {});
    void refreshActive();
  }, [refreshActive]);

  useEffect(() => {
    const stops = [
      api.onOtpArrival(arrival => {
        setConfig(prev => ({ ...prev, mask_by_default: arrival.mask_by_default }));
        setEntries(prev => [
          {
            item: arrival.item,
            originDeviceName: arrival.origin_device_name || arrival.item.origin_device_name,
            autoCopied: arrival.auto_copied,
          },
          ...prev.filter(entry => entry.item.id !== arrival.item.id),
        ]);
        setActiveIndex(0);
        setNowMs(Date.now());
      }),
      api.onOtpExpired(expired => {
        setEntries(prev => {
          const next = prev.filter(entry => entry.item.id !== expired.item_id);
          if (next.length === 0) {
            void api.hideOtpPill().catch(() => {});
          }
          return next;
        });
      }),
      api.onOtpConfigChanged(nextConfig => {
        setConfig(nextConfig);
      }),
      api.onEngineChanged(() => {
        void refreshActive();
      }),
    ];
    for (const stop of stops) void stop.catch(() => {});
    return () => {
      for (const stop of stops) void stop.then(unlisten => unlisten(), () => {});
    };
  }, [refreshActive]);

  useEffect(() => {
    if (!entries.length) return;
    const interval = window.setInterval(() => {
      const stamp = Date.now();
      setNowMs(stamp);
      setEntries(prev => {
        const remaining = prev.filter(
          entry => !entry.item.expires_at_ms || entry.item.expires_at_ms > stamp,
        );
        if (remaining.length !== prev.length && remaining.length === 0) {
          void api.hideOtpPill().catch(() => {});
        }
        return remaining;
      });
    }, 1000);
    return () => window.clearInterval(interval);
  }, [entries.length]);

  const safeIndex = useMemo(
    () => (entries.length ? Math.min(activeIndex, entries.length - 1) : 0),
    [activeIndex, entries.length],
  );
  const current = entries[safeIndex];

  if (!current) {
    return (
      <main className="otp-pill-host otp-pill-empty">
        <small>No active verification code</small>
      </main>
    );
  }

  const masked = maskOverride[current.item.id] ?? config.mask_by_default;

  async function handlePaste() {
    if (busyAction || !current) return;
    setBusyAction("paste");
    try {
      await api.pasteOtpItem(current.item.id);
    } catch {
      // Clipboard fallback remains active
    } finally {
      setBusyAction(null);
    }
  }

  async function handleCopy() {
    if (busyAction || !current) return;
    setBusyAction("copy");
    try {
      await api.copyOtpItem(current.item.id);
      setCopiedId(current.item.id);
      window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setCopiedId(null), 1500);
    } catch {
      // Non-fatal
    } finally {
      setBusyAction(null);
    }
  }

  async function handleBurn() {
    if (busyAction || !current) return;
    setBusyAction("burn");
    try {
      await api.consumeOtp(current.item.id, true);
      setEntries(prev => {
        const next = prev.filter(e => e.item.id !== current.item.id);
        if (next.length === 0) void api.hideOtpPill().catch(() => {});
        return next;
      });
    } finally {
      setBusyAction(null);
    }
  }

  async function handleDismiss() {
    if (busyAction || !current) return;
    setBusyAction("dismiss");
    try {
      await api.dismissOtp(current.item.id, false);
      setEntries(prev => {
        const next = prev.filter(e => e.item.id !== current.item.id);
        if (next.length === 0) void api.hideOtpPill().catch(() => {});
        return next;
      });
    } finally {
      setBusyAction(null);
    }
  }

  return (
    <main className="otp-pill-host">
      <OtpPillCard
        item={current.item}
        originDeviceName={current.originDeviceName}
        autoCopied={current.autoCopied}
        masked={masked}
        nowMs={nowMs}
        index={safeIndex}
        total={entries.length}
        busyAction={busyAction}
        copiedFeedback={copiedId === current.item.id}
        onToggleMask={() =>
          setMaskOverride(prev => ({
            ...prev,
            [current.item.id]: !masked,
          }))
        }
        onPaste={() => void handlePaste()}
        onCopy={() => void handleCopy()}
        onBurn={() => void handleBurn()}
        onDismiss={() => void handleDismiss()}
        onClose={() => void api.hideOtpPill().catch(() => {})}
        onPrev={() => setActiveIndex(idx => (idx - 1 + entries.length) % entries.length)}
        onNext={() => setActiveIndex(idx => (idx + 1) % entries.length)}
      />
    </main>
  );
}
