import { Fragment, memo, useEffect, useMemo, useRef, useState, type DragEvent, type MouseEvent, type ReactNode } from "react";
import {
  ArrowDownToLine, Braces, Check, ClipboardCopy, ClipboardPaste, CloudDownload, Code2, Copy,
  ExternalLink, Eye, EyeOff, File, Flame, FolderOpen, Globe, HardDrive, Hash, Image, KeyRound,
  Mail, Package, Palette, Pencil, Phone, Pin, Plus, Puzzle, ScanText, ShieldCheck, ShieldOff,
  Sparkles, Tag, Trash2, Type, X, ZoomIn, ZoomOut,
} from "lucide-react";
import { api } from "./api";
import {
  computeOtpCountdown,
  contextualActionsFor,
  formatOtpDisplay,
  hasRichFormatting,
  inspectJsonText,
  otpChannelLabel,
  parseJwtEntity,
  smartLensOf,
  SMART_VIEW_MAP,
  type ContextualActionChip,
} from "./smart";
import {
  computeDeliveryReceipt,
  DeliveryReceiptBadge,
} from "./receipts";
import type {
  ClipboardDownloadPolicyState,
  ClipKind,
  ColorInfoDto,
  DetectedEntityDto,
  PasteItemDto,
  PeerDto,
  PluginDto,
} from "./types";

export const kinds = {
  Text: { name: "Notes", Icon: Type, tint: "text" },
  Url: { name: "Links", Icon: Globe, tint: "url" },
  Code: { name: "Code", Icon: Code2, tint: "code" },
  Image: { name: "Media", Icon: Image, tint: "image" },
  File: { name: "Files", Icon: File, tint: "file" },
  Color: { name: "Colors", Icon: Palette, tint: "color" },
  Rich: { name: "Formatted", Icon: Sparkles, tint: "html" },
} satisfies Record<ClipKind, { name: string; Icon: typeof Type; tint: string }>;
const hasThoroughOcr = typeof navigator !== "undefined" && /Mac/i.test(navigator.platform ?? "");

export function kindOf(item: PasteItemDto): ClipKind {
  if (item.primary_type === "Html" || item.primary_type === "Rtf") return "Rich";
  if (item.primary_type === "Text" && item.is_code_snippet) return "Code";
  return item.primary_type;
}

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

const trimMiddle = (text: string, length: number) =>
  text.length > length ? text.slice(0, Math.ceil(length / 2) - 1) + "…" + text.slice(-Math.floor(length / 2)) : text;

function linkDetails(text: string) {
  try {
    const url = new URL(text.trim());
    if (url.protocol === "https:" || url.protocol === "http:") return url;
  } catch { /* The original text remains available. */ }
  return null;
}

