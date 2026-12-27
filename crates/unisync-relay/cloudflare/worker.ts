/**
 * UniSync Tier 4 Zero-Knowledge Offline Mailbox Relay — $0 Cloudflare Worker.
 *
 * Uses a SQLite-backed Durable Object per routing tag (`MAILBOX_DO`, included on
 * the Workers Free plan via `new_sqlite_classes`) so every write and sequenced
 * read for a routing tag executes atomically inside a single strongly consistent
 * instance. This eliminates cross-PoP / cross-isolate KV races and out-of-order
 * visibility gaps where a reader advancing a numeric `after_seq` cursor could
 * permanently skip an earlier envelope.
 *
 * Exposes both:
 * - Sequenced mailbox polling: `GET /v1/mailboxes/<64-hex-tag>?after_seq=<u64>&limit=<n>`
 *   returning strictly ascending `[{ sequence, envelope }]` backed by atomic
 *   Durable Object transactional storage and a persistent high-water sequence
 *   that survives evictions, restarts, and empty expired queues.
 * - Legacy timestamp polling: `GET /v1/envelopes/<64-hex-tag>?since_ms=<ms>`
 *   preserving full backward compatibility, including read-only access to any
 *   pre-upgrade `MAILBOX` KV namespace (`tag:<hex>` arrays and legacy
 *   `env:<hex>:*` / `seq:<hex>` keys) until existing TTLs expire.
 */

export interface MailboxKVListKey {
  name: string;
  expiration?: number;
  metadata?: unknown;
}

export interface MailboxKVListResult {
  keys: MailboxKVListKey[];
  list_complete: boolean;
  cursor?: string;
}

export interface MailboxKV {
  get<T = unknown>(key: string, type: "json"): Promise<T | null>;
  put(
    key: string,
    value: string,
    options?: {
      expiration?: number;
      expirationTtl?: number;
      metadata?: unknown;
    },
  ): Promise<void>;
  list(options?: {
    prefix?: string;
    limit?: number;
    cursor?: string;
  }): Promise<MailboxKVListResult>;
  delete(key: string): Promise<void>;
}

export interface DurableObjectIdLike {
  toString(): string;
}

export interface DurableObjectStubLike {
  fetch(input: Request | string, init?: RequestInit): Promise<Response>;
}

export interface DurableObjectNamespaceLike {
  idFromName(name: string): DurableObjectIdLike;
  get(id: DurableObjectIdLike): DurableObjectStubLike;
}

export interface DurableObjectTransactionLike {
  get<T = unknown>(key: string): Promise<T | undefined>;
  put<T = unknown>(key: string, value: T): Promise<void>;
  delete(key: string | string[]): Promise<boolean | number>;
  list<T = unknown>(options?: {
    prefix?: string;
    start?: string;
    startAfter?: string;
    end?: string;
    limit?: number;
    reverse?: boolean;
  }): Promise<Map<string, T>>;
}

export interface DurableObjectStorageLike extends DurableObjectTransactionLike {
  transaction<T>(closure: (txn: DurableObjectTransactionLike) => Promise<T>): Promise<T>;
  setAlarm(scheduledTime: number | Date): Promise<void>;
  getAlarm?(): Promise<number | null>;
  deleteAlarm?(): Promise<void>;
}

export interface DurableObjectStateLike {
  id: DurableObjectIdLike;
  storage: DurableObjectStorageLike;
  blockConcurrencyWhile<T>(callback: () => Promise<T>): Promise<T>;
}

export interface Env {
  /** Strongly consistent per-routing-tag Durable Object namespace (SQLite-backed). */
  MAILBOX_DO?: DurableObjectNamespaceLike;
  /** Optional legacy KV namespace retained read-only for pre-upgrade data compatibility. */
  MAILBOX?: MailboxKV;
  RELAY_TOKEN?: string;
  /** `"true"` accepts requests with no token. Without either setting all are refused. */
  ALLOW_OPEN_RELAY?: string;
  /** Optional comma-separated allowed CORS origins (exact origins or `*`). */
  ALLOWED_ORIGINS?: string;
  /** Optional Workers rate limiting binding, keyed by client address. */
  RATE_LIMITER?: { limit(options: { key: string }): Promise<{ success: boolean }> };
}

export interface RelayEnvelope {
  envelope_id: string;
  circle_routing_tag: number[];
  epoch: number;
  nonce: number[];
  ciphertext: number[];
  created_at_ms: number;
  ttl_secs: number;
}

export interface MailboxEntry {
  sequence: number;
  envelope: RelayEnvelope;
}

interface StoredEnvelopeRecord {
  v: 2;
  sequence: number;
  expires_at_ms: number;
  envelope: RelayEnvelope;
}

interface StoredDoState {
  v: 1;
  last_sequence: number;
  kv_migrated: boolean;
  /** Every stored record has a metadata entry. Older Workers drop this on write. */
  indexed?: boolean;
}

/** Small per-record entry, so counting and expiry never load envelope bodies. */
interface RecordMeta {
  id: string;
  expires_at_ms: number;
  created_at_ms: number;
  bytes: number;
}

interface LegacyEnvelopeKeyMetadata {
  sequence?: number;
  created_at_ms: number;
  expires_at_ms: number;
  envelope_id: string;
}

export const MAX_BODY_BYTES = 2 * 1024 * 1024;
export const MAX_TTL_SECS = 7 * 24 * 60 * 60;
export const MIN_KV_TTL_SECS = 60;
export const MAX_ENVELOPES_PER_TAG = 128;
export const MAX_BYTES_PER_TAG = 32 * 1024 * 1024;
// Below the native client's 9 MiB response limit.
export const MAX_RESPONSE_BYTES = 8 * 1024 * 1024;

