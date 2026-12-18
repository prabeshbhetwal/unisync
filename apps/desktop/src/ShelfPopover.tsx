import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, getDeviceTint } from "./api";
import { useSyncedAppearance } from "./appearance";
import { useContentPrivacy } from "./privacy";
import {
  ArchiveIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  CloseIcon,
  CopyIcon,
  FileIcon,
  MaximizeIcon,
  PinIcon,
  PlatformIcon,
  SearchIcon,
} from "./icons";
import { imageSource } from "./InlineImagePreview";
import { computeOtpCountdown, formatOtpDisplay } from "./smart";
import type {
  ColorInfoDto,
  DeviceTabDto,
  PasteItemDto,
  ShelfPopoverMode,
  ShelfTabStateDto,
} from "./types";

function isLightDocument(): boolean {
  if (typeof document === "undefined") return false;
  const theme = document.documentElement.dataset.theme;
  if (theme === "light") return true;
  if (theme === "dark") return false;
  return typeof window !== "undefined" && window.matchMedia?.("(prefers-color-scheme: light)").matches;
}

export function resolveDeviceTintColor(slot: number): string {
  const spec = getDeviceTint(slot);
  return isLightDocument() ? spec.light : spec.dark;
}

function formatSizeCompact(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
}

function formatSeenAgo(ms: number | null | undefined, nowMs: number): string {
  if (!ms) return "Offline";
  const sec = Math.max(0, Math.floor((nowMs - ms) / 1000));
  if (sec < 60) return "just now";
  if (sec < 3600) return `${Math.floor(sec / 60)}m ago`;
  if (sec < 86400) return `${Math.floor(sec / 3600)}h ago`;
  return `${Math.floor(sec / 86400)}d ago`;
}

function formatColorTokens(color: ColorInfoDto): { hex: string; rgb: string; oklch: string } {
  const srgb = [color.r, color.g, color.b].map((c) => c / 255);
  const [r, g, b] = srgb.map((x) => (x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4));
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  const L = 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s;
  const a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
  const y = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
  const chroma = Math.hypot(a, y);
  const hue = chroma < 0.0001 ? 0 : ((Math.atan2(y, a) * 180) / Math.PI + 360) % 360;
  const alpha = color.a / 255;
  const alphaSuffix = alpha < 1 ? ` / ${alpha.toFixed(2)}` : "";
  return {
    hex: color.hex.toUpperCase(),
    rgb: `rgb(${color.r} ${color.g} ${color.b}${alphaSuffix})`,
    oklch: `oklch(${L.toFixed(3)} ${chroma.toFixed(3)} ${hue.toFixed(1)}${alphaSuffix})`,
  };
}

function contentAccentForItem(item: PasteItemDto): string {
  if (item.otp_info) return "var(--sig-amber)";
  if (item.primary_type === "Color" && item.color_info) return item.color_info.hex;
  if (item.primary_type === "Image") return "var(--sig-iris)";
  if (item.is_code_snippet) return "var(--sig-violet)";
  if (item.primary_type === "Url") return "var(--sig-em)";
  if (item.primary_type === "File") return "var(--sig-rose)";
  return "var(--ink-2)";
}

function contentTypeLabel(item: PasteItemDto): string {
  if (item.otp_info) return "2FA Code";
  if (item.primary_type === "Image") return "Screenshot";
  if (item.primary_type === "Color") return "Color";
  if (item.primary_type === "File") {
    const ext = item.file_name?.split(".").pop()?.toUpperCase();
    return ext && ext.length <= 5 ? `${ext} File` : "File";
  }
  if (item.is_code_snippet) return item.code_language ? `Code · ${item.code_language}` : "Code";
  if (item.primary_type === "Url") return "Clean Link";
  if (item.primary_type === "Html" || item.primary_type === "Rtf") return "Styled Text";
  return "Plain Text";
}

// =============================================================================
// MODE 1: SEARCHABLE +N DEVICE OVERFLOW PICKER (CD-10)
// =============================================================================

export interface DeviceOverflowPickerProps {
  devices: DeviceTabDto[];
  zeroClipDevices: DeviceTabDto[];
  archivedDevices: DeviceTabDto[];
  activeDeviceId?: string | null;
  search: string;
  onSearchChange: (q: string) => void;
  onSelectDevice: (device: DeviceTabDto) => void;
  onTogglePin: (device: DeviceTabDto) => void;
  onClose: () => void;
  standalone?: boolean;
}

