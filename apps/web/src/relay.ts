import { xchacha20poly1305 } from "@noble/ciphers/chacha";
import { blake3 } from "@noble/hashes/blake3";
import { decode, encode } from "cborg";
import {
  classify,
  clip,
  clipRevision,
  fileClip,
  language,
  normalizeClipSpace,
  normalizeOtpInfo,
  plain,
  resolveClipSpace,
  type Clip,
  type FileManifestEntry,
  type OtpInfo,
} from "./clips";

const utf8 = new TextEncoder();
const hex = (bytes: Uint8Array) =>
  Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
function unhex(value: string, length: number) {
  if (!new RegExp("^[0-9a-f]{" + length * 2 + "}$", "i").test(value))
    throw Error("Expected " + length * 2 + " hexadecimal digits.");
  return Uint8Array.from(value.match(/../g)!, (s) => parseInt(s, 16));
}
function isLocalhost(hostname: string) {
  const lower = hostname.toLowerCase();
  return lower === "localhost" || lower === "127.0.0.1" || lower === "[::1]" || lower === "::1";
}
export function endpoint(value: string) {
  const url = new URL(value.trim());
  const allowedProtocol =
    url.protocol === "https:" ||
    (url.protocol === "http:" && isLocalhost(url.hostname));
  if (
    !allowedProtocol ||
    url.username ||
    url.password ||
    url.search ||
    url.hash
  )
    throw Error(
      "Enter an HTTPS relay URL (or http://localhost / 127.0.0.1) without credentials, a query, or a fragment.",
    );
  return url.href.replace(/\/+$/, "");
}
interface Access {
  base: string;
  token: string;
}
export interface Session extends Access {
  tag: string;
  epoch: number;
  key: CryptoKey;
  fingerprint: string;
  afterSeq: number;
}
async function request(
  access: Access,
  path: string,
  method = "GET",
  body?: string,
) {
  const headers = new Headers();
  if (access.token) headers.set("Authorization", "Bearer " + access.token);
  if (body) headers.set("Content-Type", "application/json");
  return fetch(access.base + path, {
    method,
    body,
    headers,
    credentials: "omit",
    redirect: "error",
    referrerPolicy: "no-referrer",
    cache: "no-store",
    signal: AbortSignal.timeout(10000),
  });
}
async function parseJsonSafe(response: Response, context: string) {
  try {
    return await response.json();
  } catch {
    throw Error(`${context} returned an invalid JSON response (HTTP ${response.status}).`);
  }
}
export async function health(value: string) {
  const access = { base: endpoint(value), token: "" };
  for (const path of ["/healthz", "/health"]) {
    const response = await request(access, path);
    if (response.status === 404) continue;
    if (!response.ok)
      throw Error("Health check returned HTTP " + response.status);
    const data = await parseJsonSafe(response, "Health check");
    if (data.ok !== true || !String(data.service).startsWith("unisync-relay"))
      throw Error("Endpoint did not identify a UniSync relay.");
    return String(data.service);
  }
  throw Error("Relay health route was unavailable.");
}
export async function connect(
  base: string,
  token: string,
  tag: string,
  secret: string,
  epoch: number,
): Promise<Session> {
  const routing = unhex(tag.trim(), 32),
    raw = unhex(secret.trim(), 32);
  if (!Number.isSafeInteger(epoch) || epoch < 0)
    throw Error("Enter the current non-negative circle epoch.");
  const key = await crypto.subtle.importKey("raw", raw, "HKDF", false, [
    "deriveBits",
  ]);
  const fingerprint = hex(
    new Uint8Array(await crypto.subtle.digest("SHA-256", raw)),
  )
    .slice(0, 24)
    .match(/.{4}/g)!
    .join(" ");
  raw.fill(0);
  const session: Session = {
    base: endpoint(base),
    token,
    tag: hex(routing),
    epoch,
    key,
    fingerprint,
    afterSeq: 0,
  };
  await health(base);
  // Probe sequenced mailbox first, falling back to legacy /v1/envelopes for older relays.
  let response = await request(
    session,
    "/v1/mailboxes/" + session.tag + "?after_seq=0&limit=1",
  );
  if (response.status === 404) {
    response = await request(
      session,
      "/v1/envelopes/" + session.tag + "?since_ms=" + Date.now(),
    );
  }
  if (!response.ok) {
    throw Error(
      response.status === 401
        ? "Relay rejected the bearer token (HTTP 401)."
        : response.status === 503
          ? "The relay is not set up: its owner must set an access token."
          : "Mailbox access failed (HTTP " + response.status + ").",
    );
  }
  const probe = await parseJsonSafe(response, "Mailbox probe");
  if (!Array.isArray(probe))
    throw Error("Mailbox probe returned an unexpected payload.");
  return session;
}
async function cipher(session: Session, id: string, nonce: Uint8Array) {
  const tag = unhex(session.tag, 32);
  const uuid = unhex(id.replaceAll("-", ""), 16);
  const epoch = new Uint8Array(8);
  new DataView(epoch.buffer).setBigUint64(0, BigInt(session.epoch));
  const suffix = [...uuid, ...epoch];
  const info = Uint8Array.from([
    ...utf8.encode("unisync-relay-item-key-v1"),
    ...suffix,
  ]);
  const key = new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: "HKDF", hash: "SHA-256", salt: tag, info },
      session.key,
      256,
    ),
  );
  return xchacha20poly1305(key, nonce, Uint8Array.from([...tag, ...suffix]));
}
let fallbackOriginId: string | null = null;
function origin() {
  let id: string | null = null;
  try {
    id = typeof localStorage !== "undefined" ? localStorage.getItem("unisync.origin") : null;
  } catch {
    id = null;
  }
  if (!id) {
    id = fallbackOriginId ?? crypto.randomUUID();
    fallbackOriginId = id;
    try {
      if (typeof localStorage !== "undefined") localStorage.setItem("unisync.origin", id);
    } catch {
      // Restricted storage environment; keep in-memory session origin ID.
    }
  }
  return Array.from(unhex(id.replaceAll("-", ""), 16));
}
export async function sealClip(session: Session, item: Clip) {
  if (item.lazy) {
    throw Error("On-demand attachments from native devices can’t be re-uploaded from the browser.");
  }
  if (item.textIsPreview) {
    throw Error("Open UniSync on the sending device to share the complete clip.");
  }
  const type = {
    text: "Text",
    code: "Text",
    html: "Html",
    color: "Color",
    url: "Url",
    image: "Image",
    file: "File",
  }[item.kind];
  const mime =
    item.blob?.type || (item.kind === "html" ? "text/html" : "text/plain");
  const data = item.blob
    ? new Uint8Array(await item.blob.arrayBuffer())
    : utf8.encode(item.text);
  // Check true UTF-8 / binary byte length before CBOR + JSON array expansion.
  if (data.length > 200_000)
    throw Error(
      "Relay transfer is limited to 200 KB of UTF-8 or attachment bytes. Larger clips stay in this workspace.",
    );
  const rep = (t: string, m: string, b: Uint8Array) => ({
    rep_type: t,
    mime_type: m,
    inline_data: Array.from(b),
    blob_ref: null,
    size_bytes: b.length,
  });
  const reps = [rep(type, mime, data)];
  if (item.kind === "html" || item.blob)
    reps.push(rep("Text", "text/plain", utf8.encode(plain(item))));
  const node = origin(),
    createdClock = { physical_ms: item.created, logical: 0, node_id: node },
    updatedClock = {
      physical_ms: Math.max(item.created, clipRevision(item)),
      logical: 0,
      node_id: node,
    };
  const otpWire =
    item.otpInfo && !item.otpDismissed
      ? {
          code: item.otpInfo.code,
          normalized_code: item.otpInfo.normalizedCode,
          ...(item.otpInfo.serviceName ? { service_name: item.otpInfo.serviceName } : {}),
          ...(item.otpInfo.domainHint ? { domain_hint: item.otpInfo.domainHint } : {}),
          channel: item.otpInfo.channel,
          ...(item.otpInfo.senderLabel ? { sender_label: item.otpInfo.senderLabel } : {}),
          confidence: item.otpInfo.confidence,
          ...(item.otpInfo.consumedAtMs ? { consumed_at_ms: item.otpInfo.consumedAtMs } : {}),
        }
      : undefined;
  const record: Record<string, unknown> = {
    id: unhex(item.id.replaceAll("-", ""), 16),
    origin_device_id: node,
    created_hlc: createdClock,
    updated_hlc: updatedClock,
    ...(item.copied !== undefined && item.copied > item.created &&
      item.copied <= updatedClock.physical_ms ? {
      copied_hlc: { ...updatedClock, physical_ms: item.copied },
    } : {}),
    primary_type: type,
    content_hash: Array.from(blake3(data)),
    representations: reps,
    source_app_id: null,
    source_app_name: "UniSync Web",
    is_code_snippet: item.kind === "code",
    code_language: item.kind === "code" ? language(item.text) : null,
    color_info: null,
    is_pinned: item.pinned,
    is_deleted: false,
    tags: item.tags,
    ocr_text: null,
    url_title: null,
    total_size_bytes: reps.reduce((sum, r) => sum + r.size_bytes, 0),
    expires_at_ms: item.expiresAtMs ?? null,
    relay_seen: [node],
    space_id: resolveClipSpace(item),
    ...(otpWire ? { otp_info: otpWire } : {}),
  };
  const id = crypto.randomUUID(),
    nonce = crypto.getRandomValues(new Uint8Array(24));
  const ciphertext = (await cipher(session, id, nonce)).encrypt(
    encode({ PushPaste: record }),
  );
  return {
    envelope_id: id,
    circle_routing_tag: Array.from(unhex(session.tag, 32)),
    epoch: session.epoch,
    nonce: Array.from(nonce),
    ciphertext: Array.from(ciphertext),
    created_at_ms: Date.now(),
    ttl_secs: 86400,
  };
}
/** Uploads one clip. `dropped` counts older items the relay removed to make room. */
export async function send(session: Session, item: Clip): Promise<{ dropped: number }> {
  const body = JSON.stringify(await sealClip(session, item));
  if (body.length > 2 * 1024 * 1024)
    throw Error("Encrypted clip exceeds the relay upload limit.");
  const response = await request(session, "/v1/envelopes", "POST", body);
  if (response.status === 507)
    throw Error("The relay mailbox is full. Nothing was removed; try again after older items expire.");
  if (!response.ok)
    throw Error("Relay rejected the clip (HTTP " + response.status + ").");
  const ack = await parseJsonSafe(response, "Relay upload");
  if (!ack?.accepted)
    throw Error("Relay did not accept the clip.");
  return { dropped: Number(ack.dropped) || 0 };
}
type Envelope = Awaited<ReturnType<typeof sealClip>>;
function toByteArray(value: unknown): Uint8Array<ArrayBuffer> | null {
  if (value instanceof Uint8Array) return Uint8Array.from(value);
  if (Array.isArray(value)) return Uint8Array.from(value as number[]);
  return null;
}
function detectImageMime(bytes: Uint8Array): string {
  if (
    bytes.length >= 12 &&
    bytes[0] === 0x52 &&
    bytes[1] === 0x49 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x46 &&
    bytes[8] === 0x57 &&
    bytes[9] === 0x45 &&
    bytes[10] === 0x42 &&
    bytes[11] === 0x50
  ) {
    return "image/webp";
  }
  if (bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
    return "image/jpeg";
  }
  if (
    bytes.length >= 6 &&
    bytes[0] === 0x47 &&
    bytes[1] === 0x49 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x38
  ) {
    return "image/gif";
  }
  return "image/png";
}

