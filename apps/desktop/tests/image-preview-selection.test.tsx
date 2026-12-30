import { afterEach, describe, expect, spyOn, test } from "bun:test";
import React, { act } from "react";
import { Window } from "happy-dom";
import { renderToStaticMarkup } from "react-dom/server";
import { api } from "../src/api";
import { kindOf } from "../src/clips";
import {
  imageSource,
  InlineImagePreview,
  requestInlineImage,
} from "../src/InlineImagePreview";
import { QuickLookMagnifier } from "../src/ShelfPopover";
import { FileImageGallery } from "../src/FileImageGallery";
import { ClipRow } from "../src/ClipRow";
import type { PasteItemDto } from "../src/types";

// =============================================================================
// Distinct Valid Minimal Raster Data URL Fixtures
// =============================================================================

const PNG_A =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
const PNG_B =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
const PNG_C =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPj/HwADBwIAMCbHYQAAAABJRU5ErkJggg==";
const PNG_STALE =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/5+hHgAHggJ/PchI7wAAAABJRU5ErkJggg==";
const PNG_UPDATED =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEUlEQVR4nGP4XyH5H4QZYAwAXOwKPUk2DlAAAAAASUVORK5CYII=";
const THUMB_A =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
const THUMB_B =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";
const WIN_SCREENSHOT_PNG =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEElEQVR4nGNgSHn2H4xhDABLWAklINu0CwAAAABJRU5ErkJggg==";

// Non-PNG samples exercise the data URL allowlist only, without decoding.
const JPEG_DATA_URL = "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAA==";
const WEBP_DATA_URL = "data:image/webp;base64,UklGRh4AAABXRUJQVlA4TBEAAAAvAAAAAAfQ//73v/+BiOh/AAA=";
const GIF_DATA_URL = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
const BMP_DATA_URL = "data:image/bmp;base64,Qk0eAAAAAAAAABoAAAAMAAAAAQABAAEAGAAAAP8A";
const TIFF_DATA_URL = "data:image/tiff;base64,SUkqAAgAAAABAA==";

// =============================================================================
// Exact PasteItemDto Factories (matching apps/desktop/src/types.ts + backend #5)
// =============================================================================

function makeWindowsScreenshotOnMac(overrides: Partial<PasteItemDto> = {}): PasteItemDto {
  return {
    id: "01962a40-7c10-7000-8000-000000000001",
    origin_device_id: "a1b2c3d4e5f60718293a4b5c6d7e8f90",
    origin_device_name: "PrabeshPC",
    created_ms: 1744468222000,
    updated_ms: 1744468222000,
    primary_type: "Image",
    preview_text: "image-1744468222000.png",
    html_content: null,
    rich_source: null,
    source_app_id: "ScreenClippingHost",
    source_app_name: "ScreenClippingHost",
    is_code_snippet: false,
    code_language: null,
    color_info: null,
    is_pinned: false,
    tags: [],
    ocr_text: null,
    url_title: null,
    total_size_bytes: 482310,
    file_name: "image-1744468222000.png",
    file_entries: [],
    thumbnail_data_url: null,
    image_width: 1920,
    image_height: 1080,
    mime_type: "image/png",
    blob_cached_locally: true,
    kept_offline: false,
    acked_peer_ids: [],
    otp_info: null,
    expires_at_ms: null,
    smart_lens: "media",
    detected_entities: [],
    space_id: "personal",
    is_bridged: false,
    bridged_expires_at_ms: null,
    ocr_status: "pending",
    ...overrides,
  };
}

function makeWindowsFileScreenshotOnMac(overrides: Partial<PasteItemDto> = {}): PasteItemDto {
  return {
    id: "01962a40-7c20-7000-8000-000000000002",
    origin_device_id: "a1b2c3d4e5f60718293a4b5c6d7e8f90",
    origin_device_name: "PrabeshPC",
    created_ms: 1744468230000,
    updated_ms: 1744468230000,
    primary_type: "File",
    preview_text: "Screenshot 2026-04-12 143022.png",
    html_content: null,
    rich_source: null,
    source_app_id: "explorer",
    source_app_name: "explorer",
    is_code_snippet: false,
    code_language: null,
    color_info: null,
    is_pinned: false,
    tags: [],
    ocr_text: null,
    url_title: null,
    total_size_bytes: 512040,
    file_name: "Screenshot 2026-04-12 143022.png",
    file_entries: [
      {
        relative_path: "Screenshot 2026-04-12 143022.png",
        size_bytes: 512040,
        is_dir: false,
      },
    ],
    thumbnail_data_url: null,
    image_width: null,
    image_height: null,
    mime_type: "application/octet-stream",
    blob_cached_locally: false,
    kept_offline: false,
    acked_peer_ids: [],
    otp_info: null,
    expires_at_ms: null,
    smart_lens: "files",
    detected_entities: [],
    space_id: "personal",
    is_bridged: false,
    bridged_expires_at_ms: null,
    ocr_status: "none",
    ...overrides,
  };
}

function makeMacImageClip(id: string, overrides: Partial<PasteItemDto> = {}): PasteItemDto {
  return makeWindowsScreenshotOnMac({
    id,
    origin_device_id: "dev-macbook-pro",
    origin_device_name: "PraBookPro",
    source_app_id: "com.apple.screencaptureui",
    source_app_name: "Screenshot",
    file_name: `${id}.png`,
    preview_text: `${id}.png`,
    ...overrides,
  });
}

function makeTextClip(id: string, text = "Plain clipboard note"): PasteItemDto {
  return {
    id,
    origin_device_id: "dev-macbook-pro",
    origin_device_name: "PraBookPro",
    created_ms: 1744468200000,
    updated_ms: 1744468200000,
    primary_type: "Text",
    preview_text: text,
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
    total_size_bytes: text.length,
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
  };
}

// =============================================================================
// Deterministic Async Queue, Spy & Cleanup Harness
// =============================================================================

let activeGetImageSpy: ReturnType<typeof spyOn> | null = null;
const activeCancels: Array<() => void> = [];
const trackedDeferreds: Array<PromiseWithResolvers<string>> = [];

async function flushMicrotasks(ticks = 6): Promise<void> {
  for (let i = 0; i < ticks; i++) {
    await Promise.resolve();
  }
}

function createDeferred(): PromiseWithResolvers<string> {
  const deferred = Promise.withResolvers<string>();
  trackedDeferreds.push(deferred);
  return deferred;
}

function spyGetImage(
  impl?: (itemId: string, cachedOnly?: boolean) => Promise<string>,
): ReturnType<typeof spyOn> {
  activeGetImageSpy?.mockRestore();
  const spy = spyOn(api, "getImage");
  if (impl) {
    spy.mockImplementation(impl);
  }
  activeGetImageSpy = spy;
  return spy;
}

function startInlineRequest(id: string, deliver: (source: string | null) => void): () => void {
  const cancel = requestInlineImage(id, deliver);
  activeCancels.push(cancel);
  return cancel;
}

function requestInlineOnce(id: string): Promise<string | null> {
  return new Promise<string | null>((resolve) => {
    startInlineRequest(id, resolve);
  });
}

function renderInlineCard(item: PasteItemDto, children?: React.ReactNode): string {
  return renderToStaticMarkup(
    <InlineImagePreview item={item} onKeepOffline={() => {}}>
      {children}
    </InlineImagePreview>,
  );
}

