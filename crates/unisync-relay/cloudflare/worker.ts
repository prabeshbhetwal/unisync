/**
 * UniSync Tier 4 Zero-Knowledge Offline Mailbox Relay — $0 Cloudflare Worker.
 *
 * Uses a single Cloudflare KV namespace (`MAILBOX`) or Durable Object binding.
 * All payloads are client-encrypted XChaCha20-Poly1305 `RelayEnvelope` JSON objects;
 * Cloudflare sees only opaque ciphertext indexed by a blind 32-byte routing tag.
 */

export interface Env {
  MAILBOX: KVNamespace;
  RELAY_TOKEN?: string;
}

interface RelayEnvelope {
  envelope_id: string;
  circle_routing_tag: number[];
  epoch: number;
  nonce: number[];
  ciphertext: number[];
  created_at_ms: number;
  ttl_secs: number;
}

function expiresAtMs(e: RelayEnvelope): number {
  return e.created_at_ms + e.ttl_secs * 1000;
}

const MAX_BODY_BYTES = 2 * 1024 * 1024;
const MAX_TTL_SECS = 7 * 24 * 60 * 60;
const MAX_ENVELOPES_PER_TAG = 128;

function toHex(bytes: number[]): string {
  return bytes.map((b) => (b & 0xff).toString(16).padStart(2, "0")).join("");
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json; charset=utf-8" },
  });
}

function isAuthorized(req: Request, env: Env): boolean {
  if (!env.RELAY_TOKEN) return true;
  const auth = req.headers.get("authorization") ?? "";
  return auth === `Bearer ${env.RELAY_TOKEN}`;
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);

    if (request.method === "GET" && url.pathname === "/healthz") {
      return jsonResponse({ ok: true, service: "unisync-relay-cf", zero_knowledge: true });
    }

    if (!isAuthorized(request, env)) {
      return jsonResponse({ error: "unauthorized" }, 401);
    }

    if (request.method === "POST" && url.pathname === "/v1/envelopes") {
      const raw = await request.text();
      if (raw.length > MAX_BODY_BYTES) {
        return jsonResponse({ error: "payload too large" }, 413);
      }
      let envelope: RelayEnvelope;
      try {
        envelope = JSON.parse(raw);
      } catch {
        return jsonResponse({ error: "invalid JSON" }, 400);
      }
      if (!Array.isArray(envelope.circle_routing_tag) || envelope.circle_routing_tag.length !== 32) {
        return jsonResponse({ error: "invalid routing tag" }, 400);
      }
      const now = Date.now();
      const ttlSecs = Math.min(MAX_TTL_SECS, Math.max(60, Math.ceil(envelope.ttl_secs || 86400)));
      envelope.ttl_secs = ttlSecs;
      const tagHex = toHex(envelope.circle_routing_tag);
      const key = `tag:${tagHex}`;

      const existing = ((await env.MAILBOX.get(key, "json")) as RelayEnvelope[] | null) ?? [];
      const fresh = existing.filter((e) => expiresAtMs(e) > now && e.envelope_id !== envelope.envelope_id);
      fresh.push(envelope);
      while (fresh.length > MAX_ENVELOPES_PER_TAG) {
        fresh.shift();
      }
      await env.MAILBOX.put(key, JSON.stringify(fresh), { expirationTtl: ttlSecs });
      return jsonResponse({ accepted: true, envelope_id: envelope.envelope_id }, 202);
    }

    if (request.method === "GET" && url.pathname.startsWith("/v1/envelopes/")) {
      const tagHex = url.pathname.slice("/v1/envelopes/".length);
      if (!/^[0-9a-f]{64}$/i.test(tagHex)) {
        return jsonResponse({ error: "invalid routing tag hex" }, 400);
      }
      const sinceMs = Number(url.searchParams.get("since_ms") ?? "0") || 0;
      const now = Date.now();
      const existing = ((await env.MAILBOX.get(`tag:${tagHex.toLowerCase()}`, "json")) as RelayEnvelope[] | null) ?? [];
      const active = existing.filter((e) => expiresAtMs(e) > now && e.created_at_ms >= sinceMs);
      return jsonResponse(active, 200);
    }

    return jsonResponse({ error: "not found" }, 404);
  },
};
