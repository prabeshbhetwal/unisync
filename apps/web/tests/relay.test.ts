import { describe, expect, test } from "bun:test";
import { xchacha20poly1305 } from "@noble/ciphers/chacha";
import { blake3 } from "@noble/hashes/blake3";
import { encode } from "cborg";
import { createRelaySessionRuntime } from "../src/App";
import { clip, clipTimestamp, colorContrast, middleTruncate, promoteClipInList, type Clip } from "../src/clips";
import {
  endpoint,
  inspectUri,
  openClip,
  receive,
  sealClip,
  type Session,
} from "../src/relay";

// Independently sealed with RustCrypto and ciborium using the repository's
// unisync_protocol::WireMessage::PushPaste. All keys and contents are synthetic.
const envelope = {
  envelope_id: "de12e877-9edd-4ada-84c1-6a9577b0cf3a",
  circle_routing_tag: Array(32).fill(0xab),
  epoch: 1,
  nonce: Array(24).fill(0x42),
  ciphertext: Array.from(
    Buffer.from(
      "nSOO09K5hUxgEGMLDi/a0QWtSC3h7E/OMyrbIaZQwox7hPjUUa3Y0g8tfDSfQlJhMEueen2it/6P1WFNpWE0ocvpRDyjBr2IvT0oPKqB7mI37Zc6xRlrYdGsz9sDAsRsSHMTTRDJHUS5IT9vjc13jwIFWfW2kD9ESnxGZLUoAqg2l++Q8JVoNtnoEoCORCIlimGDZAnflHEnO+lsTwJ4YNzlRtlOUdLTTs5buOUWaJGh0/F5QTCG1S+vA72CPDFReYvECxpXwwb/4N8oIYhvPRg8a8PPhE6B/PR7vxcEoC9qOtBeTSlzG5CGfWXYdCAb7gZR7aNbGxwvNmWLEKrBLRHWa+jHnK4CZsgnhRlGsj0B37vzEeqTh/1bMaUyRoqhNqq7mmfsNnHPVYojLrA/7TN6Pj79zhdW7haznV9aQscLYR839bQo0n/YRXuxh2nesIMrnUwZaWP2WUKgjH2Sm5R86gtTyGizB6A1hkwkdje71OvRBmfRyWUbC86NnrBOqmfMZTF4mYOnMqPPknbMN1bEJLCOgFTVDBBbYljmZvhchEPZicfQ01e+6muNDJI53eIL3Kcha5ms8DjFcHVp2m74rY404eOZfjs5P5IZCOroKWRbOkTCNyzuy3BoXLMVCejDgq7FS3DRbX9KvFQxenIPCCWrmWwvbmUOAT1alD9NHP1hiuU7/CFQMLSVp7EtofCExxQd8d0znEFAMU0Q9kZ3OMuWb8C6BbpcPiLTFTTrrzZJMFA3ZipHSfjWCykHLZJrr3g7pvRunufpQ00hGcsZrvtm5dQAH7hoI+IaU/0sCKd/ySlrlGwTODhLCPVHYMK4Sm0jHLZSoTadNqLiQdVCTOZmW7YgXB4y3tad74tLI+0VoIkf9aMLsKaY7q+uSCWKT4njAuImgAke4beJcKMxXYrv",
      "base64",
    ),
  ),
  created_at_ms: 1796620407178,
  ttl_secs: 86400,
};

async function session(): Promise<Session> {
  return {
    base: "https://relay.invalid",
    token: "",
    tag: "ab".repeat(32),
    epoch: 1,
    fingerprint: "",
    afterSeq: 0,
    key: await crypto.subtle.importKey(
      "raw",
      new Uint8Array(32).fill(0x21),
      "HKDF",
      false,
      ["deriveBits"],
    ),
  };
}