const DO_STATE_KEY = "meta:state";
const DO_SEQ_PREFIX = "seq:";
const DO_ID_PREFIX = "id:";
const DO_META_PREFIX = "m:";
const INDEX_BATCH_SIZE = 8;
const DO_DELETE_BATCH_SIZE = 64;
const FETCH_BATCH_SIZE = 32;
const ENVELOPE_ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const TAG_HEX_RE = /^[0-9a-f]{64}$/i;

const LOOPBACK_ORIGIN_RE = /^http:\/\/(localhost|127\.0\.0\.1|\[::1\])(:\d{1,5})?$/;

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

function declaredExpiresAtMs(e: RelayEnvelope, maxTtlSecs: number = MAX_TTL_SECS): number {
  const clampedTtl = Math.min(maxTtlSecs, Math.ceil(e.ttl_secs));
  return e.created_at_ms + clampedTtl * 1000;
}

function isByteArray(value: unknown, exactLength?: number): value is number[] {
  if (!Array.isArray(value)) return false;
  if (exactLength !== undefined && value.length !== exactLength) return false;
  for (let i = 0; i < value.length; i++) {
    const b = value[i];
    if (!Number.isInteger(b) || b < 0 || b > 255) return false;
  }
  return true;
}

function validateEnvelope(raw: unknown): RelayEnvelope | string {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return "envelope must be a JSON object";
  }
  const obj = raw as Record<string, unknown>;
  if (typeof obj.envelope_id !== "string" || !ENVELOPE_ID_RE.test(obj.envelope_id)) {
    return "invalid envelope_id";
  }
  if (!isByteArray(obj.circle_routing_tag, 32)) {
    return "invalid routing tag";
  }
  if (typeof obj.epoch !== "number" || !Number.isSafeInteger(obj.epoch) || obj.epoch < 0) {
    return "invalid epoch";
  }
  if (!isByteArray(obj.nonce, 24)) {
    return "invalid nonce";
  }
  if (!isByteArray(obj.ciphertext) || obj.ciphertext.length === 0) {
    return "invalid ciphertext";
  }
  if (
    typeof obj.created_at_ms !== "number" ||
    !Number.isSafeInteger(obj.created_at_ms) ||
    obj.created_at_ms < 0
  ) {
    return "invalid created_at_ms";
  }
  if (typeof obj.ttl_secs !== "number" || !Number.isFinite(obj.ttl_secs) || obj.ttl_secs <= 0) {
    return "ttl_secs must be > 0";
  }
  return {
    envelope_id: obj.envelope_id,
    circle_routing_tag: obj.circle_routing_tag,
    epoch: obj.epoch,
    nonce: obj.nonce,
    ciphertext: obj.ciphertext,
    created_at_ms: obj.created_at_ms,
    ttl_secs: obj.ttl_secs,
  };
}

function isValidSequence(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 1;
}

function seqStorageKey(sequence: number): string {
  return `${DO_SEQ_PREFIX}${String(sequence).padStart(16, "0")}`;
}

function idStorageKey(envelopeId: string): string {
  return `${DO_ID_PREFIX}${envelopeId}`;
}

function metaStorageKey(sequence: number): string {
  return `${DO_META_PREFIX}${String(sequence).padStart(16, "0")}`;
}

function recordMeta(rec: StoredEnvelopeRecord): RecordMeta {
  return {
    id: rec.envelope.envelope_id,
    expires_at_ms: rec.expires_at_ms,
    created_at_ms: rec.envelope.created_at_ms,
    bytes: JSON.stringify(rec.envelope).length,
  };
}

function recordKeys(sequence: number, envelopeId: string): string[] {
  return [seqStorageKey(sequence), idStorageKey(envelopeId), metaStorageKey(sequence)];
}

/**
 * Returns the metadata of every stored record in sequence order, first building
 * it (a few bodies at a time) for records written by an earlier Worker.
 */
async function loadIndex(
  txn: DurableObjectTransactionLike,
): Promise<Array<{ sequence: number; meta: RecordMeta }>> {
  const state = await txn.get<StoredDoState>(DO_STATE_KEY);
  if (!state) return [];
  const stored = await txn.list<RecordMeta>({ prefix: DO_META_PREFIX });
  let index = Array.from(stored, ([key, meta]) => ({
    sequence: Number(key.slice(DO_META_PREFIX.length)),
    meta,
  }));
  if (state.indexed) return index;

  const rebuilt: typeof index = [];
  let startAfter: string | undefined;
  while (true) {
    const page = await txn.list<StoredEnvelopeRecord>({
      prefix: DO_SEQ_PREFIX,
      startAfter,
      limit: INDEX_BATCH_SIZE,
    });
    for (const [key, rec] of page) {
      startAfter = key;
      const meta = recordMeta(rec);
      await txn.put(metaStorageKey(rec.sequence), meta);
      rebuilt.push({ sequence: rec.sequence, meta });
    }
    if (page.size < INDEX_BATCH_SIZE) break;
  }
  const live = new Set(rebuilt.map((entry) => entry.sequence));
  await deleteKeysBatched(
    txn,
    index.filter((entry) => !live.has(entry.sequence)).map((e) => metaStorageKey(e.sequence)),
  );
  index = rebuilt;
  await txn.put<StoredDoState>(DO_STATE_KEY, { ...state, indexed: true });
  return index;
}

/** Deletes expired records and returns the rest. */
async function sweepExpired(txn: DurableObjectTransactionLike, now: number) {
  const index = await loadIndex(txn);
  const expired: string[] = [];
  const live = index.filter(({ sequence, meta }) => {
    if (meta.expires_at_ms > now) return true;
    expired.push(...recordKeys(sequence, meta.id));
    return false;
  });
  await deleteKeysBatched(txn, expired);
  return {
    live,
    deleted: expired.length > 0,
    nextExpiry: live.length ? Math.min(...live.map((e) => e.meta.expires_at_ms)) : null,
  };
}

