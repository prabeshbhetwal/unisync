import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { api } from "./api";
import {
  AlertTriangleIcon,
  CheckCircleIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  CloseIcon,
  CopyIcon,
  CropIcon,
  HandIcon,
  MaximizeIcon,
  MinimizeIcon,
  RefreshIcon,
  ScannerIcon,
  SparklesIcon,
  ZoomInIcon,
  ZoomOutIcon,
} from "./icons";
import {
  copyImageRegionAction,
  extractAndCopyOcrAction,
  type ImageActionScope,
  type ImageViewerActionDeps,
} from "./image-viewer-actions";
import {
  canPan,
  canZoomIn,
  canZoomOut,
  clampViewportRectToImage,
  computeActualScale,
  computeActualTransform,
  computeResetTransform,
  computeWheelZoomScale,
  cropRectToViewportRect,
  formatZoomPercent,
  getImageRectInViewport,
  getZoomBounds,
  normalizeRect,
  panByDelta,
  reconcileTransformOnResize,
  stepZoomIn,
  stepZoomOut,
  viewportSelectionToCropRect,
  zoomAroundViewportCenter,
  zoomAtViewportPoint,
  type CropRect,
  type InteractionTool,
  type Point,
  type Rect,
  type Size,
  type ViewerTransform,
} from "./image-viewer-math";

export interface ImageViewerProps {
  image: string;
  onClose: () => void;
  itemId?: string;
  title?: string;
  onNotify?: (title: string, detail?: string, tone?: "default" | "error") => void;
}

interface OcrPreviewState {
  text: string;
  scope: ImageActionScope;
  crop: CropRect;
  lines: number;
  thorough: boolean;
}

type ActiveDrag =
  | {
      kind: "pan";
      pointerId: number;
      lastX: number;
      lastY: number;
    }
  | {
      kind: "select";
      pointerId: number;
      start: Point;
      current: Point;
    };

const hasThoroughOcr =
  typeof navigator !== "undefined" && /Mac/i.test(navigator.platform || navigator.userAgent || "");

const KEYBOARD_PAN_STEP_PX = 48;
const KEYBOARD_PAN_FAST_STEP_PX = 144;
const CLICK_CLEAR_THRESHOLD_PX = 4;

function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  return target.isContentEditable;
}

function isInteractiveControl(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return Boolean(target.closest("button, a, input, textarea, select, [role='button']"));
}

function isInsideOcrPreview(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return Boolean(target.closest(".img-viewer-ocr-text"));
}

function hasActiveDomTextSelection(): boolean {
  if (typeof window === "undefined" || typeof window.getSelection !== "function") {
    return false;
  }
  const sel = window.getSelection();
  return Boolean(sel && !sel.isCollapsed && sel.toString().trim().length > 0);
}

