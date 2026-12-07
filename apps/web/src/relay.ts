import { xchacha20poly1305 } from "@noble/ciphers/chacha";
import { blake3 } from "@noble/hashes/blake3";
import { decode, encode } from "cborg";
import { classify, clip, fileClip, language, plain, type Clip } from "./clips";

const utf8 = new TextEncoder();
const hex = (bytes: Uint8Array) =>
  Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
function unhex(value: string, length: number) {
  if (!new RegExp("^[0-9a-f]{" + length * 2 + "}$", "i").test(value))
    throw Error("Expected " + length * 2 + " hexadecimal digits.");
  return Uint8Array.from(value.match(/../g)!, (s) => parseInt(s, 16));
}
export function endpoint(value: string) {
  const url = new URL(value);
  if (
    url.protocol !== "https:" ||
    url.username ||
    url.password ||
    url.search ||
    url.hash
  )
    throw Error(
      "Enter an HTTPS relay URL without credentials, a query, or a fragment.",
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
export async function health(value: string) {
  const access = { base: endpoint(value), token: "" };
  for (const path of ["/healthz", "/health"]) {
    const response = await request(access, path);
    if (response.status === 404) continue;
    if (!response.ok)
      throw Error("Health check returned HTTP " + response.status);
    const data = await response.json();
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
  const session = {
    base: endpoint(base),
    token,
    tag: hex(routing),
    epoch,
    key,
    fingerprint,
  };
  await health(base);
  const response = await request(
    session,
    "/v1/envelopes/" + session.tag + "?since_ms=" + Date.now(),
  );
  if (!response.ok || !Array.isArray(await response.json()))
    throw Error("Mailbox access failed (HTTP " + response.status + ").");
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
function origin() {
  let id = localStorage.getItem("unisync.origin");
  if (!id) {
    id = crypto.randomUUID();
    localStorage.setItem("unisync.origin", id);
  }
  return Array.from(unhex(id.replaceAll("-", ""), 16));
}
export async function sealClip(session: Session, item: Clip) {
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
  if ((item.blob?.size ?? item.text.length) > 200000)
    throw Error(
      "Relay transfer is limited to 200 KB. Larger clips stay in this workspace.",
    );
  const data = item.blob
    ? new Uint8Array(await item.blob.arrayBuffer())
    : utf8.encode(item.text);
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
    clock = { physical_ms: item.created, logical: 0, node_id: node };
  const record = {
    id: unhex(item.id.replaceAll("-", ""), 16),
    origin_device_id: node,
    created_hlc: clock,
    updated_hlc: clock,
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
    expires_at_ms: null,
    relay_seen: [node],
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
export async function send(session: Session, item: Clip) {
  const body = JSON.stringify(await sealClip(session, item));
  if (body.length > 2 * 1024 * 1024)
    throw Error("Encrypted clip exceeds the relay upload limit.");
  const response = await request(session, "/v1/envelopes", "POST", body);
  if (!response.ok || !(await response.json()).accepted)
    throw Error("Relay rejected the clip (HTTP " + response.status + ").");
}
type Envelope = Awaited<ReturnType<typeof sealClip>>;
export async function openClip(
  session: Session,
  envelope: Envelope,
): Promise<Clip | undefined> {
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
  const r = decode(box.decrypt(Uint8Array.from(envelope.ciphertext))).PushPaste;
  if (!r || r.is_deleted || (r.expires_at_ms && r.expires_at_ms <= Date.now()))
    return;
  const rep = r.representations.find(
    (v: { rep_type: string }) => v.rep_type === r.primary_type,
  );
  if (!rep?.inline_data || !(r.id instanceof Uint8Array) || r.id.length !== 16)
    return;
  const captured = Number(r.created_hlc?.physical_ms);
  if (!Number.isFinite(new Date(captured).getTime())) return;
  const data = Uint8Array.from(rep.inline_data),
    raw = hex(r.id);
  const nameRep = r.representations.find(
    (v: { rep_type: string }) => v.rep_type === "Text",
  );
  const name = nameRep?.inline_data
    ? new TextDecoder().decode(Uint8Array.from(nameRep.inline_data))
    : "Circle attachment";
  const text = new TextDecoder().decode(data);
  const item = ["Image", "File"].includes(r.primary_type)
    ? fileClip(new Blob([data], { type: rep.mime_type }), name)
    : clip(
        text,
        r.primary_type === "Html"
          ? "html"
          : r.is_code_snippet
            ? "code"
            : classify(text),
      );
  return {
    ...item,
    id: [
      raw.slice(0, 8),
      raw.slice(8, 12),
      raw.slice(12, 16),
      raw.slice(16, 20),
      raw.slice(20),
    ].join("-"),
    created: captured,
    source: "Circle · " + String(r.source_app_name || "Device"),
    pinned: Boolean(r.is_pinned),
    tags: Array.isArray(r.tags)
      ? r.tags.filter((t: unknown) => typeof t === "string")
      : [],
  };
}
export async function receive(session: Session) {
  const response = await request(session, "/v1/envelopes/" + session.tag);
  if (!response.ok) throw Error("Mailbox returned HTTP " + response.status);
  const clips: Clip[] = [];
  let skipped = 0;
  for (const envelope of await response.json()) {
    try {
      const item = await openClip(session, envelope);
      if (item) clips.push(item);
      else skipped++;
    } catch {
      skipped++;
    }
  }
  return { clips, skipped };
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
