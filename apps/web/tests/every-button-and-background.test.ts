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

  test("does NOT advance afterSeq when onReceive throws, surfaces manual errors, queues concurrent uploads, and resets syncing on stop()", async () => {
    const session = await makeSession({ afterSeq: 5 });
    let shouldFailPersist = true;
    let shouldFailFetch = false;
    const syncingStates: boolean[] = [];
    const seenErrors: unknown[] = [];

    const controller = createRelaySyncController({
      session,
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      onSyncingChange: (s) => syncingStates.push(s),
      onError: (e) => seenErrors.push(e),
      receiveImpl: async (s) => {
        if (shouldFailFetch) throw new Error("HTTP 401 unauthorized");
        return {
          clips: [clip("Incoming", "text", "Circle", false, "personal")],
          skipped: 0,
          nextSeq: s.afterSeq + 3,
          hasMore: false,
        };
      },
      onReceive: async () => {
        if (shouldFailPersist) throw new Error("IndexedDB quota exceeded");
      },
    });

    // 1. Vault write failure MUST keep afterSeq at 5 (never lose clip!)
    await controller.triggerReceive();
    expect(controller.getAfterSeq()).toBe(5);
    expect(seenErrors.length).toBe(1);

    // 2. Once persist recovers, afterSeq advances cleanly to 8
    shouldFailPersist = false;
    const okRes = await controller.triggerReceive();
    expect(okRes?.nextSeq).toBe(8);
    expect(controller.getAfterSeq()).toBe(8);

    // 3. Manual receive with throwOnError surfaces HTTP 401
    shouldFailFetch = true;
    await expect(controller.triggerReceive({ throwOnError: true })).rejects.toThrow(/401/);

    // 4. Piggybacked catch-up error must NOT fail an already-succeeded upload, and concurrent uploads are serialized (never dropped!)
    const order: string[] = [];
    const u1 = controller.runExclusive(async () => {
      order.push("u1-start");
      await new Promise((r) => setTimeout(r, 15));
      order.push("u1-end");
      return "first";
    });
    // Queue catch-up while u1 is in flight AND queue a 2nd upload u2
    await controller.triggerReceive();
    const u2 = controller.runExclusive(async () => {
      order.push("u2-start");
      order.push("u2-end");
      return "second";
    });
    expect(await u1).toBe("first");
    expect(await u2).toBe("second");
    expect(order).toEqual(["u1-start", "u1-end", "u2-start", "u2-end"]);

    // 5. stop() during an in-flight operation immediately clears syncing=false and late settle does not clobber
    let releaseSlow!: () => void;
    const slowPromise = controller.runExclusive(async () => {
      await new Promise<void>((r) => {
        releaseSlow = r;
      });
      return "late";
    });
    expect(controller.isSyncing()).toBe(true);
    controller.stop();
    expect(syncingStates[syncingStates.length - 1]).toBe(false);
    releaseSlow();
    await slowPromise;
    expect(syncingStates[syncingStates.length - 1]).toBe(false);
  });

  test("aggregates received clips across multi-round catch-up and fires timer-driven hidden polling", async () => {
    const session = await makeSession({ afterSeq: 0 });
    let call = 0;
    const delivered: string[] = [];
    const controller = createRelaySyncController({
      session,
      visibleIntervalMs: 50,
      hiddenIntervalMs: 50,
      isHidden: () => true,
      receiveImpl: async (s) => {
        call += 1;
        if (call === 1) {
          return {
            clips: [],
            skipped: 1,
            nextSeq: 1,
            hasMore: true,
          };
        }
        if (call === 2) {
          return {
            clips: [clip("Round 2 clip", "text", "Circle", false, "work")],
            skipped: 0,
            nextSeq: 2,
            hasMore: false,
          };
        }
        return {
          clips: [clip("Timer poll clip", "text", "Circle", false, "personal")],
          skipped: 0,
          nextSeq: s.afterSeq + 1,
          hasMore: false,
        };
      },
      onReceive: (res) => {
        for (const c of res.clips) delivered.push(c.text);
      },
    });

    const agg = await controller.triggerReceive();
    expect(agg?.clips).toHaveLength(1);
    expect(agg?.skipped).toBe(1);
    expect(agg?.nextSeq).toBe(2);

    // Timer-driven hidden polling fires automatically without wake event
    controller.start(false);
    await new Promise((r) => setTimeout(r, 90));
    controller.stop();
    expect(delivered).toContain("Timer poll clip");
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
      "components/ClipView.tsx",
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