function formatUuid(rawHex: string) {
  return [
    rawHex.slice(0, 8),
    rawHex.slice(8, 12),
    rawHex.slice(12, 16),
    rawHex.slice(16, 20),
    rawHex.slice(20),
  ].join("-");
}

type TextBlob = { size: number; hash: string };
type ReceivedClip = Clip & { previewOf?: TextBlob };

// Re-copying a long native clip can send only its prefix, even if this browser has all the bytes.
export function matchesTextPreview(local: Clip, incoming: Clip, blob?: TextBlob) {
  if (!blob || !incoming.textIsPreview || local.textIsPreview ||
      (local.kind === "html") !== (incoming.kind === "html") ||
      !local.text.startsWith(incoming.text)) return false;
  const bytes = utf8.encode(local.text);
  return bytes.length === blob.size && hex(blake3(bytes)) === blob.hash;
}

export async function openClip(
  session: Session,
  envelope: Envelope,
  onDelete?: (id: string) => void,
): Promise<ReceivedClip | undefined> {
  if (
    envelope.epoch !== session.epoch ||
    hex(Uint8Array.from(envelope.circle_routing_tag)) !== session.tag
  )
    return;
  const box = await cipher(
    session,
    envelope.envelope_id,
    Uint8Array.from(envelope.nonce),
  );
  const decoded = decode(box.decrypt(Uint8Array.from(envelope.ciphertext)));
  const spaced = decoded?.SpacedPaste ?? decoded?.PushSpacedPaste;
  const r = spaced?.record ?? decoded?.PushPaste;
  if (!r || !(r.id instanceof Uint8Array) || r.id.length !== 16) return;
  if (r.is_deleted) {
    onDelete?.(formatUuid(hex(r.id)));
    return;
  }
  if (r.expires_at_ms && r.expires_at_ms <= Date.now()) return;
  const captured = Number(r.created_hlc?.physical_ms);
  if (!Number.isFinite(new Date(captured).getTime())) return;
  const updatedRaw = Number(r.updated_hlc?.physical_ms);
  const updated = Number.isFinite(new Date(updatedRaw).getTime())
    ? Math.max(captured, updatedRaw)
    : captured;
  const copiedRaw = Number(r.copied_hlc?.physical_ms);
  const copied = Number.isFinite(copiedRaw) && copiedRaw >= captured && copiedRaw <= updated
    ? copiedRaw : captured;
  const raw = hex(r.id);
  const reps = Array.isArray(r.representations) ? r.representations : [];
  const rep = reps.find(
    (v: { rep_type: string }) => v.rep_type === r.primary_type,
  );
  const textRep = reps.find(
    (v: { rep_type: string }) => v.rep_type === "Text",
  );
  const textRepBytes = toByteArray(textRep?.inline_data);
  const previewFields = (representation: typeof rep, bytes: Uint8Array) => {
    const size = Math.max(
      Number(representation?.blob_ref?.total_size_bytes) || 0,
      Number(representation?.size_bytes) || 0,
    );
    if (size <= bytes.length) return { textIsPreview: false };
    const hash = toByteArray(representation?.blob_ref?.blob_hash);
    return {
      textIsPreview: true,
      ...(hash?.length === 32 ? { previewOf: { size, hash: hex(hash) } } : {}),
    };
  };
  const textFallback = textRepBytes ? new TextDecoder().decode(textRepBytes) : "";
  const source = "Circle · " + String(r.source_app_name || "Device");
  const space = normalizeClipSpace(spaced?.space_id ?? r.space_id ?? r.space);
  const expiresAtMs =
    typeof r.expires_at_ms === "number" &&
    Number.isFinite(r.expires_at_ms) &&
    r.expires_at_ms > 0
      ? r.expires_at_ms
      : undefined;
  const otpInfo: OtpInfo | undefined = normalizeOtpInfo(r.otp_info);
  const common = {
    id: formatUuid(raw),
    created: captured,
    updated,
    copied,
    source,
    space,
    pinned: Boolean(r.is_pinned),
    tags: Array.isArray(r.tags)
      ? r.tags.filter((t: unknown) => typeof t === "string")
      : [],
    syncedViaRelay: true,
    ...(expiresAtMs ? { expiresAtMs } : {}),
    ...(otpInfo ? { otpInfo } : {}),
  };

  // Native Desktop/Mobile Image & File clips carry lazy blob_ref descriptors (inline_data is null).
  if (["Image", "File"].includes(r.primary_type)) {
    const inlineBytes = toByteArray(rep?.inline_data);
    if (inlineBytes) {
      const name = textFallback || (r.primary_type === "Image" ? "Circle image" : "Circle attachment");
      const item = fileClip(
        new Blob([inlineBytes], { type: rep?.mime_type || "application/octet-stream" }),
        name,
      );
      return { ...item, ...common };
    }
    const blobRef = rep?.blob_ref ?? reps.find((v: { blob_ref?: unknown }) => v.blob_ref)?.blob_ref;
    if (!blobRef) return;
    const totalSize = Number(blobRef.total_size_bytes ?? rep?.size_bytes ?? r.total_size_bytes ?? 0);
    if (r.primary_type === "Image") {
      const thumbBytes = toByteArray(blobRef.thumbnail_bytes);
      const name = String(blobRef.file_name || textFallback || "Circle image");
      const item: Clip = {
        ...clip(name, "image", source),
        name,
        lazy: true,
        sizeBytes: totalSize,
        imageWidth: Number.isFinite(blobRef.image_width) ? Number(blobRef.image_width) : undefined,
        imageHeight: Number.isFinite(blobRef.image_height) ? Number(blobRef.image_height) : undefined,
        blob: thumbBytes?.length ? new Blob([thumbBytes], { type: detectImageMime(thumbBytes) }) : undefined,
        ...common,
      };
      return item;
    }
    const manifest: FileManifestEntry[] = Array.isArray(blobRef.file_manifest)
      ? blobRef.file_manifest
          .filter((entry: unknown) => Boolean(entry && typeof entry === "object"))
          .map((entry: { relative_path?: unknown; size_bytes?: unknown; is_dir?: unknown }) => ({
            path: String(entry.relative_path ?? "file"),
            size: Number(entry.size_bytes ?? 0),
            isDir: Boolean(entry.is_dir),
          }))
      : [];
    const primaryName =
      (typeof blobRef.file_name === "string" && blobRef.file_name) ||
      manifest[0]?.path ||
      textFallback ||
      "Circle file";
    return {
      ...clip(primaryName, "file", source),
      name: primaryName,
      lazy: true,
      sizeBytes: totalSize,
      fileManifest: manifest.length ? manifest : undefined,
      ...common,
    };
  }

  // RTF records from native devices: prefer the plain Text representation instead of raw RTF control words.
  if (r.primary_type === "Rtf" && textRepBytes && textFallback) {
    return {
      ...clip(textFallback, classify(textFallback), source, false),
      ...previewFields(textRep, textRepBytes),
      ...common,
    };
  }

  const primaryInline = toByteArray(rep?.inline_data);
  const primaryBytes = primaryInline ?? textRepBytes;
  if (!primaryBytes) {
    if (otpInfo) {
      return {
        ...clip(otpInfo.code, "text", source, false),
        textIsPreview: true,
        ...common,
      };
    }
    return;
  }
  const text = new TextDecoder().decode(primaryBytes);
  const item = clip(
    text,
    otpInfo
      ? "text"
      : r.primary_type === "Html"
        ? "html"
        : r.is_code_snippet
          ? "code"
          : r.primary_type === "Color"
            ? "color"
            : r.primary_type === "Url"
              ? "url"
              : classify(text),
    source,
    false,
  );
  return {
    ...item,
    ...(r.primary_type === "Html" && !primaryInline
      ? { textIsPreview: true }
      : previewFields(primaryInline ? rep : textRep, primaryBytes)),
    ...common,
  };
}

