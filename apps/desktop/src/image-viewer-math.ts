/**
 * Pure coordinate-mapping, zoom, pan, and crop-region math for the
 * full-resolution ImageViewer (zero DOM dependencies).
 *
 * HiDPI / Retina scale model:
 * - `actualScale = computeActualScale(devicePixelRatio) = 1 / Math.max(1, dpr)`.
 * - At Actual Size (100%), 1 natural image pixel maps to 1 physical screen pixel:
 *   displayed CSS size = `(naturalWidth * actualScale, naturalHeight * actualScale)`
 *   = `(naturalWidth / dpr, naturalHeight / dpr)`.
 * - `scale` is always CSS pixels per natural image pixel.
 * - `zoomPercent = Math.round((scale / actualScale) * 100)`, so Actual Size is
 *   always reported as `"100%"` on both 1x and 2x/3x Retina displays.
 * - `computeFitScale` fits the entire image inside the viewport without upscaling
 *   above `actualScale` (100%) unless the user explicitly zooms in.
 *
 * Viewport & pan geometry:
 * - Viewport origin `(0, 0)` is the top-left corner of the viewer stage.
 * - The image is centered in the viewport and translated by `(panX, panY)` CSS px:
 *     `imageRect.left = viewportSize.width / 2 + panX - (imageSize.width * scale) / 2`
 *     `imageRect.top  = viewportSize.height / 2 + panY - (imageSize.height * scale) / 2`
 * - When the scaled image fits within the viewport along an axis, pan on that axis
 *   clamps strictly to `0` (centered). When it exceeds the viewport, pan clamps to
 *   `[-maxOffset, +maxOffset]` so every edge and corner remains reachable.
 */

export interface Size {
  width: number;
  height: number;
}

export interface Point {
  x: number;
  y: number;
}

export interface Rect {
  left: number;
  top: number;
  width: number;
  height: number;
}

export type ViewerMode = "fit" | "actual" | "custom";

export type InteractionTool = "pan" | "select";

export interface ViewerTransform {
  /** CSS pixels per natural image pixel. */
  scale: number;
  /** Horizontal offset of image center from viewport center, in CSS px. */
  panX: number;
  /** Vertical offset of image center from viewport center, in CSS px. */
  panY: number;
  /** Logical sizing mode. */
  mode: ViewerMode;
}

/**
 * Integer crop rectangle in natural image pixel coordinates:
 * `0 <= x < x + width <= naturalWidth`, `0 <= y < y + height <= naturalHeight`.
 */
export interface CropRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface ZoomBounds {
  fitScale: number;
  actualScale: number;
  minScale: number;
  maxScale: number;
}

export interface PanBounds {
  maxPanX: number;
  maxPanY: number;
}

export interface SelectionThresholds {
  /** Minimum selection width and height in viewport CSS pixels (default 4). */
  minViewportPx?: number;
  /** Minimum crop width and height in natural image pixels (default 2). */
  minNaturalPx?: number;
}

/** Minimum zoom ratio relative to Actual (100%): 10%. */
export const MIN_ZOOM_RATIO = 0.1;

/** Maximum zoom ratio relative to Actual (100%): 1600%. */
export const MAX_ZOOM_RATIO = 16;

/** Discrete zoom ratios (relative to Actual = 1.0) used by +/- buttons and keyboard shortcuts. */
export const ZOOM_STEP_RATIOS: readonly number[] = [
  0.1,
  0.15,
  0.25,
  0.33,
  0.5,
  0.67,
  0.75,
  1,
  1.25,
  1.5,
  2,
  2.5,
  3,
  4,
  6,
  8,
  12,
  16,
];

/** Exponential sensitivity factor for smooth wheel / trackpad zoom. */
export const WHEEL_ZOOM_SENSITIVITY = 0.0022;

/** Default per-side padding (in CSS px) reserved inside the viewport when computing Fit scale. */
export const DEFAULT_FIT_PADDING = 16;

/** Default minimum crop size in natural pixels. */
export const DEFAULT_MIN_SELECTION_NATURAL_PX = 2;

/** Default minimum drag size in viewport CSS pixels. */
export const DEFAULT_MIN_SELECTION_VIEWPORT_PX = 4;

const ABSOLUTE_MIN_SCALE = 1e-4;
const SCALE_EPS = 1e-6;
const STEP_RATIO_EPS = 0.01;
const COORD_EPS = 1e-6;
const MAX_WHEEL_DELTA_Y = 300;

function normalizeZero(value: number): number {
  return value === 0 ? 0 : value;
}

function isValidSize(size: Size): boolean {
  return (
    Number.isFinite(size.width) &&
    Number.isFinite(size.height) &&
    size.width > 0 &&
    size.height > 0
  );
}

function isValidPoint(point: Point): boolean {
  return Number.isFinite(point.x) && Number.isFinite(point.y);
}

function isValidRect(rect: Rect): boolean {
  return (
    Number.isFinite(rect.left) &&
    Number.isFinite(rect.top) &&
    Number.isFinite(rect.width) &&
    Number.isFinite(rect.height)
  );
}

