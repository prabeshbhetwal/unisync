import { describe, expect, test } from "bun:test";
import {
  createHandler,
  MailboxDurableObject,
  MAX_TTL_SECS,
  MIN_KV_TTL_SECS,
  type DurableObjectIdLike,
  type DurableObjectNamespaceLike,
  type DurableObjectStateLike,
  type DurableObjectStorageLike,
  type DurableObjectStubLike,
  type DurableObjectTransactionLike,
  type Env,
  type MailboxEntry,
  type MailboxKV,
  type MailboxKVListResult,
  type RelayEnvelope,
  type WorkerOptions,
} from "./worker";

interface MockKvEntry {
  value: string;
  expiresAtMs: number | null;
  metadata?: unknown;
}

/**
 * Legacy Cloudflare KV mock tracking write/delete counts so tests can prove
 * DO-backed writes never mutate legacy KV while read-only migration and legacy
 * `tag:<hex>` reads continue working.
 */
class MockLegacyKV implements MailboxKV {
  readonly entries = new Map<string, MockKvEntry>();
  putCalls = 0;
  deleteCalls = 0;
  private readonly nowFn: () => number;
  private readonly pageSize: number;

  constructor(opts: { now: () => number; pageSize?: number }) {
    this.nowFn = opts.now;
    this.pageSize = opts.pageSize ?? 1000;
  }

  seed(key: string, value: string, opts?: { expiresAtMs?: number | null; metadata?: unknown }) {
    this.entries.set(key, {
      value,
      expiresAtMs: opts?.expiresAtMs ?? null,
      metadata: opts?.metadata,
    });
  }

  private isAlive(entry: MockKvEntry): boolean {
    return entry.expiresAtMs === null || entry.expiresAtMs > this.nowFn();
  }

  async get<T = unknown>(key: string, _type: "json"): Promise<T | null> {
    await Promise.resolve();
    const entry = this.entries.get(key);
    if (!entry || !this.isAlive(entry)) {
      if (entry) this.entries.delete(key);
      return null;
    }
    return JSON.parse(entry.value) as T;
  }

  async put(
    key: string,
    value: string,
    options?: { expiration?: number; expirationTtl?: number; metadata?: unknown },
  ): Promise<void> {
    this.putCalls += 1;
    await Promise.resolve();
    let expiresAtMs: number | null = null;
    if (options?.expirationTtl !== undefined) {
      if (options.expirationTtl < MIN_KV_TTL_SECS) {
        throw new Error(`KV expirationTtl ${options.expirationTtl} < ${MIN_KV_TTL_SECS}`);
      }
      expiresAtMs = this.nowFn() + options.expirationTtl * 1000;
    } else if (options?.expiration !== undefined) {
      expiresAtMs = options.expiration * 1000;
    }
    this.entries.set(key, { value, expiresAtMs, metadata: options?.metadata });
  }

  async list(options?: {
    prefix?: string;
    limit?: number;
    cursor?: string;
  }): Promise<MailboxKVListResult> {
    await Promise.resolve();
    const prefix = options?.prefix ?? "";
    const matching = Array.from(this.entries.entries())
      .filter(([name, entry]) => name.startsWith(prefix) && this.isAlive(entry))
      .sort(([a], [b]) => a.localeCompare(b));

    const start = options?.cursor ? Number(options.cursor) : 0;
    const limit = Math.min(options?.limit ?? this.pageSize, this.pageSize);
    const slice = matching.slice(start, start + limit);
    const nextOffset = start + slice.length;
    const list_complete = nextOffset >= matching.length;

    return {
      keys: slice.map(([name, entry]) => ({
        name,
        expiration:
          entry.expiresAtMs !== null ? Math.floor(entry.expiresAtMs / 1000) : undefined,
        metadata: entry.metadata,
      })),
      list_complete,
      cursor: list_complete ? undefined : String(nextOffset),
    };
  }

  async delete(key: string): Promise<void> {
    this.deleteCalls += 1;
    await Promise.resolve();
    this.entries.delete(key);
  }
}

function deepClone<T>(v: T): T {
  return structuredClone(v);
}

/**
 * Faithful transactional Durable Object storage mock matching SQLite-backed
 * Durable Object semantics:
 * - Lexicographically ordered `list({ prefix, start, startAfter, end, limit, reverse })`
 * - Strictly serialized ACID `transaction(fn)` with rollback on throw
 * - `blockConcurrencyWhile` input gating
 * - Alarm scheduling (`setAlarm`, `getAlarm`, `deleteAlarm`)
 * - Deterministic async yield hops to exercise concurrent cross-isolate requests
 */
class MockDurableObjectStorage implements DurableObjectStorageLike {
  readonly data = new Map<string, unknown>();
  alarmAtMs: number | null = null;
  failNextPutKeyPrefix: string | null = null;
  private txChain: Promise<void> = Promise.resolve();
  private rngState = 0x9e3779b9;
  private readonly maxYieldHops: number;

  constructor(maxYieldHops = 1) {
    this.maxYieldHops = maxYieldHops;
  }

  private async yieldIo(): Promise<void> {
    this.rngState = (Math.imul(this.rngState, 1664525) + 1013904223) >>> 0;
    const hops = (this.rngState % this.maxYieldHops) + 1;
    for (let i = 0; i < hops; i++) {
      await Promise.resolve();
    }
  }

  private listFromMap<T>(
    source: Map<string, unknown>,
    options?: {
      prefix?: string;
      start?: string;
      startAfter?: string;
      end?: string;
      limit?: number;
      reverse?: boolean;
    },
  ): Map<string, T> {
    const prefix = options?.prefix ?? "";
    let keys = Array.from(source.keys()).filter((k) => {
      if (prefix && !k.startsWith(prefix)) return false;
      if (options?.start !== undefined && k < options.start) return false;
      if (options?.startAfter !== undefined && k <= options.startAfter) return false;
      if (options?.end !== undefined && k >= options.end) return false;
      return true;
    });
    keys.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
    if (options?.reverse) keys.reverse();
    if (options?.limit !== undefined) keys = keys.slice(0, options.limit);
    const out = new Map<string, T>();
    for (const k of keys) {
      out.set(k, deepClone(source.get(k)) as T);
    }
    return out;
  }

  async get<T = unknown>(key: string): Promise<T | undefined> {
    await this.yieldIo();
    const val = this.data.get(key);
    return val === undefined ? undefined : (deepClone(val) as T);
  }

  async put<T = unknown>(key: string, value: T): Promise<void> {
    await this.yieldIo();
    this.data.set(key, deepClone(value));
  }

