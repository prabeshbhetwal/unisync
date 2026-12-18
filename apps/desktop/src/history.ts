import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, getClipSpaceOverride } from "./api";
import type { ClipActions } from "./clips";
import {
  areAllVisibleSelected,
  buildHistoryScopeKey,
  buildAnnotatedHistoryGroups,
  computeScopeLoadDelayMs,
  computeVisibleTotalCount,
  HistoryPagingController,
  PAGE_SIZE,
  toggleSelectAllVisible,
  type HistoryScope,
  type HistorySectionLabel,
} from "./history-paging";
import type { ClipKind, HistorySummary, PasteItemDto, SmartLens, SpaceId, SpaceScope } from "./types";

const undoMs = 60_000;
const pendingKey = "unisync.pending-removals";

export interface PendingRemoval {
  id: string;
  ids: string[];
  expires: number;
  localOnly: boolean;
}

type Notice = (title: string, detail?: string) => void;
type Confirm = { title: string; description: string; action: string; confirm: () => void };

function restoreRemovals(): PendingRemoval[] {
  try {
    const data: unknown = JSON.parse(localStorage.getItem(pendingKey) ?? "[]");
    if (Array.isArray(data)) {
      return data
        .filter(
          (entry): entry is Partial<PendingRemoval> & { ids: string[]; expires: number; localOnly: boolean } =>
            Boolean(entry) &&
            Number.isFinite(entry.expires) &&
            typeof entry.localOnly === "boolean" &&
            Array.isArray(entry.ids) &&
            entry.ids.length > 0 &&
            entry.ids.every((id: unknown) => typeof id === "string"),
        )
        .map((entry, index) => ({
          id: typeof entry.id === "string" && entry.id ? entry.id : `restored-${entry.expires}-${index}`,
          ids: entry.ids,
          expires: entry.expires,
          localOnly: entry.localOnly,
        }));
    }
  } catch { /* Stored state is optional. */ }
  return [];
}

/** Pure helper for Shift+Arrow / Shift+Click range selection that properly supports shrinking and defaults anchor. */
export function computeRangeSelection(params: {
  items: readonly { id: string }[];
  anchorId: string | null;
  targetId: string;
  baseSelection: readonly string[];
}): string[] {
  const { items, anchorId, targetId, baseSelection } = params;
  const from = items.findIndex(item => item.id === anchorId);
  const to = items.findIndex(item => item.id === targetId);
  if (from < 0 || to < 0) {
    return baseSelection.includes(targetId)
      ? baseSelection.filter(value => value !== targetId)
      : [...baseSelection, targetId];
  }
  const span = items.slice(Math.min(from, to), Math.max(from, to) + 1).map(item => item.id);
  if (from > to) span.reverse();
  const seen = new Set<string>(baseSelection);
  const out = [...baseSelection];
  for (const id of span) {
    if (!seen.has(id)) {
      seen.add(id);
      out.push(id);
    }
  }
  return out;
}

/** Promotes a re-copied clip into canonical history order (`is_pinned DESC, updated_ms DESC, id DESC`) without duplicates. */
export function promoteClipInList(
  records: readonly PasteItemDto[],
  promoted: PasteItemDto,
): PasteItemDto[] {
  const next = [promoted, ...records.filter(record => record.id !== promoted.id)];
  return next.sort(
    (a, b) =>
      Number(b.is_pinned) - Number(a.is_pinned) ||
      b.updated_ms - a.updated_ms ||
      (b.id > a.id ? 1 : b.id < a.id ? -1 : 0),
  );
}

/** Groups a clip into Pinned / Today / Yesterday / Earlier using its recency (`updated_ms`). */
export function historySectionFor(
  item: Pick<PasteItemDto, "is_pinned" | "updated_ms">,
  now: number,
): HistorySectionLabel {
  if (item.is_pinned) return "Pinned";
  const today = new Date(now);
  today.setHours(0, 0, 0, 0);
  const yesterday = new Date(today);
  yesterday.setDate(yesterday.getDate() - 1);
  if (item.updated_ms >= today.getTime()) return "Today";
  return item.updated_ms >= yesterday.getTime() ? "Yesterday" : "Earlier";
}

