import type { SearchItemsPageParams } from "./api";
import { compareCopyRecency } from "./types";
import type { ClipKind, HistoryPageDto, PasteItemDto, SmartLens, SpaceId, SpaceScope } from "./types";

export const PAGE_SIZE = 60;
export const MAX_BACKEND_PAGE_LIMIT = 500;
export const AUTO_LOAD_THRESHOLD_PX = 320;
export const KEYBOARD_PREFETCH_REMAINING = 5;
export const MAX_CONSECUTIVE_EMPTY_FILL_PAGES = 5;
export const SCROLL_ANCHOR_TOP_EPSILON_PX = 4;

export type HistorySectionLabel = "Pinned" | "Today" | "Yesterday" | "Earlier";

export interface HistoryScope {
  query: string;
  kind: ClipKind | null;
  smartLens: SmartLens | null;
  tag: string;
  pinned: boolean;
  originDeviceId: string | null;
  spacesEnabled: boolean;
  activeSpace: SpaceScope;
}

export type HistoryPageFetcher = (params: SearchItemsPageParams) => Promise<HistoryPageDto>;

export interface HistoryPagingState {
  scopeKey: string;
  records: PasteItemDto[];
  nextCursor: string | null;
  hasMore: boolean;
  totalCount: number | null;
  status: "idle" | "loading-initial" | "ready" | "loading-more";
  refreshing: boolean;
  initialError: string | null;
  loadMoreError: string | null;
  /** Set when the shown list could not be brought up to date. The older list stays visible. */
  refreshError: string | null;
  consecutiveEmptyAutoFills: number;
  autoFillPaused: boolean;
}

export interface ScrollMetrics {
  scrollTop: number;
  clientHeight: number;
  scrollHeight: number;
}

export interface VisibleRowRect {
  itemId: string;
  top: number;
  bottom: number;
}

export interface ScrollAnchor {
  itemId: string;
  offsetFromViewportTop: number;
  previousScrollTop: number;
}

export interface AnnotatedHistoryGroup {
  label: HistorySectionLabel;
  items: PasteItemDto[];
  mayHaveMore: boolean;
  countLabel: string;
}

export type HistoryFooterView =
  | { kind: "hidden" }
  | { kind: "loading"; text: string; countText: string | null }
  | { kind: "error"; text: string; detail: string; actionLabel: string }
  | { kind: "manual-fallback"; text: string; actionLabel: string }
  | { kind: "more-available"; text: string }
  | { kind: "end"; text: string };

export function resolveBackendSpaceId(
  spacesEnabled: boolean,
  activeSpace: SpaceScope,
): SpaceId | null {
  return spacesEnabled && activeSpace !== "both" ? activeSpace : null;
}

export function isRegexSmartLens(smartLens: SmartLens | null): boolean {
  return smartLens === "notes" || smartLens === "web_contacts" || smartLens === "dev_design";
}

export function buildHistoryScopeKey(scope: HistoryScope): string {
  return JSON.stringify([
    scope.query,
    scope.kind,
    scope.smartLens,
    scope.tag,
    scope.pinned,
    scope.originDeviceId,
    scope.spacesEnabled ? scope.activeSpace : "both",
  ]);
}

export function buildHistoryQueryParams(scope: HistoryScope): Omit<SearchItemsPageParams, "limit" | "cursor" | "includeTotal"> {
  return {
    query: scope.query,
    kind: scope.kind,
    smartLens: scope.smartLens,
    tag: scope.tag || null,
    pinnedOnly: scope.pinned,
    originDeviceId: scope.originDeviceId ?? null,
    spaceId: resolveBackendSpaceId(scope.spacesEnabled, scope.activeSpace),
    sortOrder: "pinned_first",
  };
}

export function createInitialHistoryPagingState(scopeKey: string): HistoryPagingState {
  return {
    scopeKey,
    records: [],
    nextCursor: null,
    hasMore: false,
    totalCount: null,
    status: "loading-initial",
    refreshing: false,
    initialError: null,
    loadMoreError: null,
    refreshError: null,
    consecutiveEmptyAutoFills: 0,
    autoFillPaused: false,
  };
}