/** Cloudflare Durable Object `delete(string[])` accepts at most 128 keys per call. */
async function deleteKeysBatched(
  txn: DurableObjectTransactionLike,
  keys: string[],
): Promise<void> {
  for (let i = 0; i < keys.length; i += DO_DELETE_BATCH_SIZE) {
    await txn.delete(keys.slice(i, i + DO_DELETE_BATCH_SIZE));
  }
}

function parseLegacyKeyMetadata(meta: unknown): LegacyEnvelopeKeyMetadata | null {
  if (!meta || typeof meta !== "object" || Array.isArray(meta)) return null;
  const m = meta as Record<string, unknown>;
  if (
    typeof m.created_at_ms === "number" &&
    Number.isFinite(m.created_at_ms) &&
    typeof m.expires_at_ms === "number" &&
    Number.isFinite(m.expires_at_ms) &&
    typeof m.envelope_id === "string"
  ) {
    return {
      sequence: isValidSequence(m.sequence) ? m.sequence : undefined,
      created_at_ms: m.created_at_ms,
      expires_at_ms: m.expires_at_ms,
      envelope_id: m.envelope_id,
    };
  }
  return null;
}

function unwrapStoredValue(
  raw: unknown,
  maxTtlSecs: number = MAX_TTL_SECS,
): { envelope: RelayEnvelope; expiresAtMs: number; sequence?: number } | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  if (obj.v === 2 && typeof obj.expires_at_ms === "number" && Number.isFinite(obj.expires_at_ms)) {
    const validated = validateEnvelope(obj.envelope);
    if (typeof validated === "string") return null;
    validated.ttl_secs = Math.min(maxTtlSecs, Math.ceil(validated.ttl_secs));
    return {
      envelope: validated,
      expiresAtMs: obj.expires_at_ms,
      sequence: isValidSequence(obj.sequence) ? obj.sequence : undefined,
    };
  }
  const validated = validateEnvelope(raw);
  if (typeof validated === "string") return null;
  validated.ttl_secs = Math.min(maxTtlSecs, Math.ceil(validated.ttl_secs));
  return { envelope: validated, expiresAtMs: declaredExpiresAtMs(validated, maxTtlSecs) };
}

function parseNonNegativeIntParam(raw: string | null, defaultValue: number): number | null {
  if (raw === null) return defaultValue;
  if (!/^\d+$/.test(raw)) return null;
  const parsed = Number(raw);
  if (!Number.isSafeInteger(parsed) || parsed < 0) return null;
  return parsed;
}

function toHex(bytes: number[]): string {
  return bytes.map((b) => (b & 0xff).toString(16).padStart(2, "0")).join("");
}

function resolveCorsOrigin(req: Request, env: Env): string | null {
  const configured = env.ALLOWED_ORIGINS;
  if (!configured) {
    // Unconfigured: the Web Companion served from this computer works.
    const origin = req.headers.get("origin");
    return origin && LOOPBACK_ORIGIN_RE.test(origin) ? origin : null;
  }
  const allowed = configured
    .split(",")
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
  if (allowed.length === 0) return null;
  if (allowed.includes("*")) return "*";
  const reqOrigin = req.headers.get("origin");
  if (!reqOrigin) return null;
  return allowed.includes(reqOrigin) ? reqOrigin : null;
}

function jsonResponse(body: unknown, status = 200, corsOrigin: string | null = null): Response {
  const headers: Record<string, string> = {
    "content-type": "application/json; charset=utf-8",
  };
  if (corsOrigin) {
    headers["access-control-allow-origin"] = corsOrigin;
    headers["vary"] = "Origin";
  }
  return new Response(JSON.stringify(body), { status, headers });
}

function withCors(res: Response, corsOrigin: string | null): Response {
  if (!corsOrigin) return res;
  const headers = new Headers(res.headers);
  headers.set("access-control-allow-origin", corsOrigin);
  headers.set("vary", "Origin");
  return new Response(res.body, { status: res.status, statusText: res.statusText, headers });
}

async function readBoundedText(req: Request, maxBytes: number): Promise<string | null> {
  const clHeader = req.headers.get("content-length");
  if (clHeader !== null) {
    const declared = Number(clHeader.trim());
    if (Number.isFinite(declared) && declared > maxBytes) {
      return null;
    }
  }
  if (!req.body) {
    return "";
  }
  const reader = req.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (value) {
        total += value.byteLength;
        if (total > maxBytes) {
          await reader.cancel();
          return null;
        }
        chunks.push(value);
      }
    }
  } finally {
    reader.releaseLock();
  }
  const combined = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    combined.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return textDecoder.decode(combined);
}

async function isAuthorized(req: Request, env: Env): Promise<boolean> {
  if (!env.RELAY_TOKEN) return env.ALLOW_OPEN_RELAY === "true";
  const provided = req.headers.get("authorization") ?? "";
  const expected = `Bearer ${env.RELAY_TOKEN}`;
  const [aBuf, bBuf] = await Promise.all([
    crypto.subtle.digest("SHA-256", textEncoder.encode(provided)),
    crypto.subtle.digest("SHA-256", textEncoder.encode(expected)),
  ]);
  const a = new Uint8Array(aBuf);
  const b = new Uint8Array(bBuf);
  let diff = 0;
  for (let i = 0; i < a.length; i++) {
    diff |= a[i] ^ b[i];
  }
  return diff === 0;
}

async function listKvKeysByPrefix(
  kv: MailboxKV,
  prefix: string,
): Promise<MailboxKVListKey[]> {
  const keys: MailboxKVListKey[] = [];
  let cursor: string | undefined;
  while (true) {
    const page = await kv.list(cursor ? { prefix, cursor } : { prefix });
    keys.push(...page.keys);
    if (page.list_complete || !page.cursor) {
      break;
    }
    cursor = page.cursor;
  }
  return keys;
}