function renderQuickLook(item: PasteItemDto): string {
  return renderToStaticMarkup(
    <QuickLookMagnifier
      item={item}
      onPaste={() => {}}
      onInspectInMain={() => {}}
      onClose={() => {}}
    />,
  );
}

afterEach(async () => {
  // Cancel any still-subscribed or queued inline requests first.
  while (activeCancels.length > 0) {
    activeCancels.pop()?.();
  }
  // Settle all deferreds cleanly so module-level `activeReads` always drains to 0
  // without creating unhandled promise rejections.
  while (trackedDeferreds.length > 0) {
    trackedDeferreds.pop()?.resolve("");
  }
  await flushMicrotasks(8);
  activeGetImageSpy?.mockRestore();
  activeGetImageSpy = null;
});

// =============================================================================
// 1. Initial Selection
// =============================================================================

describe("PRO-62: initial selection", () => {
  test("embedded valid thumbnail_data_url renders immediately with zero api.getImage calls", async () => {
    const getImage = spyGetImage(async () => PNG_A);

    const cachedWithThumb = makeMacImageClip("init-thumb-cached", {
      thumbnail_data_url: THUMB_A,
      blob_cached_locally: true,
    });
    const uncachedWithThumb = makeMacImageClip("init-thumb-remote", {
      thumbnail_data_url: THUMB_B,
      blob_cached_locally: false,
    });

    const cachedMarkup = renderInlineCard(cachedWithThumb);
    const uncachedMarkup = renderInlineCard(uncachedWithThumb);

    expect(cachedMarkup).toContain(`<img src="${THUMB_A}"`);
    expect(cachedMarkup).not.toContain("Loading preview");
    expect(uncachedMarkup).toContain(`<img src="${THUMB_B}"`);
    expect(uncachedMarkup).not.toContain("Image not downloaded");

    await flushMicrotasks();
    expect(getImage).not.toHaveBeenCalled();
  });

  test("cached desktop image with null thumbnail renders loading state and requestInlineImage loads cached PNG", async () => {
    const getImage = spyGetImage(async () => PNG_A);
    const clip = makeMacImageClip("init-cached-null-thumb", {
      thumbnail_data_url: null,
      blob_cached_locally: true,
    });

    const markup = renderInlineCard(clip);
    expect(markup).toContain("Loading preview…");
    expect(markup).not.toContain("<img");
    expect(markup).not.toContain("Retry preview");

    const source = await requestInlineOnce(clip.id);
    expect(source).toBe(PNG_A);
    expect(getImage.mock.calls).toEqual([[clip.id, true]]);
  });

  test("uncached remote image renders metadata fallback actions without invoking api.getImage", async () => {
    const getImage = spyGetImage(async () => PNG_A);
    const clip = makeMacImageClip("init-uncached-remote", {
      thumbnail_data_url: null,
      blob_cached_locally: false,
      kept_offline: false,
    });

    const markup = renderInlineCard(clip);
    expect(markup).not.toContain("<img");
    expect(markup).toContain("Image not downloaded. Choose Full Size to fetch it.");
    expect(markup).toContain("Retry preview");
    expect(markup).toContain("Full size");
    expect(markup).toContain("Keep offline");

    await flushMicrotasks();
    expect(getImage).not.toHaveBeenCalled();
  });

  test("non-image items (Text and Explorer screenshot File) classify via kindOf as non-Image and never trigger getImage", async () => {
    const getImage = spyGetImage(async () => PNG_A);
    const textClip = makeTextClip("init-text-1", "Release notes");
    const fileScreenshot = makeWindowsFileScreenshotOnMac();

    expect(kindOf(textClip)).toBe("Text");
    expect(kindOf(fileScreenshot)).toBe("File");
    expect(kindOf(textClip)).not.toBe("Image");
    expect(kindOf(fileScreenshot)).not.toBe("Image");

    await flushMicrotasks();
    expect(getImage).not.toHaveBeenCalled();
  });
});

// =============================================================================
// 2. Repeat Selection (A -> B -> A)
// =============================================================================