export function DeviceOverflowPicker({
  devices,
  zeroClipDevices,
  archivedDevices,
  activeDeviceId = null,
  search,
  onSearchChange,
  onSelectDevice,
  onTogglePin,
  onClose,
  standalone = false,
}: DeviceOverflowPickerProps) {
  const [archivedOpen, setArchivedOpen] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const nowMs = Date.now();

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const normQuery = search.trim().toLowerCase();
  const matches = useCallback(
    (d: DeviceTabDto) =>
      !normQuery ||
      d.display_name.toLowerCase().includes(normQuery) ||
      d.raw_device_name.toLowerCase().includes(normQuery) ||
      d.platform.toLowerCase().includes(normQuery),
    [normQuery],
  );

  const onlineWithClips = useMemo(() => devices.filter((d) => d.online && matches(d)), [devices, matches]);
  const offlineWithClips = useMemo(() => devices.filter((d) => !d.online && matches(d)), [devices, matches]);
  const zeroClipFiltered = useMemo(() => zeroClipDevices.filter(matches), [zeroClipDevices, matches]);
  const archivedFiltered = useMemo(() => archivedDevices.filter(matches), [archivedDevices, matches]);

  const totalCount = devices.length + zeroClipDevices.length;

  function renderDeviceRow(d: DeviceTabDto, subtitle: string) {
    const tint = resolveDeviceTintColor(d.color_slot);
    const isActive = activeDeviceId === d.device_id;
    return (
      <div
        key={d.device_id}
        className={`dev-row${isActive ? " is-active" : ""}`}
        style={{
          cursor: "pointer",
        }}
        role="option"
        aria-selected={isActive}
        onClick={() => onSelectDevice(d)}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0 }}>
          <span
            style={{
              color: tint,
              opacity: d.online ? 1 : 0.5,
              display: "inline-flex",
              flexShrink: 0,
            }}
          >
            <PlatformIcon platform={d.platform} active={isActive} size={14} color={tint} />
          </span>
          <span className={`dot${d.online ? "" : " off"}`} aria-hidden="true" />
          <div style={{ minWidth: 0 }}>
            <div className="trunc" style={{ fontSize: 11.5, fontWeight: 580, color: "var(--ink-1)" }}>
              {d.display_name}
            </div>
            <div className="mono trunc" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
              {subtitle}
            </div>
          </div>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0 }}>
          {!d.is_revoked && (
            <button
              type="button"
              className={`btn xs icon-only${d.is_pinned_tab ? " accent" : ""}`}
              title={d.is_pinned_tab ? "Unpin device tab from Zone B" : "Pin device tab to Zone B"}
              aria-label={d.is_pinned_tab ? `Unpin ${d.display_name}` : `Pin ${d.display_name}`}
              onClick={(e) => {
                e.stopPropagation();
                onTogglePin(d);
              }}
            >
              <PinIcon active={d.is_pinned_tab} size={11} />
            </button>
          )}
        </div>
      </div>
    );
  }

  const hasAny =
    onlineWithClips.length > 0 ||
    offlineWithClips.length > 0 ||
    zeroClipFiltered.length > 0 ||
    archivedFiltered.length > 0;

  return (
    <div
      className={standalone ? "qs-overflow-pop shelf-popover-standalone" : "qs-overflow-pop"}
      style={
        standalone
          ? undefined
          : { position: "absolute", left: 120, bottom: "calc(100% + 10px)", zIndex: 46 }
      }
      role="dialog"
      aria-label="Device overflow picker"
      onClick={(e) => e.stopPropagation()}
    >
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <span className="caps">Devices ({totalCount})</span>
        <button
          type="button"
          className="btn xs icon-only"
          aria-label="Close device picker"
          onClick={onClose}
        >
          <CloseIcon size={12} />
        </button>
      </div>

      <label className="search-box" style={{ height: 28 }}>
        <SearchIcon size={12} color="var(--ink-3)" />
        <input
          ref={inputRef}
          type="text"
          value={search}
          onChange={(e) => onSearchChange(e.target.value)}
          placeholder={`Filter ${totalCount} devices…`}
          aria-label="Filter devices"
        />
        {search && (
          <button
            type="button"
            className="btn xs icon-only"
            style={{ width: 18, height: 18, border: "none" }}
            aria-label="Clear filter"
            onClick={() => onSearchChange("")}
          >
            <CloseIcon size={10} />
          </button>
        )}
      </label>

      <div className="dev-list" role="listbox" style={{ maxHeight: standalone ? 320 : 220 }}>
        {onlineWithClips.length > 0 && (
          <>
            <div className="group-lbl" style={{ padding: "2px 4px" }}>
              <span>Online</span>
              <span className="mono">{onlineWithClips.length}</span>
            </div>
            {onlineWithClips.map((d) =>
              renderDeviceRow(
                d,
                `${d.platform} · ${d.total_clips} clip${d.total_clips === 1 ? "" : "s"}${
                  d.latency_ms != null ? ` · ${d.latency_ms.toFixed(1)} ms` : ""
                }`,
              ),
            )}
          </>
        )}

        {offlineWithClips.length > 0 && (
          <>
            <div className="group-lbl" style={{ padding: "6px 4px 2px" }}>
              <span>Offline with clips</span>
              <span className="mono">{offlineWithClips.length}</span>
            </div>
            {offlineWithClips.map((d) =>
              renderDeviceRow(
                d,
                `${d.platform} · ${d.total_clips} clip${d.total_clips === 1 ? "" : "s"} · ${formatSeenAgo(d.last_seen_ms, nowMs)}`,
              ),
            )}
          </>
        )}

        {zeroClipFiltered.length > 0 && (
          <>
            <div className="group-lbl" style={{ padding: "6px 4px 2px" }}>
              <span>Connected · No clips yet</span>
              <span className="mono">{zeroClipFiltered.length}</span>
            </div>
            {zeroClipFiltered.map((d) =>
              renderDeviceRow(
                d,
                `${d.platform} · ${d.online ? "Ready" : formatSeenAgo(d.last_seen_ms, nowMs)}`,
              ),
            )}
          </>
        )}

        {archivedFiltered.length > 0 && (
          <div style={{ marginTop: 4 }}>
            <button
              type="button"
              className="btn xs"
              style={{ width: "100%", justifyContent: "space-between", height: 24 }}
              onClick={() => setArchivedOpen((v) => !v)}
              aria-expanded={archivedOpen}
            >
              <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                <ArchiveIcon size={11} />
                <span>Archived Devices ({archivedFiltered.length})</span>
              </span>
              {archivedOpen ? <ChevronDownIcon size={11} /> : <ChevronRightIcon size={11} />}
            </button>
            {archivedOpen && (
              <div style={{ display: "flex", flexDirection: "column", gap: 4, marginTop: 4 }}>
                {archivedFiltered.map((d) =>
                  renderDeviceRow(
                    d,
                    `${d.platform} · Archived · ${d.total_clips} historical clip${d.total_clips === 1 ? "" : "s"}`,
                  ),
                )}
              </div>
            )}
          </div>
        )}

        {!hasAny && (
          <div style={{ padding: "18px 8px", textAlign: "center", color: "var(--ink-3)", fontSize: 11 }}>
            No devices match &ldquo;{search}&rdquo;
          </div>
        )}
      </div>
    </div>
  );
}

