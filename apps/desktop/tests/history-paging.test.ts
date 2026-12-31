import { describe, expect, test } from "bun:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { HistoryStreamFooter } from "../src/App";
import { historySectionFor, promoteClipInList } from "../src/history";
import {
  appendHistoryPage,
  areAllVisibleSelected,
  AUTO_LOAD_THRESHOLD_PX,
  buildAnnotatedHistoryGroups,
  buildHistoryQueryParams,
  buildHistoryScopeKey,
  canTriggerAutoLoadMore,
  captureScrollAnchors,
  computeRestoredScrollTop,
  computeScopeLoadDelayMs,
  computeVisibleTotalCount,
  fetchRefreshedHistoryWindow,
  formatSelectToggleLabel,
  getHistoryFooterView,
  HistoryPagingController,
  isNearBottom,
  MAX_CONSECUTIVE_EMPTY_FILL_PAGES,
  needsShortListFill,
  resolveBackendSpaceId,
  shouldPrefetchForKeyboard,
  toggleSelectAllVisible,
  type HistoryScope,
} from "../src/history-paging";
import { sliceFallbackSearchPage, type SearchItemsPageParams } from "../src/api";
import type { HistoryPageDto, PasteItemDto } from "../src/types";

const BASE_NOW = new Date(2026, 6, 15, 14, 0, 0).getTime();

function makeClip(id: string, overrides: Partial<PasteItemDto> = {}): PasteItemDto {
  return {
    id,
    origin_device_id: "dev-self",
    origin_device_name: "MacBook Pro",
    created_ms: BASE_NOW - 10_000,
    updated_ms: BASE_NOW - 10_000,
    primary_type: "Text",
    preview_text: `Clip ${id}`,
    html_content: null,
    rich_source: null,
    source_app_id: "com.apple.Notes",
    source_app_name: "Notes",
    is_code_snippet: false,
    code_language: null,
    color_info: null,
    is_pinned: false,
    tags: [],
    ocr_text: null,
    url_title: null,
    total_size_bytes: 12,
    file_name: null,
    file_entries: [],
    thumbnail_data_url: null,
    image_width: null,
    image_height: null,
    mime_type: "text/plain",
    blob_cached_locally: true,
    kept_offline: false,
    acked_peer_ids: [],
    otp_info: null,
    expires_at_ms: null,
    smart_lens: "notes",
    detected_entities: [],
    space_id: "personal",
    is_bridged: false,
    bridged_expires_at_ms: null,
    ocr_status: "none",
    ...overrides,
  };
}

function makeRangeClips(prefix: string, start: number, count: number, baseMs = BASE_NOW): PasteItemDto[] {
  return Array.from({ length: count }, (_, idx) => {
    const num = start + idx;
    return makeClip(`${prefix}-${num}`, {
      updated_ms: baseMs - num * 1000,
      created_ms: baseMs - num * 1000,
    });
  });
}

