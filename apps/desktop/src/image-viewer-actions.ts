/**
 * Local-only canvas cropping, clipboard copy, and OCR extraction actions for
 * the full-resolution ImageViewer.
 *
 * Strictly local: never issues network requests (`fetch`), never uploads images,
 * and delegates OS clipboard + local OCR exclusively through injected `deps`.
 */

import type { CropRect, Size } from "./image-viewer-math";

export type ImageActionScope = "region" | "full";

export interface ImageViewerActionDeps {
  copyImageBytes: (base64Png: string, mimeType?: string) => Promise<void>;
  runOcrImageBytes: (base64Png: string, thorough?: boolean) => Promise<string>;
  copyText: (text: string) => Promise<void>;
  runFullImageOcr?: (itemId: string, thorough?: boolean) => Promise<string>;
  renderCropToPngBase64?: (source: CanvasImageSource, crop: CropRect) => string;
}

export type CopyImageRegionResult =
  | { ok: true; scope: ImageActionScope; crop: CropRect }
  | { ok: false; scope: ImageActionScope; error: string };

export interface ExtractOcrOptions {
  itemId?: string;
  thorough?: boolean;
  /**
   * Optional cancellation predicate checked before OCR starts and again after
   * OCR resolves (before writing to the clipboard), preventing stale in-flight
   * OCR completions from clobbering the OS clipboard.
   */
  isCancelled?: () => boolean;
}

export type ExtractAndCopyOcrResult =
  | { ok: true; scope: ImageActionScope; text: string; crop: CropRect }
  | { ok: false; scope: ImageActionScope; empty: boolean; text: ""; error: string };

const DATA_URL_BASE64_PREFIX_RE = /^data:image\/[a-zA-Z0-9.+-]+;base64,/i;

function formatErrorMessage(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message.trim()) {
    return error.message.trim();
  }
  if (typeof error === "string" && error.trim()) {
    return error.trim();
  }
  if (
    error &&
    typeof error === "object" &&
    "message" in error &&
    typeof (error as { message?: unknown }).message === "string" &&
    (error as { message: string }).message.trim()
  ) {
    return (error as { message: string }).message.trim();
  }
  return fallback;
}

/**
 * Builds a full-image `CropRect` (`{ x: 0, y: 0, width, height }`) after
 * validating that natural image dimensions are positive finite numbers.
 */
export function fullImageCropRect(imageSize: Size): CropRect {
  if (
    !Number.isFinite(imageSize.width) ||
    !Number.isFinite(imageSize.height) ||
    Math.round(imageSize.width) < 1 ||
    Math.round(imageSize.height) < 1
  ) {
    throw new Error("Image dimensions are invalid or not loaded.");
  }
  return {
    x: 0,
    y: 0,
    width: Math.round(imageSize.width),
    height: Math.round(imageSize.height),
  };
}

/**
 * Strips an optional `data:image/...;base64,` prefix and trims whitespace,
 * returning the raw base64 payload.
 */
export function stripDataUrlPrefix(dataUrlOrBase64: string): string {
  const trimmed = dataUrlOrBase64.trim();
  return trimmed.replace(DATA_URL_BASE64_PREFIX_RE, "").trim();
}

function validateCropAgainstSize(crop: CropRect, full: CropRect): CropRect {
  if (
    !Number.isFinite(crop.x) ||
    !Number.isFinite(crop.y) ||
    !Number.isFinite(crop.width) ||
    !Number.isFinite(crop.height)
  ) {
    throw new Error("Selected region coordinates are invalid.");
  }
  const x = Math.trunc(crop.x);
  const y = Math.trunc(crop.y);
  const width = Math.trunc(crop.width);
  const height = Math.trunc(crop.height);

  if (width < 1 || height < 1) {
    throw new Error("Selected region is too small.");
  }
  if (x < 0 || y < 0 || x + width > full.width || y + height > full.height) {
    throw new Error("Selected region is outside the image bounds.");
  }
  return { x, y, width, height };
}

function resolveTargetCrop(
  imageSize: Size,
  cropOrNull: CropRect | null,
): { scope: ImageActionScope; crop: CropRect } {
  const full = fullImageCropRect(imageSize);
  if (cropOrNull == null) {
    return { scope: "full", crop: full };
  }
  return {
    scope: "region",
    crop: validateCropAgainstSize(cropOrNull, full),
  };
}

/**
 * Renders `crop` from `image` onto an offscreen HTML `<canvas>` and returns
 * the raw PNG base64 string (without the `data:image/png;base64,` prefix).
 */