  async delete(key: string | string[]): Promise<boolean | number> {
    await this.yieldIo();
    if (Array.isArray(key)) {
      if (key.length > 128) {
        throw new Error(`DO delete batch ${key.length} exceeds Cloudflare 128-key limit`);
      }
      let count = 0;
      for (const k of key) {
        if (this.data.delete(k)) count += 1;
      }
      return count;
    }
    return this.data.delete(key);
  }

  async list<T = unknown>(options?: {
    prefix?: string;
    start?: string;
    startAfter?: string;
    end?: string;
    limit?: number;
    reverse?: boolean;
  }): Promise<Map<string, T>> {
    await this.yieldIo();
    return this.listFromMap<T>(this.data, options);
  }

  async transaction<T>(closure: (txn: DurableObjectTransactionLike) => Promise<T>): Promise<T> {
    let release!: () => void;
    const prev = this.txChain;
    this.txChain = new Promise<void>((resolve) => {
      release = resolve;
    });
    await prev;
    try {
      const staged = new Map<string, unknown>();
      for (const [k, v] of this.data) {
        staged.set(k, deepClone(v));
      }
      const txn: DurableObjectTransactionLike = {
        get: async <V = unknown>(key: string): Promise<V | undefined> => {
          await this.yieldIo();
          const val = staged.get(key);
          return val === undefined ? undefined : (deepClone(val) as V);
        },
        put: async <V = unknown>(key: string, value: V): Promise<void> => {
          await this.yieldIo();
          if (this.failNextPutKeyPrefix && key.startsWith(this.failNextPutKeyPrefix)) {
            this.failNextPutKeyPrefix = null;
            throw new Error(`simulated storage write failure on ${key}`);
          }
          staged.set(key, deepClone(value));
        },
        delete: async (key: string | string[]): Promise<boolean | number> => {
          await this.yieldIo();
          if (Array.isArray(key)) {
            if (key.length > 128) {
              throw new Error(`DO delete batch ${key.length} exceeds Cloudflare 128-key limit`);
            }
            let count = 0;
            for (const k of key) {
              if (staged.delete(k)) count += 1;
            }
            return count;
          }
          return staged.delete(key);
        },
        list: async <V = unknown>(options?: {
          prefix?: string;
          start?: string;
          startAfter?: string;
          end?: string;
          limit?: number;
          reverse?: boolean;
        }): Promise<Map<string, V>> => {
          await this.yieldIo();
          return this.listFromMap<V>(staged, options);
        },
      };

      const result = await closure(txn);
      // Atomic commit on success
      this.data.clear();
      for (const [k, v] of staged) {
        this.data.set(k, v);
      }
      return result;
    } finally {
      release();
    }
  }

  async setAlarm(scheduledTime: number | Date): Promise<void> {
    await this.yieldIo();
    this.alarmAtMs = typeof scheduledTime === "number" ? scheduledTime : scheduledTime.getTime();
  }

  async getAlarm(): Promise<number | null> {
    await this.yieldIo();
    return this.alarmAtMs;
  }

  async deleteAlarm(): Promise<void> {
    await this.yieldIo();
    this.alarmAtMs = null;
  }
}

class MockDurableObjectState implements DurableObjectStateLike {
  readonly id: DurableObjectIdLike;
  readonly storage: MockDurableObjectStorage;
  private gateChain: Promise<void> = Promise.resolve();

  constructor(name: string, storage: MockDurableObjectStorage) {
    this.id = { toString: () => `do:${name}` };
    this.storage = storage;
  }

  async blockConcurrencyWhile<T>(callback: () => Promise<T>): Promise<T> {
    let release!: () => void;
    const prev = this.gateChain;
    this.gateChain = new Promise<void>((resolve) => {
      release = resolve;
    });
    await prev;
    try {
      return await callback();
    } finally {
      release();
    }
  }
}

/**
 * Multi-isolate / multi-PoP Durable Object namespace mock:
 * - Persists each object's `MockDurableObjectStorage` across simulated evictions.
 * - Routes every edge isolate calling `idFromName(tagHex)` to the single live
 *   `MailboxDurableObject` instance for that tag.
 * - Supports `evictAll()` (cold restart) and `runDueAlarms()` (TTL alarm GC).
 */
class MockDurableObjectNamespace implements DurableObjectNamespaceLike {
  readonly storages = new Map<string, MockDurableObjectStorage>();
  private instances = new Map<string, MailboxDurableObject>();
  private readonly envProvider: () => Env;
  private readonly options: WorkerOptions;
  private readonly maxYieldHops: number;

  constructor(envProvider: () => Env, options: WorkerOptions = {}, maxYieldHops = 1) {
    this.envProvider = envProvider;
    this.options = options;
    this.maxYieldHops = maxYieldHops;
  }

  idFromName(name: string): DurableObjectIdLike {
    return { toString: () => name };
  }

  private getOrCreateInstance(name: string): MailboxDurableObject {
    let inst = this.instances.get(name);
    if (!inst) {
      let storage = this.storages.get(name);
      if (!storage) {
        storage = new MockDurableObjectStorage(this.maxYieldHops);
        this.storages.set(name, storage);
      }
      const state = new MockDurableObjectState(name, storage);
      inst = new MailboxDurableObject(state, this.envProvider(), this.options);
      this.instances.set(name, inst);
    }
    return inst;
  }

  get(id: DurableObjectIdLike): DurableObjectStubLike {
    const name = id.toString();
    return {
      fetch: async (input: Request | string, init?: RequestInit): Promise<Response> => {
        const req = typeof input === "string" ? new Request(input, init) : input;
        const inst = this.getOrCreateInstance(name);
        return inst.fetch(req);
      },
    };
  }

  /** Simulate Durable Object eviction / hibernation while keeping persisted storage. */
  evictAll(): void {
    this.instances.clear();
  }

  /** Execute any Durable Object alarms scheduled at or before `nowMs`. */
  async runDueAlarms(nowMs: number): Promise<number> {
    let fired = 0;
    for (const [name, storage] of this.storages) {
      if (storage.alarmAtMs !== null && storage.alarmAtMs <= nowMs) {
        storage.alarmAtMs = null;
        const inst = this.getOrCreateInstance(name);
        await inst.alarm();
        fired += 1;
      }
    }
    return fired;
  }
}

const TAG_BYTES = Array.from({ length: 32 }, (_, i) => (i * 7 + 0x11) & 0xff);
const TAG_HEX = TAG_BYTES.map((b) => b.toString(16).padStart(2, "0")).join("");