// =============================================================================
// MODE 2: STRICTLY READ-ONLY SPACE QUICK LOOK MAGNIFIER (<= 420x340px, CD-08)
// =============================================================================

export interface QuickLookMagnifierProps {
  item: PasteItemDto;
  onPaste: (item: PasteItemDto) => void;
  onInspectInMain: (itemId: string) => void;
  onCopyOcr?: (text: string) => void;
  onClose: () => void;
  standalone?: boolean;
}

export function QuickLookMagnifier(props: QuickLookMagnifierProps) {
  return <QuickLookMagnifierBody key={props.item.id} {...props} />;
}

function QuickLookMagnifierBody({
  item,
  onPaste,
  onInspectInMain,
  onCopyOcr,
  onClose,
  standalone = false,
}: QuickLookMagnifierProps) {
  const validThumbnail = imageSource(item.thumbnail_data_url);
  const [brokenThumbnail, setBrokenThumbnail] = useState<string | null>(null);
  const [fetchedImage, setFetchedImage] = useState<string | null | undefined>(undefined);
  const [copiedLabel, setCopiedLabel] = useState<string | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const copyTimer = useRef(0);
  const [imageRetry, setImageRetry] = useState(0);
  const previouslyCached = useRef(item.blob_cached_locally);

  const fallbackThumbnail =
    validThumbnail !== null && validThumbnail !== brokenThumbnail ? validThumbnail : null;
  const previewSrc = fetchedImage ?? fallbackThumbnail;
  const loadingImage = item.primary_type === "Image" && !previewSrc && fetchedImage === undefined;

  useEffect(() => {
    if (item.primary_type !== "Image") return;
    let active = true;
    setFetchedImage(undefined);
    void api
      .getImage(item.id, false)
      .then((src) => {
        if (!active) return;
        setFetchedImage(imageSource(src));
      })
      .catch(() => {
        if (!active) return;
        setFetchedImage(null);
      });
    return () => {
      active = false;
    };
  }, [item.id, item.primary_type, imageRetry]);

  useEffect(() => {
    // A manual pull itself emits a cache update. Keep its successful result
    // even if metadata reaches the window before the image does.
    if (!previouslyCached.current && item.blob_cached_locally && fetchedImage === null) {
      setImageRetry((value) => value + 1);
    }
    previouslyCached.current = item.blob_cached_locally;
  }, [item.blob_cached_locally, fetchedImage]);

  const handleImageError = () => {
    if (fetchedImage) {
      setFetchedImage(null);
    } else if (fallbackThumbnail) {
      setBrokenThumbnail(fallbackThumbnail);
    }
  };

  useEffect(() => {
    if (!item.otp_info) return;
    const t = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, [item.otp_info]);

  useEffect(() => () => window.clearTimeout(copyTimer.current), []);

  const flashCopy = (value: string, label: string) => {
    if (onCopyOcr && label === "OCR") {
      onCopyOcr(value);
    } else {
      void api.copyValue(value, null).catch(() => {
        void navigator.clipboard?.writeText(value).catch(() => {});
      });
    }
    setCopiedLabel(label);
    window.clearTimeout(copyTimer.current);
    copyTimer.current = window.setTimeout(() => setCopiedLabel(null), 1400);
  };

  function renderReadOnlyBody() {
    if (item.otp_info) {
      const countdown = computeOtpCountdown(item.expires_at_ms, nowMs, item.created_ms);
      const digits = Array.from(item.otp_info.code.replace(/[\s-]/g, ""));
      const mid = Math.ceil(digits.length / 2);
      return (
        <div style={{ display: "flex", flexDirection: "column", gap: 8, alignItems: "center", padding: "6px 0" }}>
          <div className="mono" style={{ fontSize: 10.5, color: "var(--sig-amber)", fontWeight: 620 }}>
            {item.otp_info.service_name || "Verification Code"} · {countdown.label}
          </div>
          <div className="split-flap-row" style={{ padding: 0 }}>
            <div className="flap-grp">
              {digits.slice(0, mid).map((d, i) => (
                <span key={`a-${i}`} className="mini-flap" style={{ width: 28, height: 36, fontSize: 17 }}>
                  {d}
                </span>
              ))}
            </div>
            <div className="flap-grp">
              {digits.slice(mid).map((d, i) => (
                <span key={`b-${i}`} className="mini-flap" style={{ width: 28, height: 36, fontSize: 17 }}>
                  {d}
                </span>
              ))}
            </div>
          </div>
          <div className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
            Read-only preview · {formatOtpDisplay(item.otp_info.code, false)}
          </div>
        </div>
      );
    }

    if (item.primary_type === "Image") {
      return (
        <div style={{ display: "flex", flexDirection: "column", gap: 7 }}>
          <div
            style={{
              height: 168,
              borderRadius: 10,
              overflow: "hidden",
              background: "var(--surface-well)",
              border: "1px solid var(--rim-lo)",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              position: "relative",
            }}
          >
            {previewSrc ? (
              <img
                src={previewSrc}
                alt={item.file_name || "Clipboard image"}
                style={{ maxWidth: "100%", maxHeight: "100%", objectFit: "contain", display: "block" }}
                onError={handleImageError}
              />
            ) : (
              <span className="mono" style={{ fontSize: 10.5, color: "var(--ink-3)" }}>
                {loadingImage ? "Loading preview…" : "Image preview unavailable"}
              </span>
            )}
            {item.ocr_text && (
              <span
                className="mono"
                style={{
                  position: "absolute",
                  right: 6,
                  bottom: 6,
                  fontSize: 9,
                  padding: "2px 6px",
                  borderRadius: 5,
                  background: "rgba(7,9,12,0.82)",
                  color: "var(--sig-iris)",
                }}
              >
                OCR Indexed
              </span>
            )}
          </div>
          <div className="mono trunc" style={{ fontSize: 10, color: "var(--ink-2)" }}>
            {item.file_name || "Screenshot"}
            {item.image_width && item.image_height ? ` · ${item.image_width}×${item.image_height}` : ""}
            {item.total_size_bytes > 0 ? ` · ${formatSizeCompact(item.total_size_bytes)}` : ""}
          </div>
        </div>
      );
    }

    if (item.primary_type === "Color" && item.color_info) {
      const tokens = formatColorTokens(item.color_info);
      return (
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <div
            style={{
              height: 76,
              borderRadius: 10,
              background: tokens.hex,
              border: "1px solid var(--rim)",
              display: "flex",
              alignItems: "flex-end",
              justifyContent: "space-between",
              padding: "8px 11px",
              color: item.color_info.r * 0.299 + item.color_info.g * 0.587 + item.color_info.b * 0.114 > 150 ? "#0A0C10" : "#F3F5FA",
            }}
          >
            <span className="mono" style={{ fontSize: 18, fontWeight: 700 }}>
              {tokens.hex}
            </span>
            <span className="mono" style={{ fontSize: 10, opacity: 0.85 }}>
              Alpha {Math.round((item.color_info.a / 255) * 100)}%
            </span>
          </div>
          <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
            {[
              ["HEX", tokens.hex],
              ["RGB", tokens.rgb],
              ["OKLCH", tokens.oklch],
            ].map(([lbl, val]) => (
              <button
                key={lbl}
                type="button"
                className="btn xs mono"
                onClick={() => flashCopy(val, lbl)}
              >
                {copiedLabel === lbl ? <CheckIcon size={10} /> : <CopyIcon size={10} />}
                <span>{val}</span>
              </button>
            ))}
          </div>
        </div>
      );
    }

    if (item.primary_type === "File") {
      const entries = item.file_entries || [];
      return (
        <div style={{ display: "flex", flexDirection: "column", gap: 7 }}>
          <div className="pdf-folio" style={{ padding: "10px 12px" }}>
            <span
              className="mono"
              style={{
                width: 38,
                height: 44,
                borderRadius: 8,
                background: "var(--sig-rose-sub)",
                border: "1px solid var(--sig-rose-bdr)",
                color: "var(--sig-rose)",
                display: "inline-flex",
                alignItems: "center",
                justifyContent: "center",
                fontSize: 10,
                fontWeight: 700,
                flexShrink: 0,
              }}
            >
              <FileIcon size={16} color="var(--sig-rose)" />
            </span>
            <div style={{ minWidth: 0 }}>
              <div className="trunc" style={{ fontSize: 12.5, fontWeight: 620 }}>
                {item.file_name || item.preview_text || "File Bundle"}
              </div>
              <div className="mono" style={{ fontSize: 10, color: "var(--ink-2)", marginTop: 2 }}>
                {formatSizeCompact(item.total_size_bytes)}
                {entries.length > 0 ? ` · ${entries.length} item${entries.length === 1 ? "" : "s"}` : ""}
              </div>
              <div
                className="mono"
                style={{
                  fontSize: 9.5,
                  marginTop: 2,
                  color: item.blob_cached_locally ? "var(--sig-em)" : "var(--sig-amber)",
                }}
              >
                {item.blob_cached_locally
                  ? "Cached locally · Ready to paste"
                  : `Metadata-first · Fetches from ${item.origin_device_name}`}
              </div>
            </div>
          </div>
          {entries.length > 1 && (
            <div
              className="mono"
              style={{
                maxHeight: 92,
                overflowY: "auto",
                fontSize: 10,
                color: "var(--ink-2)",
                display: "flex",
                flexDirection: "column",
                gap: 3,
                padding: "4px 6px",
                borderRadius: 8,
                background: "var(--surface-well)",
              }}
            >
              {entries.slice(0, 10).map((f) => (
                <div key={f.relative_path} style={{ display: "flex", justifyContent: "space-between", gap: 8 }}>
                  <span className="trunc">{f.relative_path}</span>
                  <span style={{ color: "var(--ink-3)", flexShrink: 0 }}>{formatSizeCompact(f.size_bytes)}</span>
                </div>
              ))}
            </div>
          )}
        </div>
      );
    }

    if (item.primary_type === "Url") {
      return (
        <div
          style={{
            padding: "10px 12px",
            borderRadius: 10,
            background: "var(--surface-well)",
            border: "1px solid var(--rim-lo)",
            display: "flex",
            flexDirection: "column",
            gap: 5,
          }}
        >
          {item.url_title && (
            <div style={{ fontSize: 13, fontWeight: 620, lineHeight: 1.3 }}>{item.url_title}</div>
          )}
          <div
            className="mono"
            style={{ fontSize: 10.5, color: "var(--sig-em)", wordBreak: "break-all", lineHeight: 1.45 }}
          >
            {item.preview_text}
          </div>
        </div>
      );
    }

    // Read-only scrollable code / text / rich text preview
    return (
      <pre
        className={item.is_code_snippet ? "mono" : undefined}
        style={{
          margin: 0,
          maxHeight: 196,
          overflowY: "auto",
          padding: "10px 11px",
          borderRadius: 10,
          background: "var(--surface-well)",
          border: "1px solid var(--rim-lo)",
          fontSize: item.is_code_snippet ? 10.5 : 11.5,
          lineHeight: 1.5,
          color: "var(--ink-1)",
          whiteSpace: "pre-wrap",
          wordBreak: "break-word",
        }}
      >
        {item.preview_text}
      </pre>
    );
  }

  return (
    <div
      className={standalone ? "qs-ql-pop shelf-popover-standalone" : "qs-ql-pop"}
      style={
        standalone
          ? { maxWidth: 420, maxHeight: 340 }
          : {
              position: "absolute",
              left: "50%",
              bottom: "calc(100% + 10px)",
              transform: "translateX(-50%)",
              zIndex: 46,
              maxWidth: 420,
              maxHeight: 340,
            }
      }
      role="dialog"
      aria-label="Read-only visual quick look"
      onClick={(e) => e.stopPropagation()}
    >
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
          <span
            style={{
              width: 7,
              height: 7,
              borderRadius: 99,
              background: contentAccentForItem(item),
              flexShrink: 0,
            }}
          />
          <span className="caps trunc" style={{ color: "var(--ink-2)" }}>
            Quick Look · {contentTypeLabel(item)}
          </span>
          <span className="mono trunc" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
            {item.origin_device_name}
          </span>
        </div>
        <button
          type="button"
          className="btn xs icon-only"
          aria-label="Close quick look"
          onClick={onClose}
        >
          <CloseIcon size={12} />
        </button>
      </div>

      <div className="detail-hero-card qs-ql-body" style={{ padding: 10 }}>
        {renderReadOnlyBody()}
      </div>

      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6, flexWrap: "wrap" }}>
        <button
          type="button"
          className="btn sm"
          onClick={() => onInspectInMain(item.id)}
          title="Open full inspector in Main Split"
        >
          <MaximizeIcon size={12} />
          <span>Inspect in Main Split</span>
          <span className="mono" style={{ opacity: 0.7 }}>
            ⌘O
          </span>
        </button>
        <div style={{ display: "flex", gap: 5 }}>
          {item.primary_type === "Image" && item.ocr_text && (
            <button
              type="button"
              className="btn sm"
              onClick={() => flashCopy(item.ocr_text || "", "OCR")}
            >
              {copiedLabel === "OCR" ? <CheckIcon size={12} /> : <CopyIcon size={12} />}
              <span>{copiedLabel === "OCR" ? "Copied OCR" : "Copy OCR"}</span>
            </button>
          )}
          <button type="button" className="btn sm pri" onClick={() => onPaste(item)}>
            <span>Paste</span>
            <span className="mono" style={{ opacity: 0.7 }}>
              ↵
            </span>
          </button>
        </div>
      </div>
    </div>
  );
}

