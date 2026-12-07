import { describe, expect, test } from "bun:test";
import {
  createHandler,
  MAX_TTL_SECS,
  MIN_KV_TTL_SECS,
  type Env,
  type MailboxEntry,
  type MailboxKV,
  type MailboxKVListResult,
  type RelayEnvelope,
} from "./worker";

interface MockEntry {
  value: string;
  expiresAtMs: number | null;
  metadata?: unknown;
}

/**
 * Faithful Cloudflare KV mock that:
 * - enforces Cloudflare's minimum 60s expirationTtl,
 * - expires keys automatically on simulated clock advance,
 * - supports paginated `list({ prefix, cursor })`, and
 * - yields asynchronously on every operation to expose concurrent RMW races.
 */
class MockMailboxKV implements MailboxKV {
  readonly entries = new Map<string, MockEntry>();
  readonly putTtls = new Map<string, number>();
  private readonly nowFn: () => number;
  private readonly pageSize: number;
  private readonly maxYieldHops: number;
  private rngState = 0x9e3779b9;

  constructor(opts: { now: () => number; pageSize?: number; maxYieldHops?: number }) {
    this.nowFn = opts.now;
    this.pageSize = opts.pageSize ?? 1000;
    this.maxYieldHops = opts.maxYieldHops ?? 1;
  }

  private async yieldIo(): Promise<void> {
    this.rngState = (Math.imul(this.rngState, 1664525) + 1013904223) >>> 0;
    const hops = (this.rngState % this.maxYieldHops) + 1;
    for (let i = 0; i < hops; i++) {
      await Promise.resolve();
    }
  }

  private isAlive(entry: MockEntry): boolean {
    return entry.expiresAtMs === null || entry.expiresAtMs > this.nowFn();
  }

  async get<T = unknown>(key: string, _type: "json"): Promise<T | null> {
    await this.yieldIo();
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
    options?: {
      expiration?: number;
      expirationTtl?: number;
      metadata?: unknown;
    },
  ): Promise<void> {
    await this.yieldIo();
    let expiresAtMs: number | null = null;
    if (options?.expirationTtl !== undefined) {
      if (options.expirationTtl < MIN_KV_TTL_SECS) {
        throw new Error(`KV expirationTtl ${options.expirationTtl} < ${MIN_KV_TTL_SECS}`);
      }
      expiresAtMs = this.nowFn() + options.expirationTtl * 1000;
      this.putTtls.set(key, options.expirationTtl);
    } else if (options?.expiration !== undefined) {
      expiresAtMs = options.expiration * 1000;
    }
    this.entries.set(key, {
      value,
      expiresAtMs,
      metadata: options?.metadata,
    });
  }

