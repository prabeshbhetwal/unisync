import {
  memo,
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
  type MouseEvent,
} from "react";
import {
  ChevronDown,
  CircleDot,
  ExternalLink,
  Eye,
  EyeOff,
  Image as ImageIcon,
  Laptop,
  Mail,
  Monitor,
  Package,
  PanelRight,
  Phone,
  Pin,
  Smartphone,
  Trash2,
  X,
} from "lucide-react";
import { api } from "./api";
import {
  CodePreview,
  colorContrast,
  copyValue,
  formatSize,
  kindOf,
  kinds,
  RichPreview,
  timeAgo,
  type ClipActions,
} from "./clips";
import {
  computeDeliveryReceipt,
  DeliveryReceiptBadge,
  type DeliveryReceiptSummary,
} from "./receipts";
import {
  computeOtpCountdown,
  contextualActionsFor,
  formatOtpDisplay,
  inspectJsonText,
  otpChannelLabel,
  parseJwtEntity,
  smartLensOf,
  SMART_VIEW_MAP,
  type ContextualActionChip,
} from "./smart";
import {
  getSmartActionSpec,
  stripTrackingParams,
  type SmartActionId,
  type SmartActionSpec,
} from "./smart-actions";
import type {
  ClipboardDownloadPolicyState,
  PasteItemDto,
  PeerDto,
} from "./types";

function fileNameOf(item: PasteItemDto): string {
  return item.file_name || item.file_entries[0]?.relative_path || "File";
}

function imageDims(item: PasteItemDto): string {
  return [
    item.image_width && item.image_height ? `${item.image_width} × ${item.image_height}` : null,
    formatSize(item.total_size_bytes),
    item.mime_type?.split("/")[1]?.toUpperCase(),
  ]
    .filter(Boolean)
    .join(" · ");
}

/** Formats a single crisp title for the collapsed Zero-Eye-Travel stream row. */
export function inlineRowTitle(item: PasteItemDto, maskedOtp: boolean): string {
  if (item.otp_info) {
    const code = formatOtpDisplay(item.otp_info.code, maskedOtp);
    const service = item.otp_info.service_name || item.otp_info.domain_hint || "2FA Code";
    return `${code} · ${service}`;
  }
  const kind = kindOf(item);
  if (kind === "Color" && item.color_info) {
    return `${item.color_info.hex.toUpperCase()} · Color`;
  }
  if (kind === "File") {
    const base = fileNameOf(item);
    return item.file_entries.length > 1
      ? `${base} (+${item.file_entries.length - 1})`
      : base;
  }
  if (kind === "Image") {
    const fmt = item.mime_type?.split("/")[1]?.toLowerCase() || "png";
    const dims =
      item.image_width && item.image_height ? `${item.image_width}×${item.image_height}` : null;
    return dims ? `image.${fmt} · ${dims}` : `Image · ${formatSize(item.total_size_bytes)}`;
  }
  if (kind === "Url") {
    const trimmed = item.preview_text.trim();
    try {
      const parsed = new URL(trimmed);
      const pathAndQuery = `${parsed.pathname === "/" ? "" : parsed.pathname}${parsed.search}`;
      return `${parsed.hostname}${pathAndQuery}`;
    } catch {
      return trimmed.slice(0, 96);
    }
  }
  if (kind === "Code") {
    const firstLine =
      item.preview_text
        .split(/\r?\n/)
        .map(line => line.trim())
        .find(Boolean) || item.preview_text.trim();
    const lang = item.code_language ? `${item.code_language} · ` : "";
    return `${lang}${firstLine}`.slice(0, 96);
  }
  const compact = item.preview_text.replace(/\s+/g, " ").trim();
  return compact.slice(0, 96) || "Untitled clip";
}

function originRouteLabel(item: PasteItemDto, peers: readonly PeerDto[], selfId: string): string {
  if (item.origin_device_id === selfId) return `This device · ${formatSize(item.total_size_bytes)}`;
  const peer = peers.find(p => p.device_id === item.origin_device_id);
  const tier =
    peer?.transport_tier === "Lan"
      ? "Direct LAN"
      : peer?.transport_tier === "MeshVpn"
        ? "Mesh VPN"
        : peer?.transport_tier === "P2pIroh"
          ? "Peer Mesh"
          : peer?.transport_tier === "OfflineRelay"
            ? "E2EE Relay"
            : "Circle Sync";
  return `${tier} · ${formatSize(item.total_size_bytes)}`;
}