describe("PRO-62: repeat selection (A -> B -> A)", () => {
  test("InlineImagePreview synchronously keys its inner SelectedImage by item.id across A -> B -> A", () => {
    const clipA = makeMacImageClip("repeat-key-a", { thumbnail_data_url: THUMB_A });
    const clipB = makeMacImageClip("repeat-key-b", { thumbnail_data_url: THUMB_B });

    const elA1 = InlineImagePreview({ item: clipA, onKeepOffline: () => {} });
    const elB = InlineImagePreview({ item: clipB, onKeepOffline: () => {} });
    const elA2 = InlineImagePreview({ item: clipA, onKeepOffline: () => {} });

    expect(elA1.key).toBe("repeat-key-a");
    expect(elB.key).toBe("repeat-key-b");
    expect(elA2.key).toBe("repeat-key-a");
    expect(elA1.type).toBe(elB.type);
    expect(elB.type).toBe(elA2.type);

    const htmlA1 = renderInlineCard(clipA);
    const htmlB = renderInlineCard(clipB);
    const htmlA2 = renderInlineCard(clipA);

    expect(htmlA1).toContain(`src="${THUMB_A}"`);
    expect(htmlB).toContain(`src="${THUMB_B}"`);
    expect(htmlB).not.toContain(THUMB_A);
    expect(htmlA2).toContain(`src="${THUMB_A}"`);
    expect(htmlA2).not.toContain(THUMB_B);
  });

  test("requestInlineImage handles Image A -> Image B -> Image A with exact per-clip payloads and zero bleed", async () => {
    const payloads: Record<string, string> = {
      "repeat-img-a": PNG_A,
      "repeat-img-b": PNG_B,
    };
    const getImage = spyGetImage(async (id) => payloads[id]);

    const deliveriesA1: Array<string | null> = [];
    const deliveriesB: Array<string | null> = [];
    const deliveriesA2: Array<string | null> = [];

    // Select A
    const cancelA1 = startInlineRequest("repeat-img-a", (src) => deliveriesA1.push(src));
    await flushMicrotasks();
    expect(deliveriesA1).toEqual([PNG_A]);

    // Switch A -> B
    cancelA1();
    const cancelB = startInlineRequest("repeat-img-b", (src) => deliveriesB.push(src));
    await flushMicrotasks();
    expect(deliveriesB).toEqual([PNG_B]);

    // Switch B -> A
    cancelB();
    const cancelA2 = startInlineRequest("repeat-img-a", (src) => deliveriesA2.push(src));
    await flushMicrotasks();
    expect(deliveriesA2).toEqual([PNG_A]);
    cancelA2();

    expect(deliveriesA1).toEqual([PNG_A]);
    expect(deliveriesB).toEqual([PNG_B]);
    expect(getImage.mock.calls).toEqual([
      ["repeat-img-a", true],
      ["repeat-img-b", true],
      ["repeat-img-a", true],
    ]);
  });

  test("requestInlineImage handles Image A -> Text/File -> Image A without invoking getImage on non-image clips", async () => {
    let fetchCount = 0;
    const getImage = spyGetImage(async () => (++fetchCount === 1 ? PNG_A : PNG_UPDATED));
    const imgA = makeMacImageClip("repeat-nonimg-a", { thumbnail_data_url: null });
    const textClip = makeTextClip("repeat-nonimg-text");
    const fileClip = makeWindowsFileScreenshotOnMac({ id: "repeat-nonimg-file" });

    const seenA1: Array<string | null> = [];
    const cancelA1 = startInlineRequest(imgA.id, (src) => seenA1.push(src));
    await flushMicrotasks();
    expect(seenA1).toEqual([PNG_A]);

    // Switch to Text, then File -> InlineImagePreview unmounts, cancelling A's effect
    cancelA1();
    expect(kindOf(textClip)).toBe("Text");
    expect(kindOf(fileClip)).toBe("File");
    await flushMicrotasks();
    expect(getImage).toHaveBeenCalledTimes(1);

    // Return to A -> reloads cleanly
    const seenA2: Array<string | null> = [];
    const cancelA2 = startInlineRequest(imgA.id, (src) => seenA2.push(src));
    await flushMicrotasks();
    cancelA2();

    expect(seenA2).toEqual([PNG_UPDATED]);
    expect(getImage.mock.calls).toEqual([
      [imgA.id, true],
      [imgA.id, true],
    ]);
  });

  test("mid-flight revisit A1 -> B -> A2 discards stale A1 resolution and delivers current A2", async () => {
    const deferredA1 = createDeferred();
    const deferredB = createDeferred();
    const deferredA2 = createDeferred();

    const getImage = spyGetImage()
      .mockReturnValueOnce(deferredA1.promise)
      .mockReturnValueOnce(deferredB.promise)
      .mockReturnValueOnce(deferredA2.promise);

    const staleA1: Array<string | null> = [];
    const staleB: Array<string | null> = [];
    const currentA2: Array<string | null> = [];

    // Start A1 (takes slot 1)
    const cancelA1 = startInlineRequest("revisit-a", (src) => staleA1.push(src));
    await Promise.resolve();

    // Switch to B while A1 is still pending (takes slot 2)
    cancelA1();
    const cancelB = startInlineRequest("revisit-b", (src) => staleB.push(src));
    await Promise.resolve();

    // Switch back to A2 while both A1 and B are still pending (queued)
    cancelB();
    startInlineRequest("revisit-a", (src) => currentA2.push(src));
    await Promise.resolve();

    expect(getImage.mock.calls).toEqual([
      ["revisit-a", true],
      ["revisit-b", true],
    ]);

    // Stale A1 resolves first with outdated bytes -> must NOT deliver to staleA1 or currentA2,
    // and freeing slot 1 starts A2.
    deferredA1.resolve(PNG_STALE);
    await flushMicrotasks();

    expect(staleA1).toEqual([]);
    expect(currentA2).toEqual([]);
    expect(getImage.mock.calls).toEqual([
      ["revisit-a", true],
      ["revisit-b", true],
      ["revisit-a", true],
    ]);

    // Current A2 resolves with fresh PNG_A; B resolves late and is ignored
    deferredA2.resolve(PNG_A);
    deferredB.resolve(PNG_B);
    await flushMicrotasks();

    expect(staleA1).toEqual([]);
    expect(staleB).toEqual([]);
    expect(currentA2).toEqual([PNG_A]);
  });

  test("mid-flight revisit A1 -> B -> A2 discards stale A1 rejection and delivers current A2", async () => {
    const deferredA1 = createDeferred();
    const deferredB = createDeferred();

    const getImage = spyGetImage()
      .mockReturnValueOnce(deferredA1.promise)
      .mockReturnValueOnce(deferredB.promise)
      .mockResolvedValueOnce(PNG_A);

    const staleA1: Array<string | null> = [];
    const staleB: Array<string | null> = [];
    const currentA2: Array<string | null> = [];

    const cancelA1 = startInlineRequest("revisit-rej-a", (src) => staleA1.push(src));
    await Promise.resolve();
    cancelA1();

    const cancelB = startInlineRequest("revisit-rej-b", (src) => staleB.push(src));
    await Promise.resolve();
    cancelB();

    startInlineRequest("revisit-rej-a", (src) => currentA2.push(src));
    await Promise.resolve();

    // Stale A1 rejects -> must be ignored and release slot so A2 resolves with PNG_A
    deferredA1.reject(new Error("Image is not downloaded on this device yet"));
    await flushMicrotasks();

    expect(staleA1).toEqual([]);
    expect(currentA2).toEqual([PNG_A]);

    deferredB.reject(new Error("blob error: blob not found: deadbeef"));
    await flushMicrotasks();

    expect(staleB).toEqual([]);
    expect(currentA2).toEqual([PNG_A]);
    expect(getImage.mock.calls).toEqual([
      ["revisit-rej-a", true],
      ["revisit-rej-b", true],
      ["revisit-rej-a", true],
    ]);
  });
});

// =============================================================================
// 3. Rapid Selection Changes & Bounded Concurrency
// =============================================================================

describe("PRO-62: rapid selection changes & bounded concurrency", () => {
  test("rapid burst A -> B -> C -> D -> E -> A caps concurrent native reads at 2 and drops superseded queued clips", async () => {
    let inFlight = 0;
    let peakInFlight = 0;
    const deferredByCall: Array<{ id: string; deferred: PromiseWithResolvers<string> }> = [];

    const getImage = spyGetImage((id) => {
      inFlight += 1;
      peakInFlight = Math.max(peakInFlight, inFlight);
      const deferred = createDeferred();
      deferredByCall.push({ id, deferred });
      return deferred.promise.finally(() => {
        inFlight -= 1;
      });
    });

    const staleDeliveries: Array<{ id: string; src: string | null }> = [];
    for (const id of ["burst-a", "burst-b", "burst-c", "burst-d", "burst-e"]) {
      const cancel = startInlineRequest(id, (src) => staleDeliveries.push({ id, src }));
      await Promise.resolve();
      cancel();
    }

    const finalDeliveries: Array<string | null> = [];
    startInlineRequest("burst-a", (src) => finalDeliveries.push(src));
    await Promise.resolve();

    // Only A and B started; C, D, E were dropped from waiting before touching native IPC
    expect(peakInFlight).toBe(2);
    expect(getImage.mock.calls).toEqual([
      ["burst-a", true],
      ["burst-b", true],
    ]);

    // Free slot 2 -> revisited burst-a starts immediately while burst-a #1 is still in flight
    deferredByCall[1].deferred.resolve(PNG_B);
    await flushMicrotasks();

    expect(peakInFlight).toBe(2);
    expect(getImage.mock.calls).toEqual([
      ["burst-a", true],
      ["burst-b", true],
      ["burst-a", true],
    ]);

    // Revisited burst-a resolves with current PNG_A; old burst-a resolves late with PNG_STALE
    deferredByCall[2].deferred.resolve(PNG_A);
    deferredByCall[0].deferred.resolve(PNG_STALE);
    await flushMicrotasks();

    expect(staleDeliveries).toEqual([]);
    expect(finalDeliveries).toEqual([PNG_A]);
    expect(peakInFlight).toBeLessThanOrEqual(2);
    expect(inFlight).toBe(0);
  });

  test("React StrictMode pre-microtask cancel skips api.getImage and consumes zero concurrency slots", async () => {
    const getImage = spyGetImage(async (id) => (id === "strict-final" ? PNG_C : PNG_STALE));
    const dropped: Array<string | null> = [];

    // Simulate React StrictMode discarded mount + sub-frame scrolling before microtasks drain
    for (const id of ["strict-a", "strict-b", "strict-c", "strict-d"]) {
      const cancel = startInlineRequest(id, (src) => dropped.push(src));
      cancel();
    }

    await flushMicrotasks();
    expect(getImage).not.toHaveBeenCalled();
    expect(dropped).toEqual([]);

    // Next active mount still has both concurrency slots free and loads cleanly
    const result = await requestInlineOnce("strict-final");
    expect(result).toBe(PNG_C);
    expect(getImage.mock.calls).toEqual([["strict-final", true]]);
  });

  test("React.StrictMode SSR smoke across A -> B -> A isolates rendered previews cleanly", () => {
    const clipA = makeMacImageClip("strict-ssr-a", { thumbnail_data_url: THUMB_A });
    const clipB = makeMacImageClip("strict-ssr-b", { thumbnail_data_url: THUMB_B });

    const renderStrict = (item: PasteItemDto) =>
      renderToStaticMarkup(
        <React.StrictMode>
          <InlineImagePreview item={item} onKeepOffline={() => {}} />
        </React.StrictMode>,
      );

    const htmlA1 = renderStrict(clipA);
    const htmlB = renderStrict(clipB);
    const htmlA2 = renderStrict(clipA);

    expect(htmlA1).toContain(`src="${THUMB_A}"`);
    expect(htmlB).toContain(`src="${THUMB_B}"`);
    expect(htmlB).not.toContain(THUMB_A);
    expect(htmlA2).toContain(`src="${THUMB_A}"`);
    expect(htmlA2).not.toContain(THUMB_B);
  });
});