async function readLegacyKvTagData(
  kv: MailboxKV,
  tagHex: string,
  now: number,
): Promise<{
  highWaterSeq: number;
  envEntries: Array<{ envelope: RelayEnvelope; expiresAtMs: number; sequence?: number }>;
}> {
  let highWaterSeq = 0;
  const [seqRaw, keys] = await Promise.all([
    kv.get<unknown>(`seq:${tagHex}`, "json"),
    listKvKeysByPrefix(kv, `env:${tagHex}:`),
  ]);

  if (seqRaw && typeof seqRaw === "object" && !Array.isArray(seqRaw)) {
    const last = (seqRaw as Record<string, unknown>).last_sequence;
    if (typeof last === "number" && Number.isSafeInteger(last) && last >= 0) {
      highWaterSeq = last;
    }
  }

  const candidateKeys: MailboxKVListKey[] = [];
  for (const key of keys) {
    const meta = parseLegacyKeyMetadata(key.metadata);
    if (meta) {
      if (meta.sequence !== undefined && meta.sequence > highWaterSeq) {
        highWaterSeq = meta.sequence;
      }
      if (meta.expires_at_ms > now) {
        candidateKeys.push(key);
      }
    } else {
      candidateKeys.push(key);
    }
  }

  const envEntries: Array<{ envelope: RelayEnvelope; expiresAtMs: number; sequence?: number }> = [];
  for (let i = 0; i < candidateKeys.length; i += FETCH_BATCH_SIZE) {
    const batch = candidateKeys.slice(i, i + FETCH_BATCH_SIZE);
    const values = await Promise.all(batch.map((key) => kv.get<unknown>(key.name, "json")));
    for (const value of values) {
      const unwrapped = unwrapStoredValue(value);
      if (!unwrapped) continue;
      if (toHex(unwrapped.envelope.circle_routing_tag) !== tagHex) continue;
      if (unwrapped.sequence !== undefined && unwrapped.sequence > highWaterSeq) {
        highWaterSeq = unwrapped.sequence;
      }
      if (unwrapped.expiresAtMs > now) {
        envEntries.push(unwrapped);
      }
    }
  }

  return { highWaterSeq, envEntries };
}

async function readLegacyKvArrayEntries(
  kv: MailboxKV,
  tagHex: string,
  now: number,
  sinceMs: number,
  maxTtlSecs: number = MAX_TTL_SECS,
): Promise<RelayEnvelope[]> {
  const legacyRaw = await kv.get<unknown>(`tag:${tagHex}`, "json");
  if (!Array.isArray(legacyRaw)) return [];
  const results: RelayEnvelope[] = [];
  for (const item of legacyRaw) {
    const validated = validateEnvelope(item);
    if (typeof validated === "string") continue;
    if (toHex(validated.circle_routing_tag) !== tagHex) continue;
    validated.ttl_secs = Math.min(maxTtlSecs, Math.ceil(validated.ttl_secs));
    if (declaredExpiresAtMs(validated, maxTtlSecs) > now && validated.created_at_ms >= sinceMs) {
      results.push(validated);
    }
  }
  return results;
}

/**
 * The oldest items, in timestamp order, that fit the reply budget. Items sharing
 * a timestamp stay together, so a reader that moves `since_ms` past the last one
 * it saw receives everything else.
 */
function pageByTimestamp<T>(
  items: T[],
  createdAt: (item: T) => number,
  size: (item: T) => number,
  budget: number,
): T[] {
  let bytes = 0;
  let end = 0;
  while (end < items.length) {
    let next = end;
    let group = 0;
    while (next < items.length && createdAt(items[next]) === createdAt(items[end])) {
      group += size(items[next++]);
    }
    if (end > 0 && bytes + group > budget) break;
    bytes += group;
    end = next;
  }
  return items.slice(0, end);
}

export interface WorkerOptions {
  now?: () => number;
  maxEnvelopesPerTag?: number;
  maxTtlSecs?: number;
  maxBytesPerTag?: number;
  maxResponseBytes?: number;
}

/**
 * Strongly consistent, SQLite-backed Durable Object owning one routing tag's
 * sequenced mailbox. All sequence allocation, deduplication, persistence,
 * expiration GC, and ordered reads execute atomically inside this single object.
 */
export class MailboxDurableObject {
  private readonly state: DurableObjectStateLike;
  private readonly env: Env;
  private readonly nowFn: () => number;
  private readonly maxEnvelopesPerTag: number;
  private readonly maxTtlSecs: number;
  private readonly maxBytesPerTag: number;
  private readonly maxResponseBytes: number;
  private migrationChecked = false;
  private migrationPromise: Promise<void> | null = null;

  constructor(state: DurableObjectStateLike, env: Env, options: WorkerOptions = {}) {
    this.state = state;
    this.env = env;
    this.nowFn = options.now ?? (() => Date.now());
    this.maxEnvelopesPerTag = options.maxEnvelopesPerTag ?? MAX_ENVELOPES_PER_TAG;
    this.maxTtlSecs = options.maxTtlSecs ?? MAX_TTL_SECS;
    this.maxBytesPerTag = options.maxBytesPerTag ?? MAX_BYTES_PER_TAG;
    this.maxResponseBytes = options.maxResponseBytes ?? MAX_RESPONSE_BYTES;
  }

