import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, getClipSpaceOverride } from "./api";
import { kindOf, type ClipActions } from "./clips";
import { smartLensOf } from "./smart";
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

import { compareCopyRecency, lastCopiedMs } from "./types";

export const PENDING_UNDO_MS = 60_000;
export const PENDING_REMOVALS_KEY = "unisync.pending-removals";
const CROSS_WINDOW_COMMIT_GRACE_MS = 1_500;
const COMMIT_LEASE_MS = 15_000;

export interface PendingRemovalBatch {
  id: string;
  ids: string[];
  expires: number;
  localOnly: boolean;
  ownerId?: string;
  committingBy?: string;
  committingAt?: number;
}

export type PendingRemoval = PendingRemovalBatch;

export interface PendingRemovalStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export interface PendingRemovalCommitResult {
  batch: PendingRemovalBatch;
  deletedIds: string[];
  failedIds: string[];
  error: unknown | null;
}

export interface PendingRemovalRestoreResult {
  batchId: string;
  ids: string[];
  failedIds: string[];
  error: unknown | null;
  fromBackend: boolean;
}

export interface PendingRemovalControllerOptions {
  enabled?: boolean;
  undoMs?: number;
  instanceId?: string;
  storage?: PendingRemovalStorage | null;
  now?: () => number;
  deleteItem?: (itemId: string, localOnly?: boolean) => Promise<boolean>;
  restoreItem?: (itemId: string) => Promise<boolean>;
  setTimer?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  clearTimer?: (handle: ReturnType<typeof setTimeout>) => void;
  onChange?: (pending: PendingRemovalBatch[]) => void;
  onCommitted?: (result: PendingRemovalCommitResult) => void;
  onRestored?: (result: PendingRemovalRestoreResult) => void;
  onError?: (phase: "delete" | "restore", error: unknown, failedIds: string[]) => void;
}

export interface PendingRemovalController {
  getPending(): PendingRemovalBatch[];
  getHiddenIds(): Set<string>;
  getRecentRemoval(): PendingRemovalBatch | undefined;
  isCommitting(batchId: string): boolean;
  canUndo(): boolean;
  enqueue(ids: readonly string[], localOnly?: boolean): PendingRemovalBatch | null;
  undo(): Promise<boolean>;
  setEnabled(enabled: boolean): void;
  syncFromStorage(): void;
  dispose(): void;
}

export interface UsePendingRemovalsOptions {
  enabled: boolean;
  undoMs?: number;
  onCommitted?: (result: PendingRemovalCommitResult) => void;
  onRestored?: (result: PendingRemovalRestoreResult) => void;
  onError?: (phase: "delete" | "restore", error: unknown, failedIds: string[]) => void;
}

export interface UsePendingRemovalsResult {
  pending: PendingRemovalBatch[];
  hiddenIds: ReadonlySet<string>;
  recentRemoval: PendingRemovalBatch | undefined;
  canUndo: () => boolean;
  enqueue: (ids: readonly string[], localOnly?: boolean) => PendingRemovalBatch | null;
  undo: () => Promise<boolean>;
  isCommitting: (batchId: string) => boolean;
  syncFromStorage: () => void;
}

type Notice = (title: string, detail?: string) => void;
type Confirm = { title: string; description: string; action: string; confirm: () => void };

function resolvePendingStorage(storage?: PendingRemovalStorage | null): PendingRemovalStorage | null {
  if (storage !== undefined) return storage;
  try {
    return typeof localStorage !== "undefined" ? localStorage : null;
  } catch {
    return null;
  }
}

/** Reads every persisted pending-removal batch without dropping unexpired batches. */
export function readPendingRemovals(storage?: PendingRemovalStorage | null): PendingRemovalBatch[] {
  const store = resolvePendingStorage(storage);
  if (!store) return [];
  try {
    const data: unknown = JSON.parse(store.getItem(PENDING_REMOVALS_KEY) ?? "[]");
    if (Array.isArray(data)) {
      return data
        .filter(
          (entry): entry is Partial<PendingRemovalBatch> & { ids: string[]; expires: number; localOnly: boolean } =>
            Boolean(entry) &&
            Number.isFinite(entry.expires) &&
            typeof entry.localOnly === "boolean" &&
            Array.isArray(entry.ids) &&
            entry.ids.length > 0 &&
            entry.ids.every((id: unknown) => typeof id === "string"),
        )
        .map((entry, index) => {
          const batch: PendingRemovalBatch = {
            id: typeof entry.id === "string" && entry.id ? entry.id : `restored-${entry.expires}-${index}`,
            ids: Array.from(new Set(entry.ids)),
            expires: entry.expires,
            localOnly: entry.localOnly,
          };
          if (typeof entry.ownerId === "string" && entry.ownerId) {
            batch.ownerId = entry.ownerId;
          }
          if (typeof entry.committingBy === "string" && entry.committingBy) {
            batch.committingBy = entry.committingBy;
          }
          if (typeof entry.committingAt === "number" && Number.isFinite(entry.committingAt)) {
            batch.committingAt = entry.committingAt;
          }
          return batch;
        })
        .filter(entry => entry.ids.length > 0);
    }
  } catch { /* Stored state is optional. */ }
  return [];
}

/** Persists every pending-removal batch into storage without imposing an arbitrary cap. */
export function writePendingRemovals(
  batches: readonly PendingRemovalBatch[],
  storage?: PendingRemovalStorage | null,
): void {
  const store = resolvePendingStorage(storage);
  if (!store) return;
  try {
    store.setItem(PENDING_REMOVALS_KEY, JSON.stringify(batches));
  } catch { /* Ignore storage quota errors in restricted environments. */ }
}

