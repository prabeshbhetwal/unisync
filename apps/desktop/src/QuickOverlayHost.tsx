import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "./api";
import { defaults, useAppearance } from "./appearance";
import { isEditableContextTarget } from "./clip-context-menu";
import { CopiedStack } from "./CopiedStack";
import { PENDING_UNDO_MS, resolveClipSpace, usePendingRemovals } from "./history";
import { AlertTriangleIcon, CloseIcon, TrashIcon, UndoIcon } from "./icons";
import { QuickShelf } from "./QuickShelf";
import type {
  Appearance,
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
} from "./types";

const EMPTY_PASTE_STACK: PasteStackStateDto = {
  armed: false,
  mode: "fifo",
  items: [],
  can_undo_last_pop: false,
  last_popped_item: null,
  last_popped_at_ms: null,
  auto_pop_experimental: false,
};

export interface OverlayPrivacyVeilStatus {
  privacy_veil?: boolean | null;
  capture_paused?: boolean;
  arrivals_paused?: boolean;
  capture_enabled?: boolean;
  remote_arrivals?: boolean;
}

/**
 * Resolves the effective Privacy Veil state for Quick Overlays.
 * Explicit `privacy_veil` signals (`true` / `false`) always win; otherwise an already-active
 * veil is preserved independently of capture/arrival preferences so cache refreshes never
 * clear an explicitly engaged veil.
 */
export function resolveOverlayPrivacyVeil(
  currentVeil: boolean,
  explicitEventVeil: boolean | null | undefined,
  status?: OverlayPrivacyVeilStatus | null,
): boolean {
  if (typeof explicitEventVeil === "boolean") {
    return explicitEventVeil;
  }
  if (status && typeof status.privacy_veil === "boolean") {
    return status.privacy_veil;
  }
  if (currentVeil) {
    return true;
  }
  if (!status) {
    return false;
  }
  const capturePaused =
    typeof status.capture_paused === "boolean"
      ? status.capture_paused
      : typeof status.capture_enabled === "boolean"
        ? !status.capture_enabled
        : false;
  const arrivalsPaused =
    typeof status.arrivals_paused === "boolean"
      ? status.arrivals_paused
      : typeof status.remote_arrivals === "boolean"
        ? !status.remote_arrivals
        : false;
  return capturePaused && arrivalsPaused;
}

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

/**
 * Single Pre-Warmed `?window=quick-overlay` Host (CD-12).
 * Switches in <4ms between `<CopiedStack />` and `<QuickShelf />` while preserving
 * the warm 50+ item cache, active search query, device filter, and Space scope.
 */
