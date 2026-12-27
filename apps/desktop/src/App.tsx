import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  api,
  getDeviceTint,
  getDeviceTintSlot,
  screenItemLocally,
} from "./api";
import {
  APPEARANCE_STORAGE_KEY,
  normalizeAppearance,
  readCachedAppearance,
  useAppearance,
  writeCachedAppearance,
} from "./appearance";
import { Brand } from "./brand";
import { ClipContextMenu } from "./ClipContextMenu";
import {
  anchorFromElementRect,
  anchorFromPointer,
  buildClipContextMenuSections,
  getSafeContextMenuHeader,
  isContextMenuKeyboardShortcut,
  isEditableContextTarget,
  isMacCtrlContextClick,
  isMultiSelectModifier,
  resolveContextMenuTarget,
  resolveFocusedClipId,
  type ClipContextActionId,
  type ClipContextMenuAnchor,
  type ContextMenuEntry,
  type ContextMenuTrigger,
} from "./clip-context-menu";
import {
  CodePreview,
  colorContrast,
  colorValues,
  copyValue,
  fileName,
  formatSize,
  imageDetails,
  kindOf,
  linkDetails,
  OtpCountdownBadge,
  RichPreview,
  textStats,
  timeAgo,
} from "./clips";
import {
  reconcileFocusMainItem,
  resolveClipSpace,
  useHistory,
  type FocusMainItemFiltersState,
  type PendingRemoval,
} from "./history";
import {
  AUTO_LOAD_THRESHOLD_PX,
  captureScrollAnchors,
  computeRestoredScrollTop,
  formatSelectToggleLabel,
  getHistoryFooterView,
  isNearBottom,
  needsShortListFill,
  SCROLL_ANCHOR_TOP_EPSILON_PX,
  shouldPrefetchForKeyboard,
  type HistoryFooterView,
  type ScrollAnchor,
  type VisibleRowRect,
} from "./history-paging";
import {
  AlertTriangleIcon,
  ArrowRightIcon,
  BoltIcon,
  CheckDoubleIcon,
  CheckIcon,
  ChevronDownIcon,
  ClipboardIcon,
  ClockIcon,
  CloseIcon,
  CodeIcon,
  CopyIcon,
  DocumentTextIcon,
  DownloadIcon,
  EditIcon,
  ExternalLinkIcon,
  EyeIcon,
  EyeOffIcon,
  FileIcon,
  FolderIcon,
  ForbiddenIcon,
  HardDriveIcon,
  ImageIcon,
  LayersIcon,
  LinkIcon,
  LockIcon,
  PaletteIcon,
  PinIcon,
  PlatformIcon,
  PlugIcon,
  PlusIcon,
  RadarIcon,
  RefreshIcon,
  ScannerIcon,
  SearchIcon,
  SendIcon,
  SettingsIcon,
  ShieldCheckIcon,
  ShieldKeyholeIcon,
  ShieldWarningIcon,
  SpaceGlyph,
  SwapIcon,
  TagIcon,
  TeamDiamondMark,
  TrashIcon,
  UploadIcon,
} from "./icons";
import { InlineImagePreview } from "./InlineImagePreview";
import { VerificationMotif } from "./motif";
import { useContentPrivacy } from "./privacy";
import { isPrivacyShortcut, PrivacyToggle } from "./PrivacyToggle";
import { useUpgradeGuide } from "./UpgradeGuide";
import { computeBlake3DisplayHash, computeDeliveryReceipt } from "./receipts";
import {
  ConfirmModal,
  PairDeviceModal,
  PairingRequestDialog,
  peerPresenceSummary,
  SettingsModal,
  sortCirclePeers,
  sortNearbyPeers,
  type SettingsTabId,
} from "./SettingsModal";
import {
  computeOtpCountdown,
  DEFAULT_OTP_CONFIG,
  formatOtpDisplay,
  hasRichFormatting,
  inspectJsonText,
  otpChannelLabel,
  parseJwtEntity,
} from "./smart";
import { formatColorModes, stripTrackingParams } from "./smart-actions";
import { TeamDispatchStudio } from "./TeamDispatchStudio";
import { TeamInbox } from "./TeamInbox";
import { listen } from "@tauri-apps/api/event";
import { TeamCircleModal, TeamsArea } from "./TeamPopover";
import { TeamRequestDialog, emptyActivity, getTeamActivity } from "./TeamRequests";
import type {
  Appearance,
  Arrival,
  ClipKind,
  DiscoveredPeerDto,
  PeerDto,
  FileTransferDto,
  HotkeyPrefsDto,
  OtpConfigDto,
  PasteItemDto,
  PasteStackStateDto,
  PluginDto,
  SpaceId,
  SpaceScope,
  SpacesStateDto,
  StatusDto,
  TeamArrivalOfferDto,
  TeamCircleDto,
  TeamDispatchBatchReceiptDto,
  TeamInboxBundleDto,
  UpdateCheckDto,
  UpdateProgressDto,
} from "./types";

type Notify = (title: string, detail?: string) => void;
type Run = (task: () => Promise<unknown>, success?: string) => Promise<boolean>;
type ToastTone = "info" | "em" | "cyan" | "amb" | "error";
interface Toast {
  id: number;
  title: string;
  detail?: string;
  arrival?: Arrival;
  tone: ToastTone;
  actionLabel?: string;
  onAction?: () => void;
}
interface Confirmation {
  title: string;
  description: string;
  action?: string;
  confirm: () => void;
}
interface MainClipContextMenuState {
  mode: "single" | "multi";
  targetIds: string[];
  primaryId: string;
  anchor: ClipContextMenuAnchor;
  trigger: ContextMenuTrigger;
  restoreFocusEl: HTMLElement | null;
}
type ContentFilterId = "all" | "otp" | "image" | "link" | "code" | "file" | "color" | "text" | "pinned";

const IS_MAC = typeof navigator !== "undefined" && /Mac/i.test(navigator.platform || navigator.userAgent);
const IS_LINUX = typeof navigator !== "undefined" && /Linux/i.test(navigator.userAgent) && !/Android/i.test(navigator.userAgent);
const SEARCH_KBD = IS_MAC ? "⌘K" : "Ctrl+K";
const STACK_KBD = IS_MAC ? "⌥⇧V" : "Alt+Shift+V";
const SHELF_KBD = IS_MAC ? "⌘⇧V" : IS_LINUX ? "Super+Shift+V" : "Ctrl+Shift+V";
const TEAM_KBD = IS_MAC ? "⌘⇧S" : "Ctrl+Shift+S";
const LOAD_STACK_KBD = IS_MAC ? "⌘⇧E" : "Ctrl+Shift+E";
const SPACE_KBD = IS_MAC ? "⌘`" : "Ctrl+`";
const DISMISSED_UPDATE_KEY = "unisync.dismissed_update";
const WHISPER_KEY = "unisync.v5.day1_whisper_dismissed";

export function shouldPromptForUpdate(
  info: Pick<UpdateCheckDto, "current_version" | "latest_version" | "update_available"> | null,
  dismissed: string | null,
): boolean {
  return !!info?.update_available && !!info.latest_version &&
    info.latest_version !== info.current_version && info.latest_version !== dismissed;
}

export function shouldOpenSettingsShortcut(
  event: Pick<KeyboardEvent, "metaKey" | "ctrlKey" | "altKey" | "key" | "isComposing">,
): boolean {
  return !event.isComposing && !event.altKey && (event.metaKey || event.ctrlKey) && event.key === ",";
}

/** Redacts content-bearing toast details and action buttons whenever Privacy Veil is active. */
export function redactToastForPrivacyVeil<
  T extends { title: string; detail?: string; actionLabel?: string; arrival?: unknown },
>(
  toast: T,
  privacyVeil: boolean,
): { title: string; detail?: string; showAction: boolean } {
  if (!privacyVeil) {
    return {
      title: toast.title,
      detail: toast.detail,
      showAction: Boolean(toast.actionLabel),
    };
  }
  return {
    title: toast.arrival ? "Clip synced (hidden by Privacy Veil)" : toast.title,
    detail: undefined,
    showAction: false,
  };
}

function formatSecCountdown(seconds: number) {
  const clamped = Math.max(0, Math.ceil(seconds));
  return `${Math.floor(clamped / 60)}:${String(clamped % 60).padStart(2, "0")}`;
}

function useCountdownSeconds(expires: number | undefined, intervalMs: number) {
  const [seconds, setSeconds] = useState(() =>
    expires ? Math.max(0, Math.ceil((expires - Date.now()) / 1000)) : 0,
  );
  useEffect(() => {
    if (!expires) {
      setSeconds(0);
      return;
    }
    const update = () => setSeconds(Math.max(0, Math.ceil((expires - Date.now()) / 1000)));
    update();
    const timer = window.setInterval(update, intervalMs);
    return () => window.clearInterval(timer);
  }, [expires, intervalMs]);
  return seconds;
}

function RemovalChip({ batch, onUndo }: { batch: PendingRemoval; onUndo: () => void }) {
  const seconds = useCountdownSeconds(batch.expires, 1000);
  if (seconds <= 0) return null;
  return (
    <button
      type="button"
      className="btn xs amb"
      onClick={onUndo}
      title={IS_MAC ? "Restore removed clips (⌘Z)" : "Restore removed clips (Ctrl+Z)"}
    >
      <ClockIcon size={11} aria-hidden="true" />
      <span>Undo ({batch.ids.length}) · {formatSecCountdown(seconds)}</span>
    </button>
  );
}

export function HistoryStreamFooter({
  view,
  onRetryLoadMore,
  onLoadMoreManual,
}: {
  view: HistoryFooterView;
  onRetryLoadMore: () => void;
  onLoadMoreManual: () => void;
}) {
  if (view.kind === "hidden") return null;
  if (view.kind === "loading") {
    return (
      <div className="history-stream-footer" role="status" aria-live="polite" data-paging-state="loading">
        <span className="history-load-dot" aria-hidden="true" />
        <span>{view.text}</span>
        {view.countText && <span className="mono history-stream-count">{view.countText}</span>}
      </div>
    );
  }
  if (view.kind === "error") {
    return (
      <div className="history-stream-footer is-error" role="alert" data-paging-state="error">
        <span className="history-stream-err-copy" title={view.detail}>
          <AlertTriangleIcon size={12} color="var(--sig-rose)" aria-hidden="true" />
          <span className="trunc">{view.text}</span>
        </span>
        <button type="button" className="btn xs rose" onClick={onRetryLoadMore}>
          <RefreshIcon size={11} aria-hidden="true" />
          <span>{view.actionLabel}</span>
        </button>
      </div>
    );
  }
  if (view.kind === "manual-fallback") {
    return (
      <div className="history-stream-footer" data-paging-state="manual-fallback">
        <span className="mono history-stream-count">{view.text}</span>
        <button type="button" className="btn xs" onClick={onLoadMoreManual}>
          {view.actionLabel}
        </button>
      </div>
    );
  }
  if (view.kind === "more-available") {
    return (
      <div className="history-stream-footer is-subtle" data-paging-state="more-available">
        <span className="mono history-stream-count">{view.text}</span>
      </div>
    );
  }
  return (
    <div className="history-stream-footer is-end" data-paging-state="end">
      <span className="mono history-stream-count">{view.text}</span>
    </div>
  );
}

function contentAccentColor(item: PasteItemDto): string {
  if (item.otp_info) return "var(--sig-amber)";
  if (item.primary_type === "Color" && item.color_info) return item.color_info.hex;
  if (item.primary_type === "Image") return "var(--sig-iris)";
  if (item.is_code_snippet) return "var(--sig-violet)";
  if (item.primary_type === "Url") return "var(--sig-em)";
  if (item.primary_type === "File") return "var(--sig-rose)";
  return "var(--ink-2)";
}

function clipTypeLabel(item: PasteItemDto): string {
  if (item.otp_info) return "2FA OTP";
  const k = kindOf(item);
  if (k === "Image") return "Screenshot";
  if (k === "File") {
    const ext = fileName(item).split(".").pop()?.toUpperCase();
    return ext && ext.length <= 5 ? `${ext} File` : "File";
  }
  if (k === "Code") return item.code_language ? item.code_language.toUpperCase() : "Code";
  if (k === "Url") return "Clean Link";
  if (k === "Color") return "Color Swatch";
  if (k === "Rich") return "Rich Text";
  return "Plain Text";
}

function clipDisplayTitle(item: PasteItemDto): string {
  if (item.otp_info) {
    return `${item.otp_info.service_name || item.otp_info.domain_hint || "Verification Code"} · ${formatOtpDisplay(item.otp_info.code, false)}`;
  }
  if (item.primary_type === "File") return fileName(item);
  if (item.primary_type === "Image") return item.file_name || `Image (${imageDetails(item) || "PNG"})`;
  if (item.primary_type === "Color" && item.color_info) return item.color_info.hex.toUpperCase();
  if (item.primary_type === "Url") return item.url_title || linkDetails(item.preview_text)?.hostname || item.preview_text.slice(0, 60);
  const single = item.preview_text.replace(/\s+/g, " ").trim();
  return single.slice(0, 72) || item.primary_type;
}

function renderKindBadge(item: PasteItemDto) {
  if (item.otp_info) {
    return (
      <span className="kind-badge k-otp">
        <ShieldKeyholeIcon size={14} active />
      </span>
    );
  }
  if (item.primary_type === "Color" && item.color_info) {
    return (
      <span
        className="kind-badge"
        style={{ background: item.color_info.hex, borderColor: "rgba(255,255,255,0.28)" }}
      >
        <span style={{ width: 8, height: 8, borderRadius: 99, background: "rgba(255,255,255,0.34)" }} />
      </span>
    );
  }
  if (item.primary_type === "Image") {
    return (
      <span className="kind-badge k-image" style={item.thumbnail_data_url ? { padding: 0 } : undefined}>
        {item.thumbnail_data_url ? (
          <img
            src={item.thumbnail_data_url}
            alt=""
            style={{ width: "100%", height: "100%", objectFit: "cover", display: "block" }}
          />
        ) : (
          <ImageIcon size={14} />
        )}
      </span>
    );
  }
  if (item.primary_type === "File") {
    const ext = fileName(item).split(".").pop()?.toUpperCase().slice(0, 4);
    return (
      <span className="kind-badge k-pdf">
        {ext ? <span className="mono" style={{ fontSize: 8.5 }}>{ext}</span> : <FileIcon size={14} />}
      </span>
    );
  }
  if (item.is_code_snippet) {
    const shortLang = item.code_language?.slice(0, 3).toUpperCase();
    return (
      <span className="kind-badge k-code">
        {shortLang ? <span className="mono" style={{ fontSize: 8.5 }}>{shortLang}</span> : <CodeIcon size={14} />}
      </span>
    );
  }
  if (item.primary_type === "Url") {
    return (
      <span className="kind-badge k-link">
        <LinkIcon size={14} />
      </span>
    );
  }
  if (hasRichFormatting(item)) {
    return (
      <span className="kind-badge">
        <span style={{ fontSize: 10.5, fontWeight: 700 }}>Aa</span>
      </span>
    );
  }
  return (
    <span className="kind-badge">
      <DocumentTextIcon size={13} />
    </span>
  );
}

// =============================================================================
// Split-Flap 2FA Hero Component (Isolated 1Hz Timer)
// =============================================================================

function SplitFlapOtpHero({
  item,
  masked,
  onToggleMask,
  nativeClipboard,
  onPasteOtp,
  onCopyOtp,
  onBurnOtp,
  onDismissOtp,
}: {
  item: PasteItemDto;
  masked: boolean;
  onToggleMask: () => void;
  nativeClipboard: boolean;
  onPasteOtp: () => void;
  onCopyOtp: () => void;
  onBurnOtp: () => void;
  onDismissOtp: (suppress: boolean) => void;
}) {
  const [tickNow, setTickNow] = useState(() => Date.now());
  useEffect(() => {
    if (!item.expires_at_ms) return;
    const t = window.setInterval(() => setTickNow(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, [item.expires_at_ms]);

  const otp = item.otp_info!;
  const countdown = computeOtpCountdown(item.expires_at_ms, tickNow, item.created_ms);
  const formatted = formatOtpDisplay(otp.code, masked);
  const rawChars = formatted.replace(/\s+/g, "").split("");
  const mid = Math.ceil(rawChars.length / 2);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 9, alignItems: "center", padding: "4px 0" }}>
      <div style={{ display: "flex", alignItems: "center", gap: 7, flexWrap: "wrap", justifyContent: "center" }}>
        <span style={{ fontSize: 12, color: "var(--ink-2)", fontWeight: 590 }}>
          {otp.service_name || otp.domain_hint || "Verification Code"}
        </span>
        <span className="kbd">{otpChannelLabel(otp.channel)}</span>
        <OtpCountdownBadge expiresAtMs={item.expires_at_ms} createdAtMs={item.created_ms} />
        <button
          type="button"
          className="btn xs icon-only"
          aria-label={masked ? "Reveal code" : "Mask code"}
          onClick={onToggleMask}
        >
          {masked ? <EyeIcon size={12} /> : <EyeOffIcon size={12} />}
        </button>
      </div>

      <div className="split-flap-row" dir="ltr" aria-label={masked ? "Masked verification code" : otp.code}>
        <div className="flap-grp">
          {rawChars.slice(0, mid).map((ch, idx) => (
            <div className="flap-digit" key={`a-${idx}`}>{ch}</div>
          ))}
        </div>
        {rawChars.length > mid && (
          <div className="flap-grp">
            {rawChars.slice(mid).map((ch, idx) => (
              <div className="flap-digit" key={`b-${idx}`}>{ch}</div>
            ))}
          </div>
        )}
      </div>

      <div style={{ width: "100%", maxWidth: 260, height: 4, borderRadius: 99, background: "var(--surface-well)", overflow: "hidden" }}>
        <div
          style={{
            width: `${Math.round(countdown.progress * 100)}%`,
            height: "100%",
            borderRadius: 99,
            background: countdown.urgent ? "var(--sig-rose)" : "linear-gradient(90deg, var(--sig-amber), var(--sig-em))",
            transition: "width 900ms linear",
          }}
        />
      </div>

      <div className="mono" style={{ fontSize: 10, color: "var(--sig-amber)" }}>
        {countdown.label} · Auto-excluded from Team Circles by Sensitive Item Shield
      </div>

      <div style={{ display: "flex", gap: 6, flexWrap: "wrap", justifyContent: "center" }}>
        {nativeClipboard && (
          <button type="button" className="btn sm pri" onClick={onPasteOtp}>
            <ClipboardIcon size={12} /> Auto-Paste &amp; Fill
          </button>
        )}
        <button type="button" className="btn sm" onClick={onCopyOtp}>
          <CopyIcon size={12} /> Copy Only
        </button>
        <button type="button" className="btn sm rose" onClick={onBurnOtp}>
          <BoltIcon size={12} /> Burn Everywhere
        </button>
        <button type="button" className="btn sm" onClick={() => onDismissOtp(false)}>
          <ForbiddenIcon size={12} /> Not OTP
        </button>
      </div>
    </div>
  );
}

// =============================================================================
// Welcome Prism & Pair Nearby Radar Onboarding (Stage 0 & Stage 1)
// =============================================================================

