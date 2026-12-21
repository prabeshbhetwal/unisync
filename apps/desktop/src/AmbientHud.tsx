import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "./api";
import { useSyncedAppearance } from "./appearance";
import { useContentPrivacy } from "./privacy";
import {
  CheckDoubleIcon,
  CheckIcon,
  CloseIcon,
  EyeIcon,
  LayersIcon,
  MoreHorizontalIcon,
  ShieldWarningIcon,
  TeamDiamondMark,
  UndoIcon,
} from "./icons";
import { OtpPillCard } from "./OtpPill";
import { DEFAULT_OTP_CONFIG } from "./smart";
import type {
  AmbientHudStateDto,
  OtpConfigDto,
  PasteItemDto,
  PasteStackStateDto,
  TeamArrivalOfferDto,
} from "./types";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
}

function isMacOs(): boolean {
  return typeof navigator !== "undefined" && /Mac/i.test(navigator.userAgent);
}

// =============================================================================
// SATELLITE 2: 212x34px NON-ACTIVATING FIFO / LIFO PASTE STACK PILL
// =============================================================================

export interface PasteStackHudPillProps {
  stack: PasteStackStateDto;
  justCompleted?: boolean;
  menuPlacement?: "up" | "down";
  onPasteNext: () => void;
  onToggleMode: () => void;
  onUndo: () => void;
  onPasteAllJoined?: (separator: string) => void;
  onDisarm: () => void;
}

export function PasteStackHudPill({
  stack,
  justCompleted = false,
  menuPlacement = "up",
  onPasteNext,
  onToggleMode,
  onUndo,
  onPasteAllJoined,
  onDisarm,
}: PasteStackHudPillProps) {
  const [menuOpen, setMenuOpen] = useState(false);

  useEffect(() => {
    if (stack.items.length <= 1) {
      setMenuOpen(false);
    }
  }, [stack.items.length]);

  if (!stack.armed && stack.items.length === 0 && !justCompleted) {
    return null;
  }

  const nextItem =
    stack.items.length > 0
      ? stack.mode === "fifo"
        ? stack.items[0]
        : stack.items[stack.items.length - 1]
      : null;

  const modeLabel = stack.mode === "fifo" ? "FIFO" : "LIFO";
  const nextShortcut = isMacOs() ? "⌃⇧V" : "Ctrl+Alt+⇧V";
  const isMenuOpen = menuOpen && Boolean(onPasteAllJoined) && stack.items.length > 1;
  const dropdownPositionStyle =
    menuPlacement === "down"
      ? { right: 0, top: "calc(100% + 6px)", bottom: "auto", zIndex: 60 }
      : { right: 0, bottom: "calc(100% + 6px)", top: "auto", zIndex: 60 };

  return (
    <section
      className={"fifo-hud ambient-satellite" + (isMenuOpen ? " is-menu-open" : "")}
      style={{
        position: "relative",
        right: "auto",
        bottom: "auto",
        minWidth: 212,
        width: "100%",
        minHeight: 34,
        zIndex: isMenuOpen ? 60 : undefined,
      }}
      role="status"
      aria-label="Sequential Paste Stack HUD"
    >
      <span className="dot accent" aria-hidden="true" />
      {justCompleted && stack.items.length === 0 ? (
        <div style={{ display: "flex", alignItems: "center", gap: 6, flex: 1, minWidth: 0 }}>
          <CheckDoubleIcon active size={13} color="var(--sig-em)" />
          <span className="mono trunc" style={{ fontSize: 10.5, fontWeight: 620, color: "var(--sig-em)" }}>
            Queue complete · Auto-disarmed
          </span>
        </div>
      ) : (
        <>
          <button
            type="button"
            className="btn xs accent mono"
            style={{ height: 22, padding: "0 6px", fontSize: 9.5 }}
            title="Switch between FIFO and LIFO order"
            onClick={onToggleMode}
          >
            <LayersIcon active size={10} />
            <span>{modeLabel}</span>
            <span>⇄</span>
          </button>

          <div style={{ flex: 1, minWidth: 0 }}>
            <div className="mono trunc" style={{ fontSize: 10.5, fontWeight: 600, color: "var(--ink-1)" }}>
              {nextItem
                ? `[1/${stack.items.length}] ${nextItem.preview_text.replace(/\s+/g, " ").trim()}`
                : `${modeLabel} Armed · Copy to queue`}
            </div>
          </div>

          <button
            type="button"
            className="btn xs pri"
            disabled={stack.items.length === 0}
            onClick={onPasteNext}
            title={`Paste next queued item (${nextShortcut})`}
          >
            <span>Paste Next</span>
          </button>

          {stack.can_undo_last_pop && (
            <button
              type="button"
              className="btn xs icon-only"
              title="Undo Last Pop (re-queue)"
              aria-label="Undo Last Pop"
              onClick={onUndo}
            >
              <UndoIcon size={11} />
            </button>
          )}

          {onPasteAllJoined && stack.items.length > 1 && (
            <div style={{ position: "relative" }}>
              <button
                type="button"
                className="btn xs icon-only"
                title="More queue actions"
                aria-label="More queue actions"
                aria-expanded={isMenuOpen}
                aria-haspopup="menu"
                onClick={() => setMenuOpen((v) => !v)}
              >
                <MoreHorizontalIcon size={11} />
              </button>
              {isMenuOpen && (
                <div
                  className="dropdown-menu"
                  data-placement={menuPlacement}
                  style={dropdownPositionStyle}
                >
                  <button
                    type="button"
                    className="dropdown-item"
                    onClick={() => {
                      setMenuOpen(false);
                      onPasteAllJoined("\n");
                    }}
                  >
                    <span>Paste All Joined (Newline)</span>
                  </button>
                  <button
                    type="button"
                    className="dropdown-item"
                    onClick={() => {
                      setMenuOpen(false);
                      onPasteAllJoined("\t");
                    }}
                  >
                    <span>Paste All Joined (Tab)</span>
                  </button>
                  <button
                    type="button"
                    className="dropdown-item"
                    onClick={() => {
                      setMenuOpen(false);
                      onPasteAllJoined(", ");
                    }}
                  >
                    <span>Paste All Joined (Comma)</span>
                  </button>
                </div>
              )}
            </div>
          )}

          <button
            type="button"
            className="btn xs icon-only"
            title="Disarm Paste Stack"
            aria-label="Disarm Paste Stack"
            onClick={onDisarm}
          >
            <CloseIcon size={11} />
          </button>
        </>
      )}
    </section>
  );
}