function textStats(text: string, full = false) {
  const stats = [text.length.toLocaleString() + " chars", (text.trim().match(/\S+/g) ?? []).length.toLocaleString() + " words"];
  if (full) stats.push(text.split("\n").length.toLocaleString() + " lines");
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

function colorValues(color: ColorInfoDto) {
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
function highlight(line: string) {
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
    <span className="pill code-language">{item.code_language || "code"}</span>
    <pre><code>{highlighted.map((tokens, index) =>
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

function CopyIconMorph({ copied, size = 15 }: { copied: boolean; size?: number }) {
  return <span className={"icon-morph" + (copied ? " is-copied" : "")} aria-hidden="true">
    {copied ? <Check size={size} aria-hidden="true" /> : <Copy size={size} aria-hidden="true" />}
  </span>;
}

function AvailabilityBadge({ cached, keptOffline, kind }: { cached: boolean; keptOffline: boolean; kind: "Image" | "File" }) {
  const noun = kind === "Image" ? "image" : "file";
  const label = keptOffline ? "Kept offline" : cached ? "Available offline" : "Available on demand";
  const title = keptOffline
    ? `Kept offline on this device. UniSync retains this ${noun} locally for offline access.`
    : cached
      ? `This ${noun} is cached on this device and available offline.`
      : kind === "Image"
        ? "UniSync will retrieve this image from a connected Circle device when you view, copy, or keep it offline."
        : "UniSync will retrieve this file from a connected Circle device when you open, copy, download, or keep it offline.";
  return <span className={"pill " + (keptOffline || cached ? "cached" : "lazy")} title={title}>
    {keptOffline || cached ? <HardDrive size={12} aria-hidden="true" /> : <CloudDownload size={12} aria-hidden="true" />}
    {label}
  </span>;
}

function ImageViewer({ image, onClose }: { image: string; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [actualSize, setActualSize] = useState(false);
  const [imageWidth, setImageWidth] = useState(0);
  const [pixelRatio, setPixelRatio] = useState(() => window.devicePixelRatio || 1);
  const viewport = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = dialog.current;
    if (el && !el.open) el.showModal();
    return () => { if (el?.open) el.close(); };
  }, []);

  useEffect(() => {
    const update = () => setPixelRatio(window.devicePixelRatio || 1);
    const resolution = window.matchMedia(`(resolution: ${pixelRatio}dppx)`);
    resolution.addEventListener("change", update);
    return () => resolution.removeEventListener("change", update);
  }, [pixelRatio]);

  function toggleSize(next: boolean) {
    setActualSize(next);
    viewport.current?.scrollTo(0, 0);
  }

  function close() {
    if (dialog.current?.open) dialog.current.close();
    onClose();
  }

  return <dialog ref={dialog} className="image-viewer" aria-labelledby="image-viewer-title"
    onCancel={event => { event.preventDefault(); close(); }}>
    <header className="image-viewer-header">
      <h2 id="image-viewer-title">Clipboard image</h2>
      <div className="row">
        <div className="segments" role="group" aria-label="Image zoom">
          <button type="button" aria-pressed={!actualSize} onClick={() => toggleSize(false)}><ZoomOut size={15} aria-hidden="true" /><span data-text="Fit">Fit</span></button>
          <button type="button" aria-pressed={actualSize} onClick={() => toggleSize(true)}><ZoomIn size={15} aria-hidden="true" /><span data-text="Actual size">Actual size</span></button>
        </div>
        <button type="button" className="icon-button" aria-label="Close image viewer" title="Close (Esc)" autoFocus onClick={close}><X size={19} /></button>
      </div>
    </header>
    <div ref={viewport} className={"image-viewport checker" + (actualSize ? " actual-size" : "")}
      tabIndex={0} aria-label="Image viewing area">
      <img src={image} alt="Clipboard image at full resolution" onLoad={event => setImageWidth(event.currentTarget.naturalWidth)}
        style={actualSize && imageWidth ? { width: imageWidth / pixelRatio } : undefined} />
    </div>
  </dialog>;
}

function imageDetails(item: PasteItemDto) {
  return [item.image_width && item.image_height ? item.image_width + " × " + item.image_height : null,
    formatSize(item.total_size_bytes), item.mime_type?.split("/")[1]?.toUpperCase()].filter(Boolean).join(" · ");
}

function ImageThumbnail({ item }: { item: PasteItemDto }) {
  const picture = useRef<HTMLDivElement>(null);
  const [image, setImage] = useState<string | null>(null);
  useEffect(() => {
    if (image || item.thumbnail_data_url || !item.blob_cached_locally || !picture.current) return;
    let current = true;
    const observer = new IntersectionObserver(([entry]) => {
      if (!entry?.isIntersecting) return;
      observer.disconnect();
      void api.getImage(item.id, true).then(source => { if (current) setImage(source); }, () => {});
    }, { rootMargin: "80px" });
    observer.observe(picture.current);
    return () => { current = false; observer.disconnect(); };
  }, [image, item.blob_cached_locally, item.id, item.thumbnail_data_url]);
  const source = item.thumbnail_data_url || image;
  return <div ref={picture} className="thumbnail-frame">
    {source ? <img className="thumbnail" alt="" src={source} /> :
      <div className="thumbnail thumbnail-empty"><Image size={24} aria-hidden="true" /></div>}
  </div>;
}

function fileName(item: PasteItemDto) {
  return item.file_name || item.file_entries[0]?.relative_path || "File";
}

export function presenceDetail(peer: PeerDto) {
  if (peer.is_self) return "";
  const direct = "Direct lookup " + (peer.direct_lookup_ready ? "ready" : "not ready") +
    (peer.direct_close_reason ? " · " + peer.direct_close_reason : "");
  const iroh = "iroh lookup " + (peer.iroh_lookup_ready ? "ready" : "not ready") +
    (peer.iroh_close_reason ? " · " + peer.iroh_close_reason : "");
  const retry = peer.next_retry_ms ? " · retry " + new Date(peer.next_retry_ms).toLocaleTimeString() : "";
  return direct + " · " + iroh + retry;
}

export function Transport({ peer, showTier = false }: { peer?: PeerDto; showTier?: boolean }) {
  if (peer && !peer.is_self && !peer.connected && peer.seen_on_lan) {
    return (
      <span className="pill tier tier-lan" title="Nearby on this network">
        <span className="status-dot" aria-hidden="true" />
        {showTier ? "Seen on LAN" : "Nearby"}
      </span>
    );
  }
  const tier = peer?.transport_tier;
  if (showTier) {
    const label = tier === "Lan" ? "LAN" : tier === "MeshVpn" ? "Tailscale" :
      tier === "P2pIroh" ? "P2P" : tier === "OfflineRelay" ? "Relay" : "Offline";
    return <span className={"pill tier tier-" + label.toLowerCase()}><span className="status-dot" aria-hidden="true" />{label}</span>;
  }
  const online = Boolean(peer?.connected);
  const routeHint = tier === "Lan" ? "Connected on local network" : tier === "MeshVpn" ? "Connected over VPN" :
    tier === "P2pIroh" ? "Connected directly" : tier === "OfflineRelay" ? "Connected via relay" : "Offline";
  return (
    <span className={"pill tier " + (online ? "tier-lan" : "tier-offline")} title={peer && !peer.is_self ? routeHint : undefined}>
      <span className="status-dot" aria-hidden="true" />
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
      className={
        "pill otp-countdown-pill" +
        (state.expired ? " danger-pill" : state.urgent ? " is-urgent" : " accent-pill")
      }
      aria-label={state.label}
    >
      {state.label}
    </span>
  );
}

function ActionChipIcon({ kind }: { kind: ContextualActionChip["kind"] }) {
  switch (kind) {
    case "email":
      return <Mail size={12} aria-hidden="true" />;
    case "phone":
      return <Phone size={12} aria-hidden="true" />;
    case "tracking_number":
      return <Package size={12} aria-hidden="true" />;
    default:
      return <ExternalLink size={12} aria-hidden="true" />;
  }
}

function triggerActionUrl(url: string, actions: ClipActions) {
  if (actions.openActionUrl) {
    actions.openActionUrl(url);
  } else {
    void api.openActionUrl(url).catch(err => actions.notify("Couldn’t open action", String(err)));
  }
}

function EntityActionChips({
  chips,
  actions,
}: {
  chips: readonly ContextualActionChip[];
  actions: ClipActions;
}) {
  if (!chips.length) return null;
  return (
    <div className="entity-chips" onClick={event => event.stopPropagation()}>
      {chips.map(chip => (
        <button
          key={chip.key}
          type="button"
          className="entity-chip"
          title={`${chip.verb}: ${chip.detail}`}
          onClick={() => triggerActionUrl(chip.actionUrl, actions)}
        >
          <ActionChipIcon kind={chip.kind} />
          <span>{chip.verb}</span>
        </button>
      ))}
    </div>
  );
}

function DevEntityBadges({
  entities,
  now,
}: {
  entities: readonly DetectedEntityDto[];
  now: number;
}) {
  const jwt = entities.find(e => e.kind === "jwt");
  const json = entities.find(e => e.kind === "json");
  const uuid = entities.find(e => e.kind === "uuid");
  const decodedJwt = jwt ? parseJwtEntity(jwt, now) : null;
  if (!decodedJwt && !json && !uuid) return null;
  return (
    <>
      {decodedJwt && (
        <span
          className={"pill " + (decodedJwt.expired ? "danger-pill" : "cached")}
          title={
            decodedJwt.exp
              ? `JWT (${decodedJwt.alg || "alg?"}) ${decodedJwt.expired ? "expired" : "valid"} · exp ${new Date(decodedJwt.exp * 1000).toLocaleString()}`
              : `JWT (${decodedJwt.alg || "decoded"})`
          }
        >
          <ShieldCheck size={11} aria-hidden="true" />
          JWT{decodedJwt.alg ? ` · ${decodedJwt.alg}` : ""}
          {decodedJwt.exp ? (decodedJwt.expired ? " · Expired" : " · Active") : ""}
        </span>
      )}
      {json && (
        <span className="pill accent-pill" title={json.label}>
          <Braces size={11} aria-hidden="true" />
          {json.label}
        </span>
      )}
      {uuid && (
        <span className="pill" title={uuid.value}>
          <Hash size={11} aria-hidden="true" />
          UUID
        </span>
      )}
    </>
  );
}

export function copyValue(
  value: string,
  notify: Notify,
  label = "Copied to clipboard",
  promote?: { itemId: string; onPromoted?: (item: PasteItemDto) => void; refresh?: () => void },
) {
  void api.copyValue(value, promote?.itemId).then(
    promoted => {
      if (promoted) promote?.onPromoted?.(promoted);
      if (promote) promote.refresh?.();
      notify(label);
    },
    error => notify("Couldn’t copy", String(error)),
  );
}

function linkOpen(item: PasteItemDto, notify: Notify) {
  void api.openLink(item.id).catch(error => notify("Couldn’t open link", String(error)));
}

export const ClipCard = memo(function ClipCard({ item, selfId, active, sequence, fresh, now, onSelect, onToggle, actions, onOcr, dragItems, maskByDefault = false, nativeClipboard = true }: {
  item: PasteItemDto; selfId: string; active: boolean; sequence: number; fresh: boolean; now: number;
  onSelect: (event: MouseEvent<HTMLElement>) => void; onToggle: () => void;
  actions: ClipActions; onOcr: () => void; dragItems: PasteItemDto[];
  maskByDefault?: boolean; nativeClipboard?: boolean;
}) {
  const kind = kindOf(item);
  const lens = smartLensOf(item);
  const { Icon, tint } = item.otp_info ? SMART_VIEW_MAP.codes : kinds[kind];
  const remote = item.origin_device_id !== selfId;
  const source = item.source_app_name || "Clipboard";
  const relative = timeAgo(item.updated_ms, now);
  const color = useMemo(() => (item.color_info ? colorValues(item.color_info) : null), [item.color_info]);
  const domain = kind === "Url" ? linkDetails(item.preview_text)?.hostname : null;
  const isRichNote = !item.otp_info && hasRichFormatting(item);
  const canDrag = kind !== "File" && kind !== "Image" && !item.otp_info;
  const [copied, setCopied] = useState(false);
  const [richMode, setRichMode] = useState<"formatted" | "plain">("formatted");
  const [otpMaskOverride, setOtpMaskOverride] = useState<boolean | null>(null);
  const copyTimer = useRef(0);
  const otpMasked = otpMaskOverride ?? maskByDefault;

  const actionChips = useMemo(() => contextualActionsFor(item), [item]);
  const entities = item.detected_entities ?? [];

  useEffect(() => () => window.clearTimeout(copyTimer.current), []);

  function triggerCopy(plain = false) {
    if (item.otp_info && actions.copyOtp) {
      actions.copyOtp(item);
    } else {
      actions.copy(item, plain || (isRichNote && richMode === "plain"));
    }
    setCopied(true);
    window.clearTimeout(copyTimer.current);
    copyTimer.current = window.setTimeout(() => setCopied(false), 1400);
  }

  function startDrag(event: DragEvent<HTMLElement>) {
    if (!canDrag) {
      event.preventDefault();
      return;
    }
    const clips = dragItems.length ? dragItems : [item];
    event.dataTransfer.effectAllowed = "copy";
    event.dataTransfer.setData("text/plain", clips.map(clip =>
      clip.primary_type === "File" ? fileName(clip) : clip.preview_text).join("\n"));
    if (clips.length === 1 && item.html_content && richMode === "formatted") {
      event.dataTransfer.setData("text/html", item.html_content);
    }
    if (clips.length === 1 && domain) event.dataTransfer.setData("text/uri-list", item.preview_text.trim());
  }

  // Dedicated Smart OTP Card
  if (item.otp_info) {
    const otp = item.otp_info;
    const service = otp.service_name || otp.domain_hint || "Verification Code";
    const channelLabel = otpChannelLabel(otp.channel);
    const displayCode = formatOtpDisplay(otp.code, otpMasked);
    const otpLabel = `Verification code for ${service} via ${channelLabel} from ${item.origin_device_name}.`;

    return (
      <article
        id={"clip-" + item.id}
        className={["clip-card", "otp-card", active && "active", fresh && "fresh"].filter(Boolean).join(" ")}
        data-kind="Otp"
        data-smart-lens="codes"
        draggable={false}
      >
        <button
          type="button"
          className="clip-card-hit"
          tabIndex={active ? 0 : -1}
          aria-label={otpLabel}
          aria-pressed={active}
          onClick={onSelect}
          onDoubleClick={() => (nativeClipboard && actions.pasteOtp ? actions.pasteOtp(item) : triggerCopy())}
        />
        <div className="clip-meta otp-card-meta">
          <span className="otp-card-icon" aria-hidden="true">
            <KeyRound size={14} />
          </span>
          <strong className="otp-service-name single-line" title={service}>
            {service}
          </strong>
          {otp.domain_hint && otp.domain_hint !== service && (
            <span className="pill otp-domain-pill">{otp.domain_hint}</span>
          )}
          <span className="pill otp-channel-pill">{channelLabel}</span>
          <span className="source-pill" title={item.origin_device_name}>
            {remote && <ArrowDownToLine size={12} aria-hidden="true" />}
            <span>{item.origin_device_name}</span>
          </span>
          <div className="otp-card-countdown">
            {otp.consumed_at_ms && <span className="pill">Used</span>}
            <OtpCountdownBadge expiresAtMs={item.expires_at_ms} createdAtMs={item.created_ms} initialNow={now} />
          </div>
        </div>

        <div className="otp-card-code-row">
          <div
            className={"otp-code-display mono" + (otpMasked ? " is-masked" : "")}
            aria-label={otpMasked ? "Verification code masked" : `Verification code ${otp.code}`}
            dir="ltr"
          >
            {displayCode}
          </div>
          <button
            type="button"
            className="icon-button otp-mask-toggle"
            aria-label={otpMasked ? "Reveal verification code" : "Mask verification code"}
            aria-pressed={!otpMasked}
            title={otpMasked ? "Reveal code" : "Mask code"}
            onClick={event => {
              event.stopPropagation();
              setOtpMaskOverride(!otpMasked);
            }}
          >
            {otpMasked ? <Eye size={15} /> : <EyeOff size={15} />}
          </button>
        </div>

        <div className="otp-card-actions" onClick={event => event.stopPropagation()}>
          {nativeClipboard && (
            <button
              type="button"
              className="button primary otp-action-btn"
              onClick={() => (actions.pasteOtp ? actions.pasteOtp(item) : actions.copy(item, true, true))}
            >
              <ClipboardPaste size={14} aria-hidden="true" />
              <span>Auto-Paste</span>
            </button>
          )}
          <button
            type="button"
            className="button secondary otp-action-btn"
            onClick={() => triggerCopy(true)}
          >
            <CopyIconMorph copied={copied} size={14} />
            <span>{copied ? "Copied" : "Copy"}</span>
          </button>
          <button
            type="button"
            className="button ghost danger-text otp-action-btn"
            title="Burn code across your Device Circle and clear clipboard"
            onClick={() => (actions.burnOtp ? actions.burnOtp(item) : actions.remove([item]))}
          >
            <Flame size={14} aria-hidden="true" />
            <span>Burn</span>
          </button>
          <button
            type="button"
            className="button ghost otp-action-btn otp-not-otp-btn"
            title="Dismiss as false positive"
            onClick={() => actions.dismissOtp?.(item, false)}
          >
            <ShieldOff size={14} aria-hidden="true" />
            <span>Not an OTP</span>
          </button>
        </div>
      </article>
    );
  }

  const summary = kind === "File"
    ? fileName(item)
    : kind === "Image"
      ? imageDetails(item)
      : item.preview_text.replace(/\s+/g, " ").slice(0, 80);
  const cardLabel = `${kind} from ${source} on ${item.origin_device_name}, ${relative}. ${summary}${item.is_pinned ? ". Pinned." : "."}`;

  return <article id={"clip-" + item.id} className={["clip-card", active && "active", sequence > 0 && "checked", fresh && "fresh"].filter(Boolean).join(" ")}
    data-kind={kind}
    data-smart-lens={lens}
    draggable={canDrag} onDragStart={startDrag}>
    <button
      type="button"
      className="clip-card-hit"
      tabIndex={active ? 0 : -1}
      aria-label={cardLabel}
      aria-pressed={active}
      onClick={onSelect}
      onDoubleClick={() => triggerCopy()}
    />
    <div className="clip-meta">
      <label className="clip-check" onClick={event => event.stopPropagation()} title="Select for sequential paste">
        <input type="checkbox" checked={sequence > 0} onChange={onToggle} aria-label={"Select " + kind.toLowerCase() + " clip"} />
        <span aria-hidden="true">{sequence > 0 ? sequence : <Icon className={"type-" + tint} size={14} />}</span>
      </label>
      <span className="source-pill" title={source + " · " + item.origin_device_name}>
        {remote && <ArrowDownToLine size={12} aria-hidden="true" />}<span>{source}{remote && " · " + item.origin_device_name}</span>
      </span>
      {isRichNote && (
        <div
          className="notes-format-switch"
          role="group"
          aria-label="Note display format"
          onClick={event => event.stopPropagation()}
        >
          <button
            type="button"
            aria-pressed={richMode === "formatted"}
            onClick={() => setRichMode("formatted")}
          >
            Formatted
          </button>
          <button
            type="button"
            aria-pressed={richMode === "plain"}
            onClick={() => setRichMode("plain")}
          >
            Plain
          </button>
        </div>
      )}
      <time dateTime={new Date(item.updated_ms).toISOString()}>{relative}</time>
      {item.is_pinned && <Pin className="pinned-icon" size={13} aria-label="Pinned" />}
    </div>
    <div className="clip-body">
      {kind === "Text" && (
        isRichNote && richMode === "formatted"
          ? <div className="clamp rich"><RichPreview htmlContent={item.html_content} previewText={item.preview_text} /></div>
          : <div className="clamp preview-text">{item.preview_text}</div>
      )}
      {kind === "Code" && <CodePreview item={item} />}
      {kind === "Url" && <div className="clip-link">
        <div className="row"><span className="domain"><Globe size={14} className="type-url" aria-hidden="true" />{domain || "Link"}</span></div>
        <div className="muted single-line" title={item.preview_text}>{trimMiddle(item.preview_text, 67)}</div>
        {item.url_title && <div className="single-line url-title">{item.url_title}</div>}
      </div>}
      {kind === "Rich" && (
        richMode === "plain"
          ? <div className="clamp preview-text">{item.preview_text}</div>
          : <div className="clamp rich"><RichPreview htmlContent={item.html_content} previewText={item.preview_text} /></div>
      )}
      {kind === "Image" && <div className="media-preview">
        <ImageThumbnail item={item} />
        <div><strong>Image</strong><div className="muted">{imageDetails(item)}</div>
          {item.ocr_text && <div className="muted">OCR text available</div>}</div>
      </div>}
      {kind === "File" && <div className="media-preview">
        <div className="file-glyph"><File size={22} aria-hidden="true" /></div>
        <div className="overflow"><strong className="single-line" title={fileName(item)}>{trimMiddle(fileName(item), 38)}</strong>
          <div className="muted">{formatSize(item.total_size_bytes)}{item.file_entries.length > 1 && " · " + item.file_entries.length + " entries"}</div></div>
      </div>}
      {kind === "Color" && color && <div className="media-preview">
        <div className="color-swatch checker"><span style={{ background: color.RGB }} /></div>
        <div><strong className="mono">{color.HEX}</strong><div className="muted mono">{color.RGB}</div></div>
      </div>}
      {kind === "Color" && !color && <div className="clamp mono">{item.preview_text}</div>}
      {actionChips.length > 0 && <EntityActionChips chips={actionChips} actions={actions} />}
    </div>
    <div className="clip-footer">
      <div className="pills">
        {kind === "Text" && !isRichNote && <span className="caption muted">{textStats(item.preview_text)}</span>}
        {isRichNote && <span className="pill">{richMode === "formatted" ? item.primary_type.toUpperCase() : "PLAIN"}</span>}
        {kind === "Image" && <AvailabilityBadge cached={item.blob_cached_locally} keptOffline={item.kept_offline} kind="Image" />}
        {kind === "File" && <><AvailabilityBadge cached={item.blob_cached_locally} keptOffline={item.kept_offline} kind="File" />
          {fileName(item).includes(".") && <span className="pill">{fileName(item).split(".").at(-1)?.slice(0, 8)}</span>}</>}
        <DevEntityBadges entities={entities} now={now} />
        {item.tags.slice(0, 3).map(tag => <span className="pill tag" key={tag}>{tag}</span>)}
      </div>
      <div className="quick-actions" onClick={event => event.stopPropagation()}>
        {kind === "Url" && domain && <button type="button" className="icon-button" title="Open link in browser" aria-label="Open link" onClick={() => linkOpen(item, actions.notify)}><ExternalLink size={15} /></button>}
        {kind === "Image" && <button type="button" className="icon-button" title="Extract text (OCR)" aria-label="Extract text" onClick={onOcr}><ScanText size={16} /></button>}
        {isRichNote && <button type="button" className="icon-button" title="Copy plain text (Shift+Enter)" aria-label="Copy plain text" onClick={() => triggerCopy(true)}><ClipboardCopy size={15} /></button>}
        <button type="button" className="icon-button" title={copied ? "Copied" : "Copy (Enter)"} aria-label="Copy" onClick={() => triggerCopy()}><CopyIconMorph copied={copied} size={15} /></button>
        <button type="button" className="icon-button" title={item.is_pinned ? "Unpin (P)" : "Pin (P)"} aria-label={item.is_pinned ? "Unpin" : "Pin"} onClick={() => actions.pin(item)}><Pin size={15} /></button>
      </div>
    </div>
  </article>;
});

export type InspectorStartAction =
  | { seq: number; action: "edit" | "ocr" }
  | "edit"
  | "ocr"
  | null;

export function Inspector({ item, actions, origin, onClose, startAction, onStartActionHandled, nativeClipboard, plugins = [], maskByDefault = false, peers, policy }: {
  item: PasteItemDto; actions: ClipActions; origin?: PeerDto; onClose: () => void;
  startAction: InspectorStartAction; onStartActionHandled?: () => void;
  nativeClipboard: boolean; plugins?: PluginDto[]; maskByDefault?: boolean;
  peers?: readonly PeerDto[]; policy?: ClipboardDownloadPolicyState | null;
}) {
  const kind = kindOf(item);
  const { Icon, tint } = item.otp_info ? SMART_VIEW_MAP.codes : kinds[kind];
  const [mode, setMode] = useState("Rendered");
  const [jsonPretty, setJsonPretty] = useState(true);
  const [otpMaskOverride, setOtpMaskOverride] = useState<boolean | null>(null);
  const [draft, setDraft] = useState<{ text: string; html: string } | null>(null);
  const [saving, setSaving] = useState(false);
  const [tag, setTag] = useState("");
  const [tagBusy, setTagBusy] = useState(false);
  const [tagHint, setTagHint] = useState("");
  const [ocr, setOcr] = useState<string | null>(null);
  const [extracting, setExtracting] = useState(false);
  const [thoroughScan, setThoroughScan] = useState(false);
  const [ocrError, setOcrError] = useState("");
  const [image, setImage] = useState<string | null>(null);
  const [viewer, setViewer] = useState(false);
  const [wrap, setWrap] = useState(false);
  const [fetching, setFetching] = useState(false);
  const [imageError, setImageError] = useState("");
  const [keepingOffline, setKeepingOffline] = useState(false);
  const [keptOfflineLocal, setKeptOfflineLocal] = useState(false);
  const [offlineError, setOfflineError] = useState("");
  const [fileAction, setFileAction] = useState<"open" | "download" | null>(null);
  const [fileError, setFileError] = useState("");
  const [downloaded, setDownloaded] = useState<string | null>(null);
  const [copiedMain, setCopiedMain] = useState(false);
  const [copiedFormat, setCopiedFormat] = useState<string | null>(null);
  const [runningPlugin, setRunningPlugin] = useState<string | null>(null);
  const [pluginOutput, setPluginOutput] = useState<{ name: string; result: string } | null>(null);

  const starter = useRef<string | number | null>(null);
  const copyTimer = useRef(0);
  const formatTimer = useRef(0);
  const editable = !item.otp_info && (kind === "Text" || kind === "Code" || kind === "Rich" || kind === "Url");
  const values = useMemo(() => (item.color_info ? colorValues(item.color_info) : null), [item.color_info]);
  const contrast = useMemo(() => (item.color_info ? colorContrast(item.color_info) : null), [item.color_info]);
  const lookup = linkDetails(item.preview_text);
  const isKeptOffline = item.kept_offline || keptOfflineLocal;
  const isCached = item.blob_cached_locally || keptOfflineLocal;
  const otpMasked = otpMaskOverride ?? maskByDefault;
  const entities = item.detected_entities ?? [];
  const actionChips = useMemo(() => contextualActionsFor(item), [item]);
  const jwtEntity = useMemo(() => entities.find(e => e.kind === "jwt") ?? null, [entities]);
  const decodedJwt = useMemo(() => (jwtEntity ? parseJwtEntity(jwtEntity) : null), [jwtEntity]);
  const uuidEntities = useMemo(() => entities.filter(e => e.kind === "uuid"), [entities]);
  const jsonInfo = useMemo(
    () => (item.otp_info ? null : inspectJsonText(item.preview_text)),
    [item.otp_info, item.preview_text],
  );
  const deliveryReceipt = useMemo(
    () => (peers ? computeDeliveryReceipt(item, peers, policy) : null),
    [item, peers, policy],
  );

  const matchingPlugins = useMemo(
    () =>
      plugins.filter(
        plugin =>
          plugin.approved &&
          !plugin.needs_reapproval &&
          (plugin.supported_types.length === 0 ||
            plugin.supported_types.some(
              type =>
                type === "*" ||
                type.toLowerCase() === item.primary_type.toLowerCase() ||
                type.toLowerCase() === kind.toLowerCase(),
            )),
      ),
    [plugins, item.primary_type, kind],
  );

  useEffect(() => () => {
    window.clearTimeout(copyTimer.current);
    window.clearTimeout(formatTimer.current);
  }, []);

  useEffect(() => {
    if (item.primary_type !== "Image" || !item.blob_cached_locally || item.thumbnail_data_url) return;
    let current = true;
    void api.getImage(item.id, true).then(source => {
      if (current) setImage(previous => previous ?? source);
    }, () => {});
    return () => { current = false; };
  }, [item.blob_cached_locally, item.id, item.primary_type, item.thumbnail_data_url]);

  const readOcr = async (thorough = false, force = false) => {
    if (extracting || (!thorough && !force && (ocr !== null || item.ocr_text))) return;
    setExtracting(true);
    setThoroughScan(thorough);
    setOcrError("");
    try {
      const result = await api.runOcr(item.id, thorough);
      setOcr(result || item.ocr_text || "");
      actions.refresh();
    } catch (error) {
      setOcrError(String(error));
    } finally {
      setExtracting(false);
    }
  };

  const startKey = typeof startAction === "object" && startAction !== null ? startAction.seq : startAction;
  const startKind = typeof startAction === "object" && startAction !== null ? startAction.action : startAction;

  useEffect(() => {
    if (!startKind || startKey === null) {
      starter.current = null;
      return;
    }
    if (startKey === starter.current) return;
    starter.current = startKey;
    if (startKind === "edit" && editable) {
      setDraft({ text: item.preview_text, html: item.html_content ?? "" });
    }
    if (startKind === "ocr" && kind === "Image") {
      void readOcr(false, true);
    }
    onStartActionHandled?.();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [startKey, startKind, editable, kind, item.id]);

  async function saveEdit() {
    if (!draft || saving) return;
    setSaving(true);
    try {
      const saved = await api.editText(item.id, draft.text, item.primary_type === "Html" ? draft.html : undefined);
      if (!saved) throw new Error("The item is no longer available.");
      setDraft(null);
      actions.refresh();
      actions.notify("Clip updated");
    } catch (error) {
      actions.notify("Couldn’t save clip", String(error));
    } finally {
      setSaving(false);
    }
  }

  async function saveTags(tags: string[]) {
    setTagBusy(true);
    setTagHint("");
    try {
      if (!await api.setTags(item.id, tags)) throw new Error("The item is no longer available.");
      actions.refresh();
      setTag("");
    } catch (error) {
      actions.notify("Couldn’t update tags", String(error));
    } finally {
      setTagBusy(false);
    }
  }

  async function showImage() {
    setFetching(true);
    setImageError("");
    try {
      if (!image) {
        const loaded = await api.getImage(item.id);
        setImage(loaded);
        actions.refresh();
      }
      setViewer(true);
    } catch (error) {
      setImageError("Couldn’t load full-size image. " + String(error));
      actions.notify("Couldn’t load full-size image", String(error));
    } finally {
      setFetching(false);
    }
  }

  async function keepOffline() {
    if (keepingOffline || isKeptOffline) return;
    setKeepingOffline(true);
    setOfflineError("");
    try {
      const updated = await api.keepClipboardItemOffline(item.id);
      setKeptOfflineLocal(true);
      if (updated) actions.patchItem?.(updated);
      actions.refresh();
      actions.notify("Kept offline on this device");
    } catch (error) {
      setOfflineError("Couldn’t keep this item offline. " + String(error));
    } finally {
      setKeepingOffline(false);
    }
  }

  async function useFile(action: "open" | "download") {
    setFileAction(action);
    setFileError("");
    try {
      const saved = await api.fileItemAction(item.id, action);
      if (saved) setDownloaded(saved);
      actions.refresh();
    } catch (error) {
      setDownloaded(null);
      setFileError((action === "open" ? "Couldn’t open this file. " : "Couldn’t download this file. ") + String(error));
    } finally {
      setFileAction(null);
    }
  }

  async function runPlugin(plugin: PluginDto) {
    if (runningPlugin) return;
    setRunningPlugin(plugin.id);
    setPluginOutput(null);
    try {
      const result = await api.runPluginOnItem(plugin.id, item.id);
      setPluginOutput({ name: plugin.name, result: result || "Completed." });
      actions.notify(plugin.name, result || "Plugin finished");
      actions.refresh();
    } catch (error) {
      actions.notify(`Couldn’t run ${plugin.name}`, String(error));
    } finally {
      setRunningPlugin(null);
    }
  }

  function handleCopyMain() {
    if (item.otp_info && actions.copyOtp) {
      actions.copyOtp(item);
    } else {
      actions.copy(item);
    }
    setCopiedMain(true);
    window.clearTimeout(copyTimer.current);
    copyTimer.current = window.setTimeout(() => setCopiedMain(false), 1400);
  }

  return <aside className="inspector" aria-label="Clip inspector">
    <header className="inspector-heading">
      <div className="row"><Icon size={16} className={"type-" + tint} aria-hidden="true" /><h2>Clip details</h2></div>
      <button type="button" className="icon-button" onClick={onClose} aria-label="Close details" title="Close details (Esc)"><X size={17} /></button>
    </header>
    <div className="inspector-scroll">
      <div className="detail-heading">
        <h3>
          {item.otp_info
            ? item.otp_info.service_name || item.otp_info.domain_hint || "Verification Code"
            : kind === "File"
              ? fileName(item)
              : kind === "Rich"
                ? "Formatted note"
                : kind === "Url"
                  ? "Link"
                  : kind}
        </h3>
        {editable && !draft && <button type="button" className="button ghost" title="Edit clip (Ctrl+E)" onClick={() => setDraft({ text: item.preview_text, html: item.html_content ?? "" })}><Pencil size={14} aria-hidden="true" />Edit</button>}
      </div>
      {item.otp_info ? (
        <div className="stack otp-inspector">
          <div className="row wrap-row">
            <span className="pill otp-channel-pill">{otpChannelLabel(item.otp_info.channel)}</span>
            {item.otp_info.domain_hint && (
              <span className="pill">{item.otp_info.domain_hint}</span>
            )}
            <OtpCountdownBadge expiresAtMs={item.expires_at_ms} createdAtMs={item.created_ms} />
          </div>
          <div className="otp-inspector-code-box">
            <span
              className={"otp-code-display mono" + (otpMasked ? " is-masked" : "")}
              dir="ltr"
            >
              {formatOtpDisplay(item.otp_info.code, otpMasked)}
            </span>
            <button
              type="button"
              className="icon-button"
              aria-label={otpMasked ? "Reveal code" : "Mask code"}
              onClick={() => setOtpMaskOverride(!otpMasked)}
            >
              {otpMasked ? <Eye size={16} /> : <EyeOff size={16} />}
            </button>
          </div>
          <small>
            Synced ephemerally across your Device Circle. Only the verification code is stored — never full SMS or email bodies.
          </small>
          <div className="row wrap-row">
            {nativeClipboard && (
              <button
                type="button"
                className="button primary"
                onClick={() => (actions.pasteOtp ? actions.pasteOtp(item) : actions.copy(item, true, true))}
              >
                <ClipboardPaste size={15} aria-hidden="true" />
                Auto-Paste
              </button>
            )}
            <button type="button" className="button secondary" onClick={handleCopyMain}>
              <CopyIconMorph copied={copiedMain} size={15} />
              {copiedMain ? "Copied" : "Copy code"}
            </button>
            <button
              type="button"
              className="button ghost danger-text"
              onClick={() => (actions.burnOtp ? actions.burnOtp(item) : actions.remove([item]))}
            >
              <Flame size={15} aria-hidden="true" />
              Burn across Circle
            </button>
          </div>
          <div className="row wrap-row">
            <button
              type="button"
              className="button ghost"
              onClick={() => actions.dismissOtp?.(item, false)}
            >
              <ShieldOff size={14} aria-hidden="true" />
              Not an OTP
            </button>
            {(item.otp_info.sender_label || item.otp_info.service_name || item.source_app_id) && (
              <button
                type="button"
                className="button ghost"
                onClick={() => actions.dismissOtp?.(item, true)}
              >
                Suppress sender
              </button>
            )}
            {item.otp_info.domain_hint && (
              <button
                type="button"
                className="button ghost"
                onClick={() => triggerActionUrl(`https://${item.otp_info!.domain_hint}`, actions)}
              >
                <ExternalLink size={14} aria-hidden="true" />
                Open {item.otp_info.domain_hint}
              </button>
            )}
          </div>
        </div>
      ) : draft ? <form className="stack" onSubmit={event => { event.preventDefault(); void saveEdit(); }}
        onKeyDown={event => { if (event.key === "Escape") { event.stopPropagation(); setDraft(null); } }}>
        <label>Plain text<textarea autoFocus className={kind === "Code" ? "mono" : undefined} value={draft.text}
          onChange={event => setDraft({ ...draft, text: event.target.value })} rows={7} /></label>
        {item.primary_type === "Html" && <label>HTML source<textarea className="mono" value={draft.html}
          onChange={event => setDraft({ ...draft, html: event.target.value })} rows={6} /></label>}
        <div className="row"><button className="button primary" disabled={saving} type="submit"><Check size={15} aria-hidden="true" />Save</button>
          <button type="button" className="button ghost" onClick={() => setDraft(null)}>Cancel</button></div>
      </form> : <>
        {kind === "Text" && <><div className="detail-text">{item.preview_text}</div><small>{textStats(item.preview_text, true)}</small></>}
        {kind === "Code" && <><CodePreview item={item} full wrap={wrap} />
          <label className="setting-row caption"><span>{item.preview_text.split("\n").length} lines · {item.code_language || "code"}</span>
            <span className="row"><input type="checkbox" checked={wrap} onChange={event => setWrap(event.target.checked)} />Wrap lines</span></label></>}
        {kind === "Url" && <div className="stack">
          {lookup && <button type="button" className="button secondary" onClick={() => linkOpen(item, actions.notify)}><Globe size={16} aria-hidden="true" />{lookup.hostname}<ExternalLink size={14} aria-hidden="true" /></button>}
          {item.url_title && <strong>{item.url_title}</strong>}
          <div className="detail-text">{item.preview_text}</div>
          {!item.url_title && <small>Link previews are off unless enabled in Settings. UniSync never contacts sites on its own.</small>}
        </div>}
        {kind === "Rich" && <div className="stack">
          <div className="segments" role="group" aria-label="Rich text preview">{["Rendered", "Source", "Plain"].map(value =>
            <button type="button" key={value} aria-pressed={mode === value} onClick={() => setMode(value)}><span data-text={value}>{value}</span></button>)}</div>
          <div className={"detail-text " + (mode === "Source" ? "mono" : "")}>{mode === "Rendered" ?
            <RichPreview htmlContent={item.html_content} previewText={item.preview_text} /> : mode === "Source" ? item.rich_source ?? item.preview_text : item.preview_text}</div>
        </div>}
        {kind === "Color" && (values ? <div className="stack">
          <div className="color-swatch detail-swatch checker"><span style={{ background: values.RGB }} /></div>
          {Object.entries(values).map(([label, value]) => <button type="button" key={label} className="format-row" title={"Copy " + label}
            onClick={() => {
              copyValue(value, actions.notify, label + " copied", {
                itemId: item.id,
                onPromoted: actions.promoteItem,
                refresh: actions.refresh,
              });
              setCopiedFormat(label);
              window.clearTimeout(formatTimer.current);
              formatTimer.current = window.setTimeout(() => setCopiedFormat(null), 1400);
            }}>
            <span className="caption muted">{label}</span><span className="mono">{value}</span>
            <CopyIconMorph copied={copiedFormat === label} size={14} /></button>)}
          {contrast && <div className="contrast-readout" aria-label="Contrast ratios">
            <span className="pill" title={`Contrast against white: ${contrast.vsWhite}:1`}>
              vs White · {contrast.vsWhite}:1 ({contrast.whiteGrade})
            </span>
            <span className="pill" title={`Contrast against dark canvas: ${contrast.vsBlack}:1`}>
              vs Dark · {contrast.vsBlack}:1 ({contrast.blackGrade})
            </span>
          </div>}
        </div> : <div className="detail-text mono">{item.preview_text}</div>)}
        {kind === "Image" && <div className="stack">
          <div className="image-detail checker">
            {image || item.thumbnail_data_url ? <img src={image ?? item.thumbnail_data_url ?? undefined} alt="Clipboard image" />
              : <Image size={36} className="muted" aria-label="Preview unavailable" />}
          </div>
          <div className="row wrap-row">
            <AvailabilityBadge cached={isCached} keptOffline={isKeptOffline} kind="Image" />
            <small>{imageDetails(item)}</small>
          </div>
          <small>{isKeptOffline
            ? "Kept offline on this device for full-resolution viewing and copying."
            : isCached
              ? "Cached locally on this device. Choose Keep offline to retain it persistently."
              : "Full-size image stays on demand until you view, copy, or keep it offline."}</small>
          <div className="row wrap-row">
            <button type="button" className="button secondary" disabled={fetching} onClick={() => void showImage()}>
              <ZoomIn size={15} aria-hidden="true" />{fetching ? "Loading image…" : "View image"}
            </button>
            {!isKeptOffline && <button type="button" className="button secondary" disabled={keepingOffline} onClick={() => void keepOffline()}>
              <HardDrive size={15} aria-hidden="true" />{keepingOffline ? "Keeping offline…" : "Keep offline"}
            </button>}
            {!item.ocr_text && ocr === null && <button type="button" className="button secondary" disabled={extracting} onClick={() => void readOcr()}>
              <ScanText size={15} aria-hidden="true" />{extracting ? "Extracting…" : ocrError ? "Try again" : "Extract text"}
            </button>}
          </div>
          {fetching && <small role="status">{isCached ? "Opening full-size image…" : "Retrieving full-size image from a connected Circle device…"}</small>}
          {keepingOffline && <small role="status">Downloading and keeping image offline on this device…</small>}
          {extracting && <small role="status">{thoroughScan ? "Reading with automatic language detection…" : isCached ? "Reading text on this device…" : "Retrieving the image and reading text…"}</small>}
          {imageError && <small role="alert" className="danger-text">{imageError}</small>}
          {offlineError && <small role="alert" className="danger-text">{offlineError}</small>}
          {ocrError && <small role="alert" className="danger-text">Couldn’t extract text. {ocrError}</small>}
          {(ocr !== null || item.ocr_text) && <div className="stack"><div className="detail-text">{(ocr ?? item.ocr_text) || "No text found in this image."}</div>
            <div className="row wrap-row">
              {(ocr ?? item.ocr_text) && <button type="button" className="button ghost" onClick={() => copyValue((ocr ?? item.ocr_text)!, actions.notify, "Extracted text copied")}><Copy size={14} aria-hidden="true" />Copy extracted text</button>}
              {!(ocr ?? item.ocr_text) && <button type="button" className="button ghost" disabled={extracting} onClick={() => void readOcr(false, true)}><ScanText size={14} aria-hidden="true" />Retry OCR</button>}
              {hasThoroughOcr && <button type="button" className="button ghost" disabled={extracting} onClick={() => void readOcr(true, true)}>Scan with language detection</button>}
            </div></div>}
          {viewer && image && <ImageViewer image={image} onClose={() => setViewer(false)} />}
        </div>}
        {kind === "File" && <div className="stack">
          <div className="row wrap-row">
            <AvailabilityBadge cached={isCached} keptOffline={isKeptOffline} kind="File" />
            <small>{formatSize(item.total_size_bytes)}</small>
          </div>
          <small>{isKeptOffline
            ? "Kept offline on this device so you can open, copy, or save it anytime."
            : isCached
              ? "Cached locally. Choose Keep offline to retain this file persistently."
              : "Opening, downloading, copying, or keeping offline retrieves this file from a connected Circle device."}</small>
          <div className="row wrap-row">
            <button type="button" className="button secondary" disabled={fileAction !== null} onClick={() => void useFile("open")}>
              <FolderOpen size={15} aria-hidden="true" />{fileAction === "open" ? "Opening…" : "Open"}
            </button>
            <button type="button" className="button secondary" disabled={fileAction !== null} onClick={() => void useFile("download")}>
              <ArrowDownToLine size={15} aria-hidden="true" />{fileAction === "download" ? "Downloading…" : "Download"}
            </button>
            {!isKeptOffline && <button type="button" className="button secondary" disabled={keepingOffline} onClick={() => void keepOffline()}>
              <HardDrive size={15} aria-hidden="true" />{keepingOffline ? "Keeping offline…" : "Keep offline"}
            </button>}
          </div>
          {fileAction && <small role="status">{fileAction === "open"
            ? (isCached ? "Opening…" : "Retrieving and opening…")
            : (isCached ? "Saving to your download folder…" : "Downloading and saving to your download folder…")}</small>}
          {keepingOffline && <small role="status">Downloading and keeping file offline on this device…</small>}
          {fileError && <small role="alert" className="danger-text">{fileError}</small>}
          {offlineError && <small role="alert" className="danger-text">{offlineError}</small>}
          {downloaded && <div className="row wrap-row" role="status"><small>Saved to your download folder.</small>
            <button type="button" className="button ghost" onClick={() => void api.revealPath(downloaded).catch(error => actions.notify("Couldn’t show the file", String(error)))}>
              Show in folder
            </button></div>}
          {item.file_entries.length > 0 && <details open><summary>Contents</summary><ul className="manifest">
            {item.file_entries.map((entry, index) => <li key={entry.relative_path + index}>
              <span>{entry.relative_path}</span><small>{entry.is_dir ? "Folder" : formatSize(entry.size_bytes)}</small>
            </li>)}</ul></details>}
        </div>}

        {/* Smart Data Detectors: Contextual Web/Contact Actions, JWT Decoder, JSON Formatter & UUID */}
        {actionChips.length > 0 && (
          <div className="stack smart-inspector-block">
            <div className="row">
              <Sparkles size={14} aria-hidden="true" />
              <strong>Quick actions</strong>
            </div>
            <EntityActionChips chips={actionChips} actions={actions} />
          </div>
        )}

        {decodedJwt && (
          <div className="stack smart-inspector-block jwt-panel" aria-label="Decoded JWT">
            <div className="setting-row">
              <div className="row">
                <ShieldCheck size={14} aria-hidden="true" />
                <strong>Decoded JWT</strong>
              </div>
              <span className={"pill " + (decodedJwt.expired ? "danger-pill" : "cached")}>
                {decodedJwt.alg || "JWT"}
                {decodedJwt.exp ? (decodedJwt.expired ? " · Expired" : " · Active") : ""}
              </span>
            </div>
            {decodedJwt.header && (
              <div>
                <small className="caption muted">Header</small>
                <pre className="detail-text mono jwt-pre">
                  {JSON.stringify(decodedJwt.header, null, 2)}
                </pre>
              </div>
            )}
            {decodedJwt.claims && (
              <div>
                <small className="caption muted">Claims</small>
                <pre className="detail-text mono jwt-pre">
                  {JSON.stringify(decodedJwt.claims, null, 2)}
                </pre>
              </div>
            )}
            {decodedJwt.exp && (
              <small>
                Expires {new Date(decodedJwt.exp * 1000).toLocaleString()} (decoded locally; signature not verified)
              </small>
            )}
          </div>
        )}

        {jsonInfo && (
          <div className="stack smart-inspector-block" aria-label="JSON inspector">
            <div className="setting-row">
              <div className="row">
                <Braces size={14} aria-hidden="true" />
                <strong>{jsonInfo.summary}</strong>
              </div>
              <div className="segments" role="group" aria-label="JSON view">
                <button
                  type="button"
                  aria-pressed={jsonPretty}
                  onClick={() => setJsonPretty(true)}
                >
                  <span data-text="Formatted">Formatted</span>
                </button>
                <button
                  type="button"
                  aria-pressed={!jsonPretty}
                  onClick={() => setJsonPretty(false)}
                >
                  <span data-text="Minified">Minified</span>
                </button>
              </div>
            </div>
            <pre className="detail-text mono jwt-pre">
              {jsonPretty ? jsonInfo.formatted : jsonInfo.minified}
            </pre>
            <div className="row">
              <button
                type="button"
                className="button ghost"
                onClick={() =>
                  copyValue(
                    jsonPretty ? jsonInfo.formatted : jsonInfo.minified,
                    actions.notify,
                    jsonPretty ? "Formatted JSON copied" : "Minified JSON copied",
                  )
                }
              >
                <Copy size={14} aria-hidden="true" />
                {jsonPretty ? "Copy formatted JSON" : "Copy minified JSON"}
              </button>
            </div>
          </div>
        )}

        {uuidEntities.length > 0 && (
          <div className="stack smart-inspector-block">
            <div className="row">
              <Hash size={14} aria-hidden="true" />
              <strong>Detected UUID{uuidEntities.length > 1 ? "s" : ""}</strong>
            </div>
            <div className="row wrap-row">
              {uuidEntities.slice(0, 4).map(ent => (
                <button
                  key={ent.value}
                  type="button"
                  className="entity-chip mono"
                  onClick={() => copyValue(ent.value, actions.notify, "UUID copied")}
                >
                  <Copy size={12} aria-hidden="true" />
                  <span>{ent.value}</span>
                </button>
              ))}
            </div>
          </div>
        )}
      </>}
      <dl className="metadata">
        <div><dt>Source app</dt><dd>{item.source_app_name || "Clipboard"}</dd></div>
        <div><dt>Device</dt><dd>{item.origin_device_name}{origin?.is_self ? <span className="pill">This device</span> : <Transport peer={origin} />}</dd></div>
        <div><dt>Captured</dt><dd>{new Date(item.created_ms).toLocaleString()}</dd></div>
        {item.updated_ms > item.created_ms + 1000 && (
          <div><dt>Last copied</dt><dd>{new Date(item.updated_ms).toLocaleString()}</dd></div>
        )}
        <div><dt>Size</dt><dd>{formatSize(item.total_size_bytes)}</dd></div>
        {deliveryReceipt && (
          <div>
            <dt>Delivery</dt>
            <dd>
              <DeliveryReceiptBadge receipt={deliveryReceipt} />
              <span>{deliveryReceipt.summaryText}</span>
            </dd>
          </div>
        )}
      </dl>
      {matchingPlugins.length > 0 && <div className="stack plugin-actions">
        <div className="row"><Puzzle size={14} aria-hidden="true" /><strong>Run plugin</strong></div>
        <div className="row wrap-row">
          {matchingPlugins.map(plugin => (
            <button
              key={plugin.id}
              type="button"
              className="button secondary"
              disabled={runningPlugin !== null}
              title={plugin.description}
              onClick={() => void runPlugin(plugin)}
            >
              <Puzzle size={14} aria-hidden="true" />
              {runningPlugin === plugin.id ? `Running ${plugin.name}…` : plugin.name}
            </button>
          ))}
        </div>
        {pluginOutput && <div className="detail-text" role="status">
          <small style={{ display: "block", marginBottom: 4 }}>{pluginOutput.name}</small>
          {pluginOutput.result}
        </div>}
      </div>}
      <div className="stack">
        <div className="row"><Tag size={14} aria-hidden="true" /><strong>Tags</strong></div>
        <div className="pills wrap-row">{item.tags.map(value => <button type="button" className="pill removable" key={value} disabled={tagBusy}
          aria-label={"Remove tag " + value} onClick={() => void saveTags(item.tags.filter(old => old !== value))}>{value}<X size={12} aria-hidden="true" /></button>)}</div>
        <form className="row" onSubmit={event => {
          event.preventDefault();
          const trimmed = tag.trim();
          if (!trimmed) return;
          if (item.tags.includes(trimmed)) {
            setTagHint(`Tag “${trimmed}” is already added.`);
            return;
          }
          void saveTags([...item.tags, trimmed]);
        }}>
          <input aria-label="Add a tag" placeholder="Add a tag" maxLength={40} value={tag} onChange={event => { setTag(event.target.value); if (tagHint) setTagHint(""); }} />
          <button className="icon-button" type="submit" aria-label="Add tag" title="Add tag" disabled={tagBusy || !tag.trim()}><Plus size={16} /></button>
        </form>
        {tagHint && <small role="status">{tagHint}</small>}
        {kind !== "File" && kind !== "Image" && <small>Drag the clip into a compatible app to drop its content.</small>}
      </div>
    </div>
    <footer className="inspector-actions">
      {(kind !== "File" || nativeClipboard) && <button type="button" className="button primary" title="Copy (Enter)" onClick={handleCopyMain}>
        <CopyIconMorph copied={copiedMain} size={15} />{copiedMain ? "Copied" : kind === "File" ? "Copy file" : kind === "Image" ? "Copy image" : "Copy"}
      </button>}
      {(kind === "Rich" || kind === "Code" || kind === "Url") && <button type="button" className="button secondary" title="Copy plain text (Shift+Enter)" onClick={() => actions.copy(item, true)}>Copy plain</button>}
      {nativeClipboard && <button type="button" className="button secondary" onClick={() => actions.copy(item, false, true)}>Auto-paste</button>}
      <div className="inspector-item-actions">
        <button type="button" className="icon-button" onClick={() => actions.pin(item)} title={item.is_pinned ? "Unpin (P)" : "Pin (P)"} aria-label={item.is_pinned ? "Unpin" : "Pin"}><Pin size={16} /></button>
        <button type="button" className="icon-button danger-text" onClick={() => actions.remove([item])} title="Remove (Del)" aria-label="Remove"><Trash2 size={16} /></button>
      </div>
    </footer>
  </aside>;
}
