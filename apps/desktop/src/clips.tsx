import { Fragment, memo, useEffect, useMemo, useState, type ReactNode } from "react";
import { api } from "./api";
import {
  CodeIcon,
  DocumentTextIcon,
  FileIcon,
  GlobeIcon,
  ImageIcon,
  PaletteIcon,
  SparklesIcon,
  type SolarIconComponent,
} from "./icons";
import { ImageViewer, type ImageViewerProps } from "./ImageViewer";
import { computeOtpCountdown } from "./smart";
import type { ClipKind, ColorInfoDto, PasteItemDto, PeerDto } from "./types";

export const kinds: Record<ClipKind, { name: string; Icon: SolarIconComponent; tint: string }> = {
  Text: { name: "Text", Icon: DocumentTextIcon, tint: "text" },
  Url: { name: "Links", Icon: GlobeIcon, tint: "url" },
  Code: { name: "Code", Icon: CodeIcon, tint: "code" },
  Image: { name: "Images", Icon: ImageIcon, tint: "image" },
  File: { name: "Files", Icon: FileIcon, tint: "file" },
  Color: { name: "Colors", Icon: PaletteIcon, tint: "color" },
  Rich: { name: "Rich", Icon: SparklesIcon, tint: "html" },
};

export function kindOf(item: PasteItemDto): ClipKind {
  if (item.primary_type === "Html" || item.primary_type === "Rtf") return "Rich";
  if (item.primary_type === "Text" && item.is_code_snippet) return "Code";
  return item.primary_type;
}

const PLATFORMS: Record<string, string> = {
  windows: "Windows", macos: "macOS", mac: "macOS", darwin: "macOS", linux: "Linux",
  android: "Android", ios: "iOS", ipados: "iPadOS", web: "Web", browser: "Browser",
};

/** A platform as its maker writes it. Devices report theirs in lower case. */
export const platformName = (platform: string) => PLATFORMS[platform.trim().toLowerCase()] ?? platform;

