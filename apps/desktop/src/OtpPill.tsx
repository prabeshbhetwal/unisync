import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "./api";
import { useSyncedAppearance } from "./appearance";
import { describeError } from "./errors";
import { useOtpMasking } from "./otp-mask";
import { useContentPrivacy } from "./privacy";
import {
  BoltIcon,
  CheckIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  ClipboardIcon,
  CloseIcon,
  CopyIcon,
  EyeIcon,
  EyeOffIcon,
  ForbiddenIcon,
  ShieldKeyholeIcon,
} from "./icons";
import {
  codeCanBeDeleted,
  computeOtpCountdown,
  formatOtpDisplay,
  otpChannelLabel,
} from "./smart";
import type { PasteItemDto } from "./types";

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
  /** Why the last action failed. */
  problem?: string | null;
  onToggleMask: () => void;
  onPaste: () => void;
  onCopy: () => void;
  onBurn: () => void;
  onDismiss: () => void;
  onClose: () => void;
  onPrev?: () => void;
  onNext?: () => void;
}

function renderSplitFlapGroups(code: string): string[][] | null {
  const clean = code.replace(/[\s-]/g, "");
  if (!clean || clean.length > 8) return null;
  const chars = Array.from(clean);
  if (chars.length === 6) return [chars.slice(0, 3), chars.slice(3, 6)];
  if (chars.length === 8) return [chars.slice(0, 4), chars.slice(4, 8)];
  return [chars];
}

