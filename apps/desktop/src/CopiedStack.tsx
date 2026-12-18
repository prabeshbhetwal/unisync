import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
} from "react";
import { api, getClipSpaceOverride } from "./api";
import {
  anchorFromElementRect,
  anchorFromPointer,
  buildClipContextMenuSections,
  getSafeContextMenuHeader,
  isContextMenuKeyboardShortcut,
  isEditableContextTarget,
  isMacCtrlContextClick,
  isMacPlatform,
  resolveContextMenuTarget,
  resolveFocusedClipId,
  type ClipContextActionId,
  type ClipContextMenuAnchor,
  type ContextMenuEntry,
} from "./clip-context-menu";
import { ClipContextMenu } from "./ClipContextMenu";
import { resolveClipSpace } from "./history";
import type { OverlayDeleteOptions } from "./QuickOverlayHost";
import {
  CheckIcon,
  CloseIcon,
  CodeIcon,
  CopyIcon,
  DocumentTextIcon,
  FileIcon,
  ImageIcon,
  LayersIcon,
  LinkIcon,
  LockIcon,
  MaximizeIcon,
  MoreHorizontalIcon,
  SearchIcon,
  ShieldKeyholeIcon,
  SpaceGlyph,
  UndoIcon,
} from "./icons";
import { computeOtpCountdown, formatOtpDisplay } from "./smart";
import type {
  DeviceTabDto,
  PasteItemDto,
  PasteStackStateDto,
  SpaceId,
  SpaceScope,
} from "./types";

const WORK_APP_HINTS = [
  "code",
  "vscode",
  "cursor",
  "slack",
  "linear",
  "figma",
  "notion",
  "terminal",
  "iterm",
  "warp",
  "jetbrains",
  "rustrover",
  "intellij",
  "xcode",
  "teams",
  "zoom",
  "jira",
];

const PERSONAL_APP_HINTS = [
  "whatsapp",
  "messages",
  "imessage",
  "telegram",
  "signal",
  "discord",
  "photos",
  "spotify",
  "music",
  "notes",
];

function inferAppSpace(
  appName?: string | null,
  appId?: string | null,
  fallbackScope: SpaceScope = "personal",
): SpaceId {
  const hay = `${appName || ""} ${appId || ""}`.toLowerCase();
  if (hay.trim()) {
    if (WORK_APP_HINTS.some((w) => hay.includes(w))) return "work";
    if (PERSONAL_APP_HINTS.some((p) => hay.includes(p))) return "personal";
  }
  return fallbackScope === "work" ? "work" : "personal";
}

function effectiveItemSpace(item: PasteItemDto): SpaceId {
  const override = getClipSpaceOverride(item.id);
  if (override) return override.space_id;
  return item.space_id ?? "personal";
}

function formatBytesCompact(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
}

function formatTimeShort(ms: number, nowMs: number): string {
  const sec = Math.max(0, Math.floor((nowMs - ms) / 1000));
  if (sec < 60) return "now";
  if (sec < 3600) return `${Math.floor(sec / 60)}m`;
  if (sec < 86400) return `${Math.floor(sec / 3600)}h`;
  return `${Math.floor(sec / 86400)}d`;
}

function countStrippedUtms(urlStr: string): { host: string; stripped: number } {
  try {
    const url = new URL(urlStr.trim());
    let stripped = 0;
    for (const key of url.searchParams.keys()) {
      if (/^(utm_|fbclid|gclid|mc_|ref_src|igshid)/i.test(key)) stripped++;
    }
    return { host: url.hostname.replace(/^www\./, ""), stripped };
  } catch {
    return { host: urlStr.trim().slice(0, 32), stripped: 0 };
  }
}

function shortCodeLang(lang: string | null): string {
  if (!lang) return "CODE";
  const l = lang.toLowerCase();
  if (l.includes("typescript") || l === "ts") return "TS";
  if (l.includes("javascript") || l === "js") return "JS";
  if (l.includes("rust") || l === "rs") return "RS";
  if (l.includes("python") || l === "py") return "PY";
  if (l.includes("json")) return "JSON";
  if (l.includes("sql")) return "SQL";
  if (l.includes("bash") || l.includes("shell") || l === "sh") return "SH";
  return lang.slice(0, 4).toUpperCase();
}