export function timeAgo(ms: number, now = Date.now()) {
  const seconds = Math.max(0, (now - ms) / 1000);
  if (seconds < 60) return "Just now";
  if (seconds < 3600) return Math.floor(seconds / 60) + "m";
  if (seconds < 86400) return Math.floor(seconds / 3600) + "h";
  if (seconds < 604800) return Math.floor(seconds / 86400) + "d";
  return new Date(ms).toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

export function formatSize(bytes: number) {
  if (bytes < 1024) return bytes + " B";
  if (bytes < 1024 ** 2) return (bytes / 1024).toFixed(1) + " KB";
  if (bytes < 1024 ** 3) return (bytes / 1024 ** 2).toFixed(1) + " MB";
  return (bytes / 1024 ** 3).toFixed(1) + " GB";
}

export const trimMiddle = (text: string, length: number) =>
  text.length > length ? text.slice(0, Math.ceil(length / 2) - 1) + "…" + text.slice(-Math.floor(length / 2)) : text;

export function linkDetails(text: string) {
  try {
    const url = new URL(text.trim());
    if (url.protocol === "https:" || url.protocol === "http:") return url;
  } catch { /* The original text remains available. */ }
  return null;
}

export function textStats(text: string, full = false) {
  const count = (value: number, unit: string) => `${value.toLocaleString()} ${unit}${value === 1 ? "" : "s"}`;
  const stats = [count(text.length, "char"), count((text.trim().match(/\S+/g) ?? []).length, "word")];
  if (full) stats.push(count(text.split("\n").length, "line"));
  return stats.join(" · ");
}

function relativeLuminance(r: number, g: number, b: number) {
  const [lr, lg, lb] = [r, g, b].map(channel => {
    const x = channel / 255;
    return x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * lr + 0.7152 * lg + 0.0722 * lb;
}

export function colorContrast(color: ColorInfoDto) {
  const alpha = Math.max(0, Math.min(1, color.a / 255));
  const blend = (bg: number) => {
    const r = Math.round(color.r * alpha + bg * (1 - alpha));
    const g = Math.round(color.g * alpha + bg * (1 - alpha));
    const b = Math.round(color.b * alpha + bg * (1 - alpha));
    return relativeLuminance(r, g, b);
  };
  const ratio = (l1: number, l2: number) => (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
  const vsWhite = ratio(blend(255), 1);
  const vsBlack = ratio(blend(11), relativeLuminance(11, 13, 18));
  const grade = (r: number) => (r >= 7 ? "AAA" : r >= 4.5 ? "AA" : r >= 3 ? "AA Large" : "Fail");
  return {
    vsWhite: Number(vsWhite.toFixed(2)),
    whiteGrade: grade(vsWhite),
    vsBlack: Number(vsBlack.toFixed(2)),
    blackGrade: grade(vsBlack),
  };
}

export function colorValues(color: ColorInfoDto) {
  const srgb = [color.r, color.g, color.b].map(channel => channel / 255);
  const [red, green, blue] = srgb;
  const max = Math.max(...srgb);
  const min = Math.min(...srgb);
  const delta = max - min;
  const lightness = (max + min) / 2;
  const saturation = delta === 0 ? 0 : delta / (1 - Math.abs(2 * lightness - 1));
  let hue = 0;
  if (delta > 0) {
    if (max === red) hue = (green - blue) / delta;
    else if (max === green) hue = (blue - red) / delta + 2;
    else hue = (red - green) / delta + 4;
  }
  const [r, g, b] = srgb.map(x => x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4);
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  const L = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
  const a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
  const y = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
  const chroma = Math.hypot(a, y);
  const angle = chroma < 0.0001 ? 0 : (Math.atan2(y, a) * 180 / Math.PI + 360) % 360;
  const alpha = color.a / 255;
  const suffix = alpha < 1 ? " / " + alpha.toFixed(3) : "";
  return {
    HEX: color.hex.toUpperCase(),
    RGB: "rgb(" + [color.r, color.g, color.b].join(" ") + suffix + ")",
    HSL: "hsl(" + [Math.round((hue * 60 + 360) % 360), Math.round(saturation * 100) + "%", Math.round(lightness * 100) + "%"].join(" ") + suffix + ")",
    OKLCH: "oklch(" + [(L * 100).toFixed(2) + "%", chroma.toFixed(4), angle.toFixed(1)].join(" ") + suffix + ")",
    Alpha: Math.round(alpha * 100) + "%",
  };
}

const lex = /(?:\/\/|#).*$|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\b(?:const|let|var|function|return|if|else|for|while|fn|pub|use|impl|struct|match|async|await|import|export|from|def|class|new|true|false|null|None|Some)\b|\b\d+(?:\.\d+)?\b|\b[A-Za-z_]\w*(?=\s*\()|[{}()[\];,.=<>:+*/-]/g;
/** Lines past this length are minified or generated: colouring them costs time and helps nobody. */
const HIGHLIGHT_LINE_LIMIT = 2000;
export function highlight(line: string): ReactNode[] {
  if (line.length > HIGHLIGHT_LINE_LIMIT) return [line];
  const tokens: ReactNode[] = [];
  let end = 0;
  for (const match of line.matchAll(lex)) {
    tokens.push(line.slice(end, match.index));
    const value = match[0];
    let color = "keyword";
    if (/^(?:\/\/|#)/.test(value)) color = "comment";
    else if (/^['"]/.test(value)) color = "string";
    else if (/^\d/.test(value)) color = "number";
    else if (!/^\w/.test(value)) color = "punctuation";
    else if (/^\s*\(/.test(line.slice(match.index + value.length))) color = "function";
    tokens.push(<span key={match.index} style={{ color: "var(--us-code-" + color + ")" }}>{value}</span>);
    end = match.index + value.length;
  }
  tokens.push(line.slice(end));
  return tokens;
}

export const CodePreview = memo(function CodePreview({ item, full, wrap }: { item: PasteItemDto; full?: boolean; wrap?: boolean }) {
  const highlighted = useMemo(() => {
    const lines = item.preview_text.split("\n");
    return (full ? lines : lines.slice(0, 4)).map(line => highlight(line || " "));
  }, [item.preview_text, full]);
  return <div className={"code-preview " + (wrap ? "wrap" : "")}>
    <pre className="mono"><code>{highlighted.map((tokens, index) =>
      <span className="code-line" key={index}>
        {full && <span className="line-number" aria-hidden="true">{index + 1}</span>}
        <span>{tokens}</span>
      </span>)}</code></pre>
  </div>;
});

export const RichPreview = memo(function RichPreview({ htmlContent, previewText }: { htmlContent: string | null; previewText: string }) {
  const rendered = useMemo<ReactNode>(() => {
    if (!htmlContent || typeof document === "undefined") return previewText;
    const template = document.createElement("template");
    template.innerHTML = htmlContent;
    function render(node: Node, index: number): ReactNode {
      if (node.nodeType === Node.TEXT_NODE) return node.textContent;
      if (!(node instanceof Element)) return null;
      const tag = node.localName;
      if (["script", "style", "img", "svg", "iframe", "video", "audio", "link", "object", "embed", "noscript"].includes(tag)) return null;
      const children = Array.from(node.childNodes).map((child, i) => <Fragment key={i}>{render(child, i)}</Fragment>);
      if (tag === "br") return <br />;
      if (tag === "strong" || tag === "b") return <strong>{children}</strong>;
      if (tag === "em" || tag === "i") return <em>{children}</em>;
      if (tag === "a" || tag === "u") return <u>{children}</u>;
      if (["p", "div", "li", "section", "blockquote"].includes(tag)) return <div key={index}>{children}</div>;
      return children;
    }
    return Array.from(template.content.childNodes).map((child, index) => <Fragment key={index}>{render(child, index)}</Fragment>);
  }, [htmlContent, previewText]);
  return <>{rendered}</>;
});

export { ImageViewer, type ImageViewerProps };

export function imageDetails(item: PasteItemDto) {
  return [
    item.image_width && item.image_height ? item.image_width + " × " + item.image_height : null,
    formatSize(item.total_size_bytes),
    item.mime_type?.split("/")[1]?.toUpperCase(),
  ]
    .filter(Boolean)
    .join(" · ");
}

export function fileName(item: PasteItemDto) {
  return item.file_name || item.file_entries[0]?.relative_path || "File";
}

export function presenceDetail(peer: PeerDto) {
  if (peer.is_self) return "This device";
  const direct = "Local network " + (peer.direct_lookup_ready ? "ready" : "not ready") +
    (peer.direct_close_reason ? " (" + peer.direct_close_reason + ")" : "");
  const remote = "internet " + (peer.iroh_lookup_ready ? "ready" : "not ready") +
    (peer.iroh_close_reason ? " (" + peer.iroh_close_reason + ")" : "");
  const retry = peer.next_retry_ms ? " · trying again at " + new Date(peer.next_retry_ms).toLocaleTimeString() : "";
  return direct + " · " + remote + retry;
}

export function Transport({ peer, showTier = false }: { peer?: PeerDto; showTier?: boolean }) {
  if (peer && !peer.is_self && !peer.connected && peer.seen_on_lan) {
    return (
      <span className="btn xs em" style={{ cursor: "default" }} title="Nearby on this network">
        <span className="dot" aria-hidden="true" />
        Nearby
      </span>
    );
  }
  const tier = peer?.transport_tier;
  if (showTier) {
    const label = tier === "Lan" ? "Your network" : tier === "MeshVpn" ? "VPN" :
      tier === "P2pIroh" ? "Internet" : tier === "OfflineRelay" ? "Relay" : "Offline";
    return (
      <span className={`btn xs ${tier ? "em" : ""}`} style={{ cursor: "default" }}>
        <span className={`dot ${tier ? "" : "off"}`} aria-hidden="true" />
        {label}
      </span>
    );
  }
  const online = Boolean(peer?.connected);
  const routeHint = tier === "Lan" ? "Connected on local network" : tier === "MeshVpn" ? "Connected by VPN" :
    tier === "P2pIroh" ? "Connected over the internet" : tier === "OfflineRelay" ? "Connected by encrypted relay" : "Offline";
  return (
    <span className={`btn xs ${online ? "em" : ""}`} style={{ cursor: "default" }} title={peer && !peer.is_self ? routeHint : undefined}>
      <span className={`dot ${online ? "" : "off"}`} aria-hidden="true" />
      {online ? "Online" : "Offline"}
    </span>
  );
}

type Notify = (title: string, body?: string) => void;

export interface ClipActions {
  copy: (item: PasteItemDto, plain?: boolean, auto?: boolean) => void;
  pin: (item: PasteItemDto) => void;
  remove: (records: PasteItemDto[], cut?: boolean) => void;
  notify: Notify;
  refresh: () => void;
  patchItem?: (item: PasteItemDto) => void;
  promoteItem?: (item: PasteItemDto) => void;
  pasteOtp?: (item: PasteItemDto) => void;
  copyOtp?: (item: PasteItemDto) => void;
  burnOtp?: (item: PasteItemDto) => void;
  dismissOtp?: (item: PasteItemDto, suppressSender?: boolean) => void;
  openActionUrl?: (url: string) => void;
}

/** Isolated 1-second countdown leaf for OTP cards so ticks never re-render the clip list. */
export function OtpCountdownBadge({
  expiresAtMs,
  createdAtMs,
  initialNow,
}: {
  expiresAtMs: number | null | undefined;
  createdAtMs?: number | null;
  initialNow?: number;
}) {
  const [tickNow, setTickNow] = useState(() => initialNow ?? Date.now());
  useEffect(() => {
    if (!expiresAtMs) return;
    const timer = window.setInterval(() => setTickNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [expiresAtMs]);
  const state = computeOtpCountdown(expiresAtMs, tickNow, createdAtMs);
  return (
    <span
      className={`btn xs mono ${state.expired ? "rose" : "amb"}`}
      style={{ cursor: "default" }}
      aria-label={state.label}
    >
      {state.label}
    </span>
  );
}

export function copyValue(
  value: string,
  notify: Notify,
  label = "Copied to clipboard",
  promote?: { itemId: string; onPromoted?: (item: PasteItemDto) => void; refresh?: () => void },
): Promise<void> {
  return api.copyValue(value, promote?.itemId).then(
    promoted => {
      if (promoted) promote?.onPromoted?.(promoted);
      if (promote) promote.refresh?.();
      notify(label);
    },
    error => notify("Couldn't copy", String(error)),
  );
}