export function sameRelaySession(
  a: Session | undefined,
  b: Session | undefined,
): boolean {
  if (!a || !b) return false;
  return (
    a.base === b.base &&
    a.tag === b.tag &&
    a.epoch === b.epoch &&
    a.fingerprint === b.fingerprint
  );
}

export interface ReceiveResult {
  clips: ReceivedClip[];
  skipped: number;
  nextSeq: number;
  hasMore: boolean;
  /** Ids of clips the sender deleted. */
  deleted?: string[];
}

export async function receive(session: Session): Promise<ReceiveResult> {
  const clips: ReceivedClip[] = [];
  let skipped = 0;
  let nextSeq = session.afterSeq ?? 0;
  let hasMore = false;
  const deleted: string[] = [];
  const open = async (envelope: Envelope) => {
    let removal = false;
    try {
      const item = await openClip(session, envelope, (id) => {
        removal = true;
        deleted.push(id);
      });
      if (item) clips.push(item);
      else if (!removal) skipped++;
    } catch {
      skipped++;
    }
  };

  // Prefer sequenced mailbox polling so refreshes only fetch newly arrived envelopes.
  const firstPath = `/v1/mailboxes/${session.tag}?after_seq=${nextSeq}&limit=100`;
  const firstResp = await request(session, firstPath);

  if (firstResp.status === 404) {
    const legacyResp = await request(session, "/v1/envelopes/" + session.tag);
    if (!legacyResp.ok) throw Error("Mailbox returned HTTP " + legacyResp.status);
    const envelopes = await parseJsonSafe(legacyResp, "Mailbox fetch");
    if (!Array.isArray(envelopes)) throw Error("Mailbox returned an unexpected payload.");
    for (const envelope of envelopes) await open(envelope);
    return { clips, skipped, nextSeq, hasMore: false, deleted };
  }

  if (!firstResp.ok) throw Error("Mailbox returned HTTP " + firstResp.status);
  let page = await parseJsonSafe(firstResp, "Mailbox fetch");
  for (let round = 0; round < 10; round++) {
    if (!Array.isArray(page) || page.length === 0) break;
    let progressed = false;
    for (const entry of page) {
      const seq = Number(entry?.sequence);
      if (Number.isSafeInteger(seq) && seq > nextSeq) {
        nextSeq = seq;
        progressed = true;
      }
      await open(entry?.envelope ?? entry);
    }
    if (page.length < 100 || !progressed) break;
    if (round === 9) {
      hasMore = true;
      break;
    }
    const more = await request(
      session,
      `/v1/mailboxes/${session.tag}?after_seq=${nextSeq}&limit=100`,
    );
    if (!more.ok) {
      throw Error("Mailbox returned HTTP " + more.status);
    }
    page = await parseJsonSafe(more, "Mailbox fetch");
  }
  return { clips, skipped, nextSeq, hasMore, deleted };
}