function matchesStackSearch(item: PasteItemDto, rawQuery: string): boolean {
  const trimmed = rawQuery.trim().toLowerCase();
  if (!trimmed) return true;
  const tokens = trimmed.split(/\s+/).filter(Boolean);
  for (const tok of tokens) {
    if (tok.startsWith("@")) {
      const needle = tok.slice(1);
      if (needle && !item.origin_device_name.toLowerCase().includes(needle)) return false;
      continue;
    }
    if (tok.startsWith("#")) {
      const kind = tok.slice(1);
      if (!kind) continue;
      if (kind === "otp" || kind === "2fa") {
        if (!item.otp_info) return false;
      } else if (kind === "img" || kind === "image" || kind === "media") {
        if (item.primary_type !== "Image") return false;
      } else if (kind === "code" || kind === "jwt") {
        if (!item.is_code_snippet) return false;
      } else if (kind === "link" || kind === "url") {
        if (item.primary_type !== "Url") return false;
      } else if (kind === "file" || kind === "pdf") {
        if (item.primary_type !== "File") return false;
      } else if (kind === "color" || kind === "hex") {
        if (item.primary_type !== "Color") return false;
      } else if (kind === "pin" || kind === "pinned") {
        if (!item.is_pinned) return false;
      } else if (!item.tags.some((t) => t.toLowerCase().includes(kind))) {
        return false;
      }
      continue;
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
    if (!hay.includes(tok)) return false;
  }
  return true;
}

interface CopiedStackContextMenuState {
  itemId: string;
  anchorItemId: string;
  anchor: ClipContextMenuAnchor;
  trigger: "pointer" | "keyboard";
  restoreFocusEl: HTMLElement | null;
}

interface CopiedStackToastState {
  title: string;
  detail?: string;
  actionLabel?: string;
  onAction?: () => void;
}

export interface CopiedStackProps {
  /** Personal Circle clips ONLY (CD-14: strict zero Team Inbox wall). */
  items: PasteItemDto[];
  activeOtps: PasteItemDto[];
  devices: DeviceTabDto[];
  pasteStack: PasteStackStateDto;
  onPasteStackChange: (next: PasteStackStateDto) => void;
  query: string;
  onQueryChange: (q: string) => void;
  activeDeviceId: string | null; // null = All, "__pinned__" = Pinned, or device_id
  onActiveDeviceChange: (deviceId: string | null) => void;
  spacesEnabled: boolean;
  defaultSpaceScope: SpaceScope;
  workSafe: boolean;
  privacyVeil: boolean;
  onUnveil?: () => void;
  targetAppName?: string | null;
  targetAppId?: string | null;
  targetIsElevated?: boolean;
  canAutoPaste?: boolean;
  peekSide?: "right" | "left";
  bareDigitsFastPaste?: boolean;
  isDeleteConfirmOpen?: boolean;
  onPasteItem: (item: PasteItemDto, opts: { plainTextOnly: boolean; autoPaste: boolean }) => void;
  onPinItem: (itemId: string, pinned: boolean) => void;
  onDeleteItem: (itemId: string) => void;
  onDeleteItems?: (items: PasteItemDto[], options?: OverlayDeleteOptions) => void;
  onSwitchToShelf: () => void;
  onEscalateMain: (itemId?: string) => void;
  onDismiss: () => void;
  onRefresh?: () => void;
}

export function CopiedStack({
  items,
  activeOtps,
  devices,
  pasteStack,
  onPasteStackChange,
  query,
  onQueryChange,
  activeDeviceId,
  onActiveDeviceChange,
  spacesEnabled,
  defaultSpaceScope,
  workSafe,
  privacyVeil,
  onUnveil,
  targetAppName = null,
  targetAppId = null,
  targetIsElevated = false,
  canAutoPaste = true,
  peekSide = "right",
  bareDigitsFastPaste = false,
  isDeleteConfirmOpen = false,
  onPasteItem,
  onPinItem,
  onDeleteItem,
  onDeleteItems,
  onSwitchToShelf,
  onEscalateMain,
  onDismiss,
  onRefresh,
}: CopiedStackProps) {
  const [focusIdx, setFocusIdx] = useState(0);
  const [peekOpen, setPeekOpen] = useState(false);
  const [peekOtherSpace, setPeekOtherSpace] = useState(false);
  const [joinMenuOpen, setJoinMenuOpen] = useState(false);
  const [copiedOcr, setCopiedOcr] = useState(false);
  const [toast, setToast] = useState<CopiedStackToastState | null>(null);
  const [clipCtxMenu, setClipCtxMenu] = useState<CopiedStackContextMenuState | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const searchInputRef = useRef<HTMLInputElement>(null);
  const stackRef = useRef<HTMLElement>(null);
  const rowRefs = useRef<Map<string, HTMLDivElement>>(new Map());
  const ocrTimer = useRef(0);
  const toastTimer = useRef(0);
  const privacyVeilRef = useRef(privacyVeil);
  privacyVeilRef.current = privacyVeil;

  const isMac = useMemo(() => isMacPlatform(), []);
  const modSymbol = isMac ? "⌘" : "Ctrl+";

  const showToast = useCallback(
    (
      title: string,
      opts?: { detail?: string; actionLabel?: string; onAction?: () => void },
    ) => {
      const veiled = privacyVeilRef.current;
      setToast({
        title,
        detail: veiled ? undefined : opts?.detail,
        actionLabel: veiled ? undefined : opts?.actionLabel,
        onAction: veiled ? undefined : opts?.onAction,
      });
      window.clearTimeout(toastTimer.current);
      toastTimer.current = window.setTimeout(() => setToast(null), 2600);
    },
    [],
  );

  // 1Hz live countdown for active 2FA Slot-1 OTP
  useEffect(() => {
    const hasOtp = activeOtps.length > 0 || items.some((i) => Boolean(i.otp_info));
    if (!hasOtp) return;
    const t = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, [activeOtps.length, items]);

  useEffect(
    () => () => {
      window.clearTimeout(ocrTimer.current);
      window.clearTimeout(toastTimer.current);
    },
    [],
  );

  // Auto-scope Space from foreground app (CD-18)
  const nativeSpace: SpaceId = useMemo(
    () => (workSafe ? "work" : inferAppSpace(targetAppName, targetAppId, defaultSpaceScope)),
    [workSafe, targetAppName, targetAppId, defaultSpaceScope],
  );
  const effectiveSpace: SpaceId = useMemo(() => {
    if (workSafe) return "work";
    if (!peekOtherSpace) return nativeSpace;
    return nativeSpace === "work" ? "personal" : "work";
  }, [workSafe, peekOtherSpace, nativeSpace]);

  // Reset cross-space peek when workSafe activates
  useEffect(() => {
    if (workSafe && peekOtherSpace) setPeekOtherSpace(false);
  }, [workSafe, peekOtherSpace]);

  // Device cycle list: All -> top 5 Personal devices -> Pinned (CD-14: zero Team!)
  const cycleOptions = useMemo(() => {
    const topFive = devices.slice(0, 5).map((d) => ({ id: d.device_id, label: d.display_name }));
    return [
      { id: null as string | null, label: "All" },
      ...topFive,
      { id: "__pinned__", label: "Pinned" },
    ];
  }, [devices]);

  const activeCycleOpt = useMemo(() => {
    return cycleOptions.find((o) => o.id === activeDeviceId) ?? cycleOptions[0];
  }, [cycleOptions, activeDeviceId]);

  const cycleDevice = useCallback(
    (dir: 1 | -1) => {
      const idx = cycleOptions.findIndex((o) => o.id === activeCycleOpt.id);
      const next = cycleOptions[(idx + dir + cycleOptions.length) % cycleOptions.length];
      onActiveDeviceChange(next.id);
      setFocusIdx(0);
    },
    [cycleOptions, activeCycleOpt.id, onActiveDeviceChange],
  );

  // Merge active unexpired OTPs into personal clip pool so Slot 1 is always fresh (CD-14)
  const personalPool = useMemo(() => {
    const map = new Map<string, PasteItemDto>();
    for (const otp of activeOtps) {
      if (!otp.expires_at_ms || otp.expires_at_ms > nowMs) {
        map.set(otp.id, otp);
      }
    }
    for (const item of items) {
      if (!map.has(item.id)) map.set(item.id, item);
    }
    return Array.from(map.values());
  }, [activeOtps, items, nowMs]);

  // Masked Personal 2FA Bridge Chip detection (CD-18: suppressed under Work Safe!)
  const hiddenPersonalOtpCount = useMemo(() => {
    if (!spacesEnabled || workSafe || effectiveSpace !== "work") return 0;
    return personalPool.filter(
      (it) =>
        Boolean(it.otp_info) &&
        (!it.expires_at_ms || it.expires_at_ms > nowMs) &&
        effectiveItemSpace(it) === "personal",
    ).length;
  }, [spacesEnabled, workSafe, effectiveSpace, personalPool, nowMs]);

  // Filtered 8 rows with active unexpired 2FA auto-pinned to Slot 1 (CD-14)
  const visibleRows = useMemo(() => {
    let list = personalPool;
    if (spacesEnabled) {
      list = list.filter((it) => effectiveItemSpace(it) === effectiveSpace);
    }
    if (activeCycleOpt.id === "__pinned__") {
      list = list.filter((it) => it.is_pinned);
    } else if (activeCycleOpt.id) {
      list = list.filter((it) => it.origin_device_id === activeCycleOpt.id);
    }
    if (query.trim()) {
      list = list.filter((it) => matchesStackSearch(it, query));
    }

    // Sort chronologically, then auto-pin freshest unexpired 2FA OTP to Slot 1
    const sorted = [...list].sort((a, b) => b.updated_ms - a.updated_ms);
    const otpIdx = sorted.findIndex(
      (it) => Boolean(it.otp_info) && (!it.expires_at_ms || it.expires_at_ms > nowMs),
    );
    if (otpIdx > 0) {
      const [otp] = sorted.splice(otpIdx, 1);
      sorted.unshift(otp);
    }
    return sorted.slice(0, 8);
  }, [personalPool, spacesEnabled, effectiveSpace, activeCycleOpt.id, query, nowMs]);

  const safeFocusIdx = visibleRows.length > 0 ? Math.min(focusIdx, visibleRows.length - 1) : 0;
  const focusedItem = visibleRows[safeFocusIdx] ?? null;

  // Execute paste + auto-revert Cross-Space Peek (CD-18)
  const triggerPaste = useCallback(
    (item: PasteItemDto, opts: { plainTextOnly: boolean; autoPaste: boolean }) => {
      onPasteItem(item, opts);
      if (peekOtherSpace) {
        setPeekOtherSpace(false);
      }
    },
    [onPasteItem, peekOtherSpace],
  );

  // Toggle enqueue / dequeue for Paste Stack (⌘E, auto-arms per CD-04)
  const toggleEnqueue = useCallback(
    (item: PasteItemDto) => {
      const exists = pasteStack.items.some((q) => q.item_id === item.id);
      if (exists) {
        void api.dequeuePasteStack(item.id).then(onPasteStackChange);
      } else {
        void api
          .enqueuePasteStack(item.id, {
            preview_text: item.file_name || item.preview_text,
            primary_type: item.primary_type,
            origin_device_name: item.origin_device_name,
            is_otp: Boolean(item.otp_info),
            expires_at_ms: item.expires_at_ms ?? null,
          })
          .then(onPasteStackChange);
      }
    },
    [pasteStack.items, onPasteStackChange],
  );

  const toggleArmStack = useCallback(() => {
    if (pasteStack.armed || pasteStack.items.length > 0) {
      void api.clearPasteStack().then(onPasteStackChange);
    } else {
      void api.armPasteStack(true).then(onPasteStackChange);
    }
  }, [pasteStack.armed, pasteStack.items.length, onPasteStackChange]);

  const flipQueueMode = useCallback(() => {
    const nextMode = pasteStack.mode === "fifo" ? "lifo" : "fifo";
    void api.setPasteStackMode(nextMode).then(onPasteStackChange);
  }, [pasteStack.mode, onPasteStackChange]);

  const popNext = useCallback(() => {
    void api.pasteStackNext(false).then(({ state }) => onPasteStackChange(state));
  }, [onPasteStackChange]);

  const pasteAllJoined = useCallback(
    (sep: string) => {
      const ordered =
        pasteStack.mode === "fifo" ? pasteStack.items : [...pasteStack.items].reverse();
      const joined = ordered.map((q) => q.preview_text).join(sep);
      void api.copyValue(joined, null).then(() => api.clearPasteStack().then(onPasteStackChange));
      setJoinMenuOpen(false);
    },
    [pasteStack.items, pasteStack.mode, onPasteStackChange],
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

  const effectiveCanAutoPaste = canAutoPaste && !targetIsElevated;

  // Live derived context menu state for targeted stack row
  const resolvedClipMenu = useMemo(() => {
    if (!clipCtxMenu || privacyVeil) return null;
    const itemIndex = visibleRows.findIndex((row) => row.id === clipCtxMenu.itemId);
    if (itemIndex < 0) return null;
    const item = visibleRows[itemIndex];
    const header = getSafeContextMenuHeader([item]);
    const inPasteStack = pasteStack.items.some((q) => q.item_id === item.id);
    const sections = buildClipContextMenuSections({
      mode: "single",
      items: [item],
      primaryItem: item,
      surface: "copied-stack",
      capabilities: {
        nativeClipboard: effectiveCanAutoPaste,
        canAutoPaste: effectiveCanAutoPaste,
        canToggleOtpMask: false,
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
        canSequentialPaste: false,
        spacesEnabled,
        workSafe,
        canQuickLook: true,
        canOpenInMain: true,
        canDeliveryProof: false,
        canSelectToggle: false,
        isSelected: false,
        canTeamDispatch: true,
        canClearSelection: false,
        canOpenActionUrl: true,
        isMac,
      },
    });
    if (sections.length === 0) return null;
    return {
      item,
      itemIndex,
      anchorItemId: clipCtxMenu.anchorItemId,
      anchor: clipCtxMenu.anchor,
      trigger: clipCtxMenu.trigger,
      restoreFocusEl: clipCtxMenu.restoreFocusEl,
      header,
      sections,
    };
  }, [
    clipCtxMenu,
    privacyVeil,
    visibleRows,
    pasteStack.items,
    effectiveCanAutoPaste,
    spacesEnabled,
    workSafe,
    isMac,
  ]);

  // Close menus/peek/toasts immediately if Privacy Veil engages or targeted row disappears
  useEffect(() => {
    if (privacyVeil) {
      setClipCtxMenu(null);
      setJoinMenuOpen(false);
      setPeekOpen(false);
      setToast(null);
      window.clearTimeout(toastTimer.current);
    }
  }, [privacyVeil]);

  useEffect(() => {
    if (clipCtxMenu && !resolvedClipMenu) {
      setClipCtxMenu(null);
    }
  }, [clipCtxMenu, resolvedClipMenu]);

  const escalateClipToMain = useCallback(
    (item?: PasteItemDto | null) => {
      if (item && workSafe && resolveClipSpace(item) !== "work") {
        showToast("Work Safe is ON · Personal Space locked");
        return;
      }
      onEscalateMain(item?.id);
    },
    [workSafe, showToast, onEscalateMain],
  );

  const openRowContextMenu = useCallback(
    (e: ReactMouseEvent<HTMLDivElement>, item: PasteItemDto, rowIdx: number) => {
      e.preventDefault();
      e.stopPropagation();
      if (privacyVeil) return;
      const resolved = resolveContextMenuTarget({
        clickedId: item.id,
        activeId: focusedItem?.id ?? null,
        selectedIds: [],
        visibleItems: visibleRows,
        trigger: "pointer",
      });
      if (!resolved) return;

      setJoinMenuOpen(false);
      setFocusIdx(rowIdx);
      const rowEl = rowRefs.current.get(resolved.anchorItemId) ?? e.currentTarget;
      setClipCtxMenu({
        itemId: resolved.primaryItem.id,
        anchorItemId: resolved.anchorItemId,
        anchor: anchorFromPointer(e.clientX, e.clientY),
        trigger: "pointer",
        restoreFocusEl: rowEl,
      });
    },
    [privacyVeil, focusedItem?.id, visibleRows],
  );

  const handleClipContextAction = useCallback(
    (entry: ContextMenuEntry<ClipContextActionId>) => {
      if (!resolvedClipMenu) return;
      const { item, itemIndex, restoreFocusEl } = resolvedClipMenu;

      switch (entry.id) {
        case "paste-otp":
          triggerPaste(item, { plainTextOnly: false, autoPaste: true });
          break;
        case "copy-otp":
          triggerPaste(item, { plainTextOnly: false, autoPaste: false });
          break;
        case "toggle-otp-mask":
          break;
        case "burn-otp":
          void api.consumeOtp(item.id, true).then(
            () => {
              showToast("Verification code burned");
              onRefresh?.();
            },
            () => showToast("Couldn't burn verification code"),
          );
          break;
        case "dismiss-otp":
          void api.dismissOtp(item.id, false).then(
            () => {
              showToast("Dismissed verification code");
              onRefresh?.();
            },
            () => showToast("Couldn't dismiss verification code"),
          );
          break;
        case "dismiss-otp-suppress":
          void api.dismissOtp(item.id, true).then(
            () => {
              showToast("Dismissed and muted sender");
              onRefresh?.();
            },
            () => showToast("Couldn't dismiss verification code"),
          );
          break;
        case "copy":
          triggerPaste(item, { plainTextOnly: false, autoPaste: false });
          break;
        case "auto-paste":
          triggerPaste(item, { plainTextOnly: false, autoPaste: true });
          break;
        case "copy-plain":
          triggerPaste(item, { plainTextOnly: true, autoPaste: false });
          break;
        case "paste-plain":
          triggerPaste(item, { plainTextOnly: true, autoPaste: true });
          break;
        case "open-link":
          void api.openLink(item.id).then(
            () => onDismiss(),
            () => showToast("Couldn't open link"),
          );
          break;
        case "copy-clean-url":
          void api.copyValue(entry.meta?.copyValue ?? item.preview_text, null).then(
            () => showToast("Copied clean link"),
            () => showToast("Couldn't copy link"),
          );
          break;
        case "copy-markdown-link":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied Markdown link"),
              () => showToast("Couldn't copy link"),
            );
          }
          break;
        case "view-image":
          setFocusIdx(itemIndex);
          setPeekOpen(true);
          break;
        case "run-ocr":
          void api.runOcr(item.id, false).then(
            () => {
              showToast("Extracted text from image");
              onRefresh?.();
            },
            () => showToast("Couldn't extract text"),
          );
          break;
        case "copy-ocr":
          if (item.ocr_text) {
            void api.copyValue(item.ocr_text, null).then(
              () => showToast("Copied extracted text"),
              () => showToast("Couldn't copy extracted text"),
            );
          }
          break;
        case "keep-offline":
          void api.keepClipboardItemOffline(item.id).then(
            () => {
              showToast("Kept offline");
              onRefresh?.();
            },
            () => showToast("Couldn't keep offline"),
          );
          break;
        case "open-file":
          void api.fileItemAction(item.id, "open").then(
            () => onDismiss(),
            () => showToast("Couldn't open file"),
          );
          break;
        case "download-file":
          void api.fileItemAction(item.id, "download").then(
            (savedPath) => {
              const veiled = privacyVeilRef.current;
              showToast(
                "Saved to Downloads",
                !veiled && savedPath
                  ? {
                      detail: savedPath,
                      actionLabel: isMac ? "Reveal" : "Show",
                      onAction: () => {
                        void api
                          .revealPath(savedPath)
                          .catch(() => showToast("Couldn't reveal file"));
                      },
                    }
                  : undefined,
              );
              onRefresh?.();
            },
            () => showToast("Couldn't download file"),
          );
          break;
        case "copy-color-hex":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied HEX"),
              () => showToast("Couldn't copy color"),
            );
          }
          break;
        case "copy-color-rgb":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied RGB"),
              () => showToast("Couldn't copy color"),
            );
          }
          break;
        case "copy-color-oklch":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied OKLCH"),
              () => showToast("Couldn't copy color"),
            );
          }
          break;
        case "copy-json-pretty":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied formatted JSON"),
              () => showToast("Couldn't copy JSON"),
            );
          }
          break;
        case "copy-json-minify":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied minified JSON"),
              () => showToast("Couldn't copy JSON"),
            );
          }
          break;
        case "toggle-jwt-decode":
          break;
        case "copy-jwt-claims":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied JWT claims"),
              () => showToast("Couldn't copy JWT claims"),
            );
          }
          break;
        case "copy-code-fence":
          if (entry.meta?.copyValue) {
            void api.copyValue(entry.meta.copyValue, null).then(
              () => showToast("Copied Markdown fence"),
              () => showToast("Couldn't copy code"),
            );
          }
          break;
        case "open-entity-action":
          if (entry.meta?.actionUrl) {
            void api.openActionUrl(entry.meta.actionUrl).then(
              () => onDismiss(),
              () => showToast("Couldn't open action"),
            );
          }
          break;
        case "toggle-plain-diff":
        case "edit-text":
        case "delivery-proof":
        case "toggle-select":
          break;
        case "toggle-pin":
          onPinItem(item.id, !item.is_pinned);
          showToast(item.is_pinned ? "Unpinned clip" : "Pinned clip");
          break;
        case "toggle-paste-stack": {
          const alreadyInStack = pasteStack.items.some((q) => q.item_id === item.id);
          toggleEnqueue(item);
          showToast(alreadyInStack ? "Removed from Paste Stack" : "Added to Paste Stack");
          break;
        }
        case "move-space-work":
          void api.setClipSpace(item.id, "work").then(
            () => {
              showToast("Moved to Work Space");
              onRefresh?.();
            },
            () => showToast("Couldn't move clip"),
          );
          break;
        case "move-space-personal":
          if (!workSafe) {
            void api.setClipSpace(item.id, "personal").then(
              () => {
                showToast("Moved to Personal Space");
                onRefresh?.();
              },
              () => showToast("Couldn't move clip"),
            );
          }
          break;
        case "bridge-space-once":
          if (!workSafe) {
            const targetSpace: SpaceId =
              entry.meta?.targetSpace ?? (resolveClipSpace(item) === "work" ? "personal" : "work");
            void api.bridgeClipOnce(item.id, targetSpace, 900).then(
              () => {
                showToast(
                  targetSpace === "work" ? "Bridged to Work (15m)" : "Bridged to Personal (15m)",
                );
                onRefresh?.();
              },
              () => showToast("Couldn't bridge clip"),
            );
          }
          break;
        case "quick-look":
          setFocusIdx(itemIndex);
          setPeekOpen(true);
          break;
        case "open-in-main":
          escalateClipToMain(item);
          break;
        case "team-dispatch":
          void api.openTeamDispatchWithItems([item.id]).then(
            () => onDismiss(),
            () => showToast("Couldn't open Team Dispatch"),
          );
          break;
        case "remove":
          handleRequestDelete([item], { restoreFocusEl });
          break;
        case "load-paste-stack":
        case "paste-sequential":
        case "batch-pin":
        case "batch-unpin":
        case "batch-move-work":
        case "batch-move-personal":
        case "batch-team-dispatch":
        case "clear-selection":
        case "batch-remove":
          break;
        default: {
          const _exhaustive: never = entry.id;
          return _exhaustive;
        }
      }
    },
    [
      resolvedClipMenu,
      triggerPaste,
      showToast,
      onRefresh,
      onDismiss,
      onPinItem,
      pasteStack.items,
      toggleEnqueue,
      workSafe,
      isMac,
      escalateClipToMain,
      handleRequestDelete,
    ],
  );

  // Strict Type-Anywhere + Conflict-Free Keyboard Contract (CD-03, CD-04, CD-18)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      // Guard global shortcuts, CD-03 Type-Anywhere, and Escape dismissal while a context menu or confirm dialog is open
      if (clipCtxMenu || isDeleteConfirmOpen) {
        return;
      }

      const mod = e.metaKey || e.ctrlKey;
      const lower = e.key.toLowerCase();
      const inInput =
        document.activeElement instanceof HTMLInputElement ||
        document.activeElement instanceof HTMLTextAreaElement;

      // Keyboard context-menu invocation (Shift+F10 / ContextMenu) on focused row
      if (isContextMenuKeyboardShortcut(e)) {
        if (
          privacyVeil ||
          isEditableContextTarget(e.target) ||
          isEditableContextTarget(document.activeElement)
        ) {
          return;
        }
        const focusedRowId = resolveFocusedClipId(e.target, document.activeElement);
        const resolved = resolveContextMenuTarget({
          focusedId: focusedRowId,
          activeId: focusedItem?.id ?? null,
          selectedIds: [],
          visibleItems: visibleRows,
          trigger: "keyboard",
        });
        if (resolved) {
          e.preventDefault();
          const rowEl = rowRefs.current.get(resolved.anchorItemId) ?? null;
          const restoreFocusEl =
            e.target instanceof HTMLElement && rowEl?.contains(e.target)
              ? e.target
              : document.activeElement instanceof HTMLElement &&
                  rowEl?.contains(document.activeElement)
                ? document.activeElement
                : rowEl;
          const anchor = rowEl
            ? anchorFromElementRect(rowEl.getBoundingClientRect())
            : stackRef.current
              ? anchorFromElementRect(stackRef.current.getBoundingClientRect())
              : anchorFromPointer(16, 60);
          setJoinMenuOpen(false);
          setClipCtxMenu({
            itemId: resolved.primaryItem.id,
            anchorItemId: resolved.anchorItemId,
            anchor,
            trigger: "keyboard",
            restoreFocusEl,
          });
        }
        return;
      }

      // Focus search input cleanly with ⌘K / ⌘F / Ctrl+K / Ctrl+F
      if (mod && !e.shiftKey && !e.altKey && (lower === "k" || lower === "f")) {
        e.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
        return;
      }

      // CD-18: ⌘` / Ctrl+` Cross-Space Peek
      if (mod && (e.key === "`" || e.code === "Backquote")) {
        e.preventDefault();
        if (spacesEnabled && !workSafe) {
          setPeekOtherSpace((v) => !v);
          setFocusIdx(0);
        }
        return;
      }

      // <4ms Surface Swap to Quick Shelf: ⌘⇧V (mac) / Ctrl+Shift+V (Win) / Super+Shift+V (Lin)
      if ((mod || e.metaKey) && e.shiftKey && lower === "v" && !e.altKey) {
        // Note: on macOS Ctrl+Shift+V is Paste Next when queue is active; Cmd+Shift+V swaps to Shelf
        if (isMac && e.ctrlKey && !e.metaKey && pasteStack.items.length > 0) {
          e.preventDefault();
          popNext();
          return;
        }
        e.preventDefault();
        onSwitchToShelf();
        return;
      }

      // Paste Next (Win/Lin: Ctrl+Alt+Shift+V)
      if (e.ctrlKey && e.altKey && e.shiftKey && lower === "v" && pasteStack.items.length > 0) {
        e.preventDefault();
        popNext();
        return;
      }

      // Escalate to Main Split: ⌘O / Ctrl+O
      if (mod && !e.shiftKey && lower === "o") {
        e.preventDefault();
        escalateClipToMain(focusedItem);
        return;
      }

      // CD-04: ⌘⇧E Arm/Disarm Paste Stack; ⌘E Enqueue/Dequeue focused item
      if (mod && e.shiftKey && lower === "e") {
        e.preventDefault();
        toggleArmStack();
        return;
      }
      if (mod && !e.shiftKey && lower === "e") {
        e.preventDefault();
        if (focusedItem) toggleEnqueue(focusedItem);
        return;
      }

      // CD-04: ⌘S flip FIFO/LIFO when Paste Stack active
      if (mod && !e.shiftKey && lower === "s" && (pasteStack.armed || pasteStack.items.length > 0)) {
        e.preventDefault();
        flipQueueMode();
        return;
      }

      // Pin (⌘P) & Delete (⌘Backspace)
      if (mod && !e.shiftKey && lower === "p" && focusedItem) {
        e.preventDefault();
        onPinItem(focusedItem.id, !focusedItem.is_pinned);
        return;
      }
      if (mod && e.key === "Backspace" && focusedItem) {
        e.preventDefault();
        handleRequestDelete([focusedItem], {
          restoreFocusEl: rowRefs.current.get(focusedItem.id) ?? null,
        });
        return;
      }

      // Mini-Peek: ⌘Y or Ctrl+Space (always works even when searching)
      if ((mod && lower === "y") || (e.ctrlKey && e.key === " ")) {
        e.preventDefault();
        setPeekOpen((v) => !v);
        return;
      }

      // Fast-Paste ⌘1–9 / Ctrl+1–9 (CD-03)
      if (mod && /^[1-9]$/.test(e.key)) {
        const target = visibleRows[Number(e.key) - 1];
        if (target) {
          e.preventDefault();
          triggerPaste(target, { plainTextOnly: e.shiftKey, autoPaste: !e.altKey });
        }
        return;
      }

      // Optional bare 1–9 opt-in when search is empty (requires '/' to type digits)
      if (
        bareDigitsFastPaste &&
        !mod &&
        !e.altKey &&
        !e.shiftKey &&
        !query &&
        /^[1-9]$/.test(e.key)
      ) {
        const target = visibleRows[Number(e.key) - 1];
        if (target) {
          e.preventDefault();
          triggerPaste(target, { plainTextOnly: false, autoPaste: true });
        }
        return;
      }

      // Arrow navigation & Enter paste (transfers DOM focus between search input and .stack-row)
      const focusRowByIndex = (nextIdx: number) => {
        setFocusIdx(nextIdx);
        const nextRowItem = visibleRows[nextIdx];
        if (!nextRowItem) return;
        const rowEl = rowRefs.current.get(nextRowItem.id);
        if (rowEl && typeof rowEl.focus === "function") {
          try {
            rowEl.focus({ preventScroll: false });
          } catch {
            rowEl.focus();
          }
          rowEl.scrollIntoView?.({ block: "nearest" });
        }
      };

      if (e.key === "ArrowDown") {
        e.preventDefault();
        if (visibleRows.length > 0) {
          focusRowByIndex((safeFocusIdx + 1) % visibleRows.length);
        }
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        if (visibleRows.length > 0) {
          if (!inInput && safeFocusIdx === 0 && searchInputRef.current) {
            searchInputRef.current.focus();
            return;
          }
          focusRowByIndex((safeFocusIdx - 1 + visibleRows.length) % visibleRows.length);
        }
        return;
      }
      if (e.key === "Enter" && focusedItem) {
        e.preventDefault();
        triggerPaste(focusedItem, { plainTextOnly: e.shiftKey, autoPaste: !e.altKey });
        return;
      }

      // Return focus to search when pressing unmodified Backspace from a focused row with an active query
      if (!inInput && !mod && !e.altKey && !e.ctrlKey && e.key === "Backspace" && query.length > 0) {
        e.preventDefault();
        onQueryChange(query.slice(0, -1));
        setFocusIdx(0);
        searchInputRef.current?.focus();
        return;
      }

      // Tab / Shift+Tab device cycle
      if (e.key === "Tab") {
        e.preventDefault();
        cycleDevice(e.shiftKey ? -1 : 1);
        return;
      }

      // Layered Escape: 1. Join menu / Mini-Peek -> 2. Clear Search -> 3. Dismiss
      if (e.key === "Escape") {
        e.preventDefault();
        if (joinMenuOpen) {
          setJoinMenuOpen(false);
          return;
        }
        if (peekOpen) {
          setPeekOpen(false);
          return;
        }
        if (query) {
          onQueryChange("");
          return;
        }
        onDismiss();
        return;
      }

      // Space toggles Mini-Peek ONLY when search is empty
      if (e.key === " " && !query && !mod && !e.altKey) {
        e.preventDefault();
        setPeekOpen((v) => !v);
        return;
      }

      // CD-03 Strict Type-Anywhere Law: ALL bare letters/digits/symbols focus & filter Search!
      if (!inInput && !mod && !e.altKey && e.key.length === 1 && !e.ctrlKey) {
        e.preventDefault();
        onQueryChange(query + e.key);
        setFocusIdx(0);
        searchInputRef.current?.focus();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    spacesEnabled,
    workSafe,
    isMac,
    pasteStack.armed,
    pasteStack.items.length,
    focusedItem,
    safeFocusIdx,
    visibleRows,
    bareDigitsFastPaste,
    privacyVeil,
    clipCtxMenu,
    isDeleteConfirmOpen,
    query,
    joinMenuOpen,
    peekOpen,
    popNext,
    onSwitchToShelf,
    escalateClipToMain,
    toggleArmStack,
    toggleEnqueue,
    flipQueueMode,
    onPinItem,
    handleRequestDelete,
    triggerPaste,
    cycleDevice,
    onQueryChange,
    onDismiss,
  ]);

  function renderOpticalAnchor(item: PasteItemDto) {
    const baseStyle = { width: 28, height: 28, borderRadius: 6 };
    if (item.otp_info) {
      return (
        <span className="kind-badge k-otp" style={baseStyle}>
          <ShieldKeyholeIcon active size={14} color="var(--sig-amber)" />
        </span>
      );
    }
    if (item.primary_type === "Image") {
      if (item.thumbnail_data_url) {
        return (
          <span className="kind-badge k-image" style={{ ...baseStyle, padding: 0 }}>
            <img
              src={item.thumbnail_data_url}
              alt=""
              style={{ width: "100%", height: "100%", objectFit: "cover", display: "block" }}
            />
          </span>
        );
      }
      return (
        <span className="kind-badge k-image" style={baseStyle}>
          <ImageIcon size={14} color="var(--sig-iris)" />
        </span>
      );
    }
    if (item.primary_type === "Color" && item.color_info) {
      return (
        <span
          className="kind-badge color-alpha-checker"
          style={{
            ...baseStyle,
            backgroundImage: `linear-gradient(${item.color_info.hex}, ${item.color_info.hex}), conic-gradient(#8884 25%, transparent 0 50%, #8884 0 75%, transparent 0)`,
            backgroundSize: "100% 100%, 8px 8px",
            borderColor: "var(--rim-hi)",
          }}
        />
      );
    }
    if (item.is_code_snippet) {
      return (
        <span className="kind-badge k-code mono" style={{ ...baseStyle, fontSize: 8.5 }}>
          {item.code_language ? shortCodeLang(item.code_language) : <CodeIcon size={13} color="var(--sig-violet)" />}
        </span>
      );
    }
    if (item.primary_type === "Url") {
      return (
        <span className="kind-badge k-link" style={baseStyle}>
          <LinkIcon size={13} color="var(--sig-em)" />
        </span>
      );
    }
    if (item.primary_type === "File") {
      const ext = item.file_name?.split(".").pop()?.toUpperCase();
      return (
        <span className="kind-badge k-pdf mono" style={{ ...baseStyle, fontSize: 8.5 }}>
          {ext && ext.length <= 4 ? ext : <FileIcon size={13} color="var(--sig-rose)" />}
        </span>
      );
    }
    if (item.primary_type === "Html" || item.primary_type === "Rtf") {
      return (
        <span className="kind-badge" style={{ ...baseStyle, fontSize: 10.5, fontWeight: 700 }}>
          Aa
        </span>
      );
    }
    return (
      <span className="kind-badge" style={baseStyle}>
        <DocumentTextIcon size={13} />
      </span>
    );
  }

  function renderRowTitleAndSub(item: PasteItemDto) {
    if (item.otp_info) {
      const cd = computeOtpCountdown(item.expires_at_ms, nowMs, item.created_ms);
      return {
        title: (
          <span>
            <span className="mono" style={{ letterSpacing: "0.06em" }}>
              {formatOtpDisplay(item.otp_info.code, false)}
            </span>{" "}
            <span style={{ color: "var(--ink-2)", fontWeight: 500 }}>
              {item.otp_info.service_name || "2FA Code"}
            </span>
          </span>
        ),
        sub: `${item.origin_device_name} · ${cd.label} · Burns`,
        subColor: "var(--sig-amber)",
        otpProgress: cd.progress,
      };
    }
    if (item.primary_type === "Image") {
      const dims = item.image_width && item.image_height ? `${item.image_width}×${item.image_height}` : "Image";
      const sizeStr = item.total_size_bytes > 0 ? formatBytesCompact(item.total_size_bytes) : "";
      return {
        title: item.file_name || "Screenshot",
        sub: [dims, sizeStr, item.ocr_text ? "OCR" : null, item.origin_device_name].filter(Boolean).join(" · "),
        subColor: item.ocr_text ? "var(--sig-iris)" : "var(--ink-3)",
        otpProgress: null,
      };
    }
    if (item.primary_type === "Color" && item.color_info) {
      return {
        title: item.color_info.hex.toUpperCase(),
        sub: `rgb(${item.color_info.r}, ${item.color_info.g}, ${item.color_info.b}) · ${item.origin_device_name} · ${formatTimeShort(item.updated_ms, nowMs)}`,
        subColor: "var(--ink-3)",
        otpProgress: null,
      };
    }
    if (item.primary_type === "Url") {
      const { host, stripped } = countStrippedUtms(item.preview_text);
      return {
        title: item.url_title || host,
        sub: `${host}${stripped > 0 ? ` · -${stripped} UTM` : ""} · ${item.origin_device_name}`,
        subColor: stripped > 0 ? "var(--sig-em)" : "var(--ink-3)",
        otpProgress: null,
      };
    }
    if (item.primary_type === "File") {
      return {
        title: item.file_name || item.preview_text || "File",
        sub: `${formatBytesCompact(item.total_size_bytes)} · ${item.blob_cached_locally ? "Local" : "On-demand"} · ${item.origin_device_name}`,
        subColor: item.blob_cached_locally ? "var(--ink-3)" : "var(--sig-amber)",
        otpProgress: null,
      };
    }
    if (item.is_code_snippet) {
      const firstLine = item.preview_text.split("\n")[0]?.trim() || item.preview_text;
      const lineCount = item.preview_text.split("\n").length;
      return {
        title: <span className="mono">{firstLine}</span>,
        sub: `${item.code_language || "Code"} · ${lineCount}L · ${item.origin_device_name}`,
        subColor: "var(--ink-3)",
        otpProgress: null,
      };
    }
    const singleLine = item.preview_text.replace(/\r?\n/g, " ↵ ").trim();
    return {
      title: singleLine || "Empty clip",
      sub: `${item.primary_type === "Html" || item.primary_type === "Rtf" ? "Rich · ⇧↵ Plain" : `${item.preview_text.length} chars`} · ${item.origin_device_name} · ${formatTimeShort(item.updated_ms, nowMs)}`,
      subColor: "var(--ink-3)",
      otpProgress: null,
    };
  }

  // Truthful paste verb (CD-12 / §5.3)
  const targetLabel = targetAppName || "App";
  const footerPasteHint = targetIsElevated
    ? "↵ Copy (Admin)"
    : canAutoPaste
      ? `↵ Paste → ${targetLabel}`
      : "↵ Copy";

  const showQueueBar = pasteStack.armed || pasteStack.items.length > 0;
  const nextQueueItem =
    pasteStack.items.length > 0
      ? pasteStack.mode === "fifo"
        ? pasteStack.items[0]
        : pasteStack.items[pasteStack.items.length - 1]
      : null;

  const peekNode = peekOpen && focusedItem && !privacyVeil && (
    <aside
      className="mini-peek"
      style={{ position: "relative", width: 260, maxHeight: 340, flexShrink: 0 }}
      aria-label="Mini-Peek sidecar"
    >
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
        <span className="caps trunc" style={{ color: "var(--ink-2)" }}>
          Mini-Peek · {focusedItem.otp_info ? "2FA" : focusedItem.primary_type}
        </span>
        <button
          type="button"
          className="btn xs icon-only"
          aria-label="Close Mini-Peek"
          onClick={() => setPeekOpen(false)}
        >
          <CloseIcon size={11} />
        </button>
      </div>

      <div style={{ flex: 1, minHeight: 0, overflowY: "auto" }}>
        {focusedItem.otp_info ? (
          <div style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 6, padding: "8px 0" }}>
            <span className="mono" style={{ fontSize: 10, color: "var(--sig-amber)" }}>
              {focusedItem.otp_info.service_name || "Verification Code"}
            </span>
            <div style={{ display: "flex", gap: 6 }}>
              {Array.from(focusedItem.otp_info.code.replace(/[\s-]/g, "")).map((ch, idx) => (
                <span key={idx} className="mini-flap">
                  {ch}
                </span>
              ))}
            </div>
            <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
              {computeOtpCountdown(focusedItem.expires_at_ms, nowMs, focusedItem.created_ms).label}
            </span>
          </div>
        ) : focusedItem.primary_type === "Image" ? (
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <div
              style={{
                maxHeight: 180,
                borderRadius: 8,
                overflow: "hidden",
                background: "var(--surface-well)",
                border: "1px solid var(--rim-lo)",
              }}
            >
              {focusedItem.thumbnail_data_url ? (
                <img
                  src={focusedItem.thumbnail_data_url}
                  alt={focusedItem.file_name || "Screenshot"}
                  style={{ width: "100%", maxHeight: 180, objectFit: "contain", display: "block" }}
                />
              ) : (
                <div className="mono" style={{ padding: 20, textAlign: "center", fontSize: 10, color: "var(--ink-3)" }}>
                  Image preview
                </div>
              )}
            </div>
            {focusedItem.ocr_text && (
              <div
                className="mono"
                style={{
                  fontSize: 9.5,
                  color: "var(--ink-2)",
                  padding: "6px 7px",
                  borderRadius: 7,
                  background: "var(--surface-well)",
                  maxHeight: 54,
                  overflowY: "auto",
                }}
              >
                {focusedItem.ocr_text}
              </div>
            )}
          </div>
        ) : focusedItem.primary_type === "Color" && focusedItem.color_info ? (
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <div
              style={{
                height: 62,
                borderRadius: 8,
                background: focusedItem.color_info.hex,
                border: "1px solid var(--rim)",
              }}
            />
            <div className="mono" style={{ fontSize: 11, fontWeight: 650 }}>
              {focusedItem.color_info.hex.toUpperCase()}
            </div>
            <div className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
              rgb({focusedItem.color_info.r}, {focusedItem.color_info.g}, {focusedItem.color_info.b})
            </div>
          </div>
        ) : (
          <pre
            className={focusedItem.is_code_snippet ? "mono" : undefined}
            style={{
              margin: 0,
              fontSize: focusedItem.is_code_snippet ? 10 : 11,
              lineHeight: 1.45,
              whiteSpace: "pre-wrap",
              wordBreak: "break-word",
              padding: "8px 9px",
              borderRadius: 8,
              background: "var(--surface-well)",
              border: "1px solid var(--rim-lo)",
              maxHeight: 200,
              overflowY: "auto",
            }}
          >
            {focusedItem.preview_text.split("\n").slice(0, 14).join("\n")}
          </pre>
        )}
      </div>

      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
        {focusedItem.primary_type === "Image" && focusedItem.ocr_text ? (
          <button
            type="button"
            className="btn xs"
            onClick={() => {
              void api.copyValue(focusedItem.ocr_text || "", null);
              setCopiedOcr(true);
              window.clearTimeout(ocrTimer.current);
              ocrTimer.current = window.setTimeout(() => setCopiedOcr(false), 1300);
            }}
          >
            {copiedOcr ? <CheckIcon size={10} /> : <CopyIcon size={10} />}
            <span>{copiedOcr ? "Copied" : "Copy OCR"}</span>
          </button>
        ) : (
          <button
            type="button"
            className="btn xs"
            onClick={() => escalateClipToMain(focusedItem)}
          >
            <MaximizeIcon size={10} />
            <span>Main {modSymbol}O</span>
          </button>
        )}
        <button
          type="button"
          className="btn xs pri"
          onClick={() => triggerPaste(focusedItem, { plainTextOnly: false, autoPaste: true })}
        >
          <span>Insert ↵</span>
        </button>
      </div>
    </aside>
  );

  return (
    <div
      className="copied-stack-wrapper"
      style={{
        display: "flex",
        alignItems: "flex-start",
        gap: 6,
        flexDirection: peekSide === "left" ? "row-reverse" : "row",
      }}
    >
      <section
        ref={stackRef}
        className={`stack-popover${spacesEnabled && effectiveSpace === "work" ? " space-work" : ""}`}
        style={{
          position: "relative",
          width: 332,
        }}
        role="dialog"
        aria-label="Quick Copied Stack"
        onContextMenu={(e) => {
          if (isEditableContextTarget(e.target)) return;
          e.preventDefault();
        }}
      >
        {/* 38px Micro-Header */}
        <header className="stack-head">
          <SearchIcon size={13} color="var(--ink-3)" />
          <input
            ref={searchInputRef}
            type="text"
            value={query}
            onChange={(e) => {
              onQueryChange(e.target.value);
              setFocusIdx(0);
            }}
            placeholder={`Paste → ${targetLabel}…`}
            aria-label="Filter Personal Copied Stack"
            autoFocus
          />

          {spacesEnabled && (
            <button
              type="button"
              className={`btn xs ${effectiveSpace === "work" ? "work" : "em"}`}
              title={
                workSafe
                  ? "Work Safe is ON · Personal Space locked"
                  : `Cross-space 1-key Peek (${modSymbol}\`) — auto-reverts after paste`
              }
              onClick={() => {
                if (!workSafe) {
                  setPeekOtherSpace((v) => !v);
                  setFocusIdx(0);
                }
              }}
            >
              {workSafe ? (
                <LockIcon size={10} />
              ) : (
                <SpaceGlyph space={effectiveSpace} size={8} />
              )}
              <span>{peekOtherSpace ? "Peek" : effectiveSpace === "work" ? "Work" : "Pers"}</span>
            </button>
          )}

          <button
            type="button"
            className="stack-dev-pill"
            title="Cycle Personal devices (Tab / Shift+Tab)"
            onClick={() => cycleDevice(1)}
          >
            <span className="trunc">{activeCycleOpt.label}</span>
            <span className="mono" style={{ opacity: 0.65 }}>
              ⇥
            </span>
          </button>

          <button
            type="button"
            className={`btn xs icon-only${showQueueBar ? " em" : ""}`}
            title={`Arm / Disarm Paste Stack (${modSymbol}⇧E)`}
            aria-label="Toggle Paste Stack queue"
            onClick={toggleArmStack}
          >
            <LayersIcon active={showQueueBar} size={12} />
          </button>
        </header>

        {/* CD-18: Masked Personal 2FA Bridge Chip OR Active Peek Notice */}
        {hiddenPersonalOtpCount > 0 ? (
          <div className="bridge-chip">
            <div style={{ display: "flex", alignItems: "center", gap: 5, minWidth: 0, color: "var(--sig-amber)" }}>
              <LockIcon size={11} color="var(--sig-amber)" />
              <span className="trunc" style={{ fontWeight: 600 }}>
                {hiddenPersonalOtpCount} Personal 2FA ready
              </span>
            </div>
            <button
              type="button"
              className="btn xs em"
              onClick={() => {
                setPeekOtherSpace(true);
                setFocusIdx(0);
              }}
            >
              <span>Peek {modSymbol}`</span>
            </button>
          </div>
        ) : peekOtherSpace && spacesEnabled ? (
          <div
            className="bridge-chip"
            style={{ borderColor: "var(--sig-em-bdr)", background: "var(--sig-em-sub)" }}
          >
            <span className="mono trunc" style={{ color: "var(--sig-em)", fontWeight: 600 }}>
              Peeking {effectiveSpace === "personal" ? "Personal" : "Work"} · Auto-reverts
            </span>
            <button type="button" className="btn xs" onClick={() => setPeekOtherSpace(false)}>
              Back
            </button>
          </div>
        ) : null}

        {/* Conditional 28px Queue Sub-Bar (0px at rest) */}
        {showQueueBar && (
          <div className="stack-qbar">
            <div style={{ display: "flex", alignItems: "center", gap: 5, minWidth: 0 }}>
              <button
                type="button"
                className="btn xs em mono"
                title={`Flip FIFO / LIFO (${modSymbol}S)`}
                onClick={flipQueueMode}
              >
                {pasteStack.mode.toUpperCase()} ⇄
              </button>
              <span className="mono trunc" style={{ color: "var(--ink-1)", fontWeight: 600 }}>
                {pasteStack.items.length} queued
                {nextQueueItem ? ` · Next` : ""}
              </span>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0, position: "relative" }}>
              <button
                type="button"
                className="btn xs pri"
                disabled={pasteStack.items.length === 0}
                onClick={popNext}
              >
                Paste Next
              </button>
              {pasteStack.can_undo_last_pop && (
                <button
                  type="button"
                  className="btn xs icon-only"
                  style={{ width: 20 }}
                  title="Undo last pop"
                  onClick={() => void api.undoPasteStackPop().then(onPasteStackChange)}
                >
                  <UndoIcon size={10} />
                </button>
              )}
              {pasteStack.items.length > 1 && (
                <button
                  type="button"
                  className="btn xs icon-only"
                  style={{ width: 20 }}
                  title="Paste All Joined…"
                  onClick={() => setJoinMenuOpen((v) => !v)}
                >
                  <MoreHorizontalIcon size={10} />
                </button>
              )}
              {joinMenuOpen && (
                <div className="dropdown-menu" style={{ top: "calc(100% + 4px)", right: 0 }}>
                  <button type="button" className="dropdown-item" onClick={() => pasteAllJoined("\n")}>
                    <span>Paste All Joined (\n)</span>
                  </button>
                  <button type="button" className="dropdown-item" onClick={() => pasteAllJoined("\t")}>
                    <span>Paste All Joined (\t)</span>
                  </button>
                  <button type="button" className="dropdown-item" onClick={() => pasteAllJoined(", ")}>
                    <span>Paste All Joined (, )</span>
                  </button>
                </div>
              )}
              <button
                type="button"
                className="btn xs icon-only"
                style={{ width: 20 }}
                title="Disarm Paste Stack"
                aria-label="Disarm Paste Stack"
                onClick={() => void api.clearPasteStack().then(onPasteStackChange)}
              >
                <CloseIcon size={10} />
              </button>
            </div>
          </div>
        )}

        {/* Privacy Veil OR Max 8 42px Heterogeneous Personal Rows */}
        {privacyVeil ? (
          <div style={{ padding: "22px 16px", textAlign: "center", display: "flex", flexDirection: "column", alignItems: "center", gap: 8 }}>
            <LockIcon active size={20} color="var(--sig-amber)" />
            <div style={{ fontSize: 12, fontWeight: 620 }}>Privacy Veil Active</div>
            <div style={{ fontSize: 10.5, color: "var(--ink-3)" }}>
              Clipboard history is optically shielded.
            </div>
            {onUnveil && (
              <button type="button" className="btn sm pri" onClick={onUnveil}>
                Resume Live Sync
              </button>
            )}
          </div>
        ) : (
          <div
            className="stack-list"
            role="listbox"
            aria-label="Recent Personal clips"
            onContextMenu={(e) => {
              if (isEditableContextTarget(e.target)) return;
              e.preventDefault();
            }}
          >
            {visibleRows.length === 0 ? (
              <div style={{ padding: "22px 12px", textAlign: "center", color: "var(--ink-3)", fontSize: 11 }}>
                {query.trim()
                  ? `No Personal clips match "${query}"`
                  : "No clips in this Personal scope yet"}
              </div>
            ) : (
              visibleRows.map((item, idx) => {
                const qIdx = pasteStack.items.findIndex((q) => q.item_id === item.id);
                const inQueue = qIdx !== -1;
                const qPos =
                  pasteStack.mode === "fifo" ? qIdx + 1 : pasteStack.items.length - qIdx;
                const isNext = inQueue && qPos === 1;
                const { title, sub, subColor, otpProgress } = renderRowTitleAndSub(item);
                const isFocused = idx === safeFocusIdx;
                const isCtxTarget = resolvedClipMenu?.anchorItemId === item.id;

                return (
                  <div
                    key={item.id}
                    data-clip-id={item.id}
                    ref={(node) => {
                      if (node) rowRefs.current.set(item.id, node);
                      else rowRefs.current.delete(item.id);
                    }}
                    tabIndex={isFocused ? 0 : -1}
                    className={`stack-row${isFocused ? (spacesEnabled && effectiveSpace === "work" ? " on work-on" : " on") : ""}${isCtxTarget ? " ctx-target" : ""}`}
                    role="option"
                    aria-selected={isFocused}
                    onFocus={() => setFocusIdx(idx)}
                    onMouseEnter={() => {
                      if (!clipCtxMenu) setFocusIdx(idx);
                    }}
                    onContextMenu={(e) => openRowContextMenu(e, item, idx)}
                    onClick={(e) => {
                      if (isMacCtrlContextClick(e, isMac)) return;
                      triggerPaste(item, { plainTextOnly: e.shiftKey, autoPaste: !e.altKey });
                    }}
                  >
                    {renderOpticalAnchor(item)}

                    <div style={{ flex: 1, minWidth: 0 }}>
                      <div className="trunc" style={{ fontSize: 12, fontWeight: 580, color: "var(--ink-1)" }}>
                        {title}
                      </div>
                      <div className="mono trunc" style={{ fontSize: 9.5, color: subColor }}>
                        {sub}
                      </div>
                    </div>

                    <div style={{ display: "flex", alignItems: "center", gap: 3, flexShrink: 0 }}>
                      {(showQueueBar || isFocused) && (
                        <button
                          type="button"
                          className={`btn xs${inQueue ? " em" : ""}`}
                          style={{ height: 19, padding: "0 5px", fontSize: 9 }}
                          title={inQueue ? `Dequeue (${modSymbol}E)` : `Enqueue to Paste Stack (${modSymbol}E)`}
                          onClick={(e) => {
                            if (isMacCtrlContextClick(e, isMac)) {
                              e.stopPropagation();
                              return;
                            }
                            e.stopPropagation();
                            toggleEnqueue(item);
                          }}
                        >
                          {inQueue ? (isNext ? "NEXT" : `#${qPos}`) : "+E"}
                        </button>
                      )}
                      {!inQueue && (
                        <span className="kbd" style={{ fontSize: 9 }}>
                          {isMac ? `⌘${idx + 1}` : `^${idx + 1}`}
                        </span>
                      )}
                    </div>

                    {otpProgress !== null && (
                      <div className="stack-otp-ttl" aria-hidden="true">
                        <span style={{ width: `${Math.round(otpProgress * 100)}%` }} />
                      </div>
                    )}
                  </div>
                );
              })
            )}
          </div>
        )}

        {/* 26px Truthful Micro-Footer */}
        <footer className="stack-foot mono">
          {toast ? (
            <div style={{ display: "flex", alignItems: "center", gap: 5, minWidth: 0, flex: 1 }}>
              <span className="trunc" style={{ color: "var(--sig-em)", fontWeight: 600 }}>
                {!privacyVeil && toast.detail ? `${toast.title} · ${toast.detail}` : toast.title}
              </span>
              {!privacyVeil && toast.actionLabel && toast.onAction && (
                <button
                  type="button"
                  className="btn xs"
                  style={{ height: 17, padding: "0 5px", fontSize: 9, flexShrink: 0 }}
                  onClick={toast.onAction}
                >
                  {toast.actionLabel}
                </button>
              )}
            </div>
          ) : (
            <span className="trunc">
              {footerPasteHint} · ⇧↵ Plain
            </span>
          )}
          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            <button
              type="button"
              className="mono"
              style={{ fontSize: 9.5, color: "var(--ink-2)" }}
              onClick={() => setPeekOpen((v) => !v)}
              title="Toggle 260px Mini-Peek (Space / ⌘Y)"
            >
              ␣ Peek
            </button>
            <button
              type="button"
              className="mono"
              style={{ fontSize: 9.5, color: "var(--ink-2)" }}
              onClick={() => cycleDevice(1)}
              title="Cycle device filter (Tab)"
            >
              ⇥ Dev
            </button>
            <button
              type="button"
              className="mono"
              style={{ fontSize: 9.5, color: "var(--sig-em)" }}
              onClick={onSwitchToShelf}
              title="Swap to Quick Shelf (<4ms)"
            >
              Shelf
            </button>
          </div>
        </footer>
      </section>

      {peekNode}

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
    </div>
  );
}
