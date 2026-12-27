import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { open, save } from "@tauri-apps/plugin-dialog";
import QRCode from "qrcode";
import { api, getDeviceTint, getDeviceTintSlot } from "./api";
import { AppearanceControls } from "./appearance";
import { Brand } from "./brand";
import { copyValue, formatSize, presenceDetail, timeAgo, Transport } from "./clips";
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
  UploadIcon,
  UsersGroupIcon,
  WifiIcon,
} from "./icons";
import { VerificationMotif } from "./motif";
import { OtpSettingsSection } from "./OtpSettingsSection";
import { privacyShortcutLabel } from "./PrivacyToggle";
import { RemotePhoneControlsCard } from "./RemotePhoneControlsCard";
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

type Notify = (title: string, detail?: string) => void;
type Run = (task: () => Promise<unknown>, success?: string) => Promise<boolean>;

export const MIB_BYTES = 1024 * 1024;
const PIN_ROTATION_DEFAULT_SECS = 30;
const QR_OFFER_DEFAULT_SECS = 180;
const TRANSPORT_ORDER = ["Lan", "MeshVpn", "P2pIroh", "OfflineRelay", null] as const;
const IS_MAC = typeof navigator !== "undefined" && /Mac/i.test(navigator.platform || navigator.userAgent);
const IS_LINUX = typeof navigator !== "undefined" && /Linux/i.test(navigator.userAgent) && !/Android/i.test(navigator.userAgent);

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
    return { statusLabel: "This device", detail: `${peer.platform} · This device`, online: true };
  }
  if (peer.connected) {
    const tier =
      peer.transport_tier === "Lan"
        ? "Direct LAN"
        : peer.transport_tier === "MeshVpn"
          ? "Mesh VPN"
          : peer.transport_tier === "P2pIroh"
            ? "Direct P2P"
            : peer.transport_tier === "OfflineRelay"
              ? "Encrypted Relay"
              : "Online";
    const latency = peer.latency_ms != null ? ` · ${peer.latency_ms.toFixed(1)} ms` : "";
    return { statusLabel: tier, detail: `${peer.platform} · ${tier}${latency}`, online: true };
  }
  if (peer.last_error?.includes("update the peer to reconcile")) {
    return { statusLabel: "Update needed", detail: `${peer.platform} · Update and reopen UniSync on this device`, online: false };
  }
  if (peer.seen_on_lan) {
    return { statusLabel: "Nearby", detail: `${peer.platform} · Seen on LAN`, online: false };
  }
  const lastTs = peer.last_seen_ms ?? peer.last_connected_ms;
  return {
    statusLabel: "Offline",
    detail: lastTs ? `${peer.platform} · Last seen ${timeAgo(lastTs, now)}` : `${peer.platform} · Offline`,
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
  if (trimmed.length < 8 || score <= 1) return { label: "Weak passphrase (use 12+ characters)", color: "var(--sig-rose)" };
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
    <div style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 11, color: "var(--ink-2)" }}>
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
}: {
  title: string;
  description: string;
  confirm: () => void;
  cancel: () => void;
  action?: string;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        cancel();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [cancel]);

  return (
    <div className="modal-scrim" role="dialog" aria-modal="true" aria-label={title} onClick={cancel}>
      <div className="modal-glass" style={{ maxWidth: 420 }} onClick={e => e.stopPropagation()}>
        <strong style={{ fontSize: 14 }}>{title}</strong>
        <p style={{ fontSize: 12, color: "var(--ink-2)", lineHeight: 1.5 }}>{description}</p>
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 6, marginTop: 4 }}>
          <button type="button" className="btn sm" onClick={cancel}>Cancel</button>
          <button type="button" className="btn sm rose" onClick={confirm}>{action}</button>
        </div>
      </div>
    </div>
  );
}

