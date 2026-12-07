import { openDB, type DBSchema } from "idb";
import { clip, type Clip } from "./clips";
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
const db = openDB<Vault>("unisync-workspace", 1, {
  upgrade(database) {
    database.createObjectStore("config");
    database.createObjectStore("clips", { keyPath: "id" });
  },
});
async function initialize() {
  const store = await db;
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
        "Design review notes\nKeep focus visible across light and dark surfaces.",
        "text",
        "Sample",
      ),
      tags: ["design"],
    },
    { ...clip("#14B8A6", "color", "Sample"), tags: ["palette"] },
    clip(
      "const circle = await connectRelay(endpoint)\nawait circle.sync()",
      "code",
      "Sample",
    ),
    clip("https://github.com/prabeshbhetwal/unisync", "url", "Sample"),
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
const key = () => (initialized ??= initialize());
export async function loadClips(): Promise<Clip[]> {
  const localKey = await key();
  const rows = await (await db).getAll("clips");
  return Promise.all(
    rows.map(async (row) => {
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
      return bytes
        ? { ...meta, blob: new Blob([bytes], { type: mime }) }
        : meta;
    }),
  );
}
export async function saveClips(items: Clip[]) {
  const localKey = await key();
  const rows = await Promise.all(items.map((item) => seal(item, localKey)));
  const tx = (await db).transaction("clips", "readwrite");
  for (const row of rows) await tx.store.put(row);
  await tx.done;
}
export async function purge(ids: string[]) {
  const tx = (await db).transaction("clips", "readwrite");
  for (const id of ids) await tx.store.delete(id);
  await tx.done;
}
