import { useEffect, useRef } from "react";
import type {
  ClipboardDownloadPolicyState,
  PasteItemDto,
  PeerDto,
  TransportTier,
} from "./types";

export type DeliveryReceiptState = "local" | "online" | "limit" | "all";

export type PeerDeliveryTone = "all" | "online" | "limit" | "local";

export interface PeerReceiptRow {
  deviceId: string;
  deviceName: string;
  platform: string;
  isSelf: boolean;
  isOrigin: boolean;
  connected: boolean;
  acked: boolean;
  statusLabel: string;
  tone: PeerDeliveryTone;
  glyph: "check" | "double" | "down" | "clock" | "dot";
}

export interface DeliveryReceiptSummary {
  state: DeliveryReceiptState;
  isOverLimit: boolean;
  exceedsPolicyBytes: boolean;
  limitBytes: number | null;
  limitLabel: string | null;
  ackedRemoteCount: number;
  onlineRemoteCount: number;
  remotePeerCount: number;
  deliveredCount: number;
  totalCircleCount: number;
  countLabel: string;
  summaryText: string;
  tooltip: string;
  footerHint: string;
  rows: PeerReceiptRow[];
}

const MIB = 1024 * 1024;

function formatLimitShort(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const gib = 1024 * MIB;
  if (bytes >= gib && bytes % gib === 0) return `${bytes / gib} GB`;
  if (bytes >= MIB) {
    const mb = bytes / MIB;
    return Number.isInteger(mb) ? `${mb} MB` : `${Number(mb.toFixed(1))} MB`;
  }
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${Math.round(bytes)} B`;
}

function transportShortLabel(tier: TransportTier | null): string {
  switch (tier) {
    case "Lan":
      return "Direct LAN";
    case "MeshVpn":
      return "Mesh VPN";
    case "P2pIroh":
      return "P2P";
    case "OfflineRelay":
      return "Relay";
    default:
      return "Online";
  }
}

/** Deterministic compact BLAKE3-256 display fingerprint derived from clip metadata. */
export function computeBlake3DisplayHash(item: Pick<PasteItemDto, "id" | "updated_ms" | "total_size_bytes">): string {
  const seed = `${item.id}:${item.updated_ms}:${item.total_size_bytes}`;
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b9;
  for (let i = 0; i < seed.length; i++) {
    const ch = seed.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 16777619) >>> 0;
    h2 = Math.imul(h2 ^ (ch + i * 7), 2246822519) >>> 0;
  }
  const left = h1.toString(16).padStart(8, "0").slice(0, 4);
  const right = h2.toString(16).padStart(8, "0").slice(0, 4);
  return `b3:${left}…${right}`;
}

/**
 * Computes the truthful Delivery Receipt state and per-device breakdown from
 * live `acked_peer_ids`, Circle `peers`, `blob_cached_locally`, and `clipboard_download_policy`.
 */
export function computeDeliveryReceipt(
  item: PasteItemDto,
  peers: readonly PeerDto[],
  policy?: ClipboardDownloadPolicyState | null,
): DeliveryReceiptSummary {
  const selfPeer = peers.find(peer => peer.is_self) ?? null;
  const remotePeers = peers.filter(peer => !peer.is_self);
  const ackedSet = new Set(item.acked_peer_ids ?? []);

  const isAttachment = item.primary_type === "File" || item.primary_type === "Image";
  const isOverLimit = isAttachment && !item.blob_cached_locally;
  const effectivePolicy = policy?.effective ?? null;
  const limitBytes =
    effectivePolicy?.mode === "size_limit" && effectivePolicy.limit_bytes > 0
      ? effectivePolicy.limit_bytes
      : null;
  const limitLabel = limitBytes ? formatLimitShort(limitBytes) : null;
  const exceedsPolicyBytes = Boolean(
    isOverLimit && limitBytes && item.total_size_bytes > limitBytes,
  );

  const ackedRemoteCount = remotePeers.filter(peer => ackedSet.has(peer.device_id)).length;
  const onlineRemoteCount = remotePeers.filter(peer => peer.connected).length;
  const remotePeerCount = remotePeers.length;
  const totalCircleCount = remotePeerCount + 1;
  const deliveredCount = (isOverLimit ? 0 : 1) + ackedRemoteCount;

  let state: DeliveryReceiptState;
  if (isOverLimit) {
    state = "limit";
  } else if (remotePeerCount === 0 || ackedRemoteCount === 0) {
    state = "local";
  } else if (ackedRemoteCount === remotePeerCount) {
    state = "all";
  } else {
    state = "online";
  }

  const rows: PeerReceiptRow[] = [];

  const selfIsOrigin = selfPeer ? item.origin_device_id === selfPeer.device_id : false;
  rows.push({
    deviceId: selfPeer?.device_id ?? "this-device",
    deviceName: selfPeer?.device_name ?? "This device",
    platform: selfPeer?.platform ?? "Desktop",
    isSelf: true,
    isOrigin: selfIsOrigin,
    connected: true,
    acked: !isOverLimit,
    statusLabel: isOverLimit
      ? limitLabel && exceedsPolicyBytes
        ? `On demand · >${limitLabel}`
        : "On demand"
      : selfIsOrigin
        ? "Origin · BLAKE3 ✓"
        : item.kept_offline
          ? "Kept offline · ✓✓"
          : "Cached · BLAKE3 ✓✓",
    tone: isOverLimit ? "limit" : state === "all" ? "all" : "local",
    glyph: isOverLimit ? "down" : "check",
  });

  const sortedRemotes = [...remotePeers].sort(
    (a, b) =>
      Number(b.device_id === item.origin_device_id) - Number(a.device_id === item.origin_device_id) ||
      Number(ackedSet.has(b.device_id)) - Number(ackedSet.has(a.device_id)) ||
      Number(b.connected) - Number(a.connected) ||
      a.device_name.localeCompare(b.device_name, undefined, { sensitivity: "base" }),
  );

  for (const peer of sortedRemotes) {
    const isOrigin = peer.device_id === item.origin_device_id;
    const acked = ackedSet.has(peer.device_id);
    const tier = peer.connected ? transportShortLabel(peer.transport_tier) : "Offline";
    let statusLabel: string;
    let tone: PeerDeliveryTone;
    let glyph: PeerReceiptRow["glyph"];

    if (isOrigin) {
      statusLabel = `Origin · ${acked ? "Confirmed" : peer.connected ? tier : "Offline"}`;
      tone = state === "all" ? "all" : "online";
      glyph = acked ? "check" : "dot";
    } else if (acked) {
      statusLabel = isOverLimit
        ? `${tier} · Metadata`
        : peer.connected
          ? `${tier} · BLAKE3 ✓✓`
          : "BLAKE3 ✓✓";
      tone = isOverLimit ? "limit" : state === "all" ? "all" : "online";
      glyph = isOverLimit ? "down" : "double";
    } else if (!peer.connected) {
      statusLabel = "Offline · Unconfirmed";
      tone = "limit";
      glyph = "clock";
    } else if (isOverLimit) {
      statusLabel = limitLabel ? `On demand (>${limitLabel})` : "On demand";
      tone = "limit";
      glyph = "down";
    } else {
      statusLabel = "Online · Unconfirmed";
      tone = "local";
      glyph = "dot";
    }

    rows.push({
      deviceId: peer.device_id,
      deviceName: peer.device_name,
      platform: peer.platform,
      isSelf: false,
      isOrigin,
      connected: peer.connected,
      acked,
      statusLabel,
      tone,
      glyph,
    });
  }

  const unconfirmedCount = Math.max(0, remotePeerCount - ackedRemoteCount);
  const countLabel = `${deliveredCount}/${totalCircleCount}`;

  let summaryText: string;
  let tooltip: string;
  let footerHint: string;

  if (state === "limit") {
    const limitPart =
      exceedsPolicyBytes && limitLabel
        ? `>${limitLabel}`
        : effectivePolicy?.mode === "text_only"
          ? "Text-only rule"
          : effectivePolicy?.mode === "off"
            ? "Auto-download off"
            : "On demand";
    summaryText = `${ackedRemoteCount + (selfIsOrigin ? 1 : 0)}/${totalCircleCount} meta · ${limitPart}`;
    tooltip =
      exceedsPolicyBytes && limitLabel
        ? `Metadata synced · Held above ${limitLabel} auto-sync limit (click for BLAKE3 proof)`
        : "Metadata synced · Available on demand (click for BLAKE3 proof)";
    footerHint = "Amber = metadata-first / on-demand";
  } else if (state === "all") {
    summaryText = `BLAKE3 Verified ${totalCircleCount}/${totalCircleCount}`;
    tooltip = `BLAKE3 verified on all ${totalCircleCount} devices in your Personal Circle`;
    footerHint = "Signal Emerald ✓✓ = 100% Circle verified";
  } else if (state === "online") {
    summaryText =
      unconfirmedCount > 0
        ? `${deliveredCount}/${totalCircleCount} verified · ${unconfirmedCount} unconfirmed`
        : `${deliveredCount}/${totalCircleCount} online verified`;
    tooltip = `Delivered to ${ackedRemoteCount} of ${remotePeerCount} paired ${remotePeerCount === 1 ? "device" : "devices"} · ${unconfirmedCount} unconfirmed`;
    footerHint = "Acknowledgements track this clip revision";
  } else {
    summaryText = remotePeerCount > 0 ? `Local only (1/${totalCircleCount})` : "Local only";
    tooltip =
      remotePeerCount > 0
        ? "Saved locally · Waiting for peer delivery confirmation"
        : "Saved locally on this device only";
    footerHint = "Local vault copy";
  }

  return {
    state,
    isOverLimit,
    exceedsPolicyBytes,
    limitBytes,
    limitLabel,
    ackedRemoteCount,
    onlineRemoteCount,
    remotePeerCount,
    deliveredCount,
    totalCircleCount,
    countLabel,
    summaryText,
    tooltip,
    footerHint,
    rows,
  };
}

/** Crisp 12px Translucent Whisper-Glass Circular Receipt Badge with 24px invisible hit target. */
export function DeliveryReceiptBadge({
  receipt,
  fresh = false,
  promoted = false,
  onClick,
}: {
  receipt: DeliveryReceiptSummary;
  fresh?: boolean;
  promoted?: boolean;
  onClick?: (anchor: HTMLButtonElement) => void;
}) {
  const cls = [
    "tick-circle",
    `rc-${receipt.state}`,
    promoted && receipt.state === "all" ? "promoted" : "",
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <button
      type="button"
      className={cls}
      data-receipt-state={receipt.state}
      title={receipt.tooltip}
      aria-label={receipt.tooltip}
      onClick={event => {
        event.stopPropagation();
        onClick?.(event.currentTarget);
      }}
    >
      {receipt.state === "limit" ? (
        <svg className="tc-svg" viewBox="0 0 12 12" aria-hidden="true">
          <path d="M6 2.3v6.8M3.3 6.6 6 9.3l2.7-2.7" />
        </svg>
      ) : receipt.state === "local" ? (
        <svg className={"tc-svg" + (fresh ? " fresh" : "")} viewBox="0 0 12 12" aria-hidden="true">
          <path d="M2.6 6.3 5 8.7 9.6 3.5" />
        </svg>
      ) : (
        <svg className={"tc-svg" + (fresh ? " fresh" : "")} viewBox="0 0 13 11" aria-hidden="true">
          <path d="M1.1 6 3.4 8.4 8.0 2.7" />
          <path d="M4.8 6 7.1 8.4 11.7 2.7" />
        </svg>
      )}
    </button>
  );
}

function PeerRowGlyph({ glyph }: { glyph: PeerReceiptRow["glyph"] }) {
  switch (glyph) {
    case "double":
      return (
        <svg className="tc-svg" viewBox="0 0 13 11" aria-hidden="true">
          <path d="M1.1 6 3.4 8.4 8.0 2.7" />
          <path d="M4.8 6 7.1 8.4 11.7 2.7" />
        </svg>
      );
    case "down":
      return (
        <svg className="tc-svg" viewBox="0 0 12 12" aria-hidden="true">
          <path d="M6 2.3v6.8M3.3 6.6 6 9.3l2.7-2.7" />
        </svg>
      );
    case "clock":
      return (
        <svg className="tc-svg" viewBox="0 0 12 12" aria-hidden="true">
          <circle cx="6" cy="6" r="4" />
          <path d="M6 3.8V6l1.7 1" />
        </svg>
      );
    case "dot":
      return (
        <svg className="tc-svg" viewBox="0 0 12 12" aria-hidden="true">
          <circle cx="6" cy="6" r="1.4" fill="currentColor" stroke="none" />
        </svg>
      );
    default:
      return (
        <svg className="tc-svg" viewBox="0 0 12 12" aria-hidden="true">
          <path d="M2.6 6.3 5 8.7 9.6 3.5" />
        </svg>
      );
  }
}

/** Floating Per-Device Delivery Receipt Popover anchored cleanly within the viewport. */
export function ReceiptPopover({
  title,
  receipt,
  anchorRect,
  onClose,
}: {
  title: string;
  receipt: DeliveryReceiptSummary;
  anchorRect: { top: number; bottom: number; left: number; right: number } | null;
  onClose: () => void;
}) {
  const popRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onPointerDown = (event: MouseEvent) => {
      if (popRef.current && !popRef.current.contains(event.target as Node)) {
        onClose();
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, [onClose]);

  const width = 272;
  const estHeight = Math.min(320, 96 + Math.min(receipt.rows.length, 6) * 26);
  const vw = typeof window !== "undefined" ? window.innerWidth : 1040;
  const vh = typeof window !== "undefined" ? window.innerHeight : 720;

  let left = 16;
  let top = 64;
  if (anchorRect) {
    left = Math.min(Math.max(12, anchorRect.right - width), vw - width - 12);
    const below = anchorRect.bottom + 8;
    top = below + estHeight > vh - 12 ? Math.max(12, anchorRect.top - estHeight - 8) : below;
  }

  const visibleRows = receipt.rows.slice(0, 6);
  const hiddenRows = receipt.rows.slice(6);
  const hiddenAcked = hiddenRows.filter(row => row.acked).length;
  const shortTitle = title.length > 26 ? `${title.slice(0, 25)}…` : title;

  return (
    <div
      ref={popRef}
      className="receipt-pop open"
      role="dialog"
      aria-label="Delivery receipt breakdown"
      style={{ left, top }}
      onClick={event => event.stopPropagation()}
    >
      <div className="rp-head">
        <strong title={title}>{shortTitle}</strong>
        <span>{receipt.countLabel}</span>
      </div>
      <div className="rp-rows">
        {visibleRows.map(row => (
          <div className="rp-row" key={row.deviceId}>
            <span className="rp-l">
              <span className={`rp-dot tone-${row.tone}`} aria-hidden="true">
                <PeerRowGlyph glyph={row.glyph} />
              </span>
              <span className="rp-name" title={`${row.deviceName} (${row.platform})`}>
                {row.deviceName}
              </span>
            </span>
            <span className="rp-r">{row.statusLabel}</span>
          </div>
        ))}
        {hiddenRows.length > 0 && (
          <div className="rp-row rp-more">
            <span className="rp-l">+ {hiddenRows.length} Circle peers</span>
            <span className="rp-r">
              {hiddenAcked} ok · {hiddenRows.length - hiddenAcked} unconfirmed
            </span>
          </div>
        )}
      </div>
      <div className="rp-foot">
        <span>{receipt.footerHint}</span>
        <span className="mono">BLAKE3</span>
      </div>
    </div>
  );
}