/**
 * Framework-agnostic 60s delayed-deletion controller shared across Main Split (`useHistory`)
 * and Quick Overlays (`QuickOverlayHost`). Retains every unexpired batch, serializes undo
 * cancellation/restore behind any in-flight `deleteItem` promise, and surfaces all errors.
 */
export function createPendingRemovalController(
  options: PendingRemovalControllerOptions = {},
): PendingRemovalController {
  let enabled = options.enabled ?? true;
  const undoMs = options.undoMs ?? PENDING_UNDO_MS;
  const storage = options.storage;
  const now = options.now ?? (() => Date.now());
  const instanceId =
    options.instanceId ?? `inst-${now()}-${Math.random().toString(36).slice(2, 8)}`;
  const deleteItem = options.deleteItem ?? ((id, localOnly) => api.deleteItem(id, localOnly));
  const restoreItem = options.restoreItem ?? (id => api.restoreItem(id));
  const setTimer = options.setTimer ?? ((fn, ms) => globalThis.setTimeout(fn, ms));
  const clearTimer = options.clearTimer ?? (handle => globalThis.clearTimeout(handle));

  let pending: PendingRemovalBatch[] = readPendingRemovals(storage);
  let timerHandle: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;

  const foreignBatchIds = new Set<string>();
  const inFlightCommits = new Map<
    string,
    {
      batch: PendingRemovalBatch;
      promise: Promise<{ deletedIds: string[]; failedIds: string[]; error: unknown | null }>;
    }
  >();
  const cancelledCommits = new Set<string>();
  const localCancelledCommits = new Set<string>();
  const crossWindowCancelledCommits = new Set<string>();
  let recentlyCommitted: { id: string; ids: string[]; expires: number }[] = [];

  const hasStorage = () => resolvePendingStorage(storage) !== null;

  const clearScheduledTimer = () => {
    if (timerHandle !== null) {
      clearTimer(timerHandle);
      timerHandle = null;
    }
  };

  const emitChange = () => {
    if (!disposed) {
      options.onChange?.([...pending]);
    }
  };

  const mergeWithStorage = (stored: PendingRemovalBatch[]): PendingRemovalBatch[] => {
    const storedIds = new Set(stored.map(batch => batch.id));
    const localOnlyInFlight = pending.filter(
      batch =>
        inFlightCommits.has(batch.id) &&
        !storedIds.has(batch.id) &&
        !crossWindowCancelledCommits.has(batch.id),
    );
    return [...stored, ...localOnlyInFlight];
  };

  const mutateStorageAndEmit = (
    transform: (current: PendingRemovalBatch[]) => PendingRemovalBatch[],
  ) => {
    if (hasStorage()) {
      const current = readPendingRemovals(storage);
      const next = transform(current);
      writePendingRemovals(next, storage);
      pending = mergeWithStorage(next);
    } else {
      pending = transform(pending);
    }
    emitChange();
  };

  const isFreshForeignLease = (batch: PendingRemovalBatch, currentMs: number): boolean =>
    Boolean(
      batch.committingBy &&
        batch.committingBy !== instanceId &&
        typeof batch.committingAt === "number" &&
        batch.committingAt + COMMIT_LEASE_MS > currentMs,
    );

  const dueTimeFor = (batch: PendingRemovalBatch, currentMs: number): number => {
    if (isFreshForeignLease(batch, currentMs)) {
      return batch.committingAt! + COMMIT_LEASE_MS;
    }
    const isForeignOwner =
      (Boolean(batch.ownerId) && batch.ownerId !== instanceId) || foreignBatchIds.has(batch.id);
    return isForeignOwner ? batch.expires + CROSS_WINDOW_COMMIT_GRACE_MS : batch.expires;
  };

  const commitBatch = (
    batch: PendingRemovalBatch,
  ): { status: "started" | "missing" } | { status: "deferred"; retryAt: number } => {
    if (inFlightCommits.has(batch.id) || disposed) return { status: "started" };

    const useStorage = hasStorage();
    const currentMs = now();
    let effectiveBatch = batch;

    if (useStorage) {
      const fresh = readPendingRemovals(storage);
      const storedEntry = fresh.find(entry => entry.id === batch.id);
      if (!storedEntry) {
        foreignBatchIds.delete(batch.id);
        pending = mergeWithStorage(fresh);
        emitChange();
        return { status: "missing" };
      }
      if (isFreshForeignLease(storedEntry, currentMs)) {
        pending = mergeWithStorage(fresh);
        emitChange();
        return { status: "deferred", retryAt: storedEntry.committingAt! + COMMIT_LEASE_MS };
      }
      effectiveBatch = {
        ...storedEntry,
        committingBy: instanceId,
        committingAt: currentMs,
      };
      const nextStored = fresh.map(entry => (entry.id === batch.id ? effectiveBatch : entry));
      writePendingRemovals(nextStored, storage);
      pending = mergeWithStorage(nextStored);
    } else {
      effectiveBatch = {
        ...batch,
        committingBy: instanceId,
        committingAt: currentMs,
      };
      pending = pending.map(entry => (entry.id === batch.id ? effectiveBatch : entry));
    }

    const commitPromise = (async () => {
      const deletedIds: string[] = [];
      const failedIds: string[] = [];
      let firstError: unknown | null = null;
      for (const id of effectiveBatch.ids) {
        if (cancelledCommits.has(effectiveBatch.id)) break;
        if (
          useStorage &&
          !readPendingRemovals(storage).some(entry => entry.id === effectiveBatch.id)
        ) {
          if (!localCancelledCommits.has(effectiveBatch.id)) {
            cancelledCommits.add(effectiveBatch.id);
            crossWindowCancelledCommits.add(effectiveBatch.id);
          }
          break;
        }
        try {
          if (await deleteItem(id, effectiveBatch.localOnly)) {
            deletedIds.push(id);
          }
        } catch (error) {
          failedIds.push(id);
          if (firstError === null) firstError = error;
        }
      }
      return { deletedIds, failedIds, error: firstError };
    })();

    inFlightCommits.set(effectiveBatch.id, { batch: effectiveBatch, promise: commitPromise });
    emitChange();

    void commitPromise.then(async ({ deletedIds, failedIds, error }) => {
      // If local undo() claimed this in-flight batch, local undo() owns awaited restore + cleanup.
      if (localCancelledCommits.has(effectiveBatch.id)) return;

      // Verify against fresh storage so a cross-window Undo while deleteItem was in flight is never lost.
      const freshStored = useStorage ? readPendingRemovals(storage) : null;
      const removedExternally =
        crossWindowCancelledCommits.has(effectiveBatch.id) ||
        (freshStored !== null && !freshStored.some(entry => entry.id === effectiveBatch.id));

      if (removedExternally) {
        cancelledCommits.add(effectiveBatch.id);
        crossWindowCancelledCommits.add(effectiveBatch.id);

        const restoreFailedIds: string[] = [];
        let restoreError: unknown | null = null;
        for (const id of deletedIds) {
          try {
            const ok = await restoreItem(id);
            if (!ok) {
              restoreFailedIds.push(id);
              if (restoreError === null) {
                restoreError = new Error(`Clip ${id} could not be restored`);
              }
            }
          } catch (restoreErr) {
            restoreFailedIds.push(id);
            if (restoreError === null) restoreError = restoreErr;
          }
        }

        inFlightCommits.delete(effectiveBatch.id);
        cancelledCommits.delete(effectiveBatch.id);
        crossWindowCancelledCommits.delete(effectiveBatch.id);
        foreignBatchIds.delete(effectiveBatch.id);
        if (useStorage) {
          pending = mergeWithStorage(readPendingRemovals(storage));
        } else {
          pending = pending.filter(item => item.id !== effectiveBatch.id);
        }
        emitChange();

        const failedSet = new Set(restoreFailedIds);
        const restoredIds = effectiveBatch.ids.filter(id => !failedSet.has(id));
        if (restoreError !== null) {
          options.onError?.("restore", restoreError, restoreFailedIds);
        }
        if (!disposed) {
          options.onRestored?.({
            batchId: effectiveBatch.id,
            ids: restoredIds,
            failedIds: restoreFailedIds,
            error: restoreError,
            fromBackend: deletedIds.length > 0,
          });
        }
        syncSchedule(false);
        return;
      }

      inFlightCommits.delete(effectiveBatch.id);
      foreignBatchIds.delete(effectiveBatch.id);

      if (deletedIds.length > 0) {
        const stamp = now();
        recentlyCommitted = [
          ...recentlyCommitted.filter(entry => entry.expires > stamp),
          { id: effectiveBatch.id, ids: deletedIds, expires: stamp + undoMs },
        ];
      }

      mutateStorageAndEmit(current => current.filter(item => item.id !== effectiveBatch.id));

      if (error !== null) {
        options.onError?.("delete", error, failedIds);
      }
      if (!disposed) {
        options.onCommitted?.({ batch: effectiveBatch, deletedIds, failedIds, error });
      }
      syncSchedule(false);
    });

    return { status: "started" };
  };

  const syncSchedule = (fromTimer: boolean) => {
    clearScheduledTimer();
    if (!enabled || disposed || pending.length === 0) return;

    const currentMs = now();
    let earliest = Infinity;
    const snapshot = [...pending];
    for (const batch of snapshot) {
      if (inFlightCommits.has(batch.id)) continue;
      const dueAt = dueTimeFor(batch, currentMs);
      if (dueAt <= currentMs) {
        const outcome = commitBatch(batch);
        if (outcome.status === "deferred" && outcome.retryAt < earliest) {
          earliest = outcome.retryAt;
        }
      } else if (dueAt < earliest) {
        earliest = dueAt;
      }
    }
    if (!Number.isFinite(earliest)) return;
    const rawDelay = Math.max(0, earliest - currentMs);
    const delay = fromTimer ? Math.max(1, rawDelay) : rawDelay;
    timerHandle = setTimer(() => {
      timerHandle = null;
      syncSchedule(true);
    }, delay);
  };

  const enqueue = (ids: readonly string[], localOnly = false): PendingRemovalBatch | null => {
    if (disposed) return null;
    const base = hasStorage() ? readPendingRemovals(storage) : pending;
    const existingIds = new Set(base.flatMap(batch => batch.ids));
    const seen = new Set<string>();
    const freshIds: string[] = [];
    for (const id of ids) {
      if (!id || existingIds.has(id) || seen.has(id)) continue;
      seen.add(id);
      freshIds.push(id);
    }
    if (freshIds.length === 0) return null;

    const stamp = now();
    const batch: PendingRemovalBatch = {
      id: `${stamp}-${Math.random().toString(36).slice(2, 8)}`,
      ids: freshIds,
      expires: stamp + undoMs,
      localOnly,
      ownerId: instanceId,
    };
    mutateStorageAndEmit(current => [...current, batch]);
    syncSchedule(false);
    return batch;
  };

  const undo = async (): Promise<boolean> => {
    if (disposed) return false;

    const base = hasStorage() ? mergeWithStorage(readPendingRemovals(storage)) : pending;

    // 1. Latest locally-uncommitted pending batch -> remove from storage without calling restoreItem
    //    (if another window holds an in-flight lease on it, removing from storage signals that window to cancel & restore).
    const uncommitted = [...base]
      .reverse()
      .find(entry => !inFlightCommits.has(entry.id) && !cancelledCommits.has(entry.id));
    if (uncommitted) {
      foreignBatchIds.delete(uncommitted.id);
      mutateStorageAndEmit(current => current.filter(item => item.id !== uncommitted.id));
      syncSchedule(false);
      if (!disposed) {
        options.onRestored?.({
          batchId: uncommitted.id,
          ids: uncommitted.ids,
          failedIds: [],
          error: null,
          fromBackend: false,
        });
      }
      return true;
    }

    // 2. Latest in-flight commit -> await commitPromise BEFORE invoking restoreItem so restoreItem never races deleteItem.
    const inFlightBatch = [...base]
      .reverse()
      .find(entry => inFlightCommits.has(entry.id) && !cancelledCommits.has(entry.id));
    if (inFlightBatch) {
      const inFlight = inFlightCommits.get(inFlightBatch.id)!;
      localCancelledCommits.add(inFlightBatch.id);
      cancelledCommits.add(inFlightBatch.id);
      emitChange();

      const outcome = await inFlight.promise;
      const restoreFailedIds: string[] = [];
      let restoreError: unknown | null = null;

      for (const id of outcome.deletedIds) {
        try {
          const ok = await restoreItem(id);
          if (!ok) {
            restoreFailedIds.push(id);
            if (restoreError === null) {
              restoreError = new Error(`Clip ${id} could not be restored`);
            }
          }
        } catch (error) {
          restoreFailedIds.push(id);
          if (restoreError === null) restoreError = error;
        }
      }

      inFlightCommits.delete(inFlightBatch.id);
      localCancelledCommits.delete(inFlightBatch.id);
      cancelledCommits.delete(inFlightBatch.id);
      crossWindowCancelledCommits.delete(inFlightBatch.id);
      foreignBatchIds.delete(inFlightBatch.id);
      mutateStorageAndEmit(current => current.filter(item => item.id !== inFlightBatch.id));
      syncSchedule(false);

      const failedSet = new Set(restoreFailedIds);
      const restoredIds = inFlightBatch.ids.filter(id => !failedSet.has(id));
      if (restoreError !== null) {
        options.onError?.("restore", restoreError, restoreFailedIds);
      }
      if (!disposed) {
        options.onRestored?.({
          batchId: inFlightBatch.id,
          ids: restoredIds,
          failedIds: restoreFailedIds,
          error: restoreError,
          fromBackend: outcome.deletedIds.length > 0,
        });
      }
      return restoreFailedIds.length === 0;
    }

    // 3. Recently committed batch within undoMs -> restore via backend and surface any failure.
    const stamp = now();
    recentlyCommitted = recentlyCommitted.filter(entry => entry.expires > stamp);
    const committed = recentlyCommitted.pop();
    if (!committed) return false;

    const restoredIds: string[] = [];
    const failedIds: string[] = [];
    let firstError: unknown | null = null;
    let hadThrownError = false;
    for (const id of committed.ids) {
      try {
        const ok = await restoreItem(id);
        if (ok) {
          restoredIds.push(id);
        } else {
          failedIds.push(id);
          if (firstError === null) {
            firstError = new Error(`Clip ${id} could not be restored`);
          }
        }
      } catch (error) {
        hadThrownError = true;
        failedIds.push(id);
        if (firstError === null) firstError = error;
      }
    }

    if (hadThrownError && failedIds.length > 0 && now() < committed.expires) {
      recentlyCommitted.push({
        id: committed.id,
        ids: failedIds,
        expires: committed.expires,
      });
    }

    if (firstError !== null) {
      options.onError?.("restore", firstError, failedIds);
    }
    if (!disposed) {
      options.onRestored?.({
        batchId: committed.id,
        ids: restoredIds,
        failedIds,
        error: firstError,
        fromBackend: true,
      });
    }
    return failedIds.length === 0 && restoredIds.length > 0;
  };

  const setEnabled = (nextEnabled: boolean) => {
    enabled = nextEnabled;
    syncSchedule(false);
  };

  const syncFromStorage = () => {
    if (disposed || !hasStorage()) return;
    const stored = readPendingRemovals(storage);
    const storedIds = new Set(stored.map(batch => batch.id));
    const prevIds = new Set(pending.map(batch => batch.id));

    for (const batch of stored) {
      if (!prevIds.has(batch.id) && !inFlightCommits.has(batch.id) && batch.ownerId !== instanceId) {
        foreignBatchIds.add(batch.id);
      }
    }
    for (const id of Array.from(foreignBatchIds)) {
      if (!storedIds.has(id)) foreignBatchIds.delete(id);
    }

    for (const batchId of inFlightCommits.keys()) {
      if (!storedIds.has(batchId) && !localCancelledCommits.has(batchId)) {
        cancelledCommits.add(batchId);
        crossWindowCancelledCommits.add(batchId);
      }
    }

    pending = mergeWithStorage(stored);
    emitChange();
    syncSchedule(false);
  };

  const dispose = () => {
    disposed = true;
    clearScheduledTimer();
  };

  if (enabled) {
    syncSchedule(false);
  }

  return {
    getPending: () => [...pending],
    getHiddenIds: () => new Set(pending.flatMap(batch => batch.ids)),
    getRecentRemoval: () =>
      [...pending]
        .reverse()
        .find(
          batch =>
            !inFlightCommits.has(batch.id) &&
            !cancelledCommits.has(batch.id) &&
            !isFreshForeignLease(batch, now()),
        ),
    isCommitting: (batchId: string) => inFlightCommits.has(batchId),
    canUndo: () => {
      const stamp = now();
      if (pending.some(entry => !cancelledCommits.has(entry.id))) return true;
      return recentlyCommitted.some(entry => entry.expires > stamp);
    },
    enqueue,
    undo,
    setEnabled,
    syncFromStorage,
    dispose,
  };
}

