import { describe, expect, test } from "bun:test";
import {
  copyImageRegionAction,
  extractAndCopyOcrAction,
  fullImageCropRect,
  type ImageViewerActionDeps,
  renderCropToPngBase64,
  stripDataUrlPrefix,
} from "../src/image-viewer-actions";
import {
  canPan,
  canZoomIn,
  canZoomOut,
  clampCropRect,
  clampPan,
  clampScale,
  clampViewportRectToImage,
  computeActualScale,
  computeActualTransform,
  computeFitScale,
  computeResetTransform,
  computeWheelZoomScale,
  createKeyboardCropRect,
  type CropRect,
  cropRectToViewportRect,
  DEFAULT_MIN_SELECTION_NATURAL_PX,
  formatZoomPercent,
  getImageRectInViewport,
  getPanBounds,
  getVisibleCropBounds,
  getVisibleImageRectInViewport,
  getZoomBounds,
  getZoomPercent,
  imagePointToViewportPoint,
  MAX_ZOOM_RATIO,
  MIN_ZOOM_RATIO,
  moveCropRectWithinBounds,
  normalizeRect,
  nudgeCropRect,
  panByDelta,
  reconcileTransformOnResize,
  resizeCropRectWithinBounds,
  type Size,
  stepZoomIn,
  stepZoomOut,
  viewportDeltaToNaturalDelta,
  viewportPointToImagePoint,
  viewportSelectionToCropRect,
  type ViewerTransform,
  zoomAroundViewportCenter,
  zoomAtViewportPoint,
} from "../src/image-viewer-math";

const MOCK_IMAGE_SOURCE = { naturalWidth: 1600, naturalHeight: 1200 } as unknown as CanvasImageSource;

async function withNoNetworkGuarantee<T>(fn: () => Promise<T>): Promise<T> {
  const originalFetch = globalThis.fetch;
  let fetchCalls = 0;
  globalThis.fetch = ((..._args: Parameters<typeof fetch>) => {
    fetchCalls += 1;
    throw new Error("Unexpected network fetch call during local image viewer action");
  }) as typeof fetch;

  try {
    const result = await fn();
    expect(fetchCalls).toBe(0);
    return result;
  } finally {
    globalThis.fetch = originalFetch;
  }
}

describe("ImageViewer Math — Scale, Fit, Actual (HiDPI), Bounds & Steps", () => {
  test("computeActualScale handles 1x, 2x Retina, 3x displays and invalid DPR values", () => {
    expect(computeActualScale(1)).toBe(1);
    expect(computeActualScale(2)).toBe(0.5);
    expect(computeActualScale(3)).toBeCloseTo(1 / 3, 10);
    expect(computeActualScale(0)).toBe(1);
    expect(computeActualScale(-2)).toBe(1);
    expect(computeActualScale(0.5)).toBe(1);
    expect(computeActualScale(Number.NaN)).toBe(1);
    expect(computeActualScale(Number.POSITIVE_INFINITY)).toBe(1);
  });

  test("computeFitScale fits large images and never upscales small images above Actual size", () => {
    const viewport: Size = { width: 800, height: 600 };

    // Large image on 1x display (no padding): 1600x1200 -> 0.5 (50%)
    expect(computeFitScale({ width: 1600, height: 1200 }, viewport, 0, 1)).toBe(0.5);

    // Large image on 1x display with 16px per-side padding: avail 768x568 -> min(768/1600, 568/1200)
    expect(computeFitScale({ width: 1600, height: 1200 }, viewport, 16, 1)).toBeCloseTo(
      568 / 1200,
      10,
    );

    // Large image on 2x Retina (actualScale = 0.5): 1600x1200 occupies 800x600 CSS px -> fits at 100% Actual
    const retinaActual = computeActualScale(2);
    const retinaFit = computeFitScale({ width: 1600, height: 1200 }, viewport, 0, retinaActual);
    expect(retinaFit).toBe(0.5);
    expect(formatZoomPercent(retinaFit, retinaActual)).toBe("100%");

    // 4000x3000 on 2x Retina: needs 0.2 CSS scale (40% of 0.5 actualScale)
    const hugeRetinaFit = computeFitScale({ width: 4000, height: 3000 }, viewport, 0, retinaActual);
    expect(hugeRetinaFit).toBeCloseTo(0.2, 10);
    expect(formatZoomPercent(hugeRetinaFit, retinaActual)).toBe("40%");

    // Small image (200x150) should NOT upscale above Actual on either 1x or 2x Retina
    expect(computeFitScale({ width: 200, height: 150 }, viewport, 0, 1)).toBe(1);
    expect(computeFitScale({ width: 200, height: 150 }, viewport, 0, retinaActual)).toBe(0.5);

    // Degenerate zero dimensions safely fall back to actualScale
    expect(computeFitScale({ width: 0, height: 600 }, viewport, 16, retinaActual)).toBe(0.5);
    expect(computeFitScale({ width: 800, height: 600 }, { width: 0, height: 0 }, 16, 1)).toBe(1);
  });

  test("formatZoomPercent, getZoomPercent, bounds, clamping, and discrete zoom steps", () => {
    const actual1x = computeActualScale(1);
    const actual2x = computeActualScale(2);

    expect(getZoomPercent(1, actual1x)).toBe(100);
    expect(formatZoomPercent(1, actual1x)).toBe("100%");
    expect(getZoomPercent(0.5, actual2x)).toBe(100);
    expect(formatZoomPercent(0.5, actual2x)).toBe("100%");
    expect(formatZoomPercent(1.25, actual2x)).toBe("250%");
    expect(formatZoomPercent(0.001, actual1x)).toBe("1%");

    // Standard image bounds
    const bounds = getZoomBounds({ width: 1600, height: 1200 }, { width: 800, height: 600 }, actual1x, 0);
    expect(bounds.fitScale).toBe(0.5);
    expect(bounds.minScale).toBe(MIN_ZOOM_RATIO);
    expect(bounds.maxScale).toBe(MAX_ZOOM_RATIO);

    // Ultra-large image (20000x10000): minScale drops to fitScale (0.04) so full fit stays legal
    const ultraBounds = getZoomBounds(
      { width: 20000, height: 10000 },
      { width: 800, height: 600 },
      actual1x,
      0,
    );
    expect(ultraBounds.fitScale).toBeCloseTo(0.04, 10);
    expect(ultraBounds.minScale).toBeCloseTo(0.04, 10);
    expect(canZoomOut(ultraBounds.fitScale, ultraBounds.minScale)).toBe(false);
    expect(canZoomIn(ultraBounds.fitScale, ultraBounds.maxScale)).toBe(true);

    // Clamping & availability predicates
    expect(clampScale(99, bounds.minScale, bounds.maxScale)).toBe(bounds.maxScale);
    expect(clampScale(0.001, bounds.minScale, bounds.maxScale)).toBe(bounds.minScale);
    expect(clampScale(Number.NaN, bounds.minScale, bounds.maxScale)).toBe(bounds.minScale);
    expect(canZoomIn(bounds.maxScale, bounds.maxScale)).toBe(false);
    expect(canZoomOut(bounds.minScale, bounds.minScale)).toBe(false);

    // Discrete step zoom on 1x
    expect(stepZoomIn(1, actual1x)).toBe(1.25);
    expect(stepZoomIn(1.000001, actual1x)).toBe(1.25);
    expect(stepZoomOut(1, actual1x)).toBe(0.75);
    expect(stepZoomOut(0.999999, actual1x)).toBe(0.75);
    expect(stepZoomIn(16, actual1x)).toBe(16);
    expect(stepZoomOut(0.1, actual1x)).toBe(0.1);

    // Discrete step zoom on 2x Retina (Actual = 0.5 -> + steps to 0.625 = 125%, - steps to 0.375 = 75%)
    expect(stepZoomIn(0.5, actual2x)).toBeCloseTo(0.625, 10);
    expect(formatZoomPercent(stepZoomIn(0.5, actual2x), actual2x)).toBe("125%");
    expect(stepZoomOut(0.5, actual2x)).toBeCloseTo(0.375, 10);
    expect(formatZoomPercent(stepZoomOut(0.5, actual2x), actual2x)).toBe("75%");

    // Stepping up and down from an ultra-large image's sub-10% Fit scale
    expect(stepZoomIn(ultraBounds.fitScale, actual1x, ultraBounds.minScale, ultraBounds.maxScale)).toBe(0.1);
    expect(stepZoomOut(0.1, actual1x, ultraBounds.minScale, ultraBounds.maxScale)).toBeCloseTo(
      ultraBounds.fitScale,
      10,
    );
  });

  test("computeWheelZoomScale scales multiplicatively and respects bounds", () => {
    const zoomedIn = computeWheelZoomScale(1, -100, 0.1, 16);
    expect(zoomedIn).toBeGreaterThan(1);
    const zoomedBack = computeWheelZoomScale(zoomedIn, 100, 0.1, 16);
    expect(zoomedBack).toBeCloseTo(1, 10);

    expect(computeWheelZoomScale(1, 0, 0.1, 16)).toBe(1);
    expect(computeWheelZoomScale(15, -5000, 0.1, 16)).toBe(16);
    expect(computeWheelZoomScale(0.12, 5000, 0.1, 16)).toBe(0.1);
  });

  test("reset, actual, and resize reconciliation keep transforms valid across resizes and DPR shifts", () => {
    const img: Size = { width: 1600, height: 1200 };
    const vp: Size = { width: 800, height: 600 };

    const reset = computeResetTransform(img, vp, 1, 0);
    expect(reset).toEqual({ scale: 0.5, panX: 0, panY: 0, mode: "fit" });

    const actual2x = computeActualTransform(0.5);
    expect(actual2x).toEqual({ scale: 0.5, panX: 0, panY: 0, mode: "actual" });

    // Resizing viewport while in Fit mode updates fit scale automatically
    const resizedFit = reconcileTransformOnResize(reset, img, { width: 400, height: 300 }, 1, 0);
    expect(resizedFit).toEqual({ scale: 0.25, panX: 0, panY: 0, mode: "fit" });

    // Moving window from 1x to 2x Retina while in Actual mode adjusts scale to 0.5 and clamps pan
    const pannedActual: ViewerTransform = { scale: 1, panX: 350, panY: 250, mode: "actual" };
    const movedToRetina = reconcileTransformOnResize(pannedActual, img, vp, 0.5, 0);
    expect(movedToRetina).toEqual({ scale: 0.5, panX: 0, panY: 0, mode: "actual" });

    // Growing viewport while in custom zoom clamps excessive pan cleanly
    const customPanned: ViewerTransform = { scale: 2, panX: 1100, panY: -800, mode: "custom" };
    const reconciledCustom = reconcileTransformOnResize(
      customPanned,
      img,
      { width: 1200, height: 900 },
      1,
      0,
    );
    // Displayed is 3200x2400 -> maxPanX = (3200 - 1200)/2 = 1000, maxPanY = (2400 - 900)/2 = 750
    expect(reconciledCustom).toEqual({ scale: 2, panX: 1000, panY: -750, mode: "custom" });
  });
});

