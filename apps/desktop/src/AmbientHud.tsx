import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "./api";
import { useSyncedAppearance } from "./appearance";
import { describeError } from "./errors";
import { useOtpMasking } from "./otp-mask";
import { copyQueueAsOneText, queueInOrder, queueItemTitle, queueExpired, queueOrderLabel, queuePasteNotice } from "./paste-queue";
import { useContentPrivacy } from "./privacy";
import { detectOs, formatShortcut } from "./shortcuts";
import {
  CheckDoubleIcon,
  CheckIcon,
  CloseIcon,
  EyeIcon,
  MoreHorizontalIcon,
  ShieldWarningIcon,
  TeamDiamondMark,
  UndoIcon,
} from "./icons";
import { OtpPillCard } from "./OtpPill";
import type {
  AmbientHudStateDto,
  PasteItemDto,
  PasteStackResultDto,
  PasteStackStateDto,
  TeamArrivalOfferDto,
} from "./types";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
}

// =============================================================================
// SATELLITE 2: 212x34px NON-ACTIVATING FIFO / LIFO PASTE STACK PILL
// =============================================================================

export interface PasteStackHudPillProps {
  stack: PasteStackStateDto;
  /** What to say once the queue has emptied, for a moment. */
  justCompleted?: "finished" | "expired" | null;
  menuPlacement?: "up" | "down";
  onPasteNext: () => void;
  onToggleMode: () => void;
  onUndo: () => void;
  onCopyJoined?: (separator: string) => void;
  onDisarm: () => void;
  /** Why the last action failed. */
  problem?: string | null;
  /** A paste or copy from the queue is still running. */
  busy?: boolean;
}

export function PasteStackHudPill({
  stack,
  justCompleted = null,
  menuPlacement = "up",
  onPasteNext,
  onToggleMode,
  onUndo,
  onCopyJoined,
  onDisarm,
  problem = null,
  busy = false,
}: PasteStackHudPillProps) {
  const [menuOpen, setMenuOpen] = useState(false);

  useEffect(() => {
    if (!stack.armed && stack.items.length === 0) {
      setMenuOpen(false);
    }
  }, [stack.armed, stack.items.length]);

  if (!stack.armed && stack.items.length === 0 && !justCompleted) {
    return null;
  }

  const nextItem = queueInOrder(stack)[0];
  const nextShortcut = formatShortcut(detectOs() === "mac" ? "Ctrl+Shift+V" : "Ctrl+Alt+Shift+V");
  const isMenuOpen = menuOpen && !(justCompleted && stack.items.length === 0);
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
      aria-label="Paste queue"
    >
      <span className="dot accent" aria-hidden="true" />
      {justCompleted && stack.items.length === 0 ? (
        <div style={{ display: "flex", alignItems: "center", gap: 6, flex: 1, minWidth: 0 }}>
          {justCompleted === "finished" && <CheckDoubleIcon active size={13} color="var(--sig-em)" />}
          <span className="trunc" style={{ fontSize: 12, fontWeight: 600, color: justCompleted === "expired" ? "var(--sig-amber)" : "var(--sig-em)" }}>
            {justCompleted === "expired" ? "Those codes have expired" : "Queue finished"}
          </span>
        </div>
      ) : (
        <>
          <div style={{ flex: 1, minWidth: 0 }}>
            <div className="trunc" style={{ fontSize: 12, fontWeight: 600, color: "var(--ink-1)" }}>
              {problem
                ? <span role="alert" title={problem} style={{ color: "var(--sig-rose)" }}>{problem}</span>
                : nextItem
                  ? `${stack.items.length} left · ${queueItemTitle(nextItem)}`
                  : "Copy something to queue it"}
            </div>
          </div>

          <button
            type="button"
            className="btn xs pri"
            disabled={busy || stack.items.length === 0}
            onClick={onPasteNext}
            title={`Paste the next clip (${nextShortcut})`}
          >
            <span>Paste next</span>
          </button>

          {stack.can_undo_last_pop && (
            <button
              type="button"
              className="btn xs icon-only"
              title="Put the last clip back"
              aria-label="Put the last clip back"
              onClick={onUndo}
            >
              <UndoIcon size={11} />
            </button>
          )}

          <div style={{ position: "relative" }}>
              <button
                type="button"
                className="btn xs icon-only"
                title="More queue actions"
                aria-label="More queue actions"
                aria-expanded={isMenuOpen}
                aria-haspopup="menu"
                disabled={busy}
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
                    title={`Now ${queueOrderLabel(stack)}`}
                    onClick={() => {
                      setMenuOpen(false);
                      onToggleMode();
                    }}
                  >
                    <span>Reverse the order</span>
                  </button>
                  {onCopyJoined && stack.items.length > 1 && <>
                  <button
                    type="button"
                    className="dropdown-item"
                    disabled={busy}
                    onClick={() => {
                      setMenuOpen(false);
                      onCopyJoined("\n");
                    }}
                  >
                    <span>Copy all, one per line</span>
                  </button>
                  <button
                    type="button"
                    className="dropdown-item"
                    disabled={busy}
                    onClick={() => {
                      setMenuOpen(false);
                      onCopyJoined("\t");
                    }}
                  >
                    <span>Copy all, split by tabs</span>
                  </button>
                  <button
                    type="button"
                    className="dropdown-item"
                    disabled={busy}
                    onClick={() => {
                      setMenuOpen(false);
                      onCopyJoined(", ");
                    }}
                  >
                    <span>Copy all, split by commas</span>
                  </button>
                  </>}
                </div>
              )}
          </div>

          <button
            type="button"
            className="btn xs icon-only"
            title="Clear the paste queue"
            aria-label="Clear the paste queue"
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
  busy?: boolean;
  /** Why the last reply failed. */
  problem?: string | null;
}