function isNewerRevision(incoming: PasteItemDto, existing: PasteItemDto): boolean {
  if (incoming.updated_ms !== existing.updated_ms) return incoming.updated_ms > existing.updated_ms;
  const logical = (incoming.updated_logical ?? 0) - (existing.updated_logical ?? 0);
  return logical > 0 || (logical === 0 && compareCopyRecency(incoming, existing) < 0);
}

export function dedupeRecordsById(records: readonly PasteItemDto[]): PasteItemDto[] {
  const indexById = new Map<string, number>();
  const out: PasteItemDto[] = [];
  for (const item of records) {
    const existingIdx = indexById.get(item.id);
    if (existingIdx !== undefined) {
      if (isNewerRevision(item, out[existingIdx])) {
        out[existingIdx] = item;
      }
      continue;
    }
    indexById.set(item.id, out.length);
    out.push(item);
  }
  return out;
}

export function appendHistoryPage(
  existing: readonly PasteItemDto[],
  page: HistoryPageDto,
  previousCursor: string | null,
  previousTotalCount: number | null,
): {
  records: PasteItemDto[];
  addedCount: number;
  nextCursor: string | null;
  hasMore: boolean;
  totalCount: number | null;
} {
  const indexById = new Map<string, number>();
  const records = [...existing];
  for (let i = 0; i < records.length; i += 1) {
    indexById.set(records[i].id, i);
  }
  let addedCount = 0;
  for (const incoming of page.items) {
    const existingIdx = indexById.get(incoming.id);
    if (existingIdx !== undefined) {
      if (isNewerRevision(incoming, records[existingIdx])) {
        records[existingIdx] = incoming;
      }
      continue;
    }
    indexById.set(incoming.id, records.length);
    records.push(incoming);
    addedCount += 1;
  }

  const cursorAdvanced =
    page.next_cursor !== null && (previousCursor === null || page.next_cursor !== previousCursor);
  const hasMore = Boolean(page.has_more && cursorAdvanced);
  const nextCursor = hasMore ? page.next_cursor : null;
  const totalCount =
    page.total_count !== null && Number.isFinite(page.total_count)
      ? page.total_count
      : previousTotalCount;

  return {
    records,
    addedCount,
    nextCursor,
    hasMore,
    totalCount,
  };
}

export function reconcileRefreshedWindow(
  refreshedPage: HistoryPageDto,
  previousTotalCount: number | null,
): {
  records: PasteItemDto[];
  nextCursor: string | null;
  hasMore: boolean;
  totalCount: number | null;
} {
  const records = dedupeRecordsById(refreshedPage.items);
  const hasMore = Boolean(refreshedPage.has_more && refreshedPage.next_cursor !== null);
  const nextCursor = hasMore ? refreshedPage.next_cursor : null;
  const totalCount =
    refreshedPage.total_count !== null && Number.isFinite(refreshedPage.total_count)
      ? refreshedPage.total_count
      : previousTotalCount;
  return {
    records,
    nextCursor,
    hasMore,
    totalCount,
  };
}

export async function fetchRefreshedHistoryWindow(
  fetchPage: HistoryPageFetcher,
  queryParams: Omit<SearchItemsPageParams, "limit" | "cursor" | "includeTotal">,
  targetCount: number,
  isCancelled: () => boolean,
  previousTotal: number | null = null,
): Promise<HistoryPageDto | null> {
  let needed = Math.max(PAGE_SIZE, Math.trunc(targetCount));
  const collected: PasteItemDto[] = [];
  let cursor: string | null = null;
  let hasMore = false;
  let totalCount: number | null = null;
  let chunkIndex = 0;

  while (collected.length < needed) {
    const remaining = needed - collected.length;
    const chunkLimit = Math.min(MAX_BACKEND_PAGE_LIMIT, remaining);
    const page = await fetchPage({
      ...queryParams,
      limit: chunkLimit,
      cursor,
      includeTotal: chunkIndex === 0,
    });
    if (isCancelled()) return null;

    if (chunkIndex === 0 && page.total_count !== null && Number.isFinite(page.total_count)) {
      totalCount = page.total_count;
      // A new arrival must not push the last selected row out of the loaded window.
      // Limit catch-up to a page so a large sync cannot fetch the entire history.
      if (previousTotal !== null) {
        needed += Math.min(PAGE_SIZE, Math.max(0, totalCount - previousTotal));
      }
    }
    collected.push(...page.items);

    const nextCursor: string | null = page.next_cursor;
    const cursorAdvanced: boolean = nextCursor !== null && nextCursor !== cursor;
    hasMore = Boolean(page.has_more && cursorAdvanced);
    cursor = hasMore ? nextCursor : null;
    chunkIndex += 1;

    if (!hasMore || !cursor || page.items.length === 0) {
      break;
    }
  }

  return {
    items: dedupeRecordsById(collected),
    next_cursor: hasMore ? cursor : null,
    has_more: hasMore,
    total_count: totalCount,
  };
}

