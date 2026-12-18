import {
  Fragment,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import {
  computeContextMenuPosition,
  computeScrollTopForItem,
  findNextEnabledMenuIndex,
  type ClipContextActionId,
  type ClipContextIconName,
  type ClipContextMenuAnchor,
  type ContextMenuEntry,
  type ContextMenuHeader,
  type ContextMenuPosition,
  type ContextMenuSection,
} from "./clip-context-menu";
import {
  BellOffIcon,
  BoltIcon,
  CheckIcon,
  ClipboardIcon,
  CloseCircleIcon,
  CodeIcon,
  CopyIcon,
  DocumentTextIcon,
  DownloadIcon,
  EditIcon,
  ExternalLinkIcon,
  EyeIcon,
  EyeOffIcon,
  FileIcon,
  HardDriveIcon,
  ImageIcon,
  InboxIcon,
  KeyIcon,
  LayersIcon,
  LinkIcon,
  ListCheckIcon,
  MailIcon,
  MaximizeIcon,
  PaletteIcon,
  PinIcon,
  RadarIcon,
  ScannerIcon,
  SendIcon,
  ShieldCheckIcon,
  ShieldKeyholeIcon,
  ShieldWarningIcon,
  SlidersIcon,
  SmartphoneIcon,
  SpaceGlyph,
  SparklesIcon,
  SwapIcon,
  TrashIcon,
  UsersGroupIcon,
} from "./icons";

const useIsomorphicLayoutEffect =
  typeof document !== "undefined" ? useLayoutEffect : useEffect;

const DEFAULT_MENU_WIDTH = 228;
const ESTIMATED_ROW_HEIGHT = 30;
const ESTIMATED_HEADER_HEIGHT = 44;
const ESTIMATED_SEP_HEIGHT = 9;
const ESTIMATED_CHROME_PADDING = 12;

export type ClipContextMenuCloseReason =
  | "select"
  | "escape"
  | "tab"
  | "outside-pointer"
  | "blur"
  | "resize"
  | "scroll"
  | "privacy-veil";

export interface ClipContextMenuProps<TAction extends string = ClipContextActionId> {
  open: boolean;
  anchor: ClipContextMenuAnchor | null;
  sections: readonly ContextMenuSection<TAction>[];
  header?: ContextMenuHeader | null;
  ariaLabel?: string;
  privacyVeil?: boolean;
  restoreFocusEl?: HTMLElement | null;
  skipRestoreFocus?: boolean;
  initialFocus?: "first" | "menu";
  className?: string;
  onSelect: (entry: ContextMenuEntry<TAction>) => void;
  onClose: (reason?: ClipContextMenuCloseReason) => void;
}

function renderContextMenuIcon(icon: ClipContextIconName, active: boolean): ReactNode {
  switch (icon) {
    case "copy":
      return <CopyIcon size={14} active={active} />;
    case "paste":
      return <ClipboardIcon size={14} active={active} />;
    case "plain-text":
      return <DocumentTextIcon size={14} active={active} />;
    case "external-link":
      return <ExternalLinkIcon size={14} active={active} />;
    case "link":
      return <LinkIcon size={14} active={active} />;
    case "image":
      return <ImageIcon size={14} active={active} />;
    case "ocr":
      return <ScannerIcon size={14} active={active} />;
    case "download":
      return <DownloadIcon size={14} active={active} />;
    case "offline":
      return <HardDriveIcon size={14} active={active} />;
    case "file":
      return <FileIcon size={14} active={active} />;
    case "palette":
      return <PaletteIcon size={14} active={active} />;
    case "code":
      return <CodeIcon size={14} active={active} />;
    case "key":
      return <KeyIcon size={14} active={active} />;
    case "edit":
      return <EditIcon size={14} active={active} />;
    case "pin":
      return <PinIcon size={14} active={active} />;
    case "stack":
      return <LayersIcon size={14} active={active} />;
    case "work-space":
      return <SpaceGlyph space="work" variant="icon" size={14} active={active} />;
    case "personal-space":
      return <SpaceGlyph space="personal" variant="icon" size={14} active={active} />;
    case "bridge":
      return <SwapIcon size={14} active={active} />;
    case "eye":
      return <EyeIcon size={14} active={active} />;
    case "eye-off":
      return <EyeOffIcon size={14} active={active} />;
    case "maximize":
      return <MaximizeIcon size={14} active={active} />;
    case "shield":
      return <ShieldCheckIcon size={14} active={active} />;
    case "shield-warning":
      return <ShieldWarningIcon size={14} active={active} />;
    case "shield-keyhole":
      return <ShieldKeyholeIcon size={14} active={active} />;
    case "check":
      return <CheckIcon size={14} active={active} />;
    case "select":
      return <ListCheckIcon size={14} active={active} />;
    case "team":
      return <UsersGroupIcon size={14} active={active} />;
    case "send":
      return <SendIcon size={14} active={active} />;
    case "clear":
      return <CloseCircleIcon size={14} active={active} />;
    case "trash":
      return <TrashIcon size={14} active={active} />;
    case "burn":
      return <BoltIcon size={14} active={active} />;
    case "bell-off":
      return <BellOffIcon size={14} active={active} />;
    case "mail":
      return <MailIcon size={14} active={active} />;
    case "phone":
      return <SmartphoneIcon size={14} active={active} />;
    case "track":
      return <RadarIcon size={14} active={active} />;
    case "inbox":
      return <InboxIcon size={14} active={active} />;
    case "sparkles":
      return <SparklesIcon size={14} active={active} />;
    case "diff":
      return <SlidersIcon size={14} active={active} />;
    default: {
      const _exhaustive: never = icon;
      return _exhaustive;
    }
  }
}

function getViewportSize(): { width: number; height: number } {
  if (typeof window !== "undefined") {
    return {
      width: window.innerWidth || 1040,
      height: window.innerHeight || 720,
    };
  }
  return { width: 1040, height: 720 };
}

function estimateMenuHeight(
  sectionCount: number,
  entryCount: number,
  hasHeader: boolean,
): number {
  return (
    ESTIMATED_CHROME_PADDING +
    (hasHeader ? ESTIMATED_HEADER_HEIGHT : 0) +
    entryCount * ESTIMATED_ROW_HEIGHT +
    Math.max(0, sectionCount - 1) * ESTIMATED_SEP_HEIGHT
  );
}

function isBareModifierKey(key: string): boolean {
  return key === "Shift" || key === "Control" || key === "Alt" || key === "Meta";
}

function getItemOffsetTopWithinContainer(
  container: HTMLElement,
  item: HTMLElement,
): number {
  let top = item.offsetTop;
  let parent = item.offsetParent as HTMLElement | null;
  let steps = 0;
  while (parent && parent !== container && steps < 16) {
    top += parent.offsetTop;
    parent = parent.offsetParent as HTMLElement | null;
    steps += 1;
  }
  if (parent === container) {
    return top;
  }
  const containerRect = container.getBoundingClientRect();
  const itemRect = item.getBoundingClientRect();
  if (containerRect.height > 0 && itemRect.height > 0) {
    return itemRect.top - containerRect.top + container.scrollTop;
  }
  return item.offsetTop;
}

export function ClipContextMenu<TAction extends string = ClipContextActionId>({
  open,
  anchor,
  sections,
  header = null,
  ariaLabel,
  privacyVeil = false,
  restoreFocusEl = null,
  skipRestoreFocus = false,
  initialFocus,
  className,
  onSelect,
  onClose,
}: ClipContextMenuProps<TAction>) {
  const nonEmptySections = useMemo(
    () => sections.filter(section => section.entries.length > 0),
    [sections],
  );

  const flatEntries = useMemo(
    () => nonEmptySections.flatMap(section => section.entries),
    [nonEmptySections],
  );

  const isVisible = Boolean(open && !privacyVeil && anchor && flatEntries.length > 0);

  const anchorKey = !anchor
    ? ""
    : anchor.kind === "point"
      ? `p:${anchor.x}:${anchor.y}`
      : `r:${anchor.left}:${anchor.top}:${anchor.right}:${anchor.bottom}`;
  const hasHeader = Boolean(header);

  const estimatedPosition = useMemo<ContextMenuPosition>(() => {
    if (!anchor) {
      return { left: 8, top: 8, maxHeight: 704, placementX: "right", placementY: "bottom" };
    }
    return computeContextMenuPosition({
      anchor,
      menu: {
        width: DEFAULT_MENU_WIDTH,
        height: estimateMenuHeight(
          nonEmptySections.length,
          flatEntries.length,
          hasHeader,
        ),
      },
      viewport: getViewportSize(),
    });
  }, [anchor, nonEmptySections.length, flatEntries.length, hasHeader]);

  const [measuredPosition, setMeasuredPosition] = useState<ContextMenuPosition | null>(null);
  const [activeIndex, setActiveIndex] = useState<number>(() => {
    if (!isVisible) return -1;
    const focusFirst = initialFocus === "first" || (initialFocus === undefined && anchor?.kind === "rect");
    return focusFirst ? findNextEnabledMenuIndex(flatEntries, -1, "first") : -1;
  });

  const menuRef = useRef<HTMLDivElement | null>(null);
  const itemRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const flatEntriesRef = useRef(flatEntries);
  const anchorRef = useRef(anchor);
  const activeIndexRef = useRef<number>(activeIndex);
  const activeChangeSourceRef = useRef<"keyboard" | "pointer">("keyboard");
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const wasVisibleRef = useRef<boolean>(false);

  flatEntriesRef.current = flatEntries;
  anchorRef.current = anchor;
  activeIndexRef.current = activeIndex;

  const scrollItemIntoView = useCallback((index: number) => {
    if (index < 0) return;
    const menuEl = menuRef.current;
    const itemEl = itemRefs.current[index];
    if (!menuEl || !itemEl) return;

    if (menuEl.clientHeight > 0 && itemEl.offsetHeight > 0) {
      const nextScrollTop = computeScrollTopForItem({
        containerScrollTop: menuEl.scrollTop,
        containerClientHeight: menuEl.clientHeight,
        itemOffsetTop: getItemOffsetTopWithinContainer(menuEl, itemEl),
        itemOffsetHeight: itemEl.offsetHeight,
        padding: 4,
      });
      if (nextScrollTop !== menuEl.scrollTop) {
        menuEl.scrollTop = nextScrollTop;
      }
    }

    itemEl.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, []);

  const restoreFocusTarget = useCallback(() => {
    if (skipRestoreFocus) return;
    const target = restoreFocusEl ?? previousFocusRef.current;
    if (target && target.isConnected && typeof target.focus === "function") {
      try {
        target.focus({ preventScroll: true });
      } catch {
        target.focus();
      }
    }
  }, [restoreFocusEl, skipRestoreFocus]);

  const dismiss = useCallback(
    (reason: ClipContextMenuCloseReason, shouldRestoreFocus: boolean) => {
      if (shouldRestoreFocus) {
        restoreFocusTarget();
      }
      onClose(reason);
    },
    [onClose, restoreFocusTarget],
  );

  const handleActivate = useCallback(
    (entry: ContextMenuEntry<TAction>) => {
      if (entry.disabled) return;
      onSelect(entry);
      onClose("select");
    },
    [onClose, onSelect],
  );

  // Immediately close open menu whenever Privacy Veil engages.
  useEffect(() => {
    if (open && privacyVeil) {
      onClose("privacy-veil");
    }
  }, [open, privacyVeil, onClose]);

  // Reset active highlight, scroll position, and focus ONLY when opening or when anchor changes
  // (immune to 1Hz countdown re-renders that rebuild `sections` / `flatEntries`).
  useIsomorphicLayoutEffect(() => {
    if (!isVisible) {
      wasVisibleRef.current = false;
      setMeasuredPosition(null);
      return;
    }

    if (!wasVisibleRef.current && typeof document !== "undefined") {
      previousFocusRef.current =
        document.activeElement instanceof HTMLElement ? document.activeElement : null;
    }
    wasVisibleRef.current = true;

    if (menuRef.current) {
      menuRef.current.scrollTop = 0;
    }

    const focusFirst =
      initialFocus === "first" ||
      (initialFocus === undefined && anchorKey.startsWith("r:"));
    const nextIdx = focusFirst
      ? findNextEnabledMenuIndex(flatEntriesRef.current, -1, "first")
      : -1;
    activeChangeSourceRef.current = "keyboard";
    setActiveIndex(nextIdx);
    activeIndexRef.current = nextIdx;

    if (nextIdx >= 0 && itemRefs.current[nextIdx]) {
      itemRefs.current[nextIdx]?.focus({ preventScroll: true });
    } else {
      menuRef.current?.focus({ preventScroll: true });
    }
  }, [isVisible, anchorKey, initialFocus]);

  // Separately clamp `activeIndex` only if dynamic menu updates shrink or disable the active entry.
  useIsomorphicLayoutEffect(() => {
    if (!isVisible) return;
    const current = activeIndexRef.current;
    if (current < 0) return;
    if (current < flatEntries.length && !flatEntries[current]?.disabled) return;

    const clamped =
      current >= flatEntries.length
        ? findNextEnabledMenuIndex(flatEntries, -1, "last")
        : findNextEnabledMenuIndex(flatEntries, current, "next");
    activeChangeSourceRef.current = "keyboard";
    setActiveIndex(clamped);
    activeIndexRef.current = clamped;
    if (clamped >= 0 && itemRefs.current[clamped]) {
      itemRefs.current[clamped]?.focus({ preventScroll: true });
    } else {
      menuRef.current?.focus({ preventScroll: true });
    }
  }, [isVisible, flatEntries]);

  // Keep the focused menu item scrolled into view (nearest-edge alignment)
  // whenever `activeIndex` changes during keyboard navigation while open.
  useIsomorphicLayoutEffect(() => {
    if (!isVisible || activeIndex < 0) return;
    if (activeChangeSourceRef.current === "pointer") return;
    scrollItemIntoView(activeIndex);
  }, [isVisible, activeIndex, scrollItemIntoView]);

  // Measure unscaled DOM dimensions before paint and clamp within the viewport.
  // Prefer `offsetWidth`/`offsetHeight` over `getBoundingClientRect()` so the mount
  // entrance `transform: scale(0.975)` animation cannot under-measure viewport edges.
  useIsomorphicLayoutEffect(() => {
    const currentAnchor = anchorRef.current;
    if (!isVisible || !currentAnchor) return;
    const el = menuRef.current;
    if (!el) return;

    const rect = el.getBoundingClientRect();
    const next = computeContextMenuPosition({
      anchor: currentAnchor,
      menu: {
        width: el.offsetWidth || rect.width || DEFAULT_MENU_WIDTH,
        height:
          el.offsetHeight ||
          rect.height ||
          estimateMenuHeight(nonEmptySections.length, flatEntries.length, hasHeader),
      },
      viewport: getViewportSize(),
    });

    setMeasuredPosition(prev => {
      if (
        prev &&
        prev.left === next.left &&
        prev.top === next.top &&
        prev.maxHeight === next.maxHeight &&
        prev.placementX === next.placementX &&
        prev.placementY === next.placementY
      ) {
        return prev;
      }
      return next;
    });
  }, [isVisible, anchorKey, nonEmptySections.length, flatEntries.length, hasHeader]);

  // Capture-phase keyboard navigation & global dismissal listeners while open.
  useEffect(() => {
    if (!isVisible || typeof window === "undefined") return;

    const moveFocusTo = (nextIdx: number) => {
      if (nextIdx < 0) return;
      activeChangeSourceRef.current = "keyboard";
      setActiveIndex(nextIdx);
      activeIndexRef.current = nextIdx;
      const btn = itemRefs.current[nextIdx];
      if (btn) {
        btn.focus({ preventScroll: true });
      }
      scrollItemIntoView(nextIdx);
    };

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.isComposing || isBareModifierKey(event.key)) return;
      const entries = flatEntriesRef.current;

      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation?.();
        dismiss("escape", true);
        return;
      }

      if (event.key === "Tab") {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation?.();
        dismiss("tab", true);
        return;
      }

      if (event.key === "ArrowDown") {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation?.();
        moveFocusTo(findNextEnabledMenuIndex(entries, activeIndexRef.current, "next"));
        return;
      }

      if (event.key === "ArrowUp") {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation?.();
        moveFocusTo(findNextEnabledMenuIndex(entries, activeIndexRef.current, "prev"));
        return;
      }

      if (event.key === "Home") {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation?.();
        moveFocusTo(findNextEnabledMenuIndex(entries, activeIndexRef.current, "first"));
        return;
      }

      if (event.key === "End") {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation?.();
        moveFocusTo(findNextEnabledMenuIndex(entries, activeIndexRef.current, "last"));
        return;
      }

      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation?.();
        const idx = activeIndexRef.current;
        if (idx >= 0 && idx < entries.length) {
          const entry = entries[idx];
          if (entry && !entry.disabled) {
            handleActivate(entry);
          }
        }
        return;
      }

      // Prevent background App.tsx shortcuts and overlay CD-03 Type-Anywhere leakage.
      event.preventDefault();
      event.stopPropagation();
      event.stopImmediatePropagation?.();
    };

    const onOutsidePointer = (event: Event) => {
      const target = event.target as Node | null;
      if (menuRef.current && target && menuRef.current.contains(target)) {
        return;
      }
      dismiss("outside-pointer", false);
    };

    const onScroll = (event: Event) => {
      const target = event.target as Node | null;
      if (
        menuRef.current &&
        target &&
        (target === menuRef.current || menuRef.current.contains(target))
      ) {
        return;
      }
      dismiss("scroll", false);
    };

    const onBlur = () => dismiss("blur", false);
    const onResize = () => dismiss("resize", false);

    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("pointerdown", onOutsidePointer, true);
    window.addEventListener("mousedown", onOutsidePointer, true);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("blur", onBlur);
    window.addEventListener("resize", onResize);

    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("pointerdown", onOutsidePointer, true);
      window.removeEventListener("mousedown", onOutsidePointer, true);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("resize", onResize);
    };
  }, [isVisible, dismiss, handleActivate, scrollItemIntoView]);

  if (!isVisible) {
    return null;
  }

  const position = measuredPosition ?? estimatedPosition;
  const resolvedAriaLabel =
    ariaLabel || (header?.title ? `Clip actions for ${header.title}` : "Clip actions");

  const rootClassName = [
    "clip-ctx-menu",
    header?.sensitive ? "is-shielded" : "",
    className || "",
  ]
    .filter(Boolean)
    .join(" ");

  itemRefs.current.length = flatEntries.length;
  let runningIndex = 0;

  const menuElement = (
    <div
      ref={menuRef}
      role="menu"
      aria-label={resolvedAriaLabel}
      tabIndex={-1}
      className={rootClassName}
      data-placement-x={position.placementX}
      data-placement-y={position.placementY}
      style={{
        position: "fixed",
        left: position.left,
        top: position.top,
        maxHeight: position.maxHeight,
      }}
      onContextMenu={event => {
        event.preventDefault();
        event.stopPropagation();
      }}
    >
      {header && (
        <div className="clip-ctx-header">
          <div className="clip-ctx-header-title">{header.title}</div>
          {header.subtitle && (
            <div className="clip-ctx-header-sub">{header.subtitle}</div>
          )}
          {header.sensitive && header.shieldLabel && (
            <span className="clip-ctx-shield-badge">
              <ShieldWarningIcon size={11} aria-hidden="true" />
              <span>{header.shieldLabel}</span>
            </span>
          )}
        </div>
      )}

      {nonEmptySections.map((section, sectionIdx) => (
        <Fragment key={section.id}>
          {sectionIdx > 0 && <div className="clip-ctx-sep" role="separator" />}
          <div
            className="clip-ctx-section"
            role="group"
            aria-label={section.label}
          >
            {section.entries.map(entry => {
              const entryIndex = runningIndex;
              runningIndex += 1;
              const isActive = activeIndex === entryIndex && !entry.disabled;
              const itemClassName = [
                "clip-ctx-item",
                isActive ? "is-active" : "",
                entry.danger ? "is-danger" : "",
                entry.disabled ? "is-disabled" : "",
              ]
                .filter(Boolean)
                .join(" ");

              return (
                <button
                  key={entry.key ?? entry.id}
                  ref={node => {
                    itemRefs.current[entryIndex] = node;
                  }}
                  type="button"
                  role="menuitem"
                  tabIndex={isActive ? 0 : -1}
                  aria-disabled={entry.disabled ? "true" : undefined}
                  data-active={isActive ? "true" : "false"}
                  data-action-id={entry.id}
                  className={itemClassName}
                  onMouseEnter={() => {
                    if (!entry.disabled) {
                      activeChangeSourceRef.current = "pointer";
                      setActiveIndex(entryIndex);
                    }
                  }}
                  onMouseDown={event => {
                    event.preventDefault();
                  }}
                  onClick={event => {
                    event.preventDefault();
                    event.stopPropagation();
                    if (!entry.disabled) {
                      handleActivate(entry);
                    }
                  }}
                >
                  <span className="clip-ctx-item-icon" aria-hidden="true">
                    {renderContextMenuIcon(entry.icon, isActive)}
                  </span>
                  <span className="clip-ctx-item-label">{entry.label}</span>
                  {entry.shortcut && (
                    <span className="clip-ctx-item-shortcut">{entry.shortcut}</span>
                  )}
                </button>
              );
            })}
          </div>
        </Fragment>
      ))}
    </div>
  );

  if (typeof document !== "undefined" && document.body) {
    return createPortal(menuElement, document.body);
  }

  return menuElement;
}