async function sealRawRecord(access: Session, record: Record<string, unknown>) {
  const id = crypto.randomUUID();
  const nonce = crypto.getRandomValues(new Uint8Array(24));
  const tag = Uint8Array.from(access.tag.match(/../g)!, (s) => parseInt(s, 16));
  const uuid = Uint8Array.from(id.replaceAll("-", "").match(/../g)!, (s) =>
    parseInt(s, 16),
  );
  const epoch = new Uint8Array(8);
  new DataView(epoch.buffer).setBigUint64(0, BigInt(access.epoch));
  const suffix = [...uuid, ...epoch];
  const info = Uint8Array.from([
    ...new TextEncoder().encode("unisync-relay-item-key-v1"),
    ...suffix,
  ]);
  const key = new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: "HKDF", hash: "SHA-256", salt: tag, info },
      access.key,
      256,
    ),
  );
  const ciphertext = xchacha20poly1305(
    key,
    nonce,
    Uint8Array.from([...tag, ...suffix]),
  ).encrypt(encode({ PushPaste: record }));
  return {
    envelope_id: id,
    circle_routing_tag: Array.from(tag),
    epoch: access.epoch,
    nonce: Array.from(nonce),
    ciphertext: Array.from(ciphertext),
    created_at_ms: Date.now(),
    ttl_secs: 86400,
  };
}