describe("ImageViewer Math — Pan Clamping & Cursor-Anchored Zoom", () => {
  test("clampPan centers smaller axes and bounds larger axes so every corner is inspectable", () => {
    const viewport: Size = { width: 800, height: 600 };

    // Smaller than viewport on both axes -> pan strictly 0
    expect(getPanBounds({ width: 400, height: 300 }, viewport, 1)).toEqual({
      maxPanX: 0,
      maxPanY: 0,
    });
    expect(canPan({ width: 400, height: 300 }, viewport, 1)).toBe(false);
    expect(clampPan({ x: 120, y: -90 }, { width: 400, height: 300 }, viewport, 1)).toEqual({
      x: 0,
      y: 0,
    });

    // Wide panorama (2000x400 at scale 1): X pans in [-600, 600], Y stays 0
    expect(getPanBounds({ width: 2000, height: 400 }, viewport, 1)).toEqual({
      maxPanX: 600,
      maxPanY: 0,
    });
    expect(canPan({ width: 2000, height: 400 }, viewport, 1)).toBe(true);
    expect(clampPan({ x: 999, y: -50 }, { width: 2000, height: 400 }, viewport, 1)).toEqual({
      x: 600,
      y: 0,
    });

    // Larger on both axes: 1600x1200 at scale 1 -> maxPanX = 400, maxPanY = 300
    const img: Size = { width: 1600, height: 1200 };
    expect(clampPan({ x: 500, y: -500 }, img, viewport, 1)).toEqual({ x: 400, y: -300 });

    // Top-left corner sits at viewport (0, 0) when panned to (+maxPanX, +maxPanY)
    const topLeftRect = getImageRectInViewport(img, viewport, {
      scale: 1,
      panX: 400,
      panY: 300,
      mode: "actual",
    });
    expect(topLeftRect.left).toBe(0);
    expect(topLeftRect.top).toBe(0);

    // Bottom-right corner sits at viewport (800, 600) when panned to (-maxPanX, -maxPanY)
    const bottomRightRect = getImageRectInViewport(img, viewport, {
      scale: 1,
      panX: -400,
      panY: -300,
      mode: "actual",
    });
    expect(bottomRightRect.left + bottomRightRect.width).toBe(800);
    expect(bottomRightRect.top + bottomRightRect.height).toBe(600);

    // panByDelta accumulates and clamps while preserving scale & mode
    const afterPan = panByDelta(
      { scale: 1, panX: 350, panY: -250, mode: "actual" },
      100,
      -100,
      img,
      viewport,
    );
    expect(afterPan).toEqual({ scale: 1, panX: 400, panY: -300, mode: "actual" });
  });

  test("zoomAtViewportPoint keeps the image point under the cursor stationary when unclamped", () => {
    const img: Size = { width: 1600, height: 1200 };
    const vp: Size = { width: 800, height: 600 };
    const cursor = { x: 615, y: 185 };

    // Start panned at 150% zoom
    const initial: ViewerTransform = { scale: 1.5, panX: -120, panY: 80, mode: "custom" };
    const imageBefore = viewportPointToImagePoint(cursor, img, vp, initial);

    // Zoom in to 350%
    const zoomedIn = zoomAtViewportPoint(initial, 3.5, cursor, img, vp, 1, 0);
    const imageAfterIn = viewportPointToImagePoint(cursor, img, vp, zoomedIn);
    expect(imageAfterIn.x).toBeCloseTo(imageBefore.x, 8);
    expect(imageAfterIn.y).toBeCloseTo(imageBefore.y, 8);

    const projectedCursor = imagePointToViewportPoint(imageBefore, img, vp, zoomedIn);
    expect(projectedCursor.x).toBeCloseTo(cursor.x, 8);
    expect(projectedCursor.y).toBeCloseTo(cursor.y, 8);

    // Zoom out to 200% around another cursor point
    const cursor2 = { x: 220, y: 470 };
    const imageBeforeOut = viewportPointToImagePoint(cursor2, img, vp, zoomedIn);
    const zoomedOut = zoomAtViewportPoint(zoomedIn, 2.0, cursor2, img, vp, 1, 0);
    const imageAfterOut = viewportPointToImagePoint(cursor2, img, vp, zoomedOut);
    expect(imageAfterOut.x).toBeCloseTo(imageBeforeOut.x, 8);
    expect(imageAfterOut.y).toBeCloseTo(imageBeforeOut.y, 8);

    // Retina (DPR=2, actualScale = 0.5): zoom from 200% (scale=1.0) to 400% (scale=2.0)
    const retinaInitial: ViewerTransform = { scale: 1.0, panX: 50, panY: -40, mode: "custom" };
    const retinaImgBefore = viewportPointToImagePoint(cursor, img, vp, retinaInitial);
    const retinaAfter = zoomAtViewportPoint(retinaInitial, 2.0, cursor, img, vp, 0.5, 0);
    const retinaImgAfter = viewportPointToImagePoint(cursor, img, vp, retinaAfter);
    expect(retinaImgAfter.x).toBeCloseTo(retinaImgBefore.x, 8);
    expect(retinaImgAfter.y).toBeCloseTo(retinaImgBefore.y, 8);
  });

  test("zoomAtViewportPoint clamps pan cleanly near edges and re-centers when image fits", () => {
    const img: Size = { width: 1600, height: 1200 };
    const vp: Size = { width: 800, height: 600 };

    // Panned all the way to the top-left corner at 200% (displayed 3200x2400 -> maxPan = 1200, 900)
    const atCorner: ViewerTransform = { scale: 2, panX: 1200, panY: 900, mode: "custom" };

    // Zooming out to 100% anchored near bottom-right clamps within new bounds [-400, 400] x [-300, 300]
    const zoomedOut = zoomAtViewportPoint(atCorner, 1, { x: 750, y: 550 }, img, vp, 1, 0);
    expect(Math.abs(zoomedOut.panX)).toBeLessThanOrEqual(400);
    expect(Math.abs(zoomedOut.panY)).toBeLessThanOrEqual(300);

    // Zooming all the way down to 50% (fits 800x600 exactly) re-centers pan to (0, 0)
    const fitted = zoomAtViewportPoint(zoomedOut, 0.5, { x: 100, y: 100 }, img, vp, 1, 0);
    expect(fitted.panX).toBe(0);
    expect(fitted.panY).toBe(0);

    // Zooming past maxScale while already at maxScale does NOT jump/drift pan
    const atMax: ViewerTransform = { scale: 16, panX: -1200, panY: 850, mode: "custom" };
    const overMax = zoomAtViewportPoint(atMax, 32, { x: 100, y: 100 }, img, vp, 1, 0);
    expect(overMax).toEqual(atMax);

    // zoomAroundViewportCenter keeps the viewport center's natural pixel anchored
    const panned: ViewerTransform = { scale: 2, panX: -240, panY: 160, mode: "custom" };
    const center = { x: vp.width / 2, y: vp.height / 2 };
    const centerImgBefore = viewportPointToImagePoint(center, img, vp, panned);
    const centerZoomed = zoomAroundViewportCenter(panned, 4, img, vp, 1, 0);
    const centerImgAfter = viewportPointToImagePoint(center, img, vp, centerZoomed);
    expect(centerImgAfter.x).toBeCloseTo(centerImgBefore.x, 8);
    expect(centerImgAfter.y).toBeCloseTo(centerImgBefore.y, 8);
  });
});