export interface RelayReceiveSweepMeta {
  sweepId: number;
  manual: boolean;
  round: number;
}

export interface RelayReceiveSweepSummary {
  sweepId: number;
  result: ReceiveResult | undefined;
  rounds: number;
  manual: boolean;
  error?: unknown;
}

export interface RelaySyncControllerOptions {
  session: Session;
  onReceive: (
    result: ReceiveResult,
    cursorBefore: number,
    meta?: RelayReceiveSweepMeta,
  ) => Promise<void> | void;
  onReceiveSweepComplete?: (
    summary: RelayReceiveSweepSummary,
  ) => Promise<void> | void;
  onError?: (error: unknown) => void;
  onSyncingChange?: (syncing: boolean) => void;
  visibleIntervalMs?: number;
  hiddenIntervalMs?: number;
  /** Longest wait between checks of a mailbox that stays empty. */
  idleIntervalMs?: number;
  receiveImpl?: (session: Session) => Promise<ReceiveResult>;
  isHidden?: () => boolean;
  now?: () => number;
}

/**
 * Background-surviving sequenced relay sync coordinator.
 * - Polls on both visible and hidden tabs (relaxed cadence while hidden).
 * - Coalesces concurrent background receive triggers while busy uploading/receiving, while
 *   letting explicit manual callers (`throwOnError: true`) await the actual follow-up sweep
 *   and receive its aggregated result or auth/server error.
 * - Serializes exclusive operations (uploads) reliably across repeated errors and yields
 *   fair catch-up polls whenever the active poll interval elapses during consecutive uploads.
 * - Keeps a strictly monotonic `afterSeq` cursor immune to stale UI closures.
 */
