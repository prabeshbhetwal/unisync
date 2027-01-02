import { useCallback, useEffect, useId, useMemo, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { open, save } from "@tauri-apps/plugin-dialog";
import QRCode from "qrcode";
import { api, DEVICE_TINTS, getDeviceTintSlot } from "./api";
import { AppearanceControls } from "./appearance";
import { Brand } from "./brand";
import { copyValue, formatSize, platformName, presenceDetail, timeAgo, Transport } from "./clips";
import { useDialog } from "./dialog";
import { describeError } from "./errors";
import {
  ArrowRightIcon,
  CheckIcon,
  ChevronDownIcon,
  ClipboardIcon,
  CloseIcon,
  CopyIcon,
  DownloadIcon,
  FolderIcon,
  KeyboardIcon,
  KeyIcon,
  LayersIcon,
  LockIcon,
  PlatformIcon,
  PlugIcon,
  PlusIcon,
  QrCodeIcon,
  RadarIcon,
  RefreshIcon,
  SearchIcon,
  SendIcon,
  ServerIcon,
  SettingsIcon,
  ShieldCheckIcon,
  ShieldKeyholeIcon,
  SpaceGlyph,
  SparklesIcon,
  TeamDiamondMark,
  TerminalIcon,
  TrashIcon,
  UndoIcon,
  UploadIcon,
  UsersGroupIcon,
  WifiIcon,
} from "./icons";
import { VerificationMotif } from "./motif";
import { BrowserExtensionCard, OtpSettingsSection } from "./OtpSettingsSection";
import { PastePermissionRow } from "./PastePermission";
import { RemotePhoneControlsCard } from "./RemotePhoneControlsCard";
import { resolveDeviceTintColor } from "./ShelfPopover";
import { detectOs, formatShortcut, recordShortcut } from "./shortcuts";
import { UNLIMITED_ATTACHMENT_BYTES } from "./clipboard-policy";
import type {
  Appearance,
  ClipboardDownloadMode,
  ClipboardDownloadPolicy,
  ClipboardDownloadPolicyState,
  DeviceSpaceRole,
  DiscoveredPeerDto,
  FileTransferDto,
  HotkeyPrefsDto,
  HotkeyPresetId,
  NearbyPairingPrompt,
  PairingJoinDetails,
  PairingOfferDto,
  PeerDto,
  PluginDto,
  SpaceId,
  SpaceRoutingMatchKind,
  SpaceRoutingRuleDto,
  SpacesStateDto,
  StatusDto,
  UpdateCheckDto,
  UpdateProgressDto,
} from "./types";
import { isOlderSpacesState } from "./types";
import type { Notify } from "./toasts";

type Run = (task: () => Promise<unknown>, success?: string) => Promise<boolean>;

export const MIB_BYTES = 1024 * 1024;
const TRANSPORT_ORDER = ["Lan", "MeshVpn", "P2pIroh", "OfflineRelay", null] as const;
const OS = detectOs();
const IS_MAC = OS === "mac";
const IS_LINUX = OS === "linux";
const AUTO_POP_UNAVAILABLE = "Not available. UniSync can't tell for sure when another app has pasted, so it could skip a clip. Use the Paste next shortcut instead.";
const MIN_BACKUP_PASSPHRASE = 12;
const MATCH_KIND_LABELS: Record<SpaceRoutingMatchKind, string> = {
  app_id: "App",
  domain: "Website",
  browser_profile: "Browser profile",
  wifi_ssid: "Wi-Fi network",
  os_focus: "Focus mode",
  schedule: "Hours",
};
const TRANSFER_LABELS: Record<string, string> = {
  offered: "Waiting for an answer",
  accepted: "Starting",
  transferring: "In progress",
  completed: "Finished",
  declined: "Declined",
  cancelled: "Cancelled",
  failed: "Failed",
};

export type SettingsTabId =
  | "general"
  | "spaces"
  | "hotkeys"
  | "clipboard"
  | "otp"
  | "transfers"
  | "developer"
  | "updates";

// =============================================================================
// Preserved Shared Helpers (migrated from legacy workspace.tsx)
// =============================================================================

export function defaultLimitMibForPlatform(_platform: string): number {
  return 100;
}

export function formatPolicyLimit(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const gib = 1024 * 1024 * 1024;
  if (bytes >= gib && bytes % gib === 0) return `${bytes / gib} GB`;
  if (bytes >= MIB_BYTES) {
    const mb = bytes / MIB_BYTES;
    return Number.isInteger(mb) ? `${mb} MB` : `${Number(mb.toFixed(1))} MB`;
  }
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${Math.round(bytes)} B`;
}

export function describeClipboardPolicy(policy: ClipboardDownloadPolicy): string {
  switch (policy.mode) {
    case "off":
      return "Off (history only)";
    case "text_only":
      return "Text and links only";
    case "size_limit":
      if (policy.limit_bytes === UNLIMITED_ATTACHMENT_BYTES) return "Text + attachments · Unlimited";
      return `Text + attachments up to ${formatPolicyLimit(policy.limit_bytes)}`;
  }
}

export function limitBytesToMibInput(bytes: number, platform: string): string {
  if (Number.isInteger(bytes) && bytes > 0 && bytes !== UNLIMITED_ATTACHMENT_BYTES) {
    // One byte is 5^20 / 10^20 MiB. Keep existing byte limits exact, even below 1 KB.
    const whole = Math.floor(bytes / MIB_BYTES);
    const fraction = (BigInt(bytes % MIB_BYTES) * 5n ** 20n).toString().padStart(20, "0").replace(/0+$/, "");
    return String(whole) + (fraction ? "." + fraction : "");
  }
  return String(defaultLimitMibForPlatform(platform));
}

export function buildClipboardPolicy(
  mode: ClipboardDownloadMode,
  limitMibRaw: string,
  limited = true,
): { policy: ClipboardDownloadPolicy | null; error: string | null } {
  if (mode === "off" || mode === "text_only") {
    return { policy: { mode, limit_bytes: 0 }, error: null };
  }
  if (mode !== "size_limit") return { policy: null, error: "Unknown clipboard rule." };
  if (!limited) return { policy: { mode, limit_bytes: UNLIMITED_ATTACHMENT_BYTES }, error: null };

  const value = limitMibRaw.trim().replace(",", ".");
  if (/^(?:[0-9]{1,10}(?:\.[0-9]{1,20})?|\.[0-9]{1,20})$/.test(value)) {
    const [whole, fraction = ""] = value.split(".");
    // Round down to whole bytes without passing through floating point.
    const bytes = BigInt(whole + fraction) * BigInt(MIB_BYTES) / (10n ** BigInt(fraction.length));
    if (bytes > 0n && bytes < BigInt(UNLIMITED_ATTACHMENT_BYTES)) {
      return { policy: { mode, limit_bytes: Number(bytes) }, error: null };
    }
  }
  return { policy: null, error: "Enter a positive size in MB, at least 1 byte and below 8 PB." };
}

export function formatCountdown(seconds: number): string {
  const clamped = Math.max(0, Math.floor(seconds));
  return `${Math.floor(clamped / 60)}:${String(clamped % 60).padStart(2, "0")}`;
}

export function deviceInitials(name: string): string {
  const cleaned = name.trim();
  if (!cleaned) return "?";
  const words = cleaned.replace(/['’]s\b/gi, "").split(/[\s\-_./]+/).filter(Boolean);
  if (words.length >= 2) {
    return ((words[0][0] ?? "") + (words[1][0] ?? "")).toUpperCase();
  }
  return cleaned.slice(0, 2).toUpperCase();
}

export function sortNearbyPeers(
  peers: DiscoveredPeerDto[],
  pairedIds: ReadonlySet<string>,
): DiscoveredPeerDto[] {
  const seen = new Set<string>();
  const filtered: DiscoveredPeerDto[] = [];
  for (const peer of peers) {
    if (pairedIds.has(peer.device_id) || seen.has(peer.device_id)) continue;
    seen.add(peer.device_id);
    filtered.push(peer);
  }
  return filtered.sort(
    (a, b) =>
      Number(b.supports_nearby_pairing) - Number(a.supports_nearby_pairing) ||
      a.device_name.localeCompare(b.device_name, undefined, { sensitivity: "base" }),
  );
}

export function sortCirclePeers(peers: PeerDto[]): PeerDto[] {
  return [...peers].sort(
    (a, b) =>
      Number(b.is_self) - Number(a.is_self) ||
      Number(b.connected) - Number(a.connected) ||
      TRANSPORT_ORDER.indexOf(a.transport_tier) - TRANSPORT_ORDER.indexOf(b.transport_tier) ||
      Number(b.seen_on_lan) - Number(a.seen_on_lan) ||
      a.device_name.localeCompare(b.device_name, undefined, { sensitivity: "base" }),
  );
}

export function peerPresenceSummary(peer: PeerDto, now = Date.now()) {
  if (peer.is_self) {
    return { statusLabel: "This device", detail: `${platformName(peer.platform)} · This device`, online: true };
  }
  if (peer.connected) {
    const tier =
      peer.transport_tier === "Lan"
        ? "On your network"
        : peer.transport_tier === "MeshVpn"
          ? "Connected by VPN"
          : peer.transport_tier === "P2pIroh"
            ? "Connected over the internet"
            : peer.transport_tier === "OfflineRelay"
              ? "Connected by relay"
              : "Online";
    const latency = peer.latency_ms != null ? ` · ${peer.latency_ms.toFixed(1)} ms` : "";
    return { statusLabel: tier, detail: `${platformName(peer.platform)} · ${tier}${latency}`, online: true };
  }
  if (peer.last_error?.includes("update the peer to reconcile")) {
    return { statusLabel: "Update needed", detail: `${platformName(peer.platform)} · Update and reopen UniSync on this device`, online: false };
  }
  if (peer.seen_on_lan) {
    return { statusLabel: "Nearby", detail: `${platformName(peer.platform)} · Nearby, not connected`, online: false };
  }
  const lastTs = peer.last_seen_ms ?? peer.last_connected_ms;
  return {
    statusLabel: "Offline",
    detail: lastTs ? `${platformName(peer.platform)} · Last seen ${timeAgo(lastTs, now)}` : `${platformName(peer.platform)} · Offline`,
    online: false,
  };
}

function formatRate(bps: number) {
  if (!Number.isFinite(bps) || bps <= 0) return "—";
  return formatSize(bps) + "/s";
}

function formatEta(secs: number | null) {
  if (secs == null || !Number.isFinite(secs) || secs < 0) return "";
  if (secs < 60) return Math.ceil(secs) + "s left";
  return `${Math.floor(secs / 60)}m ${Math.ceil(secs % 60)}s left`;
}

function passphraseStrength(passphrase: string): { label: string; color: string } | null {
  const trimmed = passphrase.trim();
  if (!trimmed) return null;
  let score = 0;
  if (trimmed.length >= 10) score += 1;
  if (trimmed.length >= 14) score += 1;
  if (/[a-z]/.test(trimmed) && /[A-Z]/.test(trimmed)) score += 1;
  if (/\d/.test(trimmed)) score += 1;
  if (/[^a-zA-Z0-9\s]/.test(trimmed)) score += 1;
  if (trimmed.length < MIN_BACKUP_PASSPHRASE) {
    return { label: `Use at least ${MIN_BACKUP_PASSPHRASE} characters`, color: "var(--sig-rose)" };
  }
  if (score <= 3) return { label: "Good passphrase", color: "var(--sig-amber)" };
  return { label: "Strong passphrase", color: "var(--sig-em)" };
}

function renderReleaseNotes(raw: string): ReactNode {
  const clean = raw
    .replace(/<[^>]+>/g, " ")
    .replace(/&amp;/g, "&")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .trim();
  const lines = clean.split(/\r?\n/).map(l => l.trim()).filter(Boolean).slice(0, 12);
  if (!lines.length) return null;
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12, color: "var(--ink-2)" }}>
      {lines.map((line, idx) => (
        <div key={idx}>{line}</div>
      ))}
    </div>
  );
}

// =============================================================================
// Shared Aether Modals (Confirm, Incoming Pairing Approval, Pair Device Sheet)
// =============================================================================

export function ConfirmModal({
  title,
  description,
  confirm,
  cancel,
  action = "Confirm",
  destructive = true,
}: {
  title: string;
  description: string;
  confirm: () => void;
  cancel: () => void;
  action?: string;
  destructive?: boolean;
}) {
  const dialog = useRef<HTMLDivElement>(null);
  const descriptionId = useId();
  useDialog(dialog, { onClose: cancel });

  return (
    <div ref={dialog} className="modal-scrim" role="alertdialog" aria-modal="true" aria-label={title} aria-describedby={descriptionId} onClick={cancel}>
      <div className="modal-glass" style={{ maxWidth: 420 }} onClick={e => e.stopPropagation()}>
        <strong style={{ fontSize: 14 }}>{title}</strong>
        <p id={descriptionId} style={{ fontSize: 12, color: "var(--ink-2)", lineHeight: 1.5 }}>{description}</p>
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 6, marginTop: 4 }}>
          <button type="button" className="btn sm" data-autofocus onClick={cancel}>Cancel</button>
          <button type="button" className={`btn sm ${destructive ? "danger" : "pri"}`} onClick={confirm}>{action}</button>
        </div>
      </div>
    </div>
  );
}

/** Names the clips a backup left out, or nothing when it has them all. */
function skippedClips(skipped: readonly { itemId: string; fileName: string | null }[]): string | undefined {
  if (!skipped.length) return undefined;
  const names = skipped.flatMap(item => item.fileName ? [item.fileName] : []);
  const shown = names.slice(0, 3).join(", ");
  const more = names.length > 3 ? ` and ${names.length - 3} more` : "";
  return `${skipped.length} ${skipped.length === 1 ? "clip was" : "clips were"} left out${shown ? `: ${shown}${more}` : ""}`;
}

export function PairingRequestDialog({ prompt, run, onTeam }: { prompt: NearbyPairingPrompt; run: Run; onTeam: () => void }) {
  const [busy, setBusy] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  // This can open while someone is typing, so no button takes focus and Escape is not an answer.
  const dialog = useRef<HTMLDivElement>(null);
  useDialog(dialog, { onClose: () => {} });
  const remainingSecs = prompt.expires_at_ms
    ? Math.max(0, Math.ceil((prompt.expires_at_ms - now) / 1000))
    : null;

  useEffect(() => {
    if (!prompt.expires_at_ms) return;
    const t = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, [prompt.expires_at_ms]);

  async function respond(approve: boolean) {
    setBusy(true);
    await run(() => api.respondToNearbyPairing(prompt.request_id, approve));
    setBusy(false);
  }

  const digits = prompt.verification_code.replace(/\s+/g, "").split("").filter(Boolean);
  const compares = digits.length > 0;
  const expired = remainingSecs === 0;

  if (prompt.approved) {
    return (
      <div ref={dialog} className="modal-scrim" role="dialog" aria-modal="true" aria-label="Waiting for the other device">
        <div className="modal-glass" style={{ maxWidth: 440 }}>
          <strong style={{ fontSize: 14 }}>Now confirm on {prompt.device_name}</strong>
          <div role="status" style={{ fontSize: 12, color: "var(--ink-2)" }}>
            {expired
              ? "This request has expired. Start pairing again."
              : `You approved${compares ? ` code ${prompt.verification_code}` : ""}. Pairing finishes when the other device approves too.`}
          </div>
          <div style={{ display: "flex", justifyContent: "flex-end" }}>
            <button type="button" className="btn sm" disabled={busy} onClick={() => void respond(false)}>Cancel</button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div ref={dialog} className="modal-scrim" role="dialog" aria-modal="true" aria-label={prompt.incoming ? "Incoming pairing request" : "Confirm pairing"}>
      <div className="modal-glass" style={{ maxWidth: 440 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <VerificationMotif seed={prompt.verification_code || prompt.request_id} size={42} />
          <div>
            <strong style={{ fontSize: 14 }}>Is {prompt.device_name} your own device?</strong>
            <div style={{ fontSize: 12, color: "var(--ink-2)", marginTop: 2 }}>
              {platformName(prompt.platform)} · {compares
                ? "Approve only if the other device shows the same six digits."
                : "This device used your PIN or QR code and wants to join."} Personal pairing shares clipboard history, including past items. For someone else, decline personal pairing and invite them to a team.
            </div>
          </div>
        </div>
        {compares && !expired && <div className="split-flap-row" aria-label={`Verification code ${digits.join(" ")}`}>
          <div className="flap-grp">
            {digits.slice(0, 3).map((d, i) => <div className="flap-digit" key={i}>{d}</div>)}
          </div>
          <div className="flap-grp">
            {digits.slice(3, 6).map((d, i) => <div className="flap-digit" key={i}>{d}</div>)}
          </div>
        </div>}
        {remainingSecs !== null && (
          <div style={{ fontSize: 12, color: "var(--ink-3)", textAlign: "center" }}>
            {expired ? "This request has expired. Start pairing again." : `Expires in ${formatCountdown(remainingSecs)}`}
          </div>
        )}
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 6 }}>
          <button type="button" className="btn sm" disabled={busy} onClick={() => void respond(false)}>
            {prompt.incoming ? "Decline" : "Cancel"}
          </button>
          {prompt.incoming && <button type="button" className="btn sm cyan" disabled={busy || expired} onClick={async () => {
            setBusy(true);
            if (await run(() => api.respondToNearbyPairing(prompt.request_id, false))) onTeam();
            else setBusy(false);
          }}>Invite to Teams instead</button>}
          <button type="button" className="btn sm pri" disabled={busy || expired} onClick={() => void respond(true)}>
            <ShieldCheckIcon size={13} /> Sync my history
          </button>
        </div>
      </div>
    </div>
  );
}

/** What joining would do, read and agreed to before anything is sent to the other device. */
export function JoinReview({ details, address, joining, onBack, onJoin }: {
  details: PairingJoinDetails;
  /** Where the PIN is sent. Missing when a pairing link is used. */
  address?: string;
  joining: boolean;
  onBack: () => void;
  onJoin: () => void;
}) {
  const others = details.other_circle_members;
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 9, textAlign: "left" }} role="group" aria-label="Confirm joining">
      <strong style={{ fontSize: 13 }}>
        {address !== undefined
          ? `Join the device at ${address}?`
          : details.device_name ? `Join “${details.device_name}”?` : "Join a device that didn’t give a readable name?"}
      </strong>
      <div style={{ fontSize: 12, color: "var(--ink-2)" }}>
        Personal pairing shares clipboard history, including past items. Only join a device you own.
        {details.leaves_circle && ` This device will leave its current group and stop syncing with ${others} other device${others === 1 ? "" : "s"}.`}
      </div>
      {joining && <div role="status" style={{ fontSize: 12 }}>Approve this device on the other one to finish.</div>}
      <div style={{ display: "flex", justifyContent: "flex-end", gap: 6 }}>
        <button type="button" className="btn sm" disabled={joining} onClick={onBack}>Back</button>
        <button type="button" className="btn sm pri" disabled={joining} onClick={onJoin}>
          {joining ? "Pairing…" : details.leaves_circle ? "Leave and join" : "Join"}
        </button>
      </div>
    </div>
  );
}

type JoinInput = { mode: "pin"; address: string; pin: string } | { mode: "qr"; uri: string };
const pairingTabs = ["radar", "offer", "join"] as const;

export function PairDeviceModal({
  open: isOpen,
  onClose,
  status,
  nearby,
  onRefreshNearby,
  onOpenTeamJoin,
  run,
  notify,
}: {
  open: boolean;
  onClose: () => void;
  status: StatusDto;
  nearby: DiscoveredPeerDto[];
  onRefreshNearby: () => Promise<void>;
  onOpenTeamJoin: () => void;
  run: Run;
  notify: Notify;
}) {
  const [tab, setTab] = useState<"radar" | "offer" | "join">("radar");
  const pairingId = useId();
  const [offerMode, setOfferMode] = useState<"QrSecret" | "Pin6">("Pin6");
  const [offer, setOffer] = useState<PairingOfferDto | null>(null);
  const [qrUrl, setQrUrl] = useState("");
  const [offerBusy, setOfferBusy] = useState(false);
  const [offerError, setOfferError] = useState<{ message: string; locked: boolean } | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const [refreshing, setRefreshing] = useState(false);
  const [requestingId, setRequestingId] = useState<string | null>(null);
  const [joinMode, setJoinMode] = useState<"pin" | "qr">("pin");
  const [addr, setAddr] = useState("");
  const [pin, setPin] = useState("");
  const [uri, setUri] = useState("");
  const [joining, setJoining] = useState(false);
  // What was typed is kept with the answer about it, so only what was reviewed can be joined.
  const [review, setReview] = useState<{ details: PairingJoinDetails; input: JoinInput } | null>(null);
  const reviewRequest = useRef(0);
  useLayoutEffect(() => {
    reviewRequest.current += 1;
    setReview(null);
  }, [isOpen, tab, joinMode, addr, pin, uri]);

  const dialog = useRef<HTMLDivElement>(null);
  useDialog(dialog, { open: isOpen, onClose });

  const pairedIds = useMemo(() => new Set(status.peers.map(p => p.device_id)), [status.peers]);
  const unpairedNearby = useMemo(() => sortNearbyPeers(nearby, pairedIds), [nearby, pairedIds]);

  const issueOffer = useCallback(async (mode: "QrSecret" | "Pin6") => {
    setOfferBusy(true);
    setOfferError(null);
    try {
      const next = await api.startPairingAcceptor(mode);
      setOffer(next);
      setNow(Date.now());
    } catch (err) {
      const { message, raw } = describeError(err);
      setOfferError({ message, locked: /lockout|locked/i.test(raw) });
      setOffer(null);
    } finally {
      setOfferBusy(false);
    }
  }, []);

  useEffect(() => {
    if (!isOpen) return;
    return () => {
      void api.cancelPairingAcceptor(null).catch(() => {});
    };
  }, [isOpen]);

  useEffect(() => {
    if (!isOpen || tab !== "offer") return;
    void issueOffer(offerMode);
  }, [isOpen, tab, offerMode, issueOffer]);

  useEffect(() => {
    if (!isOpen || !offer) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [isOpen, offer]);

  // Auto-rotate 6-digit PIN when expired while offer tab is visible
  useEffect(() => {
    if (!isOpen || tab !== "offer" || offerMode !== "Pin6" || !offer) return;
    const delay = Math.max(400, offer.expires_at_ms - Date.now() + 120);
    const timer = window.setTimeout(() => void issueOffer("Pin6"), delay);
    return () => window.clearTimeout(timer);
  }, [isOpen, tab, offerMode, offer, issueOffer]);

  useEffect(() => {
    let alive = true;
    if (offer?.mode === "QrSecret" && offer.qr_uri) {
      void QRCode.toDataURL(offer.qr_uri, {
        width: 176,
        margin: 2,
        errorCorrectionLevel: "M",
        color: { dark: "#07090C", light: "#FFFFFF" },
      }).then(
        val => { if (alive) setQrUrl(val); },
        () => { if (alive) setQrUrl(""); },
      );
    } else {
      setQrUrl("");
    }
    return () => { alive = false; };
  }, [offer]);

  if (!isOpen) return null;

  const expirySecs = offer ? Math.max(0, Math.ceil((offer.expires_at_ms - now) / 1000)) : 0;
  const live = expirySecs > 0;
  // The clock on screen can lag after sleep, so check again before a code leaves this window.
  function copyOffer(value: string, title: string) {
    if (!offer || offer.expires_at_ms <= Date.now()) {
      setNow(Date.now());
      return;
    }
    copyValue(value, notify, title);
  }
  const selfEndpoint = offer?.listen_addr || status.peers.find(p => p.is_self)?.endpoints[0] || status.quic_addr;

  // Nothing is sent to the other device before the user has read who it is and what changes.
  async function reviewJoin() {
    const request = ++reviewRequest.current;
    const input: JoinInput = joinMode === "pin"
      ? { mode: "pin", address: addr.trim(), pin: pin.trim() }
      : { mode: "qr", uri: uri.trim() };
    await run(async () => {
      try {
        const details = await api.pairingJoinDetails(input.mode === "qr" ? input.uri : undefined);
        if (request !== reviewRequest.current) return;
        if (details.expired) throw new Error("This pairing link has expired. Create a new one on the other device.");
        setReview({ details, input });
      } catch (error) {
        // Nobody is waiting for an answer about something that has changed since.
        if (request === reviewRequest.current) throw error;
      }
    });
  }

  async function handleJoinSubmit({ details, input }: { details: PairingJoinDetails; input: JoinInput }) {
    setJoining(true);
    await run(async () => {
      const name = input.mode === "pin"
        ? await api.pairWithPin(input.address, input.pin, details)
        : await api.pairWithQrUri(input.uri, details);
      notify("Device paired", name);
      setAddr("");
      setPin("");
      setUri("");
      onClose();
    });
    setReview(null);
    setJoining(false);
  }

  return (
    <div ref={dialog} className="modal-scrim" role="dialog" aria-modal="true" aria-label="Sync my own devices" onClick={onClose}>
      <div className="modal-glass" style={{ maxWidth: 500 }} onClick={e => e.stopPropagation()}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 7, fontSize: 14, fontWeight: 600 }}>
            <RadarIcon size={16} active color="var(--sig-em)" />
            <span>Sync my own devices</span>
          </div>
          <button type="button" className="btn xs icon-only" aria-label="Close pairing dialog" onClick={onClose}>
            <CloseIcon size={13} />
          </button>
        </div>

        <div
          className="seg"
          style={{ alignSelf: "flex-start" }}
          role="tablist"
          aria-label="Pairing method"
          onKeyDown={e => {
            if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
            const idx = pairingTabs.indexOf(tab);
            let nextIdx = -1;
            if (e.key === "ArrowRight") nextIdx = (idx + 1) % pairingTabs.length;
            else if (e.key === "ArrowLeft") nextIdx = (idx - 1 + pairingTabs.length) % pairingTabs.length;
            else if (e.key === "Home") nextIdx = 0;
            else if (e.key === "End") nextIdx = pairingTabs.length - 1;
            if (nextIdx === -1) return;
            e.preventDefault();
            setTab(pairingTabs[nextIdx]);
            e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]')[nextIdx]?.focus();
          }}
        >
          <button
            type="button"
            id={`${pairingId}-tab-radar`}
            role="tab"
            aria-selected={tab === "radar"}
            aria-controls={`${pairingId}-panel-radar`}
            tabIndex={tab === "radar" ? 0 : -1}
            className={tab === "radar" ? "on" : ""}
            onClick={() => setTab("radar")}
          >
            Nearby ({unpairedNearby.length})
          </button>
          <button
            type="button"
            id={`${pairingId}-tab-offer`}
            role="tab"
            aria-selected={tab === "offer"}
            aria-controls={`${pairingId}-panel-offer`}
            tabIndex={tab === "offer" ? 0 : -1}
            className={tab === "offer" ? "on" : ""}
            onClick={() => setTab("offer")}
          >
            Show PIN / QR
          </button>
          <button
            type="button"
            id={`${pairingId}-tab-join`}
            role="tab"
            aria-selected={tab === "join"}
            aria-controls={`${pairingId}-panel-join`}
            tabIndex={tab === "join" ? 0 : -1}
            className={tab === "join" ? "on" : ""}
            onClick={() => setTab("join")}
          >
            Enter PIN / Link
          </button>
        </div>

        {pairingTabs.filter(id => id !== tab).map(id => (
          <div key={id} role="tabpanel" id={`${pairingId}-panel-${id}`} aria-labelledby={`${pairingId}-tab-${id}`} hidden />
        ))}
        {tab === "radar" && (
          <div role="tabpanel" id={`${pairingId}-panel-radar`} aria-labelledby={`${pairingId}-tab-radar`} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
              <span className="caps">Personal pairing shares clipboard history, including past items.</span>
              <button
                type="button"
                className="btn xs"
                disabled={refreshing}
                onClick={async () => {
                  setRefreshing(true);
                  try {
                    await onRefreshNearby();
                  } catch (err) {
                    notify("Couldn't look for nearby devices", describeError(err).message);
                  } finally {
                    setRefreshing(false);
                  }
                }}
              >
                <RefreshIcon size={11} /> {refreshing ? "Scanning…" : "Refresh"}
              </button>
            </div>
            {unpairedNearby.length === 0 ? (
              <div className="radar-peer" style={{ justifyContent: "flex-start" }}>
                <WifiIcon size={18} color="var(--sig-em)" />
                <div>
                  <div style={{ fontSize: 12, fontWeight: 600 }}>Listening for nearby UniSync devices…</div>
                  <div style={{ fontSize: 12, color: "var(--ink-3)", marginTop: 2 }}>
                    Open UniSync on another device on the same Wi-Fi, or switch to Show PIN / QR.
                  </div>
                </div>
              </div>
            ) : (
              unpairedNearby.map(peer => (
                <div className="radar-peer" key={peer.device_id}>
                  <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0 }}>
                    <VerificationMotif seed={peer.device_id} compact />
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 13, fontWeight: 600, display: "flex", alignItems: "center", gap: 6 }}>
                        <span className="trunc">{peer.device_name}</span>
                        <span style={{ fontSize: 12, color: "var(--ink-3)" }}>{platformName(peer.platform)}</span>
                      </div>
                      <div className="trunc" style={{ fontSize: 12, color: "var(--sig-em)" }}>
                        {peer.supports_nearby_pairing ? "Approval required" : "Use a PIN"}
                      </div>
                    </div>
                  </div>
                  <button
                    type="button"
                    className={`btn sm ${peer.supports_nearby_pairing ? "pri" : ""}`}
                    disabled={Boolean(requestingId)}
                    onClick={async () => {
                      if (peer.supports_nearby_pairing) {
                        setRequestingId(peer.device_id);
                        await run(() => api.requestNearbyPairing(peer.device_id), `Paired ${peer.device_name}`);
                        setRequestingId(null);
                      } else {
                        setAddr(peer.addr);
                        setJoinMode("pin");
                        setTab("join");
                        document.getElementById(`${pairingId}-tab-join`)?.focus();
                      }
                    }}
                  >
                    {requestingId === peer.device_id ? "Waiting…" : peer.supports_nearby_pairing ? "Sync history" : "Use PIN"}
                  </button>
                </div>
              ))
            )}
          </div>
        )}

        {tab === "offer" && (
          <div role="tabpanel" id={`${pairingId}-panel-offer`} aria-labelledby={`${pairingId}-tab-offer`} style={{ display: "flex", flexDirection: "column", gap: 9 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
              <div className="seg">
                <button type="button" className={offerMode === "Pin6" ? "on" : ""} onClick={() => setOfferMode("Pin6")}>
                  <KeyIcon size={12} /> 6-Digit PIN
                </button>
                <button type="button" className={offerMode === "QrSecret" ? "on" : ""} onClick={() => setOfferMode("QrSecret")}>
                  <QrCodeIcon size={12} /> QR Code
                </button>
              </div>
              <button type="button" className="btn xs" disabled={offerBusy} onClick={() => void issueOffer(offerMode)}>
                <RefreshIcon size={11} /> New code
              </button>
            </div>
            {offerError && (
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, color: "var(--sig-rose)", fontSize: 12 }}>
                <span role="alert">{offerError.message}</span>
                {offerError.locked && (
                  <button
                    type="button"
                    className="btn xs amb"
                    onClick={() => void run(() => api.resetPairingLockout(), "You can pair again").then(ok => { if (ok) void issueOffer(offerMode); })}
                  >
                    Allow pairing again
                  </button>
                )}
              </div>
            )}
            {offerMode === "Pin6" && offer?.pin6 && (
              <div style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 8, padding: "10px 0" }}>
                {live && <div className="split-flap-row">
                  <div className="flap-grp">
                    {offer.pin6.slice(0, 3).split("").map((d, i) => <div className="flap-digit" key={i}>{d}</div>)}
                  </div>
                  <div className="flap-grp">
                    {offer.pin6.slice(3, 6).split("").map((d, i) => <div className="flap-digit" key={i}>{d}</div>)}
                  </div>
                </div>}
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <span style={{ fontSize: 12, color: "var(--ink-3)" }}>
                    {live ? `Changes in ${formatCountdown(expirySecs)}` : "Getting a new PIN…"}
                  </span>
                  {live && <button type="button" className="btn xs" onClick={() => copyOffer(offer.pin6!, "Pairing PIN copied")}>
                    <CopyIcon size={11} /> Copy PIN
                  </button>}
                </div>
              </div>
            )}
            {offerMode === "QrSecret" && (
              <div style={{ display: "flex", alignItems: "center", gap: 14, padding: 10, borderRadius: 12, background: "var(--surface-well)" }}>
                {qrUrl && live ? (
                  <img src={qrUrl} alt="Pairing QR" style={{ width: 124, height: 124, borderRadius: 8, background: "#fff", padding: 4 }} />
                ) : (
                  <div style={{ width: 124, height: 124, borderRadius: 8, background: "var(--surface-2)", display: "flex", alignItems: "center", justifyContent: "center" }}>
                    <QrCodeIcon size={28} />
                  </div>
                )}
                <div style={{ display: "flex", flexDirection: "column", gap: 6, minWidth: 0 }}>
                  <strong style={{ fontSize: 12 }}>Scan with UniSync mobile or desktop</strong>
                  <span style={{ fontSize: 12, color: "var(--ink-3)" }}>
                    {!offer ? "Making a code…" : live ? `Expires in ${formatCountdown(expirySecs)}` : "This code has expired. Choose New code."}
                  </span>
                  {offer?.qr_uri && live && (
                    <button type="button" className="btn xs" onClick={() => copyOffer(offer.qr_uri!, "Pairing link copied")}>
                      <CopyIcon size={11} /> Copy Pairing Link
                    </button>
                  )}
                </div>
              </div>
            )}
            <div className="dev-row">
              <div style={{ minWidth: 0 }}>
                <div className="caps">This device's address</div>
                <div className="trunc" style={{ fontSize: 12 }}>{selfEndpoint}</div>
              </div>
              <button type="button" className="btn xs" onClick={() => copyValue(selfEndpoint, notify, "Address copied")}>
                <CopyIcon size={11} /> Copy
              </button>
            </div>
          </div>
        )}

        {tab === "join" && (
          <div role="tabpanel" id={`${pairingId}-panel-join`} aria-labelledby={`${pairingId}-tab-join`}>
          {review ? (
            <JoinReview details={review.details} address={review.input.mode === "pin" ? review.input.address : undefined} joining={joining}
              onBack={() => setReview(null)} onJoin={() => void handleJoinSubmit(review)} />
          ) : (
          <form
            style={{ display: "flex", flexDirection: "column", gap: 9 }}
            onSubmit={e => {
              e.preventDefault();
              void reviewJoin();
            }}
          >
            <div className="seg" style={{ alignSelf: "flex-start" }}>
              <button type="button" className={joinMode === "pin" ? "on" : ""} onClick={() => setJoinMode("pin")}>
                Address + 6-Digit PIN
              </button>
              <button type="button" className={joinMode === "qr" ? "on" : ""} onClick={() => setJoinMode("qr")}>
                Pairing Link
              </button>
            </div>
            {joinMode === "pin" ? (
              <>
                <input
                  value={addr}
                  onChange={e => setAddr(e.target.value)}
                  placeholder="Device address (e.g. 192.168.1.42:41833) or remote ID"
                  aria-label="Device address"
                />
                <input
                  className="mono"
                  value={pin}
                  maxLength={6}
                  onChange={e => setPin(e.target.value.replace(/\D/g, "").slice(0, 6))}
                  placeholder="6-digit PIN"
                  aria-label="6-digit pairing PIN"
                />
              </>
            ) : (
              <input
                className="mono"
                value={uri}
                onChange={e => setUri(e.target.value)}
                placeholder="Paste the pairing link (unisync://…)"
                aria-label="Pairing link"
              />
            )}
            <button
              type="submit"
              className="btn sm pri"
              disabled={joining || (joinMode === "pin" ? pin.length !== 6 || !addr.trim() : !uri.trim())}
            >
              Continue <ArrowRightIcon size={12} />
            </button>
          </form>
          )}
          </div>
        )}

        <div className="ws-settings-divider" />
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <button
            type="button"
            className="btn xs cyan"
            onClick={() => {
              onOpenTeamJoin();
            }}
          >
            <TeamDiamondMark size={9} /> Sharing with someone else? Join or create a team
          </button>
          <button type="button" className="btn xs" onClick={onClose}>Done</button>
        </div>
      </div>
    </div>
  );
}

// =============================================================================
// Main Settings Modal / Sheet (100% Existing Settings + Aether v5.1 Spaces & Hotkeys)
// =============================================================================

export interface SettingsModalProps {
  open: boolean;
  initialTab?: SettingsTabId;
  focusPairButton?: boolean;
  onPairButtonFocused?: () => void;
  returnFocusTo?: RefObject<HTMLElement | null>;
  onClose: () => void;
  status: StatusDto;
  appearance: Appearance;
  changeAppearance: (value: Appearance) => void;
  spacesState: SpacesStateDto;
  /** Returns what is shown now, which is not `next` when something newer got there first. */
  onSpacesStateChange: (next: SpacesStateDto) => SpacesStateDto | void;
  hotkeyPrefs: HotkeyPrefsDto;
  onHotkeyPrefsChange: (next: HotkeyPrefsDto) => void;
  /** Optional host-sequenced hotkey save handler shared with host reads. */
  onSaveHotkeyPrefs?: (next: HotkeyPrefsDto) => Promise<boolean>;
  /** True when the host (App) already owns sequenced remote-settings-changed hotkey sync. */
  hotkeySyncManagedByHost?: boolean;
  onClipboardPolicyChange: (next: ClipboardDownloadPolicyState) => void;
  transfers: FileTransferDto[];
  onRefreshTransfers?: () => Promise<void>;
  plugins: PluginDto[];
  onRefreshPlugins: () => Promise<void>;
  updateInfo: UpdateCheckDto | null;
  updateProgress: UpdateProgressDto | null;
  checkingUpdate: boolean;
  installingUpdate: boolean;
  onCheckUpdates: (interactiveNative?: boolean) => Promise<void>;
  onInstallUpdate: () => Promise<void>;
  onOpenPairDevice: () => void;
  run: Run;
  notify: Notify;
  removeUnpinned: () => void;
}

const HOTKEY_PRESETS: Record<
  HotkeyPresetId,
  { name: string; subtitle: string; copied_stack: string; quick_shelf: string; paste_next: string }
> = {
  standard: {
    name: "Standard",
    subtitle: IS_MAC
      ? "Uses ⇧⌘V for the Quick Shelf, which replaces plain-text paste in apps that use it"
      : "Copied Stack, Quick Shelf and pasting the next queued clip",
    copied_stack: "Alt+Shift+V",
    quick_shelf: IS_MAC ? "Command+Shift+V" : IS_LINUX ? "Super+Shift+V" : "Ctrl+Shift+V",
    paste_next: IS_MAC ? "Control+Shift+V" : "Ctrl+Alt+Shift+V",
  },
  plain_text_purist: {
    name: "Keep plain-text paste",
    subtitle: IS_MAC
      ? "Default on Mac. Keeps ⇧⌘V free for plain-text paste and puts Quick Shelf on ⌥⇧S."
      : `Many apps paste plain text with ${formatShortcut("CmdOrCtrl+Shift+V", OS)}. This moves the Quick Shelf to other keys.`,
    copied_stack: "Alt+Shift+V",
    quick_shelf: "Alt+Shift+S",
    paste_next: IS_MAC ? "Control+Shift+V" : "Ctrl+Alt+Shift+V",
  },
  stack_only: {
    name: "Copied Stack only",
    subtitle: "No shortcut for the Quick Shelf",
    copied_stack: "Alt+Shift+V",
    quick_shelf: "",
    paste_next: IS_MAC ? "Control+Shift+V" : "Ctrl+Alt+Shift+V",
  },
};

export function canSubmitSpaceRoutingRule(pattern: string, adding = false): boolean {
  return !adding && pattern.trim().length > 0;
}

type ShortcutField = "copied_stack" | "quick_shelf" | "paste_next" | "main_window";

export function SettingsModal({
  open: isOpen,
  initialTab = "general",
  focusPairButton = false,
  onPairButtonFocused,
  returnFocusTo,
  onClose,
  status,
  appearance,
  changeAppearance,
  spacesState,
  onSpacesStateChange,
  hotkeyPrefs,
  onHotkeyPrefsChange,
  onSaveHotkeyPrefs,
  hotkeySyncManagedByHost = false,
  onClipboardPolicyChange,
  transfers,
  onRefreshTransfers,
  plugins,
  onRefreshPlugins,
  updateInfo,
  updateProgress,
  checkingUpdate,
  installingUpdate,
  onCheckUpdates,
  onInstallUpdate,
  onOpenPairDevice,
  run,
  notify,
  removeUnpinned,
}: SettingsModalProps) {
  const [tab, setTab] = useState<SettingsTabId>(initialTab);
  const [prevOpen, setPrevOpen] = useState(isOpen);
  const [prevInitialTab, setPrevInitialTab] = useState(initialTab);
  if (isOpen && (!prevOpen || initialTab !== prevInitialTab)) {
    setPrevOpen(true);
    setPrevInitialTab(initialTab);
    if (tab !== initialTab) setTab(initialTab);
  } else if (!isOpen && prevOpen) {
    setPrevOpen(false);
  }
  const [navSearch, setNavSearch] = useState("");
  const [deletedRules, setDeletedRules] = useState<SpaceRoutingRuleDto[]>([]);
  const [deletingRules, setDeletingRules] = useState<string[]>([]);
  const spacesChange = useRef<Promise<unknown>>(Promise.resolve());
  const latestSpaces = useRef(spacesState);
  if (!isOlderSpacesState(spacesState, latestSpaces.current)) latestSpaces.current = spacesState;
  const [deviceName, setDeviceName] = useState(status.device_name);
  const [ttlDays, setTtlDays] = useState(String(status.media_ttl_days));
  const [maxMb, setMaxMb] = useState(String(status.max_storage_mb));
  const [excluded, setExcluded] = useState("");
  const [relay, setRelay] = useState(status.relay_url ?? "");
  const [relayToken, setRelayToken] = useState("");
  const [refreshingPlugins, setRefreshingPlugins] = useState(false);
  const [capturingNow, setCapturingNow] = useState(false);
  const [editingDeviceId, setEditingDeviceId] = useState<string | null>(null);
  const [deviceAliasDraft, setDeviceAliasDraft] = useState("");
  const [devicePrefsById, setDevicePrefsById] = useState<Record<string, { display_name: string; color_slot: number }>>({});

  const refreshDevicePrefs = useCallback(() => {
    void api.getShelfTabState("both").then(
      state => {
        if (!state) return;
        const map: Record<string, { display_name: string; color_slot: number }> = {};
        for (const list of [state.devices, state.zero_clip_devices, state.archived_devices]) {
          if (!Array.isArray(list)) continue;
          for (const d of list) {
            map[d.device_id] = { display_name: d.display_name, color_slot: d.color_slot };
          }
        }
        setDevicePrefsById(map);
      },
      () => {},
    );
  }, []);

  useEffect(() => {
    if (isOpen && tab === "transfers") {
      refreshDevicePrefs();
    }
  }, [isOpen, tab, refreshDevicePrefs]);

  // Hotkey Recorder & Save State
  const [recordingField, setRecordingField] = useState<ShortcutField | null>(null);
  const [hotkeySaving, setHotkeySaving] = useState(false);
  const [hotkeyError, setHotkeyError] = useState("");
  const hotkeyMountedRef = useRef(true);
  const hotkeySavingRef = useRef(false);
  // Standalone fallback sequencing when SettingsModal is rendered directly without a host (App)
  const standaloneHotkeySeqRef = useRef(0);
  const standaloneHotkeyAppliedSeqRef = useRef(0);
  const standalonePendingHotkeyReadSeqsRef = useRef(new Set<number>());
  const standaloneNeedsHotkeyReconcileAfterReadFailRef = useRef(false);

  useEffect(() => {
    hotkeyMountedRef.current = true;
    return () => {
      hotkeyMountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    setHotkeyError("");
  }, [isOpen, hotkeyPrefs]);

  const refreshStandaloneHotkeyPrefs = useCallback(
    (isAlive?: () => boolean): Promise<void> => {
      const run = (): Promise<void> => {
        const seq = ++standaloneHotkeySeqRef.current;
        standalonePendingHotkeyReadSeqsRef.current.add(seq);
        return api.getHotkeyPrefs().then(
          prefs => {
            standalonePendingHotkeyReadSeqsRef.current.delete(seq);
            if (
              (!isAlive || isAlive()) &&
              hotkeyMountedRef.current &&
              seq === standaloneHotkeySeqRef.current
            ) {
              standaloneHotkeyAppliedSeqRef.current = seq;
              standaloneNeedsHotkeyReconcileAfterReadFailRef.current = false;
              onHotkeyPrefsChange?.(prefs);
            }
          },
          () => {
            standalonePendingHotkeyReadSeqsRef.current.delete(seq);
            if (
              standaloneNeedsHotkeyReconcileAfterReadFailRef.current &&
              seq === standaloneHotkeySeqRef.current &&
              (!isAlive || isAlive()) &&
              hotkeyMountedRef.current &&
              !hotkeySyncManagedByHost
            ) {
              standaloneNeedsHotkeyReconcileAfterReadFailRef.current = false;
              void run();
            }
          },
        );
      };
      return run();
    },
    [hotkeySyncManagedByHost, onHotkeyPrefsChange],
  );

  const saveHotkeyPrefs = useCallback(
    async (
      next: HotkeyPrefsDto,
      messages: {
        successTitle?: string;
        successDetail?: string;
        errorTitle: string;
      },
    ) => {
      if (hotkeySavingRef.current) return false;
      hotkeySavingRef.current = true;
      setHotkeySaving(true);
      setHotkeyError("");
      try {
        let applied: boolean;
        if (onSaveHotkeyPrefs) {
          applied = await onSaveHotkeyPrefs(next);
        } else {
          standaloneNeedsHotkeyReconcileAfterReadFailRef.current = false;
          const saveSeq = ++standaloneHotkeySeqRef.current;
          const saved = await api.setHotkeyPrefs(next);
          if (!hotkeyMountedRef.current) {
            return false;
          }
          if (standaloneHotkeySeqRef.current === saveSeq) {
            standaloneHotkeyAppliedSeqRef.current = saveSeq;
            standaloneNeedsHotkeyReconcileAfterReadFailRef.current = false;
            onHotkeyPrefsChange(saved);
            applied = true;
          } else {
            applied = false;
            const latestSeq = standaloneHotkeySeqRef.current;
            const latestAlreadyApplied = standaloneHotkeyAppliedSeqRef.current >= latestSeq;
            const latestReadPending = standalonePendingHotkeyReadSeqsRef.current.has(latestSeq);
            if (!hotkeySyncManagedByHost && !latestAlreadyApplied && latestReadPending) {
              standaloneNeedsHotkeyReconcileAfterReadFailRef.current = true;
            } else if (!hotkeySyncManagedByHost && !latestAlreadyApplied && !latestReadPending) {
              standaloneNeedsHotkeyReconcileAfterReadFailRef.current = false;
              void refreshStandaloneHotkeyPrefs();
            }
          }
        }
        if (applied && messages.successTitle) {
          notify(messages.successTitle, messages.successDetail);
        }
        return applied;
      } catch (err) {
        const detail = describeError(err).message;
        if (hotkeyMountedRef.current) {
          setHotkeyError(detail);
        }
        notify(messages.errorTitle, detail);
        return false;
      } finally {
        hotkeySavingRef.current = false;
        if (hotkeyMountedRef.current) {
          setHotkeySaving(false);
        }
      }
    },
    [onSaveHotkeyPrefs, onHotkeyPrefsChange, hotkeySyncManagedByHost, refreshStandaloneHotkeyPrefs, notify],
  );

  // Spaces rule creator
  const [ruleKind, setRuleKind] = useState<SpaceRoutingMatchKind>("app_id");
  const [rulePattern, setRulePattern] = useState("");
  const [ruleTarget, setRuleTarget] = useState<SpaceId>("work");
  const [addingRule, setAddingRule] = useState(false);
  const [editingRule, setEditingRule] = useState<SpaceRoutingRuleDto | null>(null);
  const rulePatternInput = useRef<HTMLInputElement>(null);

  // Clipboard download policy
  const policyState: ClipboardDownloadPolicyState = status.clipboard_download_policy ?? {
    local: { mode: "size_limit", limit_bytes: defaultLimitMibForPlatform(status.platform) * MIB_BYTES },
    shared: null,
    effective: { mode: "size_limit", limit_bytes: defaultLimitMibForPlatform(status.platform) * MIB_BYTES },
    uses_shared: false,
  };
  const { mode: draftPolicyMode, limit_bytes: activeBytes } = policyState.effective;
  const limited = activeBytes !== UNLIMITED_ATTACHMENT_BYTES;
  const [draftPolicyLimitMib, setDraftPolicyLimitMib] = useState(() =>
    limitBytesToMibInput(activeBytes, status.platform),
  );
  const policyLimitEdited = useRef(false);
  useEffect(() => {
    if (!isOpen) policyLimitEdited.current = false;
    if (policyLimitEdited.current) return;
    setDraftPolicyLimitMib(previous => {
      if (activeBytes > 0 && limited) return limitBytesToMibInput(activeBytes, status.platform);
      return buildClipboardPolicy("size_limit", previous).policy ? previous : String(defaultLimitMibForPlatform(status.platform));
    });
    setPolicyError("");
  }, [activeBytes, limited, status.platform, isOpen]);
  const draftPolicy = buildClipboardPolicy(draftPolicyMode, draftPolicyLimitMib, limited);
  const [policySaving, setPolicySaving] = useState<"local" | "circle" | null>(null);
  const [policyError, setPolicyError] = useState("");

  // File Transfers
  const remotePeers = useMemo(() => sortCirclePeers(status.peers.filter(p => !p.is_self)), [status.peers]);
  const [sendPeerIds, setSendPeerIds] = useState<string[]>([]);
  const sendPeersManuallySelected = useRef(false);
  const [sendPaths, setSendPaths] = useState<string[]>([]);
  const [sendNote, setSendNote] = useState("");
  const [sendingFiles, setSendingFiles] = useState(false);
  const [revokePeer, setRevokePeer] = useState<PeerDto | null>(null);
  const [remoteControlsRefreshKey, setRemoteControlsRefreshKey] = useState(0);

  // Encrypted Backup
  const [backupMode, setBackupMode] = useState<"export" | "import" | null>(null);
  const [backupPassphrase, setBackupPassphrase] = useState("");
  const [backupRepeat, setBackupRepeat] = useState("");
  const [backupBusy, setBackupBusy] = useState(false);
  const [pendingImport, setPendingImport] = useState<{ path: string; passphrase: string } | null>(null);

  const pairDeviceBtnRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (isOpen && tab === "transfers") void onRefreshTransfers?.();
  }, [isOpen, tab, onRefreshTransfers]);

  async function runTransfer(action: () => Promise<unknown>) {
    // An offer may have expired or been cancelled on the sender before the
    // user responded. Reconcile the list even when the command was rejected.
    try {
      await run(action);
    } finally {
      await onRefreshTransfers?.();
    }
  }

  useEffect(() => { setDeviceName(status.device_name); }, [status.device_name]);
  useEffect(() => { setTtlDays(String(status.media_ttl_days)); }, [status.media_ttl_days]);
  useEffect(() => { setMaxMb(String(status.max_storage_mb)); }, [status.max_storage_mb]);
  useEffect(() => { setRelay(status.relay_url ?? ""); }, [status.relay_url]);

  useEffect(() => {
    setSendPeerIds(previous => {
      const retained = previous.filter(id => remotePeers.some(peer => peer.device_id === id));
      if (!retained.length && !sendPeersManuallySelected.current && remotePeers.length) {
        return [(remotePeers.find(p => p.connected) ?? remotePeers[0]).device_id];
      }
      return retained.length === previous.length ? previous : retained;
    });
  }, [remotePeers]);

  const dialog = useRef<HTMLDivElement>(null);
  useDialog(dialog, {
    open: isOpen,
    onClose: () => {
      if (recordingField) setRecordingField(null);
      else onClose();
    },
    returnFocusTo,
  });

  useEffect(() => {
    if (isOpen && focusPairButton && tab === "transfers" && pairDeviceBtnRef.current) {
      if (document.activeElement !== pairDeviceBtnRef.current) {
        pairDeviceBtnRef.current.focus({ preventScroll: true });
      }
      onPairButtonFocused?.();
    }
  }, [isOpen, focusPairButton, tab, onPairButtonFocused]);

  const bindShortcut = useCallback((field: ShortcutField, binding: string) => {
    setRecordingField(null);
    void saveHotkeyPrefs({ ...hotkeyPrefs, [field]: binding }, {
      successTitle: binding ? "Shortcut changed" : "Shortcut removed",
      successDetail: binding ? formatShortcut(binding, OS) : undefined,
      errorTitle: "Couldn't change the shortcut",
    });
  }, [hotkeyPrefs, saveHotkeyPrefs]);

  useEffect(() => {
    if (!isOpen || !recordingField) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Tab" && !e.ctrlKey && !e.altKey && !e.metaKey) {
        setRecordingField(null);
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      if ((e.key === "Backspace" || e.key === "Delete") && !e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey) {
        bindShortcut(recordingField, "");
        return;
      }
      const recorded = recordShortcut(e, OS);
      if (!recorded) return;
      if ("problem" in recorded) setHotkeyError(recorded.problem);
      else bindShortcut(recordingField, recorded.binding);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [isOpen, recordingField, bindShortcut]);

  useEffect(() => {
    if (!isOpen) return;
    let alive = true;
    const unlistenPromise = api.onRemoteSettingsChanged(() => {
      if (!alive) return;
      setRemoteControlsRefreshKey(k => k + 1);
      if (hotkeySyncManagedByHost) return;
      void refreshStandaloneHotkeyPrefs(() => alive);
    });
    return () => {
      alive = false;
      void unlistenPromise.then(unlisten => unlisten(), () => {});
    };
  }, [isOpen, hotkeySyncManagedByHost, refreshStandaloneHotkeyPrefs]);

  if (!isOpen) return null;

  async function saveClipboardPolicy(applyToCircle: boolean, mode = draftPolicyMode, limitEnabled = limited) {
    const built = buildClipboardPolicy(mode, draftPolicyLimitMib, limitEnabled);
    if (!built.policy) {
      setPolicyError(built.error || "Check the limit and try again.");
      return;
    }
    setPolicyError("");
    setPolicySaving(applyToCircle ? "circle" : "local");
    try {
      const saved = await api.setClipboardDownloadPolicy(built.policy, applyToCircle);
      policyLimitEdited.current = false;
      onClipboardPolicyChange(saved);
      notify(applyToCircle ? "Rule applied to all your devices" : "Clipboard rule updated");
    } catch (err) {
      setPolicyError(describeError(err).message);
      notify("Couldn't save clipboard rule", describeError(err).message);
    } finally {
      setPolicySaving(null);
    }
  }

  async function applyHotkeyPreset(preset: HotkeyPresetId) {
    const p = HOTKEY_PRESETS[preset];
    const next: HotkeyPrefsDto = {
      ...hotkeyPrefs,
      preset,
      copied_stack: p.copied_stack,
      quick_shelf: p.quick_shelf,
      paste_next: p.paste_next,
    };
    await saveHotkeyPrefs(next, {
      successTitle: `Applied "${p.name}" preset`,
      errorTitle: "Couldn't apply hotkey preset",
    });
  }

  const canAddRule = canSubmitSpaceRoutingRule(rulePattern, addingRule);

  /** One change at a time, in the order they were made. Each starts from the result of the one before.
   *  Answers with the state now shown, so a message never announces something already undone. */
  function changeSpaces(change: (latest: SpacesStateDto) => Promise<SpacesStateDto>) {
    const done = spacesChange.current.then(() => change(latestSpaces.current)).then(next => {
      const shown = onSpacesStateChange(next) ?? next;
      if (!isOlderSpacesState(shown, latestSpaces.current)) latestSpaces.current = shown;
      return shown;
    });
    spacesChange.current = done.catch(() => {});
    return done;
  }

  async function deleteRule(rule: SpaceRoutingRuleDto, button: HTMLButtonElement) {
    setDeletingRules(ids => [...ids, rule.rule_id]);
    if (editingRule?.rule_id === rule.rule_id) { setEditingRule(null); setRulePattern(""); }
    let failed = false;
    let removed = rule;
    try {
      await changeSpaces(latest => {
        removed = latest.routing_rules.find(saved => saved.rule_id === rule.rule_id) ?? rule;
        return api.deleteSpaceRoutingRule(rule.rule_id);
      });
      setDeletedRules(rules => [...rules.filter(old => old.rule_id !== rule.rule_id), removed]);
    } catch (err) {
      failed = true;
      notify("Couldn't delete the rule", describeError(err).message);
    } finally {
      setDeletingRules(ids => ids.filter(id => id !== rule.rule_id));
      // The button was off while deleting, which drops keyboard focus.
      if (failed) requestAnimationFrame(() => { if (document.activeElement === document.body) button.focus(); });
    }
  }

  async function handleAddSpaceRule() {
    if (!canAddRule) return;
    const field = rulePatternInput.current;
    const restoreFocus = field?.form?.contains(document.activeElement);
    setAddingRule(true);
    try {
      const pattern = rulePattern.trim();
      await changeSpaces(({ routing_rules }) => {
        // The rule may have been switched on or off since Edit was pressed.
        const saved = routing_rules.find(rule => rule.rule_id === editingRule?.rule_id) ?? editingRule;
        return api.upsertSpaceRoutingRule({
          rule_id: saved?.rule_id ?? `rule-${Date.now().toString(36)}`,
          match_kind: ruleKind,
          pattern,
          target_space: ruleTarget,
          priority: saved?.priority ?? routing_rules.length * 10 + 10,
          enabled: saved?.enabled ?? true,
        });
      });
      setRulePattern("");
      setEditingRule(null);
      notify(editingRule ? "Rule changed" : "Rule added", `${pattern} → ${ruleTarget === "work" ? "Work" : "Personal"}`);
    } catch (err) {
      notify(editingRule ? "Couldn't change the rule" : "Couldn't add the rule", describeError(err).message);
    } finally {
      setAddingRule(false);
      // Disabling a focused submit button can send focus to the document.
      if (restoreFocus) requestAnimationFrame(() => {
        if (document.activeElement === document.body && field?.isConnected) field.focus();
      });
    }
  }

  async function handlePickTransferFiles(directory: boolean) {
    try {
      const picked = await open({ multiple: true, directory });
      const paths = Array.isArray(picked) ? picked : typeof picked === "string" ? [picked] : [];
      if (paths.length) {
        setSendPaths(prev => Array.from(new Set([...prev, ...paths])));
      }
    } catch (err) {
      notify("Couldn't open file picker", describeError(err).message);
    }
  }

  async function handleSendFiles() {
    if (!sendPeerIds.length || !sendPaths.length || sendingFiles) return;
    setSendingFiles(true);
    try {
      const res = await api.sendFiles(sendPeerIds, sendPaths, sendNote.trim() || null);
      const failed = res.filter(r => r.error);
      const names = (ids: string[]) => ids.map(id => remotePeers.find(p => p.device_id === id)?.device_name ?? "a device").join(", ");
      if (failed.length) {
        const failedIds = failed.map(r => r.peer_device_id);
        const sentIds = sendPeerIds.filter(id => !failedIds.includes(id));
        // Keep only what still needs sending, so Send again reaches nobody twice.
        sendPeersManuallySelected.current = true;
        setSendPeerIds(failedIds);
        notify(
          `Couldn't send to ${names(failedIds)}`,
          [...new Set(failed.map(r => describeError(r.error).message))].join(" ") +
            (sentIds.length ? ` Offered to ${names(sentIds)}.` : "") + " Choose Send to try again.",
        );
      } else {
        notify(
          `Offered to ${names(sendPeerIds)}`,
          `${sendPaths.length} ${sendPaths.length === 1 ? "item" : "items"}. Progress is shown below.`,
        );
        setSendPaths([]);
        setSendNote("");
      }
      await run(async () => {});
    } catch (err) {
      notify("Couldn't send files", describeError(err).message);
    } finally {
      setSendingFiles(false);
    }
  }

  async function handlePickDownloadDir() {
    try {
      const picked = await open({ directory: true, multiple: false, defaultPath: status.download_dir });
      if (typeof picked === "string" && picked.trim()) {
        await run(() => api.setTransferPrefs(status.auto_accept_files, picked.trim()), "Download folder updated");
      }
    } catch (err) {
      notify("Couldn't change download folder", describeError(err).message);
    }
  }

  function openBackupForm(mode: "export" | "import" | null, passphrase = "") {
    setBackupMode(mode);
    setBackupPassphrase(passphrase);
    setBackupRepeat("");
  }

  const backupReady = backupMode === "export"
    ? [...backupPassphrase.trim()].length >= MIN_BACKUP_PASSPHRASE && backupPassphrase === backupRepeat
    : Boolean(backupPassphrase.trim());

  async function handleBackupAction() {
    if (!backupMode || !backupReady || backupBusy) return;
    setBackupBusy(true);
    try {
      const filters = [{ name: "UniSync backup", extensions: ["unisync"] }];
      if (backupMode === "export") {
        const dest = await save({ defaultPath: "unisync-backup.unisync", filters });
        if (dest && await run(async () => {
          const skipped = await api.exportBackup(dest, backupPassphrase);
          notify("Encrypted backup saved", skippedClips(skipped), skipped.length ? { tone: "error" } : undefined);
        })) {
          openBackupForm(null);
        }
      } else {
        const src = await open({ filters, multiple: false, directory: false });
        if (typeof src === "string") {
          setPendingImport({ path: src, passphrase: backupPassphrase });
          openBackupForm(null);
        }
      }
    } catch (err) {
      notify("Couldn't open the file window", describeError(err).message);
    } finally {
      setBackupBusy(false);
    }
  }

  const dlPct =
    updateProgress && updateProgress.total_bytes > 0
      ? Math.min(100, Math.round((updateProgress.downloaded_bytes / updateProgress.total_bytes) * 100))
      : 0;
  // The receiver keeps an accepted, interrupted download for resume until cancelled.
  const interruptedDownload = (t: FileTransferDto) =>
    t.direction === "incoming" && t.status === "failed" && t.save_dir != null && t.total_files > 0;
  const finishedTransfers = transfers.filter(
    t => t.status === "completed" || t.status === "declined" || t.status === "cancelled" ||
      (t.status === "failed" && !interruptedDownload(t)),
  ).length;
  const strength = backupMode === "export" ? passphraseStrength(backupPassphrase) : null;

  // The words after each name are what people look for there, so the search box finds them. A test checks that every setting's own name is here.
  const navItems: readonly { id: SettingsTabId; label: string; words: string; Icon: typeof SettingsIcon }[] = [
    { id: "general", label: "General", words: "name this device open at login start appearance theme dark light accent color density text size history and storage keep images and files days storage limit mb clear delete everything that isn’t pinned unpinned list", Icon: SettingsIcon },
    { id: "transfers", label: "Devices and transfers", words: "your devices pair phone remove alias rename color browser extension connect browsers send files to your devices folder save incoming files without asking relay address access token phone controls control this computer from your phone", Icon: UsersGroupIcon },
    { id: "clipboard", label: "Clipboard and privacy", words: "history and sync save clipboard history sync the clipboard with your devices save the clipboard now download limit the size attachments privacy and ignored apps passwords notify when clips arrive show link titles delete only on this device save copies when the app is unknown clips from your other devices", Icon: ClipboardIcon },
    { id: "hotkeys", label: "Shortcuts", words: "keyboard keys hotkeys your shortcut sets copied stack quick shelf paste queue pasting from the quick windows paste with 1–9 alone standard set keep plain-text paste copied stack only open the main window ctrl+v moves to the next queued clip accessibility permission allow automatic paste on mac automatic paste is allowed", Icon: KeyboardIcon },
    { id: "spaces", label: "Personal and Work", words: "use separate personal and work spaces work safe what each device receives sort clips automatically rules routing website app", Icon: LayersIcon },
    { id: "otp", label: "Verification codes", words: "otp 2fa sms messages find verification codes auto-copy incoming codes clear the clipboard when a code expires delete codes after pasting hide codes until you show them keep codes for your own rules codes from email imap codes from windows macos mac messages desktop linux notifications", Icon: ShieldKeyholeIcon },
    { id: "updates", label: "Updates and backup", words: "software updates version automatically check for updates install encrypted backup export import passphrase license unisync", Icon: SparklesIcon },
    { id: "developer", label: "AI tools and plugins", words: "ai tools run the mcp server token claude developer plugins", Icon: TerminalIcon },
  ];
  const wanted = navSearch.trim().toLowerCase().split(/[\s()]+/).filter(Boolean);
  const shownNavItems = navItems.filter(item => wanted.every(word => `${item.label} ${item.words}`.toLowerCase().includes(word)));

  return (
    <>
    <div ref={dialog} className="modal-scrim" role="dialog" aria-modal="true" aria-label="UniSync Settings" onClick={onClose}>
      <div className="settings-modal" onClick={e => e.stopPropagation()}>
        <header className="settings-header">
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <SettingsIcon size={16} />
            <strong style={{ fontSize: 15 }}>Settings</strong>
          </div>
          <button type="button" className="btn xs icon-only" aria-label="Close settings" onClick={onClose}>
            <CloseIcon size={13} />
          </button>
        </header>

        <div className="settings-body">
          <nav className="settings-sidebar" aria-label="Settings categories">
            <label className="search-box settings-search">
              <SearchIcon size={13} color="var(--ink-3)" aria-hidden="true" />
              <input
                type="search"
                value={navSearch}
                onChange={e => setNavSearch(e.target.value)}
                onKeyDown={e => {
                  if (e.key === "Enter" && shownNavItems[0]) setTab(shownNavItems[0].id);
                }}
                placeholder="Find a setting"
                aria-label="Find a setting"
              />
            </label>
            {shownNavItems.length === 0 && <small className="ws-section-meta" role="status" style={{ padding: "4px 8px" }}>Nothing matches “{navSearch.trim()}”</small>}
            {shownNavItems.map(({ id, label, Icon }) => {
              const active = tab === id;
              return (
                <button
                  key={id}
                  type="button"
                  className={`settings-nav-item ${active ? "on" : ""}`}
                  aria-current={active ? "page" : undefined}
                  onClick={() => setTab(id)}
                >
                  <Icon size={14} active={active} />
                  <span className="trunc">{label}</span>
                </button>
              );
            })}
          </nav>

          <div className="settings-content">
            {/* TAB 1: GENERAL & APPEARANCE */}
            {tab === "general" && (
              <>
                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>This device</strong>
                    <span className="ws-section-meta">{platformName(status.platform)}</span>
                  </div>
                  <form
                    style={{ display: "flex", gap: 6 }}
                    onSubmit={e => {
                      e.preventDefault();
                      if (deviceName.trim()) {
                        void run(() => api.setDeviceName(deviceName.trim()), "Device name updated");
                      }
                    }}
                  >
                    <input
                      style={{ flex: 1 }}
                      value={deviceName}
                      onChange={e => setDeviceName(e.target.value)}
                      maxLength={64}
                      placeholder="Device name"
                      aria-label="Device name"
                    />
                    <button type="submit" className="btn sm">Rename</button>
                  </form>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Open at login</span>
                      <small>{status.autostart == null
                        ? "Login status unavailable. Check your system login items."
                        : OS === "mac" ? "Starts quietly in the menu bar when you sign in." : "Starts quietly in the tray when you sign in."}</small>
                    </span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      checked={status.autostart ?? false}
                      disabled={status.autostart == null}
                      onChange={e => void run(() => api.setAutostart(e.target.checked))}
                    />
                  </label>
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Appearance</strong>
                  </div>
                  <AppearanceControls value={appearance} change={changeAppearance} />
                </div>

                <div className="settings-card retention-card">
                  <div className="ws-section-head">
                    <strong>History and storage</strong>
                  </div>
                  <form
                    onSubmit={e => {
                      e.preventDefault();
                      const days = Math.max(1, Math.min(365, Math.round(Number(ttlDays) || 7)));
                      const mb = Math.max(128, Math.min(102_400, Math.round(Number(maxMb) || 2048)));
                      setTtlDays(String(days));
                      setMaxMb(String(mb));
                      void run(() => api.setRetentionPolicy(days, mb), "Storage limits saved");
                    }}
                  >
                    <label className="setting-label">
                      <span>Keep images and files (days)</span>
                      <input type="number" min={1} max={365} value={ttlDays} onChange={e => setTtlDays(e.target.value)} />
                    </label>
                    <label className="setting-label">
                      <span>Storage limit (MB)</span>
                      <input type="number" min={128} max={102400} value={maxMb} onChange={e => setMaxMb(e.target.value)} />
                    </label>
                    <button type="submit" className="btn">Save</button>
                  </form>
                  <div className="ws-settings-divider" />
                  <div className="setting-row">
                    <span className="setting-label">
                      <span>Delete everything that isn’t pinned</span>
                      <small>You can undo this for 60 seconds.</small>
                    </span>
                    <button type="button" className="btn rose" onClick={removeUnpinned}>
                      <TrashIcon size={12} /> Delete unpinned…
                    </button>
                  </div>
                </div>
              </>
            )}

            {/* TAB 2: SPACES & ROUTING RULES */}
            {tab === "spaces" && (
              <>
                <div className="settings-card">
                  <div className="ws-section-head">
                    <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
                      <SpaceGlyph space="both" size={12} />
                      <strong>Personal and Work spaces</strong>
                    </div>
                  </div>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Use separate spaces</span>
                      <small>Keeps work clips apart from personal ones. {OS === "mac" ? `Press ⌘1, ⌘2 or ⌘3 in the main window, or ${formatShortcut("Ctrl+`", OS)} in quick windows.` : `Press ${formatShortcut("Ctrl+`", OS)} to switch.`}</small>
                    </span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      checked={spacesState.enabled}
                      onChange={async e => {
                        try {
                          const enabled = e.target.checked;
                          const shown = await changeSpaces(() => api.setSpacesEnabled(enabled));
                          if (shown.enabled === enabled) notify(enabled ? "Spaces turned on" : "Spaces turned off");
                        } catch (err) {
                          notify("Couldn't update Spaces", describeError(err).message);
                        }
                      }}
                    />
                  </label>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Work Safe</span>
                      <small>Hides personal clips in every UniSync window. Use it before you share your screen.</small>
                    </span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      disabled={!spacesState.enabled}
                      checked={spacesState.work_safe}
                      onChange={async e => {
                        try {
                          const enabled = e.target.checked;
                          const shown = await changeSpaces(() => api.setWorkSafe(enabled));
                          if (shown.work_safe === enabled) notify(enabled ? "Work Safe is on" : "Work Safe is off");
                        } catch (err) {
                          notify("Couldn't update Work Safe", describeError(err).message);
                        }
                      }}
                    />
                  </label>
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>What each device receives</strong>
                    <span className="ws-section-meta">Work-only devices never receive personal clips</span>
                  </div>
                  <div className="dev-list" style={{ maxHeight: 290 }}>
                    {sortCirclePeers(status.peers).map(peer => {
                      const role: DeviceSpaceRole = spacesState.device_roles[peer.device_id] ?? peer.space_role ?? "dual";
                      return (
                        <div className="dev-row" key={peer.device_id}>
                          <div style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0 }}>
                            <PlatformIcon platform={peer.platform} size={14} />
                            <div style={{ minWidth: 0 }}>
                              <div style={{ fontSize: 12, fontWeight: 600 }} className="trunc">
                                {peer.device_name} {peer.is_self ? "(This device)" : ""}
                              </div>
                              <div style={{ fontSize: 12, color: "var(--ink-3)" }}>{platformName(peer.platform)}</div>
                            </div>
                          </div>
                          <div className="seg">
                            {(["personal", "work", "dual"] as const).map(r => (
                              <button
                                key={r}
                                type="button"
                                aria-pressed={role === r}
                                className={role === r ? "on" : ""}
                                onClick={() => void run(async () => {
                                  const next = await api.setDeviceSpaceRole(peer.device_id, r);
                                  onSpacesStateChange(next);
                                }, `${peer.device_name} now gets ${r === "dual" ? "personal and work" : r} clips`)}
                              >
                                {r === "personal" ? "Personal" : r === "work" ? "Work" : "Both"}
                              </button>
                            ))}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Sort clips automatically</strong>
                    <span className="ws-section-meta">Copies that match a rule go to that space</span>
                  </div>
                  <div className="dev-list" style={{ maxHeight: 290 }}>
                    {spacesState.routing_rules.map(rule => (
                      <div className="dev-row" key={rule.rule_id}>
                        <div style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0 }}>
                          <span className={`space-pip ${rule.target_space}`}>
                            {rule.target_space === "work" ? "Work" : "Personal"}
                          </span>
                          <span className="ws-section-meta">{MATCH_KIND_LABELS[rule.match_kind] ?? "Other"}</span>
                          <span className="trunc" style={{ fontSize: 12 }}>{rule.pattern}</span>
                        </div>
                        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                        <button
                          type="button"
                          className="btn xs"
                          disabled={deletingRules.includes(rule.rule_id)}
                          aria-label={`Edit the rule for ${rule.pattern}`}
                          onClick={() => {
                            setEditingRule(rule);
                            setRuleKind(rule.match_kind);
                            setRulePattern(rule.pattern);
                            setRuleTarget(rule.target_space);
                            rulePatternInput.current?.focus();
                          }}
                        >
                          Edit
                        </button>
                        <button
                          type="button"
                          className="btn xs icon-only"
                          title="Delete this rule"
                          disabled={deletingRules.includes(rule.rule_id)}
                          aria-label={`Delete the rule for ${rule.pattern}`}
                          onClick={e => void deleteRule(rule, e.currentTarget)}
                        >
                          <TrashIcon size={12} />
                        </button>
                        <input
                          className="switch"
                          type="checkbox"
                          role="switch"
                          disabled={deletingRules.includes(rule.rule_id)}
                          aria-label={`Use the rule for ${rule.pattern}`}
                          checked={rule.enabled}
                          onChange={async e => {
                            try {
                              const enabled = e.target.checked;
                              await changeSpaces(({ routing_rules }) => {
                                const saved = routing_rules.find(r => r.rule_id === rule.rule_id);
                                if (!saved) throw new Error("It was already deleted.");
                                return api.upsertSpaceRoutingRule({ ...saved, enabled });
                              });
                            } catch (err) {
                              notify("Couldn't change the rule", describeError(err).message);
                            }
                          }}
                        />
                        </div>
                      </div>
                    ))}
                  </div>
                  {deletedRules.map(deletedRule => (
                    <div className="setting-row" key={deletedRule.rule_id}>
                      <span role="status">Deleted the rule for {deletedRule.pattern}.</span>
                      <button
                        type="button"
                        className="btn xs"
                        aria-label={`Undo deleting the rule for ${deletedRule.pattern}`}
                        autoFocus
                        onClick={async () => {
                          try {
                            await changeSpaces(() => api.upsertSpaceRoutingRule(deletedRule));
                            setDeletedRules(rules => rules.filter(old => old.rule_id !== deletedRule.rule_id));
                            rulePatternInput.current?.focus();
                          } catch (err) {
                            notify("Couldn't bring the rule back", describeError(err).message);
                          }
                        }}
                      >
                        <UndoIcon size={11} /> Undo
                      </button>
                    </div>
                  ))}
                  <div className="routing-controls-wrap">
                    <form
                      className="routing-controls-form"
                      aria-label={editingRule ? "Edit routing rule" : "Add routing rule"}
                      onSubmit={e => {
                        e.preventDefault();
                        void handleAddSpaceRule();
                      }}
                    >
                      <div className="routing-select-wrap">
                        <select
                          aria-label="Routing match type"
                          disabled={addingRule}
                          value={ruleKind}
                          onChange={e => setRuleKind(e.target.value as SpaceRoutingMatchKind)}
                        >
                          <option value="app_id">App</option>
                          <option value="domain">Website</option>
                          <option value="browser_profile">Browser profile</option>
                          <option value="wifi_ssid">Wi-Fi network</option>
                          <option value="os_focus">Focus mode</option>
                          <option value="schedule">Hours</option>
                        </select>
                        <ChevronDownIcon size={12} aria-hidden="true" />
                      </div>

                      <input
                        ref={rulePatternInput}
                        type="text"
                        aria-label="Routing match pattern"
                        autoComplete="off"
                        spellCheck={false}
                        disabled={addingRule}
                        value={rulePattern}
                        onChange={e => setRulePattern(e.target.value)}
                        placeholder="For example Figma, linear.app or Office-WiFi"
                      />

                      <div className="routing-select-wrap">
                        <select
                          aria-label="Target space"
                          disabled={addingRule}
                          value={ruleTarget}
                          onChange={e => setRuleTarget(e.target.value as SpaceId)}
                        >
                          <option value="work">Work</option>
                          <option value="personal">Personal</option>
                        </select>
                        <ChevronDownIcon size={12} aria-hidden="true" />
                      </div>

                      <button type="submit" className="btn" disabled={!canAddRule}>
                        <PlusIcon size={12} aria-hidden="true" /> {addingRule ? "Saving…" : editingRule ? "Save" : "Add"}
                      </button>
                      {editingRule && (
                        <button type="button" className="btn" disabled={addingRule} onClick={() => { setEditingRule(null); setRulePattern(""); }}>
                          Cancel
                        </button>
                      )}
                    </form>
                  </div>
                </div>
              </>
            )}

            {/* TAB 3: SHORTCUTS & PASTE QUEUE */}
            {tab === "hotkeys" && (
              <>
                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Shortcut sets</strong>
                    <span className="ws-section-meta">These work in every app</span>
                  </div>
                  <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(170px, 1fr))", gap: 6 }}>
                    {(Object.keys(HOTKEY_PRESETS) as HotkeyPresetId[]).map(pid => {
                      const p = HOTKEY_PRESETS[pid];
                      const active = hotkeyPrefs.preset === pid;
                      return (
                        <button
                          key={pid}
                          type="button"
                          className={`dev-row${active ? " is-active" : ""}`}
                          disabled={hotkeySaving}
                          style={{
                            flexDirection: "column",
                            alignItems: "flex-start",
                            justifyContent: "flex-start",
                            gap: 4,
                            textAlign: "left",
                            padding: 12,
                          }}
                          onClick={() => void applyHotkeyPreset(pid)}
                        >
                          <strong style={{ fontSize: 12 }}>{p.name}</strong>
                          <small style={{ fontSize: 12, color: "var(--ink-3)" }}>
                            {[p.copied_stack, p.quick_shelf, p.paste_next].filter(Boolean).map(binding => formatShortcut(binding, OS)).join(" · ")}
                          </small>
                          <small style={{ fontSize: 12, color: "var(--ink-2)" }}>{p.subtitle}</small>
                        </button>
                      );
                    })}
                  </div>
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Your shortcuts</strong>
                    <span className="ws-section-meta">Choose one, then press the new keys. Esc cancels, Backspace removes it.</span>
                  </div>
                  {(
                    [
                      ["copied_stack", "Copied Stack (recent clips at the text cursor)", hotkeyPrefs.copied_stack],
                      ["quick_shelf", "Quick Shelf (bottom of the screen)", hotkeyPrefs.quick_shelf],
                      ["paste_next", "Paste the next queued clip", hotkeyPrefs.paste_next],
                      ["main_window", "Open the main window", hotkeyPrefs.main_window],
                    ] as const
                  ).map(([field, label, val]) => {
                    const isRec = recordingField === field;
                    return (
                      <div className="setting-row" key={field}>
                        <span className="setting-label">
                          <span>{label}</span>
                        </span>
                        <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                        <button
                          type="button"
                          aria-label={`${label}: ${isRec ? "press the new keys" : formatShortcut(val, OS) || "not set"}`}
                          className={`btn sm mono ${isRec ? "amb" : ""}`}
                          disabled={hotkeySaving}
                          onClick={() => {
                            setHotkeyError("");
                            setRecordingField(isRec ? null : field);
                          }}
                        >
                          <KeyboardIcon size={12} />
                          {isRec ? "Press the keys…" : formatShortcut(val, OS) || "Not set"}
                        </button>
                        {val && (
                          <button
                            type="button"
                            className="btn sm icon-only"
                            title="Remove this shortcut"
                            aria-label={`Remove the shortcut for ${label}`}
                            disabled={hotkeySaving}
                            onClick={() => bindShortcut(field, "")}
                          >
                            <CloseIcon size={11} />
                          </button>
                        )}
                        </span>
                      </div>
                    );
                  })}
                  {hotkeyError && (
                    <small role="alert" data-testid="hotkey-error" style={{ color: "var(--sig-rose)" }}>
                      {hotkeyError}
                    </small>
                  )}
                  {status.hotkey_registered === false && (
                    <small style={{ color: "var(--sig-rose)" }}>
                      This shortcut didn&apos;t register. Another app may be using it. Choose a different one.
                    </small>
                  )}
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Pasting from the quick windows</strong>
                  </div>
                  <PastePermissionRow
                    platform={status.platform}
                    initialGranted={status.paste_permission_granted}
                    onProblem={error => notify("Couldn't open Accessibility settings", describeError(error).message, { tone: "error" })}
                  />
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Paste with 1–9 alone</span>
                      <small>When off, use {formatShortcut("CmdOrCtrl+1", OS)} to {formatShortcut("CmdOrCtrl+9", OS)}, and plain numbers go to the search box.</small>
                    </span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      checked={hotkeyPrefs.bare_digits_fast_paste}
                      disabled={hotkeySaving}
                      onChange={e =>
                        void saveHotkeyPrefs(
                          { ...hotkeyPrefs, bare_digits_fast_paste: e.target.checked },
                          { errorTitle: "Couldn't update hotkey settings" },
                        )
                      }
                    />
                  </label>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                        {formatShortcut("CmdOrCtrl+V", OS)} moves to the next queued clip
                      </span>
                      <small>{AUTO_POP_UNAVAILABLE}</small>
                    </span>
                    <input className="switch" type="checkbox" role="switch" checked={false} disabled readOnly />
                  </label>
                  <div className="ws-settings-divider" />
                  <div className="ws-field-grid" style={{ fontSize: 12, color: "var(--ink-2)" }}>
                    <div><span className="kbd">{formatShortcut("CmdOrCtrl+K", OS)}</span> Search</div>
                    <div><span className="kbd">{formatShortcut("CmdOrCtrl+Shift+S", OS)}</span> Send to a team</div>
                    <div><span className="kbd">{formatShortcut("CmdOrCtrl+E", OS)} / {formatShortcut("CmdOrCtrl+Shift+E", OS)}</span> Add to the queue / queue the selection</div>
                    <div><span className="kbd">{formatShortcut("CmdOrCtrl+S", OS)}</span> Reverse the queue order</div>
                    <div><span className="kbd">{OS === "mac" ? `⌘1 / ⌘2 / ⌘3 · ${formatShortcut("Ctrl+`", OS)}` : formatShortcut("Ctrl+`", OS)}</span> Switch space</div>
                    <div><span className="kbd">{formatShortcut("CmdOrCtrl+Shift+I", OS)}</span> Open or close Team Inbox</div>
                    <div><span className="kbd">{formatShortcut("CmdOrCtrl+Shift+H", OS)}</span> Hide or show clip content</div>
                  </div>
                </div>
              </>
            )}

            {/* TAB 4: SYNC, CLIPBOARD DOWNLOAD POLICY & PRIVACY */}
            {tab === "clipboard" && (
              <>
                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>History and sync</strong>
                    <span className="ws-section-meta">{policyState.uses_shared ? "Same on all devices" : "This device only"}</span>
                  </div>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Save clipboard history</span>
                      <small>Save what you copy on this device. History is encrypted on disk.</small>
                    </span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      checked={status.capture_enabled}
                      onChange={e => void run(() => api.setCaptureEnabled(e.target.checked))}
                    />
                  </label>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Sync the clipboard with your devices</span>
                      <small>Sends new copies to your other devices and receives theirs.</small>
                    </span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      checked={status.automatic_clipboard_sync}
                      onChange={e => void run(() => api.setAutomaticClipboardSync(e.target.checked))}
                    />
                  </label>
                  <div className="setting-row">
                    <span className="setting-label">
                      <span>Save the clipboard now</span>
                      <small>
                        {status.capture_now_available
                          ? "Saves what is on the clipboard and syncs it to your devices."
                          : "This isn't available in the current desktop session."}
                      </small>
                    </span>
                    <button
                      type="button"
                      className="btn sm"
                      disabled={capturingNow || !status.capture_now_available}
                      onClick={async () => {
                        setCapturingNow(true);
                        await run(async () => {
                          const captured = await api.captureNow();
                          notify(captured ? "Clipboard saved" : "Nothing new to save");
                        });
                        setCapturingNow(false);
                      }}
                    >
                      <ClipboardIcon size={12} />
                      {capturingNow ? "Saving…" : "Save now"}
                    </button>
                  </div>

                  <div className="ws-settings-divider" />
                  <div className="setting-row">
                    <strong style={{ fontSize: 13 }}>Clips from your other devices</strong>
                    <span className="ws-section-meta">{describeClipboardPolicy(policyState.effective)}</span>
                  </div>
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    {(
                      [
                        ["off", "History only", "Adds them to history and leaves this device's clipboard alone."],
                        ["text_only", "Text and links", "Puts them on the clipboard. You choose when to download images and files."],
                        ["size_limit", "Everything", "Also downloads images and files by itself."],
                      ] as const
                    ).map(([mode, title, desc]) => (
                      <label key={mode} className={`dev-row${draftPolicyMode === mode ? " is-active" : ""}`} style={{ cursor: "pointer" }}>
                        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                          <input
                            type="radio"
                            name="clip-dl-policy"
                            checked={draftPolicyMode === mode}
                            disabled={policySaving !== null}
                            onChange={() => void saveClipboardPolicy(false, mode)}
                          />
                          <div>
                            <div style={{ fontSize: 12, fontWeight: 600 }}>{title}</div>
                            <div style={{ fontSize: 12, color: "var(--ink-3)" }}>{desc}</div>
                          </div>
                        </div>
                      </label>
                    ))}
                  </div>
                  {draftPolicyMode === "size_limit" && (
                    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                      <label className="setting-row">
                        <span className="setting-label"><span>Limit the size</span></span>
                        <input
                          type="checkbox"
                          role="switch"
                          className="switch"
                          checked={limited}
                          disabled={policySaving !== null}
                          onChange={e => void saveClipboardPolicy(false, "size_limit", e.target.checked)}
                        />
                      </label>
                      {limited ? (
                        <form
                          className="attachment-limit-form"
                          onSubmit={e => {
                            e.preventDefault();
                            void saveClipboardPolicy(false);
                          }}
                        >
                          <input
                            type="text"
                            inputMode="decimal"
                            style={{ width: 120 }}
                            value={draftPolicyLimitMib}
                            onChange={e => {
                              policyLimitEdited.current = true;
                              setDraftPolicyLimitMib(e.target.value);
                              setPolicyError("");
                            }}
                            disabled={policySaving !== null}
                            aria-invalid={!draftPolicy.policy}
                            aria-label="Custom limit in MB"
                          />
                          <span style={{ fontSize: 12, color: "var(--ink-3)" }}>MB per clipboard item</span>
                          <button type="submit" className="btn" disabled={!draftPolicy.policy || policySaving !== null}>Apply</button>
                        </form>
                      ) : (
                        <small>No limit. Large files can use a lot of data and storage.</small>
                      )}
                    </div>
                  )}
                  <div className="attachment-limit-form">
                    <button type="button" className="btn" disabled={!draftPolicy.policy || policySaving !== null} onClick={() => void saveClipboardPolicy(true)}>
                      {policySaving === "circle" ? "Applying…" : "Apply to all paired devices"}
                    </button>
                    {(policyError || draftPolicy.error) && <small role="alert" style={{ color: "var(--sig-rose)" }}>{policyError || draftPolicy.error}</small>}
                  </div>
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Privacy and ignored apps</strong>
                    <span className="ws-section-meta" style={{ display: "inline-flex", alignItems: "center", gap: 5 }}><LockIcon size={11} /> {status.wayland_exclusion_limited && status.wayland_capture_unknown_source ? "Copies marked private are skipped" : "Password managers skipped"}</span>
                  </div>
                  <label className="setting-row">
                    <span className="setting-label"><span>Notify when clips arrive</span></span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      checked={status.remote_arrivals}
                      onChange={e => void run(() => api.setRemoteArrivals(e.target.checked))}
                    />
                  </label>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Show link titles</span>
                      <small>Fetches page titles for copied links.</small>
                    </span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      checked={status.url_previews_enabled}
                      onChange={e => void run(() => api.setUrlPreviewsEnabled(e.target.checked))}
                    />
                  </label>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Delete only on this device</span>
                      <small>Deleting a clip here won&apos;t remove it from paired devices.</small>
                    </span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      checked={status.local_only_delete}
                      onChange={e => void run(() => api.setLocalOnlyDelete(e.target.checked))}
                    />
                  </label>
                  <div className="ws-settings-divider" />
                  <strong style={{ fontSize: 12 }}>Ignored apps ({status.excluded_apps.length})</strong>
                  {status.wayland_exclusion_limited && (
                    <small style={{ color: "var(--ink-3)", fontSize: 12 }}>
                      Wayland doesn&apos;t say which app you copied from, so UniSync can&apos;t apply this list.{" "}
                      {status.wayland_capture_unknown_source
                        ? "Copies from these apps are saved too."
                        : "While any app is on it, nothing you copy on this computer is saved."}
                    </small>
                  )}
                  {status.wayland_exclusion_limited && status.wayland_capture_unknown_source !== undefined && (
                    <label className="setting-row">
                      <span className="setting-label">
                        <span>Save copies when the app is unknown</span>
                        <small>Ignored apps can&apos;t be left out while this is on. Copies that an app marks as private are still skipped.</small>
                      </span>
                      <input
                        className="switch"
                        type="checkbox"
                        role="switch"
                        checked={status.wayland_capture_unknown_source}
                        onChange={e => void run(() => api.setWaylandCaptureUnknownSource(e.target.checked))}
                      />
                    </label>
                  )}
                  <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
                    {status.excluded_apps.map(app => (
                      <button
                        key={app}
                        type="button"
                        className="btn xs"
                        title={`Stop ignoring ${app}`}
                        aria-label={`Stop ignoring ${app}`}
                        onClick={() => void run(() => api.setExcludedApps(status.excluded_apps.filter(a => a !== app)))}
                      >
                        {app} <CloseIcon size={10} />
                      </button>
                    ))}
                  </div>
                  <form
                    style={{ display: "flex", gap: 6 }}
                    onSubmit={e => {
                      e.preventDefault();
                      const clean = excluded.trim();
                      if (!clean) return;
                      if (status.excluded_apps.some(a => a.toLowerCase() === clean.toLowerCase())) return;
                      void run(() => api.setExcludedApps([...status.excluded_apps, clean])).then(ok => {
                        if (ok) setExcluded("");
                      });
                    }}
                  >
                    <input style={{ flex: 1 }} value={excluded} onChange={e => setExcluded(e.target.value)} placeholder="Add app name to ignore (e.g. 1Password)" />
                    <button type="submit" className="btn sm" disabled={!excluded.trim()}><PlusIcon size={12} /> Ignore</button>
                  </form>
                </div>
              </>
            )}

            {/* TAB 5: VERIFICATION CODES */}
            {tab === "otp" && <OtpSettingsSection run={run} notify={notify} />}

            {/* TAB 6: DEVICES, DIRECT FILE TRANSFERS & RELAY */}
            {tab === "transfers" && (
              <>
                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Your devices ({status.peers.length})</strong>
                    <button
                      ref={pairDeviceBtnRef}
                      type="button"
                      className="btn sm"
                      data-autofocus={focusPairButton ? "" : undefined}
                      onClick={() => {
                        onClose();
                        onOpenPairDevice();
                      }}
                    >
                      <PlusIcon size={11} /> Pair a device
                    </button>
                  </div>
                  <div className="dev-list" style={{ maxHeight: 290 }}>
                    {sortCirclePeers(status.peers).map(peer => {
                      const summary = peerPresenceSummary(peer);
                      const savedPref = devicePrefsById[peer.device_id];
                      const displayedName = savedPref?.display_name || peer.device_name;
                      const slot = getDeviceTintSlot(peer.device_id, undefined, savedPref?.color_slot ?? peer.color_slot);
                      const tint = resolveDeviceTintColor(slot);
                      const isEditing = editingDeviceId === peer.device_id;
                      return (
                        <div key={peer.device_id} style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                          <div className="dev-row">
                            <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                              <PlatformIcon platform={peer.platform} size={15} color={tint} active={peer.connected || peer.is_self} />
                              <span className={`dot ${summary.online ? "" : "off"}`} aria-hidden="true" />
                              <div style={{ minWidth: 0 }}>
                                <div style={{ fontSize: 12, fontWeight: 600 }} className="trunc">{displayedName}</div>
                                <div className="trunc" style={{ fontSize: 12, color: "var(--ink-3)" }}>{summary.detail}</div>
                              </div>
                            </div>
                            <div style={{ display: "flex", alignItems: "center", gap: 5 }}>
                              {!peer.is_self && <Transport peer={peer} showTier />}
                              <button
                                type="button"
                                className={`btn xs ${isEditing ? "accent" : ""}`}
                                aria-expanded={isEditing}
                                aria-label={`Customize ${displayedName}`}
                                onClick={() => {
                                  if (isEditing) {
                                    setEditingDeviceId(null);
                                  } else {
                                    setEditingDeviceId(peer.device_id);
                                    setDeviceAliasDraft(displayedName);
                                  }
                                }}
                              >
                                {isEditing ? "Done" : "Customize"}
                              </button>
                              {!peer.is_self && (
                                <button
                                  type="button"
                                  className="btn xs icon-only"
                                  title={`Remove ${displayedName}`}
                                  aria-label={`Remove ${displayedName}`}
                                  onClick={() => setRevokePeer(peer)}
                                >
                                  <TrashIcon size={11} />
                                </button>
                              )}
                            </div>
                          </div>
                          {isEditing && (
                            <div
                              style={{
                                display: "flex",
                                flexDirection: "column",
                                gap: 8,
                                padding: "8px 10px",
                                borderRadius: 10,
                                background: "var(--surface-well)",
                                border: "1px solid var(--rim-lo)",
                              }}
                            >
                              <form
                                style={{ display: "flex", gap: 6, alignItems: "center" }}
                                onSubmit={e => {
                                  e.preventDefault();
                                  const nextName = deviceAliasDraft.trim();
                                  if (!nextName) return;
                                  void run(
                                    async () => {
                                      if (peer.is_self) {
                                        await api.setDeviceName(nextName);
                                      } else {
                                        await api.setDeviceTabPref({
                                          device_id: peer.device_id,
                                          local_alias: nextName,
                                        });
                                      }
                                      setDevicePrefsById(prev => ({
                                        ...prev,
                                        [peer.device_id]: {
                                          display_name: nextName,
                                          color_slot: prev[peer.device_id]?.color_slot ?? slot,
                                        },
                                      }));
                                      refreshDevicePrefs();
                                    },
                                    `Renamed to ${nextName}`,
                                  );
                                }}
                              >
                                <input
                                  style={{ flex: 1, minWidth: 0 }}
                                  value={deviceAliasDraft}
                                  maxLength={64}
                                  onChange={e => setDeviceAliasDraft(e.target.value)}
                                  placeholder={peer.is_self ? "Device name" : "Alias for this device"}
                                  aria-label={peer.is_self ? "Device name" : `Alias for ${displayedName}`}
                                />
                                <button type="submit" className="btn xs pri" disabled={!deviceAliasDraft.trim()}>
                                  Save name
                                </button>
                              </form>
                              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
                                <span className="caps">Color</span>
                                <div style={{ display: "flex", alignItems: "center", gap: 6 }} role="group" aria-label={`Color for ${displayedName}`}>
                                  {DEVICE_TINTS.map(t => (
                                    <button
                                      key={t.slot}
                                      type="button"
                                      title={t.name}
                                      aria-label={`Use ${t.name} for ${displayedName}`}
                                      className={`tint-choice${slot === t.slot ? " on" : ""}`}
                                      aria-pressed={slot === t.slot}
                                      style={{ color: resolveDeviceTintColor(t.slot) }}
                                      onClick={() =>
                                        void run(
                                          async () => {
                                            await api.setDeviceTabPref({
                                              device_id: peer.device_id,
                                              color_slot: t.slot,
                                            });
                                            setDevicePrefsById(prev => ({
                                              ...prev,
                                              [peer.device_id]: {
                                                display_name: prev[peer.device_id]?.display_name ?? displayedName,
                                                color_slot: t.slot,
                                              },
                                            }));
                                            refreshDevicePrefs();
                                          },
                                          `Updated color for ${displayedName}`,
                                        )
                                      }
                                    />
                                  ))}
                                </div>
                              </div>
                            </div>
                          )}
                        </div>
                      );
                    })}
                  </div>
                </div>

                <BrowserExtensionCard run={run} notify={notify} />

                <RemotePhoneControlsCard
                  personalPeers={status.peers}
                  refreshSignal={remoteControlsRefreshKey}
                  notify={notify}
                />

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Send files to your devices</strong>
                    <label style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12 }}>
                      <input
                        className="switch"
                        type="checkbox"
                        role="switch"
                        checked={status.auto_accept_files}
                        onChange={e => void run(() => api.setTransferPrefs(e.target.checked, status.download_dir))}
                      />
                      <span>Save incoming files without asking</span>
                    </label>
                  </div>
                  <div className="setting-row">
                    <span className="trunc" style={{ fontSize: 12, color: "var(--ink-2)" }} title={status.download_dir}>
                      Save folder: {status.download_dir}
                    </span>
                    <div style={{ display: "flex", gap: 5 }}>
                      <button type="button" className="btn xs" onClick={() => void run(() => api.openPath(status.download_dir))}>
                        <FolderIcon size={11} /> Open
                      </button>
                      <button type="button" className="btn xs" onClick={() => void handlePickDownloadDir()}>
                        Change…
                      </button>
                    </div>
                  </div>
                  {remotePeers.length > 0 && (
                    <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
                      {remotePeers.map(peer => {
                        const checked = sendPeerIds.includes(peer.device_id);
                        return (
                          <button
                            key={peer.device_id}
                            type="button"
                            aria-pressed={checked}
                            className={`btn xs ${checked ? "accent" : ""}`}
                            onClick={() => {
                              sendPeersManuallySelected.current = true;
                              setSendPeerIds(prev =>
                                prev.includes(peer.device_id)
                                  ? prev.filter(id => id !== peer.device_id)
                                  : [...prev, peer.device_id],
                              );
                            }}
                          >
                            <span className={`dot ${peer.connected ? "" : "off"}`} aria-hidden="true" />
                            <span>{peer.device_name}</span>
                            {!peer.connected && <span style={{ color: "var(--ink-3)" }}> (offline)</span>}
                          </button>
                        );
                      })}
                    </div>
                  )}
                  <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                    <button type="button" className="btn sm" onClick={() => void handlePickTransferFiles(false)}>
                      <UploadIcon size={12} /> Add files…
                    </button>
                    <button type="button" className="btn sm" onClick={() => void handlePickTransferFiles(true)}>
                      <FolderIcon size={12} /> Add folder…
                    </button>
                    <input
                      style={{ flex: 1, minWidth: 140 }}
                      value={sendNote}
                      onChange={e => setSendNote(e.target.value)}
                      placeholder="Add a note (optional)"
                    />
                    <button
                      type="button"
                      className="btn sm pri"
                      disabled={sendingFiles || !sendPeerIds.length || !sendPaths.length}
                      onClick={() => void handleSendFiles()}
                    >
                      <SendIcon size={12} /> {sendingFiles ? "Sending…" : `Send (${sendPaths.length})`}
                    </button>
                  </div>
                  {sendPaths.length > 0 && (
                    <div style={{ display: "flex", gap: 4, flexWrap: "wrap" }}>
                      {sendPaths.map(p => (
                        <button key={p} type="button" className="btn xs" onClick={() => setSendPaths(prev => prev.filter(x => x !== p))}>
                          {p.split(/[\\/]/).pop()} <CloseIcon size={10} />
                        </button>
                      ))}
                    </div>
                  )}
                  {transfers.length > 0 && (
                    <>
                      <div className="ws-settings-divider" />
                      <div className="ws-section-head">
                        <strong style={{ fontSize: 12 }}>Transfers ({transfers.length})</strong>
                        {finishedTransfers > 0 && (
                          <button type="button" className="btn xs" onClick={() => void runTransfer(() => api.clearFinishedTransfers())}>
                            Clear finished
                          </button>
                        )}
                      </div>
                      <div className="dev-list" style={{ maxHeight: 290 }}>
                        {transfers.map(t => {
                          const pct = t.total_bytes > 0 ? Math.min(100, Math.round((t.transferred_bytes / t.total_bytes) * 100)) : t.status === "completed" ? 100 : 0;
                          const firstSaved = t.saved_paths[0] ?? t.save_dir;
                          return (
                            <div className="dev-row" key={t.transfer_id} style={{ flexDirection: "column", alignItems: "stretch", gap: 5 }}>
                              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8 }}>
                                <div style={{ fontSize: 12, fontWeight: 600 }}>
                                  {t.direction === "outgoing" ? "To " : "From "}
                                  {t.peer_device_name} · {t.total_files} {t.total_files === 1 ? "file" : "files"} ({formatSize(t.total_bytes)})
                                </div>
                                <span style={{ fontSize: 12, flexShrink: 0, color: t.status === "completed" ? "var(--sig-em)" : t.status === "failed" ? "var(--sig-rose)" : "var(--ink-2)" }}>
                                  {TRANSFER_LABELS[t.status] ?? t.status}
                                </span>
                              </div>
                              {t.note && <p style={{ margin: 0, fontSize: 12, whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{t.note}</p>}
                              {t.error && <p style={{ margin: 0, fontSize: 12, color: "var(--sig-rose)" }} role="status">{describeError(t.error).message}</p>}
                              {(t.status === "transferring" || t.status === "completed") && (
                                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                                  <div className="prog-track" style={{ flex: 1 }}>
                                    <div className="prog-fill" style={{ width: `${pct}%` }} />
                                  </div>
                                  <span style={{ fontSize: 12, color: "var(--ink-3)" }}>
                                    {pct}%{t.status === "transferring" ? ` · ${formatRate(t.bytes_per_sec)} ${formatEta(t.eta_secs)}` : ""}
                                  </span>
                                </div>
                              )}
                              <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
                                {t.direction === "incoming" && t.status === "offered" && (
                                  <>
                                    <button type="button" className="btn xs pri" onClick={() => void runTransfer(() => api.acceptTransfer(t.transfer_id))}>Accept</button>
                                    <button type="button" className="btn xs" onClick={() => void runTransfer(() => api.declineTransfer(t.transfer_id, "Declined"))}>Decline</button>
                                  </>
                                )}
                                {(t.status === "transferring" || (t.direction === "outgoing" && t.status === "offered") || interruptedDownload(t)) && (
                                  <button type="button" className="btn xs" onClick={() => void runTransfer(() => api.cancelTransfer(t.transfer_id, "Cancelled"))}>Cancel</button>
                                )}
                                {t.status === "completed" && firstSaved && (
                                  <>
                                    <button type="button" className="btn xs" onClick={() => void run(() => api.openPath(firstSaved))}>Open</button>
                                    <button type="button" className="btn xs" onClick={() => void run(() => api.revealPath(firstSaved))}>Show in folder</button>
                                  </>
                                )}
                              </div>
                            </div>
                          );
                        })}
                      </div>
                    </>
                  )}
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                      <ServerIcon size={14} />
                      <strong>Relay</strong>
                    </div>
                  </div>
                  <form
                    style={{ display: "flex", flexDirection: "column", gap: 7 }}
                    onSubmit={e => {
                      e.preventDefault();
                      const clean = relay.trim();
                      if (clean && !/^https?:\/\//i.test(clean)) {
                        notify("The relay address must start with https:// or http://");
                        return;
                      }
                      void run(
                        () => api.configureRelay(clean || null, relayToken.trim() || null, false),
                        clean ? "Relay settings saved" : "Relay removed",
                      ).then(ok => { if (ok) setRelayToken(""); });
                    }}
                  >
                    <div className="ws-field-grid">
                      <label className="setting-label">
                        <span>Relay address</span>
                        <input value={relay} onChange={e => setRelay(e.target.value)} placeholder="https://relay.example.com" />
                      </label>
                      <label className="setting-label">
                        <span>Access token {status.relay_token_configured ? "(saved)" : ""}</span>
                        <input
                          type="password"
                          value={relayToken}
                          onChange={e => setRelayToken(e.target.value)}
                          placeholder={status.relay_token_configured ? "Leave blank to keep saved token" : "Optional access token"}
                        />
                      </label>
                    </div>
                    <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 6 }}>
                      <small style={{ color: "var(--ink-3)", fontSize: 12 }}>Used for your own devices only, never for teams.</small>
                      <div style={{ display: "flex", gap: 5 }}>
                        {status.relay_token_configured && (
                          <button
                            type="button"
                            className="btn xs rose"
                            onClick={() => void run(() => api.configureRelay(status.relay_url, null, true), "Relay token removed")}
                          >
                            Remove token
                          </button>
                        )}
                        <button type="submit" className="btn sm">Save relay</button>
                      </div>
                    </div>
                  </form>
                  <details>
                    <summary>Connection details for support</summary>
                    <div style={{ display: "flex", flexDirection: "column", gap: 6, paddingTop: 8 }}>
                  <div style={{ fontSize: 12, color: "var(--ink-3)", wordBreak: "break-all" }}>
                    Address: {status.quic_addr} · Group: {status.circle_id.slice(0, 12) || "—"} (version {status.circle_epoch})
                  </div>
                  {status.iroh_node_id && (
                    <button type="button" className="btn xs" style={{ alignSelf: "flex-start" }} onClick={() => copyValue(status.iroh_node_id!, notify, "Remote ID copied")}>
                      <CopyIcon size={11} /> Copy remote ID
                    </button>
                  )}
                  {remotePeers.map(peer => (
                    <div key={peer.device_id} style={{ fontSize: 12, color: "var(--ink-3)" }}>
                      {peer.device_name}: {presenceDetail(peer)}
                    </div>
                  ))}
                    </div>
                  </details>
                </div>
              </>
            )}

            {/* TAB 7: DEVELOPER (MCP & PLUGINS) */}
            {tab === "developer" && (
              <>
                <div className="settings-card">
                  <div className="ws-section-head">
                    <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                      <TerminalIcon size={14} />
                      <strong>AI tools (MCP server)</strong>
                    </div>
                    <span className="ws-section-meta">
                      {status.mcp_running ? "Running" : "Stopped"}
                    </span>
                  </div>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Run the MCP server</span>
                      <small>Lets AI tools on this computer read and add clips. They need the token below.</small>
                    </span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      checked={status.mcp_running}
                      onChange={e =>
                        void run(
                          () => api.setMcpEnabled(e.target.checked),
                          e.target.checked ? "MCP server started" : "MCP server stopped",
                        )
                      }
                    />
                  </label>
                  {status.mcp_running && status.mcp_addr && (
                    <div className="dev-row">
                      <span className="mono" style={{ fontSize: 12 }}>{status.mcp_addr}</span>
                      <button type="button" className="btn xs" onClick={() => copyValue(status.mcp_addr!, notify, "MCP endpoint copied")}>
                        <CopyIcon size={11} /> Copy link
                      </button>
                    </div>
                  )}
                  {status.mcp_running && status.mcp_token && (
                    <div className="dev-row">
                      <span className="mono" style={{ fontSize: 12 }}>Bearer {status.mcp_token.slice(0, 12)}…</span>
                      <button type="button" className="btn xs" onClick={() => copyValue(status.mcp_token!, notify, "MCP token copied")}>
                        <CopyIcon size={11} /> Copy token
                      </button>
                    </div>
                  )}
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                      <PlugIcon size={14} />
                      <strong>Plugins ({plugins.length})</strong>
                    </div>
                    <button
                      type="button"
                      className="btn xs"
                      disabled={refreshingPlugins}
                      onClick={async () => {
                        setRefreshingPlugins(true);
                        await onRefreshPlugins();
                        setRefreshingPlugins(false);
                      }}
                    >
                      <RefreshIcon size={11} /> {refreshingPlugins ? "Refreshing…" : "Refresh"}
                    </button>
                  </div>
                  {plugins.length === 0 ? (
                    <small style={{ color: "var(--ink-3)", fontSize: 12 }}>
                      No plugins found. Add them to the UniSync plugins folder, then choose Refresh.
                    </small>
                  ) : (
                    plugins.map(p => (
                      <div className="dev-row" key={p.id}>
                        <div style={{ minWidth: 0 }}>
                          <div style={{ fontSize: 12, fontWeight: 600 }}>{p.name} <span style={{ fontSize: 12, color: "var(--ink-3)" }}>v{p.version}</span></div>
                          <div style={{ fontSize: 12, color: "var(--ink-3)" }}>{p.description}</div>
                        </div>
                        {p.approved && !p.needs_reapproval ? (
                          <button
                            type="button"
                            className="btn xs rose"
                            onClick={() => void run(() => api.revokePlugin(p.id).then(onRefreshPlugins), `Revoked ${p.name}`)}
                          >
                            Revoke
                          </button>
                        ) : (
                          <button
                            type="button"
                            className="btn xs"
                            onClick={() => void run(() => api.approvePlugin(p.id, p.version).then(onRefreshPlugins), `Approved ${p.name}`)}
                          >
                            Approve
                          </button>
                        )}
                      </div>
                    ))
                  )}
                </div>
              </>
            )}

            {/* TAB 8: UPDATES & ENCRYPTED BACKUP */}
            {tab === "updates" && (
              <>
                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Software updates</strong>
                    <span className="ws-section-meta">Version {status.app_version}</span>
                  </div>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Automatically check for updates</span>
                      <small>Every update is checked for a valid signature before it installs.</small>
                    </span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      checked={status.auto_check_updates}
                      onChange={e => void run(() => api.setUpdatePrefs(e.target.checked, ""))}
                    />
                  </label>
                  <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                    <button type="button" className="btn sm" disabled={checkingUpdate || installingUpdate} onClick={() => void onCheckUpdates(true)}>
                      <RefreshIcon size={12} /> {checkingUpdate ? "Checking…" : "Check for updates"}
                    </button>
                  </div>
                  {updateInfo && (
                    <div className="dev-row" style={{ flexDirection: "column", alignItems: "stretch", gap: 7 }}>
                      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                        <strong style={{ fontSize: 12 }}>
                          {updateInfo.update_available
                            ? `Version ${updateInfo.latest_version} is ready`
                            : "You have the latest version"}
                        </strong>
                        {!updateInfo.update_available && <CheckIcon size={13} color="var(--sig-em)" aria-hidden="true" />}
                      </div>
                      {updateInfo.release_notes && renderReleaseNotes(updateInfo.release_notes)}
                      {updateInfo.update_available && (
                        <button type="button" className="btn sm pri" disabled={installingUpdate} onClick={() => void onInstallUpdate()}>
                          <DownloadIcon size={12} />
                          {installingUpdate ? "Downloading…" : `Install version ${updateInfo.latest_version}`}
                        </button>
                      )}
                    </div>
                  )}
                  {updateProgress && (
                    <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                      <div className="prog-track" style={{ width: "100%" }}>
                        <div className="prog-fill" style={{ width: `${dlPct}%` }} />
                      </div>
                      <small style={{ fontSize: 12, color: "var(--ink-3)" }}>
                        {updateProgress.stage === "downloading" ? "Downloading" : updateProgress.stage === "verified" ? "Signature checked" : updateProgress.stage} · {dlPct}% ({formatSize(updateProgress.downloaded_bytes)} / {formatSize(updateProgress.total_bytes)})
                      </small>
                    </div>
                  )}
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Encrypted backup</strong>
                  </div>
                  <small style={{ color: "var(--ink-3)", fontSize: 12 }}>
                    Save your history to a file locked with a passphrase, or add clips from one.
                  </small>
                  <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                    <button type="button" className="btn sm" onClick={() => openBackupForm("export")}>
                      <DownloadIcon size={12} /> Save a backup…
                    </button>
                    <button type="button" className="btn sm" onClick={() => openBackupForm("import")}>
                      <UploadIcon size={12} /> Import a backup…
                    </button>
                  </div>
                  {backupMode && (
                    <form
                      className="dev-row"
                      style={{ flexDirection: "column", alignItems: "stretch", gap: 7, borderColor: "var(--us-accent-border)" }}
                      onSubmit={e => {
                        e.preventDefault();
                        void handleBackupAction();
                      }}
                    >
                      <strong style={{ fontSize: 12 }}>
                        {backupMode === "export" ? "Choose a passphrase for this backup" : "Enter the backup's passphrase"}
                      </strong>
                      <input
                        type="password"
                        autoFocus
                        value={backupPassphrase}
                        onChange={e => setBackupPassphrase(e.target.value)}
                        placeholder="Passphrase"
                        aria-label="Backup passphrase"
                        autoComplete={backupMode === "export" ? "new-password" : "off"}
                      />
                      {backupMode === "export" && (
                        <>
                          {strength && <small style={{ color: strength.color, fontSize: 12 }}>{strength.label}</small>}
                          <input
                            type="password"
                            value={backupRepeat}
                            onChange={e => setBackupRepeat(e.target.value)}
                            placeholder="Repeat passphrase"
                            aria-label="Repeat backup passphrase"
                            autoComplete="new-password"
                          />
                          {backupRepeat && backupRepeat !== backupPassphrase && (
                            <small role="alert" style={{ color: "var(--sig-rose)", fontSize: 12 }}>The two passphrases don&apos;t match.</small>
                          )}
                          <small style={{ color: "var(--ink-2)", fontSize: 12 }}>
                            Keep it somewhere safe. We can&apos;t recover this passphrase, and the backup can&apos;t be opened without it.
                          </small>
                        </>
                      )}
                      <div style={{ display: "flex", gap: 5, justifyContent: "flex-end" }}>
                        <button type="button" className="btn xs" onClick={() => openBackupForm(null)}>Cancel</button>
                        <button type="submit" className="btn xs pri" disabled={backupBusy || !backupReady}>
                          {backupMode === "export" ? "Save backup…" : "Choose backup…"}
                        </button>
                      </div>
                    </form>
                  )}
                </div>

                <div className="settings-card">
                  <div className="setting-row">
                    <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                      <Brand size={20} />
                      <div>
                        <strong style={{ fontSize: 12 }}>UniSync</strong>
                        <div style={{ fontSize: 12, color: "var(--ink-3)" }}>
                          Open source (GPL-3.0) · Solar icons (CC BY 4.0)
                        </div>
                      </div>
                    </div>
                  </div>
                </div>
              </>
            )}
          </div>
        </div>
      </div>
    </div>

      {revokePeer && (
        <ConfirmModal
          title={`Remove ${revokePeer.device_name}?`}
          description="It stops getting new clips. Clips already on it stay there. You can pair it again later."
          action="Remove device"
          cancel={() => setRevokePeer(null)}
          confirm={() => {
            const target = revokePeer;
            setRevokePeer(null);
            void run(() => api.revokeDevice(target.device_id, "Removed through UniSync desktop"), "Device removed").then(ok => {
              if (ok) setRemoteControlsRefreshKey(k => k + 1);
            });
          }}
        />
      )}

      {pendingImport && (
        <ConfirmModal
          title="Import encrypted backup?"
          description="The clips in this backup are added to your history. Nothing already in your history is removed."
          action="Import backup"
          destructive={false}
          cancel={() => setPendingImport(null)}
          confirm={() => {
            const req = pendingImport;
            setPendingImport(null);
            void run(async () => {
              const { imported, skipped } = await api.importBackup(req.path, req.passphrase);
              const omissions = skippedClips(skipped);
              notify("Backup imported", [`${imported} ${imported === 1 ? "clip" : "clips"} restored`, omissions].filter(Boolean).join(". "), omissions ? { tone: "error" } : undefined);
            }).then(ok => {
              // Keep the passphrase to correct a typing mistake.
              if (!ok) openBackupForm("import", req.passphrase);
            });
          }}
        />
      )}
    </>
  );
}