function makeEnvelope(overrides: Partial<RelayEnvelope> = {}): RelayEnvelope {
  return {
    envelope_id: crypto.randomUUID(),
    circle_routing_tag: [...TAG_BYTES],
    epoch: 3,
    nonce: Array.from({ length: 24 }, (_, i) => (i + 1) & 0xff),
    ciphertext: [1, 2, 3, 4, 5, 6, 7, 8],
    created_at_ms: 1_750_000_000_000,
    ttl_secs: 3600,
    ...overrides,
  };
}

function postReq(body: unknown, token?: string): Request {
  const headers: Record<string, string> = { "content-type": "application/json" };
  if (token !== undefined) headers.authorization = `Bearer ${token}`;
  return new Request("https://relay.example.com/v1/envelopes", {
    method: "POST",
    headers,
    body: typeof body === "string" ? body : JSON.stringify(body),
  });
}

function getReq(tagHex: string, sinceMs?: number, token?: string): Request {
  const qs = sinceMs !== undefined ? `?since_ms=${sinceMs}` : "";
  const headers: Record<string, string> = {};
  if (token !== undefined) headers.authorization = `Bearer ${token}`;
  return new Request(`https://relay.example.com/v1/envelopes/${tagHex}${qs}`, {
    method: "GET",
    headers,
  });
}

function getMailboxReq(
  tagHex: string,
  params?: { afterSeq?: number | string; limit?: number | string },
  token?: string,
): Request {
  const qs = new URLSearchParams();
  if (params?.afterSeq !== undefined) qs.set("after_seq", String(params.afterSeq));
  if (params?.limit !== undefined) qs.set("limit", String(params.limit));
  const suffix = qs.toString() ? `?${qs.toString()}` : "";
  const headers: Record<string, string> = {};
  if (token !== undefined) headers.authorization = `Bearer ${token}`;
  return new Request(`https://relay.example.com/v1/mailboxes/${tagHex}${suffix}`, {
    method: "GET",
    headers,
  });
}

function createTestCluster(opts: {
  now: () => number;
  maxEnvelopesPerTag?: number;
  maxTtlSecs?: number;
  token?: string;
  legacyKv?: MockLegacyKV;
  maxYieldHops?: number;
}) {
  const workerOpts: WorkerOptions = {
    now: opts.now,
    maxEnvelopesPerTag: opts.maxEnvelopesPerTag,
    maxTtlSecs: opts.maxTtlSecs,
  };
  let envRef!: Env;
  const mailboxDo = new MockDurableObjectNamespace(() => envRef, workerOpts, opts.maxYieldHops ?? 1);
  envRef = {
    MAILBOX_DO: mailboxDo,
    MAILBOX: opts.legacyKv,
    RELAY_TOKEN: opts.token,
    ALLOW_OPEN_RELAY: opts.token ? undefined : "true",
  };
  return {
    env: envRef,
    mailboxDo,
    spawnIsolate: () => createHandler(workerOpts),
  };
}

