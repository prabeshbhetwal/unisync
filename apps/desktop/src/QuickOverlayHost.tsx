import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "./api";
import { defaults, useAppearance } from "./appearance";
import { isEditableContextTarget } from "./clip-context-menu";
import { CopiedStack } from "./CopiedStack";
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

const OVERLAY_UNDO_MS = 60_000;
const MAX_OVERLAY_UNDO_BATCHES = 5;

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

interface OverlayUndoBatch {
  id: string;
  items: PasteItemDto[];
  expiresAtMs: number;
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
  const [privacyVeil, setPrivacyVeil] = useState(false);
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
  const [undoBatches, setUndoBatches] = useState<OverlayUndoBatch[]>([]);

  const cancelBtnRef = useRef<HTMLButtonElement>(null);
  const confirmBtnRef = useRef<HTMLButtonElement>(null);
  const pendingDeleteConfirmRef = useRef<PendingOverlayDeleteConfirm | null>(pendingDeleteConfirm);
  const itemsRef = useRef<PasteItemDto[]>(items);
  const activeOtpsRef = useRef<PasteItemDto[]>(activeOtps);
  pendingDeleteConfirmRef.current = pendingDeleteConfirm;
  itemsRef.current = items;
  activeOtpsRef.current = activeOtps;

  useAppearance(appearance);

  useEffect(() => {
    document.documentElement.dataset.window = "quick-overlay";
    document.documentElement.dataset.surface = mode === "shelf" ? "quick-shelf" : "copied-stack";
    return () => {
      delete document.documentElement.dataset.window;
      delete document.documentElement.dataset.surface;
    };
  }, [mode]);

