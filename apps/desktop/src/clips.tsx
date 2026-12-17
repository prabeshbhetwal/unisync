import { Fragment, memo, useEffect, useMemo, useRef, useState, type DragEvent, type MouseEvent, type ReactNode } from "react";
import { api } from "./api";
import {
  BoltIcon,
  CheckIcon,
  ClipboardIcon,
  CloseIcon,
  CloudIcon,
  CodeIcon,
  CopyIcon,
  DocumentTextIcon,
  DownloadIcon,
  EditIcon,
  ExternalLinkIcon,
  EyeIcon,
  EyeOffIcon,
  FileIcon,
  FolderIcon,
  ForbiddenIcon,
  GlobeIcon,
  HardDriveIcon,
  ImageIcon,
  MailIcon,
  MaximizeIcon,
  MinimizeIcon,
  PaletteIcon,
  PinIcon,
  PlugIcon,
  PlusIcon,
  ScannerIcon,
  ShieldCheckIcon,
  ShieldKeyholeIcon,
  SmartphoneIcon,
  SparklesIcon,
  TagIcon,
  TrashIcon,
  type SolarIconComponent,
} from "./icons";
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

export const kinds: Record<ClipKind, { name: string; Icon: SolarIconComponent; tint: string }> = {
  Text: { name: "Text", Icon: DocumentTextIcon, tint: "text" },
  Url: { name: "Links", Icon: GlobeIcon, tint: "url" },
  Code: { name: "Code", Icon: CodeIcon, tint: "code" },
  Image: { name: "Images", Icon: ImageIcon, tint: "image" },
  File: { name: "Files", Icon: FileIcon, tint: "file" },
  Color: { name: "Colors", Icon: PaletteIcon, tint: "color" },
  Rich: { name: "Rich", Icon: SparklesIcon, tint: "html" },
};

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

function CopyIconMorph({ copied, size = 14 }: { copied: boolean; size?: number }) {
  return <span className={"icon-morph" + (copied ? " is-copied" : "")} aria-hidden="true">
    {copied ? <CheckIcon size={size} aria-hidden="true" /> : <CopyIcon size={size} aria-hidden="true" />}
  </span>;
}

function AvailabilityBadge({ cached, keptOffline, kind }: { cached: boolean; keptOffline: boolean; kind: "Image" | "File" }) {
  const noun = kind === "Image" ? "image" : "file";
  const label = keptOffline ? "Kept offline" : cached ? "Cached locally" : "On demand";
  const title = keptOffline
    ? `Kept offline on this device. UniSync retains this ${noun} locally for offline access.`
    : cached
      ? `This ${noun} is cached on this device and available offline.`
      : kind === "Image"
        ? "UniSync retrieves this image from a connected Circle device when you view, copy, or keep it offline."
        : "UniSync retrieves this file from a connected Circle device when you open, copy, download, or keep it offline.";
  return (
    <span
      className={`btn xs ${keptOffline || cached ? "em" : "amb"}`}
      style={{ cursor: "default" }}
      title={title}
    >
      {keptOffline || cached ? <HardDriveIcon size={11} aria-hidden="true" /> : <CloudIcon size={11} aria-hidden="true" />}
      {label}
    </span>
  );
}

