import { useEffect, useRef, type RefObject } from "react";

const FOCUSABLE = 'button:not([disabled]), a[href], input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), summary, [tabindex]:not([tabindex="-1"])';

interface OpenDialog {
  element: () => HTMLElement | null;
  escape: () => void;
}

/** Dialogs opened on top of each other. Only the last one answers Escape and Tab. */
const openDialogs: OpenDialog[] = [];

function focusable(root: HTMLElement): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(element => !element.closest("[hidden], [inert]"));
}

function onKeyDown(event: KeyboardEvent) {
  const dialog = openDialogs[openDialogs.length - 1];
  const root = dialog?.element();
  if (!root || event.isComposing || event.keyCode === 229) return;
  if (event.key === "Escape") {
    // A menu, recorder or field inside the dialog may use Escape first.
    if (event.target instanceof HTMLElement && event.target.closest("[data-owns-escape]")) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    dialog.escape();
    return;
  }
  if (event.key !== "Tab") return;
  const targets = focusable(root);
  const first = targets[0];
  const last = targets[targets.length - 1];
  const current = document.activeElement;
  const outside = !(current instanceof HTMLElement) || !root.contains(current);
  if (!first) {
    event.preventDefault();
    root.focus();
  } else if (event.shiftKey ? current === first || current === root || outside : current === last || outside) {
    event.preventDefault();
    (event.shiftKey ? last : first).focus();
  }
}

/**
 * Gives a modal its keyboard contract: focus moves in on open, stays in while open, and returns
 * to where it was on close. Escape closes only the topmost dialog.
 *
 * Mark the element to focus first with `data-autofocus`; otherwise the dialog itself is focused.
 */
export function useDialog(
  ref: RefObject<HTMLElement | null>,
  {
    open = true,
    onClose,
    returnFocusTo,
  }: { open?: boolean; onClose: () => void; returnFocusTo?: RefObject<HTMLElement | null> },
) {
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    if (!open) return;
    const before = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const entry: OpenDialog = { element: () => ref.current, escape: () => close.current() };
    openDialogs.push(entry);
    if (openDialogs.length === 1) window.addEventListener("keydown", onKeyDown, true);
    const root = ref.current;
    if (root && !root.contains(document.activeElement)) {
      const first = root.querySelector<HTMLElement>("[data-autofocus]");
      if (!first && !root.hasAttribute("tabindex")) root.tabIndex = -1;
      (first ?? root).focus({ preventScroll: true });
    }
    return () => {
      const index = openDialogs.indexOf(entry);
      if (index >= 0) openDialogs.splice(index, 1);
      if (!openDialogs.length) window.removeEventListener("keydown", onKeyDown, true);
      const current = document.activeElement;
      const fallback = returnFocusTo?.current?.isConnected ? returnFocusTo.current : null;
      const target = before && before !== document.body && before.isConnected ? before : fallback;
      // Leave focus alone if something else has already claimed it.
      if (target && (!current || current === document.body || root?.contains(current) || !current.isConnected)) {
        target.focus({ preventScroll: true });
      }
    };
  }, [open, ref, returnFocusTo]);
}
