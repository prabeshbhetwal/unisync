import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { api } from "./api";
import { useSyncedAppearance } from "./appearance";
import { isEditableContextTarget } from "./clip-context-menu";
import { createCoalescer } from "./coalesce";
import { CopiedStack } from "./CopiedStack";
import { useDialog } from "./dialog";
import { describeError } from "./errors";
import { PENDING_UNDO_MS, resolveClipSpace, usePendingRemovals } from "./history";
import { AlertTriangleIcon, CloseIcon, TrashIcon, UndoIcon } from "./icons";
import { useContentPrivacy } from "./privacy";
import { QuickShelf } from "./QuickShelf";
import { pasteProblem } from "./paste-queue";
import type {
  HotkeyPrefsDto,
  OverlayMode,
  OverlayOpenPayload,
  PasteItemDto,
  PasteStackStateDto,
  PeerDto,
  ShelfTabStateDto,
  SpaceScope,
  SpacesStateDto,
  TeamInboxBundleDto,
  WorkOverlayOpen,
} from "./types";
import { isOlderSpacesState } from "./types";

const EMPTY_PASTE_STACK: PasteStackStateDto = {
  armed: false,
  mode: "fifo",
  items: [],
  can_undo_last_pop: false,
  last_popped_item: null,
  last_popped_at_ms: null,
  auto_pop_experimental: false,
};

export interface OverlayDeleteOptions {
  onConfirmed?: () => void;
  restoreFocusEl?: HTMLElement | null;
}

interface PendingOverlayDeleteConfirm {
  items: PasteItemDto[];
  pinnedCount: number;
  onConfirmed?: () => void;
  restoreFocusEl: HTMLElement | null;
}

interface OverlayNoticeState {
  message: string;
  detail?: string;
  tone: "info" | "error";
}

const RECENT_LIMIT = 80;
const SEARCH_LIMIT = 200;

/**
 * Finds clips beyond the recent ones that are already loaded, so search in an overlay covers the
 * whole history. Device searches (`@name`) use the loaded clips.
 */
function useHistorySearch(query: string, enabled: boolean, revision: readonly PasteItemDto[]): PasteItemDto[] {
  const [found, setFound] = useState<{ query: string; items: PasteItemDto[] }>({ query: "", items: [] });
  const text = query.trim();
  const active = enabled && text !== "" && !text.startsWith("@");
  useEffect(() => {
    if (!active) return;
    let stale = false;
    const timer = window.setTimeout(() => {
      void api.searchItems({ query: text, limit: SEARCH_LIMIT, sortOrder: "chronological" })
        .then(items => { if (!stale) setFound({ query: text, items }); }, () => {});
    }, 120);
    return () => {
      stale = true;
      window.clearTimeout(timer);
    };
  }, [active, text, revision]);
  return active && found.query === text ? found.items : NO_ITEMS;
}
const NO_ITEMS: PasteItemDto[] = [];