  private async ensureLegacyKvSeeded(tagHex: string, now: number): Promise<void> {
    if (this.migrationChecked) return;
    if (!this.env.MAILBOX) {
      // No legacy KV binding attached: never perform a storage write on read-only GETs;
      // handleInsert persists `meta:state` with `kv_migrated: true` on the first write.
      this.migrationChecked = true;
      return;
    }
    if (!this.migrationPromise) {
      this.migrationPromise = this.state.blockConcurrencyWhile(async () => {
        const current = await this.state.storage.get<StoredDoState>(DO_STATE_KEY);
        if (current?.kv_migrated) {
          this.migrationChecked = true;
          return;
        }
        if (!this.env.MAILBOX) {
          this.migrationChecked = true;
          return;
        }

        // Read pre-upgrade KV state (read-only; never mutates legacy KV) before entering transaction.
        const kvSnapshot = await readLegacyKvTagData(this.env.MAILBOX, tagHex, now);

        let earliestExpiry: number | null = null;
        await this.state.storage.transaction(async (txn) => {
          const existingState = (await txn.get<StoredDoState>(DO_STATE_KEY)) ?? {
            v: 1,
            last_sequence: 0,
            kv_migrated: false,
          };
          if (existingState.kv_migrated) return;

          const existingSeqEntries = await txn.list<StoredEnvelopeRecord>({
            prefix: DO_SEQ_PREFIX,
          });
          const usedSequences = new Set<number>();
          const seenIds = new Set<string>();
          let highWater = Math.max(existingState.last_sequence, kvSnapshot.highWaterSeq);

          for (const rec of existingSeqEntries.values()) {
            usedSequences.add(rec.sequence);
            seenIds.add(rec.envelope.envelope_id);
            if (rec.sequence > highWater) highWater = rec.sequence;
          }

          const sequencedKv = kvSnapshot.envEntries
            .filter((e) => e.sequence !== undefined)
            .sort((a, b) => (a.sequence ?? 0) - (b.sequence ?? 0));
          const unsequencedKv = kvSnapshot.envEntries
            .filter((e) => e.sequence === undefined)
            .sort(
              (a, b) =>
                a.envelope.created_at_ms - b.envelope.created_at_ms ||
                a.envelope.envelope_id.localeCompare(b.envelope.envelope_id),
            );

          for (const item of sequencedKv) {
            if (seenIds.has(item.envelope.envelope_id)) continue;
            const seq = item.sequence!;
            if (usedSequences.has(seq)) {
              unsequencedKv.push(item);
              continue;
            }
            usedSequences.add(seq);
            seenIds.add(item.envelope.envelope_id);
            if (seq > highWater) highWater = seq;
            const rec: StoredEnvelopeRecord = {
              v: 2,
              sequence: seq,
              expires_at_ms: item.expiresAtMs,
              envelope: item.envelope,
            };
            await txn.put(seqStorageKey(seq), rec);
            await txn.put(idStorageKey(item.envelope.envelope_id), seq);
            if (earliestExpiry === null || rec.expires_at_ms < earliestExpiry) {
              earliestExpiry = rec.expires_at_ms;
            }
          }

          for (const item of unsequencedKv) {
            if (seenIds.has(item.envelope.envelope_id)) continue;
            highWater += 1;
            if (!Number.isSafeInteger(highWater)) break;
            usedSequences.add(highWater);
            seenIds.add(item.envelope.envelope_id);
            const rec: StoredEnvelopeRecord = {
              v: 2,
              sequence: highWater,
              expires_at_ms: item.expiresAtMs,
              envelope: item.envelope,
            };
            await txn.put(seqStorageKey(highWater), rec);
            await txn.put(idStorageKey(item.envelope.envelope_id), highWater);
            if (earliestExpiry === null || rec.expires_at_ms < earliestExpiry) {
              earliestExpiry = rec.expires_at_ms;
            }
          }

          // Enforce maxEnvelopesPerTag across migrated + existing records (FIFO by sequence)
          const postEntries = await txn.list<StoredEnvelopeRecord>({ prefix: DO_SEQ_PREFIX });
          const allLive: Array<{ key: string; rec: StoredEnvelopeRecord }> = [];
          for (const [key, rec] of postEntries) {
            allLive.push({ key, rec });
          }
          if (allLive.length > this.maxEnvelopesPerTag) {
            const excess = allLive.length - this.maxEnvelopesPerTag;
            const dropKeys: string[] = [];
            for (let i = 0; i < excess; i++) {
              dropKeys.push(allLive[i].key, idStorageKey(allLive[i].rec.envelope.envelope_id));
            }
            await deleteKeysBatched(txn, dropKeys);
            allLive.splice(0, excess);
          }
          earliestExpiry = null;
          for (const item of allLive) {
            if (earliestExpiry === null || item.rec.expires_at_ms < earliestExpiry) {
              earliestExpiry = item.rec.expires_at_ms;
            }
          }

          await txn.put<StoredDoState>(DO_STATE_KEY, {
            v: 1,
            last_sequence: highWater,
            kv_migrated: true,
          });
        });

        await this.scheduleNextAlarm(earliestExpiry);
        this.migrationChecked = true;
      });
    }
    try {
      await this.migrationPromise;
    } finally {
      if (!this.migrationChecked) {
        this.migrationPromise = null;
      }
    }
  }

  private async scheduleNextAlarm(nextExpiryMs: number | null): Promise<void> {
    if (nextExpiryMs === null) {
      if (this.state.storage.deleteAlarm) {
        await this.state.storage.deleteAlarm();
      }
      return;
    }
    const existing = this.state.storage.getAlarm ? await this.state.storage.getAlarm() : null;
    if (existing === null || nextExpiryMs !== existing) {
      await this.state.storage.setAlarm(nextExpiryMs);
    }
  }

  async alarm(): Promise<void> {
    const now = this.nowFn();
    const { nextExpiry } = await this.state.storage.transaction((txn) => sweepExpired(txn, now));
    if (nextExpiry !== null) {
      await this.state.storage.setAlarm(nextExpiry);
    }
  }