/** Isolated 1-second OTP countdown readout for collapsed rows so ticks never re-render the list. */
function InlineOtpTime({
  expiresAtMs,
  createdAtMs,
  initialNow,
}: {
  expiresAtMs: number | null | undefined;
  createdAtMs?: number | null;
  initialNow: number;
}) {
  const [tickNow, setTickNow] = useState(initialNow);
  useEffect(() => {
    if (!expiresAtMs) return;
    const timer = window.setInterval(() => setTickNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [expiresAtMs]);
  const state = computeOtpCountdown(expiresAtMs, tickNow, createdAtMs);
  return (
    <span className={"row-t live-otp" + (state.urgent || state.expired ? " is-urgent" : "")}>
      {state.shortLabel}
    </span>
  );
}

/** Live radial countdown SVG ring + OTP display inside an expanded inline OTP accordion. */
function InlineOtpPreview({
  item,
  masked,
  onToggleMask,
  initialNow,
}: {
  item: PasteItemDto;
  masked: boolean;
  onToggleMask: () => void;
  initialNow: number;
}) {
  const [tickNow, setTickNow] = useState(initialNow);
  useEffect(() => {
    if (!item.expires_at_ms) return;
    const timer = window.setInterval(() => setTickNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [item.expires_at_ms]);

  const otp = item.otp_info!;
  const state = computeOtpCountdown(item.expires_at_ms, tickNow, item.created_ms);
  const radius = 10;
  const circumference = 2 * Math.PI * radius;
  const dashOffset = circumference * (1 - state.progress);
  const service = otp.service_name || otp.domain_hint || "Verification code";

  return (
    <div className="inline-preview">
      <div className="inline-otp-box">
        <svg width="26" height="26" viewBox="0 0 24 24" aria-hidden="true">
          <circle
            cx="12"
            cy="12"
            r={radius}
            fill="none"
            stroke="var(--us-border-subtle)"
            strokeWidth="2"
          />
          <circle
            cx="12"
            cy="12"
            r={radius}
            fill="none"
            stroke={state.urgent || state.expired ? "var(--us-status-danger-fg)" : "var(--us-status-success-fg)"}
            strokeWidth="2"
            strokeDasharray={circumference.toFixed(2)}
            strokeDashoffset={dashOffset.toFixed(2)}
            strokeLinecap="round"
            transform="rotate(-90 12 12)"
            className="inline-otp-ring"
          />
        </svg>
        <div>
          <div className="inline-otp-num" dir="ltr">
            {formatOtpDisplay(otp.code, masked)}
          </div>
          <div className="inline-sub">
            {service} · {otpChannelLabel(otp.channel)} · {state.expired ? "Expired" : `Expires in ${state.shortLabel}`}
          </div>
        </div>
        <button
          type="button"
          className="icon-button"
          aria-label={masked ? "Reveal verification code" : "Mask verification code"}
          title={masked ? "Reveal code" : "Mask code"}
          onClick={event => {
            event.stopPropagation();
            onToggleMask();
          }}
        >
          {masked ? <Eye size={14} /> : <EyeOff size={14} />}
        </button>
      </div>
    </div>
  );
}

function InlineImageThumb({ item, expanded }: { item: PasteItemDto; expanded: boolean }) {
  const [loaded, setLoaded] = useState<string | null>(null);
  useEffect(() => {
    if (!expanded || loaded || item.thumbnail_data_url || !item.blob_cached_locally) return;
    let active = true;
    void api.getImage(item.id, true).then(
      src => {
        if (active) setLoaded(src);
      },
      () => {},
    );
    return () => {
      active = false;
    };
  }, [expanded, item.blob_cached_locally, item.id, item.thumbnail_data_url, loaded]);

  const src = item.thumbnail_data_url || loaded;
  return (
    <div className="inline-art-thumb checker">
      {src ? (
        <img src={src} alt="Clipboard image preview" />
      ) : (
        <div className="inline-art-placeholder" aria-hidden="true">
          <ImageIcon size={20} />
        </div>
      )}
    </div>
  );
}

function EntityIcon({ kind }: { kind: ContextualActionChip["kind"] }) {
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

export interface InlineStreamRowProps {
  item: PasteItemDto;
  selfId: string;
  peers: readonly PeerDto[];
  policy?: ClipboardDownloadPolicyState | null;
  active: boolean;
  expanded: boolean;
  sequence: number;
  fresh: boolean;
  promoted?: boolean;
  now: number;
  dragItems: PasteItemDto[];
  actions: ClipActions;
  maskByDefault?: boolean;
  nativeClipboard?: boolean;
  onSelect: (event: MouseEvent<HTMLElement>) => void;
  onToggleExpand: () => void;
  onToggleSelect: () => void;
  onOpenInspector: (action?: "edit" | "ocr") => void;
  onOpenReceipt?: (
    item: PasteItemDto,
    receipt: DeliveryReceiptSummary,
    anchor: HTMLButtonElement,
  ) => void;
}

/**
 * Zero-Eye-Travel Single-Stream Inline Accordion Row (DESIGN.md §9.1).
 * - Collapsed: crisp glyph + full-width title + quiet source + hover/focus 0px-travel quick action + tabular time + 12px circular receipt + chevron.
 * - Expanded: hides duplicate quick-action pill on header and smoothly opens recessed inline preview + dynamic action chips + clickable receipt metadata strip.
 */
export const InlineStreamRow = memo(function InlineStreamRow({
  item,
  selfId,
  peers,
  policy,
  active,
  expanded,
  sequence,
  fresh,
  promoted = false,
  now,
  dragItems,
  actions,
  maskByDefault = false,
  nativeClipboard = true,
  onSelect,
  onToggleExpand,
  onToggleSelect,
  onOpenInspector,
  onOpenReceipt,
}: InlineStreamRowProps) {
  const kind = kindOf(item);
  const lens = smartLensOf(item);
  const { Icon, tint } = item.otp_info ? SMART_VIEW_MAP.codes : kinds[kind];
  const remote = item.origin_device_id !== selfId;
  const sourceApp = item.source_app_name || "Clipboard";
  const sourceLabel = remote ? `${item.origin_device_name} · ${sourceApp}` : sourceApp;
  const canDrag = kind !== "File" && kind !== "Image" && !item.otp_info;

  const [hasBeenExpanded, setHasBeenExpanded] = useState(expanded);
  const [colorFmtIdx, setColorFmtIdx] = useState(0);
  const [ocrText, setOcrText] = useState<string | null>(item.ocr_text);
  const [ocrBusy, setOcrBusy] = useState(false);
  const [jwtDecoded, setJwtDecoded] = useState(false);
  const [jsonPretty, setJsonPretty] = useState(true);
  const [richMode, setRichMode] = useState<"formatted" | "plain">("formatted");
  const [otpMaskOverride, setOtpMaskOverride] = useState<boolean | null>(null);
  const [fileBusyVerb, setFileBusyVerb] = useState<string | null>(null);
  const [fileProgress, setFileProgress] = useState<number>(0);

  useEffect(() => {
    if (expanded && !hasBeenExpanded) setHasBeenExpanded(true);
  }, [expanded, hasBeenExpanded]);

  useEffect(() => {
    if (item.ocr_text && item.ocr_text !== ocrText) setOcrText(item.ocr_text);
  }, [item.ocr_text, ocrText]);

  const otpMasked = otpMaskOverride ?? maskByDefault;

  const receipt = useMemo(
    () => computeDeliveryReceipt(item, peers, policy),
    [item, peers, policy],
  );

  const spec: SmartActionSpec = useMemo(
    () =>
      getSmartActionSpec(item, {
        policy,
        colorFmtIndex: colorFmtIdx,
        ocrExtracted: Boolean(ocrText || item.ocr_text),
        jwtDecoded,
        jsonPretty,
        nativeClipboard,
      }),
    [item, policy, colorFmtIdx, ocrText, jwtDecoded, jsonPretty, nativeClipboard],
  );

  const title = useMemo(() => inlineRowTitle(item, otpMasked), [item, otpMasked]);
  const colorContrastInfo = useMemo(
    () => (item.color_info ? colorContrast(item.color_info) : null),
    [item.color_info],
  );
  const jwtInfo = useMemo(() => {
    const ent = (item.detected_entities ?? []).find(e => e.kind === "jwt");
    return ent ? parseJwtEntity(ent, now) : null;
  }, [item.detected_entities, now]);
  const jsonInfo = useMemo(
    () => (item.otp_info ? null : inspectJsonText(item.preview_text)),
    [item.otp_info, item.preview_text],
  );
  const contactChips = useMemo(() => contextualActionsFor(item), [item]);
  const cleanUrlInfo = useMemo(
    () => (kind === "Url" ? stripTrackingParams(item.preview_text) : null),
    [kind, item.preview_text],
  );

  async function runSmartAction(actionId: SmartActionId) {
    switch (actionId) {
      case "file-download":
      case "file-open": {
        const mode = actionId === "file-open" ? "open" : "download";
        setFileBusyVerb(
          mode === "open"
            ? item.blob_cached_locally
              ? "Opening file…"
              : "Retrieving and opening…"
            : "Downloading over Circle…",
        );
        setFileProgress(0.42);
        try {
          const savedPath = await api.fileItemAction(item.id, mode);
          setFileProgress(1);
          actions.refresh();
          actions.notify(
            mode === "open" ? `Opened ${fileNameOf(item)}` : `Downloaded ${fileNameOf(item)}`,
            savedPath || undefined,
          );
        } catch (error) {
          setFileProgress(0);
          actions.notify(`Couldn’t ${mode} file`, String(error));
        } finally {
          setFileBusyVerb(null);
        }
        return;
      }
      case "file-keep":
      case "img-keep": {
        setFileBusyVerb("Downloading & pinning offline…");
        setFileProgress(0.5);
        try {
          const updated = await api.keepClipboardItemOffline(item.id);
          setFileProgress(1);
          if (updated) actions.patchItem?.(updated);
          actions.refresh();
          actions.notify("Kept offline on this device");
        } catch (error) {
          setFileProgress(0);
          actions.notify("Couldn’t keep offline", String(error));
        } finally {
          setFileBusyVerb(null);
        }
        return;
      }
      case "file-raise-limit": {
        if (!spec.raiseLimitBytes) return;
        setFileBusyVerb(`Raising auto-sync limit to ${spec.raiseLimitLabel}…`);
        setFileProgress(0.5);
        try {
          await api.setClipboardDownloadPolicy(
            { mode: "size_limit", limit_bytes: spec.raiseLimitBytes },
            Boolean(policy?.uses_shared),
          );
          await api.fileItemAction(item.id, "download");
          setFileProgress(1);
          actions.refresh();
          actions.notify(`Auto-sync limit raised to ${spec.raiseLimitLabel}`);
        } catch (error) {
          setFileProgress(0);
          actions.notify("Couldn’t raise limit", String(error));
        } finally {
          setFileBusyVerb(null);
        }
        return;
      }
      case "file-copy":
      case "img-copy":
      case "code-paste":
      case "rich-copy":
      case "text-copy": {
        actions.copy(item, false, false);
        return;
      }
      case "text-paste": {
        actions.copy(item, false, true);
        return;
      }
      case "code-plain":
      case "rich-plain": {
        actions.copy(item, true, false);
        return;
      }
      case "code-md": {
        const fence = item.code_language?.trim() || "";
        const md = `\`\`\`${fence}\n${item.preview_text}\n\`\`\``;
        copyValue(md, actions.notify, "Copied Markdown code block", {
          itemId: item.id,
          onPromoted: actions.promoteItem,
          refresh: actions.refresh,
        });
        return;
      }
      case "otp-burn": {
        if (nativeClipboard && actions.pasteOtp) {
          actions.pasteOtp(item);
        } else if (actions.copyOtp) {
          actions.copyOtp(item);
        } else {
          actions.copy(item, true, false);
        }
        actions.burnOtp?.(item);
        return;
      }
      case "otp-copy": {
        if (actions.copyOtp) actions.copyOtp(item);
        else actions.copy(item, true, false);
        return;
      }
      case "otp-dismiss": {
        actions.dismissOtp?.(item, false);
        return;
      }
      case "color-hex":
      case "color-oklch":
      case "color-rgb":
      case "color-css":
      case "color-copy": {
        if (!spec.colorFormats) return;
        const nextIdx =
          actionId === "color-hex"
            ? 0
            : actionId === "color-oklch"
              ? 1
              : actionId === "color-rgb"
                ? 2
                : actionId === "color-css"
                  ? 3
                  : colorFmtIdx;
        setColorFmtIdx(nextIdx);
        const value = spec.colorFormats.ordered[nextIdx];
        copyValue(value, actions.notify, `Copied ${value}`, {
          itemId: item.id,
          onPromoted: actions.promoteItem,
          refresh: actions.refresh,
        });
        return;
      }
      case "img-ocr": {
        const existing = ocrText || item.ocr_text;
        if (existing) {
          copyValue(existing, actions.notify, "Copied OCR text");
          return;
        }
        if (ocrBusy) return;
        setOcrBusy(true);
        try {
          const result = await api.runOcr(item.id, false);
          setOcrText(result || "");
          actions.refresh();
          actions.notify(
            result ? "Extracted text via native OS OCR" : "No text found in image",
          );
        } catch (error) {
          actions.notify("Couldn’t extract text", String(error));
        } finally {
          setOcrBusy(false);
        }
        return;
      }
      case "img-view": {
        onOpenInspector();
        return;
      }
      case "url-clean": {
        const target = spec.cleanUrl?.cleanUrl ?? item.preview_text.trim();
        const label = spec.cleanUrl?.changed
          ? `Copied clean URL (stripped ?${spec.cleanUrl.removedParams[0]}=)`
          : "Copied URL";
        copyValue(target, actions.notify, label, {
          itemId: item.id,
          onPromoted: actions.promoteItem,
          refresh: actions.refresh,
        });
        return;
      }
      case "url-raw": {
        copyValue(item.preview_text.trim(), actions.notify, "Copied original URL");
        return;
      }
      case "url-open": {
        void api.openLink(item.id).catch(err => actions.notify("Couldn’t open link", String(err)));
        return;
      }
      case "url-md": {
        const clean = spec.cleanUrl?.cleanUrl ?? item.preview_text.trim();
        const label = item.url_title || spec.cleanUrl?.hostname || clean;
        copyValue(`[${label}](${clean})`, actions.notify, "Copied Markdown link");
        return;
      }
      case "jwt-decode": {
        if (!jwtDecoded) {
          setJwtDecoded(true);
          if (!expanded) onToggleExpand();
          actions.notify("Decoded JWT locally (zero network)");
          return;
        }
        if (jwtInfo?.claims) {
          copyValue(
            JSON.stringify(jwtInfo.claims, null, 2),
            actions.notify,
            "Copied JWT claims JSON",
          );
        }
        return;
      }
      case "jwt-copy": {
        copyValue(item.preview_text, actions.notify, "Copied raw JWT");
        return;
      }
      case "json-pretty": {
        setJsonPretty(true);
        if (jsonInfo) {
          copyValue(jsonInfo.formatted, actions.notify, "Copied prettified JSON");
        }
        return;
      }
      case "json-minify": {
        setJsonPretty(false);
        if (jsonInfo) {
          copyValue(jsonInfo.minified, actions.notify, "Copied minified JSON");
        }
        return;
      }
      case "contact-action": {
        const first = contactChips[0];
        if (first) {
          if (actions.openActionUrl) actions.openActionUrl(first.actionUrl);
          else void api.openActionUrl(first.actionUrl).catch(err => actions.notify("Couldn’t open action", String(err)));
        }
        return;
      }
      case "edit-item": {
        onOpenInspector("edit");
        return;
      }
      case "open-inspector": {
        onOpenInspector();
        return;
      }
    }
  }

  function startDrag(event: DragEvent<HTMLElement>) {
    if (!canDrag) {
      event.preventDefault();
      return;
    }
    const clips = dragItems.length ? dragItems : [item];
    event.dataTransfer.effectAllowed = "copy";
    event.dataTransfer.setData(
      "text/plain",
      clips.map(clip => (clip.primary_type === "File" ? fileNameOf(clip) : clip.preview_text)).join("\n"),
    );
    if (clips.length === 1 && item.html_content && richMode === "formatted") {
      event.dataTransfer.setData("text/html", item.html_content);
    }
    if (clips.length === 1 && kind === "Url") {
      event.dataTransfer.setData("text/uri-list", item.preview_text.trim());
    }
  }

  const rowAriaLabel = `${kind} from ${sourceApp} on ${item.origin_device_name}. ${title}${item.is_pinned ? ". Pinned." : "."}`;

  return (
    <article
      id={"clip-" + item.id}
      className={[
        "clip-item",
        active && "is-focused",
        expanded && "is-expanded",
        sequence > 0 && "is-checked",
        fresh && "is-fresh",
      ]
        .filter(Boolean)
        .join(" ")}
      data-id={item.id}
      data-kind={item.otp_info ? "Otp" : kind}
      data-smart-lens={lens}
      data-focused={active ? "true" : "false"}
      data-expanded={expanded ? "true" : "false"}
      data-over={receipt.isOverLimit ? "true" : "false"}
      draggable={canDrag}
      onDragStart={startDrag}
    >
      <div
        className="clip-head"
        onClick={event => {
          const target = event.target as HTMLElement;
          if (
            target.closest(".tick-circle") ||
            target.closest(".row-quick-act") ||
            target.closest(".inline-glyph-check")
          ) {
            return;
          }
          onSelect(event);
          if (!event.shiftKey && !event.ctrlKey && !event.metaKey) {
            onToggleExpand();
          }
        }}
      >
        <button
          type="button"
          className="clip-card-hit"
          tabIndex={active ? 0 : -1}
          aria-label={rowAriaLabel}
          aria-expanded={expanded}
          onClick={event => {
            event.stopPropagation();
            onSelect(event);
            if (!event.shiftKey && !event.ctrlKey && !event.metaKey) {
              onToggleExpand();
            }
          }}
          onDoubleClick={event => {
            event.stopPropagation();
            void runSmartAction(spec.primaryAction);
          }}
        />
        <span className="row-l">
          <label
            className="inline-glyph-check"
            title="Select for sequential paste"
            onClick={event => event.stopPropagation()}
          >
            <input
              type="checkbox"
              checked={sequence > 0}
              onChange={onToggleSelect}
              aria-label={`Select ${kind.toLowerCase()} clip`}
            />
            <span className="inline-glyph-slot" aria-hidden="true">
              {sequence > 0 ? (
                <span className="inline-seq-badge">{sequence}</span>
              ) : kind === "Color" && item.color_info ? (
                <span
                  className="color-dot"
                  style={{ background: item.color_info.hex }}
                />
              ) : (
                <Icon size={14} className={"type-" + tint} />
              )}
            </span>
          </label>
          <span className="row-title">{title}</span>
          <span className="row-src" title={sourceLabel}>
            {sourceLabel}
          </span>
          {item.is_pinned && (
            <Pin size={11} className="inline-pin-mark" aria-label="Pinned" />
          )}
        </span>

        <span className="row-r">
          {!expanded && (
            <button
              type="button"
              className="row-quick-act"
              data-qact={spec.primaryAction}
              onClick={event => {
                event.stopPropagation();
                void runSmartAction(spec.primaryAction);
              }}
            >
              {ocrBusy ? "OCR…" : spec.shortLabel}
            </button>
          )}
          {item.otp_info ? (
            <InlineOtpTime
              expiresAtMs={item.expires_at_ms}
              createdAtMs={item.created_ms}
              initialNow={now}
            />
          ) : (
            <time
              className="row-t"
              dateTime={new Date(item.updated_ms).toISOString()}
            >
              {timeAgo(item.updated_ms, now)}
            </time>
          )}
          <DeliveryReceiptBadge
            receipt={receipt}
            fresh={fresh}
            promoted={promoted}
            onClick={anchor => onOpenReceipt?.(item, receipt, anchor)}
          />
          <span className="row-chev" aria-hidden="true">
            <ChevronDown size={13} />
          </span>
        </span>
      </div>

      <div className="acc-wrap" aria-hidden={!expanded}>
        <div className="acc-inner">
          {(expanded || hasBeenExpanded) && (
            <div className="acc-body">
              {/* Type-specific rich inline preview */}
              {spec.kind === "color" && item.color_info && spec.colorFormats && (
                <div className="inline-preview">
                  <div className="inline-swatch-box">
                    <button
                      type="button"
                      className="swatch-pill checker"
                      title="Click to cycle color format and copy"
                      onClick={event => {
                        event.stopPropagation();
                        const next = (colorFmtIdx + 1) % 4;
                        setColorFmtIdx(next);
                        const val = spec.colorFormats!.ordered[next];
                        copyValue(val, actions.notify, `Copied ${val}`);
                      }}
                    >
                      <span style={{ background: spec.colorFormats.rgb }} />
                    </button>
                    <div>
                      <div className="inline-title-mono">
                        {spec.colorFormats.ordered[colorFmtIdx]}
                      </div>
                      {colorContrastInfo && (
                        <div className="inline-sub">
                          Contrast {colorContrastInfo.vsWhite}:1 {colorContrastInfo.whiteGrade} on white ·{" "}
                          {colorContrastInfo.vsBlack}:1 {colorContrastInfo.blackGrade} on obsidian
                        </div>
                      )}
                    </div>
                  </div>
                </div>
              )}

              {spec.kind === "otp" && item.otp_info && (
                <InlineOtpPreview
                  item={item}
                  masked={otpMasked}
                  onToggleMask={() => setOtpMaskOverride(!otpMasked)}
                  initialNow={now}
                />
              )}

              {spec.kind === "image" && (
                <div className="inline-art-row">
                  <InlineImageThumb item={item} expanded={expanded} />
                  <div className="inline-art-meta">
                    <div className="inline-art-name">{imageDims(item)}</div>
                    {ocrText || item.ocr_text ? (
                      <div className="inline-ocr-out">
                        <span className="single-line">
                          OCR: &ldquo;{(ocrText || item.ocr_text || "").replace(/\s+/g, " ").slice(0, 120)}&rdquo;
                        </span>
                        <span className="inline-ocr-ready">Ready</span>
                      </div>
                    ) : (
                      <div className="inline-sub">
                        {ocrBusy
                          ? "Extracting text locally via native OS OCR…"
                          : item.blob_cached_locally
                            ? "Native OS OCR ready · Zero network"
                            : "Available on demand · Click Extract OCR or Copy"}
                      </div>
                    )}
                  </div>
                </div>
              )}

              {spec.kind === "code" && <CodePreview item={item} />}

              {spec.kind === "file" && (
                <div className="inline-file-row">
                  <div className="inline-file-status">
                    <span>
                      {fileBusyVerb ||
                        (item.kept_offline
                          ? "Kept offline on this device · Ready anytime"
                          : item.blob_cached_locally
                            ? "Cached locally · Ready to open or save"
                            : receipt.exceedsPolicyBytes && receipt.limitLabel
                              ? `Metadata synced · Held above ${receipt.limitLabel} auto-sync limit`
                              : "Metadata synced · Available on demand")}
                    </span>
                    <span className="mono">{formatSize(item.total_size_bytes)}</span>
                  </div>
                  {(fileBusyVerb || fileProgress > 0) && (
                    <div className="pull-track active">
                      <div
                        className="pull-fill"
                        style={{ transform: `scaleX(${fileProgress})` }}
                      />
                    </div>
                  )}
                </div>
              )}

              {spec.kind === "url" && cleanUrlInfo && (
                <div className="inline-url-preview">
                  <div className="inline-sub">
                    {cleanUrlInfo.changed ? (
                      <>
                        Clean target:{" "}
                        <strong className="inline-url-clean">{cleanUrlInfo.cleanUrl}</strong>{" "}
                        <span className="inline-url-strip">
                          (strips ?{cleanUrlInfo.removedParams.join(", ")})
                        </span>
                      </>
                    ) : (
                      <>
                        Target: <strong className="inline-url-clean">{cleanUrlInfo.cleanUrl}</strong>
                      </>
                    )}
                  </div>
                  {item.url_title && <div className="inline-url-title">{item.url_title}</div>}
                </div>
              )}

              {spec.kind === "jwt" && (
                <div className="inline-code">
                  {jwtDecoded && jwtInfo
                    ? JSON.stringify(
                        {
                          alg: jwtInfo.alg,
                          sub: jwtInfo.sub,
                          iss: jwtInfo.iss,
                          status: jwtInfo.exp
                            ? jwtInfo.expired
                              ? "expired"
                              : "valid"
                            : "no-exp",
                          claims: jwtInfo.claims,
                        },
                        null,
                        2,
                      )
                    : item.preview_text}
                </div>
              )}

              {spec.kind === "json" && jsonInfo && (
                <div className="stack">
                  <div className="inline-sub">{jsonInfo.summary}</div>
                  <pre className="inline-code">
                    {jsonPretty ? jsonInfo.formatted : jsonInfo.minified}
                  </pre>
                </div>
              )}

              {spec.kind === "rich" && (
                <div className="stack">
                  <div className="inline-rich-bar">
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
                  </div>
                  <div className="inline-text-preview">
                    {richMode === "formatted" ? (
                      <RichPreview
                        htmlContent={item.html_content}
                        previewText={item.preview_text}
                      />
                    ) : (
                      item.preview_text
                    )}
                  </div>
                </div>
              )}

              {(spec.kind === "text" || spec.kind === "contact") && (
                <div className="stack">
                  <div className="inline-text-preview">{item.preview_text}</div>
                  {contactChips.length > 0 && (
                    <div className="entity-chips" onClick={event => event.stopPropagation()}>
                      {contactChips.map(chip => (
                        <button
                          key={chip.key}
                          type="button"
                          className="entity-chip"
                          title={`${chip.verb}: ${chip.detail}`}
                          onClick={() => {
                            if (actions.openActionUrl) actions.openActionUrl(chip.actionUrl);
                            else void api.openActionUrl(chip.actionUrl).catch(err => actions.notify("Couldn’t open action", String(err)));
                          }}
                        >
                          <EntityIcon kind={chip.kind} />
                          <span>{chip.verb}</span>
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              )}

              {/* Dynamic content-aware inline action chips */}
              <div
                className="inline-actions"
                onClick={event => event.stopPropagation()}
              >
                {spec.chips.map(chip => (
                  <button
                    key={chip.id}
                    type="button"
                    className={[
                      "chip-act",
                      chip.primary && "primary",
                      chip.active && "active-fmt",
                      chip.danger && "danger-chip",
                    ]
                      .filter(Boolean)
                      .join(" ")}
                    onClick={() => void runSmartAction(chip.id)}
                  >
                    {chip.label}
                  </button>
                ))}
                <span className="inline-actions-spacer" aria-hidden="true" />
                <button
                  type="button"
                  className="chip-act ghost-chip"
                  title={item.is_pinned ? "Unpin (P)" : "Pin (P)"}
                  onClick={() => actions.pin(item)}
                >
                  <Pin size={11} aria-hidden="true" />
                  {item.is_pinned ? "Unpin" : "Pin"}
                </button>
                <button
                  type="button"
                  className="chip-act ghost-chip"
                  title="Open full inspector drawer"
                  onClick={() => onOpenInspector()}
                >
                  <PanelRight size={11} aria-hidden="true" />
                  Details
                </button>
                <button
                  type="button"
                  className="chip-act ghost-chip danger-chip"
                  title="Remove with 60s undo (Del)"
                  onClick={() => actions.remove([item])}
                >
                  <Trash2 size={11} aria-hidden="true" />
                </button>
              </div>

              {/* Single-line clickable metadata & delivery receipt summary */}
              <div
                className="inline-meta"
                onClick={event => event.stopPropagation()}
              >
                <button
                  type="button"
                  className="meta-receipt-btn"
                  onClick={event => onOpenReceipt?.(item, receipt, event.currentTarget)}
                >
                  {receipt.summaryText}
                </button>
                <span>{originRouteLabel(item, peers, selfId)}</span>
              </div>
            </div>
          )}
        </div>
      </div>
    </article>
  );
});

function PeerGlyph({ platform }: { platform: string }) {
  const lower = platform.toLowerCase();
  if (lower.includes("ios") || lower.includes("android") || lower.includes("phone")) {
    return <Smartphone size={13} aria-hidden="true" />;
  }
  if (lower.includes("win") || lower.includes("linux") || lower.includes("desktop")) {
    return <Monitor size={13} aria-hidden="true" />;
  }
  return <Laptop size={13} aria-hidden="true" />;
}

/** Compact circular peer filter strip for the Workspace header (supports 4 → 32+ fleet scale). */
export function PeerFilterStrip({
  peers,
  selectedPeerId,
  onSelectPeer,
}: {
  peers: readonly PeerDto[];
  selectedPeerId: string | null;
  onSelectPeer: (peerId: string | null) => void;
}) {
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [fleetQuery, setFleetQuery] = useState("");
  const ordered = useMemo(
    () =>
      [...peers].sort(
        (a, b) =>
          Number(b.is_self) - Number(a.is_self) ||
          Number(b.connected) - Number(a.connected) ||
          a.device_name.localeCompare(b.device_name),
      ),
    [peers],
  );
  if (ordered.length <= 1) return null;

  const visiblePeers = ordered.slice(0, 4);
  const overflowCount = Math.max(0, ordered.length - visiblePeers.length);
  const filteredDrawerPeers = ordered.filter(
    peer =>
      !fleetQuery.trim() ||
      `${peer.device_name} ${peer.platform}`.toLowerCase().includes(fleetQuery.trim().toLowerCase()),
  );

  return (
    <>
      <div className="peer-strip" role="group" aria-label="Filter clips by device">
        <button
          type="button"
          className="peer-dot-btn"
          aria-pressed={selectedPeerId === null}
          title="All Circle devices"
          aria-label="All devices"
          onClick={() => onSelectPeer(null)}
        >
          <CircleDot size={13} aria-hidden="true" />
        </button>
        {visiblePeers.map(peer => (
          <button
            key={peer.device_id}
            type="button"
            className="peer-dot-btn"
            aria-pressed={selectedPeerId === peer.device_id}
            title={`${peer.device_name} · ${peer.is_self ? "This device" : peer.connected ? "Online" : "Offline"}`}
            aria-label={`Filter by ${peer.device_name}`}
            onClick={() =>
              onSelectPeer(selectedPeerId === peer.device_id ? null : peer.device_id)
            }
          >
            <PeerGlyph platform={peer.platform} />
            {(peer.is_self || peer.connected) && <span className="peer-live-dot" aria-hidden="true" />}
          </button>
        ))}
        {overflowCount > 0 && (
          <button
            type="button"
            className="fleet-more-btn"
            title={`Show all ${ordered.length} Circle devices`}
            onClick={() => setDrawerOpen(true)}
          >
            +{overflowCount}
          </button>
        )}
      </div>

      {drawerOpen && (
        <>
          <div className="fleet-drawer-scrim open" onClick={() => setDrawerOpen(false)} />
          <aside className="fleet-drawer open" aria-label="Circle devices">
            <div className="fleet-drawer-hdr">
              <strong>Fleet ({ordered.length} devices)</strong>
              <button
                type="button"
                className="icon-button"
                aria-label="Close fleet drawer"
                onClick={() => setDrawerOpen(false)}
              >
                <X size={14} />
              </button>
            </div>
            <input
              type="text"
              className="fleet-drawer-search"
              placeholder="Search devices…"
              value={fleetQuery}
              onChange={event => setFleetQuery(event.target.value)}
            />
            <div className="fleet-drawer-list">
              <button
                type="button"
                className="fleet-drawer-row"
                aria-selected={selectedPeerId === null}
                onClick={() => {
                  onSelectPeer(null);
                  setDrawerOpen(false);
                }}
              >
                <span>All {ordered.length} devices</span>
                <span className="mono">{ordered.filter(p => p.is_self || p.connected).length} on</span>
              </button>
              {filteredDrawerPeers.map(peer => (
                <button
                  key={peer.device_id}
                  type="button"
                  className="fleet-drawer-row"
                  aria-selected={selectedPeerId === peer.device_id}
                  onClick={() => {
                    onSelectPeer(peer.device_id);
                    setDrawerOpen(false);
                  }}
                >
                  <span className="fleet-drawer-name">
                    <span className={"s-dot" + (peer.is_self || peer.connected ? "" : " off")} />
                    <span>{peer.device_name}</span>
                  </span>
                  <span className="mono">
                    {peer.is_self ? "self" : peer.connected ? "online" : "sleep"}
                  </span>
                </button>
              ))}
            </div>
          </aside>
        </>
      )}
    </>
  );
}

export type StreamLensTab = "all" | "pinned" | "dev_design" | "media" | "codes" | "files";

const LENS_TABS: readonly { id: StreamLensTab; label: string; dotVar?: string }[] = [
  { id: "all", label: "All" },
  { id: "pinned", label: "Pinned", dotVar: "var(--us-status-danger-fg)" },
  { id: "dev_design", label: "Code & Design", dotVar: "var(--us-content-type-code)" },
  { id: "media", label: "Media", dotVar: "var(--us-content-type-image)" },
  { id: "codes", label: "OTP", dotVar: "var(--us-status-success-fg)" },
  { id: "files", label: "Files", dotVar: "var(--us-content-type-file)" },
];

/** Horizontal Lens Ribbon with GPU-gliding accent underline. */
export function LensRibbon({
  activeTab,
  onSelectTab,
}: {
  activeTab: StreamLensTab;
  onSelectTab: (tab: StreamLensTab) => void;
}) {
  const barRef = useRef<HTMLDivElement>(null);
  const [indicator, setIndicator] = useState<{ left: number; width: number } | null>(null);

  useEffect(() => {
    const bar = barRef.current;
    if (!bar) return;
    const activeEl = bar.querySelector<HTMLButtonElement>(`[data-lens-tab="${activeTab}"]`);
    if (!activeEl) return;
    setIndicator({ left: activeEl.offsetLeft, width: activeEl.offsetWidth });
  }, [activeTab]);

  return (
    <div className="lens-row">
      <div className="lens-bar" ref={barRef} role="tablist" aria-label="Stream quick lenses">
        {LENS_TABS.map(tab => (
          <button
            key={tab.id}
            type="button"
            role="tab"
            className="lens-link"
            data-lens-tab={tab.id}
            aria-selected={activeTab === tab.id}
            onClick={() => onSelectTab(tab.id)}
          >
            {tab.dotVar && (
              <span className="pb-dot" style={{ background: tab.dotVar }} aria-hidden="true" />
            )}
            {tab.label}
          </button>
        ))}
        {indicator && (
          <span
            className="lens-indicator"
            aria-hidden="true"
            style={{
              transform: `translate3d(${indicator.left}px, 0, 0) scaleX(${Math.max(0.5, indicator.width / 24)})`,
            }}
          />
        )}
      </div>
      <span className="stream-hint">Space expand · ↵ action</span>
    </div>
  );
}