describe("ImageViewer Math — Coordinate Mapping & Region Selection", () => {
  test("viewport <-> natural image point transforms round-trip across Fit, Actual (1x/2x), zoomed & panned", () => {
    const img: Size = { width: 1600, height: 1200 };
    const vp: Size = { width: 900, height: 600 };

    const scenarios: { name: string; transform: ViewerTransform }[] = [
      { name: "Fit (pillarboxed)", transform: computeResetTransform(img, vp, 1, 0) },
      { name: "Actual DPR=1", transform: computeActualTransform(1) },
      { name: "Actual DPR=2 Retina", transform: computeActualTransform(0.5) },
      { name: "Zoomed 300% + positive pan", transform: { scale: 3, panX: 420, panY: 310, mode: "custom" } },
      { name: "Zoomed 300% + negative pan", transform: { scale: 3, panX: -510, panY: -280, mode: "custom" } },
      { name: "Zoomed out 50% DPR=2", transform: { scale: 0.25, panX: 0, panY: 0, mode: "custom" } },
    ];

    const sampleImagePoints = [
      { x: 0, y: 0 },
      { x: 800, y: 600 },
      { x: 1599, y: 1199 },
      { x: 325.5, y: 912.25 },
    ];

    for (const scenario of scenarios) {
      for (const pt of sampleImagePoints) {
        const vpPt = imagePointToViewportPoint(pt, img, vp, scenario.transform);
        const back = viewportPointToImagePoint(vpPt, img, vp, scenario.transform);
        expect(back.x).toBeCloseTo(pt.x, 8);
        expect(back.y).toBeCloseTo(pt.y, 8);
      }
    }

    // Verify clamp option on out-of-bounds viewport point
    const fitTransform = computeResetTransform(img, vp, 1, 0);
    expect(viewportPointToImagePoint({ x: -100, y: 900 }, img, vp, fitTransform, true)).toEqual({
      x: 0,
      y: 1200,
    });
  });

  test("normalizeRect and viewportSelectionToCropRect handle all 4 drag quadrants identically", () => {
    const img: Size = { width: 1600, height: 1200 };
    const vp: Size = { width: 800, height: 600 };
    const transform: ViewerTransform = { scale: 0.5, panX: 0, panY: 0, mode: "fit" };

    // Viewport (100, 50) -> (300, 200) at scale 0.5 maps to natural (200, 100) -> (600, 400)
    const expectedCrop: CropRect = { x: 200, y: 100, width: 400, height: 300 };

    // TL -> BR
    expect(
      viewportSelectionToCropRect({ x: 100, y: 50 }, { x: 300, y: 200 }, img, vp, transform),
    ).toEqual(expectedCrop);
    // BR -> TL
    expect(
      viewportSelectionToCropRect({ x: 300, y: 200 }, { x: 100, y: 50 }, img, vp, transform),
    ).toEqual(expectedCrop);
    // TR -> BL
    expect(
      viewportSelectionToCropRect({ x: 300, y: 50 }, { x: 100, y: 200 }, img, vp, transform),
    ).toEqual(expectedCrop);
    // BL -> TR
    expect(
      viewportSelectionToCropRect({ x: 100, y: 200 }, { x: 300, y: 50 }, img, vp, transform),
    ).toEqual(expectedCrop);

    // Verify normalizeRect directly on BR -> TL
    expect(normalizeRect({ x: 300, y: 200 }, { x: 100, y: 50 })).toEqual({
      left: 100,
      top: 50,
      width: 200,
      height: 150,
    });
  });

  test("viewportSelectionToCropRect works accurately under 300% zoom + pan, Retina 2x, and awkward scales", () => {
    const img: Size = { width: 1600, height: 1200 };
    const vp: Size = { width: 800, height: 600 };

    // 300% zoom on 1x with pan (+150, -90)
    // imageRect.left = 400 + 150 - 2400 = -1850; imageRect.top = 300 - 90 - 1800 = -1590
    const zoomedPanned: ViewerTransform = { scale: 3, panX: 150, panY: -90, mode: "custom" };
    // Viewport (250, 210) -> (550, 450)
    // natLeft = (250 - (-1850)) / 3 = 2100 / 3 = 700
    // natTop  = (210 - (-1590)) / 3 = 1800 / 3 = 600
    // natRight = (550 + 1850) / 3 = 800
    // natBottom = (450 + 1590) / 3 = 680
    expect(
      viewportSelectionToCropRect({ x: 250, y: 210 }, { x: 550, y: 450 }, img, vp, zoomedPanned),
    ).toEqual({ x: 700, y: 600, width: 100, height: 80 });

    // Retina DPR=2 at Actual (scale = 0.5) and zoomed out 50% (scale = 0.25)
    // At scale = 0.25: displayed 400x300 centered in 800x600 -> imageRect = (200, 150, 400, 300)
    const retinaZoomedOut: ViewerTransform = { scale: 0.25, panX: 0, panY: 0, mode: "custom" };
    expect(
      viewportSelectionToCropRect({ x: 250, y: 175 }, { x: 350, y: 275 }, img, vp, retinaZoomedOut),
    ).toEqual({ x: 200, y: 100, width: 400, height: 400 });

    // Awkward floating-point scale (0.3) on exact integer boundaries does NOT suffer off-by-one drift
    const scale03: ViewerTransform = { scale: 0.3, panX: 0, panY: 0, mode: "custom" };
    const startPt = imagePointToViewportPoint({ x: 200, y: 100 }, img, vp, scale03);
    const endPt = imagePointToViewportPoint({ x: 1000, y: 700 }, img, vp, scale03);
    expect(viewportSelectionToCropRect(startPt, endPt, img, vp, scale03)).toEqual({
      x: 200,
      y: 100,
      width: 800,
      height: 600,
    });

    // Sub-pixel edges round outward (floor min, ceil max) so partial edge pixels are never clipped.
    // Pick natural coordinates inside the visible viewport at 400% zoom (centered around 800, 600).
    const scale4: ViewerTransform = { scale: 4, panX: 0, panY: 0, mode: "custom" };
    const subStart = imagePointToViewportPoint({ x: 710.7, y: 550.6 }, img, vp, scale4);
    const subEnd = imagePointToViewportPoint({ x: 720.2, y: 560.3 }, img, vp, scale4);
    expect(viewportSelectionToCropRect(subStart, subEnd, img, vp, scale4)).toEqual({
      x: 710,
      y: 550,
      width: 11,
      height: 11,
    });
  });

  test("viewportSelectionToCropRect clamps out-of-bounds drags and rejects empty/tiny drags", () => {
    const img: Size = { width: 800, height: 600 };
    const vp: Size = { width: 1000, height: 800 };
    // Centered at scale 0.5 -> displayed 400x300 at (300, 250) -> (700, 550)
    const transform: ViewerTransform = { scale: 0.5, panX: 0, panY: 0, mode: "custom" };

    // Drag starts outside top-left of image (50, 50) and ends inside at (400, 350)
    // Intersects image at (300, 250) -> (400, 350), natural (0, 0) -> (200, 200)
    expect(
      viewportSelectionToCropRect({ x: 50, y: 50 }, { x: 400, y: 350 }, img, vp, transform),
    ).toEqual({ x: 0, y: 0, width: 200, height: 200 });

    // Drag wraps entire image from way outside -> clamps exactly to full natural bounds
    expect(
      viewportSelectionToCropRect({ x: -50, y: -50 }, { x: 1200, y: 900 }, img, vp, transform),
    ).toEqual({ x: 0, y: 0, width: 800, height: 600 });

    // Selection completely outside image -> null
    expect(
      viewportSelectionToCropRect({ x: 10, y: 10 }, { x: 250, y: 200 }, img, vp, transform),
    ).toBeNull();
    expect(clampViewportRectToImage({ left: 10, top: 10, width: 100, height: 100 }, img, vp, transform)).toBeNull();

    // Drag mostly outside with only 2px overlap onto image edge (< 4px viewport threshold) -> null
    expect(
      viewportSelectionToCropRect({ x: 100, y: 300 }, { x: 302, y: 400 }, img, vp, transform),
    ).toBeNull();

    // Tiny click/jitter drag (3x3 viewport px < 4px default) -> null
    expect(
      viewportSelectionToCropRect({ x: 400, y: 350 }, { x: 403, y: 353 }, img, vp, transform),
    ).toBeNull();

    // High zoom (16x): dragging 6.4 viewport px inside a single visible natural pixel (< 2 natural px) -> null
    const highZoom: ViewerTransform = { scale: 16, panX: 0, panY: 0, mode: "custom" };
    const p1 = imagePointToViewportPoint({ x: 400.1, y: 300.1 }, img, vp, highZoom);
    const p2 = imagePointToViewportPoint({ x: 400.5, y: 300.5 }, img, vp, highZoom); // 6.4 viewport px, 1 natural px
    expect(clampViewportRectToImage(normalizeRect(p1, p2), img, vp, highZoom)?.width).toBeCloseTo(6.4, 6);
    expect(viewportSelectionToCropRect(p1, p2, img, vp, highZoom)).toBeNull();
  });

  test("Issue 4 regression: dragging beyond the viewport clamps to visible bounds and excludes hidden pixels", () => {
    // Astra exact scenario: 1600x1200 at Actual size (scale 1) inside an 800x500 viewport.
    // imageRect = (-400, -350, 1600, 1200); visible natural pixels = x:[400..1200], y:[350..850].
    const img: Size = { width: 1600, height: 1200 };
    const vp: Size = { width: 800, height: 500 };
    const actual: ViewerTransform = computeActualTransform(1);

    // Top overflow: drag 60 CSS px above viewport (y = -60 to y = 120) -> MUST clamp top to y = 0 (natural y = 350)
    expect(
      clampViewportRectToImage({ left: 100, top: -60, width: 200, height: 180 }, img, vp, actual),
    ).toEqual({ left: 100, top: 0, width: 200, height: 120 });

    const topOverflowCrop = viewportSelectionToCropRect(
      { x: 100, y: -60 },
      { x: 300, y: 120 },
      img,
      vp,
      actual,
    );
    expect(topOverflowCrop).toEqual({ x: 500, y: 350, width: 200, height: 120 });
    // Identical in reverse drag direction and identical to dragging cleanly to y = 0
    expect(
      viewportSelectionToCropRect({ x: 300, y: 120 }, { x: 100, y: -60 }, img, vp, actual),
    ).toEqual(topOverflowCrop);
    expect(
      viewportSelectionToCropRect({ x: 100, y: 0 }, { x: 300, y: 120 }, img, vp, actual),
    ).toEqual(topOverflowCrop);

    // Left overflow: drag 80 CSS px past left edge -> clamps left to viewport x = 0 (natural x = 400)
    expect(
      viewportSelectionToCropRect({ x: -80, y: 100 }, { x: 150, y: 260 }, img, vp, actual),
    ).toEqual({ x: 400, y: 450, width: 150, height: 160 });

    // Right overflow: drag 90 CSS px past right edge -> clamps right to viewport x = 800 (natural x = 1200)
    expect(
      viewportSelectionToCropRect({ x: 640, y: 100 }, { x: 890, y: 260 }, img, vp, actual),
    ).toEqual({ x: 1040, y: 450, width: 160, height: 160 });

    // Bottom overflow: drag 75 CSS px past bottom edge -> clamps bottom to viewport y = 500 (natural y = 850)
    expect(
      viewportSelectionToCropRect({ x: 200, y: 380 }, { x: 420, y: 575 }, img, vp, actual),
    ).toEqual({ x: 600, y: 730, width: 220, height: 120 });

    // Overflowing all 4 edges simultaneously clamps strictly to visible crop bounds
    expect(
      viewportSelectionToCropRect({ x: -60, y: -60 }, { x: 860, y: 560 }, img, vp, actual),
    ).toEqual({ x: 400, y: 350, width: 800, height: 500 });

    // Drag completely inside off-viewport hidden pixels (inside imageRect, outside viewport) -> null
    expect(
      clampViewportRectToImage({ left: -200, top: -200, width: 150, height: 150 }, img, vp, actual),
    ).toBeNull();
    expect(
      viewportSelectionToCropRect({ x: -200, y: -200 }, { x: -50, y: -50 }, img, vp, actual),
    ).toBeNull();

    // Off-viewport drag with only 2 CSS px inside viewport (< 4px threshold) -> null
    expect(
      viewportSelectionToCropRect({ x: 100, y: -60 }, { x: 300, y: 2 }, img, vp, actual),
    ).toBeNull();

    // Retina DPR=2 Actual size (scale 0.5) on 2000x1600 inside 800x500 viewport:
    // displayed 1000x800 at (-100, -150) -> visible natural region is x:[200..1800], y:[300..1300].
    const retinaImg: Size = { width: 2000, height: 1600 };
    const retinaActual = computeActualTransform(computeActualScale(2));
    expect(
      viewportSelectionToCropRect({ x: 100, y: -60 }, { x: 300, y: 120 }, retinaImg, vp, retinaActual),
    ).toEqual({ x: 400, y: 300, width: 400, height: 240 });
  });

  test("getVisibleImageRectInViewport and getVisibleCropBounds report visible geometry accurately", () => {
    const img: Size = { width: 1600, height: 1200 };
    const vp: Size = { width: 800, height: 500 };

    // 1. Fit mode (entire image visible, pillarboxed inside 800x500 with 0 padding -> scale = 500/1200)
    const fit = computeResetTransform(img, vp, 1, 0);
    const fitImgRect = getImageRectInViewport(img, vp, fit);
    expect(getVisibleImageRectInViewport(img, vp, fit)).toEqual(fitImgRect);
    expect(getVisibleCropBounds(img, vp, fit)).toEqual({ x: 0, y: 0, width: 1600, height: 1200 });

    // 2. Actual size overflowing viewport on all sides
    const actual = computeActualTransform(1);
    expect(getVisibleImageRectInViewport(img, vp, actual)).toEqual({
      left: 0,
      top: 0,
      width: 800,
      height: 500,
    });
    expect(getVisibleCropBounds(img, vp, actual)).toEqual({
      x: 400,
      y: 350,
      width: 800,
      height: 500,
    });

    // 3. Partial overflow on one axis only (2000x400 panorama at scale 1 inside 800x600, panned -200)
    const pano: Size = { width: 2000, height: 400 };
    const vp600: Size = { width: 800, height: 600 };
    const pannedPano: ViewerTransform = { scale: 1, panX: -200, panY: 0, mode: "actual" };
    // imageRect = (-800, 100, 2000, 400) -> visible rect = (0, 100, 800, 400)
    expect(getVisibleImageRectInViewport(pano, vp600, pannedPano)).toEqual({
      left: 0,
      top: 100,
      width: 800,
      height: 400,
    });
    expect(getVisibleCropBounds(pano, vp600, pannedPano)).toEqual({
      x: 800,
      y: 0,
      width: 800,
      height: 400,
    });

    // 4. Zoomed 300% + panned with non-integer natural left/right edges (floor/ceil safely inside image)
    const zoomedPanned: ViewerTransform = { scale: 3, panX: 150, panY: -90, mode: "custom" };
    expect(getVisibleImageRectInViewport(img, vp600, zoomedPanned)).toEqual({
      left: 0,
      top: 0,
      width: 800,
      height: 600,
    });
    expect(getVisibleCropBounds(img, vp600, zoomedPanned)).toEqual({
      x: 616,
      y: 530,
      width: 268,
      height: 200,
    });

    // 5. Completely off-screen or invalid inputs -> null
    const offscreen: ViewerTransform = { scale: 1, panX: 5000, panY: 0, mode: "custom" };
    expect(getVisibleImageRectInViewport(img, vp, offscreen)).toBeNull();
    expect(getVisibleCropBounds(img, vp, offscreen)).toBeNull();
    expect(getVisibleImageRectInViewport({ width: 0, height: 100 }, vp, actual)).toBeNull();
    expect(getVisibleCropBounds(img, { width: 0, height: 500 }, actual)).toBeNull();
    expect(
      getVisibleCropBounds(img, vp, { scale: Number.NaN, panX: 0, panY: 0, mode: "custom" }),
    ).toBeNull();
  });

  test("cropRectToViewportRect keeps committed selection locked across subsequent zooms and pans", () => {
    const img: Size = { width: 1600, height: 1200 };
    const vp: Size = { width: 800, height: 600 };

    // 1. User selects a region while in Fit mode (scale 0.5)
    const fitTransform = computeResetTransform(img, vp, 1, 0);
    const committedCrop = viewportSelectionToCropRect(
      { x: 150, y: 100 },
      { x: 450, y: 350 },
      img,
      vp,
      fitTransform,
    );
    expect(committedCrop).toEqual({ x: 300, y: 200, width: 600, height: 500 });

    // 2. User zooms in to 300% around cursor and pans away
    const zoomed = zoomAtViewportPoint(fitTransform, 3, { x: 300, y: 225 }, img, vp, 1, 0);
    const zoomedAndPanned = panByDelta(zoomed, -180, 140, img, vp);

    // 3. Project the committed crop into the new viewport space
    const projected = cropRectToViewportRect(committedCrop!, img, vp, zoomedAndPanned);

    // 4. Verify the projected corners map back to the EXACT natural pixel boundaries
    const topLeftNatural = viewportPointToImagePoint(
      { x: projected.left, y: projected.top },
      img,
      vp,
      zoomedAndPanned,
    );
    const bottomRightNatural = viewportPointToImagePoint(
      { x: projected.left + projected.width, y: projected.top + projected.height },
      img,
      vp,
      zoomedAndPanned,
    );
    expect(topLeftNatural.x).toBeCloseTo(committedCrop!.x, 8);
    expect(topLeftNatural.y).toBeCloseTo(committedCrop!.y, 8);
    expect(bottomRightNatural.x).toBeCloseTo(committedCrop!.x + committedCrop!.width, 8);
    expect(bottomRightNatural.y).toBeCloseTo(committedCrop!.y + committedCrop!.height, 8);

    // 5. At 300% zoom the projected crop overflows the viewport, so re-selecting its corners
    // through viewportSelectionToCropRect clamps strictly to the visible viewport bounds.
    const clippedAt300 = viewportSelectionToCropRect(
      { x: projected.left, y: projected.top },
      { x: projected.left + projected.width, y: projected.top + projected.height },
      img,
      vp,
      zoomedAndPanned,
    );
    expect(clippedAt300).toEqual(getVisibleCropBounds(img, vp, zoomedAndPanned));

    // 6. When the projected crop remains inside the viewport (e.g. 75% zoom), it round-trips identically
    const zoomed75 = zoomAtViewportPoint(fitTransform, 0.75, { x: 300, y: 225 }, img, vp, 1, 0);
    const projectedInView = cropRectToViewportRect(committedCrop!, img, vp, zoomed75);
    expect(
      viewportSelectionToCropRect(
        { x: projectedInView.left, y: projectedInView.top },
        {
          x: projectedInView.left + projectedInView.width,
          y: projectedInView.top + projectedInView.height,
        },
        img,
        vp,
        zoomed75,
      ),
    ).toEqual(committedCrop);
  });

  test("Issue 7 keyboard selection helpers: create, move, resize, and CSS-to-natural step conversion", () => {
    const img: Size = { width: 1600, height: 1200 };
    const vp: Size = { width: 800, height: 500 };

    // 1. createKeyboardCropRect at Fit, Actual, and Zoomed+Panned
    const fitTransform = computeResetTransform(img, { width: 800, height: 600 }, 1, 0);
    expect(createKeyboardCropRect(img, { width: 800, height: 600 }, fitTransform)).toEqual({
      x: 400,
      y: 300,
      width: 800,
      height: 600,
    });

    // Actual size in smaller 800x500 viewport -> visible is x:[400..1200], y:[350..850]
    const actualTransform = computeActualTransform(1);
    const actualCrop = createKeyboardCropRect(img, vp, actualTransform);
    expect(actualCrop).toEqual({ x: 600, y: 475, width: 400, height: 250 });

    // Zoomed 300% + panned inside 800x600 -> visible is { x: 616, y: 530, width: 268, height: 200 }
    const zoomedPanned: ViewerTransform = { scale: 3, panX: 150, panY: -90, mode: "custom" };
    const zoomedCrop = createKeyboardCropRect(img, { width: 800, height: 600 }, zoomedPanned);
    expect(zoomedCrop).toEqual({ x: 683, y: 580, width: 134, height: 100 });

    // Custom fractions, clamping, minimum size, and invalid/too-small images
    expect(createKeyboardCropRect(img, vp, actualTransform, 0.25)).toEqual({
      x: 700,
      y: 537,
      width: 200,
      height: 125,
    });
    expect(createKeyboardCropRect(img, vp, actualTransform, 2)).toEqual({
      x: 400,
      y: 350,
      width: 800,
      height: 500,
    });
    expect(createKeyboardCropRect(img, vp, actualTransform, Number.NaN)).toEqual(actualCrop);
    expect(createKeyboardCropRect(img, vp, actualTransform, 0.0001)).toEqual({
      x: 799,
      y: 599,
      width: DEFAULT_MIN_SELECTION_NATURAL_PX,
      height: DEFAULT_MIN_SELECTION_NATURAL_PX,
    });
    expect(
      createKeyboardCropRect({ width: 2, height: 2 }, vp, actualTransform),
    ).toEqual({ x: 0, y: 0, width: 2, height: 2 });
    expect(createKeyboardCropRect({ width: 1, height: 1 }, vp, actualTransform)).toBeNull();
    expect(
      createKeyboardCropRect(img, vp, { scale: 1, panX: 5000, panY: 0, mode: "custom" }),
    ).toBeNull();

    // 2. moveCropRectWithinBounds preserves size and clamps strictly inside visible bounds
    const visibleBounds: CropRect = { x: 400, y: 350, width: 800, height: 500 };
    expect(moveCropRectWithinBounds(actualCrop!, 16, -24, visibleBounds)).toEqual({
      x: 616,
      y: 451,
      width: 400,
      height: 250,
    });
    // Clamp against top-left edge of visible bounds
    expect(moveCropRectWithinBounds(actualCrop!, -500, -500, visibleBounds)).toEqual({
      x: 400,
      y: 350,
      width: 400,
      height: 250,
    });
    // Clamp against bottom-right edge of visible bounds
    expect(moveCropRectWithinBounds(actualCrop!, 900, 900, visibleBounds)).toEqual({
      x: 800,
      y: 600,
      width: 400,
      height: 250,
    });
    // Crop larger than bounds shrinks to fit strictly inside bounds
    expect(
      moveCropRectWithinBounds(
        { x: 0, y: 0, width: 1200, height: 900 },
        10,
        10,
        { x: 616, y: 530, width: 268, height: 200 },
      ),
    ).toEqual({ x: 616, y: 530, width: 268, height: 200 });

    // 3. resizeCropRectWithinBounds grows/shrinks right & bottom edges within bounds & minSize
    expect(resizeCropRectWithinBounds(actualCrop!, 32, -50, visibleBounds)).toEqual({
      x: 600,
      y: 475,
      width: 432,
      height: 200,
    });
    // Grow past right/bottom edges -> stops at bounds right=1200, bottom=850 without moving (x, y)
    expect(resizeCropRectWithinBounds(actualCrop!, 2000, 2000, visibleBounds)).toEqual({
      x: 600,
      y: 475,
      width: 600,
      height: 375,
    });
    // Shrink below default minSize (DEFAULT_MIN_SELECTION_NATURAL_PX = 2)
    expect(resizeCropRectWithinBounds(actualCrop!, -999, -999, visibleBounds)).toEqual({
      x: 600,
      y: 475,
      width: DEFAULT_MIN_SELECTION_NATURAL_PX,
      height: DEFAULT_MIN_SELECTION_NATURAL_PX,
    });
    // Shrink with custom minSize = 16
    expect(resizeCropRectWithinBounds(actualCrop!, -999, -999, visibleBounds, 16)).toEqual({
      x: 600,
      y: 475,
      width: 16,
      height: 16,
    });
    // Crop whose origin drifted outside bounds after pan stays strictly inside bounds
    expect(
      resizeCropRectWithinBounds({ x: 200, y: 100, width: 100, height: 80 }, 20, 10, visibleBounds),
    ).toEqual({ x: 400, y: 350, width: 120, height: 90 });

    // 4. viewportDeltaToNaturalDelta converts CSS steps into signed non-zero integer natural steps
    expect(viewportDeltaToNaturalDelta(16, 1)).toBe(16);
    expect(viewportDeltaToNaturalDelta(-16, 1)).toBe(-16);
    expect(viewportDeltaToNaturalDelta(16, 0.5)).toBe(32);
    expect(viewportDeltaToNaturalDelta(-16, 0.5)).toBe(-32);
    expect(viewportDeltaToNaturalDelta(16, 0.25)).toBe(64);
    expect(viewportDeltaToNaturalDelta(16, 16)).toBe(1);
    expect(viewportDeltaToNaturalDelta(4, 16)).toBe(1);
    expect(viewportDeltaToNaturalDelta(-4, 16)).toBe(-1);
    expect(viewportDeltaToNaturalDelta(16, 32)).toBe(1);
    expect(viewportDeltaToNaturalDelta(-16, 32)).toBe(-1);
    expect(Object.is(viewportDeltaToNaturalDelta(0, 1), 0)).toBe(true);
    expect(Object.is(viewportDeltaToNaturalDelta(-0, 1), 0)).toBe(true);
    expect(viewportDeltaToNaturalDelta(Number.NaN, 1)).toBe(0);
    expect(viewportDeltaToNaturalDelta(Number.POSITIVE_INFINITY, 1)).toBe(0);
    expect(viewportDeltaToNaturalDelta(16, 0)).toBe(0);
    expect(viewportDeltaToNaturalDelta(16, -2)).toBe(0);
    expect(viewportDeltaToNaturalDelta(16, Number.NaN)).toBe(0);
  });

  test("clampCropRect and nudgeCropRect preserve integer image bounds", () => {
    const img: Size = { width: 500, height: 400 };
    expect(clampCropRect({ x: -10, y: 50, width: 200, height: 400 }, img)).toEqual({
      x: 0,
      y: 50,
      width: 190,
      height: 350,
    });
    expect(clampCropRect({ x: 600, y: 10, width: 50, height: 50 }, img)).toBeNull();

    expect(nudgeCropRect({ x: 450, y: 10, width: 100, height: 50 }, 50, -30, img)).toEqual({
      x: 400,
      y: 0,
      width: 100,
      height: 50,
    });
  });

  test("selection and coordinate math safely reject NaN and Infinity without leaking NaN", () => {
    const img: Size = { width: 800, height: 600 };
    const vp: Size = { width: 800, height: 600 };
    const validTransform: ViewerTransform = { scale: 1, panX: 0, panY: 0, mode: "actual" };

    // NaN / Infinity in clampViewportRectToImage
    expect(
      clampViewportRectToImage(
        { left: Number.NaN, top: 10, width: 100, height: 100 },
        img,
        vp,
        validTransform,
      ),
    ).toBeNull();
    expect(
      clampViewportRectToImage(
        { left: 10, top: 10, width: Number.POSITIVE_INFINITY, height: 100 },
        img,
        vp,
        validTransform,
      ),
    ).toBeNull();
    expect(
      clampViewportRectToImage(
        { left: 10, top: 10, width: 100, height: 100 },
        img,
        vp,
        { scale: 1, panX: Number.NaN, panY: 0, mode: "custom" },
      ),
    ).toBeNull();

    // NaN / Infinity in viewportSelectionToCropRect
    expect(
      viewportSelectionToCropRect(
        { x: Number.NaN, y: 10 },
        { x: 200, y: 200 },
        img,
        vp,
        validTransform,
      ),
    ).toBeNull();
    expect(
      viewportSelectionToCropRect(
        { x: 10, y: 10 },
        { x: Number.POSITIVE_INFINITY, y: 200 },
        img,
        vp,
        validTransform,
      ),
    ).toBeNull();
    expect(
      viewportSelectionToCropRect(
        { x: 10, y: 10 },
        { x: 200, y: 200 },
        img,
        { width: Number.NaN, height: 600 },
        validTransform,
      ),
    ).toBeNull();
    expect(
      viewportSelectionToCropRect(
        { x: 10, y: 10 },
        { x: 200, y: 200 },
        img,
        vp,
        { scale: Number.POSITIVE_INFINITY, panX: 0, panY: 0, mode: "custom" },
      ),
    ).toBeNull();

    // normalizeRect / point conversions / cropRectToViewportRect do not leak NaN
    expect(normalizeRect({ x: Number.NaN, y: 0 }, { x: 100, y: 100 })).toEqual({
      left: 0,
      top: 0,
      width: 0,
      height: 0,
    });
    expect(viewportPointToImagePoint({ x: Number.NaN, y: 50 }, img, vp, validTransform)).toEqual({
      x: 0,
      y: 0,
    });
    expect(imagePointToViewportPoint({ x: 50, y: Number.NEGATIVE_INFINITY }, img, vp, validTransform)).toEqual({
      x: 0,
      y: 0,
    });
    expect(
      cropRectToViewportRect(
        { x: Number.NaN, y: 0, width: 100, height: 100 },
        img,
        vp,
        validTransform,
      ),
    ).toEqual({ left: 0, top: 0, width: 0, height: 0 });
  });
});

