import { needsAttachment } from "./clipboard-policy";
import { HiddenOverlay } from "./PrivacyToggle";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
  type MouseEvent as ReactMouseEvent,
} from "react";
import {
  api,
  DEVICE_TINTS,
  getDeviceTintSlot,
  screenItemsLocally,
} from "./api";
import {
  anchorFromElementRect,
  anchorFromPointer,
  buildClipContextMenuSections,
  buildTeamInboxContextMenuSections,
  getSafeContextMenuHeader,
  getSafeTeamContextMenuHeader,
  isContextMenuKeyboardShortcut,
  isEditableContextTarget,
  isMacCtrlContextClick,
  isMacPlatform,
  isMultiSelectModifier,
  resolveContextMenuTarget,
  resolveFocusedClipId,
  type ClipContextActionId,
  type ClipContextMenuAnchor,
  type ContextMenuEntry,
  type TeamContextActionId,
} from "./clip-context-menu";
import { ClipContextMenu } from "./ClipContextMenu";
import { clipDisplayTitle, clipTypeLabel } from "./ClipRow";
import { describeError } from "./errors";
import { openClipFile } from "./file-actions";
import { resolveClipSpace } from "./history";
import { useOtpMasking } from "./otp-mask";
import { useOverlayMessage } from "./OverlayMessage";
import { useModifierHeld } from "./useModifierHeld";
import { describeOtherDevices } from "./presence";
import { computeDeliveryReceipt, receiptMark } from "./receipts";
import { detectOs, formatShortcut, isComposing, isFocusedControl, isHeldAction, isPrimaryModifier } from "./shortcuts";
import { stripTrackingParams } from "./smart-actions";
import { moveClips } from "./space-moves";
import type { OverlayDeleteOptions } from "./QuickOverlayHost";
import { teamTextIsCut } from "./team-inbox";
import { resolveTeamCopyPayload } from "./TeamInbox";
import {
  ArrowUpRightIcon,
  CheckIcon,
  ChevronDownIcon,
  CloseIcon,
  EyeIcon,
  FilterIcon,
  LayersIcon,
  LockIcon,
  PinIcon,
  PlatformIcon,
  SearchIcon,
  ShieldWarningIcon,
  SpaceGlyph,
  TeamDiamondMark,
  TrashIcon,
} from "./icons";
import {
  DeviceOverflowPicker,
  QuickLookMagnifier,
  resolveDeviceTintColor,
} from "./ShelfPopover";
import { computeOtpCountdown } from "./smart";
import type {
  DeviceHitCountDto,
  DeviceTabDto,
  PasteItemDto,
  PasteStackStateDto,
  PeerDto,
  ShelfTabStateDto,
  SpaceId,
  SpaceScope,
  TeamInboxBundleDto,
  TeamInboxItemDto,
} from "./types";

type ShelfTypeFilter = "all" | "otp" | "image" | "link" | "code" | "file" | "color" | "text";

const TYPE_FILTER_OPTIONS: readonly { id: ShelfTypeFilter; label: string }[] = [
  { id: "all", label: "All" },
  { id: "otp", label: "Codes" },
  { id: "text", label: "Text" },
  { id: "link", label: "Links" },
  { id: "image", label: "Images" },
  { id: "file", label: "Files" },
  { id: "code", label: "Code" },
  { id: "color", label: "Colors" },
];


function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
}

function formatTimeAgoShort(ms: number, nowMs: number): string {
  const sec = Math.max(0, Math.floor((nowMs - ms) / 1000));
  if (sec < 60) return "now";
  if (sec < 3600) return `${Math.floor(sec / 60)}m`;
  if (sec < 86400) return `${Math.floor(sec / 3600)}h`;
  return `${Math.floor(sec / 86400)}d`;
}

function clipMatchesType(item: PasteItemDto, filter: ShelfTypeFilter): boolean {
  if (filter === "all") return true;
  if (filter === "otp") return Boolean(item.otp_info);
  if (filter === "image") return item.primary_type === "Image";
  if (filter === "link") return item.primary_type === "Url";
  if (filter === "code") return item.is_code_snippet;
  if (filter === "file") return item.primary_type === "File";
  if (filter === "color") return item.primary_type === "Color";
  if (filter === "text") {
    return (
      !item.otp_info &&
      !item.is_code_snippet &&
      (item.primary_type === "Text" || item.primary_type === "Html" || item.primary_type === "Rtf")
    );
  }
  return true;
}

function clipMatchesQuery(item: PasteItemDto, rawQuery: string): boolean {
  const q = rawQuery.trim().toLowerCase();
  if (!q) return true;
  if (q.startsWith("@")) {
    return item.origin_device_name.toLowerCase().includes(q.slice(1));
  }
  const hay = [
    item.preview_text,
    item.file_name,
    item.url_title,
    item.ocr_text,
    item.origin_device_name,
    item.source_app_name,
    item.code_language,
    item.color_info?.hex,
    item.otp_info?.service_name,
    item.otp_info?.code,
    ...item.tags,
  ]
    .filter(Boolean)
    .join(" ")
    .toLowerCase();
  // The same rule as history search: every word, in any order.
  return q.split(/\s+/).every(word => hay.includes(word));
}

function contentDotColor(item: PasteItemDto): string {
  if (item.otp_info) return "var(--sig-amber)";
  if (item.primary_type === "Color" && item.color_info) return item.color_info.hex;
  if (item.primary_type === "Image") return "var(--sig-iris)";
  if (item.is_code_snippet) return "var(--sig-violet)";
  if (item.primary_type === "Url") return "var(--sig-em)";
  if (item.primary_type === "File") return "var(--sig-rose)";
  return "var(--ink-2)";
}

/** Longest text a card shows. A clip can be megabytes long and only four lines fit. */
const CARD_TEXT_CHARS = 600;

function trackerNote(item: PasteItemDto): string | null {
  const count = stripTrackingParams(item.preview_text).removedParams.length;
  return count ? `Contains ${count} tracker${count === 1 ? "" : "s"}` : null;
}

function clipSizeLabel(item: PasteItemDto): string {
  if (item.otp_info || item.primary_type === "Color" || item.primary_type === "Url") return "";
  return item.total_size_bytes > 0 ? formatBytes(item.total_size_bytes) : "";
}

/** How long after opening the choice still follows the newest clip while the list loads. */
const OPENING_MS = 700;

/** How many device tabs fit in the first row without scrolling. */
function computeDeviceTabCap(viewportW: number, showTeamTab: boolean, eligibleCount: number): number {
  if (viewportW >= 1360) return showTeamTab ? 5 : 6;
  if (viewportW >= 1200) return showTeamTab ? 4 : 5;
  if (viewportW >= 1024) return eligibleCount <= 4 ? 4 : 3;
  return eligibleCount <= 3 ? 3 : 2;
}

interface ContextMenuState {
  device: DeviceTabDto;
  x: number;
  y: number;
  renaming: boolean;
  renameDraft: string;
}

interface QuickShelfClipContextMenuState {
  mode: "single" | "multi";
  itemIds: string[];
  anchorItemId: string;
  preserveSelection: boolean;
  anchor: ClipContextMenuAnchor;
  trigger: "pointer" | "keyboard";
  restoreFocusEl: HTMLElement | null;
}

interface QuickShelfTeamContextMenuState {
  teamItemId: string;
  anchor: ClipContextMenuAnchor;
  trigger: "pointer" | "keyboard";
  restoreFocusEl: HTMLElement | null;
}

export interface QuickShelfProps {
  items: PasteItemDto[];
  activeOtps: PasteItemDto[];
  tabState: ShelfTabStateDto | null;
  teamBundles: TeamInboxBundleDto[];
  peers: PeerDto[];
  pasteStack?: PasteStackStateDto;
  onPasteStackChange?: (next: PasteStackStateDto) => void;
  query: string;
  onQueryChange: (q: string) => void;
  activeDeviceId: string | null;
  onActiveDeviceChange: (deviceId: string | null) => void;
  spaceScope: SpaceScope;
  onSpaceScopeChange: (space: SpaceScope) => void;
  workSafe: boolean;
  privacyVeil: boolean;
  targetAppName?: string | null;
  targetIsElevated?: boolean;
  canAutoPaste?: boolean;
  bareDigitsFastPaste?: boolean;
  sessionNonce?: number;
  isDeleteConfirmOpen?: boolean;
  onPasteItem: (item: PasteItemDto, opts: { plainTextOnly: boolean; autoPaste: boolean }) => void;
  onPinItem: (itemId: string, pinned: boolean) => void;
  onPinItems?: (itemIds: string[], pinned: boolean) => void;
  onDeleteItem: (itemId: string) => void;
  onDeleteItems?: (items: PasteItemDto[], options?: OverlayDeleteOptions) => void;
  onSwitchToStack: () => void;
  onEscalateMain: (itemId?: string) => void;
  onDismiss: () => void;
  onRefresh?: () => void;
}

/**
 * Which way an arrow key moves the choice. In search, Up and Down always move it. Left and Right
 * move it only when the caret is at the end, so the text can still be edited.
 */
export function arrowStep(
  event: Pick<KeyboardEvent, "key" | "altKey" | "ctrlKey" | "metaKey" | "shiftKey">,
  search: Pick<HTMLInputElement, "value" | "selectionStart" | "selectionEnd"> | null,
  movedPastFirst: boolean,
): -1 | 0 | 1 {
  if (event.altKey || event.ctrlKey || event.metaKey) return 0;
  if (event.key === "ArrowDown") return 1;
  if (event.key === "ArrowUp") return -1;
  if (event.key !== "ArrowRight" && event.key !== "ArrowLeft") return 0;
  if (search) {
    const atEnd = search.selectionStart === search.value.length && search.selectionEnd === search.value.length;
    if (event.shiftKey || !atEnd || (event.key === "ArrowLeft" && search.value && !movedPastFirst)) return 0;
  }
  return event.key === "ArrowRight" ? 1 : -1;
}

/** Brings the chosen card into view. Focus stays in search while the person is typing there. */
function showCard(card: HTMLElement | undefined, keepFocus: boolean) {
  if (keepFocus) card?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  else card?.focus({ preventScroll: false });
}

export function QuickShelf(props: QuickShelfProps) {
  if (props.privacyVeil) return <HiddenOverlay onDismiss={props.onDismiss} />;
  return <VisibleQuickShelf {...props} />;
}