/** Both modes use the same host. The Work surface can only ever draw Work clips. */
export function QuickOverlayHost({ workOnly = false }: { workOnly?: boolean } = {}) {
  const [mode, setMode] = useState<OverlayMode>(() => {
    const params = new URLSearchParams(window.location.search);
    return params.get("mode") === "shelf" ? "shelf" : "stack";
  });
  const [items, setItems] = useState<PasteItemDto[]>([]);
  const [activeOtps, setActiveOtps] = useState<PasteItemDto[]>([]);
  const [tabState, setTabState] = useState<ShelfTabStateDto | null>(null);
  const [teamBundles, setTeamBundles] = useState<TeamInboxBundleDto[]>([]);
  const [peers, setPeers] = useState<PeerDto[]>([]);
  const [spaces, setSpaces] = useState<SpacesStateDto | null>(null);
  const [pasteStack, setPasteStack] = useState<PasteStackStateDto>(EMPTY_PASTE_STACK);
  const [hotkeys, setHotkeys] = useState<HotkeyPrefsDto | null>(null);

  // Shared state carried across <4ms Stack <-> Shelf swaps
  const [query, setQuery] = useState("");
  const [activeDeviceId, setActiveDeviceId] = useState<string | null>(null);
  const [spaceScope, setSpaceScope] = useState<SpaceScope>(workOnly ? "work" : "personal");
  const { hidden } = useContentPrivacy();
  const [payloadHidden, setPayloadHidden] = useState(false);
  const privacyVeil = hidden || payloadHidden;
  const latestSpacesRef = useRef<SpacesStateDto | null>(null);
  const [localOnlyDelete, setLocalOnlyDelete] = useState(false);
  const [targetMeta, setTargetMeta] = useState<{
    appName: string | null;
    appId: string | null;
    isElevated: boolean;
    canAutoPaste: boolean;
    needsPastePermission: boolean;
    peekSide: "right" | "left";
  }>({
    appName: null,
    appId: null,
    isElevated: false,
    canAutoPaste: true,
    needsPastePermission: false,
    peekSide: "right",
  });
  const [sessionNonce, setSessionNonce] = useState(0);
  const [workOpenId, setWorkOpenId] = useState(0);
  const [pendingDeleteConfirm, setPendingDeleteConfirm] =
    useState<PendingOverlayDeleteConfirm | null>(null);
  const [dismissedUndoId, setDismissedUndoId] = useState<string | null>(null);
  const [overlayNotice, setOverlayNotice] = useState<OverlayNoticeState | null>(null);

  const pendingDeleteConfirmRef = useRef<PendingOverlayDeleteConfirm | null>(pendingDeleteConfirm);
  const itemsRef = useRef<PasteItemDto[]>(items);
  const activeOtpsRef = useRef<PasteItemDto[]>(activeOtps);
  const privacyVeilRef = useRef<boolean>(privacyVeil);
  const localOnlyDeleteRef = useRef<boolean>(localOnlyDelete);
  const noticeTimerRef = useRef<number>(0);
  const refreshSeqRef = useRef<number>(0);
  const spaceScopeRef = useRef<SpaceScope>(spaceScope);
  const savedScopeRef = useRef<SpaceScope | null>(null);
  const deleteDialogRef = useRef<HTMLDivElement>(null);
  pendingDeleteConfirmRef.current = pendingDeleteConfirm;
  activeOtpsRef.current = activeOtps;
  privacyVeilRef.current = privacyVeil;
  localOnlyDeleteRef.current = localOnlyDelete;
  spaceScopeRef.current = spaceScope;

  // Counts openings. A result that arrives late must not close or reopen a later one.
  const sessionRef = useRef(0);
  const latestWorkOpen = useRef(0);
  const pastingSessionRef = useRef<number | null>(null);
  const closeOverlay = useCallback(() => {
    sessionRef.current += 1;
    return api.hideQuickOverlay();
  }, []);

  const showOverlayNotice = useCallback(
    (message: string, opts?: { detail?: string; tone?: "info" | "error" }) => {
      const tone = opts?.tone ?? "info";
      const veiled = privacyVeilRef.current;
      setOverlayNotice({
        message,
        detail: veiled ? undefined : opts?.detail,
        tone,
      });
      window.clearTimeout(noticeTimerRef.current);
      // Errors stay until they are closed.
      if (tone !== "error") noticeTimerRef.current = window.setTimeout(() => setOverlayNotice(null), opts?.detail ? 6500 : 2400);
    },
    [],
  );

  useEffect(() => () => window.clearTimeout(noticeTimerRef.current), []);

  useSyncedAppearance();
  useEffect(() => {
    if (!hidden) setPayloadHidden(false);
  }, [hidden]);

  useEffect(() => {
    document.documentElement.dataset.window = "quick-overlay";
    document.documentElement.dataset.surface = mode === "shelf" ? "quick-shelf" : "copied-stack";
    return () => {
      delete document.documentElement.dataset.window;
      delete document.documentElement.dataset.surface;
    };
  }, [mode]);

  const refreshWarmCache = useCallback(
    async ({ adoptSavedSpace = false }: { adoptSavedSpace?: boolean } = {}) => {
      const refreshSeq = ++refreshSeqRef.current;
      try {
        const [list, otps, shelfState, inbox, status, readSpaces, stackState, hk] = await Promise.all([
          // A read that fails keeps what is on screen. An empty list would claim there is nothing.
          api.listItems({ limit: RECENT_LIMIT, offset: 0, sortOrder: "chronological" }).catch(() => null),
          api.listActiveOtps().catch(() => null),
          api.getShelfTabState(adoptSavedSpace ? null : spaceScopeRef.current).catch(() => null),
          api.listTeamInbox().catch(() => null),
          api.getStatus().catch(() => null),
          api.getSpacesState().catch(() => null),
          api.getPasteStackState().catch(() => null),
          api.getHotkeyPrefs().catch(() => null),
        ]);
        // Drop stale out-of-order refresh completions so earlier requests cannot roll back newer state.
        if (refreshSeq !== refreshSeqRef.current) return;
        if (list) setItems(list);
        if (otps) setActiveOtps(otps);
        if (shelfState) setTabState(shelfState);
        if (inbox) setTeamBundles(inbox);
        if (status) {
          setPeers(status.peers);
          setLocalOnlyDelete(Boolean(status.local_only_delete));
        }
        if (readSpaces) {
          // An event may have brought a newer state while this was being read.
          const shown = latestSpacesRef.current;
          const spaceState = shown && isOlderSpacesState(readSpaces, shown) ? shown : readSpaces;
          latestSpacesRef.current = spaceState;
          setSpaces(spaceState);
          savedScopeRef.current = spaceState.active_scope;
          // Only opening the window takes the saved Space. Later refreshes keep the one chosen here.
          if (workOnly || spaceState.work_safe) setSpaceScope("work");
          else if (adoptSavedSpace) setSpaceScope(spaceState.active_scope);
        }
        if (stackState) setPasteStack(stackState);
        if (hk) setHotkeys(hk);
      } catch {
        // Non-fatal in non-Tauri preview
      }
    },
    [workOnly],
  );

  const pendingRemovals = usePendingRemovals({
    enabled: true,
    undoMs: PENDING_UNDO_MS,
    onCommitted: (result) => {
      if (result.deletedIds.length > 0) {
        const deletedSet = new Set(result.deletedIds);
        setItems((prev) => prev.filter((it) => !deletedSet.has(it.id)));
        setActiveOtps((prev) => prev.filter((it) => !deletedSet.has(it.id)));
        void refreshWarmCache();
      }
    },
    onRestored: (result) => {
      if (result.error === null && result.ids.length > 0) {
        if (result.fromBackend) {
          void refreshWarmCache();
        }
        showOverlayNotice(
          result.ids.length === 1 ? "Clip restored" : `Restored ${result.ids.length} clips`,
          { tone: "info" },
        );
      }
    },
    onError: (phase, error, failedIds) => {
      const count = failedIds.length;
      const message =
        phase === "delete"
          ? count > 1
            ? `Couldn't delete ${count} clips`
            : "Couldn't delete clip"
          : count > 1
            ? `Couldn't restore ${count} clips`
            : "Couldn't restore clip";
      const detail =
        error ? describeError(error).message : undefined;
      showOverlayNotice(message, { detail, tone: "error" });
      void refreshWarmCache();
    },
  });
  const syncPendingRemovals = pendingRemovals.syncFromStorage;

  useLayoutEffect(() => {
    if (workOpenId) void api.acknowledgeWorkOverlay(workOpenId).catch(() => {});
  }, [workOpenId]);

  useEffect(() => {
    void refreshWarmCache({ adoptSavedSpace: true });
  }, [refreshWarmCache]);

  useEffect(() => {
    const refresh = createCoalescer(() => { void refreshWarmCache(); }, { waitMs: 80, maxWaitMs: 500 });
    let missedWhileHidden = false;
    const onEngineChanged = () => {
      // Opening the window always refreshes, so a hidden one has nothing to keep current.
      if (document.hidden) missedWhileHidden = true;
      else refresh.schedule();
    };
    const onVisible = () => {
      if (document.hidden || !missedWhileHidden) return;
      missedWhileHidden = false;
      refresh.schedule();
    };
    document.addEventListener("visibilitychange", onVisible);
    const applyOpen = (payload: OverlayOpenPayload) => {
      sessionRef.current += 1;
      setMode(payload.mode);
      setSessionNonce((n) => n + 1);
      setPendingDeleteConfirm(null);
      if (payload.initial_query !== undefined) setQuery(payload.initial_query);
      if (payload.initial_device_id !== undefined) setActiveDeviceId(payload.initial_device_id);
      if (payload.initial_space !== undefined) setSpaceScope(payload.initial_space);
      setPayloadHidden(payload.privacy_veil === true);
      setTargetMeta((prev) => ({
        appName: payload.target_app_name ?? prev.appName,
        appId: payload.target_app_id ?? prev.appId,
        isElevated: payload.target_is_elevated ?? false,
        canAutoPaste: payload.can_auto_paste ?? true,
        needsPastePermission: payload.needs_paste_permission ?? false,
        peekSide: payload.peek_side ?? prev.peekSide,
      }));
      if (payload.initial_space !== undefined) spaceScopeRef.current = payload.initial_space;
      // Before the clips from last time are drawn, not once the refresh below has finished.
      if (payload.spaces && !isOlderSpacesState(payload.spaces, latestSpacesRef.current)) {
        latestSpacesRef.current = payload.spaces;
        setSpaces(payload.spaces);
      }
      if (workOnly || latestSpacesRef.current?.work_safe) {
        spaceScopeRef.current = "work";
        setSpaceScope("work");
      }
      refresh.cancel();
      void refreshWarmCache({ adoptSavedSpace: payload.initial_space === undefined });
    };
    let listening = true;
    const applyWorkOpen = ({ id, payload }: WorkOverlayOpen) => {
      if (!listening || id <= latestWorkOpen.current) return;
      latestWorkOpen.current = id;
      syncPendingRemovals();
      applyOpen(payload);
      setWorkOpenId(id);
    };
    const openListener = workOnly
      ? api.onWorkOverlayOpen(applyWorkOpen)
      : api.onOverlayOpen(applyOpen);
    if (workOnly) {
      void openListener
        .then(() => listening ? api.pendingWorkOverlay() : null)
        .then((open) => { if (open) applyWorkOpen(open); })
        .catch(() => {});
    }
    const stops = [
      openListener,
      // This page no longer gets the openings, so end its session here instead.
      api.onOverlayReplaced(() => { sessionRef.current += 1; }),
      api.onEngineChanged(onEngineChanged),
      api.onOtpArrival((arrival) => {
        setActiveOtps((prev) => [arrival.item, ...prev.filter((i) => i.id !== arrival.item.id)]);
      }),
      api.onOtpExpired((expired) => {
        setActiveOtps((prev) => prev.filter((i) => i.id !== expired.item_id));
      }),
      api.onSpacesChanged((nextSpaces) => {
        if (isOlderSpacesState(nextSpaces, latestSpacesRef.current)) return;
        latestSpacesRef.current = nextSpaces;
        setSpaces(nextSpaces);
        // Other Space settings change too. The view follows only a new choice of Space.
        const chosenElsewhere = nextSpaces.active_scope !== savedScopeRef.current;
        savedScopeRef.current = nextSpaces.active_scope;
        const scope = workOnly || nextSpaces.work_safe ? "work" : chosenElsewhere ? nextSpaces.active_scope : spaceScopeRef.current;
        setSpaceScope(scope);
        void api.getShelfTabState(scope).then(setTabState, () => {});
      }),
      api.onPasteStackChanged((nextStack) => {
        setPasteStack(nextStack);
      }),
    ];
    for (const s of stops) void s.catch(() => {});
    return () => {
      listening = false;
      refresh.cancel();
      document.removeEventListener("visibilitychange", onVisible);
      for (const s of stops) void s.then((u) => u(), () => {});
    };
  }, [refreshWarmCache, syncPendingRemovals, workOnly]);

  const handlePasteItem = useCallback(
    (item: PasteItemDto, opts: { plainTextOnly: boolean; autoPaste: boolean }) => {
      const session = sessionRef.current;
      if (pastingSessionRef.current === session) return;
      pastingSessionRef.current = session;
      const effectiveAutoPaste = opts.autoPaste && targetMeta.canAutoPaste && !targetMeta.isElevated;
      const promise = item.otp_info
        ? effectiveAutoPaste
          ? api.pasteOtpItem(item.id)
          : api.copyOtpItem(item.id)
        : api.pasteItem(item.id, opts.plainTextOnly, effectiveAutoPaste, true);
      void promise.finally(() => {
        if (pastingSessionRef.current === session) pastingSessionRef.current = null;
      }).then(
        () => { if (sessionRef.current === session) return closeOverlay(); },
        (error) => {
          const problem = pasteProblem(error, effectiveAutoPaste ? "Couldn't paste" : "Couldn't copy");
          showOverlayNotice(problem.title, { detail: problem.detail, tone: problem.copied ? "info" : "error" });
          // Pasting hides this window first, so it comes back to say what went wrong.
          if (effectiveAutoPaste && sessionRef.current === session) return api.openQuickOverlay({ mode, initial_space: spaceScopeRef.current });
        },
      ).catch(() => {});
    },
    [mode, showOverlayNotice, closeOverlay, targetMeta.canAutoPaste, targetMeta.isElevated],
  );

  const handlePinItem = useCallback(
    (itemId: string, pinned: boolean) => {
      setItems((prev) => prev.map((it) => (it.id === itemId ? { ...it, is_pinned: pinned } : it)));
      void api.setPinned(itemId, pinned)
        .catch((error) => showOverlayNotice(pinned ? "Couldn't pin the clip" : "Couldn't unpin the clip", { detail: describeError(error).message, tone: "error" }))
        .then(() => refreshWarmCache());
    },
    [refreshWarmCache, showOverlayNotice],
  );

  const handlePinItems = useCallback(
    (itemIds: string[], pinned: boolean) => {
      const uniqueIds = Array.from(new Set(itemIds));
      if (uniqueIds.length === 0) return;
      const idSet = new Set(uniqueIds);
      setItems((prev) =>
        prev.map((it) => (idSet.has(it.id) ? { ...it, is_pinned: pinned } : it)),
      );
      void Promise.allSettled(uniqueIds.map((id) => api.setPinned(id, pinned))).then((results) => {
        const failures = results.filter((result) => result.status === "rejected");
        if (failures.length) {
          showOverlayNotice(`Couldn't ${pinned ? "pin" : "unpin"} ${failures.length} of ${uniqueIds.length} clips`, {
            detail: describeError(failures[0].reason).message, tone: "error",
          });
        }
        return refreshWarmCache();
      });
    },
    [refreshWarmCache, showOverlayNotice],
  );

  const restoreFocusElement = useCallback((el: HTMLElement | null) => {
    if (el && el.isConnected && typeof el.focus === "function") {
      try {
        el.focus({ preventScroll: true });
      } catch {
        el.focus();
      }
    }
  }, []);

  const executeDeleteItems = useCallback(
    (targets: PasteItemDto[], onConfirmed?: () => void) => {
      const uniqueMap = new Map<string, PasteItemDto>();
      for (const item of targets) {
        if (!uniqueMap.has(item.id)) uniqueMap.set(item.id, item);
      }
      const uniqueItems = Array.from(uniqueMap.values());
      if (uniqueItems.length === 0) return;

      const batch = pendingRemovals.enqueue(
        uniqueItems.map((it) => it.id),
        localOnlyDeleteRef.current,
      );
      if (batch) {
        setDismissedUndoId(null);
      }
      onConfirmed?.();
    },
    [pendingRemovals.enqueue],
  );

  const requestDeleteItems = useCallback(
    (targets: PasteItemDto[], options?: OverlayDeleteOptions) => {
      const uniqueMap = new Map<string, PasteItemDto>();
      for (const item of targets) {
        if (!uniqueMap.has(item.id)) uniqueMap.set(item.id, item);
      }
      const uniqueItems = Array.from(uniqueMap.values());
      if (uniqueItems.length === 0) return;

      const pinnedCount = uniqueItems.filter((it) => it.is_pinned).length;
      if (pinnedCount > 0 || uniqueItems.length > 1) {
        const fallbackFocus =
          typeof document !== "undefined" && document.activeElement instanceof HTMLElement
            ? document.activeElement
            : null;
        setPendingDeleteConfirm({
          items: uniqueItems,
          pinnedCount,
          onConfirmed: options?.onConfirmed,
          restoreFocusEl: options?.restoreFocusEl ?? fallbackFocus,
        });
        return;
      }

      executeDeleteItems(uniqueItems, options?.onConfirmed);
    },
    [executeDeleteItems],
  );

  const handleDeleteItem = useCallback(
    (itemId: string) => {
      const found =
        itemsRef.current.find((it) => it.id === itemId) ??
        activeOtpsRef.current.find((it) => it.id === itemId);
      if (found) {
        requestDeleteItems([found]);
        return;
      }
      const batch = pendingRemovals.enqueue([itemId], localOnlyDeleteRef.current);
      if (batch) {
        setDismissedUndoId(null);
      }
    },
    [requestDeleteItems, pendingRemovals.enqueue],
  );

  const cancelDeleteConfirm = useCallback(() => {
    const current = pendingDeleteConfirmRef.current;
    if (!current) return;
    pendingDeleteConfirmRef.current = null;
    setPendingDeleteConfirm(null);
    restoreFocusElement(current.restoreFocusEl);
  }, [restoreFocusElement]);

  const confirmDelete = useCallback(() => {
    const current = pendingDeleteConfirmRef.current;
    if (!current) return;
    pendingDeleteConfirmRef.current = null;
    setPendingDeleteConfirm(null);
    executeDeleteItems(current.items, current.onConfirmed);
    restoreFocusElement(current.restoreFocusEl);
  }, [executeDeleteItems, restoreFocusElement]);

  const handleUndoLastDelete = useCallback(() => {
    setDismissedUndoId(null);
    void pendingRemovals.undo();
  }, [pendingRemovals.undo]);

  const dismissLatestUndo = useCallback(() => {
    if (pendingRemovals.recentRemoval) {
      setDismissedUndoId(pendingRemovals.recentRemoval.id);
    }
  }, [pendingRemovals.recentRemoval]);

  // Close pending delete confirm and redact/clear content notices immediately if Privacy Veil engages
  useEffect(() => {
    if (privacyVeil) {
      if (pendingDeleteConfirm) {
        setPendingDeleteConfirm(null);
      }
      setOverlayNotice((prev) => {
        if (!prev) return null;
        if (prev.tone !== "error") return null;
        return prev.detail ? { ...prev, detail: undefined } : prev;
      });
    }
  }, [privacyVeil, pendingDeleteConfirm]);

  useDialog(deleteDialogRef, { open: pendingDeleteConfirm !== null, onClose: cancelDeleteConfirm });

  // Support ⌘Z / Ctrl+Z undo inside overlays while any pending or recently committed removal is undoable
  useEffect(() => {
    if (pendingDeleteConfirm || privacyVeil) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      if (isEditableContextTarget(e.target) || isEditableContextTarget(document.activeElement)) return;
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "z") {
        if (!pendingRemovals.canUndo()) return;
        e.preventDefault();
        e.stopPropagation();
        handleUndoLastDelete();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [pendingDeleteConfirm, privacyVeil, pendingRemovals.canUndo, handleUndoLastDelete]);

  const workSafe = workOnly || Boolean(spaces ? spaces.work_safe : tabState?.work_safe);
  const spacesEnabled = workOnly || Boolean(spaces ? spaces.enabled : tabState?.spaces_enabled);

  const foundItems = useHistorySearch(query, !privacyVeil, items);
  const visibleItems = useMemo(() => {
    const loaded = new Set(items.map((it) => it.id));
    const all = foundItems.length ? [...items, ...foundItems.filter((it) => !loaded.has(it.id))] : items;
    return workOnly || pendingRemovals.hiddenIds.size > 0
      ? all.filter((it) => (!workOnly || resolveClipSpace(it) === "work") && !pendingRemovals.hiddenIds.has(it.id))
      : all;
  }, [items, foundItems, pendingRemovals.hiddenIds, workOnly]);

  itemsRef.current = visibleItems;

  const visibleActiveOtps = useMemo(
    () =>
      workOnly || pendingRemovals.hiddenIds.size > 0
        ? activeOtps.filter((it) => (!workOnly || resolveClipSpace(it) === "work") && !pendingRemovals.hiddenIds.has(it.id))
        : activeOtps,
    [activeOtps, pendingRemovals.hiddenIds, workOnly],
  );

  const handleSwitchMode = useCallback(
    (nextMode: OverlayMode) => {
      // A paste still running belongs to the view being left, so it must not bring that view back.
      sessionRef.current += 1;
      setPendingDeleteConfirm(null);
      setMode(nextMode);
      void api.switchQuickOverlayMode(nextMode, {
        initial_query: query,
        initial_device_id: activeDeviceId,
        initial_space: spaceScope,
        privacy_veil: privacyVeilRef.current,
      });
    },
    [query, activeDeviceId, spaceScope],
  );

  const handleEscalateMain = useCallback(
    (itemId?: string) => {
      const trimmedId = itemId?.trim();
      if (trimmedId) {
        const found =
          itemsRef.current.find((it) => it.id === trimmedId) ??
          activeOtpsRef.current.find((it) => it.id === trimmedId);
        if (workSafe && found && resolveClipSpace(found) !== "work") {
          showOverlayNotice("Work Safe is on, so Personal clips are hidden", { tone: "info" });
          return;
        }
      }
      void api.focusMainItem(trimmedId ?? "").then(
        () => closeOverlay(),
        (error) => showOverlayNotice("Couldn't open UniSync", { detail: describeError(error).message, tone: "error" }),
      ).catch(() => {});
    },
    [workSafe, showOverlayNotice, closeOverlay],
  );

  const activeUndoBatch =
    !privacyVeil &&
    pendingRemovals.recentRemoval &&
    pendingRemovals.recentRemoval.id !== dismissedUndoId
      ? pendingRemovals.recentRemoval
      : null;
  const visibleNotice = overlayNotice
    ? {
        message: overlayNotice.message,
        detail: privacyVeil ? undefined : overlayNotice.detail,
        tone: overlayNotice.tone,
      }
    : null;
  const isDeleteConfirmOpen = Boolean(pendingDeleteConfirm);

  const confirmTitle = pendingDeleteConfirm
    ? pendingDeleteConfirm.items.length === 1
      ? "Delete pinned clip?"
      : `Delete ${pendingDeleteConfirm.items.length} clips?`
    : "";

  const confirmDescription = pendingDeleteConfirm
    ? pendingDeleteConfirm.items.length === 1
      ? "This clip is pinned. You can undo this for 60 seconds."
      : pendingDeleteConfirm.pinnedCount > 0
        ? `Includes ${pendingDeleteConfirm.pinnedCount} pinned ${
            pendingDeleteConfirm.pinnedCount === 1 ? "clip" : "clips"
          }. You can undo this for 60 seconds.`
        : `These ${pendingDeleteConfirm.items.length} clips will be deleted from history. You can undo this for 60 seconds.`
    : "";

  const confirmActionLabel = pendingDeleteConfirm
    ? pendingDeleteConfirm.items.length === 1
      ? "Delete"
      : `Delete ${pendingDeleteConfirm.items.length}`
    : "Delete";

  return (
    <main className={`quick-overlay-root mode-${mode}`}>
      {mode === "stack" ? (
        <div className={`stack-shell${targetMeta.peekSide === "left" ? " peek-left" : ""}`}>
          <CopiedStack
            items={visibleItems}
            activeOtps={visibleActiveOtps}
            devices={tabState?.devices ?? []}
            pasteStack={pasteStack}
            onPasteStackChange={setPasteStack}
            query={query}
            onQueryChange={setQuery}
            activeDeviceId={activeDeviceId}
            onActiveDeviceChange={setActiveDeviceId}
            spacesEnabled={spacesEnabled}
            defaultSpaceScope={spaceScope}
            workSafe={workSafe}
            privacyVeil={privacyVeil}
            sessionNonce={sessionNonce}
            targetAppName={targetMeta.appName}
            targetAppId={targetMeta.appId}
            targetIsElevated={targetMeta.isElevated}
            canAutoPaste={targetMeta.canAutoPaste}
            needsPastePermission={targetMeta.needsPastePermission}
            peekSide={targetMeta.peekSide}
            bareDigitsFastPaste={Boolean(hotkeys?.bare_digits_fast_paste)}
            isDeleteConfirmOpen={isDeleteConfirmOpen}
            onPasteItem={handlePasteItem}
            onPinItem={handlePinItem}
            onDeleteItem={handleDeleteItem}
            onDeleteItems={requestDeleteItems}
            onSwitchToShelf={() => handleSwitchMode("shelf")}
            onEscalateMain={handleEscalateMain}
            onDismiss={() => void closeOverlay()}
            onRefresh={() => void refreshWarmCache()}
          />
        </div>
      ) : (
        <QuickShelf
          items={visibleItems}
          activeOtps={visibleActiveOtps}
          tabState={tabState}
          teamBundles={teamBundles}
          peers={peers}
          pasteStack={pasteStack}
          onPasteStackChange={setPasteStack}
          query={query}
          onQueryChange={setQuery}
          activeDeviceId={activeDeviceId}
          onActiveDeviceChange={setActiveDeviceId}
          spacesEnabled={spacesEnabled}
          spaceScope={spaceScope}
          onSpaceScopeChange={(next) => {
            setSpaceScope(next);
            spaceScopeRef.current = next;
            void api.getShelfTabState(next).then(setTabState, () => {});
          }}
          workSafe={workSafe}
          privacyVeil={privacyVeil}
          targetAppName={targetMeta.appName}
          targetIsElevated={targetMeta.isElevated}
          canAutoPaste={targetMeta.canAutoPaste}
          needsPastePermission={targetMeta.needsPastePermission}
          bareDigitsFastPaste={Boolean(hotkeys?.bare_digits_fast_paste)}
          sessionNonce={sessionNonce}
          isDeleteConfirmOpen={isDeleteConfirmOpen}
          onPasteItem={handlePasteItem}
          onPinItem={handlePinItem}
          onPinItems={handlePinItems}
          onDeleteItem={handleDeleteItem}
          onDeleteItems={requestDeleteItems}
          onSwitchToStack={() => handleSwitchMode("stack")}
          onEscalateMain={handleEscalateMain}
          onDismiss={() => void closeOverlay()}
          onRefresh={() => void refreshWarmCache()}
        />
      )}

      {/* Compact In-DOM Undo Banner (shared 60s delayed-deletion safeguard, never steals OS window focus) */}
      {activeUndoBatch && !pendingDeleteConfirm && (
        <div
          role="status"
          aria-live="polite"
          className="overlay-undo-bar"
          style={{
            bottom: mode === "stack" ? 30 : 42,
          }}
          onContextMenu={(e) => {
            e.preventDefault();
            e.stopPropagation();
          }}
        >
          <span className="trunc" style={{ fontWeight: 500 }}>
            {activeUndoBatch.ids.length === 1
              ? "Deleted 1 clip"
              : `Deleted ${activeUndoBatch.ids.length} clips`}
            {pendingRemovals.pending.length > 1
              ? ` · ${pendingRemovals.pending.length} pending`
              : ""}
          </span>
          <button
            type="button"
            className="btn xs em"
            onClick={handleUndoLastDelete}
          >
            <UndoIcon size={10} />
            <span>Undo</span>
          </button>
          <button
            type="button"
            className="btn xs icon-only"
            style={{ width: 19, height: 19 }}
            aria-label="Dismiss undo notice"
            onClick={dismissLatestUndo}
          >
            <CloseIcon size={10} />
          </button>
        </div>
      )}

      {/* Overlay Status / Error Banner (surfaces delete/restore failures; redacts details under Privacy Veil) */}
      {visibleNotice && !pendingDeleteConfirm && (
        <div
          role={visibleNotice.tone === "error" ? "alert" : "status"}
          aria-live={visibleNotice.tone === "error" ? "assertive" : "polite"}
          className="overlay-undo-bar"
          style={{
            bottom:
              mode === "stack"
                ? activeUndoBatch
                  ? 66
                  : 30
                : activeUndoBatch
                  ? 78
                  : 42,
            borderColor:
              visibleNotice.tone === "error" ? "var(--sig-rose)" : "var(--rim-hi)",
          }}
          onContextMenu={(e) => {
            e.preventDefault();
            e.stopPropagation();
          }}
        >
          {visibleNotice.tone === "error" && (
            <AlertTriangleIcon size={12} color="var(--sig-rose)" />
          )}
          <span className="trunc" style={{ fontWeight: 500 }}>
            {visibleNotice.detail
              ? `${visibleNotice.message}: ${visibleNotice.detail}`
              : visibleNotice.message}
          </span>
          <button
            type="button"
            className="btn xs icon-only"
            style={{ width: 19, height: 19 }}
            aria-label="Dismiss notice"
            onClick={() => setOverlayNotice(null)}
          >
            <CloseIcon size={10} />
          </button>
        </div>
      )}

      {/* Compact In-DOM Deletion Confirmation Dialog (stays inside WebView DOM; never hides NSPanel) */}
      {pendingDeleteConfirm && (
        <div
          ref={deleteDialogRef}
          role="alertdialog"
          aria-modal="true"
          aria-labelledby="overlay-delete-confirm-title"
          aria-describedby="overlay-delete-confirm-desc"
          className="overlay-confirm-scrim"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) {
              e.preventDefault();
              cancelDeleteConfirm();
            }
          }}
          onContextMenu={(e) => {
            e.preventDefault();
            e.stopPropagation();
          }}
        >
          <div className="overlay-confirm-card">
            <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
              <AlertTriangleIcon size={15} color="var(--sig-rose)" />
              <h2 id="overlay-delete-confirm-title" className="overlay-confirm-title">
                {confirmTitle}
              </h2>
            </div>
            <p id="overlay-delete-confirm-desc" className="overlay-confirm-desc">
              {confirmDescription}
            </p>
            <div className="overlay-confirm-actions">
              <button
                data-autofocus
                type="button"
                className="btn sm"
                onClick={cancelDeleteConfirm}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn sm danger"
                onClick={confirmDelete}
              >
                <TrashIcon size={11} />
                <span>{confirmActionLabel}</span>
              </button>
            </div>
          </div>
        </div>
      )}
    </main>
  );
}