export function createRelaySyncController(options: RelaySyncControllerOptions) {
  const {
    session,
    onReceive,
    onReceiveSweepComplete,
    onError,
    onSyncingChange,
    visibleIntervalMs = 5_000,
    hiddenIntervalMs = 15_000,
    idleIntervalMs = 20_000,
    receiveImpl = receive,
    isHidden = () =>
      typeof document !== "undefined" && document.visibilityState === "hidden",
    now = () => Date.now(),
  } = options;

  interface ExclusiveTaskEntry {
    run: () => Promise<boolean>;
    finalize: () => void;
    cancel: () => void;
  }

  interface ReceiveWaiter {
    manual: boolean;
    throwOnError: boolean;
    resolve: (result: ReceiveResult | undefined) => void;
    reject: (error: unknown) => void;
  }

  let afterSeq = session.afterSeq ?? 0;
  let stopped = false;
  let inFlight = false;
  let catchUpPending = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let syncing = false;
  let sweepSeq = 0;
  let activePumpId = 0;
  let lastPollAtMs = now();
  let activeTaskFinalize: (() => void) | null = null;
  const exclusiveQueue: ExclusiveTaskEntry[] = [];
  const receiveWaiters: ReceiveWaiter[] = [];
  const activeWaiters = new Set<ReceiveWaiter>();

  const setSyncing = (next: boolean) => {
    if (syncing === next) return;
    syncing = next;
    onSyncingChange?.(next);
  };

  const clearTimer = () => {
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
  };

  // After six empty checks the wait doubles, then doubles again, to spare the
  // relay's request quota. Anything received restores the normal pace.
  let emptyChecks = 0;
  const activeIntervalMs = () => {
    const base = isHidden() ? hiddenIntervalMs : visibleIntervalMs;
    const backedOff = base * 2 ** Math.floor(emptyChecks / 6);
    return Math.max(base, Math.min(backedOff, idleIntervalMs));
  };

  const isPollOverdue = () => now() - lastPollAtMs >= activeIntervalMs();

  const needsReceivePass = () =>
    receiveWaiters.length > 0 || catchUpPending || isPollOverdue();

  const scheduleNext = (delayOverride?: number) => {
    clearTimer();
    if (stopped) return;
    const delay =
      delayOverride !== undefined
        ? delayOverride
        : Math.max(0, activeIntervalMs() - (now() - lastPollAtMs));
    timer = setTimeout(() => {
      void triggerReceive();
    }, delay);
  };

  const mergeReceiveResults = (
    acc: ReceiveResult | undefined,
    next: ReceiveResult,
  ): ReceiveResult => {
    if (!acc) return { ...next, clips: [...next.clips] };
    return {
      clips: [...acc.clips, ...next.clips],
      skipped: acc.skipped + next.skipped,
      nextSeq: Math.max(acc.nextSeq, next.nextSeq),
      hasMore: next.hasMore,
      deleted: [...(acc.deleted ?? []), ...(next.deleted ?? [])],
    };
  };

  const executeReceive = async (
    meta: RelayReceiveSweepMeta,
  ): Promise<ReceiveResult> => {
    const cursorBefore = afterSeq;
    try {
      const result = await receiveImpl({ ...session, afterSeq: cursorBefore });
      if (stopped) return result;
      // Persist/process first; only advance afterSeq after onReceive resolves cleanly.
      await onReceive(result, cursorBefore, meta);
      if (stopped) return result;
      if (result.nextSeq > afterSeq) {
        afterSeq = result.nextSeq;
      }
      if (result.hasMore) {
        catchUpPending = true;
      }
      emptyChecks = result.clips.length || result.deleted?.length ? 0 : emptyChecks + 1;
      return result;
    } finally {
      lastPollAtMs = now();
    }
  };

  const runReceiveSweep = async (
    waiters: ReceiveWaiter[],
    maxRounds = 10,
  ): Promise<{ hitRoundLimit: boolean; settle: () => void }> => {
    const resolveAllUndefined = () => {
      for (const w of waiters) w.resolve(undefined);
    };
    if (stopped) {
      return { hitRoundLimit: false, settle: resolveAllUndefined };
    }
    const manual = waiters.some((w) => w.manual);
    const sweepId = ++sweepSeq;
    let aggregate: ReceiveResult | undefined;
    let rounds = 0;
    let sweepError: unknown;
    let hasError = false;

    try {
      catchUpPending = false;
      while (!stopped && rounds < maxRounds && (rounds === 0 || catchUpPending)) {
        catchUpPending = false;
        rounds += 1;
        const roundResult = await executeReceive({
          sweepId,
          manual,
          round: rounds,
        });
        if (stopped) break;
        aggregate = mergeReceiveResults(aggregate, roundResult);
      }
    } catch (err) {
      hasError = true;
      sweepError = err;
    }

    const hitRoundLimit = !stopped && !hasError && rounds >= maxRounds && catchUpPending;

    if (stopped) {
      return { hitRoundLimit: false, settle: resolveAllUndefined };
    }

    if (onReceiveSweepComplete) {
      try {
        await onReceiveSweepComplete({
          sweepId,
          result: aggregate,
          rounds,
          manual,
          ...(hasError ? { error: sweepError } : {}),
        });
      } catch (err) {
        if (!hasError) {
          hasError = true;
          sweepError = err;
        }
      }
    }

    if (stopped) {
      return { hitRoundLimit: false, settle: resolveAllUndefined };
    }

    if (hasError) {
      try {
        onError?.(sweepError);
      } catch {
        // Never allow an error callback to wedge the queue pump.
      }
      return {
        hitRoundLimit,
        settle: () => {
          for (const w of waiters) {
            if (w.throwOnError) w.reject(sweepError);
            else w.resolve(undefined);
          }
        },
      };
    }

    return {
      hitRoundLimit,
      settle: () => {
        for (const w of waiters) {
          w.resolve(aggregate);
        }
      },
    };
  };

  const hasMorePumpWork = (hitRoundLimit: boolean, ranIdlePoll: boolean) =>
    !stopped &&
    (receiveWaiters.length > 0 ||
      exclusiveQueue.length > 0 ||
      (catchUpPending && !hitRoundLimit) ||
      (isPollOverdue() && !ranIdlePoll && !hitRoundLimit));

  const finishPumpIfIdle = (
    myPumpId: number,
    hitRoundLimit: boolean,
    ranIdlePoll: boolean,
  ) => {
    if (hasMorePumpWork(hitRoundLimit, ranIdlePoll)) return false;
    if (activePumpId !== myPumpId) return true;
    activeTaskFinalize = null;
    inFlight = false;
    if (!stopped) {
      setSyncing(false);
      if (!stopped && !inFlight && activePumpId === myPumpId) {
        scheduleNext();
      }
    }
    return true;
  };

  const runPump = async (myPumpId: number) => {
    let hitRoundLimit = false;
    let ranIdlePoll = false;
    try {
      while (!stopped) {
        if (receiveWaiters.length > 0) {
          const waiters = receiveWaiters.splice(0);
          const outcome = await runReceiveSweep(waiters, 10);
          hitRoundLimit = outcome.hitRoundLimit;
          if (finishPumpIfIdle(myPumpId, hitRoundLimit, ranIdlePoll)) {
            outcome.settle();
            return;
          }
          outcome.settle();
          continue;
        }

        if (exclusiveQueue.length > 0) {
          hitRoundLimit = false;
          ranIdlePoll = false;
          const nextTask = exclusiveQueue.shift()!;
          let succeeded = false;
          try {
            succeeded = await nextTask.run();
          } catch {
            // nextTask.run() routes task errors directly to its caller; never stall the queue.
          }

          // After each exclusive task (whether it succeeded OR failed), yield a fair
          // receive sweep if a manual receive is waiting, catch-up is pending, or the
          // active poll interval has elapsed during consecutive queued uploads.
          let settleReceive: (() => void) | null = null;
          if (!stopped && needsReceivePass()) {
            if (!succeeded) nextTask.finalize();
            activeTaskFinalize = succeeded ? nextTask.finalize : null;
            try {
              const waiters = receiveWaiters.splice(0);
              const outcome = await runReceiveSweep(waiters, 10);
              hitRoundLimit = outcome.hitRoundLimit;
              settleReceive = outcome.settle;
            } finally {
              activeTaskFinalize = null;
            }
          }

          if (finishPumpIfIdle(myPumpId, hitRoundLimit, ranIdlePoll)) {
            settleReceive?.();
            nextTask.finalize();
            return;
          }
          settleReceive?.();
          nextTask.finalize();
          continue;
        }

        if (catchUpPending && !hitRoundLimit) {
          const waiters = receiveWaiters.splice(0);
          const outcome = await runReceiveSweep(waiters, 10);
          hitRoundLimit = outcome.hitRoundLimit;
          if (finishPumpIfIdle(myPumpId, hitRoundLimit, ranIdlePoll)) {
            outcome.settle();
            return;
          }
          outcome.settle();
          continue;
        }

        if (isPollOverdue() && !ranIdlePoll && !hitRoundLimit) {
          ranIdlePoll = true;
          const waiters = receiveWaiters.splice(0);
          const outcome = await runReceiveSweep(waiters, 10);
          hitRoundLimit = outcome.hitRoundLimit;
          if (finishPumpIfIdle(myPumpId, hitRoundLimit, ranIdlePoll)) {
            outcome.settle();
            return;
          }
          outcome.settle();
          continue;
        }

        break;
      }
    } finally {
      if (activePumpId === myPumpId) {
        activeTaskFinalize = null;
        if (inFlight) {
          inFlight = false;
          if (!stopped) {
            setSyncing(false);
            if (!stopped && !inFlight && activePumpId === myPumpId) {
              scheduleNext();
            }
          }
        }
      }
    }
  };

  const startPump = () => {
    if (stopped || inFlight) return;
    clearTimer();
    inFlight = true;
    const myPumpId = ++activePumpId;
    setSyncing(true);
    void runPump(myPumpId);
  };

  function triggerReceive(opts?: {
    throwOnError?: boolean;
  }): Promise<ReceiveResult | undefined> {
    if (stopped) return Promise.resolve(undefined);
    const throwOnError = Boolean(opts?.throwOnError);

    if (inFlight && !throwOnError) {
      catchUpPending = true;
      return Promise.resolve(undefined);
    }

    return new Promise<ReceiveResult | undefined>((resolve, reject) => {
      let settled = false;
      const waiter: ReceiveWaiter = {
        manual: throwOnError,
        throwOnError,
        resolve: (value) => {
          if (settled) return;
          settled = true;
          activeWaiters.delete(waiter);
          resolve(value);
        },
        reject: (err) => {
          if (settled) return;
          settled = true;
          activeWaiters.delete(waiter);
          reject(err);
        },
      };
      activeWaiters.add(waiter);
      receiveWaiters.push(waiter);
      startPump();
    });
  }

  function runExclusive<T>(
    task: (current: Session) => Promise<T>,
  ): Promise<T | undefined> {
    if (stopped) return Promise.resolve(undefined);

    return new Promise<T | undefined>((resolve, reject) => {
      let settled = false;
      let resultValue: T | undefined;
      let hasTaskError = false;
      let taskError: unknown;
      const finishResolve = (value: T | undefined) => {
        if (settled) return;
        settled = true;
        resolve(value);
      };
      const finishReject = (err: unknown) => {
        if (settled) return;
        settled = true;
        reject(err);
      };

      exclusiveQueue.push({
        run: async () => {
          if (stopped) {
            finishResolve(undefined);
            return false;
          }
          try {
            resultValue = await task({ ...session, afterSeq });
            if (stopped) {
              finishResolve(undefined);
              return false;
            }
            return true;
          } catch (err) {
            hasTaskError = true;
            taskError = err;
            if (stopped) {
              finishResolve(undefined);
            }
            return false;
          }
        },
        finalize: () => {
          if (stopped) finishResolve(undefined);
          else if (hasTaskError) finishReject(taskError);
          else finishResolve(resultValue);
        },
        cancel: () => finishResolve(undefined),
      });

      startPump();
    });
  }

  const onVisibilityChange = () => {
    if (stopped) return;
    if (!isHidden()) {
      void triggerReceive();
    } else {
      scheduleNext(hiddenIntervalMs);
    }
  };

  const onWake = () => {
    if (!stopped) void triggerReceive();
  };

  const start = (runImmediately = true) => {
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onVisibilityChange);
    }
    if (typeof window !== "undefined") {
      window.addEventListener("online", onWake);
      window.addEventListener("focus", onWake);
    }
    if (runImmediately) {
      void triggerReceive();
    } else {
      lastPollAtMs = now();
      scheduleNext();
    }
  };

  const stop = () => {
    stopped = true;
    catchUpPending = false;
    clearTimer();
    if (typeof document !== "undefined") {
      document.removeEventListener("visibilitychange", onVisibilityChange);
    }
    if (typeof window !== "undefined") {
      window.removeEventListener("online", onWake);
      window.removeEventListener("focus", onWake);
    }
    // Resolve any queued uploads and pending receive callers silently so nothing hangs after disconnect/lock.
    while (exclusiveQueue.length > 0) {
      const pending = exclusiveQueue.shift()!;
      pending.cancel();
    }
    receiveWaiters.length = 0;
    for (const waiter of Array.from(activeWaiters)) {
      waiter.resolve(undefined);
    }
    activeTaskFinalize?.();
    activeTaskFinalize = null;
    setSyncing(false);
  };

  return {
    start,
    stop,
    triggerReceive,
    runExclusive,
    getAfterSeq: () => afterSeq,
    isSyncing: () => syncing,
    hasPendingCatchUp: () => catchUpPending || receiveWaiters.length > 0,
  };
}

export function inspectUri(value: string) {
  const match = /^unisync:\/\/pair\/v1\/([A-Za-z0-9_-]{1,16384})$/.exec(
    value.trim(),
  );
  if (!match) throw Error("Enter a UniSync v1 pairing URI.");
  const payload = decode(
    Uint8Array.from(
      atob(match[1].replaceAll("-", "+").replaceAll("_", "/")),
      (c) => c.charCodeAt(0),
    ),
  );
  if (
    payload.protocol_version !== 1 ||
    payload.device_id?.length !== 16 ||
    payload.pake_secret?.length !== 16 ||
    !Number.isFinite(payload.expires_at_ms)
  )
    throw Error("Invalid v1 pairing payload.");
  return {
    device: String(payload.device_name),
    fingerprint: hex(Uint8Array.from(payload.device_id)),
    circle:
      typeof payload.circle_fingerprint === "string"
        ? payload.circle_fingerprint
        : "Not included in invitation",
    hint:
      typeof payload.relay_hint === "string"
        ? payload.relay_hint
        : "Not included in invitation",
    expires: new Date(payload.expires_at_ms).toLocaleString(),
    expired: Date.now() > payload.expires_at_ms,
  };
}