/** Pure presentation surface for UniSync Aether v5.1 Split-Flap Floating OTP Pill (Solar Icons). */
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
  problem = null,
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

  const service = otp.service_name || otp.domain_hint || "Verification code";
  const channel = otpChannelLabel(otp.channel);
  const displayCode = formatOtpDisplay(otp.code, masked);
  const flapGroups = masked ? null : renderSplitFlapGroups(otp.code);
  const countdown = computeOtpCountdown(item.expires_at_ms, nowMs, item.created_ms);
  const busy = busyAction !== null;

  return (
    <section
      className={"otp-pill-hud otp-pill-surface" + (countdown.urgent ? " is-urgent" : "")}
      aria-label={`${service} verification code from ${originDeviceName}`}
      data-expired={countdown.expired ? "true" : "false"}
    >
      <header className="otp-pill-head">
        <div className="otp-pill-title">
          <span className="otp-pill-badge" aria-hidden="true">
            <ShieldKeyholeIcon active size={14} color="var(--sig-amber)" />
          </span>
          <strong className="trunc" title={service}>
            {service}
          </strong>
          <span className="pill otp-channel-pill mono">{channel}</span>
          {originDeviceName?.trim() && (
            <span className="otp-pill-origin trunc" title={`From ${originDeviceName}`}>
              {originDeviceName}
            </span>
          )}
        </div>
        <div className="otp-pill-head-right">
          {total > 1 && (
            <div className="otp-pill-pager" role="group" aria-label="Switch active codes">
              <button
                type="button"
                className="btn xs icon-only otp-pill-mini-btn"
                aria-label="Previous code"
                onClick={onPrev}
              >
                <ChevronLeftIcon size={12} />
              </button>
              <small className="mono">
                {index + 1}/{total}
              </small>
              <button
                type="button"
                className="btn xs icon-only otp-pill-mini-btn"
                aria-label="Next code"
                onClick={onNext}
              >
                <ChevronRightIcon size={12} />
              </button>
            </div>
          )}
          <span
            className={"pill otp-countdown-pill mono" + (countdown.urgent ? " is-urgent" : "")}
            aria-label={countdown.label}
          >
            {countdown.shortLabel}
          </span>
          <button
            type="button"
            className="btn xs icon-only otp-pill-mini-btn"
            aria-label="Close code pill"
            title="Hide this code. It stays in your history until it expires"
            onClick={onClose}
          >
            <CloseIcon size={12} />
          </button>
        </div>
      </header>

      <div className="otp-pill-code-row">
        <div
          className={"otp-pill-code mono" + (masked ? " is-masked" : "")}
          aria-label={masked ? "Verification code hidden" : `Verification code ${otp.code}`}
          dir="ltr"
        >
          {flapGroups ? (
            <div className="otp-pill-flaps" style={{ display: "flex", alignItems: "center", gap: 8 }}>
              {flapGroups.map((group, gIdx) => (
                <div key={gIdx} className="flap-grp" style={{ display: "flex", gap: 3 }}>
                  {group.map((ch, cIdx) => (
                    <span key={`${gIdx}-${cIdx}`} className="mini-flap">
                      {ch}
                    </span>
                  ))}
                </div>
              ))}
            </div>
          ) : (
            <span>{displayCode}</span>
          )}
        </div>
        <div className="otp-pill-code-meta">
          {(autoCopied || copiedFeedback) && (
            <span className="pill otp-copied-pill mono">
              <CheckIcon size={11} aria-hidden="true" />
              <span>Copied</span>
            </span>
          )}
          <button
            type="button"
            className="btn xs icon-only otp-pill-mini-btn"
            aria-label={masked ? "Reveal code" : "Mask code"}
            aria-pressed={!masked}
            title={masked ? "Reveal verification code" : "Mask verification code"}
            onClick={onToggleMask}
          >
            {masked ? <EyeIcon size={13} /> : <EyeOffIcon size={13} />}
          </button>
        </div>
      </div>

      <footer className="otp-pill-actions">
        <button
          type="button"
          className="btn sm pri otp-pill-btn"
          disabled={busy || countdown.expired}
          onClick={onPaste}
        >
          <ClipboardIcon size={12} aria-hidden="true" />
          <span>{busyAction === "paste" ? "Pasting…" : "Paste"}</span>
        </button>
        <button
          type="button"
          className="btn sm otp-pill-btn"
          disabled={busy || countdown.expired}
          onClick={onCopy}
        >
          {copiedFeedback ? (
            <CheckIcon size={12} aria-hidden="true" />
          ) : (
            <CopyIcon size={12} aria-hidden="true" />
          )}
          <span>{copiedFeedback ? "Copied" : "Copy"}</span>
        </button>
        {codeCanBeDeleted(item) && (
          <button
            type="button"
            className="btn sm rose otp-pill-btn"
            disabled={busy}
            title="Delete this code on all your devices"
            onClick={onBurn}
          >
            <BoltIcon size={12} aria-hidden="true" />
            <span>{busyAction === "burn" ? "Deleting…" : "Delete"}</span>
          </button>
        )}
        <button
          type="button"
          className="btn sm otp-pill-btn otp-pill-not-otp"
          disabled={busy}
          title="Mark as not a verification code"
          onClick={onDismiss}
        >
          <ForbiddenIcon size={12} aria-hidden="true" />
          <span>Not a code</span>
        </button>
      </footer>

      {problem && <p role="alert" className="otp-pill-problem">{problem}</p>}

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
  const { hidden } = useContentPrivacy();
  const masking = useOtpMasking();
  const [problem, setProblem] = useState<{ itemId: string; text: string } | null>(null);
  const [entries, setEntries] = useState<PillEntry[]>([]);
  const [activeIndex, setActiveIndex] = useState(0);
  const [busyAction, setBusyAction] = useState<"paste" | "copy" | "burn" | "dismiss" | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const copyTimer = useRef(0);

  useSyncedAppearance();

  useEffect(() => {
    document.documentElement.dataset.window = "otp-pill";
    document.documentElement.dataset.surface = "transparent";
    return () => {
      delete document.documentElement.dataset.window;
      delete document.documentElement.dataset.surface;
      window.clearTimeout(copyTimer.current);
    };
  }, []);

  const refreshActive = useCallback(async () => {
    try {
      const active = await api.listActiveOtps();
      setEntries((prev) => {
        const prevMap = new Map(prev.map((entry) => [entry.item.id, entry]));
        return active
          .filter((item) => Boolean(item.otp_info))
          .map((item) => {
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
    void refreshActive();
  }, [refreshActive]);

  useEffect(() => {
    const stops = [
      api.onOtpArrival((arrival) => {
        setEntries((prev) => [
          {
            item: arrival.item,
            originDeviceName: arrival.origin_device_name || arrival.item.origin_device_name,
            autoCopied: arrival.auto_copied,
          },
          ...prev.filter((entry) => entry.item.id !== arrival.item.id),
        ]);
        setActiveIndex(0);
        setNowMs(Date.now());
      }),
      api.onOtpExpired((expired) => {
        setEntries((prev) => {
          const next = prev.filter((entry) => entry.item.id !== expired.item_id);
          if (next.length === 0) {
            void api.hideOtpPill(expired.item_id).catch(() => {});
          }
          return next;
        });
      }),
      api.onEngineChanged(() => {
        void refreshActive();
      }),
    ];
    for (const stop of stops) void stop.catch(() => {});
    return () => {
      for (const stop of stops) void stop.then((unlisten) => unlisten(), () => {});
    };
  }, [refreshActive]);

  useEffect(() => {
    if (!entries.length) return;
    const interval = window.setInterval(() => {
      const stamp = Date.now();
      setNowMs(stamp);
      setEntries((prev) => {
        const remaining = prev.filter(
          (entry) => !entry.item.expires_at_ms || entry.item.expires_at_ms > stamp,
        );
        if (remaining.length === 0) {
          for (const { item } of prev) void api.hideOtpPill(item.id).catch(() => {});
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

  if (hidden) return null;
  if (!current) {
    return (
      <main className="otp-pill-host otp-pill-empty">
        <small className="mono">No active verification code</small>
      </main>
    );
  }

  const masked = masking.isMasked(current.item.id);
  const report = (title: string, error: unknown) =>
    setProblem({ itemId: current.item.id, text: `${title}. ${describeError(error).message}` });

  async function handlePaste() {
    if (busyAction || !current) return;
    setProblem(null);
    setBusyAction("paste");
    try {
      await api.pasteOtpItem(current.item.id);
    } catch (error) {
      report("Couldn't paste", error);
    } finally {
      setBusyAction(null);
    }
  }

  async function handleCopy() {
    if (busyAction || !current) return;
    setProblem(null);
    setBusyAction("copy");
    try {
      await api.copyOtpItem(current.item.id);
      setCopiedId(current.item.id);
      window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setCopiedId(null), 1500);
    } catch (error) {
      report("Couldn't copy", error);
    } finally {
      setBusyAction(null);
    }
  }

  async function handleBurn() {
    if (busyAction || !current) return;
    setProblem(null);
    setBusyAction("burn");
    try {
      if (await api.consumeOtp(current.item.id, true) === false) {
        setProblem({ itemId: current.item.id, text: "The code is still in your history" });
        return;
      }
      setEntries((prev) => {
        const next = prev.filter((e) => e.item.id !== current.item.id);
        if (next.length === 0) void api.hideOtpPill(current.item.id).catch(() => {});
        return next;
      });
    } catch (error) {
      report("Couldn't delete the code", error);
    } finally {
      setBusyAction(null);
    }
  }

  async function handleDismiss() {
    if (busyAction || !current) return;
    setProblem(null);
    setBusyAction("dismiss");
    try {
      await api.dismissOtp(current.item.id, false);
      setEntries((prev) => {
        const next = prev.filter((e) => e.item.id !== current.item.id);
        if (next.length === 0) void api.hideOtpPill(current.item.id).catch(() => {});
        return next;
      });
    } catch (error) {
      report("Couldn't save that", error);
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
        problem={problem?.itemId === current.item.id ? problem.text : null}
        onToggleMask={() => masking.toggle(current.item.id)}
        onPaste={() => void handlePaste()}
        onCopy={() => void handleCopy()}
        onBurn={() => void handleBurn()}
        onDismiss={() => void handleDismiss()}
        onClose={() => void api.hideOtpPill(current.item.id).catch(() => {})}
        onPrev={() => setActiveIndex((idx) => (idx - 1 + entries.length) % entries.length)}
        onNext={() => setActiveIndex((idx) => (idx + 1) % entries.length)}
      />
    </main>
  );
}