export function canTriggerAutoLoadMore(state: HistoryPagingState): boolean {
  return (
    state.status === "ready" &&
    !state.refreshing &&
    state.hasMore &&
    state.nextCursor !== null &&
    state.loadMoreError === null &&
    !state.autoFillPaused
  );
}

export function isNearBottom(
  metrics: ScrollMetrics,
  thresholdPx = AUTO_LOAD_THRESHOLD_PX,
): boolean {
  if (metrics.clientHeight <= 0) return false;
  const distanceFromBottom = metrics.scrollHeight - (metrics.scrollTop + metrics.clientHeight);
  return distanceFromBottom <= thresholdPx;
}

export function needsShortListFill(
  metrics: ScrollMetrics,
  thresholdPx = AUTO_LOAD_THRESHOLD_PX,
): boolean {
  if (metrics.clientHeight <= 0) return false;
  return metrics.scrollHeight <= metrics.clientHeight + thresholdPx;
}

export function shouldPrefetchForKeyboard(
  nextIndex: number,
  loadedCount: number,
  hasMore: boolean,
  prefetchRemaining = KEYBOARD_PREFETCH_REMAINING,
): boolean {
  if (!hasMore || loadedCount <= 0) return false;
  return loadedCount - 1 - nextIndex <= prefetchRemaining;
}

export function computeScopeLoadDelayMs(params: {
  isScopeChange: boolean;
  queryChanged: boolean;
  query: string;
}): number {
  return params.isScopeChange && params.queryChanged && Boolean(params.query) ? 120 : 0;
}

export function captureScrollAnchors(
  scrollTop: number,
  containerTop: number,
  rows: readonly VisibleRowRect[],
  topEpsilonPx = SCROLL_ANCHOR_TOP_EPSILON_PX,
  maxAnchors = 4,
): ScrollAnchor[] {
  if (scrollTop <= topEpsilonPx || rows.length === 0) return [];
  const firstVisibleIdx = rows.findIndex(row => row.bottom > containerTop + 1);
  const start = firstVisibleIdx >= 0 ? firstVisibleIdx : 0;
  const out: ScrollAnchor[] = [];
  for (let i = start; i < rows.length && out.length < maxAnchors; i += 1) {
    const row = rows[i];
    out.push({
      itemId: row.itemId,
      offsetFromViewportTop: row.top - containerTop,
      previousScrollTop: scrollTop,
    });
  }
  return out;
}

const ANCHOR_CLUSTER_TOLERANCE_PX = 2;

export function computeRestoredScrollTop(params: {
  anchors: readonly ScrollAnchor[];
  currentScrollTop: number;
  containerTop: number;
  resolveRowTop: (itemId: string) => number | null;
}): number | null {
  const deltas: number[] = [];
  for (const anchor of params.anchors) {
    const rowTop = params.resolveRowTop(anchor.itemId);
    if (rowTop === null) continue;
    const currentOffset = rowTop - params.containerTop;
    deltas.push(currentOffset - anchor.offsetFromViewportTop);
  }
  if (deltas.length === 0) return null;

  // Prefer the largest consensus cluster (>= 2 surviving anchors within 2px).
  // Live prepends shift all visible rows equally, while a single copied/pinned/edited
  // row relocating to top or bottom appears as an outlier and is ignored.
  let bestCluster: number[] | null = null;
  let bestClusterAvg = Infinity;
  for (const seed of deltas) {
    const cluster = deltas.filter(d => Math.abs(d - seed) <= ANCHOR_CLUSTER_TOLERANCE_PX);
    if (cluster.length < 2) continue;
    const avg = cluster.reduce((sum, val) => sum + val, 0) / cluster.length;
    if (
      bestCluster === null ||
      cluster.length > bestCluster.length ||
      (cluster.length === bestCluster.length && Math.abs(avg) < Math.abs(bestClusterAvg))
    ) {
      bestCluster = cluster;
      bestClusterAvg = avg;
    }
  }

  let chosenDelta: number;
  if (bestCluster !== null) {
    chosenDelta = bestClusterAvg;
  } else {
    // No >=2 consensus cluster (e.g. only 1 surviving anchor, or 2 anchors where 1 relocated):
    // choose the smallest magnitude shift so an outlier relocation cannot snap scroll to top.
    chosenDelta = deltas.reduce((best, cur) => (Math.abs(cur) < Math.abs(best) ? cur : best), deltas[0]);
  }

  if (Math.abs(chosenDelta) < 0.5) return null;
  return Math.max(0, params.currentScrollTop + chosenDelta);
}

