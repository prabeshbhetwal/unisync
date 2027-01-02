import { useCallback, useMemo, useRef, useSyncExternalStore } from "react";
import type { SpaceId, TeamInboxBundleDto, TeamInboxItemDto } from "./types";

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

export function teamSpaceName(space: SpaceId) {
  return space === "work" ? "Work" : "Personal";
}

export function teamSavedLabel(item: TeamInboxItemDto, spacesEnabled: boolean) {
  if (!spacesEnabled) return "Saved to My Clips";
  return item.promoted_space_id ? `Saved to ${teamSpaceName(item.promoted_space_id)}` : "Saved";
}

/** What the copy action does for this item, in the words shown on its button. */
export function teamCopyLabel(item: TeamInboxItemDto, saveDestination?: string): string {
  if (item.primary_type === "File") return "Copy file name";
  if (teamTextIsCut(item) && !item.promoted_paste_id) {
    return saveDestination ? `Save to ${saveDestination} and copy all` : "Save and copy all";
  }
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

// Kept outside the inbox, because the Undo notice stays on screen when the person opens another tab.
const pendingDismissals = new Map<string, number>();
let hiddenItems: ReadonlySet<string> = new Set();
const hiddenListeners = new Set<() => void>();

function setItemHidden(id: string, hide: boolean) {
  if (hiddenItems.has(id) === hide) return;
  const next = new Set(hiddenItems);
  if (hide) next.add(id);
  else next.delete(id);
  hiddenItems = next;
  for (const listener of hiddenListeners) listener();
}

function subscribeHidden(listener: () => void) {
  hiddenListeners.add(listener);
  return () => { hiddenListeners.delete(listener); };
}

/** Hides an item at once and dismisses it for good only after the time for Undo has passed. */
export function useUndoableDismiss(
  dismiss: (id: string) => Promise<void>,
  onSettled: (error: unknown | null) => void,
) {
  const hidden = useSyncExternalStore(subscribeHidden, () => hiddenItems);
  const latest = useRef({ dismiss, onSettled });
  latest.current = { dismiss, onSettled };

  const start = useCallback((id: string) => {
    if (pendingDismissals.has(id)) return;
    setItemHidden(id, true);
    pendingDismissals.set(id, window.setTimeout(() => {
      pendingDismissals.delete(id);
      void latest.current.dismiss(id).then(
        () => latest.current.onSettled(null),
        error => {
          setItemHidden(id, false);
          latest.current.onSettled(error);
        },
      );
    }, DISMISS_UNDO_MS));
  }, []);

  const undo = useCallback((id: string) => {
    const timer = pendingDismissals.get(id);
    if (timer === undefined) return;
    window.clearTimeout(timer);
    pendingDismissals.delete(id);
    setItemHidden(id, false);
  }, []);

  return { hidden, start, undo };
}

/** Bundles without the items being dismissed. */
export function useVisibleBundles(bundles: TeamInboxBundleDto[], hidden: ReadonlySet<string>) {
  return useMemo(() => hidden.size === 0 ? bundles : bundles
    .map(bundle => ({ ...bundle, items: bundle.items.filter(item => !hidden.has(item.team_item_id)) }))
    .filter(bundle => bundle.items.length > 0), [bundles, hidden]);
}