function sanitizeActualScale(actualScale: number): number {
  if (!Number.isFinite(actualScale) || actualScale <= 0) {
    return 1;
  }
  return actualScale;
}

function clampNumber(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return normalizeZero(min);
  if (value < min) return normalizeZero(min);
  if (value > max) return normalizeZero(max);
  return normalizeZero(value);
}

function clampInt(value: number, min: number, max: number): number {
  const low = Number.isFinite(min) ? Math.trunc(min) : 0;
  const high = Number.isFinite(max) && max >= low ? Math.trunc(max) : low;
  if (!Number.isFinite(value)) return low === 0 ? 0 : low;
  const truncated = Math.trunc(value);
  if (truncated < low) return low === 0 ? 0 : low;
  if (truncated > high) return high === 0 ? 0 : high;
  return truncated === 0 ? 0 : truncated;
}

/**
 * Computes the CSS-pixel-per-natural-pixel scale for Actual Size (100%):
 * `1 / Math.max(1, devicePixelRatio)`.
 *
 * On a 1x display this is `1`; on a 2x Retina display this is `0.5`, so 1 natural
 * image pixel maps to 1 physical screen pixel.
 */
export function computeActualScale(devicePixelRatio = 1): number {
  if (!Number.isFinite(devicePixelRatio) || devicePixelRatio <= 1) {
    return 1;
  }
  return 1 / devicePixelRatio;
}

/**
 * Computes the scale that fits the entire image inside `viewportSize` (minus
 * per-side `padding`) without upscaling above `actualScale` (100% Actual Size).
 */
export function computeFitScale(
  imageSize: Size,
  viewportSize: Size,
  padding = DEFAULT_FIT_PADDING,
  actualScale = 1,
): number {
  const safeActual = sanitizeActualScale(actualScale);
  if (!isValidSize(imageSize) || !isValidSize(viewportSize)) {
    return safeActual;
  }
  const safePad = Number.isFinite(padding) && padding > 0 ? padding : 0;
  const availW = Math.max(1, viewportSize.width - safePad * 2);
  const availH = Math.max(1, viewportSize.height - safePad * 2);
  const fitRatio = Math.min(availW / imageSize.width, availH / imageSize.height);
  return Math.max(ABSOLUTE_MIN_SCALE, Math.min(safeActual, fitRatio));
}

/**
 * Computes effective `[minScale, maxScale]` bounds for an image + viewport + DPR.
 * `minScale` is always `<= fitScale` so ultra-large images can always fit completely.
 */
export function getZoomBounds(
  imageSize: Size,
  viewportSize: Size,
  actualScale = 1,
  padding = DEFAULT_FIT_PADDING,
): ZoomBounds {
  const safeActual = sanitizeActualScale(actualScale);
  const fitScale = computeFitScale(imageSize, viewportSize, padding, safeActual);
  const minScale = Math.max(
    ABSOLUTE_MIN_SCALE,
    Math.min(MIN_ZOOM_RATIO * safeActual, fitScale),
  );
  const maxScale = Math.max(MAX_ZOOM_RATIO * safeActual, fitScale);
  return {
    fitScale,
    actualScale: safeActual,
    minScale,
    maxScale,
  };
}

/** Clamps `scale` strictly to `[minScale, maxScale]`. */
export function clampScale(scale: number, minScale: number, maxScale: number): number {
  const low = Number.isFinite(minScale) && minScale > 0 ? minScale : ABSOLUTE_MIN_SCALE;
  const high = Number.isFinite(maxScale) && maxScale >= low ? maxScale : low;
  if (!Number.isFinite(scale) || scale <= 0) {
    return low;
  }
  return clampNumber(scale, low, high);
}

/** Returns rounded integer zoom percentage relative to Actual Size (`100` = Actual). */
export function getZoomPercent(scale: number, actualScale = 1): number {
  const safeActual = sanitizeActualScale(actualScale);
  if (!Number.isFinite(scale) || scale <= 0) {
    return 100;
  }
  return Math.max(1, Math.round((scale / safeActual) * 100));
}

/** Formats zoom percentage for toolbar / screen-reader display (e.g. `"100%"`, `"250%"`). */
export function formatZoomPercent(scale: number, actualScale = 1): string {
  return `${getZoomPercent(scale, actualScale)}%`;
}

/** Whether zooming in further is possible before reaching `maxScale`. */
export function canZoomIn(scale: number, maxScale: number): boolean {
  return Number.isFinite(scale) && Number.isFinite(maxScale) && scale < maxScale - SCALE_EPS;
}

/** Whether zooming out further is possible before reaching `minScale`. */
export function canZoomOut(scale: number, minScale: number): boolean {
  return Number.isFinite(scale) && Number.isFinite(minScale) && scale > minScale + SCALE_EPS;
}