function OnboardingFlow({
  status,
  nearby,
  onRefreshNearby,
  onComplete,
  onOpenTeamJoin,
  teamReady,
  run,
  notify,
}: {
  status: StatusDto;
  nearby: DiscoveredPeerDto[];
  onRefreshNearby: () => Promise<void>;
  onComplete: (name: string, enableCapture: boolean, autostart: boolean, enableSpaces: boolean) => Promise<void>;
  onOpenTeamJoin: () => void;
  teamReady: boolean;
  run: Run;
  notify: Notify;
}) {
  const [step, setStep] = useState<"welcome" | "pair">("welcome");
  const [pairError, setPairError] = useState(false);
  const [deviceName, setDeviceName] = useState(status.device_name);
  const [enableCapture, setEnableCapture] = useState(true);
  const [autostart, setAutostart] = useState(false);
  const [enableSpaces, setEnableSpaces] = useState(false);
  const [busy, setBusy] = useState(false);
  const [requestingId, setRequestingId] = useState<string | null>(null);
  const [showManualPin, setShowManualPin] = useState(false);
  const [pinAddr, setPinAddr] = useState("");
  const [pinCode, setPinCode] = useState("");

  const pairedIds = useMemo(() => new Set(status.peers.map(p => p.device_id)), [status.peers]);
  const unpaired = useMemo(() => sortNearbyPeers(nearby, pairedIds), [nearby, pairedIds]);

  async function finishSetup() {
    setBusy(true);
    await onComplete(deviceName.trim() || status.device_name, enableCapture, autostart, enableSpaces);
    setBusy(false);
  }

  return (
    <div className="aether-app">
      <div className="aether-shell" style={{ maxWidth: "100%", height: "100vh", borderRadius: 0, border: "none" }}>
        <header className="top-bar">
          <div className="top-left">
            <div className="brand">
              <Brand size={20} />
              <span>UniSync</span>
            </div>
          </div>
          <div className="top-right">
            <span className="mono" style={{ fontSize: 10, color: "var(--ink-3)" }}>
              Private by default
            </span>
          </div>
        </header>

        {step === "welcome" ? (
          <main className="welcome-stage">
            <div className="prism-monolith" aria-hidden="true">
              <Brand size={52} />
            </div>
            <span className="mono" style={{ fontSize: 10, letterSpacing: "0.12em", textTransform: "uppercase", color: "var(--sig-em)" }}>
              UniSync
            </span>
            <h1 className="prism-title">
              Copy on one device.
              <br />
              Paste on any other.
            </h1>
            <p className="prism-subtitle" style={{ fontSize: 12.5, color: "var(--ink-2)", maxWidth: 440, lineHeight: 1.55 }}>
              Sync clipboard history across your own devices. With other people, use Teams to share only items you choose.
            </p>
            <div style={{ display: "flex", gap: 8, flexWrap: "wrap", justifyContent: "center", marginTop: 4 }}>
              <button
                type="button"
                className="btn pill pri"
                style={{ height: 36, padding: "0 18px", fontSize: 12 }}
                onClick={() => {
                  setStep("pair");
                  void onRefreshNearby();
                }}
              >
                <span>Sync my devices</span>
                <ArrowRightIcon size={13} />
              </button>
              <button type="button" className="btn pill cyan" onClick={onOpenTeamJoin}>
                <TeamDiamondMark size={10} /> Join or create a team
              </button>
              <button
                type="button"
                className="btn pill"
                style={{ height: 36, padding: "0 15px", fontSize: 11.5 }}
                disabled={busy}
                onClick={() => void finishSetup()}
              >
                <LockIcon size={12} />
                <span>{busy ? "Opening…" : teamReady ? "Open Teams" : "Use this device only"}</span>
              </button>
            </div>
          </main>
        ) : (
          <main className="welcome-stage">
            <div style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 4 }}>
              <span className="mono" style={{ fontSize: 10, letterSpacing: "0.12em", textTransform: "uppercase", color: "var(--sig-em)" }}>
                Only pair devices you own
              </span>
              <h1 className="prism-title" style={{ fontSize: 24 }}>
                These devices will share clipboard history
              </h1>
            </div>

            <div className="radar-card">
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                  <RadarIcon size={15} active color="var(--sig-em)" />
                  <strong style={{ fontSize: 12 }}>Nearby Devices ({unpaired.length})</strong>
                </div>
                <div style={{ display: "flex", gap: 5 }}>
                  <button type="button" className="btn xs" onClick={() => setShowManualPin(v => !v)}>
                    {showManualPin ? "Hide PIN" : "Manual PIN"}
                  </button>
                  <button type="button" className="btn xs" onClick={() => void onRefreshNearby()}>
                    <RefreshIcon size={11} /> Scan
                  </button>
                </div>
              </div>

              {unpaired.length === 0 ? (
                <div className="radar-peer" style={{ justifyContent: "flex-start" }}>
                  <span className="dot" />
                  <div style={{ fontSize: 11.5, color: "var(--ink-2)" }}>
                    Listening on local Wi-Fi… Open UniSync on another device or continue solo and pair anytime from <strong>Devices ▾</strong>.
                  </div>
                </div>
              ) : (
                unpaired.map(peer => (
                  <div className="radar-peer" key={peer.device_id}>
                    <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0 }}>
                      <VerificationMotif seed={peer.device_id} compact />
                      <div style={{ minWidth: 0 }}>
                        <div style={{ fontSize: 12.5, fontWeight: 620 }} className="trunc">
                          {peer.device_name}{" "}
                          <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>{peer.platform}</span>
                        </div>
                        <div className="mono trunc" style={{ fontSize: 9.5, color: "var(--sig-em)" }}>
                          Personal sync · includes past clips
                        </div>
                      </div>
                    </div>
                    <button
                      type="button"
                      className="btn sm pri"
                      disabled={Boolean(requestingId)}
                      onClick={async () => {
                        setRequestingId(peer.device_id);
                        const paired = await run(() => api.requestNearbyPairing(peer.device_id));
                        setPairError(!paired);
                        if (paired) await finishSetup();
                        setRequestingId(null);
                      }}
                    >
                      {requestingId === peer.device_id ? "Waiting…" : "Sync history"}
                    </button>
                  </div>
                ))
              )}

              {status.nearby_pairing && !status.nearby_pairing.incoming &&
                <p role="status">Check this code on your other device · {status.nearby_pairing.verification_code}</p>}
              {pairError && <p role="alert">Pairing didn’t finish. Check both screens and try again.</p>}
              {showManualPin && (
                <form
                  style={{ display: "flex", gap: 6, flexWrap: "wrap" }}
                  onSubmit={async e => {
                    e.preventDefault();
                    if (!pinAddr.trim() || pinCode.length !== 6) return;
                    await run(async () => {
                      const pairedName = await api.pairWithPin(pinAddr.trim(), pinCode);
                      notify("Device paired", pairedName);
                      setPinAddr("");
                      setPinCode("");
                    });
                  }}
                >
                  <input
                    className="focusable-input"
                    style={{ flex: 1, minWidth: 140, height: 28, padding: "0 8px", borderRadius: 8, background: "var(--surface-well)", fontSize: 11 }}
                    value={pinAddr}
                    onChange={e => setPinAddr(e.target.value)}
                    placeholder="Device IP:port or node ID"
                  />
                  <input
                    className="mono focusable-input"
                    style={{ width: 92, height: 28, padding: "0 8px", borderRadius: 8, background: "var(--surface-well)", fontSize: 11 }}
                    value={pinCode}
                    maxLength={6}
                    onChange={e => setPinCode(e.target.value.replace(/\D/g, "").slice(0, 6))}
                    placeholder="6-digit PIN"
                  />
                  <button type="submit" className="btn sm pri" disabled={!pinAddr.trim() || pinCode.length !== 6}>
                    Pair
                  </button>
                </form>
              )}

              <div className="ws-settings-divider" />

              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <label className="setting-row">
                  <span className="setting-label"><span>This device name</span></span>
                  <input
                    className="focusable-input"
                    style={{ width: 185, height: 26, padding: "0 8px", borderRadius: 7, background: "var(--surface-well)", fontSize: 11 }}
                    value={deviceName}
                    maxLength={64}
                    onChange={e => setDeviceName(e.target.value)}
                  />
                </label>
                <label className="setting-row">
                  <span className="setting-label">
                    <span>Enable Personal &amp; Work Spaces</span>
                    <small>Keep personal clips separate from work clips.</small>
                  </span>
                  <input className="switch" type="checkbox" role="switch" checked={enableSpaces} onChange={e => setEnableSpaces(e.target.checked)} />
                </label>
                <label className="setting-row">
                  <span className="setting-label"><span>Automatically save clipboard history</span></span>
                  <input className="switch" type="checkbox" role="switch" checked={enableCapture} onChange={e => setEnableCapture(e.target.checked)} />
                </label>
                {status.native_clipboard && (
                  <label className="setting-row">
                    <span className="setting-label"><span>Launch at login</span></span>
                    <input className="switch" type="checkbox" role="switch" checked={autostart} onChange={e => setAutostart(e.target.checked)} />
                  </label>
                )}
              </div>

              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", paddingTop: 4, gap: 8, flexWrap: "wrap" }}>
                <button type="button" className="btn xs cyan" onClick={onOpenTeamJoin}>
                  <TeamDiamondMark size={9} /> Sharing with someone else? Use Teams
                </button>
                <div style={{ display: "flex", gap: 6 }}>
                  <button type="button" className="btn sm" onClick={() => setStep("welcome")}>Back</button>
                  <button type="button" className="btn sm pri" disabled={busy} onClick={() => void finishSetup()}>
                    {busy ? "Starting…" : teamReady ? "Open Teams" : "Open UniSync"} <ArrowRightIcon size={12} />
                  </button>
                </div>
              </div>
            </div>
          </main>
        )}
      </div>
    </div>
  );
}

// =============================================================================
// Main Split App (`main`) — Strict 2-Row Chrome (46px + 46px = 92px, CD-09)
// =============================================================================