describe("ImageViewer Actions — Local Crop Copy & Local OCR Extraction (Zero Network)", () => {
  test("copyImageRegionAction copies cropped PNG bytes with scope 'region' and zero network calls", async () => {
    await withNoNetworkGuarantee(async () => {
      const copiedCalls: { base64: string; mime?: string }[] = [];
      const renderedCrops: CropRect[] = [];

      const deps: ImageViewerActionDeps = {
        renderCropToPngBase64: (_src, crop) => {
          renderedCrops.push(crop);
          return "data:image/png;base64,iVBORw0KGgoAAAANSUhEUg==";
        },
        copyImageBytes: async (base64, mimeType) => {
          copiedCalls.push({ base64, mime: mimeType });
        },
        runOcrImageBytes: async () => {
          throw new Error("OCR should not run on copyImageRegionAction");
        },
        copyText: async () => {
          throw new Error("copyText should not run on copyImageRegionAction");
        },
      };

      const crop: CropRect = { x: 120, y: 80, width: 420, height: 180 };
      const res = await copyImageRegionAction(
        MOCK_IMAGE_SOURCE,
        { width: 1600, height: 1200 },
        crop,
        deps,
      );

      expect(res).toEqual({ ok: true, scope: "region", crop });
      expect(renderedCrops).toEqual([crop]);
      expect(copiedCalls).toEqual([{ base64: "iVBORw0KGgoAAAANSUhEUg==", mime: "image/png" }]);
    });
  });

  test("copyImageRegionAction copies full image when crop is null", async () => {
    await withNoNetworkGuarantee(async () => {
      const renderedCrops: CropRect[] = [];
      const copiedBase64: string[] = [];

      const deps: ImageViewerActionDeps = {
        renderCropToPngBase64: (_src, crop) => {
          renderedCrops.push(crop);
          return "FULL_IMAGE_BASE64_PNG";
        },
        copyImageBytes: async (base64) => {
          copiedBase64.push(base64);
        },
        runOcrImageBytes: async () => "",
        copyText: async () => {},
      };

      const res = await copyImageRegionAction(
        MOCK_IMAGE_SOURCE,
        { width: 1600, height: 1200 },
        null,
        deps,
      );

      expect(res).toEqual({
        ok: true,
        scope: "full",
        crop: { x: 0, y: 0, width: 1600, height: 1200 },
      });
      expect(renderedCrops).toEqual([{ x: 0, y: 0, width: 1600, height: 1200 }]);
      expect(copiedBase64).toEqual(["FULL_IMAGE_BASE64_PNG"]);
    });
  });

  test("extractAndCopyOcrAction crops region, runs runOcrImageBytes (NOT runFullImageOcr), trims, and copies text", async () => {
    await withNoNetworkGuarantee(async () => {
      let fullOcrCalls = 0;
      const bytesOcrCalls: { base64: string; thorough?: boolean }[] = [];
      const copiedTexts: string[] = [];

      const deps: ImageViewerActionDeps = {
        renderCropToPngBase64: (_src, crop) => `CROP_${crop.x}_${crop.y}_${crop.width}_${crop.height}`,
        copyImageBytes: async () => {},
        runFullImageOcr: async () => {
          fullOcrCalls += 1;
          return "WRONG FULL IMAGE TEXT";
        },
        runOcrImageBytes: async (base64, thorough) => {
          bytesOcrCalls.push({ base64, thorough });
          return "  Invoice #48291\nTotal: $42.00  \n";
        },
        copyText: async (text) => {
          copiedTexts.push(text);
        },
      };

      const crop: CropRect = { x: 50, y: 60, width: 300, height: 120 };
      const res = await extractAndCopyOcrAction(
        MOCK_IMAGE_SOURCE,
        { width: 1600, height: 1200 },
        crop,
        { itemId: "clip-123", thorough: true },
        deps,
      );

      expect(res).toEqual({
        ok: true,
        scope: "region",
        text: "Invoice #48291\nTotal: $42.00",
        crop,
      });
      expect(fullOcrCalls).toBe(0);
      expect(bytesOcrCalls).toEqual([{ base64: "CROP_50_60_300_120", thorough: true }]);
      expect(copiedTexts).toEqual(["Invoice #48291\nTotal: $42.00"]);
    });
  });

  test("extractAndCopyOcrAction full-image reuses runFullImageOcr when itemId present, else falls back to runOcrImageBytes", async () => {
    await withNoNetworkGuarantee(async () => {
      const fullCalls: { itemId: string; thorough?: boolean }[] = [];
      const bytesCalls: string[] = [];
      const copied: string[] = [];

      const deps: ImageViewerActionDeps = {
        renderCropToPngBase64: () => "FULL_PNG_FALLBACK",
        copyImageBytes: async () => {},
        runFullImageOcr: async (itemId, thorough) => {
          fullCalls.push({ itemId, thorough });
          return "  Hello from item OCR  ";
        },
        runOcrImageBytes: async (base64) => {
          bytesCalls.push(base64);
          return "  Hello from bytes OCR  ";
        },
        copyText: async (text) => {
          copied.push(text);
        },
      };

      // With itemId -> uses runFullImageOcr, skips canvas encoding & runOcrImageBytes
      const resWithId = await extractAndCopyOcrAction(
        MOCK_IMAGE_SOURCE,
        { width: 1600, height: 1200 },
        null,
        { itemId: "clip-99", thorough: false },
        deps,
      );
      expect(resWithId).toEqual({
        ok: true,
        scope: "full",
        text: "Hello from item OCR",
        crop: { x: 0, y: 0, width: 1600, height: 1200 },
      });
      expect(fullCalls).toEqual([{ itemId: "clip-99", thorough: false }]);
      expect(bytesCalls).toEqual([]);

      // Without itemId -> falls back to rendering full image and calling runOcrImageBytes
      const resNoId = await extractAndCopyOcrAction(
        MOCK_IMAGE_SOURCE,
        { width: 1600, height: 1200 },
        null,
        {},
        deps,
      );
      expect(resNoId).toEqual({
        ok: true,
        scope: "full",
        text: "Hello from bytes OCR",
        crop: { x: 0, y: 0, width: 1600, height: 1200 },
      });
      expect(bytesCalls).toEqual(["FULL_PNG_FALLBACK"]);
      expect(copied).toEqual(["Hello from item OCR", "Hello from bytes OCR"]);
    });
  });

  test("extractAndCopyOcrAction returns empty: true and NEVER overwrites clipboard on empty/whitespace OCR", async () => {
    await withNoNetworkGuarantee(async () => {
      let copyTextCalls = 0;

      const deps: ImageViewerActionDeps = {
        renderCropToPngBase64: () => "CROP_PNG",
        copyImageBytes: async () => {},
        runOcrImageBytes: async () => "   \n\t  ",
        runFullImageOcr: async () => "",
        copyText: async () => {
          copyTextCalls += 1;
        },
      };

      const regionRes = await extractAndCopyOcrAction(
        MOCK_IMAGE_SOURCE,
        { width: 800, height: 600 },
        { x: 10, y: 10, width: 100, height: 100 },
        {},
        deps,
      );
      expect(regionRes).toEqual({
        ok: false,
        scope: "region",
        empty: true,
        text: "",
        error: "No text found in the selected region.",
      });

      const fullRes = await extractAndCopyOcrAction(
        MOCK_IMAGE_SOURCE,
        { width: 800, height: 600 },
        null,
        { itemId: "clip-empty" },
        deps,
      );
      expect(fullRes).toEqual({
        ok: false,
        scope: "full",
        empty: true,
        text: "",
        error: "No text found in this image.",
      });

      expect(copyTextCalls).toBe(0);
    });
  });

  test("extractAndCopyOcrAction skips copyText when cancelled mid-OCR or before start", async () => {
    await withNoNetworkGuarantee(async () => {
      let copyTextCalls = 0;
      let renderCalls = 0;
      let bytesOcrCalls = 0;
      let fullOcrCalls = 0;

      // 1. Cancelled mid-flight during slow region OCR
      let cancelledRegion = false;
      let resolveRegionOcr!: (value: string) => void;
      const regionDeps: ImageViewerActionDeps = {
        renderCropToPngBase64: () => {
          renderCalls += 1;
          return "REGION_PNG";
        },
        copyImageBytes: async () => {},
        runOcrImageBytes: () => {
          bytesOcrCalls += 1;
          return new Promise<string>((resolve) => {
            resolveRegionOcr = resolve;
          });
        },
        copyText: async () => {
          copyTextCalls += 1;
        },
      };

      const regionPromise = extractAndCopyOcrAction(
        MOCK_IMAGE_SOURCE,
        { width: 800, height: 600 },
        { x: 10, y: 20, width: 120, height: 80 },
        { isCancelled: () => cancelledRegion },
        regionDeps,
      );
      // User clears selection / closes viewer while OCR is still running
      cancelledRegion = true;
      resolveRegionOcr("Stale OCR text that must NOT clobber clipboard");
      const regionRes = await regionPromise;
      expect(regionRes).toEqual({
        ok: false,
        scope: "region",
        empty: false,
        text: "",
        error: "Reading the text was canceled.",
      });
      expect(bytesOcrCalls).toBe(1);
      expect(copyTextCalls).toBe(0);

      // 2. Cancelled mid-flight during slow full-image OCR
      let cancelledFull = false;
      let resolveFullOcr!: (value: string) => void;
      const fullDeps: ImageViewerActionDeps = {
        ...regionDeps,
        runFullImageOcr: () => {
          fullOcrCalls += 1;
          return new Promise<string>((resolve) => {
            resolveFullOcr = resolve;
          });
        },
      };

      const fullPromise = extractAndCopyOcrAction(
        MOCK_IMAGE_SOURCE,
        { width: 800, height: 600 },
        null,
        { itemId: "clip-slow", isCancelled: () => cancelledFull },
        fullDeps,
      );
      cancelledFull = true;
      resolveFullOcr("Stale full-image OCR");
      const fullRes = await fullPromise;
      expect(fullRes).toEqual({
        ok: false,
        scope: "full",
        empty: false,
        text: "",
        error: "Reading the text was canceled.",
      });
      expect(fullOcrCalls).toBe(1);
      expect(copyTextCalls).toBe(0);

      // 3. Already cancelled before starting -> does not encode or invoke OCR
      const prevRenderCalls = renderCalls;
      const prevBytesOcrCalls = bytesOcrCalls;
      const preCancelledRes = await extractAndCopyOcrAction(
        MOCK_IMAGE_SOURCE,
        { width: 800, height: 600 },
        { x: 0, y: 0, width: 50, height: 50 },
        { isCancelled: () => true },
        regionDeps,
      );
      expect(preCancelledRes).toEqual({
        ok: false,
        scope: "region",
        empty: false,
        text: "",
        error: "Reading the text was canceled.",
      });
      expect(renderCalls).toBe(prevRenderCalls);
      expect(bytesOcrCalls).toBe(prevBytesOcrCalls);
      expect(copyTextCalls).toBe(0);
    });
  });

  test("actions handle OCR failure, clipboard failure, invalid image size, and canvas crop errors cleanly", async () => {
    await withNoNetworkGuarantee(async () => {
      const baseDeps: ImageViewerActionDeps = {
        renderCropToPngBase64: () => "VALID_BASE64",
        copyImageBytes: async () => {},
        runOcrImageBytes: async () => "Detected",
        copyText: async () => {},
      };

      // 1. Invalid image size (0x0)
      expect(() => fullImageCropRect({ width: 0, height: 0 })).toThrow();
      const zeroSizeCopy = await copyImageRegionAction(
        MOCK_IMAGE_SOURCE,
        { width: 0, height: 0 },
        null,
        baseDeps,
      );
      expect(zeroSizeCopy.ok).toBe(false);
      if (!zeroSizeCopy.ok) expect(zeroSizeCopy.error).toContain("invalid");

      const zeroSizeOcr = await extractAndCopyOcrAction(
        MOCK_IMAGE_SOURCE,
        { width: 0, height: 600 },
        null,
        {},
        baseDeps,
      );
      expect(zeroSizeOcr).toMatchObject({ ok: false, empty: false, text: "" });

      // 2. Null image source
      const nullSourceCopy = await copyImageRegionAction(
        null,
        { width: 800, height: 600 },
        null,
        baseDeps,
      );
      expect(nullSourceCopy).toEqual({
        ok: false,
        scope: "full",
        error: "Image is not loaded yet.",
      });

      // 3. Canvas crop error (e.g. tainted canvas)
      const canvasErrorDeps: ImageViewerActionDeps = {
        ...baseDeps,
        renderCropToPngBase64: () => {
          throw new Error("Tainted canvases may not be exported.");
        },
      };
      const canvasFail = await copyImageRegionAction(
        MOCK_IMAGE_SOURCE,
        { width: 800, height: 600 },
        { x: 0, y: 0, width: 100, height: 100 },
        canvasErrorDeps,
      );
      expect(canvasFail).toEqual({
        ok: false,
        scope: "region",
        error: "Tainted canvases may not be exported.",
      });

      // 4. OCR engine failure
      const ocrFailDeps: ImageViewerActionDeps = {
        ...baseDeps,
        runOcrImageBytes: async () => {
          throw new Error("Local Vision OCR timed out");
        },
      };
      const ocrFail = await extractAndCopyOcrAction(
        MOCK_IMAGE_SOURCE,
        { width: 800, height: 600 },
        { x: 10, y: 10, width: 50, height: 50 },
        {},
        ocrFailDeps,
      );
      expect(ocrFail).toEqual({
        ok: false,
        scope: "region",
        empty: false,
        text: "",
        error: "Local Vision OCR timed out",
      });

      // 5. Clipboard write failure (image + text)
      const clipFailDeps: ImageViewerActionDeps = {
        ...baseDeps,
        copyImageBytes: async () => {
          throw new Error("OS clipboard unavailable");
        },
        copyText: async () => {
          throw new Error("Clipboard permission denied");
        },
      };
      const imgClipFail = await copyImageRegionAction(
        MOCK_IMAGE_SOURCE,
        { width: 800, height: 600 },
        null,
        clipFailDeps,
      );
      expect(imgClipFail).toEqual({
        ok: false,
        scope: "full",
        error: "OS clipboard unavailable",
      });

      const textClipFail = await extractAndCopyOcrAction(
        MOCK_IMAGE_SOURCE,
        { width: 800, height: 600 },
        { x: 10, y: 10, width: 50, height: 50 },
        {},
        clipFailDeps,
      );
      expect(textClipFail).toEqual({
        ok: false,
        scope: "region",
        empty: false,
        text: "",
        error: "Clipboard permission denied",
      });
    });
  });

  test("renderCropToPngBase64 draws exact source crop, strips data URL prefix, and cleans up canvas", () => {
    expect(stripDataUrlPrefix("data:image/png;base64,QUJDRA==")).toBe("QUJDRA==");
    expect(stripDataUrlPrefix("  QUJDRA==  ")).toBe("QUJDRA==");

    const originalDocument = globalThis.document;
    const drawCalls: unknown[][] = [];
    const createdCanvases: { width: number; height: number }[] = [];

    const mockCanvas = {
      width: 0,
      height: 0,
      getContext: (type: string) => {
        if (type !== "2d") return null;
        return {
          drawImage: (...args: unknown[]) => {
            drawCalls.push(args);
          },
        };
      },
      toDataURL: (mime: string) => {
        expect(mime).toBe("image/png");
        // Backing store must match crop dimensions during export
        expect(mockCanvas.width).toBe(320);
        expect(mockCanvas.height).toBe(140);
        return "data:image/png;base64,MOCK_CROPPED_PNG_BYTES";
      },
    };

    (globalThis as unknown as { document: unknown }).document = {
      createElement: (tag: string) => {
        expect(tag).toBe("canvas");
        createdCanvases.push(mockCanvas);
        return mockCanvas;
      },
    };

    try {
      const base64 = renderCropToPngBase64(MOCK_IMAGE_SOURCE, {
        x: 100,
        y: 200,
        width: 320,
        height: 140,
      });
      expect(base64).toBe("MOCK_CROPPED_PNG_BYTES");
      expect(drawCalls).toEqual([[MOCK_IMAGE_SOURCE, 100, 200, 320, 140, 0, 0, 320, 140]]);
      // Canvas dimensions reset to 0 in finally block to release backing store
      expect(createdCanvases[0]?.width).toBe(0);
      expect(createdCanvases[0]?.height).toBe(0);

      // Out-of-bounds crop against source image natural dimensions throws cleanly
      expect(() =>
        renderCropToPngBase64(MOCK_IMAGE_SOURCE, { x: 1500, y: 0, width: 200, height: 100 }),
      ).toThrow("exceeds source image bounds");

      // Missing 2D context throws cleanly and still resets canvas backing store
      const noCtxCanvas = { width: 0, height: 0, getContext: () => null, toDataURL: () => "" };
      (globalThis as unknown as { document: unknown }).document = {
        createElement: () => noCtxCanvas,
      };
      expect(() =>
        renderCropToPngBase64(MOCK_IMAGE_SOURCE, { x: 0, y: 0, width: 50, height: 50 }),
      ).toThrow("2D canvas context");
      expect(noCtxCanvas.width).toBe(0);
      expect(noCtxCanvas.height).toBe(0);

      // Tainted canvas toDataURL SecurityError throws cleanly and still resets canvas backing store
      const taintedCanvas = {
        width: 0,
        height: 0,
        getContext: () => ({ drawImage: () => {} }),
        toDataURL: () => {
          throw new Error("The operation is insecure.");
        },
      };
      (globalThis as unknown as { document: unknown }).document = {
        createElement: () => taintedCanvas,
      };
      expect(() =>
        renderCropToPngBase64(MOCK_IMAGE_SOURCE, { x: 0, y: 0, width: 50, height: 50 }),
      ).toThrow("insecure");
      expect(taintedCanvas.width).toBe(0);
      expect(taintedCanvas.height).toBe(0);

      // Empty "data:," return from toDataURL throws cleanly
      const emptyCanvas = {
        width: 0,
        height: 0,
        getContext: () => ({ drawImage: () => {} }),
        toDataURL: () => "data:,",
      };
      (globalThis as unknown as { document: unknown }).document = {
        createElement: () => emptyCanvas,
      };
      expect(() =>
        renderCropToPngBase64(MOCK_IMAGE_SOURCE, { x: 0, y: 0, width: 50, height: 50 }),
      ).toThrow("invalid or empty PNG");
      expect(emptyCanvas.width).toBe(0);
      expect(emptyCanvas.height).toBe(0);
    } finally {
      (globalThis as unknown as { document: unknown }).document = originalDocument;
    }
  });
});