export function PairingRequestDialog({ prompt, run, onTeam }: { prompt: NearbyPairingPrompt; run: Run; onTeam: () => void }) {
  const [busy, setBusy] = useState(false);
  const [now, setNow] = useState(() => Date.now());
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

  if (prompt.approved) {
    return (
      <div className="modal-scrim" role="dialog" aria-modal="true" aria-label="Waiting for the other device">
        <div className="modal-glass" style={{ maxWidth: 440, borderColor: "var(--sig-em-bdr)" }}>
          <strong style={{ fontSize: 14 }}>Now confirm on {prompt.device_name}</strong>
          <div role="status" style={{ fontSize: 11, color: "var(--ink-2)" }}>
            You approved{compares ? ` code ${prompt.verification_code}` : ""}. Pairing finishes when the other device approves too.
          </div>
          <div style={{ display: "flex", justifyContent: "flex-end" }}>
            <button type="button" className="btn sm" disabled={busy} onClick={() => void respond(false)}>Cancel</button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="modal-scrim" role="dialog" aria-modal="true" aria-label={prompt.incoming ? "Incoming pairing request" : "Confirm pairing"}>
      <div className="modal-glass" style={{ maxWidth: 440, borderColor: "var(--sig-em-bdr)" }}>
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <VerificationMotif seed={prompt.verification_code || prompt.request_id} size={42} />
          <div>
            <strong style={{ fontSize: 14 }}>Is {prompt.device_name} your own device?</strong>
            <div style={{ fontSize: 11, color: "var(--ink-2)", marginTop: 2 }}>
              {prompt.platform} · {compares
                ? "Approve only if the other device shows the same six digits."
                : "This device used your PIN or QR code and wants to join."} Personal pairing shares clipboard history, including past items. For someone else, decline personal pairing and invite them to a team.
            </div>
          </div>
        </div>
        {compares && <div className="split-flap-row" aria-label={`Verification code ${digits.join(" ")}`}>
          <div className="flap-grp">
            {digits.slice(0, 3).map((d, i) => <div className="flap-digit" key={i}>{d}</div>)}
          </div>
          <div className="flap-grp">
            {digits.slice(3, 6).map((d, i) => <div className="flap-digit" key={i}>{d}</div>)}
          </div>
        </div>}
        {remainingSecs !== null && (
          <div className="mono" style={{ fontSize: 10.5, color: "var(--ink-3)", textAlign: "center" }}>
            {remainingSecs > 0 ? `Expires in ${formatCountdown(remainingSecs)}` : "Approval window expired"}
          </div>
        )}
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 6 }}>
          <button type="button" className="btn sm" disabled={busy} onClick={() => void respond(false)}>
            {prompt.incoming ? "Decline" : "Cancel"}
          </button>
          {prompt.incoming && <button type="button" className="btn sm cyan" disabled={busy || remainingSecs === 0} onClick={async () => {
            setBusy(true);
            if (await run(() => api.respondToNearbyPairing(prompt.request_id, false))) onTeam();
            else setBusy(false);
          }}>Invite to Teams instead</button>}
          <button type="button" className="btn sm pri" disabled={busy || remainingSecs === 0} onClick={() => void respond(true)}>
            <ShieldCheckIcon size={13} /> Sync my history
          </button>
        </div>
      </div>
    </div>
  );
}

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
  const [offerMode, setOfferMode] = useState<"QrSecret" | "Pin6">("Pin6");
  const [offer, setOffer] = useState<PairingOfferDto | null>(null);
  const [qrUrl, setQrUrl] = useState("");
  const [offerBusy, setOfferBusy] = useState(false);
  const [offerError, setOfferError] = useState("");
  const [now, setNow] = useState(() => Date.now());
  const [refreshing, setRefreshing] = useState(false);
  const [requestingId, setRequestingId] = useState<string | null>(null);
  const [joinMode, setJoinMode] = useState<"pin" | "qr">("pin");
  const [addr, setAddr] = useState("");
  const [pin, setPin] = useState("");
  const [uri, setUri] = useState("");
  const [joining, setJoining] = useState(false);
  const [review, setReview] = useState<PairingJoinDetails | null>(null);

  const pairedIds = useMemo(() => new Set(status.peers.map(p => p.device_id)), [status.peers]);
  const unpairedNearby = useMemo(() => sortNearbyPeers(nearby, pairedIds), [nearby, pairedIds]);

  const issueOffer = useCallback(async (mode: "QrSecret" | "Pin6") => {
    setOfferBusy(true);
    setOfferError("");
    try {
      const next = await api.startPairingAcceptor(mode);
      setOffer(next);
      setNow(Date.now());
    } catch (err) {
      setOfferError(String(err));
      setOffer(null);
    } finally {
      setOfferBusy(false);
    }
  }, []);

  useEffect(() => {
    if (!isOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      void api.cancelPairingAcceptor(null).catch(() => {});
    };
  }, [isOpen, onClose]);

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
  const selfEndpoint = offer?.listen_addr || status.peers.find(p => p.is_self)?.endpoints[0] || status.quic_addr;

  // Nothing is sent to the other device before the user has read who it is and what changes.
  async function reviewJoin() {
    await run(async () => {
      const details = await api.pairingJoinDetails(joinMode === "pin" ? undefined : uri.trim());
      if (details.expired) throw new Error("This pairing link has expired. Create a new one on the other device.");
      setReview(details);
    });
  }

  async function handleJoinSubmit(agreed: PairingJoinDetails) {
    setJoining(true);
    await run(async () => {
      const name =
        joinMode === "pin"
          ? await api.pairWithPin(addr.trim(), pin.trim(), agreed)
          : await api.pairWithQrUri(uri.trim(), agreed);
      notify("Device paired to Personal Circle", name);
      setAddr("");
      setPin("");
      setUri("");
      onClose();
    });
    setReview(null);
    setJoining(false);
  }

  return (
    <div className="modal-scrim" role="dialog" aria-modal="true" aria-label="Sync my own devices" onClick={onClose}>
      <div className="modal-glass" style={{ maxWidth: 500, borderColor: "var(--sig-em-bdr)" }} onClick={e => e.stopPropagation()}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 7, fontSize: 13.5, fontWeight: 650 }}>
            <RadarIcon size={16} active color="var(--sig-em)" />
            <span>Sync my own devices</span>
          </div>
          <button type="button" className="btn xs icon-only" aria-label="Close pairing dialog" onClick={onClose}>
            <CloseIcon size={13} />
          </button>
        </div>

        <div className="seg" style={{ alignSelf: "flex-start" }} role="tablist">
          <button type="button" className={tab === "radar" ? "on-em" : ""} onClick={() => setTab("radar")}>
            Nearby ({unpairedNearby.length})
          </button>
          <button type="button" className={tab === "offer" ? "on-em" : ""} onClick={() => setTab("offer")}>
            Show PIN / QR
          </button>
          <button type="button" className={tab === "join" ? "on-em" : ""} onClick={() => setTab("join")}>
            Enter PIN / Link
          </button>
        </div>

        {tab === "radar" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
              <span className="caps">Personal pairing shares clipboard history, including past items.</span>
              <button
                type="button"
                className="btn xs"
                disabled={refreshing}
                onClick={async () => {
                  setRefreshing(true);
                  await onRefreshNearby();
                  setRefreshing(false);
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
                  <div style={{ fontSize: 10.5, color: "var(--ink-3)", marginTop: 2 }}>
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
                      <div style={{ fontSize: 12.5, fontWeight: 620, display: "flex", alignItems: "center", gap: 6 }}>
                        <span className="trunc">{peer.device_name}</span>
                        <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>{peer.platform}</span>
                      </div>
                      <div className="mono trunc" style={{ fontSize: 9.5, color: "var(--sig-em)" }}>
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
          <div style={{ display: "flex", flexDirection: "column", gap: 9 }}>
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
                <RefreshIcon size={11} /> Rotate
              </button>
            </div>
            {offerError && (
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, color: "var(--sig-rose)", fontSize: 11 }}>
                <span>{offerError}</span>
                {/lockout|locked/i.test(offerError) && (
                  <button
                    type="button"
                    className="btn xs amb"
                    onClick={() => void run(() => api.resetPairingLockout(), "Lockout reset").then(ok => { if (ok) void issueOffer(offerMode); })}
                  >
                    Reset Lockout
                  </button>
                )}
              </div>
            )}
            {offerMode === "Pin6" && offer?.pin6 && (
              <div style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 8, padding: "10px 0" }}>
                <div className="split-flap-row">
                  <div className="flap-grp">
                    {offer.pin6.slice(0, 3).split("").map((d, i) => <div className="flap-digit" key={i}>{d}</div>)}
                  </div>
                  <div className="flap-grp">
                    {offer.pin6.slice(3, 6).split("").map((d, i) => <div className="flap-digit" key={i}>{d}</div>)}
                  </div>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <span className="mono" style={{ fontSize: 10, color: "var(--ink-3)" }}>
                    Rotates in {formatCountdown(expirySecs || PIN_ROTATION_DEFAULT_SECS)}
                  </span>
                  <button type="button" className="btn xs" onClick={() => copyValue(offer.pin6!, notify, "Pairing PIN copied")}>
                    <CopyIcon size={11} /> Copy PIN
                  </button>
                </div>
              </div>
            )}
            {offerMode === "QrSecret" && (
              <div style={{ display: "flex", alignItems: "center", gap: 14, padding: 10, borderRadius: 12, background: "var(--surface-well)" }}>
                {qrUrl ? (
                  <img src={qrUrl} alt="Pairing QR" style={{ width: 124, height: 124, borderRadius: 10, background: "#fff", padding: 4 }} />
                ) : (
                  <div style={{ width: 124, height: 124, borderRadius: 10, background: "var(--surface-2)", display: "flex", alignItems: "center", justifyContent: "center" }}>
                    <QrCodeIcon size={28} />
                  </div>
                )}
                <div style={{ display: "flex", flexDirection: "column", gap: 6, minWidth: 0 }}>
                  <strong style={{ fontSize: 12 }}>Scan with UniSync mobile or desktop</strong>
                  <span className="mono" style={{ fontSize: 10, color: "var(--ink-3)" }}>
                    Expires in {formatCountdown(expirySecs || QR_OFFER_DEFAULT_SECS)}
                  </span>
                  {offer?.qr_uri && (
                    <button type="button" className="btn xs" onClick={() => copyValue(offer.qr_uri!, notify, "Pairing URI copied")}>
                      <CopyIcon size={11} /> Copy Pairing Link
                    </button>
                  )}
                </div>
              </div>
            )}
            <div className="dev-row">
              <div style={{ minWidth: 0 }}>
                <div className="caps">This Device Address</div>
                <div className="mono trunc" style={{ fontSize: 10.5 }}>{selfEndpoint}</div>
              </div>
              <button type="button" className="btn xs" onClick={() => copyValue(selfEndpoint, notify, "Address copied")}>
                <CopyIcon size={11} /> Copy
              </button>
            </div>
          </div>
        )}

        {tab === "join" && review && (
          <div style={{ display: "flex", flexDirection: "column", gap: 9 }} role="group" aria-label="Confirm joining">
            <strong style={{ fontSize: 13 }}>
              {joinMode === "pin"
                ? `Join the device at ${addr.trim()}?`
                : review.device_name ? `Join “${review.device_name}”?` : "Join a device that didn’t give a readable name?"}
            </strong>
            <div style={{ fontSize: 11, color: "var(--ink-2)" }}>
              Personal pairing shares clipboard history, including past items. Only join a device you own.
              {review.leaves_circle && ` This device will leave its current Circle and stop syncing with ${review.other_circle_members} other device${review.other_circle_members === 1 ? "" : "s"}.`}
            </div>
            {joining && <div role="status" style={{ fontSize: 11 }}>Approve this device on the other one to finish.</div>}
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 6 }}>
              <button type="button" className="btn sm" disabled={joining} onClick={() => setReview(null)}>Back</button>
              <button type="button" className="btn sm pri" disabled={joining} onClick={() => void handleJoinSubmit(review)}>
                {joining ? "Pairing…" : review.leaves_circle ? "Leave and join" : "Join"}
              </button>
            </div>
          </div>
        )}

        {tab === "join" && !review && (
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
                  placeholder="Device address (e.g. 192.168.1.42:41833) or iroh ID"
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
                placeholder="Paste unisync:// pairing URI"
                aria-label="Pairing link"
              />
            )}
            <button
              type="submit"
              className="btn sm pri"
              disabled={joining || (joinMode === "pin" ? pin.length !== 6 || !addr.trim() : !uri.trim())}
            >
              Join Personal Circle <ArrowRightIcon size={12} />
            </button>
          </form>
        )}

        <div className="ws-settings-divider" />
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <button
            type="button"
            className="btn xs cyan"
            onClick={() => {
              onClose();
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
  onClose: () => void;
  status: StatusDto;
  appearance: Appearance;
  changeAppearance: (value: Appearance) => void;
  spacesState: SpacesStateDto;
  onSpacesStateChange: (next: SpacesStateDto) => void;
  hotkeyPrefs: HotkeyPrefsDto;
  onHotkeyPrefsChange: (next: HotkeyPrefsDto) => void;
  /** Optional host-sequenced hotkey save handler shared with host reads. */
  onSaveHotkeyPrefs?: (next: HotkeyPrefsDto) => Promise<boolean>;
  /** True when the host (App) already owns sequenced remote-settings-changed hotkey sync. */
  hotkeySyncManagedByHost?: boolean;
  onClipboardPolicyChange: (next: ClipboardDownloadPolicyState) => void;
  transfers: FileTransferDto[];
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
    name: "Standard (Recommended)",
    subtitle: IS_LINUX ? "Alt+Shift+V Stack · Super+Shift+V Shelf" : IS_MAC ? "⌥⇧V Stack · ⌘⇧V Shelf · ⌃⇧V Next" : "Alt+Shift+V Stack · Ctrl+Shift+V Shelf",
    copied_stack: "Alt+Shift+V",
    quick_shelf: IS_MAC ? "Command+Shift+V" : IS_LINUX ? "Super+Shift+V" : "Ctrl+Shift+V",
    paste_next: IS_MAC ? "Control+Shift+V" : "Ctrl+Alt+Shift+V",
  },
  plain_text_purist: {
    name: "Plain-Text Purist",
    subtitle: "Frees Ctrl+Shift+V / ⌘⇧V for plain-text paste; binds Shelf to Alt+Shift+S",
    copied_stack: "Alt+Shift+V",
    quick_shelf: "Alt+Shift+S",
    paste_next: IS_MAC ? "Control+Shift+V" : "Ctrl+Alt+Shift+V",
  },
  stack_only: {
    name: "Stack Only",
    subtitle: "Minimal single-hotkey setup focused on cursor-anchored Copied Stack",
    copied_stack: "Alt+Shift+V",
    quick_shelf: "",
    paste_next: IS_MAC ? "Control+Shift+V" : "Ctrl+Alt+Shift+V",
  },
};