/** Steps up to the next discrete zoom level from `ZOOM_STEP_RATIOS`. */
export function stepZoomIn(
  currentScale: number,
  actualScale = 1,
  minScale?: number,
  maxScale?: number,
): number {
  const safeActual = sanitizeActualScale(actualScale);
  const low = minScale ?? MIN_ZOOM_RATIO * safeActual;
  const high = maxScale ?? MAX_ZOOM_RATIO * safeActual;
  const clampedCurrent = clampScale(currentScale, low, high);
  const currentRatio = clampedCurrent / safeActual;

  for (const ratio of ZOOM_STEP_RATIOS) {
    if (ratio > currentRatio * (1 + STEP_RATIO_EPS)) {
      return clampScale(ratio * safeActual, low, high);
    }
  }
  return high;
}

/** Steps down to the previous discrete zoom level from `ZOOM_STEP_RATIOS`. */
export function stepZoomOut(
  currentScale: number,
  actualScale = 1,
  minScale?: number,
  maxScale?: number,
): number {
  const safeActual = sanitizeActualScale(actualScale);
  const low = minScale ?? MIN_ZOOM_RATIO * safeActual;
  const high = maxScale ?? MAX_ZOOM_RATIO * safeActual;
  const clampedCurrent = clampScale(currentScale, low, high);
  const currentRatio = clampedCurrent / safeActual;

  for (let i = ZOOM_STEP_RATIOS.length - 1; i >= 0; i--) {
    const ratio = ZOOM_STEP_RATIOS[i];
    if (ratio < currentRatio * (1 - STEP_RATIO_EPS)) {
      return clampScale(ratio * safeActual, low, high);
    }
  }
  return low;
}

/**
 * Computes the next scale for a smooth multiplicative wheel / pinch-zoom gesture.
 * Negative `deltaY` zooms in; positive `deltaY` zooms out.
 */
export function computeWheelZoomScale(
  currentScale: number,
  deltaY: number,
  minScale: number,
  maxScale: number,
  sensitivity = WHEEL_ZOOM_SENSITIVITY,
): number {
  const safeCurrent = clampScale(currentScale, minScale, maxScale);
  if (!Number.isFinite(deltaY) || deltaY === 0) {
    return safeCurrent;
  }
  const safeSensitivity = Number.isFinite(sensitivity) && sensitivity > 0
    ? sensitivity
    : WHEEL_ZOOM_SENSITIVITY;
  const clampedDelta = clampNumber(deltaY, -MAX_WHEEL_DELTA_Y, MAX_WHEEL_DELTA_Y);
  const factor = Math.exp(-clampedDelta * safeSensitivity);
  return clampScale(safeCurrent * factor, minScale, maxScale);
}

/** Maximum legal absolute pan offset along each axis at the given scale. */
export function getPanBounds(imageSize: Size, viewportSize: Size, scale: number): PanBounds {
  if (!isValidSize(imageSize) || !isValidSize(viewportSize) || !Number.isFinite(scale) || scale <= 0) {
    return { maxPanX: 0, maxPanY: 0 };
  }
  const displayedW = imageSize.width * scale;
  const displayedH = imageSize.height * scale;
  return {
    maxPanX: normalizeZero(Math.max(0, (displayedW - viewportSize.width) / 2)),
    maxPanY: normalizeZero(Math.max(0, (displayedH - viewportSize.height) / 2)),
  };
}

/** Whether the scaled image exceeds the viewport on at least one axis and can be panned. */
export function canPan(imageSize: Size, viewportSize: Size, scale: number): boolean {
  const { maxPanX, maxPanY } = getPanBounds(imageSize, viewportSize, scale);
  return maxPanX > 0.5 || maxPanY > 0.5;
}

/**
 * Clamps `(pan.x, pan.y)` so the image stays centered when it fits along an axis,
 * and stays reachable within `[-maxOffset, +maxOffset]` when larger than the viewport.
 */
export function clampPan(
  pan: Point,
  imageSize: Size,
  viewportSize: Size,
  scale: number,
): Point {
  const { maxPanX, maxPanY } = getPanBounds(imageSize, viewportSize, scale);
  return {
    x: clampNumber(pan.x, -maxPanX, maxPanX),
    y: clampNumber(pan.y, -maxPanY, maxPanY),
  };
}

/** Returns the default Fit transform (centered, `panX = 0`, `panY = 0`, `mode = "fit"`). */
export function computeResetTransform(
  imageSize: Size,
  viewportSize: Size,
  actualScale = 1,
  padding = DEFAULT_FIT_PADDING,
): ViewerTransform {
  return {
    scale: computeFitScale(imageSize, viewportSize, padding, actualScale),
    panX: 0,
    panY: 0,
    mode: "fit",
  };
}

/** Returns the centered Actual Size (100%) transform (`mode = "actual"`). */
export function computeActualTransform(actualScale = 1): ViewerTransform {
  return {
    scale: sanitizeActualScale(actualScale),
    panX: 0,
    panY: 0,
    mode: "actual",
  };
}

/**
 * Reconciles an existing `ViewerTransform` after viewport resizing or DPR changes:
 * - `"fit"` recomputes Fit scale and centers pan.
 * - `"actual"` updates scale to the latest `actualScale` and clamps pan.
 * - `"custom"` preserves scale within updated zoom bounds and clamps pan.
 */
