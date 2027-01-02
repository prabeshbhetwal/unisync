import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type FocusEvent as ReactFocusEvent } from "react";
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
import { useChipRoom } from "./chip-room";
import { createCoalescer } from "./coalesce";
import { createTransferFeed } from "./transfer-feed";
import { ClipContextMenu } from "./ClipContextMenu";
import { clipDisplayTitle, clipTypeLabel, contentAccentColor, ClipRow, type ClipRowHandlers } from "./ClipRow";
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
  kindOf,
  OtpCountdownBadge,
  RichPreview,
  textStats,
  timeAgo,
} from "./clips";
import {
  isExpiredClip,
  reconcileFocusMainItem,
  resolveClipSpace,
  useHistory,
  type FocusMainItemFiltersState,
  type PendingRemoval,
} from "./history";
import { lastCopiedMs } from "./types";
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
import { extensionLetters, languageName } from "./KindBadge";
import {
  AlertTriangleIcon,
  CheckIcon,
  ChevronDownIcon,
  ClipboardIcon,
  ClockIcon,
  CloseIcon,
  CopyIcon,
  DownloadIcon,
  EditIcon,
  ExternalLinkIcon,
  EyeIcon,
  EyeOffIcon,
  FileIcon,
  FolderIcon,
  ForbiddenIcon,
  HardDriveIcon,
  LayersIcon,
  LockIcon,
  PaletteIcon,
  PinIcon,
  PlatformIcon,
  PlugIcon,
  PlusIcon,
  RefreshIcon,
  ScannerIcon,
  SearchIcon,
  SendIcon,
  SettingsIcon,
  ShieldCheckIcon,
  ShieldWarningIcon,
  SpaceGlyph,
  SwapIcon,
  TagIcon,
  TeamDiamondMark,
  TrashIcon,
  UploadIcon,
} from "./icons";
import { DeliveryDialog } from "./DeliveryDialog";
import { describeError, isFailureTitle } from "./errors";
import { describeClipSend } from "./device-send";
import { incomingTransferLabel } from "./file-actions";
import { opensAsProgram } from "./file-safety";
import { InlineImagePreview } from "./InlineImagePreview";
import { FileImageGallery } from "./FileImageGallery";
import { useOtpMasking } from "./otp-mask";
import { describeOtherDevices } from "./presence";
import { clampPreview } from "./preview-text";
import { useContentPrivacy } from "./privacy";
import { isPrivacyShortcut, PrivacyToggle } from "./PrivacyToggle";
import { OnboardingFlow } from "./Onboarding";
import { useUpgradeGuide } from "./UpgradeGuide";
import { computeDeliveryReceipt, receiptMark } from "./receipts";
import {
  ConfirmModal,
  PairDeviceModal,
  PairingRequestDialog,
  peerPresenceSummary,
  SettingsModal,
  sortCirclePeers,
  type SettingsTabId,
} from "./SettingsModal";
import {
  codeCanBeDeleted,
  computeOtpCountdown,
  formatOtpDisplay,
  hasRichFormatting,
  inspectJsonText,
  otpChannelLabel,
  parseJwtEntity,
} from "./smart";
import { formatColorModes, stripTrackingParams } from "./smart-actions";
import { detectOs, formatShortcut, isFocusedControl, isHeldAction, isPrimaryModifier, isTextField } from "./shortcuts";
import { moveClips } from "./space-moves";
import { ToastHost, useToasts, type Notify, type Toast } from "./toasts";
import { useVirtualRows, type VirtualEntry } from "./useVirtualRows";
import { queuePasteNotice } from "./paste-queue";
import { TeamDispatchStudio } from "./TeamDispatchStudio";
import { deliverySummary } from "./team-sender";
import { TeamInbox } from "./TeamInbox";
import { listen } from "@tauri-apps/api/event";
import { TeamCircleModal, TeamsArea } from "./TeamPopover";
import { TeamRequestDialog, emptyActivity, getTeamActivity } from "./TeamRequests";
import type {
  Appearance,
  ClipKind,
  DiscoveredPeerDto,
  PeerDto,
  FileTransferDto,
  HotkeyPrefsDto,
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
import { isOlderSpacesState } from "./types";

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
type ContentFilterId = "all" | "otp" | "image" | "link" | "code" | "file" | "color" | "text";

const OS = detectOs();
const IS_MAC = OS === "mac";
const IS_LINUX = OS === "linux";
const SEARCH_KBD = formatShortcut("Mod+K", OS);
const TEAM_KBD = formatShortcut("Mod+Shift+S", OS);
const TEAMS_VIEW_KBD = formatShortcut("Mod+Shift+I", OS);
const LOAD_STACK_KBD = formatShortcut("Mod+Shift+E", OS);
// Command+` switches windows on macOS, so Spaces use number keys there.
const SPACE_KBD = IS_MAC ? { personal: "⌘1", work: "⌘2", both: "⌘3" } : { personal: "Ctrl+`", work: "Ctrl+`", both: "Ctrl+`" };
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
      title={`Restore deleted clips (${formatShortcut("Mod+Z", OS)})`}
    >
      <ClockIcon size={11} aria-hidden="true" />
      <span>Undo ({batch.ids.length}) · {formatSecCountdown(seconds)}</span>
    </button>
  );
}

/** Whether a clip deserves the shield mark. Screening reads the whole clip, so each one is read once. */
const sensitiveClips = new WeakMap<PasteItemDto, boolean>();
function isSensitiveClip(item: PasteItemDto): boolean {
  let sensitive = sensitiveClips.get(item);
  if (sensitive === undefined) {
    sensitive = Boolean(item.otp_info) || screenItemLocally(item, { spacesEnabled: false }).some(found => found.severity === "block");
    sensitiveClips.set(item, sensitive);
  }
  return sensitive;
}

/** Clip text, cut to an amount the window can draw at once. Copy still uses all of it. */
function PreviewText({ text, className }: { text: string; className: string }) {
  const preview = clampPreview(text);
  return (
    <>
      <div className={className} style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{preview.text}</div>
      {preview.note && <p className="preview-note">{preview.note}</p>}
    </>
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
        {view.countText && <span className="history-stream-count">{view.countText}</span>}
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
        <button type="button" className="btn xs" onClick={onRetryLoadMore}>
          <RefreshIcon size={11} aria-hidden="true" />
          <span>{view.actionLabel}</span>
        </button>
      </div>
    );
  }
  if (view.kind === "manual-fallback") {
    return (
      <div className="history-stream-footer" data-paging-state="manual-fallback">
        <span className="history-stream-count">{view.text}</span>
        <button type="button" className="btn xs" onClick={onLoadMoreManual}>
          {view.actionLabel}
        </button>
      </div>
    );
  }
  if (view.kind === "more-available") {
    return (
      <div className="history-stream-footer is-subtle" data-paging-state="more-available">
        <span className="history-stream-count">{view.text}</span>
      </div>
    );
  }
  return (
    <div className="history-stream-footer is-end" data-paging-state="end">
      <span className="history-stream-count">{view.text}</span>
    </div>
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
  onRemove,
  onDismissOtp,
}: {
  item: PasteItemDto;
  masked: boolean;
  onToggleMask: () => void;
  nativeClipboard: boolean;
  onPasteOtp: () => void;
  onCopyOtp: () => void;
  onBurnOtp: () => void;
  onRemove: () => void;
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
        <span style={{ fontSize: 12, color: "var(--ink-2)", fontWeight: 600 }}>
          {otp.service_name || otp.domain_hint || "Verification code"}
        </span>
        <span className="kbd">{otpChannelLabel(otp.channel)}</span>
        <OtpCountdownBadge expiresAtMs={item.expires_at_ms} createdAtMs={item.created_ms} />
        <button
          type="button"
          className="btn xs icon-only"
          aria-label={masked ? "Show code for 10 seconds" : "Hide code"}
          onClick={onToggleMask}
        >
          {masked ? <EyeIcon size={12} /> : <EyeOffIcon size={12} />}
        </button>
      </div>

      <div className="split-flap-row" dir="ltr" role="img" aria-label={masked ? "Hidden verification code" : otp.code}>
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
            background: countdown.urgent ? "var(--sig-rose)" : "var(--sig-amber)",
            transition: "width 900ms linear",
          }}
        />
      </div>

      <div style={{ fontSize: 12, color: "var(--sig-amber)" }}>
        {countdown.label} · Left out of team sends
      </div>

      <div style={{ display: "flex", gap: 6, flexWrap: "wrap", justifyContent: "center" }}>
        {nativeClipboard && (
          <button type="button" className="btn sm pri" onClick={onPasteOtp}>
            <ClipboardIcon size={12} /> Paste code
          </button>
        )}
        <button type="button" className="btn sm" onClick={onCopyOtp}>
          <CopyIcon size={12} /> Copy
        </button>
        {codeCanBeDeleted(item) ? (
          <button type="button" className="btn sm rose" onClick={onBurnOtp}>
            <TrashIcon size={12} /> Delete on all devices
          </button>
        ) : (
          <button type="button" className="btn sm rose" onClick={onRemove}>
            <TrashIcon size={12} /> Delete
          </button>
        )}
        <button type="button" className="btn sm" onClick={() => onDismissOtp(false)}>
          <ForbiddenIcon size={12} /> Not a code
        </button>
      </div>
    </div>
  );
}

// =============================================================================
// Main window
// =============================================================================

