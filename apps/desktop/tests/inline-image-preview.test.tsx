import { describe, expect, spyOn, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { api } from "../src/api";
import { InlineImagePreview, requestInlineImage } from "../src/InlineImagePreview";
import type { PasteItemDto } from "../src/types";

const png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

function card(cached: boolean, thumbnail: string | null = null) {
  const item = {
    id: "screenshot",
    file_name: "Screen.png",
    primary_type: "Image",
    total_size_bytes: 68,
    blob_cached_locally: cached,
    thumbnail_data_url: thumbnail,
  } as PasteItemDto;
  return renderToStaticMarkup(<InlineImagePreview item={item} onKeepOffline={() => {}} />);
}

describe("desktop inline image preview", () => {
  test("uses embedded pixels on first render, even before the original arrives", () => {
    expect(card(false, png)).toContain(`<img src="${png}"`);
    expect(card(true)).toContain("Loading preview");
  });

  test("metadata alone offers local retry and explicit transfer actions", () => {
    const markup = card(false, "https://example.invalid/tracking.png");
    expect(markup).not.toContain("<img");
    expect(markup).not.toContain("tracking.png");
    expect(markup).toContain("Retry preview");
    expect(markup).toContain("Full Size");
    expect(markup).toContain("Keep Offline");
  });

  test("disposing the card before the read starts skips native access", async () => {
    using getImage = spyOn(api, "getImage").mockResolvedValue(png);
    const cancel = requestInlineImage("hidden", () => {});
    cancel();
    await Promise.resolve();
    expect(getImage).not.toHaveBeenCalled();
  });

  test("read failures and non-image responses allow another cache-only attempt", async () => {
    using getImage = spyOn(api, "getImage")
      .mockRejectedValueOnce(new Error("missing"))
      .mockResolvedValueOnce("https://example.invalid/image")
      .mockResolvedValueOnce(png);
    const load = () => new Promise<string | null>(resolve => requestInlineImage("clip", resolve));
    expect(await load()).toBeNull();
    expect(await load()).toBeNull();
    expect(await load()).toBe(png);
    expect(getImage.mock.calls).toEqual([["clip", true], ["clip", true], ["clip", true]]);
  });

  test("bounds native reads, discards superseded work and reloads a revisited clip", async () => {
    const first = Promise.withResolvers<string>();
    const second = Promise.withResolvers<string>();
    using getImage = spyOn(api, "getImage")
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise)
      .mockResolvedValueOnce(png);
    const stale: (string | null)[] = [];
    for (const id of ["a", "b", "c", "d"]) {
      const cancel = requestInlineImage(id, source => stale.push(source));
      await Promise.resolve();
      cancel();
    }
    const current = new Promise<string | null>(resolve => requestInlineImage("a", resolve));
    await Promise.resolve();
    expect(getImage.mock.calls).toEqual([["a", true], ["b", true]]);
    second.reject(new Error("old failure"));
    expect(await current).toBe(png);
    first.resolve("data:image/png;base64,old");
    await first.promise;
    expect(stale).toEqual([]);
    expect(getImage.mock.calls).toEqual([["a", true], ["b", true], ["a", true]]);
  });
});