/** Shared React hook binding the 60s delayed-deletion safeguard to a surface (Main Split or Quick Overlays). */
export function usePendingRemovals(
  options: UsePendingRemovalsOptions,
): UsePendingRemovalsResult {
  const { enabled, undoMs = PENDING_UNDO_MS, onCommitted, onRestored, onError } = options;
  const callbacksRef = useRef({ onCommitted, onRestored, onError });
  callbacksRef.current = { onCommitted, onRestored, onError };

  const [pending, setPending] = useState<PendingRemovalBatch[]>(() => readPendingRemovals());

  const controllerRef = useRef<PendingRemovalController | null>(null);
  if (controllerRef.current === null) {
    controllerRef.current = createPendingRemovalController({
      enabled: false,
      undoMs,
      onChange: next => setPending(next),
      onCommitted: result => callbacksRef.current.onCommitted?.(result),
      onRestored: result => callbacksRef.current.onRestored?.(result),
      onError: (phase, error, failedIds) => callbacksRef.current.onError?.(phase, error, failedIds),
    });
  }
  const controller = controllerRef.current;

  useEffect(() => {
    controller.setEnabled(enabled);
    return () => {
      controller.setEnabled(false);
    };
  }, [controller, enabled]);

  useEffect(() => {
    controller.syncFromStorage();
    if (typeof window === "undefined") return;
    const onStorage = (event: StorageEvent) => {
      if (event.key === null || event.key === PENDING_REMOVALS_KEY) {
        controller.syncFromStorage();
      }
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, [controller]);

  const hiddenIds = useMemo<ReadonlySet<string>>(
    () => new Set(pending.flatMap(batch => batch.ids)),
    [pending],
  );

  const recentRemoval = useMemo(
    () => controller.getRecentRemoval(),
    // `pending` updates whenever batches or in-flight/cancelled state change.
    [pending, controller],
  );

  const canUndo = useCallback(() => controller.canUndo(), [controller, pending]);
  const enqueue = useCallback(
    (ids: readonly string[], localOnly = false) => controller.enqueue(ids, localOnly),
    [controller],
  );
  const undo = useCallback(() => controller.undo(), [controller]);
  const isCommitting = useCallback(
    (batchId: string) => controller.isCommitting(batchId),
    [controller],
  );

  return {
    pending,
    hiddenIds,
    recentRemoval,
    canUndo,
    enqueue,
    undo,
    isCommitting,
    syncFromStorage: controller.syncFromStorage,
  };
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

/**
 * Keeps the selection on the clip the person chose. A new arrival never takes it, and when the
 * chosen clip goes away its neighbour is selected instead of whatever is newest.
 */
export function resolveActiveId(params: {
  activeId: string | null;
  ids: readonly string[];
  /** Row order while the active clip was last shown, or empty after a new search or filter. */
  previousIds: readonly string[];
  /** Codes that have expired. They stay selected if they were, but are never picked instead. */
  expiredIds?: ReadonlySet<string>;
}): string | null {
  const { activeId, previousIds, expiredIds } = params;
  if (activeId !== null && params.ids.includes(activeId)) return activeId;
  const ids = expiredIds?.size ? params.ids.filter(id => !expiredIds.has(id)) : params.ids;
  if (!ids.length) return null;
  if (activeId === null) return ids[0];
  const present = new Set(ids);
  const index = previousIds.indexOf(activeId);
  if (index >= 0) {
    const neighbour = previousIds.slice(index + 1).find(id => present.has(id)) ??
      previousIds.slice(0, index).reverse().find(id => present.has(id));
    if (neighbour) return neighbour;
  }
  return ids[0];
}

/** True once the clip itself has expired. A clip whose code badge alone ran out is an ordinary clip. */
export function isExpiredClip(item: Pick<PasteItemDto, "expires_at_ms">, now = Date.now()): boolean {
  return Boolean(item.expires_at_ms && item.expires_at_ms <= now);
}

/** Puts a changed clip into canonical history order without duplicates. */
export function promoteClipInList(
  records: readonly PasteItemDto[],
  promoted: PasteItemDto,
): PasteItemDto[] {
  const next = [promoted, ...records.filter(record => record.id !== promoted.id)];
  return next.sort(
    (a, b) =>
      Number(b.is_pinned) - Number(a.is_pinned) ||
      compareCopyRecency(a, b),
  );
}

/** Groups a clip into Pinned / Today / Yesterday / Earlier using its last copy time. */
export function historySectionFor(
  item: Pick<PasteItemDto, "is_pinned" | "copied_ms" | "created_ms">,
  now: number,
): HistorySectionLabel {
  if (item.is_pinned) return "Pinned";
  const today = new Date(now);
  today.setHours(0, 0, 0, 0);
  const yesterday = new Date(today);
  yesterday.setDate(yesterday.getDate() - 1);
  const copiedMs = lastCopiedMs(item);
  if (copiedMs >= today.getTime()) return "Today";
  return copiedMs >= yesterday.getTime() ? "Yesterday" : "Earlier";
}

/** The Space a clip belongs to. An unlabelled clip is Personal, as it is in the engine. */
export function resolveClipSpace(item: PasteItemDto): SpaceId {
  return getClipSpaceOverride(item.id)?.space_id ?? item.space_id ?? "personal";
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

export interface FocusMainItemFiltersState {
  query: string;
  kind: ClipKind | null;
  smartLens: SmartLens | null;
  tag: string;
  pinned: boolean;
  originDeviceId: string | null;
  spacesEnabled: boolean;
  workSafe: boolean;
  activeSpace: SpaceScope;
  splitScope: "clips" | "team-inbox";
}

export interface FocusMainItemReconciliation {
  blockedByWorkSafe: boolean;
  reason?: string;
  switchToClipsView: boolean;
  nextSpace: SpaceScope | null;
  clearQuery: boolean;
  clearKind: boolean;
  clearSmartLens: boolean;
  clearTag: boolean;
  clearPinned: boolean;
  clearOriginDeviceId: boolean;
  needsFilterReset: boolean;
}

/**
 * Pure filter/view reconciliation planner for `Open in main window` (`onFocusMainItem`):
 * enforces Work Safe strictly before clearing any conflicting filters or switching Space/view.
 */
export function reconcileFocusMainItem(
  item: PasteItemDto,
  state: FocusMainItemFiltersState,
  visibleItemIds?: ReadonlySet<string>,
): FocusMainItemReconciliation {
  const itemSpace = resolveClipSpace(item);

  if (state.spacesEnabled && state.workSafe && itemSpace !== "work") {
    return {
      blockedByWorkSafe: true,
      reason: "Clip is in Personal Space (Work Safe active)",
      switchToClipsView: false,
      nextSpace: null,
      clearQuery: false,
      clearKind: false,
      clearSmartLens: false,
      clearTag: false,
      clearPinned: false,
      clearOriginDeviceId: false,
      needsFilterReset: false,
    };
  }

  const switchToClipsView = state.splitScope !== "clips";

  if (visibleItemIds?.has(item.id)) {
    return {
      blockedByWorkSafe: false,
      switchToClipsView,
      nextSpace: null,
      clearQuery: false,
      clearKind: false,
      clearSmartLens: false,
      clearTag: false,
      clearPinned: false,
      clearOriginDeviceId: false,
      needsFilterReset: false,
    };
  }

  const nextSpace: SpaceScope | null =
    state.spacesEnabled && !state.workSafe && state.activeSpace !== "both" && state.activeSpace !== itemSpace
      ? itemSpace
      : null;

  const clearOriginDeviceId = Boolean(state.originDeviceId && item.origin_device_id !== state.originDeviceId);
  const clearPinned = Boolean(state.pinned && !item.is_pinned);
  const trimmedTag = state.tag.trim();
  const clearTag = Boolean(trimmedTag && !item.tags.includes(trimmedTag));
  let clearKind = Boolean(state.kind && kindOf(item) !== state.kind);
  let clearSmartLens = Boolean(state.smartLens && smartLensOf(item) !== state.smartLens);

  const trimmedQuery = state.query.trim().toLowerCase();
  const queryMatchesItem =
    !trimmedQuery ||
    [
      item.preview_text,
      item.url_title ?? "",
      item.file_name ?? "",
      item.ocr_text ?? "",
      item.source_app_name ?? "",
      item.origin_device_name ?? "",
      item.tags.join(" "),
    ].some(field => field.toLowerCase().includes(trimmedQuery));
  let clearQuery = Boolean(trimmedQuery && !queryMatchesItem);

  // If the item is confirmed absent from visible items and none of the local checks
  // caught the culprit (e.g. FTS query syntax or backend-classified lens/kind), clear active filters.
  const anyConflict =
    Boolean(nextSpace) ||
    clearOriginDeviceId ||
    clearPinned ||
    clearTag ||
    clearKind ||
    clearSmartLens ||
    clearQuery;

  if (visibleItemIds && !visibleItemIds.has(item.id) && !anyConflict) {
    if (trimmedQuery) clearQuery = true;
    if (state.kind) clearKind = true;
    if (state.smartLens) clearSmartLens = true;
  }

  const needsFilterReset =
    Boolean(nextSpace) ||
    clearOriginDeviceId ||
    clearPinned ||
    clearTag ||
    clearKind ||
    clearSmartLens ||
    clearQuery;

  return {
    blockedByWorkSafe: false,
    switchToClipsView,
    nextSpace,
    clearQuery,
    clearKind,
    clearSmartLens,
    clearTag,
    clearPinned,
    clearOriginDeviceId,
    needsFilterReset,
  };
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
  pasteNextHint,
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
  /** The shortcut that pastes the next queued clip, as it is shown to the person. */
  pasteNextHint?: string;
}) {
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<ClipKind | null>(null);
  const [smartLens, setSmartLens] = useState<SmartLens | null>(null);
  const [tag, setTag] = useState("");
  const [pinned, setPinned] = useState(false);
  const [retryNonce, setRetryNonce] = useState(0);
  const [summary, setSummary] = useState<HistorySummary>();
  const [summaryFailed, setSummaryFailed] = useState(false);
  const [active, setActive] = useState<string | null>(null);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [now, setNow] = useState(() => Date.now());
  const [pasting, setPasting] = useState(false);
  // Deleted clips stay hidden until a refreshed list arrives without them.
  const [settledIds, setSettledIds] = useState<ReadonlySet<string>>(() => new Set());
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

  const pendingRemovals = usePendingRemovals({
    enabled,
    undoMs: PENDING_UNDO_MS,
    onCommitted: ({ deletedIds }) => {
      setSettledIds(current => new Set([...current, ...deletedIds]));
      refresh();
    },
    onRestored: ({ ids, fromBackend }) => {
      setSettledIds(current => current.size ? new Set([...current].filter(id => !ids.includes(id))) : current);
      if (ids.length > 0) {
        const label = ids.length === 1 ? "Clip restored" : `${ids.length} clips restored`;
        notify(label);
        announce(label);
      }
      if (fromBackend) {
        refresh();
      }
    },
    onError: (phase, error) => {
      notify(
        phase === "delete" ? "Some clips couldn't be deleted" : "Couldn't restore clip",
        String(error),
      );
    },
  });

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

  const countSpace = spacesEnabled && activeSpace !== "both" ? activeSpace : null;
  useEffect(() => setSummary(undefined), [countSpace, originDeviceId]);
  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    const timer = window.setTimeout(() => {
      void api.historySummary(originDeviceId, countSpace).then(
        value => { if (!disposed) { setSummary(value); setSummaryFailed(false); } },
        () => { if (!disposed) setSummaryFailed(true); },
      );
    }, 180);
    return () => {
      disposed = true;
      window.clearTimeout(timer);
    };
  }, [enabled, version, retryNonce, originDeviceId, countSpace]);

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(timer);
  }, []);

  const hidden = useMemo<ReadonlySet<string>>(
    () => settledIds.size ? new Set([...pendingRemovals.hiddenIds, ...settledIds]) : pendingRemovals.hiddenIds,
    [pendingRemovals.hiddenIds, settledIds],
  );
  useEffect(() => {
    const loaded = new Set(pagingState.records.map(record => record.id));
    setSettledIds(current => [...current].every(id => loaded.has(id)) ? current : new Set([...current].filter(id => loaded.has(id))));
  }, [pagingState.records]);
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

  const shownOrder = useRef<{ scopeKey: string; ids: string[] }>({ scopeKey, ids: [] });
  const activeId = useMemo(
    () => resolveActiveId({
      activeId: active,
      ids: items.map(item => item.id),
      previousIds: shownOrder.current.scopeKey === scopeKey ? shownOrder.current.ids : [],
      expiredIds: new Set(items.filter(item => item.otp_info && isExpiredClip(item)).map(item => item.id)),
    }),
    [items, active, scopeKey],
  );
  // Until the list for a new search has replaced the old one, no clip in it is chosen.
  const listed = pagingState.scopeKey === scopeKey;
  const activeItem = useMemo(() => listed ? items.find(item => item.id === activeId) : undefined, [listed, items, activeId]);
  useEffect(() => {
    if (!items.length) return;
    shownOrder.current = { scopeKey, ids: items.map(item => item.id) };
    setActive(activeId);
  }, [items, activeId, scopeKey]);
  const multi = useMemo(() => {
    const visibleIds = new Set(items.map(item => item.id));
    return selectedIds.filter(id => visibleIds.has(id));
  }, [selectedIds, items]);
  const allVisibleSelected = useMemo(
    () => areAllVisibleSelected(multi, items),
    [multi, items],
  );
  const recentRemoval = pendingRemovals.recentRemoval;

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

  const toggle = useCallback((id: string, preserveActive = false) => {
    if (!preserveActive) setActive(id);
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

  const canUndo = pendingRemovals.canUndo;

  const undo = useCallback(() => {
    void pendingRemovals.undo();
  }, [pendingRemovals.undo]);

  const copying = useRef(false);
  const copy = useCallback(async (item: PasteItemDto, plain = false, auto = false) => {
    if (copying.current) return;
    // The list may show an expired clip a little longer.
    if (isExpiredClip(item)) {
      notify(auto ? "Couldn't paste clip" : "Couldn't copy clip", "It has expired.");
      refresh();
      return;
    }
    copying.current = true;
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
    } finally {
      copying.current = false;
    }
  }, [controller, nativeClipboard, notify, promoteItem, refresh]);

  const queueRemove = useCallback((targets: PasteItemDto[], cut = false) => {
    const filtered = targets.filter(item => !hidden.has(item.id));
    if (!filtered.length) return;
    const schedule = async () => {
      try {
        const usable = cut ? filtered.filter(item => !isExpiredClip(item)) : filtered;
        const expired = filtered.length - usable.length;
        if (!usable.length) {
          notify(filtered.length === 1 ? "Couldn't cut clip" : "Couldn't cut these clips", filtered.length === 1 ? "It has expired." : "They have expired.");
          refresh();
          return;
        }
        if (cut) {
          if (usable.length > 1) {
            if (usable.some(item => item.primary_type === "Image" || item.primary_type === "File")) {
              notify("Couldn't cut these clips together", "Cut images and files one at a time.");
              return;
            }
            await api.copyValue(usable.map(item => item.preview_text).join("\n"));
          } else {
            await api.pasteItem(usable[0].id, false, false, false);
          }
        }
        const created = pendingRemovals.enqueue(
          usable.map(item => item.id),
          localOnly,
        );
        if (expired) {
          notify(expired === 1 ? "1 expired clip was left out" : `${expired} expired clips were left out`, "Only the others were cut.");
          refresh();
        }
        if (!created) return;
        const count = created.ids.length;
        setSelectedIds([]);
        rangeBase.current = [];
        announce(
          cut
            ? (count === 1 ? "Cut clip. Undo available for 60 seconds." : `Cut ${count} clips. Undo available for 60 seconds.`)
            : (count === 1 ? "Deleted clip. Undo available for 60 seconds." : `Deleted ${count} clips. Undo available for 60 seconds.`),
        );
      } catch (error) {
        notify("Couldn't cut clip", String(error));
      }
    };
    if (filtered.some(item => item.is_pinned)) {
      confirm({
        title: filtered.length === 1 ? "Delete pinned clip?" : "Delete selected clips?",
        description: "The selection includes pinned clips. You can undo this for 60 seconds.",
        action: cut ? "Cut" : "Delete",
        confirm: () => { void schedule(); },
      });
    } else {
      void schedule();
    }
  }, [hidden, localOnly, confirm, notify, announce, pendingRemovals.enqueue, refresh]);

  const clearUnpinned = useCallback(() => {
    // Clear only what the current Space shows, so clips hidden by Work Safe are never removed unseen.
    const space = spacesEnabled && activeSpace !== "both" ? activeSpace : null;
    const name = space === "work" ? "Work" : "Personal";
    confirm({
      title: space ? `Delete unpinned ${name} clips?` : "Delete unpinned clips?",
      description: `${space
        ? `All unpinned ${name} clips will be deleted. ${space === "work" ? "Personal" : "Work"} clips stay.`
        : `All unpinned clips will be deleted${spacesEnabled ? ", both Personal and Work" : ""}.`} Verification codes are kept. You can undo this for 60 seconds.`,
      action: "Delete unpinned",
      confirm: () => {
        void (async () => {
          try {
            const unpinned: PasteItemDto[] = [];
            for (let offset = 0; ; offset += 250) {
              const page = await api.searchItems({ limit: 250, offset });
              unpinned.push(...page.filter(item => !item.is_pinned && (!space || resolveClipSpace(item) === space) && (
                !item.otp_info || (item.otp_info.channel === "clipboard"
                  && item.otp_info.badge_expires_at_ms != null && item.expires_at_ms == null)
              )));
              if (page.length < 250) break;
            }
            if (!unpinned.length) notify(space ? `No unpinned ${name} clips` : "No unpinned clips");
            else queueRemove(unpinned);
          } catch (error) {
            notify("Couldn't clear history", String(error));
          }
        })();
      },
    });
  }, [confirm, notify, queueRemove, spacesEnabled, activeSpace]);

  /** Loads the selection into the paste queue. Each clip is pasted when the person asks for the next one. */
  const loadSelectedToStack = useCallback(async (idsToLoad?: string[]) => {
    const targetIds = idsToLoad && idsToLoad.length > 0 ? idsToLoad : multi;
    if (pasting || targetIds.length < 1) return;
    setPasting(true);
    try {
      const byId = new Map(items.map(item => [item.id, item]));
      const selectedObjects = targetIds
        .map(id => byId.get(id))
        .filter((item): item is PasteItemDto => Boolean(item));
      await api.loadPasteStack(targetIds, "fifo", selectedObjects);
      notify(
        `Queued ${targetIds.length} ${targetIds.length === 1 ? "clip" : "clips"} to paste in order`,
        pasteNextHint ? `Press ${pasteNextHint} to paste each one` : undefined,
      );
      setSelectedIds([]);
      rangeBase.current = [];
    } catch (error) {
      notify("Couldn't queue clips", String(error));
    } finally {
      setPasting(false);
    }
  }, [pasting, multi, items, notify, pasteNextHint]);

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
    if (changedCount < toChange.length) {
      const affected = toChange.length === 1 ? "the clip" : `${toChange.length - changedCount} of ${toChange.length} clips`;
      notify(`Couldn't ${nextPinned ? "pin" : "unpin"} ${affected}`, failure ? String(failure) : undefined);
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
        notify("Verification code copied", "It isn't saved in your history");
        refresh();
      },
      error => notify("Couldn't copy verification code", String(error)),
    );
  }, [notify, refresh]);

  const burnOtp = useCallback((item: PasteItemDto) => {
    void api.consumeOtp(item.id, true).then(
      deleted => {
        notify(deleted === false ? "The code is still in your history" : "Code deleted on all your devices");
        refresh();
      },
      error => notify("Couldn't delete verification code", String(error)),
    );
  }, [notify, refresh]);

  const dismissOtp = useCallback((item: PasteItemDto, suppressSender = false) => {
    void api.dismissOtp(item.id, suppressSender).then(
      () => {
        notify(suppressSender ? "UniSync won't detect codes from this sender" : "Marked as not a code");
        refresh();
      },
      error => notify("Couldn't update verification code", String(error)),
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
    /** The list or its counts are out of date because the last refresh failed. */
    stale: pagingState.refreshError !== null || summaryFailed,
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