export function reconcileTransformOnResize(
  transform: ViewerTransform,
  imageSize: Size,
  viewportSize: Size,
  actualScale = 1,
  padding = DEFAULT_FIT_PADDING,
): ViewerTransform {
  if (transform.mode === "fit") {
    return computeResetTransform(imageSize, viewportSize, actualScale, padding);
  }
  const bounds = getZoomBounds(imageSize, viewportSize, actualScale, padding);
  const nextScale = transform.mode === "actual"
    ? bounds.actualScale
    : clampScale(transform.scale, bounds.minScale, bounds.maxScale);
  const clamped = clampPan(
    { x: transform.panX, y: transform.panY },
    imageSize,
    viewportSize,
    nextScale,
  );
  return {
    scale: nextScale,
    panX: clamped.x,
    panY: clamped.y,
    mode: transform.mode,
  };
}

/**
 * Zooms to `nextScale` while keeping the natural image point underneath
 * `cursorPointInViewport` stationary on screen, then clamps pan to legal bounds.
 */
export function zoomAtViewportPoint(
  transform: ViewerTransform,
  nextScale: number,
  cursorPointInViewport: Point,
  imageSize: Size,
  viewportSize: Size,
  actualScale = 1,
  padding = DEFAULT_FIT_PADDING,
): ViewerTransform {
  const bounds = getZoomBounds(imageSize, viewportSize, actualScale, padding);
  const clampedNextScale = clampScale(nextScale, bounds.minScale, bounds.maxScale);

  if (!isValidSize(imageSize) || !isValidSize(viewportSize)) {
    return {
      scale: clampedNextScale,
      panX: 0,
      panY: 0,
      mode: "custom",
    };
  }

  const prevScale = Number.isFinite(transform.scale) && transform.scale > 0
    ? transform.scale
    : bounds.fitScale;
  const ratio = clampedNextScale / prevScale;

  const offsetX = (Number.isFinite(cursorPointInViewport.x) ? cursorPointInViewport.x : viewportSize.width / 2) -
    viewportSize.width / 2;
  const offsetY = (Number.isFinite(cursorPointInViewport.y) ? cursorPointInViewport.y : viewportSize.height / 2) -
    viewportSize.height / 2;

  const rawPanX = offsetX * (1 - ratio) + transform.panX * ratio;
  const rawPanY = offsetY * (1 - ratio) + transform.panY * ratio;
  const clamped = clampPan({ x: rawPanX, y: rawPanY }, imageSize, viewportSize, clampedNextScale);

  return {
    scale: clampedNextScale,
    panX: clamped.x,
    panY: clamped.y,
    mode: "custom",
  };
}

/** Zooms around the center of the viewport (convenient for +/- buttons and keyboard shortcuts). */
export function zoomAroundViewportCenter(
  transform: ViewerTransform,
  nextScale: number,
  imageSize: Size,
  viewportSize: Size,
  actualScale = 1,
  padding = DEFAULT_FIT_PADDING,
): ViewerTransform {
  return zoomAtViewportPoint(
    transform,
    nextScale,
    { x: viewportSize.width / 2, y: viewportSize.height / 2 },
    imageSize,
    viewportSize,
    actualScale,
    padding,
  );
}

/** Translates pan by `(deltaX, deltaY)` CSS pixels and clamps to legal pan bounds. */
export function panByDelta(
  transform: ViewerTransform,
  deltaX: number,
  deltaY: number,
  imageSize: Size,
  viewportSize: Size,
): ViewerTransform {
  const dx = Number.isFinite(deltaX) ? deltaX : 0;
  const dy = Number.isFinite(deltaY) ? deltaY : 0;
  const clamped = clampPan(
    { x: transform.panX + dx, y: transform.panY + dy },
    imageSize,
    viewportSize,
    transform.scale,
  );
  return {
    ...transform,
    panX: clamped.x,
    panY: clamped.y,
  };
}

/**
 * Computes the displayed image bounding box in viewport CSS coordinates, assuming
 * the image is centered in the viewport and translated by `(panX, panY)`.
 */
export function getImageRectInViewport(
  imageSize: Size,
  viewportSize: Size,
  transform: ViewerTransform,
): Rect {
  const safeScale = Number.isFinite(transform.scale) && transform.scale > 0 ? transform.scale : 0;
  const width = isValidSize(imageSize) ? imageSize.width * safeScale : 0;
  const height = isValidSize(imageSize) ? imageSize.height * safeScale : 0;
  const panX = Number.isFinite(transform.panX) ? transform.panX : 0;
  const panY = Number.isFinite(transform.panY) ? transform.panY : 0;
  const vpW = Number.isFinite(viewportSize.width) ? viewportSize.width : 0;
  const vpH = Number.isFinite(viewportSize.height) ? viewportSize.height : 0;

  return {
    left: normalizeZero(vpW / 2 + panX - width / 2),
    top: normalizeZero(vpH / 2 + panY - height / 2),
    width: normalizeZero(width),
    height: normalizeZero(height),
  };
}

/**
 * Converts a point in viewport CSS coordinates to natural image pixel coordinates.
 * When `clamp` is true, coordinates are clamped to `[0, imageSize.width] × [0, imageSize.height]`.
 */
