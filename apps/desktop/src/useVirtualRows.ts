import { useCallback, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";

export interface VirtualEntry {
  key: string;
  kind: "header" | "row";
}

export interface VirtualRowHeights {
  header: number;
  row: number;
}

const OVERSCAN_PX = 480;
/** Used until the scroll area has been measured, and where there is no layout at all. */
const FALLBACK_VIEWPORT_PX = 900;

export function rowOffsets(entries: readonly VirtualEntry[], heights: VirtualRowHeights): number[] {
  const offsets = new Array<number>(entries.length + 1);
  offsets[0] = 0;
  for (let index = 0; index < entries.length; index += 1) {
    offsets[index + 1] = offsets[index] + heights[entries[index].kind];
  }
  return offsets;
}

/** First and last entries that touch the visible area plus its margin. The end is exclusive. */
export function visibleRange(offsets: readonly number[], scrollTop: number, viewport: number, overscan = OVERSCAN_PX): [number, number] {
  const count = offsets.length - 1;
  const search = (target: number) => {
    let low = 0;
    let high = count;
    while (low < high) {
      const middle = (low + high) >> 1;
      if (offsets[middle + 1] <= target) low = middle + 1;
      else high = middle;
    }
    return low;
  };
  const top = Math.min(Math.max(0, scrollTop), offsets[count]);
  const start = search(top - overscan);
  const end = Math.min(count, search(top + viewport + overscan) + 1);
  return [start, end];
}

/**
 * Renders only the rows near the viewport of a list whose rows share one height and whose headers
 * share another. Heights are measured from the page, so density and text size need no constants.
 */
export function useVirtualRows({ scrollRef, entries, estimate, keep, active = true }: {
  scrollRef: RefObject<HTMLElement | null>;
  entries: readonly VirtualEntry[];
  estimate: VirtualRowHeights;
  /** Entries that stay in the page wherever the list is scrolled, such as the focused row. */
  keep: readonly (string | null | undefined)[];
  active?: boolean;
}) {
  const [heights, setHeights] = useState(estimate);
  const [view, setView] = useState({ top: 0, height: FALLBACK_VIEWPORT_PX });
  const listRef = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const scroller = scrollRef.current;
    if (!active || !scroller) return;
    const read = () => {
      const top = scroller.scrollTop;
      const height = scroller.clientHeight || FALLBACK_VIEWPORT_PX;
      // Half the margin still covers the viewport, so smaller moves need no render.
      setView(current => current.height === height && Math.abs(current.top - top) < OVERSCAN_PX / 2 ? current : { top, height });
    };
    read();
    scroller.addEventListener("scroll", read, { passive: true });
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(read);
    observer?.observe(scroller);
    return () => {
      scroller.removeEventListener("scroll", read);
      observer?.disconnect();
    };
  }, [active, scrollRef]);

  useLayoutEffect(() => {
    const list = listRef.current;
    if (!active || !list) return;
    const measured = { ...heights };
    for (const kind of ["header", "row"] as const) {
      const height = list.querySelector<HTMLElement>(`[data-virtual-kind="${kind}"]`)?.offsetHeight;
      if (height) measured[kind] = height;
    }
    if (measured.header !== heights.header || measured.row !== heights.row) setHeights(measured);
  });

  const offsets = useMemo(() => rowOffsets(entries, heights), [entries, heights]);
  const indexByKey = useMemo(() => new Map(entries.map((entry, index) => [entry.key, index])), [entries]);
  const [start, end] = visibleRange(offsets, view.top, view.height);
  const indexes = Array.from({ length: Math.max(0, end - start) }, (_, index) => start + index);
  for (const key of keep) {
    const index = key ? indexByKey.get(key) : undefined;
    if (index !== undefined && !indexes.includes(index)) indexes.push(index);
  }
  indexes.sort((a, b) => a - b);

  /** Distance from the top of the list, whether or not the row is in the page. */
  const offsetOf = useCallback((key: string) => {
    const index = indexByKey.get(key);
    return index === undefined ? null : offsets[index];
  }, [indexByKey, offsets]);

  return { listRef, indexes, offsets, height: offsets[entries.length], offsetOf };
}
