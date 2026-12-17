import { openDB, type DBSchema } from "idb";
import { clip, normalizeClipSpace, type Clip } from "./clips";
import { encode, decode } from "cborg";

interface Sealed {
  id: string;
  iv: Uint8Array<ArrayBuffer>;
  data: ArrayBuffer;
}
interface Vault extends DBSchema {
  config: { key: string; value: CryptoKey | boolean };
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
  if (existing && typeof existing !== "boolean") return existing;
  const key = await crypto.subtle.generateKey(
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
  const samples = [
    {
      ...clip(
        "Design review notes\nKeep focus visible across Obsidian Chrome Dark and Liquid Pearl Light surfaces.",
        "text",
        "Sample",
        false,
        "work",
      ),
      tags: ["design"],
    },
    { ...clip("#2FE39A", "color", "Sample", false, "work"), tags: ["palette"] },
    clip(
      "const circle = await connectRelay(endpoint)\nawait circle.sync()",
      "code",
      "Sample",
      false,
      "work",
    ),
    clip(
      "https://github.com/prabeshbhetwal/unisync",
      "url",
      "Sample",
      false,
      "personal",
    ),
  ];
  const initial = await Promise.all(
    samples.map((s, i) => seal({ ...s, created: s.created - i * 60000 }, key)),
  );
  const tx = store.transaction(["config", "clips"], "readwrite");
  const config = tx.objectStore("config");
  const winner = await config.get("key");
  if (winner && typeof winner !== "boolean") return winner;
  await config.put(key, "key");
  for (const row of initial) await tx.objectStore("clips").put(row);
  await tx.done;
  return key;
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

export async function saveClips(items: Clip[]) {
  if (!items.length) return;
  const localKey = await key();
  const rows = await Promise.all(items.map((item) => seal(item, localKey)));
  const tx = (await getDb()).transaction("clips", "readwrite");
  for (const row of rows) await tx.store.put(row);
  await tx.done;
}

export async function purge(ids: string[]) {
  if (!ids.length) return;
  const tx = (await getDb()).transaction("clips", "readwrite");
  for (const id of ids) await tx.store.delete(id);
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