export function viewportPointToImagePoint(
  point: Point,
  imageSize: Size,
  viewportSize: Size,
  transform: ViewerTransform,
  clamp = false,
): Point {
  if (
    !isValidPoint(point) ||
    !isValidSize(imageSize) ||
    !Number.isFinite(transform.scale) ||
    transform.scale <= 0
  ) {
    return { x: 0, y: 0 };
  }
  const imageRect = getImageRectInViewport(imageSize, viewportSize, transform);
  const rawX = (point.x - imageRect.left) / transform.scale;
  const rawY = (point.y - imageRect.top) / transform.scale;
  if (!clamp) {
    return {
      x: normalizeZero(rawX),
      y: normalizeZero(rawY),
    };
  }
  return {
    x: clampNumber(rawX, 0, imageSize.width),
    y: clampNumber(rawY, 0, imageSize.height),
  };
}

/** Converts a point in natural image pixel coordinates to viewport CSS coordinates. */
export function imagePointToViewportPoint(
  point: Point,
  imageSize: Size,
  viewportSize: Size,
  transform: ViewerTransform,
): Point {
  if (!isValidPoint(point)) {
    return { x: 0, y: 0 };
  }
  const imageRect = getImageRectInViewport(imageSize, viewportSize, transform);
  const safeScale = Number.isFinite(transform.scale) && transform.scale > 0 ? transform.scale : 0;
  return {
    x: normalizeZero(imageRect.left + point.x * safeScale),
    y: normalizeZero(imageRect.top + point.y * safeScale),
  };
}

/** Normalizes any drag start/end pair (all 4 quadrants) into a non-negative `Rect`. */
export function normalizeRect(start: Point, end: Point): Rect {
  if (!isValidPoint(start) || !isValidPoint(end)) {
    return { left: 0, top: 0, width: 0, height: 0 };
  }
  const left = Math.min(start.x, end.x);
  const top = Math.min(start.y, end.y);
  const width = Math.abs(end.x - start.x);
  const height = Math.abs(end.y - start.y);
  return {
    left: normalizeZero(left),
    top: normalizeZero(top),
    width: normalizeZero(width),
    height: normalizeZero(height),
  };
}

/**
 * Computes the intersection of the displayed image bounding box and the visible
 * viewport `[0, viewportSize.width] × [0, viewportSize.height]` in CSS pixels.
 * Returns `null` when there is no positive-area overlap or inputs are invalid.
 */
export function getVisibleImageRectInViewport(
  imageSize: Size,
  viewportSize: Size,
  transform: ViewerTransform,
): Rect | null {
  if (
    !isValidSize(imageSize) ||
    !isValidSize(viewportSize) ||
    !Number.isFinite(transform.scale) ||
    transform.scale <= 0 ||
    !Number.isFinite(transform.panX) ||
    !Number.isFinite(transform.panY)
  ) {
    return null;
  }
  const imageRect = getImageRectInViewport(imageSize, viewportSize, transform);
  const left = Math.max(0, imageRect.left);
  const top = Math.max(0, imageRect.top);
  const right = Math.min(viewportSize.width, imageRect.left + imageRect.width);
  const bottom = Math.min(viewportSize.height, imageRect.top + imageRect.height);
  const width = right - left;
  const height = bottom - top;
  if (!(width > 0 && height > 0) || !Number.isFinite(left) || !Number.isFinite(top)) {
    return null;
  }
  return {
    left: normalizeZero(left),
    top: normalizeZero(top),
    width: normalizeZero(width),
    height: normalizeZero(height),
  };
}

/**
 * Intersects a viewport `Rect` with BOTH the viewport bounds
 * `[0, viewportSize.width] × [0, viewportSize.height]` and the displayed image
 * bounds (`getVisibleImageRectInViewport`) in viewport CSS coordinates.
 * Returns `null` when there is no positive-area intersection or inputs are non-finite.
 */
export function clampViewportRectToImage(
  rect: Rect,
  imageSize: Size,
  viewportSize: Size,
  transform: ViewerTransform,
): Rect | null {
  if (!isValidRect(rect) || !(rect.width > 0 && rect.height > 0)) {
    return null;
  }
  const visibleImageRect = getVisibleImageRectInViewport(imageSize, viewportSize, transform);
  if (!visibleImageRect) {
    return null;
  }
  const left = Math.max(rect.left, visibleImageRect.left);
  const top = Math.max(rect.top, visibleImageRect.top);
  const right = Math.min(rect.left + rect.width, visibleImageRect.left + visibleImageRect.width);
  const bottom = Math.min(rect.top + rect.height, visibleImageRect.top + visibleImageRect.height);
  const width = right - left;
  const height = bottom - top;
  if (!(width > 0 && height > 0) || !Number.isFinite(left) || !Number.isFinite(top)) {
    return null;
  }
  return {
    left: normalizeZero(left),
    top: normalizeZero(top),
    width: normalizeZero(width),
    height: normalizeZero(height),
  };
}

