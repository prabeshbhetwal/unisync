/**
 * UniSync Tier 4 Zero-Knowledge Offline Mailbox Relay — $0 Cloudflare Worker.
 *
 * Uses a single Cloudflare KV namespace (`MAILBOX`) with one immutable key per
 * envelope (`env:<tagHex>:<envelopeId>`) so concurrent uploads never race on a
 * shared read-modify-write array and each envelope keeps its own exact TTL.
 *
 * Exposes both:
 * - Sequenced mailbox polling: `GET /v1/mailboxes/<64-hex-tag>?after_seq=<u64>&limit=<n>`
 *   returning ascending `[{ sequence, envelope }]` backed by a durable per-tag
 *   high-water counter (`seq:<tagHex>`) that survives isolate restarts and empty
 *   expired queues.
 *   Note: Raw Cloudflare KV is eventually consistent across globally distributed
 *   PoPs; single-writer directional mailboxes (`sender -> recipient`) serialize
 *   cleanly on `$0` KV, whereas multi-PoP concurrent writers on the exact same
 *   route would require a Durable Object for linearizable cross-PoP sequencing.
 * - Legacy timestamp polling: `GET /v1/envelopes/<64-hex-tag>?since_ms=<ms>`
 *   merging both `env:<tagHex>:*` and pre-upgrade `tag:<tagHex>` arrays until
 *   legacy keys expire naturally.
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

export interface Env {
  MAILBOX: MailboxKV;
  RELAY_TOKEN?: string;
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

interface StoredEnvelopeV2 {
  v: 2;
  sequence?: number;
  expires_at_ms: number;
  envelope: RelayEnvelope;
}

interface EnvelopeKeyMetadata {
  sequence?: number;
  created_at_ms: number;
  expires_at_ms: number;
  envelope_id: string;
}

interface StoredSequenceState {
  v: 1;
  last_sequence: number;
}

export const MAX_BODY_BYTES = 2 * 1024 * 1024;
export const MAX_TTL_SECS = 7 * 24 * 60 * 60;
export const MIN_KV_TTL_SECS = 60;
export const MAX_ENVELOPES_PER_TAG = 128;
const FETCH_BATCH_SIZE = 32;
const ENVELOPE_ID_RE = /^[A-Za-z0-9_-]{1,128}$/;

const textEncoder = new TextEncoder();

function declaredExpiresAtMs(e: RelayEnvelope): number {
  return e.created_at_ms + e.ttl_secs * 1000;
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

function parseKeyMetadata(meta: unknown): EnvelopeKeyMetadata | null {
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
): { envelope: RelayEnvelope; expiresAtMs: number; sequence?: number } | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  if (obj.v === 2 && typeof obj.expires_at_ms === "number" && Number.isFinite(obj.expires_at_ms)) {
    const validated = validateEnvelope(obj.envelope);
    if (typeof validated === "string") return null;
    return {
      envelope: validated,
      expiresAtMs: obj.expires_at_ms,
      sequence: isValidSequence(obj.sequence) ? obj.sequence : undefined,
    };
  }
  const validated = validateEnvelope(raw);
  if (typeof validated === "string") return null;
  return { envelope: validated, expiresAtMs: declaredExpiresAtMs(validated) };
}

function parseNonNegativeIntParam(raw: string | null, defaultValue: number): number | null {
  if (raw === null) return defaultValue;
  if (!/^\d+$/.test(raw)) return null;
  const parsed = Number(raw);
  if (!Number.isSafeInteger(parsed) || parsed < 0) return null;
  return parsed;
}

async function readSequenceHighWater(
  kv: MailboxKV,
  tagHex: string,
  scanExistingKeys: boolean,
): Promise<number> {
  let highWater = 0;
  const stateRaw = await kv.get<unknown>(`seq:${tagHex}`, "json");
  if (stateRaw && typeof stateRaw === "object" && !Array.isArray(stateRaw)) {
    const last = (stateRaw as Record<string, unknown>).last_sequence;
    if (typeof last === "number" && Number.isSafeInteger(last) && last >= 0) {
      highWater = last;
    }
  }
  if (scanExistingKeys && highWater === 0) {
    const existingKeys = await listKeysByPrefix(kv, `env:${tagHex}:`);
    for (const key of existingKeys) {
      const meta = parseKeyMetadata(key.metadata);
      if (meta?.sequence !== undefined && meta.sequence > highWater) {
        highWater = meta.sequence;
      }
    }
  }
  return highWater;
}

function toHex(bytes: number[]): string {
  return bytes.map((b) => (b & 0xff).toString(16).padStart(2, "0")).join("");
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json; charset=utf-8" },
  });
}

async function isAuthorized(req: Request, env: Env): Promise<boolean> {
  if (!env.RELAY_TOKEN) return true;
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

async function listKeysByPrefix(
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

async function pruneTagKeys(
  kv: MailboxKV,
  tagPrefix: string,
  now: number,
  maxEnvelopesPerTag: number,
): Promise<Set<string>> {
  const keys = await listKeysByPrefix(kv, tagPrefix);
  const expiredNames: string[] = [];
  const liveEntries: Array<{
    name: string;
    sequence: number;
    created_at_ms: number;
    envelope_id: string;
  }> = [];

  for (const key of keys) {
    const meta = parseKeyMetadata(key.metadata);
    if (meta) {
      if (meta.expires_at_ms <= now) {
        expiredNames.push(key.name);
      } else {
        liveEntries.push({
          name: key.name,
          sequence: meta.sequence ?? 0,
          created_at_ms: meta.created_at_ms,
          envelope_id: meta.envelope_id,
        });
      }
    } else {
      const value = await kv.get(key.name, "json");
      const unwrapped = unwrapStoredValue(value);
      if (!unwrapped || unwrapped.expiresAtMs <= now) {
        expiredNames.push(key.name);
      } else {
        liveEntries.push({
          name: key.name,
          sequence: unwrapped.sequence ?? 0,
          created_at_ms: unwrapped.envelope.created_at_ms,
          envelope_id: unwrapped.envelope.envelope_id,
        });
      }
    }
  }

  const toDelete: string[] = [...expiredNames];
  if (liveEntries.length > maxEnvelopesPerTag) {
    // Evict lowest persisted sequence first (FIFO arrival order), falling back to
    // `(created_at_ms, envelope_id)` for pre-sequence entries.
    liveEntries.sort(
      (a, b) =>
        a.sequence - b.sequence ||
        a.created_at_ms - b.created_at_ms ||
        a.envelope_id.localeCompare(b.envelope_id),
    );
    const excess = liveEntries.length - maxEnvelopesPerTag;
    for (let i = 0; i < excess; i++) {
      toDelete.push(liveEntries[i].name);
    }
  }

  for (let i = 0; i < toDelete.length; i += FETCH_BATCH_SIZE) {
    const batch = toDelete.slice(i, i + FETCH_BATCH_SIZE);
    await Promise.all(batch.map((name) => kv.delete(name)));
  }

  return new Set(toDelete);
}

export interface WorkerOptions {
  now?: () => number;
  maxEnvelopesPerTag?: number;
  maxTtlSecs?: number;
}

export function createHandler(options: WorkerOptions = {}) {
  const nowFn = options.now ?? (() => Date.now());
  const maxEnvelopesPerTag = options.maxEnvelopesPerTag ?? MAX_ENVELOPES_PER_TAG;
  const maxTtlSecs = options.maxTtlSecs ?? MAX_TTL_SECS;
  const highWaterByTag = new Map<string, number>();

  return {
    async fetch(request: Request, env: Env): Promise<Response> {
      const url = new URL(request.url);

      if (request.method === "GET" && (url.pathname === "/healthz" || url.pathname === "/health")) {
        return jsonResponse({
          ok: true,
          service: "unisync-relay-cf",
          zero_knowledge: true,
          storage: "kv-per-envelope",
          sequenced_mailboxes: true,
        });
      }

      if (!(await isAuthorized(request, env))) {
        return jsonResponse({ error: "unauthorized" }, 401);
      }

      if (request.method === "POST" && url.pathname === "/v1/envelopes") {
        if (maxEnvelopesPerTag <= 0) {
          return jsonResponse({ error: "relay capacity reached" }, 429);
        }
        const raw = await request.text();
        if (textEncoder.encode(raw).byteLength > MAX_BODY_BYTES) {
          return jsonResponse({ error: "payload too large" }, 413);
        }
        let parsed: unknown;
        try {
          parsed = JSON.parse(raw);
        } catch {
          return jsonResponse({ error: "invalid JSON" }, 400);
        }
        const validated = validateEnvelope(parsed);
        if (typeof validated === "string") {
          return jsonResponse({ error: validated }, 400);
        }

        const now = nowFn();
        const clampedTtlSecs = Math.min(maxTtlSecs, Math.ceil(validated.ttl_secs));
        validated.ttl_secs = clampedTtlSecs;

        const effectiveExpiresAtMs = Math.min(
          declaredExpiresAtMs(validated),
          now + maxTtlSecs * 1000,
        );
        if (effectiveExpiresAtMs <= now) {
          return jsonResponse({ error: "envelope already expired" }, 400);
        }

        const tagHex = toHex(validated.circle_routing_tag);
        const tagPrefix = `env:${tagHex}:`;
        const envKey = `${tagPrefix}${validated.envelope_id}`;

        // Idempotent duplicate POST: preserve existing sequence and avoid duplicate delivery.
        const existingRaw = await env.MAILBOX.get<unknown>(envKey, "json");
        const existing = unwrapStoredValue(existingRaw);
        if (existing && existing.expiresAtMs > now && existing.sequence !== undefined) {
          return jsonResponse(
            {
              accepted: true,
              envelope_id: validated.envelope_id,
              sequence: existing.sequence,
            },
            202,
          );
        }

        const coldTag = !highWaterByTag.has(tagHex);
        const persistedSeq = await readSequenceHighWater(env.MAILBOX, tagHex, coldTag);
        // Synchronous monotonic allocation across concurrent requests inside this isolate.
        const prevSeq = Math.max(highWaterByTag.get(tagHex) ?? 0, persistedSeq);
        const nextSeq = prevSeq + 1;
        if (!Number.isSafeInteger(nextSeq) || nextSeq <= 0) {
          return jsonResponse({ error: "mailbox sequence exhausted" }, 500);
        }
        highWaterByTag.set(tagHex, nextSeq);

        // Persist durable sequence high-water WITHOUT expirationTtl so it survives
        // isolate restarts and full queue expiry.
        const seqState: StoredSequenceState = {
          v: 1,
          last_sequence: Math.max(highWaterByTag.get(tagHex) ?? nextSeq, nextSeq),
        };
        await env.MAILBOX.put(`seq:${tagHex}`, JSON.stringify(seqState));

        const remainingSecs = Math.ceil((effectiveExpiresAtMs - now) / 1000);
        // Cloudflare KV requires expirationTtl >= 60s; exact sub-minute expiry is enforced via expires_at_ms.
        const kvTtlSecs = Math.min(maxTtlSecs, Math.max(MIN_KV_TTL_SECS, remainingSecs));

        const stored: StoredEnvelopeV2 = {
          v: 2,
          sequence: nextSeq,
          expires_at_ms: effectiveExpiresAtMs,
          envelope: validated,
        };
        const metadata: EnvelopeKeyMetadata = {
          sequence: nextSeq,
          created_at_ms: validated.created_at_ms,
          expires_at_ms: effectiveExpiresAtMs,
          envelope_id: validated.envelope_id,
        };

        await env.MAILBOX.put(envKey, JSON.stringify(stored), {
          expirationTtl: kvTtlSecs,
          metadata,
        });

        const deleted = await pruneTagKeys(env.MAILBOX, tagPrefix, now, maxEnvelopesPerTag);
        if (deleted.has(envKey)) {
          return jsonResponse({ error: "mailbox full with newer envelopes" }, 429);
        }

        return jsonResponse(
          { accepted: true, envelope_id: validated.envelope_id, sequence: nextSeq },
          202,
        );
      }

      if (request.method === "GET" && url.pathname.startsWith("/v1/mailboxes/")) {
        const tagHexRaw = url.pathname.slice("/v1/mailboxes/".length);
        if (!/^[0-9a-f]{64}$/i.test(tagHexRaw)) {
          return jsonResponse({ error: "invalid routing tag hex" }, 400);
        }
        const afterSeq = parseNonNegativeIntParam(url.searchParams.get("after_seq"), 0);
        if (afterSeq === null) {
          return jsonResponse({ error: "invalid after_seq" }, 400);
        }
        const rawLimit = parseNonNegativeIntParam(
          url.searchParams.get("limit"),
          Math.max(1, maxEnvelopesPerTag),
        );
        if (rawLimit === null || rawLimit <= 0) {
          return jsonResponse({ error: "invalid limit" }, 400);
        }
        const limit = Math.min(rawLimit, Math.max(1, maxEnvelopesPerTag));

        const tagHex = tagHexRaw.toLowerCase();
        const now = nowFn();
        const perEnvelopeKeys = await listKeysByPrefix(env.MAILBOX, `env:${tagHex}:`);

        const candidateKeys = perEnvelopeKeys.filter((key) => {
          const meta = parseKeyMetadata(key.metadata);
          if (!meta) return true;
          if (meta.expires_at_ms <= now) return false;
          if (meta.sequence !== undefined) return meta.sequence > afterSeq;
          return false;
        });

        const entries: MailboxEntry[] = [];
        for (let i = 0; i < candidateKeys.length; i += FETCH_BATCH_SIZE) {
          const batch = candidateKeys.slice(i, i + FETCH_BATCH_SIZE);
          const values = await Promise.all(
            batch.map((key) => env.MAILBOX.get<unknown>(key.name, "json")),
          );
          for (const value of values) {
            const unwrapped = unwrapStoredValue(value);
            if (!unwrapped || unwrapped.sequence === undefined) continue;
            if (unwrapped.expiresAtMs > now && unwrapped.sequence > afterSeq) {
              entries.push({
                sequence: unwrapped.sequence,
                envelope: unwrapped.envelope,
              });
            }
          }
        }

        entries.sort(
          (a, b) =>
            a.sequence - b.sequence ||
            a.envelope.envelope_id.localeCompare(b.envelope.envelope_id),
        );

        // Enforce strictly ascending unique sequences and limit.
        const result: MailboxEntry[] = [];
        let lastSeq = afterSeq;
        for (const entry of entries) {
          if (entry.sequence <= lastSeq) continue;
          result.push(entry);
          lastSeq = entry.sequence;
          if (result.length >= limit) break;
        }
        return jsonResponse(result, 200);
      }

      if (request.method === "GET" && url.pathname.startsWith("/v1/envelopes/")) {
        const tagHexRaw = url.pathname.slice("/v1/envelopes/".length);
        if (!/^[0-9a-f]{64}$/i.test(tagHexRaw)) {
          return jsonResponse({ error: "invalid routing tag hex" }, 400);
        }
        const tagHex = tagHexRaw.toLowerCase();
        const sinceRaw = Number(url.searchParams.get("since_ms") ?? "0");
        const sinceMs = Number.isFinite(sinceRaw) && sinceRaw > 0 ? sinceRaw : 0;
        const now = nowFn();

        const [perEnvelopeKeys, legacyRaw] = await Promise.all([
          listKeysByPrefix(env.MAILBOX, `env:${tagHex}:`),
          env.MAILBOX.get<unknown>(`tag:${tagHex}`, "json"),
        ]);

        const candidateKeys = perEnvelopeKeys.filter((key) => {
          const meta = parseKeyMetadata(key.metadata);
          if (!meta) return true;
          return meta.expires_at_ms > now && meta.created_at_ms >= sinceMs;
        });

        const byId = new Map<string, RelayEnvelope>();

        for (let i = 0; i < candidateKeys.length; i += FETCH_BATCH_SIZE) {
          const batch = candidateKeys.slice(i, i + FETCH_BATCH_SIZE);
          const values = await Promise.all(
            batch.map((key) => env.MAILBOX.get<unknown>(key.name, "json")),
          );
          for (const value of values) {
            const unwrapped = unwrapStoredValue(value);
            if (!unwrapped) continue;
            if (
              unwrapped.expiresAtMs > now &&
              unwrapped.envelope.created_at_ms >= sinceMs
            ) {
              byId.set(unwrapped.envelope.envelope_id, unwrapped.envelope);
            }
          }
        }

        // Backward compatibility: merge non-expired entries from legacy `tag:<tagHex>` arrays.
        if (Array.isArray(legacyRaw)) {
          for (const item of legacyRaw) {
            const validated = validateEnvelope(item);
            if (typeof validated === "string") continue;
            if (
              declaredExpiresAtMs(validated) > now &&
              validated.created_at_ms >= sinceMs &&
              !byId.has(validated.envelope_id)
            ) {
              byId.set(validated.envelope_id, validated);
            }
          }
        }

        const active = Array.from(byId.values()).sort(
          (a, b) =>
            a.created_at_ms - b.created_at_ms ||
            a.envelope_id.localeCompare(b.envelope_id),
        );
        return jsonResponse(active, 200);
      }

      return jsonResponse({ error: "not found" }, 404);
    },
  };
}

export default createHandler();
