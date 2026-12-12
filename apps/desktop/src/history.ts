import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "./api";
import type { ClipActions } from "./clips";
import type { ClipKind, HistorySummary, PasteItemDto, SmartLens } from "./types";

const pageSize = 60;
const maxBackendLimit = 500;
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

/** Promotes a re-copied clip into canonical history order (`is_pinned DESC, updated_ms DESC`) without duplicates. */
export function promoteClipInList(
  records: readonly PasteItemDto[],
  promoted: PasteItemDto,
): PasteItemDto[] {
  const next = [promoted, ...records.filter(record => record.id !== promoted.id)];
  return next.sort(
    (a, b) =>
      Number(b.is_pinned) - Number(a.is_pinned) ||
      b.updated_ms - a.updated_ms,
  );
}

/** Groups a clip into Pinned / Today / Yesterday / Earlier using its recency (`updated_ms`). */
export function historySectionFor(item: Pick<PasteItemDto, "is_pinned" | "updated_ms">, now: number) {
  if (item.is_pinned) return "Pinned";
  const today = new Date(now);
  today.setHours(0, 0, 0, 0);
  const yesterday = new Date(today);
  yesterday.setDate(yesterday.getDate() - 1);
  if (item.updated_ms >= today.getTime()) return "Today";
  return item.updated_ms >= yesterday.getTime() ? "Yesterday" : "Earlier";
}