function viewportRectToNaturalCrop(
  rect: Rect,
  imageRect: Rect,
  scale: number,
  naturalWidth: number,
  naturalHeight: number,
): CropRect | null {
  const natLeft = (rect.left - imageRect.left) / scale;
  const natTop = (rect.top - imageRect.top) / scale;
  const natRight = (rect.left + rect.width - imageRect.left) / scale;
  const natBottom = (rect.top + rect.height - imageRect.top) / scale;

  if (
    !Number.isFinite(natLeft) ||
    !Number.isFinite(natTop) ||
    !Number.isFinite(natRight) ||
    !Number.isFinite(natBottom)
  ) {
    return null;
  }

  const x1 = clampInt(Math.floor(natLeft + COORD_EPS), 0, naturalWidth);
  const y1 = clampInt(Math.floor(natTop + COORD_EPS), 0, naturalHeight);
  const x2 = clampInt(Math.ceil(natRight - COORD_EPS), 0, naturalWidth);
  const y2 = clampInt(Math.ceil(natBottom - COORD_EPS), 0, naturalHeight);

  const width = x2 - x1;
  const height = y2 - y1;
  if (!(width >= 1 && height >= 1)) {
    return null;
  }

  return { x: x1, y: y1, width, height };
}

/**
 * Returns the integer natural-pixel bounds of the currently visible portion of
 * the image inside the viewport (using epsilon-stabilized `floor`/`ceil`,
 * safely clamped to `[0, naturalWidth] × [0, naturalHeight]`).
 * Returns `null` when no positive-area portion of the image is visible.
 */
export function getVisibleCropBounds(
  imageSize: Size,
  viewportSize: Size,
  transform: ViewerTransform,
): CropRect | null {
  const visibleRect = getVisibleImageRectInViewport(imageSize, viewportSize, transform);
  if (!visibleRect) {
    return null;
  }
  const naturalWidth = Math.round(imageSize.width);
  const naturalHeight = Math.round(imageSize.height);
  if (!(naturalWidth > 0 && naturalHeight > 0)) {
    return null;
  }
  const imageRect = getImageRectInViewport(imageSize, viewportSize, transform);
  return viewportRectToNaturalCrop(
    visibleRect,
    imageRect,
    transform.scale,
    naturalWidth,
    naturalHeight,
  );
}

function resolveSelectionThresholds(
  minSelectionPx?: number | SelectionThresholds,
): { minViewportPx: number; minNaturalPx: number } {
  if (typeof minSelectionPx === "number") {
    const vp = Number.isFinite(minSelectionPx) && minSelectionPx >= 0
      ? minSelectionPx
      : DEFAULT_MIN_SELECTION_VIEWPORT_PX;
    return {
      minViewportPx: vp,
      minNaturalPx: Math.max(1, Math.min(DEFAULT_MIN_SELECTION_NATURAL_PX, Math.ceil(vp))),
    };
  }
  const vp = minSelectionPx?.minViewportPx;
  const nat = minSelectionPx?.minNaturalPx;
  return {
    minViewportPx: typeof vp === "number" && Number.isFinite(vp) && vp >= 0
      ? vp
      : DEFAULT_MIN_SELECTION_VIEWPORT_PX,
    minNaturalPx: typeof nat === "number" && Number.isFinite(nat) && nat >= 1
      ? Math.trunc(nat)
      : DEFAULT_MIN_SELECTION_NATURAL_PX,
  };
}

/**
 * Maps a viewport drag selection (`startViewport -> endViewport`) into an integer
 * natural-pixel `CropRect` clamped to the visible image bounds within the viewport
 * (`[0, viewportSize.width] × [0, viewportSize.height] ∩ imageRect`) and
 * `[0, naturalWidth] × [0, naturalHeight]`.
 *
 * Uses epsilon-stabilized `floor` for min edges and `ceil` for max edges so
 * boundary pixels are not clipped off and exact integer boundaries do not drift
 * under floating-point division.
 *
 * Returns `null` if the selection does not intersect the visible image area or is
 * smaller than the configured minimum viewport / natural pixel thresholds.
 */
export function viewportSelectionToCropRect(
  startViewport: Point,
  endViewport: Point,
  imageSize: Size,
  viewportSize: Size,
  transform: ViewerTransform,
  minSelectionPx?: number | SelectionThresholds,
): CropRect | null {
  if (
    !isValidPoint(startViewport) ||
    !isValidPoint(endViewport) ||
    !isValidSize(imageSize) ||
    !isValidSize(viewportSize) ||
    !Number.isFinite(transform.scale) ||
    transform.scale <= 0 ||
    !Number.isFinite(transform.panX) ||
    !Number.isFinite(transform.panY)
  ) {
    return null;
  }

  const naturalWidth = Math.round(imageSize.width);
  const naturalHeight = Math.round(imageSize.height);
  if (!(naturalWidth > 0 && naturalHeight > 0)) {
    return null;
  }

  const { minViewportPx, minNaturalPx } = resolveSelectionThresholds(minSelectionPx);
  const normalized = normalizeRect(startViewport, endViewport);
  const intersected = clampViewportRectToImage(normalized, imageSize, viewportSize, transform);
  if (!intersected) {
    return null;
  }

  if (
    !(intersected.width >= minViewportPx - COORD_EPS && intersected.height >= minViewportPx - COORD_EPS)
  ) {
    return null;
  }

  const imageRect = getImageRectInViewport(imageSize, viewportSize, transform);
  const crop = viewportRectToNaturalCrop(
    intersected,
    imageRect,
    transform.scale,
    naturalWidth,
    naturalHeight,
  );
  if (!crop || !(crop.width >= minNaturalPx && crop.height >= minNaturalPx)) {
    return null;
  }

  return crop;
}