export function buildAnnotatedHistoryGroups(
  items: readonly PasteItemDto[],
  now: number,
  hasMore: boolean,
  sectionFor: (item: Pick<PasteItemDto, "is_pinned" | "copied_ms" | "created_ms">, now: number) => HistorySectionLabel,
): AnnotatedHistoryGroup[] {
  const order: readonly HistorySectionLabel[] = ["Pinned", "Today", "Yesterday", "Earlier"];
  const buckets = new Map<HistorySectionLabel, PasteItemDto[]>();
  for (const item of items) {
    const label = sectionFor(item, now);
    const list = buckets.get(label);
    if (list) list.push(item);
    else buckets.set(label, [item]);
  }
  const nonEmpty = order
    .map(label => ({ label, items: buckets.get(label) ?? [] }))
    .filter(group => group.items.length > 0);

  return nonEmpty.map((group, idx) => {
    const mayHaveMore = hasMore && idx === nonEmpty.length - 1;
    return {
      label: group.label,
      items: group.items,
      mayHaveMore,
      countLabel: mayHaveMore ? `${group.items.length}+` : String(group.items.length),
    };
  });
}

export function computeVisibleTotalCount(params: {
  backendTotalCount: number | null;
  loadedRawCount: number;
  visibleCount: number;
  hasMore: boolean;
  clientFiltered: boolean;
}): number | null {
  const { backendTotalCount, loadedRawCount, visibleCount, hasMore, clientFiltered } = params;
  if (!hasMore) return visibleCount;
  if (backendTotalCount === null) return null;
  if (clientFiltered) {
    const hiddenInLoaded = Math.max(0, loadedRawCount - visibleCount);
    return Math.max(visibleCount, backendTotalCount - hiddenInLoaded);
  }
  return Math.max(visibleCount, backendTotalCount);
}

export function areAllVisibleSelected(
  selectedIds: readonly string[],
  visibleItems: readonly { id: string }[],
): boolean {
  if (visibleItems.length === 0) return false;
  const selectedSet = new Set(selectedIds);
  return visibleItems.every(item => selectedSet.has(item.id));
}

export function toggleSelectAllVisible(
  selectedIds: readonly string[],
  visibleItems: readonly { id: string }[],
): string[] {
  if (visibleItems.length === 0) return [];
  if (areAllVisibleSelected(selectedIds, visibleItems)) {
    return [];
  }
  return visibleItems.map(item => item.id);
}

export function formatSelectToggleLabel(params: {
  visibleCount: number;
  allVisibleSelected: boolean;
  hasMore: boolean;
  variant: "header" | "dock";
}): string {
  const { visibleCount, allVisibleSelected, hasMore, variant } = params;
  if (variant === "dock") {
    if (allVisibleSelected) return "None";
    return hasMore ? "Select loaded" : "Select all";
  }
  if (allVisibleSelected) {
    return `Clear ${visibleCount}`;
  }
  return hasMore ? `Select ${visibleCount} loaded` : `Select ${visibleCount}`;
}