export function QuickOverlayHost() {
  const [appearance, setAppearance] = useState<Appearance>(defaults);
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
  const [spaceScope, setSpaceScope] = useState<SpaceScope>("personal");
  const [privacyVeil, setPrivacyVeil] = useState<boolean>(() => {
    if (typeof window === "undefined") return false;
    const params = new URLSearchParams(window.location.search);
    return params.get("privacy_veil") === "true";
  });
  const [workSafeHint, setWorkSafeHint] = useState(false);
  const [localOnlyDelete, setLocalOnlyDelete] = useState(false);
  const [targetMeta, setTargetMeta] = useState<{
    appName: string | null;
    appId: string | null;
    isElevated: boolean;
    canAutoPaste: boolean;
    peekSide: "right" | "left";
  }>({
    appName: null,
    appId: null,
    isElevated: false,
    canAutoPaste: true,
    peekSide: "right",
  });
  const [sessionNonce, setSessionNonce] = useState(0);
  const [pendingDeleteConfirm, setPendingDeleteConfirm] =
    useState<PendingOverlayDeleteConfirm | null>(null);
  const [dismissedUndoId, setDismissedUndoId] = useState<string | null>(null);
  const [overlayNotice, setOverlayNotice] = useState<OverlayNoticeState | null>(null);

  const cancelBtnRef = useRef<HTMLButtonElement>(null);
  const confirmBtnRef = useRef<HTMLButtonElement>(null);
  const pendingDeleteConfirmRef = useRef<PendingOverlayDeleteConfirm | null>(pendingDeleteConfirm);
  const itemsRef = useRef<PasteItemDto[]>(items);
  const activeOtpsRef = useRef<PasteItemDto[]>(activeOtps);
  const privacyVeilRef = useRef<boolean>(privacyVeil);
  const localOnlyDeleteRef = useRef<boolean>(localOnlyDelete);
  const noticeTimerRef = useRef<number>(0);
  const veilEpochRef = useRef<number>(0);
  const refreshSeqRef = useRef<number>(0);
  pendingDeleteConfirmRef.current = pendingDeleteConfirm;
  itemsRef.current = items;
  activeOtpsRef.current = activeOtps;
  privacyVeilRef.current = privacyVeil;
  localOnlyDeleteRef.current = localOnlyDelete;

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
      noticeTimerRef.current = window.setTimeout(
        () => setOverlayNotice(null),
        tone === "error" ? 4500 : 2400,
      );
    },
    [],
  );

  useEffect(() => () => window.clearTimeout(noticeTimerRef.current), []);

  useAppearance(appearance);

  useEffect(() => {
    document.documentElement.dataset.window = "quick-overlay";
    document.documentElement.dataset.surface = mode === "shelf" ? "quick-shelf" : "copied-stack";
    return () => {
      delete document.documentElement.dataset.window;
      delete document.documentElement.dataset.surface;
    };
  }, [mode]);

  const refreshWarmCache = useCallback(
    async (spaceOverride?: SpaceScope, explicitVeilOverride?: boolean | null) => {
      const refreshSeq = ++refreshSeqRef.current;
      const startVeilEpoch = veilEpochRef.current;
      try {
        const [list, otps, shelfState, inbox, status, spaceState, stackState, hk] = await Promise.all([
          api.listItems({ limit: 80, offset: 0, sortOrder: "chronological" }).catch(() => [] as PasteItemDto[]),
          api.listActiveOtps().catch(() => [] as PasteItemDto[]),
          api.getShelfTabState(spaceOverride ?? null).catch(() => null),
          api.listTeamInbox().catch(() => [] as TeamInboxBundleDto[]),
          api.getStatus().catch(() => null),
          api.getSpacesState().catch(() => null),
          api.getPasteStackState().catch(() => EMPTY_PASTE_STACK),
          api.getHotkeyPrefs().catch(() => null),
        ]);
        // Drop stale out-of-order refresh completions so earlier requests cannot roll back newer state.
        if (refreshSeq !== refreshSeqRef.current) return;
        setItems(list);
        setActiveOtps(otps);
        if (shelfState) setTabState(shelfState);
        setTeamBundles(inbox);
        if (status) {
          setPeers(status.peers);
          setLocalOnlyDelete(Boolean(status.local_only_delete));
          // Never apply a stale explicitVeilOverride or pre-unveil status after veilEpochRef advanced.
          if (veilEpochRef.current === startVeilEpoch) {
            const explicitVeil =
              typeof explicitVeilOverride === "boolean" ? explicitVeilOverride : null;
            setPrivacyVeil((current) => {
              const next = resolveOverlayPrivacyVeil(current, explicitVeil, status);
              privacyVeilRef.current = next;
              return next;
            });
          }
        }
        if (spaceState) {
          setSpaces(spaceState);
          setWorkSafeHint(Boolean(spaceState.work_safe));
          if (!spaceOverride) {
            setSpaceScope(spaceState.work_safe ? "work" : spaceState.active_scope);
          }
        }
        setPasteStack(stackState);
        if (hk) setHotkeys(hk);
      } catch {
        // Non-fatal in non-Tauri preview
      }
    },
    [],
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
            ? `Couldn't remove ${count} clips`
            : "Couldn't remove clip"
          : count > 1
            ? `Couldn't restore ${count} clips`
            : "Couldn't restore clip";
      const detail =
        error instanceof Error && error.message
          ? error.message
          : typeof error === "string" && error.trim()
            ? error.trim()
            : undefined;
      showOverlayNotice(message, { detail, tone: "error" });
      void refreshWarmCache();
    },
  });

  useEffect(() => {
    void api.getAppearance().then(setAppearance, () => {});
    void refreshWarmCache();
  }, [refreshWarmCache]);

  useEffect(() => {
    const stops = [
      api.onOverlayOpen((payload: OverlayOpenPayload) => {
        setMode(payload.mode);
        setSessionNonce((n) => n + 1);
        setPendingDeleteConfirm(null);
        if (payload.initial_query !== undefined) setQuery(payload.initial_query);
        if (payload.initial_device_id !== undefined) setActiveDeviceId(payload.initial_device_id);
        if (payload.initial_space !== undefined) setSpaceScope(payload.initial_space);
        if (typeof payload.work_safe === "boolean") setWorkSafeHint(payload.work_safe);
        const explicitVeil =
          typeof payload.privacy_veil === "boolean" ? payload.privacy_veil : null;
        if (explicitVeil !== null) {
          veilEpochRef.current += 1;
          setPrivacyVeil((current) => {
            const next = resolveOverlayPrivacyVeil(current, explicitVeil, null);
            privacyVeilRef.current = next;
            return next;
          });
        }
        setTargetMeta((prev) => ({
          appName: payload.target_app_name ?? prev.appName,
          appId: payload.target_app_id ?? prev.appId,
          isElevated: payload.target_is_elevated ?? false,
          canAutoPaste: payload.can_auto_paste ?? true,
          peekSide: payload.peek_side ?? prev.peekSide,
        }));
        void refreshWarmCache(payload.initial_space, explicitVeil);
      }),
      api.onEngineChanged(() => {
        void refreshWarmCache();
      }),
      api.onOtpArrival((arrival) => {
        setActiveOtps((prev) => [arrival.item, ...prev.filter((i) => i.id !== arrival.item.id)]);
      }),
      api.onOtpExpired((expired) => {
        setActiveOtps((prev) => prev.filter((i) => i.id !== expired.item_id));
      }),
      api.onSpacesChanged((nextSpaces) => {
        setSpaces(nextSpaces);
        setWorkSafeHint(Boolean(nextSpaces.work_safe));
        setSpaceScope(nextSpaces.work_safe ? "work" : nextSpaces.active_scope);
        void api.getShelfTabState(nextSpaces.active_scope).then(setTabState, () => {});
      }),
      api.onPasteStackChanged((nextStack) => {
        setPasteStack(nextStack);
      }),
    ];
    for (const s of stops) void s.catch(() => {});
    return () => {
      for (const s of stops) void s.then((u) => u(), () => {});
    };
  }, [refreshWarmCache]);

  const handlePasteItem = useCallback(
    (item: PasteItemDto, opts: { plainTextOnly: boolean; autoPaste: boolean }) => {
      const effectiveAutoPaste = opts.autoPaste && targetMeta.canAutoPaste && !targetMeta.isElevated;
      const promise = item.otp_info
        ? effectiveAutoPaste
          ? api.pasteOtpItem(item.id)
          : api.copyOtpItem(item.id)
        : api.pasteItem(item.id, opts.plainTextOnly, effectiveAutoPaste, true);
      void promise.catch(() => {}).finally(() => {
        void api.hideQuickOverlay();
      });
    },
    [targetMeta.canAutoPaste, targetMeta.isElevated],
  );

  const handlePinItem = useCallback(
    (itemId: string, pinned: boolean) => {
      setItems((prev) => prev.map((it) => (it.id === itemId ? { ...it, is_pinned: pinned } : it)));
      void api.setPinned(itemId, pinned).then(() => refreshWarmCache(), () => {});
    },
    [refreshWarmCache],
  );

  const handlePinItems = useCallback(
    (itemIds: string[], pinned: boolean) => {
      const uniqueIds = Array.from(new Set(itemIds));
      if (uniqueIds.length === 0) return;
      const idSet = new Set(uniqueIds);
      setItems((prev) =>
        prev.map((it) => (idSet.has(it.id) ? { ...it, is_pinned: pinned } : it)),
      );
      void Promise.allSettled(uniqueIds.map((id) => api.setPinned(id, pinned))).then(() =>
        refreshWarmCache(),
      );
    },
    [refreshWarmCache],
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

  // Focus confirm button and intercept Escape/Enter/Tab inside the in-DOM delete confirmation dialog
  useEffect(() => {
    if (!pendingDeleteConfirm) return;
    confirmBtnRef.current?.focus({ preventScroll: true });

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation?.();
        cancelDeleteConfirm();
        return;
      }
      if (e.key === "Tab") {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation?.();
        const cancelEl = cancelBtnRef.current;
        const confirmEl = confirmBtnRef.current;
        if (document.activeElement === cancelEl) {
          confirmEl?.focus({ preventScroll: true });
        } else {
          cancelEl?.focus({ preventScroll: true });
        }
        return;
      }
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation?.();
        if (document.activeElement === cancelBtnRef.current) {
          cancelDeleteConfirm();
        } else {
          confirmDelete();
        }
        return;
      }
      // Block background shortcuts and CD-03 Type-Anywhere while confirmation dialog is open
      e.preventDefault();
      e.stopPropagation();
      e.stopImmediatePropagation?.();
    };

    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [pendingDeleteConfirm, cancelDeleteConfirm, confirmDelete]);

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

  const workSafe = Boolean(spaces ? spaces.work_safe : (tabState?.work_safe ?? workSafeHint));
  const spacesEnabled = Boolean(spaces?.enabled || tabState?.spaces_enabled);

  const visibleItems = useMemo(
    () =>
      pendingRemovals.hiddenIds.size === 0
        ? items
        : items.filter((it) => !pendingRemovals.hiddenIds.has(it.id)),
    [items, pendingRemovals.hiddenIds],
  );

  const visibleActiveOtps = useMemo(
    () =>
      pendingRemovals.hiddenIds.size === 0
        ? activeOtps
        : activeOtps.filter((it) => !pendingRemovals.hiddenIds.has(it.id)),
    [activeOtps, pendingRemovals.hiddenIds],
  );

  const handleSwitchMode = useCallback(
    (nextMode: OverlayMode) => {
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
          showOverlayNotice("Work Safe is ON · Personal Space locked", { tone: "info" });
          return;
        }
        void api.focusMainItem(trimmedId);
      } else {
        void api.focusMainItem("");
      }
      void api.hideQuickOverlay();
    },
    [workSafe, showOverlayNotice],
  );

  const handleUnveil = useCallback(() => {
    veilEpochRef.current += 1;
    privacyVeilRef.current = false;
    setPrivacyVeil(false);
    void api.setRemoteArrivals(true).catch(() => {});
    void api.setCaptureEnabled(true).catch(() => {});
  }, []);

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
      ? "Remove pinned item?"
      : `Remove ${pendingDeleteConfirm.items.length} clips?`
    : "";

  const confirmDescription = pendingDeleteConfirm
    ? pendingDeleteConfirm.items.length === 1
      ? "This clip is pinned. You can undo the removal for 60 seconds."
      : pendingDeleteConfirm.pinnedCount > 0
        ? `Includes ${pendingDeleteConfirm.pinnedCount} pinned ${
            pendingDeleteConfirm.pinnedCount === 1 ? "clip" : "clips"
          }. You can undo the removal for 60 seconds.`
        : `These ${pendingDeleteConfirm.items.length} clips will be removed from history. You can undo the removal for 60 seconds.`
    : "";

  const confirmActionLabel = pendingDeleteConfirm
    ? pendingDeleteConfirm.items.length === 1
      ? "Remove"
      : `Remove ${pendingDeleteConfirm.items.length}`
    : "Remove";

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
            onUnveil={handleUnveil}
            targetAppName={targetMeta.appName}
            targetAppId={targetMeta.appId}
            targetIsElevated={targetMeta.isElevated}
            canAutoPaste={targetMeta.canAutoPaste}
            peekSide={targetMeta.peekSide}
            bareDigitsFastPaste={Boolean(hotkeys?.bare_digits_fast_paste)}
            isDeleteConfirmOpen={isDeleteConfirmOpen}
            onPasteItem={handlePasteItem}
            onPinItem={handlePinItem}
            onDeleteItem={handleDeleteItem}
            onDeleteItems={requestDeleteItems}
            onSwitchToShelf={() => handleSwitchMode("shelf")}
            onEscalateMain={handleEscalateMain}
            onDismiss={() => void api.hideQuickOverlay()}
            onRefresh={() => void refreshWarmCache(spaceScope)}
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
          spaceScope={spaceScope}
          onSpaceScopeChange={(next) => {
            setSpaceScope(next);
            void api.getShelfTabState(next).then(setTabState, () => {});
          }}
          workSafe={workSafe}
          privacyVeil={privacyVeil}
          onUnveil={handleUnveil}
          targetAppName={targetMeta.appName}
          targetIsElevated={targetMeta.isElevated}
          canAutoPaste={targetMeta.canAutoPaste}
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
          onDismiss={() => void api.hideQuickOverlay()}
          onRefresh={() => void refreshWarmCache(spaceScope)}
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
          <span className="trunc" style={{ fontWeight: 560 }}>
            {activeUndoBatch.ids.length === 1
              ? "Removed 1 clip"
              : `Removed ${activeUndoBatch.ids.length} clips`}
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
          <span className="trunc" style={{ fontWeight: 560 }}>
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
                ref={cancelBtnRef}
                type="button"
                className="btn sm"
                onClick={cancelDeleteConfirm}
              >
                Cancel
              </button>
              <button
                ref={confirmBtnRef}
                type="button"
                className="btn sm rose"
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