// =============================================================================
// EPHEMERAL WINDOW HOST (?window=shelf-popover · 0 MB idle · 15s GC)
// =============================================================================

export function ShelfPopoverWindow() {
  const { hidden } = useContentPrivacy();
  const [mode, setMode] = useState<ShelfPopoverMode | null>(() => {
    const params = new URLSearchParams(window.location.search);
    const kind = params.get("mode");
    if (kind === "quick-look") {
      const itemId = params.get("itemId") || "";
      if (itemId) return { kind: "quick-look", item_id: itemId };
    }
    return { kind: "devices" };
  });
  const [tabState, setTabState] = useState<ShelfTabStateDto | null>(null);
  const [qlItem, setQlItem] = useState<PasteItemDto | null>(null);
  const [openNonce, setOpenNonce] = useState(0);
  const [search, setSearch] = useState("");
  const loadSeq = useRef(0);
  const modeRef = useRef<ShelfPopoverMode | null>(mode);
  modeRef.current = mode;

  useSyncedAppearance();

  useEffect(() => {
    document.documentElement.dataset.window = "shelf-popover";
    document.documentElement.dataset.surface = "shelf-popover";
    return () => {
      delete document.documentElement.dataset.window;
      delete document.documentElement.dataset.surface;
    };
  }, []);

  const loadForMode = useCallback(async (nextMode: ShelfPopoverMode | null, preferFresh = false) => {
    const seq = ++loadSeq.current;
    if (!nextMode) return;
    if (nextMode.kind === "devices") {
      try {
        const state = await api.getShelfTabState(nextMode.space_scope ?? null);
        if (loadSeq.current === seq) setTabState(state);
      } catch {
        // Non-fatal fallback
      }
    } else if (nextMode.kind === "quick-look") {
      if (nextMode.item && !preferFresh) {
        setQlItem(nextMode.item);
      } else if (nextMode.item_id) {
        setQlItem((prev) => (prev && prev.id === nextMode.item_id ? prev : null));
        try {
          const item = await api.getItem(nextMode.item_id);
          if (loadSeq.current === seq) setQlItem(item);
        } catch {
          if (loadSeq.current === seq) setQlItem(null);
        }
      } else {
        setQlItem(null);
      }
    }
  }, []);

  const activeQlItem =
    mode?.kind === "quick-look" && qlItem && (!mode.item_id || qlItem.id === mode.item_id)
      ? qlItem
      : null;

  useEffect(() => {
    void loadForMode(mode);
  }, [loadForMode, mode, openNonce]);

  useEffect(() => {
    const stops = [
      api.onShelfPopoverOpen((next) => {
        setSearch("");
        setMode(next);
        setOpenNonce((n) => n + 1);
      }),
      api.onEngineChanged(() => {
        void loadForMode(modeRef.current, true);
      }),
    ];
    for (const s of stops) void s.catch(() => {});
    return () => {
      for (const s of stops) void s.then((u) => u(), () => {});
    };
  }, [loadForMode]);

  useEffect(() => {
    if (hidden) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        void api.hideShelfPopover();
        return;
      }
      if (mode?.kind === "quick-look" && activeQlItem) {
        if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "o") {
          e.preventDefault();
          void api.focusMainItem(activeQlItem.id);
          void api.hideShelfPopover();
        } else if (e.key === "Enter") {
          e.preventDefault();
          void api.pasteItem(activeQlItem.id, e.shiftKey, true, true);
          void api.hideShelfPopover();
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [hidden, mode, activeQlItem]);

  if (hidden || !mode) return null;

  return (
    <main className="shelf-popover-root">
      {mode.kind === "devices" ? (
        <DeviceOverflowPicker
          standalone
          devices={tabState?.devices ?? []}
          zeroClipDevices={tabState?.zero_clip_devices ?? []}
          archivedDevices={tabState?.archived_devices ?? []}
          activeDeviceId={mode.active_device_id ?? null}
          search={search}
          onSearchChange={setSearch}
          onSelectDevice={(dev) => {
            void api.openQuickOverlay({
              mode: "shelf",
              initial_device_id: dev.device_id,
              initial_space: mode.space_scope,
            });
            void api.hideShelfPopover();
          }}
          onTogglePin={(dev) => {
            void api
              .setDeviceTabPref({
                device_id: dev.device_id,
                is_pinned_tab: !dev.is_pinned_tab,
              })
              .then(() => loadForMode(mode));
          }}
          onClose={() => void api.hideShelfPopover()}
        />
      ) : activeQlItem ? (
        <QuickLookMagnifier
          key={`${activeQlItem.id}:${openNonce}`}
          standalone
          item={activeQlItem}
          onPaste={(it) => {
            void api.pasteItem(it.id, false, true, true);
            void api.hideShelfPopover();
          }}
          onInspectInMain={(id) => {
            void api.focusMainItem(id);
            void api.hideShelfPopover();
          }}
          onClose={() => void api.hideShelfPopover()}
        />
      ) : (
        <div className="qs-ql-pop shelf-popover-standalone">
          <div className="mono" style={{ fontSize: 11, color: "var(--ink-3)", textAlign: "center", padding: 18 }}>
            No item selected for Quick Look
          </div>
        </div>
      )}
    </main>
  );
}