describe("Cloudflare Durable Object zero-knowledge mailbox worker", () => {
  test("cross-isolate / multi-PoP uploads from switching networks and concurrent senders lose zero envelopes", async () => {
    const now = 1_750_000_000_000;
    const cluster = createTestCluster({
      now: () => now,
      token: "top-secret-token",
      maxYieldHops: 5,
    });

    // Simulate 4 independent Cloudflare edge PoP isolates sharing only MAILBOX_DO
    const isolates = [
      cluster.spawnIsolate(),
      cluster.spawnIsolate(),
      cluster.spawnIsolate(),
      cluster.spawnIsolate(),
    ];

    // 1. Single physical sender crosses PoPs sequentially after network switch
    const singleSenderEnvs = Array.from({ length: 6 }, (_, i) =>
      makeEnvelope({ created_at_ms: now + i * 10, ttl_secs: 3600 }),
    );
    const seqsFromSwitch: number[] = [];
    for (let i = 0; i < singleSenderEnvs.length; i++) {
      const pop = isolates[i % isolates.length];
      const res = await pop.fetch(postReq(singleSenderEnvs[i], "top-secret-token"), cluster.env);
      expect(res.status).toBe(202);
      const body = (await res.json()) as { sequence: number };
      seqsFromSwitch.push(body.sequence);
    }
    expect(seqsFromSwitch).toEqual([1, 2, 3, 4, 5, 6]);

    // 2. 40 concurrent uploads fanned out across all 4 independent edge isolates
    const concurrentEnvs = Array.from({ length: 40 }, (_, i) =>
      makeEnvelope({ created_at_ms: now + 1000 + i * 10, ttl_secs: 3600 }),
    );
    const responses = await Promise.all(
      concurrentEnvs.map((e, idx) =>
        isolates[idx % isolates.length].fetch(postReq(e, "top-secret-token"), cluster.env),
      ),
    );
    const assignedSeqs = new Set<number>();
    for (const res of responses) {
      expect(res.status).toBe(202);
      const body = (await res.json()) as { sequence: number };
      assignedSeqs.add(body.sequence);
    }
    expect(assignedSeqs.size).toBe(40);

    // Query from a brand-new 5th edge isolate -> all 46 entries strictly contiguous 1..46
    const readerPop = cluster.spawnIsolate();
    const mbRes = await readerPop.fetch(
      getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 128 }, "top-secret-token"),
      cluster.env,
    );
    expect(mbRes.status).toBe(200);
    const mbEntries = (await mbRes.json()) as MailboxEntry[];
    expect(mbEntries.length).toBe(46);
    expect(mbEntries.map((e) => e.sequence)).toEqual(Array.from({ length: 46 }, (_, i) => i + 1));

    // Legacy /v1/envelopes endpoint also returns all 46 sorted chronologically
    const legacyRes = await readerPop.fetch(
      getReq(TAG_HEX, 0, "top-secret-token"),
      cluster.env,
    );
    expect(legacyRes.status).toBe(200);
    const legacyList = (await legacyRes.json()) as RelayEnvelope[];
    expect(legacyList.length).toBe(46);
    expect(legacyList.map((e) => e.envelope_id)).toEqual([
      ...singleSenderEnvs.map((e) => e.envelope_id),
      ...concurrentEnvs.map((e) => e.envelope_id),
    ]);
  });

  test("visibility-order invariant: concurrent cross-isolate polling advancing after_seq never skips an earlier envelope", async () => {
    const now = 1_750_000_000_000;
    const cluster = createTestCluster({
      now: () => now,
      token: "vis-secret",
      maxYieldHops: 6,
    });

    const writerPops = [
      cluster.spawnIsolate(),
      cluster.spawnIsolate(),
      cluster.spawnIsolate(),
      cluster.spawnIsolate(),
    ];
    const readerPopA = cluster.spawnIsolate();
    const readerPopB = cluster.spawnIsolate();

    const total = 32;
    const envs = Array.from({ length: total }, (_, i) =>
      makeEnvelope({ created_at_ms: now + i * 5, ttl_secs: 3600 }),
    );

    let writersDone = false;
    const seenA: MailboxEntry[] = [];
    const seenB: MailboxEntry[] = [];

    const pollContinuously = async (
      readerPop: ReturnType<typeof createHandler>,
      limit: number,
      sink: MailboxEntry[],
    ) => {
      let checkpoint = 0;
      while (true) {
        const res = await readerPop.fetch(
          getMailboxReq(TAG_HEX, { afterSeq: checkpoint, limit }, "vis-secret"),
          cluster.env,
        );
        expect(res.status).toBe(200);
        const batch = (await res.json()) as MailboxEntry[];
        for (const entry of batch) {
          // Strict contiguity check: a later sequence can NEVER appear before an earlier one!
          expect(entry.sequence).toBe(checkpoint + 1);
          checkpoint = entry.sequence;
          sink.push(entry);
        }
        if (writersDone && batch.length === 0) break;
        await Promise.resolve();
      }
    };

    const writersPromise = Promise.all(
      envs.map(async (envItem, idx) => {
        // Stagger across microtasks so writers interleave heavily with active readers
        for (let k = 0; k < idx % 5; k++) await Promise.resolve();
        const res = await writerPops[idx % writerPops.length].fetch(
          postReq(envItem, "vis-secret"),
          cluster.env,
        );
        expect(res.status).toBe(202);
      }),
    ).then(() => {
      writersDone = true;
    });

    await Promise.all([
      writersPromise,
      pollContinuously(readerPopA, 1, seenA),
      pollContinuously(readerPopB, 3, seenB),
    ]);

    expect(seenA.length).toBe(total);
    expect(seenB.length).toBe(total);
    expect(seenA.map((e) => e.sequence)).toEqual(Array.from({ length: total }, (_, i) => i + 1));
    expect(seenB.map((e) => e.sequence)).toEqual(Array.from({ length: total }, (_, i) => i + 1));
    expect(new Set(seenA.map((e) => e.envelope.envelope_id))).toEqual(
      new Set(envs.map((e) => e.envelope_id)),
    );
    expect(seenB.map((e) => e.envelope.envelope_id)).toEqual(
      seenA.map((e) => e.envelope.envelope_id),
    );
  });

  test("short-TTL envelope expires via DO alarm without affecting a long-TTL envelope on the same tag", async () => {
    let now = 1_750_000_000_000;
    const cluster = createTestCluster({ now: () => now });
    const worker = cluster.spawnIsolate();

    const longEnv = makeEnvelope({ created_at_ms: now, ttl_secs: 86_400 });
    const shortEnv = makeEnvelope({ created_at_ms: now + 1000, ttl_secs: 20 });

    expect((await worker.fetch(postReq(longEnv), cluster.env)).status).toBe(202);
    expect((await worker.fetch(postReq(shortEnv), cluster.env)).status).toBe(202);

    const storage = cluster.mailboxDo.storages.get(TAG_HEX)!;
    // Alarm scheduled for earliest expiry: shortEnv, 20 s after it was received
    expect(storage.alarmAtMs).toBe(now + 20_000);

    // At t + 10s, both are live
    now += 10_000;
    let list = (await (await worker.fetch(getReq(TAG_HEX), cluster.env)).json()) as RelayEnvelope[];
    expect(list.map((e) => e.envelope_id)).toEqual([longEnv.envelope_id, shortEnv.envelope_id]);

    // At t + 25s, alarm fires -> deletes ONLY shortEnv and reschedules alarm for longEnv!
    now += 15_000;
    expect(await cluster.mailboxDo.runDueAlarms(now)).toBe(1);
    expect(storage.alarmAtMs).toBe(1_750_000_000_000 + 86_400_000);

    list = (await (await worker.fetch(getReq(TAG_HEX), cluster.env)).json()) as RelayEnvelope[];
    expect(list.map((e) => e.envelope_id)).toEqual([longEnv.envelope_id]);

    // At t + 86401s, second alarm cleans up longEnv leaving only meta:state
    now = 1_750_000_000_000 + 86_401_000;
    expect(await cluster.mailboxDo.runDueAlarms(now)).toBe(1);
    expect(storage.alarmAtMs).toBeNull();
    expect(Array.from(storage.data.keys())).toEqual(["meta:state"]);

    list = (await (await worker.fetch(getReq(TAG_HEX), cluster.env)).json()) as RelayEnvelope[];
    expect(list).toEqual([]);
  });

  test("retains read-only access to existing legacy KV tag:<hex> and migrates legacy env:<hex>:* / seq:<hex> seamlessly", async () => {
    const now = 1_750_000_000_000;
    const legacyKv = new MockLegacyKV({ now: () => now, pageSize: 2 });

    // Seed pre-upgrade legacy `tag:<hex>` array (live, expired, duplicate, corrupt)
    const legacyArrayLive = makeEnvelope({ created_at_ms: now - 5_000, ttl_secs: 600 });
    const legacyArrayExpired = makeEnvelope({ created_at_ms: now - 100_000, ttl_secs: 10 });
    const legacyArrayDup = makeEnvelope({ created_at_ms: now - 2_000, ttl_secs: 600 });
    legacyKv.seed(
      `tag:${TAG_HEX}`,
      JSON.stringify([legacyArrayLive, legacyArrayExpired, legacyArrayDup, { corrupt: true }, null]),
      { expiresAtMs: now + 600_000 },
    );

    // Seed pre-upgrade KV sequenced state (`seq:<hex>` + `env:<hex>:*`)
    const kvSeq49 = makeEnvelope({ created_at_ms: now - 4_000, ttl_secs: 600 });
    const kvSeq50 = makeEnvelope({ created_at_ms: now - 3_000, ttl_secs: 600 });
    const kvUnsequenced = makeEnvelope({ created_at_ms: now - 1_000, ttl_secs: 600 });
    legacyKv.seed(`seq:${TAG_HEX}`, JSON.stringify({ v: 1, last_sequence: 50 }));
    legacyKv.seed(
      `env:${TAG_HEX}:${kvSeq49.envelope_id}`,
      JSON.stringify({ v: 2, sequence: 49, expires_at_ms: now + 596_000, envelope: kvSeq49 }),
      {
        expiresAtMs: now + 596_000,
        metadata: {
          sequence: 49,
          created_at_ms: kvSeq49.created_at_ms,
          expires_at_ms: now + 596_000,
          envelope_id: kvSeq49.envelope_id,
        },
      },
    );
    legacyKv.seed(
      `env:${TAG_HEX}:${kvSeq50.envelope_id}`,
      JSON.stringify({ v: 2, sequence: 50, expires_at_ms: now + 597_000, envelope: kvSeq50 }),
      {
        expiresAtMs: now + 597_000,
        metadata: {
          sequence: 50,
          created_at_ms: kvSeq50.created_at_ms,
          expires_at_ms: now + 597_000,
          envelope_id: kvSeq50.envelope_id,
        },
      },
    );
    legacyKv.seed(
      `env:${TAG_HEX}:${kvUnsequenced.envelope_id}`,
      JSON.stringify({ v: 2, expires_at_ms: now + 599_000, envelope: kvUnsequenced }),
      {
        expiresAtMs: now + 599_000,
        metadata: {
          created_at_ms: kvUnsequenced.created_at_ms,
          expires_at_ms: now + 599_000,
          envelope_id: kvUnsequenced.envelope_id,
        },
      },
    );

    const cluster = createTestCluster({ now: () => now, legacyKv });
    const worker = cluster.spawnIsolate();

    // 1. Sequenced mailbox read imports legacy `env:*` & `seq:*` once into DO atomically
    const migratedRes = await worker.fetch(
      getMailboxReq(TAG_HEX, { afterSeq: 48, limit: 8 }),
      cluster.env,
    );
    expect(migratedRes.status).toBe(200);
    const migrated = (await migratedRes.json()) as MailboxEntry[];
    expect(migrated.map((e) => e.sequence)).toEqual([49, 50, 51]);
    expect(migrated.map((e) => e.envelope.envelope_id)).toEqual([
      kvSeq49.envelope_id,
      kvSeq50.envelope_id,
      kvUnsequenced.envelope_id,
    ]);

    // 2. New POSTs continue strictly above legacy high-water (52, 53) and NEVER write to legacy KV
    const newEnv = makeEnvelope({ created_at_ms: now + 500, ttl_secs: 600 });
    const postNew = await worker.fetch(postReq(newEnv), cluster.env);
    expect(postNew.status).toBe(202);
    expect(((await postNew.json()) as { sequence: number }).sequence).toBe(52);

    const postDup = await worker.fetch(postReq(legacyArrayDup), cluster.env);
    expect(postDup.status).toBe(202);
    expect(((await postDup.json()) as { sequence: number }).sequence).toBe(53);

    expect(legacyKv.putCalls).toBe(0);
    expect(legacyKv.deleteCalls).toBe(0);

    // 3. Legacy GET /v1/envelopes merges DO entries + legacy `tag:<hex>`, drops expired/corrupt, deduplicates
    const legacyGet = await worker.fetch(getReq(TAG_HEX, 0), cluster.env);
    expect(legacyGet.status).toBe(200);
    const merged = (await legacyGet.json()) as RelayEnvelope[];
    expect(merged.map((e) => e.envelope_id)).toEqual([
      legacyArrayLive.envelope_id,
      kvSeq49.envelope_id,
      kvSeq50.envelope_id,
      legacyArrayDup.envelope_id,
      kvUnsequenced.envelope_id,
      newEnv.envelope_id,
    ]);

    // `since_ms` filters across both DO and legacy KV entries
    const filteredRes = await worker.fetch(getReq(TAG_HEX, now - 2_000), cluster.env);
    const filtered = (await filteredRes.json()) as RelayEnvelope[];
    expect(filtered.map((e) => e.envelope_id)).toEqual([
      legacyArrayDup.envelope_id,
      kvUnsequenced.envelope_id,
      newEnv.envelope_id,
    ]);
  });

  test("sequenced /v1/mailboxes enforces auth, pagination, and monotonic sequences across DO eviction and empty-queue expiry", async () => {
    let now = 1_750_000_000_000;
    const cluster = createTestCluster({ now: () => now, token: "mailbox-secret" });
    const worker1 = cluster.spawnIsolate();

    // Unauthorized mailbox poll rejected with 401
    expect(
      (await worker1.fetch(getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 8 }), cluster.env)).status,
    ).toBe(401);
    expect(
      (await worker1.fetch(getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 8 }, "wrong"), cluster.env))
        .status,
    ).toBe(401);

    // Invalid parameters rejected with 400
    expect(
      (
        await worker1.fetch(
          getMailboxReq("not-hex", { afterSeq: 0, limit: 8 }, "mailbox-secret"),
          cluster.env,
        )
      ).status,
    ).toBe(400);
    expect(
      (
        await worker1.fetch(
          getMailboxReq(TAG_HEX, { afterSeq: -1, limit: 8 }, "mailbox-secret"),
          cluster.env,
        )
      ).status,
    ).toBe(400);
    expect(
      (
        await worker1.fetch(
          getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 0 }, "mailbox-secret"),
          cluster.env,
        )
      ).status,
    ).toBe(400);

    // Upload 12 envelopes (including one with an older created_at_ms) with 30s TTL
    const uploaded: RelayEnvelope[] = [];
    for (let i = 0; i < 12; i++) {
      const e = makeEnvelope({
        created_at_ms: i === 10 ? now - 5_000 : now + i * 10,
        ttl_secs: 30,
      });
      const r = await worker1.fetch(postReq(e, "mailbox-secret"), cluster.env);
      expect(r.status).toBe(202);
      const body = (await r.json()) as { accepted: boolean; envelope_id: string; sequence: number };
      expect(body.accepted).toBe(true);
      expect(body.sequence).toBe(i + 1);
      uploaded.push(e);
    }

    // Duplicate POST from a DIFFERENT edge isolate preserves the exact same sequence idempotently
    const workerOtherPop = cluster.spawnIsolate();
    const dupRes = await workerOtherPop.fetch(postReq(uploaded[3], "mailbox-secret"), cluster.env);
    expect(dupRes.status).toBe(202);
    expect(((await dupRes.json()) as { sequence: number }).sequence).toBe(4);

    // Paginate with limit=8 (matches native RelayClient::poll_mailbox)
    const page1 = (await (
      await workerOtherPop.fetch(
        getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 8 }, "mailbox-secret"),
        cluster.env,
      )
    ).json()) as MailboxEntry[];
    expect(page1.map((e) => e.sequence)).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);

    const page2 = (await (
      await workerOtherPop.fetch(
        getMailboxReq(TAG_HEX, { afterSeq: 8, limit: 8 }, "mailbox-secret"),
        cluster.env,
      )
    ).json()) as MailboxEntry[];
    expect(page2.map((e) => e.sequence)).toEqual([9, 10, 11, 12]);
    expect(page2.map((e) => e.envelope.envelope_id)).toEqual(
      uploaded.slice(8).map((e) => e.envelope_id),
    );

    const emptyPage = (await (
      await workerOtherPop.fetch(
        getMailboxReq(TAG_HEX, { afterSeq: 12, limit: 8 }, "mailbox-secret"),
        cluster.env,
      )
    ).json()) as MailboxEntry[];
    expect(emptyPage).toEqual([]);

    // Expire ALL envelopes via alarm -> queue completely empty
    now += 120_000;
    expect(await cluster.mailboxDo.runDueAlarms(now)).toBe(1);
    const storage = cluster.mailboxDo.storages.get(TAG_HEX)!;
    expect(Array.from(storage.data.keys())).toEqual(["meta:state"]);

    // Evict live Durable Object instance + spawn brand-new edge Worker isolate
    cluster.mailboxDo.evictAll();
    const workerAfterRestart = cluster.spawnIsolate();

    const afterEmpty = (await (
      await workerAfterRestart.fetch(
        getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 8 }, "mailbox-secret"),
        cluster.env,
      )
    ).json()) as MailboxEntry[];
    expect(afterEmpty).toEqual([]);

    // Post-eviction upload after empty queue MUST receive sequence 13 (> checkpoint 12)
    const postRestartEnv = makeEnvelope({ created_at_ms: now, ttl_secs: 600 });
    const postRestartRes = await workerAfterRestart.fetch(
      postReq(postRestartEnv, "mailbox-secret"),
      cluster.env,
    );
    expect(postRestartRes.status).toBe(202);
    const postRestartBody = (await postRestartRes.json()) as { sequence: number };
    expect(postRestartBody.sequence).toBe(13);

    const resumed = (await (
      await workerAfterRestart.fetch(
        getMailboxReq(TAG_HEX, { afterSeq: 12, limit: 8 }, "mailbox-secret"),
        cluster.env,
      )
    ).json()) as MailboxEntry[];
    expect(resumed.length).toBe(1);
    expect(resumed[0].sequence).toBe(13);
    expect(resumed[0].envelope.envelope_id).toBe(postRestartEnv.envelope_id);
  });

  test("enforces maxEnvelopesPerTag by persisted sequence (FIFO) and rejects invalid payloads or missing MAILBOX_DO", async () => {
    const now = 1_750_000_000_000;
    const cluster = createTestCluster({
      now: () => now,
      maxEnvelopesPerTag: 3,
      token: "secret-abc",
    });
    const worker = cluster.spawnIsolate();

    // Unauthenticated health endpoints report durable-object-sqlite storage
    const h1 = await worker.fetch(new Request("https://relay.example.com/healthz"), cluster.env);
    expect(h1.status).toBe(200);
    const h1Body = (await h1.json()) as Record<string, unknown>;
    expect(h1Body.ok).toBe(true);
    expect(h1Body.storage).toBe("durable-object-sqlite");

    const h2 = await worker.fetch(new Request("https://relay.example.com/health"), cluster.env);
    expect(h2.status).toBe(200);

    // Validation & auth rejections
    expect((await worker.fetch(postReq(makeEnvelope()), cluster.env)).status).toBe(401);
    expect(
      (await worker.fetch(postReq(makeEnvelope({ ttl_secs: 0 }), "secret-abc"), cluster.env))
        .status,
    ).toBe(400);
    expect(
      (
        await worker.fetch(
          postReq(makeEnvelope({ ttl_secs: -5 }), "secret-abc"),
          cluster.env,
        )
      ).status,
    ).toBe(400);
    expect(
      (
        await worker.fetch(
          postReq(makeEnvelope({ envelope_id: "bad:id/inject" }), "secret-abc"),
          cluster.env,
        )
      ).status,
    ).toBe(400);
    expect(
      (await worker.fetch(postReq(makeEnvelope({ ciphertext: [] }), "secret-abc"), cluster.env))
        .status,
    ).toBe(400);

    // Upload 5 envelopes -> newest 3 survive (sequences 3, 4, 5)
    const envs = Array.from({ length: 5 }, (_, i) =>
      makeEnvelope({ created_at_ms: now + i * 100, ttl_secs: MAX_TTL_SECS * 10 }),
    );
    for (const e of envs) {
      expect((await worker.fetch(postReq(e, "secret-abc"), cluster.env)).status).toBe(202);
    }

    // Offline-aged upload with older created_at_ms gets sequence 6 and evicts sequence 3
    const offlineAged = makeEnvelope({ created_at_ms: now - 10_000, ttl_secs: 600 });
    const agedRes = await worker.fetch(postReq(offlineAged, "secret-abc"), cluster.env);
    expect(agedRes.status).toBe(202);
    expect(((await agedRes.json()) as { sequence: number }).sequence).toBe(6);

    // Uppercase routing tag hex works cleanly and TTL remained clamped to MAX_TTL_SECS
    const mbRes = await worker.fetch(
      getMailboxReq(TAG_HEX.toUpperCase(), { afterSeq: 0, limit: 8 }, "secret-abc"),
      cluster.env,
    );
    expect(mbRes.status).toBe(200);
    const entries = (await mbRes.json()) as MailboxEntry[];
    expect(entries.map((e) => e.sequence)).toEqual([4, 5, 6]);
    expect(entries[0].envelope.ttl_secs).toBe(MAX_TTL_SECS);
    expect(entries.map((e) => e.envelope.envelope_id)).toEqual([
      envs[3].envelope_id,
      envs[4].envelope_id,
      offlineAged.envelope_id,
    ]);

    // Missing MAILBOX_DO binding fails closed with 503 instead of silently falling back to unsafe KV
    const misconfiguredEnv: Env = { RELAY_TOKEN: "secret-abc" };
    expect(
      (await worker.fetch(postReq(makeEnvelope(), "secret-abc"), misconfiguredEnv)).status,
    ).toBe(503);
    expect(
      (
        await worker.fetch(
          getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 8 }, "secret-abc"),
          misconfiguredEnv,
        )
      ).status,
    ).toBe(503);
  });

  test("atomic transaction rollback leaves no sequence gap and batched alarm GC deletes >128 keys cleanly", async () => {
    let now = 1_750_000_000_000;
    const cluster = createTestCluster({ now: () => now, maxEnvelopesPerTag: 128 });
    const worker = cluster.spawnIsolate();

    // Seed 1 envelope so DO storage exists (sequence 1)
    const first = makeEnvelope({ created_at_ms: now, ttl_secs: 60 });
    expect((await worker.fetch(postReq(first), cluster.env)).status).toBe(202);

    // Inject failure mid-transaction (after meta:state + seq:* put, during id:* put)
    const storage = cluster.mailboxDo.storages.get(TAG_HEX)!;
    storage.failNextPutKeyPrefix = "id:";
    const failedEnv = makeEnvelope({ created_at_ms: now + 10, ttl_secs: 60 });
    await expect(worker.fetch(postReq(failedEnv), cluster.env)).rejects.toThrow(
      "simulated storage write failure",
    );

    // Transaction rolled back completely: sequence 2 was NOT committed and failedEnv is absent
    const afterRollback = (await (
      await worker.fetch(getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 8 }), cluster.env)
    ).json()) as MailboxEntry[];
    expect(afterRollback.map((e) => e.sequence)).toEqual([1]);

    // Subsequent upload cleanly receives sequence 2 (no gap!)
    const retryRes = await worker.fetch(postReq(failedEnv), cluster.env);
    expect(retryRes.status).toBe(202);
    expect(((await retryRes.json()) as { sequence: number }).sequence).toBe(2);

    // Upload 78 more envelopes (total 80 -> 160 DO keys > 128-key per-delete limit)
    for (let i = 0; i < 78; i++) {
      const e = makeEnvelope({ created_at_ms: now + 20 + i, ttl_secs: 60 });
      expect((await worker.fetch(postReq(e), cluster.env)).status).toBe(202);
    }

    // Expire all 80 simultaneously via alarm -> batched deletes succeed cleanly leaving only meta:state
    now += 120_000;
    expect(await cluster.mailboxDo.runDueAlarms(now)).toBe(1);
    expect(Array.from(storage.data.keys())).toEqual(["meta:state"]);

    // Next upload after batch cleanup gets sequence 81
    const nextEnv = makeEnvelope({ created_at_ms: now, ttl_secs: 600 });
    const nextRes = await worker.fetch(postReq(nextEnv), cluster.env);
    expect(nextRes.status).toBe(202);
    expect(((await nextRes.json()) as { sequence: number }).sequence).toBe(81);
  });

  test("read-only GET does not write DO state, streaming body cutoff rejects >2 MiB, and CORS preflight works", async () => {
    const now = 1_760_000_000_000;
    const cluster = createTestCluster({ now: () => now, maxEnvelopesPerTag: 32 });
    const worker = cluster.spawnIsolate();
    const corsEnv: Env = {
      ...cluster.env,
      ALLOWED_ORIGINS: "https://app.unisync.org,http://localhost:5173",
    };

    // 1. Read-only GET on a fresh tag writes ZERO keys to Durable Object storage
    const freshTag = "a".repeat(64);
    const emptyRes = await worker.fetch(
      getMailboxReq(freshTag, { afterSeq: 0, limit: 8 }),
      corsEnv,
    );
    expect(emptyRes.status).toBe(200);
    expect(await emptyRes.json()).toEqual([]);
    const freshStorage = cluster.mailboxDo.storages.get(freshTag);
    expect(freshStorage?.data.size ?? 0).toBe(0);

    // 2. CORS preflight accepts allowlisted origin and rejects unknown origin
    const okOpt = await worker.fetch(
      new Request("https://relay.example/v1/envelopes", {
        method: "OPTIONS",
        headers: { origin: "https://app.unisync.org" },
      }),
      corsEnv,
    );
    expect(okOpt.status).toBe(204);
    expect(okOpt.headers.get("access-control-allow-origin")).toBe("https://app.unisync.org");

    const badOpt = await worker.fetch(
      new Request("https://relay.example/v1/envelopes", {
        method: "OPTIONS",
        headers: { origin: "https://evil.example" },
      }),
      corsEnv,
    );
    expect(badOpt.status).toBe(403);

    // 3. Oversized streaming POST (>2 MiB) is rejected with 413 via bounded reader
    const hugeStream = new ReadableStream<Uint8Array>({
      start(controller) {
        const chunk = new Uint8Array(512 * 1024);
        for (let i = 0; i < 6; i++) controller.enqueue(chunk);
        controller.close();
      },
    });
    const tooLarge = await worker.fetch(
      new Request("https://relay.example/v1/envelopes", {
        method: "POST",
        headers: { "content-type": "application/json", origin: "https://app.unisync.org" },
        body: hugeStream,
      }),
      corsEnv,
    );
    expect(tooLarge.status).toBe(413);
    expect(tooLarge.headers.get("access-control-allow-origin")).toBe("https://app.unisync.org");
  });

  test("partial after_seq=0 limit=1 scan deleting expired head never pushes back earlier later-page alarm", async () => {
    let now = 1_765_000_000_000;
    const cluster = createTestCluster({ now: () => now, maxEnvelopesPerTag: 32 });
    const worker = cluster.spawnIsolate();

    // Seq 1: expires at T+5s; Seq 2..9: expire at T+1000s; Seq 10: expires at T+10s
    expect((await worker.fetch(postReq(makeEnvelope({ created_at_ms: now, ttl_secs: 5 })), cluster.env)).status).toBe(202);
    for (let i = 0; i < 8; i++) {
      expect(
        (await worker.fetch(postReq(makeEnvelope({ created_at_ms: now + i + 1, ttl_secs: 1000 })), cluster.env)).status,
      ).toBe(202);
    }
    const seq10Expiry = now + 10_000;
    expect((await worker.fetch(postReq(makeEnvelope({ created_at_ms: now + 20, ttl_secs: 10 })), cluster.env)).status).toBe(202);

    // Advance past Seq 1 expiry (T+6s) and set existing alarm to Seq 10's T+10s expiry
    now += 6_000;
    const storage = cluster.mailboxDo.storages.get(TAG_HEX)!;
    storage.alarmAtMs = seq10Expiry;

    // Partial scan (`after_seq=0&limit=1`) reads only page 1 (seqs 1..8), deletes expired seq 1,
    // returns seq 2, and MUST NOT overwrite the earlier seq 10 alarm (T+10s) with T+1000s!
    const page1 = await worker.fetch(getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 1 }), cluster.env);
    expect(page1.status).toBe(200);
    const items = (await page1.json()) as MailboxEntry[];
    expect(items.map((e) => e.sequence)).toEqual([2]);
    expect(storage.alarmAtMs).toBe(seq10Expiry);
  });
});

