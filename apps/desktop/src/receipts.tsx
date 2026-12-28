import { attachmentLimit } from "./clipboard-policy";
import type {
  ClipboardDownloadPolicyState,
  PasteItemDto,
  PeerDto,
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
  gated: boolean;
  statusLabel: string;
  tone: PeerDeliveryTone;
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
  const paired = peers.filter(peer => !peer.is_self);
  const gatedSet = new Set(item.gated_peer_ids ?? []);
  const remotePeers = paired.filter(peer => !gatedSet.has(peer.device_id));
  const ackedSet = new Set(item.acked_peer_ids ?? []);

  const isAttachment = item.primary_type === "File" || item.primary_type === "Image";
  const uncached = isAttachment && !item.blob_cached_locally;
  const effectivePolicy = policy?.effective ?? null;
  const limitBytes = attachmentLimit(effectivePolicy);
  const limitLabel = limitBytes ? formatLimitShort(limitBytes) : null;
  const exceedsPolicyBytes = Boolean(
    uncached && limitBytes && item.total_size_bytes > limitBytes,
  );

  const ackedRemoteCount = remotePeers.filter(peer => ackedSet.has(peer.device_id)).length;
  const onlineRemoteCount = remotePeers.filter(peer => peer.connected).length;
  const remotePeerCount = remotePeers.length;
  const totalCircleCount = remotePeerCount + 1;
  const deliveredCount = (uncached ? 0 : 1) + ackedRemoteCount;

  let state: DeliveryReceiptState;
  if (uncached) {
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
    acked: !uncached,
    gated: false,
    statusLabel: uncached
      ? limitLabel && exceedsPolicyBytes
        ? `Not downloaded · over ${limitLabel}`
        : "Not downloaded"
      : selfIsOrigin
        ? "Copied here"
        : item.kept_offline
          ? "Kept offline"
          : "Saved here",
    tone: uncached ? "limit" : state === "all" ? "all" : "local",
  });

  const sortedRemotes = [...paired].sort(
    (a, b) =>
      Number(gatedSet.has(a.device_id)) - Number(gatedSet.has(b.device_id)) ||
      Number(b.device_id === item.origin_device_id) - Number(a.device_id === item.origin_device_id) ||
      Number(ackedSet.has(b.device_id)) - Number(ackedSet.has(a.device_id)) ||
      Number(b.connected) - Number(a.connected) ||
      a.device_name.localeCompare(b.device_name, undefined, { sensitivity: "base" }),
  );

  for (const peer of sortedRemotes) {
    const isOrigin = peer.device_id === item.origin_device_id;
    const gated = gatedSet.has(peer.device_id);
    const acked = !gated && ackedSet.has(peer.device_id);
    let statusLabel: string;
    let tone: PeerDeliveryTone;

    if (gated) {
      statusLabel = "Not shared with this device";
      tone = "local";
    } else if (acked) {
      statusLabel = isAttachment ? "Details received" : "Delivered";
      tone = state === "all" ? "all" : "online";
    } else {
      statusLabel = peer.connected ? "Online · not confirmed yet" : "Offline · not confirmed yet";
      tone = peer.connected ? "local" : "limit";
    }

    rows.push({
      deviceId: peer.device_id,
      deviceName: peer.device_name,
      platform: peer.platform,
      isSelf: false,
      isOrigin,
      connected: peer.connected,
      acked,
      gated,
      statusLabel,
      tone,
    });
  }

  const countLabel = `${deliveredCount}/${totalCircleCount}`;
  const others = remotePeerCount === 1 ? remotePeers[0].device_name : `${remotePeerCount} other devices`;
  // A peer acknowledges an attachment's record, not its bytes, so never call that "delivered".
  const verb = isAttachment ? "Details received by" : "Delivered to";

  let summaryText: string;
  if (uncached) {
    summaryText = exceedsPolicyBytes && limitLabel
      ? `Not downloaded · over your ${limitLabel} limit`
      : "Not downloaded yet";
  } else if (remotePeerCount === 0) {
    summaryText = "Only on this device";
  } else if (state === "all") {
    summaryText = `${verb} ${remotePeerCount === 1 ? others : `all ${others}`}`;
  } else if (state === "online") {
    summaryText = `${verb} ${ackedRemoteCount} of ${others}`;
  } else {
    summaryText = `Waiting to reach ${others}`;
  }

  const excluded = paired.length - remotePeerCount;
  const tooltip = excluded > 0
    ? `${summaryText} · not shared with ${excluded} ${excluded === 1 ? "device" : "devices"}`
    : summaryText;
  return {
    state,
    isOverLimit: exceedsPolicyBytes,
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
    rows,
  };
}

export interface ReceiptMark {
  kind: "waiting" | "remote";
  glyph: string;
  label: string;
}

/** List marker for clips that still need attention. Fully delivered and local-only clips show nothing. */
export function receiptMark(receipt: DeliveryReceiptSummary | null): ReceiptMark | null {
  if (!receipt) return null;
  if (receipt.state === "limit") return { kind: "remote", glyph: "↓", label: receipt.tooltip };
  if (receipt.remotePeerCount === 0 || receipt.state === "all") return null;
  return { kind: "waiting", glyph: "…", label: receipt.tooltip };
}