/**
 * Projects a natural-pixel `CropRect` back into viewport CSS coordinates so a
 * committed selection marquee stays locked to the exact image region across
 * subsequent zooms, pans, and viewport resizes.
 */
export function cropRectToViewportRect(
  crop: CropRect,
  imageSize: Size,
  viewportSize: Size,
  transform: ViewerTransform,
): Rect {
  if (
    !Number.isFinite(crop.x) ||
    !Number.isFinite(crop.y) ||
    !Number.isFinite(crop.width) ||
    !Number.isFinite(crop.height)
  ) {
    return { left: 0, top: 0, width: 0, height: 0 };
  }
  const imageRect = getImageRectInViewport(imageSize, viewportSize, transform);
  const safeScale = Number.isFinite(transform.scale) && transform.scale > 0 ? transform.scale : 0;
  return {
    left: normalizeZero(imageRect.left + crop.x * safeScale),
    top: normalizeZero(imageRect.top + crop.y * safeScale),
    width: normalizeZero(crop.width * safeScale),
    height: normalizeZero(crop.height * safeScale),
  };
}

/** Clamps a `CropRect` to integer natural image bounds, returning `null` if empty. */
export function clampCropRect(crop: CropRect, imageSize: Size): CropRect | null {
  if (!isValidSize(imageSize)) return null;
  const maxW = Math.round(imageSize.width);
  const maxH = Math.round(imageSize.height);
  if (
    !Number.isFinite(crop.x) ||
    !Number.isFinite(crop.y) ||
    !Number.isFinite(crop.width) ||
    !Number.isFinite(crop.height)
  ) {
    return null;
  }
  const x1 = clampInt(Math.floor(crop.x), 0, maxW);
  const y1 = clampInt(Math.floor(crop.y), 0, maxH);
  const x2 = clampInt(Math.ceil(crop.x + crop.width), 0, maxW);
  const y2 = clampInt(Math.ceil(crop.y + crop.height), 0, maxH);
  const width = x2 - x1;
  const height = y2 - y1;
  if (width < 1 || height < 1) return null;
  return { x: x1, y: y1, width, height };
}

/** Nudges a `CropRect` by `(deltaX, deltaY)` natural pixels while keeping its size inside the image. */
export function nudgeCropRect(
  crop: CropRect,
  deltaX: number,
  deltaY: number,
  imageSize: Size,
): CropRect {
  const maxW = Math.max(1, Math.round(imageSize.width));
  const maxH = Math.max(1, Math.round(imageSize.height));
  const width = clampInt(Math.round(crop.width), 1, maxW);
  const height = clampInt(Math.round(crop.height), 1, maxH);
  const dx = Number.isFinite(deltaX) ? Math.trunc(deltaX) : 0;
  const dy = Number.isFinite(deltaY) ? Math.trunc(deltaY) : 0;
  const x = clampInt(Math.round(crop.x) + dx, 0, maxW - width);
  const y = clampInt(Math.round(crop.y) + dy, 0, maxH - height);
  return { x, y, width, height };
}

/**
 * Converts a viewport CSS-pixel keyboard step (e.g. `16` CSS px) into a
 * non-zero integer natural-pixel step, preserving sign and guaranteeing at
 * least `±1` whenever `viewportDeltaPx !== 0` and `scale > 0`.
 */
export function viewportDeltaToNaturalDelta(viewportDeltaPx: number, scale: number): number {
  if (
    !Number.isFinite(viewportDeltaPx) ||
    viewportDeltaPx === 0 ||
    !Number.isFinite(scale) ||
    scale <= 0
  ) {
    return 0;
  }
  const raw = Math.abs(viewportDeltaPx) / scale;
  if (!Number.isFinite(raw)) {
    return 0;
  }
  const magnitude = Math.max(1, Math.round(raw));
  return normalizeZero(viewportDeltaPx > 0 ? magnitude : -magnitude);
}

/**
 * Creates a centered initial `CropRect` inside the currently visible portion of
 * the image for keyboard-only region selection.
 *
 * Defaults to `fraction = 0.5` of the visible natural image width/height,
 * respecting `DEFAULT_MIN_SELECTION_NATURAL_PX` and clamped cleanly to
 * `getVisibleCropBounds(imageSize, viewportSize, transform)`.
 * Returns `null` if no visible region meets `DEFAULT_MIN_SELECTION_NATURAL_PX`.
 */