describe("limits and upgrades", () => {
  const now = 1_770_000_000_000;
  const read = async (cluster: ReturnType<typeof createTestCluster>, worker = cluster.spawnIsolate()) =>
    (await (await worker.fetch(getMailboxReq(TAG_HEX, { afterSeq: 0 }), cluster.env)).json()) as MailboxEntry[];

  test("a sender with a slow or fast clock is kept for its TTL from receipt", async () => {
    let clock = now;
    const cluster = createTestCluster({ now: () => clock });
    const worker = cluster.spawnIsolate();
    for (const skew of [-3_600_000, 3_600_000]) {
      const env = makeEnvelope({ created_at_ms: now + skew, ttl_secs: 60 });
      expect((await worker.fetch(postReq(env), cluster.env)).status).toBe(202);
    }
    clock = now + 59_000;
    expect(await read(cluster, worker)).toHaveLength(2);
    clock = now + 61_000;
    expect(await read(cluster, worker)).toHaveLength(0);
  });

  test("the sender is told when older items were removed for room", async () => {
    const cluster = createTestCluster({ now: () => now, maxEnvelopesPerTag: 1 });
    const worker = cluster.spawnIsolate();
    const first = await (await worker.fetch(postReq(makeEnvelope()), cluster.env)).json();
    const second = await (await worker.fetch(postReq(makeEnvelope()), cluster.env)).json();
    expect(first).not.toHaveProperty("dropped");
    expect(second).toMatchObject({ accepted: true, dropped: 1 });
  });

  const direct = (options: WorkerOptions) => {
    const storage = new MockDurableObjectStorage();
    const object = new MailboxDurableObject(
      new MockDurableObjectState("t", storage),
      {},
      { now: () => now, ...options },
    );
    const url = `https://mailbox.internal/internal/tags/${TAG_HEX}`;
    return {
      storage,
      post: (env: RelayEnvelope) =>
        object.fetch(new Request(url + "/envelopes", { method: "POST", body: JSON.stringify(env) })),
      get: (path: string) => object.fetch(new Request(url + path)),
    };
  };
  const size = JSON.stringify(makeEnvelope({ created_at_ms: now })).length;

  test("a mailbox full by size refuses the upload and keeps what it holds", async () => {
    const box = direct({ maxBytesPerTag: size * 3 + 10 });
    const statuses: number[] = [];
    for (let i = 0; i < 5; i++) statuses.push((await box.post(makeEnvelope({ created_at_ms: now }))).status);
    expect(statuses).toEqual([202, 202, 202, 507, 507]);
    const held = (await (await box.get("/mailbox?after_seq=0")).json()) as MailboxEntry[];
    expect(held.map((e) => e.sequence)).toEqual([1, 2, 3]);
  });

  test("each cursor reply fits the budget and always makes progress", async () => {
    const box = direct({ maxResponseBytes: size + 1 });
    for (let i = 0; i < 3; i++) await box.post(makeEnvelope({ created_at_ms: now }));
    const page = (await (await box.get("/mailbox?after_seq=1")).json()) as MailboxEntry[];
    expect(page.map((e) => e.sequence)).toEqual([2]);
  });

  test("timestamp readers get the oldest first, whole timestamps, and lose nothing", async () => {
    const box = direct({ maxResponseBytes: size * 2 + 10 });
    // Uploaded out of order; three share one timestamp and exceed the budget.
    const times = [now + 3, now, now + 1, now + 1, now + 1, now + 2];
    for (const created_at_ms of times) await box.post(makeEnvelope({ created_at_ms }));
    const seen: number[] = [];
    let since = 0;
    for (let round = 0; round < 10; round++) {
      const page = (await (await box.get("/envelopes?since_ms=" + since)).json()) as RelayEnvelope[];
      if (!page.length) break;
      seen.push(...page.map((e) => e.created_at_ms - now));
      since = page[page.length - 1].created_at_ms + 1;
    }
    expect(seen).toEqual([0, 1, 1, 1, 2, 3]);
  });

  test("without a token the relay refuses requests unless it is explicitly open", async () => {
    const cluster = createTestCluster({ now: () => now });
    const worker = cluster.spawnIsolate();
    const closed: Env = { MAILBOX_DO: cluster.env.MAILBOX_DO };
    for (const request of [postReq(makeEnvelope()), getReq(TAG_HEX), getMailboxReq(TAG_HEX)]) {
      const res = await worker.fetch(request, closed);
      expect(res.status).toBe(503);
      expect(((await res.json()) as { error: string }).error).toContain("RELAY_TOKEN");
    }
    const health = await worker.fetch(new Request("https://relay.example/healthz"), closed);
    expect(await health.json()).toMatchObject({ ok: true, configured: false });
    expect((await worker.fetch(getMailboxReq(TAG_HEX), cluster.env)).status).toBe(200);
  });

  test("records written by an earlier Worker stay readable, expire and count toward limits", async () => {
    let clock = now;
    const cluster = createTestCluster({ now: () => clock, maxEnvelopesPerTag: 12 });
    const storage = new MockDurableObjectStorage();
    cluster.mailboxDo.storages.set(TAG_HEX, storage);
    for (let seq = 1; seq <= 11; seq++) {
      const envelope = makeEnvelope({ ttl_secs: seq === 1 ? 10 : 3600 });
      const key = String(seq).padStart(16, "0");
      storage.data.set("seq:" + key, {
        v: 2,
        sequence: seq,
        expires_at_ms: now + envelope.ttl_secs * 1000,
        envelope,
      });
      storage.data.set("id:" + envelope.envelope_id, seq);
    }
    storage.data.set("meta:state", { v: 1, last_sequence: 11, kv_migrated: true });
    clock = now + 20_000;
    const worker = cluster.spawnIsolate();
    expect((await read(cluster, worker)).map((e) => e.sequence)).toEqual([2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
    for (let i = 0; i < 3; i++) await worker.fetch(postReq(makeEnvelope()), cluster.env);
    expect((await read(cluster, worker)).map((e) => e.sequence)).toEqual([3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
    expect([...storage.data.keys()].filter((k) => k.startsWith("m:"))).toHaveLength(12);
  });

  test("an unconfigured relay accepts the app served from this computer, and limits each address", async () => {
    const cluster = createTestCluster({ now: () => now });
    const worker = cluster.spawnIsolate();
    const preflight = (origin: string) =>
      worker.fetch(
        new Request("https://relay.example/v1/envelopes", { method: "OPTIONS", headers: { origin } }),
        cluster.env,
      );
    expect((await preflight("http://localhost:4173")).status).toBe(204);
    expect((await preflight("http://localhost.example.com")).status).toBe(403);
    const limited: Env = { ...cluster.env, RATE_LIMITER: { limit: async () => ({ success: false }) } };
    expect((await worker.fetch(getMailboxReq(TAG_HEX), limited)).status).toBe(429);
  });
});