export function ImageViewer({ image, onClose }: { image: string; onClose: () => void }) {
  const [actualSize, setActualSize] = useState(false);
  const [imageWidth, setImageWidth] = useState(0);
  const [pixelRatio, setPixelRatio] = useState(() => window.devicePixelRatio || 1);
  const viewport = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);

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

  return (
    <div className="modal-scrim" role="dialog" aria-modal="true" aria-label="Full resolution image viewer" onClick={onClose}>
      <div
        className="modal-glass"
        style={{ maxWidth: "min(920px, 94vw)", maxHeight: "90vh", padding: 14 }}
        onClick={event => event.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <strong style={{ fontSize: 13 }}>Full-Resolution Preview</strong>
          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <div className="seg" role="group" aria-label="Image zoom">
              <button type="button" className={!actualSize ? "on" : ""} onClick={() => toggleSize(false)}>
                <MinimizeIcon size={12} aria-hidden="true" /> Fit
              </button>
              <button type="button" className={actualSize ? "on" : ""} onClick={() => toggleSize(true)}>
                <MaximizeIcon size={12} aria-hidden="true" /> Actual
              </button>
            </div>
            <button type="button" className="btn xs icon-only" aria-label="Close image viewer" title="Close (Esc)" onClick={onClose}>
              <CloseIcon size={13} />
            </button>
          </div>
        </div>
        <div
          ref={viewport}
          style={{
            overflow: "auto",
            borderRadius: 12,
            border: "1px solid var(--rim)",
            background: "var(--surface-well)",
            display: "flex",
            alignItems: actualSize ? "flex-start" : "center",
            justifyContent: actualSize ? "flex-start" : "center",
            maxHeight: "74vh",
            padding: 8,
          }}
        >
          <img
            src={image}
            alt="Clipboard image at full resolution"
            onLoad={event => setImageWidth(event.currentTarget.naturalWidth)}
            style={
              actualSize && imageWidth
                ? { width: imageWidth / pixelRatio, maxWidth: "none" }
                : { maxWidth: "100%", maxHeight: "70vh", objectFit: "contain", borderRadius: 8 }
            }
          />
        </div>
      </div>
    </div>
  );
}

export function imageDetails(item: PasteItemDto) {
  return [
    item.image_width && item.image_height ? item.image_width + " × " + item.image_height : null,
    formatSize(item.total_size_bytes),
    item.mime_type?.split("/")[1]?.toUpperCase(),
  ]
    .filter(Boolean)
    .join(" · ");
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
      <div className="thumbnail thumbnail-empty"><ImageIcon size={20} aria-hidden="true" /></div>}
  </div>;
}

export function fileName(item: PasteItemDto) {
  return item.file_name || item.file_entries[0]?.relative_path || "File";
}

export function presenceDetail(peer: PeerDto) {
  if (peer.is_self) return "This device";
  const direct = "Direct " + (peer.direct_lookup_ready ? "ready" : "pending") +
    (peer.direct_close_reason ? " · " + peer.direct_close_reason : "");
  const iroh = "iroh " + (peer.iroh_lookup_ready ? "ready" : "pending") +
    (peer.iroh_close_reason ? " · " + peer.iroh_close_reason : "");
  const retry = peer.next_retry_ms ? " · retry " + new Date(peer.next_retry_ms).toLocaleTimeString() : "";
  return direct + " · " + iroh + retry;
}

