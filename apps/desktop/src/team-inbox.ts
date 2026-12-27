import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { TeamInboxBundleDto, TeamInboxItemDto } from "./types";

/** Longest text the team summary carries. Anything longer arrives cut short. */
const TEAM_PREVIEW_LIMIT = 160;

/**
 * True when the inbox holds only the beginning of a clip's text. The whole text
 * stays with the received clip and is available once it is saved to My Clips.
 */
export function teamTextIsCut(item: TeamInboxItemDto): boolean {
  if (item.primary_type === "Image" || item.primary_type === "File" || item.primary_type === "Color") return false;
  if ([...item.preview_text].length < TEAM_PREVIEW_LIMIT) return false;
  return item.total_size_bytes !== new TextEncoder().encode(item.preview_text).length;
}

/** What the copy action does for this item, in the words shown on its button. */
export function teamCopyLabel(item: TeamInboxItemDto): string {
  if (item.primary_type === "File") return "Copy file name";
  if (teamTextIsCut(item) && !item.promoted_paste_id) return "Save and copy all";
  return item.primary_type === "Url" ? "Copy link" : "Copy";
}

/** How long a team item stays in the inbox. */
export function teamExpiryLabel(expiresAtMs: number | null | undefined, now = Date.now()): string {
  if (expiresAtMs == null) return "Stays here until you dismiss it";
  const minutes = Math.ceil((expiresAtMs - now) / 60_000);
  if (minutes <= 0) return "Expired";
  if (minutes < 60) return `Expires in ${minutes} min`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return `Expires in ${hours} h`;
  return `Expires in ${Math.floor(hours / 24)} days`;
}

/** Outlasts the message that carries Undo, so Undo always still works while it shows. */
export const DISMISS_UNDO_MS = 7_000;

/**
 * Hides a dismissed item at once and dismisses it for good a few seconds later,
 * or straight away when the view closes. Undo puts it back.
 */
export function useUndoableDismiss(
  dismiss: (id: string) => Promise<void>,
  onSettled: (error: unknown | null) => void,
) {
  const [hidden, setHidden] = useState<ReadonlySet<string>>(() => new Set());
  const timers = useRef(new Map<string, number>());
  const latest = useRef({ dismiss, onSettled });
  latest.current = { dismiss, onSettled };

  const show = useCallback((id: string) => {
    setHidden(current => {
      if (!current.has(id)) return current;
      const next = new Set(current);
      next.delete(id);
      return next;
    });
  }, []);

  const commit = useCallback((id: string) => {
    if (!timers.current.delete(id)) return;
    void latest.current.dismiss(id).then(
      () => latest.current.onSettled(null),
      error => {
        show(id);
        latest.current.onSettled(error);
      },
    );
  }, [show]);

  useEffect(() => () => {
    for (const [id, timer] of [...timers.current]) {
      window.clearTimeout(timer);
      commit(id);
    }
  }, [commit]);

  const start = useCallback((id: string) => {
    if (timers.current.has(id)) return;
    setHidden(current => new Set(current).add(id));
    timers.current.set(id, window.setTimeout(() => commit(id), DISMISS_UNDO_MS));
  }, [commit]);

  const undo = useCallback((id: string) => {
    const timer = timers.current.get(id);
    if (timer === undefined) return;
    window.clearTimeout(timer);
    timers.current.delete(id);
    show(id);
  }, [show]);

  return { hidden, start, undo };
}

/** Bundles without the items being dismissed. */
export function useVisibleBundles(bundles: TeamInboxBundleDto[], hidden: ReadonlySet<string>) {
  return useMemo(() => hidden.size === 0 ? bundles : bundles
    .map(bundle => ({ ...bundle, items: bundle.items.filter(item => !hidden.has(item.team_item_id)) }))
    .filter(bundle => bundle.items.length > 0), [bundles, hidden]);
}