// =============================================================================
// 4. Late & Out-of-Order Async Fetches
// =============================================================================

describe("PRO-62: late and out-of-order async fetches", () => {
  test("slow A resolving after switching to B (and after B delivers) never invokes A's deliver or clobbers B", async () => {
    const deferredA = createDeferred();
    const deferredB = createDeferred();
    spyGetImage()
      .mockReturnValueOnce(deferredA.promise)
      .mockReturnValueOnce(deferredB.promise);

    const deliveriesA: Array<string | null> = [];
    const deliveriesB: Array<string | null> = [];

    const cancelA = startInlineRequest("late-res-a", (src) => deliveriesA.push(src));
    await Promise.resolve();

    // User switches to B; A's effect cleans up
    cancelA();
    startInlineRequest("late-res-b", (src) => deliveriesB.push(src));
    await Promise.resolve();

    // B finishes fast
    deferredB.resolve(PNG_B);
    await flushMicrotasks();
    expect(deliveriesB).toEqual([PNG_B]);

    // A resolves late -> completely ignored
    deferredA.resolve(PNG_A);
    await flushMicrotasks();

    expect(deliveriesA).toEqual([]);
    expect(deliveriesB).toEqual([PNG_B]);
  });

  test("slow A rejecting after switching to B never affects B, and returning B -> A retries and succeeds", async () => {
    const deferredA1 = createDeferred();
    const deferredB = createDeferred();
    const getImage = spyGetImage()
      .mockReturnValueOnce(deferredA1.promise)
      .mockReturnValueOnce(deferredB.promise)
      .mockResolvedValueOnce(PNG_A);

    const deliveriesA1: Array<string | null> = [];
    const deliveriesB: Array<string | null> = [];

    const cancelA1 = startInlineRequest("late-rej-a", (src) => deliveriesA1.push(src));
    await Promise.resolve();

    cancelA1();
    const cancelB = startInlineRequest("late-rej-b", (src) => deliveriesB.push(src));
    await Promise.resolve();

    deferredB.resolve(PNG_B);
    await flushMicrotasks();
    expect(deliveriesB).toEqual([PNG_B]);

    // Late rejection from A1 is swallowed and does not touch B
    deferredA1.reject(new Error("engine state error: blob chunk timed out"));
    await flushMicrotasks();
    expect(deliveriesA1).toEqual([]);
    expect(deliveriesB).toEqual([PNG_B]);

    // Return B -> A -> fresh read succeeds
    cancelB();
    const recoveredA = await requestInlineOnce("late-rej-a");
    expect(recoveredA).toBe(PNG_A);
    expect(getImage.mock.calls).toEqual([
      ["late-rej-a", true],
      ["late-rej-b", true],
      ["late-rej-a", true],
    ]);
  });

  test("out-of-order completion across active and queued reads (B settles before A, dequeuing C)", async () => {
    const deferredA = createDeferred();
    const deferredB = createDeferred();
    const deferredC = createDeferred();

    const getImage = spyGetImage()
      .mockReturnValueOnce(deferredA.promise)
      .mockReturnValueOnce(deferredB.promise)
      .mockReturnValueOnce(deferredC.promise);

    const outA: Array<string | null> = [];
    const outB: Array<string | null> = [];
    const outC: Array<string | null> = [];

    // Three concurrent uncancelled consumers: A (slot 1), B (slot 2), C (waiting queue)
    startInlineRequest("ooo-a", (src) => outA.push(src));
    startInlineRequest("ooo-b", (src) => outB.push(src));
    startInlineRequest("ooo-c", (src) => outC.push(src));
    await Promise.resolve();

    expect(getImage.mock.calls).toEqual([
      ["ooo-a", true],
      ["ooo-b", true],
    ]);

    // B finishes first -> delivers PNG_B and starts queued C
    deferredB.resolve(PNG_B);
    await flushMicrotasks();
    expect(outB).toEqual([PNG_B]);
    expect(getImage.mock.calls).toEqual([
      ["ooo-a", true],
      ["ooo-b", true],
      ["ooo-c", true],
    ]);

    // C finishes second -> delivers PNG_C before A completes
    deferredC.resolve(PNG_C);
    await flushMicrotasks();
    expect(outC).toEqual([PNG_C]);
    expect(outA).toEqual([]);

    // A finishes last -> delivers PNG_A to its own callback with zero cross-contamination
    deferredA.resolve(PNG_A);
    await flushMicrotasks();
    expect(outA).toEqual([PNG_A]);
    expect(outB).toEqual([PNG_B]);
    expect(outC).toEqual([PNG_C]);
  });
});

// =============================================================================
// 5. Missing, Unavailable, Oversized, Unsupported & Unsafe/Malformed Files
// =============================================================================

