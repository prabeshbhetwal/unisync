// Generated from apps/web/src/clips.ts by sync-design.mjs.
export const kinds = [
    "text",
    "url",
    "code",
    "color",
    "image",
    "file",
    "html",
];
export const labels = {
    text: "Plain text",
    url: "Links",
    code: "Code",
    color: "Colors",
    image: "Images",
    file: "Files",
    html: "Rich HTML",
};
export function httpUrl(text) {
    try {
        const u = new URL(text);
        if (["http:", "https:"].includes(u.protocol))
            return u;
    }
    catch {
        /* Plain text */
    }
}
export function language(s) {
    if (/^\s*(export |import |const |let |function |interface )/m.test(s))
        return "javascript";
    if (/^\s*(fn |pub fn |use |impl )/m.test(s))
        return "rust";
    if (/^\s*(def |from \w+ import |class \w+\s*:)/m.test(s))
        return "python";
    if (/^\s*(SELECT|INSERT INTO|CREATE TABLE)\s/i.test(s))
        return "sql";
    if (/^\s*(#!\/|\$ |git |bun |npm )/m.test(s))
        return "shell";
    if (/^\s*[{[]\s*["{]/.test(s))
        return "json";
    return "code";
}
function hexColor(text) {
    const value = text.trim();
    if (/^#(?:[\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})$/i.test(value)) {
        const hex = value.slice(1).toUpperCase();
        return hex.length <= 4
            ? Array.from(hex, (digit) => digit + digit).join("")
            : hex;
    }
    if (!/^(?:rgb|hsl)a?\([\d\s.,/+%deg-]+\)$/i.test(value) ||
        !CSS.supports("color", value))
        return;
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 1;
    const context = canvas.getContext("2d");
    if (!context)
        return;
    context.fillStyle = value;
    context.fillRect(0, 0, 1, 1);
    const rgba = context.getImageData(0, 0, 1, 1).data;
    return Array.from(rgba.slice(0, rgba[3] === 255 ? 3 : 4), (byte) => byte.toString(16).padStart(2, "0"))
        .join("")
        .toUpperCase();
}
export function classify(text) {
    if (hexColor(text))
        return "color";
    if (httpUrl(text.trim()) && !/\s/.test(text.trim()))
        return "url";
    return language(text) !== "code" ? "code" : "text";
}
export function clip(text, kind = classify(text), source = "Browser") {
    return {
        id: crypto.randomUUID(),
        kind,
        text,
        created: Date.now(),
        pinned: false,
        tags: [],
        source,
    };
}
export function fileClip(file, name) {
    const image = /^image\/(png|jpeg|webp|gif|avif|bmp)$/i.test(file.type);
    return { ...clip(name, image ? "image" : "file"), blob: file, name };
}
// A detached template keeps embedded resources inert, including remote image URLs.
export function plain(item) {
    if (item.kind !== "html")
        return item.text;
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
export function formats(text) {
    const hex = hexColor(text) || "000000";
    const [r, g, b, a = 255] = (hex.match(/../g) || []).map((x) => parseInt(x, 16));
    const [R, G, B] = [r, g, b].map((x) => x / 255);
    const hi = Math.max(R, G, B), lo = Math.min(R, G, B), d = hi - lo, l = (hi + lo) / 2;
    let h = 0;
    if (d)
        h = hi === R ? (G - B) / d : hi === G ? (B - R) / d + 2 : (R - G) / d + 4;
    const alpha = a < 255 ? " / " + Math.round((a / 255) * 100) + "%" : "";
    return {
        HEX: "#" + hex,
        RGB: `rgb(${r} ${g} ${b}${alpha})`,
        HSL: `hsl(${Math.round((h * 60 + 360) % 360)} ${d ? Math.round((d / (1 - Math.abs(2 * l - 1))) * 100) : 0}% ${Math.round(l * 100)}%${alpha})`,
    };
}
export function bytes(n) {
    return n < 1024
        ? n + " B"
        : n < 1048576
            ? (n / 1024).toFixed(1) + " KB"
            : (n / 1048576).toFixed(1) + " MB";
}
export function transferred(data) {
    if (data.files.length)
        return Array.from(data.files, (f) => fileClip(f, f.name));
    const html = data.getData("text/html"), text = data.getData("text/plain") || data.getData("text/uri-list");
    return html ? [clip(html, "html")] : text ? [clip(text)] : [];
}
export async function readClipboard() {
    if (!navigator.clipboard)
        throw Error("Paste into the workspace to capture your clipboard.");
    if (navigator.clipboard.read) {
        const result = [];
        for (const item of await navigator.clipboard.read()) {
            const type = item.types.find((t) => t.startsWith("image/")) ||
                (item.types.includes("text/html") ? "text/html" : item.types[0]);
            const blob = await item.getType(type);
            if (type.startsWith("text/"))
                result.push(clip(await blob.text(), type === "text/html" ? "html" : undefined));
            else
                result.push(fileClip(blob, "Clipboard." + (type.split("/")[1] || "bin")));
        }
        return result;
    }
    const text = await navigator.clipboard.readText();
    return text ? [clip(text)] : [];
}
export async function copyClip(item, textOnly = false) {
    if (!textOnly && item.blob) {
        if (item.kind === "image" && typeof ClipboardItem !== "undefined") {
            const png = item.blob.type === "image/png" ? item.blob : await toPng(item.blob);
            return navigator.clipboard.write([
                new ClipboardItem({ "image/png": png }),
            ]);
        }
        const type = item.blob.type;
        if (typeof ClipboardItem !== "undefined" && ClipboardItem.supports?.(type))
            return navigator.clipboard.write([
                new ClipboardItem({ [type]: item.blob }),
            ]);
        throw Error("This file format needs Download. Copy plain copies the filename.");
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
async function toPng(blob) {
    const bitmap = await createImageBitmap(blob);
    const canvas = document.createElement("canvas");
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    canvas.getContext("2d").drawImage(bitmap, 0, 0);
    bitmap.close();
    return new Promise((resolve, reject) => canvas.toBlob((b) => (b ? resolve(b) : reject(Error("Image conversion failed"))), "image/png"));
}
export function download(item) {
    const blob = item.blob ||
        new Blob([item.text], {
            type: item.kind === "html" ? "text/html" : "text/plain",
        });
    const url = URL.createObjectURL(blob), link = document.createElement("a");
    link.href = url;
    link.download =
        item.name || "clip." + (item.kind === "html" ? "html" : "txt");
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 30000);
}
