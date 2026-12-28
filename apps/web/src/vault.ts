import { openDB, type DBSchema } from "idb";
import { clip, normalizeClipSpace, type Clip } from "./clips";
import { encode, decode } from "cborg";

interface Sealed {
  id: string;
  iv: Uint8Array<ArrayBuffer>;
  data: ArrayBuffer;
}
interface Vault extends DBSchema {
  config: { key: string; value: CryptoKey | boolean | Record<string, number> };
  clips: { key: string; value: Sealed };
}
let dbPromise: ReturnType<typeof openDB<Vault>> | undefined;
function getDb() {
  if (!dbPromise) {
    dbPromise = openDB<Vault>("unisync-workspace", 1, {
      upgrade(database) {
        database.createObjectStore("config");
        database.createObjectStore("clips", { keyPath: "id" });
      },
    }).catch((err) => {
      dbPromise = undefined;
      throw err;
    });
  }
  return dbPromise;
}

async function initialize() {
  const store = await getDb();
  const existing = await store.get("config", "key");
  if (existing instanceof CryptoKey) return existing;
  const key = await crypto.subtle.generateKey(
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
  const tx = store.transaction("config", "readwrite");
  const winner = await tx.store.get("key");
  if (winner instanceof CryptoKey) return winner;
  await tx.store.put(key, "key");
  await tx.done;
  return key;
}

/** Example clips, added only when someone asks to see them. */
const sampleContents = [
  "Example note\nPin, tag and search your clips. Delete the examples whenever you like.",
  "#2FE39A",
  "const total = prices.reduce((sum, p) => sum + p, 0)",
  "https://github.com/prabeshbhetwal/unisync",
] as const;

export function isExample(clip: Clip): boolean {
  return clip.source === "Sample" && !clip.syncedViaRelay;
}

export function sampleClips(): Clip[] {
  const samples = [
    { ...clip(sampleContents[0], "text", "Sample", false, "work"), tags: ["design"] },
    { ...clip(sampleContents[1], "color", "Sample", false, "work"), tags: ["palette"] },
    clip(sampleContents[2], "code", "Sample", false, "work"),
    clip(sampleContents[3], "url", "Sample", false, "personal"),
  ];
  return samples.map((s, i) => ({ ...s, created: s.created - i * 60000 }));
}

async function seal(item: Clip, key: CryptoKey): Promise<Sealed> {
  const { blob, ...meta } = item;
  const payload = blob
    ? {
        ...meta,
        bytes: new Uint8Array(await blob.arrayBuffer()),
        mime: blob.type,
      }
    : meta;
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const data = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv, additionalData: new TextEncoder().encode(item.id) },
    key,
    new Uint8Array(encode(payload, { ignoreUndefinedProperties: true })),
  );
  return { id: item.id, iv, data };
}

let initialized: Promise<CryptoKey> | undefined;
const key = () => {
  if (!initialized) {
    initialized = initialize().catch((err) => {
      // Never cache a rejected initialization promise.
      initialized = undefined;
      throw err;
    });
  }
  return initialized;
};

export interface LoadedVault {
  clips: Clip[];
  corrupted: number;
}

export async function loadClips(): Promise<LoadedVault> {
  const localKey = await key();
  const rows = await (await getDb()).getAll("clips");
  const settled = await Promise.allSettled(
    rows.map(async (row): Promise<Clip> => {
      const decrypted = await crypto.subtle.decrypt(
        {
          name: "AES-GCM",
          iv: row.iv,
          additionalData: new TextEncoder().encode(row.id),
        },
        localKey,
        row.data,
      );
      const { bytes, mime, ...meta } = decode(new Uint8Array(decrypted));
      const normalized = { ...meta, space: normalizeClipSpace(meta.space) };
      return bytes
        ? { ...normalized, blob: new Blob([bytes], { type: mime }) }
        : normalized;
    }),
  );
  const clips: Clip[] = [];
  let corrupted = 0;
  for (const result of settled) {
    if (result.status === "fulfilled") clips.push(result.value);
    else corrupted += 1;
  }
  return { clips, corrupted };
}

let askedToPersist = false;

export async function saveClips(items: Clip[]) {
  if (!items.length) return;
  if (!askedToPersist) {
    askedToPersist = true;
    // Ask the browser not to evict history. It may refuse; Settings says so.
    void globalThis.navigator?.storage?.persist?.().catch(() => false);
  }
  const localKey = await key();
  const rows = await Promise.all(items.map((item) => seal(item, localKey)));
  const tx = (await getDb()).transaction("clips", "readwrite");
  for (const row of rows) await tx.store.put(row);
  await tx.done;
}

// Relay envelopes live for at most 7 days, so a removed id is remembered a little longer.
const REMOVED_KEEP_MS = 8 * 24 * 60 * 60_000;

export async function removedIds(): Promise<Set<string>> {
  const stored = await (await getDb()).get("config", "removed");
  return new Set(
    stored && typeof stored === "object" && !(stored instanceof CryptoKey)
      ? Object.keys(stored)
      : [],
  );
}

/** Deletes clips and remembers their ids so a relay replay cannot bring them back. */
export async function purge(ids: string[]) {
  if (!ids.length) return;
  const tx = (await getDb()).transaction(["clips", "config"], "readwrite");
  const config = tx.objectStore("config");
  const stored = await config.get("removed");
  const now = Date.now();
  const removed: Record<string, number> = {};
  if (stored && typeof stored === "object" && !(stored instanceof CryptoKey)) {
    for (const [id, at] of Object.entries(stored)) {
      if (now - at < REMOVED_KEEP_MS) removed[id] = at;
    }
  }
  for (const id of ids) {
    removed[id] = now;
    await tx.objectStore("clips").delete(id);
  }
  await config.put(removed, "removed");
  await tx.done;
}

export async function resetVault(): Promise<LoadedVault> {
  const store = await getDb();
  const tx = store.transaction(["config", "clips"], "readwrite");
  await tx.objectStore("clips").clear();
  await tx.objectStore("config").clear();
  await tx.done;
  initialized = undefined;
  return loadClips();
}