function decodeBase64ToBytes(base64: string): Uint8Array<ArrayBuffer> {
  const binary = window.atob(base64);
  const buffer = new ArrayBuffer(binary.length);
  const bytes = new Uint8Array(buffer);
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

async function copyTextLocally(text: string): Promise<void> {
  try {
    await api.copyValue(text);
    return;
  } catch (tauriError) {
    if (!isTauriRuntime() && typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return;
    }
    throw tauriError;
  }
}

async function copyImageBytesLocally(base64Png: string, mimeType = "image/png"): Promise<void> {
  try {
    await api.copyImageBytes(base64Png, mimeType);
    return;
  } catch (tauriError) {
    if (
      !isTauriRuntime() &&
      typeof window !== "undefined" &&
      typeof navigator !== "undefined" &&
      navigator.clipboard?.write &&
      typeof ClipboardItem !== "undefined"
    ) {
      const bytes = decodeBase64ToBytes(base64Png);
      const blob = new Blob([bytes], { type: mimeType });
      await navigator.clipboard.write([new ClipboardItem({ [mimeType]: blob })]);
      return;
    }
    throw tauriError;
  }
}

function getFocusableElements(container: HTMLElement): HTMLElement[] {
  const selector = [
    "button:not([disabled])",
    "[href]",
    "input:not([disabled])",
    "select:not([disabled])",
    "textarea:not([disabled])",
    "[tabindex]:not([tabindex='-1'])",
  ].join(",");
  return Array.from(container.querySelectorAll<HTMLElement>(selector)).filter(
    el => !el.hasAttribute("disabled") && el.getAttribute("aria-hidden") !== "true" && el.offsetParent !== null,
  );
}

function normalizeWheelDeltaY(event: WheelEvent): number {
  if (event.deltaMode === 1) return event.deltaY * 16;
  if (event.deltaMode === 2) return event.deltaY * 240;
  return event.deltaY;
}

function countNonEmptyLines(text: string): number {
  const count = text.split(/\r?\n/).filter(line => line.trim().length > 0).length;
  return Math.max(1, count);
}

export function ImageViewer({ image, onClose, itemId, title, onNotify }: ImageViewerProps) {
  const titleId = useId();
  const scrimRef = useRef<HTMLDivElement>(null);
  const modalRef = useRef<HTMLDivElement>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const imgRef = useRef<HTMLImageElement>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const mountedRef = useRef(true);
  const actionSeqRef = useRef(0);
  const busyRef = useRef<"copy" | "ocr" | null>(null);
  const dragRef = useRef<ActiveDrag | null>(null);
  const scrimPointerDownRef = useRef(false);
  const wheelAnnounceTimerRef = useRef<number | undefined>(undefined);
  const recopyTimerRef = useRef<number | undefined>(undefined);
  const restoreFocusFrameRef = useRef<number | undefined>(undefined);

  const [pixelRatio, setPixelRatio] = useState(() =>
    typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1,
  );
  const actualScale = useMemo(() => computeActualScale(pixelRatio), [pixelRatio]);

  const [viewportSize, setViewportSize] = useState<Size>({ width: 0, height: 0 });
  const [imageSize, setImageSize] = useState<Size>({ width: 0, height: 0 });
  const [loadError, setLoadError] = useState(false);

  const [transform, setTransform] = useState<ViewerTransform>(() => ({
    scale: actualScale,
    panX: 0,
    panY: 0,
    mode: "fit",
  }));

  const [tool, setTool] = useState<InteractionTool>("pan");
  const [spacePressed, setSpacePressed] = useState(false);
  const [shiftPressed, setShiftPressed] = useState(false);
  const [isDragging, setIsDragging] = useState(false);

  const [selection, setSelection] = useState<CropRect | null>(null);
  const [draftDrag, setDraftDrag] = useState<{ start: Point; current: Point } | null>(null);

  const [busyAction, setBusyAction] = useState<"copy" | "ocr" | null>(null);
  const [thoroughOcr, setThoroughOcr] = useState(false);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [ocrResult, setOcrResult] = useState<OcrPreviewState | null>(null);
  const [ocrExpanded, setOcrExpanded] = useState(true);
  const [ocrRecopied, setOcrRecopied] = useState(false);
  const [liveAnnouncement, setLiveAnnouncement] = useState("");

  const imageLoaded = imageSize.width > 0 && imageSize.height > 0 && !loadError;
  const stageReady = viewportSize.width > 0 && viewportSize.height > 0;

  const zoomBounds = useMemo(
    () => getZoomBounds(imageSize, viewportSize, actualScale),
    [imageSize, viewportSize, actualScale],
  );

  const zoomPercentLabel = useMemo(
    () => formatZoomPercent(transform.scale, actualScale),
    [transform.scale, actualScale],
  );

  const imageRect = useMemo(
    () => getImageRectInViewport(imageSize, viewportSize, transform),
    [imageSize, viewportSize, transform],
  );

  const canZoomInNow = imageLoaded && canZoomIn(transform.scale, zoomBounds.maxScale);
  const canZoomOutNow = imageLoaded && canZoomOut(transform.scale, zoomBounds.minScale);
  const canPanNow = imageLoaded && stageReady && canPan(imageSize, viewportSize, transform.scale);
  const isAtResetFit =
    transform.mode === "fit" &&
    Math.abs(transform.panX) < 0.5 &&
    Math.abs(transform.panY) < 0.5 &&
    Math.abs(transform.scale - zoomBounds.fitScale) < 1e-4;

  const effectiveTool: InteractionTool = spacePressed
    ? "pan"
    : tool === "select" || shiftPressed
      ? "select"
      : "pan";

  const actionDeps = useMemo<ImageViewerActionDeps>(
    () => ({
      copyImageBytes: copyImageBytesLocally,
      runOcrImageBytes: (base64Png, thorough) => api.runOcrImageBytes(base64Png, thorough),
      copyText: copyTextLocally,
      runFullImageOcr: (id, thorough) => api.runOcr(id, thorough),
    }),
    [],
  );

  const viewStateRef = useRef({
    imageSize,
    viewportSize,
    actualScale,
    imageLoaded,
    loadError,
  });
  viewStateRef.current = {
    imageSize,
    viewportSize,
    actualScale,
    imageLoaded,
    loadError,
  };

  const announce = useCallback((text: string) => {
    setLiveAnnouncement(text);
  }, []);

  const restoreFocusIfLost = useCallback(() => {
    if (typeof window === "undefined") return;
    if (restoreFocusFrameRef.current !== undefined) {
      window.cancelAnimationFrame(restoreFocusFrameRef.current);
    }
    restoreFocusFrameRef.current = window.requestAnimationFrame(() => {
      restoreFocusFrameRef.current = undefined;
      if (!mountedRef.current) return;
      const active = document.activeElement;
      if (!active || !modalRef.current?.contains(active)) {
        stageRef.current?.focus({ preventScroll: true });
      }
    });
  }, []);

  const announceWheelZoom = useCallback((nextScale: number, currentActualScale: number) => {
    window.clearTimeout(wheelAnnounceTimerRef.current);
    wheelAnnounceTimerRef.current = window.setTimeout(() => {
      if (mountedRef.current) {
        setLiveAnnouncement(`Zoom ${formatZoomPercent(nextScale, currentActualScale)}`);
      }
    }, 220);
  }, []);

  // Track mount lifecycle, initial focus, and focus restoration on close.
  useEffect(() => {
    mountedRef.current = true;
    previousFocusRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;

    const focusTimer = window.requestAnimationFrame(() => {
      stageRef.current?.focus({ preventScroll: true });
    });

    return () => {
      mountedRef.current = false;
      window.cancelAnimationFrame(focusTimer);
      if (restoreFocusFrameRef.current !== undefined) {
        window.cancelAnimationFrame(restoreFocusFrameRef.current);
      }
      window.clearTimeout(wheelAnnounceTimerRef.current);
      window.clearTimeout(recopyTimerRef.current);
      const prev = previousFocusRef.current;
      if (prev && prev.isConnected) {
        prev.focus({ preventScroll: true });
      }
    };
  }, []);

  // Isolate bubble-phase keydown events inside the modal so parent window shortcuts never fire behind it
  // while preserving native button Enter/Space activation and OCR text selection copy.
  useEffect(() => {
    const scrim = scrimRef.current;
    if (!scrim) return;
    const stopBubbleKeyDown = (event: KeyboardEvent) => {
      event.stopPropagation();
    };
    scrim.addEventListener("keydown", stopBubbleKeyDown);
    return () => scrim.removeEventListener("keydown", stopBubbleKeyDown);
  }, []);

  // Track HiDPI devicePixelRatio changes cleanly (e.g. dragging between displays).
  useEffect(() => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return;
    const update = () => setPixelRatio(window.devicePixelRatio || 1);
    const media = window.matchMedia(`(resolution: ${pixelRatio}dppx)`);
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, [pixelRatio]);

  // Track viewport stage dimensions via ResizeObserver (with window resize fallback).
  useEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;

    const measure = () => {
      const rect = stage.getBoundingClientRect();
      const width = Math.round(rect.width);
      const height = Math.round(rect.height);
      setViewportSize(prev => (prev.width === width && prev.height === height ? prev : { width, height }));
    };

    measure();

    if (typeof ResizeObserver !== "undefined") {
      const observer = new ResizeObserver(measure);
      observer.observe(stage);
      return () => observer.disconnect();
    }

    window.addEventListener("resize", measure);
    return () => window.removeEventListener("resize", measure);
  }, []);

  // Reset image-specific state whenever `image` source changes; handle already-loaded cached images.
  useEffect(() => {
    actionSeqRef.current += 1;
    busyRef.current = null;
    dragRef.current = null;
    setBusyAction(null);
    setIsDragging(false);
    setLoadError(false);
    setSelection(null);
    setDraftDrag(null);
    setStatusMessage(null);
    setErrorMessage(null);
    setOcrResult(null);
    setOcrRecopied(false);
    setTransform({
      scale: computeActualScale(typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1),
      panX: 0,
      panY: 0,
      mode: "fit",
    });

    const img = imgRef.current;
    if (img && img.complete && img.naturalWidth > 0 && img.naturalHeight > 0) {
      setImageSize({ width: img.naturalWidth, height: img.naturalHeight });
    } else {
      setImageSize({ width: 0, height: 0 });
    }
  }, [image]);

  // Keep transform synchronized on image load, viewport resize, or DPR change.
  useEffect(() => {
    if (!imageLoaded || !stageReady) return;
    setTransform(prev => {
      const next = reconcileTransformOnResize(prev, imageSize, viewportSize, actualScale);
      if (
        next.scale === prev.scale &&
        next.panX === prev.panX &&
        next.panY === prev.panY &&
        next.mode === prev.mode
      ) {
        return prev;
      }
      return next;
    });
  }, [imageLoaded, stageReady, imageSize, viewportSize, actualScale]);

  // Non-passive native wheel listener for smooth cursor-anchored zoom without background scroll.
  useEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;

    const handleWheel = (event: WheelEvent) => {
      event.preventDefault();
      event.stopPropagation();

      const state = viewStateRef.current;
      if (!state.imageLoaded || state.loadError) return;
      if (state.viewportSize.width <= 0 || state.viewportSize.height <= 0) return;

      const deltaY = normalizeWheelDeltaY(event);
      if (deltaY === 0) return;

      const rect = stage.getBoundingClientRect();
      const cursor: Point = {
        x: event.clientX - rect.left,
        y: event.clientY - rect.top,
      };
      const bounds = getZoomBounds(state.imageSize, state.viewportSize, state.actualScale);

      setTransform(prev => {
        const nextScale = computeWheelZoomScale(
          prev.scale,
          deltaY,
          bounds.minScale,
          bounds.maxScale,
        );
        if (Math.abs(nextScale - prev.scale) < 1e-6) return prev;
        announceWheelZoom(nextScale, state.actualScale);
        return zoomAtViewportPoint(
          prev,
          nextScale,
          cursor,
          state.imageSize,
          state.viewportSize,
          state.actualScale,
        );
      });
    };

    stage.addEventListener("wheel", handleWheel, { passive: false });
    return () => stage.removeEventListener("wheel", handleWheel);
  }, [announceWheelZoom]);

  const handleFit = useCallback(() => {
    if (!imageLoaded || !stageReady) return;
    const next = computeResetTransform(imageSize, viewportSize, actualScale);
    setTransform(next);
    announce(`Fit to window, ${formatZoomPercent(next.scale, actualScale)}`);
  }, [imageLoaded, stageReady, imageSize, viewportSize, actualScale, announce]);

  const handleReset = useCallback(() => {
    if (!imageLoaded || !stageReady) return;
    const next = computeResetTransform(imageSize, viewportSize, actualScale);
    setTransform(next);
    announce(`View reset to Fit, ${formatZoomPercent(next.scale, actualScale)}`);
  }, [imageLoaded, stageReady, imageSize, viewportSize, actualScale, announce]);

  const handleActual = useCallback(() => {
    if (!imageLoaded) return;
    const next = computeActualTransform(actualScale);
    setTransform(next);
    announce("Actual size, 100%");
  }, [imageLoaded, actualScale, announce]);

  const handleZoomIn = useCallback(() => {
    if (!imageLoaded || !stageReady) return;
    setTransform(prev => {
      const nextScale = stepZoomIn(
        prev.scale,
        actualScale,
        zoomBounds.minScale,
        zoomBounds.maxScale,
      );
      if (Math.abs(nextScale - prev.scale) < 1e-6) return prev;
      announce(`Zoom ${formatZoomPercent(nextScale, actualScale)}`);
      return zoomAroundViewportCenter(prev, nextScale, imageSize, viewportSize, actualScale);
    });
  }, [imageLoaded, stageReady, actualScale, zoomBounds, imageSize, viewportSize, announce]);

  const handleZoomOut = useCallback(() => {
    if (!imageLoaded || !stageReady) return;
    setTransform(prev => {
      const nextScale = stepZoomOut(
        prev.scale,
        actualScale,
        zoomBounds.minScale,
        zoomBounds.maxScale,
      );
      if (Math.abs(nextScale - prev.scale) < 1e-6) return prev;
      announce(`Zoom ${formatZoomPercent(nextScale, actualScale)}`);
      return zoomAroundViewportCenter(prev, nextScale, imageSize, viewportSize, actualScale);
    });
  }, [imageLoaded, stageReady, actualScale, zoomBounds, imageSize, viewportSize, announce]);

  const selectTool = useCallback(
    (nextTool: InteractionTool) => {
      setTool(nextTool);
      announce(nextTool === "pan" ? "Pan tool active" : "Select region tool active");
    },
    [announce],
  );

  const clearSelection = useCallback(() => {
    actionSeqRef.current += 1;
    busyRef.current = null;
    setBusyAction(null);
    setSelection(null);
    setDraftDrag(null);
    setErrorMessage(null);
    announce("Selection cleared");
    restoreFocusIfLost();
  }, [announce, restoreFocusIfLost]);

  const handleCopyImage = useCallback(async () => {
    if (busyRef.current || !imageLoaded || loadError) return;
    const img = imgRef.current;
    if (!img) return;

    const seq = ++actionSeqRef.current;
    const cropSnapshot = selection;
    busyRef.current = "copy";
    setBusyAction("copy");
    setErrorMessage(null);

    const result = await copyImageRegionAction(img, imageSize, cropSnapshot, actionDeps);

    if (!mountedRef.current || actionSeqRef.current !== seq) return;
    busyRef.current = null;
    setBusyAction(null);

    if (result.ok) {
      const message =
        result.scope === "region"
          ? `Copied ${result.crop.width} × ${result.crop.height} px crop to clipboard`
          : `Copied full image (${result.crop.width} × ${result.crop.height} px) to clipboard`;
      setStatusMessage(message);
      setErrorMessage(null);
      announce(message);
      onNotify?.(
        result.scope === "region" ? "Crop copied" : "Image copied",
        message,
        "default",
      );
    } else {
      setStatusMessage(null);
      setErrorMessage(result.error);
      announce(result.error);
      onNotify?.("Couldn't copy image", result.error, "error");
    }
  }, [imageLoaded, loadError, selection, imageSize, actionDeps, announce, onNotify]);

  const handleRunOcr = useCallback(async () => {
    if (busyRef.current || !imageLoaded || loadError) return;
    const img = imgRef.current;
    if (!img) return;

    const seq = ++actionSeqRef.current;
    const cropSnapshot = selection;
    const useThorough = hasThoroughOcr && thoroughOcr;
    busyRef.current = "ocr";
    setBusyAction("ocr");
    setErrorMessage(null);

    const result = await extractAndCopyOcrAction(
      img,
      imageSize,
      cropSnapshot,
      {
        itemId,
        thorough: useThorough,
        isCancelled: () => !mountedRef.current || actionSeqRef.current !== seq,
      },
      actionDeps,
    );

    if (!mountedRef.current || actionSeqRef.current !== seq) return;
    busyRef.current = null;
    setBusyAction(null);

    if (result.ok) {
      const lines = countNonEmptyLines(result.text);
      const label = result.scope === "region" ? "region OCR text" : "OCR text";
      const message = `Copied ${lines} ${lines === 1 ? "line" : "lines"} of ${label} to clipboard`;
      setOcrResult({
        text: result.text,
        scope: result.scope,
        crop: result.crop,
        lines,
        thorough: useThorough,
      });
      setOcrExpanded(true);
      setOcrRecopied(false);
      setStatusMessage(message);
      setErrorMessage(null);
      announce(message);
      onNotify?.(
        result.scope === "region" ? "Region text copied" : "OCR text copied",
        message,
        "default",
      );
    } else {
      setStatusMessage(null);
      setErrorMessage(result.error);
      announce(result.error);
      onNotify?.(result.empty ? "No text found" : "OCR failed", result.error, "error");
    }
  }, [
    imageLoaded,
    loadError,
    selection,
    hasThoroughOcr,
    thoroughOcr,
    imageSize,
    itemId,
    actionDeps,
    announce,
    onNotify,
  ]);

  const handleRecopyOcrText = useCallback(async () => {
    if (!ocrResult) return;
    const seq = actionSeqRef.current;
    const snapshot = ocrResult;
    try {
      await copyTextLocally(snapshot.text);
      if (!mountedRef.current || actionSeqRef.current !== seq) return;
      setOcrRecopied(true);
      const msg = `Copied ${snapshot.lines} ${snapshot.lines === 1 ? "line" : "lines"} of OCR text to clipboard`;
      setStatusMessage(msg);
      setErrorMessage(null);
      announce(msg);
      window.clearTimeout(recopyTimerRef.current);
      recopyTimerRef.current = window.setTimeout(() => {
        if (mountedRef.current && actionSeqRef.current === seq) {
          setOcrRecopied(false);
        }
      }, 1500);
    } catch (error) {
      if (!mountedRef.current || actionSeqRef.current !== seq) return;
      const msg = error instanceof Error ? error.message : String(error);
      setErrorMessage(msg || "Couldn't copy OCR text to clipboard.");
      announce("Couldn't copy OCR text to clipboard.");
    }
  }, [ocrResult, announce]);

  // Global keyboard shortcuts, Space/Shift temporary tool modifiers, and modal focus trap.
  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      // Tab focus trap inside modal dialog.
      if (event.key === "Tab" && modalRef.current) {
        const focusables = getFocusableElements(modalRef.current);
        if (focusables.length > 0) {
          const first = focusables[0];
          const last = focusables[focusables.length - 1];
          const active = document.activeElement as HTMLElement | null;
          if (!active || !modalRef.current.contains(active)) {
            event.preventDefault();
            first.focus();
            return;
          }
          if (event.shiftKey && active === first) {
            event.preventDefault();
            last.focus();
            return;
          }
          if (!event.shiftKey && active === last) {
            event.preventDefault();
            first.focus();
            return;
          }
        }
      }

      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        if (dragRef.current?.kind === "select") {
          dragRef.current = null;
          setIsDragging(false);
          setDraftDrag(null);
          announce("Selection canceled");
          return;
        }
        if (selection !== null) {
          clearSelection();
          return;
        }
        onClose();
        return;
      }

      if (isTypingTarget(event.target)) return;

      if (event.key === "Shift" && !event.repeat) {
        setShiftPressed(true);
      }

      if (
        (event.code === "Space" || event.key === " ") &&
        !isInteractiveControl(event.target) &&
        !isInsideOcrPreview(event.target)
      ) {
        event.preventDefault();
        event.stopPropagation();
        if (!event.repeat) {
          setSpacePressed(true);
        }
        return;
      }

      // Cmd/Ctrl+C copies selected crop or full image unless user highlighted text in OCR drawer.
      if ((event.metaKey || event.ctrlKey) && !event.altKey && event.key.toLowerCase() === "c") {
        if (hasActiveDomTextSelection()) {
          return;
        }
        event.preventDefault();
        event.stopPropagation();
        void handleCopyImage();
        return;
      }

      // Zoom shortcuts (+, =, -, _, 0, 1) — also tolerate Cmd/Ctrl for +, -, 0.
      if (!event.altKey && (event.key === "+" || event.key === "=")) {
        event.preventDefault();
        event.stopPropagation();
        handleZoomIn();
        return;
      }
      if (!event.altKey && (event.key === "-" || event.key === "_")) {
        event.preventDefault();
        event.stopPropagation();
        handleZoomOut();
        return;
      }
      if (!event.altKey && event.key === "0") {
        event.preventDefault();
        event.stopPropagation();
        handleReset();
        return;
      }

      if (event.metaKey || event.ctrlKey || event.altKey) return;

      if (event.key === "1") {
        event.preventDefault();
        event.stopPropagation();
        handleActual();
        return;
      }

      const lower = event.key.toLowerCase();
      if (lower === "p" || lower === "h") {
        event.preventDefault();
        event.stopPropagation();
        selectTool("pan");
        return;
      }
      if (lower === "s") {
        event.preventDefault();
        event.stopPropagation();
        selectTool("select");
        return;
      }

      // Arrow keys pan zoomed viewport (Shift+Arrow pans faster); always consume so
      // background list navigation cannot fire while the modal is open.
      if (
        !isInsideOcrPreview(event.target) &&
        (event.key === "ArrowUp" ||
          event.key === "ArrowDown" ||
          event.key === "ArrowLeft" ||
          event.key === "ArrowRight")
      ) {
        event.preventDefault();
        event.stopPropagation();
        if (!imageLoaded || !stageReady) return;
        if (!canPan(imageSize, viewportSize, transform.scale)) return;
        const step = event.shiftKey ? KEYBOARD_PAN_FAST_STEP_PX : KEYBOARD_PAN_STEP_PX;
        const dx = event.key === "ArrowLeft" ? step : event.key === "ArrowRight" ? -step : 0;
        const dy = event.key === "ArrowUp" ? step : event.key === "ArrowDown" ? -step : 0;
        setTransform(prev => panByDelta(prev, dx, dy, imageSize, viewportSize));
      }
    };

    const handleKeyUp = (event: KeyboardEvent) => {
      if (event.code === "Space" || event.key === " ") {
        setSpacePressed(false);
      }
      if (event.key === "Shift") {
        setShiftPressed(false);
      }
    };

    const handleWindowBlur = () => {
      setSpacePressed(false);
      setShiftPressed(false);
    };

    window.addEventListener("keydown", handleKeyDown, true);
    window.addEventListener("keyup", handleKeyUp, true);
    window.addEventListener("blur", handleWindowBlur);
    return () => {
      window.removeEventListener("keydown", handleKeyDown, true);
      window.removeEventListener("keyup", handleKeyUp, true);
      window.removeEventListener("blur", handleWindowBlur);
    };
  }, [
    selection,
    onClose,
    clearSelection,
    handleCopyImage,
    handleZoomIn,
    handleZoomOut,
    handleReset,
    handleActual,
    selectTool,
    imageLoaded,
    stageReady,
    imageSize,
    viewportSize,
    transform.scale,
    announce,
  ]);

  const handleImageLoad = useCallback((event: React.SyntheticEvent<HTMLImageElement>) => {
    const img = event.currentTarget;
    if (img.naturalWidth > 0 && img.naturalHeight > 0) {
      setLoadError(false);
      setImageSize({ width: img.naturalWidth, height: img.naturalHeight });
    } else {
      setLoadError(true);
    }
  }, []);

  const handleImageError = useCallback(() => {
    setLoadError(true);
    setImageSize({ width: 0, height: 0 });
    setSelection(null);
    setDraftDrag(null);
    setErrorMessage("Couldn't load the full-resolution image.");
  }, []);

  const getStagePoint = useCallback((clientX: number, clientY: number): Point => {
    const rect = stageRef.current?.getBoundingClientRect();
    if (!rect) return { x: 0, y: 0 };
    return {
      x: clientX - rect.left,
      y: clientY - rect.top,
    };
  }, []);

  const handleStagePointerDown = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      if (!imageLoaded || loadError || !stageReady) return;

      stageRef.current?.focus({ preventScroll: true });

      const shouldPan = spacePressed || (tool === "pan" && !event.shiftKey);
      if (shouldPan) {
        dragRef.current = {
          kind: "pan",
          pointerId: event.pointerId,
          lastX: event.clientX,
          lastY: event.clientY,
        };
        setIsDragging(true);
        event.currentTarget.setPointerCapture(event.pointerId);
        return;
      }

      const start = getStagePoint(event.clientX, event.clientY);
      dragRef.current = {
        kind: "select",
        pointerId: event.pointerId,
        start,
        current: start,
      };
      setIsDragging(true);
      setDraftDrag({ start, current: start });
      event.currentTarget.setPointerCapture(event.pointerId);
    },
    [imageLoaded, loadError, stageReady, spacePressed, tool, getStagePoint],
  );

  const handleStagePointerMove = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      const active = dragRef.current;
      if (!active || active.pointerId !== event.pointerId) return;

      if (active.kind === "pan") {
        const dx = event.clientX - active.lastX;
        const dy = event.clientY - active.lastY;
        active.lastX = event.clientX;
        active.lastY = event.clientY;
        if (dx !== 0 || dy !== 0) {
          setTransform(prev => panByDelta(prev, dx, dy, imageSize, viewportSize));
        }
        return;
      }

      const current = getStagePoint(event.clientX, event.clientY);
      active.current = current;
      setDraftDrag({ start: active.start, current });
    },
    [imageSize, viewportSize, getStagePoint],
  );

  const finishPointerDrag = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>, canceled: boolean) => {
      const active = dragRef.current;
      if (!active || active.pointerId !== event.pointerId) return;

      if (event.currentTarget.hasPointerCapture(event.pointerId)) {
        event.currentTarget.releasePointerCapture(event.pointerId);
      }

      dragRef.current = null;
      setIsDragging(false);

      if (active.kind === "pan") return;

      const endPoint = canceled ? active.current : getStagePoint(event.clientX, event.clientY);
      setDraftDrag(null);
      if (canceled) return;

      const dragWidth = Math.abs(endPoint.x - active.start.x);
      const dragHeight = Math.abs(endPoint.y - active.start.y);
      const crop = viewportSelectionToCropRect(
        active.start,
        endPoint,
        imageSize,
        viewportSize,
        transform,
      );

      if (crop) {
        actionSeqRef.current += 1;
        busyRef.current = null;
        setBusyAction(null);
        setSelection(crop);
        setErrorMessage(null);
        announce(`Selected region ${crop.width} by ${crop.height} pixels`);
      } else if (
        dragWidth < CLICK_CLEAR_THRESHOLD_PX &&
        dragHeight < CLICK_CLEAR_THRESHOLD_PX
      ) {
        if (selection !== null) {
          clearSelection();
        }
      } else {
        announce("Selection must cover at least 2 by 2 image pixels");
      }
    },
    [imageSize, viewportSize, transform, selection, clearSelection, getStagePoint, announce],
  );

  // Compute live selection marquee rect + pixel readout for either active drag or committed crop.
  const overlayMarquee = useMemo<{
    rect: Rect;
    crop: CropRect | null;
    isDraft: boolean;
  } | null>(() => {
    if (!imageLoaded || !stageReady) return null;

    if (draftDrag) {
      const draftCrop = viewportSelectionToCropRect(
        draftDrag.start,
        draftDrag.current,
        imageSize,
        viewportSize,
        transform,
      );
      if (draftCrop) {
        return {
          rect: cropRectToViewportRect(draftCrop, imageSize, viewportSize, transform),
          crop: draftCrop,
          isDraft: true,
        };
      }
      const rawClamped = clampViewportRectToImage(
        normalizeRect(draftDrag.start, draftDrag.current),
        imageSize,
        viewportSize,
        transform,
      );
      if (!rawClamped) return null;
      return {
        rect: rawClamped,
        crop: null,
        isDraft: true,
      };
    }

    if (selection) {
      return {
        rect: cropRectToViewportRect(selection, imageSize, viewportSize, transform),
        crop: selection,
        isDraft: false,
      };
    }

    return null;
  }, [imageLoaded, stageReady, draftDrag, selection, imageSize, viewportSize, transform]);

  const stageClassName = [
    "img-viewer-stage",
    effectiveTool === "select" ? "mode-select" : "mode-pan",
    effectiveTool === "pan" && !canPanNow ? "no-pan" : "",
    isDragging ? "is-dragging" : "",
  ]
    .filter(Boolean)
    .join(" ");

  const footerHint = loadError
    ? "Unable to inspect this image."
    : selection
      ? `Selected ${selection.width} × ${selection.height} px at (${selection.x}, ${selection.y}) · Cmd/Ctrl+C copies crop · Esc clears`
      : effectiveTool === "select"
        ? "Drag to select a region · Hold Space to pan · Scroll wheel zooms at pointer"
        : "Drag to pan · Scroll wheel zooms at pointer · Hold Shift+Drag to select a region";

  const viewerHeading = title?.trim() || "Full-Resolution Preview";

  return (
    <div
      ref={scrimRef}
      className="modal-scrim img-viewer-scrim"
      data-image-viewer=""
      role="dialog"
      aria-modal="true"
      aria-labelledby={titleId}
      onPointerDown={event => {
        scrimPointerDownRef.current = event.target === event.currentTarget;
      }}
      onClick={event => {
        const startedOnScrim = scrimPointerDownRef.current;
        scrimPointerDownRef.current = false;
        if (startedOnScrim && event.target === event.currentTarget) {
          onClose();
        }
      }}
    >
      <div
        ref={modalRef}
        className="img-viewer-modal"
        onClick={event => event.stopPropagation()}
      >
        <div className="img-viewer-header">
          <div className="img-viewer-title-group">
            <h2 id={titleId} className="img-viewer-title">
              {viewerHeading}
            </h2>
            {imageLoaded && (
              <span className="img-viewer-meta-pill mono">
                {imageSize.width} × {imageSize.height} px
                {pixelRatio > 1 ? ` · ${Math.round(pixelRatio * 100) / 100}x` : ""}
              </span>
            )}
          </div>
          <button
            type="button"
            className="btn xs icon-only"
            aria-label="Close image viewer"
            title="Close (Esc)"
            onClick={onClose}
          >
            <CloseIcon size={13} aria-hidden="true" />
          </button>
        </div>

        <div className="img-viewer-toolbar" role="toolbar" aria-label="Image viewer tools">
          <div className="seg" role="group" aria-label="Interaction mode">
            <button
              type="button"
              className={tool === "pan" ? "on" : ""}
              aria-pressed={tool === "pan"}
              disabled={!imageLoaded}
              title="Pan tool (P or H) · Hold Shift while dragging to select a region"
              onClick={() => selectTool("pan")}
            >
              <HandIcon size={12} active={tool === "pan"} aria-hidden="true" />
              Pan
            </button>
            <button
              type="button"
              className={tool === "select" ? "on" : ""}
              aria-pressed={tool === "select"}
              disabled={!imageLoaded}
              title="Select region tool (S) · Hold Space to pan temporarily"
              onClick={() => selectTool("select")}
            >
              <CropIcon size={12} active={tool === "select"} aria-hidden="true" />
              Select
            </button>
          </div>

          <span className="img-viewer-sep" aria-hidden="true" />

          <div className="img-viewer-tool-group" role="group" aria-label="Zoom controls">
            <button
              type="button"
              className="btn sm icon-only"
              aria-label="Zoom out"
              title="Zoom out (-)"
              disabled={!canZoomOutNow}
              onClick={handleZoomOut}
            >
              <ZoomOutIcon size={13} aria-hidden="true" />
            </button>
            <span className="img-viewer-zoom-readout mono" aria-label="Current zoom level">
              {imageLoaded ? zoomPercentLabel : "—"}
            </span>
            <button
              type="button"
              className="btn sm icon-only"
              aria-label="Zoom in"
              title="Zoom in (+)"
              disabled={!canZoomInNow}
              onClick={handleZoomIn}
            >
              <ZoomInIcon size={13} aria-hidden="true" />
            </button>

            <div className="seg" role="group" aria-label="Zoom presets">
              <button
                type="button"
                className={transform.mode === "fit" ? "on" : ""}
                aria-pressed={transform.mode === "fit"}
                disabled={!imageLoaded}
                title="Fit image to window (0)"
                onClick={handleFit}
              >
                <MinimizeIcon size={12} aria-hidden="true" />
                Fit
              </button>
              <button
                type="button"
                className={transform.mode === "actual" ? "on" : ""}
                aria-pressed={transform.mode === "actual"}
                disabled={!imageLoaded}
                title="Actual size 100% (1)"
                onClick={handleActual}
              >
                <MaximizeIcon size={12} aria-hidden="true" />
                100%
              </button>
            </div>

            <button
              type="button"
              className="btn sm ghost"
              disabled={!imageLoaded || isAtResetFit}
              title="Reset zoom and pan to Fit (0)"
              onClick={handleReset}
            >
              <RefreshIcon size={12} aria-hidden="true" />
              Reset
            </button>
          </div>

          <div className="img-viewer-actions-group" role="group" aria-label="Image actions">
            {selection ? (
              <>
                <button
                  type="button"
                  className="btn sm pri"
                  disabled={!imageLoaded || busyAction !== null}
                  title="Copy selected region to local clipboard (Cmd/Ctrl+C)"
                  onClick={() => void handleCopyImage()}
                >
                  {busyAction === "copy" ? (
                    <span className="img-viewer-spinner" aria-hidden="true" />
                  ) : (
                    <CopyIcon size={12} aria-hidden="true" />
                  )}
                  {busyAction === "copy" ? "Copying…" : "Copy Crop"}
                </button>
                <button
                  type="button"
                  className="btn sm em"
                  disabled={!imageLoaded || busyAction !== null}
                  title="Extract text from selected region locally via OCR and copy to clipboard"
                  onClick={() => void handleRunOcr()}
                >
                  {busyAction === "ocr" ? (
                    <span className="img-viewer-spinner" aria-hidden="true" />
                  ) : (
                    <ScannerIcon size={12} aria-hidden="true" />
                  )}
                  {busyAction === "ocr" ? "Scanning…" : "Copy Region Text"}
                </button>
                {hasThoroughOcr && (
                  <button
                    type="button"
                    className="btn sm img-viewer-thorough-toggle"
                    aria-pressed={thoroughOcr}
                    disabled={!imageLoaded || busyAction !== null}
                    title="Toggle Thorough macOS Vision OCR (higher accuracy, slightly slower)"
                    onClick={() => {
                      const next = !thoroughOcr;
                      setThoroughOcr(next);
                      announce(next ? "Thorough OCR enabled" : "Standard OCR enabled");
                    }}
                  >
                    <SparklesIcon size={11} active={thoroughOcr} aria-hidden="true" />
                    Thorough
                  </button>
                )}
                <button
                  type="button"
                  className="btn sm ghost"
                  title="Clear region selection (Esc)"
                  onClick={clearSelection}
                >
                  <CloseIcon size={12} aria-hidden="true" />
                  Clear
                </button>
              </>
            ) : (
              <>
                <button
                  type="button"
                  className="btn sm pri"
                  disabled={!imageLoaded || busyAction !== null}
                  title="Copy full image to local clipboard (Cmd/Ctrl+C)"
                  onClick={() => void handleCopyImage()}
                >
                  {busyAction === "copy" ? (
                    <span className="img-viewer-spinner" aria-hidden="true" />
                  ) : (
                    <CopyIcon size={12} aria-hidden="true" />
                  )}
                  {busyAction === "copy" ? "Copying…" : "Copy Image"}
                </button>
                <button
                  type="button"
                  className="btn sm"
                  disabled={!imageLoaded || busyAction !== null}
                  title="Extract text from full image locally via OCR and copy to clipboard"
                  onClick={() => void handleRunOcr()}
                >
                  {busyAction === "ocr" ? (
                    <span className="img-viewer-spinner" aria-hidden="true" />
                  ) : (
                    <ScannerIcon size={12} aria-hidden="true" />
                  )}
                  {busyAction === "ocr" ? "Scanning…" : "Copy Text (OCR)"}
                </button>
                {hasThoroughOcr && (
                  <button
                    type="button"
                    className="btn sm img-viewer-thorough-toggle"
                    aria-pressed={thoroughOcr}
                    disabled={!imageLoaded || busyAction !== null}
                    title="Toggle Thorough macOS Vision OCR (higher accuracy, slightly slower)"
                    onClick={() => {
                      const next = !thoroughOcr;
                      setThoroughOcr(next);
                      announce(next ? "Thorough OCR enabled" : "Standard OCR enabled");
                    }}
                  >
                    <SparklesIcon size={11} active={thoroughOcr} aria-hidden="true" />
                    Thorough
                  </button>
                )}
              </>
            )}
          </div>
        </div>

        <div
          ref={stageRef}
          tabIndex={0}
          className={stageClassName}
          aria-label="Image inspection viewport. Use plus and minus to zoom, 0 to fit, 1 for actual size, P to pan, S to select region, and arrow keys to pan."
          onPointerDown={handleStagePointerDown}
          onPointerMove={handleStagePointerMove}
          onPointerUp={event => finishPointerDrag(event, false)}
          onPointerCancel={event => finishPointerDrag(event, true)}
        >
          {loadError ? (
            <div className="img-viewer-error-panel" role="alert">
              <AlertTriangleIcon size={24} color="var(--sig-rose)" aria-hidden="true" />
              <strong>Couldn&apos;t display this image</strong>
              <p>
                The image data could not be decoded for full-resolution preview. Crop and OCR
                actions are disabled for this clip.
              </p>
            </div>
          ) : (
            <>
              <img
                ref={imgRef}
                src={image}
                alt={title ? `${title} at full resolution` : "Clipboard image at full resolution"}
                draggable={false}
                onLoad={handleImageLoad}
                onError={handleImageError}
                className={imageLoaded ? "img-viewer-image" : "img-viewer-image is-loading"}
                style={
                  imageLoaded && stageReady
                    ? {
                        left: `${imageRect.left}px`,
                        top: `${imageRect.top}px`,
                        width: `${imageRect.width}px`,
                        height: `${imageRect.height}px`,
                      }
                    : undefined
                }
              />

              {!imageLoaded && (
                <div className="img-viewer-loading-overlay">
                  <span className="img-viewer-spinner" aria-hidden="true" />
                  <span>Loading full-resolution image…</span>
                </div>
              )}

              {overlayMarquee && (
                <div
                  className={
                    overlayMarquee.isDraft
                      ? "img-viewer-selection-box is-draft"
                      : "img-viewer-selection-box"
                  }
                  style={{
                    left: `${overlayMarquee.rect.left}px`,
                    top: `${overlayMarquee.rect.top}px`,
                    width: `${overlayMarquee.rect.width}px`,
                    height: `${overlayMarquee.rect.height}px`,
                  }}
                >
                  <span className="img-viewer-selection-corner tl" aria-hidden="true" />
                  <span className="img-viewer-selection-corner tr" aria-hidden="true" />
                  <span className="img-viewer-selection-corner bl" aria-hidden="true" />
                  <span className="img-viewer-selection-corner br" aria-hidden="true" />
                  <span
                    className={
                      overlayMarquee.rect.top < 28
                        ? "img-viewer-selection-badge inside mono"
                        : "img-viewer-selection-badge mono"
                    }
                  >
                    {overlayMarquee.crop
                      ? `${overlayMarquee.crop.width} × ${overlayMarquee.crop.height} px`
                      : "Select ≥ 2×2 px"}
                  </span>
                </div>
              )}
            </>
          )}
        </div>

        {errorMessage && (
          <div className="img-viewer-banner is-error" role="alert">
            <span className="img-viewer-banner-msg">
              <AlertTriangleIcon size={14} aria-hidden="true" />
              <span>{errorMessage}</span>
            </span>
            <button
              type="button"
              className="btn xs icon-only ghost"
              aria-label="Dismiss error"
              onClick={() => {
                setErrorMessage(null);
                restoreFocusIfLost();
              }}
            >
              <CloseIcon size={12} aria-hidden="true" />
            </button>
          </div>
        )}

        {!errorMessage && statusMessage && (
          <div className="img-viewer-banner is-ok">
            <span className="img-viewer-banner-msg">
              <CheckCircleIcon size={14} aria-hidden="true" />
              <span>{statusMessage}</span>
            </span>
            <button
              type="button"
              className="btn xs icon-only ghost"
              aria-label="Dismiss status message"
              onClick={() => {
                setStatusMessage(null);
                restoreFocusIfLost();
              }}
            >
              <CloseIcon size={12} aria-hidden="true" />
            </button>
          </div>
        )}

        {ocrResult && (
          <section className="img-viewer-ocr-drawer" aria-label="Extracted OCR text">
            <div className="img-viewer-ocr-header">
              <div className="img-viewer-ocr-meta">
                <ScannerIcon size={13} color="var(--sig-em)" aria-hidden="true" />
                <span>
                  {ocrResult.scope === "region" ? "Region OCR" : "Full Image OCR"}
                  {ocrResult.thorough ? " · Thorough" : ""}
                </span>
                <small className="mono">
                  {ocrResult.lines} {ocrResult.lines === 1 ? "line" : "lines"} ·{" "}
                  {ocrResult.text.length} chars
                </small>
              </div>
              <div className="img-viewer-ocr-controls">
                <button
                  type="button"
                  className="btn xs em"
                  onClick={() => void handleRecopyOcrText()}
                >
                  {ocrRecopied ? (
                    <CheckIcon size={11} aria-hidden="true" />
                  ) : (
                    <CopyIcon size={11} aria-hidden="true" />
                  )}
                  {ocrRecopied ? "Copied" : "Copy Text"}
                </button>
                <button
                  type="button"
                  className="btn xs icon-only ghost"
                  aria-label={ocrExpanded ? "Collapse extracted text" : "Expand extracted text"}
                  aria-expanded={ocrExpanded}
                  onClick={() => setOcrExpanded(prev => !prev)}
                >
                  {ocrExpanded ? (
                    <ChevronDownIcon size={12} aria-hidden="true" />
                  ) : (
                    <ChevronUpIcon size={12} aria-hidden="true" />
                  )}
                </button>
                <button
                  type="button"
                  className="btn xs icon-only ghost"
                  aria-label="Dismiss extracted text"
                  onClick={() => {
                    setOcrResult(null);
                    restoreFocusIfLost();
                  }}
                >
                  <CloseIcon size={12} aria-hidden="true" />
                </button>
              </div>
            </div>
            {ocrExpanded && (
              <div className="img-viewer-ocr-body">
                <pre className="img-viewer-ocr-text mono" tabIndex={0}>
                  {ocrResult.text}
                </pre>
              </div>
            )}
          </section>
        )}

        <div className="img-viewer-footer">
          <span className="img-viewer-hint">{footerHint}</span>
          <div className="img-viewer-shortcuts" aria-hidden="true">
            <span className="img-viewer-shortcut-item">
              <span className="kbd">+</span>
              <span className="kbd">-</span> Zoom
            </span>
            <span className="img-viewer-shortcut-item">
              <span className="kbd">0</span> Fit
            </span>
            <span className="img-viewer-shortcut-item">
              <span className="kbd">1</span> 100%
            </span>
            <span className="img-viewer-shortcut-item">
              <span className="kbd">P</span> Pan
            </span>
            <span className="img-viewer-shortcut-item">
              <span className="kbd">S</span> Select
            </span>
            <span className="img-viewer-shortcut-item">
              <span className="kbd">Esc</span> {selection ? "Clear" : "Close"}
            </span>
          </div>
        </div>

        <div className="sr-only" aria-live="polite" aria-atomic="true">
          {liveAnnouncement}
        </div>
      </div>
    </div>
  );
}