function formatRecordedShortcut(event: KeyboardEvent): string | null {
  const key = event.key;
  if (["Control", "Shift", "Alt", "Meta"].includes(key)) return null;
  const parts: string[] = [];
  if (event.metaKey) parts.push(IS_MAC ? "Command" : "Super");
  if (event.ctrlKey) parts.push(IS_MAC ? "Control" : "Ctrl");
  if (event.altKey) parts.push("Alt");
  if (event.shiftKey) parts.push("Shift");
  if (parts.length === 0) return null;
  const normalized = key.length === 1 ? key.toUpperCase() : key;
  // CD-04: Permanently block OS quit shortcut!
  if (normalized === "Q" && (event.metaKey || event.ctrlKey) && !event.shiftKey && !event.altKey) {
    return "__BANNED_QUIT__";
  }
  parts.push(normalized);
  return parts.join("+");
}

export function canSubmitSpaceRoutingRule(pattern: string, adding = false): boolean {
  return !adding && pattern.trim().length > 0;
}

export function SettingsModal({
  open: isOpen,
  initialTab = "general",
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
  const [deviceName, setDeviceName] = useState(status.device_name);
  const [ttlDays, setTtlDays] = useState(String(status.media_ttl_days));
  const [maxMb, setMaxMb] = useState(String(status.max_storage_mb));
  const [excluded, setExcluded] = useState("");
  const [relay, setRelay] = useState(status.relay_url ?? "");
  const [relayToken, setRelayToken] = useState("");
  const [refreshingPlugins, setRefreshingPlugins] = useState(false);
  const [capturingNow, setCapturingNow] = useState(false);

  // Hotkey Recorder & Save State
  const [recordingField, setRecordingField] = useState<"copied_stack" | "quick_shelf" | "paste_next" | "main_window" | null>(null);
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
        const detail = String(err);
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
  const [backupBusy, setBackupBusy] = useState(false);
  const [pendingImport, setPendingImport] = useState<{ path: string; passphrase: string } | null>(null);

  useEffect(() => {
    if (isOpen) setTab(initialTab);
  }, [isOpen, initialTab]);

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

  useEffect(() => {
    if (!isOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (recordingField) {
        e.preventDefault();
        e.stopPropagation();
        if (e.key === "Escape") {
          setRecordingField(null);
          return;
        }
        const recorded = formatRecordedShortcut(e);
        if (recorded === "__BANNED_QUIT__") {
          notify("Shortcut blocked (CD-04)", "Quit shortcut is permanently reserved by the OS.");
          return;
        }
        if (recorded) {
          const nextPrefs: HotkeyPrefsDto = { ...hotkeyPrefs, [recordingField]: recorded };
          void saveHotkeyPrefs(nextPrefs, {
            successTitle: "Hotkey updated",
            successDetail: recorded,
            errorTitle: "Couldn't update hotkey",
          });
          setRecordingField(null);
        }
        return;
      }
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [isOpen, onClose, recordingField, hotkeyPrefs, saveHotkeyPrefs, notify]);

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
      setPolicyError(built.error || "Invalid policy");
      return;
    }
    setPolicyError("");
    setPolicySaving(applyToCircle ? "circle" : "local");
    try {
      const saved = await api.setClipboardDownloadPolicy(built.policy, applyToCircle);
      policyLimitEdited.current = false;
      onClipboardPolicyChange(saved);
      notify(applyToCircle ? "Applied clipboard rule to Circle" : "Clipboard rule updated");
    } catch (err) {
      setPolicyError(String(err));
      notify("Couldn't save clipboard rule", String(err));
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

  async function handleAddSpaceRule() {
    if (!canAddRule) return;
    const field = rulePatternInput.current;
    const restoreFocus = field?.form?.contains(document.activeElement);
    setAddingRule(true);
    try {
      const rule: SpaceRoutingRuleDto = {
        rule_id: `rule-${Date.now().toString(36)}`,
        match_kind: ruleKind,
        pattern: rulePattern.trim(),
        target_space: ruleTarget,
        priority: spacesState.routing_rules.length * 10 + 10,
        enabled: true,
      };
      const next = await api.upsertSpaceRoutingRule(rule);
      onSpacesStateChange(next);
      setRulePattern("");
      notify("Space routing rule added", `${rule.pattern} → ${rule.target_space === "work" ? "Work" : "Personal"}`);
    } catch (err) {
      notify("Couldn't add routing rule", String(err));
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
      notify("Couldn't open file picker", String(err));
    }
  }

  async function handleSendFiles() {
    if (!sendPeerIds.length || !sendPaths.length || sendingFiles) return;
    setSendingFiles(true);
    try {
      const res = await api.sendFiles(sendPeerIds, sendPaths, sendNote.trim() || null);
      const errs = res.filter(r => r.error);
      if (errs.length) {
        notify("Some transfers failed", errs.map(e => e.error).join("; "));
      } else {
        notify("File transfer started", `${sendPaths.length} item(s) sent over QUIC BLAKE3`);
        setSendPaths([]);
        setSendNote("");
      }
      await run(async () => {});
    } catch (err) {
      notify("Couldn't send files", String(err));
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
      notify("Couldn't change download folder", String(err));
    }
  }

  async function handleBackupAction() {
    if (!backupMode || !backupPassphrase.trim() || backupBusy) return;
    setBackupBusy(true);
    try {
      const filters = [{ name: "UniSync backup", extensions: ["unisync"] }];
      if (backupMode === "export") {
        const dest = await save({ defaultPath: "unisync-backup.unisync", filters });
        if (dest) {
          await run(async () => {
            const skipped = await api.exportBackup(dest, backupPassphrase);
            notify("Encrypted backup exported", skipped.length
              ? `${skipped.length} clips skipped · ${skipped.map(item => item.fileName ?? item.itemId).join(", ")}`
              : undefined);
          });
          setBackupMode(null);
          setBackupPassphrase("");
        }
      } else {
        const src = await open({ filters, multiple: false, directory: false });
        if (typeof src === "string") {
          setPendingImport({ path: src, passphrase: backupPassphrase });
          setBackupMode(null);
          setBackupPassphrase("");
        }
      }
    } catch (err) {
      notify("Backup dialog error", String(err));
    } finally {
      setBackupBusy(false);
    }
  }

  const dlPct =
    updateProgress && updateProgress.total_bytes > 0
      ? Math.min(100, Math.round((updateProgress.downloaded_bytes / updateProgress.total_bytes) * 100))
      : 0;
  const finishedTransfers = transfers.filter(
    t => t.status === "completed" || t.status === "declined" || t.status === "cancelled" || t.status === "failed",
  ).length;
  const strength = backupMode === "export" ? passphraseStrength(backupPassphrase) : null;

  const navItems: readonly { id: SettingsTabId; label: string; Icon: typeof SettingsIcon }[] = [
    { id: "general", label: "General & Theme", Icon: SettingsIcon },
    { id: "spaces", label: "Spaces & Routing", Icon: LayersIcon },
    { id: "hotkeys", label: "Hotkeys & Stack", Icon: KeyboardIcon },
    { id: "clipboard", label: "Sync & Privacy", Icon: ClipboardIcon },
    { id: "otp", label: "OTP, IMAP & Regex", Icon: ShieldKeyholeIcon },
    { id: "transfers", label: "Devices & Transfers", Icon: UsersGroupIcon },
    { id: "developer", label: "MCP & Plugins", Icon: TerminalIcon },
    { id: "updates", label: "Updates & Backup", Icon: SparklesIcon },
  ];

  return (
    <div className="modal-scrim" role="dialog" aria-modal="true" aria-label="UniSync Settings" onClick={onClose}>
      <div className="settings-modal" onClick={e => e.stopPropagation()}>
        <header className="settings-header">
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <SettingsIcon size={16} active color="var(--us-accent-fg)" />
            <strong style={{ fontSize: 13.5 }}>Settings</strong>
            <span className="kbd">v{status.app_version}</span>
          </div>
          <button type="button" className="btn xs icon-only" aria-label="Close settings" onClick={onClose}>
            <CloseIcon size={13} />
          </button>
        </header>

        <div className="settings-body">
          <nav className="settings-sidebar" aria-label="Settings categories">
            {navItems.map(({ id, label, Icon }) => {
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
                    <strong>Device Identity &amp; Startup</strong>
                    <span className="ws-section-meta mono">{status.platform}</span>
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
                      <span>Launch at login</span>
                      <small>{status.autostart == null
                        ? "Login status unavailable. Check your system login items."
                        : "Start UniSync quietly in the tray when you sign in."}</small>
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
                    <strong>Aether Material &amp; Appearance</strong>
                  </div>
                  <AppearanceControls value={appearance} change={changeAppearance} />
                </div>

                <div className="settings-card retention-card">
                  <div className="ws-section-head">
                    <strong>Vault Retention &amp; Storage</strong>
                  </div>
                  <form
                    onSubmit={e => {
                      e.preventDefault();
                      const days = Math.max(1, Math.min(365, Math.round(Number(ttlDays) || 7)));
                      const mb = Math.max(128, Math.min(102_400, Math.round(Number(maxMb) || 2048)));
                      setTtlDays(String(days));
                      setMaxMb(String(mb));
                      void run(() => api.setRetentionPolicy(days, mb), "Storage policy saved");
                    }}
                  >
                    <label className="setting-label">
                      <span>Keep media (days)</span>
                      <input type="number" min={1} max={365} value={ttlDays} onChange={e => setTtlDays(e.target.value)} />
                    </label>
                    <label className="setting-label">
                      <span>Storage limit (MB)</span>
                      <input type="number" min={128} max={102400} value={maxMb} onChange={e => setMaxMb(e.target.value)} />
                    </label>
                    <button type="submit" className="btn">Save Policy</button>
                  </form>
                  <div className="ws-settings-divider" />
                  <div className="setting-row">
                    <span className="setting-label">
                      <span>Clear unpinned clipboard history</span>
                      <small>Includes 60-second undo grace window.</small>
                    </span>
                    <button type="button" className="btn rose" onClick={removeUnpinned}>
                      <TrashIcon size={12} /> Clear Unpinned…
                    </button>
                  </div>
                </div>
              </>
            )}

            {/* TAB 2: SPACES & AUTO-ROUTING (CD-16 – CD-19) */}
            {tab === "spaces" && (
              <>
                <div className="settings-card">
                  <div className="ws-section-head">
                    <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
                      <SpaceGlyph space="both" size={12} />
                      <strong>UniSync Spaces (Personal vs. Work)</strong>
                    </div>
                    <span className={`btn xs ${spacesState.enabled ? "work" : ""}`} style={{ cursor: "default" }}>
                      {spacesState.enabled ? "Active" : "Off (Day-1 Default)"}
                    </span>
                  </div>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Enable Personal &amp; Work Spaces</span>
                      <small>Separates Signal Emerald Personal and Executive Cobalt Work with domain-separated keys and ⌘` instant peek.</small>
                    </span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      checked={spacesState.enabled}
                      onChange={async e => {
                        try {
                          const next = await api.setSpacesEnabled(e.target.checked);
                          onSpacesStateChange(next);
                          notify(next.enabled ? "UniSync Spaces enabled" : "UniSync Spaces disabled");
                        } catch (err) {
                          notify("Couldn't update Spaces", String(err));
                        }
                      }}
                    />
                  </label>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Work Safe Screen-Share Lock</span>
                      <small>Locks Personal Space behind a shield across Main Split, Quick Shelf, and Copied Stack.</small>
                    </span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      disabled={!spacesState.enabled}
                      checked={spacesState.work_safe}
                      onChange={async e => {
                        try {
                          const next = await api.setWorkSafe(e.target.checked);
                          onSpacesStateChange(next);
                          notify(next.work_safe ? "Work Safe engaged" : "Work Safe released");
                        } catch (err) {
                          notify("Couldn't update Work Safe", String(err));
                        }
                      }}
                    />
                  </label>
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Device Space Roles (Cryptographic Sync Wall)</strong>
                    <span className="ws-section-meta">Work-only devices never receive Personal frames</span>
                  </div>
                  <div className="dev-list" style={{ maxHeight: 180 }}>
                    {sortCirclePeers(status.peers).map(peer => {
                      const role: DeviceSpaceRole = spacesState.device_roles[peer.device_id] ?? peer.space_role ?? "dual";
                      return (
                        <div className="dev-row" key={peer.device_id}>
                          <div style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0 }}>
                            <PlatformIcon platform={peer.platform} size={14} />
                            <div style={{ minWidth: 0 }}>
                              <div style={{ fontSize: 11.5, fontWeight: 590 }} className="trunc">
                                {peer.device_name} {peer.is_self ? "(This device)" : ""}
                              </div>
                              <div className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>{peer.platform}</div>
                            </div>
                          </div>
                          <div className="seg">
                            {(["personal", "work", "dual"] as const).map(r => (
                              <button
                                key={r}
                                type="button"
                                className={role === r ? (r === "work" ? "on-work" : r === "personal" ? "on-em" : "on") : ""}
                                onClick={() => void run(async () => {
                                  const next = await api.setDeviceSpaceRole(peer.device_id, r);
                                  onSpacesStateChange(next);
                                }, `${peer.device_name} set to ${r}`)}
                              >
                                {r === "personal" ? "Personal" : r === "work" ? "Work" : "Dual"}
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
                    <strong>4-Tier Auto-Routing Rules ({spacesState.routing_rules.length})</strong>
                  </div>
                  <div className="dev-list" style={{ maxHeight: 168 }}>
                    {spacesState.routing_rules.map(rule => (
                      <div className="dev-row" key={rule.rule_id}>
                        <div style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0 }}>
                          <span className={`space-pip ${rule.target_space}`}>
                            {rule.target_space === "work" ? "■ Work" : "● Personal"}
                          </span>
                          <span className="kbd">{rule.match_kind}</span>
                          <span className="mono trunc" style={{ fontSize: 11 }}>{rule.pattern}</span>
                        </div>
                        <input
                          className="switch"
                          type="checkbox"
                          role="switch"
                          checked={rule.enabled}
                          onChange={async e => {
                            try {
                              const next = await api.upsertSpaceRoutingRule({ ...rule, enabled: e.target.checked });
                              onSpacesStateChange(next);
                            } catch (err) {
                              notify("Couldn't update routing rule", String(err));
                            }
                          }}
                        />
                      </div>
                    ))}
                  </div>
                  <div className="routing-controls-wrap">
                    <form
                      className="routing-controls-form"
                      aria-label="Add auto-routing rule"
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
                          <option value="domain">Domain</option>
                          <option value="browser_profile">Browser Profile</option>
                          <option value="wifi_ssid">Wi-Fi SSID</option>
                          <option value="os_focus">OS Focus</option>
                          <option value="schedule">Work Hours</option>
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
                        placeholder="Pattern (e.g. Figma, linear.app, Office-WiFi)"
                      />

                      <div className="routing-select-wrap">
                        <select
                          aria-label="Target space"
                          disabled={addingRule}
                          value={ruleTarget}
                          onChange={e => setRuleTarget(e.target.value as SpaceId)}
                        >
                          <option value="work">→ Work Space</option>
                          <option value="personal">→ Personal Space</option>
                        </select>
                        <ChevronDownIcon size={12} aria-hidden="true" />
                      </div>

                      <button type="submit" className="btn" disabled={!canAddRule}>
                        <PlusIcon size={12} aria-hidden="true" /> {addingRule ? "Adding…" : "Add"}
                      </button>
                    </form>
                  </div>
                </div>
              </>
            )}

            {/* TAB 3: HOTKEYS & PASTE STACK (CD-01 – CD-05, CD-15) */}
            {tab === "hotkeys" && (
              <>
                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Global Hotkey Presets (CD-02)</strong>
                    <span className="ws-section-meta">Zero terminal / AltGr / Quit collisions</span>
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
                            textAlign: "left",
                            padding: 9,
                          }}
                          onClick={() => void applyHotkeyPreset(pid)}
                        >
                          <strong style={{ fontSize: 11.5 }}>{p.name}</strong>
                          <small style={{ fontSize: 10, color: "var(--ink-3)", marginTop: 2 }}>{p.subtitle}</small>
                        </button>
                      );
                    })}
                  </div>
                  {hotkeyError && (
                    <small role="alert" data-testid="hotkey-error" style={{ color: "var(--sig-rose)" }}>
                      {hotkeyError}
                    </small>
                  )}
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Interactive Keycap Recorder</strong>
                    <span className="ws-section-meta">Click a keycap and press a new chord (Esc cancels)</span>
                  </div>
                  {(
                    [
                      ["copied_stack", "Quick Copied Stack (Caret / Cursor Popover)", hotkeyPrefs.copied_stack || "Unbound"],
                      ["quick_shelf", "Quick Shelf (Bottom Visual Overlay)", hotkeyPrefs.quick_shelf || "Unbound"],
                      ["paste_next", "Paste Next (FIFO / LIFO Zero-Focus)", hotkeyPrefs.paste_next || "Unbound"],
                      ["main_window", "Main Split Studio (Optional)", hotkeyPrefs.main_window || "Unbound"],
                    ] as const
                  ).map(([field, label, val]) => {
                    const isRec = recordingField === field;
                    return (
                      <div className="setting-row" key={field}>
                        <span className="setting-label">
                          <span>{label}</span>
                        </span>
                        <button
                          type="button"
                          className={`btn sm mono ${isRec ? "amb" : ""}`}
                          disabled={hotkeySaving}
                          onClick={() => setRecordingField(isRec ? null : field)}
                        >
                          <KeyboardIcon size={12} />
                          {isRec ? "Press chord…" : val}
                        </button>
                      </div>
                    );
                  })}
                  {status.hotkey_registered === false && (
                    <small style={{ color: "var(--sig-rose)" }}>
                      The active global hotkey couldn&apos;t be registered (another app may hold it). Choose another chord.
                    </small>
                  )}
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Overlay &amp; Paste Stack Behavior (CD-03, CD-04, CD-15)</strong>
                  </div>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Bare digits 1–9 fast-paste in overlays</span>
                      <small>Default OFF (uses {IS_MAC ? "⌘1–9" : "Ctrl+1–9"} so digits filter Search unconditionally).</small>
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
                        Auto-Pop Paste Stack on {IS_MAC ? "⌘V" : "Ctrl+V"}
                        <span className="btn xs amb" style={{ height: 17, cursor: "default" }}>Experimental</span>
                      </span>
                      <small>Strictly OFF by default. Includes atomic re-entrancy mutex, 30s idle auto-disarm, and automatic password-manager/Admin bypass.</small>
                    </span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      checked={hotkeyPrefs.experimental_auto_pop}
                      disabled={hotkeySaving}
                      onChange={e =>
                        void saveHotkeyPrefs(
                          { ...hotkeyPrefs, experimental_auto_pop: e.target.checked },
                          { errorTitle: "Couldn't update hotkey settings" },
                        )
                      }
                    />
                  </label>
                  <div className="ws-settings-divider" />
                  <div className="ws-field-grid" style={{ fontSize: 10.5, color: "var(--ink-2)" }}>
                    <div><span className="kbd">{IS_MAC ? "⌘K" : "Ctrl+K"}</span> Focus Search</div>
                    <div><span className="kbd">{IS_MAC ? "⌘⇧S" : "Ctrl+Shift+S"}</span> Split &amp; Route to Team</div>
                    <div><span className="kbd">{IS_MAC ? "⌘E / ⌘⇧E" : "Ctrl+E / Ctrl+Shift+E"}</span> Enqueue / Load Paste Stack</div>
                    <div><span className="kbd">{IS_MAC ? "⌘S" : "Ctrl+S"}</span> Flip FIFO / LIFO in Stack</div>
                    <div><span className="kbd">{IS_MAC ? "⌘`" : "Ctrl+`"}</span> Switch / Peek Space</div>
                    <div><span className="kbd">{IS_MAC ? "⌘⇧I" : "Ctrl+Shift+I"}</span> Toggle Team Inbox</div>
                    <div><span className="kbd">{privacyShortcutLabel(IS_MAC)}</span> Hide content across UniSync (main window)</div>
                  </div>
                </div>
              </>
            )}

            {/* TAB 4: SYNC, CLIPBOARD DOWNLOAD POLICY & PRIVACY */}
            {tab === "clipboard" && (
              <>
                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Clipboard Capture &amp; Sync</strong>
                    <span className="kbd">{policyState.uses_shared ? "Shared Circle Rule" : "This Device"}</span>
                  </div>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Save clipboard history</span>
                      <small>Automatically record items you copy on this device into SQLCipher vault.</small>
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
                      <span>Sync clipboard with Personal Circle</span>
                      <small>Share new copies and apply incoming clips across paired devices.</small>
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
                      <span>Manual clipboard capture</span>
                      <small>
                        {status.capture_now_available
                          ? "Immediately capture the current OS clipboard item into vault & sync to Circle."
                          : "Manual capture is unavailable on this platform session."}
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
                          notify(captured ? "Clipboard captured" : "No new clipboard item to capture");
                        });
                        setCapturingNow(false);
                      }}
                    >
                      <ClipboardIcon size={12} />
                      {capturingNow ? "Capturing…" : "Capture Now"}
                    </button>
                  </div>

                  <div className="ws-settings-divider" />
                  <div className="setting-row">
                    <strong style={{ fontSize: 12 }}>Automatic paste &amp; downloads</strong>
                    <span className="kbd">{describeClipboardPolicy(policyState.effective)}</span>
                  </div>
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    {(
                      [
                        ["off", "Off (history only)", "Save incoming clips without modifying this device's clipboard."],
                        ["text_only", "Text and links only", "Apply text and links automatically. Download attachments manually."],
                        ["size_limit", "Text + attachments", "Download incoming images and files automatically."],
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
                            <div style={{ fontSize: 11.5, fontWeight: 590 }}>{title}</div>
                            <div style={{ fontSize: 10, color: "var(--ink-3)" }}>{desc}</div>
                          </div>
                        </div>
                      </label>
                    ))}
                  </div>
                  {draftPolicyMode === "size_limit" && (
                    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                      <label className="setting-row">
                        <span className="setting-label"><span>Set a custom limit</span></span>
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
                          <span style={{ fontSize: 11, color: "var(--ink-3)" }}>MB per clipboard item</span>
                          <button type="submit" className="btn" disabled={!draftPolicy.policy || policySaving !== null}>Apply</button>
                        </form>
                      ) : (
                        <small>Unlimited by size. Large attachments can use more data and storage.</small>
                      )}
                    </div>
                  )}
                  <div className="attachment-limit-form">
                    <button type="button" className="btn" disabled={!draftPolicy.policy || policySaving !== null} onClick={() => void saveClipboardPolicy(true)}>
                      {policySaving === "circle" ? "Applying to Circle…" : "Apply to all paired devices"}
                    </button>
                    {(policyError || draftPolicy.error) && <small role="alert" style={{ color: "var(--sig-rose)" }}>{policyError || draftPolicy.error}</small>}
                  </div>
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Privacy &amp; Ignored Apps</strong>
                    <span className="btn xs em" style={{ cursor: "default" }}><LockIcon size={11} /> Passwords Protected</span>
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
                      <span>Keep removals on this device</span>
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
                  <strong style={{ fontSize: 11.5 }}>Ignored apps ({status.excluded_apps.length})</strong>
                  {status.wayland_exclusion_limited && (
                    <small style={{ color: "var(--ink-3)", fontSize: 10.5 }}>
                      Wayland restricts foreground app inspection; exclusions may not match every compositor window.
                    </small>
                  )}
                  <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
                    {status.excluded_apps.map(app => (
                      <button
                        key={app}
                        type="button"
                        className="btn xs"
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

            {/* TAB 5: OTP, IMAP & REGEX */}
            {tab === "otp" && <OtpSettingsSection run={run} notify={notify} />}

            {/* TAB 6: DEVICES, DIRECT FILE TRANSFERS & RELAY */}
            {tab === "transfers" && (
              <>
                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Personal Circle Devices ({status.peers.length})</strong>
                    <button
                      type="button"
                      className="btn xs pri"
                      onClick={() => {
                        onClose();
                        onOpenPairDevice();
                      }}
                    >
                      <PlusIcon size={11} /> Pair Device
                    </button>
                  </div>
                  <div className="dev-list" style={{ maxHeight: 185 }}>
                    {sortCirclePeers(status.peers).map(peer => {
                      const summary = peerPresenceSummary(peer);
                      const slot = getDeviceTintSlot(peer.device_id, undefined, peer.color_slot);
                      const tint = getDeviceTint(slot);
                      return (
                        <div className="dev-row" key={peer.device_id}>
                          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                            <PlatformIcon platform={peer.platform} size={15} color={tint.dark} active={peer.connected || peer.is_self} />
                            <span className={`dot ${summary.online ? "" : "off"}`} />
                            <div style={{ minWidth: 0 }}>
                              <div style={{ fontSize: 11.5, fontWeight: 590 }} className="trunc">{peer.device_name}</div>
                              <div className="mono trunc" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>{summary.detail}</div>
                            </div>
                          </div>
                          <div style={{ display: "flex", alignItems: "center", gap: 5 }}>
                            {peer.is_self ? <span className="kbd">This PC</span> : <Transport peer={peer} showTier />}
                            {!peer.is_self && (
                              <button
                                type="button"
                                className="btn xs rose icon-only"
                                title={`Revoke ${peer.device_name}`}
                                onClick={() => setRevokePeer(peer)}
                              >
                                <TrashIcon size={11} />
                              </button>
                            )}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </div>

                <RemotePhoneControlsCard
                  personalPeers={status.peers}
                  refreshSignal={remoteControlsRefreshKey}
                  notify={notify}
                />

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Direct Any-Size File Transfers (QUIC BLAKE3)</strong>
                    <label style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 11 }}>
                      <input
                        className="switch"
                        type="checkbox"
                        role="switch"
                        checked={status.auto_accept_files}
                        onChange={e => void run(() => api.setTransferPrefs(e.target.checked, status.download_dir))}
                      />
                      <span>Quick Save</span>
                    </label>
                  </div>
                  <div className="setting-row">
                    <span className="mono trunc" style={{ fontSize: 10.5, color: "var(--ink-2)" }} title={status.download_dir}>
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
                            <span className={`dot ${peer.connected ? "" : "off"}`} />
                            {peer.device_name}
                          </button>
                        );
                      })}
                    </div>
                  )}
                  <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                    <button type="button" className="btn sm" onClick={() => void handlePickTransferFiles(false)}>
                      <UploadIcon size={12} /> Add Files…
                    </button>
                    <button type="button" className="btn sm" onClick={() => void handlePickTransferFiles(true)}>
                      <FolderIcon size={12} /> Add Folder…
                    </button>
                    <input
                      style={{ flex: 1, minWidth: 140 }}
                      value={sendNote}
                      onChange={e => setSendNote(e.target.value)}
                      placeholder="Optional transfer note…"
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
                        <button key={p} type="button" className="btn xs mono" onClick={() => setSendPaths(prev => prev.filter(x => x !== p))}>
                          {p.split(/[\\/]/).pop()} <CloseIcon size={10} />
                        </button>
                      ))}
                    </div>
                  )}
                  {transfers.length > 0 && (
                    <>
                      <div className="ws-settings-divider" />
                      <div className="ws-section-head">
                        <strong style={{ fontSize: 11.5 }}>Active &amp; Recent ({transfers.length})</strong>
                        {finishedTransfers > 0 && (
                          <button type="button" className="btn xs" onClick={() => void run(() => api.clearFinishedTransfers())}>
                            Clear finished
                          </button>
                        )}
                      </div>
                      <div className="dev-list" style={{ maxHeight: 165 }}>
                        {transfers.map(t => {
                          const pct = t.total_bytes > 0 ? Math.min(100, Math.round((t.transferred_bytes / t.total_bytes) * 100)) : t.status === "completed" ? 100 : 0;
                          const firstSaved = t.saved_paths[0] ?? t.save_dir;
                          return (
                            <div className="dev-row" key={t.transfer_id} style={{ flexDirection: "column", alignItems: "stretch", gap: 5 }}>
                              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8 }}>
                                <div style={{ fontSize: 11.5, fontWeight: 590 }}>
                                  {t.direction === "outgoing" ? "To " : "From "}
                                  {t.peer_device_name} · {t.total_files} {t.total_files === 1 ? "file" : "files"} ({formatSize(t.total_bytes)})
                                </div>
                                <span className={`btn xs ${t.status === "completed" ? "em" : t.status === "failed" ? "rose" : "amb"}`} style={{ cursor: "default" }}>
                                  {t.status}
                                </span>
                              </div>
                              {t.note && <p style={{ margin: 0, fontSize: 10, whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{t.note}</p>}
                              {t.error && <p style={{ margin: 0, fontSize: 10 }} role="status">{t.error}</p>}
                              {(t.status === "transferring" || t.status === "completed") && (
                                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                                  <div className="prog-track" style={{ flex: 1 }}>
                                    <div className="prog-fill" style={{ width: `${pct}%` }} />
                                  </div>
                                  <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                                    {pct}%{t.status === "transferring" ? ` · ${formatRate(t.bytes_per_sec)} ${formatEta(t.eta_secs)}` : ""}
                                  </span>
                                </div>
                              )}
                              <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
                                {t.direction === "incoming" && t.status === "offered" && (
                                  <>
                                    <button type="button" className="btn xs pri" onClick={() => void run(() => api.acceptTransfer(t.transfer_id))}>Accept</button>
                                    <button type="button" className="btn xs rose" onClick={() => void run(() => api.declineTransfer(t.transfer_id, "Declined"))}>Decline</button>
                                  </>
                                )}
                                {(t.status === "transferring" || (t.direction === "outgoing" && t.status === "offered")) && (
                                  <button type="button" className="btn xs rose" onClick={() => void run(() => api.cancelTransfer(t.transfer_id, "Cancelled"))}>Cancel</button>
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
                      <strong>Custom Relay &amp; Diagnostics</strong>
                    </div>
                  </div>
                  <form
                    style={{ display: "flex", flexDirection: "column", gap: 7 }}
                    onSubmit={e => {
                      e.preventDefault();
                      const clean = relay.trim();
                      if (clean && !/^https?:\/\//i.test(clean)) {
                        notify("Enter an HTTP or HTTPS relay URL");
                        return;
                      }
                      void run(
                        () => api.configureRelay(clean || null, relayToken.trim() || null, false),
                        clean ? "Relay settings saved" : "Relay cleared",
                      ).then(ok => { if (ok) setRelayToken(""); });
                    }}
                  >
                    <div className="ws-field-grid">
                      <label className="setting-label">
                        <span>Relay URL</span>
                        <input value={relay} onChange={e => setRelay(e.target.value)} placeholder="https://relay.example.com" />
                      </label>
                      <label className="setting-label">
                        <span>Access Token {status.relay_token_configured ? "(Saved)" : ""}</span>
                        <input
                          type="password"
                          value={relayToken}
                          onChange={e => setRelayToken(e.target.value)}
                          placeholder={status.relay_token_configured ? "Leave blank to keep saved token" : "Optional access token"}
                        />
                      </label>
                    </div>
                    <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 6 }}>
                      <small style={{ color: "var(--ink-3)", fontSize: 10 }}>Personal Circle only · Never used for LAN Team Circles.</small>
                      <div style={{ display: "flex", gap: 5 }}>
                        {status.relay_token_configured && (
                          <button
                            type="button"
                            className="btn xs rose"
                            onClick={() => void run(() => api.configureRelay(status.relay_url, null, true), "Relay token cleared")}
                          >
                            Clear Token
                          </button>
                        )}
                        <button type="submit" className="btn sm">Save Relay</button>
                      </div>
                    </div>
                  </form>
                  <div className="ws-settings-divider" />
                  <div className="mono" style={{ fontSize: 10, color: "var(--ink-3)", wordBreak: "break-all" }}>
                    QUIC: {status.quic_addr} · Circle: {status.circle_id.slice(0, 12) || "—"} (epoch {status.circle_epoch})
                  </div>
                  {status.iroh_node_id && (
                    <button type="button" className="btn xs" style={{ alignSelf: "flex-start" }} onClick={() => copyValue(status.iroh_node_id!, notify, "Remote node ID copied")}>
                      <CopyIcon size={11} /> Copy Remote Node ID
                    </button>
                  )}
                  {remotePeers.map(peer => (
                    <div className="mono" key={peer.device_id} style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                      {peer.device_name}: {presenceDetail(peer)}
                    </div>
                  ))}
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
                      <strong>Local Authenticated MCP Server (127.0.0.1)</strong>
                    </div>
                    <span className={`btn xs ${status.mcp_running ? "em" : ""}`} style={{ cursor: "default" }}>
                      {status.mcp_running ? "Running" : "Stopped"}
                    </span>
                  </div>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Enable local MCP server</span>
                      <small>Exposes bearer-token authenticated clipboard tools for local coding agents.</small>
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
                      <span className="mono" style={{ fontSize: 10.5 }}>{status.mcp_addr}</span>
                      <button type="button" className="btn xs" onClick={() => copyValue(status.mcp_addr!, notify, "MCP endpoint copied")}>
                        <CopyIcon size={11} /> Copy URL
                      </button>
                    </div>
                  )}
                  {status.mcp_running && status.mcp_token && (
                    <div className="dev-row">
                      <span className="mono" style={{ fontSize: 10.5 }}>Bearer {status.mcp_token.slice(0, 12)}…</span>
                      <button type="button" className="btn xs" onClick={() => copyValue(status.mcp_token!, notify, "MCP token copied")}>
                        <CopyIcon size={11} /> Copy Token
                      </button>
                    </div>
                  )}
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                      <PlugIcon size={14} />
                      <strong>External Script Plugins ({plugins.length})</strong>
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
                    <small style={{ color: "var(--ink-3)", fontSize: 11 }}>
                      Place plugin manifests in your UniSync plugins folder, then click Refresh to approve and run them from the Detail Stage.
                    </small>
                  ) : (
                    plugins.map(p => (
                      <div className="dev-row" key={p.id}>
                        <div style={{ minWidth: 0 }}>
                          <div style={{ fontSize: 11.5, fontWeight: 600 }}>{p.name} <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>v{p.version}</span></div>
                          <div style={{ fontSize: 10, color: "var(--ink-3)" }}>{p.description}</div>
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
                            className="btn xs em"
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
                    <strong>Software Updates (Sparkle / Ed25519 Signed)</strong>
                    <span className="kbd">v{status.app_version}</span>
                  </div>
                  <label className="setting-row">
                    <span className="setting-label">
                      <span>Automatically check for updates</span>
                      <small>Checks signed release feed in the background.</small>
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
                    <button type="button" className="btn sm pri" disabled={checkingUpdate || installingUpdate} onClick={() => void onCheckUpdates(true)}>
                      <RefreshIcon size={12} /> {checkingUpdate ? "Checking…" : "Check for Updates"}
                    </button>
                  </div>
                  {updateInfo && (
                    <div className="dev-row" style={{ flexDirection: "column", alignItems: "stretch", gap: 7 }}>
                      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                        <strong style={{ fontSize: 12 }}>
                          {updateInfo.update_available
                            ? `Version ${updateInfo.latest_version} available`
                            : `Up to date (v${updateInfo.current_version})`}
                        </strong>
                        {!updateInfo.update_available && <span className="btn xs em" style={{ cursor: "default" }}><CheckIcon size={11} /> Latest</span>}
                      </div>
                      {updateInfo.release_notes && renderReleaseNotes(updateInfo.release_notes)}
                      {updateInfo.update_available && (
                        <button type="button" className="btn sm pri" disabled={installingUpdate} onClick={() => void onInstallUpdate()}>
                          <DownloadIcon size={12} />
                          {installingUpdate ? "Downloading & verifying…" : `Install v${updateInfo.latest_version}`}
                        </button>
                      )}
                    </div>
                  )}
                  {updateProgress && (
                    <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                      <div className="prog-track" style={{ width: "100%" }}>
                        <div className="prog-fill" style={{ width: `${dlPct}%` }} />
                      </div>
                      <small className="mono" style={{ fontSize: 10, color: "var(--ink-3)" }}>
                        {updateProgress.stage} · {dlPct}% ({formatSize(updateProgress.downloaded_bytes)} / {formatSize(updateProgress.total_bytes)})
                      </small>
                    </div>
                  )}
                </div>

                <div className="settings-card">
                  <div className="ws-section-head">
                    <strong>Encrypted Vault Backup</strong>
                  </div>
                  <small style={{ color: "var(--ink-3)", fontSize: 11 }}>
                    Export or restore your SQLCipher clipboard history as a passphrase-encrypted <code className="mono">.unisync</code> archive.
                  </small>
                  <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                    <button type="button" className="btn sm" onClick={() => { setBackupMode("export"); setBackupPassphrase(""); }}>
                      <DownloadIcon size={12} /> Export Encrypted Backup…
                    </button>
                    <button type="button" className="btn sm" onClick={() => { setBackupMode("import"); setBackupPassphrase(""); }}>
                      <UploadIcon size={12} /> Import Backup…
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
                      <strong style={{ fontSize: 11.5 }}>
                        {backupMode === "export" ? "Choose encryption passphrase" : "Enter backup passphrase"}
                      </strong>
                      <input
                        type="password"
                        autoFocus
                        value={backupPassphrase}
                        onChange={e => setBackupPassphrase(e.target.value)}
                        placeholder="Passphrase…"
                      />
                      {strength && <small style={{ color: strength.color, fontSize: 10.5 }}>{strength.label}</small>}
                      <div style={{ display: "flex", gap: 5, justifyContent: "flex-end" }}>
                        <button type="button" className="btn xs" onClick={() => setBackupMode(null)}>Cancel</button>
                        <button type="submit" className="btn xs pri" disabled={backupBusy || !backupPassphrase.trim()}>
                          {backupMode === "export" ? "Save Archive…" : "Select Archive…"}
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
                        <strong style={{ fontSize: 12 }}>UniSync Aether v5.1</strong>
                        <div style={{ fontSize: 10, color: "var(--ink-3)" }}>
                          Open Source GPL-3.0 · Solar Icons (CC BY 4.0) · Zero-Cloud E2EE
                        </div>
                      </div>
                    </div>
                    <span className="kbd">v{status.app_version}</span>
                  </div>
                </div>
              </>
            )}
          </div>
        </div>
      </div>

      {revokePeer && (
        <ConfirmModal
          title={`Revoke ${revokePeer.device_name}?`}
          description="This device will immediately lose access to future Personal Circle sync. You can pair it again later."
          action="Revoke Device"
          cancel={() => setRevokePeer(null)}
          confirm={() => {
            const target = revokePeer;
            setRevokePeer(null);
            void run(() => api.revokeDevice(target.device_id, "Removed through UniSync desktop"), "Device revoked").then(ok => {
              if (ok) setRemoteControlsRefreshKey(k => k + 1);
            });
          }}
        />
      )}

      {pendingImport && (
        <ConfirmModal
          title="Import encrypted backup?"
          description="UniSync will decrypt and merge clips from this archive into your local vault."
          action="Import Backup"
          cancel={() => setPendingImport(null)}
          confirm={() => {
            const req = pendingImport;
            setPendingImport(null);
            void run(async () => {
              const { imported, skipped } = await api.importBackup(req.path, req.passphrase);
              const omissions = skipped.length
                ? ` · ${skipped.length} clips skipped · ${skipped.map(item => item.fileName ?? item.itemId).join(", ")}`
                : "";
              notify("Backup imported", `${imported} clips restored${omissions}`);
            });
          }}
        />
      )}
    </div>
  );
}
