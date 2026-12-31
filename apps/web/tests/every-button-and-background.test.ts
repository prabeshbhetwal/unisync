import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { clip, clipTimestamp, copyClip, fileClip, promoteClipInList, type Clip } from "../src/clips";
import {
  createRelaySessionRuntime,
  createWorkspaceTransaction,
  formatRelayReceiveNotice,
  updateStoredClip,
} from "../src/App";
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

  test("Defect 4a: repeated HTTP 500s on leading/queued runExclusive uploads and failed receives NEVER strand subsequent uploads", async () => {
    const session = await makeSession({ afterSeq: 0 });
    const executed: string[] = [];

    let releaseFirst!: () => void;
    const firstGate = new Promise<void>((resolve) => {
      releaseFirst = resolve;
    });

    const controller = createRelaySyncController({
      session,
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      receiveImpl: async (s) => ({
        clips: [],
        skipped: 0,
        nextSeq: s.afterSeq,
        hasMore: false,
      }),
      onReceive: () => {},
    });

    // Enqueue 5 uploads while the leading upload is in-flight; #1, #2, #4 throw HTTP 500 while #3 and #5 succeed.
    const u1 = controller.runExclusive(async () => {
      executed.push("u1");
      await firstGate;
      throw new Error("Relay rejected the clip (HTTP 500).");
    });
    const u2 = controller.runExclusive(async () => {
      executed.push("u2");
      throw new Error("Relay rejected the clip (HTTP 500).");
    });
    const u3 = controller.runExclusive(async () => {
      executed.push("u3");
      return "ok-3";
    });
    const u4 = controller.runExclusive(async () => {
      executed.push("u4");
      throw new Error("Relay rejected the clip (HTTP 500).");
    });
    const u5 = controller.runExclusive(async () => {
      executed.push("u5");
      return "ok-5";
    });

    releaseFirst();

    const settled = await Promise.allSettled([u1, u2, u3, u4, u5]);
    expect(executed).toEqual(["u1", "u2", "u3", "u4", "u5"]);
    expect(settled[0].status).toBe("rejected");
    expect((settled[0] as PromiseRejectedResult).reason).toMatchObject({
      message: expect.stringContaining("HTTP 500"),
    });
    expect(settled[1].status).toBe("rejected");
    expect(settled[2]).toEqual({ status: "fulfilled", value: "ok-3" });
    expect(settled[3].status).toBe("rejected");
    expect(settled[4]).toEqual({ status: "fulfilled", value: "ok-5" });
    expect(controller.isSyncing()).toBe(false);

    // Also verify a leading failed receive (HTTP 500) NEVER strands queued uploads behind it.
    let releaseFailReceive!: () => void;
    const failReceiveGate = new Promise<void>((resolve) => {
      releaseFailReceive = resolve;
    });
    const afterReceiveErrors: unknown[] = [];
    const controller2 = createRelaySyncController({
      session,
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      receiveImpl: async () => {
        await failReceiveGate;
        throw new Error("Mailbox returned HTTP 500");
      },
      onReceive: () => {},
      onError: (e) => afterReceiveErrors.push(e),
    });

    const failingReceive = controller2.triggerReceive({ throwOnError: true });
    const queuedUpload = controller2.runExclusive(async () => "after-receive-500");
    releaseFailReceive();

    await expect(failingReceive).rejects.toThrow(/HTTP 500/);
    expect(await queuedUpload).toBe("after-receive-500");
    expect(afterReceiveErrors).toHaveLength(1);
    expect(controller2.isSyncing()).toBe(false);

    controller.stop();
    controller2.stop();
  });

  test("Defect 4b: 8 consecutive queued uploads while hidden fairly interleave hidden-tab polling (bounded starvation)", async () => {
    const session = await makeSession({ afterSeq: 0 });
    const timeline: string[] = [];
    let pollCount = 0;

    const controller = createRelaySyncController({
      session,
      visibleIntervalMs: 500,
      hiddenIntervalMs: 40,
      isHidden: () => true,
      receiveImpl: async (s) => {
        pollCount += 1;
        timeline.push(`poll-${pollCount}`);
        return {
          clips: [clip(`Hidden poll ${pollCount}`, "text", "Circle", false, "personal")],
          skipped: 0,
          nextSeq: s.afterSeq + 1,
          hasMore: false,
        };
      },
      onReceive: () => {},
    });

    controller.start(false);

    // Enqueue 8 consecutive uploads (20ms each = ~160ms total > hiddenIntervalMs=40ms),
    // including an HTTP 500 failure mid-burst, WITHOUT calling triggerReceive() manually.
    const uploads = Array.from({ length: 8 }, (_, idx) => {
      const n = idx + 1;
      return controller.runExclusive(async () => {
        await new Promise((r) => setTimeout(r, 22));
        timeline.push(`upload-${n}`);
        if (n === 3) {
          throw new Error("Relay rejected the clip (HTTP 500).");
        }
        return `done-${n}`;
      });
    });

    const results = await Promise.allSettled(uploads);
    controller.stop();

    // Every upload except #3 succeeded; #3 rejected without stranding #4..#8.
    expect(results[2].status).toBe("rejected");
    for (let i = 0; i < 8; i++) {
      if (i === 2) continue;
      expect(results[i]).toEqual({ status: "fulfilled", value: `done-${i + 1}` });
    }

    // Hidden polling MUST have interleaved multiple times BEFORE the 8th upload finished!
    const lastUploadIdx = timeline.indexOf("upload-8");
    const pollsBeforeLastUpload = timeline
      .slice(0, lastUploadIdx)
      .filter((entry) => entry.startsWith("poll-"));
    expect(pollsBeforeLastUpload.length).toBeGreaterThanOrEqual(2);
    expect(controller.getAfterSeq()).toBeGreaterThanOrEqual(2);
  });

  test("Defect 5: manual triggerReceive({ throwOnError: true }) during an in-flight upload awaits real ReceiveResult and surfaces HTTP 401", async () => {
    const session = await makeSession({ afterSeq: 0 });
    let mode: "multi-round" | "http-401" = "multi-round";
    let round = 0;
    const receivedIds: string[] = [];

    const makeIncoming = (n: number) => ({
      ...clip(`Manual clip ${n}`, "text", "Circle · Peer", false, "personal"),
      id: `00000000-0000-4000-9000-${String(n).padStart(12, "0")}`,
    });

    const controller = createRelaySyncController({
      session,
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      receiveImpl: async () => {
        if (mode === "http-401") {
          throw new Error("Mailbox returned HTTP 401");
        }
        round += 1;
        if (round === 1) {
          return {
            clips: [makeIncoming(1), makeIncoming(2)],
            skipped: 0,
            nextSeq: 2,
            hasMore: true,
          };
        }
        return {
          clips: [makeIncoming(3)],
          skipped: 1,
          nextSeq: 3,
          hasMore: false,
        };
      },
      onReceive: (res) => {
        for (const c of res.clips) receivedIds.push(c.id);
      },
    });

    // 1. Success path: manual receive called during in-flight upload awaits and returns aggregated ReceiveResult (never undefined)
    let releaseUpload1!: () => void;
    const upload1 = controller.runExclusive(async () => {
      await new Promise<void>((r) => {
        releaseUpload1 = r;
      });
      return "u1-sent";
    });

    let manualSettledEarly = false;
    const manualSuccess = controller
      .triggerReceive({ throwOnError: true })
      .then((res) => {
        manualSettledEarly = true;
        return res;
      });

    // Give microtasks a turn while upload1 is still in flight: manualSuccess MUST still be pending!
    await Promise.resolve();
    await Promise.resolve();
    expect(manualSettledEarly).toBe(false);
    expect(controller.hasPendingCatchUp()).toBe(true);

    releaseUpload1();
    const [u1Res, recvRes] = await Promise.all([upload1, manualSuccess]);
    expect(u1Res).toBe("u1-sent");
    expect(recvRes).toBeDefined();
    expect(recvRes?.clips).toHaveLength(3);
    expect(recvRes?.skipped).toBe(1);
    expect(recvRes?.nextSeq).toBe(3);
    expect(recvRes?.hasMore).toBe(false);
    expect(receivedIds).toHaveLength(3);

    // 2. Auth failure path: manual receive called during in-flight upload MUST reject with HTTP 401,
    //    while NOT failing the already-succeeded upload and NOT stranding subsequent queued uploads!
    mode = "http-401";
    let releaseUpload2!: () => void;
    const upload2 = controller.runExclusive(async () => {
      await new Promise<void>((r) => {
        releaseUpload2 = r;
      });
      return "u2-sent";
    });
    const manual401 = controller.triggerReceive({ throwOnError: true });
    const upload3 = controller.runExclusive(async () => "u3-sent");

    releaseUpload2();
    const [u2Res, manual401Settled, u3Res] = await Promise.all([
      upload2,
      manual401.then(
        (v) => ({ ok: true as const, v }),
        (err) => ({ ok: false as const, err }),
      ),
      upload3,
    ]);

    expect(u2Res).toBe("u2-sent");
    expect(u3Res).toBe("u3-sent");
    expect(manual401Settled.ok).toBe(false);
    if (!manual401Settled.ok) {
      expect(String(manual401Settled.err)).toContain("HTTP 401");
    }

    // 3. stop() cleanly unblocks any pending manual receive and queued upload with undefined (never hangs)
    let releaseUpload4!: () => void;
    const upload4 = controller.runExclusive(async () => {
      await new Promise<void>((r) => {
        releaseUpload4 = r;
      });
      return "u4-sent";
    });
    const pendingManualOnStop = controller.triggerReceive({ throwOnError: true });
    const pendingUploadOnStop = controller.runExclusive(async () => "u5-never");

    controller.stop();
    expect(await pendingManualOnStop).toBeUndefined();
    expect(await pendingUploadOnStop).toBeUndefined();
    releaseUpload4();
    await upload4;
  });

  test("Defect 5b: manual triggerReceive({ throwOnError: true }) during an in-flight background receive awaits follow-up ReceiveResult and surfaces HTTP 401", async () => {
    const session = await makeSession({ afterSeq: 0 });
    let call = 0;
    let releaseBg1!: () => void;
    let releaseBg2!: () => void;
    const makeIncoming = (n: number) => ({
      ...clip(`Receive clip ${n}`, "text", "Circle · Peer", false, "personal"),
      id: `00000000-0000-4000-b000-${String(n).padStart(12, "0")}`,
    });

    const controller = createRelaySyncController({
      session,
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      receiveImpl: async (s): Promise<ReceiveResult> => {
        call += 1;
        if (call === 1) {
          // Background receive #1 (gated)
          await new Promise<void>((r) => {
            releaseBg1 = r;
          });
          return {
            clips: [makeIncoming(1)],
            skipped: 0,
            nextSeq: 1,
            hasMore: false,
          };
        }
        if (call === 2) {
          // Follow-up manual sweep round 1 (2 clips, hasMore: true)
          return {
            clips: [makeIncoming(2), makeIncoming(3)],
            skipped: 0,
            nextSeq: 3,
            hasMore: true,
          };
        }
        if (call === 3) {
          // Follow-up manual sweep round 2 (1 clip, hasMore: false -> 3 total!)
          return {
            clips: [makeIncoming(4)],
            skipped: 0,
            nextSeq: 4,
            hasMore: false,
          };
        }
        if (call === 4) {
          // Background receive #2 (gated)
          await new Promise<void>((r) => {
            releaseBg2 = r;
          });
          return {
            clips: [],
            skipped: 0,
            nextSeq: s.afterSeq,
            hasMore: false,
          };
        }
        // Follow-up manual sweep hits HTTP 401
        throw new Error("Mailbox returned HTTP 401");
      },
      onReceive: () => {},
    });

    // 1. Success path: manual receive invoked while background receive is in-flight
    const bg1 = controller.triggerReceive();
    let settledEarly = false;
    const manual1 = controller
      .triggerReceive({ throwOnError: true })
      .then((res) => {
        settledEarly = true;
        return res;
      });
    await Promise.resolve();
    await Promise.resolve();
    expect(settledEarly).toBe(false);

    releaseBg1();
    const [bg1Res, manual1Res] = await Promise.all([bg1, manual1]);
    expect(bg1Res?.clips).toHaveLength(1);
    expect(bg1Res?.nextSeq).toBe(1);
    expect(manual1Res).toBeDefined();
    expect(manual1Res?.clips).toHaveLength(3);
    expect(manual1Res?.nextSeq).toBe(4);
    expect(manual1Res?.hasMore).toBe(false);
    expect(controller.getAfterSeq()).toBe(4);

    // 2. Auth failure path: manual receive invoked while background receive is in-flight surfaces HTTP 401
    const bg2 = controller.triggerReceive();
    const manual401 = controller.triggerReceive({ throwOnError: true });
    releaseBg2();

    const [bg2Res, manual401Settled] = await Promise.all([
      bg2,
      manual401.then(
        (v) => ({ ok: true as const, v }),
        (err) => ({ ok: false as const, err }),
      ),
    ]);
    expect(bg2Res?.nextSeq).toBe(4);
    expect(manual401Settled.ok).toBe(false);
    if (!manual401Settled.ok) {
      expect(String(manual401Settled.err)).toContain("HTTP 401");
    }

    controller.stop();
  });

  test("onSyncingChange(false) re-entrant runExclusive does not clobber inFlight or schedule a redundant poll timer", async () => {
    const session = await makeSession({ afterSeq: 0 });
    let pollCalls = 0;
    let releaseReentrant!: () => void;
    let reentrantPromise: Promise<string | undefined> | undefined;
    let triggeredOnce = false;

    const controller = createRelaySyncController({
      session,
      visibleIntervalMs: 25,
      hiddenIntervalMs: 25,
      receiveImpl: async (s) => {
        pollCalls += 1;
        return { clips: [], skipped: 0, nextSeq: s.afterSeq, hasMore: false };
      },
      onReceive: () => {},
      onSyncingChange: (next) => {
        if (!next && !triggeredOnce) {
          triggeredOnce = true;
          reentrantPromise = controller.runExclusive(async () => {
            await new Promise<void>((r) => {
              releaseReentrant = r;
            });
            return "reentrant-ok";
          });
        }
      },
    });

    await controller.triggerReceive();
    expect(pollCalls).toBe(1);
    expect(controller.isSyncing()).toBe(true);
    // Wait longer than visibleIntervalMs while re-entrant upload is in-flight: no stray timer should fire concurrently
    await new Promise((r) => setTimeout(r, 45));
    expect(pollCalls).toBe(1);
    releaseReentrant();
    expect(await reentrantPromise).toBe("reentrant-ok");
    controller.stop();
  });
});