describe("PRO-62: missing, unavailable, oversized, unsupported & unsafe files", () => {
  const backendErrorCases: Array<{ label: string; errorMessage: string; recoverWithRetry: boolean }> = [
    {
      label: "not downloaded locally yet",
      errorMessage: "Image is not downloaded on this device yet",
      recoverWithRetry: true,
    },
    {
      label: "missing blob hash on disk/peer",
      errorMessage:
        "blob error: blob not found: 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
      recoverWithRetry: true,
    },
    {
      label: "deleted clipboard item",
      errorMessage: "Clipboard item is no longer available",
      recoverWithRetry: false,
    },
    {
      label: "missing inline/blob image data",
      errorMessage: "No image data is available",
      recoverWithRetry: false,
    },
    {
      label: "oversized (>4 MiB) preview limit",
      errorMessage: "This image exceeds the full-size preview limit",
      recoverWithRetry: false,
    },
    {
      label: "unsupported image format",
      errorMessage: "This image format cannot be previewed",
      recoverWithRetry: false,
    },
    {
      label: "no image representation available",
      errorMessage: "No image is available",
      recoverWithRetry: false,
    },
    {
      label: "transient blob chunk timeout",
      errorMessage: "engine state error: blob chunk timed out",
      recoverWithRetry: true,
    },
  ];

  for (const { label, errorMessage, recoverWithRetry } of backendErrorCases) {
    test(`handles backend error cleanly (${label}) without sticking or wedging slots`, async () => {
      const getImage = spyGetImage()
        .mockRejectedValueOnce(new Error(errorMessage))
        .mockResolvedValueOnce(PNG_A);

      // First attempt fails -> returns null cleanly
      const failed = await requestInlineOnce("err-clip");
      expect(failed).toBeNull();

      // Slot is freed and error is non-sticky: either retrying same clip or loading next clip succeeds
      const nextId = recoverWithRetry ? "err-clip" : "healthy-followup-clip";
      const nextResult = await requestInlineOnce(nextId);
      expect(nextResult).toBe(PNG_A);
      expect(getImage.mock.calls).toEqual([
        ["err-clip", true],
        [nextId, true],
      ]);
    });
  }

  test("imageSource accepts all 6 backend raster MIME types (case-insensitive)", () => {
    const validSources = [
      PNG_A,
      JPEG_DATA_URL,
      WEBP_DATA_URL,
      GIF_DATA_URL,
      BMP_DATA_URL,
      TIFF_DATA_URL,
      "DATA:IMAGE/PNG;BASE64,iVBORw0KGgo=",
      "Data:Image/WebP;Base64,UklGRh4=",
      "data:image/png;base64,AA==",
      "data:image/png;base64,AAA=",
      "data:image/png;base64,AAAA",
    ];

    for (const src of validSources) {
      expect(imageSource(src)).toBe(src);
    }
  });

  test("imageSource rejects SVG XSS, empty/malformed base64, remote URLs, and script URIs", () => {
    const rejectedSources: Array<string | null> = [
      null,
      "",
      "data:image/svg+xml,<svg onload=alert(1)>",
      "data:image/svg+xml;base64,PHN2ZyBvbmxvYWQ9YWxlcnQoMSk+PC9zdmc+",
      "data:image/png;base64,",
      "data:image/png;base64,=",
      "data:image/png;base64,==",
      "data:image/png;base64,====",
      "data:image/png;base64,A",
      "data:image/png;base64,a=",
      "data:image/png;base64,a==",
      "data:image/png;base64,a===",
      "data:image/png;base64,ab=",
      "data:image/png;base64,abc==",
      "data:image/png;base64,abcd=",
      "data:image/png;base64,AA=A",
      "data:image/png;base64,AA,A",
      "data:image/png;base64,!",
      "data:image/png;base64, ",
      "data:image/png;base64,not-base64?x=1",
      "data:image/png;base64,abc=def",
      "https://example.invalid/tracking.png",
      "http://example.invalid/pixel.gif",
      "javascript:alert(1)",
      "blob:javascript:alert(1)",
      "file:///etc/passwd",
    ];

    for (const bad of rejectedSources) {
      expect(imageSource(bad)).toBeNull();
    }
  });

  test("requestInlineImage filters unsafe/malformed responses to null and recovers on retry", async () => {
    const getImage = spyGetImage()
      .mockResolvedValueOnce("data:image/svg+xml;base64,PHN2Zz4=")
      .mockResolvedValueOnce("data:image/png;base64,!")
      .mockResolvedValueOnce("https://example.invalid/evil.png")
      .mockResolvedValueOnce(PNG_A);

    expect(await requestInlineOnce("unsafe-resp")).toBeNull();
    expect(await requestInlineOnce("unsafe-resp")).toBeNull();
    expect(await requestInlineOnce("unsafe-resp")).toBeNull();
    expect(await requestInlineOnce("unsafe-resp")).toBe(PNG_A);
    expect(getImage).toHaveBeenCalledTimes(4);
  });

  test("InlineImagePreview strips unsafe or malformed thumbnail_data_url and never renders an unsafe <img>", () => {
    const badThumbnails = [
      "https://example.invalid/tracking.png",
      "data:image/svg+xml;base64,PHN2Zz4=",
      "data:image/png;base64,!",
      "javascript:alert(1)",
      "",
    ];

    for (const badThumb of badThumbnails) {
      const uncached = makeMacImageClip("bad-thumb-uncached", {
        thumbnail_data_url: badThumb,
        blob_cached_locally: false,
      });
      const cached = makeMacImageClip("bad-thumb-cached", {
        thumbnail_data_url: badThumb,
        blob_cached_locally: true,
      });

      const uncachedHtml = renderInlineCard(uncached);
      expect(uncachedHtml).not.toContain("<img");
      expect(uncachedHtml).toContain("Image not downloaded. Choose Full Size to fetch it.");
      expect(uncachedHtml).toContain("Retry preview");

      const cachedHtml = renderInlineCard(cached);
      expect(cachedHtml).not.toContain("<img");
      expect(cachedHtml).toContain("Loading preview…");
    }
  });
});

// =============================================================================
// 6. Received Windows Screenshot on Mac (Exact Backend #5 DTO Fixtures)
// =============================================================================