  async list(options?: {
    prefix?: string;
    limit?: number;
    cursor?: string;
  }): Promise<MailboxKVListResult> {
    await this.yieldIo();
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
    await this.yieldIo();
    this.entries.delete(key);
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

describe("Cloudflare KV zero-knowledge mailbox worker", () => {
  test("concurrent POSTs to the same routing tag lose zero envelopes", async () => {
    const now = 1_750_000_000_000;
    const kv = new MockMailboxKV({ now: () => now, pageSize: 7, maxYieldHops: 6 });
    const worker = createHandler({ now: () => now });
    const env: Env = { MAILBOX: kv, RELAY_TOKEN: "top-secret-token" };

    const envelopes = Array.from({ length: 40 }, (_, i) =>
      makeEnvelope({
        created_at_ms: now + i * 10,
        ttl_secs: 3600,
      }),
    );

    const responses = await Promise.all(
      envelopes.map((e) => worker.fetch(postReq(e, "top-secret-token"), env)),
    );
    for (const res of responses) {
      expect(res.status).toBe(202);
    }

    const listRes = await worker.fetch(getReq(TAG_HEX, 0, "top-secret-token"), env);
    expect(listRes.status).toBe(200);
    const stored = (await listRes.json()) as RelayEnvelope[];
    expect(stored.length).toBe(40);
    expect(stored.map((e) => e.envelope_id)).toEqual(envelopes.map((e) => e.envelope_id));

    // Sequenced /v1/mailboxes also returns all 40 with strictly ascending positive sequences
    const mbRes = await worker.fetch(
      getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 128 }, "top-secret-token"),
      env,
    );
    expect(mbRes.status).toBe(200);
    const mbEntries = (await mbRes.json()) as MailboxEntry[];
    expect(mbEntries.length).toBe(40);
    for (let i = 0; i < mbEntries.length; i++) {
      expect(mbEntries[i].sequence).toBeGreaterThan(0);
      if (i > 0) {
        expect(mbEntries[i].sequence).toBeGreaterThan(mbEntries[i - 1].sequence);
      }
    }
    expect(new Set(mbEntries.map((e) => e.envelope.envelope_id))).toEqual(
      new Set(envelopes.map((e) => e.envelope_id)),
    );
  });

  test("short-TTL envelope never truncates a long-TTL envelope on the same tag", async () => {
    let now = 1_750_000_000_000;
    const kv = new MockMailboxKV({ now: () => now });
    const worker = createHandler({ now: () => now });
    const env: Env = { MAILBOX: kv };

    const longEnv = makeEnvelope({
      created_at_ms: now,
      ttl_secs: 86_400, // 24 hours
    });
    const shortEnv = makeEnvelope({
      created_at_ms: now + 1000,
      ttl_secs: 20, // 20 seconds (< KV 60s minimum)
    });

    expect((await worker.fetch(postReq(longEnv), env)).status).toBe(202);
    expect((await worker.fetch(postReq(shortEnv), env)).status).toBe(202);

    // KV TTL for short envelope clamped up to >= 60s, while long envelope stays 86400s
    expect(kv.putTtls.get(`env:${TAG_HEX}:${longEnv.envelope_id}`)).toBe(86_400);
    expect(kv.putTtls.get(`env:${TAG_HEX}:${shortEnv.envelope_id}`)).toBe(MIN_KV_TTL_SECS);

    // At t + 10s, both are returned
    now += 10_000;
    let list = (await (await worker.fetch(getReq(TAG_HEX), env)).json()) as RelayEnvelope[];
    expect(list.map((e) => e.envelope_id)).toEqual([longEnv.envelope_id, shortEnv.envelope_id]);

    // At t + 25s (short envelope expired at t + 21s even though KV TTL is 60s!), only longEnv remains
    now += 15_000;
    list = (await (await worker.fetch(getReq(TAG_HEX), env)).json()) as RelayEnvelope[];
    expect(list.map((e) => e.envelope_id)).toEqual([longEnv.envelope_id]);

    // At t + 120s (well past shortEnv's 60s KV key expiry), longEnv is STILL intact!
    now += 95_000;
    list = (await (await worker.fetch(getReq(TAG_HEX), env)).json()) as RelayEnvelope[];
    expect(list.map((e) => e.envelope_id)).toEqual([longEnv.envelope_id]);

    // At t + 86401s, longEnv expires cleanly too
    now = 1_750_000_000_000 + 86_401_000;
    list = (await (await worker.fetch(getReq(TAG_HEX), env)).json()) as RelayEnvelope[];
    expect(list).toEqual([]);
  });

  test("preserves existing legacy tag:<hex> data, deduplicates, and filters expired legacy items", async () => {
    let now = 1_750_000_000_000;
    const kv = new MockMailboxKV({ now: () => now });
    const worker = createHandler({ now: () => now });
    const env: Env = { MAILBOX: kv };

    const legacyLive = makeEnvelope({ created_at_ms: now - 5_000, ttl_secs: 600 });
    const legacyExpired = makeEnvelope({ created_at_ms: now - 100_000, ttl_secs: 10 });
    const legacyDuplicated = makeEnvelope({ created_at_ms: now - 2_000, ttl_secs: 600 });

    // Seed pre-upgrade KV array under `tag:<hex>`
    await kv.put(
      `tag:${TAG_HEX}`,
      JSON.stringify([legacyLive, legacyExpired, legacyDuplicated]),
      { expirationTtl: 600 },
    );

    // Upload a brand-new envelope and re-upload `legacyDuplicated` using the new per-envelope path
    const newEnv = makeEnvelope({ created_at_ms: now + 500, ttl_secs: 600 });
    expect((await worker.fetch(postReq(newEnv), env)).status).toBe(202);
    expect((await worker.fetch(postReq(legacyDuplicated), env)).status).toBe(202);

    // Legacy `tag:<hex>` key was NOT clobbered by POSTs
    expect(kv.entries.has(`tag:${TAG_HEX}`)).toBe(true);

    // GET merges legacy live + new per-envelope entries, drops expired, and deduplicates by envelope_id
    const res = await worker.fetch(getReq(TAG_HEX, 0), env);
    expect(res.status).toBe(200);
    const items = (await res.json()) as RelayEnvelope[];
    expect(items.map((e) => e.envelope_id)).toEqual([
      legacyLive.envelope_id,
      legacyDuplicated.envelope_id,
      newEnv.envelope_id,
    ]);

    // `since_ms` filters across BOTH legacy and new entries
    const filteredRes = await worker.fetch(getReq(TAG_HEX, now - 2_000), env);
    const filtered = (await filteredRes.json()) as RelayEnvelope[];
    expect(filtered.map((e) => e.envelope_id)).toEqual([
      legacyDuplicated.envelope_id,
      newEnv.envelope_id,
    ]);
  });

  test("rejects invalid/expired/zero-TTL envelopes, enforces auth, and clamps excessive TTL", async () => {
    const now = 1_750_000_000_000;
    const kv = new MockMailboxKV({ now: () => now });
    const worker = createHandler({ now: () => now });
    const env: Env = { MAILBOX: kv, RELAY_TOKEN: "secret-abc" };

    // Health check works without auth
    const health = await worker.fetch(new Request("https://relay.example.com/healthz"), env);
    expect(health.status).toBe(200);
    expect(((await health.json()) as Record<string, unknown>).ok).toBe(true);

    // Missing or wrong bearer token -> 401
    expect((await worker.fetch(postReq(makeEnvelope()), env)).status).toBe(401);
    expect((await worker.fetch(postReq(makeEnvelope(), "wrong"), env)).status).toBe(401);

    // ttl_secs <= 0 -> 400
    expect(
      (await worker.fetch(postReq(makeEnvelope({ ttl_secs: 0 }), "secret-abc"), env)).status,
    ).toBe(400);

    // Already expired -> 400
    expect(
      (
        await worker.fetch(
          postReq(makeEnvelope({ created_at_ms: now - 120_000, ttl_secs: 60 }), "secret-abc"),
          env,
        )
      ).status,
    ).toBe(400);

    // Unsafe envelope_id containing delimiter -> 400
    expect(
      (
        await worker.fetch(
          postReq(makeEnvelope({ envelope_id: "bad:id/inject" }), "secret-abc"),
          env,
        )
      ).status,
    ).toBe(400);

    // Empty ciphertext -> 400
    expect(
      (await worker.fetch(postReq(makeEnvelope({ ciphertext: [] }), "secret-abc"), env)).status,
    ).toBe(400);

    // Future-skewed timestamp + huge ttl_secs gets clamped to MAX_TTL_SECS
    const huge = makeEnvelope({
      created_at_ms: now + 365 * 24 * 60 * 60 * 1000,
      ttl_secs: MAX_TTL_SECS * 10,
    });
    expect((await worker.fetch(postReq(huge, "secret-abc"), env)).status).toBe(202);
    expect(kv.putTtls.get(`env:${TAG_HEX}:${huge.envelope_id}`)).toBe(MAX_TTL_SECS);
  });

  test("enforces maxEnvelopesPerTag by persisted sequence (FIFO) so offline-aged uploads survive", async () => {
    const now = 1_750_000_000_000;
    const kv = new MockMailboxKV({ now: () => now, pageSize: 2 });
    const worker = createHandler({ now: () => now, maxEnvelopesPerTag: 3 });
    const env: Env = { MAILBOX: kv };

    const envs = Array.from({ length: 5 }, (_, i) =>
      makeEnvelope({ created_at_ms: now + i * 100, ttl_secs: 600 }),
    );
    for (const e of envs) {
      expect((await worker.fetch(postReq(e), env)).status).toBe(202);
    }

    const res = await worker.fetch(getReq(TAG_HEX), env);
    const items = (await res.json()) as RelayEnvelope[];
    expect(items.map((e) => e.envelope_id)).toEqual(envs.slice(2).map((e) => e.envelope_id));

    // An offline-created envelope with an older created_at_ms gets a newer sequence
    // and evicts the oldest persisted sequence instead of being rejected.
    const offlineAged = makeEnvelope({ created_at_ms: now - 10_000, ttl_secs: 600 });
    const agedResp = await worker.fetch(postReq(offlineAged), env);
    expect(agedResp.status).toBe(202);
    const agedBody = (await agedResp.json()) as { sequence: number };
    expect(agedBody.sequence).toBe(6);

    const mbRes = await worker.fetch(getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 8 }), env);
    expect(mbRes.status).toBe(200);
    const entries = (await mbRes.json()) as MailboxEntry[];
    expect(entries.map((e) => e.sequence)).toEqual([4, 5, 6]);
    expect(entries.map((e) => e.envelope.envelope_id)).toEqual([
      envs[3].envelope_id,
      envs[4].envelope_id,
      offlineAged.envelope_id,
    ]);

    // Zero capacity still rejects with 429
    const zeroCapWorker = createHandler({ now: () => now, maxEnvelopesPerTag: 0 });
    expect((await zeroCapWorker.fetch(postReq(makeEnvelope({ created_at_ms: now })), env)).status).toBe(
      429,
    );
  });

  test("sequenced /v1/mailboxes endpoint enforces auth, pagination, and monotonic sequences across restart and empty-queue expiry", async () => {
    let now = 1_750_000_000_000;
    const kv = new MockMailboxKV({ now: () => now, pageSize: 5 });
    const env: Env = { MAILBOX: kv, RELAY_TOKEN: "mailbox-secret" };
    const worker1 = createHandler({ now: () => now });

    // Unauthorized mailbox poll rejected with 401
    expect((await worker1.fetch(getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 8 }), env)).status).toBe(
      401,
    );
    expect(
      (await worker1.fetch(getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 8 }, "wrong"), env)).status,
    ).toBe(401);

    // Invalid parameters rejected with 400
    expect(
      (await worker1.fetch(getMailboxReq("not-hex", { afterSeq: 0, limit: 8 }, "mailbox-secret"), env))
        .status,
    ).toBe(400);
    expect(
      (await worker1.fetch(getMailboxReq(TAG_HEX, { afterSeq: -1, limit: 8 }, "mailbox-secret"), env))
        .status,
    ).toBe(400);
    expect(
      (await worker1.fetch(getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 0 }, "mailbox-secret"), env))
        .status,
    ).toBe(400);

    // Upload 12 envelopes (including one with older created_at_ms) with 30s TTL
    const uploaded: RelayEnvelope[] = [];
    for (let i = 0; i < 12; i++) {
      const e = makeEnvelope({
        created_at_ms: i === 10 ? now - 5_000 : now + i * 10,
        ttl_secs: 30,
      });
      const r = await worker1.fetch(postReq(e, "mailbox-secret"), env);
      expect(r.status).toBe(202);
      const body = (await r.json()) as { accepted: boolean; envelope_id: string; sequence: number };
      expect(body.accepted).toBe(true);
      expect(body.sequence).toBe(i + 1);
      uploaded.push(e);
    }

    // Duplicate POST keeps exact same sequence idempotently
    const dupRes = await worker1.fetch(postReq(uploaded[3], "mailbox-secret"), env);
    expect(dupRes.status).toBe(202);
    expect(((await dupRes.json()) as { sequence: number }).sequence).toBe(4);

    // Paginate with limit=8 (matches native RelayClient::poll_mailbox)
    const page1Res = await worker1.fetch(
      getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 8 }, "mailbox-secret"),
      env,
    );
    expect(page1Res.status).toBe(200);
    const page1 = (await page1Res.json()) as MailboxEntry[];
    expect(page1.length).toBe(8);
    expect(page1.map((e) => e.sequence)).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);

    const page2Res = await worker1.fetch(
      getMailboxReq(TAG_HEX, { afterSeq: 8, limit: 8 }, "mailbox-secret"),
      env,
    );
    expect(page2Res.status).toBe(200);
    const page2 = (await page2Res.json()) as MailboxEntry[];
    expect(page2.length).toBe(4);
    expect(page2.map((e) => e.sequence)).toEqual([9, 10, 11, 12]);
    expect(page2.map((e) => e.envelope.envelope_id)).toEqual(
      uploaded.slice(8).map((e) => e.envelope_id),
    );

    // Polling at high-water returns []
    const emptyRes = await worker1.fetch(
      getMailboxReq(TAG_HEX, { afterSeq: 12, limit: 8 }, "mailbox-secret"),
      env,
    );
    expect((await emptyRes.json()) as MailboxEntry[]).toEqual([]);

    // Expire ALL envelopes (past both logical 30s TTL and KV 60s min TTL) -> queue completely empty
    now += 120_000;
    const afterExpiry = (await (
      await worker1.fetch(getMailboxReq(TAG_HEX, { afterSeq: 0, limit: 8 }, "mailbox-secret"), env)
    ).json()) as MailboxEntry[];
    expect(afterExpiry).toEqual([]);

    // Simulate cold Worker isolate restart against the SAME KV with an empty queue
    const worker2 = createHandler({ now: () => now });
    const postRestartEnv = makeEnvelope({ created_at_ms: now, ttl_secs: 600 });
    const postRestartRes = await worker2.fetch(postReq(postRestartEnv, "mailbox-secret"), env);
    expect(postRestartRes.status).toBe(202);
    const postRestartBody = (await postRestartRes.json()) as { sequence: number };
    expect(postRestartBody.sequence).toBeGreaterThan(12);

    // Client polling after its old checkpoint (after_seq=12) receives the post-restart item!
    const resumed = (await (
      await worker2.fetch(getMailboxReq(TAG_HEX, { afterSeq: 12, limit: 8 }, "mailbox-secret"), env)
    ).json()) as MailboxEntry[];
    expect(resumed.length).toBe(1);
    expect(resumed[0].sequence).toBe(postRestartBody.sequence);
    expect(resumed[0].envelope.envelope_id).toBe(postRestartEnv.envelope_id);
  });

  test("handles duplicate POSTs idempotently, uppercase GET tags, /health alias, and corrupt legacy items", async () => {
    const now = 1_750_000_000_000;
    const kv = new MockMailboxKV({ now: () => now });
    const worker = createHandler({ now: () => now });
    const env: Env = { MAILBOX: kv };

    // /health alias works alongside /healthz
    const health = await worker.fetch(new Request("https://relay.example.com/health"), env);
    expect(health.status).toBe(200);
    const healthBody = (await health.json()) as Record<string, unknown>;
    expect(healthBody.ok).toBe(true);
    expect(String(healthBody.service).startsWith("unisync-relay")).toBe(true);

    // Seed legacy key containing one valid envelope and one corrupt entry
    const legacyValid = makeEnvelope({ created_at_ms: now - 1000, ttl_secs: 600 });
    await kv.put(
      `tag:${TAG_HEX}`,
      JSON.stringify([legacyValid, { broken: true }, null]),
      { expirationTtl: 600 },
    );

    // Duplicate POST of the same envelope_id is idempotent
    const fresh = makeEnvelope({ created_at_ms: now, ttl_secs: 600 });
    expect((await worker.fetch(postReq(fresh), env)).status).toBe(202);
    expect((await worker.fetch(postReq(fresh), env)).status).toBe(202);

    // Uppercase routing tag hex and omitted since_ms work identically
    const res = await worker.fetch(getReq(TAG_HEX.toUpperCase()), env);
    expect(res.status).toBe(200);
    const items = (await res.json()) as RelayEnvelope[];
    expect(items.map((e) => e.envelope_id)).toEqual([legacyValid.envelope_id, fresh.envelope_id]);
  });
});