describe("Defect 6: Multi-round catch-up toast aggregation & relay-lock late-transfer guard", () => {
  function createMockWorkspace(initialClips: Clip[] = []) {
    let vaultClips = [...initialClips];
    let sessionState: Session | undefined;
    let syncingState = false;
    const notices: string[] = [];
    const savedBatches: Clip[][] = [];
    const clockBumps: number[] = [];

    const transaction = createWorkspaceTransaction({
      load: async () => ({ clips: [...vaultClips] }),
      publish: clips => { vaultClips = clips; },
      reload: async () => {},
      broadcast: () => {},
      notify: message => notices.push(message),
    });

    const saveClips = async (items: Clip[]) => {
      savedBatches.push(items);
    };

    return {
      getVaultClips: () => vaultClips,
      getSession: () => sessionState,
      getSyncing: () => syncingState,
      notices,
      savedBatches,
      clockBumps,
      deps: {
        transaction,
        saveClips,
        notify: (msg: string) => notices.push(msg),
        onSessionChange: (
          next:
            | Session
            | undefined
            | ((prev: Session | undefined) => Session | undefined),
        ) => {
          sessionState =
            typeof next === "function" ? next(sessionState) : next;
        },
        onSyncingChange: (next: boolean) => {
          syncingState = next;
        },
        onClockBump: (nowMs: number) => {
          clockBumps.push(nowMs);
        },
      },
    };
  }

  test("uploads a saved same-ID edit explicitly and ignores stale and duplicate relay revisions", async () => {
    const session = await makeSession();
    const original = {
      ...clip("Original text", "text", "Browser", false),
      updated: undefined,
      syncedViaRelay: true,
    };
    const sender = createMockWorkspace([original]);
    const recipient = createMockWorkspace(promoteClipInList([original], original.id, Date.now() + 60_000));
    let uploaded: Clip | undefined;
    const senderRuntime = createRelaySessionRuntime({
      ...sender.deps,
      sendImpl: async (access, item) => {
        uploaded = await openClip(access, await sealClip(access, item));
      },
    });
    senderRuntime.connect(session);
    await sender.deps.transaction(updateStoredClip(original, { text: "Edited text" }, sender.deps.saveClips));
    const [edited] = sender.getVaultClips();
    expect(edited.id).toBe(original.id);
    expect(edited.created).toBe(original.created);
    expect(edited.updated!).toBeGreaterThan(original.created);
    expect(edited.syncedViaRelay).toBe(false);
    expect(uploaded).toBeUndefined();

    await senderRuntime.transfer(edited);
    expect(uploaded?.text).toBe("Edited text");
    expect(sender.getVaultClips()[0].syncedViaRelay).toBe(true);
    const incoming = uploaded!;
    const newer = { ...incoming, text: "Latest text", updated: incoming.updated! + 1 };
    let next = [incoming, newer, { ...incoming, text: "Conflicting replay" }, original];
    const recipientRuntime = createRelaySessionRuntime({
      ...recipient.deps,
      receiveImpl: async (access) => ({
        clips: next,
        nextSeq: access.afterSeq + 1,
        skipped: 0,
        hasMore: false,
      }),
    });
    recipientRuntime.connect(session);
    const cleanup = recipientRuntime.startSync(false);
    try {
      await recipientRuntime.transfer();
      expect(recipient.getVaultClips()).toHaveLength(1);
      const [received] = recipient.getVaultClips();
      expect(received.text).toBe("Latest text");
      expect(received.updated).toBe(newer.updated!);
      expect(clipTimestamp(received)).toBe(received.promotedAt!);
      expect(recipient.savedBatches[0]).toHaveLength(1);
      expect(recipient.notices).toEqual(["1 clip updated"]);

      next = [newer, original];
      await recipientRuntime.transfer();
      expect(recipient.savedBatches).toHaveLength(1);
      expect(recipient.getVaultClips()[0].text).toBe("Latest text");

      const complete = { ...newer, text: "Complete content", updated: newer.updated + 1 };
      next = [{ ...complete, text: "Complete", textIsPreview: true }];
      await recipientRuntime.transfer();
      const [preview] = recipient.getVaultClips();
      expect(preview.textIsPreview).toBe(true);
      await expect(copyClip(preview)).rejects.toThrow("Only a preview");
      next = [complete];
      await recipientRuntime.transfer();
      expect(recipient.getVaultClips()[0].text).toBe("Complete content");
      expect(recipient.getVaultClips()[0].textIsPreview).toBeFalsy();

      const [saved] = recipient.getVaultClips();
      next = [{ ...complete, copied: complete.updated, text: "Stale",
        pinned: !saved.pinned, tags: ["stale"], textIsPreview: true }];
      await recipientRuntime.transfer();
      expect(recipient.getVaultClips()[0]).toEqual({ ...saved, copied: complete.updated });
      next = [complete];
      await recipientRuntime.transfer();
      expect(recipient.getVaultClips()[0].copied).toBe(complete.updated);
    } finally {
      cleanup();
    }
  });

  test("aggregates multi-round catch-up (2 + 1 = 3 clips) into a single toast across background sweeps and manual transfers", async () => {
    expect(formatRelayReceiveNotice({ added: 3, updated: 0, skipped: 0 })).toBe(
      "3 new clips received",
    );
    expect(formatRelayReceiveNotice({ added: 0, updated: 0, skipped: 0 })).toBe(
      "0 new clips received",
    );
    expect(formatRelayReceiveNotice({ added: 2, updated: 1, skipped: 2 })).toBe(
      "2 new clips received · 1 updated · 2 unreadable or unsupported envelopes",
    );

    const session = await makeSession({ afterSeq: 0 });
    const existing = {
      ...clip("Existing clip", "text", "Circle", false, "personal"),
      id: "00000000-0000-4000-8000-000000000099",
      created: 1_000,
      updated: 1_000,
    };
    const ws = createMockWorkspace([existing]);

    let call = 0;
    const makeClip = (n: number) => ({
      ...clip(`Clip ${n}`, "text", "Circle · Peer", false, "personal"),
      id: `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`,
    });

    const runtime = createRelaySessionRuntime({
      ...ws.deps,
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      receiveImpl: async (s): Promise<ReceiveResult> => {
        call += 1;
        if (call === 1) {
          // Background sweep round 1: 2 new clips, hasMore: true
          return {
            clips: [makeClip(1), makeClip(2)],
            skipped: 0,
            nextSeq: 2,
            hasMore: true,
          };
        }
        if (call === 2) {
          // Background sweep round 2: 1 new clip, hasMore: false -> total 3!
          return {
            clips: [makeClip(3)],
            skipped: 0,
            nextSeq: 3,
            hasMore: false,
          };
        }
        if (call === 3) {
          // Quiet background poll: 0 clips, 0 skipped -> must NOT notify
          return { clips: [], skipped: 0, nextSeq: s.afterSeq, hasMore: false };
        }
        if (call === 4) {
          // Manual receive: 0 clips -> must notify "0 new clips received"
          return { clips: [], skipped: 0, nextSeq: s.afterSeq, hasMore: false };
        }
        if (call === 5) {
          // Manual multi-round receive round 1: 2 new + 1 skipped, hasMore: true
          return {
            clips: [makeClip(4), makeClip(5)],
            skipped: 1,
            nextSeq: 5,
            hasMore: true,
          };
        }
        // Manual multi-round receive round 2: 1 updated existing + 1 skipped, hasMore: false
        return {
          clips: [{ ...existing, updated: 5_000, pinned: true }],
          skipped: 1,
          nextSeq: 6,
          hasMore: false,
        };
      },
    });

    runtime.connect(session);
    const cleanup = runtime.startSync(false);
    const controller = runtime.getController()!;

    // 1. Background 2-round catch-up (2 + 1 = 3 clips) emits ONE toast: "3 new clips received" (NOT "1 new clip received")
    await controller.triggerReceive();
    expect(ws.notices).toEqual(["3 new clips received"]);
    expect(ws.getVaultClips()).toHaveLength(4);
    expect(ws.getSession()?.afterSeq).toBe(3);

    // 2. Quiet background empty poll stays silent
    await controller.triggerReceive();
    expect(ws.notices).toEqual(["3 new clips received"]);

    // 3. Manual receive with 0 new clips emits "0 new clips received"
    await runtime.transfer();
    expect(ws.notices).toEqual(["3 new clips received", "0 new clips received"]);

    // 4. Manual 2-round catch-up aggregates added + updated + skipped across rounds with NO duplicate toast
    await runtime.transfer();
    expect(ws.notices).toEqual([
      "3 new clips received",
      "0 new clips received",
      "2 new clips received · 1 updated · 2 unreadable or unsupported envelopes",
    ]);
    expect(ws.getSession()?.afterSeq).toBe(6);

    cleanup();
  });

  test("partial failure mid-sweep persists Round 1 clips, advances afterSeq, reports background partial count, and surfaces manual HTTP 500", async () => {
    const session = await makeSession({ afterSeq: 0 });
    const ws = createMockWorkspace([]);
    let call = 0;
    const makeClip = (n: number) => ({
      ...clip(`Partial clip ${n}`, "text", "Circle · Peer", false, "personal"),
      id: `00000000-0000-4000-c000-${String(n).padStart(12, "0")}`,
    });

    const runtime = createRelaySessionRuntime({
      ...ws.deps,
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      receiveImpl: async (): Promise<ReceiveResult> => {
        call += 1;
        if (call === 1) {
          // Background sweep Round 1: 2 clips, hasMore: true
          return {
            clips: [makeClip(1), makeClip(2)],
            skipped: 0,
            nextSeq: 2,
            hasMore: true,
          };
        }
        if (call === 2) {
          // Background sweep Round 2: HTTP 500
          throw new Error("Mailbox returned HTTP 500");
        }
        if (call === 3) {
          // Manual transfer() Round 1: 2 clips, hasMore: true
          return {
            clips: [makeClip(3), makeClip(4)],
            skipped: 0,
            nextSeq: 4,
            hasMore: true,
          };
        }
        // Manual transfer() Round 2: HTTP 500
        throw new Error("Mailbox returned HTTP 500");
      },
    });

    runtime.connect(session);
    const cleanup = runtime.startSync(false);
    const controller = runtime.getController()!;

    // 1. Background catch-up partial failure: Round 1 persisted, afterSeq advanced to 2, toast reports "2 new clips received"
    await controller.triggerReceive();
    expect(ws.getVaultClips()).toHaveLength(2);
    expect(ws.getSession()?.afterSeq).toBe(2);
    expect(controller.getAfterSeq()).toBe(2);
    expect(ws.notices).toEqual(["2 new clips received"]);

    // 2. Manual transfer() partial failure: Round 1 persisted, afterSeq advanced to 4, surfaces HTTP 500 error toast (no competing success toast)
    await runtime.transfer();
    expect(ws.getVaultClips()).toHaveLength(4);
    expect(ws.getSession()?.afterSeq).toBe(4);
    expect(controller.getAfterSeq()).toBe(4);
    expect(ws.notices).toEqual([
      "2 new clips received",
      "Error: Mailbox returned HTTP 500",
    ]);

    cleanup();
  });

  test("late-settling upload & receive completions (success OR rejection) after relay inactivity lock NEVER overwrite lock toast or mutate state", async () => {
    const lockMsg = "Relay locked after 15 minutes of inactivity.";
    const session = await makeSession({ afterSeq: 0 });
    const itemA = clip("Upload A", "text", "Web", false, "personal");
    const itemB = clip("Upload B", "text", "Web", false, "personal");

    // 1. Late-settling upload SUCCESS after inactivity lock
    let resolveUploadA!: () => void;
    const ws1 = createMockWorkspace([itemA]);
    const rt1 = createRelaySessionRuntime({
      ...ws1.deps,
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      sendImpl: async () => {
        await new Promise<void>((r) => {
          resolveUploadA = r;
        });
      },
      receiveImpl: async (s) => ({
        clips: [],
        skipped: 0,
        nextSeq: s.afterSeq,
        hasMore: false,
      }),
    });
    rt1.connect(session);
    const stop1 = rt1.startSync(false);

    const uploadAPromise = rt1.transfer(itemA);
    // Lock due to 15-min inactivity while send() is still in flight
    rt1.lock(lockMsg);
    expect(ws1.notices).toEqual([lockMsg]);
    expect(rt1.getSession()).toBeUndefined();
    expect(ws1.getSession()).toBeUndefined();

    // Late upload resolves AFTER lock -> MUST NOT overwrite lock toast or mark clip synced!
    resolveUploadA();
    await uploadAPromise;
    expect(ws1.notices).toEqual([lockMsg]);
    expect(ws1.savedBatches).toHaveLength(0);
    stop1();

    // 2. Late-settling upload REJECTION (HTTP 500) after inactivity lock
    let rejectUploadB!: (err: unknown) => void;
    const ws2 = createMockWorkspace([itemB]);
    const rt2 = createRelaySessionRuntime({
      ...ws2.deps,
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      sendImpl: async () => {
        await new Promise<void>((_r, reject) => {
          rejectUploadB = reject;
        });
      },
      receiveImpl: async (s) => ({
        clips: [],
        skipped: 0,
        nextSeq: s.afterSeq,
        hasMore: false,
      }),
    });
    rt2.connect(session);
    const stop2 = rt2.startSync(false);

    const uploadBPromise = rt2.transfer(itemB);
    rt2.lock(lockMsg);
    rejectUploadB(new Error("Relay rejected the clip (HTTP 500)."));
    await uploadBPromise;
    expect(ws2.notices).toEqual([lockMsg]);
    expect(ws2.savedBatches).toHaveLength(0);
    stop2();

    // 3. Late-settling receive SUCCESS and REJECTION (HTTP 401) after inactivity lock
    let resolveReceive!: (res: ReceiveResult) => void;
    let rejectReceive!: (err: unknown) => void;
    let receiveMode: "resolve" | "reject" = "resolve";
    const ws3 = createMockWorkspace([]);
    const rt3 = createRelaySessionRuntime({
      ...ws3.deps,
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      receiveImpl: async () => {
        if (receiveMode === "resolve") {
          return new Promise<ReceiveResult>((r) => {
            resolveReceive = r;
          });
        }
        return new Promise<ReceiveResult>((_r, reject) => {
          rejectReceive = reject;
        });
      },
    });
    rt3.connect(session);
    const stop3a = rt3.startSync(false);

    const recvOkPromise = rt3.transfer();
    rt3.lock(lockMsg);
    resolveReceive({
      clips: [clip("Late incoming clip", "text", "Circle", false, "personal")],
      skipped: 0,
      nextSeq: 10,
      hasMore: false,
    });
    await recvOkPromise;
    await new Promise((r) => setTimeout(r, 10));
    expect(ws3.notices).toEqual([lockMsg]);
    expect(ws3.getVaultClips()).toHaveLength(0);
    expect(ws3.savedBatches).toHaveLength(0);
    expect(ws3.getSession()).toBeUndefined();
    stop3a();

    // Now test late receive REJECTION after lock
    receiveMode = "reject";
    ws3.notices.length = 0;
    rt3.connect(session);
    const stop3b = rt3.startSync(false);
    const recvErrPromise = rt3.transfer();
    rt3.lock(lockMsg);
    rejectReceive(new Error("Mailbox returned HTTP 401"));
    await recvErrPromise;
    await new Promise((r) => setTimeout(r, 10));
    expect(ws3.notices).toEqual([lockMsg]);
    stop3b();

    // 4. Lock + reconnect to the SAME relay while a pre-lock upload settles late (generation guard)
    let resolveStaleUpload!: () => void;
    const ws4 = createMockWorkspace([itemA]);
    const rt4 = createRelaySessionRuntime({
      ...ws4.deps,
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      sendImpl: async () => {
        await new Promise<void>((r) => {
          resolveStaleUpload = r;
        });
      },
      receiveImpl: async (s) => ({
        clips: [],
        skipped: 0,
        nextSeq: s.afterSeq,
        hasMore: false,
      }),
    });
    rt4.connect(session);
    const stop4a = rt4.startSync(false);
    const staleUpload = rt4.transfer(itemA);
    rt4.lock(lockMsg);
    rt4.connect(session);
    const stop4b = rt4.startSync(false);
    resolveStaleUpload();
    await staleUpload;
    expect(ws4.notices).toEqual([lockMsg]);
    expect(ws4.savedBatches).toHaveLength(0);
    stop4a();
    stop4b();

    // 5. Lock occurring MID-transaction during receive ingestion MUST abort saveClips & toast
    let releaseTxGate!: () => void;
    const txGate = new Promise<void>((r) => {
      releaseTxGate = r;
    });
    const ws5 = createMockWorkspace([]);
    const rt5 = createRelaySessionRuntime({
      ...ws5.deps,
      transaction: async (work) => {
        await txGate;
        await ws5.deps.transaction(work);
      },
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      receiveImpl: async () => ({
        clips: [clip("Mid-tx clip", "text", "Circle", false, "personal")],
        skipped: 0,
        nextSeq: 20,
        hasMore: false,
      }),
    });
    rt5.connect(session);
    const stop5 = rt5.startSync(false);
    const midTxRecv = rt5.transfer();
    await new Promise((r) => setTimeout(r, 10));
    rt5.lock(lockMsg);
    releaseTxGate();
    await midTxRecv;
    await new Promise((r) => setTimeout(r, 10));
    expect(ws5.notices).toEqual([lockMsg]);
    expect(ws5.savedBatches).toHaveLength(0);
    expect(ws5.getVaultClips()).toHaveLength(0);
    stop5();
  });

  test("integrated Defect 5 + 6: manual transfer() receive during in-flight upload aggregates 2+1=3 clips AND surfaces HTTP 401 toast", async () => {
    const session = await makeSession({ afterSeq: 0 });
    const uploadItem = clip("Outgoing clip", "text", "Web", false, "personal");
    const ws = createMockWorkspace([uploadItem]);

    let releaseUpload!: () => void;
    let mode: "multi-round" | "http-401" = "multi-round";
    let round = 0;
    const makeIncoming = (n: number) => ({
      ...clip(`Peer clip ${n}`, "text", "Circle · Peer", false, "personal"),
      id: `00000000-0000-4000-a000-${String(n).padStart(12, "0")}`,
    });

    const rt = createRelaySessionRuntime({
      ...ws.deps,
      visibleIntervalMs: 60_000,
      hiddenIntervalMs: 60_000,
      sendImpl: async () => {
        await new Promise<void>((r) => {
          releaseUpload = r;
        });
      },
      receiveImpl: async () => {
        if (mode === "http-401") {
          throw new Error("Mailbox returned HTTP 401");
        }
        round += 1;
        if (round === 1) {
          return {
            clips: [makeIncoming(1), makeIncoming(2)],
            skipped: 0,
            nextSeq: 2,
            hasMore: true,
          };
        }
        return {
          clips: [makeIncoming(3)],
          skipped: 0,
          nextSeq: 3,
          hasMore: false,
        };
      },
    });

    rt.connect(session);
    const stop = rt.startSync(false);

    // Trigger manual receive while upload is in-flight -> upload succeeds, then 2+1=3 clips toast ONCE
    const pUp1 = rt.transfer(uploadItem);
    const pRecv1 = rt.transfer();
    releaseUpload();
    await Promise.all([pUp1, pRecv1]);
    expect(ws.notices).toEqual(["Uploaded to the relay", "3 new clips received"]);

    // Trigger manual receive while upload is in-flight when receive hits HTTP 401 -> real 401 toast surfaced!
    mode = "http-401";
    ws.notices.length = 0;
    const pUp2 = rt.transfer(uploadItem);
    const pRecv2 = rt.transfer();
    releaseUpload();
    await Promise.all([pUp2, pRecv2]);
    expect(ws.notices).toEqual([
      "Uploaded to the relay",
      "Error: Mailbox returned HTTP 401",
    ]);

    stop();
  });

  for (const [operation, outcome] of [
    ["upload", "rejects"], ["upload", "resolves"],
    ["receive", "rejects"], ["receive", "resolves"],
  ]) {
    test(`a pending ${operation} save that ${outcome} after lock cannot affect a reconnected session`, async () => {
      const session = await makeSession();
      const item = clip("Synthetic upload", "text", "Web", false);
      const ws = createMockWorkspace([item]);
      const lockMessage = "Relay locked after 15 minutes of inactivity.";
      const started = Promise.withResolvers<void>();
      const pendingSave = Promise.withResolvers<void>();
      const rt = createRelaySessionRuntime({
        ...ws.deps,
        sendImpl: async () => {},
        saveClips: () => {
          started.resolve();
          return pendingSave.promise;
        },
        receiveImpl: async () => ({
          clips: [clip("Incoming", "text", "Peer", false)],
          skipped: 0, nextSeq: 5, hasMore: false,
        }),
      });
      rt.connect(session);
      rt.startSync(false);
      const transfer = rt.transfer(operation === "upload" ? item : undefined);
      await started.promise;
      rt.lock(lockMessage);
      rt.connect(session);
      if (outcome === "rejects") pendingSave.reject(new Error("IndexedDB quota exceeded"));
      else pendingSave.resolve();
      await transfer;
      // Drain the real transaction queue even if stop() released the caller first.
      await ws.deps.transaction(async latest => latest);
      expect(ws.notices).toEqual([lockMessage]);
      expect(ws.getVaultClips()).toEqual([item]);
      expect(rt.getSession()?.afterSeq).toBe(0);
      // Independent workspace errors must still surface.
      await expect(ws.deps.transaction(async () => { throw Error("local"); })).rejects.toThrow("local");
      expect(ws.notices.at(-1)).toContain("Workspace update failed.");
    });
  }

  test("wake, input and polling cannot revive an expired relay when timers were delayed", async () => {
    const session = await makeSession();
    const idleMs = 15 * 60_000;
    for (const event of ["wake", "input", "poll"]) {
      let clock = 0;
      let polls = 0;
      const ws = createMockWorkspace();
      const rt = createRelaySessionRuntime({
        ...ws.deps, now: () => clock,
        receiveImpl: async () => ({ clips: [], skipped: 0, nextSeq: ++polls, hasMore: false }),
      });
      rt.connect(session);
      const stop = rt.startSync(false);
      try {
        clock += 5_000;
        expect(rt.checkInactivity(true)).toBe(idleMs);
        clock += idleMs - 1;
        await rt.getController()!.triggerReceive();
        expect(rt.getSession()?.afterSeq).toBe(1);
        expect(rt.checkInactivity()).toBe(1);
        clock += 1;
        if (event === "poll") await rt.getController()!.triggerReceive();
        else rt.checkInactivity(event === "input");
        expect(polls).toBe(1);
        expect(rt.getSession()).toBeUndefined();
        expect(ws.notices).toEqual(["Relay locked after 15 minutes of inactivity."]);
      } finally {
        stop();
      }
    }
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
    expect(appSrc).toContain("runtime.checkInactivity(activity)");
    expect(appSrc).toContain("onReceiveSweepComplete");
    expect(relayPanelSrc).toContain("session.afterSeq");
  });
});