export function TeamArrivalBladeCard({ offer, privacyVeil, onRespond, busy = false, problem = null }: TeamArrivalBladeCardProps) {
  const [expanded, setExpanded] = useState(false);
  const [inspectedSensitive, setInspectedSensitive] = useState(false);
  const [autoAcceptSender, setAutoAcceptSender] = useState(false);
  const [shrunk, setShrunk] = useState(false);
  const [checkedIds, setCheckedIds] = useState<string[]>(() => offer.items.map((it) => it.item_id));

  // CD-15: Hard-suppress rich Team Arrival Blade whenever Privacy Veil is ON!
  if (privacyVeil) return null;

  // Closing the card is not an answer, so it only gets out of the way.
  if (shrunk) {
    return (
      <button
        type="button"
        className="edge-blade ambient-satellite"
        style={{ position: "relative", right: "auto", top: "auto", width: "100%", padding: "7px 10px", textAlign: "left" }}
        aria-label={`Show the offer from ${offer.sender_display_name}`}
        onClick={() => setShrunk(false)}
      >
        <span className="trunc" style={{ fontSize: 12, color: "var(--ink-1)" }}>
          {offer.sender_display_name} · {offer.items.length} item{offer.items.length === 1 ? "" : "s"} waiting · Show
        </span>
      </button>
    );
  }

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
      aria-label={`${offer.sender_display_name} wants to send you clips in ${offer.team_circle_name}`}
    >
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 6 }}>
        <span className="caps" style={{ color: "var(--sig-cyan)", display: "inline-flex", alignItems: "center", gap: 5 }}>
          <TeamDiamondMark size={10} />
          <span>{offer.team_circle_name}</span>
        </span>
        <button
          type="button"
          className="btn xs icon-only"
          aria-label="Shrink offer"
          title="Shrink. The offer keeps waiting for your answer"
          onClick={() => setShrunk(true)}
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
            fontSize: 12,
            background: "var(--sig-cyan-sub)",
            color: "var(--sig-cyan)",
            border: "1px solid var(--sig-cyan-bdr)",
          }}
        >
          {offer.sender_initials}
        </span>
        <div style={{ minWidth: 0, flex: 1 }}>
          <div className="trunc" style={{ fontSize: 12, fontWeight: 600, color: "var(--ink-1)" }}>
            {offer.sender_display_name} · {offer.sender_device_name}
          </div>
          <div className="trunc" style={{ fontSize: 12, color: "var(--ink-2)" }}>
            {offer.items.length} item{offer.items.length === 1 ? "" : "s"} · {formatBytes(offer.total_bytes)}
            {offer.note ? ` · "${offer.note}"` : ""}
          </div>
        </div>
      </div>

      {isRedacted ? (
        <div
          style={{
            padding: "8px 9px",
            borderRadius: 8,
            background: "var(--sig-amber-sub)",
            border: "1px solid var(--sig-amber-bdr)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0, color: "var(--sig-amber)", fontSize: 12 }}>
            <ShieldWarningIcon active size={14} color="var(--sig-amber)" />
            <span className="trunc">May contain private details, so previews are hidden</span>
          </div>
          <button
            type="button"
            className="btn xs amb"
            onClick={() => setInspectedSensitive(true)}
          >
            <EyeIcon size={11} />
            <span>Show</span>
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
                title={blurThis ? "Hidden, may be private" : it.file_name || it.preview_text}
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
                    style={{
                      fontSize: 12,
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
                      : ({ Text: "Text", Url: "Link", Image: "Image", Color: "Color" } as Record<string, string>)[it.primary_type] ?? it.primary_type}
                  </span>
                )}
              </div>
            );
          })}
          {offer.items.length > 3 && <div className="blade-thumb">+{offer.items.length - 3}</div>}
        </div>
      )}

      {expanded && (
        <div className="blade-pick-list" role="group" aria-label="Select items to accept">
          {offer.items.map((it) => {
            const checked = checkedIds.includes(it.item_id);
            const title =
              it.marked_sensitive && !inspectedSensitive
                ? "Hidden, may be private"
                : it.file_name || it.preview_text.replace(/\s+/g, " ").trim() || it.primary_type;
            return (
              <button
                type="button"
                key={it.item_id}
                className="dev-row"
                role="checkbox"
                aria-checked={checked}
                style={{ padding: "5px 7px", width: "100%", textAlign: "left" }}
                onClick={() => toggleItem(it.item_id)}
              >
                <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
                  <span className={`row-chk${checked ? " on" : ""}`} style={{ width: 14, height: 14 }}>
                    {checked && <CheckIcon size={9} />}
                  </span>
                  <span className="trunc" style={{ fontSize: 12, fontWeight: 500, color: "var(--ink-1)" }}>
                    {title}
                  </span>
                </div>
                <span style={{ fontSize: 12, color: "var(--ink-3)", flexShrink: 0 }}>
                  {formatBytes(it.total_size_bytes)}
                </span>
              </button>
            );
          })}
        </div>
      )}

      {problem && <p role="alert" style={{ margin: 0, fontSize: 12, color: "var(--sig-rose)" }}>{problem}</p>}

      <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
        <button
          type="button"
          className="btn sm pri"
          style={{ flex: 1, justifyContent: "center" }}
          disabled={busy || (expanded && selectedCount === 0)}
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
              ? `Accept selected (${selectedCount})`
              : `Accept all (${offer.items.length})`}
          </span>
        </button>
        <button
          type="button"
          className="btn sm"
          onClick={() => setExpanded((v) => !v)}
        >
          {expanded ? "Hide" : "Choose items…"}
        </button>
        <button
          type="button"
          className="btn sm rose"
          disabled={busy}
          onClick={() => onRespond({ dispatchId: offer.dispatch_id, action: "decline" })}
        >
          Decline
        </button>
      </div>

      <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 12, color: "var(--ink-3)", cursor: "pointer" }}>
        <input type="checkbox" checked={autoAcceptSender} onChange={(event) => setAutoAcceptSender(event.target.checked)} />
        <span>Always accept from {offer.sender_display_name} in {offer.team_circle_name}</span>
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
  const masking = useOtpMasking();
  const [problem, setProblem] = useState<{ about: string; text: string } | null>(null);
  const [autoCopiedId, setAutoCopiedId] = useState<string | null>(null);
  const [busyOfferId, setBusyOfferId] = useState<string | null>(null);
  const [activeOtps, setActiveOtps] = useState<PasteItemDto[]>([]);
  const [otpIndex, setOtpIndex] = useState(0);
  const [otpBusy, setOtpBusy] = useState<"paste" | "copy" | "burn" | "dismiss" | null>(null);
  const [otpCopiedId, setOtpCopiedId] = useState<string | null>(null);
  const [pasteStack, setPasteStack] = useState<PasteStackStateDto>(EMPTY_STACK);
  const [stackJustDone, setStackJustDone] = useState<"finished" | "expired" | null>(null);
  const [pendingOffers, setPendingOffers] = useState<TeamArrivalOfferDto[]>([]);
  const [privacyVeil, setPrivacyVeil] = useState(false);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const copyTimer = useRef(0);
  const doneTimer = useRef(0);
  const closedOtpIdsRef = useRef<Set<string>>(new Set());
  const otpRevisionRef = useRef(0);
  const pasteStackRef = useRef<PasteStackStateDto>(EMPTY_STACK);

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
    setActiveOtps(valid.filter((item) => !closedOtpIdsRef.current.has(item.id)));
  }, []);

  const triggerStackJustDone = useCallback((reason: "finished" | "expired" = "finished") => {
    setStackJustDone(reason);
    window.clearTimeout(doneTimer.current);
    doneTimer.current = window.setTimeout(() => setStackJustDone(null), reason === "expired" ? 3000 : 1200);
  }, []);

  const refreshState = useCallback(async () => {
    const revision = ++otpRevisionRef.current;
    try {
      const [otps, stack] = await Promise.all([
        api.listActiveOtps().catch(() => null),
        api.getPasteStackState().catch(() => null),
      ]);
      if (otps && revision === otpRevisionRef.current) applyBackendOtps(otps);
      if (stack) {
        pasteStackRef.current = stack;
        setPasteStack(stack);
      }
    } catch {
      // Non-fatal in non-Tauri preview
    }
  }, [applyBackendOtps]);

  useEffect(() => {
    void refreshState();
  }, [refreshState]);

  useEffect(() => {
    const stops = [
      api.onAmbientHudUpdated((hud: AmbientHudStateDto) => {
        ++otpRevisionRef.current;
        applyBackendOtps(hud.active_otps);
        pasteStackRef.current = hud.paste_stack;
        setPasteStack(hud.paste_stack);
        setPendingOffers(hud.pending_team_offers);
        setPrivacyVeil(hud.privacy_veil);
      }),
      api.onOtpArrival((arrival) => {
        ++otpRevisionRef.current;
        closedOtpIdsRef.current.delete(arrival.item.id);
        if (arrival.auto_copied) setAutoCopiedId(arrival.item.id);
        setActiveOtps((prev) => [arrival.item, ...prev.filter((i) => i.id !== arrival.item.id)]);
        setOtpIndex(0);
        setNowMs(Date.now());
      }),
      api.onOtpExpired((expired) => {
        ++otpRevisionRef.current;
        closedOtpIdsRef.current.add(expired.item_id);
        setActiveOtps((prev) => prev.filter((i) => i.id !== expired.item_id));
      }),
      api.onPasteStackChanged((next) => {
        const prev = pasteStackRef.current;
        pasteStackRef.current = next;
        setPasteStack(next);
        if (prev.items.length > 0 && next.items.length === 0 && !next.armed) {
          triggerStackJustDone(queueExpired(prev, next) ? "expired" : "finished");
        } else if (next.armed || next.items.length > 0) {
          window.clearTimeout(doneTimer.current);
          setStackJustDone(null);
        }
      }),
      api.onPasteStackResult((result) => {
        const notice = queuePasteNotice(result);
        if (notice) setProblem({ about: "queue", text: `${notice.title}. ${notice.detail}` });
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
  }, [applyBackendOtps, refreshState, triggerStackJustDone]);

  // While a paste or copy runs, the queue buttons are off, so no press is lost without a sign.
  const queueBusyRef = useRef(false);
  const [queueBusy, setQueueBusy] = useState(false);
  const withQueue = (task: () => Promise<unknown>) => {
    if (queueBusyRef.current) return;
    queueBusyRef.current = true;
    setQueueBusy(true);
    void task().finally(() => {
      queueBusyRef.current = false;
      setQueueBusy(false);
    });
  };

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

  // The window is only as tall as its cards, and cards grow when their items are listed.
  const stackRef = useRef<HTMLElement>(null);
  useEffect(() => {
    const cards = [...(stackRef.current?.children ?? [])] as HTMLElement[];
    if (!cards.length || typeof ResizeObserver === "undefined") return;
    let sent = 0;
    const report = () => {
      const height = 16 + cards.reduce((sum, card) => sum + card.offsetHeight, 0) + 8 * (cards.length - 1);
      if (height !== sent) void api.resizeAmbientHud(sent = height).catch(() => {});
    };
    const observer = new ResizeObserver(report);
    cards.forEach((card) => observer.observe(card));
    return () => observer.disconnect();
  });

  if (hidden || privacyVeil) return null;
  const showOtp = Boolean(currentOtp);
  const showStack = pasteStack.armed || pasteStack.items.length > 0 || stackJustDone !== null;
  const visibleOffers = pendingOffers.slice(0, 2);
  const remainingOffers = pendingOffers.length - visibleOffers.length;

  const report = (about: string, title: string) => (error: unknown) =>
    setProblem({ about, text: `${title}. ${describeError(error).message}` });
  const problemFor = (about: string) => (problem?.about === about ? problem.text : null);
  const showQueueResult = (result: PasteStackResultDto | null | undefined) => {
    const notice = queuePasteNotice(result);
    if (notice) setProblem({ about: "queue", text: `${notice.title}. ${notice.detail}` });
  };
  const applyStack = (next: PasteStackStateDto | null | undefined) => {
    if (!next) return;
    setProblem(null);
    pasteStackRef.current = next;
    setPasteStack(next);
  };

  const handleOtpPaste = async () => {
    if (otpBusy || !currentOtp) return;
    setProblem(null);
    setOtpBusy("paste");
    try {
      await api.pasteOtpItem(currentOtp.id);
    } catch (error) {
      report(currentOtp.id, "Couldn't paste")(error);
    } finally {
      setOtpBusy(null);
    }
  };

  const handleOtpCopy = async () => {
    if (otpBusy || !currentOtp) return;
    setProblem(null);
    setOtpBusy("copy");
    try {
      await api.copyOtpItem(currentOtp.id);
      setOtpCopiedId(currentOtp.id);
      window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setOtpCopiedId(null), 1500);
    } catch (error) {
      report(currentOtp.id, "Couldn't copy")(error);
    } finally {
      setOtpBusy(null);
    }
  };

  const handleOtpBurn = async () => {
    if (otpBusy || !currentOtp) return;
    setProblem(null);
    setOtpBusy("burn");
    try {
      if (await api.consumeOtp(currentOtp.id, true) === false) {
        setProblem({ about: currentOtp.id, text: "The code is still in your history" });
        return;
      }
      setActiveOtps((prev) => prev.filter((i) => i.id !== currentOtp.id));
    } catch (error) {
      report(currentOtp.id, "Couldn't delete the code")(error);
    } finally {
      setOtpBusy(null);
    }
  };

  const handleOtpDismiss = async () => {
    if (otpBusy || !currentOtp) return;
    setProblem(null);
    setOtpBusy("dismiss");
    try {
      await api.dismissOtp(currentOtp.id, false);
      setActiveOtps((prev) => prev.filter((i) => i.id !== currentOtp.id));
    } catch (error) {
      report(currentOtp.id, "Couldn't save that")(error);
    } finally {
      setOtpBusy(null);
    }
  };

  const handleCopyJoined = async (separator: string) => {
    try {
      const { state } = await copyQueueAsOneText(separator);
      applyStack(state);
    } catch (error) {
      report("queue", "Couldn't join the clips")(error);
    }
  };

  const respondToOffer: TeamArrivalBladeCardProps["onRespond"] = (reply) => {
    if (busyOfferId) return;
    setBusyOfferId(reply.dispatchId);
    setProblem(null);
    void api.respondTeamOffer(reply).then(
      () => setPendingOffers((prev) => prev.filter((offer) => offer.dispatch_id !== reply.dispatchId)),
      report(reply.dispatchId, "Your answer wasn't sent"),
    ).finally(() => setBusyOfferId(null));
  };

  const handleOtpClose = () => {
    if (!currentOtp) return;
    const closedId = currentOtp.id;
    ++otpRevisionRef.current;
    closedOtpIdsRef.current.add(closedId);
    setActiveOtps((prev) => prev.filter((i) => i.id !== closedId));
    void api.hideOtpPill(closedId).catch(() => {});
  };

  return (
    <main
      ref={stackRef}
      className="ambient-hud-stack"
      aria-label="UniSync"
    >
      {showOtp && currentOtp && (
        <OtpPillCard
          item={currentOtp}
          originDeviceName={currentOtp.origin_device_name}
          autoCopied={autoCopiedId === currentOtp.id}
          masked={masking.isMasked(currentOtp.id)}
          problem={problemFor(currentOtp.id)}
          nowMs={nowMs}
          index={safeOtpIndex}
          total={activeOtps.length}
          busyAction={otpBusy}
          copiedFeedback={otpCopiedId === currentOtp.id}
          onToggleMask={() => masking.toggle(currentOtp.id)}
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
          problem={problemFor("queue")}
          busy={queueBusy}
          onPasteNext={() => withQueue(() => api.pasteStackNext(false).then((res) => {
            applyStack(res?.state);
            showQueueResult(res);
            // Nothing pasted means the queue emptied for another reason, already said above.
            if (res?.popped && res.state.items.length === 0 && !res.state.armed) triggerStackJustDone();
          }, report("queue", "Couldn't paste")))}
          onToggleMode={() => {
            void api.setPasteStackMode(pasteStack.mode === "fifo" ? "lifo" : "fifo")
              .then(applyStack, report("queue", "Couldn't reverse the queue"));
          }}
          onUndo={() => void api.undoPasteStackPop().then(applyStack, report("queue", "Couldn't put it back"))}
          onCopyJoined={(sep) => withQueue(() => handleCopyJoined(sep))}
          onDisarm={() => {
            window.clearTimeout(doneTimer.current);
            void api.clearPasteStack().then((next) => {
              applyStack(next ?? EMPTY_STACK);
              setStackJustDone(null);
            }, report("queue", "Couldn't clear the queue"));
          }}
        />
      )}

      {visibleOffers.map((offer) => (
        <TeamArrivalBladeCard
          key={offer.dispatch_id}
          offer={offer}
          privacyVeil={privacyVeil}
          busy={busyOfferId === offer.dispatch_id}
          problem={problemFor(offer.dispatch_id)}
          onRespond={respondToOffer}
        />
      ))}
      {remainingOffers > 0 && (
        <small style={{ color: "var(--ink-2)" }}>
          +{remainingOffers} more {remainingOffers === 1 ? "offer" : "offers"}
        </small>
      )}
    </main>
  );
}
