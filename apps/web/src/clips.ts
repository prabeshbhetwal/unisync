export const kinds = [
  "text",
  "url",
  "code",
  "color",
  "image",
  "file",
  "html",
] as const;
export type Kind = (typeof kinds)[number];
export interface FileManifestEntry {
  path: string;
  size: number;
  isDir: boolean;
}
export interface Clip {
  id: string;
  kind: Kind;
  text: string;
  name?: string;
  blob?: Blob;
  lazy?: boolean;
  sizeBytes?: number;
  imageWidth?: number;
  imageHeight?: number;
  fileManifest?: FileManifestEntry[];
  created: number;
  updated?: number;
  source: string;
  pinned: boolean;
  tags: string[];
  removedUntil?: number;
}
export const labels: Record<Kind, string> = {
  text: "Plain text",
  url: "Links",
  code: "Code",
  color: "Colors",
  image: "Images",
  file: "Files",
  html: "Rich HTML",
};
export function middleTruncate(text: string, maxLen = 64) {
  if (text.length <= maxLen) return text;
  const head = Math.ceil((maxLen - 1) / 2);
  const tail = Math.floor((maxLen - 1) / 2);
  return text.slice(0, head) + "…" + text.slice(-tail);
}
export function httpUrl(text: string) {
  try {
    const u = new URL(text);
    if (["http:", "https:"].includes(u.protocol)) return u;
  } catch {
    /* Plain text */
  }
}
export function language(s: string) {
  if (/^\s*(export |import |const |let |function |interface )/m.test(s))
    return "javascript";
  if (/^\s*(fn |pub fn |use |impl )/m.test(s)) return "rust";
  if (/^\s*(def |from \w+ import |class \w+\s*:)/m.test(s)) return "python";
  if (/^\s*(SELECT|INSERT INTO|CREATE TABLE)\s/i.test(s)) return "sql";
  if (/^\s*(#!\/|\$ |git |bun |npm )/m.test(s)) return "shell";
  if (/^\s*[{[]\s*["{]/.test(s)) return "json";
  return "code";
}
function hexColor(text: string): string | undefined {
  const value = text.trim();
  if (/^#(?:[\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})$/i.test(value)) {
    const hex = value.slice(1).toUpperCase();
    return hex.length <= 4
      ? Array.from(hex, (digit) => digit + digit).join("")
      : hex;
  }
  if (
    typeof CSS === "undefined" ||
    typeof document === "undefined" ||
    !/^(?:rgb|hsl)a?\([\d\s.,/+%deg-]+\)$/i.test(value) ||
    !CSS.supports("color", value)
  )
    return;
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 1;
  const context = canvas.getContext("2d");
  if (!context) return;
  context.fillStyle = value;
  context.fillRect(0, 0, 1, 1);
  const rgba = context.getImageData(0, 0, 1, 1).data;
  return Array.from(rgba.slice(0, rgba[3] === 255 ? 3 : 4), (byte) =>
    byte.toString(16).padStart(2, "0"),
  )
    .join("")
    .toUpperCase();
}
export function classify(text: string): Kind {
  if (hexColor(text)) return "color";
  if (httpUrl(text.trim()) && !/\s/.test(text.trim())) return "url";
  return language(text) !== "code" ? "code" : "text";
}
export function clip(
  text: string,
  kind = classify(text),
  source = "Browser",
): Clip {
  const now = Date.now();
  return {
    id: crypto.randomUUID(),
    kind,
    text,
    created: now,
    updated: now,
    pinned: false,
    tags: [],
    source,
  };
}
export function clipTimestamp(item: Pick<Clip, "created" | "updated">) {
  return item.updated ?? item.created;
}
export function promoteClipInList(
  clips: readonly Clip[],
  id: string,
  now = Date.now(),
): Clip[] {
  const maxTs = clips.reduce((max, item) => Math.max(max, clipTimestamp(item)), 0);
  const bumped = Math.max(now, maxTs + 1);
  let matched = false;
  const next = clips.map((item) => {
    if (item.id !== id) return item;
    matched = true;
    return { ...item, updated: bumped };
  });
  if (!matched) return [...clips];
  return next.sort(
    (a, b) =>
      Number(b.pinned) - Number(a.pinned) ||
      clipTimestamp(b) - clipTimestamp(a),
  );
}
export function fileClip(file: Blob, name: string) {
  const image = /^image\/(png|jpeg|webp|gif|avif|bmp)$/i.test(file.type);
  return {
    ...clip(name, image ? "image" : "file"),
    blob: file,
    sizeBytes: file.size,
    name,
  };
}
// A detached template keeps embedded resources inert, including remote image URLs.
export function plain(item: Clip) {
  if (item.kind !== "html") return item.text;
  if (typeof document === "undefined")
    return item.text.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();
  const template = document.createElement("template");
  template.innerHTML = item.text;
  template.content
    .querySelectorAll("style,script,iframe,object,template")
    .forEach((node) => node.remove());
  template.content
    .querySelectorAll("br,p,div,li,h1,h2,h3")
    .forEach((node) => node.append("\n"));
  return (template.content.textContent || "").trim();
}
export function formats(text: string) {
  const hex = hexColor(text) || "000000";

  const [r, g, b, a = 255] = (hex.match(/../g) || []).map((x) =>
    parseInt(x, 16),
  );
  const [R, G, B] = [r, g, b].map((x) => x / 255);
  const hi = Math.max(R, G, B),
    lo = Math.min(R, G, B),
    d = hi - lo,
    l = (hi + lo) / 2;
  let h = 0;
  if (d)
    h = hi === R ? (G - B) / d : hi === G ? (B - R) / d + 2 : (R - G) / d + 4;
  const alphaPct = Math.round((a / 255) * 100);
  const alpha = a < 255 ? " / " + alphaPct + "%" : "";
  return {
    HEX: "#" + hex,
    RGB: `rgb(${r} ${g} ${b}${alpha})`,
    HSL: `hsl(${Math.round((h * 60 + 360) % 360)} ${d ? Math.round((d / (1 - Math.abs(2 * l - 1))) * 100) : 0}% ${Math.round(l * 100)}%${alpha})`,
    Alpha: `${alphaPct}%`,
  };
}
export function colorContrast(text: string) {
  const hex = hexColor(text) || "000000";
  const [r, g, b, a = 255] = (hex.match(/../g) || []).map((x) =>
    parseInt(x, 16),
  );
  const alpha = a / 255;
  const lum = (cr: number, cg: number, cb: number) => {
    const [lr, lg, lb] = [cr, cg, cb].map((v) => {
      const x = v / 255;
      return x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * lr + 0.7152 * lg + 0.0722 * lb;
  };
  const blend = (bg: number) =>
    lum(
      Math.round(r * alpha + bg * (1 - alpha)),
      Math.round(g * alpha + bg * (1 - alpha)),
      Math.round(b * alpha + bg * (1 - alpha)),
    );
  const ratio = (l1: number, l2: number) =>
    Number(((Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05)).toFixed(2));
  const grade = (v: number) =>
    v >= 7 ? "AAA" : v >= 4.5 ? "AA" : v >= 3 ? "AA Large" : "Fail";
  const vsWhite = ratio(blend(255), 1);
  const vsDark = ratio(blend(11), lum(11, 13, 18));
  return {
    vsWhite,
    whiteGrade: grade(vsWhite),
    vsDark,
    darkGrade: grade(vsDark),
  };
}
export function bytes(n: number) {
  if (!Number.isFinite(n) || n <= 0) return "0 B";
  return n < 1024
    ? n + " B"
    : n < 1048576
      ? (n / 1024).toFixed(1) + " KB"
      : n < 1073741824
        ? (n / 1048576).toFixed(1) + " MB"
        : (n / 1073741824).toFixed(1) + " GB";
}
export function transferred(data: DataTransfer) {
  if (data.files.length)
    return Array.from(data.files, (f) => fileClip(f, f.name));
  const html = data.getData("text/html"),
    text = data.getData("text/plain") || data.getData("text/uri-list");
  return html ? [clip(html, "html")] : text ? [clip(text)] : [];
}
export async function readClipboard(): Promise<Clip[]> {
  if (!navigator.clipboard)
    throw Error("Paste into the workspace to capture your clipboard.");
  if (navigator.clipboard.read) {
    const result: Clip[] = [];
    for (const item of await navigator.clipboard.read()) {
      const type =
        item.types.find((t) => t.startsWith("image/")) ||
        (item.types.includes("text/html") ? "text/html" : item.types[0]);
      if (!type) continue;
      const blob = await item.getType(type);
      if (type.startsWith("text/"))
        result.push(
          clip(await blob.text(), type === "text/html" ? "html" : undefined),
        );
      else
        result.push(
          fileClip(blob, "Clipboard." + (type.split("/")[1] || "bin")),
        );
    }
    return result;
  }
  const text = await navigator.clipboard.readText();
  return text ? [clip(text)] : [];
}
export async function copyClip(item: Clip, textOnly = false) {
  if (!textOnly && item.blob) {
    if (item.kind === "image" && typeof ClipboardItem !== "undefined") {
      const png =
        item.blob.type === "image/png" ? item.blob : await toPng(item.blob);
      return navigator.clipboard.write([
        new ClipboardItem({ "image/png": png }),
      ]);
    }
    const type = item.blob.type;
    if (typeof ClipboardItem !== "undefined" && ClipboardItem.supports?.(type))
      return navigator.clipboard.write([
        new ClipboardItem({ [type]: item.blob }),
      ]);
    throw Error(
      "This file format needs Download. Copy plain copies the filename.",
    );
  }
  if (!textOnly && item.kind === "html" && typeof ClipboardItem !== "undefined")
    return navigator.clipboard.write([
      new ClipboardItem({
        "text/html": new Blob([item.text], { type: "text/html" }),
        "text/plain": new Blob([plain(item)], { type: "text/plain" }),
      }),
    ]);
  return navigator.clipboard.writeText(plain(item));
}
async function toPng(blob: Blob): Promise<Blob> {
  const bitmap = await createImageBitmap(blob);
  const canvas = document.createElement("canvas");
  canvas.width = bitmap.width;
  canvas.height = bitmap.height;
  const ctx = canvas.getContext("2d");
  if (!ctx) {
    bitmap.close();
    throw Error("2D canvas context is unavailable for image conversion.");
  }
  ctx.drawImage(bitmap, 0, 0);
  bitmap.close();
  return new Promise((resolve, reject) =>
    canvas.toBlob(
      (b) => (b ? resolve(b) : reject(Error("Image conversion failed"))),
      "image/png",
    ),
  );
}
export function download(item: Clip) {
  const blob =
    item.blob ||
    new Blob([item.text], {
      type: item.kind === "html" ? "text/html" : "text/plain",
    });
  const url = URL.createObjectURL(blob),
    link = document.createElement("a");
  link.href = url;
  link.download =
    item.name || "clip." + (item.kind === "html" ? "html" : "txt");
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 30000);
}