/** Infers deterministic Space for a clip when backend has not yet stamped `space_id` (CD-17). */
export function resolveClipSpace(item: PasteItemDto): SpaceId {
  const override = getClipSpaceOverride(item.id);
  if (override?.space_id) return override.space_id;
  if (item.space_id) return item.space_id;
  const app = `${item.source_app_name || ""} ${item.source_app_id || ""}`.toLowerCase();
  if (/(code|vscode|slack|figma|linear|jira|notion|terminal|iterm|intellij|xcode|cursor|warp|github)/.test(app)) {
    return "work";
  }
  return "personal";
}

/** Sorts active unexpired 2FA OTPs to Slot 1 while preserving chronological recency (CD-14). */
export function sortWithOtpPriority(records: readonly PasteItemDto[], now: number): PasteItemDto[] {
  const activeOtps: PasteItemDto[] = [];
  const rest: PasteItemDto[] = [];
  for (const item of records) {
    const isActiveOtp = Boolean(item.otp_info) && (!item.expires_at_ms || item.expires_at_ms > now);
    if (isActiveOtp) activeOtps.push(item);
    else rest.push(item);
  }
  return [...activeOtps, ...rest];
}

function hydrateVisibleRecords(
  records: readonly PasteItemDto[],
  hidden: ReadonlySet<string>,
): PasteItemDto[] {
  return records
    .filter(clip => !hidden.has(clip.id))
    .map(clip => {
      const override = getClipSpaceOverride(clip.id);
      const resolvedSpace = override?.space_id ?? clip.space_id ?? resolveClipSpace(clip);
      return {
        ...clip,
        space_id: resolvedSpace,
        is_bridged: override?.is_bridged ?? clip.is_bridged ?? false,
        bridged_expires_at_ms: override?.bridged_expires_at_ms ?? clip.bridged_expires_at_ms ?? null,
      };
    });
}

function filterHydratedRecords(
  hydrated: readonly PasteItemDto[],
  params: {
    originDeviceId: string | null;
    spacesEnabled: boolean;
    activeSpace: SpaceScope;
    now: number;
  },
): PasteItemDto[] {
  let filtered = hydrated;
  if (params.originDeviceId) {
    filtered = filtered.filter(clip => clip.origin_device_id === params.originDeviceId);
  }
  if (params.spacesEnabled && params.activeSpace !== "both") {
    filtered = filtered.filter(clip => {
      if (clip.space_id === params.activeSpace) return true;
      if (clip.is_bridged && (!clip.bridged_expires_at_ms || clip.bridged_expires_at_ms > params.now)) {
        return true;
      }
      return false;
    });
  }
  return sortWithOtpPriority(filtered, params.now);
}