describe("PRO-62: received Windows screenshot on Mac", () => {
  test("cached Win+Shift+S screenshot renders loading state, actions, OCR children, and loads via requestInlineImage", async () => {
    const winShot = makeWindowsScreenshotOnMac();
    const getImage = spyGetImage(async () => WIN_SCREENSHOT_PNG);

    const markup = renderInlineCard(
      winShot,
      <span className="mono">OCR Indexed</span>,
    );

    expect(markup).toContain("Loading preview…");
    expect(markup).not.toContain("<img");
    expect(markup).toContain("image-1744468222000.png");
    expect(markup).toContain("1920 × 1080");
    expect(markup).toContain("PNG");
    expect(markup).toContain("Full size");
    expect(markup).toContain("Keep offline");
    expect(markup).toContain("OCR Indexed");

    const loaded = await requestInlineOnce(winShot.id);
    expect(loaded).toBe(WIN_SCREENSHOT_PNG);
    expect(getImage.mock.calls).toEqual([[winShot.id, true]]);
  });

  test("repeat selection WinShot -> MacText -> WinShot and WinShot -> LocalMacShot -> WinShot", async () => {
    const winShot = makeWindowsScreenshotOnMac();
    const macText = makeTextClip("mac-text-note", "Copied on PraBookPro");
    const macShot = makeMacImageClip("mac-local-shot", {
      thumbnail_data_url: null,
      blob_cached_locally: true,
    });

    const getImage = spyGetImage(async (id) =>
      id === winShot.id ? WIN_SCREENSHOT_PNG : PNG_B,
    );

    // Cycle 1: WinShot -> MacText -> WinShot
    const firstWin: Array<string | null> = [];
    const cancel1 = startInlineRequest(winShot.id, (src) => firstWin.push(src));
    await flushMicrotasks();
    expect(firstWin).toEqual([WIN_SCREENSHOT_PNG]);

    cancel1();
    expect(kindOf(macText)).toBe("Text");

    const secondWin: Array<string | null> = [];
    const cancel2 = startInlineRequest(winShot.id, (src) => secondWin.push(src));
    await flushMicrotasks();
    expect(secondWin).toEqual([WIN_SCREENSHOT_PNG]);

    // Cycle 2: WinShot -> LocalMacShot -> WinShot (element key + async reload)
    const keyWin1 = InlineImagePreview({ item: winShot, onKeepOffline: () => {} }).key;
    const keyMac = InlineImagePreview({ item: macShot, onKeepOffline: () => {} }).key;
    const keyWin2 = InlineImagePreview({ item: winShot, onKeepOffline: () => {} }).key;
    expect(keyWin1).toBe(winShot.id);
    expect(keyMac).toBe(macShot.id);
    expect(keyWin2).toBe(winShot.id);

    cancel2();
    const macDeliveries: Array<string | null> = [];
    const cancelMac = startInlineRequest(macShot.id, (src) => macDeliveries.push(src));
    await flushMicrotasks();
    expect(macDeliveries).toEqual([PNG_B]);

    cancelMac();
    const thirdWin = await requestInlineOnce(winShot.id);
    expect(thirdWin).toBe(WIN_SCREENSHOT_PNG);

    expect(getImage.mock.calls).toEqual([
      [winShot.id, true],
      [winShot.id, true],
      [macShot.id, true],
      [winShot.id, true],
    ]);
  });

  test("same-item unisync://changed refresh preserves InlineImagePreview key without forced remount", () => {
    const initialWinShot = makeWindowsScreenshotOnMac({
      updated_ms: 1744468222000,
      ocr_text: null,
      ocr_status: "pending",
    });
    const refreshedWinShot = makeWindowsScreenshotOnMac({
      updated_ms: 1744468225500,
      ocr_text: "Invoice #4092",
      ocr_status: "ready",
    });

    const elBefore = InlineImagePreview({ item: initialWinShot, onKeepOffline: () => {} });
    const elAfter = InlineImagePreview({ item: refreshedWinShot, onKeepOffline: () => {} });

    expect(elBefore.key).toBe(initialWinShot.id);
    expect(elAfter.key).toBe(initialWinShot.id);
    expect(elBefore.type).toBe(elAfter.type);

    const htmlAfter = renderInlineCard(
      refreshedWinShot,
      <span className="mono">{refreshedWinShot.ocr_text}</span>,
    );
    expect(htmlAfter).toContain("Invoice #4092");
    expect(htmlAfter).toContain("Loading preview…");
  });

  test("delayed-sync Windows screenshot transitions from not-downloaded prompt to loading once blob_cached_locally flips true", async () => {
    const getImage = spyGetImage()
      .mockRejectedValueOnce(new Error("Image is not downloaded on this device yet"))
      .mockResolvedValueOnce(WIN_SCREENSHOT_PNG);

    const beforeSync = makeWindowsScreenshotOnMac({
      id: "win-delayed-sync",
      blob_cached_locally: false,
      kept_offline: false,
    });
    const afterSync = makeWindowsScreenshotOnMac({
      id: "win-delayed-sync",
      blob_cached_locally: true,
      kept_offline: false,
    });

    const htmlBefore = renderInlineCard(beforeSync);
    expect(htmlBefore).toContain("Image not downloaded. Choose Full Size to fetch it.");
    expect(htmlBefore).toContain("Retry preview");
    expect(htmlBefore).toContain("Keep offline");
    expect(htmlBefore).not.toContain("<img");

    // Manual retry before blob lands fails cleanly with null
    expect(await requestInlineOnce(beforeSync.id)).toBeNull();

    // Once background download finishes and unisync://changed sets blob_cached_locally: true
    const htmlAfter = renderInlineCard(afterSync);
    expect(htmlAfter).toContain("Loading preview…");
    expect(htmlAfter).not.toContain("Image not downloaded");

    expect(await requestInlineOnce(afterSync.id)).toBe(WIN_SCREENSHOT_PNG);
    expect(getImage.mock.calls).toEqual([
      ["win-delayed-sync", true],
      ["win-delayed-sync", true],
    ]);
  });

  test("locally cached >4 MiB 4K Windows screenshot handles 4 MiB cache-only limit cleanly without wedging queue", async () => {
    const big4kWinShot = makeWindowsScreenshotOnMac({
      id: "win-4k-over-4mib",
      file_name: "image-4k-capture.png",
      total_size_bytes: 6_291_456,
      image_width: 3840,
      image_height: 2160,
      blob_cached_locally: true,
      thumbnail_data_url: null,
    });

    const getImage = spyGetImage()
      .mockRejectedValueOnce(new Error("This image exceeds the full-size preview limit"))
      .mockResolvedValueOnce(PNG_A);

    const markup = renderInlineCard(big4kWinShot);
    expect(markup).toContain("Loading preview…");
    expect(markup).toContain("3840 × 2160");
    expect(markup).toContain("6.0 MB");
    expect(markup).toContain("Full size");

    // Cache-only inline read hits Rust's 4 MiB limit -> delivers null and releases slot
    expect(await requestInlineOnce(big4kWinShot.id)).toBeNull();

    // Subsequent clip still loads immediately (queue not blocked)
    expect(await requestInlineOnce("next-small-clip")).toBe(PNG_A);
    expect(getImage.mock.calls).toEqual([
      [big4kWinShot.id, true],
      ["next-small-clip", true],
    ]);
  });

  test("kept-offline Windows screenshot hides Keep Offline while preserving Full Size and inline preview", () => {
    const keptShot = makeWindowsScreenshotOnMac({
      id: "win-kept-offline",
      kept_offline: true,
      blob_cached_locally: true,
    });

    const markup = renderInlineCard(keptShot);
    expect(markup).toContain("Loading preview…");
    expect(markup).toContain("Full size");
    expect(markup).not.toContain("Keep offline");
  });

  test("Windows Explorer .png screenshot file (primary_type File) stays File across WinShot -> WinFileShot -> WinShot", async () => {
    const winShot = makeWindowsScreenshotOnMac();
    const winFileShot = makeWindowsFileScreenshotOnMac();
    const getImage = spyGetImage(async () => WIN_SCREENSHOT_PNG);

    expect(kindOf(winShot)).toBe("Image");
    expect(kindOf(winFileShot)).toBe("File");

    // Select WinShot -> loads inline preview
    const cancel1 = startInlineRequest(winShot.id, () => {});
    await flushMicrotasks();
    cancel1();

    // Select WinFileShot -> kindOf is File, so App does not mount InlineImagePreview or call getImage
    expect(kindOf(winFileShot)).toBe("File");
    await flushMicrotasks();
    expect(getImage).toHaveBeenCalledTimes(1);

    // Return to WinShot -> loads WIN_SCREENSHOT_PNG cleanly with zero bleed from File clip
    expect(await requestInlineOnce(winShot.id)).toBe(WIN_SCREENSHOT_PNG);
    expect(getImage.mock.calls).toEqual([
      [winShot.id, true],
      [winShot.id, true],
    ]);
  });
});

// =============================================================================
// Exercise the production hook and React reconciliation, including cleanup
// and remount on selection. No Tauri or user clipboard is involved.
async function withPreviewRoot(check: (render: (view: React.ReactNode) => Promise<void>) => Promise<void>) {
  const win = new Window({ url: "https://unisync.test/" });
  const original = new Map<string, PropertyDescriptor | undefined>();
  for (const [key, value] of Object.entries({
    window: win, document: win.document, HTMLElement: win.HTMLElement, IS_REACT_ACT_ENVIRONMENT: true,
  })) {
    original.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
    Object.defineProperty(globalThis, key, { value, configurable: true });
  }
  try {
    const { createRoot } = await import("react-dom/client");
    const root = createRoot(document.body.appendChild(document.createElement("div")));
    try {
      await check(async (view) => { await act(async () => root.render(view)); });
    } finally {
      await act(async () => root.unmount());
    }
  } finally {
    await win.happyDOM.close();
    for (const [key, previous] of original) {
      if (previous) Object.defineProperty(globalThis, key, previous);
      else Reflect.deleteProperty(globalThis, key);
    }
  }
}