export function Transport({ peer, showTier = false }: { peer?: PeerDto; showTier?: boolean }) {
  if (peer && !peer.is_self && !peer.connected && peer.seen_on_lan) {
    return (
      <span className="btn xs em" style={{ cursor: "default" }} title="Nearby on this network">
        <span className="dot" aria-hidden="true" />
        {showTier ? "Seen on LAN" : "Nearby"}
      </span>
    );
  }
  const tier = peer?.transport_tier;
  if (showTier) {
    const label = tier === "Lan" ? "Direct LAN" : tier === "MeshVpn" ? "Mesh VPN" :
      tier === "P2pIroh" ? "P2P" : tier === "OfflineRelay" ? "Relay" : "Offline";
    return (
      <span className={`btn xs ${tier ? "em" : ""}`} style={{ cursor: "default" }}>
        <span className={`dot ${tier ? "" : "off"}`} aria-hidden="true" />
        {label}
      </span>
    );
  }
  const online = Boolean(peer?.connected);
  const routeHint = tier === "Lan" ? "Connected on local network" : tier === "MeshVpn" ? "Connected over Mesh VPN" :
    tier === "P2pIroh" ? "Connected directly via P2P" : tier === "OfflineRelay" ? "Connected via encrypted relay" : "Offline";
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

function ActionChipIcon({ kind }: { kind: ContextualActionChip["kind"] }) {
  switch (kind) {
    case "email":
      return <MailIcon size={12} aria-hidden="true" />;
    case "phone":
      return <SmartphoneIcon size={12} aria-hidden="true" />;
    case "tracking_number":
      return <FileIcon size={12} aria-hidden="true" />;
    default:
      return <ExternalLinkIcon size={12} aria-hidden="true" />;
  }
}

function triggerActionUrl(url: string, actions: ClipActions) {
  if (actions.openActionUrl) {
    actions.openActionUrl(url);
  } else {
    void api.openActionUrl(url).catch(err => actions.notify("Couldn't open action", String(err)));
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
    <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }} onClick={event => event.stopPropagation()}>
      {chips.map(chip => (
        <button
          key={chip.key}
          type="button"
          className="btn xs"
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
          className={`btn xs mono ${decodedJwt.expired ? "rose" : "em"}`}
          style={{ cursor: "default" }}
        >
          <ShieldCheckIcon size={11} aria-hidden="true" />
          JWT{decodedJwt.alg ? ` · ${decodedJwt.alg}` : ""}
          {decodedJwt.exp ? (decodedJwt.expired ? " · Expired" : " · Active") : ""}
        </span>
      )}
      {json && (
        <span className="btn xs mono" style={{ cursor: "default" }}>
          <CodeIcon size={11} aria-hidden="true" />
          {json.label}
        </span>
      )}
      {uuid && (
        <span className="btn xs mono" style={{ cursor: "default" }}>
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
    error => notify("Couldn't copy", String(error)),
  );
}

function linkOpen(item: PasteItemDto, notify: Notify) {
  void api.openLink(item.id).catch(error => notify("Couldn't open link", String(error)));
}

export const ClipCard = memo(function ClipCard({ item, selfId, active, sequence, fresh, now, onSelect, onToggle, actions, onOcr, dragItems, maskByDefault = false, nativeClipboard = true }: {
  item: PasteItemDto; selfId: string; active: boolean; sequence: number; fresh: boolean; now: number;
  onSelect: (event: MouseEvent<HTMLElement>) => void; onToggle: () => void;
  actions: ClipActions; onOcr: () => void; dragItems: PasteItemDto[];
  maskByDefault?: boolean; nativeClipboard?: boolean;
}) {
  const kind = kindOf(item);
  const lens = smartLensOf(item);
  const { Icon } = item.otp_info ? SMART_VIEW_MAP.codes : kinds[kind];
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
        onClick={onSelect}
        onDoubleClick={() => (nativeClipboard && actions.pasteOtp ? actions.pasteOtp(item) : triggerCopy())}
      >
        <div className="clip-meta" aria-label={otpLabel}>
          <ShieldKeyholeIcon size={14} active color="var(--sig-amber)" aria-hidden="true" />
          <strong className="trunc">{service}</strong>
          <span className="kbd">{channelLabel}</span>
          <OtpCountdownBadge expiresAtMs={item.expires_at_ms} createdAtMs={item.created_ms} initialNow={now} />
        </div>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <span className="mono" style={{ fontSize: 18, fontWeight: 700 }} dir="ltr">{displayCode}</span>
          <button
            type="button"
            className="btn xs icon-only"
            aria-label={otpMasked ? "Reveal code" : "Mask code"}
            onClick={e => { e.stopPropagation(); setOtpMaskOverride(!otpMasked); }}
          >
            {otpMasked ? <EyeIcon size={13} /> : <EyeOffIcon size={13} />}
          </button>
        </div>
        <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }} onClick={e => e.stopPropagation()}>
          {nativeClipboard && (
            <button type="button" className="btn xs pri" onClick={() => (actions.pasteOtp ? actions.pasteOtp(item) : actions.copy(item, true, true))}>
              <ClipboardIcon size={12} /> Auto-Paste
            </button>
          )}
          <button type="button" className="btn xs" onClick={() => triggerCopy(true)}>
            <CopyIconMorph copied={copied} size={12} /> {copied ? "Copied" : "Copy"}
          </button>
          <button type="button" className="btn xs rose" onClick={() => (actions.burnOtp ? actions.burnOtp(item) : actions.remove([item]))}>
            <BoltIcon size={12} /> Burn
          </button>
          <button type="button" className="btn xs" onClick={() => actions.dismissOtp?.(item, false)}>
            <ForbiddenIcon size={12} /> Not OTP
          </button>
        </div>
      </article>
    );
  }

  return (
    <article
      id={"clip-" + item.id}
      className={["clip-card", active && "active", sequence > 0 && "checked", fresh && "fresh"].filter(Boolean).join(" ")}
      data-kind={kind}
      data-smart-lens={lens}
      draggable={canDrag}
      onDragStart={startDrag}
      onClick={onSelect}
      onDoubleClick={() => triggerCopy()}
    >
      <div className="clip-meta">
        <button type="button" className={`row-chk ${sequence > 0 ? "on" : ""}`} onClick={e => { e.stopPropagation(); onToggle(); }}>
          {sequence > 0 ? sequence : <Icon size={12} />}
        </button>
        <span className="trunc">{source}{remote ? ` · ${item.origin_device_name}` : ""}</span>
        {isRichNote && (
          <div className="seg" onClick={e => e.stopPropagation()}>
            <button type="button" className={richMode === "formatted" ? "on" : ""} onClick={() => setRichMode("formatted")}>Rich</button>
            <button type="button" className={richMode === "plain" ? "on" : ""} onClick={() => setRichMode("plain")}>Plain</button>
          </div>
        )}
        <time className="mono">{relative}</time>
        {item.is_pinned && <PinIcon size={12} active aria-label="Pinned" />}
      </div>
      <div className="clip-body">
        {kind === "Text" && <div className="preview-text">{item.preview_text}</div>}
        {kind === "Code" && <CodePreview item={item} />}
        {kind === "Url" && <div className="trunc mono">{domain || item.preview_text}</div>}
        {kind === "Rich" && (richMode === "plain" ? <div>{item.preview_text}</div> : <RichPreview htmlContent={item.html_content} previewText={item.preview_text} />)}
        {kind === "Image" && <ImageThumbnail item={item} />}
        {kind === "File" && <div className="trunc">{trimMiddle(fileName(item), 38)} · {formatSize(item.total_size_bytes)}</div>}
        {kind === "Color" && color && <div className="mono">{color.HEX} · {color.RGB}</div>}
        {actionChips.length > 0 && <EntityActionChips chips={actionChips} actions={actions} />}
      </div>
      <div className="clip-footer" onClick={e => e.stopPropagation()}>
        <div style={{ display: "flex", gap: 4, flexWrap: "wrap" }}>
          <DevEntityBadges entities={entities} now={now} />
        </div>
        <div style={{ display: "flex", gap: 4 }}>
          {kind === "Url" && domain && <button type="button" className="btn xs icon-only" onClick={() => linkOpen(item, actions.notify)}><ExternalLinkIcon size={12} /></button>}
          {kind === "Image" && <button type="button" className="btn xs icon-only" onClick={onOcr}><ScannerIcon size={12} /></button>}
          <button type="button" className="btn xs icon-only" onClick={() => triggerCopy()}><CopyIconMorph copied={copied} size={12} /></button>
          <button type="button" className="btn xs icon-only" onClick={() => actions.pin(item)}><PinIcon size={12} active={item.is_pinned} /></button>
        </div>
      </div>
    </article>
  );
});