  private async handleInsert(tagHex: string, envelope: RelayEnvelope): Promise<Response> {
    if (this.maxEnvelopesPerTag <= 0) {
      return jsonResponse({ error: "relay capacity reached" }, 429);
    }

    const now = this.nowFn();
    const clampedTtlSecs = Math.min(this.maxTtlSecs, Math.ceil(envelope.ttl_secs));
    const normalized: RelayEnvelope = {
      ...envelope,
      ttl_secs: clampedTtlSecs,
    };
    // Counted from receipt: a sender's clock may be wrong in either direction.
    const effectiveExpiresAtMs = now + clampedTtlSecs * 1000;

    await this.ensureLegacyKvSeeded(tagHex, now);

    type TxResult =
      | { ok: true; sequence: number; nextAlarmMs: number | null; dropped?: number }
      | { ok: false; status: number; error: string };

    const result = await this.state.storage.transaction<TxResult>(async (txn) => {
      // 1. Idempotent duplicate check (returns existing sequence if still live)
      const existingSeq = await txn.get<number>(idStorageKey(normalized.envelope_id));
      if (existingSeq !== undefined) {
        const existingRec = await txn.get<StoredEnvelopeRecord>(seqStorageKey(existingSeq));
        if (existingRec && existingRec.expires_at_ms > now) {
          return { ok: true, sequence: existingRec.sequence, nextAlarmMs: null };
        }
        // Stale expired pointer -> clean up before allocating fresh sequence
        await txn.delete(recordKeys(existingSeq, normalized.envelope_id));
      }

      // 2. Evict expired entries; the rest come back in ascending sequence
      const { live } = await sweepExpired(txn, now);

      // A full mailbox refuses the upload, so the sender keeps it and retries.
      // Nothing unexpired is removed to make room for bytes.
      const size = JSON.stringify(normalized).length;
      const kept = live.slice(Math.max(0, live.length + 1 - this.maxEnvelopesPerTag));
      const held = kept.reduce((sum, entry) => sum + entry.meta.bytes, 0);
      if (kept.length && held + size > this.maxBytesPerTag) {
        return {
          ok: false,
          status: 507,
          error: "mailbox full: try again after older items expire",
        };
      }

      // 3. Allocate strictly monotonic positive safe integer sequence atomically
      const state = (await txn.get<StoredDoState>(DO_STATE_KEY)) ?? {
        v: 1,
        last_sequence: 0,
        kv_migrated: true,
      };
      const nextSeq = state.last_sequence + 1;
      if (!Number.isSafeInteger(nextSeq) || nextSeq <= 0) {
        return { ok: false, status: 500, error: "mailbox sequence exhausted" };
      }

      const stored: StoredEnvelopeRecord = {
        v: 2,
        sequence: nextSeq,
        expires_at_ms: effectiveExpiresAtMs,
        envelope: normalized,
      };
      const meta = recordMeta(stored);
      await txn.put<StoredDoState>(DO_STATE_KEY, {
        v: 1,
        last_sequence: nextSeq,
        kv_migrated: state.kv_migrated,
        indexed: true,
      });
      await txn.put(seqStorageKey(nextSeq), stored);
      await txn.put(idStorageKey(normalized.envelope_id), nextSeq);
      await txn.put(metaStorageKey(nextSeq), meta);
      live.push({ sequence: nextSeq, meta });

      // 4. Enforce the per-tag item limit, oldest first
      const dropKeys: string[] = [];
      let dropped = 0;
      while (live.length > 1 && live.length > this.maxEnvelopesPerTag) {
        const oldest = live.shift()!;
        dropped += 1;
        dropKeys.push(...recordKeys(oldest.sequence, oldest.meta.id));
      }
      await deleteKeysBatched(txn, dropKeys);

      return {
        ok: true,
        sequence: nextSeq,
        nextAlarmMs: Math.min(...live.map((entry) => entry.meta.expires_at_ms)),
        ...(dropped ? { dropped } : {}),
      };
    });

    if (!result.ok) {
      return jsonResponse({ error: result.error }, result.status);
    }

    if (result.nextAlarmMs !== null) {
      await this.scheduleNextAlarm(result.nextAlarmMs);
    }

    return jsonResponse(
      {
        accepted: true,
        envelope_id: normalized.envelope_id,
        sequence: result.sequence,
        // Older items removed to make room, so the sender can say so.
        ...(result.dropped ? { dropped: result.dropped } : {}),
      },
      202,
    );
  }

  private async handleQueryMailbox(
    tagHex: string,
    afterSeq: number,
    limit: number,
  ): Promise<Response> {
    const now = this.nowFn();
    await this.ensureLegacyKvSeeded(tagHex, now);

    const { entries, nextExpiry, deleted } = await this.state.storage.transaction(
      async (txn) => {
        const swept = await sweepExpired(txn, now);
        const matched: MailboxEntry[] = [];
        let bytes = 0;
        for (const { sequence, meta } of swept.live) {
          if (sequence <= afterSeq) continue;
          if (matched.length >= limit) break;
          if (matched.length && bytes + meta.bytes > this.maxResponseBytes) break;
          const rec = await txn.get<StoredEnvelopeRecord>(seqStorageKey(sequence));
          if (!rec) continue;
          bytes += meta.bytes;
          matched.push({ sequence, envelope: rec.envelope });
        }
        return { entries: matched, nextExpiry: swept.nextExpiry, deleted: swept.deleted };
      },
    );

    if (deleted) await this.scheduleNextAlarm(nextExpiry);

    return jsonResponse(entries, 200);
  }

