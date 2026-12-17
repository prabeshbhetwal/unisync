import { useCallback, useEffect, useState } from "react";
import { api } from "./api";
import { defaults, useAppearance } from "./appearance";
import { CopiedStack } from "./CopiedStack";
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

  const handleDeleteItem = useCallback(
    (itemId: string) => {
      setItems((prev) => prev.filter((it) => it.id !== itemId));
      void api.deleteItem(itemId).then(() => refreshWarmCache(), () => {});
    },
    [refreshWarmCache],
  );

  const handleSwitchMode = useCallback(
    (nextMode: OverlayMode) => {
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
            onPasteItem={handlePasteItem}
            onPinItem={handlePinItem}
            onDeleteItem={handleDeleteItem}
            onSwitchToShelf={() => handleSwitchMode("shelf")}
            onEscalateMain={handleEscalateMain}
            onDismiss={() => void api.hideQuickOverlay()}
          />
        </div>
      ) : (
        <QuickShelf
          items={items}
          activeOtps={activeOtps}
          tabState={tabState}
          teamBundles={teamBundles}
          peers={peers}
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
          onPasteItem={handlePasteItem}
          onPinItem={handlePinItem}
          onDeleteItem={handleDeleteItem}
          onSwitchToStack={() => handleSwitchMode("stack")}
          onEscalateMain={handleEscalateMain}
          onDismiss={() => void api.hideQuickOverlay()}
          onRefresh={() => void refreshWarmCache(spaceScope)}
        />
      )}
    </main>
  );
}