export default function App() {
  const [status, setStatus] = useState<StatusDto>();
  const [nearby, setNearby] = useState<DiscoveredPeerDto[]>([]);
  const [transfers, setTransfers] = useState<FileTransferDto[]>([]);
  const [plugins, setPlugins] = useState<PluginDto[]>([]);
  const [otpConfig, setOtpConfig] = useState<OtpConfigDto>(DEFAULT_OTP_CONFIG);
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckDto | null>(null);
  const [dismissedUpdate, setDismissedUpdate] = useState(() => {
    try { return window.localStorage.getItem(DISMISSED_UPDATE_KEY); } catch { return null; }
  });
  const [updateProgress, setUpdateProgress] = useState<UpdateProgressDto | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [failure, setFailure] = useState("");
  const [version, setVersion] = useState(0);
  const [appearance, setAppearance] = useState<Appearance>(() => readCachedAppearance());

  // Aether v5.1 State
  const [spacesState, setSpacesState] = useState<SpacesStateDto>({
    enabled: false,
    active_scope: "personal",
    work_safe: false,
    device_roles: {},
    routing_rules: [],
    auto_detect_app_space: true,
    require_biometric_personal_unlock: false,
  });
  const [activeSpace, setActiveSpace] = useState<SpaceScope>("personal");
  const [splitScope, setSplitScope] = useState<"clips" | "team-inbox">("clips");
  const [contentFilter, setContentFilter] = useState<ContentFilterId>("all");
  const [moreFiltersOpen, setMoreFiltersOpen] = useState(false);
  const [deviceFilterId, setDeviceFilterId] = useState<string | null>(null);

  // Popovers & Modals
  const [devicesOpen, setDevicesOpen] = useState(false);
  const [deviceSearch, setDeviceSearch] = useState("");
  const [deviceStatusTab, setDeviceStatusTab] = useState<"all" | "online" | "offline">("all");
  const [activity, setActivity] = useState(emptyActivity);
  const [teamsError, setTeamsError] = useState(false);
  const [teamNotice, setTeamNotice] = useState("");
  const pendingTeamSelection = useRef<string[] | null>(null);
  const teamRead = useRef(0);
  const previousWait = useRef<{ id: string; peer: string; target: string; circles: Set<string> } | null>(null);
  const [teamCircleModal, setTeamCircleModal] = useState<{ open: boolean; tab: "create" | "invite" | "join" }>({ open: false, tab: "create" });
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTabId>("general");
  const [pairModalOpen, setPairModalOpen] = useState(false);
  const [proofModalOpen, setProofModalOpen] = useState(false);
  const [confirm, setConfirm] = useState<Confirmation | null>(null);
  const [pasteStack, setPasteStack] = useState<PasteStackStateDto | null>(null);
  const [clipCtxMenu, setClipCtxMenu] = useState<MainClipContextMenuState | null>(null);
  const [ctxOcrById, setCtxOcrById] = useState<Record<string, string>>({});
  const [pendingFocusItemId, setPendingFocusItemId] = useState<string | null>(null);

  // Team Circle, Inbox & Split-Route Dispatch Studio
  const [circles, setCircles] = useState<TeamCircleDto[]>([]);
  const [activeCircleId, setActiveCircleId] = useState<string | null>(null);
  const [teamInbox, setTeamInbox] = useState<TeamInboxBundleDto[]>([]);
  const [dispatchStudioOpen, setDispatchStudioOpen] = useState(false);
  const [dispatchStagedIds, setDispatchStagedIds] = useState<string[]>([]);
  const [minimizedBeam, setMinimizedBeam] = useState<{
    batchId: string;
    activeDevices: number;
    totalDevices: number;
    percent: number;
  } | null>(null);
  const [veiledTeamOffers, setVeiledTeamOffers] = useState<TeamArrivalOfferDto[]>([]);

  // Privacy Veil & Hotkey Prefs
  const privacy = useContentPrivacy();
  const privacyVeil = privacy.hidden;
  const hiddenHeading = useRef<HTMLHeadingElement>(null);
  const hideButton = useRef<HTMLButtonElement>(null);
  const restoreFocus = useRef(false);
  const [hotkeyPrefs, setHotkeyPrefs] = useState<HotkeyPrefsDto>({
    preset: "standard",
    copied_stack: "Alt+Shift+V",
    quick_shelf: IS_MAC ? "Command+Shift+V" : IS_LINUX ? "Super+Shift+V" : "Ctrl+Shift+V",
    paste_next: IS_MAC ? "Control+Shift+V" : "Ctrl+Alt+Shift+V",
    main_window: null,
    bare_digits_fast_paste: false,
    experimental_auto_pop: false,
  });
  const spacesReadSeqRef = useRef(0);
  const hotkeySeqRef = useRef(0);
  const hotkeyAppliedSeqRef = useRef(0);
  const pendingHotkeyReadSeqsRef = useRef(new Set<number>());
  const pendingHotkeySaveSeqsRef = useRef(new Set<number>());
  const needsHotkeyReconcileAfterReadFailRef = useRef(false);
  const appMountedRef = useRef(true);

  useEffect(() => {
    appMountedRef.current = true;
    return () => {
      appMountedRef.current = false;
    };
  }, []);

  const refreshHotkeyPrefs = useCallback((isDisposed?: () => boolean): Promise<void> => {
    const run = (): Promise<void> => {
      const seq = ++hotkeySeqRef.current;
      pendingHotkeyReadSeqsRef.current.add(seq);
      return api.getHotkeyPrefs().then(
        prefs => {
          pendingHotkeyReadSeqsRef.current.delete(seq);
          if (!isDisposed?.() && appMountedRef.current && seq === hotkeySeqRef.current) {
            hotkeyAppliedSeqRef.current = seq;
            needsHotkeyReconcileAfterReadFailRef.current = false;
            setHotkeyPrefs(prefs);
          }
        },
        () => {
          pendingHotkeyReadSeqsRef.current.delete(seq);
          if (
            needsHotkeyReconcileAfterReadFailRef.current &&
            seq === hotkeySeqRef.current &&
            !isDisposed?.() &&
            appMountedRef.current
          ) {
            needsHotkeyReconcileAfterReadFailRef.current = false;
            void run();
          }
        },
      );
    };
    return run();
  }, []);

  const saveHotkeyPrefs = useCallback(
    async (next: HotkeyPrefsDto): Promise<boolean> => {
      needsHotkeyReconcileAfterReadFailRef.current = false;
      const saveSeq = ++hotkeySeqRef.current;
      pendingHotkeySaveSeqsRef.current.add(saveSeq);
      try {
        const saved = await api.setHotkeyPrefs(next);
        pendingHotkeySaveSeqsRef.current.delete(saveSeq);
        if (!appMountedRef.current) return false;
        if (hotkeySeqRef.current === saveSeq) {
          hotkeyAppliedSeqRef.current = saveSeq;
          needsHotkeyReconcileAfterReadFailRef.current = false;
          setHotkeyPrefs(saved);
          return true;
        }
        // A newer remote event, read, or save started after saveSeq:
        // Never apply the stale local ack and never invalidate pending newer reads.
        // If a newer authoritative read is still pending, arm a single bounded retry
        // in case that read subsequently rejects. Otherwise, if the latest sequence
        // was neither already applied nor currently pending, issue a fresh
        // authoritative read so UI converges to backend state.
        const latestSeq = hotkeySeqRef.current;
        const latestAlreadyApplied = hotkeyAppliedSeqRef.current >= latestSeq;
        const latestReadPending = pendingHotkeyReadSeqsRef.current.has(latestSeq);
        const latestSavePending = pendingHotkeySaveSeqsRef.current.has(latestSeq);
        if (!latestAlreadyApplied && latestReadPending) {
          needsHotkeyReconcileAfterReadFailRef.current = true;
        } else if (!latestAlreadyApplied && !latestSavePending) {
          needsHotkeyReconcileAfterReadFailRef.current = false;
          void refreshHotkeyPrefs();
        }
        return false;
      } catch (err) {
        pendingHotkeySaveSeqsRef.current.delete(saveSeq);
        throw err;
      }
    },
    [refreshHotkeyPrefs],
  );

  const handleHotkeyPrefsChange = useCallback((next: HotkeyPrefsDto) => {
    const seq = ++hotkeySeqRef.current;
    hotkeyAppliedSeqRef.current = seq;
    needsHotkeyReconcileAfterReadFailRef.current = false;
    setHotkeyPrefs(next);
  }, []);

  // Detail Stage Interactive State
  const [ocrLensOpen, setOcrLensOpen] = useState(false);
  const [openImageId, setOpenImageId] = useState<string | null>(null);
  const [ocrBusy, setOcrBusy] = useState(false);
  const [ocrLiveText, setOcrLiveText] = useState<string | null>(null);
  const [jwtDecodedView, setJwtDecodedView] = useState(false);
  const [jsonPrettyView, setJsonPrettyView] = useState(true);
  const [richPlainView, setRichPlainView] = useState(false);
  const [codeWrap, setCodeWrap] = useState(false);
  const [otpMaskOverride, setOtpMaskOverride] = useState<boolean | null>(null);
  const [editDraft, setEditDraft] = useState<{ itemId: string; text: string; html: string } | null>(null);
  const [editSaving, setEditSaving] = useState(false);
  const [tagDraft, setTagDraft] = useState("");
  const [runningPluginId, setRunningPluginId] = useState<string | null>(null);

  // Responsive Breakpoint Measurement (CD-09: 728 / 960 / 1120px)
  const [windowWidth, setWindowWidth] = useState(() =>
    typeof window !== "undefined" ? window.innerWidth : 1120,
  );
  const [whisperDismissed, setWhisperDismissed] = useState(() => {
    try {
      return window.localStorage.getItem(WHISPER_KEY) === "1";
    } catch {
      return false;
    }
  });

  // Toasts & Drag state
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [historyDragActive, setHistoryDragActive] = useState(false);

  const searchRef = useRef<HTMLInputElement>(null);
  const masterScrollRef = useRef<HTMLDivElement>(null);
  const historySentinelRef = useRef<HTMLDivElement>(null);
  const pendingScrollAnchorsRef = useRef<ScrollAnchor[]>([]);
  const historyLoadMoreAutoRef = useRef<() => Promise<boolean>>(() => Promise.resolve(false));
  const startup = useRef(true);
  const updateCheckedOnBoot = useRef(false);
  const setupCompletedRef = useRef(false);
  const privacyVeilRef = useRef(false);
  const remoteArrivalsRef = useRef(false);
  const copyActionRef = useRef<(item: PasteItemDto, plain?: boolean, auto?: boolean) => void>(() => {});
  const statusRequest = useRef(0);
  const transferRequest = useRef(0);
  const appearanceWrites = useRef(Promise.resolve());
  const savedAppearance = useRef<Appearance>(appearance);
  const appearanceDirtyRef = useRef(false);
  const pendingAppearanceWrites = useRef(0);
  const appearanceWriteSeq = useRef(0);
  const toastId = useRef(0);
  const toastTimers = useRef(new Map<number, number>());
  const ctxOcrByIdRef = useRef<Record<string, string>>({});
  const ctxOcrReqRef = useRef(0);
  const activeClipIdRef = useRef<string | null>(null);
  const focusMainItemRef = useRef<(itemId: string) => void>(() => {});
  const focusMainReqRef = useRef(0);
  const focusFilterStateRef = useRef<FocusMainItemFiltersState>({
    query: "",
    kind: null,
    smartLens: null,
    tag: "",
    pinned: false,
    originDeviceId: null,
    spacesEnabled: false,
    workSafe: false,
    activeSpace: "personal",
    splitScope: "clips",
  });
  const visibleItemsRef = useRef<PasteItemDto[]>([]);
  const allItemsRef = useRef<PasteItemDto[]>([]);

  setupCompletedRef.current = Boolean(status?.setup_completed);
  privacyVeilRef.current = privacyVeil;
  remoteArrivalsRef.current = Boolean(status?.remote_arrivals);
  ctxOcrByIdRef.current = ctxOcrById;
  useAppearance(appearance);

  // Fast authoritative appearance hydration + live cross-window sync
  useEffect(() => {
    let disposed = false;
    const applyIncoming = (raw: unknown, isLive: boolean) => {
      if (disposed || (isLive && pendingAppearanceWrites.current > 0)) return;
      if (!isLive && appearanceDirtyRef.current) return;
      if (isLive) {
        appearanceDirtyRef.current = true;
        startup.current = false;
      }
      const normalized = normalizeAppearance(raw);
      savedAppearance.current = normalized;
      writeCachedAppearance(normalized);
      if (!disposed) {
        setAppearance(prev =>
          prev.theme === normalized.theme &&
          prev.accent === normalized.accent &&
          prev.density === normalized.density
            ? prev
            : normalized,
        );
      }
    };

    const unlistenPromise = api.onAppearanceChanged(next => {
      applyIncoming(next, true);
    });
    void unlistenPromise.catch(() => {});

    void api.getAppearance().then(
      current => applyIncoming(current, false),
      () => {},
    );

    const onStorage = (event: StorageEvent) => {
      if (event.key !== APPEARANCE_STORAGE_KEY) return;
      applyIncoming(readCachedAppearance(), true);
    };
    window.addEventListener("storage", onStorage);

    return () => {
      disposed = true;
      void unlistenPromise.then(unlisten => unlisten(), () => {});
      window.removeEventListener("storage", onStorage);
    };
  }, []);
  useLayoutEffect(() => {
    if (privacy.loading || !status?.setup_completed) return;
    if (privacyVeil) {
      // Focus the message, never a reveal button that Space or Enter could activate.
      hiddenHeading.current?.focus();
      restoreFocus.current = true;
      for (const timer of toastTimers.current.values()) window.clearTimeout(timer);
      toastTimers.current.clear();
      setToasts([]);
      setDevicesOpen(false);
      setMoreFiltersOpen(false);
      setHistoryDragActive(false);
      setSettingsOpen(false);
      setPairModalOpen(false);
      setTeamCircleModal(prev => prev.open ? { ...prev, open: false } : prev);
      setClipCtxMenu(null);
      setOpenImageId(null);
      setOcrLensOpen(false);
      setOcrLiveText(null);
      setProofModalOpen(false);
      pendingTeamSelection.current = null;
      setDispatchStudioOpen(false);
      setConfirm(null);
    } else if (restoreFocus.current) {
      restoreFocus.current = false;
      hideButton.current?.focus();
    }
  }, [privacyVeil, privacy.loading, status?.setup_completed]);

  useEffect(() => {
    const onResize = () => setWindowWidth(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  useEffect(() => () => {
    for (const timer of toastTimers.current.values()) window.clearTimeout(timer);
    toastTimers.current.clear();
  }, []);

  const dismissToast = useCallback((id: number) => {
    window.clearTimeout(toastTimers.current.get(id));
    toastTimers.current.delete(id);
    setToasts(prev => prev.filter(t => t.id !== id));
  }, []);

  const notify = useCallback(
    (
      title: string,
      detail?: string,
      opts?: { arrival?: Arrival; tone?: ToastTone; actionLabel?: string; onAction?: () => void },
    ) => {
      if (privacyVeilRef.current) return;
      const id = ++toastId.current;
      const tone: ToastTone = opts?.tone ?? "em";
      const veiled = privacyVeilRef.current;
      const safeTitle = veiled && opts?.arrival ? "Clip synced (hidden by Privacy Veil)" : title;
      const safeDetail = veiled ? undefined : detail;
      const safeActionLabel = veiled ? undefined : opts?.actionLabel;
      const safeOnAction = veiled ? undefined : opts?.onAction;
      setToasts(prev => {
        const next: Toast[] = [
          ...prev,
          {
            id,
            title: safeTitle,
            detail: safeDetail,
            arrival: veiled ? undefined : opts?.arrival,
            tone,
            actionLabel: safeActionLabel,
            onAction: safeOnAction,
          },
        ];
        if (next.length > 3) {
          for (const dropped of next.slice(0, next.length - 3)) {
            window.clearTimeout(toastTimers.current.get(dropped.id));
            toastTimers.current.delete(dropped.id);
          }
          return next.slice(-3);
        }
        return next;
      });
      toastTimers.current.set(id, window.setTimeout(() => dismissToast(id), safeOnAction ? 6500 : 3400));
    },
    [dismissToast],
  );

  const refresh = useCallback(() => setVersion(c => c + 1), []);

  const captureLiveScrollAnchor = useCallback(() => {
    const scrollEl = masterScrollRef.current;
    if (!scrollEl || scrollEl.scrollTop <= SCROLL_ANCHOR_TOP_EPSILON_PX) {
      pendingScrollAnchorsRef.current = [];
      return;
    }
    const containerTop = scrollEl.getBoundingClientRect().top;
    const rowEls = scrollEl.querySelectorAll<HTMLElement>("[data-clip-id]");
    const rows: VisibleRowRect[] = [];
    for (const el of rowEls) {
      const itemId = el.dataset.clipId;
      if (!itemId) continue;
      const rect = el.getBoundingClientRect();
      rows.push({ itemId, top: rect.top, bottom: rect.bottom });
    }
    pendingScrollAnchorsRef.current = captureScrollAnchors(
      scrollEl.scrollTop,
      containerTop,
      rows,
    );
  }, []);

  const resetMasterScroll = useCallback(() => {
    pendingScrollAnchorsRef.current = [];
    if (masterScrollRef.current) {
      masterScrollRef.current.scrollTop = 0;
    }
  }, []);

  const effectiveSpaceScope: SpaceScope = spacesState.work_safe ? "work" : activeSpace;

  const history = useHistory({
    enabled: status?.setup_completed === true,
    version,
    localOnly: status?.local_only_delete ?? false,
    nativeClipboard: status?.native_clipboard ?? false,
    spacesEnabled: spacesState.enabled,
    activeSpace: effectiveSpaceScope,
    originDeviceId: deviceFilterId,
    refresh,
    notify: (title, detail) => notify(title, detail),
    confirm: setConfirm,
    onBeforeLiveUpdate: captureLiveScrollAnchor,
    onScopeReset: resetMasterScroll,
  });

  historyLoadMoreAutoRef.current = history.loadMoreAuto;

  // WebKit/WebView-safe scroll position restoration on live arrivals/edits while scrolled down
  useLayoutEffect(() => {
    const anchors = pendingScrollAnchorsRef.current;
    if (anchors.length === 0) return;
    pendingScrollAnchorsRef.current = [];
    const scrollEl = masterScrollRef.current;
    if (!scrollEl) return;
    const containerTop = scrollEl.getBoundingClientRect().top;
    const restored = computeRestoredScrollTop({
      anchors,
      currentScrollTop: scrollEl.scrollTop,
      containerTop,
      resolveRowTop: itemId => {
        const el = document.getElementById(`clip-${itemId}`);
        return el && scrollEl.contains(el) ? el.getBoundingClientRect().top : null;
      },
    });
    if (restored !== null) {
      scrollEl.scrollTop = restored;
    }
  }, [history.items]);

  // Automatic paging on scroll near bottom, fast scroll, and viewport resize (.master-scroll)
  useEffect(() => {
    if (!status?.setup_completed || privacyVeil || splitScope !== "clips") return;
    const scrollEl = masterScrollRef.current;
    const sentinelEl = historySentinelRef.current;
    if (!scrollEl) return;

    const checkBottom = () => {
      const metrics = {
        scrollTop: scrollEl.scrollTop,
        clientHeight: scrollEl.clientHeight,
        scrollHeight: scrollEl.scrollHeight,
      };
      if (isNearBottom(metrics, AUTO_LOAD_THRESHOLD_PX)) {
        void historyLoadMoreAutoRef.current();
      }
    };

    scrollEl.addEventListener("scroll", checkBottom, { passive: true });

    let io: IntersectionObserver | null = null;
    if (sentinelEl && typeof IntersectionObserver !== "undefined") {
      io = new IntersectionObserver(
        entries => {
          if (entries.some(entry => entry.isIntersecting)) {
            void historyLoadMoreAutoRef.current();
          }
        },
        {
          root: scrollEl,
          rootMargin: `0px 0px ${AUTO_LOAD_THRESHOLD_PX}px 0px`,
          threshold: 0,
        },
      );
      io.observe(sentinelEl);
    }

    let ro: ResizeObserver | null = null;
    if (typeof ResizeObserver !== "undefined") {
      ro = new ResizeObserver(() => {
        checkBottom();
      });
      ro.observe(scrollEl);
    }

    return () => {
      scrollEl.removeEventListener("scroll", checkBottom);
      io?.disconnect();
      ro?.disconnect();
    };
  }, [status?.setup_completed, privacyVeil, splitScope]);

  // Post-settle short-list auto-fill & fast-scroll continuation check
  useEffect(() => {
    if (
      !status?.setup_completed ||
      privacyVeil ||
      splitScope !== "clips" ||
      history.loading ||
      history.loadingMore ||
      history.refreshing ||
      !history.hasMore ||
      Boolean(history.loadMoreError) ||
      history.autoFillPaused
    ) {
      return;
    }
    const rafId = window.requestAnimationFrame(() => {
      const scrollEl = masterScrollRef.current;
      if (!scrollEl) return;
      const metrics = {
        scrollTop: scrollEl.scrollTop,
        clientHeight: scrollEl.clientHeight,
        scrollHeight: scrollEl.scrollHeight,
      };
      if (
        needsShortListFill(metrics, AUTO_LOAD_THRESHOLD_PX) ||
        isNearBottom(metrics, AUTO_LOAD_THRESHOLD_PX)
      ) {
        void historyLoadMoreAutoRef.current();
      }
    });
    return () => window.cancelAnimationFrame(rafId);
  }, [
    status?.setup_completed,
    privacyVeil,
    splitScope,
    history.scopeKey,
    history.nextCursor,
    history.items.length,
    history.hasMore,
    history.loading,
    history.loadingMore,
    history.refreshing,
    history.loadMoreError,
    history.autoFillPaused,
  ]);

  // Load status, transfers, plugins, spaces, team circles, team inbox, hotkeys
  const loadStatus = useCallback(async () => {
    const req = ++statusRequest.current;
    try {
      const current = await api.getStatus();
      if (req !== statusRequest.current) return;
      setStatus(current);
      setFailure("");
      if (startup.current) {
        if (!appearanceDirtyRef.current && pendingAppearanceWrites.current === 0) {
          const initial = normalizeAppearance({
            theme: current.theme,
            accent: current.accent,
            density: current.density,
          });
          savedAppearance.current = initial;
          writeCachedAppearance(initial);
          setAppearance(prev =>
            prev.theme === initial.theme &&
            prev.accent === initial.accent &&
            prev.density === initial.density
              ? prev
              : initial,
          );
        }
        startup.current = false;
      }
    } catch (error) {
      if (req === statusRequest.current) setFailure(String(error));
    }
  }, []);

  const loadTransfers = useCallback(async () => {
    const req = ++transferRequest.current;
    try {
      const fetched = await api.listTransfers();
      if (req === transferRequest.current) setTransfers(fetched);
    } catch { /* non-fatal */ }
  }, []);

  const refreshPlugins = useCallback(async () => {
    try {
      setPlugins(await api.listPlugins());
    } catch { /* non-fatal */ }
  }, []);

  const refreshNearby = useCallback(async () => {
    try {
      setNearby(await api.getDiscoveredPeers(true));
    } catch { /* non-fatal */ }
  }, []);

  const refreshTeams = useCallback(async () => {
    const seq = ++teamRead.current;
    try {
      const current = await getTeamActivity();
      const [list, inbox] = await Promise.all([api.listTeamCircles(), api.listTeamInbox()]);
      if (seq !== teamRead.current) return;
      setTeamsError(false);
      setActivity(current);
      setCircles(list);
      setTeamInbox(inbox);
      const waiting = current.waiting[0];
      const before = previousWait.current;
      if (waiting && before?.id !== waiting.request_id) {
        previousWait.current = {
          id: waiting.request_id, peer: waiting.peer_device_id, target: waiting.team_circle_id,
          circles: new Set(list.map(c => c.team_circle_id)),
        };
        setTeamNotice("");
      } else if (!waiting && before) {
        previousWait.current = null;
        const joined = list.find(c => !before.circles.has(c.team_circle_id) &&
          (before.target === "0".repeat(32) || before.target === c.team_circle_id) &&
          c.members.some(m => m.devices.some(d => d.device_id === before.peer)));
        setTeamNotice(joined ? `Joined ${joined.name}. Open Teams to start sharing.` : "Request ended. Try again or use an invite code.");
        if (!joined) pendingTeamSelection.current = null;
        if (joined) {
          setActiveCircleId(joined.team_circle_id);
          setSplitScope("team-inbox");
        }
      }
      setActiveCircleId(prev => prev && list.some(c => c.team_circle_id === prev) ? prev : list[0]?.team_circle_id ?? null);
    } catch {
      if (seq === teamRead.current && "__TAURI_INTERNALS__" in window) setTeamsError(true);
    }
  }, []);

  useEffect(() => {
    const unlisten = listen("unisync://teams-changed", refreshTeams);
    void unlisten.then(refreshTeams, () => {});
    window.addEventListener("focus", refreshTeams);
    return () => {
      window.removeEventListener("focus", refreshTeams);
      void unlisten.then(stop => stop(), () => {});
    };
  }, [refreshTeams]);

  useEffect(() => {
    if (splitScope !== "team-inbox" && !activity.waiting.length && !activity.requests.length) return;
    const timer = window.setInterval(refreshTeams, 4000);
    return () => window.clearInterval(timer);
  }, [splitScope, activity.waiting.length, activity.requests.length, refreshTeams]);

  useEffect(() => {
    void loadStatus();
    void loadTransfers();
  }, [version, loadStatus, loadTransfers]);

  useEffect(() => {
    let disposed = false;
    const spacesSeq = ++spacesReadSeqRef.current;
    void api.getSpacesState().then(st => {
      if (disposed || spacesSeq !== spacesReadSeqRef.current) return;
      setSpacesState(st);
      setActiveSpace(st.work_safe ? "work" : st.active_scope);
    }, () => {});
    void refreshHotkeyPrefs(() => disposed);
    void api.getPasteStackState().then(stack => {
      if (!disposed) setPasteStack(stack);
    }, () => {});
    void refreshTeams();
    return () => {
      disposed = true;
    };
  }, [refreshTeams, refreshHotkeyPrefs]);

  useEffect(() => {
    if (!status?.setup_completed) return;
    void refreshPlugins();
    void api.getOtpConfig().then(setOtpConfig, () => {});
  }, [status?.setup_completed, status?.device_id, refreshPlugins]);

  const checkUpdates = useCallback(async (interactiveNative = false) => {
    setCheckingUpdate(true);
    try {
      const info = await api.checkForUpdates(null, interactiveNative);
      // Native Sparkle owns interactive checks and returns no release metadata.
      if (interactiveNative && info.native_sparkle_active) return;
      setUpdateInfo(info);
      if (interactiveNative) {
        notify(
          info.update_available ? `Update available: v${info.latest_version}` : "UniSync is up to date",
          info.update_available ? "Ready to install" : `v${info.current_version}`,
        );
      }
    } catch (error) {
      if (interactiveNative) notify("Update check failed", String(error), { tone: "error" });
    } finally {
      setCheckingUpdate(false);
    }
  }, [notify]);

  const installUpdate = useCallback(async () => {
    setInstallingUpdate(true);
    setUpdateProgress(null);
    try {
      const msg = await api.downloadAndInstallUpdate(null);
      notify("Update ready", msg);
    } catch (error) {
      setUpdateProgress(null);
      notify("Update install failed", String(error), { tone: "error" });
    } finally {
      setInstallingUpdate(false);
    }
  }, [notify]);

  useEffect(() => {
    if (!status?.setup_completed || !status.auto_check_updates || status.native_sparkle_active) return;
    if (!updateCheckedOnBoot.current) {
      updateCheckedOnBoot.current = true;
      void checkUpdates(false);
    }
    const timer = window.setInterval(() => void checkUpdates(false), 24 * 60 * 60 * 1000);
    return () => window.clearInterval(timer);
  }, [status?.setup_completed, status?.auto_check_updates, status?.native_sparkle_active, checkUpdates]);

  copyActionRef.current = history.actions.copy;
  visibleItemsRef.current = history.items;
  allItemsRef.current = history.allItems;
  focusFilterStateRef.current = {
    query: history.query,
    kind: history.kind,
    smartLens: history.smartLens,
    tag: history.tag,
    pinned: history.pinned,
    originDeviceId: deviceFilterId,
    spacesEnabled: spacesState.enabled,
    workSafe: spacesState.work_safe,
    activeSpace: effectiveSpaceScope,
    splitScope,
  };
  focusMainItemRef.current = (rawItemId: string) => {
    const itemId = rawItemId.trim();
    if (!itemId) {
      setSplitScope("clips");
      return;
    }
    const reqSeq = ++focusMainReqRef.current;
    void (async () => {
      let targetItem =
        visibleItemsRef.current.find(it => it.id === itemId) ??
        allItemsRef.current.find(it => it.id === itemId) ??
        null;
      if (!targetItem) {
        try {
          targetItem = await api.getItem(itemId);
        } catch (err) {
          if (focusMainReqRef.current === reqSeq) {
            notify(
              "Couldn't open clip",
              privacyVeilRef.current ? undefined : String(err),
              { tone: "error" },
            );
          }
          return;
        }
      }
      if (focusMainReqRef.current !== reqSeq || !targetItem) return;

      const visibleIds = new Set(visibleItemsRef.current.map(it => it.id));
      const plan = reconcileFocusMainItem(targetItem, focusFilterStateRef.current, visibleIds);
      if (plan.blockedByWorkSafe) {
        setPendingFocusItemId(null);
        notify(
          plan.reason ?? "Clip is in Personal Space (Work Safe active)",
          "Disable Work Safe to view Personal clips",
          { tone: "amb" },
        );
        return;
      }

      if (plan.switchToClipsView) {
        setSplitScope("clips");
      }
      if (plan.nextSpace) {
        setActiveSpace(plan.nextSpace);
      }
      if (plan.clearOriginDeviceId) {
        setDeviceFilterId(null);
      }
      if (plan.clearKind || plan.clearSmartLens || plan.clearPinned) {
        setContentFilter("all");
        setMoreFiltersOpen(false);
      }
      const filterPatch: Parameters<typeof history.filters>[0] = {};
      if (plan.clearQuery) filterPatch.query = "";
      if (plan.clearKind) filterPatch.kind = null;
      if (plan.clearSmartLens) filterPatch.smartLens = null;
      if (plan.clearTag) filterPatch.tag = "";
      if (plan.clearPinned) filterPatch.pinned = false;
      if (Object.keys(filterPatch).length > 0) {
        history.filters(filterPatch);
      }

      if (visibleIds.has(itemId) && !plan.needsFilterReset && !plan.switchToClipsView) {
        setPendingFocusItemId(null);
        history.select(itemId);
        window.requestAnimationFrame(() => {
          document.getElementById(`clip-${itemId}`)?.scrollIntoView({ block: "nearest" });
        });
      } else {
        setPendingFocusItemId(itemId);
      }
    })();
  };

  // Event listeners (Existing + Aether v5.1) — stable deps, zero IPC listener churn
  useEffect(() => {
    let disposed = false;
    let refreshTimer = 0;
    const scheduleRefresh = () => {
      window.clearTimeout(refreshTimer);
      refreshTimer = window.setTimeout(refresh, 80);
    };
    const stop = [
      api.onEngineChanged(scheduleRefresh),
      api.onPresenceLag(() => {
        window.clearTimeout(refreshTimer);
        refresh();
      }),
      api.onArrival(arrival => {
        if (!privacyVeilRef.current && remoteArrivalsRef.current && !document.hidden) {
          notify(
            `From ${arrival.origin_device_name}`,
            arrival.preview || arrival.primary_type,
            {
              arrival,
              tone: "em",
              actionLabel: "Paste",
              onAction: () => {
                void api
                  .getItem(arrival.item_id)
                  .then(item => copyActionRef.current(item, false, true))
                  .catch(err => notify("Couldn't paste arrival", String(err), { tone: "error" }));
              },
            },
          );
        }
      }),
      api.onPickerShown(next => {
        if (privacyVeilRef.current) return;
        // Another window may have consumed the pending change while this one was hidden.
        scheduleRefresh();
        if (next === "settings") {
          setSettingsTab("general");
          setSettingsOpen(true);
        } else if (next === "circle") {
          setPairModalOpen(true);
        } else if (next === "send") {
          setSettingsTab("transfers");
          setSettingsOpen(true);
        } else {
          setSplitScope("clips");
        }
      }),
      api.onTransferUpdated(dto => {
        setTransfers(prev => {
          const idx = prev.findIndex(t => t.transfer_id === dto.transfer_id);
          if (idx >= 0) {
            const copy = [...prev];
            copy[idx] = dto;
            return copy;
          }
          return [dto, ...prev];
        });
      }),
      api.onUpdateProgress(p => setUpdateProgress(p)),
      api.onShowUpdateTab(() => {
        if (privacyVeilRef.current) return;
        setSettingsTab("updates");
        setSettingsOpen(true);
        void checkUpdates(true);
      }),
      api.onOtpArrival(() => refresh()),
      api.onOtpExpired(() => refresh()),
      api.onOtpConfigChanged(cfg => setOtpConfig(cfg)),
      api.onTeamDispatchOpen(({ itemIds }) => {
        if (privacyVeilRef.current) return;
        setDispatchStagedIds(itemIds);
        setDispatchStudioOpen(true);
      }),
      api.onFocusMainItem(({ itemId }) => {
        if (privacyVeilRef.current) return;
        focusMainItemRef.current(itemId);
      }),
      api.onSpacesChanged(st => {
        if (disposed) return;
        spacesReadSeqRef.current += 1;
        setSpacesState(st);
        if (st.work_safe) setActiveSpace("work");
      }),
      api.onRemoteSettingsChanged(change => {
        if (disposed) return;
        if (change.controller_name) {
          notify("Remote setting updated", `${change.controller_name} updated ${change.change}.`);
        }
        scheduleRefresh();
        void refreshHotkeyPrefs(() => disposed);
        const spacesSeq = ++spacesReadSeqRef.current;
        void api.getSpacesState().then(st => {
          if (!disposed && spacesSeq === spacesReadSeqRef.current) {
            setSpacesState(st);
            if (st.work_safe) setActiveSpace("work");
          }
        }, () => {});
      }),
      api.onPasteStackChanged(nextStack => {
        setPasteStack(nextStack);
      }),
      api.onTeamOfferArrival(offer => {
        if (privacyVeilRef.current) {
          setVeiledTeamOffers(prev => [offer, ...prev.filter(o => o.dispatch_id !== offer.dispatch_id)]);
        } else {
          notify(`Share from ${offer.sender_display_name}`, offer.team_circle_name, {
            tone: "cyan", actionLabel: "Review", onAction: () => {
              setActiveCircleId(offer.team_circle_id);
              setSplitScope("team-inbox");
            },
          });
          void refreshTeams();
        }
      }),
    ];
    for (const l of stop) void l.catch(() => {});
    return () => {
      disposed = true;
      window.clearTimeout(refreshTimer);
      for (const l of stop) void l.then(un => un(), () => {});
    };
  }, [refresh, checkUpdates, notify, refreshTeams, refreshHotkeyPrefs]);

  // Native OS file drag-and-drop into Main Split captures into clipboard history
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void getCurrentWebview()
      .onDragDropEvent(event => {
        if (privacyVeilRef.current) return;
        const type = event.payload.type;
        if (type === "enter" || type === "over") {
          setHistoryDragActive(setupCompletedRef.current);
        } else if (type === "leave" || type === "drop") {
          setHistoryDragActive(false);
        }
        if (type === "drop" && event.payload.paths.length > 0 && setupCompletedRef.current) {
          void api.captureDroppedFiles(event.payload.paths).then(
            count => {
              notify("Captured dropped files", `${count} ${count === 1 ? "item" : "items"} added`);
              refresh();
            },
            err => notify("Couldn't capture dropped files", String(err), { tone: "error" }),
          );
        }
      })
      .then(fn => { if (disposed) fn(); else unlisten = fn; })
      .catch(() => {});
    return () => { disposed = true; unlisten?.(); };
  }, [notify, refresh]);

  const run = useCallback(async (task: () => Promise<unknown>, success?: string) => {
    try {
      await task();
      if (success) notify(success);
      refresh();
      return true;
    } catch (error) {
      notify("Couldn't complete action", String(error), { tone: "error" });
      return false;
    }
  }, [notify, refresh]);

  const changeAppearance = useCallback((nextRaw: Appearance) => {
    const next = normalizeAppearance(nextRaw);
    const seq = ++appearanceWriteSeq.current;
    startup.current = false;
    appearanceDirtyRef.current = true;
    pendingAppearanceWrites.current += 1;
    setAppearance(next);
    writeCachedAppearance(next);
    appearanceWrites.current = appearanceWrites.current.then(async () => {
      try {
        await api.setAppearance(next);
        savedAppearance.current = next;
      } catch (error) {
        if (seq === appearanceWriteSeq.current) {
          const fallback = savedAppearance.current;
          writeCachedAppearance(fallback);
          setAppearance(fallback);
        }
        notify("Couldn't save appearance", String(error), { tone: "error" });
      } finally {
        pendingAppearanceWrites.current = Math.max(0, pendingAppearanceWrites.current - 1);
      }
    });
  }, [notify]);

  // Map UI content filter chip -> history filters
  const applyContentFilter = useCallback((nextFilter: ContentFilterId) => {
    setContentFilter(nextFilter);
    setMoreFiltersOpen(false);
    if (nextFilter === "all") {
      history.filters({ kind: null, smartLens: null, pinned: false });
    } else if (nextFilter === "otp") {
      history.filters({ kind: null, smartLens: "codes", pinned: false });
    } else if (nextFilter === "pinned") {
      history.filters({ kind: null, smartLens: null, pinned: true });
    } else {
      const map: Record<string, ClipKind> = {
        image: "Image",
        link: "Url",
        code: "Code",
        file: "File",
        color: "Color",
        text: "Text",
      };
      history.filters({ kind: map[nextFilter] ?? null, smartLens: null, pinned: false });
    }
  }, [history]);

  const activeOtpCount = useMemo(() => {
    const now = Date.now();
    const fromItems = history.allItems.filter(
      it => Boolean(it.otp_info) && (!it.expires_at_ms || it.expires_at_ms > now),
    ).length;
    return Math.max(fromItems, history.summary?.active_otps ?? 0);
  }, [history.allItems, history.summary?.active_otps]);

  const inboxItemCount = activity.offers.length;

  // Reset detail-stage local state when active item changes
  const selectedItem = history.activeItem ?? null;
  const visibleImageId = useRef<string | undefined>(undefined);
  visibleImageId.current = privacyVeil ? undefined : selectedItem?.id;

  const syncToDevice = async (itemId: string, peer: PeerDto) => {
    try {
      const confirmed = await api.syncClipToPeer(itemId, peer.device_id);
      notify(
        confirmed ? `Confirmed by ${peer.device_name}` : `Waiting for ${peer.device_name}`,
        confirmed ? "Clip revision acknowledged" : "UniSync retries unconfirmed clips automatically",
        { tone: confirmed ? "em" : "amb" },
      );
      refresh();
    } catch (error) {
      notify("Could not sync clip", String(error), { tone: "error" });
    }
  };
  useEffect(() => {
    setOcrLensOpen(false);
    setOcrLiveText(null);
    setJwtDecodedView(false);
    setRichPlainView(false);
    setEditDraft(prev => (prev && prev.itemId === selectedItem?.id ? prev : null));
    setOtpMaskOverride(null);
  }, [selectedItem?.id]);

  activeClipIdRef.current = selectedItem?.id ?? null;

  // Complete deferred `Open in main window` selection once reconciled filters expose the item
  useEffect(() => {
    if (!pendingFocusItemId || splitScope !== "clips") return;
    const found = history.items.find(it => it.id === pendingFocusItemId);
    if (!found) return;
    if (spacesState.enabled && spacesState.work_safe && resolveClipSpace(found) !== "work") {
      setPendingFocusItemId(null);
      return;
    }
    const targetId = pendingFocusItemId;
    setPendingFocusItemId(null);
    history.select(targetId);
    window.requestAnimationFrame(() => {
      document.getElementById(`clip-${targetId}`)?.scrollIntoView({ block: "nearest" });
    });
  }, [pendingFocusItemId, splitScope, history.items, history.select, spacesState.enabled, spacesState.work_safe]);

  useEffect(() => {
    if (!pendingFocusItemId) return;
    const timer = window.setTimeout(() => {
      setPendingFocusItemId(current => (current === pendingFocusItemId ? null : current));
    }, 5000);
    return () => window.clearTimeout(timer);
  }, [pendingFocusItemId]);

  // Open Team Dispatch Studio with explicit staged IDs (CD-01, CD-11)
  const openDispatchWithIds = useCallback(
    (ids: string[]) => {
      if (privacyVeilRef.current) return;
      if (circles.length === 0) {
        pendingTeamSelection.current = ids.length ? [...ids] : selectedItem ? [selectedItem.id] : [];
        setTeamCircleModal({ open: true, tab: "create" });
        notify("Create or join a circle first", "Your selection is preserved once connected", { tone: "cyan" });
        return;
      }
      setDispatchStagedIds(ids.length > 0 ? ids : selectedItem ? [selectedItem.id] : []);
      setDispatchStudioOpen(true);
    },
    [circles.length, notify, selectedItem],
  );

  useEffect(() => {
    if (teamCircleModal.open || privacyVeil || !status?.setup_completed || !circles.length) return;
    const selection = pendingTeamSelection.current;
    if (!selection) return;
    pendingTeamSelection.current = null;
    setDispatchStagedIds(selection);
    setDispatchStudioOpen(true);
  }, [teamCircleModal.open, circles, privacyVeil, status?.setup_completed]);

  // Move single or multiple clips across Spaces + learning toast (CD-17)
  const moveClipSpace = useCallback(
    async (item: PasteItemDto, target: SpaceId) => {
      await api.setClipSpace(item.id, target);
      history.actions.patchItem?.({ ...item, space_id: target });
      const appName = item.source_app_name;
      notify(
        `Moved to ${target === "work" ? "Work" : "Personal"} Space`,
        appName ? `Always route ${appName} to ${target === "work" ? "Work" : "Personal"}?` : undefined,
        {
          tone: target === "work" ? "info" : "em",
          actionLabel: appName ? `Always route ${appName}` : undefined,
          onAction: appName
            ? () => {
                void api
                  .upsertSpaceRoutingRule({
                    rule_id: `learned-${appName.toLowerCase().replace(/[^a-z0-9]/g, "-")}`,
                    match_kind: "app_id",
                    pattern: appName,
                    target_space: target,
                    priority: 5,
                    enabled: true,
                  })
                  .then(next => {
                    setSpacesState(next);
                    notify(`Learned Auto-Route: ${appName} → ${target === "work" ? "Work" : "Personal"}`);
                  });
              }
            : undefined,
        },
      );
      refresh();
    },
    [history.actions, notify, refresh],
  );

  const bridgeClipOnce = useCallback(
    async (item: PasteItemDto) => {
      const currentSp = item.space_id ?? resolveClipSpace(item);
      const target: SpaceId = currentSp === "work" ? "personal" : "work";
      const res = await api.bridgeClipOnce(item.id, target, 900);
      history.actions.patchItem?.({
        ...item,
        is_bridged: true,
        bridged_expires_at_ms: res.expires_at_ms,
      });
      notify(
        `Bridged once to ${target === "work" ? "Work" : "Personal"} Space`,
        "15m ephemeral auto-burn · zero permanent cross-space residue",
        { tone: "amb" },
      );
    },
    [history.actions, notify],
  );

  const toggleWorkSafe = useCallback(async () => {
    if (!spacesState.enabled) return;
    try {
      const next = await api.setWorkSafe(!spacesState.work_safe);
      spacesReadSeqRef.current += 1;
      setSpacesState(next);
      if (next.work_safe) {
        setActiveSpace("work");
        notify("Work Safe engaged", "Personal Space locked behind shield");
      } else {
        notify("Work Safe released", "Personal Space unlocked");
      }
    } catch (error) {
      notify("Couldn't update Work Safe", String(error), { tone: "error" });
    }
  }, [spacesState.enabled, spacesState.work_safe, notify]);

  const cycleSpaceShortcut = useCallback(() => {
    if (!spacesState.enabled) return;
    if (spacesState.work_safe) {
      notify("Personal Space locked by Work Safe", "Disable Work Safe to view Personal clips", { tone: "amb" });
      return;
    }
    setSplitScope("clips");
    setActiveSpace(prev => (prev === "personal" ? "work" : prev === "work" ? "both" : "personal"));
  }, [spacesState.enabled, spacesState.work_safe, notify]);

  function hideContent() {
    if (privacy.saving) return;
    privacyVeilRef.current = true;
    void privacy.change(true);
  }

  useEffect(() => {
    if (!privacyVeil && veiledTeamOffers.length > 0) {
      setVeiledTeamOffers([]);
      void refreshTeams();
    }
  }, [privacyVeil, veiledTeamOffers.length, refreshTeams]);

  // Global keyboard shortcuts inside Main Split (100% CD-01–CD-19 compliant, quit chord reserved by OS)
  // The keyed preview owns the download. Consume the menu request in this
  // render cycle so revisiting the same item cannot reopen its viewer.
  useEffect(() => {
    if (openImageId) setOpenImageId(null);
  }, [openImageId]);

  const modalOpen = settingsOpen || pairModalOpen || teamCircleModal.open || dispatchStudioOpen || proofModalOpen || !!confirm;
  const upgradeGuide = useUpgradeGuide(status, modalOpen || privacyVeil);
  const hasBlockingModal = !!(upgradeGuide || modalOpen || status?.nearby_pairing?.incoming || activity.requests.length);
  const keydownRef = useRef<(event: KeyboardEvent) => void>(() => {});
  keydownRef.current = (event: KeyboardEvent) => {
    if (!status?.setup_completed || privacyVeilRef.current || event.isComposing) return;
    if (isPrivacyShortcut(event, IS_MAC)) {
      event.preventDefault();
      hideContent();
      return;
    }

    if (clipCtxMenu) return;
    if (hasBlockingModal || document.querySelector("[data-image-viewer]")) {
      return;
    }
    const target = event.target instanceof HTMLElement ? event.target : null;
    const inInput = Boolean(target?.isContentEditable || target?.closest("input, textarea, select, [contenteditable]"));
    const inSearch = target === searchRef.current;
    const mod = event.metaKey || event.ctrlKey;
    const key = event.key.toLowerCase();

    // ⌘K / Ctrl+K or / focuses Search
    if ((mod && (key === "k" || key === "f")) || (!inInput && key === "/")) {
      event.preventDefault();
      setSplitScope("clips");
      window.requestAnimationFrame(() => {
        searchRef.current?.focus();
        searchRef.current?.select();
      });
      return;
    }

    // ⌘, / Ctrl+, opens Settings Modal
    if (shouldOpenSettingsShortcut(event)) {
      event.preventDefault();
      setSettingsOpen(v => !v);
      return;
    }

    // ⌘D / Ctrl+D toggles Blip-style Devices Popover
    if (mod && !event.shiftKey && key === "d") {
      event.preventDefault();
      setDevicesOpen(v => !v);
      return;
    }

    // ⌘⇧I / Ctrl+Shift+I toggles Team Inbox
    if (mod && event.shiftKey && key === "i") {
      event.preventDefault();
      setSplitScope(prev => (prev === "team-inbox" ? "clips" : "team-inbox"));
      return;
    }

    // ⌘` / Ctrl+` switches Space (CD-18)
    if (mod && key === "`" && spacesState.enabled) {
      event.preventDefault();
      cycleSpaceShortcut();
      return;
    }

    // ⌘⇧S / Ctrl+Shift+S opens Split-Route Team Dispatch Studio when ≥1 item selected (CD-01)
    if (mod && event.shiftKey && key === "s") {
      if (history.multi.length > 0 || selectedItem) {
        event.preventDefault();
        openDispatchWithIds(history.multi.length > 0 ? history.multi : [selectedItem!.id]);
      }
      return;
    }

    // ⌘⇧E / Ctrl+Shift+E loads selection to Paste Stack when ≥2 selected (CD-04, CD-07)
    if (mod && event.shiftKey && key === "e") {
      if (history.multi.length >= 2) {
        event.preventDefault();
        void history.loadSelectedToStack(history.multi);
      }
      return;
    }

    // Layered Escape
    if (key === "escape" && (!inInput || inSearch)) {
      event.preventDefault();
      if (devicesOpen) setDevicesOpen(false);
      else if (moreFiltersOpen) setMoreFiltersOpen(false);
      else if (editDraft) setEditDraft(null);
      else if (history.multi.length > 0) history.clearSelection();
      else if (history.query) history.filters({ query: "" });
      else searchRef.current?.blur();
      return;
    }

    if (splitScope !== "clips") return;

    // Keyboard context menu invocation (Shift+F10 / ContextMenu)
    if (!privacyVeil && !isEditableContextTarget(event.target) && isContextMenuKeyboardShortcut(event)) {
      event.preventDefault();
      const focusedId = resolveFocusedClipId(event.target, document.activeElement);
      const ctxTarget = resolveContextMenuTarget({
        focusedId,
        activeId: selectedItem?.id ?? null,
        selectedIds: history.multi,
        visibleItems: history.items,
        trigger: "keyboard",
      });
      if (!ctxTarget) return;
      const rowEl = document.getElementById(`clip-${ctxTarget.primaryItem.id}`);
      const focusedEl =
        event.target instanceof HTMLElement && rowEl?.contains(event.target)
          ? event.target
          : document.activeElement instanceof HTMLElement && rowEl?.contains(document.activeElement)
            ? document.activeElement
            : rowEl;
      const anchor = rowEl
        ? anchorFromElementRect(rowEl.getBoundingClientRect())
        : masterScrollRef.current
          ? anchorFromElementRect(masterScrollRef.current.getBoundingClientRect())
          : anchorFromPointer(160, 140);
      setDevicesOpen(false);
      setMoreFiltersOpen(false);
      setClipCtxMenu({
        mode: ctxTarget.mode,
        targetIds: ctxTarget.items.map(it => it.id),
        primaryId: ctxTarget.primaryItem.id,
        anchor,
        trigger: "keyboard",
        restoreFocusEl: focusedEl,
      });
      return;
    }

    // Arrow Up/Down navigation (+ Shift range selection, scroll-into-view, near-end prefetch)
    if ((!inInput || inSearch) && (key === "arrowup" || key === "arrowdown")) {
      event.preventDefault();
      if (history.items.length === 0) return;
      const idx = history.items.findIndex(i => i.id === selectedItem?.id);
      const baseIdx = idx >= 0 ? idx : 0;
      const nextIdx = Math.min(Math.max(baseIdx + (key === "arrowup" ? -1 : 1), 0), history.items.length - 1);
      const next = history.items[nextIdx];
      if (next) {
        history.select(next.id, event.shiftKey ? "range" : undefined);
        if (!inSearch && masterScrollRef.current?.contains(document.activeElement)) {
          window.requestAnimationFrame(() => {
            document.getElementById(`clip-${next.id}`)?.focus({ preventScroll: false });
          });
        } else {
          window.requestAnimationFrame(() => {
            document.getElementById(`clip-${next.id}`)?.scrollIntoView({ block: "nearest" });
          });
        }
        if (
          key === "arrowdown" &&
          shouldPrefetchForKeyboard(nextIdx, history.items.length, history.hasMore)
        ) {
          void history.loadMoreAuto();
        }
      }
      return;
    }

    if (inInput) return;

    // ⌘A / Ctrl+A Select All visible
    if (mod && key === "a") {
      event.preventDefault();
      history.selectAllVisible(history.items);
      return;
    }

    // ⌘Z / Ctrl+Z Undo removal
    if (mod && key === "z" && history.canUndo()) {
      event.preventDefault();
      history.undo();
      return;
    }

    if (!selectedItem) return;

    // Bare X (ONLY when list focused in Main Split per CD-03) or Shift+Space toggles multi-select
    if (
      (key === "x" && !mod && !event.altKey) ||
      (event.shiftKey && key === " ")
    ) {
      event.preventDefault();
      history.toggle(selectedItem.id);
      return;
    }

    if (key === "enter") {
      if (target?.closest('button, a[href], [role="button"], [role="menuitem"]')) return;
      event.preventDefault();
      history.actions.copy(selectedItem, event.shiftKey, false);
    } else if ((mod && key === "p") || (!mod && key === "p")) {
      event.preventDefault();
      history.actions.pin(selectedItem);
    } else if (key === "delete" || (mod && key === "backspace")) {
      event.preventDefault();
      const targets =
        history.multi.length > 0
          ? history.items.filter(it => history.multi.includes(it.id))
          : [selectedItem];
      history.actions.remove(targets);
    }
  };

  useEffect(() => {
    const handler = (e: KeyboardEvent) => keydownRef.current(e);
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, []);

  // Responsive Row-2 Chip Calculation (CD-09: 728–959px -> 3 + Type▾, 960–1119px -> 5 + More▾, 1120px+ -> 6 + More▾)
  const { primaryChips, overflowChips, overflowButtonLabel } = useMemo(() => {
    const allOrdered: { id: ContentFilterId; label: string }[] = [
      { id: "all", label: "All" },
      ...(activeOtpCount > 0 ? [{ id: "otp" as const, label: `2FA (${activeOtpCount})` }] : []),
      { id: "image", label: "Images" },
      { id: "link", label: "Links" },
      { id: "code", label: "Code" },
      { id: "file", label: "Files" },
      { id: "color", label: "Colors" },
      { id: "text", label: "Text" },
      { id: "pinned", label: "Pinned" },
    ];
    if (windowWidth < 960) {
      const prim: { id: ContentFilterId; label: string }[] = [
        { id: "all", label: "All" },
        { id: "image", label: "Images" },
        { id: "file", label: "Files" },
      ];
      const primSet = new Set(prim.map(p => p.id));
      return {
        primaryChips: prim,
        overflowChips: allOrdered.filter(c => !primSet.has(c.id)),
        overflowButtonLabel: "Type",
      };
    }
    const maxPrimary = windowWidth < 1120 ? 5 : 6;
    return {
      primaryChips: allOrdered.slice(0, maxPrimary),
      overflowChips: allOrdered.slice(maxPrimary),
      overflowButtonLabel: "More",
    };
  }, [windowWidth, activeOtpCount]);

  // Group clips chronologically for Master Stream with truthful truncated-tail counts
  const groupedItems = history.groups;

  const selectedIdSet = useMemo(() => new Set(history.multi), [history.multi]);

  const historyFooterView = useMemo(
    () =>
      getHistoryFooterView({
        visibleCount: history.items.length,
        totalCount: history.totalCount,
        hasMore: history.hasMore,
        loadingInitial: history.loading,
        loadingMore: history.loadingMore,
        loadMoreError: history.loadMoreError || null,
        autoFillPaused: history.autoFillPaused,
      }),
    [
      history.items.length,
      history.totalCount,
      history.hasMore,
      history.loading,
      history.loadingMore,
      history.loadMoreError,
      history.autoFillPaused,
    ],
  );

  // Device fleet for Blip-style Devices ▾ popover
  const sortedPeers = useMemo(() => sortCirclePeers(status?.peers ?? []), [status?.peers]);
  const remotePeers = useMemo(() => sortedPeers.filter(p => !p.is_self), [sortedPeers]);
  const onlinePeerCount = useMemo(
    () => sortedPeers.filter(p => p.is_self || p.connected).length,
    [sortedPeers],
  );
  const filteredPopoverPeers = useMemo(() => {
    const q = deviceSearch.trim().toLowerCase();
    return sortedPeers.filter(p => {
      const online = p.is_self || p.connected;
      if (deviceStatusTab === "online" && !online) return false;
      if (deviceStatusTab === "offline" && online) return false;
      if (!q) return true;
      return p.device_name.toLowerCase().includes(q) || p.platform.toLowerCase().includes(q);
    });
  }, [sortedPeers, deviceSearch, deviceStatusTab]);

  // Selected item detail metadata
  const selectedReceipt = useMemo(
    () => (selectedItem && status ? computeDeliveryReceipt(selectedItem, status.peers, status.clipboard_download_policy) : null),
    [selectedItem, status],
  );
  const selectedShieldFindings = useMemo(
    () =>
      selectedItem
        ? screenItemLocally(selectedItem, { spacesEnabled: spacesState.enabled }).filter(f => f.layer <= 5)
        : [],
    [selectedItem, spacesState.enabled],
  );
  const selectedCleanUrl = useMemo(
    () => (selectedItem && selectedItem.primary_type === "Url" ? stripTrackingParams(selectedItem.preview_text) : null),
    [selectedItem],
  );
  const selectedColorBundle = useMemo(
    () => (selectedItem?.color_info ? formatColorModes(selectedItem.color_info) : null),
    [selectedItem],
  );
  const selectedColorVals = useMemo(
    () => (selectedItem?.color_info ? colorValues(selectedItem.color_info) : null),
    [selectedItem],
  );
  const selectedColorContrast = useMemo(
    () => (selectedItem?.color_info ? colorContrast(selectedItem.color_info) : null),
    [selectedItem],
  );
  const selectedJwt = useMemo(() => {
    if (!selectedItem || selectedItem.otp_info) return null;
    const ent = selectedItem.detected_entities?.find(e => e.kind === "jwt");
    if (ent) return parseJwtEntity(ent);
    const trimmed = selectedItem.preview_text.trim();
    if (/^eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}$/.test(trimmed)) {
      return parseJwtEntity({
        kind: "jwt",
        value: trimmed,
        label: "JWT",
        action_url: null,
        metadata: null,
      });
    }
    return null;
  }, [selectedItem]);
  const selectedJson = useMemo(
    () => (selectedItem && !selectedItem.otp_info ? inspectJsonText(selectedItem.preview_text) : null),
    [selectedItem],
  );
  const matchingPlugins = useMemo(() => {
    if (!selectedItem) return [];
    const k = kindOf(selectedItem);
    return plugins.filter(
      p =>
        p.approved &&
        !p.needs_reapproval &&
        (p.supported_types.length === 0 ||
          p.supported_types.some(
            t =>
              t === "*" ||
              t.toLowerCase() === selectedItem.primary_type.toLowerCase() ||
              t.toLowerCase() === k.toLowerCase(),
          )),
    );
  }, [plugins, selectedItem]);

  const activeCircle = useMemo(
    () => circles.find(c => c.team_circle_id === activeCircleId) ?? circles[0] ?? null,
    [circles, activeCircleId],
  );

  // Main Split Clip Context Menu resolution, auto-close, declarative builder & action dispatch
  const resolvedCtxTarget = useMemo(() => {
    if (!clipCtxMenu) return null;
    const byId = new Map(history.items.map(item => [item.id, item]));
    const liveItems = clipCtxMenu.targetIds
      .map(id => byId.get(id))
      .filter((item): item is PasteItemDto => Boolean(item));
    if (liveItems.length !== clipCtxMenu.targetIds.length || liveItems.length === 0) {
      return null;
    }
    if (clipCtxMenu.mode === "multi" && liveItems.length < 2) {
      return null;
    }
    const primaryItem = byId.get(clipCtxMenu.primaryId) ?? liveItems[0];
    if (!primaryItem) return null;
    return {
      mode: clipCtxMenu.mode,
      items: liveItems,
      primaryItem,
    };
  }, [clipCtxMenu, history.items]);

  useEffect(() => {
    if (!clipCtxMenu) return;
    if (privacyVeil || hasBlockingModal || splitScope !== "clips" || !resolvedCtxTarget) {
      setClipCtxMenu(null);
    }
  }, [clipCtxMenu, privacyVeil, hasBlockingModal, splitScope, resolvedCtxTarget]);

  const ctxMenuHeader = useMemo(
    () => (resolvedCtxTarget ? getSafeContextMenuHeader(resolvedCtxTarget.items) : null),
    [resolvedCtxTarget],
  );

  const ctxMenuSections = useMemo(() => {
    if (!resolvedCtxTarget) return [];
    const primary = resolvedCtxTarget.primaryItem;
    const cachedOcr = ctxOcrById[primary.id];
    const menuPrimary = cachedOcr && !primary.ocr_text ? { ...primary, ocr_text: cachedOcr } : primary;
    const isPrimarySelected = selectedItem?.id === primary.id;
    return buildClipContextMenuSections({
      mode: resolvedCtxTarget.mode,
      items: resolvedCtxTarget.items,
      primaryItem: menuPrimary,
      surface: "main",
      capabilities: {
        nativeClipboard: Boolean(status?.native_clipboard),
        canAutoPaste: Boolean(status?.native_clipboard),
        canToggleOtpMask: true,
        otpMasked: isPrimarySelected
          ? (otpMaskOverride ?? otpConfig.mask_by_default)
          : otpConfig.mask_by_default,
        canImageViewer: true,
        canOcr: true,
        canKeepOffline: true,
        canOpenFile: true,
        canDownloadFile: true,
        canToggleJwtDecode: true,
        jwtDecoded: Boolean(isPrimarySelected && jwtDecodedView),
        canTogglePlainDiff: true,
        richPlainView: Boolean(isPrimarySelected && richPlainView),
        canEdit: true,
        canPasteStack: true,
        inPasteStack: Boolean(pasteStack?.items.some(i => i.item_id === primary.id)),
        canSequentialPaste: Boolean(status?.native_clipboard),
        spacesEnabled: spacesState.enabled,
        workSafe: spacesState.work_safe,
        canQuickLook: false,
        canOpenInMain: false,
        canDeliveryProof: true,
        canSelectToggle: true,
        isSelected: history.multi.includes(primary.id),
        canTeamDispatch: true,
        canClearSelection: history.multi.length > 0,
        canOpenActionUrl: true,
        isMac: IS_MAC,
      },
    });
  }, [
    resolvedCtxTarget,
    ctxOcrById,
    selectedItem?.id,
    status?.native_clipboard,
    otpMaskOverride,
    otpConfig.mask_by_default,
    jwtDecodedView,
    richPlainView,
    pasteStack,
    spacesState.enabled,
    spacesState.work_safe,
    history.multi,
  ]);

  const closeClipCtxMenu = useCallback(() => {
    setClipCtxMenu(null);
  }, []);

  const handleMainContextMenuSelect = useCallback((entry: ContextMenuEntry<ClipContextActionId>) => {
    if (!resolvedCtxTarget) return;
    const item = resolvedCtxTarget.primaryItem;
    const targetItems = resolvedCtxTarget.items;

    switch (entry.id) {
      // Single OTP
      case "paste-otp":
        history.actions.pasteOtp?.(item);
        break;
      case "copy-otp":
        history.actions.copyOtp?.(item);
        break;
      case "toggle-otp-mask":
        if (selectedItem?.id !== item.id) history.select(item.id);
        setOtpMaskOverride(prev => !(prev ?? otpConfig.mask_by_default));
        break;
      case "burn-otp":
        history.actions.burnOtp?.(item);
        break;
      case "dismiss-otp":
        history.actions.dismissOtp?.(item, false);
        break;
      case "dismiss-otp-suppress":
        history.actions.dismissOtp?.(item, true);
        break;

      // Single non-OTP Copy / Paste
      case "copy":
        history.actions.copy(item, false, false);
        break;
      case "auto-paste":
        history.actions.copy(item, false, true);
        break;
      case "copy-plain":
        history.actions.copy(item, true, false);
        break;
      case "paste-plain":
        history.actions.copy(item, true, true);
        break;

      // Single type-specific smart actions
      case "open-link":
        void api.openLink(item.id).catch(err =>
          notify("Couldn't open link", String(err), { tone: "error" }),
        );
        break;
      case "copy-clean-url": {
        const clean = entry.meta?.copyValue ?? stripTrackingParams(item.preview_text).cleanUrl;
        copyValue(clean, (t, d) => notify(t, d), "Clean link copied");
        break;
      }
      case "copy-markdown-link":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, (t, d) => notify(t, d), "Markdown link copied");
        }
        break;
      case "view-image":
        if (selectedItem?.id !== item.id) history.select(item.id);
        setOpenImageId(item.id);
        break;
      case "run-ocr": {
        const targetId = item.id;
        const reqSeq = ++ctxOcrReqRef.current;
        if (selectedItem?.id !== targetId) {
          history.select(targetId);
          activeClipIdRef.current = targetId;
        }
        void (async () => {
          setOcrBusy(true);
          try {
            const text = await api.runOcr(targetId, false);
            if (text) {
              ctxOcrByIdRef.current = { ...ctxOcrByIdRef.current, [targetId]: text };
              setCtxOcrById(prev => ({ ...prev, [targetId]: text }));
            }
            if (ctxOcrReqRef.current === reqSeq && activeClipIdRef.current === targetId && visibleImageId.current === targetId) {
              setOcrLiveText(text || "No text detected.");
              setOcrLensOpen(true);
            }
            notify(text ? "Text extracted (OCR)" : "No text detected");
            refresh();
          } catch (err) {
            if (ctxOcrReqRef.current === reqSeq) {
              notify("OCR failed", privacyVeilRef.current ? undefined : String(err), { tone: "error" });
            }
          } finally {
            if (ctxOcrReqRef.current === reqSeq) {
              setOcrBusy(false);
            }
          }
        })();
        break;
      }
      case "copy-ocr": {
        const ocrText = ctxOcrByIdRef.current[item.id] ?? ctxOcrById[item.id] ?? item.ocr_text;
        if (ocrText) {
          copyValue(ocrText, (t, d) => notify(t, d), "Extracted text copied");
        }
        break;
      }
      case "keep-offline":
        void run(async () => {
          const updated = await api.keepClipboardItemOffline(item.id);
          if (updated) history.actions.patchItem?.(updated);
        }, "Kept offline");
        break;
      case "open-file":
        void run(() => api.fileItemAction(item.id, "open"));
        break;
      case "download-file":
        void (async () => {
          try {
            const savedPath = await api.fileItemAction(item.id, "download");
            const veiled = privacyVeilRef.current;
            notify(
              "Saved to Downloads",
              veiled ? undefined : savedPath || undefined,
              !veiled && savedPath
                ? {
                    actionLabel: IS_MAC ? "Reveal in Finder" : "Show file",
                    onAction: () => {
                      void api.revealPath(savedPath).catch(err =>
                        notify("Couldn't reveal file", privacyVeilRef.current ? undefined : String(err), { tone: "error" }),
                      );
                    },
                  }
                : undefined,
            );
            refresh();
          } catch (err) {
            notify("Couldn't download file", privacyVeilRef.current ? undefined : String(err), { tone: "error" });
          }
        })();
        break;
      case "copy-color-hex":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, (t, d) => notify(t, d), "Copied HEX");
        }
        break;
      case "copy-color-rgb":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, (t, d) => notify(t, d), "Copied RGB");
        }
        break;
      case "copy-color-oklch":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, (t, d) => notify(t, d), "Copied OKLCH");
        }
        break;
      case "copy-json-pretty":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, (t, d) => notify(t, d), "Formatted JSON copied");
        }
        break;
      case "copy-json-minify":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, (t, d) => notify(t, d), "Minified JSON copied");
        }
        break;
      case "toggle-jwt-decode":
        if (selectedItem?.id !== item.id) history.select(item.id);
        setJwtDecodedView(v => !v);
        break;
      case "copy-jwt-claims":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, (t, d) => notify(t, d), "JWT claims copied");
        }
        break;
      case "copy-code-fence":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, (t, d) => notify(t, d), "Markdown fence copied");
        }
        break;
      case "open-entity-action":
        if (entry.meta?.actionUrl) {
          history.actions.openActionUrl?.(entry.meta.actionUrl);
        }
        break;
      case "toggle-plain-diff":
        if (selectedItem?.id !== item.id) history.select(item.id);
        setRichPlainView(v => !v);
        break;
      case "edit-text":
        if (selectedItem?.id !== item.id) history.select(item.id);
        else history.setActive(item.id);
        setEditDraft({
          itemId: item.id,
          text: item.preview_text,
          html: item.html_content ?? "",
        });
        break;

      // Single organize & workflow
      case "toggle-pin":
        history.actions.pin(item);
        break;
      case "toggle-paste-stack":
        void (async () => {
          try {
            const currentStack = pasteStack ?? (await api.getPasteStackState().catch(() => null));
            const inStack = Boolean(currentStack?.items.some(i => i.item_id === item.id));
            const next = inStack
              ? await api.dequeuePasteStack(item.id)
              : await api.enqueuePasteStack(item.id, {
                  preview_text: item.preview_text,
                  primary_type: item.primary_type,
                  origin_device_name: item.origin_device_name,
                  is_otp: Boolean(item.otp_info),
                  expires_at_ms: item.expires_at_ms ?? null,
                });
            setPasteStack(next);
            notify(inStack ? "Removed from Paste Stack" : "Added to Paste Stack");
          } catch (err) {
            notify("Couldn't update Paste Stack", String(err), { tone: "error" });
          }
        })();
        break;
      case "move-space-work":
        void moveClipSpace(item, "work");
        break;
      case "move-space-personal":
        if (!spacesState.work_safe) {
          void moveClipSpace(item, "personal");
        }
        break;
      case "bridge-space-once":
        if (!spacesState.work_safe) {
          void bridgeClipOnce(item);
        }
        break;
      case "quick-look":
      case "open-in-main":
        break;
      case "delivery-proof":
        if (selectedItem?.id !== item.id) history.select(item.id);
        setProofModalOpen(true);
        break;
      case "toggle-select":
        history.toggle(item.id, true);
        break;
      case "team-dispatch":
        openDispatchWithIds([item.id]);
        break;

      // Single destructive
      case "remove":
        history.actions.remove([item]);
        break;

      // Multi-selection batch actions
      case "load-paste-stack":
        void history.loadSelectedToStack(targetItems.map(it => it.id));
        break;
      case "paste-sequential":
        void (async () => {
          try {
            await api.pasteSequential(targetItems.map(it => it.id), false);
            notify(`Pasting ${targetItems.length} clips sequentially`);
          } catch (err) {
            notify("Couldn't paste sequentially", String(err), { tone: "error" });
          }
        })();
        break;
      case "batch-pin":
        void history.setPinnedBatch(targetItems, true);
        break;
      case "batch-unpin":
        void history.setPinnedBatch(targetItems, false);
        break;
      case "batch-move-work":
        void (async () => {
          try {
            const toMove = targetItems.filter(it => (it.space_id ?? resolveClipSpace(it)) !== "work");
            for (const it of toMove) {
              await api.setClipSpace(it.id, "work");
              history.actions.patchItem?.({ ...it, space_id: "work" });
            }
            notify(`Moved ${toMove.length || targetItems.length} clips to Work Space`, undefined, { tone: "info" });
            history.clearSelection();
            refresh();
          } catch (err) {
            notify("Couldn't move clips to Work Space", String(err), { tone: "error" });
          }
        })();
        break;
      case "batch-move-personal":
        if (spacesState.work_safe) break;
        void (async () => {
          try {
            const toMove = targetItems.filter(it => (it.space_id ?? resolveClipSpace(it)) !== "personal");
            for (const it of toMove) {
              await api.setClipSpace(it.id, "personal");
              history.actions.patchItem?.({ ...it, space_id: "personal" });
            }
            notify(`Moved ${toMove.length || targetItems.length} clips to Personal Space`, undefined, { tone: "em" });
            history.clearSelection();
            refresh();
          } catch (err) {
            notify("Couldn't move clips to Personal Space", String(err), { tone: "error" });
          }
        })();
        break;
      case "batch-team-dispatch":
        openDispatchWithIds(targetItems.map(it => it.id));
        break;
      case "clear-selection":
        history.clearSelection();
        break;
      case "batch-remove":
        history.actions.remove(targetItems);
        break;
      default: {
        const _exhaustive: never = entry.id;
        void _exhaustive;
      }
    }
  }, [
    resolvedCtxTarget,
    history,
    selectedItem?.id,
    otpConfig.mask_by_default,
    notify,
    ocrBusy,
    ocrLiveText,
    ctxOcrById,
    refresh,
    run,
    pasteStack,
    moveClipSpace,
    spacesState.work_safe,
    bridgeClipOnce,
    openDispatchWithIds,
  ]);

  // Startup / Failure Splash
  if (!status) {
    return (
      <div className="aether-app">
        <div className="aether-shell" style={{ maxWidth: "100%", height: "100vh", borderRadius: 0, border: "none" }}>
          <main className="welcome-stage">
            <div className="prism-monolith" aria-hidden="true"><Brand size={48} /></div>
            <h1 className="prism-title" style={{ fontSize: 22 }}>UniSync</h1>
            <p style={{ fontSize: 12, color: "var(--ink-2)" }} role="status">
              {failure ? "Couldn't connect to local UniSync engine" : "Opening encrypted vault…"}
            </p>
            {failure && (
              <>
                <small className="mono" style={{ color: "var(--sig-rose)", maxWidth: 420, wordBreak: "break-word" }}>{failure}</small>
                <button type="button" className="btn pri" onClick={() => void loadStatus()}>Try again</button>
              </>
            )}
          </main>
        </div>
      </div>
    );
  }

  const request = activity.requests[0];
  const waiting = activity.waiting[0];
  async function cancelTeamRequest(id: string) {
    try {
      await api.respondTeamNearbyJoin(id, false);
      if (previousWait.current?.id === id) previousWait.current = null;
      pendingTeamSelection.current = null;
      setTeamNotice("Request cancelled.");
    } catch {
      setTeamNotice("Couldn’t cancel the request. Check your circle list.");
    }
    await refreshTeams();
  }
  const teamRequests = request && !status.nearby_pairing?.incoming ? (
    <TeamRequestDialog key={request.request_id} request={request} circles={circles} onFailure={message => {
      // The native prompt disappears before the guest confirms installation.
      setTeamNotice(message);
      void refreshTeams();
    }} onDecision={id => {
      setTeamNotice("");
      if (id) { setActiveCircleId(id); setSplitScope("team-inbox"); }
      void refreshTeams();
    }} />
  ) : null;
  const teamStatus = (waiting || teamNotice || teamsError) && (
    <div className="dash-toolbar" role="status" style={{ justifyContent: "center", flexWrap: "wrap" }}>
      {teamsError ? "Teams couldn’t refresh." : waiting ?
        `Waiting for ${waiting.device_name} · Compare code ${waiting.verification_code}` : teamNotice}
      {teamsError ? <button className="btn xs" onClick={() => void refreshTeams()}>Retry</button> :
        waiting ? <button className="btn xs" onClick={() => void cancelTeamRequest(waiting.request_id)}>Cancel</button> :
        <button className="btn xs" onClick={() => setTeamNotice("")}>Dismiss</button>}
    </div>
  );

  function acceptedCircle(c: TeamCircleDto) {
    setCircles(prev => [c, ...prev.filter(other => other.team_circle_id !== c.team_circle_id)]);
    setActiveCircleId(c.team_circle_id);
    setSplitScope("team-inbox");
    setTeamNotice(`${c.name} is ready. Open Teams to share selected items.`);
    void refreshTeams();
  }
  function closeCircleModal(continuing = false) {
    if (!continuing && !circles.length) pendingTeamSelection.current = null;
    setTeamCircleModal(prev => ({ ...prev, open: false }));
    void refreshTeams();
  }
  const teamCandidates = nearby.filter(device =>
    device.device_id !== status.device_id && !status.peers.some(peer => peer.device_id === device.device_id));

  // Stage 0 & 1 Onboarding (Welcome Prism & Pair Radar)
  if (!status.setup_completed) {
    return (
      <>
        {teamStatus}
        {teamRequests}
        {status.nearby_pairing?.incoming && (
          <PairingRequestDialog key={status.nearby_pairing.request_id} prompt={status.nearby_pairing} run={run}
            onTeam={() => setTeamCircleModal({ open: true, tab: "create" })} />
        )}
        <OnboardingFlow
          teamReady={circles.length > 0}
          status={status}
          nearby={nearby}
          onRefreshNearby={refreshNearby}
          onOpenTeamJoin={() => setTeamCircleModal({ open: true, tab: "join" })}
          onComplete={async (name, capture, auto, enableSp) => {
            await run(async () => {
              await api.completeSetup(name, capture, auto);
              if (enableSp) {
                const sp = await api.setSpacesEnabled(true);
                setSpacesState(sp);
              }
            });
          }}
          run={run}
          notify={(t, d) => notify(t, d)}
        />
        <TeamCircleModal
          open={teamCircleModal.open}
          nearby={teamCandidates}
          onRefreshNearby={refreshNearby}
          initialTab={teamCircleModal.tab}
          circles={circles}
          activeCircleId={activeCircleId}
          onClose={closeCircleModal}
          onCircleCreatedOrJoined={acceptedCircle}
          notify={(t, d) => notify(t, d, { tone: "cyan" })}
        />
      </>
    );
  }

  // Replace the entire interactive shell, including popovers, dialogs and toasts.
  if (privacyVeil) {
    if (privacy.loading) return null;
    const showContent = () => void privacy.change(false);
    return (
      <div className="aether-app">
        <div className="aether-shell" style={{ maxWidth: "100%", height: "100vh", borderRadius: 0, border: "none" }}>
          <header className="top-bar">
            <div className="brand"><Brand size={20} /> UniSync</div>
          </header>
          <main className="veil-stage">
            <div className="veil-card" id="privacyVeilCard">
              <ShieldCheckIcon size={24} active color="var(--sig-amber)" />
              <h1 ref={hiddenHeading} tabIndex={-1} style={{ fontSize: 16, fontWeight: 630 }}>Content hidden</h1>
              {privacy.failed ? (
                <div role="alert">
                  {privacy.failed === "show" ? "Couldn’t show content. Your clips are still hidden."
                    : privacy.failed === "read" ? "Couldn’t check privacy settings. Content is hidden here."
                    : "Couldn’t confirm privacy in other windows."}
                  <button type="button" className="btn sm" disabled={privacy.saving} onClick={privacy.retry}>Retry</button>
                </div>
              ) : (
                <p role="status" style={{ fontSize: 12, color: "var(--ink-2)", lineHeight: 1.5 }}>
                  Clipboard history, previews and codes are hidden across UniSync. Capture and sync settings stay the same.
                </p>
              )}
              {veiledTeamOffers.length > 0 && (
                <span>{veiledTeamOffers.length} Team {veiledTeamOffers.length === 1 ? "arrival" : "arrivals"} waiting</span>
              )}
              <PrivacyToggle hidden isMac={IS_MAC} disabled={privacy.saving || privacy.failed === "read"} onToggle={showContent} className="btn pri" />
            </div>
          </main>
          <footer className="bottom-bar" style={{ justifyContent: "flex-end" }}>
            <PrivacyToggle hidden isMac={IS_MAC} disabled={privacy.saving || privacy.failed === "read"} onToggle={showContent} />
          </footer>
        </div>
      </div>
    );
  }

  const pendingIncomingTransfers = transfers.filter(t => t.direction === "incoming" && t.status === "offered");
  const overflowFilterActive = overflowChips.some(c => c.id === contentFilter);
  const selectedSpaceId: SpaceId = selectedItem ? selectedItem.space_id ?? resolveClipSpace(selectedItem) : "personal";
  const selectedEditable = Boolean(
    selectedItem &&
      !selectedItem.otp_info &&
      ["Text", "Code", "Rich", "Url"].includes(kindOf(selectedItem)),
  );

  return (
    <div
      className="aether-app"
      onClick={() => {
        if (devicesOpen) setDevicesOpen(false);
        if (moreFiltersOpen) setMoreFiltersOpen(false);
      }}
    >
      <div className="aether-shell" style={{ maxWidth: "100%", height: "100vh", borderRadius: 0, border: "none" }}>
        {/* =================================================================
            ROW 1 — TOP BAR (46px · Strict CD-09 + CD-18 Progressive Scope)
            ================================================================= */}
        <header className="top-bar">
          <div className="top-left">
            <div className="brand">
              <Brand size={20} />
              <span className="brand-wordmark">UniSync</span>
            </div>

              <div className="seg" role="tablist" aria-label="Clipboard scope">
                {spacesState.enabled ? (
                  <>
                    <button
                      type="button"
                      role="tab"
                      className={
                        splitScope === "clips" && effectiveSpaceScope === "personal"
                          ? "on-em"
                          : spacesState.work_safe
                            ? "locked-tab"
                            : ""
                      }
                      title={
                        spacesState.work_safe
                          ? "Locked by Work Safe (disable Work Safe to view Personal)"
                          : `Personal Space (${SPACE_KBD})`
                      }
                      onClick={() => {
                        if (spacesState.work_safe) {
                          notify("Personal Space is locked by Work Safe", "Disable Work Safe to unlock", { tone: "amb" });
                          return;
                        }
                        setSplitScope("clips");
                        setActiveSpace("personal");
                      }}
                    >
                      {spacesState.work_safe ? <LockIcon size={11} /> : <SpaceGlyph space="personal" size={9} />}
                      <span>Personal</span>
                    </button>
                    <button
                      type="button"
                      role="tab"
                      className={splitScope === "clips" && effectiveSpaceScope === "work" ? "on-work" : ""}
                      title={`Work Space (${SPACE_KBD})`}
                      onClick={() => {
                        setSplitScope("clips");
                        setActiveSpace("work");
                      }}
                    >
                      <SpaceGlyph space="work" size={9} />
                      <span>Work</span>
                    </button>
                    <button
                      type="button"
                      role="tab"
                      className={
                        splitScope === "clips" && effectiveSpaceScope === "both"
                          ? "on"
                          : spacesState.work_safe
                            ? "locked-tab"
                            : ""
                      }
                      title={spacesState.work_safe ? "Locked by Work Safe" : "Combined Personal + Work"}
                      onClick={() => {
                        if (spacesState.work_safe) return;
                        setSplitScope("clips");
                        setActiveSpace("both");
                      }}
                    >
                      <SpaceGlyph space="both" size={9} />
                      <span className="hide-md">Both</span>
                    </button>
                  </>
                ) : (
                  <button
                    type="button"
                    role="tab"
                    className={splitScope === "clips" ? "on" : ""}
                    onClick={() => setSplitScope("clips")}
                  >
                    <span>My Clips</span>
                  </button>
                )}

                  <button
                    type="button"
                    role="tab"
                    className={splitScope === "team-inbox" ? "on-cyan" : ""}
                    title="Teams (⌘⇧I)" aria-label="Teams"
                    onClick={() => setSplitScope("team-inbox")}
                  >
                    <TeamDiamondMark size={9} color="var(--sig-cyan)" />
                    <span className="hide-md">Teams</span>
                    {inboxItemCount > 0 && <span className="badge-cnt">{inboxItemCount}</span>}
                  </button>
              </div>
          </div>

          <div className="top-right" onClick={e => e.stopPropagation()}>
            {spacesState.enabled && (
              <button
                type="button"
                className={`btn pill ${spacesState.work_safe ? "work" : ""}`}
                title="Work Safe locks Personal Space during screen sharing"
                onClick={() => void toggleWorkSafe()}
              >
                <LockIcon size={11} active={spacesState.work_safe} />
                <span className="hide-md">{spacesState.work_safe ? "Work Safe ON" : "Work Safe"}</span>
              </button>
            )}

            <button
              type="button"
              className={`btn pill ${devicesOpen ? "pri" : ""}`}
              title={`Personal Circle Devices (${IS_MAC ? "⌘D" : "Ctrl+D"})`}
              onClick={() => {
                setDevicesOpen(v => !v);
              }}
            >
              <span className="dot" />
              <span className="hide-md">Devices</span>
              <span className="mono" style={{ opacity: 0.85 }}>
                {onlinePeerCount}/{sortedPeers.length || 1}
              </span>
              <ChevronDownIcon size={11} />
            </button>

            <button
              type="button"
              className="btn pill icon-only"
              aria-label="Settings"
              title={`Settings (${IS_MAC ? "⌘," : "Ctrl+,"})`}
              onClick={() => {
                setDevicesOpen(false);
                setSettingsTab("general");
                setSettingsOpen(true);
              }}
            >
              <SettingsIcon size={14} />
            </button>
          </div>
        </header>

        {teamStatus}
        {splitScope === "team-inbox" ? (
          <TeamsArea
            circles={circles}
            activeCircleId={activeCircleId}
            offers={activity.offers}
            onSelectCircle={setActiveCircleId}
            onOpenCircleModal={tab => setTeamCircleModal({ open: true, tab })}
            onRefresh={refreshTeams}
            onSend={() => openDispatchWithIds(history.multi)}
            notify={(t, d) => notify(t, d, { tone: "cyan" })}
          >
          <TeamInbox
            key={activeCircleId}
            bundles={teamInbox.filter(bundle => bundle.team_circle_id === activeCircleId)}
            spacesEnabled={spacesState.enabled}
            defaultPromoteSpace={effectiveSpaceScope === "work" ? "work" : "personal"}
            privacyVeil={privacyVeil}
            onRefreshInbox={refreshTeams}
            onRefreshHistory={refresh}
            onBackToMyClips={() => setSplitScope("clips")}
            notify={(t, d) => notify(t, d, { tone: "cyan" })}
          />
          </TeamsArea>
        ) : (
          /* ===============================================================
             MAIN SPLIT STUDIO — ROW 2 TOOLBAR (46px) + MASTER–DETAIL SPLIT
             =============================================================== */
          <>
            <div className="dash-toolbar">
              <label className="search-box">
                <SearchIcon size={13} color="var(--ink-3)" aria-hidden="true" />
                {deviceFilterId && (
                  <span className="qs-scope-chip">
                    <span className="trunc">
                      {sortedPeers.find(p => p.device_id === deviceFilterId)?.device_name || "Device"}
                    </span>
                    <button
                      type="button"
                      style={{ color: "var(--ink-3)", lineHeight: 1 }}
                      onClick={() => setDeviceFilterId(null)}
                      aria-label="Clear device filter"
                    >
                      ×
                    </button>
                  </span>
                )}
                <input
                  ref={searchRef}
                  type="text"
                  value={history.query}
                  onChange={e => history.filters({ query: e.target.value })}
                  placeholder="Search clips, OCR, @device…"
                  aria-label="Search clipboard history"
                />
                {history.query && (
                  <button
                    type="button"
                    className="btn xs icon-only"
                    style={{ width: 18, height: 18, border: "none" }}
                    onClick={() => history.filters({ query: "" })}
                    aria-label="Clear search"
                  >
                    <CloseIcon size={11} />
                  </button>
                )}
                <span className="kbd hide-sm">{SEARCH_KBD}</span>
              </label>

              <div
                className="filter-strip"
                role="tablist"
                aria-label="Filter by content type"
                onClick={e => e.stopPropagation()}
              >
                {primaryChips.map(chip => (
                  <button
                    key={chip.id}
                    type="button"
                    role="tab"
                    className={`fchip ${contentFilter === chip.id ? "on" : ""}`}
                    aria-selected={contentFilter === chip.id}
                    onClick={() => applyContentFilter(chip.id)}
                  >
                    {chip.label}
                  </button>
                ))}
                {overflowChips.length > 0 && (
                  <button
                    type="button"
                    className={`fchip ${overflowFilterActive || moreFiltersOpen ? "on" : ""}`}
                    onClick={() => setMoreFiltersOpen(v => !v)}
                  >
                    <span>{overflowButtonLabel}</span>
                    <ChevronDownIcon size={11} />
                  </button>
                )}
                {moreFiltersOpen && (
                  <div className="dropdown-menu" role="menu">
                    {overflowChips.map(chip => (
                      <button
                        key={chip.id}
                        type="button"
                        role="menuitem"
                        className={`dropdown-item ${contentFilter === chip.id ? "on" : ""}`}
                        onClick={() => applyContentFilter(chip.id)}
                      >
                        <span>{chip.label}</span>
                        {contentFilter === chip.id && <CheckIcon size={12} />}
                      </button>
                    ))}
                  </div>
                )}
              </div>
            </div>

            <div className="split-layout">
              {/* LEFT: MASTER STREAM (274–332px) */}
              <aside
                className={`master-pane ${history.multi.length > 0 ? "has-selection" : ""}`}
                aria-label="Clipboard history list"
                onContextMenu={e => {
                  if (!isEditableContextTarget(e.target)) {
                    e.preventDefault();
                  }
                }}
              >
                {historyDragActive && (
                  <div
                    style={{
                      margin: "8px 8px 0",
                      padding: "8px 10px",
                      borderRadius: 10,
                      background: "var(--us-accent-subtle)",
                      border: "1px dashed var(--us-accent-border)",
                      color: "var(--us-accent-fg)",
                      fontSize: 11,
                      fontWeight: 600,
                      display: "flex",
                      alignItems: "center",
                      gap: 6,
                    }}
                  >
                    <UploadIcon size={13} /> Drop files to capture into clipboard
                  </div>
                )}

                <div ref={masterScrollRef} className="master-scroll">
                  {history.loading ? (
                    <div style={{ padding: "28px 12px", textAlign: "center", color: "var(--ink-3)", fontSize: 12 }}>
                      Loading encrypted clips…
                    </div>
                  ) : history.listError ? (
                    <div className="history-initial-error" role="alert" data-paging-state="initial-error">
                      <AlertTriangleIcon size={16} color="var(--sig-rose)" aria-hidden="true" />
                      <span>Couldn&apos;t load clipboard history</span>
                      <small className="mono" style={{ color: "var(--ink-3)", wordBreak: "break-word" }}>
                        {history.listError}
                      </small>
                      <button type="button" className="btn xs rose" onClick={history.retry}>
                        <RefreshIcon size={11} aria-hidden="true" /> Retry
                      </button>
                    </div>
                  ) : history.items.length === 0 && !history.hasMore && !history.loadMoreError ? (
                    <div style={{ padding: "32px 14px", textAlign: "center", color: "var(--ink-3)", fontSize: 12, display: "flex", flexDirection: "column", gap: 8, alignItems: "center" }}>
                      <span>
                        {history.query
                          ? `No clips match "${history.query}"`
                          : "Copy text, images, colors, links, or files to see them here."}
                      </span>
                      {(history.query || contentFilter !== "all" || deviceFilterId) && (
                        <button
                          type="button"
                          className="btn xs"
                          onClick={() => {
                            setDeviceFilterId(null);
                            applyContentFilter("all");
                            history.filters({ query: "" });
                          }}
                        >
                          Reset Filters
                        </button>
                      )}
                    </div>
                  ) : (
                    groupedItems.map((group, gIdx) => (
                      <div key={group.label}>
                        <div className="group-lbl">
                          <span title={group.mayHaveMore ? "More older clips load automatically as you scroll" : undefined}>
                            {group.label} · <span className="mono">{group.countLabel}</span>
                          </span>
                          {gIdx === 0 && history.items.length > 0 && (
                            <button
                              type="button"
                              className="btn xs accent"
                              onClick={() => history.selectAllVisible(history.items)}
                            >
                              {formatSelectToggleLabel({
                                visibleCount: history.items.length,
                                allVisibleSelected: history.allVisibleSelected,
                                hasMore: history.hasMore,
                                variant: "header",
                              })}
                            </button>
                          )}
                        </div>
                        {group.items.map(item => {
                          const isActive = selectedItem?.id === item.id;
                          const isChecked = selectedIdSet.has(item.id);
                          const itemSpace: SpaceId = item.space_id ?? resolveClipSpace(item);
                          const isWork = spacesState.enabled && itemSpace === "work";
                          const isSensitive =
                            Boolean(item.otp_info) ||
                            screenItemLocally(item, { spacesEnabled: false }).some(f => f.severity === "block");
                          const receipt = status
                            ? computeDeliveryReceipt(item, status.peers, status.clipboard_download_policy)
                            : null;
                          const isCtxTarget = clipCtxMenu?.primaryId === item.id;
                          return (
                            <div
                              key={item.id}
                              id={`clip-${item.id}`}
                              data-clip-id={item.id}
                              tabIndex={isActive ? 0 : -1}
                              className={[
                                "list-row",
                                isActive ? (isWork ? "on work-on" : "on") : "",
                                isChecked ? "checked" : "",
                                isCtxTarget ? "ctx-target" : "",
                              ]
                                .filter(Boolean)
                                .join(" ")}
                              onClick={e => {
                                if (isMacCtrlContextClick(e)) return;
                                if (isMultiSelectModifier(e)) {
                                  history.select(item.id, "toggle");
                                } else if (e.shiftKey) {
                                  history.select(item.id, "range");
                                } else {
                                  history.select(item.id);
                                }
                              }}
                              onDoubleClick={e => {
                                if (isMacCtrlContextClick(e)) return;
                                history.actions.copy(item, false, false);
                              }}
                              onContextMenu={e => {
                                e.preventDefault();
                                e.stopPropagation();
                                if (privacyVeil) return;
                                const target = resolveContextMenuTarget({
                                  clickedId: item.id,
                                  activeId: selectedItem?.id ?? null,
                                  selectedIds: history.multi,
                                  visibleItems: history.items,
                                  trigger: "pointer",
                                });
                                if (!target) return;
                                setDevicesOpen(false);
                                setMoreFiltersOpen(false);
                                setClipCtxMenu({
                                  mode: target.mode,
                                  targetIds: target.items.map(it => it.id),
                                  primaryId: target.primaryItem.id,
                                  anchor: anchorFromPointer(e.clientX, e.clientY),
                                  trigger: "pointer",
                                  restoreFocusEl: e.currentTarget,
                                });
                              }}
                            >
                              <button
                                type="button"
                                className={`row-chk ${isChecked ? "on" : ""}`}
                                aria-label={`Select ${clipDisplayTitle(item)}`}
                                onClick={e => {
                                  if (isMacCtrlContextClick(e)) return;
                                  e.stopPropagation();
                                  history.toggle(item.id);
                                }}
                              >
                                {isChecked && <CheckIcon size={10} />}
                              </button>
                              {renderKindBadge(item)}
                              <div style={{ flex: 1, minWidth: 0 }}>
                                <div style={{ fontSize: 12, fontWeight: 580, color: "var(--ink-1)", display: "flex", alignItems: "center", gap: 4 }}>
                                  <span className="trunc">{clipDisplayTitle(item)}</span>
                                  {isSensitive && (
                                    <ShieldWarningIcon size={11} color="var(--sig-amber)" aria-label="Sensitive Shield protected" />
                                  )}
                                  {item.is_pinned && <PinIcon size={10} active color="var(--ink-3)" />}
                                </div>
                                <div className="mono trunc" style={{ fontSize: 9.5, color: isActive || isChecked ? "var(--ink-2)" : "var(--ink-3)", marginTop: 1, display: "flex", alignItems: "center", gap: 4 }}>
                                  {spacesState.enabled && effectiveSpaceScope === "both" && (
                                    <span className={`dot ${itemSpace === "work" ? "work" : ""}`} style={{ width: 5, height: 5, boxShadow: "none" }} />
                                  )}
                                  <span className="trunc">
                                    {item.origin_device_name} · {timeAgo(item.updated_ms, history.now)}
                                  </span>
                                  {item.is_bridged && (
                                    <span style={{ color: "var(--sig-amber)" }}>· Bridged</span>
                                  )}
                                </div>
                              </div>
                              <span
                                className="mono"
                                style={{
                                  fontSize: 9.5,
                                  color: receipt?.state === "limit" ? "var(--sig-amber)" : "var(--sig-em)",
                                  flexShrink: 0,
                                }}
                                title={receipt?.tooltip}
                              >
                                {receipt?.state === "all" || receipt?.state === "online" ? "✓✓" : receipt?.state === "limit" ? "↓" : "✓"}
                              </span>
                            </div>
                          );
                        })}
                      </div>
                    ))
                  )}

                  {!history.loading && !history.listError && (
                    <HistoryStreamFooter
                      view={historyFooterView}
                      onRetryLoadMore={() => { void history.retryLoadMore(); }}
                      onLoadMoreManual={() => { void history.loadMore(); }}
                    />
                  )}
                  <div ref={historySentinelRef} className="history-load-sentinel" aria-hidden="true" />
                </div>
              </aside>

              {/* RIGHT: REFRACTIVE DETAIL STAGE (Flex 1) */}
              <section className="detail-pane" aria-label="Refractive clip studio">
                {!selectedItem ? (
                  <div style={{ margin: "auto", textAlign: "center", color: "var(--ink-3)", fontSize: 12 }}>
                    Select a clip from the stream to inspect, edit, verify BLAKE3 proofs, or beam.
                  </div>
                ) : (
                  <>
                    {/* Detail Top Header + BLAKE3 Proof Button */}
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                      <div style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0 }}>
                        <span
                          style={{
                            width: 7,
                            height: 7,
                            borderRadius: 99,
                            background: contentAccentColor(selectedItem),
                            flexShrink: 0,
                          }}
                        />
                        <span className="caps" style={{ color: "var(--ink-2)" }}>{clipTypeLabel(selectedItem)}</span>
                        <span style={{ opacity: 0.3 }}>·</span>
                        <span className="mono trunc" style={{ fontSize: 10, color: "var(--ink-3)" }}>
                          {selectedItem.origin_device_name} · {selectedItem.source_app_name || "Clipboard"} · {timeAgo(selectedItem.updated_ms, history.now)}
                        </span>
                      </div>
                      <button
                        type="button"
                        className="btn sm em"
                        title="Inspect per-device BLAKE3-256 cryptographic delivery proof"
                        onClick={() => setProofModalOpen(true)}
                      >
                        <CheckDoubleIcon size={12} />
                        <span className="mono">{selectedReceipt?.countLabel || "1/1"}</span>
                      </button>
                    </div>

                    {/* Detail Hero Card */}
                    <div className="detail-hero-card">
                      {editDraft && editDraft.itemId === selectedItem.id ? (
                        <form
                          style={{ display: "flex", flexDirection: "column", gap: 8 }}
                          onSubmit={async e => {
                            e.preventDefault();
                            setEditSaving(true);
                            try {
                              await api.editText(
                                selectedItem.id,
                                editDraft.text,
                                selectedItem.primary_type === "Html" ? editDraft.html : undefined,
                              );
                              setEditDraft(null);
                              notify("Clip updated");
                              refresh();
                            } catch (err) {
                              notify("Couldn't save edit", String(err), { tone: "error" });
                            } finally {
                              setEditSaving(false);
                            }
                          }}
                        >
                          <textarea
                            className="inline-edit-textarea mono"
                            autoFocus
                            rows={6}
                            value={editDraft.text}
                            onChange={e => setEditDraft({ ...editDraft, text: e.target.value })}
                          />
                          {selectedItem.primary_type === "Html" && (
                            <textarea
                              className="inline-edit-textarea mono"
                              rows={4}
                              value={editDraft.html}
                              onChange={e => setEditDraft({ ...editDraft, html: e.target.value })}
                            />
                          )}
                          <div style={{ display: "flex", gap: 6 }}>
                            <button type="submit" className="btn sm pri" disabled={editSaving}>
                              <CheckIcon size={12} /> {editSaving ? "Saving…" : "Save Changes"}
                            </button>
                            <button type="button" className="btn sm" onClick={() => setEditDraft(null)}>
                              Cancel
                            </button>
                          </div>
                        </form>
                      ) : selectedItem.otp_info ? (
                        <SplitFlapOtpHero
                          item={selectedItem}
                          masked={otpMaskOverride ?? otpConfig.mask_by_default}
                          onToggleMask={() => setOtpMaskOverride(!(otpMaskOverride ?? otpConfig.mask_by_default))}
                          nativeClipboard={status.native_clipboard}
                          onPasteOtp={() => history.actions.pasteOtp?.(selectedItem)}
                          onCopyOtp={() => history.actions.copyOtp?.(selectedItem)}
                          onBurnOtp={() => history.actions.burnOtp?.(selectedItem)}
                          onDismissOtp={sup => history.actions.dismissOtp?.(selectedItem, sup)}
                        />
                      ) : kindOf(selectedItem) === "Image" ? (
                        <InlineImagePreview
                          openRequested={openImageId === selectedItem.id}
                          onNotify={(title, detail, tone) =>
                            notify(title, detail, tone === "error" ? { tone: "error" } : undefined)
                          }
                          item={selectedItem}
                          onKeepOffline={() =>
                            void run(async () => {
                              const updated = await api.keepClipboardItemOffline(selectedItem.id);
                              if (updated) history.actions.patchItem?.(updated);
                            }, "Kept offline")
                          }
                        >
                          {ocrLensOpen && (ocrLiveText ?? selectedItem.ocr_text) && (
                            <div className="ocr-lens-box">
                              <span className="caps" style={{ color: "var(--sig-em)" }}>Interactive OCR Lens</span>
                              <span className="mono ocr-lens-text" tabIndex={0}>
                                {ocrLiveText ?? selectedItem.ocr_text}
                              </span>
                              <div style={{ display: "flex", gap: 5, marginTop: 4 }}>
                                <button
                                  type="button"
                                  className="btn xs em"
                                  onClick={() => copyValue((ocrLiveText ?? selectedItem.ocr_text)!, (t, d) => notify(t, d), "OCR text copied")}
                                >
                                  <CopyIcon size={11} /> Copy OCR
                                </button>
                                <button type="button" className="btn xs" onClick={() => setOcrLensOpen(false)}>
                                  Close Lens
                                </button>
                              </div>
                            </div>
                          )}
                          {!ocrLensOpen && (ocrLiveText ?? selectedItem.ocr_text) && (
                            <span
                              className="mono"
                              style={{
                                position: "absolute",
                                right: 8,
                                bottom: 7,
                                fontSize: 9.5,
                                padding: "2px 7px",
                                borderRadius: 6,
                                background: "rgba(7,9,12,0.82)",
                                border: "1px solid var(--sig-iris-bdr)",
                                color: "var(--sig-iris)",
                              }}
                            >
                              OCR Indexed
                            </span>
                          )}
                        </InlineImagePreview>
                      ) : kindOf(selectedItem) === "Color" && selectedColorBundle && selectedColorVals ? (
                        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                          <div
                            className="color-swatch-hero"
                            style={{
                              background: selectedColorVals.RGB,
                              color: selectedColorContrast && selectedColorContrast.vsBlack >= selectedColorContrast.vsWhite ? "#05140E" : "#F8FAFC",
                            }}
                          >
                            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                              <span style={{ fontSize: 10.5, fontWeight: 700, letterSpacing: "0.06em", textTransform: "uppercase", opacity: 0.85, display: "inline-flex", alignItems: "center", gap: 5 }}>
                                <PaletteIcon size={12} /> Swatch Token
                              </span>
                              {selectedColorContrast && (
                                <span className="mono" style={{ fontSize: 9.5, fontWeight: 700, padding: "2px 7px", borderRadius: 99, background: "rgba(255,255,255,0.34)" }}>
                                  White {selectedColorContrast.whiteGrade} · Dark {selectedColorContrast.blackGrade}
                                </span>
                              )}
                            </div>
                            <div className="mono" style={{ fontSize: 23, fontWeight: 720, letterSpacing: "-0.02em" }}>
                              {selectedColorBundle.hex}
                            </div>
                          </div>
                          <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
                            {(
                              [
                                ["HEX", selectedColorBundle.hex],
                                ["OKLCH", selectedColorBundle.oklch],
                                ["RGB", selectedColorBundle.rgb],
                                ["HSL", selectedColorBundle.hsl],
                                ["CSS", selectedColorBundle.cssVar],
                              ] as const
                            ).map(([lbl, val]) => (
                              <button
                                key={lbl}
                                type="button"
                                className="btn sm mono"
                                onClick={() => copyValue(val, (t, d) => notify(t, d), `Copied ${lbl}`)}
                              >
                                {val}
                              </button>
                            ))}
                          </div>
                        </div>
                      ) : kindOf(selectedItem) === "File" ? (
                        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                          <div className="pdf-folio">
                            <div
                              style={{
                                width: 44,
                                height: 52,
                                borderRadius: 9,
                                background: "var(--sig-rose-sub)",
                                border: "1px solid var(--sig-rose-bdr)",
                                display: "flex",
                                alignItems: "center",
                                justifyContent: "center",
                                fontFamily: "var(--font-mono)",
                                fontSize: 11,
                                fontWeight: 700,
                                color: "var(--sig-rose)",
                                flexShrink: 0,
                              }}
                            >
                              {fileName(selectedItem).split(".").pop()?.toUpperCase().slice(0, 4) || "FILE"}
                            </div>
                            <div style={{ minWidth: 0, flex: 1 }}>
                              <div style={{ fontSize: 13.5, fontWeight: 620 }} className="trunc">{fileName(selectedItem)}</div>
                              <div className="mono" style={{ fontSize: 10.5, color: "var(--ink-2)", marginTop: 2 }}>
                                {formatSize(selectedItem.total_size_bytes)}
                                {selectedItem.file_entries.length > 1 ? ` · ${selectedItem.file_entries.length} entries` : ""}
                              </div>
                              <div
                                className="mono"
                                style={{
                                  fontSize: 9.5,
                                  color: selectedItem.blob_cached_locally ? "var(--sig-em)" : "var(--sig-amber)",
                                  marginTop: 3,
                                }}
                              >
                                {selectedItem.blob_cached_locally
                                  ? "Local BLAKE3 cache ready · Instant open & beam"
                                  : `Metadata-first (>limit) · Lazy fetch from ${selectedItem.origin_device_name}`}
                              </div>
                            </div>
                          </div>
                          <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                            <button
                              type="button"
                              className="btn sm"
                              onClick={() => void run(() => api.fileItemAction(selectedItem.id, "open"))}
                            >
                              <FolderIcon size={12} /> Open
                            </button>
                            <button
                              type="button"
                              className="btn sm"
                              onClick={() => void run(() => api.fileItemAction(selectedItem.id, "download"), "Saved to Downloads")}
                            >
                              <DownloadIcon size={12} /> Download
                            </button>
                            {!selectedItem.kept_offline && (
                              <button
                                type="button"
                                className="btn sm"
                                onClick={() =>
                                  void run(async () => {
                                    const updated = await api.keepClipboardItemOffline(selectedItem.id);
                                    if (updated) history.actions.patchItem?.(updated);
                                  }, "Kept offline")
                                }
                              >
                                <HardDriveIcon size={12} /> Keep Offline
                              </button>
                            )}
                          </div>
                          {selectedItem.file_entries.length > 1 && (
                            <details style={{ fontSize: 11, color: "var(--ink-2)" }}>
                              <summary style={{ cursor: "pointer" }}>Bundle manifest ({selectedItem.file_entries.length} entries)</summary>
                              <div style={{ display: "flex", flexDirection: "column", gap: 3, marginTop: 6, maxHeight: 110, overflowY: "auto" }}>
                                {selectedItem.file_entries.map((fe, idx) => (
                                  <div key={idx} style={{ display: "flex", justifyContent: "space-between", fontSize: 10.5 }} className="mono">
                                    <span className="trunc">{fe.relative_path}</span>
                                    <span style={{ color: "var(--ink-3)" }}>{fe.is_dir ? "Dir" : formatSize(fe.size_bytes)}</span>
                                  </div>
                                ))}
                              </div>
                            </details>
                          )}
                        </div>
                      ) : kindOf(selectedItem) === "Code" || selectedJwt || selectedJson ? (
                        <div style={{ display: "flex", flexDirection: "column", gap: 7 }}>
                          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8 }}>
                            <span style={{ fontSize: 12, fontWeight: 600 }} className="trunc">
                              {selectedJwt ? `JWT (${selectedJwt.alg || "Signed"})` : selectedJson ? selectedJson.summary : selectedItem.code_language || "Code Snippet"}
                            </span>
                            <div style={{ display: "flex", gap: 5, alignItems: "center" }}>
                              {selectedJson && (
                                <div className="seg">
                                  <button type="button" className={jsonPrettyView ? "on" : ""} onClick={() => setJsonPrettyView(true)}>Pretty</button>
                                  <button type="button" className={!jsonPrettyView ? "on" : ""} onClick={() => setJsonPrettyView(false)}>Minify</button>
                                </div>
                              )}
                              <label style={{ display: "inline-flex", alignItems: "center", gap: 4, fontSize: 10, color: "var(--ink-3)" }}>
                                <input type="checkbox" checked={codeWrap} onChange={e => setCodeWrap(e.target.checked)} />
                                Wrap
                              </label>
                            </div>
                          </div>
                          {jwtDecodedView && selectedJwt ? (
                            <pre className="detail-code-pre mono">
                              {JSON.stringify({ header: selectedJwt.header, claims: selectedJwt.claims }, null, 2)}
                            </pre>
                          ) : selectedJson ? (
                            <pre className="detail-code-pre mono">
                              {jsonPrettyView ? selectedJson.formatted : selectedJson.minified}
                            </pre>
                          ) : (
                            <div className="detail-code-pre">
                              <CodePreview item={selectedItem} full wrap={codeWrap} />
                            </div>
                          )}
                          {selectedShieldFindings.length > 0 && (
                            <div className="mono" style={{ fontSize: 10, color: "var(--sig-amber)", display: "flex", alignItems: "center", gap: 5 }}>
                              <ShieldWarningIcon size={12} />
                              Flagged by Sensitive Item Shield ({selectedShieldFindings[0].label})
                            </div>
                          )}
                        </div>
                      ) : kindOf(selectedItem) === "Url" && selectedCleanUrl ? (
                        <div style={{ padding: "11px 12px", borderRadius: 12, background: "var(--surface-well)", border: "1px solid var(--rim-lo)", display: "flex", flexDirection: "column", gap: 6 }}>
                          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                            <span className="mono" style={{ fontSize: 10, color: selectedCleanUrl.changed ? "var(--sig-em)" : "var(--ink-3)" }}>
                              {selectedCleanUrl.changed
                                ? `-${selectedCleanUrl.removedParams.length} tracking params stripped (${selectedCleanUrl.removedParams.slice(0, 3).join(", ")})`
                                : "Clean URL · Zero tracking parameters"}
                            </span>
                            <button
                              type="button"
                              className="btn xs"
                              onClick={() => void api.openLink(selectedItem.id).catch(err => notify("Couldn't open link", String(err), { tone: "error" }))}
                            >
                              <ExternalLinkIcon size={11} /> Open
                            </button>
                          </div>
                          {selectedItem.url_title && (
                            <div style={{ fontSize: 13.5, fontWeight: 620, lineHeight: 1.3 }}>{selectedItem.url_title}</div>
                          )}
                          <div className="mono" style={{ fontSize: 11, color: "var(--sig-em)", wordBreak: "break-all" }}>
                            {selectedCleanUrl.cleanUrl}
                          </div>
                          {selectedCleanUrl.changed && (
                            <div className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)", textDecoration: "line-through", wordBreak: "break-all" }}>
                              {selectedItem.preview_text}
                            </div>
                          )}
                        </div>
                      ) : hasRichFormatting(selectedItem) ? (
                        <div style={{ padding: "11px 12px", borderRadius: 12, background: "var(--surface-well)", border: "1px solid var(--rim-lo)", maxHeight: 190, overflowY: "auto" }}>
                          {richPlainView ? (
                            <div className="mono" style={{ fontSize: 11, color: "var(--ink-2)", lineHeight: 1.5, whiteSpace: "pre-wrap" }}>
                              {selectedItem.preview_text}
                            </div>
                          ) : (
                            <div style={{ fontSize: 12.5, lineHeight: 1.52 }}>
                              <RichPreview htmlContent={selectedItem.html_content} previewText={selectedItem.preview_text} />
                            </div>
                          )}
                        </div>
                      ) : (
                        <div style={{ padding: "11px 12px", borderRadius: 12, background: "var(--surface-well)", border: "1px solid var(--rim-lo)", fontSize: 12.5, lineHeight: 1.55, whiteSpace: "pre-wrap", maxHeight: 200, overflowY: "auto" }}>
                          {selectedItem.preview_text}
                        </div>
                      )}
                    </div>

                    {/* Metadata Table (with v5.1 Space Reclassify + Bridge Once + BLAKE3 Digest) */}
                    <div className="meta-table">
                      {spacesState.enabled && (
                        <div className="meta-row">
                          <span className="meta-k">Space</span>
                          <span className="meta-v" style={{ display: "flex", alignItems: "center", gap: 6, justifyContent: "flex-end", flexWrap: "wrap" }}>
                            <span className={`space-pip ${selectedSpaceId}`}>
                              {selectedSpaceId === "work" ? "■ Work Space" : "● Personal Space"}
                            </span>
                            <button
                              type="button"
                              className="btn xs"
                              title="Reclassify item & optionally teach Auto-Route rule"
                              onClick={() => void moveClipSpace(selectedItem, selectedSpaceId === "work" ? "personal" : "work")}
                            >
                              <SwapIcon size={11} /> Move to {selectedSpaceId === "work" ? "Personal" : "Work"}
                            </button>
                            <button
                              type="button"
                              className={`btn xs ${selectedSpaceId === "work" ? "em" : "work"}`}
                              title="Bridge strictly this 1 item across Spaces with 15m Auto-Burn"
                              onClick={() => void bridgeClipOnce(selectedItem)}
                            >
                              Bridge Once (15m)
                            </button>
                          </span>
                        </div>
                      )}
                      <div className="meta-row">
                        <span className="meta-k">Origin</span>
                        <span className="meta-v mono" style={{ fontSize: 10.5 }}>
                          {selectedItem.origin_device_name} ({selectedItem.source_app_name || "Clipboard"}) · {new Date(selectedItem.updated_ms).toLocaleTimeString()}
                        </span>
                      </div>
                      <div className="meta-row">
                        <span className="meta-k">Format</span>
                        <span className="meta-v" style={{ fontSize: 11 }}>
                          {selectedItem.primary_type === "Text"
                            ? `${textStats(selectedItem.preview_text, true)} · ${formatSize(selectedItem.total_size_bytes)}`
                            : `${clipTypeLabel(selectedItem)} · ${formatSize(selectedItem.total_size_bytes)}`}
                        </span>
                      </div>
                      <div className="meta-row">
                        <span className="meta-k">Integrity</span>
                        <span className="meta-v">
                          <button
                            type="button"
                            className="mono"
                            style={{ fontSize: 10.5, color: "var(--sig-em)", textDecoration: "underline", textUnderlineOffset: 3 }}
                            onClick={() => setProofModalOpen(true)}
                          >
                            {computeBlake3DisplayHash(selectedItem)} · {selectedReceipt?.summaryText || "Verified"} ▸
                          </button>
                        </span>
                      </div>
                      <div className="meta-row">
                        <span className="meta-k">Tags</span>
                        <span className="meta-v" style={{ display: "flex", alignItems: "center", gap: 4, justifyContent: "flex-end", flexWrap: "wrap" }}>
                          {selectedItem.tags.map(t => (
                            <button
                              key={t}
                              type="button"
                              className="btn xs"
                              onClick={() => void run(() => api.setTags(selectedItem.id, selectedItem.tags.filter(x => x !== t)))}
                            >
                              <TagIcon size={10} /> {t} ×
                            </button>
                          ))}
                          <form
                            style={{ display: "inline-flex", gap: 3 }}
                            onSubmit={e => {
                              e.preventDefault();
                              const clean = tagDraft.trim();
                              if (!clean || selectedItem.tags.includes(clean)) return;
                              void run(() => api.setTags(selectedItem.id, [...selectedItem.tags, clean])).then(ok => {
                                if (ok) setTagDraft("");
                              });
                            }}
                          >
                            <input
                              className="focusable-input"
                              style={{ width: 84, height: 21, padding: "0 6px", borderRadius: 6, background: "var(--surface-well)", fontSize: 10 }}
                              value={tagDraft}
                              onChange={e => setTagDraft(e.target.value)}
                              placeholder="+ Tag"
                              aria-label="Add tag"
                            />
                          </form>
                        </span>
                      </div>
                    </div>

                    {/* Approved Script Plugins (if any match) */}
                    {matchingPlugins.length > 0 && (
                      <div style={{ display: "flex", alignItems: "center", gap: 5, flexWrap: "wrap" }}>
                        {matchingPlugins.map(p => (
                          <button
                            key={p.id}
                            type="button"
                            className="btn xs"
                            disabled={runningPluginId !== null}
                            onClick={async () => {
                              setRunningPluginId(p.id);
                              try {
                                const out = await api.runPluginOnItem(p.id, selectedItem.id);
                                notify(p.name, out || "Plugin completed");
                                refresh();
                              } catch (err) {
                                notify(`Plugin ${p.name} failed`, String(err), { tone: "error" });
                              } finally {
                                setRunningPluginId(null);
                              }
                            }}
                          >
                            <PlugIcon size={11} /> {runningPluginId === p.id ? `Running ${p.name}…` : p.name}
                          </button>
                        ))}
                      </div>
                    )}

                    {/* Quick Beam Strip: My Devices | ◆ Team */}
                    <div className="quick-beam-strip">
                      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                        <span className="caps">Quick Beam · Personal &amp; Team</span>
                        <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                          {onlinePeerCount}/{sortedPeers.length || 1} online · Personal
                          {activeCircle ? ` · ${activeCircle.online_member_count} team` : ""}
                        </span>
                      </div>
                      <div className="qb-pills">
                        {remotePeers.slice(0, 3).map(peer => (
                          <button
                            key={peer.device_id}
                            type="button"
                            className="qb-pill"
                            onClick={() => void syncToDevice(selectedItem.id, peer)}
                          >
                            <span className={`dot ${peer.connected ? "" : "off"}`} />
                            <span>{peer.device_name}</span>
                          </button>
                        ))}
                        {remotePeers.length === 0 && (
                          <button type="button" className="qb-pill" onClick={() => setPairModalOpen(true)}>
                            <PlusIcon size={11} /> Pair Device
                          </button>
                        )}
                        <span className="qb-divider" />
                        {activeCircle?.members.filter(m => !m.is_self).slice(0, 2).map(m => (
                          <button
                            key={m.user_id}
                            type="button"
                            className="qb-pill team-qb"
                            title={`Dispatch to ${m.display_name}`}
                            onClick={() => openDispatchWithIds([selectedItem.id])}
                          >
                            <TeamDiamondMark size={8} />
                            <span>{m.display_name.split(" ")[0]}</span>
                          </button>
                        ))}
                        <button
                          type="button"
                          className="qb-pill team-qb"
                          onClick={() => openDispatchWithIds([selectedItem.id])}
                        >
                          <TeamDiamondMark size={8} />
                          <span>Send to team…</span>
                        </button>
                      </div>
                    </div>

                    {/* Detail Bottom Action Bar */}
                    <div className="detail-actions">
                      <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                        {selectedCleanUrl?.changed ? (
                          <button
                            type="button"
                            className="btn pri"
                            onClick={() => copyValue(selectedCleanUrl.cleanUrl, (t, d) => notify(t, d), "Clean URL copied")}
                          >
                            <CopyIcon size={12} /> Copy Clean URL <span className="mono" style={{ opacity: 0.65 }}>↵</span>
                          </button>
                        ) : (
                          <button
                            type="button"
                            className="btn pri"
                            onClick={() => history.actions.copy(selectedItem, false, false)}
                          >
                            <CopyIcon size={12} /> Copy <span className="mono" style={{ opacity: 0.65 }}>↵</span>
                          </button>
                        )}
                        {(hasRichFormatting(selectedItem) || selectedItem.is_code_snippet) && (
                          <button
                            type="button"
                            className="btn"
                            onClick={() => history.actions.copy(selectedItem, true, false)}
                          >
                            Plain Text <span className="mono" style={{ opacity: 0.65 }}>⇧↵</span>
                          </button>
                        )}
                        {selectedEditable && !editDraft && (
                          <button
                            type="button"
                            className="btn"
                            onClick={() => {
                              history.setActive(selectedItem.id);
                              setEditDraft({
                                itemId: selectedItem.id,
                                text: selectedItem.preview_text,
                                html: selectedItem.html_content ?? "",
                              });
                            }}
                          >
                            <EditIcon size={12} /> Edit
                          </button>
                        )}
                      </div>

                      <div style={{ display: "flex", gap: 5, alignItems: "center" }}>
                        {kindOf(selectedItem) === "Image" && (
                          <button
                            type="button"
                            className="btn sm"
                            disabled={ocrBusy}
                            onClick={async () => {
                              if (ocrLiveText ?? selectedItem.ocr_text) {
                                setOcrLensOpen(v => !v);
                                return;
                              }
                              setOcrBusy(true);
                              try {
                                const text = await api.runOcr(selectedItem.id, false);
                                if (visibleImageId.current !== selectedItem.id) return;
                                setOcrLiveText(text || "No text detected.");
                                setOcrLensOpen(true);
                                refresh();
                              } catch (err) {
                                notify("OCR failed", String(err), { tone: "error" });
                              } finally {
                                setOcrBusy(false);
                              }
                            }}
                          >
                            <ScannerIcon size={12} />
                            {ocrBusy ? "Scanning…" : ocrLensOpen ? "Hide OCR" : "OCR Lens"}
                          </button>
                        )}
                        {selectedJwt && (
                          <button type="button" className="btn sm" onClick={() => setJwtDecodedView(v => !v)}>
                            {jwtDecodedView ? "Raw Token" : "Decode JWT"}
                          </button>
                        )}
                        {hasRichFormatting(selectedItem) && (
                          <button type="button" className="btn sm" onClick={() => setRichPlainView(v => !v)}>
                            {richPlainView ? "View Styled" : "Plain Diff"}
                          </button>
                        )}
                        <button
                          type="button"
                          className="btn sm icon-only"
                          title={selectedItem.is_pinned ? "Unpin (P)" : "Pin (P)"}
                          aria-label={selectedItem.is_pinned ? "Unpin" : "Pin"}
                          onClick={() => history.actions.pin(selectedItem)}
                        >
                          <PinIcon size={13} active={selectedItem.is_pinned} />
                        </button>
                        <button
                          type="button"
                          className="btn sm rose icon-only"
                          title="Delete (Del)"
                          aria-label="Delete clip"
                          onClick={() => history.actions.remove([selectedItem])}
                        >
                          <TrashIcon size={13} />
                        </button>
                      </div>
                    </div>
                  </>
                )}
              </section>

              {/* FLOATING SELECTION DOCK (42px · ONLY when selectedCount >= 1) */}
              {history.multi.length > 0 && (
                <div className="selection-dock" role="region" aria-label="Multi-select action dock">
                  <span className="dot accent" />
                  <span className="mono" style={{ fontSize: 11, fontWeight: 660, color: "var(--ink-1)" }}>
                    {history.multi.length} selected
                    {history.hasMore && history.allVisibleSelected ? " (loaded)" : ""}
                  </span>
                  <button
                    type="button"
                    className="btn xs"
                    onClick={() => history.selectAllVisible(history.items)}
                  >
                    {formatSelectToggleLabel({
                      visibleCount: history.items.length,
                      allVisibleSelected: history.allVisibleSelected,
                      hasMore: history.hasMore,
                      variant: "dock",
                    })}
                  </button>
                  <button type="button" className="btn xs" onClick={history.clearSelection}>
                    Clear
                  </button>
                  {history.multi.length >= 2 && (
                    <button
                      type="button"
                      className="btn sm accent"
                      onClick={() => void history.loadSelectedToStack(history.multi)}
                    >
                      <LayersIcon size={12} /> Load Stack <span className="mono hide-sm" style={{ opacity: 0.7 }}>{LOAD_STACK_KBD}</span>
                    </button>
                  )}
                  {spacesState.enabled && (
                    <button
                      type="button"
                      className="btn sm"
                      onClick={async () => {
                        const target: SpaceId = effectiveSpaceScope === "work" ? "personal" : "work";
                        const chosen = history.items.filter(i => history.multi.includes(i.id));
                        for (const it of chosen) {
                          await api.setClipSpace(it.id, target);
                        }
                        notify(`Moved ${chosen.length} clips to ${target === "work" ? "Work" : "Personal"} Space`);
                        history.clearSelection();
                        refresh();
                      }}
                    >
                      <SwapIcon size={12} /> Move Space
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn sm"
                    onClick={() => {
                      const chosen = history.items.filter(i => history.multi.includes(i.id));
                      const allPinned = chosen.length > 0 && chosen.every(i => i.is_pinned);
                      void history.setPinnedBatch(chosen, !allPinned);
                    }}
                  >
                    <PinIcon size={12} /> Pin
                  </button>
                  <button
                    type="button"
                    className="btn sm rose"
                    onClick={() => {
                      const chosen = history.items.filter(i => history.multi.includes(i.id));
                      history.actions.remove(chosen);
                    }}
                  >
                    <TrashIcon size={12} /> Del
                  </button>
                  <button
                    type="button"
                    className="btn sm cyan-pri"
                    onClick={() => openDispatchWithIds(history.multi)}
                  >
                    <TeamDiamondMark size={9} /> Send to team…{" "}
                    <span className="mono hide-sm" style={{ opacity: 0.78 }}>{TEAM_KBD}</span>
                  </button>
                </div>
              )}
            </div>
          </>
        )}

        {/* =================================================================
            BLIP-STYLE SEARCHABLE DEVICES ▾ POPOVER (3 -> 12 -> 50+ Devices)
            ================================================================= */}
        {devicesOpen && (
          <div className="device-popover" role="dialog" aria-label="Personal Circle Devices" onClick={e => e.stopPropagation()}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
              <span className="caps">
                Personal Circle · {onlinePeerCount}/{sortedPeers.length || 1} Online
              </span>
              <button type="button" className="btn xs icon-only" aria-label="Close devices" onClick={() => setDevicesOpen(false)}>
                <CloseIcon size={12} />
              </button>
            </div>
            <label className="search-box" style={{ height: 28 }}>
              <SearchIcon size={12} color="var(--ink-3)" />
              <input
                type="text"
                autoFocus
                value={deviceSearch}
                onChange={e => setDeviceSearch(e.target.value)}
                placeholder={`Search ${sortedPeers.length} devices…`}
              />
            </label>
            <div style={{ display: "flex", gap: 4 }}>
              {(
                [
                  ["all", `All (${sortedPeers.length})`],
                  ["online", `Online (${onlinePeerCount})`],
                  ["offline", `Offline (${Math.max(0, sortedPeers.length - onlinePeerCount)})`],
                ] as const
              ).map(([k, lbl]) => (
                <button
                  key={k}
                  type="button"
                  className={`btn xs ${deviceStatusTab === k ? "pri" : ""}`}
                  onClick={() => setDeviceStatusTab(k)}
                >
                  {lbl}
                </button>
              ))}
            </div>
            <div className="dev-list">
              {filteredPopoverPeers.map(peer => {
                const summary = peerPresenceSummary(peer);
                const slot = getDeviceTintSlot(peer.device_id, undefined, peer.color_slot);
                const tint = getDeviceTint(slot);
                const role = spacesState.device_roles[peer.device_id] ?? peer.space_role ?? "dual";
                const isFiltered = deviceFilterId === peer.device_id;
                return (
                  <div className={`dev-row${isFiltered ? " is-active" : ""}`} key={peer.device_id}>
                    <div
                      style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0, cursor: "pointer", flex: 1 }}
                      onClick={() => {
                        setDeviceFilterId(prev => (prev === peer.device_id ? null : peer.device_id));
                        setSplitScope("clips");
                        setDevicesOpen(false);
                      }}
                    >
                      <PlatformIcon
                        platform={peer.platform}
                        size={14}
                        color={tint.dark}
                        style={{ opacity: summary.online ? 1 : 0.5 }}
                        active={isFiltered}
                      />
                      <span className={`dot ${summary.online ? "" : "off"}`} />
                      <div style={{ minWidth: 0 }}>
                        <div style={{ fontSize: 11.5, fontWeight: 580, display: "flex", alignItems: "center", gap: 5 }}>
                          <span className="trunc">{peer.device_name}</span>
                          {spacesState.enabled && (
                            <span className={`space-pip ${role}`}>
                              {role === "work" ? "Work" : role === "personal" ? "Pers" : "Dual"}
                            </span>
                          )}
                        </div>
                        <div className="mono trunc" style={{ fontSize: 9, color: "var(--ink-3)" }}>
                          {summary.detail}
                        </div>
                      </div>
                    </div>
                    {!peer.is_self && selectedItem && (
                      <button
                        type="button"
                        className={`btn xs ${summary.online ? "em" : "amb"}`}
                        onClick={() => void syncToDevice(selectedItem.id, peer)}
                      >
                        {summary.online ? "Beam" : "Queue"}
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
            <div style={{ display: "flex", gap: 5 }}>
              <button
                type="button"
                className="btn sm pri"
                style={{ flex: 1, justifyContent: "center" }}
                onClick={() => {
                  setDevicesOpen(false);
                  void refreshNearby();
                  setPairModalOpen(true);
                }}
              >
                <PlusIcon size={12} /> Pair Device
              </button>
              <button
                type="button"
                className="btn sm"
                onClick={() => {
                  setDevicesOpen(false);
                  setSettingsTab("transfers");
                  setSettingsOpen(true);
                }}
              >
                <SendIcon size={12} /> Transfers
              </button>
            </div>
          </div>
        )}

        {/* =================================================================
            BOTTOM STATUS BAR (38px)
            ================================================================= */}
        <footer className="bottom-bar">
          <div style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0 }}>
            <span className="dot" />
            <span className="mono trunc" style={{ color: "var(--ink-2)" }}>
              {remotePeers.length > 0
                ? `${onlinePeerCount}/${sortedPeers.length} online · E2EE`
                : "Local Vault · E2EE"}
            </span>
            {!whisperDismissed && remotePeers.length === 0 && (
              <span className="hide-md" style={{ color: "var(--ink-3)", display: "inline-flex", alignItems: "center", gap: 5 }}>
                <span>· Tip: Press {STACK_KBD} anywhere to paste at cursor</span>
                <button
                  type="button"
                  style={{ color: "var(--ink-3)" }}
                  aria-label="Dismiss tip"
                  onClick={() => {
                    setWhisperDismissed(true);
                    try { window.localStorage.setItem(WHISPER_KEY, "1"); } catch { /* ignore */ }
                  }}
                >
                  ×
                </button>
              </span>
            )}
          </div>

          {status.auto_check_updates && updateInfo && !installingUpdate &&
            shouldPromptForUpdate(updateInfo, dismissedUpdate) ? (
            <div role="status" style={{ display: "flex", gap: 6, flexShrink: 0 }}>
              <button
                type="button"
                className="btn xs pri"
                title="Review release notes and update options"
                onClick={() => { setSettingsTab("updates"); setSettingsOpen(true); }}
              >
                Review update · v{updateInfo.latest_version}
              </button>
              <button
                type="button"
                className="btn xs"
                onClick={() => {
                  setDismissedUpdate(updateInfo.latest_version);
                  try { window.localStorage.setItem(DISMISSED_UPDATE_KEY, updateInfo.latest_version); }
                  catch { /* Remain dismissed for this session. */ }
                }}
              >
                Not now
              </button>
            </div>
          ) : (
            <div className="hide-md" style={{ display: "flex", alignItems: "center", gap: 8, color: "var(--ink-3)" }}>
              <button
                type="button"
                className="mono"
                style={{ fontSize: 10, color: "var(--ink-3)" }}
                title="Open Quick Copied Stack"
                onClick={() => void api.openQuickOverlay({ mode: "stack", initial_space: effectiveSpaceScope, work_safe: spacesState.work_safe })}
              >
                {STACK_KBD} Stack
              </button>
              <span>·</span>
              <button
                type="button"
                className="mono"
                style={{ fontSize: 10, color: "var(--ink-3)" }}
                title="Open Quick Shelf"
                onClick={() => void api.openQuickOverlay({ mode: "shelf", initial_space: effectiveSpaceScope, work_safe: spacesState.work_safe })}
              >
                {SHELF_KBD} Shelf
              </button>
            </div>
          )}

          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            {history.recentRemoval && <RemovalChip batch={history.recentRemoval} onUndo={history.undo} />}
            {pendingIncomingTransfers.length > 0 && (
              <button
                type="button"
                className="btn xs em"
                onClick={() => {
                  setSettingsTab("transfers");
                  setSettingsOpen(true);
                }}
              >
                <DownloadIcon size={11} /> {pendingIncomingTransfers.length} incoming file{pendingIncomingTransfers.length === 1 ? "" : "s"}
              </button>
            )}
            {minimizedBeam && (
              <button
                type="button"
                className="btn xs cyan"
                onClick={() => {
                  setMinimizedBeam(null);
                  setDispatchStudioOpen(true);
                }}
              >
                <TeamDiamondMark size={8} />
                <span className="mono">
                  Beaming {minimizedBeam.activeDevices}/{minimizedBeam.totalDevices} · {minimizedBeam.percent}%
                </span>
              </button>
            )}
            <PrivacyToggle hidden={false} isMac={IS_MAC} buttonRef={hideButton} onToggle={hideContent} />
          </div>
        </footer>

        {/* =================================================================
            BLAKE3-256 DELIVERY PROOF MODAL
            ================================================================= */}
        {proofModalOpen && selectedItem && selectedReceipt && (
          <div className="modal-scrim" role="dialog" aria-modal="true" aria-label="BLAKE3-256 Delivery Proof" onClick={() => setProofModalOpen(false)}>
            <div className="modal-glass" onClick={e => e.stopPropagation()}>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 10 }}>
                <div style={{ minWidth: 0 }}>
                  <div style={{ fontSize: 14, fontWeight: 620 }} className="trunc">
                    BLAKE3-256 Proof · {clipDisplayTitle(selectedItem)}
                  </div>
                  <div className="mono" style={{ fontSize: 10, color: "var(--sig-em)", marginTop: 2 }}>
                    {selectedReceipt.summaryText}
                  </div>
                </div>
                <button type="button" className="btn xs icon-only" aria-label="Close proof modal" onClick={() => setProofModalOpen(false)}>
                  <CloseIcon size={12} />
                </button>
              </div>
              <div className="dev-list" style={{ maxHeight: 260 }}>
                {selectedReceipt.rows.map(row => (
                  <div className="dev-row" key={row.deviceId}>
                    <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                      <span className={`dot ${row.connected ? "" : "off"}`} />
                      <div style={{ minWidth: 0 }}>
                        <div style={{ fontSize: 11.5, fontWeight: 580 }} className="trunc">
                          {row.deviceName}{" "}
                          <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>{row.platform}</span>
                        </div>
                      </div>
                    </div>
                    <span
                      className="mono"
                      style={{
                        fontSize: 9.5,
                        fontWeight: 620,
                        color: row.tone === "limit" ? "var(--sig-amber)" : "var(--sig-em)",
                        flexShrink: 0,
                      }}
                    >
                      {row.statusLabel}
                    </span>
                  </div>
                ))}
              </div>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8 }}>
                <span className="mono" style={{ fontSize: 10, color: "var(--ink-3)" }}>
                  Digest {computeBlake3DisplayHash(selectedItem)} · TLS 1.3 QUIC
                </span>
                <button type="button" className="btn sm" onClick={() => setProofModalOpen(false)}>
                  Close
                </button>
              </div>
            </div>
          </div>
        )}

        {/* =================================================================
            INTEGRATED MODALS: DISPATCH STUDIO, TEAM CIRCLE, PAIR, SETTINGS
            ================================================================= */}
        <TeamDispatchStudio
          open={dispatchStudioOpen}
          onClose={() => setDispatchStudioOpen(false)}
          stagedItemIds={dispatchStagedIds}
          items={history.allItems}
          circles={circles}
          activeCircleId={activeCircleId}
          workSafe={spacesState.work_safe}
          onMinimizeToBar={summary => {
            setMinimizedBeam(summary);
            if (summary) setDispatchStudioOpen(false);
          }}
          onBatchCreated={(receipt: TeamDispatchBatchReceiptDto) => {
            notify(
              `Sending to ${receipt.team_circle_name}`,
              `${receipt.device_receipts.length} target ${receipt.device_receipts.length === 1 ? "device" : "devices"}`,
              { tone: "cyan" },
            );
            history.clearSelection();
          }}
        />

        <TeamCircleModal
          open={teamCircleModal.open}
          nearby={teamCandidates}
          onRefreshNearby={refreshNearby}
          initialTab={teamCircleModal.tab}
          circles={circles}
          activeCircleId={activeCircleId}
          onClose={closeCircleModal}
          onCircleCreatedOrJoined={acceptedCircle}
          notify={(t, d) => notify(t, d, { tone: "cyan" })}
        />

        <PairDeviceModal
          open={pairModalOpen}
          onClose={() => setPairModalOpen(false)}
          status={status}
          nearby={nearby}
          onRefreshNearby={refreshNearby}
          onOpenTeamJoin={() => setTeamCircleModal({ open: true, tab: "join" })}
          run={run}
          notify={(t, d) => notify(t, d)}
        />

        <SettingsModal
          open={settingsOpen}
          initialTab={settingsTab}
          onClose={() => setSettingsOpen(false)}
          status={status}
          appearance={appearance}
          changeAppearance={changeAppearance}
          spacesState={spacesState}
          onSpacesStateChange={next => {
            spacesReadSeqRef.current += 1;
            setSpacesState(next);
            if (next.work_safe) setActiveSpace("work");
          }}
          hotkeyPrefs={hotkeyPrefs}
          onHotkeyPrefsChange={handleHotkeyPrefsChange}
          onSaveHotkeyPrefs={saveHotkeyPrefs}
          hotkeySyncManagedByHost
          onClipboardPolicyChange={saved => {
            // Invalidate any device poll started before the native save returned.
            statusRequest.current++;
            setStatus(current => current && { ...current, clipboard_download_policy: saved });
          }}
          transfers={transfers}
          plugins={plugins}
          onRefreshPlugins={refreshPlugins}
          updateInfo={updateInfo}
          updateProgress={updateProgress}
          checkingUpdate={checkingUpdate}
          installingUpdate={installingUpdate}
          onCheckUpdates={checkUpdates}
          onInstallUpdate={installUpdate}
          onOpenPairDevice={() => {
            void refreshNearby();
            setPairModalOpen(true);
          }}
          run={run}
          notify={(t, d) => notify(t, d)}
          removeUnpinned={history.clearUnpinned}
        />

        {upgradeGuide}
        {teamRequests}
        {status.nearby_pairing?.incoming && (
          <PairingRequestDialog key={status.nearby_pairing.request_id} prompt={status.nearby_pairing} run={run}
            onTeam={() => setTeamCircleModal({ open: true, tab: "create" })} />
        )}

        {confirm && (
          <ConfirmModal
            title={confirm.title}
            description={confirm.description}
            action={confirm.action}
            cancel={() => setConfirm(null)}
            confirm={() => {
              const fn = confirm.confirm;
              setConfirm(null);
              fn();
            }}
          />
        )}

        <ClipContextMenu<ClipContextActionId>
          open={Boolean(
            clipCtxMenu &&
              resolvedCtxTarget &&
              !privacyVeil &&
              splitScope === "clips" &&
              !hasBlockingModal,
          )}
          anchor={clipCtxMenu?.anchor ?? null}
          sections={ctxMenuSections}
          header={ctxMenuHeader}
          privacyVeil={privacyVeil}
          restoreFocusEl={clipCtxMenu?.restoreFocusEl ?? null}
          skipRestoreFocus={Boolean(editDraft || hasBlockingModal)}
          initialFocus={clipCtxMenu?.trigger === "keyboard" ? "first" : "menu"}
          onSelect={handleMainContextMenuSelect}
          onClose={closeClipCtxMenu}
        />

        {/* TOAST HOST */}
        {toasts.length > 0 && (
          <div className="toast-host" aria-live="polite" style={{ pointerEvents: "auto" }}>
            <div style={{ display: "flex", flexDirection: "column", gap: 6, alignItems: "center" }}>
              {toasts.map(toast => {
                const displayToast = redactToastForPrivacyVeil(toast, privacyVeil);
                return (
                  <div
                    key={toast.id}
                    className={`toast-pill ${toast.tone === "amb" || toast.tone === "error" ? "amb" : toast.tone === "cyan" ? "cyan" : ""}`}
                  >
                    {toast.tone === "error" ? (
                      <AlertTriangleIcon size={13} color="var(--sig-rose)" />
                    ) : toast.tone === "cyan" ? (
                      <TeamDiamondMark size={9} />
                    ) : toast.tone === "amb" ? (
                      <ClockIcon size={12} color="var(--sig-amber)" />
                    ) : (
                      <CheckDoubleIcon size={12} color="var(--sig-em)" />
                    )}
                    <span>
                      <strong>{displayToast.title}</strong>
                      {displayToast.detail ? ` · ${displayToast.detail}` : ""}
                    </span>
                    {displayToast.showAction && toast.actionLabel && toast.onAction && (
                      <button
                        type="button"
                        className="btn xs em"
                        onClick={() => {
                          toast.onAction?.();
                          dismissToast(toast.id);
                        }}
                      >
                        {toast.actionLabel}
                      </button>
                    )}
                    <button
                      type="button"
                      style={{ color: "var(--ink-3)", display: "inline-flex" }}
                      aria-label="Dismiss"
                      onClick={() => dismissToast(toast.id)}
                    >
                      <CloseIcon size={11} />
                    </button>
                  </div>
                );
              })}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