// =============================================================================
// SATELLITE 3: VEIL-AWARE AETHER CYAN TEAM ARRIVAL BLADE (CD-15)
// =============================================================================

export interface TeamArrivalBladeCardProps {
  offer: TeamArrivalOfferDto;
  privacyVeil: boolean;
  onRespond: (params: {
    dispatchId: string;
    action: "accept_all" | "accept_subset" | "decline";
    acceptedItemIds?: string[];
    autoAcceptSender?: boolean;
  }) => void;
}

export function TeamArrivalBladeCard({ offer, privacyVeil, onRespond }: TeamArrivalBladeCardProps) {
  const [expanded, setExpanded] = useState(false);
  const [inspectedSensitive, setInspectedSensitive] = useState(false);
  const [autoAcceptSender, setAutoAcceptSender] = useState(false);
  const [checkedIds, setCheckedIds] = useState<string[]>(() => offer.items.map((it) => it.item_id));

  // CD-15: Hard-suppress rich Team Arrival Blade whenever Privacy Veil is ON!
  if (privacyVeil) return null;

  const isRedacted = offer.has_sensitive_items && !inspectedSensitive;
  const selectedCount = checkedIds.length;

  function toggleItem(itemId: string) {
    setCheckedIds((prev) => (prev.includes(itemId) ? prev.filter((id) => id !== itemId) : [...prev, itemId]));
  }

  return (
    <section
      className="edge-blade ambient-satellite"
      style={{ position: "relative", right: "auto", top: "auto", width: "100%" }}
      role="dialog"
      aria-label={`Team Arrival from ${offer.sender_display_name} in ${offer.team_circle_name}`}
    >
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 6 }}>
        <span className="caps" style={{ color: "var(--sig-cyan)", display: "inline-flex", alignItems: "center", gap: 5 }}>
          <TeamDiamondMark size={10} />
          <span>TEAM ARRIVAL · {offer.team_circle_name}</span>
        </span>
        <button
          type="button"
          className="btn xs icon-only"
          aria-label="Decline offer"
          onClick={() => onRespond({ dispatchId: offer.dispatch_id, action: "decline" })}
        >
          <CloseIcon size={11} />
        </button>
      </div>

      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
        <span
          className="avatar-2"
          style={{
            width: 26,
            height: 26,
            fontSize: 10,
            background: "var(--sig-cyan-sub)",
            color: "var(--sig-cyan)",
            border: "1px solid var(--sig-cyan-bdr)",
          }}
        >
          {offer.sender_initials}
        </span>
        <div style={{ minWidth: 0, flex: 1 }}>
          <div className="trunc" style={{ fontSize: 12, fontWeight: 620, color: "var(--ink-1)" }}>
            {offer.sender_display_name} · {offer.sender_device_name}
          </div>
          <div className="mono trunc" style={{ fontSize: 9.5, color: "var(--ink-2)" }}>
            {offer.items.length} item{offer.items.length === 1 ? "" : "s"} · {formatBytes(offer.total_bytes)}
            {offer.note ? ` · "${offer.note}"` : ""}
          </div>
        </div>
      </div>

      {isRedacted ? (
        <div
          style={{
            padding: "8px 9px",
            borderRadius: 9,
            background: "var(--sig-amber-sub)",
            border: "1px solid var(--sig-amber-bdr)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0, color: "var(--sig-amber)", fontSize: 10.5 }}>
            <ShieldWarningIcon active size={14} color="var(--sig-amber)" />
            <span className="trunc">Sensitive item flagged — previews blurred</span>
          </div>
          <button
            type="button"
            className="btn xs amb"
            onClick={() => setInspectedSensitive(true)}
          >
            <EyeIcon size={11} />
            <span>Inspect</span>
          </button>
        </div>
      ) : (
        <div className="blade-thumbs">
          {offer.items.slice(0, 3).map((it) => {
            const blurThis = it.marked_sensitive && !inspectedSensitive;
            return (
              <div
                key={it.item_id}
                className={`blade-thumb${blurThis ? " blurred-sensitive" : ""}`}
                title={blurThis ? "Redacted sensitive item" : it.file_name || it.preview_text}
              >
                {it.thumbnail_data_url ? (
                  <img
                    src={it.thumbnail_data_url}
                    alt=""
                    style={{
                      width: "100%",
                      height: "100%",
                      objectFit: "cover",
                      filter: blurThis ? "blur(10px)" : undefined,
                    }}
                  />
                ) : (
                  <span
                    className="mono"
                    style={{
                      fontSize: 9,
                      color:
                        it.primary_type === "File"
                          ? "var(--sig-rose)"
                          : it.primary_type === "Url"
                            ? "var(--sig-em)"
                            : "var(--ink-2)",
                    }}
                  >
                    {it.primary_type === "File"
                      ? (it.file_name?.split(".").pop()?.toUpperCase().slice(0, 4) || "FILE")
                      : it.primary_type.slice(0, 4).toUpperCase()}
                  </span>
                )}
              </div>
            );
          })}
          <div className="blade-thumb mono" style={{ color: "var(--sig-cyan)" }}>
            {offer.items.length > 3 ? `+${offer.items.length - 3}` : `${offer.items.length}×`}
          </div>
        </div>
      )}

      {expanded && (
        <div className="blade-pick-list" role="group" aria-label="Select items to accept">
          {offer.items.map((it) => {
            const checked = checkedIds.includes(it.item_id);
            const title =
              it.marked_sensitive && !inspectedSensitive
                ? "Redacted Sensitive Item"
                : it.file_name || it.preview_text.replace(/\s+/g, " ").trim() || it.primary_type;
            return (
              <div
                key={it.item_id}
                className="dev-row"
                style={{ padding: "5px 7px", cursor: "pointer" }}
                onClick={() => toggleItem(it.item_id)}
              >
                <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
                  <span className={`row-chk${checked ? " on" : ""}`} style={{ width: 14, height: 14 }}>
                    {checked && <CheckIcon size={9} />}
                  </span>
                  <span className="trunc" style={{ fontSize: 10.5, fontWeight: 560, color: "var(--ink-1)" }}>
                    {title}
                  </span>
                </div>
                <span className="mono" style={{ fontSize: 9, color: "var(--ink-3)", flexShrink: 0 }}>
                  {formatBytes(it.total_size_bytes)}
                </span>
              </div>
            );
          })}
        </div>
      )}

      <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
        <button
          type="button"
          className="btn sm cyan-pri"
          style={{ flex: 1, justifyContent: "center" }}
          disabled={expanded && selectedCount === 0}
          onClick={() =>
            onRespond({
              dispatchId: offer.dispatch_id,
              action: expanded && selectedCount < offer.items.length ? "accept_subset" : "accept_all",
              acceptedItemIds: expanded ? checkedIds : offer.items.map((i) => i.item_id),
              autoAcceptSender,
            })
          }
        >
          <CheckIcon size={11} />
          <span>
            {expanded
              ? `Accept Selected (${selectedCount})`
              : `Accept All (${offer.items.length})`}
          </span>
        </button>
        <button
          type="button"
          className="btn sm"
          onClick={() => setExpanded((v) => !v)}
        >
          {expanded ? "Hide" : "Pick Items…"}
        </button>
        <button
          type="button"
          className="btn sm rose"
          onClick={() => onRespond({ dispatchId: offer.dispatch_id, action: "decline" })}
        >
          Decline
        </button>
      </div>

      <label
        style={{
          display: "flex",
          alignItems: "center",
          gap: 6,
          fontSize: 10,
          color: "var(--ink-3)",
          cursor: "pointer",
        }}
        onClick={() => setAutoAcceptSender((v) => !v)}
      >
        <span className={`row-chk${autoAcceptSender ? " on" : ""}`} style={{ width: 13, height: 13 }}>
          {autoAcceptSender && <CheckIcon size={8} />}
        </span>
        <span>
          Auto-accept from {offer.sender_display_name} in {offer.team_circle_name} (stays in Team Inbox)
        </span>
      </label>
    </section>
  );
}

