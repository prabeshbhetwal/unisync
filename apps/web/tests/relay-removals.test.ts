import { describe, expect, test } from "bun:test";
import { createRelaySessionRuntime, describeRelayError } from "../src/App";
import { clip, type Clip } from "../src/clips";
import type { ReceiveResult, Session } from "../src/relay";

const session: Session = {
  base: "http://127.0.0.1:8787",
  token: "",
  tag: "42".repeat(32),
  epoch: 1,
  key: {} as CryptoKey,
  fingerprint: "test",
  afterSeq: 0,
};

async function receiveOnce(stored: Clip[], removed: string[], result: Partial<ReceiveResult>) {
  let items = stored;
  const purged: string[] = [];
  const health: unknown[] = [];
  const runtime = createRelaySessionRuntime({
    transaction: async (work) => {
      items = (await work(items)) ?? items;
    },
    saveClips: async () => {},
    removedIds: async () => new Set(removed),
    purge: async (ids) => void purged.push(...ids),
    onHealthChange: (next) => health.push(next),
    notify: () => {},
    onSessionChange: () => {},
    onSyncingChange: () => {},
    onClockBump: () => {},
    now: () => 1_000,
    receiveImpl: async () => ({ clips: [], skipped: 0, nextSeq: 1, hasMore: false, ...result }),
  });
  runtime.connect(session);
  const stop = runtime.startSync(false);
  await runtime.transfer();
  stop();
  return { items, purged, health };
}

describe("relay replay and removals", () => {
  test("a removed clip does not come back when the relay replays it", async () => {
    const gone = clip("removed earlier");
    const fresh = clip("new");
    const { items } = await receiveOnce([], [gone.id], { clips: [gone, fresh] });
    expect(items.map((item) => item.id)).toEqual([fresh.id]);
  });

  test("a sender's deletion removes the stored clip", async () => {
    const stored = clip("delete me");
    const { items, purged } = await receiveOnce([stored], [], { deleted: [stored.id] });
    expect(items).toEqual([]);
    expect(purged).toEqual([stored.id]);
  });

  test("a completed check records when the relay was last reached", async () => {
    const { health } = await receiveOnce([], [], {});
    expect(health).toContainEqual({ lastOk: 1_000 });
  });

  test("relay failures are described in plain words", () => {
    expect(describeRelayError(Error("Mailbox returned HTTP 401"))).toBe(
      "The relay rejected the access token.",
    );
    expect(describeRelayError(new TypeError("Failed to fetch"))).toBe(
      "The relay cannot be reached.",
    );
  });
});