function makeScope(overrides: Partial<HistoryScope> = {}): HistoryScope {
  return {
    query: "",
    kind: null,
    smartLens: null,
    tag: "",
    pinned: false,
    originDeviceId: null,
    spacesEnabled: false,
    activeSpace: "both",
    ...overrides,
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("History Paging Geometry, Scope & Pure Helpers (PRO-65)", () => {
  test("scope keys & backend spaceId resolution include search, filters, device, and active space", () => {
    const base = makeScope();
    expect(buildHistoryScopeKey(base)).not.toBe(buildHistoryScopeKey(makeScope({ query: "invoice" })));
    expect(buildHistoryScopeKey(base)).not.toBe(buildHistoryScopeKey(makeScope({ kind: "Image" })));
    expect(buildHistoryScopeKey(base)).not.toBe(buildHistoryScopeKey(makeScope({ smartLens: "codes" })));
    expect(buildHistoryScopeKey(base)).not.toBe(buildHistoryScopeKey(makeScope({ pinned: true })));
    expect(buildHistoryScopeKey(base)).not.toBe(buildHistoryScopeKey(makeScope({ originDeviceId: "dev-2" })));

    // When Spaces is disabled, activeSpace does not change scope key or backend spaceId
    expect(buildHistoryScopeKey(makeScope({ spacesEnabled: false, activeSpace: "personal" }))).toBe(
      buildHistoryScopeKey(makeScope({ spacesEnabled: false, activeSpace: "work" })),
    );
    expect(resolveBackendSpaceId(false, "work")).toBeNull();

    // When Spaces is enabled, Personal/Work split scope keys and pass spaceId; Both sends null
    expect(buildHistoryScopeKey(makeScope({ spacesEnabled: true, activeSpace: "personal" }))).not.toBe(
      buildHistoryScopeKey(makeScope({ spacesEnabled: true, activeSpace: "work" })),
    );
    expect(resolveBackendSpaceId(true, "personal")).toBe("personal");
    expect(resolveBackendSpaceId(true, "work")).toBe("work");
    expect(resolveBackendSpaceId(true, "both")).toBeNull();

    const params = buildHistoryQueryParams(
      makeScope({
        query: "auth",
        kind: "Code",
        originDeviceId: "dev-pc",
        spacesEnabled: true,
        activeSpace: "work",
      }),
    );
    expect(params).toMatchObject({
      query: "auth",
      kind: "Code",
      originDeviceId: "dev-pc",
      spaceId: "work",
      sortOrder: "pinned_first",
    });
  });

  test("scroll geometry detects near-bottom, fast scroll to bottom, short lists, and keyboard prefetch", () => {
    // Far from bottom
    expect(
      isNearBottom({ scrollTop: 0, clientHeight: 600, scrollHeight: 2400 }, AUTO_LOAD_THRESHOLD_PX),
    ).toBe(false);

    // Within threshold of bottom
    expect(
      isNearBottom({ scrollTop: 1500, clientHeight: 600, scrollHeight: 2400 }, AUTO_LOAD_THRESHOLD_PX),
    ).toBe(true);

    // Fast scroll jumping all the way to bottom
    expect(
      isNearBottom({ scrollTop: 1800, clientHeight: 600, scrollHeight: 2400 }, AUTO_LOAD_THRESHOLD_PX),
    ).toBe(true);

    // Short list where content does not overflow viewport yet
    expect(
      needsShortListFill({ scrollTop: 0, clientHeight: 800, scrollHeight: 420 }, AUTO_LOAD_THRESHOLD_PX),
    ).toBe(true);
    expect(
      isNearBottom({ scrollTop: 0, clientHeight: 800, scrollHeight: 420 }, AUTO_LOAD_THRESHOLD_PX),
    ).toBe(true);

    // Zero-height unmounted/hidden pane never triggers paging
    expect(isNearBottom({ scrollTop: 0, clientHeight: 0, scrollHeight: 0 })).toBe(false);
    expect(needsShortListFill({ scrollTop: 0, clientHeight: 0, scrollHeight: 0 })).toBe(false);

    // Keyboard ArrowDown prefetches within 5 items of end
    expect(shouldPrefetchForKeyboard(50, 60, true)).toBe(false);
    expect(shouldPrefetchForKeyboard(54, 60, true)).toBe(true);
    expect(shouldPrefetchForKeyboard(59, 60, true)).toBe(true);
    expect(shouldPrefetchForKeyboard(59, 60, false)).toBe(false);
  });

  test("appendHistoryPage deduplicates IDs, updates newer duplicates in place, and guards non-advancing cursors", () => {
    const existing = [
      makeClip("c1", { updated_ms: 5000, preview_text: "old" }),
      makeClip("c2", { updated_ms: 4000 }),
    ];
    const merged = appendHistoryPage(
      existing,
      {
        items: [
          makeClip("c1", { updated_ms: 6000, preview_text: "edited" }),
          makeClip("c2", { updated_ms: 3000, preview_text: "stale" }),
          makeClip("c3", { updated_ms: 2000 }),
        ],
        next_cursor: "cur-2",
        has_more: true,
        total_count: null,
      },
      "cur-1",
      120,
    );

    expect(merged.records.map(r => r.id)).toEqual(["c1", "c2", "c3"]);
    expect(merged.records[0].preview_text).toBe("edited");
    expect(merged.records[1].preview_text).toBe("Clip c2");
    expect(merged.addedCount).toBe(1);
    expect(merged.hasMore).toBe(true);
    expect(merged.nextCursor).toBe("cur-2");
    expect(merged.totalCount).toBe(120);

    // Non-advancing cursor terminates cleanly to prevent infinite loops
    const stuck = appendHistoryPage(
      merged.records,
      { items: [], next_cursor: "cur-2", has_more: true, total_count: 120 },
      "cur-2",
      120,
    );
    expect(stuck.hasMore).toBe(false);
    expect(stuck.nextCursor).toBeNull();
  });

  test("a duplicate with the same revision can supply a more recent copy time", () => {
    const old = makeClip("same", { created_ms: 100, copied_ms: 100, updated_ms: 300 });
    const recovered = { ...old, copied_ms: 200 };
    const merged = appendHistoryPage([old], {
      items: [recovered, old], next_cursor: null, has_more: false, total_count: 1,
    }, null, 1);
    expect(merged.records).toEqual([recovered]);
  });

  test("scroll anchor capture & restoration preserves viewport position on live prepends and handles deleted anchor", () => {
    // At top of list (scrollTop <= 4): never anchor so new live clips appear naturally at top
    expect(
      captureScrollAnchors(2, 100, [
        { itemId: "a", top: 108, bottom: 158 },
        { itemId: "b", top: 160, bottom: 210 },
      ]),
    ).toEqual([]);

    // Scrolled down: capture topmost 4 visible rows (skipping rows entirely above containerTop)
    const anchors = captureScrollAnchors(1200, 100, [
      { itemId: "above", top: 40, bottom: 90 },
      { itemId: "row-1", top: 92, bottom: 142 },
      { itemId: "row-2", top: 144, bottom: 194 },
      { itemId: "row-3", top: 196, bottom: 246 },
      { itemId: "row-4", top: 248, bottom: 298 },
      { itemId: "row-5", top: 300, bottom: 350 },
    ]);
    expect(anchors.map(a => a.itemId)).toEqual(["row-1", "row-2", "row-3", "row-4"]);
    expect(anchors[0].offsetFromViewportTop).toBe(-8);

    // Two new clips prepended above viewport (+108px shift across all rows): scrollTop adjusts 1200 -> 1308
    const restored = computeRestoredScrollTop({
      anchors,
      currentScrollTop: 1200,
      containerTop: 100,
      resolveRowTop: id =>
        id === "row-1" ? 200 : id === "row-2" ? 252 : id === "row-3" ? 304 : id === "row-4" ? 356 : null,
    });
    expect(restored).toBe(1308);

    // Topmost visible row copied/pinned/edited and relocated to index 0 (-1200px outlier),
    // while rows 2..4 remain in place (delta = 0): consensus cluster prevents snapping to top!
    const afterTopPromote = computeRestoredScrollTop({
      anchors,
      currentScrollTop: 1200,
      containerTop: 100,
      resolveRowTop: id =>
        id === "row-1" ? -1108 : id === "row-2" ? 144 : id === "row-3" ? 196 : id === "row-4" ? 248 : null,
    });
    expect(afterTopPromote).toBeNull();

    // Topmost visible row promoted to top AND 2 live clips arrived above (+104px on rows 2..4):
    // consensus cluster of rows 2..4 restores +104px instead of snapping to -1100px
    const promotePlusPrepend = computeRestoredScrollTop({
      anchors,
      currentScrollTop: 1200,
      containerTop: 100,
      resolveRowTop: id =>
        id === "row-1" ? -1004 : id === "row-2" ? 248 : id === "row-3" ? 300 : id === "row-4" ? 352 : null,
    });
    expect(promotePlusPrepend).toBe(1304);

    // Deleted topmost row + relocated second row + bulk +54px shift on rows 3..4:
    // consensus cluster of rows 3..4 restores +54px
    const deletedAndRelocated = computeRestoredScrollTop({
      anchors,
      currentScrollTop: 1200,
      containerTop: 100,
      resolveRowTop: id =>
        id === "row-1" ? null : id === "row-2" ? -900 : id === "row-3" ? 250 : id === "row-4" ? 302 : null,
    });
    expect(deletedAndRelocated).toBe(1254);

    // Two surviving anchors disagree with no cluster (row-1 promoted to top, row-2 stayed put):
    // picks smallest |delta| (0px -> null) instead of snapping to top
    const twoAnchorDisagree = computeRestoredScrollTop({
      anchors: anchors.slice(0, 2),
      currentScrollTop: 1200,
      containerTop: 100,
      resolveRowTop: id => (id === "row-1" ? -1108 : id === "row-2" ? 144 : null),
    });
    expect(twoAnchorDisagree).toBeNull();

    // No shift (< 0.5px): returns null (no DOM write)
    expect(
      computeRestoredScrollTop({
        anchors,
        currentScrollTop: 1200,
        containerTop: 100,
        resolveRowTop: id =>
          id === "row-1" ? 92.2 : id === "row-2" ? 144.2 : id === "row-3" ? 196.2 : id === "row-4" ? 248.2 : null,
      }),
    ).toBeNull();
  });

  test("computeScopeLoadDelayMs debounces 120ms only when non-empty query itself changed", () => {
    expect(computeScopeLoadDelayMs({ isScopeChange: true, queryChanged: true, query: "react" })).toBe(120);
    // Filter / space / device switch while search query is active must be immediate (0ms)
    expect(computeScopeLoadDelayMs({ isScopeChange: true, queryChanged: false, query: "react" })).toBe(0);
    // Clearing query to empty must be immediate (0ms)
    expect(computeScopeLoadDelayMs({ isScopeChange: true, queryChanged: true, query: "" })).toBe(0);
    // Initial mount / manual retry must be immediate (0ms)
    expect(computeScopeLoadDelayMs({ isScopeChange: false, queryChanged: false, query: "react" })).toBe(0);
  });

  test("sliceFallbackSearchPage clamps limit to 499 to avoid 500-cap truncation and never leaks probe row under space overrides", () => {
    // Requesting limit=500 with a 500-row probe from backend still detects has_more via 499 clamp
    const probe500 = makeRangeClips("fb", 0, 500);
    const chunk = sliceFallbackSearchPage({
      probePage: probe500,
      limit: 500,
      offset: 0,
    });
    expect(chunk.items).toHaveLength(499);
    expect(chunk.has_more).toBe(true);
    expect(chunk.next_cursor).toBe("offset:499");

    // Space override drops clip fb-1 inside the 3-item page window; probe item fb-3 must NOT leak into page 1
    const probe4 = [
      makeClip("fb-0", { space_id: "work" }),
      makeClip("fb-1", { space_id: "work" }),
      makeClip("fb-2", { space_id: "work" }),
      makeClip("fb-3", { space_id: "work" }),
    ];
    const filtered = sliceFallbackSearchPage({
      probePage: probe4,
      limit: 3,
      offset: 0,
      spaceId: "work",
      resolveOverride: id => (id === "fb-1" ? { space_id: "personal" } : null),
    });
    expect(filtered.items.map(i => i.id)).toEqual(["fb-0", "fb-2"]);
    expect(filtered.has_more).toBe(true);
    expect(filtered.next_cursor).toBe("offset:3");
  });

  test("truthful grouping, totals, and selection labels distinguish loaded subset vs complete history", () => {
    const pinned = makeClip("p1", { is_pinned: true, updated_ms: BASE_NOW - 10 * 86_400_000 });
    const today = makeClip("t1", { created_ms: BASE_NOW - 60_000 });
    const earlier = makeClip("e1", { created_ms: BASE_NOW - 5 * 86_400_000, updated_ms: BASE_NOW });

    // While hasMore is true, only the last group is marked mayHaveMore ("1+")
    const pagedGroups = buildAnnotatedHistoryGroups([pinned, today, earlier], BASE_NOW, true, historySectionFor);
    expect(pagedGroups.map(g => `${g.label}:${g.countLabel}:${g.mayHaveMore}`)).toEqual([
      "Pinned:1:false",
      "Today:1:false",
      "Earlier:1+:true",
    ]);

    // Once !hasMore, every group has exact counts
    const completeGroups = buildAnnotatedHistoryGroups([pinned, today, earlier], BASE_NOW, false, historySectionFor);
    expect(completeGroups.map(g => `${g.label}:${g.countLabel}:${g.mayHaveMore}`)).toEqual([
      "Pinned:1:false",
      "Today:1:false",
      "Earlier:1:false",
    ]);

    // Totals account for pending removals while keeping counts truthful
    expect(
      computeVisibleTotalCount({
        backendTotalCount: 240,
        loadedRawCount: 60,
        visibleCount: 58,
        hasMore: true,
        clientFiltered: true,
      }),
    ).toBe(238);
    expect(
      computeVisibleTotalCount({
        backendTotalCount: 240,
        loadedRawCount: 120,
        visibleCount: 118,
        hasMore: false,
        clientFiltered: true,
      }),
    ).toBe(118);

    // Selection checks visible-ID intersection cleanly even if stale IDs exist
    const visible = [{ id: "a" }, { id: "b" }];
    expect(areAllVisibleSelected(["stale", "a"], visible)).toBe(false);
    expect(areAllVisibleSelected(["stale", "a", "b"], visible)).toBe(true);
    expect(toggleSelectAllVisible(["stale", "a"], visible)).toEqual(["a", "b"]);
    expect(toggleSelectAllVisible(["a", "b"], visible)).toEqual([]);

    // Truthful header & dock labels when hasMore vs !hasMore
    expect(formatSelectToggleLabel({ visibleCount: 60, allVisibleSelected: false, hasMore: true, variant: "header" })).toBe(
      "Select 60 loaded",
    );
    expect(formatSelectToggleLabel({ visibleCount: 60, allVisibleSelected: true, hasMore: true, variant: "header" })).toBe(
      "Clear 60",
    );
    expect(formatSelectToggleLabel({ visibleCount: 45, allVisibleSelected: false, hasMore: false, variant: "header" })).toBe(
      "Select 45",
    );
    expect(formatSelectToggleLabel({ visibleCount: 60, allVisibleSelected: false, hasMore: true, variant: "dock" })).toBe(
      "Select loaded",
    );
    expect(formatSelectToggleLabel({ visibleCount: 45, allVisibleSelected: false, hasMore: false, variant: "dock" })).toBe(
      "Select all",
    );
    expect(formatSelectToggleLabel({ visibleCount: 60, allVisibleSelected: true, hasMore: true, variant: "dock" })).toBe(
      "None",
    );
  });

  test("promoteClipInList uses id DESC tie-breaker matching backend canonical order", () => {
    const a = makeClip("clip-a", { updated_ms: BASE_NOW });
    const z = makeClip("clip-z", { updated_ms: BASE_NOW });
    expect(promoteClipInList([a], z).map(r => r.id)).toEqual(["clip-z", "clip-a"]);
  });

  test("remote metadata keeps an earlier clip in place until the clip is copied again", () => {
    const today = makeClip("recent", { copied_ms: BASE_NOW, copied_logical: 1 });
    const old = makeClip("old", { created_ms: BASE_NOW - 5 * 86_400_000 });
    const edited = { ...old, updated_ms: BASE_NOW, updated_logical: 2, tags: ["remote edit"] };
    const afterEdit = promoteClipInList([today, old], edited);
    expect(afterEdit.map(item => item.id)).toEqual([today.id, old.id]);
    expect(historySectionFor(afterEdit[1], BASE_NOW)).toBe("Earlier");

    const recopied = { ...edited, copied_ms: BASE_NOW, copied_logical: 3, updated_logical: 3 };
    const afterRecopy = promoteClipInList(afterEdit, recopied);
    expect(afterRecopy.map(item => item.id)).toEqual([old.id, today.id]);
    expect(historySectionFor(afterRecopy[0], BASE_NOW)).toBe("Today");
  });
});

describe("HistoryPagingController Async State Machine (PRO-65)", () => {
  test("incremental cursor paging, in-flight deduplication, and end-of-history transition", async () => {
    const calls: SearchItemsPageParams[] = [];
    const page2Deferred = deferred<HistoryPageDto>();

    const controller = new HistoryPagingController(makeScope(), {
      pageSize: 60,
      fetchPage: async params => {
        calls.push(params);
        if (!params.cursor) {
          return {
            items: makeRangeClips("clip", 0, 60),
            next_cursor: "cur-60",
            has_more: true,
            total_count: 95,
          };
        }
        return page2Deferred.promise;
      },
    });

    await controller.loadInitial(makeScope());
    expect(controller.getState().records).toHaveLength(60);
    expect(controller.getState().hasMore).toBe(true);
    expect(controller.getState().totalCount).toBe(95);
    expect(canTriggerAutoLoadMore(controller.getState())).toBe(true);

    // Rapid simultaneous auto triggers (e.g. IO + scroll + ResizeObserver) deduplicate to 1 IPC call
    const p1 = controller.loadMore({ auto: true });
    const p2 = controller.loadMore({ auto: true });
    const p3 = controller.loadMore({ auto: false });
    expect(calls).toHaveLength(2);
    expect(controller.getState().status).toBe("loading-more");
    expect(canTriggerAutoLoadMore(controller.getState())).toBe(false);

    page2Deferred.resolve({
      items: makeRangeClips("clip", 60, 35),
      next_cursor: null,
      has_more: false,
      total_count: 95,
    });

    expect(await p1).toBe(true);
    expect(await p2).toBe(false);
    expect(await p3).toBe(false);
    expect(controller.getState().records).toHaveLength(95);
    expect(controller.getState().hasMore).toBe(false);
    expect(controller.getState().nextCursor).toBeNull();
    expect(controller.getState().status).toBe("ready");
  });

  test("out-of-order stale responses are discarded on filter/search/space change", async () => {
    const slowOldSearch = deferred<HistoryPageDto>();
    const fastNewSearch = deferred<HistoryPageDto>();

    const controller = new HistoryPagingController(makeScope(), {
      fetchPage: async params => {
        if (params.query === "alpha") return slowOldSearch.promise;
        if (params.query === "beta") return fastNewSearch.promise;
        return { items: [], next_cursor: null, has_more: false, total_count: 0 };
      },
    });

    const alphaScope = makeScope({ query: "alpha" });
    const betaScope = makeScope({ query: "beta" });

    const pAlpha = controller.loadInitial(alphaScope);
    const pBeta = controller.loadInitial(betaScope);

    // Newer scope resolves FIRST
    fastNewSearch.resolve({
      items: [makeClip("beta-1")],
      next_cursor: null,
      has_more: false,
      total_count: 1,
    });
    expect(await pBeta).toBe(true);
    expect(controller.getState().records.map(r => r.id)).toEqual(["beta-1"]);

    // Older scope resolves LATE and must be discarded
    slowOldSearch.resolve({
      items: [makeClip("alpha-1")],
      next_cursor: "cur-alpha",
      has_more: true,
      total_count: 80,
    });
    expect(await pAlpha).toBe(false);
    expect(controller.getState().records.map(r => r.id)).toEqual(["beta-1"]);
    expect(controller.getState().hasMore).toBe(false);
  });

  test("page 2 error preserves loaded clips, pauses auto-paging, and recovers cleanly on manual retry", async () => {
    let page2Attempts = 0;
    const controller = new HistoryPagingController(makeScope(), {
      pageSize: 60,
      fetchPage: async params => {
        if (!params.cursor) {
          return {
            items: makeRangeClips("clip", 0, 60),
            next_cursor: "cur-60",
            has_more: true,
            total_count: 120,
          };
        }
        page2Attempts += 1;
        if (page2Attempts === 1) {
          throw new Error("SQLite busy");
        }
        return {
          items: makeRangeClips("clip", 60, 60),
          next_cursor: null,
          has_more: false,
          total_count: 120,
        };
      },
    });

    await controller.loadInitial(makeScope());
    expect(await controller.loadMore({ auto: true })).toBe(false);

    // Loaded page 1 stays intact, error is set, auto-paging is paused
    expect(controller.getState().records).toHaveLength(60);
    expect(controller.getState().loadMoreError).toContain("SQLite busy");
    expect(canTriggerAutoLoadMore(controller.getState())).toBe(false);
    expect(await controller.loadMore({ auto: true })).toBe(false);
    expect(page2Attempts).toBe(1);

    // Manual retry clears error and loads page 2
    expect(await controller.loadMore({ auto: false })).toBe(true);
    expect(controller.getState().records).toHaveLength(120);
    expect(controller.getState().loadMoreError).toBeNull();
    expect(controller.getState().hasMore).toBe(false);
  });

  test("short-list auto-fill caps consecutive zero-visible pages and resumes on manual click", async () => {
    let pageNum = 0;
    const controller = new HistoryPagingController(makeScope(), {
      pageSize: 10,
      maxConsecutiveEmptyAutoFills: MAX_CONSECUTIVE_EMPTY_FILL_PAGES,
      fetchPage: async params => {
        pageNum += 1;
        return {
          items: makeRangeClips(`p${pageNum}`, 0, 10),
          next_cursor: `cur-${pageNum}`,
          has_more: true,
          total_count: 200,
        };
      },
    });

    await controller.loadInitial(makeScope());

    // Simulate all loaded items hidden locally (e.g. pending removals): 0 visible added each page
    for (let i = 0; i < MAX_CONSECUTIVE_EMPTY_FILL_PAGES; i += 1) {
      expect(await controller.loadMore({ auto: true, countVisible: () => 0 })).toBe(true);
    }

    expect(controller.getState().autoFillPaused).toBe(true);
    expect(canTriggerAutoLoadMore(controller.getState())).toBe(false);
    expect(await controller.loadMore({ auto: true, countVisible: () => 0 })).toBe(false);

    // Manual button click bypasses pause and resets counter
    expect(await controller.loadMore({ auto: false, countVisible: () => 1 })).toBe(true);
    expect(controller.getState().autoFillPaused).toBe(false);
    expect(controller.getState().consecutiveEmptyAutoFills).toBe(0);
  });

  test("live refresh preserves paged depth (> 60), invokes scroll anchor hook, cancels stale loadMore, and survives refresh errors", async () => {
    const stalePage3 = deferred<HistoryPageDto>();
    let refreshedOnce = false;
    let beforeCommitCalls = 0;

    const controller = new HistoryPagingController(makeScope(), {
      pageSize: 60,
      fetchPage: async params => {
        if (params.cursor === "cur-120-fresh") {
          expect(params.limit).toBe(1);
          return { items: makeRangeClips("clip", 119, 1), next_cursor: "cur-121", has_more: true, total_count: 181 };
        }
        if (params.cursor === "cur-120") {
          return stalePage3.promise;
        }
        if (params.cursor === "cur-60") {
          return {
            items: makeRangeClips("clip", 60, 60),
            next_cursor: "cur-120",
            has_more: true,
            total_count: 180,
          };
        }
        if (!refreshedOnce) {
          return {
            items: makeRangeClips("clip", 0, 60),
            next_cursor: "cur-60",
            has_more: true,
            total_count: 180,
          };
        }
        if (refreshedOnce && params.limit === 120) {
          // Live arrival prepended at index 0; refreshed window preserves 120-item depth
          return {
            items: [makeClip("live-new", { updated_ms: BASE_NOW + 5000 }), ...makeRangeClips("clip", 0, 119)],
            next_cursor: "cur-120-fresh",
            has_more: true,
            total_count: 181,
          };
        }
        throw new Error("transient refresh error");
      },
    });

    await controller.loadInitial(makeScope());
    await controller.loadMore({ auto: true });
    expect(controller.getState().records).toHaveLength(120);

    // Start page 3, then trigger a live clipboard event mid-flight
    const pStale3 = controller.loadMore({ auto: true });
    refreshedOnce = true;
    const refreshOk = await controller.refreshLoadedWindow({
      onBeforeCommit: () => {
        beforeCommitCalls += 1;
      },
    });

    expect(refreshOk).toBe(true);
    expect(beforeCommitCalls).toBe(1);
    expect(controller.getState().records).toHaveLength(121);
    expect(controller.getState().records[0].id).toBe("live-new");
    expect(controller.getState().nextCursor).toBe("cur-121");
    expect(controller.getState().records.at(-1)?.id).toBe(makeRangeClips("clip", 119, 1)[0].id);
    expect(await controller.loadMore({ auto: true })).toBe(false);
    expect(controller.getState().totalCount).toBe(181);

    // Late resolution of pre-refresh page 3 is ignored cleanly
    stalePage3.resolve({
      items: makeRangeClips("clip", 120, 60),
      next_cursor: null,
      has_more: false,
      total_count: 180,
    });
    expect(await pStale3).toBe(false);
    expect(controller.getState().records).toHaveLength(121);

    // Transient background refresh error must NOT wipe loaded items
    let failingCalls = 0;
    const failingController = new HistoryPagingController(makeScope(), {
      pageSize: 60,
      fetchPage: async () => {
        failingCalls += 1;
        if (failingCalls === 1) {
          return {
            items: makeRangeClips("keep", 0, 60),
            next_cursor: "cur-60",
            has_more: true,
            total_count: 100,
          };
        }
        throw new Error("disk busy");
      },
    });
    await failingController.loadInitial(makeScope());
    expect(await failingController.refreshLoadedWindow()).toBe(false);
    expect(failingController.getState().records).toHaveLength(60);
    expect(failingController.getState().refreshing).toBe(false);
    expect(failingController.getState().hasMore).toBe(true);
    expect(failingController.getState().nextCursor).toBe("cur-60");
  });

  test("initial load error exposes initialError and recovers on retry; regex lens requests includeTotal only on page 0", async () => {
    const includeTotalFlags: Array<boolean | undefined> = [];
    let attempt = 0;
    const regexScope = makeScope({ smartLens: "notes" });

    const controller = new HistoryPagingController(regexScope, {
      pageSize: 60,
      fetchPage: async params => {
        attempt += 1;
        includeTotalFlags.push(params.includeTotal);
        if (attempt === 1) {
          throw new Error("vault locked");
        }
        if (!params.cursor) {
          return {
            items: makeRangeClips("note", 0, 60),
            next_cursor: "cur-note-60",
            has_more: true,
            total_count: 90,
          };
        }
        return {
          items: makeRangeClips("note", 60, 30),
          next_cursor: null,
          has_more: false,
          total_count: null,
        };
      },
    });

    expect(await controller.loadInitial(regexScope)).toBe(false);
    expect(controller.getState().initialError).toContain("vault locked");
    expect(controller.getState().records).toHaveLength(0);

    // Retry initial load succeeds
    expect(await controller.loadInitial(regexScope)).toBe(true);
    expect(controller.getState().initialError).toBeNull();
    expect(controller.getState().records).toHaveLength(60);
    expect(controller.getState().totalCount).toBe(90);

    // Page 2 for regex smart lens passes includeTotal: false and preserves page 0 totalCount
    expect(await controller.loadMore({ auto: true })).toBe(true);
    expect(controller.getState().records).toHaveLength(90);
    expect(controller.getState().totalCount).toBe(90);
    expect(controller.getState().hasMore).toBe(false);
    expect(includeTotalFlags).toEqual([true, true, false]);
  });

  test("switching Space or Device filter cancels in-flight loadMore from previous scope and passes new filter params", async () => {
    const stalePersonalPage2 = deferred<HistoryPageDto>();
    const observedParams: SearchItemsPageParams[] = [];

    const personalScope = makeScope({ spacesEnabled: true, activeSpace: "personal" });
    const workScope = makeScope({ spacesEnabled: true, activeSpace: "work", originDeviceId: "dev-work" });

    const controller = new HistoryPagingController(personalScope, {
      pageSize: 60,
      fetchPage: async params => {
        observedParams.push(params);
        if (params.spaceId === "personal" && params.cursor === "cur-p60") {
          return stalePersonalPage2.promise;
        }
        if (params.spaceId === "personal") {
          return {
            items: makeRangeClips("pers", 0, 60).map(it => ({ ...it, space_id: "personal" })),
            next_cursor: "cur-p60",
            has_more: true,
            total_count: 150,
          };
        }
        return {
          items: makeRangeClips("work", 0, 12).map(it => ({
            ...it,
            space_id: "work",
            origin_device_id: "dev-work",
          })),
          next_cursor: null,
          has_more: false,
          total_count: 12,
        };
      },
    });

    await controller.loadInitial(personalScope);
    const inFlightPersonalMore = controller.loadMore({ auto: true });

    // Switch to Work + Device filter while Personal page 2 is still in flight
    expect(await controller.loadInitial(workScope)).toBe(true);
    expect(controller.getState().records).toHaveLength(12);
    expect(controller.getState().records[0].id).toBe("work-0");
    expect(controller.getState().hasMore).toBe(false);

    // Late Personal page 2 resolves and must be ignored (zero Personal leakage into Work!)
    stalePersonalPage2.resolve({
      items: makeRangeClips("pers", 60, 60).map(it => ({ ...it, space_id: "personal" })),
      next_cursor: "cur-p120",
      has_more: true,
      total_count: 150,
    });
    expect(await inFlightPersonalMore).toBe(false);
    expect(controller.getState().records).toHaveLength(12);
    expect(controller.getState().records.every(r => r.space_id === "work")).toBe(true);

    // Verify work request sent spaceId: "work" and originDeviceId: "dev-work"
    expect(observedParams[observedParams.length - 1]).toMatchObject({
      spaceId: "work",
      originDeviceId: "dev-work",
      cursor: null,
    });
  });

  test("patchRecord and promoteRecord preserve paging cursor/totals while updating records", async () => {
    let promoteAnchored = 0;
    const controller = new HistoryPagingController(makeScope(), {
      pageSize: 60,
      fetchPage: async () => ({
        items: makeRangeClips("rec", 0, 60),
        next_cursor: "cur-60",
        has_more: true,
        total_count: 140,
      }),
    });

    await controller.loadInitial(makeScope());
    const target = controller.getState().records[5];
    controller.patchRecord({ ...target, preview_text: "Updated inline" });
    expect(controller.getState().records[5].preview_text).toBe("Updated inline");
    expect(controller.getState().nextCursor).toBe("cur-60");
    expect(controller.getState().totalCount).toBe(140);

    controller.promoteRecord(
      { ...target, preview_text: "Updated inline", copied_ms: BASE_NOW + 99_000, updated_ms: BASE_NOW + 99_000 },
      promoteClipInList,
      { onBeforeCommit: () => { promoteAnchored += 1; } },
    );
    expect(promoteAnchored).toBe(1);
    expect(controller.getState().records[0].id).toBe(target.id);
    expect(controller.getState().records).toHaveLength(60);
    expect(controller.getState().nextCursor).toBe("cur-60");
    expect(controller.getState().hasMore).toBe(true);
  });

  test("removeRecords synchronously prunes committed pending-delete clips and decrements totalCount", async () => {
    let beforeCommitCalls = 0;
    const controller = new HistoryPagingController(makeScope(), {
      pageSize: 60,
      fetchPage: async () => ({
        items: makeRangeClips("del", 0, 60),
        next_cursor: "cur-60",
        has_more: true,
        total_count: 140,
      }),
    });

    await controller.loadInitial(makeScope());
    // Removing 2 loaded clips + 1 non-existent clip decrements totalCount by 2 only
    const removed = controller.removeRecords(["del-1", "del-5", "not-loaded"], {
      onBeforeCommit: () => { beforeCommitCalls += 1; },
    });
    expect(removed).toBe(2);
    expect(beforeCommitCalls).toBe(1);
    expect(controller.getState().records).toHaveLength(58);
    expect(controller.getState().records.some(r => r.id === "del-1" || r.id === "del-5")).toBe(false);
    expect(controller.getState().totalCount).toBe(138);
    expect(controller.getState().nextCursor).toBe("cur-60");
    expect(controller.getState().hasMore).toBe(true);

    // Removing unknown IDs is a strict no-op
    expect(controller.removeRecords(["ghost-id"])).toBe(0);
    expect(controller.getState().totalCount).toBe(138);
  });

  test("fetchRefreshedHistoryWindow chains 500-item chunks when loaded depth exceeds backend limit", async () => {
    const requestedLimits: number[] = [];
    const result = await fetchRefreshedHistoryWindow(
      async params => {
        requestedLimits.push(params.limit ?? 0);
        if (!params.cursor) {
          return {
            items: makeRangeClips("big", 0, 500),
            next_cursor: "cur-500",
            has_more: true,
            total_count: 750,
          };
        }
        return {
          items: makeRangeClips("big", 500, 120),
          next_cursor: "cur-620",
          has_more: true,
          total_count: null,
        };
      },
      buildHistoryQueryParams(makeScope()),
      620,
      () => false,
    );

    expect(requestedLimits).toEqual([500, 120]);
    expect(result?.items).toHaveLength(620);
    expect(result?.next_cursor).toBe("cur-620");
    expect(result?.has_more).toBe(true);
    expect(result?.total_count).toBe(750);
  });
});

describe("HistoryStreamFooter SSR & View Model (PRO-65)", () => {
  test("renders loading, error + Retry, manual fallback, subtle more-available, end-of-history, and hidden states cleanly", () => {
    const loadingView = getHistoryFooterView({
      visibleCount: 60,
      totalCount: 240,
      hasMore: true,
      loadingInitial: false,
      loadingMore: true,
      loadMoreError: null,
      autoFillPaused: false,
    });
    const loadingHtml = renderToStaticMarkup(
      React.createElement(HistoryStreamFooter, {
        view: loadingView,
        onRetryLoadMore: () => {},
        onLoadMoreManual: () => {},
      }),
    );
    expect(loadingHtml).toContain('data-paging-state="loading"');
    expect(loadingHtml).toContain("Loading older clips");
    expect(loadingHtml).toContain("Showing 60 of 240");

    const errorView = getHistoryFooterView({
      visibleCount: 60,
      totalCount: 240,
      hasMore: true,
      loadingInitial: false,
      loadingMore: false,
      loadMoreError: "SQLite busy",
      autoFillPaused: false,
    });
    const errorHtml = renderToStaticMarkup(
      React.createElement(HistoryStreamFooter, {
        view: errorView,
        onRetryLoadMore: () => {},
        onLoadMoreManual: () => {},
      }),
    );
    expect(errorHtml).toContain('data-paging-state="error"');
    expect(errorHtml).toContain("Retry");

    const fallbackView = getHistoryFooterView({
      visibleCount: 12,
      totalCount: 240,
      hasMore: true,
      loadingInitial: false,
      loadingMore: false,
      loadMoreError: null,
      autoFillPaused: true,
    });
    const fallbackHtml = renderToStaticMarkup(
      React.createElement(HistoryStreamFooter, {
        view: fallbackView,
        onRetryLoadMore: () => {},
        onLoadMoreManual: () => {},
      }),
    );
    expect(fallbackHtml).toContain('data-paging-state="manual-fallback"');
    expect(fallbackHtml).toContain("Load older clips");

    const moreView = getHistoryFooterView({
      visibleCount: 60,
      totalCount: 180,
      hasMore: true,
      loadingInitial: false,
      loadingMore: false,
      loadMoreError: null,
      autoFillPaused: false,
    });
    const moreHtml = renderToStaticMarkup(
      React.createElement(HistoryStreamFooter, {
        view: moreView,
        onRetryLoadMore: () => {},
        onLoadMoreManual: () => {},
      }),
    );
    expect(moreHtml).toContain('data-paging-state="more-available"');
    expect(moreHtml).toContain("Showing 60 of 180");

    const endView = getHistoryFooterView({
      visibleCount: 180,
      totalCount: 180,
      hasMore: false,
      loadingInitial: false,
      loadingMore: false,
      loadMoreError: null,
      autoFillPaused: false,
    });
    const endHtml = renderToStaticMarkup(
      React.createElement(HistoryStreamFooter, {
        view: endView,
        onRetryLoadMore: () => {},
        onLoadMoreManual: () => {},
      }),
    );
    expect(endHtml).toContain('data-paging-state="end"');
    expect(endHtml).toContain("All 180 clips loaded");

    const hiddenView = getHistoryFooterView({
      visibleCount: 0,
      totalCount: 0,
      hasMore: false,
      loadingInitial: true,
      loadingMore: false,
      loadMoreError: null,
      autoFillPaused: false,
    });
    expect(
      renderToStaticMarkup(
        React.createElement(HistoryStreamFooter, {
          view: hiddenView,
          onRetryLoadMore: () => {},
          onLoadMoreManual: () => {},
        }),
      ),
    ).toBe("");
  });
});

test("a first-page bridge does not skip the next native clip in a legacy Space", () => {
  const page = sliceFallbackSearchPage({
    probePage: [
      makeClip("bridge", { is_bridged: true, space_id: "personal" }),
      makeClip("first", { space_id: "work" }),
      makeClip("second", { space_id: "work" }),
    ],
    limit: 2, offset: 0, spaceId: "work",
  });
  expect(page.next_cursor).toBe("offset:1");
});