// =============================================================================
// AMBIENT HUD WINDOW (?window=ambient-hud · Non-Activating 340px Right Stack)
// =============================================================================

const EMPTY_STACK: PasteStackStateDto = {
  armed: false,
  mode: "fifo",
  items: [],
  can_undo_last_pop: false,
  last_popped_item: null,
  last_popped_at_ms: null,
  auto_pop_experimental: false,
};

export function AmbientHudWindow() {
  const { hidden } = useContentPrivacy();
  const [otpConfig, setOtpConfig] = useState<OtpConfigDto>(DEFAULT_OTP_CONFIG);
  const [activeOtps, setActiveOtps] = useState<PasteItemDto[]>([]);
  const [otpIndex, setOtpIndex] = useState(0);
  const [maskOverride, setMaskOverride] = useState<Record<string, boolean>>({});
  const [otpBusy, setOtpBusy] = useState<"paste" | "copy" | "burn" | "dismiss" | null>(null);
  const [otpCopiedId, setOtpCopiedId] = useState<string | null>(null);
  const [pasteStack, setPasteStack] = useState<PasteStackStateDto>(EMPTY_STACK);
  const [stackJustDone, setStackJustDone] = useState(false);
  const [pendingOffers, setPendingOffers] = useState<TeamArrivalOfferDto[]>([]);
  const [privacyVeil, setPrivacyVeil] = useState(false);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const copyTimer = useRef(0);
  const doneTimer = useRef(0);
  const closedOtpIdsRef = useRef<Set<string>>(new Set());
  const refreshGenRef = useRef(0);
  const pasteStackRef = useRef<PasteStackStateDto>(EMPTY_STACK);
  const prevStackJustDoneRef = useRef(false);

  const rememberClosedOtpId = useCallback((id: string) => {
    const closed = closedOtpIdsRef.current;
    closed.delete(id);
    closed.add(id);
    while (closed.size > 64) {
      const oldest = closed.values().next().value;
      if (oldest === undefined) break;
      closed.delete(oldest);
    }
  }, []);

  useSyncedAppearance();

  useEffect(() => {
    document.documentElement.dataset.window = "ambient-hud";
    document.documentElement.dataset.surface = "transparent";
    return () => {
      delete document.documentElement.dataset.window;
      delete document.documentElement.dataset.surface;
      window.clearTimeout(copyTimer.current);
      window.clearTimeout(doneTimer.current);
    };
  }, []);

  const applyBackendOtps = useCallback((rawOtps: PasteItemDto[]) => {
    const valid = rawOtps.filter((item) => Boolean(item.otp_info));
    // Keep dismissed/closed/burned OTP IDs suppressed across otp-expired and stale HUD snapshots;
    // only a genuinely fresh `otp-arrival` removes an ID from `closedOtpIdsRef`.
    setActiveOtps(valid.filter((item) => !closedOtpIdsRef.current.has(item.id)));
  }, []);

  const triggerStackJustDone = useCallback(() => {
    setStackJustDone(true);
    window.clearTimeout(doneTimer.current);
    doneTimer.current = window.setTimeout(() => setStackJustDone(false), 1200);
  }, []);

  const refreshState = useCallback(async () => {
    const genAtStart = refreshGenRef.current;
    try {
      const [otps, stack] = await Promise.all([
        api.listActiveOtps().catch(() => [] as PasteItemDto[]),
        api.getPasteStackState().catch(() => EMPTY_STACK),
      ]);
      if (refreshGenRef.current === genAtStart) {
        applyBackendOtps(otps);
      }
      pasteStackRef.current = stack;
      setPasteStack(stack);
    } catch {
      // Non-fatal in non-Tauri preview
    }
  }, [applyBackendOtps]);

  useEffect(() => {
    void api.getOtpConfig().then(setOtpConfig, () => {});
    void refreshState();
  }, [refreshState]);

  useEffect(() => {
    const stops = [
      api.onAmbientHudUpdated((hud: AmbientHudStateDto) => {
        applyBackendOtps(hud.active_otps);
        pasteStackRef.current = hud.paste_stack;
        setPasteStack(hud.paste_stack);
        setPendingOffers(hud.pending_team_offers);
        setPrivacyVeil(hud.privacy_veil);
        setOtpConfig((prev) => ({ ...prev, mask_by_default: hud.mask_otp_by_default }));
      }),
      api.onOtpArrival((arrival) => {
        refreshGenRef.current += 1;
        closedOtpIdsRef.current.delete(arrival.item.id);
        setOtpConfig((prev) => ({ ...prev, mask_by_default: arrival.mask_by_default }));
        setActiveOtps((prev) => [arrival.item, ...prev.filter((i) => i.id !== arrival.item.id)]);
        setOtpIndex(0);
        setNowMs(Date.now());
      }),
      api.onOtpExpired((expired) => {
        refreshGenRef.current += 1;
        rememberClosedOtpId(expired.item_id);
        setActiveOtps((prev) => prev.filter((i) => i.id !== expired.item_id));
      }),
      api.onOtpConfigChanged(setOtpConfig),
      api.onPasteStackChanged((next) => {
        const prev = pasteStackRef.current;
        pasteStackRef.current = next;
        setPasteStack(next);
        if (prev.items.length > 0 && next.items.length === 0 && !next.armed) {
          triggerStackJustDone();
        } else if (next.armed || next.items.length > 0) {
          window.clearTimeout(doneTimer.current);
          setStackJustDone(false);
        }
      }),
      api.onTeamOfferArrival((offer) => {
        setPendingOffers((prev) => [offer, ...prev.filter((o) => o.dispatch_id !== offer.dispatch_id)]);
      }),
      api.onEngineChanged(() => {
        void refreshState();
      }),
    ];
    for (const s of stops) void s.catch(() => {});
    return () => {
      for (const s of stops) void s.then((u) => u(), () => {});
    };
  }, [applyBackendOtps, refreshState, rememberClosedOtpId, triggerStackJustDone]);

  // Hide the HUD window immediately if stackJustDone finishes with no remaining satellites.
  useEffect(() => {
    const wasJustDone = prevStackJustDoneRef.current;
    prevStackJustDoneRef.current = stackJustDone;
    if (
      wasJustDone &&
      !stackJustDone &&
      !hidden &&
      !privacyVeil &&
      activeOtps.length === 0 &&
      !pasteStack.armed &&
      pasteStack.items.length === 0 &&
      pendingOffers.length === 0
    ) {
      void api.hideOtpPill().catch(() => {});
    }
  }, [
    stackJustDone,
    hidden,
    privacyVeil,
    activeOtps.length,
    pasteStack.armed,
    pasteStack.items.length,
    pendingOffers.length,
  ]);

  // 1Hz OTP countdown & auto-expiry pruning
  useEffect(() => {
    if (!activeOtps.length) return;
    const t = window.setInterval(() => {
      const stamp = Date.now();
      setNowMs(stamp);
      setActiveOtps((prev) =>
        prev.filter((item) => !item.expires_at_ms || item.expires_at_ms > stamp),
      );
    }, 1000);
    return () => window.clearInterval(t);
  }, [activeOtps.length]);

  const safeOtpIndex = useMemo(
    () => (activeOtps.length ? Math.min(otpIndex, activeOtps.length - 1) : 0),
    [otpIndex, activeOtps.length],
  );
  const currentOtp = activeOtps[safeOtpIndex] ?? null;

  if (hidden || privacyVeil) return null;
  const showOtp = Boolean(currentOtp);
  const showStack = pasteStack.armed || pasteStack.items.length > 0 || stackJustDone;
  const visibleOffers = pendingOffers.slice(0, 2);
  const remainingOffers = pendingOffers.length - visibleOffers.length;

  const handleOtpPaste = async () => {
    if (otpBusy || !currentOtp) return;
    setOtpBusy("paste");
    try {
      await api.pasteOtpItem(currentOtp.id);
    } catch {
      // Clipboard fallback remains active
    } finally {
      setOtpBusy(null);
    }
  };

  const handleOtpCopy = async () => {
    if (otpBusy || !currentOtp) return;
    setOtpBusy("copy");
    try {
      await api.copyOtpItem(currentOtp.id);
      setOtpCopiedId(currentOtp.id);
      window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setOtpCopiedId(null), 1500);
    } catch {
      // Non-fatal
    } finally {
      setOtpBusy(null);
    }
  };

  const handleOtpBurn = async () => {
    if (otpBusy || !currentOtp) return;
    const targetId = currentOtp.id;
    refreshGenRef.current += 1;
    rememberClosedOtpId(targetId);
    setOtpBusy("burn");
    try {
      await api.consumeOtp(targetId, true);
      setActiveOtps((prev) => prev.filter((i) => i.id !== targetId));
    } finally {
      setOtpBusy(null);
    }
  };

  const handleOtpDismiss = async () => {
    if (otpBusy || !currentOtp) return;
    const targetId = currentOtp.id;
    refreshGenRef.current += 1;
    rememberClosedOtpId(targetId);
    setOtpBusy("dismiss");
    try {
      await api.dismissOtp(targetId, false);
      setActiveOtps((prev) => prev.filter((i) => i.id !== targetId));
    } finally {
      setOtpBusy(null);
    }
  };

  const handlePasteAllJoined = async (separator: string) => {
    const ordered =
      pasteStack.mode === "fifo" ? pasteStack.items : [...pasteStack.items].reverse();
    const joined = ordered.map((it) => it.preview_text).join(separator);
    try {
      await api.copyValue(joined, null);
      const cleared = await api.clearPasteStack();
      const nextStack = cleared ?? EMPTY_STACK;
      pasteStackRef.current = nextStack;
      setPasteStack(nextStack);
      triggerStackJustDone();
    } catch {
      // Non-fatal
    }
  };

  const handleOtpClose = () => {
    if (!currentOtp) return;
    const closedId = currentOtp.id;
    refreshGenRef.current += 1;
    rememberClosedOtpId(closedId);
    const remainingCount = activeOtps.filter((i) => i.id !== closedId).length;
    setActiveOtps((prev) => prev.filter((i) => i.id !== closedId));
    void api.dismissOtp(closedId, false).catch(() => {});
    if (!showStack && pendingOffers.length === 0 && remainingCount === 0) {
      void api.hideOtpPill(closedId).catch(() => {});
    }
  };

  return (
    <main
      className="ambient-hud-stack"
      aria-label="UniSync Ambient HUD"
    >
      {showOtp && currentOtp && (
        <OtpPillCard
          item={currentOtp}
          originDeviceName={currentOtp.origin_device_name}
          autoCopied={otpConfig.auto_copy_incoming}
          masked={maskOverride[currentOtp.id] ?? otpConfig.mask_by_default}
          nowMs={nowMs}
          index={safeOtpIndex}
          total={activeOtps.length}
          busyAction={otpBusy}
          copiedFeedback={otpCopiedId === currentOtp.id}
          onToggleMask={() =>
            setMaskOverride((prev) => ({
              ...prev,
              [currentOtp.id]: !(maskOverride[currentOtp.id] ?? otpConfig.mask_by_default),
            }))
          }
          onPaste={() => void handleOtpPaste()}
          onCopy={() => void handleOtpCopy()}
          onBurn={() => void handleOtpBurn()}
          onDismiss={() => void handleOtpDismiss()}
          onClose={handleOtpClose}
          onPrev={() => setOtpIndex((idx) => (idx - 1 + activeOtps.length) % activeOtps.length)}
          onNext={() => setOtpIndex((idx) => (idx + 1) % activeOtps.length)}
        />
      )}

      {showStack && (
        <PasteStackHudPill
          stack={pasteStack}
          justCompleted={stackJustDone}
          menuPlacement={!showOtp && visibleOffers.length > 0 ? "down" : "up"}
          onPasteNext={() => {
            void api.pasteStackNext(false).then((res) => {
              if (!res?.state) return;
              pasteStackRef.current = res.state;
              setPasteStack(res.state);
              if (res.state.items.length === 0 && !res.state.armed) {
                triggerStackJustDone();
              }
            });
          }}
          onToggleMode={() => {
            const nextMode = pasteStack.mode === "fifo" ? "lifo" : "fifo";
            void api.setPasteStackMode(nextMode).then((next) => {
              if (!next) return;
              pasteStackRef.current = next;
              setPasteStack(next);
            });
          }}
          onUndo={() => {
            void api.undoPasteStackPop().then((next) => {
              if (!next) return;
              pasteStackRef.current = next;
              setPasteStack(next);
            });
          }}
          onPasteAllJoined={(sep) => void handlePasteAllJoined(sep)}
          onDisarm={() => {
            window.clearTimeout(doneTimer.current);
            void api.clearPasteStack().then(
              (next) => {
                const nextStack = next ?? EMPTY_STACK;
                pasteStackRef.current = nextStack;
                setPasteStack(nextStack);
                setStackJustDone(false);
              },
              () => {
                setStackJustDone(false);
              },
            );
          }}
        />
      )}

      {visibleOffers.map((offer) => (
        <TeamArrivalBladeCard
          key={offer.dispatch_id}
          offer={offer}
          privacyVeil={privacyVeil}
          onRespond={(params) => {
            setPendingOffers((prev) => prev.filter((o) => o.dispatch_id !== params.dispatchId));
            void api.respondTeamOffer(params);
          }}
        />
      ))}
      {remainingOffers > 0 && (
        <small className="mono" style={{ color: "var(--ink-2)" }}>
          +{remainingOffers} more {remainingOffers === 1 ? "offer" : "offers"}
        </small>
      )}
    </main>
  );
}