describe("manual paginated receive", () => {
  for (const status of [401, 500]) {
    for (const busy of ["upload", "receive"]) {
      test(`HTTP ${status} on the second page rejects a manual receive queued during ${busy}`, async () => {
        const session = await makeSession();
        const envelope = await sealClip(session, clip("Synthetic clip", "text", "Peer", false));
        const page = Array.from({ length: 100 }, (_, i) => ({ sequence: i + 1, envelope }));
        const originalFetch = globalThis.fetch;
        const gate = Promise.withResolvers<void>();
        const cursors: string[] = [];
        let persisted = 0;
        let holdFirst = busy === "receive";
        globalThis.fetch = (async (url: string) => {
          if (holdFirst) {
            holdFirst = false;
            await gate.promise;
            return Response.json([]);
          }
          cursors.push(new URL(url).searchParams.get("after_seq")!);
          if (cursors.length === 1) return Response.json(page);
          if (cursors.length === 2) return new Response("", { status });
          return Response.json([]);
        }) as typeof fetch;
        const controller = createRelaySyncController({
          session, onReceive: result => { persisted += result.clips.length; },
        });
        try {
          const active = busy === "upload"
            ? controller.runExclusive(() => gate.promise)
            : controller.triggerReceive();
          const manual = controller.triggerReceive({ throwOnError: true });
          const following = controller.runExclusive(async () => "sent");
          gate.resolve();
          await expect(manual).rejects.toThrow(`Mailbox returned HTTP ${status}`);
          await active;
          expect(await following).toBe("sent");
          expect(cursors).toEqual(["0", "100"]);
          expect(persisted).toBe(0);
          expect(controller.getAfterSeq()).toBe(0);
          await controller.triggerReceive({ throwOnError: true });
          expect(cursors).toEqual(["0", "100", "0"]);
        } finally {
          controller.stop();
          globalThis.fetch = originalFetch;
        }
      });
    }
  }
});