describe("relay crypto and wire compatibility", () => {
  test("opens the native relay's authenticated CBOR clipboard record", async () => {
    const item = await openClip(await session(), envelope);
    expect(item?.text).toBe("Wire protocol fixture");
    expect(item?.kind).toBe("text");
  });

  test("rejects an altered envelope ID and ignores a different routing tag", async () => {
    const access = await session();
    await expect(
      openClip(access, { ...envelope, envelope_id: crypto.randomUUID() }),
    ).rejects.toThrow();
    expect(
      await openClip({ ...access, tag: "ff".repeat(32) }, envelope),
    ).toBeUndefined();
  });

  test("round-trips sealed clip and enforces UTF-8 byte cap for multi-byte text", async () => {
    const access = await session();
    const original = clip("Hello from UniSync Web", "text", "Browser");
    const sealed = await sealClip(access, original);
    const opened = await openClip(access, sealed);
    expect(opened?.text).toBe("Hello from UniSync Web");
    expect(opened?.kind).toBe("text");

    // A metadata update preserves capture time; a real recopy moves the clip.
    const now = Date.now();
    const yesterday = now - 24 * 60 * 60 * 1000;
    const edited = { ...original, created: yesterday, updated: now };
    const openedEdited = await openClip(access, await sealClip(access, edited));
    expect(clipTimestamp(openedEdited!)).toBe(yesterday);
    expect(openedEdited?.updated).toBe(now);

    const promoted = { ...edited, copied: now - 1 };
    const sealedPromoted = await sealClip(access, promoted);
    const openedPromoted = await openClip(access, sealedPromoted);
    expect(openedPromoted?.created).toBe(yesterday);
    expect(openedPromoted?.updated).toBe(now);
    expect(clipTimestamp(openedPromoted!)).toBe(now - 1);
    const invalid = { ...edited, copied: now + 1, promotedAt: now + 100 };
    const recovered = await openClip(access, await sealClip(access, invalid));
    expect(clipTimestamp(recovered!)).toBe(yesterday);
    expect(recovered?.updated).toBe(now);

    // 70,000 4-byte emoji = 140,000 UTF-16 code units (< 200,000) but 280,000 UTF-8 bytes (> 200,000)
    const multiByte = clip("🚀".repeat(70_000), "text", "Browser");
    expect(multiByte.text.length).toBeLessThan(200_000);
    await expect(sealClip(access, multiByte)).rejects.toThrow(/200 KB/);
  });

  test("a native re-copy keeps complete local text only if the preview matches the entire payload", async () => {
    const access = await session();
    const now = Date.now();
    const text = "📋".repeat(25_000);
    const bytes = new TextEncoder().encode(text);
    const prefix = bytes.slice(0, 8192);
    for (const [label, local, size, hash, keep] of [
      ["same", text, bytes.length, blake3(bytes), true],
      ["changed tail", text.slice(0, -2) + "🌍", bytes.length, blake3(bytes), false],
      ["wrong size", text, bytes.length + 1, blake3(bytes), false],
      ["missing hash", text, bytes.length, undefined, false],
    ] as const) {
      const incoming = await openClip(access, await sealRawRecord(access, {
        id: new Uint8Array(16).fill(0x11),
        created_hlc: { physical_ms: now }, updated_hlc: { physical_ms: now + 1 },
        primary_type: "Text", is_pinned: true,
        representations: [{
          rep_type: "Text", inline_data: Array.from(prefix), size_bytes: size,
          blob_ref: { total_size_bytes: size, ...(hash ? { blob_hash: Array.from(hash) } : {}) },
        }],
      }));
      expect(incoming?.textIsPreview).toBe(true);
      const original = { ...clip(local, "text", "Browser", false), id: incoming!.id, created: now, updated: now };
      let saved: Clip[] = [original];
      const runtime = createRelaySessionRuntime({
        transaction: async work => { await work(saved); },
        saveClips: async items => { saved = items; },
        notify: () => {}, onSessionChange: () => {}, onSyncingChange: () => {}, onClockBump: () => {},
        receiveImpl: async s => ({ clips: [incoming!], nextSeq: s.afterSeq + 1, skipped: 0, hasMore: false }),
      });
      runtime.connect(access);
      const stop = runtime.startSync(false);
      try {
        await runtime.transfer();
        expect(saved[0].updated).toBe(now + 1);
        expect(saved[0].pinned).toBe(true);
        expect(saved[0]).not.toHaveProperty("previewOf");
        expect(Boolean(saved[0].textIsPreview), label).toBe(!keep);
        expect(saved[0].text).toBe(keep ? text : new TextDecoder().decode(prefix));
      } finally {
        stop();
      }
    }
  });

  test("decodes native blob_ref Image thumbnail and File manifest clips instead of dropping them", async () => {
    const access = await session();
    const now = Date.now();
    const tinyPng = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    const imageEnv = await sealRawRecord(access, {
      id: new Uint8Array(16).fill(0x11),
      origin_device_id: Array(16).fill(0x22),
      created_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
      updated_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
      primary_type: "Image",
      representations: [
        {
          rep_type: "Image",
          mime_type: "image/png",
          inline_data: null,
          blob_ref: {
            total_size_bytes: 2_500_000,
            image_width: 1920,
            image_height: 1080,
            thumbnail_bytes: tinyPng,
            file_name: "mockup.png",
          },
          size_bytes: 2_500_000,
        },
      ],
      source_app_name: "Studio Mac",
      is_code_snippet: false,
      is_pinned: true,
      is_deleted: false,
      tags: ["design"],
      total_size_bytes: 2_500_000,
    });
    const imageClip = await openClip(access, imageEnv);
    expect(imageClip?.kind).toBe("image");
    expect(imageClip?.lazy).toBe(true);
    expect(imageClip?.sizeBytes).toBe(2_500_000);
    expect(imageClip?.imageWidth).toBe(1920);
    expect(imageClip?.imageHeight).toBe(1080);
    expect(imageClip?.blob).toBeInstanceOf(Blob);
    expect(imageClip?.blob?.type).toBe("image/png");
    expect(imageClip?.pinned).toBe(true);
    expect(imageClip?.tags).toEqual(["design"]);
    // Re-uploading a lazy native image thumbnail must be rejected even when preview blob is present.
    await expect(sealClip(access, imageClip!)).rejects.toThrow(/On-demand attachments/);

    // Verify WebP & JPEG thumbnail magic-byte MIME sniffing
    const webpThumb = new Uint8Array([
      0x52, 0x49, 0x46, 0x46, 0x10, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50,
    ]);
    const webpEnv = await sealRawRecord(access, {
      id: new Uint8Array(16).fill(0x12),
      origin_device_id: Array(16).fill(0x22),
      created_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
      updated_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
      primary_type: "Image",
      representations: [
        {
          rep_type: "Image",
          mime_type: "image/webp",
          inline_data: null,
          blob_ref: { total_size_bytes: 500_000, thumbnail_bytes: webpThumb },
          size_bytes: 500_000,
        },
      ],
      source_app_name: "Pixel",
      is_code_snippet: false,
      is_pinned: false,
      is_deleted: false,
      tags: [],
      total_size_bytes: 500_000,
    });
    const webpClip = await openClip(access, webpEnv);
    expect(webpClip?.blob?.type).toBe("image/webp");

    const jpegThumb = new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10]);
    const jpegEnv = await sealRawRecord(access, {
      id: new Uint8Array(16).fill(0x13),
      origin_device_id: Array(16).fill(0x22),
      created_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
      updated_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
      primary_type: "Image",
      representations: [
        {
          rep_type: "Image",
          mime_type: "image/jpeg",
          inline_data: null,
          blob_ref: { total_size_bytes: 600_000, thumbnail_bytes: jpegThumb },
          size_bytes: 600_000,
        },
      ],
      source_app_name: "Camera",
      is_code_snippet: false,
      is_pinned: false,
      is_deleted: false,
      tags: [],
      total_size_bytes: 600_000,
    });
    const jpegClip = await openClip(access, jpegEnv);
    expect(jpegClip?.blob?.type).toBe("image/jpeg");

    const fileEnv = await sealRawRecord(access, {
      id: new Uint8Array(16).fill(0x33),
      origin_device_id: Array(16).fill(0x22),
      created_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
      updated_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
      primary_type: "File",
      representations: [
        {
          rep_type: "File",
          mime_type: "application/zip",
          inline_data: null,
          blob_ref: {
            total_size_bytes: 12_345_678,
            file_name: "release-bundle.zip",
            file_manifest: [
              { relative_path: "release-bundle/README.md", size_bytes: 4096, is_dir: false },
              { relative_path: "release-bundle/assets", size_bytes: 0, is_dir: true },
            ],
          },
          size_bytes: 12_345_678,
        },
      ],
      source_app_name: "Lab Workstation",
      is_code_snippet: false,
      is_pinned: false,
      is_deleted: false,
      tags: [],
      total_size_bytes: 12_345_678,
    });
    const fileClip = await openClip(access, fileEnv);
    expect(fileClip?.kind).toBe("file");
    expect(fileClip?.lazy).toBe(true);
    expect(fileClip?.name).toBe("release-bundle.zip");
    expect(fileClip?.sizeBytes).toBe(12_345_678);
    expect(fileClip?.fileManifest).toEqual([
      { path: "release-bundle/README.md", size: 4096, isDir: false },
      { path: "release-bundle/assets", size: 0, isDir: true },
    ]);
  });

  test("prefers plain Text representation for native Rtf records", async () => {
    const access = await session();
    const now = Date.now();
    const rtfEnv = await sealRawRecord(access, {
      id: new Uint8Array(16).fill(0x44),
      origin_device_id: Array(16).fill(0x22),
      created_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
      updated_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
      primary_type: "Rtf",
      representations: [
        {
          rep_type: "Rtf",
          mime_type: "text/rtf",
          inline_data: Array.from(new TextEncoder().encode("{\\rtf1\\ansi Hello}")),
          blob_ref: null,
          size_bytes: 18,
        },
        {
          rep_type: "Text",
          mime_type: "text/plain",
          inline_data: Array.from(new TextEncoder().encode("Hello formatted world")),
          blob_ref: null,
          size_bytes: 21,
        },
      ],
      source_app_name: "Pages",
      is_code_snippet: false,
      is_pinned: false,
      is_deleted: false,
      tags: [],
      total_size_bytes: 39,
    });
    const opened = await openClip(access, rtfEnv);
    expect(opened?.kind).toBe("text");
    expect(opened?.text).toBe("Hello formatted world");
  });

  test("endpoint accepts HTTPS and loopback HTTP relays and rejects remote HTTP or credentials", () => {
    expect(endpoint("https://relay.example.com/")).toBe("https://relay.example.com");
    expect(endpoint("http://localhost:8787/")).toBe("http://localhost:8787");
    expect(endpoint("http://127.0.0.1:8787")).toBe("http://127.0.0.1:8787");
    expect(endpoint("http://[::1]:8787/")).toBe("http://[::1]:8787");
    expect(() => endpoint("http://relay.example.com")).toThrow();
    expect(() => endpoint("https://user:pass@relay.example.com")).toThrow();
    expect(() => endpoint("https://relay.example.com?foo=1")).toThrow();
  });

  test("receive advances sequenced mailbox cursor and falls back to legacy /v1/envelopes on 404", async () => {
    const access = await session();
    const originalFetch = globalThis.fetch;
    try {
      const requestedUrls: string[] = [];
      globalThis.fetch = (async (input: RequestInfo | URL) => {
        const url = String(input);
        requestedUrls.push(url);
        return new Response(
          JSON.stringify([{ sequence: 42, envelope }]),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }) as typeof fetch;

      const seqResult = await receive(access);
      expect(requestedUrls[0]).toContain(`/v1/mailboxes/${access.tag}?after_seq=0&limit=100`);
      expect(seqResult.nextSeq).toBe(42);
      expect(seqResult.clips).toHaveLength(1);
      expect(seqResult.clips[0].text).toBe("Wire protocol fixture");

      // Legacy 404 fallback
      requestedUrls.length = 0;
      globalThis.fetch = (async (input: RequestInfo | URL) => {
        const url = String(input);
        requestedUrls.push(url);
        if (url.includes("/v1/mailboxes/")) {
          return new Response("Not Found", { status: 404 });
        }
        return new Response(JSON.stringify([envelope]), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }) as typeof fetch;

      const legacyResult = await receive(access);
      expect(requestedUrls[0]).toContain("/v1/mailboxes/");
      expect(requestedUrls[1]).toContain(`/v1/envelopes/${access.tag}`);
      expect(legacyResult.clips).toHaveLength(1);
      expect(legacyResult.nextSeq).toBe(0);
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  test("inspects the v1 invitation without deriving a Circle identity from its device or secret", () => {
    const raw = encode({
      protocol_version: 1,
      device_name: "Test device",
      device_id: Array(16).fill(1),
      pake_secret: Array(16).fill(2),
      expires_at_ms: 1,
      endpoints: [],
    });
    const invitation = inspectUri(
      "unisync://pair/v1/" + Buffer.from(raw).toString("base64url"),
    );
    expect(invitation.device).toBe("Test device");
    expect(invitation.fingerprint).toBe("01".repeat(16));
    expect(invitation.expired).toBe(true);
    expect(invitation.circle).toBe("Not included in invitation");
    expect(inspectUri.bind(null, "unisync://pair/v1/abc")).toThrow();
  });
});

describe("web clip presentation helpers", () => {
  test("middleTruncate preserves file extensions on long names", () => {
    const out = middleTruncate("quarterly-enterprise-architecture-report-2026.pdf", 24);
    expect(out.length).toBeLessThanOrEqual(24);
    expect(out.endsWith(".pdf")).toBe(true);
    expect(out).toContain("…");
    expect(middleTruncate("short.txt", 24)).toBe("short.txt");
  });

  test("colorContrast calculates WCAG contrast ratios and grades accurately", () => {
    const black = colorContrast("#000000");
    expect(black.vsWhite).toBeCloseTo(21, 1);
    expect(black.whiteGrade).toBe("AAA");
    expect(black.vsDark).toBeLessThan(1.2);
    expect(black.darkGrade).toBe("Fail");
    const indigo = colorContrast("#6366f1");
    expect(indigo.vsWhite).toBeGreaterThan(4.4);
    expect(indigo.vsDark).toBeGreaterThan(4.2);
    expect(indigo.darkGrade).toBe("AA Large");
    const white = colorContrast("#ffffff");
    expect(white.vsDark).toBeGreaterThan(19);
    expect(white.darkGrade).toBe("AAA");
    expect(white.vsWhite).toBe(1);
    expect(white.whiteGrade).toBe("Fail");
  });

  test("promoteClipInList promotes older clips to the top without duplicating rows", () => {
    const now = 2_000_000_000;
    const yesterday = now - 86_400_000;
    const pinnedOld = { ...clip("pinned old"), id: "p-old", pinned: true, created: yesterday, updated: yesterday };
    const pinnedNew = { ...clip("pinned new"), id: "p-new", pinned: true, created: now - 10, updated: now - 10 };
    const today = { ...clip("today"), id: "today", created: now - 5, updated: now - 5 };
    const old = { ...clip("yesterday"), id: "old", created: yesterday, updated: yesterday };

    const afterUnpinned = promoteClipInList([pinnedNew, pinnedOld, today, old], "old", now);
    expect(afterUnpinned.map((c) => c.id)).toEqual(["p-new", "p-old", "old", "today"]);
    expect(afterUnpinned.find((c) => c.id === "old")?.created).toBe(yesterday);
    expect(clipTimestamp(afterUnpinned.find((c) => c.id === "old")!)).toBeGreaterThanOrEqual(now);

    const afterPinned = promoteClipInList(afterUnpinned, "p-old", now);
    expect(afterPinned.map((c) => c.id)).toEqual(["p-old", "p-new", "old", "today"]);
  });
});