export type InspectorStartAction =
  | { seq: number; action: "edit" | "ocr" }
  | "edit"
  | "ocr"
  | null;

export function Inspector({ item, actions, origin, onClose, startAction, onStartActionHandled, nativeClipboard: _nativeClipboard, plugins = [], maskByDefault = false, peers, policy }: {
  item: PasteItemDto; actions: ClipActions; origin?: PeerDto; onClose: () => void;
  startAction: InspectorStartAction; onStartActionHandled?: () => void;
  nativeClipboard: boolean; plugins?: PluginDto[]; maskByDefault?: boolean;
  peers?: readonly PeerDto[]; policy?: ClipboardDownloadPolicyState | null;
}) {
  const kind = kindOf(item);
  const { Icon } = item.otp_info ? SMART_VIEW_MAP.codes : kinds[kind];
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
  const jsonInfo = useMemo(() => (item.otp_info ? null : inspectJsonText(item.preview_text)), [item.otp_info, item.preview_text]);
  const deliveryReceipt = useMemo(() => (peers ? computeDeliveryReceipt(item, peers, policy) : null), [item, peers, policy]);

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
      actions.notify("Couldn't save clip", String(error));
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
      actions.notify("Couldn't update tags", String(error));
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
      setImageError("Couldn't load full-size image. " + String(error));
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
      setOfflineError("Couldn't keep this item offline. " + String(error));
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
      setFileError(String(error));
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
      actions.notify(`Couldn't run ${plugin.name}`, String(error));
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

  return (
    <aside className="detail-pane" aria-label="Clip inspector">
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          <Icon size={15} active aria-hidden="true" />
          <strong style={{ fontSize: 13 }}>Clip Details</strong>
        </div>
        <button type="button" className="btn xs icon-only" onClick={onClose} aria-label="Close details">
          <CloseIcon size={13} />
        </button>
      </div>

      {draft ? (
        <form className="settings-stack" onSubmit={e => { e.preventDefault(); void saveEdit(); }}>
          <textarea className="aether-input mono" rows={6} value={draft.text} onChange={e => setDraft({ ...draft, text: e.target.value })} />
          {item.primary_type === "Html" && (
            <textarea className="aether-input mono" rows={5} value={draft.html} onChange={e => setDraft({ ...draft, html: e.target.value })} />
          )}
          <div style={{ display: "flex", gap: 6 }}>
            <button className="btn sm pri" disabled={saving} type="submit"><CheckIcon size={13} /> Save</button>
            <button type="button" className="btn sm" onClick={() => setDraft(null)}>Cancel</button>
          </div>
        </form>
      ) : (
        <div className="detail-hero-card">
          {item.otp_info ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div style={{ display: "flex", gap: 6, alignItems: "center", justifyContent: "space-between" }}>
                <span className="mono" style={{ fontSize: 20, fontWeight: 700 }}>{formatOtpDisplay(item.otp_info.code, otpMasked)}</span>
                <button type="button" className="btn xs icon-only" onClick={() => setOtpMaskOverride(!otpMasked)}>
                  {otpMasked ? <EyeIcon size={13} /> : <EyeOffIcon size={13} />}
                </button>
              </div>
              <OtpCountdownBadge expiresAtMs={item.expires_at_ms} createdAtMs={item.created_ms} />
            </div>
          ) : kind === "Code" ? (
            <>
              <CodePreview item={item} full wrap={wrap} />
              <label style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 11 }}>
                <input type="checkbox" checked={wrap} onChange={e => setWrap(e.target.checked)} />
                <span>Wrap lines</span>
              </label>
            </>
          ) : kind === "Url" ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {lookup && (
                <button type="button" className="btn sm em" onClick={() => linkOpen(item, actions.notify)}>
                  <GlobeIcon size={13} /> {lookup.hostname} <ExternalLinkIcon size={12} />
                </button>
              )}
              <div className="mono" style={{ fontSize: 11, wordBreak: "break-all" }}>{item.preview_text}</div>
            </div>
          ) : kind === "Rich" ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div className="seg">
                {["Rendered", "Source", "Plain"].map(v => (
                  <button key={v} type="button" className={mode === v ? "on" : ""} onClick={() => setMode(v)}>{v}</button>
                ))}
              </div>
              <div className={mode === "Source" ? "mono" : ""}>
                {mode === "Rendered"
                  ? <RichPreview htmlContent={item.html_content} previewText={item.preview_text} />
                  : mode === "Source"
                    ? item.rich_source ?? item.preview_text
                    : item.preview_text}
              </div>
            </div>
          ) : kind === "Color" && values ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <div style={{ height: 64, borderRadius: 10, background: values.RGB, border: "1px solid var(--rim)" }} />
              {Object.entries(values).map(([label, value]) => (
                <button
                  type="button"
                  key={label}
                  className="btn sm"
                  style={{ justifyContent: "space-between" }}
                  onClick={() => {
                    copyValue(value, actions.notify, `${label} copied`);
                    setCopiedFormat(label);
                    window.clearTimeout(formatTimer.current);
                    formatTimer.current = window.setTimeout(() => setCopiedFormat(null), 1400);
                  }}
                >
                  <span className="caps">{label}</span>
                  <span className="mono">{value}</span>
                  <CopyIconMorph copied={copiedFormat === label} size={12} />
                </button>
              ))}
              {contrast && (
                <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                  <span className="kbd">White {contrast.vsWhite}:1 ({contrast.whiteGrade})</span>
                  <span className="kbd">Dark {contrast.vsBlack}:1 ({contrast.blackGrade})</span>
                </div>
              )}
            </div>
          ) : kind === "Image" ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              {(image || item.thumbnail_data_url) && (
                <img src={image ?? item.thumbnail_data_url ?? undefined} alt="Clipboard preview" style={{ width: "100%", maxHeight: 200, objectFit: "contain", borderRadius: 10 }} />
              )}
              <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                <AvailabilityBadge cached={isCached} keptOffline={isKeptOffline} kind="Image" />
                <button type="button" className="btn sm" disabled={fetching} onClick={() => void showImage()}>
                  <MaximizeIcon size={12} /> {fetching ? "Loading…" : "View Full Size"}
                </button>
                {!isKeptOffline && (
                  <button type="button" className="btn sm" disabled={keepingOffline} onClick={() => void keepOffline()}>
                    <HardDriveIcon size={12} /> Keep Offline
                  </button>
                )}
                <button type="button" className="btn sm" disabled={extracting} onClick={() => void readOcr(false, true)}>
                  <ScannerIcon size={12} /> {extracting ? "Scanning…" : "OCR"}
                </button>
                {hasThoroughOcr && (
                  <button type="button" className="btn sm" disabled={extracting} onClick={() => void readOcr(true, true)}>
                    Thorough OCR
                  </button>
                )}
              </div>
              {imageError && <small style={{ color: "var(--sig-rose)" }}>{imageError}</small>}
              {offlineError && <small style={{ color: "var(--sig-rose)" }}>{offlineError}</small>}
              {ocrError && <small style={{ color: "var(--sig-rose)" }}>{ocrError}</small>}
              {(ocr ?? item.ocr_text) && (
                <div className="mono" style={{ fontSize: 11, padding: 8, borderRadius: 8, background: "var(--surface-well)" }}>
                  {ocr ?? item.ocr_text}
                </div>
              )}
              {viewer && image && <ImageViewer image={image} onClose={() => setViewer(false)} />}
            </div>
          ) : kind === "File" ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <AvailabilityBadge cached={isCached} keptOffline={isKeptOffline} kind="File" />
              <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                <button type="button" className="btn sm" disabled={fileAction !== null} onClick={() => void useFile("open")}>
                  <FolderIcon size={12} /> Open
                </button>
                <button type="button" className="btn sm" disabled={fileAction !== null} onClick={() => void useFile("download")}>
                  <DownloadIcon size={12} /> Download
                </button>
                {!isKeptOffline && (
                  <button type="button" className="btn sm" disabled={keepingOffline} onClick={() => void keepOffline()}>
                    <HardDriveIcon size={12} /> Keep Offline
                  </button>
                )}
              </div>
              {fileError && <small style={{ color: "var(--sig-rose)" }}>{fileError}</small>}
              {downloaded && (
                <button type="button" className="btn xs" onClick={() => void api.revealPath(downloaded)}>Show in folder</button>
              )}
            </div>
          ) : (
            <div style={{ fontSize: 12.5, lineHeight: 1.5, whiteSpace: "pre-wrap" }}>{item.preview_text}</div>
          )}
        </div>
      )}

      {actionChips.length > 0 && <EntityActionChips chips={actionChips} actions={actions} />}

      {decodedJwt && (
        <div className="detail-hero-card">
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
            <strong style={{ fontSize: 11.5 }}>Decoded JWT ({decodedJwt.alg || "JWT"})</strong>
            <span className={`btn xs ${decodedJwt.expired ? "rose" : "em"}`}>{decodedJwt.expired ? "Expired" : "Active"}</span>
          </div>
          {decodedJwt.claims && (
            <pre className="mono" style={{ fontSize: 10.5, overflowX: "auto" }}>{JSON.stringify(decodedJwt.claims, null, 2)}</pre>
          )}
        </div>
      )}

      {jsonInfo && (
        <div className="detail-hero-card">
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
            <strong style={{ fontSize: 11.5 }}>{jsonInfo.summary}</strong>
            <div className="seg">
              <button type="button" className={jsonPretty ? "on" : ""} onClick={() => setJsonPretty(true)}>Pretty</button>
              <button type="button" className={!jsonPretty ? "on" : ""} onClick={() => setJsonPretty(false)}>Minify</button>
            </div>
          </div>
          <pre className="mono" style={{ fontSize: 10.5, overflowX: "auto" }}>{jsonPretty ? jsonInfo.formatted : jsonInfo.minified}</pre>
        </div>
      )}

      <div className="meta-table">
        <div className="meta-row"><span className="meta-k">Source</span><span className="meta-v">{item.source_app_name || "Clipboard"}</span></div>
        <div className="meta-row"><span className="meta-k">Device</span><span className="meta-v">{item.origin_device_name} {origin && !origin.is_self && <Transport peer={origin} />}</span></div>
        <div className="meta-row"><span className="meta-k">Size</span><span className="meta-v mono">{formatSize(item.total_size_bytes)}</span></div>
        {deliveryReceipt && (
          <div className="meta-row">
            <span className="meta-k">Delivery</span>
            <span className="meta-v" style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
              <DeliveryReceiptBadge receipt={deliveryReceipt} />
              <span>{deliveryReceipt.summaryText}</span>
            </span>
          </div>
        )}
      </div>

      {matchingPlugins.length > 0 && (
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
            {matchingPlugins.map(plugin => (
              <button key={plugin.id} type="button" className="btn xs" disabled={runningPlugin !== null} onClick={() => void runPlugin(plugin)}>
                <PlugIcon size={12} /> {runningPlugin === plugin.id ? `Running ${plugin.name}…` : plugin.name}
              </button>
            ))}
          </div>
          {pluginOutput && <div className="mono" style={{ fontSize: 10.5 }}>{pluginOutput.name}: {pluginOutput.result}</div>}
        </div>
      )}

      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 5, flexWrap: "wrap" }}>
          <TagIcon size={12} />
          {item.tags.map(v => (
            <button key={v} type="button" className="btn xs" disabled={tagBusy} onClick={() => void saveTags(item.tags.filter(t => t !== v))}>
              {v} <CloseIcon size={10} />
            </button>
          ))}
        </div>
        <form
          style={{ display: "flex", gap: 5 }}
          onSubmit={e => {
            e.preventDefault();
            const t = tag.trim();
            if (!t) return;
            if (item.tags.includes(t)) {
              setTagHint(`Tag "${t}" already added.`);
              return;
            }
            void saveTags([...item.tags, t]);
          }}
        >
          <input className="aether-input" placeholder="Add a tag…" maxLength={40} value={tag} onChange={e => { setTag(e.target.value); if (tagHint) setTagHint(""); }} />
          <button type="submit" className="btn xs" disabled={tagBusy || !tag.trim()}><PlusIcon size={12} /></button>
        </form>
        {tagHint && <small>{tagHint}</small>}
      </div>

      <div className="detail-actions">
        <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
          <button type="button" className="btn pri" onClick={handleCopyMain}>
            <CopyIconMorph copied={copiedMain} size={13} /> {copiedMain ? "Copied" : "Copy"}
          </button>
          {editable && !draft && (
            <button type="button" className="btn" onClick={() => setDraft({ text: item.preview_text, html: item.html_content ?? "" })}>
              <EditIcon size={13} /> Edit
            </button>
          )}
        </div>
        <div style={{ display: "flex", gap: 5 }}>
          <button type="button" className="btn sm icon-only" onClick={() => actions.pin(item)} aria-label="Pin"><PinIcon size={13} active={item.is_pinned} /></button>
          <button type="button" className="btn sm rose icon-only" onClick={() => actions.remove([item])} aria-label="Delete"><TrashIcon size={13} /></button>
        </div>
      </div>
    </aside>
  );
}