export function getHistoryFooterView(params: {
  visibleCount: number;
  totalCount: number | null;
  hasMore: boolean;
  loadingInitial: boolean;
  loadingMore: boolean;
  loadMoreError: string | null;
  autoFillPaused: boolean;
}): HistoryFooterView {
  const { visibleCount, totalCount, hasMore, loadingInitial, loadingMore, loadMoreError, autoFillPaused } = params;
  if (loadingInitial) return { kind: "hidden" };

  const countText =
    totalCount !== null && totalCount > visibleCount
      ? `Showing ${visibleCount} of ${totalCount}`
      : visibleCount > 0
        ? `${visibleCount} loaded`
        : null;

  if (loadingMore) {
    return {
      kind: "loading",
      text: "Loading older clips…",
      countText,
    };
  }
  if (loadMoreError) {
    return {
      kind: "error",
      text: "Couldn't load older clips",
      detail: loadMoreError,
      actionLabel: "Retry",
    };
  }
  if (hasMore && autoFillPaused) {
    return {
      kind: "manual-fallback",
      text: countText ?? "More older clips available",
      actionLabel: "Load older clips",
    };
  }
  if (hasMore) {
    return {
      kind: "more-available",
      text: countText ?? "More older clips available",
    };
  }
  if (visibleCount > 0) {
    return {
      kind: "end",
      text: visibleCount === 1 ? "End of history · 1 clip" : `All ${visibleCount} clips loaded`,
    };
  }
  return { kind: "hidden" };
}

export interface HistoryPagingControllerOptions {
  fetchPage: HistoryPageFetcher;
  pageSize?: number;
  maxConsecutiveEmptyAutoFills?: number;
}

/**
 * Pure, framework-agnostic coordinator for cursor-based incremental history paging.
 * Handles monotonic scope cancellation, strict in-flight deduplication, short-list empty-page
 * capping, background live refreshes without wiping loaded items, and error/retry transitions.
 */
export class HistoryPagingController {
  private readonly fetchPage: HistoryPageFetcher;
  private readonly pageSize: number;
  private readonly maxEmptyAutoFills: number;
  private readonly listeners = new Set<(state: HistoryPagingState) => void>();

  private state: HistoryPagingState;
  private currentScope: HistoryScope;
  private scopeGen = 0;
  private refreshGen = 0;
  private activeMoreToken = 0;
  private moreTokenSeq = 0;

  constructor(initialScope: HistoryScope, options: HistoryPagingControllerOptions) {
    this.fetchPage = options.fetchPage;
    this.pageSize = options.pageSize ?? PAGE_SIZE;
    this.maxEmptyAutoFills = options.maxConsecutiveEmptyAutoFills ?? MAX_CONSECUTIVE_EMPTY_FILL_PAGES;
    this.currentScope = initialScope;
    this.state = createInitialHistoryPagingState(buildHistoryScopeKey(initialScope));
  }

  get generation() { return this.scopeGen; }

  getState(): HistoryPagingState {
    return this.state;
  }