export function useHistory({ enabled, version, localOnly, nativeClipboard, refresh, notify, confirm }: {
  enabled: boolean;
  version: number;
  localOnly: boolean;
  nativeClipboard: boolean;
  refresh: () => void;
  notify: Notice;
  confirm: (value: Confirm) => void;
}) {
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<ClipKind | null>(null);
  const [smartLens, setSmartLens] = useState<SmartLens | null>(null);
  const [tag, setTag] = useState("");
  const [pinned, setPinned] = useState(false);
  const [limit, setLimit] = useState(pageSize);
  const [result, setResult] = useState<{ scope: string; records: PasteItemDto[]; hasMore: boolean } | null>(null);
  const [summary, setSummary] = useState<HistorySummary>();
  const [loading, setLoading] = useState(true);
  const [listError, setListError] = useState<{ scope: string; message: string } | null>(null);
  const [active, setActive] = useState<string | null>(null);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [pending, setPending] = useState<PendingRemoval[]>(restoreRemovals);
  const [now, setNow] = useState(() => Date.now());
  const [pasting, setPasting] = useState(false);
  const [announcement, setAnnouncement] = useState<{ seq: number; text: string } | null>(null);

  const committing = useRef(new Set<string>());
  const cancelledCommits = useRef(new Set<string>());
  const recentlyCommitted = useRef<{ ids: string[]; expires: number }[]>([]);
  const anchor = useRef<string | null>(null);
  const rangeBase = useRef<string[]>([]);
  const announcementSeq = useRef(0);
  const scope = JSON.stringify([query, kind, smartLens, tag, pinned]);

  const announce = useCallback((text: string) => {
    setAnnouncement({ seq: ++announcementSeq.current, text });
  }, []);

  // Fetch up to limit + 1 in a single IPC call (chunking only if limit + 1 > 500 backend cap).
  // Stale-while-revalidate: previous result stays visible while a new search debounces/fetches.
  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    const timer = window.setTimeout(async () => {
      setLoading(true);
      setListError(null);
      try {
        const params = { query, kind, smartLens, tag, pinnedOnly: pinned };
        const needed = limit + 1;
        const batch: PasteItemDto[] = [];
        for (let offset = 0; offset < needed; offset += maxBackendLimit) {
          const size = Math.min(maxBackendLimit, needed - offset);
          const page = await api.searchItems({ ...params, offset, limit: size });
          if (disposed) return;
          batch.push(...page);
          if (page.length < size) break;
        }
        if (!disposed) {
          setResult({ scope, records: batch.slice(0, limit), hasMore: batch.length > limit });
        }
      } catch (error) {
        if (!disposed) setListError({ scope, message: String(error) });
      } finally {
        if (!disposed) setLoading(false);
      }
    }, query ? 120 : 0);
    return () => {
      disposed = true;
      window.clearTimeout(timer);
    };
  }, [enabled, version, query, kind, smartLens, tag, pinned, limit, scope]);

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

  // Low-frequency timestamp clock (30s) — never 250ms! Countdown UI ticks inside its own leaf component.
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(timer);
  }, []);

  // Persist pending removals ONLY when pending actually changes (never on timer ticks).
  useEffect(() => {
    try {
      localStorage.setItem(pendingKey, JSON.stringify(pending));
    } catch { /* Ignore storage quota errors in restricted environments. */ }
  }, [pending]);

  // Schedule a single exact timer for the earliest pending batch expiry.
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
          const stamp = Date.now();
          recentlyCommitted.current = [
            ...recentlyCommitted.current.filter(entry => entry.expires > stamp),
            { ids: deleted, expires: stamp + undoMs },
          ];
        }
        setPending(previous => previous.filter(item => item.id !== batch.id));
        committing.current.delete(batch.id);
        if (failure) notify("Some clips couldn’t be removed", String(failure));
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
  }, [pending, enabled, notify, announce, refresh]);

  const hidden = useMemo(() => new Set(pending.flatMap(batch => batch.ids)), [pending]);
  const staleScope = Boolean(result && result.scope !== scope);
  const currentError = listError?.scope === scope ? listError.message : "";
  const items = useMemo(
    () => (result?.records.filter(clip => !hidden.has(clip.id)) ?? []),
    [result, hidden],
  );
  const activeItem = useMemo(
    () => items.find(item => item.id === active) ?? items[0],
    [items, active],
  );
  const multi = useMemo(() => {
    const visibleIds = new Set(items.map(item => item.id));
    return selectedIds.filter(id => visibleIds.has(id));
  }, [selectedIds, items]);
  const recentRemoval = useMemo(
    () => [...pending].reverse().find(batch => !committing.current.has(batch.id)),
    [pending],
  );

  // Apply optimistic local patch to cached result (e.g., Keep offline) so UI updates immediately without flicker.
  const patchItem = useCallback((updated: PasteItemDto) => {
    setResult(previous => {
      if (!previous) return previous;
      let matched = false;
      const records = previous.records.map(record => {
        if (record.id !== updated.id) return record;
        matched = true;
        return updated;
      });
      return matched ? { ...previous, records } : previous;
    });
  }, []);

  // Immediately promote a re-copied clip to the top of its section (Pinned or Today) without waiting for reload.
  const promoteItem = useCallback((promoted: PasteItemDto) => {
    setNow(Date.now());
    setResult(previous =>
      previous ? { ...previous, records: promoteClipInList(previous.records, promoted) } : previous,
    );
  }, []);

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
    setLimit(pageSize);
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
    // If a batch is mid-commit right now, mark it cancelled so commitBatch stops deleting and calls restoreItem.
    const inFlight = [...pending].reverse().find(entry => committing.current.has(entry.id) && !cancelledCommits.current.has(entry.id));
    if (inFlight) {
      cancelledCommits.current.add(inFlight.id);
      return;
    }
    // Fallback: if a batch already committed within the undo grace window, restore via backend restore_item.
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
      const promoted = await api.pasteItem(item.id, plain, auto && nativeClipboard, true);
      if (promoted) {
        promoteItem(promoted);
      } else {
        setNow(Date.now());
      }
      refresh();
      if (!auto || !nativeClipboard) notify(plain ? "Copied plain text" : "Copied to clipboard");
    } catch (error) {
      notify(auto ? "Couldn’t paste clip" : "Couldn’t copy clip", String(error));
    }
  }, [nativeClipboard, notify, promoteItem, refresh]);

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
        notify("Couldn’t cut clip", String(error));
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
            notify("Couldn’t clear history", String(error));
          }
        })();
      },
    });
  }, [confirm, notify, queueRemove]);

  const pasteOrder = useCallback(async (plain = false) => {
    if (pasting || !multi.length) return;
    if (!nativeClipboard) {
      notify("Sequential paste is unavailable on this desktop");
      return;
    }
    setPasting(true);
    try {
      await api.pasteSequential(multi, plain);
      setNow(Date.now());
      refresh();
      setSelectedIds([]);
      rangeBase.current = [];
    } catch (error) {
      notify("Couldn’t finish sequential paste", String(error));
    } finally {
      setPasting(false);
    }
  }, [pasting, multi, nativeClipboard, notify, refresh]);

  const pin = useCallback((item: PasteItemDto) => {
    void api.setPinned(item.id, !item.is_pinned).then(
      changed => {
        if (!changed) notify("The clip is no longer available");
        refresh();
      },
      error => notify("Couldn’t change pin", String(error)),
    );
  }, [notify, refresh]);

  const pasteOtp = useCallback((item: PasteItemDto) => {
    void api.pasteOtpItem(item.id).then(
      () => {
        refresh();
      },
      error => notify("Couldn’t paste verification code", String(error)),
    );
  }, [notify, refresh]);

  const copyOtp = useCallback((item: PasteItemDto) => {
    void api.copyOtpItem(item.id).then(
      () => {
        notify("Verification code copied", "Excluded from clipboard history");
        refresh();
      },
      error => notify("Couldn’t copy verification code", String(error)),
    );
  }, [notify, refresh]);

  const burnOtp = useCallback((item: PasteItemDto) => {
    void api.consumeOtp(item.id, true).then(
      () => {
        notify("Verification code burned across Circle");
        refresh();
      },
      error => notify("Couldn’t burn verification code", String(error)),
    );
  }, [notify, refresh]);

  const dismissOtp = useCallback((item: PasteItemDto, suppressSender = false) => {
    void api.dismissOtp(item.id, suppressSender).then(
      () => {
        notify(
          suppressSender ? "Dismissed & sender suppressed" : "Marked as not an OTP",
        );
        refresh();
      },
      error => notify("Couldn’t dismiss verification code", String(error)),
    );
  }, [notify, refresh]);

  const openActionUrl = useCallback((url: string) => {
    void api.openActionUrl(url).catch(error => notify("Couldn’t open action", String(error)));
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
    setActive(null);
    anchor.current = null;
  }, []);

  const loadMore = useCallback(() => setLimit(current => current + pageSize), []);

  return {
    query,
    kind,
    smartLens,
    tag,
    pinned,
    filters,
    items,
    summary,
    hasMore: result?.hasMore ?? false,
    loading: !result && !currentError && loading,
    searching: loading || staleScope,
    listError: currentError,
    loadMore,
    activeItem,
    multi,
    select,
    toggle,
    clearSelection,
    now,
    recentRemoval,
    canUndo,
    announcement,
    undo,
    clearUnpinned,
    pasteOrder,
    pasting,
    actions,
    setActive,
  };
}