export default function App() {
  const [status, setStatus] = useState<StatusDto>();
  const [nearby, setNearby] = useState<DiscoveredPeerDto[]>([]);
  const [transfers, setTransfers] = useState<FileTransferDto[]>([]);
  const [transferFeed] = useState(() => createTransferFeed(api.listTransfers, api.onTransferUpdated, setTransfers));
  const [plugins, setPlugins] = useState<PluginDto[]>([]);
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
  const moreFiltersTrigger = useRef<HTMLButtonElement>(null);
  const moreFiltersMenu = useRef<HTMLDivElement>(null);
  const [deviceFilterId, setDeviceFilterId] = useState<string | null>(null);

  // Popovers & Modals
  const [devicesOpen, setDevicesOpen] = useState(false);
  const devicesButton = useRef<HTMLButtonElement>(null);
  // Closing the devices panel removes the field that had focus. Put focus back on its button.
  useEffect(() => {
    if (!devicesOpen) return;
    return () => {
      if (!document.activeElement || document.activeElement === document.body) devicesButton.current?.focus({ preventScroll: true });
    };
  }, [devicesOpen]);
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
  const settingsButtonRef = useRef<HTMLButtonElement>(null);
  const [settingsTab, setSettingsTab] = useState<SettingsTabId>("general");
  const [settingsFocusPair, setSettingsFocusPair] = useState(false);
  const [pairModalOpen, setPairModalOpen] = useState(false);
  const [pairReturnToSettings, setPairReturnToSettings] = useState(false);
  const [capturingNow, setCapturingNow] = useState(false);
  const [deliveryItemId, setDeliveryItemId] = useState<string | null>(null);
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
  const [dispatchRecipient, setDispatchRecipient] = useState<{ teamId: string; userId: string } | null>(null);
  const [minimizedBeam, setMinimizedBeam] = useState<string | null>(null);
  const [veiledTeamOffers, setVeiledTeamOffers] = useState<TeamArrivalOfferDto[]>([]);

  // Privacy Veil & Hotkey Prefs
  const privacy = useContentPrivacy();
  const privacyVeil = privacy.hidden;
  const hiddenHeading = useRef<HTMLHeadingElement>(null);
  const hideButton = useRef<HTMLButtonElement>(null);
  const restoreFocus = useRef(false);
  const [hotkeyPrefs, setHotkeyPrefs] = useState<HotkeyPrefsDto>({
    preset: IS_MAC ? "plain_text_purist" : "standard",
    copied_stack: "Alt+Shift+V",
    quick_shelf: IS_MAC ? "Alt+Shift+S" : IS_LINUX ? "Super+Shift+V" : "Ctrl+Shift+V",
    paste_next: IS_MAC ? "Control+Shift+V" : "Ctrl+Alt+Shift+V",
    main_window: null,
    bare_digits_fast_paste: false,
    experimental_auto_pop: false,
  });
  const latestSpacesRef = useRef<SpacesStateDto | null>(null);
  /** Shows `next` unless something newer is already on screen. Returns what is shown. */
  const applySpacesState = useCallback((next: SpacesStateDto): SpacesStateDto => {
    const shown = latestSpacesRef.current;
    if (shown && isOlderSpacesState(next, shown)) return shown;
    latestSpacesRef.current = next;
    setSpacesState(next);
    if (next.work_safe) setActiveSpace("work");
    return next;
  }, []);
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
  // One draft per clip, so looking at another clip never throws typing away.
  const [editDrafts, setEditDrafts] = useState<Record<string, { text: string; html: string }>>({});
  const [editSaving, setEditSaving] = useState(false);
  const [tagDraft, setTagDraft] = useState("");
  const [runningPluginId, setRunningPluginId] = useState<string | null>(null);

  const chipRoom = useChipRoom();
  const [whisperDismissed, setWhisperDismissed] = useState(() => {
    try {
      return window.localStorage.getItem(WHISPER_KEY) === "1";
    } catch {
      return false;
    }
  });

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
  const appearanceWrites = useRef(Promise.resolve());
  const savedAppearance = useRef<Appearance>(appearance);
  const appearanceDirtyRef = useRef(false);
  const pendingAppearanceWrites = useRef(0);
  const appearanceWriteSeq = useRef(0);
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
  const { toasts, notify, dismiss: dismissToast, clear: clearToasts } = useToasts(() => privacyVeilRef.current);
  const otpMasking = useOtpMasking(status?.setup_completed === true);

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
      clearToasts();
      setDevicesOpen(false);
      setMoreFiltersOpen(false);
      setHistoryDragActive(false);
      setSettingsOpen(false);
      setPairModalOpen(false);
      setPairReturnToSettings(false);
      setTeamCircleModal(prev => prev.open ? { ...prev, open: false } : prev);
      setClipCtxMenu(null);
      setOpenImageId(null);
      setOcrLensOpen(false);
      setOcrLiveText(null);
      setDeliveryItemId(null);
      pendingTeamSelection.current = null;
      setDispatchStudioOpen(false);
      setConfirm(null);
    } else if (restoreFocus.current) {
      restoreFocus.current = false;
      hideButton.current?.focus();
    }
  }, [privacyVeil, privacy.loading, status?.setup_completed, clearToasts]);

  // Reading these also clears them in the program, so they stay here until each one is dismissed.
  const [startupNotices, setStartupNotices] = useState<Toast[]>([]);
  const startupNoticesRead = useRef(false);
  const nextStartupNoticeId = useRef(-1);
  const windowReady = !privacyVeil && !privacy.loading && status !== null;
  useEffect(() => {
    if (!windowReady || startupNoticesRead.current) return;
    let retry = 0;
    let stopped = false;
    const read = (triesLeft: number) => void api.takeStartupNotices().then(
      notices => {
        startupNoticesRead.current = true;
        const added = (notices ?? []).map((detail): Toast => (
          { id: nextStartupNoticeId.current--, title: "While UniSync was starting", detail, tone: "error" }
        ));
        if (added.length) setStartupNotices(shown => [...shown, ...added]);
      },
      () => { if (triesLeft > 0 && !stopped) retry = window.setTimeout(() => read(triesLeft - 1), 3_000); },
    );
    read(3);
    return () => {
      stopped = true;
      window.clearTimeout(retry);
    };
  }, [windowReady]);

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
    notify,
    confirm: setConfirm,
    pasteNextHint: formatShortcut(hotkeyPrefs.paste_next, OS),
    onBeforeLiveUpdate: captureLiveScrollAnchor,
    onScopeReset: resetMasterScroll,
  });

  historyLoadMoreAutoRef.current = history.loadMoreAuto;

  // One flat list of headers and rows, of which only the visible part is in the page.
  const listEntries = useMemo<VirtualEntry[]>(
    () => history.groups.flatMap(group => [
      { key: `group:${group.label}`, kind: "header" as const },
      ...group.items.map(item => ({ key: item.id, kind: "row" as const })),
    ]),
    [history.groups],
  );
  const listContent = useMemo(() => {
    let position = 0;
    return history.groups.flatMap<{ group: (typeof history.groups)[number] } | { item: PasteItemDto; position: number }>(group => [
      { group },
      ...group.items.map(item => ({ item, position: position += 1 })),
    ]);
  }, [history.groups]);
  const virtualRows = useVirtualRows({
    scrollRef: masterScrollRef,
    entries: listEntries,
    estimate: { header: 28, row: 48 },
    keep: [history.activeItem?.id, clipCtxMenu?.primaryId],
    active: status?.setup_completed === true && !privacyVeil && splitScope === "clips",
  });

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
        const offset = virtualRows.offsetOf(itemId);
        const list = virtualRows.listRef.current;
        return offset === null || !list ? null : list.getBoundingClientRect().top + offset;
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

  useEffect(transferFeed.start, [transferFeed]);

  useEffect(() => {
    void loadStatus();
    if (version > 0) void transferFeed.refresh();
  }, [version, loadStatus, transferFeed]);

  useEffect(() => {
    let disposed = false;
    void api.getSpacesState().then(st => {
      if (disposed || applySpacesState(st) !== st) return;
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
          "This clip is Personal and Work Safe is on",
          "Turn off Work Safe to see it",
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
      if (plan.clearKind || plan.clearSmartLens) {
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
    const refreshes = createCoalescer(refresh, { waitMs: 80, maxWaitMs: 500 });
    const scheduleRefresh = refreshes.schedule;
    const stop = [
      api.onEngineChanged(scheduleRefresh),
      api.onPresenceLag(refreshes.flush),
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
      api.onUpdateProgress(p => setUpdateProgress(p)),
      api.onShowUpdateTab(() => {
        if (privacyVeilRef.current) return;
        setSettingsTab("updates");
        setSettingsOpen(true);
        void checkUpdates(true);
      }),
      api.onOtpArrival(() => refresh()),
      api.onOtpExpired(() => refresh()),
      api.onTeamDispatchOpen(({ itemIds }) => {
        if (privacyVeilRef.current) return;
        setDispatchStagedIds(itemIds);
        setDispatchRecipient(null);
        setDispatchStudioOpen(true);
      }),
      api.onFocusMainItem(({ itemId }) => {
        if (privacyVeilRef.current) return;
        focusMainItemRef.current(itemId);
      }),
      api.onSpacesChanged(st => {
        if (!disposed) applySpacesState(st);
      }),
      api.onRemoteSettingsChanged(change => {
        if (disposed) return;
        if (change?.controller_name) {
          notify("Setting changed from a phone", `${change.controller_name} updated ${change.change}.`);
        }
        scheduleRefresh();
        void refreshHotkeyPrefs(() => disposed);
        void api.getSpacesState().then(st => {
          if (!disposed) applySpacesState(st);
        }, () => {});
      }),
      api.onPasteStackChanged(nextStack => {
        setPasteStack(nextStack);
      }),
      api.onPasteStackResult(result => {
        const notice = queuePasteNotice(result);
        if (notice) notify(notice.title, notice.detail, isFailureTitle(notice.title) ? undefined : { tone: "amb" });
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
      refreshes.cancel();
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

  const run = useCallback(async (task: () => Promise<unknown>, success?: string, failure = "Couldn't finish that") => {
    try {
      await task();
      if (success) notify(success);
      refresh();
      return true;
    } catch (error) {
      notify(failure, String(error), { tone: "error" });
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
      history.filters({ kind: null, smartLens: null });
    } else if (nextFilter === "otp") {
      history.filters({ kind: null, smartLens: "codes" });
    } else {
      const map: Record<string, ClipKind> = {
        image: "Image",
        link: "Url",
        code: "Code",
        file: "File",
        color: "Color",
        text: "Text",
      };
      history.filters({ kind: map[nextFilter] ?? null, smartLens: null });
    }
  }, [history]);

  const activeOtpCount = useMemo(() => {
    const now = Date.now();
    const fromItems = history.items.filter(
      it => Boolean(it.otp_info) && (!it.expires_at_ms || it.expires_at_ms > now),
    ).length;
    return Math.max(fromItems, history.summary?.active_otps ?? 0);
  }, [history.items, history.summary?.active_otps]);

  const inboxItemCount = activity.offers.length;
  const editDraft = history.activeItem ? editDrafts[history.activeItem.id] ?? null : null;
  const updateDraft = useCallback((itemId: string, draft: { text: string; html: string } | null) => {
    setEditDrafts(current => {
      const { [itemId]: _closed, ...others } = current;
      return draft ? { ...others, [itemId]: draft } : others;
    });
  }, []);
  /** Opens the editor, returning to unfinished typing if there is some. */
  const startEdit = useCallback((item: PasteItemDto) => {
    setEditDrafts(current => current[item.id] ? current : { ...current, [item.id]: { text: item.preview_text, html: item.html_content ?? "" } });
  }, []);
  const closeEdit = useCallback((item: PasteItemDto) => {
    const draft = editDrafts[item.id];
    if (!draft) return;
    if (draft.text === item.preview_text && draft.html === (item.html_content ?? "")) {
      updateDraft(item.id, null);
      return;
    }
    setConfirm({
      title: "Discard your changes?",
      description: "Your edits to this clip haven't been saved.",
      action: "Discard changes",
      confirm: () => updateDraft(item.id, null),
    });
  }, [editDrafts, updateDraft]);

  /** What Enter, double-click and the main button all do: links are copied without their trackers. */
  const copyingLink = useRef(false);
  const copyClip = useCallback((item: PasteItemDto, plain = false) => {
    const clean = item.primary_type === "Url" && !plain ? stripTrackingParams(item.preview_text) : null;
    if (!clean?.changed || isExpiredClip(item)) {
      history.actions.copy(item, plain, false);
      return;
    }
    if (copyingLink.current) return;
    copyingLink.current = true;
    void copyValue(clean.cleanUrl, notify, "Clean link copied", {
      itemId: item.id, onPromoted: history.actions.promoteItem, refresh,
    }).finally(() => { copyingLink.current = false; });
  }, [history.actions, notify, refresh]);

  // Reset detail-stage local state when active item changes
  const selectedItem = history.activeItem ?? null;
  const visibleImageId = useRef<string | undefined>(undefined);
  visibleImageId.current = privacyVeil ? undefined : selectedItem?.id;

  const sendToDevice = async (itemId: string, peer: PeerDto) => {
    try {
      const results = await api.sendClipsToPeer([itemId], peer.device_id);
      const { title, detail, tone } = describeClipSend(results, peer.device_name);
      notify(title, detail, { tone });
      refresh();
    } catch (error) {
      notify(`Couldn't send to ${peer.device_name}`, String(error), { tone: "error" });
    }
  };
  useEffect(() => {
    setOcrLensOpen(false);
    setOcrLiveText(null);
    setJwtDecodedView(false);
    setRichPlainView(false);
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

  // Open the team sender with these clips
  const openDispatchWithIds = useCallback(
    (ids: string[], recipient: typeof dispatchRecipient = null) => {
      if (privacyVeilRef.current) return;
      if (circles.length === 0) {
        pendingTeamSelection.current = ids.length ? [...ids] : selectedItem ? [selectedItem.id] : [];
        setTeamCircleModal({ open: true, tab: "create" });
        notify("Create or join a team first", "Your selection will be ready to send after that", { tone: "cyan" });
        return;
      }
      setDispatchStagedIds(ids.length > 0 ? ids : selectedItem ? [selectedItem.id] : []);
      setDispatchRecipient(recipient);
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
    setDispatchRecipient(null);
    setDispatchStudioOpen(true);
  }, [teamCircleModal.open, circles, privacyVeil, status?.setup_completed]);

  /** Moves clips one by one and says exactly how many moved, even when some fail. */
  const moveClipsToSpace = useCallback(async (items: readonly PasteItemDto[], target: SpaceId) => {
    if (spacesState.enabled && spacesState.work_safe && target === "personal") {
      notify("Personal clips are hidden", "Turn off Work Safe to move clips to Personal", { tone: "amb" });
      return false;
    }
    const name = target === "work" ? "Work" : "Personal";
    const { moved, error } = await moveClips(items, target, item => history.actions.patchItem?.({ ...item, space_id: target }));
    refresh();
    if (error) {
      notify(
        moved.length ? `Couldn't move ${items.length - moved.length} of ${items.length} clips to ${name}` : `Couldn't move to ${name}`,
        String(error),
        { tone: "error" },
      );
      return false;
    }
    const appName = items.length === 1 ? items[0].source_app_name : null;
    notify(items.length === 1 ? `Moved to ${name}` : `Moved ${moved.length} clips to ${name}`, undefined, {
      tone: target === "work" ? "info" : "em",
      actionLabel: appName ? `Always put ${appName} in ${name}` : undefined,
      onAction: appName
        ? () => {
            void api.upsertSpaceRoutingRule({
              rule_id: `learned-${appName.toLowerCase().replace(/[^a-z0-9]/g, "-")}`,
              match_kind: "app_id",
              pattern: appName,
              target_space: target,
              priority: 5,
              enabled: true,
            }).then(
              next => {
                applySpacesState(next);
                notify(`Clips from ${appName} will go to ${name}`);
              },
              error => notify("Couldn't save the rule", String(error), { tone: "error" }),
            );
          }
        : undefined,
    });
    return true;
  }, [history.actions, notify, refresh, spacesState.enabled, spacesState.work_safe]);

  const bridgeClipOnce = useCallback(async (item: PasteItemDto) => {
    const target: SpaceId = resolveClipSpace(item) === "work" ? "personal" : "work";
    if (spacesState.enabled && spacesState.work_safe && target === "personal") {
      notify("Personal clips are hidden", "Turn off Work Safe to share clips to Personal", { tone: "amb" });
      return;
    }
    const name = target === "work" ? "Work" : "Personal";
    try {
      const result = await api.bridgeClipOnce(item.id, target, 900);
      history.actions.patchItem?.({ ...item, is_bridged: true, bridged_expires_at_ms: result.expires_at_ms });
      notify(`Shared with ${name} for 15 minutes`, "It leaves there by itself after that", { tone: "amb" });
    } catch (error) {
      notify(`Couldn't share with ${name}`, String(error), { tone: "error" });
    }
  }, [history.actions, notify, spacesState.enabled, spacesState.work_safe]);

  const toggleWorkSafe = useCallback(async () => {
    if (!spacesState.enabled) return;
    try {
      const wanted = !spacesState.work_safe;
      const shown = applySpacesState(await api.setWorkSafe(wanted));
      // Changed again somewhere else before the answer came. The switch already shows that.
      if (shown.work_safe !== wanted) return;
      if (wanted) {
        notify("Work Safe is on", "Personal clips are hidden");
      } else {
        notify("Work Safe is off", "Personal clips are visible again");
      }
    } catch (error) {
      notify("Couldn't update Work Safe", String(error), { tone: "error" });
    }
  }, [spacesState.enabled, spacesState.work_safe, notify]);

  const cycleSpaceShortcut = useCallback((picked?: SpaceScope) => {
    if (!spacesState.enabled) return;
    if (spacesState.work_safe && picked !== "work") {
      notify("Personal clips are hidden", "Turn off Work Safe to see them", { tone: "amb" });
      return;
    }
    setSplitScope("clips");
    setActiveSpace(prev => picked ?? (prev === "personal" ? "work" : prev === "work" ? "both" : "personal"));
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

  // The keyed preview owns the download. Consume the menu request in this
  // render cycle so revisiting the same item cannot reopen its viewer.
  useEffect(() => {
    if (openImageId) setOpenImageId(null);
  }, [openImageId]);

  const modalOpen = settingsOpen || pairModalOpen || teamCircleModal.open || dispatchStudioOpen || deliveryItemId !== null || !!confirm;
  const upgradeGuide = useUpgradeGuide(status, modalOpen || privacyVeil);
  const hasBlockingModal = !!(upgradeGuide || modalOpen || status?.nearby_pairing || activity.requests.length);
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
    const inInput = isTextField(target);
    const inSearch = target === searchRef.current;
    const mod = isPrimaryModifier(event, OS);
    const bare = !event.metaKey && !event.ctrlKey && !event.altKey;
    const key = event.key.toLowerCase();

    const filterMenu = moreFiltersMenu.current;
    if (filterMenu && !inInput) {
      if (key === "escape") {
        event.preventDefault();
        setMoreFiltersOpen(false);
        return;
      }
      if (["arrowdown", "arrowup", "home", "end"].includes(key)) {
        event.preventDefault();
        const items = Array.from(filterMenu.querySelectorAll("button"));
        const index = items.findIndex(item => item === document.activeElement);
        const next = key === "home" || (index < 0 && key === "arrowdown") ? 0 :
          key === "end" || index < 0 ? items.length - 1 :
          (index + (key === "arrowdown" ? 1 : -1) + items.length) % items.length;
        items[next]?.focus();
        return;
      }
    }

    // A shortcut runs once for each press. Text boxes still repeat their own editing keys.
    if ((mod || event.altKey) && isHeldAction(event, inInput)) {
      event.preventDefault();
      return;
    }

    // ⌘K / Ctrl+K or / focuses Search
    if ((mod && !event.shiftKey && !event.altKey && (key === "k" || key === "f")) || (!inInput && bare && key === "/")) {
      event.preventDefault();
      setMoreFiltersOpen(false);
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
    if (mod && !event.shiftKey && !event.altKey && key === "d") {
      event.preventDefault();
      setMoreFiltersOpen(false);
      setDevicesOpen(v => !v);
      return;
    }

    // ⌘⇧I / Ctrl+Shift+I toggles Team Inbox
    if (mod && event.shiftKey && key === "i") {
      event.preventDefault();
      setSplitScope(prev => (prev === "team-inbox" ? "clips" : "team-inbox"));
      return;
    }

    // Ctrl+` steps through Spaces. On macOS ⌘` belongs to the system, so ⌘1, ⌘2 and ⌘3 pick one.
    if (mod && !event.altKey && !event.shiftKey && spacesState.enabled) {
      const picked = IS_MAC ? ({ "1": "personal", "2": "work", "3": "both" } as const)[key] : undefined;
      if (picked || (!IS_MAC && key === "`")) {
        event.preventDefault();
        cycleSpaceShortcut(picked);
        return;
      }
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
    const inPanelField = Boolean(target?.closest(".device-popover, [data-clip-editor]"));
    if (key === "escape" && (!inInput || inSearch || inPanelField)) {
      event.preventDefault();
      if (devicesOpen) setDevicesOpen(false);
      else if (moreFiltersOpen) setMoreFiltersOpen(false);
      else if (editDraft && selectedItem) closeEdit(selectedItem);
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

    if (inSearch && key === "enter" && selectedItem && !mod && !event.altKey) {
      event.preventDefault();
      if (!event.repeat) copyClip(selectedItem, event.shiftKey);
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

    // Holding a key must not go on to the next clip. Only moving through the list repeats.
    if (event.repeat) {
      if (key === "enter" || isHeldAction(event, false)) event.preventDefault();
      return;
    }

    // Bare X (ONLY when list focused in Main Split per CD-03) or Shift+Space toggles multi-select
    if ((key === "x" && bare) || (event.shiftKey && key === " " && bare)) {
      event.preventDefault();
      history.toggle(selectedItem.id);
      return;
    }

    // A focused button, tab or link answers these keys itself. Clip rows are not controls.
    const onControl = isFocusedControl(target);
    if (key === "enter" && !onControl && !mod && !event.altKey) {
      event.preventDefault();
      copyClip(selectedItem, event.shiftKey);
    } else if (key === "p" && !event.shiftKey && !event.altKey && (mod || bare)) {
      event.preventDefault();
      history.actions.pin(selectedItem);
    } else if (!onControl && ((key === "delete" && bare) || (mod && key === "backspace"))) {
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

  // The same filters in the same order at every width. What does not fit moves under "More".
  const { primaryChips, overflowChips } = useMemo(() => {
    const chips: { id: ContentFilterId; label: string }[] = [
      { id: "all", label: "All" },
      // Stays while it is the active filter, so it can always be turned off.
      ...(activeOtpCount > 0 || contentFilter === "otp" ? [{ id: "otp" as const, label: `Codes (${activeOtpCount})` }] : []),
      { id: "text", label: "Text" },
      { id: "link", label: "Links" },
      { id: "image", label: "Images" },
      { id: "file", label: "Files" },
      { id: "code", label: "Code" },
      { id: "color", label: "Colors" },
    ];
    return { primaryChips: chips.slice(0, chipRoom), overflowChips: chips.slice(chipRoom) };
  }, [chipRoom, activeOtpCount, contentFilter]);

  const moreFiltersVisible = moreFiltersOpen && splitScope === "clips" && overflowChips.length > 0;
  useLayoutEffect(() => {
    if (!moreFiltersVisible) {
      if (moreFiltersOpen) setMoreFiltersOpen(false);
      return;
    }
    const menu = moreFiltersMenu.current;
    const trigger = moreFiltersTrigger.current;
    (menu?.querySelector<HTMLButtonElement>('[aria-checked="true"]') ??
      menu?.querySelector<HTMLButtonElement>("button"))?.focus();
    return () => {
      const focused = document.activeElement;
      if (trigger?.isConnected && (focused === document.body || menu?.contains(focused))) {
        trigger.focus();
      }
    };
  }, [moreFiltersVisible, moreFiltersOpen]);

  // More stays open only while focus is on its button or in its menu.
  const closeMoreFiltersOnLeave = (event: ReactFocusEvent) => {
    const next = event.relatedTarget;
    if (next && next !== moreFiltersTrigger.current && !moreFiltersMenu.current?.contains(next)) {
      setMoreFiltersOpen(false);
    }
  };

  const selectedIdSet = useMemo(() => new Set(history.multi), [history.multi]);
  const bulkMoveOptions = useMemo(() => {
    if (!spacesState.enabled || !selectedIdSet.size) return [];
    const selected = history.items.filter(item => selectedIdSet.has(item.id));
    const destinations: SpaceId[] = spacesState.work_safe ? ["work"] : ["work", "personal"];
    return destinations.map(target => ({
      target,
      clips: selected.filter(item => resolveClipSpace(item) !== target),
    })).filter(option => option.clips.length > 0);
  }, [history.items, selectedIdSet, spacesState.enabled, spacesState.work_safe]);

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
  const others = useMemo(() => describeOtherDevices(sortedPeers), [sortedPeers]);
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
  // The delivery dialog keeps the clip it was opened for, and closes if that clip goes away.
  const deliveryItem = deliveryItemId === null ? null : history.items.find(it => it.id === deliveryItemId) ?? null;
  const deliveryReceipt = useMemo(
    () => (deliveryItem && status ? computeDeliveryReceipt(deliveryItem, status.peers, status.clipboard_download_policy) : null),
    [deliveryItem, status],
  );
  useEffect(() => {
    if (deliveryItemId !== null && !deliveryItem) setDeliveryItemId(null);
  }, [deliveryItemId, deliveryItem]);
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
        otpMasked: otpMasking.isMasked(primary.id),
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
    otpMasking,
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

  const downloadFile = useCallback(async (item: PasteItemDto) => {
    try {
      const savedPath = await api.fileItemAction(item.id, "download");
      notify("Saved to Downloads", savedPath || undefined, savedPath
        ? {
            actionLabel: IS_MAC ? "Show in Finder" : "Show in folder",
            onAction: () => {
              void api.revealPath(savedPath).catch(error => notify("Couldn't show the file", String(error), { tone: "error" }));
            },
          }
        : undefined);
      refresh();
    } catch (error) {
      notify("Couldn't save the file", String(error), { tone: "error" });
    }
  }, [notify, refresh]);

  /** Programs and scripts are saved and shown in their folder. Everything else opens. */
  const openFile = useCallback(async (item: PasteItemDto) => {
    if (!opensAsProgram(item)) {
      await run(() => api.fileItemAction(item.id, "open"), undefined, "Couldn't open the file");
      return;
    }
    await run(async () => {
      const savedPath = await api.fileItemAction(item.id, "download");
      if (savedPath) await api.revealPath(savedPath);
    }, "Saved to Downloads", "Couldn't show the file");
  }, [run]);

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
        otpMasking.toggle(item.id);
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

      // Single non-OTP Copy / Paste. The menu offers the original and the clean link separately.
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
        copyValue(clean, notify, "Clean link copied");
        break;
      }
      case "copy-markdown-link":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, notify, "Markdown link copied");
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
              setOcrLiveText(text || "No text found in this image.");
              setOcrLensOpen(true);
            }
            notify(text ? "Text extracted" : "No text detected");
            refresh();
          } catch (err) {
            if (ctxOcrReqRef.current === reqSeq) {
              notify("Couldn't read the text", privacyVeilRef.current ? undefined : String(err), { tone: "error" });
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
          copyValue(ocrText, notify, "Extracted text copied");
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
        void openFile(item);
        break;
      case "download-file":
        void downloadFile(item);
        break;
      case "copy-color-hex":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, notify, "Copied HEX");
        }
        break;
      case "copy-color-rgb":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, notify, "Copied RGB");
        }
        break;
      case "copy-color-oklch":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, notify, "Copied OKLCH");
        }
        break;
      case "copy-json-pretty":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, notify, "Formatted JSON copied");
        }
        break;
      case "copy-json-minify":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, notify, "Minified JSON copied");
        }
        break;
      case "toggle-jwt-decode":
        if (selectedItem?.id !== item.id) history.select(item.id);
        setJwtDecodedView(v => !v);
        break;
      case "copy-jwt-claims":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, notify, "JWT claims copied");
        }
        break;
      case "copy-code-fence":
        if (entry.meta?.copyValue) {
          copyValue(entry.meta.copyValue, notify, "Markdown fence copied");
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
        startEdit(item);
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
            notify(inStack ? "Removed from the paste queue" : "Added to the paste queue");
          } catch (err) {
            notify("Couldn't update the paste queue", String(err), { tone: "error" });
          }
        })();
        break;
      case "move-space-work":
        void moveClipsToSpace([item], "work");
        break;
      case "move-space-personal":
        if (!spacesState.work_safe) {
          void moveClipsToSpace([item], "personal");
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
        setDeliveryItemId(item.id);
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
            const next = formatShortcut(hotkeyPrefs.paste_next, OS);
            notify(`Pasted 1 of ${targetItems.length}`, next ? `Press ${next} for the next one` : "The rest are in the paste queue");
          } catch (err) {
            notify("Couldn't paste the first clip", String(err), { tone: "error" });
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
      case "batch-move-personal": {
        const target: SpaceId = entry.id === "batch-move-work" ? "work" : "personal";
        if (target === "personal" && spacesState.work_safe) break;
        const elsewhere = targetItems.filter(it => resolveClipSpace(it) !== target);
        if (!elsewhere.length) break;
        void moveClipsToSpace(elsewhere, target).then(done => { if (done) history.clearSelection(); });
        break;
      }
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
    otpMasking,
    copyClip,
    startEdit,
    hotkeyPrefs.paste_next,
    notify,
    ctxOcrById,
    refresh,
    run,
    pasteStack,
    openFile,
    downloadFile,
    moveClipsToSpace,
    spacesState.work_safe,
    bridgeClipOnce,
    openDispatchWithIds,
  ]);

  const rowActions = useRef<ClipRowHandlers>(null!);
  rowActions.current = {
    open: (item, event) => {
      if (isMacCtrlContextClick(event)) return;
      if (isMultiSelectModifier(event)) history.select(item.id, "toggle");
      else history.select(item.id, event.shiftKey ? "range" : undefined);
    },
    copy: (item, event) => {
      if (!isMacCtrlContextClick(event)) copyClip(item);
    },
    toggle: (item, event) => {
      if (isMacCtrlContextClick(event)) return;
      event.stopPropagation();
      history.toggle(item.id);
    },
    menu: (item, event) => {
      event.preventDefault();
      event.stopPropagation();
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
        anchor: anchorFromPointer(event.clientX, event.clientY),
        trigger: "pointer",
        restoreFocusEl: event.currentTarget,
      });
    },
  };
  const rowHandlers = useMemo<ClipRowHandlers>(() => ({
    open: (item, event) => rowActions.current.open(item, event),
    copy: (item, event) => rowActions.current.copy(item, event),
    menu: (item, event) => rowActions.current.menu(item, event),
    toggle: (item, event) => rowActions.current.toggle(item, event),
  }), []);

  const toastHost = (
    <ToastHost toasts={[...startupNotices, ...toasts]} onDismiss={id => {
      if (id < 0) setStartupNotices(current => current.filter(notice => notice.id !== id));
      else dismissToast(id);
    }} />
  );

  // Startup / Failure Splash
  if (!status) {
    return (
      <div className="aether-app">
        <div className="aether-shell" style={{ maxWidth: "100%", height: "100vh", borderRadius: 0, border: "none" }}>
          <main className="welcome-stage">
            <div className="prism-monolith" aria-hidden="true"><Brand size={48} /></div>
            <h1 className="prism-title" style={{ fontSize: 22 }}>UniSync</h1>
            <p style={{ fontSize: 12, color: "var(--ink-2)" }} role="status">
              {failure ? "UniSync couldn't start" : "Opening your clips…"}
            </p>
            {failure && (
              <>
                <p role="alert" style={{ color: "var(--sig-rose)", maxWidth: 420, wordBreak: "break-word" }}>{describeError(failure).message}</p>
                <button type="button" className="btn pri" onClick={() => void loadStatus()}>Try again</button>
              </>
            )}
          </main>
        </div>
      </div>
    );
  }

  const notifyTeams: Notify = (title, detail, options) =>
    notify(title, detail, isFailureTitle(title) ? options : { tone: "cyan", ...options });
  const request = activity.requests[0];
  const waiting = activity.waiting[0];
  async function cancelTeamRequest(id: string) {
    try {
      await api.respondTeamNearbyJoin(id, false);
      if (previousWait.current?.id === id) previousWait.current = null;
      pendingTeamSelection.current = null;
      setTeamNotice("Request cancelled.");
    } catch {
      setTeamNotice("Couldn’t cancel the request. Check your teams.");
    }
    await refreshTeams();
  }
  const teamRequests = request && !status.nearby_pairing ? (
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
    <div className="dash-toolbar is-flexible" role="status" style={{ justifyContent: "center" }}>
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
        {status.nearby_pairing && (
          <PairingRequestDialog key={status.nearby_pairing.request_id} prompt={status.nearby_pairing} run={run}
            onTeam={() => setTeamCircleModal({ open: true, tab: "create" })} />
        )}
        <OnboardingFlow
          teamReady={circles.length > 0}
          spacesEnabled={spacesState.enabled}
          status={status}
          nearby={nearby}
          onRefreshNearby={refreshNearby}
          onOpenTeamJoin={() => setTeamCircleModal({ open: true, tab: "join" })}
          onPaired={refresh}
          onComplete={(name, capture, auto, spaces) => run(async () => {
            // Before anything is saved, so the first clips already land in the right Space.
            // Off is saved too: a failed try may already have turned them on. A switch left alone
            // changes nothing, as it may only be showing that the saved setting isn't known yet.
            if (spaces !== null) applySpacesState(await api.setSpacesEnabled(spaces));
            await api.completeSetup(name, capture, auto);
          }, undefined, "Couldn't finish setup")}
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
          notify={notifyTeams}
        />
        {toastHost}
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
              <h1 ref={hiddenHeading} tabIndex={-1} style={{ fontSize: 15, fontWeight: 600 }}>Content hidden</h1>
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

  const incomingTransfers = incomingTransferLabel(transfers);
  const filtersActive = Boolean(history.query || contentFilter !== "all" || deviceFilterId || history.pinned);
  const overflowFilterActive = overflowChips.some(c => c.id === contentFilter);
  const selectedSpaceId: SpaceId = selectedItem ? resolveClipSpace(selectedItem) : "personal";
  const stackShortcut = formatShortcut(hotkeyPrefs.copied_stack, OS);
  const shelfShortcut = formatShortcut(hotkeyPrefs.quick_shelf, OS);
  const reachablePeers = sortedPeers.filter(p => p.is_self || p.connected).length;
  const lightTheme = document.documentElement.dataset.theme === "light";
  const openOverlay = (mode: "stack" | "shelf") =>
    api.openQuickOverlay({ mode, initial_space: effectiveSpaceScope })
      .catch(error => notify(mode === "stack" ? "Couldn't open Copied Stack" : "Couldn't open Quick Shelf", String(error), { tone: "error" }));
  const resumeCapture = () => void run(() => api.setCaptureEnabled(true), "UniSync is saving what you copy again", "Couldn't resume capture");
  const captureNow = async () => {
    if (capturingNow) return;
    setCapturingNow(true);
    try {
      const captured = await api.captureNow();
      notify(captured ? "Clipboard saved" : "Nothing new to save");
      if (captured) refresh();
    } catch (error) {
      notify("Couldn't save the clipboard", String(error), { tone: "error" });
    } finally {
      setCapturingNow(false);
    }
  };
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

              <div className="seg" role="group" aria-label="Clips and teams">
                {spacesState.enabled ? (
                  <>
                    <button
                      type="button"
                      className={
                        splitScope === "clips" && effectiveSpaceScope === "personal"
                          ? "on"
                          : spacesState.work_safe
                            ? "locked-tab"
                            : ""
                      }
                      aria-pressed={splitScope === "clips" && effectiveSpaceScope === "personal"}
                      title={
                        spacesState.work_safe
                          ? "Hidden while Work Safe is on"
                          : `Personal clips (${SPACE_KBD.personal})`
                      }
                      onClick={() => {
                        if (spacesState.work_safe) {
                          notify("Personal clips are hidden", "Turn off Work Safe to see them", { tone: "amb" });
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
                      className={splitScope === "clips" && effectiveSpaceScope === "work" ? "on" : ""}
                      aria-pressed={splitScope === "clips" && effectiveSpaceScope === "work"}
                      title={`Work clips (${SPACE_KBD.work})`}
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
                      className={
                        splitScope === "clips" && effectiveSpaceScope === "both"
                          ? "on"
                          : spacesState.work_safe
                            ? "locked-tab"
                            : ""
                      }
                      aria-pressed={splitScope === "clips" && effectiveSpaceScope === "both"}
                      title={spacesState.work_safe ? "Hidden while Work Safe is on" : `Personal and Work clips (${SPACE_KBD.both})`}
                      onClick={() => {
                        if (spacesState.work_safe) {
                          notify("Personal clips are hidden", "Turn off Work Safe to see them", { tone: "amb" });
                          return;
                        }
                        setSplitScope("clips");
                        setActiveSpace("both");
                      }}
                    >
                      {spacesState.work_safe ? <LockIcon size={11} /> : <SpaceGlyph space="both" size={9} />}
                      <span>Both</span>
                    </button>
                  </>
                ) : (
                  <button
                    type="button"
                    className={splitScope === "clips" ? "on" : ""}
                    aria-pressed={splitScope === "clips"}
                    onClick={() => setSplitScope("clips")}
                  >
                    <span>My Clips</span>
                  </button>
                )}

                  <button
                    type="button"
                    className={splitScope === "team-inbox" ? "on" : ""}
                    aria-pressed={splitScope === "team-inbox"}
                    aria-label={inboxItemCount > 0 ? `Teams, ${inboxItemCount} waiting` : "Teams"}
                    title={`Teams (${TEAMS_VIEW_KBD})`}
                    onClick={() => setSplitScope("team-inbox")}
                  >
                    <TeamDiamondMark size={9} color="var(--sig-cyan)" />
                    <span>Teams</span>
                    {inboxItemCount > 0 && <span className="badge-cnt">{inboxItemCount}</span>}
                  </button>
              </div>
          </div>

          <div className="top-right" onClick={e => e.stopPropagation()}>
            <button
              type="button"
              className="btn pill"
              aria-label="Transfers"
              title="Send files to your devices and see what is arriving"
              onClick={() => {
                setDevicesOpen(false);
                setSettingsTab("transfers");
                setSettingsOpen(true);
              }}
            >
              <SendIcon size={12} />
              <span className="hide-md">Transfers</span>
            </button>

            <button
              ref={devicesButton}
              type="button"
              className={`btn pill ${devicesOpen ? "accent" : ""}`}
              title={`${others.label} (${formatShortcut("Mod+D", OS)})`}
              aria-expanded={devicesOpen}
              onClick={() => {
                setDevicesOpen(v => !v);
              }}
            >
              <span className={`dot ${others.online ? "" : "off"}`} aria-hidden="true" />
              <span>Devices</span>
              <ChevronDownIcon size={11} />
            </button>

            <button
              ref={settingsButtonRef}
              type="button"
              className="btn pill icon-only"
              aria-label="Settings"
              title={`Settings (${formatShortcut("Mod+,", OS)})`}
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
            notify={notifyTeams}
          >
          <TeamInbox
            key={activeCircleId}
            bundles={teamInbox.filter(bundle => bundle.team_circle_id === activeCircleId)}
            spacesEnabled={spacesState.enabled}
            defaultPromoteSpace={activeSpace === "work" ? "work" : "personal"}
            workSafe={spacesState.work_safe}
            privacyVeil={privacyVeil}
            onRefreshInbox={refreshTeams}
            onRefreshHistory={refresh}
            onBackToMyClips={() => setSplitScope("clips")}
            notify={notifyTeams}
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
                      className="chip-clear"
                      onClick={() => setDeviceFilterId(null)}
                      aria-label="Clear device filter"
                    >
                      <CloseIcon size={10} />
                    </button>
                  </span>
                )}
                <input
                  ref={searchRef}
                  type="text"
                  value={history.query}
                  onChange={e => history.filters({ query: e.target.value })}
                  placeholder="Search clips and text in images"
                  aria-label="Search clipboard history"
                />
                {history.query && (
                  <button
                    type="button"
                    className="btn xs icon-only ghost"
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
                role="group"
                aria-label="Filter by content type"
                onClick={e => e.stopPropagation()}
              >
                {primaryChips.map(chip => (
                  <button
                    key={chip.id}
                    type="button"
                    className={`fchip ${contentFilter === chip.id ? "on" : ""}`}
                    aria-pressed={contentFilter === chip.id}
                    onClick={() => applyContentFilter(chip.id)}
                  >
                    {chip.label}
                  </button>
                ))}
                {overflowChips.length > 0 && (
                  <button
                    type="button"
                    className={`fchip ${overflowFilterActive || moreFiltersOpen ? "on" : ""}`}
                    ref={moreFiltersTrigger}
                    aria-expanded={moreFiltersVisible}
                    aria-haspopup="menu"
                    onClick={() => setMoreFiltersOpen(v => !v)}
                    onBlur={closeMoreFiltersOnLeave}
                  >
                    <span>{overflowChips.find(chip => chip.id === contentFilter)?.label ?? "More"}</span>
                    <ChevronDownIcon size={11} />
                  </button>
                )}
                {moreFiltersVisible && (
                  <div
                    ref={moreFiltersMenu}
                    className="dropdown-menu"
                    role="menu"
                    aria-label="More content filters"
                    onBlur={closeMoreFiltersOnLeave}
                  >
                    {overflowChips.map(chip => (
                      <button
                        key={chip.id}
                        type="button"
                        role="menuitemradio"
                        aria-checked={contentFilter === chip.id}
                        tabIndex={-1}
                        className={`dropdown-item ${contentFilter === chip.id ? "on" : ""}`}
                        onClick={() => applyContentFilter(chip.id)}
                      >
                        <span>{chip.label}</span>
                        {contentFilter === chip.id && <CheckIcon size={12} />}
                      </button>
                    ))}
                  </div>
                )}
                <button
                  type="button"
                  className={`fchip ${history.pinned ? "on" : ""}`}
                  aria-pressed={history.pinned}
                  aria-label="Pinned only"
                  title="Show only pinned clips"
                  onClick={() => history.filters({ pinned: !history.pinned })}
                >
                  <PinIcon size={13} active={history.pinned} />
                </button>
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
                      borderRadius: 8,
                      background: "var(--us-accent-subtle)",
                      border: "1px dashed var(--us-accent-border)",
                      color: "var(--us-accent-fg)",
                      fontSize: 12,
                      fontWeight: 600,
                      display: "flex",
                      alignItems: "center",
                      gap: 6,
                    }}
                  >
                    <UploadIcon size={13} /> Drop files to capture into clipboard
                  </div>
                )}

                {!status.capture_enabled && (
                  <div className="list-notice amb" role="status">
                    <span>Capture is paused. New copies aren&apos;t saved.</span>
                    <div style={{ display: "flex", gap: 6, flexShrink: 0 }}>
                      {status.capture_now_available && (
                        <button
                          type="button"
                          className="btn xs"
                          disabled={capturingNow}
                          onClick={() => void captureNow()}
                        >
                          {capturingNow ? "Saving…" : "Save now"}
                        </button>
                      )}
                      <button type="button" className="btn xs" onClick={resumeCapture}>Resume</button>
                    </div>
                  </div>
                )}
                {history.stale && !history.listError && (
                  <div className="list-notice amb" role="status">
                    <span>Couldn&apos;t refresh. This list may be out of date.</span>
                    <button type="button" className="btn xs" onClick={history.retry}>Retry</button>
                  </div>
                )}

                <div ref={masterScrollRef} className="master-scroll">
                  {history.loading ? (
                    <div style={{ padding: "28px 12px", textAlign: "center", color: "var(--ink-3)", fontSize: 12 }}>
                      Loading your clips…
                    </div>
                  ) : history.listError ? (
                    <div className="history-initial-error" role="alert" data-paging-state="initial-error">
                      <AlertTriangleIcon size={16} color="var(--sig-rose)" aria-hidden="true" />
                      <span>Couldn&apos;t load clipboard history</span>
                      <small style={{ color: "var(--ink-3)", wordBreak: "break-word" }}>
                        {history.listError}
                      </small>
                      <button type="button" className="btn xs" onClick={history.retry}>
                        <RefreshIcon size={11} aria-hidden="true" /> Retry
                      </button>
                    </div>
                  ) : history.items.length === 0 && !history.hasMore && !history.loadMoreError ? (
                    <div className="empty-state">
                      {history.query ? <SearchIcon size={22} aria-hidden="true" /> : <ClipboardIcon size={22} aria-hidden="true" />}
                      <span>
                        {history.query
                          ? `No clips match “${history.query}”`
                          : deviceFilterId
                            ? "No clips from this device"
                            : history.pinned
                              ? "No pinned clips here. Pin a clip to keep it at the top."
                            : contentFilter !== "all"
                              ? `No ${([...primaryChips, ...overflowChips].find(chip => chip.id === contentFilter)?.label ?? "matching").toLowerCase()} clips yet`
                              : effectiveSpaceScope !== "both" && spacesState.enabled
                                ? `No clips in ${effectiveSpaceScope === "work" ? "Work" : "Personal"} yet`
                                : "Copy something and it will show up here."}
                      </span>
                      {filtersActive && (
                        <button
                          type="button"
                          className="btn xs"
                          onClick={() => {
                            setDeviceFilterId(null);
                            applyContentFilter("all");
                            history.filters({ query: "", pinned: false });
                          }}
                        >
                          Show all clips
                        </button>
                      )}
                      {!filtersActive && remotePeers.length === 0 && (
                        <button type="button" className="btn sm" onClick={() => setPairModalOpen(true)}>
                          <PlusIcon size={12} /> Pair a device
                        </button>
                      )}
                    </div>
                  ) : (
                    <div
                      ref={virtualRows.listRef}
                      className="virtual-list"
                      role="listbox"
                      aria-label="Clips"
                      aria-multiselectable="true"
                      style={{ height: virtualRows.height }}
                    >
                      {virtualRows.indexes.map(index => {
                        const entry = listContent[index];
                        if (!entry) return null;
                        const top = virtualRows.offsets[index];
                        if ("group" in entry) {
                          return (
                            <div key={listEntries[index].key} className="virtual-entry group-lbl" role="presentation" data-virtual-kind="header" style={{ top }}>
                              <span>{entry.group.label} · {entry.group.countLabel}</span>
                            </div>
                          );
                        }
                        const { item, position } = entry;
                        const mark = receiptMark(computeDeliveryReceipt(item, status.peers, status.clipboard_download_policy));
                        return (
                          <div key={item.id} className="virtual-entry" role="presentation" data-virtual-kind="row" style={{ top }}>
                            <ClipRow
                              item={item}
                              title={clipDisplayTitle(item, otpMasking.isMasked(item.id))}
                              detail={`${item.origin_device_name} · ${timeAgo(lastCopiedMs(item), history.now)}`}
                              active={selectedItem?.id === item.id}
                              checked={selectedIdSet.has(item.id)}
                              selecting={history.multi.length > 0}
                              menuTarget={clipCtxMenu?.primaryId === item.id}
                              work={spacesState.enabled && resolveClipSpace(item) === "work"}
                              showSpace={spacesState.enabled && effectiveSpaceScope === "both"}
                              sensitive={isSensitiveClip(item)}
                              markKind={mark?.kind ?? null}
                              markGlyph={mark?.glyph ?? ""}
                              markLabel={mark?.label ?? ""}
                              position={position}
                              total={history.items.length}
                              handlers={rowHandlers}
                            />
                          </div>
                        );
                      })}
                    </div>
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
              <section className="detail-pane" aria-label="Clip details">
                {!selectedItem ? (
                  <div className="empty-state" style={{ margin: "auto" }}>
                    {history.items.length > 0
                      ? "Select a clip to see it here."
                      : stackShortcut && !filtersActive
                        ? `Press ${stackShortcut} in any app to paste from your recent clips.`
                        : null}
                  </div>
                ) : (
                  <>
                    <div className="detail-scroll">
                    {/* Detail header */}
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
                        <span style={{ fontWeight: 600, flexShrink: 0 }}>{clipTypeLabel(selectedItem)}</span>
                        <span style={{ opacity: 0.3 }}>·</span>
                        <span className="trunc" style={{ fontSize: 12, color: "var(--ink-3)" }}>
                          {[selectedItem.origin_device_name, selectedItem.source_app_name, timeAgo(lastCopiedMs(selectedItem), history.now)].filter(Boolean).join(" · ")}
                        </span>
                      </div>
                    </div>

                    {/* Detail Hero Card */}
                    <div className="detail-hero-card">
                      {editDraft ? (
                        <form
                          data-clip-editor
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
                              updateDraft(selectedItem.id, null);
                              notify("Clip updated");
                              refresh();
                            } catch (err) {
                              notify("Couldn't save your edit", String(err), { tone: "error" });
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
                            aria-label="Clip text"
                            onChange={e => updateDraft(selectedItem.id, { ...editDraft, text: e.target.value })}
                          />
                          {selectedItem.primary_type === "Html" && (
                            <textarea
                              className="inline-edit-textarea mono"
                              rows={4}
                              value={editDraft.html}
                              aria-label="Formatted source (HTML)"
                              onChange={e => updateDraft(selectedItem.id, { ...editDraft, html: e.target.value })}
                            />
                          )}
                          <div style={{ display: "flex", gap: 6 }}>
                            <button type="submit" className="btn sm pri" disabled={editSaving}>
                              <CheckIcon size={12} /> {editSaving ? "Saving…" : "Save changes"}
                            </button>
                            <button type="button" className="btn sm" onClick={() => closeEdit(selectedItem)}>
                              Cancel
                            </button>
                          </div>
                        </form>
                      ) : selectedItem.otp_info ? (
                        <SplitFlapOtpHero
                          item={selectedItem}
                          masked={otpMasking.isMasked(selectedItem.id)}
                          onToggleMask={() => otpMasking.toggle(selectedItem.id)}
                          nativeClipboard={status.native_clipboard}
                          onPasteOtp={() => history.actions.pasteOtp?.(selectedItem)}
                          onCopyOtp={() => history.actions.copyOtp?.(selectedItem)}
                          onBurnOtp={() => history.actions.burnOtp?.(selectedItem)}
                          onRemove={() => history.actions.remove([selectedItem])}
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
                              <strong>Text in image</strong>
                              <span className="ocr-lens-text" tabIndex={0}>
                                {ocrLiveText ?? selectedItem.ocr_text}
                              </span>
                              <div style={{ display: "flex", gap: 5, marginTop: 4 }}>
                                <button
                                  type="button"
                                  className="btn xs em"
                                  onClick={() => copyValue((ocrLiveText ?? selectedItem.ocr_text)!, notify, "Text copied")}
                                >
                                  <CopyIcon size={11} /> Copy text
                                </button>
                                <button type="button" className="btn xs" onClick={() => setOcrLensOpen(false)}>
                                  Close
                                </button>
                              </div>
                            </div>
                          )}
                          {!ocrLensOpen && (ocrLiveText ?? selectedItem.ocr_text) && (
                            <span className="media-tag">
                              Has text
                            </span>
                          )}
                        </InlineImagePreview>
                      ) : kindOf(selectedItem) === "Color" && selectedColorBundle && selectedColorVals ? (
                        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                          <div
                            className="color-swatch-hero alpha-checker"
                            style={{
                              ["--swatch" as string]: selectedColorVals.RGB,
                              color: selectedColorContrast && selectedColorContrast.vsBlack >= selectedColorContrast.vsWhite ? "#05140E" : "#F8FAFC",
                            }}
                          >
                            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                              <span style={{ fontSize: 12, fontWeight: 600, opacity: 0.85, display: "inline-flex", alignItems: "center", gap: 5 }}>
                                <PaletteIcon size={12} /> Color
                              </span>
                            </div>
                            <div className="mono" style={{ fontSize: 22, fontWeight: 600 }}>
                              {selectedColorBundle.hex}
                            </div>
                          </div>
                          {selectedColorContrast && (
                            <span style={{ fontSize: 12, color: "var(--ink-2)" }}>
                              Contrast: white text {selectedColorContrast.whiteGrade}, black text {selectedColorContrast.blackGrade}
                            </span>
                          )}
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
                                onClick={() => copyValue(val, notify, `Copied ${lbl}`)}
                              >
                                {val}
                              </button>
                            ))}
                          </div>
                        </div>
                      ) : kindOf(selectedItem) === "File" ? (
                        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                          <FileImageGallery item={selectedItem} />
                          <div className="pdf-folio">
                            <div
                              style={{
                                width: 44,
                                height: 52,
                                borderRadius: 8,
                                background: "var(--sig-rose-sub)",
                                border: "1px solid var(--sig-rose-bdr)",
                                display: "flex",
                                alignItems: "center",
                                justifyContent: "center",
                                fontSize: 13,
                                fontWeight: 600,
                                color: "var(--sig-rose)",
                                flexShrink: 0,
                              }}
                            >
                              {extensionLetters(fileName(selectedItem)) ?? <FileIcon size={18} />}
                            </div>
                            <div style={{ minWidth: 0, flex: 1 }}>
                              <div style={{ fontSize: 14, fontWeight: 600 }} className="trunc">{fileName(selectedItem)}</div>
                              <div style={{ fontSize: 12, color: "var(--ink-2)", marginTop: 2 }}>
                                {formatSize(selectedItem.total_size_bytes)}
                                {selectedItem.file_entries.length > 1 ? ` · ${selectedItem.file_entries.length} items` : ""}
                              </div>
                              <div
                                style={{
                                  fontSize: 12,
                                  color: selectedItem.blob_cached_locally ? "var(--sig-em)" : "var(--sig-amber)",
                                  marginTop: 3,
                                }}
                              >
                                {selectedItem.blob_cached_locally
                                  ? "Saved on this device"
                                  : `Not downloaded yet. Opening it gets it from ${selectedItem.origin_device_name}.`}
                              </div>
                            </div>
                          </div>
                          <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                            <button
                              type="button"
                              className="btn sm"
                              onClick={() => void openFile(selectedItem)}
                            >
                              <FolderIcon size={12} /> {opensAsProgram(selectedItem) ? "Show in folder" : "Open"}
                            </button>
                            <button
                              type="button"
                              className="btn sm"
                              onClick={() => void downloadFile(selectedItem)}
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
                                <HardDriveIcon size={12} /> Keep offline
                              </button>
                            )}
                          </div>
                          {selectedItem.file_entries.length > 1 && (
                            <details style={{ fontSize: 12, color: "var(--ink-2)" }}>
                              <summary style={{ cursor: "pointer" }}>{selectedItem.file_entries.length} items</summary>
                              <div style={{ display: "flex", flexDirection: "column", gap: 3, marginTop: 6, maxHeight: 110, overflowY: "auto" }}>
                                {selectedItem.file_entries.map((fe, idx) => (
                                  <div key={idx} style={{ display: "flex", justifyContent: "space-between", fontSize: 12 }}>
                                    <span className="trunc">{fe.relative_path}</span>
                                    <span style={{ color: "var(--ink-3)" }}>{fe.is_dir ? "Folder" : formatSize(fe.size_bytes)}</span>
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
                              {selectedJwt ? `Sign-in token (JWT${selectedJwt.alg ? `, ${selectedJwt.alg}` : ""})` : selectedJson ? selectedJson.summary : languageName(selectedItem.code_language)}
                            </span>
                            <div style={{ display: "flex", gap: 5, alignItems: "center" }}>
                              {selectedJson && (
                                <div className="seg">
                                  <button type="button" className={jsonPrettyView ? "on" : ""} onClick={() => setJsonPrettyView(true)}>Pretty</button>
                                  <button type="button" className={!jsonPrettyView ? "on" : ""} onClick={() => setJsonPrettyView(false)}>Minify</button>
                                </div>
                              )}
                              <label style={{ display: "inline-flex", alignItems: "center", gap: 4, fontSize: 12, color: "var(--ink-3)" }}>
                                <input type="checkbox" checked={codeWrap} onChange={e => setCodeWrap(e.target.checked)} />
                                Wrap
                              </label>
                            </div>
                          </div>
                          {jwtDecodedView && selectedJwt ? (
                            <pre className="detail-code-pre mono" tabIndex={0}>
                              {JSON.stringify({ header: selectedJwt.header, claims: selectedJwt.claims }, null, 2)}
                            </pre>
                          ) : selectedJson ? (
                            <div className="detail-code-pre">
                              <CodePreview item={{ ...selectedItem, preview_text: jsonPrettyView ? selectedJson.formatted : selectedJson.minified }} full wrap={codeWrap} />
                            </div>
                          ) : (
                            <div className="detail-code-pre">
                              <CodePreview item={selectedItem} full wrap={codeWrap} />
                            </div>
                          )}
                          {selectedShieldFindings.length > 0 && (
                            <div style={{ fontSize: 12, color: "var(--sig-amber)", display: "flex", alignItems: "center", gap: 5 }}>
                              <ShieldWarningIcon size={12} />
                              May be sensitive: {selectedShieldFindings[0].label}
                            </div>
                          )}
                        </div>
                      ) : kindOf(selectedItem) === "Url" && selectedCleanUrl ? (
                        <div style={{ padding: "11px 12px", borderRadius: 12, background: "var(--surface-well)", border: "1px solid var(--rim-lo)", display: "flex", flexDirection: "column", gap: 6 }}>
                          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                            <span style={{ fontSize: 12, color: selectedCleanUrl.changed ? "var(--sig-em)" : "var(--ink-3)" }}>
                              {selectedCleanUrl.changed
                                ? `Copy leaves out ${selectedCleanUrl.removedParams.length} tracking ${selectedCleanUrl.removedParams.length === 1 ? "tag" : "tags"} (${selectedCleanUrl.removedParams.slice(0, 3).join(", ")})`
                                : "No tracking tags found"}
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
                            <div style={{ fontSize: 14, fontWeight: 600, lineHeight: 1.3 }}>{selectedItem.url_title}</div>
                          )}
                          <div style={{ fontSize: 12, color: "var(--sig-em)", wordBreak: "break-all" }}>
                            {selectedCleanUrl.cleanUrl}
                          </div>
                          {selectedCleanUrl.changed && (
                            <div style={{ fontSize: 12, color: "var(--ink-3)", textDecoration: "line-through", wordBreak: "break-all" }}>
                              {selectedItem.preview_text}
                            </div>
                          )}
                        </div>
                      ) : hasRichFormatting(selectedItem) ? (
                        <div style={{ padding: "11px 12px", borderRadius: 12, background: "var(--surface-well)", border: "1px solid var(--rim-lo)" }}>
                          {richPlainView ? (
                            <PreviewText className="" text={selectedItem.preview_text} />
                          ) : (
                            <div style={{ fontSize: 13, lineHeight: 1.52 }}>
                              <RichPreview htmlContent={selectedItem.html_content} previewText={selectedItem.preview_text} />
                            </div>
                          )}
                        </div>
                      ) : (
                        <PreviewText className="detail-text" text={selectedItem.preview_text} />
                      )}
                    </div>

                    {/* Details */}
                    <div className="meta-table">
                      {spacesState.enabled && (
                        <div className="meta-row">
                          <span className="meta-k">Space</span>
                          <span className="meta-v" style={{ display: "flex", alignItems: "center", gap: 6, justifyContent: "flex-end", flexWrap: "wrap" }}>
                            <span className={`space-pip ${selectedSpaceId}`}>
                              <SpaceGlyph space={selectedSpaceId} size={9} /> {selectedSpaceId === "work" ? "Work" : "Personal"}
                            </span>
                            <button
                              type="button"
                              className="btn xs"
                              disabled={spacesState.work_safe && selectedSpaceId === "work"}
                              title={
                                spacesState.work_safe && selectedSpaceId === "work"
                                  ? "Turn off Work Safe to move clips to Personal"
                                  : undefined
                              }
                              onClick={() => void moveClipsToSpace([selectedItem], selectedSpaceId === "work" ? "personal" : "work")}
                            >
                              <SwapIcon size={11} /> Move to {selectedSpaceId === "work" ? "Personal" : "Work"}
                            </button>
                            <button
                              type="button"
                              className={`btn xs ${selectedSpaceId === "work" ? "em" : "work"}`}
                              disabled={spacesState.work_safe && selectedSpaceId === "work"}
                              title={
                                spacesState.work_safe && selectedSpaceId === "work"
                                  ? "Turn off Work Safe to share clips to Personal"
                                  : `Shows a copy of this clip in ${selectedSpaceId === "work" ? "Personal" : "Work"} for 15 minutes`
                              }
                              onClick={() => void bridgeClipOnce(selectedItem)}
                            >
                              Share once for 15 min
                            </button>
                          </span>
                        </div>
                      )}
                      <div className="meta-row">
                        <span className="meta-k">Copied</span>
                        <span className="meta-v" style={{ fontSize: 12 }}>
                          {new Date(lastCopiedMs(selectedItem)).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}
                        </span>
                      </div>
                      <div className="meta-row">
                        <span className="meta-k">Format</span>
                        <span className="meta-v" style={{ fontSize: 12 }}>
                          {selectedItem.primary_type === "Text"
                            ? `${textStats(selectedItem.preview_text, true)} · ${formatSize(selectedItem.total_size_bytes)}`
                            : `${clipTypeLabel(selectedItem)} · ${formatSize(selectedItem.total_size_bytes)}`}
                        </span>
                      </div>
                      <div className="meta-row">
                        <span className="meta-k">Delivery</span>
                        <span className="meta-v">
                          <button type="button" className="meta-link" onClick={() => setDeliveryItemId(selectedItem.id)}>
                            {selectedReceipt?.summaryText}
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
                              aria-label={`Remove tag ${t}`}
                              onClick={() => void run(() => api.setTags(selectedItem.id, selectedItem.tags.filter(x => x !== t)), undefined, "Couldn't remove the tag")}
                            >
                              <TagIcon size={10} /> {t} <CloseIcon size={10} />
                            </button>
                          ))}
                          <form
                            style={{ display: "inline-flex", gap: 3 }}
                            onSubmit={e => {
                              e.preventDefault();
                              const clean = tagDraft.trim();
                              if (!clean || selectedItem.tags.includes(clean)) return;
                              void run(() => api.setTags(selectedItem.id, [...selectedItem.tags, clean]), undefined, "Couldn't add the tag").then(ok => {
                                if (ok) setTagDraft("");
                              });
                            }}
                          >
                            <input
                              className="focusable-input"
                              style={{ width: 92, height: 24, padding: "0 6px", borderRadius: 8, background: "var(--surface-well)", fontSize: 12 }}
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
                                notify(p.name, out || "Done");
                                refresh();
                              } catch (err) {
                                notify(`${p.name} failed`, String(err), { tone: "error" });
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

                    {/* Send to a device or teammate */}
                    <div className="quick-beam-strip">
                      <span className="caps">Send to</span>
                      <div className="qb-group" role="group" aria-label="Your devices">
                        <span className="caps">Your devices</span>
                        <div className="qb-pills">
                          {remotePeers.slice(0, 3).map(peer => (
                            <button
                              key={peer.device_id}
                              type="button"
                              className="qb-pill"
                              title={peer.connected ? `Send to ${peer.device_name}` : `Queue for ${peer.device_name} (offline)`}
                              onClick={() => void sendToDevice(selectedItem.id, peer)}
                            >
                              <span className={`dot ${peer.connected ? "" : "off"}`} aria-hidden="true" />
                              <span>{peer.device_name}</span>
                              {!peer.connected && <span style={{ color: "var(--ink-3)" }}> (offline)</span>}
                            </button>
                          ))}
                          {remotePeers.length === 0 && (
                            <button
                              type="button"
                              className="qb-pill"
                              onClick={() => {
                                setPairReturnToSettings(false);
                                setPairModalOpen(true);
                              }}
                            >
                              <PlusIcon size={11} /> Pair a device
                            </button>
                          )}
                        </div>
                      </div>
                      <div className="qb-group" role="group" aria-label="Teammates">
                        <span className="caps">Teammates</span>
                        <div className="qb-pills">
                          {activeCircle?.members.filter(m => !m.is_self).slice(0, 2).map(m => (
                            <button
                              key={m.user_id}
                              type="button"
                              className="qb-pill team-qb"
                              title={`Send to ${m.display_name}`}
                              onClick={() => openDispatchWithIds([selectedItem.id], { teamId: activeCircle.team_circle_id, userId: m.user_id })}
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
                    </div>

                    </div>

                    {/* Always visible, whatever the clip's length */}
                    <div className="detail-actions">
                      <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                        <button type="button" className={history.multi.length > 0 ? "btn" : "btn pri"} onClick={() => copyClip(selectedItem)}>
                          <CopyIcon size={12} /> {selectedCleanUrl?.changed ? "Copy clean link" : "Copy"} <span className="mono" style={{ opacity: 0.8 }}>↵</span>
                        </button>
                        {(hasRichFormatting(selectedItem) || selectedItem.is_code_snippet) && (
                          <button
                            type="button"
                            className="btn"
                            onClick={() => history.actions.copy(selectedItem, true, false)}
                          >
                            Plain text <span className="mono" style={{ opacity: 0.8 }}>⇧↵</span>
                          </button>
                        )}
                        {selectedEditable && !editDraft && (
                          <button
                            type="button"
                            className="btn"
                            onClick={() => {
                              history.setActive(selectedItem.id);
                              startEdit(selectedItem);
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
                                setOcrLiveText(text || "No text found in this image.");
                                setOcrLensOpen(true);
                                refresh();
                              } catch (err) {
                                notify("Couldn't read the text", String(err), { tone: "error" });
                              } finally {
                                setOcrBusy(false);
                              }
                            }}
                          >
                            <ScannerIcon size={12} />
                            {ocrBusy ? "Reading…" : ocrLensOpen ? "Hide text" : "Extract text"}
                          </button>
                        )}
                        {selectedJwt && (
                          <button type="button" className="btn sm" onClick={() => setJwtDecodedView(v => !v)}>
                            {jwtDecodedView ? "Show token" : "Decode token"}
                          </button>
                        )}
                        {hasRichFormatting(selectedItem) && (
                          <button type="button" className="btn sm" onClick={() => setRichPlainView(v => !v)}>
                            {richPlainView ? "Show formatting" : "Show plain text"}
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
            </div>

            {/* Selection bar: its own row, only while clips are selected */}
            {history.multi.length > 0 && (
              <div className="selection-dock" role="region" aria-label="Selected clips">
                <span style={{ fontWeight: 600, fontVariantNumeric: "tabular-nums" }}>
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
                    className="btn sm"
                    onClick={() => void history.loadSelectedToStack(history.multi)}
                  >
                    <LayersIcon size={12} /> Add to paste queue <span className="mono hide-md">{LOAD_STACK_KBD}</span>
                  </button>
                )}
                {bulkMoveOptions.map(({ target, clips }) => (
                  <button
                    key={target}
                    type="button"
                    className="btn sm"
                    onClick={() => void moveClipsToSpace(clips, target).then(done => { if (done) history.clearSelection(); })}
                  >
                    <SwapIcon size={12} /> Move to {target === "work" ? "Work" : "Personal"}
                  </button>
                ))}
                <button
                  type="button"
                  className="btn sm"
                  onClick={() => {
                    const chosen = history.items.filter(i => history.multi.includes(i.id));
                    const allPinned = chosen.length > 0 && chosen.every(i => i.is_pinned);
                    void history.setPinnedBatch(chosen, !allPinned);
                  }}
                >
                  <PinIcon size={12} /> {history.items.filter(i => history.multi.includes(i.id)).every(i => i.is_pinned) ? "Unpin" : "Pin"}
                </button>
                <button
                  type="button"
                  className="btn sm rose"
                  onClick={() => {
                    const chosen = history.items.filter(i => history.multi.includes(i.id));
                    history.actions.remove(chosen);
                  }}
                >
                  <TrashIcon size={12} /> Delete
                </button>
                <button
                  type="button"
                  className="btn sm pri"
                  onClick={() => openDispatchWithIds(history.multi)}
                >
                  <TeamDiamondMark size={9} color="currentColor" /> Send to team…{" "}
                  <span className="mono hide-md">{TEAM_KBD}</span>
                </button>
              </div>
            )}
          </>
        )}

        {/* =================================================================
            DEVICES
            ================================================================= */}
        {devicesOpen && (
          <div className="device-popover" role="dialog" aria-label="Your devices" onClick={e => e.stopPropagation()}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
              <strong style={{ fontSize: 15 }}>Your devices</strong>
              <button type="button" className="btn xs icon-only" aria-label="Close devices" onClick={() => setDevicesOpen(false)}>
                <CloseIcon size={12} />
              </button>
            </div>
            <label className="search-box" style={{ flex: "none" }}>
              <SearchIcon size={12} color="var(--ink-3)" />
              <input
                type="text"
                autoFocus
                value={deviceSearch}
                onChange={e => setDeviceSearch(e.target.value)}
                placeholder="Search your devices"
                aria-label="Search your devices"
              />
            </label>
            <div className="seg" role="group" aria-label="Which devices" style={{ alignSelf: "flex-start" }}>
              {(
                [
                  ["all", `All (${sortedPeers.length})`],
                  ["online", `Online (${reachablePeers})`],
                  ["offline", `Offline (${sortedPeers.length - reachablePeers})`],
                ] as const
              ).map(([k, lbl]) => (
                <button
                  key={k}
                  type="button"
                  className={deviceStatusTab === k ? "on" : ""}
                  aria-pressed={deviceStatusTab === k}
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
                    <button
                      type="button"
                      aria-pressed={isFiltered}
                      title={isFiltered ? "Show clips from every device" : `Show only clips from ${peer.device_name}`}
                      style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0, cursor: "pointer", flex: 1, textAlign: "left" }}
                      onClick={() => {
                        setDeviceFilterId(prev => (prev === peer.device_id ? null : peer.device_id));
                        setSplitScope("clips");
                        setDevicesOpen(false);
                      }}
                    >
                      <PlatformIcon
                        platform={peer.platform}
                        size={14}
                        color={lightTheme ? tint.light : tint.dark}
                        style={{ opacity: summary.online ? 1 : 0.5 }}
                        active={isFiltered}
                      />
                      <span className={`dot ${summary.online ? "" : "off"}`} />
                      <div style={{ minWidth: 0 }}>
                        <div style={{ fontSize: 12, fontWeight: 600, display: "flex", alignItems: "center", gap: 5 }}>
                          <span className="trunc">{peer.device_name}</span>
                          {spacesState.enabled && (
                            <span className={`space-pip ${role}`}>
                              {role === "work" ? "Work" : role === "personal" ? "Personal" : "Both"}
                            </span>
                          )}
                        </div>
                        <div className="trunc" style={{ fontSize: 12, color: "var(--ink-3)" }}>
                          {summary.detail}
                        </div>
                      </div>
                    </button>
                    {!peer.is_self && selectedItem && (
                      <button
                        type="button"
                        className="btn xs"
                        onClick={() => void sendToDevice(selectedItem.id, peer)}
                      >
                        {summary.online || selectedItem.primary_type === "Image" || selectedItem.primary_type === "File" ? "Send" : "Send later"}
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
                  setPairReturnToSettings(false);
                  void refreshNearby();
                  setPairModalOpen(true);
                }}
              >
                <PlusIcon size={12} /> Pair a device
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
            {status.capture_enabled ? (
              <>
                <span className={`dot ${others.online ? "" : "off"}`} aria-hidden="true" />
                <span className="trunc" style={{ color: "var(--ink-2)" }}>{others.label}</span>
                {remotePeers.length > 0 && (
                  <span className="hide-md trust-chip" title="Clips are encrypted on this device and only your own devices can read them">
                    <LockIcon size={11} aria-hidden="true" /> End-to-end encrypted
                  </span>
                )}
              </>
            ) : (
              <button type="button" className="btn xs amb" onClick={resumeCapture}>Capture paused · Resume</button>
            )}
            {!whisperDismissed && remotePeers.length === 0 && stackShortcut && (
              <span className="hide-md" style={{ color: "var(--ink-3)", display: "inline-flex", alignItems: "center", gap: 5 }}>
                <span>· Tip: press {stackShortcut} in any app to paste from your recent clips</span>
                <button
                  type="button"
                  className="chip-clear"
                  aria-label="Dismiss tip"
                  onClick={() => {
                    setWhisperDismissed(true);
                    try { window.localStorage.setItem(WHISPER_KEY, "1"); } catch { /* ignore */ }
                  }}
                >
                  <CloseIcon size={10} />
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
            <div style={{ display: "flex", alignItems: "center", gap: 8, color: "var(--ink-3)", flexShrink: 0 }}>
              <button
                type="button"
                className="foot-link"
                title="Open Copied Stack over any app"
                onClick={() => void openOverlay("stack")}
              >
                Copied Stack {stackShortcut && <span className="kbd hide-md">{stackShortcut}</span>}
              </button>
              <button
                type="button"
                className="foot-link"
                title="Open Quick Shelf over any app"
                onClick={() => void openOverlay("shelf")}
              >
                Quick Shelf {shelfShortcut && <span className="kbd hide-md">{shelfShortcut}</span>}
              </button>
            </div>
          )}

          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            {history.recentRemoval && <RemovalChip batch={history.recentRemoval} onUndo={history.undo} />}
            {incomingTransfers && (
              <button
                type="button"
                className="btn xs accent"
                onClick={() => {
                  setSettingsTab("transfers");
                  setSettingsOpen(true);
                }}
              >
                <DownloadIcon size={11} /> {incomingTransfers}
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
                <span>
                  Team · {minimizedBeam}
                </span>
              </button>
            )}
            {spacesState.enabled && (
              <button
                type="button"
                className={`btn sm ${spacesState.work_safe ? "work" : ""}`}
                aria-pressed={spacesState.work_safe}
                title="Hides Personal clips, for example while you share your screen"
                onClick={() => void toggleWorkSafe()}
              >
                <LockIcon size={12} active={spacesState.work_safe} />
                <span>{spacesState.work_safe ? "Work Safe on" : "Work Safe"}</span>
              </button>
            )}
            <PrivacyToggle hidden={false} isMac={IS_MAC} buttonRef={hideButton} onToggle={hideContent} />
          </div>
        </footer>

        {deliveryItem && deliveryReceipt && (
          <DeliveryDialog
            title={clipDisplayTitle(deliveryItem, otpMasking.isMasked(deliveryItem.id))}
            receipt={deliveryReceipt}
            onClose={() => setDeliveryItemId(null)}
          />
        )}

        {/* =================================================================
            INTEGRATED MODALS: DISPATCH STUDIO, TEAM CIRCLE, PAIR, SETTINGS
            ================================================================= */}
        <TeamDispatchStudio
          open={dispatchStudioOpen}
          onClose={() => setDispatchStudioOpen(false)}
          stagedItemIds={dispatchStagedIds}
          initialRecipient={dispatchRecipient}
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
              receipt.team_circle_name,
              deliverySummary(receipt),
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
          notify={notifyTeams}
        />

        <PairDeviceModal
          open={pairModalOpen}
          onClose={() => {
            setPairModalOpen(false);
            if (pairReturnToSettings) {
              setPairReturnToSettings(false);
              setSettingsTab("transfers");
              setSettingsFocusPair(true);
              setSettingsOpen(true);
            }
          }}
          status={status}
          nearby={nearby}
          onRefreshNearby={refreshNearby}
          onOpenTeamJoin={() => {
            setPairReturnToSettings(false);
            setSettingsFocusPair(false);
            setPairModalOpen(false);
            setSettingsOpen(false);
            setTeamCircleModal({ open: true, tab: "join" });
          }}
          run={run}
          notify={notify}
        />

        <SettingsModal
          open={settingsOpen}
          initialTab={settingsTab}
          focusPairButton={settingsFocusPair}
          onPairButtonFocused={() => setSettingsFocusPair(false)}
          returnFocusTo={settingsButtonRef}
          onClose={() => {
            setSettingsFocusPair(false);
            setSettingsOpen(false);
          }}
          status={status}
          appearance={appearance}
          changeAppearance={changeAppearance}
          spacesState={spacesState}
          onSpacesStateChange={applySpacesState}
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
          onRefreshTransfers={transferFeed.refresh}
          plugins={plugins}
          onRefreshPlugins={refreshPlugins}
          updateInfo={updateInfo}
          updateProgress={updateProgress}
          checkingUpdate={checkingUpdate}
          installingUpdate={installingUpdate}
          onCheckUpdates={checkUpdates}
          onInstallUpdate={installUpdate}
          onOpenPairDevice={() => {
            setPairReturnToSettings(true);
            setSettingsTab("transfers");
            setSettingsFocusPair(false);
            void refreshNearby();
            setPairModalOpen(true);
          }}
          run={run}
          notify={notify}
          removeUnpinned={history.clearUnpinned}
        />

        {upgradeGuide}
        {teamRequests}
        {status.nearby_pairing && (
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

        {toastHost}
      </div>
    </div>
  );
}