  private async handleQueryLegacy(tagHex: string, sinceMs: number): Promise<Response> {
    const now = this.nowFn();
    await this.ensureLegacyKvSeeded(tagHex, now);

    const { envelopes, truncated, nextExpiry, deleted } = await this.state.storage.transaction(
      async (txn) => {
        const swept = await sweepExpired(txn, now);
        const wanted = swept.live
          .filter(({ meta }) => meta.created_at_ms >= sinceMs)
          .sort(
            (a, b) =>
              a.meta.created_at_ms - b.meta.created_at_ms || a.meta.id.localeCompare(b.meta.id),
          );
        const page = pageByTimestamp(
          wanted,
          (entry) => entry.meta.created_at_ms,
          (entry) => entry.meta.bytes,
          this.maxResponseBytes,
        );
        const matched: RelayEnvelope[] = [];
        for (const { sequence } of page) {
          const rec = await txn.get<StoredEnvelopeRecord>(seqStorageKey(sequence));
          if (rec) matched.push(rec.envelope);
        }
        return {
          envelopes: matched,
          truncated: page.length < wanted.length,
          nextExpiry: swept.nextExpiry,
          deleted: swept.deleted,
        };
      },
    );

    if (deleted) await this.scheduleNextAlarm(nextExpiry);

    const response = jsonResponse(envelopes, 200);
    if (truncated) response.headers.set("x-truncated", "1");
    return response;
  }

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    const match = url.pathname.match(/^\/internal\/tags\/([0-9a-f]{64})\/(envelopes|mailbox)$/);
    if (!match) {
      return jsonResponse({ error: "not found" }, 404);
    }
    const tagHex = match[1];
    const resource = match[2];

    if (request.method === "POST" && resource === "envelopes") {
      let parsed: unknown;
      try {
        parsed = await request.json();
      } catch {
        return jsonResponse({ error: "invalid JSON" }, 400);
      }
      const validated = validateEnvelope(parsed);
      if (typeof validated === "string") {
        return jsonResponse({ error: validated }, 400);
      }
      if (toHex(validated.circle_routing_tag) !== tagHex) {
        return jsonResponse({ error: "routing tag mismatch" }, 400);
      }
      return this.handleInsert(tagHex, validated);
    }

    if (request.method === "GET" && resource === "mailbox") {
      const afterSeq = parseNonNegativeIntParam(url.searchParams.get("after_seq"), 0);
      if (afterSeq === null) {
        return jsonResponse({ error: "invalid after_seq" }, 400);
      }
      const defaultLimit = Math.max(1, this.maxEnvelopesPerTag);
      const rawLimit = parseNonNegativeIntParam(url.searchParams.get("limit"), defaultLimit);
      if (rawLimit === null || rawLimit <= 0) {
        return jsonResponse({ error: "invalid limit" }, 400);
      }
      const limit = Math.min(rawLimit, defaultLimit);
      return this.handleQueryMailbox(tagHex, afterSeq, limit);
    }

    if (request.method === "GET" && resource === "envelopes") {
      const sinceRaw = Number(url.searchParams.get("since_ms") ?? "0");
      const sinceMs = Number.isFinite(sinceRaw) && sinceRaw > 0 ? sinceRaw : 0;
      return this.handleQueryLegacy(tagHex, sinceMs);
    }

    return jsonResponse({ error: "not found" }, 404);
  }
}