export function createKeyboardCropRect(
  imageSize: Size,
  viewportSize: Size,
  transform: ViewerTransform,
  fraction = 0.5,
): CropRect | null {
  const visible = getVisibleCropBounds(imageSize, viewportSize, transform);
  if (!visible) {
    return null;
  }
  if (
    visible.width < DEFAULT_MIN_SELECTION_NATURAL_PX ||
    visible.height < DEFAULT_MIN_SELECTION_NATURAL_PX
  ) {
    return null;
  }

  const safeFraction =
    Number.isFinite(fraction) && fraction > 0 ? Math.min(1, fraction) : 0.5;
  const width = clampInt(
    Math.round(visible.width * safeFraction),
    DEFAULT_MIN_SELECTION_NATURAL_PX,
    visible.width,
  );
  const height = clampInt(
    Math.round(visible.height * safeFraction),
    DEFAULT_MIN_SELECTION_NATURAL_PX,
    visible.height,
  );
  const x = clampInt(
    visible.x + Math.floor((visible.width - width) / 2),
    visible.x,
    visible.x + visible.width - width,
  );
  const y = clampInt(
    visible.y + Math.floor((visible.height - height) / 2),
    visible.y,
    visible.y + visible.height - height,
  );
  return { x, y, width, height };
}

/**
 * Moves a `CropRect` by `(dx, dy)` natural pixels while preserving its width
 * and height (clamped to `bounds` dimensions if larger), keeping the resulting
 * rectangle strictly inside `bounds`.
 */
export function moveCropRectWithinBounds(
  crop: CropRect,
  dx: number,
  dy: number,
  bounds: CropRect,
): CropRect {
  const boundsX = Number.isFinite(bounds.x) ? Math.round(bounds.x) : 0;
  const boundsY = Number.isFinite(bounds.y) ? Math.round(bounds.y) : 0;
  const boundsW = Math.max(1, Number.isFinite(bounds.width) ? Math.round(bounds.width) : 1);
  const boundsH = Math.max(1, Number.isFinite(bounds.height) ? Math.round(bounds.height) : 1);

  const width = clampInt(Number.isFinite(crop.width) ? Math.round(crop.width) : 1, 1, boundsW);
  const height = clampInt(Number.isFinite(crop.height) ? Math.round(crop.height) : 1, 1, boundsH);
  const stepX = Number.isFinite(dx) ? Math.round(dx) : 0;
  const stepY = Number.isFinite(dy) ? Math.round(dy) : 0;
  const baseX = Number.isFinite(crop.x) ? Math.round(crop.x) : boundsX;
  const baseY = Number.isFinite(crop.y) ? Math.round(crop.y) : boundsY;

  const x = clampInt(baseX + stepX, boundsX, boundsX + boundsW - width);
  const y = clampInt(baseY + stepY, boundsY, boundsY + boundsH - height);
  return { x, y, width, height };
}

/**
 * Resizes a `CropRect` from its right and bottom edges by `(dWidth, dHeight)`
 * natural pixels, clamping strictly inside `bounds` and enforcing `>= minSize`
 * (capped by `bounds` width/height).
 */
export function resizeCropRectWithinBounds(
  crop: CropRect,
  dWidth: number,
  dHeight: number,
  bounds: CropRect,
  minSize = DEFAULT_MIN_SELECTION_NATURAL_PX,
): CropRect {
  const boundsX = Number.isFinite(bounds.x) ? Math.round(bounds.x) : 0;
  const boundsY = Number.isFinite(bounds.y) ? Math.round(bounds.y) : 0;
  const boundsW = Math.max(1, Number.isFinite(bounds.width) ? Math.round(bounds.width) : 1);
  const boundsH = Math.max(1, Number.isFinite(bounds.height) ? Math.round(bounds.height) : 1);
  const boundsRight = boundsX + boundsW;
  const boundsBottom = boundsY + boundsH;

  const requestedMin =
    Number.isFinite(minSize) && minSize >= 1
      ? Math.trunc(minSize)
      : DEFAULT_MIN_SELECTION_NATURAL_PX;
  const minW = Math.min(requestedMin, boundsW);
  const minH = Math.min(requestedMin, boundsH);

  const baseX = Number.isFinite(crop.x) ? Math.round(crop.x) : boundsX;
  const baseY = Number.isFinite(crop.y) ? Math.round(crop.y) : boundsY;
  const x = clampInt(baseX, boundsX, boundsRight - minW);
  const y = clampInt(baseY, boundsY, boundsBottom - minH);

  const maxWidth = boundsRight - x;
  const maxHeight = boundsBottom - y;
  const baseW = Number.isFinite(crop.width) ? Math.round(crop.width) : minW;
  const baseH = Number.isFinite(crop.height) ? Math.round(crop.height) : minH;
  const stepW = Number.isFinite(dWidth) ? Math.round(dWidth) : 0;
  const stepH = Number.isFinite(dHeight) ? Math.round(dHeight) : 0;

  const width = clampInt(baseW + stepW, minW, maxWidth);
  const height = clampInt(baseH + stepH, minH, maxHeight);
  return { x, y, width, height };
}
