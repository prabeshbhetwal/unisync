import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { clip, fileClip } from "../src/clips";
import {
  createRelaySyncController,
  openClip,
  sameRelaySession,
  sealClip,
  type ReceiveResult,
  type Session,
} from "../src/relay";

const webSrcDir = new URL("../src/", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");

async function makeSession(overrides: Partial<Session> = {}): Promise<Session> {
  return {
    base: "http://127.0.0.1:8787",
    token: "test-token",
    tag: "ab".repeat(32),
    epoch: 1,
    fingerprint: "1111 2222 3333 4444 5555 6666",
    afterSeq: 0,
    key: await crypto.subtle.importKey(
      "raw",
      new Uint8Array(32).fill(0x21),
      "HKDF",
      false,
      ["deriveBits"],
    ),
    ...overrides,
  };
}

describe("RelaySyncController background tab survival & concurrency", () => {
  test("sameRelaySession matches identity regardless of afterSeq object updates", async () => {
    const s1 = await makeSession({ afterSeq: 0 });
    const s2 = { ...s1, afterSeq: 42 };
    const otherEpoch = { ...s1, epoch: 2 };
    const otherTag = { ...s1, tag: "cd".repeat(32) };

    expect(sameRelaySession(s1, s2)).toBe(true);
    expect(sameRelaySession(s1, otherEpoch)).toBe(false);
    expect(sameRelaySession(s1, otherTag)).toBe(false);
    expect(sameRelaySession(s1, undefined)).toBe(false);
  });

  test("continues polling while hidden, queues catch-up during upload, and reconciles monotonically", async () => {
    const session = await makeSession({ afterSeq: 0 });
    let hidden = true;
    let pollCalls = 0;
    const seenCursors: number[] = [];
    const deliveredIds: string[] = [];

    const makeClip = (n: number) => ({
      ...clip(`Incoming clip ${n}`, "text", "Circle · Peer", false, n % 2 === 0 ? "work" : "personal"),
      id: `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`,
    });

    const controller = createRelaySyncController({
      session,
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      isHidden: () => hidden,
      receiveImpl: async (s): Promise<ReceiveResult> => {
        pollCalls += 1;
        seenCursors.push(s.afterSeq);
        if (pollCalls === 1) {
          // Simulate page 1 full batch with hasMore: true
          return { clips: [makeClip(1)], skipped: 0, nextSeq: 1, hasMore: true };
        }
        if (pollCalls === 2) {
          return { clips: [makeClip(2)], skipped: 0, nextSeq: 2, hasMore: false };
        }
        if (pollCalls === 3) {
          return { clips: [makeClip(3), makeClip(4)], skipped: 0, nextSeq: 4, hasMore: false };
        }
        return { clips: [], skipped: 0, nextSeq: s.afterSeq, hasMore: false };
      },
      onReceive: (result) => {
        for (const c of result.clips) deliveredIds.push(c.id);
      },
    });

    // Initial catch-up drains hasMore immediately while hidden
    controller.start(false);
    await controller.triggerReceive();
    expect(pollCalls).toBe(2);
    expect(seenCursors).toEqual([0, 1]);
    expect(controller.getAfterSeq()).toBe(2);
    expect(deliveredIds).toHaveLength(2);

    // Concurrent triggerReceive while busy uploading (runExclusive) queues catch-up instead of dropping!
    let finishUpload!: () => void;
    const uploadGate = new Promise<void>((resolve) => {
      finishUpload = resolve;
    });
    const uploadPromise = controller.runExclusive(async () => {
      await uploadGate;
      return "uploaded";
    });
    // Trigger receive while upload is still in flight
    const concurrentRes = await controller.triggerReceive();
    expect(concurrentRes).toBeUndefined();
    expect(controller.hasPendingCatchUp()).toBe(true);

    // Finish upload -> queued catch-up runs automatically right after!
    finishUpload();
    expect(await uploadPromise).toBe("uploaded");
    expect(pollCalls).toBe(3);
    expect(seenCursors).toEqual([0, 1, 2]);
    expect(controller.getAfterSeq()).toBe(4);
    expect(deliveredIds).toHaveLength(4);

    // Waking tab to visible works cleanly
    hidden = false;
    await controller.triggerReceive();
    expect(pollCalls).toBe(4);
    expect(seenCursors[3]).toBe(4);
    expect(controller.getAfterSeq()).toBe(4);

    controller.stop();
  });
});

describe("Binary attachment encrypted round-trip", () => {
  test("round-trips binary attachment bytes and MIME type intact via sealClip -> openClip", async () => {
    const access = await makeSession();
    const binaryPayload = new Uint8Array(4096);
    for (let i = 0; i < binaryPayload.length; i++) {
      binaryPayload[i] = (i * 37 + 13) & 0xff;
    }
    const blob = new Blob([binaryPayload], { type: "application/octet-stream" });
    const item = fileClip(blob, "payload.bin", "work");
    const sealed = await sealClip(access, item);
    const opened = await openClip(access, sealed);

    expect(opened).toBeDefined();
    expect(opened?.kind).toBe("file");
    expect(opened?.space).toBe("work");
    expect(opened?.blob?.type).toBe("application/octet-stream");
    const roundTripped = new Uint8Array(await opened!.blob!.arrayBuffer());
    expect(roundTripped).toEqual(binaryPayload);
  });

  test("rejects oversized binary attachment above 200 KB relay limit", async () => {
    const access = await makeSession();
    const oversized = new Uint8Array(210_000);
    const item = fileClip(new Blob([oversized], { type: "application/octet-stream" }), "big.bin");
    await expect(sealClip(access, item)).rejects.toThrow(/200 KB/);
  });
});

describe("Web Companion button & action audit", () => {
  test("every <button> across App.tsx and all components is wired (has onClick or type=submit)", () => {
    const files = [
      "App.tsx",
      "components/RelayPanel.tsx",
      "components/InlineClipRow.tsx",
      "components/Inspector.tsx",
      "components/Downloads.tsx",
      "components/Appearance.tsx",
      "components/UpdateNotice.tsx",
      "components/ReceiptBadge.tsx",
      "components/ErrorBoundary.tsx",
    ];
    for (const rel of files) {
      const src = readFileSync(join(webSrcDir, rel), "utf8");
      // Scan each JSX <button ...> opening tag respecting nested braces `{...}` and quotes.
      let idx = 0;
      while ((idx = src.indexOf("<button", idx)) !== -1) {
        const nextChar = src[idx + 7] || "";
        if (!/\s|>|\//.test(nextChar)) {
          idx += 7;
          continue;
        }
        let end = idx + 7;
        let braceDepth = 0;
        let quote: string | null = null;
        while (end < src.length) {
          const ch = src[end];
          if (quote) {
            if (ch === "\\" && end + 1 < src.length) {
              end += 2;
              continue;
            }
            if (ch === quote) quote = null;
          } else if (ch === '"' || ch === "'") {
            quote = ch;
          } else if (ch === "{") {
            braceDepth += 1;
          } else if (ch === "}") {
            braceDepth = Math.max(0, braceDepth - 1);
          } else if (ch === ">" && braceDepth === 0) {
            break;
          }
          end += 1;
        }
        const tag = src.slice(idx, end + 1);
        const wired =
          tag.includes("onClick=") ||
          /type\s*=\s*["']submit["']/.test(tag);
        if (!wired) {
          throw new Error(`Unwired <button> in ${rel}: ${tag.slice(0, 120)}`);
        }
        idx = end + 1;
      }
      // Ensure no dead empty arrow click handlers exist
      expect(src).not.toMatch(/onClick=\{\(\)\s*=>\s*\{\s*\}\}/);
    }
  });

  test("Downloads.tsx defensively guards non-array release.assets", () => {
    const src = readFileSync(join(webSrcDir, "components/Downloads.tsx"), "utf8");
    expect(src).toContain("Array.isArray(release?.assets)");
  });

  test("App.tsx wires RelaySyncController for background catch-up and RelayPanel shows sequence progress", () => {
    const appSrc = readFileSync(join(webSrcDir, "App.tsx"), "utf8");
    const relayPanelSrc = readFileSync(join(webSrcDir, "components/RelayPanel.tsx"), "utf8");
    expect(appSrc).toContain("createRelaySyncController");
    expect(appSrc).toContain("sameRelaySession");
    expect(appSrc).toContain("runExclusive");
    expect(relayPanelSrc).toContain("session.afterSeq");
  });
});