export function createHandler(options: WorkerOptions = {}) {
  const nowFn = options.now ?? (() => Date.now());
  const maxEnvelopesPerTag = options.maxEnvelopesPerTag ?? MAX_ENVELOPES_PER_TAG;
  const maxTtlSecs = options.maxTtlSecs ?? MAX_TTL_SECS;

  function getMailboxStub(env: Env, tagHex: string): DurableObjectStubLike | null {
    if (!env.MAILBOX_DO) return null;
    const id = env.MAILBOX_DO.idFromName(tagHex);
    return env.MAILBOX_DO.get(id);
  }

  return {
    async fetch(request: Request, env: Env): Promise<Response> {
      const url = new URL(request.url);
      const corsOrigin = resolveCorsOrigin(request, env);

      if (request.method === "OPTIONS") {
        if (!corsOrigin) {
          return jsonResponse({ error: "origin not allowed" }, 403);
        }
        return new Response(null, {
          status: 204,
          headers: {
            "access-control-allow-origin": corsOrigin,
            "access-control-allow-methods": "GET, POST, OPTIONS",
            "access-control-allow-headers": "Authorization, Content-Type",
            "access-control-max-age": "600",
            vary: "Origin",
          },
        });
      }

      if (request.method === "GET" && (url.pathname === "/healthz" || url.pathname === "/health")) {
        return jsonResponse(
          {
            ok: true,
            service: "unisync-relay-cf",
            zero_knowledge: true,
            storage: "durable-object-sqlite",
            sequenced_mailboxes: true,
            configured: Boolean(env.RELAY_TOKEN) || env.ALLOW_OPEN_RELAY === "true",
            legacy_kv_attached: Boolean(env.MAILBOX),
          },
          200,
          corsOrigin,
        );
      }

      if (env.RATE_LIMITER) {
        const key = request.headers.get("cf-connecting-ip") ?? "unknown";
        if (!(await env.RATE_LIMITER.limit({ key })).success) {
          return jsonResponse({ error: "too many requests" }, 429, corsOrigin);
        }
      }

      if (!env.RELAY_TOKEN && env.ALLOW_OPEN_RELAY !== "true") {
        return jsonResponse(
          {
            error:
              'relay not configured: set the RELAY_TOKEN secret, or ALLOW_OPEN_RELAY="true" to run an open relay',
          },
          503,
          corsOrigin,
        );
      }

      if (!(await isAuthorized(request, env))) {
        return jsonResponse({ error: "unauthorized" }, 401, corsOrigin);
      }

      if (request.method === "POST" && url.pathname === "/v1/envelopes") {
        if (maxEnvelopesPerTag <= 0) {
          return jsonResponse({ error: "relay capacity reached" }, 429, corsOrigin);
        }
        const raw = await readBoundedText(request, MAX_BODY_BYTES);
        if (raw === null) {
          return jsonResponse({ error: "payload too large" }, 413, corsOrigin);
        }
        let parsed: unknown;
        try {
          parsed = JSON.parse(raw);
        } catch {
          return jsonResponse({ error: "invalid JSON" }, 400, corsOrigin);
        }
        const validated = validateEnvelope(parsed);
        if (typeof validated === "string") {
          return jsonResponse({ error: validated }, 400, corsOrigin);
        }

        validated.ttl_secs = Math.min(maxTtlSecs, Math.ceil(validated.ttl_secs));

        const tagHex = toHex(validated.circle_routing_tag);
        const stub = getMailboxStub(env, tagHex);
        if (!stub) {
          return jsonResponse(
            { error: "MAILBOX_DO durable object binding required" },
            503,
            corsOrigin,
          );
        }

        const res = await stub.fetch(
          `https://mailbox.internal/internal/tags/${tagHex}/envelopes`,
          {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: JSON.stringify(validated),
          },
        );
        return withCors(res, corsOrigin);
      }

      if (request.method === "GET" && url.pathname.startsWith("/v1/mailboxes/")) {
        const tagHexRaw = url.pathname.slice("/v1/mailboxes/".length);
        if (!TAG_HEX_RE.test(tagHexRaw)) {
          return jsonResponse({ error: "invalid routing tag hex" }, 400, corsOrigin);
        }
        const afterSeq = parseNonNegativeIntParam(url.searchParams.get("after_seq"), 0);
        if (afterSeq === null) {
          return jsonResponse({ error: "invalid after_seq" }, 400, corsOrigin);
        }
        const defaultLimit = Math.max(1, maxEnvelopesPerTag);
        const rawLimit = parseNonNegativeIntParam(url.searchParams.get("limit"), defaultLimit);
        if (rawLimit === null || rawLimit <= 0) {
          return jsonResponse({ error: "invalid limit" }, 400, corsOrigin);
        }
        const limit = Math.min(rawLimit, defaultLimit);
        const tagHex = tagHexRaw.toLowerCase();

        const stub = getMailboxStub(env, tagHex);
        if (!stub) {
          return jsonResponse(
            { error: "MAILBOX_DO durable object binding required" },
            503,
            corsOrigin,
          );
        }

        const res = await stub.fetch(
          `https://mailbox.internal/internal/tags/${tagHex}/mailbox?after_seq=${afterSeq}&limit=${limit}`,
          { method: "GET" },
        );
        return withCors(res, corsOrigin);
      }

      if (request.method === "GET" && url.pathname.startsWith("/v1/envelopes/")) {
        const tagHexRaw = url.pathname.slice("/v1/envelopes/".length);
        if (!TAG_HEX_RE.test(tagHexRaw)) {
          return jsonResponse({ error: "invalid routing tag hex" }, 400, corsOrigin);
        }
        const tagHex = tagHexRaw.toLowerCase();
        const sinceRaw = Number(url.searchParams.get("since_ms") ?? "0");
        const sinceMs = Number.isFinite(sinceRaw) && sinceRaw > 0 ? sinceRaw : 0;
        const now = nowFn();

        const stub = getMailboxStub(env, tagHex);
        if (!stub && !env.MAILBOX) {
          return jsonResponse(
            { error: "MAILBOX_DO durable object binding required" },
            503,
            corsOrigin,
          );
        }

        const [doRes, legacyArrayEnvelopes] = await Promise.all([
          stub
            ? stub.fetch(
                `https://mailbox.internal/internal/tags/${tagHex}/envelopes?since_ms=${sinceMs}`,
                { method: "GET" },
              )
            : Promise.resolve(null),
          env.MAILBOX
            ? readLegacyKvArrayEntries(env.MAILBOX, tagHex, now, sinceMs, maxTtlSecs)
            : Promise.resolve([] as RelayEnvelope[]),
        ]);

        if (doRes && !doRes.ok) {
          return withCors(doRes, corsOrigin);
        }
        const doEnvelopes = doRes ? ((await doRes.json()) as RelayEnvelope[]) : [];

        // If DO was unavailable but legacy KV is still attached, also read legacy `env:<tag>:*` keys.
        const fallbackKvEntries =
          !stub && env.MAILBOX
            ? (await readLegacyKvTagData(env.MAILBOX, tagHex, now)).envEntries
                .filter((e) => e.envelope.created_at_ms >= sinceMs)
                .map((e) => e.envelope)
            : [];

        const byId = new Map<string, RelayEnvelope>();
        for (const item of doEnvelopes) {
          byId.set(item.envelope_id, item);
        }
        for (const item of fallbackKvEntries) {
          if (!byId.has(item.envelope_id)) byId.set(item.envelope_id, item);
        }
        for (const item of legacyArrayEnvelopes) {
          if (!byId.has(item.envelope_id)) byId.set(item.envelope_id, item);
        }

        const active = Array.from(byId.values()).sort(
          (a, b) =>
            a.created_at_ms - b.created_at_ms ||
            a.envelope_id.localeCompare(b.envelope_id),
        );
        // When the mailbox held some back, nothing newer may be served yet:
        // the reader would move past what was held.
        const cutoff =
          doRes?.headers.get("x-truncated") === "1"
            ? (doEnvelopes[doEnvelopes.length - 1]?.created_at_ms ?? Infinity)
            : Infinity;
        const page = pageByTimestamp(
          active.filter((item) => item.created_at_ms <= cutoff),
          (item) => item.created_at_ms,
          (item) => JSON.stringify(item).length,
          options.maxResponseBytes ?? MAX_RESPONSE_BYTES,
        );
        return jsonResponse(page, 200, corsOrigin);
      }

      return jsonResponse({ error: "not found" }, 404, corsOrigin);
    },
  };
}

export default createHandler();