  subscribe(listener: (state: HistoryPagingState) => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private commit(next: HistoryPagingState): void {
    this.state = next;
    for (const listener of this.listeners) {
      listener(next);
    }
  }

  /**
   * Cancels any in-flight page or refresh requests and resets state immediately for a new scope.
   * Useful before debouncing a search query so old responses can never land on the new query.
   */
  beginScopeTransition(scope: HistoryScope): number {
    this.scopeGen += 1;
    this.refreshGen += 1;
    this.activeMoreToken = 0;
    this.currentScope = scope;
    const scopeKey = buildHistoryScopeKey(scope);
    this.commit(createInitialHistoryPagingState(scopeKey));
    return this.scopeGen;
  }

  /**
   * Fetches page 0 for `scope`. If `expectedScopeGen` is provided (from `beginScopeTransition`),
   * uses that generation; otherwise starts a fresh scope transition immediately.
   */
  async loadInitial(
    scope: HistoryScope,
    opts?: { expectedScopeGen?: number },
  ): Promise<boolean> {
    const gen =
      opts?.expectedScopeGen !== undefined ? opts.expectedScopeGen : this.beginScopeTransition(scope);
    if (gen !== this.scopeGen) return false;

    const scopeKey = buildHistoryScopeKey(scope);
    const queryParams = buildHistoryQueryParams(scope);
    try {
      const page = await this.fetchPage({
        ...queryParams,
        limit: this.pageSize,
        cursor: null,
        includeTotal: true,
      });
      if (gen !== this.scopeGen) return false;
      const merged = reconcileRefreshedWindow(page, null);
      this.commit({
        scopeKey,
        records: merged.records,
        nextCursor: merged.nextCursor,
        hasMore: merged.hasMore,
        totalCount: merged.totalCount,
        status: "ready",
        refreshing: false,
        initialError: null,
        loadMoreError: null,
        refreshError: null,
        consecutiveEmptyAutoFills: 0,
        autoFillPaused: false,
      });
      return true;
    } catch (error) {
      if (gen !== this.scopeGen) return false;
      this.commit({
        scopeKey,
        records: [],
        nextCursor: null,
        hasMore: false,
        totalCount: null,
        status: "idle",
        refreshing: false,
        initialError: String(error),
        loadMoreError: null,
        refreshError: null,
        consecutiveEmptyAutoFills: 0,
        autoFillPaused: false,
      });
      return false;
    }
  }

  /**
   * Appends the next cursor page. Enforces strict synchronous in-flight deduplication and
   * pauses automatic paging on error or after `maxEmptyAutoFills` consecutive 0-visible pages.
   */
  async loadMore(opts?: {
    auto?: boolean;
    countVisible?: (records: readonly PasteItemDto[]) => number;
  }): Promise<boolean> {
    const auto = Boolean(opts?.auto);
    if (this.activeMoreToken !== 0) return false;
    if (auto) {
      if (!canTriggerAutoLoadMore(this.state)) return false;
    } else if (
      this.state.status !== "ready" ||
      this.state.refreshing ||
      !this.state.hasMore ||
      this.state.nextCursor === null
    ) {
      return false;
    }

    const token = ++this.moreTokenSeq;
    this.activeMoreToken = token;
    const capturedScopeGen = this.scopeGen;
    const capturedRefreshGen = this.refreshGen;
    const cursor = this.state.nextCursor;
    const prevVisibleCount = opts?.countVisible
      ? opts.countVisible(this.state.records)
      : this.state.records.length;

    this.commit({
      ...this.state,
      status: "loading-more",
      loadMoreError: null,
      refreshError: null,
      consecutiveEmptyAutoFills: auto ? this.state.consecutiveEmptyAutoFills : 0,
      autoFillPaused: auto ? this.state.autoFillPaused : false,
    });

    const queryParams = buildHistoryQueryParams(this.currentScope);
    try {
      const page = await this.fetchPage({
        ...queryParams,
        limit: this.pageSize,
        cursor,
        includeTotal: !isRegexSmartLens(this.currentScope.smartLens),
      });
      if (
        capturedScopeGen !== this.scopeGen ||
        capturedRefreshGen !== this.refreshGen ||
        this.activeMoreToken !== token
      ) {
        return false;
      }
      this.activeMoreToken = 0;

      const merged = appendHistoryPage(
        this.state.records,
        page,
        cursor,
        this.state.totalCount,
      );
      const nextVisibleCount = opts?.countVisible
        ? opts.countVisible(merged.records)
        : merged.records.length;
      const visibleAdded = Math.max(0, nextVisibleCount - prevVisibleCount);

      let consecutiveEmptyAutoFills = 0;
      let autoFillPaused = false;
      if (auto && visibleAdded === 0 && merged.hasMore) {
        consecutiveEmptyAutoFills = this.state.consecutiveEmptyAutoFills + 1;
        autoFillPaused = consecutiveEmptyAutoFills >= this.maxEmptyAutoFills;
      }

      this.commit({
        ...this.state,
        records: merged.records,
        nextCursor: merged.nextCursor,
        hasMore: merged.hasMore,
        totalCount: merged.totalCount,
        status: "ready",
        loadMoreError: null,
        refreshError: null,
        consecutiveEmptyAutoFills,
        autoFillPaused,
      });
      return true;
    } catch (error) {
      if (
        capturedScopeGen !== this.scopeGen ||
        capturedRefreshGen !== this.refreshGen ||
        this.activeMoreToken !== token
      ) {
        return false;
      }
      this.activeMoreToken = 0;
      this.commit({
        ...this.state,
        status: "ready",
        loadMoreError: String(error),
      });
      return false;
    } finally {
      // An IPC already sent to the native process cannot be cancelled. Keep its
      // slot until it settles, even if a live refresh superseded the result.
      if (this.activeMoreToken === token) {
        this.activeMoreToken = 0;
        if (this.state.status === "loading-more") this.commit({ ...this.state, status: "ready" });
      }
    }
  }

  /**
   * Background refresh of the currently loaded depth on live clipboard events.
   * Never wipes already-loaded items on error, cancels any pre-refresh `loadMore`, and invokes
   * `onBeforeCommit` right before updating state so the UI can capture a DOM scroll anchor.
   */
  async refreshLoadedWindow(opts?: { onBeforeCommit?: () => void }): Promise<boolean> {
    if (this.state.status === "idle" && this.state.initialError !== null && this.state.records.length === 0) {
      return this.loadInitial(this.currentScope);
    }
    if (this.state.status === "loading-initial") {
      return this.loadInitial(this.currentScope);
    }

    const capturedScopeGen = this.scopeGen;
    this.refreshGen += 1;
    const capturedRefreshGen = this.refreshGen;

    const targetCount = Math.max(this.pageSize, this.state.records.length);
    this.commit({
      ...this.state,
      status: this.activeMoreToken ? "loading-more" : "ready",
      refreshing: true,
    });

    const queryParams = buildHistoryQueryParams(this.currentScope);
    try {
      const refreshed = await fetchRefreshedHistoryWindow(
        this.fetchPage,
        queryParams,
        targetCount,
        () => capturedScopeGen !== this.scopeGen || capturedRefreshGen !== this.refreshGen,
        this.state.totalCount,
      );
      if (
        !refreshed ||
        capturedScopeGen !== this.scopeGen ||
        capturedRefreshGen !== this.refreshGen
      ) {
        return false;
      }
      const merged = reconcileRefreshedWindow(refreshed, this.state.totalCount);
      const samePage = merged.nextCursor !== null && merged.nextCursor === this.state.nextCursor;
      opts?.onBeforeCommit?.();
      this.commit({
        ...this.state,
        records: merged.records,
        nextCursor: merged.nextCursor,
        hasMore: merged.hasMore,
        totalCount: merged.totalCount,
        status: this.activeMoreToken ? "loading-more" : "ready",
        refreshing: false,
        initialError: null,
        loadMoreError: samePage ? this.state.loadMoreError : null,
        refreshError: null,
        consecutiveEmptyAutoFills: samePage ? this.state.consecutiveEmptyAutoFills : 0,
        autoFillPaused: samePage && this.state.autoFillPaused,
      });
      return true;
    } catch (error) {
      if (capturedScopeGen !== this.scopeGen || capturedRefreshGen !== this.refreshGen) {
        return false;
      }
      this.commit({
        ...this.state,
        refreshing: false,
        refreshError: String(error),
      });
      return false;
    }
  }

  patchRecord(updated: PasteItemDto): void {
    let matched = false;
    const records = this.state.records.map(record => {
      if (record.id !== updated.id) return record;
      matched = true;
      return updated;
    });
    if (!matched) return;
    this.commit({
      ...this.state,
      records,
    });
  }

  promoteRecord(
    promoted: PasteItemDto,
    promote: (records: readonly PasteItemDto[], item: PasteItemDto) => PasteItemDto[],
    opts?: { onBeforeCommit?: () => void },
  ): void {
    if (this.state.status === "loading-initial") return;
    opts?.onBeforeCommit?.();
    this.commit({
      ...this.state,
      records: promote(this.state.records, promoted),
    });
  }

  removeRecords(
    ids: readonly string[],
    opts?: { onBeforeCommit?: () => void },
  ): number {
    if (ids.length === 0 || this.state.records.length === 0) return 0;
    const idSet = new Set(ids);
    const nextRecords = this.state.records.filter(record => !idSet.has(record.id));
    const removedCount = this.state.records.length - nextRecords.length;
    if (removedCount === 0) return 0;
    const nextTotalCount =
      this.state.totalCount !== null
        ? Math.max(nextRecords.length, this.state.totalCount - removedCount)
        : null;
    opts?.onBeforeCommit?.();
    this.commit({
      ...this.state,
      records: nextRecords,
      totalCount: nextTotalCount,
    });
    return removedCount;
  }

  dispose(): void {
    this.scopeGen += 1;
    this.refreshGen += 1;
    this.activeMoreToken = 0;
  }
}