export function useHistory({
  enabled,
  version,
  localOnly,
  nativeClipboard,
  spacesEnabled = false,
  activeSpace = "both",
  originDeviceId = null,
  refresh,
  notify,
  confirm,
  onBeforeLiveUpdate,
  onScopeReset,
}: {
  enabled: boolean;
  version: number;
  localOnly: boolean;
  nativeClipboard: boolean;
  spacesEnabled?: boolean;
  activeSpace?: SpaceScope;
  originDeviceId?: string | null;
  refresh: () => void;
  notify: Notice;
  confirm: (value: Confirm) => void;
  onBeforeLiveUpdate?: () => void;
  onScopeReset?: () => void;
}) {
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<ClipKind | null>(null);
  const [smartLens, setSmartLens] = useState<SmartLens | null>(null);
  const [tag, setTag] = useState("");
  const [pinned, setPinned] = useState(false);
  const [retryNonce, setRetryNonce] = useState(0);
  const [summary, setSummary] = useState<HistorySummary>();
  const [active, setActive] = useState<string | null>(null);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [pending, setPending] = useState<PendingRemoval[]>(restoreRemovals);
  const [now, setNow] = useState(() => Date.now());
  const [pasting, setPasting] = useState(false);
  const [announcement, setAnnouncement] = useState<{ seq: number; text: string } | null>(null);

  const currentScope = useMemo<HistoryScope>(
    () => ({
      query,
      kind,
      smartLens,
      tag,
      pinned,
      originDeviceId: originDeviceId ?? null,
      spacesEnabled,
      activeSpace,
    }),
    [query, kind, smartLens, tag, pinned, originDeviceId, spacesEnabled, activeSpace],
  );
  const scopeKey = useMemo(() => buildHistoryScopeKey(currentScope), [currentScope]);

  const controllerRef = useRef<HistoryPagingController | null>(null);
  if (!controllerRef.current) {
    controllerRef.current = new HistoryPagingController(currentScope, {
      fetchPage: api.searchItemsPage,
      pageSize: PAGE_SIZE,
    });
  }
  const controller = controllerRef.current;

  const [pagingState, setPagingState] = useState(() => controller.getState());

  const committing = useRef(new Set<string>());
  const cancelledCommits = useRef(new Set<string>());
  const recentlyCommitted = useRef<{ ids: string[]; expires: number }[]>([]);
  const anchor = useRef<string | null>(null);
  const rangeBase = useRef<string[]>([]);
  const announcementSeq = useRef(0);
  const scopeRef = useRef(currentScope);
  const versionRef = useRef(version);
  const lastScopeKeyRef = useRef<string | null>(null);
  const lastQueryRef = useRef(query);
  const lastVersionRef = useRef(version);
  const debouncePendingRef = useRef(false);
  const onBeforeLiveUpdateRef = useRef(onBeforeLiveUpdate);
  const onScopeResetRef = useRef(onScopeReset);

  scopeRef.current = currentScope;
  versionRef.current = version;
  onBeforeLiveUpdateRef.current = onBeforeLiveUpdate;
  onScopeResetRef.current = onScopeReset;

  const announce = useCallback((text: string) => {
    setAnnouncement({ seq: ++announcementSeq.current, text });
  }, []);

  useEffect(() => {
    const unsub = controller.subscribe(setPagingState);
    setPagingState(controller.getState());
    return () => {
      unsub();
      controller.dispose();
    };
  }, [controller]);

  // Initial load & scope-change transitions (query, filter, device, space, or manual Retry)
  useEffect(() => {
    if (!enabled) return;
    const activeScopeObj = scopeRef.current;
    const isScopeChange = lastScopeKeyRef.current !== null && lastScopeKeyRef.current !== scopeKey;
    const queryChanged = lastQueryRef.current !== activeScopeObj.query;
    lastScopeKeyRef.current = scopeKey;
    lastQueryRef.current = activeScopeObj.query;
    lastVersionRef.current = versionRef.current;

    if (isScopeChange) {
      setSelectedIds([]);
      anchor.current = null;
      rangeBase.current = [];
      onScopeResetRef.current?.();
    }

    const gen = controller.beginScopeTransition(activeScopeObj);
    const delay = computeScopeLoadDelayMs({
      isScopeChange,
      queryChanged,
      query: activeScopeObj.query,
    });
    debouncePendingRef.current = delay > 0;
    const timer = window.setTimeout(() => {
      debouncePendingRef.current = false;
      void controller.loadInitial(activeScopeObj, { expectedScopeGen: gen });
    }, delay);

    return () => {
      debouncePendingRef.current = false;
      window.clearTimeout(timer);
    };
  }, [enabled, scopeKey, retryNonce, controller]);

  // Background live refresh on engine/mutation version bumps while preserving paged depth
  useEffect(() => {
    if (!enabled) return;
    if (version === lastVersionRef.current) return;
    lastVersionRef.current = version;
    if (debouncePendingRef.current) return;
    void controller.refreshLoadedWindow({
      onBeforeCommit: () => onBeforeLiveUpdateRef.current?.(),
    });
  }, [enabled, version, controller]);

  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    const timer = window.setTimeout(() => {
      void api.historySummary().then(value => { if (!disposed) setSummary(value); }, () => {});
    }, 180);
    return () => {
      disposed = true;
      window.clearTimeout(timer);
    };
  }, [enabled, version]);

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(timer);
  }, []);

  useEffect(() => {
    try {
      localStorage.setItem(pendingKey, JSON.stringify(pending));
    } catch { /* Ignore storage quota errors in restricted environments. */ }
  }, [pending]);

  useEffect(() => {
    if (!enabled || !pending.length) return;
    const commitBatch = (batch: PendingRemoval) => {
      if (committing.current.has(batch.id)) return;
      committing.current.add(batch.id);
      void (async () => {
        let failure: unknown;
        const deleted: string[] = [];
        for (const id of batch.ids) {
          if (cancelledCommits.current.has(batch.id)) break;
          try {
            if (await api.deleteItem(id, batch.localOnly)) deleted.push(id);
          } catch (error) {
            failure = error;
          }
        }
        if (cancelledCommits.current.has(batch.id)) {
          cancelledCommits.current.delete(batch.id);
          for (const id of deleted) {
            try {
              await api.restoreItem(id);
            } catch { /* Best-effort restore of partially committed batch. */ }
          }
          setPending(previous => previous.filter(item => item.id !== batch.id));
          committing.current.delete(batch.id);
          const label = batch.ids.length === 1 ? "Clip restored" : `${batch.ids.length} clips restored`;
          notify(label);
          announce(label);
          refresh();
          return;
        }
        if (deleted.length) {
          controller.removeRecords(deleted, {
            onBeforeCommit: () => onBeforeLiveUpdateRef.current?.(),
          });
          const stamp = Date.now();
          recentlyCommitted.current = [
            ...recentlyCommitted.current.filter(entry => entry.expires > stamp),
            { ids: deleted, expires: stamp + undoMs },
          ];
        }
        setPending(previous => previous.filter(item => item.id !== batch.id));
        committing.current.delete(batch.id);
        if (failure) notify("Some clips couldn't be removed", String(failure));
        refresh();
      })();
    };

    const currentMs = Date.now();
    let earliest = Infinity;
    for (const batch of pending) {
      if (committing.current.has(batch.id)) continue;
      if (batch.expires <= currentMs) {
        commitBatch(batch);
      } else if (batch.expires < earliest) {
        earliest = batch.expires;
      }
    }
    if (!Number.isFinite(earliest)) return;
    const delay = Math.max(0, earliest - currentMs) + 25;
    const timer = window.setTimeout(() => {
      const dueMs = Date.now();
      for (const batch of pending) {
        if (batch.expires <= dueMs) commitBatch(batch);
      }
    }, delay);
    return () => window.clearTimeout(timer);
  }, [pending, enabled, notify, announce, refresh, controller]);

  const hidden = useMemo(() => new Set(pending.flatMap(batch => batch.ids)), [pending]);
  const hiddenRef = useRef(hidden);
  const nowRef = useRef(now);
  hiddenRef.current = hidden;
  nowRef.current = now;

  const countVisibleForRecords = useCallback((records: readonly PasteItemDto[]) => {
    const scope = scopeRef.current;
    const hydrated = hydrateVisibleRecords(records, hiddenRef.current);
    return filterHydratedRecords(hydrated, {
      originDeviceId: scope.originDeviceId,
      spacesEnabled: scope.spacesEnabled,
      activeSpace: scope.activeSpace,
      now: nowRef.current,
    }).length;
  }, []);

  const allHydratedItems = useMemo(
    () => hydrateVisibleRecords(pagingState.records, hidden),
    [pagingState.records, hidden],
  );

  const visibleRecords = useMemo(
    () =>
      filterHydratedRecords(allHydratedItems, {
        originDeviceId: originDeviceId ?? null,
        spacesEnabled,
        activeSpace,
        now,
      }),
    [allHydratedItems, originDeviceId, spacesEnabled, activeSpace, now],
  );

  // Navigation, shift selection and the renderer must agree on the row order.
  const groups = useMemo(
    () => buildAnnotatedHistoryGroups(visibleRecords, now, pagingState.hasMore, historySectionFor),
    [visibleRecords, now, pagingState.hasMore],
  );
  const items = useMemo(() => groups.flatMap(group => group.items), [groups]);

  const totalCount = useMemo(
    () => {
      if (pagingState.hasMore && hidden.size > 0) {
        const loaded = new Set(pagingState.records.map(row => row.id));
        if ([...hidden].some(id => !loaded.has(id))) return null;
      }
      return computeVisibleTotalCount({
        backendTotalCount: pagingState.totalCount,
        loadedRawCount: pagingState.records.length,
        visibleCount: items.length,
        hasMore: pagingState.hasMore,
        clientFiltered: hidden.size > 0 || (spacesEnabled && activeSpace !== "both"),
      });
    },
    [
      hidden,
      pagingState.records,
      pagingState.totalCount,
      pagingState.records.length,
      pagingState.hasMore,
      items.length,
      hidden.size,
      spacesEnabled,
      activeSpace,
    ],
  );

  const activeItem = useMemo(
    () => items.find(item => item.id === active) ?? items[0],
    [items, active],
  );
  const multi = useMemo(() => {
    const visibleIds = new Set(items.map(item => item.id));
    return selectedIds.filter(id => visibleIds.has(id));
  }, [selectedIds, items]);
  const allVisibleSelected = useMemo(
    () => areAllVisibleSelected(multi, items),
    [multi, items],
  );
  const recentRemoval = useMemo(
    () => [...pending].reverse().find(batch => !committing.current.has(batch.id)),
    [pending],
  );

  const patchItem = useCallback((updated: PasteItemDto) => {
    controller.patchRecord(updated);
  }, [controller]);

  const promoteItem = useCallback((promoted: PasteItemDto) => {
    setNow(Date.now());
    controller.promoteRecord(promoted, promoteClipInList, {
      onBeforeCommit: () => onBeforeLiveUpdateRef.current?.(),
    });
  }, [controller]);

  const filters = useCallback((next: {
    query?: string;
    kind?: ClipKind | null;
    smartLens?: SmartLens | null;
    tag?: string;
    pinned?: boolean;
  }) => {
    if (next.query !== undefined) setQuery(next.query);
    if (next.kind !== undefined) setKind(next.kind);
    if (next.smartLens !== undefined) setSmartLens(next.smartLens);
    if (next.tag !== undefined) setTag(next.tag);
    if (next.pinned !== undefined) setPinned(next.pinned);
    setSelectedIds([]);
    anchor.current = null;
    rangeBase.current = [];
  }, []);

  const toggle = useCallback((id: string) => {
    setActive(id);
    anchor.current = id;
    setSelectedIds(previous => {
      const next = previous.includes(id)
        ? previous.filter(value => value !== id)
        : [...previous, id];
      rangeBase.current = next;
      return next;
    });
  }, []);

  const selectAllVisible = useCallback((visibleItems: readonly PasteItemDto[]) => {
    setSelectedIds(prev => {
      const next = toggleSelectAllVisible(prev, visibleItems);
      rangeBase.current = next;
      if (next.length === 0) anchor.current = null;
      return next;
    });
  }, []);

  const select = useCallback((id: string, mode?: "range" | "toggle") => {
    if (mode === "toggle") {
      toggle(id);
      return;
    }
    if (mode === "range") {
      if (!anchor.current) {
        const startId = activeItem?.id ?? items[0]?.id ?? id;
        anchor.current = startId;
        rangeBase.current = selectedIds.filter(value => value !== startId);
      }
      const next = computeRangeSelection({
        items,
        anchorId: anchor.current,
        targetId: id,
        baseSelection: rangeBase.current,
      });
      setSelectedIds(next);
    } else {
      anchor.current = id;
      rangeBase.current = [];
      setSelectedIds([]);
    }
    setActive(id);
  }, [activeItem?.id, items, selectedIds, toggle]);

  const canUndo = useCallback(() => {
    const stamp = Date.now();
    if (pending.some(entry => !cancelledCommits.current.has(entry.id))) return true;
    return recentlyCommitted.current.some(entry => entry.expires > stamp);
  }, [pending]);

  const undo = useCallback(() => {
    const stamp = Date.now();
    const batch = [...pending].reverse().find(entry => !committing.current.has(entry.id) && entry.expires > stamp);
    if (batch) {
      setPending(previous => previous.filter(item => item.id !== batch.id));
      const label = batch.ids.length === 1 ? "Clip restored" : `${batch.ids.length} clips restored`;
      notify(label);
      announce(label);
      return;
    }
    const inFlight = [...pending].reverse().find(entry => committing.current.has(entry.id) && !cancelledCommits.current.has(entry.id));
    if (inFlight) {
      cancelledCommits.current.add(inFlight.id);
      return;
    }
    recentlyCommitted.current = recentlyCommitted.current.filter(entry => entry.expires > stamp);
    const committed = recentlyCommitted.current.pop();
    if (!committed) return;
    void (async () => {
      let restored = 0;
      for (const id of committed.ids) {
        try {
          if (await api.restoreItem(id)) restored += 1;
        } catch { /* Best-effort restore. */ }
      }
      if (restored > 0) {
        const label = restored === 1 ? "Clip restored" : `${restored} clips restored`;
        notify(label);
        announce(label);
        refresh();
      }
    })();
  }, [pending, notify, announce, refresh]);

  const copy = useCallback(async (item: PasteItemDto, plain = false, auto = false) => {
    try {
      const scope = controller.generation;
      const promoted = await api.pasteItem(item.id, plain, auto && nativeClipboard, true);
      if (promoted && scope === controller.generation) {
        promoteItem(promoted);
      } else {
        setNow(Date.now());
      }
      refresh();
      if (!auto || !nativeClipboard) notify(plain ? "Copied plain text" : "Copied to clipboard");
    } catch (error) {
      notify(auto ? "Couldn't paste clip" : "Couldn't copy clip", String(error));
    }
  }, [controller, nativeClipboard, notify, promoteItem, refresh]);

  const queueRemove = useCallback((targets: PasteItemDto[], cut = false) => {
    const filtered = targets.filter(item => !hidden.has(item.id));
    if (!filtered.length) return;
    const schedule = async () => {
      try {
        if (cut) {
          if (filtered.length > 1 && filtered.every(item => item.primary_type !== "Image" && item.primary_type !== "File")) {
            await api.copyValue(filtered.map(item => item.preview_text).join("\n"));
          } else {
            await api.pasteItem(filtered[0].id, false, false, false);
          }
        }
        const stamp = Date.now();
        const batchId = `${stamp}-${Math.random().toString(36).slice(2, 8)}`;
        const count = filtered.length;
        setPending(previous => {
          const existingIds = new Set(previous.flatMap(batch => batch.ids));
          const ids = filtered.map(item => item.id).filter(id => !existingIds.has(id));
          if (!ids.length) return previous;
          return [...previous, { id: batchId, ids, expires: stamp + undoMs, localOnly }];
        });
        setSelectedIds([]);
        rangeBase.current = [];
        announce(
          cut
            ? (count === 1 ? "Cut clip. Undo available for 60 seconds." : `Cut ${count} clips. Undo available for 60 seconds.`)
            : (count === 1 ? "Removed clip. Undo available for 60 seconds." : `Removed ${count} clips. Undo available for 60 seconds.`),
        );
      } catch (error) {
        notify("Couldn't cut clip", String(error));
      }
    };
    if (filtered.some(item => item.is_pinned)) {
      confirm({
        title: filtered.length === 1 ? "Remove pinned clip?" : "Remove selected clips?",
        description: "The selection includes pinned clips. You can undo the removal for 60 seconds.",
        action: cut ? "Cut" : "Remove",
        confirm: () => { void schedule(); },
      });
    } else {
      void schedule();
    }
  }, [hidden, localOnly, confirm, notify, announce]);

  const clearUnpinned = useCallback(() => {
    confirm({
      title: "Clear unpinned history?",
      description: "All unpinned clips will be removed. You can undo the removal for 60 seconds.",
      action: "Clear unpinned",
      confirm: () => {
        void (async () => {
          try {
            const unpinned: PasteItemDto[] = [];
            for (let offset = 0; ; offset += 250) {
              const page = await api.searchItems({ limit: 250, offset });
              unpinned.push(...page.filter(item => !item.is_pinned));
              if (page.length < 250) break;
            }
            if (!unpinned.length) notify("No unpinned clips");
            else queueRemove(unpinned);
          } catch (error) {
            notify("Couldn't clear history", String(error));
          }
        })();
      },
    });
  }, [confirm, notify, queueRemove]);

  /** CD-07: Load selection into user-paced FIFO Paste Stack instead of legacy 920ms sleep loop. */
  const loadSelectedToStack = useCallback(async (idsToLoad?: string[]) => {
    const targetIds = idsToLoad && idsToLoad.length > 0 ? idsToLoad : multi;
    if (pasting || targetIds.length < 1) return;
    setPasting(true);
    try {
      const selectedObjects = items.filter(item => targetIds.includes(item.id));
      await api.loadPasteStack(targetIds, "fifo", selectedObjects);
      notify(
        `Loaded ${targetIds.length} ${targetIds.length === 1 ? "clip" : "clips"} to Paste Stack`,
        "Press Paste Next to insert sequentially without stealing focus",
      );
      setSelectedIds([]);
      rangeBase.current = [];
    } catch (error) {
      notify("Couldn't load Paste Stack", String(error));
    } finally {
      setPasting(false);
    }
  }, [pasting, multi, items, notify]);

  const pasteOrder = useCallback(async () => {
    await loadSelectedToStack(multi);
  }, [loadSelectedToStack, multi]);

  const pin = useCallback((item: PasteItemDto) => {
    void api.setPinned(item.id, !item.is_pinned).then(
      changed => {
        if (!changed) notify("The clip is no longer available");
        refresh();
      },
      error => notify("Couldn't change pin", String(error)),
    );
  }, [notify, refresh]);

  const setPinnedBatch = useCallback(async (targets: readonly PasteItemDto[], nextPinned: boolean) => {
    const toChange = targets.filter(item => item.is_pinned !== nextPinned);
    if (toChange.length === 0) return;
    let changedCount = 0;
    let failure: unknown = null;
    for (const item of toChange) {
      try {
        if (await api.setPinned(item.id, nextPinned)) {
          changedCount += 1;
        }
      } catch (error) {
        failure = error;
      }
    }
    refresh();
    if (failure) {
      notify(nextPinned ? "Couldn't pin some clips" : "Couldn't unpin some clips", String(failure));
    } else if (changedCount > 0) {
      notify(
        nextPinned
          ? `Pinned ${targets.length} ${targets.length === 1 ? "clip" : "clips"}`
          : `Unpinned ${targets.length} ${targets.length === 1 ? "clip" : "clips"}`,
      );
    }
  }, [notify, refresh]);

  const pasteOtp = useCallback((item: PasteItemDto) => {
    void api.pasteOtpItem(item.id).then(
      () => { refresh(); },
      error => notify("Couldn't paste verification code", String(error)),
    );
  }, [notify, refresh]);

  const copyOtp = useCallback((item: PasteItemDto) => {
    void api.copyOtpItem(item.id).then(
      () => {
        notify("Verification code copied", "Excluded from clipboard history");
        refresh();
      },
      error => notify("Couldn't copy verification code", String(error)),
    );
  }, [notify, refresh]);

  const burnOtp = useCallback((item: PasteItemDto) => {
    void api.consumeOtp(item.id, true).then(
      () => {
        notify("Verification code burned across Circle");
        refresh();
      },
      error => notify("Couldn't burn verification code", String(error)),
    );
  }, [notify, refresh]);

  const dismissOtp = useCallback((item: PasteItemDto, suppressSender = false) => {
    void api.dismissOtp(item.id, suppressSender).then(
      () => {
        notify(suppressSender ? "Dismissed & sender suppressed" : "Marked as not an OTP");
        refresh();
      },
      error => notify("Couldn't dismiss verification code", String(error)),
    );
  }, [notify, refresh]);

  const openActionUrl = useCallback((url: string) => {
    void api.openActionUrl(url).catch(error => notify("Couldn't open action", String(error)));
  }, [notify]);

  const actions = useMemo<ClipActions>(() => ({
    copy,
    pin,
    remove: queueRemove,
    notify,
    refresh,
    patchItem,
    promoteItem,
    pasteOtp,
    copyOtp,
    burnOtp,
    dismissOtp,
    openActionUrl,
  }), [copy, pin, queueRemove, notify, refresh, patchItem, promoteItem, pasteOtp, copyOtp, burnOtp, dismissOtp, openActionUrl]);

  const clearSelection = useCallback(() => {
    setSelectedIds([]);
    rangeBase.current = [];
    anchor.current = null;
  }, []);

  const loadMoreAuto = useCallback(
    () => controller.loadMore({ auto: true, countVisible: countVisibleForRecords }),
    [controller, countVisibleForRecords],
  );

  const loadMore = useCallback(
    () => controller.loadMore({ auto: false, countVisible: countVisibleForRecords }),
    [controller, countVisibleForRecords],
  );

  const retry = useCallback(() => {
    setRetryNonce(n => n + 1);
  }, []);

  const retryLoadMore = useCallback(
    () => controller.loadMore({ auto: false, countVisible: countVisibleForRecords }),
    [controller, countVisibleForRecords],
  );

  return {
    query,
    kind,
    smartLens,
    tag,
    pinned,
    scopeKey,
    filters,
    items,
    groups,
    nextCursor: pagingState.nextCursor,
    allItems: allHydratedItems,
    summary,
    hasMore: pagingState.hasMore,
    totalCount,
    loading: pagingState.status === "loading-initial",
    loadingMore: pagingState.status === "loading-more",
    refreshing: pagingState.refreshing,
    searching: pagingState.status === "loading-initial" || pagingState.refreshing,
    listError: pagingState.initialError ?? "",
    loadMoreError: pagingState.loadMoreError ?? "",
    autoFillPaused: pagingState.autoFillPaused,
    loadMore,
    loadMoreAuto,
    retry,
    retryLoadMore,
    activeItem,
    multi,
    allVisibleSelected,
    select,
    toggle,
    selectAllVisible,
    clearSelection,
    now,
    recentRemoval,
    canUndo,
    announcement,
    undo,
    clearUnpinned,
    pasteOrder,
    loadSelectedToStack,
    setPinnedBatch,
    pasting,
    actions,
    setActive,
  };
}