test("history loads small local covers only for visible, non-sensitive image clips", async () => {
  const read = spyGetImage(async () => PNG_A);
  const item = makeWindowsFileScreenshotOnMac({
    blob_cached_locally: true,
    file_entries: ["notes.pdf", "shot.jpg"].map(relative_path => ({ relative_path, is_dir: false, size_bytes: 100 })),
  });
  await withPreviewRoot(async render => {
    const row = (clip: PasteItemDto, sensitive = false) => (
      <ClipRow key={clip.id} item={clip} sensitive={sensitive} title="Two files" detail="Phone" active={false}
        checked={false} selecting={false} menuTarget={false} work={false} showSpace={false}
        markKind={null} markGlyph="" markLabel="" position={1} total={1}
        handlers={{ open() {}, copy() {}, toggle() {}, menu() {} }} />
    );
    await render(row(makeWindowsScreenshotOnMac()));
    await render(row(item));
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 220)); });
    expect(read.mock.calls).toEqual([[item.id, true, 1, true]]);
    expect(document.querySelector(".kind-badge img")?.getAttribute("src")).toBe(PNG_A);
    await render(row({ ...item, thumbnail_data_url: PNG_B }, true));
    expect(document.querySelector(".kind-badge img")).toBeNull();
    await render(row({ ...item, blob_cached_locally: false }));
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 220)); });
    expect(read).toHaveBeenCalledTimes(1);
  });
});

test("a spilled manifest requests image pages and keeps their original file positions", async () => {
  const read = spyGetImage(async () => PNG_A);
  const page = spyOn(api, "fileImagePage").mockImplementation(async (_id, offset) => ({
    total: 7, entries: [{ index: 90 + offset, relative_path: "shot.jpg", size_bytes: 100 }],
  }));
  try {
    const item = makeWindowsFileScreenshotOnMac({ manifest_spilled: true, file_entries: [] });
    await withPreviewRoot(async render => {
      await render(<FileImageGallery item={item} />);
      await act(async () => document.querySelector<HTMLButtonElement>(".file-image-pages button:last-child")!.click());
      expect(page.mock.calls).toEqual([[item.id, 0, 6], [item.id, 6, 6]]);
      expect(read.mock.calls).toEqual([[item.id, true, 90], [item.id, true, 96]]);
    });
  } finally {
    page.mockRestore();
  }
});

test("a mixed bundle preserves manifest indexes and opens only the chosen image", async () => {
  const pending = createDeferred();
  const read = spyGetImage().mockResolvedValueOnce(PNG_A).mockResolvedValueOnce(PNG_B).mockReturnValueOnce(pending.promise);
  const item = makeWindowsFileScreenshotOnMac({
    file_name: "4 files", blob_cached_locally: true,
    file_entries: ["folder.jpg", "folder/a.JPG", "notes.pdf", "b.png"].map((relative_path, i) =>
      ({ relative_path, is_dir: i === 0, size_bytes: 100 })),
  });
  await withPreviewRoot(async render => {
    await render(<FileImageGallery item={item} />);
    const tiles = [...document.querySelectorAll<HTMLButtonElement>(".file-images button")];
    expect(tiles.map(t => t.title)).toEqual(["folder/a.JPG", "b.png"]);
    expect(tiles.map(t => t.querySelector("img")?.src)).toEqual([PNG_A, PNG_B]);
    expect(read.mock.calls).toEqual([[item.id, true, 1], [item.id, true, 3]]);
    await act(async () => tiles[1].click());
    expect(read.mock.calls.at(-1)).toEqual([item.id, false, 3]);
    await render(<FileImageGallery item={makeWindowsFileScreenshotOnMac({ id: "other", file_entries: [], file_name: "note.txt" })} />);
    await act(async () => pending.resolve(PNG_B));
    expect(document.querySelector("img, [role=dialog]")).toBeNull();
  });
});

test("a failed manifest page keeps the last images and allows retry without changing clips", async () => {
  spyGetImage(async () => PNG_A);
  let failOnce = true;
  const page = spyOn(api, "fileImagePage").mockImplementation(async (_id, offset) => {
    if (offset === 6 && failOnce) {
      failOnce = false;
      throw Error("temporary read error");
    }
    return { total: 7, entries: [{ index: offset, relative_path: `shot-${offset}.jpg`, size_bytes: 100 }] };
  });
  try {
    const item = makeWindowsFileScreenshotOnMac({ manifest_spilled: true, file_entries: [], blob_cached_locally: true });
    await withPreviewRoot(async render => {
      await render(<FileImageGallery item={item} />);
      const next = document.querySelector<HTMLButtonElement>(".file-image-pages button:last-child")!;
      next.focus();
      await act(async () => next.click());
      expect(document.querySelector(".file-images button")?.getAttribute("title")).toBe("shot-0.jpg");
      expect(document.querySelector(".file-image-pages [role=status]")?.textContent).toBe("1–6 of 7 images");
      expect(document.activeElement).toBe(document.querySelector("[role=alert] button"));
      await act(async () => document.querySelector<HTMLButtonElement>("[role=alert] button")!.click());
      expect(document.querySelector(".file-images button")?.getAttribute("title")).toBe("shot-6.jpg");
      expect(document.activeElement?.getAttribute("title")).toBe("shot-6.jpg");
      expect(document.querySelector("[role=alert]")).toBeNull();
      await act(async () => document.querySelector<HTMLButtonElement>(".file-image-pages button:first-child")!.click());
      expect(document.querySelector(".file-images button")?.getAttribute("title")).toBe("shot-0.jpg");
    });
  } finally {
    page.mockRestore();
  }
});

test("finishing an image page does not move focus back from another control", async () => {
  spyGetImage(async () => PNG_A);
  const later = Promise.withResolvers<Awaited<ReturnType<typeof api.fileImagePage>>>();
  const page = spyOn(api, "fileImagePage").mockResolvedValueOnce({
    total: 7, entries: [{ index: 0, relative_path: "one.jpg", size_bytes: 10 }],
  }).mockReturnValueOnce(later.promise);
  try {
    const item = makeWindowsFileScreenshotOnMac({ manifest_spilled: true, file_entries: [] });
    await withPreviewRoot(async render => {
      await render(<><FileImageGallery item={item} /><button id="outside">Other action</button></>);
      const next = document.querySelector<HTMLButtonElement>(".file-image-pages button:last-child")!;
      next.focus();
      await act(async () => next.click());
      const other = document.getElementById("outside")!;
      other.focus();
      await act(async () => later.resolve({ total: 7, entries: [{ index: 6, relative_path: "last.jpg", size_bytes: 10 }] }));
      expect(document.activeElement).toBe(other);
      expect(document.querySelector(".file-images button")?.getAttribute("title")).toBe("last.jpg");
    });
  } finally {
    page.mockRestore();
  }
});