export function renderCropToPngBase64(image: CanvasImageSource, crop: CropRect): string {
  if (
    !Number.isFinite(crop.x) ||
    !Number.isFinite(crop.y) ||
    !Number.isFinite(crop.width) ||
    !Number.isFinite(crop.height) ||
    crop.x < 0 ||
    crop.y < 0 ||
    Math.trunc(crop.width) < 1 ||
    Math.trunc(crop.height) < 1
  ) {
    throw new Error("Crop dimensions must be positive integers.");
  }

  const x = Math.trunc(crop.x);
  const y = Math.trunc(crop.y);
  const width = Math.trunc(crop.width);
  const height = Math.trunc(crop.height);

  if (typeof image === "object" && image !== null && "naturalWidth" in image && "naturalHeight" in image) {
    const natW = Number((image as { naturalWidth: number }).naturalWidth);
    const natH = Number((image as { naturalHeight: number }).naturalHeight);
    if (!Number.isFinite(natW) || !Number.isFinite(natH) || natW < 1 || natH < 1) {
      throw new Error("Source image has not finished loading.");
    }
    if (x + width > natW || y + height > natH) {
      throw new Error("Crop rectangle exceeds source image bounds.");
    }
  }

  if (typeof document === "undefined" || typeof document.createElement !== "function") {
    throw new Error("Canvas cropping is unavailable in this environment.");
  }

  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;

  try {
    const ctx = canvas.getContext("2d");
    if (!ctx) {
      throw new Error("Unable to initialize 2D canvas context for cropping.");
    }
    ctx.drawImage(image, x, y, width, height, 0, 0, width, height);

    let dataUrl: string;
    try {
      dataUrl = canvas.toDataURL("image/png");
    } catch (err) {
      throw new Error(
        formatErrorMessage(err, "Unable to export cropped image from canvas."),
      );
    }

    if (!DATA_URL_BASE64_PREFIX_RE.test(dataUrl)) {
      throw new Error("Canvas exported invalid or empty PNG data.");
    }
    const base64 = stripDataUrlPrefix(dataUrl);
    if (!base64) {
      throw new Error("Canvas exported empty PNG data.");
    }
    return base64;
  } finally {
    // Release backing store promptly for large high-DPI images.
    canvas.width = 0;
    canvas.height = 0;
  }
}

/**
 * Copies either the selected crop region or the full image to the local OS
 * clipboard as PNG bytes via `deps.copyImageBytes`. Never throws.
 */
export async function copyImageRegionAction(
  source: CanvasImageSource | null,
  imageSize: Size,
  cropOrNull: CropRect | null,
  deps: ImageViewerActionDeps,
): Promise<CopyImageRegionResult> {
  const scope: ImageActionScope = cropOrNull ? "region" : "full";
  try {
    if (!source) {
      return { ok: false, scope, error: "Image is not loaded yet." };
    }
    const resolved = resolveTargetCrop(imageSize, cropOrNull);
    const render = deps.renderCropToPngBase64 ?? renderCropToPngBase64;
    const rawEncoded = render(source, resolved.crop);
    const base64Png = stripDataUrlPrefix(rawEncoded);
    if (!base64Png) {
      return { ok: false, scope: resolved.scope, error: "Failed to encode image as PNG." };
    }
    await deps.copyImageBytes(base64Png, "image/png");
    return { ok: true, scope: resolved.scope, crop: resolved.crop };
  } catch (error) {
    return {
      ok: false,
      scope,
      error: formatErrorMessage(error, "Failed to copy image to clipboard."),
    };
  }
}

/**
 * Extracts text locally via OCR from either the selected crop region or the
 * full image, trims it, and copies non-empty text to the local clipboard via
 * `deps.copyText`.
 *
 * When OCR returns empty/whitespace text, returns `{ ok: false, empty: true }`
 * and intentionally does NOT overwrite the user's clipboard. Never throws.
 */
export async function extractAndCopyOcrAction(
  source: CanvasImageSource | null,
  imageSize: Size,
  cropOrNull: CropRect | null,
  options: ExtractOcrOptions,
  deps: ImageViewerActionDeps,
): Promise<ExtractAndCopyOcrResult> {
  const scope: ImageActionScope = cropOrNull ? "region" : "full";
  const thorough = Boolean(options?.thorough);

  try {
    if (options?.isCancelled?.()) {
      return {
        ok: false,
        scope,
        empty: false,
        text: "",
        error: "Reading the text was canceled.",
      };
    }

    const resolved = resolveTargetCrop(imageSize, cropOrNull);
    let rawText: string;

    if (resolved.scope === "full" && options?.itemId && deps.runFullImageOcr) {
      rawText = await deps.runFullImageOcr(options.itemId, thorough);
    } else {
      if (!source) {
        return {
          ok: false,
          scope: resolved.scope,
          empty: false,
          text: "",
          error: "Image is not loaded yet.",
        };
      }
      const render = deps.renderCropToPngBase64 ?? renderCropToPngBase64;
      const rawEncoded = render(source, resolved.crop);
      const base64Png = stripDataUrlPrefix(rawEncoded);
      if (!base64Png) {
        return {
          ok: false,
          scope: resolved.scope,
          empty: false,
          text: "",
          error: "Failed to encode image for text recognition.",
        };
      }
      rawText = await deps.runOcrImageBytes(base64Png, thorough);
    }

    if (options?.isCancelled?.()) {
      return {
        ok: false,
        scope: resolved.scope,
        empty: false,
        text: "",
        error: "Reading the text was canceled.",
      };
    }

    const trimmed = typeof rawText === "string" ? rawText.trim() : "";
    if (!trimmed) {
      return {
        ok: false,
        scope: resolved.scope,
        empty: true,
        text: "",
        error:
          resolved.scope === "region"
            ? "No text found in the selected region."
            : "No text found in this image.",
      };
    }

    await deps.copyText(trimmed);
    return {
      ok: true,
      scope: resolved.scope,
      text: trimmed,
      crop: resolved.crop,
    };
  } catch (error) {
    return {
      ok: false,
      scope,
      empty: false,
      text: "",
      error: formatErrorMessage(error, "Failed to extract text from image."),
    };
  }
}