function VisibleQuickShelf({
  items,
  activeOtps,
  tabState,
  teamBundles,
  peers,
  pasteStack,
  onPasteStackChange,
  query,
  onQueryChange,
  activeDeviceId,
  onActiveDeviceChange,
  spaceScope,
  onSpaceScopeChange,
  workSafe,
  privacyVeil,
  targetAppName = null,
  targetIsElevated = false,
  canAutoPaste = true,
  bareDigitsFastPaste = false,
  sessionNonce = 0,
  isDeleteConfirmOpen = false,
  onPasteItem,
  onPinItem,
  onPinItems,
  onDeleteItem,
  onDeleteItems,
  onSwitchToStack,
  onEscalateMain,
  onDismiss,
  onRefresh,
}: QuickShelfProps) {
  const isMac = useMemo(() => isMacPlatform(), []);
  const os = detectOs();
  const otpMasking = useOtpMasking();
  const modifierHeld = useModifierHeld();

  // Active tab: "all" | "pinned" | "team" | <device_id>
  const [utilityTab, setUtilityTab] = useState<"pinned" | "team" | null>(null);
  const activeTab = utilityTab ?? activeDeviceId ?? "all";

  const [typeFilter, setTypeFilter] = useState<ShelfTypeFilter>("all");
  const [typeMenuOpen, setTypeMenuOpen] = useState(false);
  const [overflowOpen, setOverflowOpen] = useState(false);
  const [overflowSearch, setOverflowSearch] = useState("");
  const [ephemeralDevId, setEphemeralDevId] = useState<string | null>(null);
  const [focusedId, setFocusedId] = useState<string | null>(null);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [quickLookId, setQuickLookId] = useState<string | null>(null);
  const [isDraggingOut, setIsDraggingOut] = useState(false);
  const [dragTargetDevId, setDragTargetDevId] = useState<string | null>(null);
  const [ctxMenu, setCtxMenu] = useState<ContextMenuState | null>(null);
  const [clipCtxMenu, setClipCtxMenu] = useState<QuickShelfClipContextMenuState | null>(null);
  const [teamCtxMenu, setTeamCtxMenu] = useState<QuickShelfTeamContextMenuState | null>(null);
  const [revealedTeamIds, setRevealedTeamIds] = useState<Record<string, boolean>>({});
  const [remoteHits, setRemoteHits] = useState<DeviceHitCountDto[]>([]);
  const [viewportW, setViewportW] = useState<number>(() =>
    typeof window !== "undefined" ? window.innerWidth : 1280,
  );
  const [nowMs, setNowMs] = useState(() => Date.now());

  const searchInputRef = useRef<HTMLInputElement>(null);
  const drawerRef = useRef<HTMLElement>(null);
  const cardRefs = useRef<Map<string, HTMLElement>>(new Map());
  const teamCardRefs = useRef<Map<string, HTMLElement>>(new Map());
  const privacyVeilRef = useRef(privacyVeil);
  privacyVeilRef.current = privacyVeil;
  // Open-session order freeze (CD-10 / §4.2): prevents tabs shuffling under cursor/hotkeys while open
  const frozenOrderRef = useRef<{ key: string; ids: string[] }>({ key: "", ids: [] });

  const { showToast, failed, clearMessage, messageNode: footerMessage } = useOverlayMessage(privacyVeil);

  useEffect(() => {
    const onResize = () => setViewportW(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  useEffect(() => {
    const hasOtp = activeOtps.length > 0 || items.some((i) => Boolean(i.otp_info));
    if (!hasOtp) return;
    const t = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, [activeOtps.length, items]);

  const spacesEnabled = Boolean(tabState?.spaces_enabled);
  const effectiveSpace: SpaceScope = workSafe ? "work" : spaceScope;

  const showTeamTab =
    (tabState?.active_team_circles_count ?? 0) > 0 ||
    (tabState?.unread_team_inbox_count ?? 0) > 0 ||
    teamBundles.length > 0;

  const unreadTeamCount = useMemo(() => {
    if (tabState && tabState.unread_team_inbox_count > 0) return tabState.unread_team_inbox_count;
    return teamBundles.reduce((sum, b) => sum + b.items.length, 0);
  }, [tabState, teamBundles]);

  // Build eligible device list from tabState (fallback to peers if tabState not loaded yet)
  const eligibleDevices: DeviceTabDto[] = useMemo(() => {
    const base: DeviceTabDto[] =
      tabState?.devices && tabState.devices.length > 0
        ? tabState.devices
        : peers.map((p, idx) => ({
            device_id: p.device_id,
            display_name: p.device_name,
            raw_device_name: p.device_name,
            local_alias: null,
            platform: p.platform,
            is_self: p.is_self,
            online: p.is_self || p.connected,
            is_revoked: false,
            is_pinned_tab: false,
            pin_order: null,
            color_slot: getDeviceTintSlot(p.device_id, undefined, p.color_slot ?? idx % 8),
            space_role: p.space_role ?? "dual",
            total_clips: items.filter((it) => it.origin_device_id === p.device_id).length,
            clips_24h: 0,
            has_active_otp: false,
            last_clip_ms: null,
            last_seen_ms: p.last_seen_ms,
            latency_ms: p.latency_ms ?? null,
            score: p.is_self ? 10 : p.connected ? 1 : 0.2,
          }));

    const spaceScoped =
      spacesEnabled && effectiveSpace !== "both"
        ? base.filter((d) => d.space_role === "dual" || d.space_role === effectiveSpace)
        : base;

    // Open-session order freeze keyed by sessionNonce + space + pinned signature
    const pinSig = spaceScoped
      .filter((d) => d.is_pinned_tab)
      .map((d) => `${d.device_id}:${d.pin_order ?? 0}`)
      .join(",");
    const freezeKey = `${sessionNonce}|${effectiveSpace}|${pinSig}`;
    if (frozenOrderRef.current.key !== freezeKey) {
      frozenOrderRef.current = {
        key: freezeKey,
        ids: spaceScoped.map((d) => d.device_id),
      };
    }

    const rank = new Map(frozenOrderRef.current.ids.map((id, i) => [id, i]));
    return [...spaceScoped].sort((a, b) => {
      const ra = rank.get(a.device_id);
      const rb = rank.get(b.device_id);
      if (ra !== undefined && rb !== undefined) return ra - rb;
      if (ra !== undefined) return -1;
      if (rb !== undefined) return 1;
      return b.score - a.score;
    });
  }, [tabState, peers, items, spacesEnabled, effectiveSpace, sessionNonce]);

  const deviceById = useMemo(() => {
    const map = new Map<string, DeviceTabDto>();
    for (const d of eligibleDevices) map.set(d.device_id, d);
    for (const d of tabState?.zero_clip_devices ?? []) map.set(d.device_id, d);
    for (const d of tabState?.archived_devices ?? []) map.set(d.device_id, d);
    return map;
  }, [eligibleDevices, tabState]);

  // Bounded Zone B plan with CD-10 Slot-K dashed replacement (never adds K+1!)
  const tabPlan = useMemo(() => {
    const capK = computeDeviceTabCap(viewportW, showTeamTab, eligibleDevices.length);
    let visible = eligibleDevices.slice(0, capK);
    let overflow = eligibleDevices.slice(capK);
    let activeEphemeral: string | null = null;

    if (ephemeralDevId) {
      const picked =
        overflow.find((d) => d.device_id === ephemeralDevId) ||
        tabState?.zero_clip_devices.find((d) => d.device_id === ephemeralDevId) ||
        tabState?.archived_devices.find((d) => d.device_id === ephemeralDevId);
      if (picked && visible.length > 0) {
        const replaced = visible[visible.length - 1];
        visible = [...visible.slice(0, -1), picked];
        overflow = [replaced, ...overflow.filter((d) => d.device_id !== picked.device_id)];
        activeEphemeral = picked.device_id;
      }
    }
    return { visible, overflow, activeEphemeral, capK };
  }, [viewportW, showTeamTab, eligibleDevices, ephemeralDevId, tabState]);

  const isDeviceTab = activeTab !== "all" && activeTab !== "pinned" && activeTab !== "team";
  const activeDeviceObj = isDeviceTab ? deviceById.get(activeTab) ?? null : null;

  // Merge active unexpired OTPs into personal clip list (strictly enforce Work Safe isolation)
  const mergedPersonalItems = useMemo(() => {
    const map = new Map<string, PasteItemDto>();
    for (const otp of activeOtps) {
      if (!otp.expires_at_ms || otp.expires_at_ms > nowMs) {
        if (spacesEnabled && workSafe && resolveClipSpace(otp) !== "work") continue;
        map.set(otp.id, otp);
      }
    }
    for (const it of items) {
      if (spacesEnabled && workSafe && resolveClipSpace(it) !== "work") continue;
      if (!map.has(it.id)) map.set(it.id, it);
    }
    return Array.from(map.values());
  }, [activeOtps, items, nowMs, spacesEnabled, workSafe]);

  const itemById = useMemo(
    () => new Map(mergedPersonalItems.map((it) => [it.id, it])),
    [mergedPersonalItems],
  );

  // Drop non-work selections immediately whenever Work Safe engages
  useEffect(() => {
    if (spacesEnabled && workSafe) {
      setSelectedIds((prev) => {
        const next = prev.filter((id) => itemById.has(id));
        return next.length === prev.length ? prev : next;
      });
    }
  }, [spacesEnabled, workSafe, itemById]);

  // Team Inbox flattened items when Team tab is active
  const visibleTeamItems: Array<{ item: TeamInboxItemDto; bundle: TeamInboxBundleDto }> = useMemo(() => {
    if (activeTab !== "team") return [];
    const q = query.trim().toLowerCase();
    const out: Array<{ item: TeamInboxItemDto; bundle: TeamInboxBundleDto }> = [];
    for (const bundle of teamBundles) {
      for (const item of bundle.items) {
        if (item.is_dismissed) continue;
        if (q) {
          const concealed = item.marked_sensitive && !revealedTeamIds[item.team_item_id];
          const hay = [!concealed && item.preview_text, !concealed && item.file_name, bundle.sender_display_name, bundle.team_circle_name]
            .filter(Boolean)
            .join(" ")
            .toLowerCase();
          if (!hay.includes(q)) continue;
        }
        out.push({ item, bundle });
      }
    }
    return out;
  }, [activeTab, teamBundles, query, revealedTeamIds]);

  // Cards for All / Device Tab / Pinned (CD-14: active unexpired 2FA auto-pins to Slot 1!)
  const visiblePersonalCards = useMemo(() => {
    if (activeTab === "team") return [];
    let list = mergedPersonalItems;
    if (spacesEnabled && effectiveSpace !== "both") {
      list = list.filter((it) => resolveClipSpace(it) === effectiveSpace);
    }
    if (activeTab === "pinned") {
      list = list.filter((it) => it.is_pinned);
    } else if (isDeviceTab) {
      list = list.filter((it) => it.origin_device_id === activeTab);
    }
    list = list.filter((it) => clipMatchesType(it, typeFilter) && clipMatchesQuery(it, query));
    const sorted = [...list].sort((a, b) => b.updated_ms - a.updated_ms);

    // CD-14: Active unexpired 2FA OTP auto-pins to Slot 1 in All & origin Device Tab
    if (activeTab === "all" || isDeviceTab) {
      const otpIdx = sorted.findIndex(
        (it) => Boolean(it.otp_info) && (!it.expires_at_ms || it.expires_at_ms > nowMs),
      );
      if (otpIdx > 0) {
        const [otp] = sorted.splice(otpIdx, 1);
        sorted.unshift(otp);
      }
    }
    return sorted;
  }, [activeTab, mergedPersonalItems, spacesEnabled, effectiveSpace, isDeviceTab, typeFilter, query, nowMs]);

  // Cross-Device Search Hit Counts (<2ms FTS5 escape rail when typing inside a Device Tab)
  useEffect(() => {
    if (!isDeviceTab || !query.trim()) {
      setRemoteHits([]);
      return;
    }
    let cancelled = false;
    void api
      .searchDeviceHitCounts(query, spacesEnabled ? effectiveSpace : null)
      .then((hits) => {
        if (!cancelled) {
          setRemoteHits(hits.filter((h) => h.device_id !== activeTab && h.hit_count > 0));
        }
      })
      .catch(() => {
        if (!cancelled) {
          // Local fallback hit count across mergedPersonalItems
          const counts = new Map<string, DeviceHitCountDto>();
          for (const it of mergedPersonalItems) {
            if (it.origin_device_id === activeTab) continue;
            if (!clipMatchesType(it, typeFilter) || !clipMatchesQuery(it, query)) continue;
            const prev = counts.get(it.origin_device_id);
            if (prev) prev.hit_count += 1;
            else
              counts.set(it.origin_device_id, {
                device_id: it.origin_device_id,
                device_name: it.origin_device_name,
                hit_count: 1,
              });
          }
          setRemoteHits(Array.from(counts.values()).sort((a, b) => b.hit_count - a.hit_count));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [isDeviceTab, activeTab, query, spacesEnabled, effectiveSpace, mergedPersonalItems, typeFilter]);

  const totalRemoteHitCount = useMemo(
    () => remoteHits.reduce((acc, h) => acc + h.hit_count, 0),
    [remoteHits],
  );

  // A new search, tab or opening starts at the first card.
  const openedAtRef = useRef(0);
  useEffect(() => { openedAtRef.current = Date.now(); }, [sessionNonce]);
  useEffect(() => { setFocusedId(null); }, [query, activeTab, typeFilter, sessionNonce]);

  // Otherwise the choice stays where the person put it
  useEffect(() => {
    if (activeTab !== "team" && visiblePersonalCards[0] && Date.now() - openedAtRef.current < OPENING_MS) {
      setFocusedId(visiblePersonalCards[0].id);
    } else if (activeTab === "team") {
      if (!visibleTeamItems.some((x) => x.item.team_item_id === focusedId)) {
        setFocusedId(visibleTeamItems[0]?.item.team_item_id ?? null);
      }
    } else if (!visiblePersonalCards.some((c) => c.id === focusedId)) {
      setFocusedId(visiblePersonalCards[0]?.id ?? null);
    }
  }, [activeTab, visiblePersonalCards, visibleTeamItems, focusedId === null]);

  // Cross-tab multi-select stats & live Shield exclusion check (CD-06 / CD-19)
  const selectionMeta = useMemo(() => {
    const selectedItems = selectedIds
      .map((id) => itemById.get(id))
      .filter((x): x is PasteItemDto => Boolean(x));
    const devIds = new Set(selectedItems.map((it) => it.origin_device_id));
    const findings = screenItemsLocally(selectedItems, { spacesEnabled });
    const secretCount = Object.values(findings).filter((list) =>
      list.some((f) => f.severity === "block"),
    ).length;
    return {
      items: selectedItems,
      deviceCount: devIds.size,
      secretCount,
    };
  }, [selectedIds, itemById, spacesEnabled]);

  // Tab switch helper
  const selectTab = useCallback(
    (next: "all" | "pinned" | "team" | string) => {
      setOverflowOpen(false);
      setTypeMenuOpen(false);
      setCtxMenu(null);
      setClipCtxMenu(null);
      setTeamCtxMenu(null);
      if (next === "pinned" || next === "team") {
        setUtilityTab(next);
        setEphemeralDevId(null);
      } else if (next === "all") {
        setUtilityTab(null);
        setEphemeralDevId(null);
        onActiveDeviceChange(null);
      } else {
        setUtilityTab(null);
        if (next !== ephemeralDevId) setEphemeralDevId(null);
        onActiveDeviceChange(next);
      }
    },
    [ephemeralDevId, onActiveDeviceChange],
  );

  const toggleSelectId = useCallback((id: string) => {
    setSelectedIds((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  }, []);

  const cycleSpace = useCallback(() => {
    if (!spacesEnabled) return;
    if (workSafe) {
      showToast("Work Safe is on, so Personal clips are hidden");
      return;
    }
    const order: SpaceScope[] = ["work", "personal", "both"];
    const next = order[(order.indexOf(effectiveSpace) + 1) % order.length];
    onSpaceScopeChange(next);
    selectTab("all");
  }, [spacesEnabled, workSafe, effectiveSpace, onSpaceScopeChange, selectTab, showToast]);

  const effectiveCanAutoPaste = canAutoPaste && !targetIsElevated;

  // Target pool preserves cross-tab multiselection when right-clicking a selected card
  const targetPool = useMemo(() => {
    const seen = new Set(visiblePersonalCards.map((c) => c.id));
    const crossTabSelected = selectionMeta.items.filter((it) => !seen.has(it.id));
    return crossTabSelected.length > 0
      ? [...visiblePersonalCards, ...crossTabSelected]
      : visiblePersonalCards;
  }, [visiblePersonalCards, selectionMeta.items]);

  const applyBatchPin = useCallback(
    (ids: string[], pinned: boolean) => {
      if (ids.length === 0) return;
      if (onPinItems) {
        onPinItems(ids, pinned);
      } else {
        for (const id of ids) {
          onPinItem(id, pinned);
        }
      }
      showToast(pinned ? `Pinned ${ids.length} clips` : `Unpinned ${ids.length} clips`);
    },
    [onPinItems, onPinItem, showToast],
  );

  const handleRequestDelete = useCallback(
    (targets: PasteItemDto[], options?: OverlayDeleteOptions) => {
      if (targets.length === 0) return;
      if (onDeleteItems) {
        onDeleteItems(targets, options);
        return;
      }
      for (const item of targets) {
        onDeleteItem(item.id);
      }
      options?.onConfirmed?.();
    },
    [onDeleteItems, onDeleteItem],
  );

  const toggleEnqueue = useCallback(
    (item: PasteItemDto) => {
      const exists = Boolean(pasteStack?.items.some((q) => q.item_id === item.id));
      if (exists) {
        void api.dequeuePasteStack(item.id).then(
          (next) => {
            onPasteStackChange?.(next);
            showToast("Removed from paste queue");
          },
          failed("Couldn't update the paste queue"),
        );
      } else {
        void api
          .enqueuePasteStack(item.id, {
            preview_text: item.file_name || item.preview_text,
            primary_type: item.primary_type,
            origin_device_name: item.origin_device_name,
            is_otp: Boolean(item.otp_info),
            expires_at_ms: item.expires_at_ms ?? null,
          })
          .then(
            (next) => {
              onPasteStackChange?.(next);
              showToast("Added to paste queue");
            },
            failed("Couldn't update the paste queue"),
          );
      }
    },
    [pasteStack?.items, onPasteStackChange, showToast],
  );

  const isUncachedOffline = useCallback(
    (item: PasteItemDto): boolean => {
      const originDev = deviceById.get(item.origin_device_id);
      return (
        needsAttachment(item) &&
        Boolean(originDev && !originDev.online)
      );
    },
    [deviceById],
  );

  const handleLoadSelectionToStack = useCallback(() => {
    if (selectedIds.length < 2) return;
    void api
      .loadPasteStack(selectedIds, "fifo", selectionMeta.items)
      .then((next) => {
        onPasteStackChange?.(next);
        setSelectedIds([]);
        onDismiss();
      }, failed("Couldn't load the paste queue"));
  }, [selectedIds, selectionMeta.items, onPasteStackChange, onDismiss, failed]);

  const handleShareToTeam = useCallback(() => {
    if (selectedIds.length === 0) return;
    void api.openTeamDispatchWithItems(selectedIds).then(() => {
      setSelectedIds([]);
      onDismiss();
    }, failed("Couldn't open the team sender"));
  }, [selectedIds, onDismiss, failed]);

  const handleBatchPin = useCallback(() => {
    if (selectedIds.length === 0) return;
    const allPinned = selectionMeta.items.every((it) => it.is_pinned);
    applyBatchPin(selectedIds, !allPinned);
  }, [selectedIds, selectionMeta.items, applyBatchPin]);

  const handleBatchDelete = useCallback(() => {
    if (selectionMeta.items.length === 0) return;
    handleRequestDelete(selectionMeta.items, {
      onConfirmed: () => setSelectedIds([]),
    });
  }, [selectionMeta.items, handleRequestDelete]);

  // Live derived state for personal/multi clip context menu
  const resolvedClipMenu = useMemo(() => {
    if (!clipCtxMenu || privacyVeil || activeTab === "team") return null;
    const liveItems = clipCtxMenu.itemIds
      .map((id) => itemById.get(id))
      .filter((it): it is PasteItemDto => Boolean(it));
    if (liveItems.length === 0) return null;
    if (clipCtxMenu.mode === "multi" && liveItems.length < 2) return null;
    const anchorVisible = visiblePersonalCards.some((c) => c.id === clipCtxMenu.anchorItemId);
    if (clipCtxMenu.mode === "single" && !anchorVisible) return null;

    const primaryItem = itemById.get(clipCtxMenu.anchorItemId) ?? liveItems[0] ?? null;
    if (!primaryItem) return null;

    const header = getSafeContextMenuHeader(liveItems);
    const inPasteStack = Boolean(pasteStack?.items.some((q) => q.item_id === primaryItem.id));
    const sections = buildClipContextMenuSections({
      mode: clipCtxMenu.mode,
      items: liveItems,
      primaryItem,
      surface: "quick-shelf",
      capabilities: {
        nativeClipboard: effectiveCanAutoPaste,
        canAutoPaste: effectiveCanAutoPaste,
        canToggleOtpMask: true,
        otpMasked: otpMasking.isMasked(primaryItem.id),
        canImageViewer: false,
        canOcr: false,
        canKeepOffline: true,
        canOpenFile: true,
        canDownloadFile: true,
        canToggleJwtDecode: false,
        canTogglePlainDiff: false,
        canEdit: false,
        canPasteStack: true,
        inPasteStack,
        canSequentialPaste: true,
        spacesEnabled,
        workSafe,
        canQuickLook: true,
        canOpenInMain: true,
        canDeliveryProof: false,
        canSelectToggle: true,
        isSelected: selectedIds.includes(primaryItem.id),
        canTeamDispatch: true,
        canClearSelection: true,
        canOpenActionUrl: true,
        isMac,
      },
    });
    if (sections.length === 0) return null;

    return {
      mode: clipCtxMenu.mode,
      items: liveItems,
      primaryItem,
      anchorItemId: clipCtxMenu.anchorItemId,
      preserveSelection: clipCtxMenu.preserveSelection,
      anchor: clipCtxMenu.anchor,
      trigger: clipCtxMenu.trigger,
      restoreFocusEl: clipCtxMenu.restoreFocusEl,
      header,
      sections,
    };
  }, [
    clipCtxMenu,
    privacyVeil,
    activeTab,
    itemById,
    visiblePersonalCards,
    pasteStack?.items,
    effectiveCanAutoPaste,
    spacesEnabled,
    workSafe,
    selectedIds,
    isMac,
    otpMasking,
  ]);

  // Live derived state for isolated Team Inbox clip context menu
  const resolvedTeamMenu = useMemo(() => {
    if (!teamCtxMenu || privacyVeil || activeTab !== "team") return null;
    const found = visibleTeamItems.find((entry) => entry.item.team_item_id === teamCtxMenu.teamItemId);
    if (!found) return null;
    const revealed = Boolean(revealedTeamIds[found.item.team_item_id]);
    const header = getSafeTeamContextMenuHeader(found.item, revealed);
    const sections = buildTeamInboxContextMenuSections(found.item, { revealed });
    return {
      item: found.item,
      revealed,
      anchor: teamCtxMenu.anchor,
      trigger: teamCtxMenu.trigger,
      restoreFocusEl: teamCtxMenu.restoreFocusEl,
      header,
      sections,
    };
  }, [teamCtxMenu, privacyVeil, activeTab, visibleTeamItems, revealedTeamIds]);

  // Immediately close menus, clear toasts, & reset revealed sensitive Team previews on Privacy Veil or new session
  useEffect(() => {
    if (privacyVeil) {
      setClipCtxMenu(null);
      setTeamCtxMenu(null);
      setCtxMenu(null);
      setQuickLookId(null);
      setRevealedTeamIds({});
      clearMessage();
    }
  }, [privacyVeil]);

  useEffect(() => {
    setClipCtxMenu(null);
    setTeamCtxMenu(null);
    setCtxMenu(null);
    setRevealedTeamIds({});
  }, [sessionNonce]);

  // Close clip/team context menu immediately if target card disappears or tab changes
  useEffect(() => {
    if (clipCtxMenu && !resolvedClipMenu) {
      setClipCtxMenu(null);
    }
  }, [clipCtxMenu, resolvedClipMenu]);

  useEffect(() => {
    if (teamCtxMenu && !resolvedTeamMenu) {
      setTeamCtxMenu(null);
    }
  }, [teamCtxMenu, resolvedTeamMenu]);

  const escalateClipToMain = useCallback(
    (item?: PasteItemDto | null, fallbackId?: string) => {
      if (item) {
        if (workSafe && resolveClipSpace(item) !== "work") {
          showToast("Work Safe is on, so Personal clips are hidden");
          return;
        }
        setQuickLookId(null);
        onEscalateMain(item.id);
        return;
      }
      setQuickLookId(null);
      onEscalateMain(fallbackId);
    },
    [workSafe, showToast, onEscalateMain],
  );

  const teamCopyBusyRef = useRef(false);
  const copyTeamInboxItem = useCallback(
    (item: TeamInboxItemDto, { copyValue, maySave = false }: { copyValue?: string; maySave?: boolean } = {}) => {
      if (teamCopyBusyRef.current) return;
      if (item.marked_sensitive && !revealedTeamIds[item.team_item_id]) {
        showToast("Reveal this item before copying it");
        return;
      }
      if (teamTextIsCut(item)) {
        // The whole text exists only as a clip, so it has to be saved to be copied. Only the
        // action that says so may save it.
        if (!item.promoted_paste_id && !maySave) {
          showToast("Only the start is shown here. To copy all of it, right-click it and choose Save and copy all.");
          return;
        }
        teamCopyBusyRef.current = true;
        const saved = item.promoted_paste_id
          ? Promise.resolve(item.promoted_paste_id)
          : api.promoteTeamItem(item.team_item_id, spacesEnabled ? (effectiveSpace === "work" ? "work" : "personal") : null);
        void saved.then(id => api.pasteItem(id, false, false)).then(
          () => showToast(item.promoted_paste_id ? "Copied" : "Saved to your clips and copied"),
          failed("Couldn't copy team clip"),
        ).finally(() => {
          teamCopyBusyRef.current = false;
          if (!item.promoted_paste_id) onRefresh?.();
        });
        return;
      }
      const payload = resolveTeamCopyPayload(item, copyValue);
      if (!payload) {
        showToast(
          item.primary_type === "Image"
            ? "Save the image first to copy it"
            : "Nothing to copy",
        );
        return;
      }
      teamCopyBusyRef.current = true;
      void api.copyValue(payload.value, null).then(
        () => showToast(`${payload.toastTitle}`),
        failed("Couldn't copy team clip"),
      ).finally(() => { teamCopyBusyRef.current = false; });
    },
    [revealedTeamIds, showToast, failed, spacesEnabled, effectiveSpace, onRefresh],
  );

  const openClipContextMenuForPointer = useCallback(
    (e: ReactMouseEvent<HTMLElement>, item: PasteItemDto) => {
      e.preventDefault();
      e.stopPropagation();
      if (privacyVeil) return;
      const resolved = resolveContextMenuTarget({
        clickedId: item.id,
        activeId: focusedId,
        selectedIds,
        visibleItems: targetPool,
        trigger: "pointer",
      });
      if (!resolved) return;

      setCtxMenu(null);
      setTeamCtxMenu(null);
      setOverflowOpen(false);
      setTypeMenuOpen(false);
      setFocusedId(resolved.anchorItemId);

      const anchorEl = cardRefs.current.get(resolved.anchorItemId) ?? (e.currentTarget as HTMLElement);
      setClipCtxMenu({
        mode: resolved.mode,
        itemIds: resolved.items.map((it) => it.id),
        anchorItemId: resolved.anchorItemId,
        preserveSelection: resolved.preserveSelection,
        anchor: anchorFromPointer(e.clientX, e.clientY),
        trigger: "pointer",
        restoreFocusEl: anchorEl,
      });
    },
    [privacyVeil, focusedId, selectedIds, targetPool],
  );

  const openTeamContextMenuForPointer = useCallback(
    (e: ReactMouseEvent<HTMLElement>, item: TeamInboxItemDto) => {
      e.preventDefault();
      e.stopPropagation();
      if (privacyVeil) return;
      setCtxMenu(null);
      setClipCtxMenu(null);
      setOverflowOpen(false);
      setTypeMenuOpen(false);
      setFocusedId(item.team_item_id);

      const anchorEl =
        teamCardRefs.current.get(item.team_item_id) ?? (e.currentTarget as HTMLElement);
      setTeamCtxMenu({
        teamItemId: item.team_item_id,
        anchor: anchorFromPointer(e.clientX, e.clientY),
        trigger: "pointer",
        restoreFocusEl: anchorEl,
      });
    },
    [privacyVeil],
  );

  const moveSelection = useCallback(async (targets: PasteItemDto[], target: SpaceId) => {
    const place = target === "work" ? "Work" : "Personal";
    const { moved, error } = await moveClips(targets, target);
    if (error) {
      showToast(`Couldn't move ${targets.length - moved.length} of ${targets.length} clips to ${place}`, { detail: describeError(error).message });
    } else {
      showToast(`Moved ${moved.length} clips to ${place}`);
    }
    if (moved.length) onRefresh?.();
  }, [showToast, onRefresh]);

  const handleClipContextAction = useCallback(
    (entry: ContextMenuEntry<ClipContextActionId>) => {
      if (!resolvedClipMenu) return;
      const { primaryItem, items: menuItems, preserveSelection, restoreFocusEl } = resolvedClipMenu;

      // Preserve QuickShelf's numbered selection order when acting on cross-tab multiselection
      const orderedMultiItems = preserveSelection
        ? (() => {
            const byMenuId = new Map(menuItems.map((it) => [it.id, it]));
            const ordered: PasteItemDto[] = [];
            for (const id of selectedIds) {
              const found = byMenuId.get(id);
              if (found) {
                ordered.push(found);
                byMenuId.delete(id);
              }
            }
            for (const remaining of byMenuId.values()) {
              ordered.push(remaining);
            }
            return ordered;
          })()
        : menuItems;
      const orderedMultiIds = orderedMultiItems.map((it) => it.id);

      switch (entry.id) {
        case "paste-otp":
          onPasteItem(primaryItem, { plainTextOnly: false, autoPaste: true });
          break;
        case "copy-otp":
          onPasteItem(primaryItem, { plainTextOnly: false, autoPaste: false });
          break;
        case "toggle-otp-mask":
          otpMasking.toggle(primaryItem.id);
          break;
        case "burn-otp":
          void api.consumeOtp(primaryItem.id, true).then(
            () => {
              showToast("Code deleted on all your devices");
              onRefresh?.();
            },
            failed("Couldn't delete the code"),
          );
          break;
        case "dismiss-otp":
          void api.dismissOtp(primaryItem.id, false).then(
            () => {
              showToast("Not treated as a code any more");
              onRefresh?.();
            },
            failed("Couldn't change this code"),
          );
          break;
        case "dismiss-otp-suppress":
          void api.dismissOtp(primaryItem.id, true).then(
            () => {
              showToast("Codes from this sender are no longer detected");
              onRefresh?.();
            },
            failed("Couldn't change this code"),
          );
          break;
        case "copy":
          if (isUncachedOffline(primaryItem)) {
            showToast(
              `Needs ${primaryItem.origin_device_name} online · ${formatBytes(primaryItem.total_size_bytes)}`,
            );
            break;
          }
          onPasteItem(primaryItem, { plainTextOnly: false, autoPaste: false });
          break;
        case "auto-paste":
          if (isUncachedOffline(primaryItem)) {
            showToast(
              `Needs ${primaryItem.origin_device_name} online · ${formatBytes(primaryItem.total_size_bytes)}`,
            );
            break;
          }
          onPasteItem(primaryItem, { plainTextOnly: false, autoPaste: true });
          break;
        case "copy-plain":
          onPasteItem(primaryItem, { plainTextOnly: true, autoPaste: false });
          break;
        case "paste-plain":
          onPasteItem(primaryItem, { plainTextOnly: true, autoPaste: true });
          break;
        case "open-link":
          void api.openLink(primaryItem.id).then(
            () => onDismiss(),
            failed("Couldn't open link"),
          );
          break;
        case "copy-clean-url":
          void api.copyValue(entry.meta?.copyValue ?? primaryItem.preview_text, null).then(
            () => showToast("Copied clean link"),
            failed("Couldn't copy link"),
          );
          break;
        case "copy-markdown-link":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied Markdown link"),
              failed("Couldn't copy link"),
            );
          }
          break;
        case "view-image":
          setQuickLookId(primaryItem.id);
          break;
        case "run-ocr":
          void api.runOcr(primaryItem.id, false).then(
            () => {
              showToast("Extracted text from image");
              onRefresh?.();
            },
            failed("Couldn't extract text"),
          );
          break;
        case "copy-ocr":
          if (primaryItem.ocr_text) {
            void api.copyValue(primaryItem.ocr_text, null).then(
              () => showToast("Copied extracted text"),
              failed("Couldn't copy extracted text"),
            );
          }
          break;
        case "keep-offline":
          void api.keepClipboardItemOffline(primaryItem.id).then(
            () => {
              showToast("Kept offline");
              onRefresh?.();
            },
            failed("Couldn't keep offline"),
          );
          break;
        case "open-file":
          void openClipFile(primaryItem).then(() => onDismiss(), failed("Couldn't open the file"));
          break;
        case "download-file":
          void api.fileItemAction(primaryItem.id, "download").then(
            (savedPath) => {
              const veiled = privacyVeilRef.current;
              showToast(
                "Saved to Downloads",
                !veiled && savedPath
                  ? {
                      detail: savedPath,
                      actionLabel: "Show",
                      onAction: () => {
                        void api
                          .revealPath(savedPath)
                          .catch(failed("Couldn't show the file"));
                      },
                    }
                  : undefined,
              );
              onRefresh?.();
            },
            failed("Couldn't download file"),
          );
          break;
        case "copy-color-hex":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied HEX"),
              failed("Couldn't copy color"),
            );
          }
          break;
        case "copy-color-rgb":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied RGB"),
              failed("Couldn't copy color"),
            );
          }
          break;
        case "copy-color-oklch":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied OKLCH"),
              failed("Couldn't copy color"),
            );
          }
          break;
        case "copy-json-pretty":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied formatted JSON"),
              failed("Couldn't copy JSON"),
            );
          }
          break;
        case "copy-json-minify":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied minified JSON"),
              failed("Couldn't copy JSON"),
            );
          }
          break;
        case "toggle-jwt-decode":
          break;
        case "copy-jwt-claims":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied JWT claims"),
              failed("Couldn't copy JWT claims"),
            );
          }
          break;
        case "copy-code-fence":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied Markdown fence"),
              failed("Couldn't copy code"),
            );
          }
          break;
        case "open-entity-action":
          if (entry.meta?.actionUrl) {
            void api.openActionUrl(entry.meta.actionUrl).then(
              () => onDismiss(),
              failed("Couldn't open action"),
            );
          }
          break;
        case "toggle-plain-diff":
        case "edit-text":
        case "delivery-proof":
          break;
        case "toggle-pin":
          onPinItem(primaryItem.id, !primaryItem.is_pinned);
          showToast(primaryItem.is_pinned ? "Unpinned clip" : "Pinned clip");
          break;
        case "toggle-paste-stack":
          toggleEnqueue(primaryItem);
          break;
        case "move-space-work":
          void api.setClipSpace(primaryItem.id, "work").then(
            () => {
              showToast("Moved to Work");
              onRefresh?.();
            },
            failed("Couldn't move clip"),
          );
          break;
        case "move-space-personal":
          if (!workSafe) {
            void api.setClipSpace(primaryItem.id, "personal").then(
              () => {
                showToast("Moved to Personal");
                onRefresh?.();
              },
              failed("Couldn't move clip"),
            );
          }
          break;
        case "bridge-space-once":
          if (!workSafe) {
            const targetSpace: SpaceId =
              entry.meta?.targetSpace ?? (resolveClipSpace(primaryItem) === "work" ? "personal" : "work");
            void api.bridgeClipOnce(primaryItem.id, targetSpace, 900).then(
              () => {
                showToast(
                  targetSpace === "work" ? "Shared with Work for 15 minutes" : "Shared with Personal for 15 minutes",
                );
                onRefresh?.();
              },
              failed("Couldn't share this clip"),
            );
          }
          break;
        case "quick-look":
          setQuickLookId(primaryItem.id);
          break;
        case "open-in-main":
          escalateClipToMain(primaryItem);
          break;
        case "toggle-select":
          toggleSelectId(primaryItem.id);
          break;
        case "team-dispatch":
          void api.openTeamDispatchWithItems([primaryItem.id]).then(
            () => onDismiss(),
            failed("Couldn't open the team sender"),
          );
          break;
        case "remove":
          handleRequestDelete([primaryItem], {
            restoreFocusEl,
            onConfirmed: () => {
              setSelectedIds((prev) => prev.filter((id) => id !== primaryItem.id));
            },
          });
          break;
        case "load-paste-stack":
          void api.loadPasteStack(orderedMultiIds, "fifo", orderedMultiItems).then(
            (next) => {
              onPasteStackChange?.(next);
              setSelectedIds([]);
              onDismiss();
            },
            failed("Couldn't load the paste queue"),
          );
          break;
        case "paste-sequential":
          void api.pasteSequential(orderedMultiIds, false).then(
            () => {
              setSelectedIds([]);
              onDismiss();
            },
            failed("Couldn't paste the first clip"),
          );
          break;
        case "batch-pin":
          applyBatchPin(orderedMultiIds, true);
          break;
        case "batch-unpin":
          applyBatchPin(orderedMultiIds, false);
          break;
        case "batch-move-work":
          void moveSelection(orderedMultiItems, "work");
          break;
        case "batch-move-personal":
          if (!workSafe) void moveSelection(orderedMultiItems, "personal");
          break;
        case "batch-team-dispatch":
          void api.openTeamDispatchWithItems(orderedMultiIds).then(
            () => {
              setSelectedIds([]);
              onDismiss();
            },
            failed("Couldn't open the team sender"),
          );
          break;
        case "clear-selection":
          setSelectedIds([]);
          break;
        case "batch-remove":
          handleRequestDelete(orderedMultiItems, {
            restoreFocusEl,
            onConfirmed: () => setSelectedIds([]),
          });
          break;
        default: {
          const _exhaustive: never = entry.id;
          return _exhaustive;
        }
      }
    },
    [
      resolvedClipMenu,
      selectedIds,
      onPasteItem,
      showToast,
      onRefresh,
      isUncachedOffline,
      onDismiss,
      onPinItem,
      toggleEnqueue,
      workSafe,
      isMac,
      escalateClipToMain,
      toggleSelectId,
      handleRequestDelete,
      onPasteStackChange,
      applyBatchPin,
      moveSelection,
      otpMasking,
      failed,
    ],
  );

  const handleTeamContextAction = useCallback(
    (entry: ContextMenuEntry<TeamContextActionId>) => {
      if (!resolvedTeamMenu) return;
      const { item } = resolvedTeamMenu;
      switch (entry.id) {
        case "team-copy":
          copyTeamInboxItem(item, { copyValue: entry.meta?.copyValue, maySave: true });
          break;
        case "team-save":
          if (!item.promoted_paste_id && (!item.marked_sensitive || resolvedTeamMenu.revealed)) {
            const targetSpace: SpaceId | null = spacesEnabled
              ? effectiveSpace === "work"
                ? "work"
                : "personal"
              : null;
            void api.promoteTeamItem(item.team_item_id, targetSpace).then(
              () => {
                showToast("Saved to your clips");
                onRefresh?.();
              },
              failed("Couldn't save team clip"),
            );
          }
          break;
        case "team-toggle-reveal":
          setRevealedTeamIds((prev) => ({
            ...prev,
            [item.team_item_id]: !prev[item.team_item_id],
          }));
          break;
        case "team-dismiss":
          void api.dismissTeamInboxItem(item.team_item_id).then(
            () => {
              showToast("Removed from Team Inbox");
              onRefresh?.();
            },
            failed("Couldn't dismiss team clip"),
          );
          break;
        default: {
          const _exhaustive: never = entry.id;
          return _exhaustive;
        }
      }
    },
    [resolvedTeamMenu, spacesEnabled, effectiveSpace, copyTeamInboxItem, showToast, onRefresh],
  );

  // Complete Quick Shelf Keyboard Contract (CD-01 – CD-07, CD-10, CD-18)
  useEffect(() => {
    const orderedTabs: string[] = [
      "all",
      ...tabPlan.visible.map((d) => d.device_id),
      "pinned",
      ...(showTeamTab ? ["team"] : []),
    ];

    const firstId = activeTab === "team" ? visibleTeamItems[0]?.item.team_item_id : visiblePersonalCards[0]?.id;

    const onKeyDown = (e: KeyboardEvent) => {
      // Guard global shortcuts, CD-03 Type-Anywhere, and Escape dismissal while a context menu or confirm dialog is open
      if (clipCtxMenu || teamCtxMenu || isDeleteConfirmOpen) {
        return;
      }

      // Enter and the arrows belong to the input method while it is choosing characters.
      if (isComposing(e)) return;

      const mod = isPrimaryModifier(e, os);
      const onControl = isFocusedControl(e.target) && !(e.target instanceof HTMLInputElement);
      const lower = e.key.toLowerCase();
      const inInput =
        document.activeElement instanceof HTMLInputElement ||
        document.activeElement instanceof HTMLTextAreaElement;

      if (isHeldAction(e, inInput) || (e.repeat && bareDigitsFastPaste && !query && /^[1-9]$/.test(e.key))) {
        e.preventDefault();
        return;
      }

      // Keyboard context-menu invocation (Shift+F10 / ContextMenu) on focused card
      if (isContextMenuKeyboardShortcut(e)) {
        if (
          privacyVeil ||
          quickLookId ||
          overflowOpen ||
          typeMenuOpen ||
          ctxMenu?.renaming ||
          isEditableContextTarget(e.target) ||
          isEditableContextTarget(document.activeElement)
        ) {
          return;
        }
        const focusedRowId = resolveFocusedClipId(e.target, document.activeElement);
        if (activeTab === "team") {
          const target =
            (focusedRowId
              ? visibleTeamItems.find((entry) => entry.item.team_item_id === focusedRowId)
              : undefined) ??
            visibleTeamItems.find((entry) => entry.item.team_item_id === focusedId) ??
            visibleTeamItems[0];
          if (target) {
            e.preventDefault();
            const cardEl = teamCardRefs.current.get(target.item.team_item_id) ?? null;
            const restoreFocusEl =
              e.target instanceof HTMLElement && cardEl?.contains(e.target)
                ? e.target
                : document.activeElement instanceof HTMLElement &&
                    cardEl?.contains(document.activeElement)
                  ? document.activeElement
                  : cardEl;
            const anchor = cardEl
              ? anchorFromElementRect(cardEl.getBoundingClientRect())
              : drawerRef.current
                ? anchorFromElementRect(drawerRef.current.getBoundingClientRect())
                : anchorFromPointer(16, 60);
            setCtxMenu(null);
            setClipCtxMenu(null);
            setOverflowOpen(false);
            setTypeMenuOpen(false);
            setTeamCtxMenu({
              teamItemId: target.item.team_item_id,
              anchor,
              trigger: "keyboard",
              restoreFocusEl,
            });
          }
          return;
        }

        const resolved = resolveContextMenuTarget({
          focusedId: focusedRowId,
          activeId: focusedId,
          selectedIds,
          visibleItems: targetPool,
          trigger: "keyboard",
        });
        if (resolved) {
          e.preventDefault();
          const cardEl =
            cardRefs.current.get(resolved.anchorItemId) ??
            (focusedRowId ? cardRefs.current.get(focusedRowId) ?? null : null) ??
            (focusedId ? cardRefs.current.get(focusedId) ?? null : null);
          const restoreFocusEl =
            e.target instanceof HTMLElement && cardEl?.contains(e.target)
              ? e.target
              : document.activeElement instanceof HTMLElement &&
                  cardEl?.contains(document.activeElement)
                ? document.activeElement
                : cardEl;
          const anchor = cardEl
            ? anchorFromElementRect(cardEl.getBoundingClientRect())
            : drawerRef.current
              ? anchorFromElementRect(drawerRef.current.getBoundingClientRect())
              : anchorFromPointer(16, 60);
          setCtxMenu(null);
          setTeamCtxMenu(null);
          setOverflowOpen(false);
          setTypeMenuOpen(false);
          setClipCtxMenu({
            mode: resolved.mode,
            itemIds: resolved.items.map((it) => it.id),
            anchorItemId: resolved.anchorItemId,
            preserveSelection: resolved.preserveSelection,
            anchor,
            trigger: "keyboard",
            restoreFocusEl,
          });
        }
        return;
      }

      // CD-18: ⌘` / Ctrl+` Space flip
      if ((mod || e.ctrlKey) && (e.key === "`" || e.code === "Backquote")) {
        e.preventDefault();
        cycleSpace();
        return;
      }

      // <4ms swap to Copied Stack: ⌥⇧V / Alt+Shift+V
      if (e.altKey && e.shiftKey && lower === "v") {
        e.preventDefault();
        onSwitchToStack();
        return;
      }

      // Escalate to Main Split: ⌘O / Ctrl+O
      if (mod && !e.shiftKey && lower === "o") {
        e.preventDefault();
        if (activeTab === "team") {
          escalateClipToMain(null);
        } else {
          const focusedClip = focusedId ? itemById.get(focusedId) ?? null : null;
          escalateClipToMain(focusedClip);
        }
        return;
      }

      // CD-01: ⌘⇧S / Ctrl+Shift+S -> Share to Team Dispatch when >=1 selected
      if (mod && e.shiftKey && lower === "s" && selectedIds.length > 0) {
        e.preventDefault();
        handleShareToTeam();
        return;
      }

      // CD-04 & CD-07: ⌘⇧E / Ctrl+Shift+E -> Load Selection to Paste Stack when >=2 selected
      if (mod && e.shiftKey && lower === "e" && selectedIds.length >= 2) {
        e.preventDefault();
        handleLoadSelectionToStack();
        return;
      }

      // CD-05: Utility tabs ⌘⇧P (Pinned) and ⌘⇧I (Team Inbox)
      if (mod && e.shiftKey && lower === "p") {
        e.preventDefault();
        selectTab("pinned");
        return;
      }
      if (mod && e.shiftKey && lower === "i" && showTeamTab) {
        e.preventDefault();
        selectTab("team");
        return;
      }

      // Overflow Picker: ⌘D / Ctrl+D
      if (mod && !e.shiftKey && lower === "d") {
        e.preventDefault();
        if (
          tabPlan.overflow.length > 0 ||
          (tabState?.zero_clip_devices.length ?? 0) > 0 ||
          (tabState?.archived_devices.length ?? 0) > 0
        ) {
          setOverflowOpen((v) => !v);
          setTypeMenuOpen(false);
        }
        return;
      }

      // CD-05: Prev/Next tab ⌘⇧[ / ⌘⇧]
      if (mod && e.shiftKey && (e.key === "[" || e.key === "{")) {
        e.preventDefault();
        const curIdx = Math.max(0, orderedTabs.indexOf(activeTab));
        selectTab(orderedTabs[(curIdx - 1 + orderedTabs.length) % orderedTabs.length]);
        return;
      }
      if (mod && e.shiftKey && (e.key === "]" || e.key === "}")) {
        e.preventDefault();
        const curIdx = Math.max(0, orderedTabs.indexOf(activeTab));
        selectTab(orderedTabs[(curIdx + 1) % orderedTabs.length]);
        return;
      }

      // CD-05: Cross-OS direct tab shortcuts — macOS ⌃0–6 (Control+0–6); Win/Lin Alt+0–6
      const tabMod = isMac ? e.ctrlKey && !e.metaKey && !e.altKey : e.altKey && !e.ctrlKey && !e.metaKey;
      if (tabMod && /^[0-6]$/.test(e.key)) {
        const slot = Number(e.key);
        if (slot === 0) {
          e.preventDefault();
          selectTab("all");
          return;
        }
        const targetDev = tabPlan.visible[slot - 1];
        if (targetDev) {
          e.preventDefault();
          selectTab(targetDev.device_id);
          return;
        }
      }

      // Fast-Paste ⌘1–9 / Ctrl+1–9 (CD-03)
      if (mod && !e.shiftKey && /^[1-9]$/.test(e.key) && activeTab !== "team") {
        const target = visiblePersonalCards[Number(e.key) - 1];
        if (target) {
          e.preventDefault();
          onPasteItem(target, { plainTextOnly: false, autoPaste: !e.altKey });
        }
        return;
      }

      // Optional bare 1–9 opt-in when search empty
      if (
        bareDigitsFastPaste &&
        !inInput &&
        !mod &&
        !e.altKey &&
        !e.shiftKey &&
        !query &&
        /^[1-9]$/.test(e.key) &&
        activeTab !== "team"
      ) {
        const target = visiblePersonalCards[Number(e.key) - 1];
        if (target) {
          e.preventDefault();
          onPasteItem(target, { plainTextOnly: false, autoPaste: true });
        }
        return;
      }

      // Select all visible (⌘A when search unfocused)
      if (mod && lower === "a" && !inInput && activeTab !== "team") {
        e.preventDefault();
        setSelectedIds(visiblePersonalCards.map((c) => c.id));
        return;
      }

      // Pin (⌘P) & Delete (⌘Backspace / Shift+Delete)
      if (mod && !e.shiftKey && lower === "p" && focusedId && activeTab !== "team") {
        e.preventDefault();
        const cur = itemById.get(focusedId);
        if (cur) onPinItem(cur.id, !cur.is_pinned);
        return;
      }
      if (!inInput && ((mod && e.key === "Backspace") || (e.shiftKey && e.key === "Delete")) && focusedId && activeTab !== "team") {
        e.preventDefault();
        const target = itemById.get(focusedId);
        if (target) {
          handleRequestDelete([target], {
            restoreFocusEl: cardRefs.current.get(target.id) ?? null,
            onConfirmed: () => {
              setSelectedIds((prev) => prev.filter((id) => id !== target.id));
            },
          });
        }
        return;
      }

      // Quick Look: ⌘Y or Ctrl+Space (always works)
      if ((mod && lower === "y") || (e.ctrlKey && e.key === " ")) {
        if (focusedId && activeTab !== "team") {
          e.preventDefault();
          setQuickLookId((cur) => (cur === focusedId ? null : focusedId));
        }
        return;
      }

      // Tab: 1-keystroke Cross-Device Escape Rail OR cycle tabs
      if (e.key === "Tab") {
        if (isDeviceTab && visiblePersonalCards.length === 0 && query.trim() && totalRemoteHitCount > 0) {
          e.preventDefault();
          selectTab("all");
          return;
        }
        // From search or a button, Tab moves to the next control as usual.
        if (!inInput && !onControl) {
          e.preventDefault();
          const curIdx = Math.max(0, orderedTabs.indexOf(activeTab));
          const delta = e.shiftKey ? -1 : 1;
          selectTab(orderedTabs[(curIdx + delta + orderedTabs.length) % orderedTabs.length]);
          return;
        }
      }

      // Layered Escape: 1. Menu/Popover/Quick Look -> 2. Clear Search -> 3. Clear Selection -> 4. Dismiss
      if (e.key === "Escape") {
        e.preventDefault();
        if (ctxMenu || overflowOpen || typeMenuOpen || quickLookId) {
          setCtxMenu(null);
          setOverflowOpen(false);
          setTypeMenuOpen(false);
          setQuickLookId(null);
          return;
        }
        if (query) {
          onQueryChange("");
          return;
        }
        if (selectedIds.length > 0) {
          setSelectedIds([]);
          return;
        }
        onDismiss();
        return;
      }

      // Arrow left/right navigation (Shift+Arrow extends multi-select on personal tabs)
      const step = arrowStep(e, inInput ? searchInputRef.current : null, focusedId !== null && focusedId !== firstId);
      if (step !== 0) {
        if (activeTab === "team") {
          if (visibleTeamItems.length === 0) return;
          e.preventDefault();
          const idx = Math.max(
            0,
            visibleTeamItems.findIndex((t) => t.item.team_item_id === focusedId),
          );
          const delta = step;
          const nextIdx = Math.max(0, Math.min(visibleTeamItems.length - 1, idx + delta));
          const nextTeam = visibleTeamItems[nextIdx];
          if (nextTeam) {
            setFocusedId(nextTeam.item.team_item_id);
            showCard(teamCardRefs.current.get(nextTeam.item.team_item_id), inInput);
          }
          return;
        }
        if (visiblePersonalCards.length === 0) return;
        e.preventDefault();
        const idx = Math.max(0, visiblePersonalCards.findIndex((c) => c.id === focusedId));
        const delta = step;
        const nextIdx = Math.max(0, Math.min(visiblePersonalCards.length - 1, idx + delta));
        const nextCard = visiblePersonalCards[nextIdx];
        if (nextCard) {
          setFocusedId(nextCard.id);
          showCard(cardRefs.current.get(nextCard.id), inInput);
          if (e.shiftKey) {
            setSelectedIds((prev) => (prev.includes(nextCard.id) ? prev : [...prev, nextCard.id]));
          }
        }
        return;
      }

      // Enter: Paste focused card
      if (e.key === "Enter" && !onControl && focusedId) {
        if (activeTab === "team") {
          const found = visibleTeamItems.find((t) => t.item.team_item_id === focusedId);
          if (found) {
            e.preventDefault();
            copyTeamInboxItem(found.item);
          }
          return;
        }
        const card = itemById.get(focusedId);
        if (card) {
          e.preventDefault();
          const originDev = deviceById.get(card.origin_device_id);
          const uncachedOffline =
            needsAttachment(card) &&
            originDev &&
            !originDev.online;
          if (uncachedOffline) {
            showToast(`Needs ${originDev.display_name} online · ${formatBytes(card.total_size_bytes)}`);
            return;
          }
          onPasteItem(card, { plainTextOnly: e.shiftKey, autoPaste: !e.altKey });
        }
        return;
      }

      // Shift+Space: Toggle focused card selection
      if (e.key === " " && e.shiftKey && !inInput && !onControl && focusedId && activeTab !== "team") {
        e.preventDefault();
        toggleSelectId(focusedId);
        return;
      }

      // Space (empty search): Read-Only Quick Look magnifier (CD-08)
      if (e.key === " " && !e.shiftKey && !query && !inInput && !onControl && focusedId && activeTab !== "team") {
        e.preventDefault();
        setQuickLookId((cur) => (cur === focusedId ? null : focusedId));
        return;
      }

      // CD-03 Strict Type-Anywhere Law: ALL bare letters/digits/symbols focus & filter Search!
      if (!inInput && !(onControl && e.key === " ") && !mod && !e.altKey && !e.ctrlKey && e.key.length === 1) {
        e.preventDefault();
        onQueryChange(query + e.key);
        searchInputRef.current?.focus();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    tabPlan.visible,
    tabPlan.overflow.length,
    tabState?.zero_clip_devices.length,
    tabState?.archived_devices.length,
    showTeamTab,
    activeTab,
    isMac,
    isDeviceTab,
    visiblePersonalCards,
    visibleTeamItems,
    focusedId,
    selectedIds,
    targetPool,
    privacyVeil,
    query,
    totalRemoteHitCount,
    ctxMenu,
    clipCtxMenu,
    teamCtxMenu,
    revealedTeamIds,
    isDeleteConfirmOpen,
    overflowOpen,
    typeMenuOpen,
    quickLookId,
    bareDigitsFastPaste,
    itemById,
    deviceById,
    cycleSpace,
    onSwitchToStack,
    escalateClipToMain,
    copyTeamInboxItem,
    handleShareToTeam,
    handleLoadSelectionToStack,
    selectTab,
    onPasteItem,
    onPinItem,
    handleRequestDelete,
    toggleSelectId,
    onQueryChange,
    onDismiss,
    showToast,
  ]);

  // Drag-out from card (drops shelf opacity to 0.45 + stages temp blobs for 15m purge)
  const handleCardDragStart = (e: DragEvent<HTMLElement>, item: PasteItemDto) => {
    const ids = selectedIds.includes(item.id) ? selectedIds : [item.id];
    setIsDraggingOut(true);
    e.dataTransfer.setData("text/plain", item.preview_text || item.file_name || item.id);
    e.dataTransfer.setData("application/x-unisync-clip-ids", JSON.stringify(ids));
    e.dataTransfer.effectAllowed = "copyMove";
    void api.stageItemsForDrag(ids).catch(() => {});
  };

  const handleCardDragEnd = () => {
    setIsDraggingOut(false);
    setDragTargetDevId(null);
  };

  const syncSelection = async (ids: string[], device: DeviceTabDto) => {
    if (device.is_self) return;
    let confirmed = 0;
    let failures = 0;
    for (const id of ids) {
      try {
        if (await api.syncClipToPeer(id, device.device_id)) confirmed++;
      } catch {
        failures++;
      }
    }
    const pending = ids.length - confirmed - failures;
    const name = device.display_name;
    if (failures) showToast(`Couldn't send ${failures} of ${ids.length} clips to ${name}`);
    else if (pending) showToast(device.online ? `Waiting for ${name} to confirm ${pending} of ${ids.length}` : `${name} is offline. It gets ${pending === 1 ? "this clip" : `${pending} clips`} when it's back.`);
    else showToast(ids.length === 1 ? `Sent to ${name}` : `Sent ${ids.length} clips to ${name}`);
    onRefresh?.();
  };

  // Drag-onto-device-tab beam handler
  const handleTabDrop = (e: DragEvent<HTMLButtonElement>, targetDev: DeviceTabDto) => {
    e.preventDefault();
    setDragTargetDevId(null);
    setIsDraggingOut(false);
    const clipIdsRaw = e.dataTransfer.getData("application/x-unisync-clip-ids");
    if (clipIdsRaw) {
      try {
        const ids = JSON.parse(clipIdsRaw) as string[];
        if (Array.isArray(ids) && ids.length && ids.every(id => typeof id === "string")) {
          void syncSelection(ids, targetDev);
        }
      } catch {
        // ignore parse error
      }
      return;
    }
    const droppedFiles = Array.from(e.dataTransfer.files || []);
    if (droppedFiles.length > 0) {
      showToast("Use Transfers to send files to this device");
    }
  };

  const handleDeviceContextMenu = (e: ReactMouseEvent<HTMLButtonElement>, dev: DeviceTabDto) => {
    e.preventDefault();
    e.stopPropagation();
    setClipCtxMenu(null);
    setTeamCtxMenu(null);
    setOverflowOpen(false);
    setTypeMenuOpen(false);
    setCtxMenu({
      device: dev,
      x: Math.min(e.clientX, Math.max(24, viewportW - 220)),
      y: Math.max(12, e.clientY - 140),
      renaming: false,
      renameDraft: dev.display_name,
    });
  };

  const otherDevices = describeOtherDevices(peers);
  const compactUtil = viewportW < 1040;
  const quickLookItem = quickLookId ? itemById.get(quickLookId) ?? null : null;

  const targetLabel = targetAppName || "app";
  const pasteFooterHint = targetIsElevated
    ? "↵ Copy (this app runs as administrator)"
    : canAutoPaste
      ? `↵ Paste → ${targetLabel}`
      : "↵ Copy";

  function renderCardBody(item: PasteItemDto, originOffline: boolean) {
    if (item.otp_info) {
      const cd = computeOtpCountdown(item.expires_at_ms, nowMs, item.created_ms);
      const digits = Array.from(item.otp_info.code.replace(/[\s-]/g, ""), digit => otpMasking.isMasked(item.id) ? "•" : digit);
      const mid = Math.ceil(digits.length / 2);
      return (
        <>
          <div className="trunc" style={{ fontSize: 12, color: "var(--ink-2)", fontWeight: 570 }}>
            {item.otp_info.service_name || "Verification code"}
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 5 }}>
            <div style={{ display: "flex", gap: 2 }}>
              {digits.slice(0, mid).map((ch, i) => (
                <span key={`a-${i}`} className="mini-flap">
                  {ch}
                </span>
              ))}
            </div>
            <div style={{ display: "flex", gap: 2 }}>
              {digits.slice(mid).map((ch, i) => (
                <span key={`b-${i}`} className="mini-flap">
                  {ch}
                </span>
              ))}
            </div>
          </div>
          <div className="mono trunc" style={{ fontSize: 12, color: "var(--sig-amber)" }}>
            {cd.label}
          </div>
        </>
      );
    }

    if (item.primary_type === "Image") {
      return (
        <>
          <div
            style={{
              height: 58,
              borderRadius: 8,
              overflow: "hidden",
              border: "1px solid var(--rim-lo)",
              position: "relative",
              background: "var(--surface-well)",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            {item.thumbnail_data_url ? (
              <img
                src={item.thumbnail_data_url}
                alt={item.file_name || "Image"}
                style={{ width: "100%", height: "100%", objectFit: "cover", display: "block" }}
              />
            ) : (
              <span className="mono" style={{ fontSize: 12, color: "var(--ink-3)" }}>
                Image
              </span>
            )}
            {item.ocr_text && (
              <span
                className="mono"
                style={{
                  position: "absolute",
                  right: 5,
                  bottom: 4,
                  fontSize: 12,
                  padding: "1px 5px",
                  borderRadius: 4,
                  background: "rgba(7,9,12,0.82)",
                  color: "var(--sig-iris)",
                }}
              >
                Has text
              </span>
            )}
          </div>
          <div className="trunc" style={{ fontSize: 12, fontWeight: 590 }}>
            {item.file_name || "Image"}
          </div>
        </>
      );
    }

    if (item.primary_type === "Color" && item.color_info) {
      const hex = item.color_info.hex.toUpperCase();
      const luma = item.color_info.r * 0.299 + item.color_info.g * 0.587 + item.color_info.b * 0.114;
      return (
        <>
          <div
            style={{
              height: 40,
              borderRadius: 8,
              background: hex,
              border: "1px solid var(--rim)",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              padding: "0 9px",
              color: luma > 150 ? "#0A0C10" : "#F3F5FA",
            }}
          >
            <span className="mono" style={{ fontSize: 13, fontWeight: 720 }}>
              {hex}
            </span>
            <span
              className="mono"
              style={{
                fontSize: 12,
                fontWeight: 700,
                padding: "1.5px 5px",
                borderRadius: 99,
                background: "rgba(255,255,255,0.28)",
              }}
            >
              {Math.round((item.color_info.a / 255) * 100)}%
            </span>
          </div>
          <div className="mono trunc" style={{ fontSize: 12, color: "var(--ink-2)" }}>
            rgb({item.color_info.r}, {item.color_info.g}, {item.color_info.b})
          </div>
        </>
      );
    }

    if (item.primary_type === "File") {
      const ext = item.file_name?.split(".").pop()?.toUpperCase().slice(0, 4) || "FILE";
      const uncached = !item.blob_cached_locally;
      return (
        <>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 8,
              padding: "7px 8px",
              borderRadius: 9,
              background: "var(--surface-well)",
              border: "1px solid var(--rim-lo)",
            }}
          >
            <span
              className="mono"
              style={{
                padding: "5px 6px",
                borderRadius: 6,
                background: "var(--sig-rose-sub)",
                color: "var(--sig-rose)",
                fontSize: 12,
                fontWeight: 700,
                flexShrink: 0,
              }}
            >
              {ext}
            </span>
            <div style={{ minWidth: 0 }}>
              <div className="trunc" style={{ fontSize: 12, fontWeight: 600 }}>
                {item.file_name || item.preview_text || "File"}
              </div>
              <div className="mono" style={{ fontSize: 12, color: "var(--ink-3)", marginTop: 1 }}>
                {formatBytes(item.total_size_bytes)}
              </div>
            </div>
          </div>
          <div
            className="mono trunc"
            style={{
              fontSize: 12,
              color: uncached ? "var(--sig-amber)" : "var(--sig-em)",
            }}
          >
            {uncached && originOffline
              ? `Needs ${item.origin_device_name} online · ${formatBytes(item.total_size_bytes)}`
              : uncached
                ? "Downloads when you use it"
                : "On this device"}
          </div>
        </>
      );
    }

    if (item.is_code_snippet) {
      return (
        <>
          <div
            className="mono"
            style={{
              padding: "6px 8px",
              borderRadius: 8,
              background: "var(--surface-well)",
              border: "1px solid var(--rim-lo)",
              fontSize: 12,
              lineHeight: 1.4,
              color: "var(--sig-violet)",
              overflow: "hidden",
              display: "-webkit-box",
              WebkitLineClamp: 3,
              WebkitBoxOrient: "vertical",
            }}
          >
            {item.preview_text.slice(0, CARD_TEXT_CHARS)}
          </div>
          <div className="mono trunc" style={{ fontSize: 12, color: "var(--ink-3)" }}>
            {item.code_language || "Code"}
          </div>
        </>
      );
    }

    if (item.primary_type === "Url") {
      const trackers = trackerNote(item);
      const host = stripTrackingParams(item.preview_text).hostname?.replace(/^www\./, "") ?? item.preview_text.slice(0, CARD_TEXT_CHARS);
      return (
        <>
          <div
            style={{
              fontSize: 12,
              fontWeight: 610,
              lineHeight: 1.3,
              display: "-webkit-box",
              WebkitLineClamp: 2,
              WebkitBoxOrient: "vertical",
              overflow: "hidden",
            }}
          >
            {item.url_title || host}
          </div>
          <div className="mono trunc" style={{ fontSize: 12, color: "var(--sig-em)" }}>
            {host}
          </div>
          {trackers && <div className="trunc" style={{ fontSize: 12, color: "var(--ink-3)" }}>{trackers}</div>}
        </>
      );
    }

    return (
      <div
        style={{
          fontSize: 12,
          color: "var(--ink-1)",
          lineHeight: 1.42,
          display: "-webkit-box",
          WebkitLineClamp: 4,
          WebkitBoxOrient: "vertical",
          overflow: "hidden",
        }}
      >
        {item.preview_text.slice(0, CARD_TEXT_CHARS)}
      </div>
    );
  }

  return (
    <div style={{ position: "relative", width: "100%", maxWidth: 1440, margin: "0 auto" }}>
      {/* Anchored +N Device Overflow Picker */}
      {overflowOpen && (
        <DeviceOverflowPicker
          devices={tabPlan.overflow}
          zeroClipDevices={tabState?.zero_clip_devices ?? []}
          archivedDevices={tabState?.archived_devices ?? []}
          activeDeviceId={isDeviceTab ? activeTab : null}
          search={overflowSearch}
          onSearchChange={setOverflowSearch}
          onSelectDevice={(dev) => {
            setEphemeralDevId(dev.device_id);
            setUtilityTab(null);
            onActiveDeviceChange(dev.device_id);
            setOverflowOpen(false);
          }}
          onTogglePin={(dev) => {
            void api
              .setDeviceTabPref({
                device_id: dev.device_id,
                is_pinned_tab: !dev.is_pinned_tab,
              })
              .then(() => onRefresh?.(), failed("Couldn't change this device tab"));
          }}
          onClose={() => setOverflowOpen(false)}
        />
      )}

      {/* CD-08 Read-Only Space Quick Look Magnifier */}
      {quickLookItem && (
        <QuickLookMagnifier
          key={quickLookItem.id}
          item={quickLookItem}
          onPaste={(it) => {
            setQuickLookId(null);
            onPasteItem(it, { plainTextOnly: false, autoPaste: true });
          }}
          onInspectInMain={(id) => {
            const target = itemById.get(id) ?? null;
            escalateClipToMain(target, target ? undefined : id);
          }}
          onCopyOcr={(text) => {
            void api.copyValue(text, null).then(() => showToast("Copied text from the image"), failed("Couldn't copy the text"));
          }}
          onClose={() => setQuickLookId(null)}
        />
      )}

      {/* Right-Click Context Menu on Device Tabs */}
      {ctxMenu && (
        <div
          className="dropdown-menu"
          style={{
            position: "fixed",
            left: ctxMenu.x,
            top: ctxMenu.y,
            zIndex: 80,
            minWidth: 210,
          }}
          role="menu"
          onClick={(e) => e.stopPropagation()}
        >
          {ctxMenu.renaming ? (
            <form
              style={{ display: "flex", gap: 4, padding: 4 }}
              onSubmit={(e) => {
                e.preventDefault();
                const nextName = ctxMenu.renameDraft.trim();
                if (nextName) {
                  const p = ctxMenu.device.is_self
                    ? api.setDeviceName(nextName)
                    : api.setDeviceTabPref({
                        device_id: ctxMenu.device.device_id,
                        local_alias: nextName,
                      });
                  void p.then(() => {
                    showToast(`Renamed to ${nextName}`);
                    onRefresh?.();
                  }, failed("Couldn't rename this device"));
                }
                setCtxMenu(null);
              }}
            >
              <input
                type="text"
                value={ctxMenu.renameDraft}
                autoFocus
                onChange={(e) =>
                  setCtxMenu((prev) => (prev ? { ...prev, renameDraft: e.target.value } : null))
                }
                style={{
                  flex: 1,
                  fontSize: 12,
                  padding: "3px 6px",
                  borderRadius: 6,
                  background: "var(--surface-well)",
                  border: "1px solid var(--rim-hi)",
                }}
              />
              <button type="submit" className="btn xs pri">
                Save
              </button>
            </form>
          ) : (
            <>
              <button
                type="button"
                className="dropdown-item"
                onClick={() =>
                  setCtxMenu((prev) => (prev ? { ...prev, renaming: true } : null))
                }
              >
                <span>Rename device…</span>
              </button>
              <button
                type="button"
                className="dropdown-item"
                onClick={() => {
                  const dev = ctxMenu.device;
                  void api
                    .setDeviceTabPref({
                      device_id: dev.device_id,
                      is_pinned_tab: !dev.is_pinned_tab,
                    })
                    .then(() => {
                      showToast(dev.is_pinned_tab ? "Tab unpinned" : "Tab pinned");
                      onRefresh?.();
                    }, failed("Couldn't change this device tab"));
                  setCtxMenu(null);
                }}
              >
                <span>{ctxMenu.device.is_pinned_tab ? "Unpin tab" : "Pin tab"}</span>
                <PinIcon active={ctxMenu.device.is_pinned_tab} size={11} />
              </button>
              <div style={{ padding: "5px 8px", display: "flex", flexDirection: "column", gap: 5 }}>
                <span className="caps">Color</span>
                <div style={{ display: "flex", gap: 5, alignItems: "center" }}>
                  {DEVICE_TINTS.map((t) => (
                    <button
                      key={t.slot}
                      type="button"
                      title={t.name}
                      aria-label={`Use ${t.name}`}
                      style={{
                        width: 15,
                        height: 15,
                        borderRadius: 99,
                        background: resolveDeviceTintColor(t.slot),
                        border:
                          ctxMenu.device.color_slot === t.slot
                            ? "2px solid var(--sig-pearl)"
                            : "1px solid var(--rim)",
                      }}
                      onClick={() => {
                        void api
                          .setDeviceTabPref({
                            device_id: ctxMenu.device.device_id,
                            color_slot: t.slot,
                          })
                          .then(() => onRefresh?.(), failed("Couldn't change the color"));
                        setCtxMenu(null);
                      }}
                    />
                  ))}
                </div>
              </div>
              {!ctxMenu.device.is_self && selectedIds.length > 0 && (
                <button
                  type="button"
                  className="dropdown-item"
                  onClick={() => {
                    void syncSelection(selectedIds, ctxMenu.device);
                    setCtxMenu(null);
                  }}
                >
                  <span>Send selection ({selectedIds.length})</span>
                </button>
              )}
              <button
                type="button"
                className="dropdown-item"
                onClick={() => {
                  setCtxMenu(null);
                  onEscalateMain();
                }}
              >
                <span>Open UniSync</span>
                <ArrowUpRightIcon size={11} />
              </button>
            </>
          )}
        </div>
      )}

      <section
        ref={drawerRef}
        className={`quick-shelf-drawer${selectedIds.length > 0 ? " qs-has-sel" : ""}${
          isDraggingOut ? " dragging-out" : ""
        }`}
        style={{
          position: "relative",
          left: "auto",
          right: "auto",
          bottom: "auto",
          opacity: isDraggingOut ? 0.45 : 1,
        }}
        aria-label="Quick Shelf"
        onClick={(e) => {
          if (isMacCtrlContextClick(e, isMac)) return;
          if (ctxMenu) setCtxMenu(null);
        }}
        onContextMenu={(e) => {
          if (isEditableContextTarget(e.target)) return;
          e.preventDefault();
        }}
      >
        {/* ROW 1 (44px): 3-Zone Bounded Strip — ZERO scroll, ZERO Select toggle, ZERO Main button (CD-10) */}
        <div className="qs-row1">
          <div className="qs-zones">
            {/* Zone A: Space Pill (CD-18) + All Anchor */}
            {spacesEnabled && (
              <button
                type="button"
                className={`qs-space-btn ${effectiveSpace}`}
                title={
                  workSafe
                    ? "Work Safe is on, so Personal clips are hidden"
                    : `Switch between Work, Personal and Both (${formatShortcut("Mod+`", os)})`
                }
                onClick={cycleSpace}
              >
                {workSafe ? (
                  <LockIcon size={11} />
                ) : (
                  <SpaceGlyph space={effectiveSpace} size={9} />
                )}
                <span>
                  {effectiveSpace === "work"
                    ? "Work"
                    : effectiveSpace === "personal"
                      ? "Personal"
                      : "Both"}
                </span>
                <ChevronDownIcon size={10} />
              </button>
            )}

            <button
              type="button"
              className={`qs-tab${activeTab === "all" ? " on" : ""}`}
              title={`Clips from every device (${isMac ? "⌃0" : "Alt+0"})`}
              onClick={() => selectTab("all")}
            >
              <span>All</span>
            </button>

            <span className="qs-vdiv" aria-hidden="true" />

            {/* Zone B: Bounded Device Tabs K=2..5 + Slot-K Replacement + Conditional +N */}
            {tabPlan.visible.map((dev, idx) => {
              const isSelected = activeTab === dev.device_id;
              const isEphemeral = tabPlan.activeEphemeral === dev.device_id;
              const tint = resolveDeviceTintColor(dev.color_slot);
              const shortcutHint = isMac ? `⌃${idx + 1}` : `Alt+${idx + 1}`;
              return (
                <button
                  key={dev.device_id}
                  type="button"
                  className={`qs-tab${isSelected ? " on" : ""}${isEphemeral ? " ephemeral" : ""}${
                    dragTargetDevId === dev.device_id ? " drag-target" : ""
                  }`}
                  title={`${dev.display_name} · ${dev.online ? "Online" : "Offline"} (${shortcutHint}) · Right-click for options`}
                  onClick={(e) => {
                    if (isMacCtrlContextClick(e, isMac)) {
                      e.stopPropagation();
                      return;
                    }
                    selectTab(dev.device_id);
                  }}
                  onContextMenu={(e) => handleDeviceContextMenu(e, dev)}
                  onDragOver={(e) => {
                    e.preventDefault();
                    setDragTargetDevId(dev.device_id);
                  }}
                  onDragLeave={() => {
                    if (dragTargetDevId === dev.device_id) setDragTargetDevId(null);
                  }}
                  onDrop={(e) => handleTabDrop(e, dev)}
                >
                  <span
                    style={{
                      color: tint,
                      opacity: dev.online ? 1 : 0.5,
                      display: "inline-flex",
                      flexShrink: 0,
                    }}
                  >
                    <PlatformIcon
                      platform={dev.platform}
                      active={isSelected}
                      size={13}
                      color={tint}
                    />
                  </span>
                  <span className={`dot${dev.online ? "" : " off"}`} aria-hidden="true" />
                  <span className="dev-lbl">{dev.display_name}</span>
                  {isEphemeral ? (
                    <span
                      role="button"
                      tabIndex={-1}
                      title="Keep this tab"
                      style={{ color: "var(--us-accent-fg)", display: "inline-flex" }}
                      onClick={(e) => {
                        if (isMacCtrlContextClick(e, isMac)) {
                          e.stopPropagation();
                          return;
                        }
                        e.stopPropagation();
                        void api
                          .setDeviceTabPref({ device_id: dev.device_id, is_pinned_tab: true })
                          .then(() => {
                            setEphemeralDevId(null);
                            showToast(`${dev.display_name} tab pinned`);
                            onRefresh?.();
                          }, failed("Couldn't pin this tab"));
                      }}
                    >
                      <PinIcon active size={11} />
                    </span>
                  ) : dev.is_pinned_tab ? (
                    <span style={{ color: "var(--ink-3)", display: "inline-flex" }}>
                      <PinIcon size={10} />
                    </span>
                  ) : null}
                </button>
              );
            })}

            {(tabPlan.overflow.length > 0 ||
              (tabState?.zero_clip_devices.length ?? 0) > 0 ||
              (tabState?.archived_devices.length ?? 0) > 0) && (
              <button
                type="button"
                className={`qs-tab${overflowOpen ? " on" : ""}`}
                aria-expanded={overflowOpen}
                title={`More devices (${formatShortcut("Mod+D", os)})`}
                onClick={() => {
                  setOverflowOpen((v) => !v);
                  setTypeMenuOpen(false);
                }}
              >
                <span className="mono" style={{ fontWeight: 650 }}>
                  +{Math.max(1, tabPlan.overflow.length + (tabState?.zero_clip_devices.length ?? 0))}
                </span>
                <ChevronDownIcon size={10} />
              </button>
            )}

            <span className="qs-vdiv" aria-hidden="true" />

            {/* Zone C: Pinned + Progressively Disclosed Team Inbox */}
            <button
              type="button"
              className={`qs-tab${activeTab === "pinned" ? " on" : ""}`}
              aria-label="Pinned"
              title={`Pinned clips (${formatShortcut("Mod+Shift+P", os)})`}
              onClick={() => selectTab("pinned")}
            >
              <PinIcon active={activeTab === "pinned"} size={12} />
              {!compactUtil && <span>Pinned</span>}
            </button>

            {showTeamTab && (
              <button
                type="button"
                className={`qs-tab team-tab${activeTab === "team" ? " on" : ""}`}
                aria-label={unreadTeamCount > 0 ? `Team Inbox, ${unreadTeamCount} waiting` : "Team Inbox"}
                title={`Team Inbox (${formatShortcut("Mod+Shift+I", os)})`}
                onClick={() => selectTab("team")}
              >
                <TeamDiamondMark size={10} />
                {!compactUtil && <span>Team Inbox</span>}
                {unreadTeamCount > 0 && <span className="badge-cnt">{unreadTeamCount}</span>}
              </button>
            )}
          </div>

          {/* Right Tools: Type-Anywhere Search + Type Filter ONLY (CD-10) */}
          <div className="qs-tools">
            <label className="qs-search">
              <SearchIcon size={12} color="var(--ink-3)" />
              {activeDeviceObj && (
                <span className="qs-scope-chip">
                  <span className="trunc">{activeDeviceObj.display_name}</span>
                  <button
                    type="button"
                    aria-label="Clear device filter"
                    style={{ color: "var(--ink-3)", lineHeight: 1 }}
                    onClick={(e) => {
                      e.preventDefault();
                      selectTab("all");
                    }}
                  >
                    ×
                  </button>
                </span>
              )}
              <input
                ref={searchInputRef}
                type="text"
                value={query}
                onChange={(e) => onQueryChange(e.target.value)}
                placeholder={activeDeviceObj ? "Search…" : "Search all…"}
                aria-label="Search Quick Shelf"
              />
              {isDeviceTab &&
                query.trim() &&
                visiblePersonalCards.length > 0 &&
                totalRemoteHitCount > 0 && (
                  <button
                    type="button"
                    className="btn xs"
                    style={{ height: 18, padding: "0 5px", fontSize: 12 }}
                    title="Also found matches on other devices"
                    onClick={(e) => {
                      e.preventDefault();
                      selectTab("all");
                    }}
                  >
                    All ({visiblePersonalCards.length + totalRemoteHitCount})
                  </button>
                )}
            </label>

            <button
              type="button"
              className={`btn sm icon-only${typeFilter !== "all" || typeMenuOpen ? " pri" : ""}`}
              title="Filter by content type"
              aria-label={typeFilter === "all" ? "Filter by content type" : `Showing ${TYPE_FILTER_OPTIONS.find(opt => opt.id === typeFilter)?.label}. Change filter`}
              aria-haspopup="menu"
              aria-expanded={typeMenuOpen}
              onClick={() => {
                setTypeMenuOpen((v) => !v);
                setOverflowOpen(false);
              }}
            >
              <FilterIcon active={typeFilter !== "all"} size={13} />
            </button>
          </div>
        </div>

        {/* Inside the drawer, because the window ends at its top edge. */}
        {typeMenuOpen && (
          <div className="dropdown-menu qs-type-menu" role="menu" aria-label="Content type">
            {TYPE_FILTER_OPTIONS.map((opt) => (
              <button
                key={opt.id}
                type="button"
                role="menuitemradio"
                aria-checked={typeFilter === opt.id}
                className={`dropdown-item${typeFilter === opt.id ? " on" : ""}`}
                onClick={() => {
                  setTypeFilter(opt.id);
                  setTypeMenuOpen(false);
                }}
              >
                <span>{opt.label}</span>
                {typeFilter === opt.id && <CheckIcon size={11} aria-hidden="true" />}
              </button>
            ))}
          </div>
        )}

        {/* ROW 2 (188px): Context-Adaptive 216x164px Card Rail (or Privacy Veil / Escape Rail) */}
        <div
          className="qs-row2"
          onContextMenu={(e) => {
            if (isEditableContextTarget(e.target)) return;
            e.preventDefault();
          }}
        >
          {activeTab === "team" ? (
            visibleTeamItems.length === 0 ? (
              <div className="qs-escape-rail">
                <div>
                  <div style={{ fontSize: 12.5, fontWeight: 620 }}>Nothing waiting in Team Inbox</div>
                  <div className="mono" style={{ fontSize: 12, color: "var(--ink-3)", marginTop: 2 }}>
                    Items your team sends you appear here, separate from your own clips.
                  </div>
                </div>
                <button type="button" className="btn sm" onClick={() => selectTab("all")}>
                  Show your clips
                </button>
              </div>
            ) : (
              visibleTeamItems.map(({ item, bundle }) => {
                const isRevealed = Boolean(revealedTeamIds[item.team_item_id]);
                const isShieldedPreview = item.marked_sensitive && !isRevealed;
                const isCtxTarget = resolvedTeamMenu?.item.team_item_id === item.team_item_id;
                return (
                  <article
                    key={item.team_item_id}
                    data-clip-id={item.team_item_id}
                    ref={(node) => {
                      if (node) teamCardRefs.current.set(item.team_item_id, node);
                      else teamCardRefs.current.delete(item.team_item_id);
                    }}
                    tabIndex={focusedId === item.team_item_id ? 0 : -1}
                    className={`qs-card${focusedId === item.team_item_id ? " focused" : ""}${
                      isCtxTarget ? " ctx-target" : ""
                    }`}
                    onFocus={() => setFocusedId(item.team_item_id)}
                    onContextMenu={(e) => openTeamContextMenuForPointer(e, item)}
                    onClick={(e) => {
                      if (isMacCtrlContextClick(e, isMac)) {
                        e.stopPropagation();
                        return;
                      }
                      setFocusedId(item.team_item_id);
                      copyTeamInboxItem(item);
                    }}
                  >
                    <div className="qs-card-hairline" style={{ background: "var(--sig-cyan)" }} />
                    <header className="qs-card-head">
                      <div style={{ display: "flex", alignItems: "center", gap: 5, minWidth: 0 }}>
                        <TeamDiamondMark size={9} />
                        <span className="caps trunc" style={{ color: "var(--sig-cyan)" }}>
                          {bundle.team_circle_name}
                        </span>
                      </div>
                      <span className="mono" style={{ fontSize: 12, color: "var(--ink-3)" }}>
                        {formatBytes(item.total_size_bytes)}
                      </span>
                    </header>
                    <div className="qs-card-body">
                      {isShieldedPreview ? (
                        <div
                          style={{
                            display: "flex",
                            flexDirection: "column",
                            alignItems: "flex-start",
                            gap: 5,
                            padding: "6px 8px",
                            borderRadius: 8,
                            background: "var(--sig-amber-sub)",
                            border: "1px solid var(--sig-amber-bdr)",
                          }}
                        >
                          <div
                            style={{
                              display: "flex",
                              alignItems: "center",
                              gap: 5,
                              fontSize: 12,
                              fontWeight: 620,
                              color: "var(--sig-amber)",
                            }}
                          >
                            <ShieldWarningIcon size={12} color="var(--sig-amber)" />
                            <span>Marked sensitive</span>
                          </div>
                          <span className="mono" style={{ fontSize: 12, color: "var(--ink-2)" }}>
                            Right-click to reveal
                          </span>
                        </div>
                      ) : (
                        <div
                          style={{
                            fontSize: 12,
                            fontWeight: 600,
                            display: "-webkit-box",
                            WebkitLineClamp: 3,
                            WebkitBoxOrient: "vertical",
                            overflow: "hidden",
                          }}
                        >
                          {item.file_name || item.preview_text}
                        </div>
                      )}
                    </div>
                    <footer className="qs-card-foot" style={{ fontSize: 12, color: "var(--ink-2)" }}>
                      <span className="trunc">{bundle.sender_display_name}</span>
                      <button
                        type="button"
                        className="btn xs cyan"
                        style={{ height: 18, fontSize: 12, padding: "0 5px" }}
                        disabled={isShieldedPreview || Boolean(item.promoted_paste_id)}
                        onClick={(e) => {
                          if (isMacCtrlContextClick(e, isMac)) {
                            e.stopPropagation();
                            return;
                          }
                          e.stopPropagation();
                          const targetSpace: SpaceId | null = spacesEnabled
                            ? effectiveSpace === "work"
                              ? "work"
                              : "personal"
                            : null;
                          void api.promoteTeamItem(item.team_item_id, targetSpace).then(() => {
                            showToast("Saved to your clips");
                            onRefresh?.();
                          }, failed("Couldn't save the team clip"));
                        }}
                      >
                        {item.promoted_paste_id ? "Saved" : "Save"}
                      </button>
                    </footer>
                  </article>
                );
              })
            )
          ) : visiblePersonalCards.length === 0 ? (
            <div className="qs-escape-rail">
              <div>
                <div style={{ fontSize: 12.5, fontWeight: 620 }}>
                  {activeDeviceObj
                    ? `No matching clips from ${activeDeviceObj.display_name}`
                    : query.trim()
                      ? "No clips match your search"
                      : activeTab === "pinned"
                        ? "No pinned clips yet"
                        : typeFilter === "all" ? "Nothing here yet" : `No ${TYPE_FILTER_OPTIONS.find(opt => opt.id === typeFilter)?.label.toLowerCase()} yet`}
                </div>
                <div className="mono" style={{ fontSize: 12, color: "var(--ink-3)", marginTop: 2 }}>
                  {isDeviceTab && totalRemoteHitCount > 0
                    ? `Found ${totalRemoteHitCount} clip${totalRemoteHitCount === 1 ? "" : "s"} on ${remoteHits
                        .slice(0, 2)
                        .map((h) => h.device_name)
                        .join(" and ")}. Press Tab to search every device.`
                    : query.trim() || typeFilter !== "all" ? "Clear the search or show every type." : "Copy something and it will show up here."}
                </div>
              </div>
              {isDeviceTab && totalRemoteHitCount > 0 ? (
                <button type="button" className="btn sm pri" onClick={() => selectTab("all")}>
                  <span>Search every device</span>
                  <span className="kbd" style={{ marginLeft: 3 }}>
                    Tab
                  </span>
                </button>
              ) : (
                <button
                  type="button"
                  className="btn sm"
                  onClick={() => {
                    onQueryChange("");
                    setTypeFilter("all");
                  }}
                >
                  Show all clips
                </button>
              )}
            </div>
          ) : (
            visiblePersonalCards.map((item, idx) => {
              const ordIdx = selectedIds.indexOf(item.id);
              const isSelected = ordIdx !== -1;
              const originDev = deviceById.get(item.origin_device_id);
              const originOnline = originDev ? originDev.online : true;
              const devTint = resolveDeviceTintColor(
                originDev ? originDev.color_slot : getDeviceTintSlot(item.origin_device_id),
              );
              const showTopHairline = !isDeviceTab;
              const isCtxTarget = resolvedClipMenu?.anchorItemId === item.id;
              const mark = receiptMark(computeDeliveryReceipt(item, peers));
              const title = clipDisplayTitle(item, otpMasking.isMasked(item.id));

              return (
                <article
                  key={item.id}
                  data-clip-id={item.id}
                  ref={(node) => {
                    if (node) cardRefs.current.set(item.id, node);
                    else cardRefs.current.delete(item.id);
                  }}
                  tabIndex={focusedId === item.id ? 0 : -1}
                  className={`qs-card${focusedId === item.id ? " focused" : ""}${
                    isSelected ? " selected" : ""
                  }${isCtxTarget ? " ctx-target" : ""}`}
                  aria-label={`${clipTypeLabel(item)}: ${title}`}
                  aria-current={focusedId === item.id ? "true" : undefined}
                  draggable
                  onFocus={() => setFocusedId(item.id)}
                  onDragStart={(e) => handleCardDragStart(e, item)}
                  onDragEnd={handleCardDragEnd}
                  onContextMenu={(e) => openClipContextMenuForPointer(e, item)}
                  onClick={(e) => {
                    if (isMacCtrlContextClick(e, isMac)) {
                      e.stopPropagation();
                      return;
                    }
                    if (isMultiSelectModifier(e, isMac) || e.shiftKey) {
                      toggleSelectId(item.id);
                      return;
                    }
                    setFocusedId(item.id);
                    const uncachedOffline =
                      needsAttachment(item) &&
                      !originOnline;
                    if (uncachedOffline) {
                      showToast(`Needs ${item.origin_device_name} online · ${formatBytes(item.total_size_bytes)}`);
                      return;
                    }
                    onPasteItem(item, { plainTextOnly: false, autoPaste: !e.altKey });
                  }}
                >
                  {showTopHairline && (
                    <div className="qs-card-hairline" style={{ background: devTint }} />
                  )}

                  <header className="qs-card-head">
                    <div style={{ display: "flex", alignItems: "center", gap: 5, minWidth: 0 }}>
                      <span
                        style={{
                          width: 6,
                          height: 6,
                          borderRadius: 99,
                          background: contentDotColor(item),
                          flexShrink: 0,
                        }}
                      />
                      <span className="caps trunc" style={{ color: "var(--ink-2)" }}>
                        {clipTypeLabel(item)}
                      </span>
                    </div>

                    <div style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0 }}>
                      <button
                        type="button"
                        className="btn xs icon-only"
                        style={{ width: 18, height: 18, border: "none", color: "var(--ink-3)" }}
                        title="Quick Look (Space)"
                        aria-label="Quick Look"
                        onClick={(e) => {
                          if (isMacCtrlContextClick(e, isMac)) {
                            e.stopPropagation();
                            return;
                          }
                          e.stopPropagation();
                          setQuickLookId(item.id);
                        }}
                      >
                        <EyeIcon size={11} />
                      </button>

                      {idx < 9 && modifierHeld && <span className="kbd qs-keycap">{idx + 1}</span>}

                      <button
                        type="button"
                        className={`qs-ord-chk qs-chk-wrap${isSelected ? " on" : ""}`}
                        title={`Select (${formatShortcut("Shift+Space", os)})`}
                        aria-label={`Select ${title}`}
                        aria-pressed={isSelected}
                        onClick={(e) => {
                          if (isMacCtrlContextClick(e, isMac)) {
                            e.stopPropagation();
                            return;
                          }
                          e.stopPropagation();
                          toggleSelectId(item.id);
                        }}
                      >
                        {isSelected ? ordIdx + 1 : ""}
                      </button>
                    </div>
                  </header>

                  <div className="qs-card-body">{renderCardBody(item, !originOnline)}</div>

                  <footer className="qs-card-foot" style={{ fontSize: 12, color: "var(--ink-2)" }}>
                    {isDeviceTab ? (
                      <>
                        <div style={{ display: "flex", alignItems: "center", gap: 4, minWidth: 0 }}>
                          <span className="trunc" style={{ color: "var(--ink-1)", fontWeight: 580 }}>
                            {item.source_app_name || "Clipboard"}
                          </span>
                          <span style={{ opacity: 0.4 }}>·</span>
                          <span className="mono" style={{ color: "var(--ink-3)" }}>
                            {formatTimeAgoShort(item.updated_ms, nowMs)}
                          </span>
                        </div>
                        <div style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0 }}>
                          <span className="mono" style={{ color: "var(--ink-3)" }}>
                            {clipSizeLabel(item)}
                          </span>
                          {mark && <span className={`row-mark ${mark.kind}`} title={mark.label} role="img" aria-label={mark.label}>{mark.glyph}</span>}
                        </div>
                      </>
                    ) : (
                      <>
                        <div style={{ display: "flex", alignItems: "center", gap: 5, minWidth: 0 }}>
                          <span
                            style={{
                              color: devTint,
                              opacity: originOnline ? 1 : 0.5,
                              display: "inline-flex",
                              flexShrink: 0,
                            }}
                          >
                            <PlatformIcon
                              platform={originDev?.platform || "Desktop"}
                              size={12}
                              color={devTint}
                            />
                          </span>
                          <span className={`dot${originOnline ? "" : " off"}`} style={{ width: 5, height: 5 }} />
                          <span className="trunc">{originDev?.display_name || item.origin_device_name}</span>
                        </div>
                        <div style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0 }}>
                          <span className="mono" style={{ color: "var(--ink-3)" }}>
                            {formatTimeAgoShort(item.updated_ms, nowMs)}
                          </span>
                          {mark && <span className={`row-mark ${mark.kind}`} title={mark.label} role="img" aria-label={mark.label}>{mark.glyph}</span>}
                        </div>
                      </>
                    )}
                  </footer>
                </article>
              );
            })
          )}
        </div>

        {/* ROW 3 (36px): CD-06 & CD-07 In-Place Footer Morph (ZERO height jump!) */}
        {selectedIds.length > 0 ? (
          <footer className="qs-row3 morph-sel" aria-label="Selected clips">
            <div style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0 }}>
              {footerMessage}
              <span className="dot accent" aria-hidden="true" />
              <span className="mono trunc" style={{ fontWeight: 660, color: "var(--ink-1)" }}>
                {selectedIds.length} selected · {selectionMeta.deviceCount} device
                {selectionMeta.deviceCount === 1 ? "" : "s"}
              </span>
              <button
                type="button"
                className="btn xs icon-only"
                title="Clear selection (Esc)"
                aria-label="Clear selection"
                onClick={() => setSelectedIds([])}
              >
                <CloseIcon size={10} />
              </button>
              {selectionMeta.secretCount > 0 && (
                <span
                  className="btn xs amb"
                  style={{ cursor: "default" }}
                  title="Left out when you send to a team, unless you add them there"
                >
                  <ShieldWarningIcon size={11} color="var(--sig-amber)" />
                  <span>
                    {selectionMeta.secretCount} may be sensitive
                  </span>
                </span>
              )}
            </div>

            <div style={{ display: "flex", alignItems: "center", gap: 5, flexShrink: 0 }}>
              {selectedIds.length >= 2 && (
                <button
                  type="button"
                  className="btn sm accent"
                  title={`Paste these one after another (${formatShortcut("Mod+Shift+E", os)})`}
                  onClick={handleLoadSelectionToStack}
                >
                  <LayersIcon active size={11} />
                  <span>Add to paste queue</span>
                  <span className="mono hide-sm" style={{ opacity: 0.75 }}>
                    {formatShortcut("Mod+Shift+E", os)}
                  </span>
                </button>
              )}

              <button
                type="button"
                className="btn sm"
                title="Pin or unpin selected clips"
                onClick={handleBatchPin}
              >
                <PinIcon size={11} />
                <span>{selectionMeta.items.every((it) => it.is_pinned) ? "Unpin" : "Pin"}</span>
              </button>

              <button
                type="button"
                className="btn sm rose"
                title="Delete selected clips"
                onClick={handleBatchDelete}
              >
                <TrashIcon size={11} />
                <span>Delete</span>
              </button>

              <button
                type="button"
                className="btn sm cyan-pri"
                title={`Send to people in your team (${formatShortcut("Mod+Shift+S", os)})`}
                onClick={handleShareToTeam}
              >
                <TeamDiamondMark size={10} />
                <span>Send to team…</span>
                <span className="mono hide-sm" style={{ opacity: 0.75 }}>
                  {formatShortcut("Mod+Shift+S", os)}
                </span>
              </button>
            </div>
          </footer>
        ) : (
          <footer className="qs-row3">
            <div style={{ display: "flex", alignItems: "center", gap: 7, color: "var(--ink-2)", minWidth: 0 }}>
              {footerMessage ?? (activeDeviceObj && !activeDeviceObj.online ? (
                <>
                  <span className="dot off" aria-hidden="true" />
                  <span className="mono trunc">
                    {activeDeviceObj.display_name} · Offline · {activeDeviceObj.total_clips} clips
                  </span>
                </>
              ) : (
                <>
                  <span className={`dot${otherDevices.online ? "" : " off"}`} aria-hidden="true" />
                  <span className="trunc">{otherDevices.label}</span>
                </>
              ))}
            </div>

            <div className="mono hide-md" style={{ color: "var(--ink-3)", fontSize: 12 }}>
              {pasteFooterHint} · {formatShortcut("Shift+Enter", os)} plain text · {formatShortcut("Mod+1", os)}–9 paste by number
            </div>

            <button
              type="button"
              className="btn xs"
              title={`Open in UniSync (${formatShortcut("Mod+O", os)})`}
              onClick={() => {
                if (activeTab === "team") {
                  escalateClipToMain(null);
                } else {
                  const focusedClip = focusedId ? itemById.get(focusedId) ?? null : null;
                  escalateClipToMain(focusedClip);
                }
              }}
            >
              <ArrowUpRightIcon size={11} />
              <span>Open UniSync</span>
            </button>
          </footer>
        )}
      </section>

      <ClipContextMenu
        open={Boolean(resolvedClipMenu)}
        anchor={resolvedClipMenu?.anchor ?? null}
        sections={resolvedClipMenu?.sections ?? []}
        header={resolvedClipMenu?.header ?? null}
        privacyVeil={privacyVeil}
        restoreFocusEl={resolvedClipMenu?.restoreFocusEl ?? null}
        initialFocus={resolvedClipMenu?.trigger === "keyboard" ? "first" : "menu"}
        onSelect={handleClipContextAction}
        onClose={() => setClipCtxMenu(null)}
      />

      <ClipContextMenu<TeamContextActionId>
        open={Boolean(resolvedTeamMenu)}
        anchor={resolvedTeamMenu?.anchor ?? null}
        sections={resolvedTeamMenu?.sections ?? []}
        header={resolvedTeamMenu?.header ?? null}
        privacyVeil={privacyVeil}
        restoreFocusEl={resolvedTeamMenu?.restoreFocusEl ?? null}
        initialFocus={resolvedTeamMenu?.trigger === "keyboard" ? "first" : "menu"}
        onSelect={handleTeamContextAction}
        onClose={() => setTeamCtxMenu(null)}
      />
    </div>
  );
}