test("a large image selection only requests one page of local thumbnails", async () => {
  const read = spyGetImage(async () => PNG_A);
  const item = makeWindowsFileScreenshotOnMac({
    file_entries: Array.from({ length: 1200 }, (_, index) =>
      ({ relative_path: `${index}.jpg`, is_dir: false, size_bytes: 100 })),
  });
  await withPreviewRoot(async render => {
    await render(<FileImageGallery item={item} />);
    expect(read).toHaveBeenCalledTimes(6);
    expect(read.mock.calls.every(args => args[1] === true)).toBe(true);
    await act(async () => document.querySelector<HTMLButtonElement>(".file-image-pages button:last-child")!.click());
    expect(read.mock.calls.at(-1)).toEqual([item.id, true, 11]);
  });
});

test("mounted inline card loads A → B → A without Full Size and ignores stale responses", async () => {
  const first = createDeferred();
  const second = createDeferred();
  const revisit = createDeferred();
  const read = spyGetImage().mockReturnValueOnce(first.promise)
    .mockReturnValueOnce(second.promise).mockReturnValueOnce(revisit.promise);
  await withPreviewRoot(async (render) => {
    const show = (id: string) => render(<InlineImagePreview item={makeMacImageClip(id)} onKeepOffline={() => {}} />);
    const displayed = () => document.querySelector(".detail-image-frame img")?.getAttribute("src");
    await show("A");
    await show("B");
    await act(async () => second.resolve(PNG_B));
    expect(displayed()).toBe(PNG_B);
    await show("A");
    expect(displayed()).toBeUndefined();
    await act(async () => first.resolve(PNG_STALE));
    expect(displayed()).toBeUndefined();
    await act(async () => revisit.resolve(PNG_UPDATED));
    expect(displayed()).toBe(PNG_UPDATED);
    expect(read.mock.calls).toEqual([["A", true], ["B", true], ["A", true]]);
  });
});

test("mounted remote card waits for the cache, retries failure and displays the received screenshot", async () => {
  const read = spyGetImage().mockRejectedValueOnce(new Error("not ready")).mockResolvedValueOnce(WIN_SCREENSHOT_PNG);
  await withPreviewRoot(async (render) => {
    const show = (cached: boolean) => render(<InlineImagePreview
      item={makeWindowsScreenshotOnMac({ blob_cached_locally: cached })} onKeepOffline={() => {}} />);
    await show(false);
    expect(read).not.toHaveBeenCalled();
    await show(true);
    const retry = document.querySelector<HTMLButtonElement>(".detail-image-frame button");
    expect(retry?.textContent).toBe("Retry preview");
    await act(async () => retry!.click());
    expect(document.querySelector(".detail-image-frame img")?.getAttribute("src")).toBe(WIN_SCREENSHOT_PNG);
    expect(read).toHaveBeenCalledTimes(2);
  });
});

test("mounted Quick Look keeps the original request when the download changes local availability", async () => {
  const pending = createDeferred();
  const read = spyGetImage().mockReturnValueOnce(pending.promise).mockRejectedValue(new Error("redundant read"));
  await withPreviewRoot(async (render) => {
    const show = (cached: boolean) => render(<QuickLookMagnifier item={makeWindowsScreenshotOnMac({ blob_cached_locally: cached })}
      onPaste={() => {}} onInspectInMain={() => {}} onClose={() => {}} />);
    await show(false);
    await show(true);
    await act(async () => pending.resolve(WIN_SCREENSHOT_PNG));
    expect(read).toHaveBeenCalledTimes(1);
    expect(document.querySelector("img")?.getAttribute("src")).toBe(WIN_SCREENSHOT_PNG);
  });
});

// 7. QuickLookMagnifier (ShelfPopover.tsx) Regression Coverage
// =============================================================================

describe("PRO-62: QuickLookMagnifier (ShelfPopover.tsx)", () => {
  test("synchronously keys inner body by item.id across A -> B -> A to prevent 1-frame stale bleed", () => {
    const clipA = makeMacImageClip("ql-key-a", { thumbnail_data_url: THUMB_A });
    const clipB = makeMacImageClip("ql-key-b", { thumbnail_data_url: THUMB_B });
    const noop = () => {};

    const elA1 = QuickLookMagnifier({
      item: clipA,
      onPaste: noop,
      onInspectInMain: noop,
      onClose: noop,
    });
    const elB = QuickLookMagnifier({
      item: clipB,
      onPaste: noop,
      onInspectInMain: noop,
      onClose: noop,
    });
    const elA2 = QuickLookMagnifier({
      item: clipA,
      onPaste: noop,
      onInspectInMain: noop,
      onClose: noop,
    });

    expect(elA1.key).toBe("ql-key-a");
    expect(elB.key).toBe("ql-key-b");
    expect(elA2.key).toBe("ql-key-a");
    expect(elA1.type).toBe(elB.type);
    expect(elB.type).toBe(elA2.type);
  });

  test("received Windows screenshot on Mac with null thumbnail renders Loading preview instead of false unavailable", () => {
    const cachedWinShot = makeWindowsScreenshotOnMac({
      id: "ql-win-cached",
      blob_cached_locally: true,
      thumbnail_data_url: null,
    });
    const remoteWinShot = makeWindowsScreenshotOnMac({
      id: "ql-win-remote",
      blob_cached_locally: false,
      thumbnail_data_url: null,
    });

    for (const shot of [cachedWinShot, remoteWinShot]) {
      const markup = renderQuickLook(shot);
      expect(markup).toContain("Loading preview…");
      expect(markup).not.toContain("Image preview unavailable");
      expect(markup).not.toContain("<img");
      expect(markup).toContain("PrabeshPC");
      expect(markup).toContain("image-1744468222000.png");
    }
  });

  test("renders valid embedded thumbnail immediately and strips unsafe or malformed thumbnail_data_url", () => {
    const validThumbItem = makeMacImageClip("ql-valid-thumb", {
      thumbnail_data_url: THUMB_A,
    });
    const validMarkup = renderQuickLook(validThumbItem);
    expect(validMarkup).toContain(`<img src="${THUMB_A}"`);
    expect(validMarkup).not.toContain("Loading preview…");
    expect(validMarkup).not.toContain("Image preview unavailable");

    const badThumbnails = [
      "https://example.invalid/tracker.png",
      "data:image/png;base64,!",
      "data:image/svg+xml;base64,PHN2Zz4=",
      "javascript:alert(1)",
    ];
    for (const bad of badThumbnails) {
      const unsafeItem = makeMacImageClip("ql-unsafe-thumb", {
        thumbnail_data_url: bad,
      });
      const markup = renderQuickLook(unsafeItem);
      expect(markup).not.toContain("<img");
      expect(markup).not.toContain(bad);
      expect(markup).toContain("Loading preview…");
      expect(markup).not.toContain("Image preview unavailable");
    }
  });

  test("renders non-image clips (Text and Windows Explorer screenshot File) without image loading state", () => {
    const textClip = makeTextClip("ql-text", "Quick look text note");
    const fileShot = makeWindowsFileScreenshotOnMac({ id: "ql-file-shot" });

    const textMarkup = renderQuickLook(textClip);
    expect(textMarkup).toContain("Quick look text note");
    expect(textMarkup).not.toContain("Loading preview…");
    expect(textMarkup).not.toContain("<img");

    const fileMarkup = renderQuickLook(fileShot);
    expect(fileMarkup).toContain("Screenshot 2026-04-12 143022.png");
    expect(fileMarkup).toContain("PNG file");
    expect(fileMarkup).not.toContain("Loading preview…");
    expect(fileMarkup).not.toContain("<img");
  });
});