  const refreshWarmCache = useCallback(async (spaceOverride?: SpaceScope) => {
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
      setItems(list);
      setActiveOtps(otps);
      if (shelfState) setTabState(shelfState);
      setTeamBundles(inbox);
      if (status) {
        setPeers(status.peers);
        setPrivacyVeil(!status.remote_arrivals && !status.capture_enabled);
      }
      if (spaceState) {
        setSpaces(spaceState);
        if (!spaceOverride) {
          setSpaceScope(spaceState.work_safe ? "work" : spaceState.active_scope);
        }
      }
      setPasteStack(stackState);
      if (hk) setHotkeys(hk);
    } catch {
      // Non-fatal in non-Tauri preview
    }
  }, []);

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
        if (payload.privacy_veil !== undefined) setPrivacyVeil(payload.privacy_veil);
        setTargetMeta((prev) => ({
          appName: payload.target_app_name ?? prev.appName,
          appId: payload.target_app_id ?? prev.appId,
          isElevated: payload.target_is_elevated ?? false,
          canAutoPaste: payload.can_auto_paste ?? true,
          peekSide: payload.peek_side ?? prev.peekSide,
        }));
        void refreshWarmCache(payload.initial_space);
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

      const idSet = new Set(uniqueItems.map((it) => it.id));
      setItems((prev) => prev.filter((it) => !idSet.has(it.id)));
      setActiveOtps((prev) => prev.filter((it) => !idSet.has(it.id)));
      onConfirmed?.();

      const now = Date.now();
      const batch: OverlayUndoBatch = {
        id: `${now}-${Math.random().toString(36).slice(2, 8)}`,
        items: uniqueItems,
        expiresAtMs: now + OVERLAY_UNDO_MS,
      };
      setUndoBatches((prev) => [
        ...prev.filter((entry) => entry.expiresAtMs > now).slice(-(MAX_OVERLAY_UNDO_BATCHES - 1)),
        batch,
      ]);

      void Promise.allSettled(uniqueItems.map((it) => api.deleteItem(it.id))).then(() =>
        refreshWarmCache(),
      );
    },
    [refreshWarmCache],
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
      setItems((prev) => prev.filter((it) => it.id !== itemId));
      setActiveOtps((prev) => prev.filter((it) => it.id !== itemId));
      void api.deleteItem(itemId).then(() => refreshWarmCache(), () => {});
    },
    [requestDeleteItems, refreshWarmCache],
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
    const now = Date.now();
    const valid = undoBatches.filter((b) => b.expiresAtMs > now);
    const latest = valid[valid.length - 1];
    if (!latest) {
      setUndoBatches([]);
      return;
    }

    setUndoBatches(valid.slice(0, -1));
    setItems((prev) => {
      const existingIds = new Set(prev.map((it) => it.id));
      const restoredRegular = latest.items.filter((it) => !it.otp_info && !existingIds.has(it.id));
      if (restoredRegular.length === 0) return prev;
      return [...restoredRegular, ...prev].sort((a, b) => b.updated_ms - a.updated_ms);
    });
    setActiveOtps((prev) => {
      const existingIds = new Set(prev.map((it) => it.id));
      const restoredOtps = latest.items.filter(
        (it) => Boolean(it.otp_info) && (!it.expires_at_ms || it.expires_at_ms > now) && !existingIds.has(it.id),
      );
      if (restoredOtps.length === 0) return prev;
      return [...restoredOtps, ...prev];
    });

    void Promise.allSettled(latest.items.map((it) => api.restoreItem(it.id))).then(() =>
      refreshWarmCache(),
    );
  }, [undoBatches, refreshWarmCache]);

  const dismissLatestUndo = useCallback(() => {
    setUndoBatches((prev) => prev.slice(0, -1));
  }, []);

  // Expire undo banner automatically when its 60s window elapses
  useEffect(() => {
    if (undoBatches.length === 0) return;
    const nextExpiry = Math.min(...undoBatches.map((b) => b.expiresAtMs));
    const delay = Math.max(0, nextExpiry - Date.now()) + 50;
    const timer = window.setTimeout(() => {
      const now = Date.now();
      setUndoBatches((prev) => prev.filter((b) => b.expiresAtMs > now));
    }, delay);
    return () => window.clearTimeout(timer);
  }, [undoBatches]);

  // Close pending delete confirm immediately if Privacy Veil engages
  useEffect(() => {
    if (privacyVeil && pendingDeleteConfirm) {
      setPendingDeleteConfirm(null);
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

  // Support ⌘Z / Ctrl+Z undo inside overlays while an undo batch is active
  useEffect(() => {
    if (undoBatches.length === 0 || pendingDeleteConfirm || privacyVeil) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      if (isEditableContextTarget(e.target) || isEditableContextTarget(document.activeElement)) return;
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "z") {
        e.preventDefault();
        e.stopPropagation();
        handleUndoLastDelete();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [undoBatches.length, pendingDeleteConfirm, privacyVeil, handleUndoLastDelete]);

  const handleSwitchMode = useCallback(
    (nextMode: OverlayMode) => {
      setPendingDeleteConfirm(null);
      setMode(nextMode);
      void api.switchQuickOverlayMode(nextMode, {
        initial_query: query,
        initial_device_id: activeDeviceId,
        initial_space: spaceScope,
      });
    },
    [query, activeDeviceId, spaceScope],
  );

  const handleEscalateMain = useCallback((itemId?: string) => {
    if (itemId) {
      void api.focusMainItem(itemId);
    } else {
      void api.focusMainItem("");
    }
    void api.hideQuickOverlay();
  }, []);

  const handleUnveil = useCallback(() => {
    setPrivacyVeil(false);
    void api.setRemoteArrivals(true).catch(() => {});
    void api.setCaptureEnabled(true).catch(() => {});
  }, []);

  const workSafe = Boolean(spaces?.work_safe || tabState?.work_safe);
  const spacesEnabled = Boolean(spaces?.enabled || tabState?.spaces_enabled);
  const activeUndoBatch = !privacyVeil && undoBatches.length > 0
    ? undoBatches[undoBatches.length - 1]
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
            items={items}
            activeOtps={activeOtps}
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
          items={items}
          activeOtps={activeOtps}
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

      {/* Compact In-DOM Undo Banner (60s restorable removal, never steals OS window focus) */}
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
            {activeUndoBatch.items.length === 1
              ? "Removed 1 clip"
              : `Removed ${activeUndoBatch.items.length} clips`}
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
