import { useEffect, useRef, useState, type ClipboardEvent, type ReactNode } from "react";
import {
  ArrowLeft, ArrowRight, Check, ChevronRight, CircleDot, Copy, Cpu, Download, FileUp,
  FolderOpen, KeyRound, Laptop, Lock, Plus, Puzzle, QrCode, RefreshCw, Send, ShieldCheck,
  Sparkles, Trash2, Upload, UsersRound, Wifi, X,
} from "lucide-react";
import { open, save } from "@tauri-apps/plugin-dialog";
import QRCode from "qrcode";
import { api } from "./api";
import { AppearanceControls } from "./appearance";
import { Brand } from "./brand";
import { copyValue, formatSize, presenceDetail, Transport } from "./clips";
import type {
  Appearance, DiscoveredPeerDto, FileTransferDto, NearbyPairingPrompt, PairingOfferDto, PeerDto, PluginDto,
  StatusDto, UpdateCheckDto, UpdateProgressDto,
} from "./types";

type Notify = (title: string, detail?: string) => void;
type Run = (task: () => Promise<unknown>, success?: string) => Promise<boolean>;

export function Modal({ title, description, confirm, cancel, action = "Confirm" }: {
  title: string; description: string; confirm: () => void; cancel: () => void; action?: string;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  return <dialog ref={dialog} className="confirm-dialog" onCancel={event => { event.preventDefault(); cancel(); }}
    aria-labelledby="confirm-title" aria-describedby="confirm-description">
    <h2 id="confirm-title">{title}</h2><p id="confirm-description">{description}</p>
    <div className="row end"><button className="button secondary" autoFocus onClick={cancel}>Cancel</button>
      <button className="button danger" onClick={confirm}>{action}</button></div>
  </dialog>;
}

export function PairingRequest({ prompt, run }: { prompt: NearbyPairingPrompt; run: Run }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => { dialog.current?.showModal(); }, []);

  async function respond(approve: boolean) {
    setBusy(true);
    const accepted = await run(() => api.respondToNearbyPairing(prompt.request_id, approve));
    if (!accepted) setBusy(false);
  }

  return <dialog ref={dialog} className="confirm-dialog" aria-labelledby="pairing-title"
    onCancel={event => { event.preventDefault(); if (!busy) void respond(false); }}>
    <h2 id="pairing-title">Pair with {prompt.device_name}?</h2>
    <p>{prompt.platform} · Confirm the code matches the one on the requesting device.</p>
    <p className="mono"><strong>{prompt.verification_code}</strong></p>
    <div className="row end">
      <button className="button secondary" autoFocus disabled={busy} onClick={() => void respond(false)}>Deny</button>
      <button className="button primary" disabled={busy} onClick={() => void respond(true)}>Approve</button>
    </div>
  </dialog>;
}

function Section({ title, icon, children }: { title: string; icon?: ReactNode; children: ReactNode }) {
  return <section className="section">
    <h2>{icon}{title}</h2>
    <div className="section-body">{children}</div>
  </section>;
}

function PinInput({ value, setValue, first }: { value: string; setValue: (value: string) => void; first: React.RefObject<HTMLInputElement | null> }) {
  const group = useRef<HTMLDivElement>(null);
  const focus = (index: number) => group.current?.querySelectorAll("input")[Math.min(Math.max(index, 0), 5)]?.focus();
  const replace = (index: number, text: string) => {
    const next = value.padEnd(6, " ").split("");
    text.slice(0, 6 - index).split("").forEach((digit, relative) => { next[index + relative] = digit; });
    setValue(next.join("").trimEnd());
    focus(index + text.length);
  };
  const paste = (event: ClipboardEvent<HTMLInputElement>, index: number) => {
    const digits = event.clipboardData.getData("text").replace(/\D/g, "").slice(0, 6);
    if (digits) { event.preventDefault(); replace(digits.length === 6 ? 0 : index, digits); }
  };
  return <div className="pin-boxes" ref={group} role="group" aria-label="Six-digit pairing PIN" dir="ltr">
    {Array.from({ length: 6 }, (_, index) => <input type="text" inputMode="numeric"
      key={index} ref={index === 0 ? first : undefined} value={value[index]?.trim() ?? ""}
      autoComplete={index === 0 ? "one-time-code" : "off"} aria-label={"PIN digit " + (index + 1)}
      onFocus={event => event.target.select()} onPaste={event => paste(event, index)}
      onChange={event => {
        const digits = event.target.value.replace(/\D/g, "");
        if (digits) replace(digits.length === 6 ? 0 : index, digits);
        else setValue((value.slice(0, index) + " " + value.slice(index + 1)).trimEnd());
      }}
      onKeyDown={event => {
        if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
          event.preventDefault();
          focus(index + (event.key === "ArrowLeft" ? -1 : 1));
        }
        if (event.key === "Backspace" && !value[index]?.trim()) focus(index - 1);
      }} />)}
  </div>;
}

export function CircleHub({ status, nearby, run, notify, pairOnOpen }: {
  status: StatusDto; nearby: DiscoveredPeerDto[]; run: Run; notify: Notify; pairOnOpen: boolean;
}) {
  const [offer, setOffer] = useState<PairingOfferDto | null>(null);
  const [offerMode, setOfferMode] = useState<"QrSecret" | "Pin6">("QrSecret");
  const [qr, setQr] = useState("");
  const [statusTime, setStatusTime] = useState(Date.now());
  const [addr, setAddr] = useState("");
  const [pin, setPin] = useState("");
  const [joinMode, setJoinMode] = useState<"qr" | "pin">("pin");
  const [uri, setUri] = useState("");
  const [busy, setBusy] = useState(false);
  const [revoke, setRevoke] = useState<PeerDto | null>(null);
  const pairSection = useRef<HTMLDivElement>(null);
  const first = useRef<HTMLInputElement>(null);
  const joined = useRef(status.peers.length);
  const expiry = offer ? Math.max(0, Math.ceil((offer.expires_at_ms - statusTime) / 1000)) : 0;
  const onlyUnpaired = nearby.filter(peer => !status.peers.some(member => member.device_id === peer.device_id));
  const peers = [...status.peers].sort((a, b) =>
    Number(b.is_self) - Number(a.is_self) ||
    Number(b.connected) - Number(a.connected) ||
    ["Lan", "MeshVpn", "P2pIroh", "OfflineRelay", null].indexOf(a.transport_tier) -
      ["Lan", "MeshVpn", "P2pIroh", "OfflineRelay", null].indexOf(b.transport_tier) ||
    a.device_name.localeCompare(b.device_name));
  const connected = peers.filter(peer => !peer.is_self && peer.connected).length;

  useEffect(() => {
    if (pairOnOpen) pairSection.current?.scrollIntoView({ block: "start" });
  }, [pairOnOpen]);

  useEffect(() => {
    if (!offer) return;
    const interval = window.setInterval(() => setStatusTime(Date.now()), 1000);
    return () => window.clearInterval(interval);
  }, [offer]);

  useEffect(() => {
    let current = true;
    if (offer?.qr_uri) void QRCode.toDataURL(offer.qr_uri, {
      width: 200, margin: 4, errorCorrectionLevel: "H", color: { dark: "#0B0D12", light: "#FFFFFF" },
    }).then(value => { if (current) setQr(value); }, () => { if (current) setQr(""); });
    return () => { current = false; };
  }, [offer]);

  useEffect(() => {
    if (status.peers.length > joined.current) setOffer(null);
    joined.current = status.peers.length;
  }, [status.peers.length]);

  async function startOffer() {
    setBusy(true);
    setQr("");
    await run(async () => {
      setOffer(await api.startPairingAcceptor(offerMode));
      setStatusTime(Date.now());
    });
    setBusy(false);
  }

  async function join() {
    setBusy(true);
    await run(async () => {
      const name = joinMode === "pin" ? await api.pairWithPin(addr.trim(), pin) : await api.pairWithQrUri(uri.trim());
      setPin(""); setUri(""); setAddr("");
      notify("Device paired", name);
    });
    setBusy(false);
  }

  return <main className="work-page">
    <div className="page-title">
      <div><h1>Device Circle</h1><p>Manage the devices that can share your encrypted clipboard.</p></div>
      <span className="pill accent-pill"><ShieldCheck size={14} />Signed epoch {status.circle_epoch}</span>
    </div>
    <Section title="Your devices" icon={<UsersRound size={17} />}>
      <div className="setting-row"><small className="mono">Circle {status.circle_id.slice(0, 12) || "—"}</small>
        <small>{connected} online · {peers.length} devices</small></div>
      {peers.length === 1 && peers[0]?.is_self && <p>Only this device is paired. Nearby devices you have not paired stay in the list below, and that list is empty when none are on the network.</p>}
      {peers.map(peer => <div className="device-row" key={peer.device_id}>
        <div className="device-icon"><Laptop size={18} /></div>
        <div className="grow overflow"><strong>{peer.device_name}</strong><small>{peer.platform}{peer.is_self && " · This device"}{!peer.is_self && presenceDetail(peer) ? " · " + presenceDetail(peer) : ""}</small></div>
        {peer.is_self ? <span className="pill cached"><Check size={12} />This device</span> : <Transport peer={peer} />}
        {peer.iroh_node_id && <button className="icon-button" aria-label={"Copy iroh Node ID for " + peer.device_name} title="Copy iroh Node ID"
          onClick={() => copyValue(peer.iroh_node_id!, notify, "Node ID copied")}><Copy size={15} /></button>}
        {!peer.is_self && <button className="icon-button danger-text" title="Revoke device" aria-label={"Revoke " + peer.device_name} onClick={() => setRevoke(peer)}><Trash2 size={16} /></button>}
      </div>)}
      {status.iroh_node_id && !peers.some(peer => peer.is_self && peer.iroh_node_id) &&
        <button className="button secondary" onClick={() => copyValue(status.iroh_node_id!, notify, "Node ID copied")}><Copy size={15} />Copy my iroh Node ID</button>}
    </Section>
    <div className="pair-grid" ref={pairSection}>
      <Section title="Add a device" icon={<Plus size={17} />}>
        <p>Show a QR code or PIN to a device you want to add.</p>
        <div className="segments" role="group" aria-label="Pairing offer type">
          <button aria-pressed={offerMode === "QrSecret"} onClick={() => { setOfferMode("QrSecret"); setOffer(null); }}><QrCode size={15} />QR code</button>
          <button aria-pressed={offerMode === "Pin6"} onClick={() => { setOfferMode("Pin6"); setOffer(null); }}><KeyRound size={15} />6-digit PIN</button>
        </div>
        {offer && expiry > 0 && <div className="pair-offer">
          {offerMode === "QrSecret" && qr && <div className="qr-plate"><img src={qr} alt="Scan this QR code on the other device" /><div><Brand size={32} /></div></div>}
          {offer.pin6 && <div className="pin-boxes pin-display" aria-label={"Pairing PIN " + offer.pin6.split("").join(" ")} dir="ltr">
            {offer.pin6.split("").map((digit, index) => <span key={index}>{digit}</span>)}
          </div>}
          <small role="status">Waiting for the other device · Expires in {Math.floor(expiry / 60)}:{String(expiry % 60).padStart(2, "0")}</small>
          <progress value={expiry} max={180} aria-label="Pairing offer time remaining" />
          {offer.qr_uri && <button className="button secondary" onClick={() => copyValue(offer.qr_uri!, notify, "Pairing link copied")}><Copy size={14} />Copy link</button>}
          <details><summary>Connection address</summary><p className="mono break-word">{offer.listen_addr}</p></details>
        </div>}
        {offer && !expiry && <p className="muted">This pairing offer has expired.</p>}
        <button className="button primary" disabled={busy} onClick={() => void startOffer()}>{offer ? "Create new offer" : offerMode === "QrSecret" ? "Show QR code" : "Show PIN"}</button>
      </Section>
      <Section title="Join a circle" icon={<CircleDot size={17} />}>
        <p>Use a link or PIN shown on a device in the circle.</p>
        <div className="segments" role="group" aria-label="Join method">
          <button aria-pressed={joinMode === "pin"} onClick={() => setJoinMode("pin")}><KeyRound size={15} />Address + PIN</button>
          <button aria-pressed={joinMode === "qr"} onClick={() => setJoinMode("qr")}><QrCode size={15} />Pairing link</button>
        </div>
        <form className="stack" onSubmit={event => { event.preventDefault(); void join(); }}>
          {joinMode === "pin" ? <>
            <label>Address or iroh Node ID<input value={addr} onChange={event => setAddr(event.target.value)} placeholder="IP address and port" /></label>
            <PinInput value={pin} setValue={setPin} first={first} />
          </> : <label>Pairing link<input value={uri} onChange={event => setUri(event.target.value)} placeholder="Paste the pairing link" /></label>}
          <button className="button secondary" type="submit" disabled={busy || (joinMode === "pin" ? !/^\d{6}$/.test(pin) || !addr.trim() : !uri.trim())}>Join circle<ArrowRight size={14} /></button>
        </form>
      </Section>
    </div>
    <Section title="Nearby on this network" icon={<Wifi size={17} />}>
      {onlyUnpaired.length === 0 && <p>No unpaired devices found on this network.</p>}
      {onlyUnpaired.map(peer => <div className="device-row" key={peer.device_id}>
        <div className="device-icon"><Laptop size={18} /></div>
        <div className="grow"><strong>{peer.device_name}</strong><small>{peer.platform} · {peer.addr}</small></div>
        <button className="button secondary" disabled={busy || !!status.nearby_pairing} onClick={async () => {
          if (peer.supports_nearby_pairing) {
            setBusy(true);
            await run(() => api.requestNearbyPairing(peer.device_id), "Device paired");
            setBusy(false);
            return;
          }
          setJoinMode("pin"); setAddr(peer.addr);
          window.requestAnimationFrame(() => first.current?.focus());
        }}>{peer.supports_nearby_pairing ? "Pair" : "Use PIN"}<ChevronRight size={14} /></button>
      </div>)}
    </Section>
    {revoke && <Modal title={"Revoke " + revoke.device_name + "?"}
      description="This device will lose access to future clipboard sync. You can pair it again later."
      action="Revoke device" cancel={() => setRevoke(null)} confirm={() => {
        const peer = revoke;
        setRevoke(null);
        void run(() => api.revokeDevice(peer.device_id, "Removed through UniSync desktop"), "Device revoked");
      }} />}
  </main>;
}

export const shortcuts = [
  ["Ctrl/⌘ + K or /", "Focus search"],
  ["↑ / ↓", "Select a clip"],
  ["Enter / Shift + Enter", "Copy / copy plain text"],
  ["Space", "Toggle clip details"],
  ["Ctrl/⌘ + click or Shift + click", "Multi-select clips in paste order"],
  ["Ctrl/⌘ + 1–9", "Paste a recent clip by position"],
  ["P / Ctrl/⌘ + P", "Pin or unpin clip"],
  ["Ctrl/⌘ + E", "Edit clip"],
  ["Delete / Backspace", "Remove with 60-second undo"],
  ["Ctrl/⌘ + X / Ctrl/⌘ + Z", "Cut / undo remove"],
  ["Escape", "Clear search or selection"],
];

function formatRate(bps: number) {
  if (!Number.isFinite(bps) || bps <= 0) return "—";
  return formatSize(bps) + "/s";
}

function formatEta(secs: number | null) {
  if (secs == null || !Number.isFinite(secs) || secs < 0) return "";
  if (secs < 60) return Math.ceil(secs) + "s left";
  const mins = Math.floor(secs / 60);
  const rem = Math.ceil(secs % 60);
  return mins + "m " + rem + "s left";
}

export function SendFilesPage({
  status,
  transfers,
  droppedPaths,
  clearDroppedPaths,
  run,
  notify,
}: {
  status: StatusDto;
  transfers: FileTransferDto[];
  droppedPaths: string[];
  clearDroppedPaths: () => void;
  run: Run;
  notify: Notify;
}) {
  const recipients = status.peers.filter(p => !p.is_self);
  const [selectedPeers, setSelectedPeers] = useState<string[]>([]);
  const [stagedPaths, setStagedPaths] = useState<string[]>([]);
  const [note, setNote] = useState("");
  const [sending, setSending] = useState(false);

  useEffect(() => {
    setSelectedPeers(prev => {
      const valid = prev.filter(id => recipients.some(p => p.device_id === id));
      if (valid.length > 0) return valid;
      const preferred = recipients.find(peer => peer.connected) ?? recipients[0];
      return preferred ? [preferred.device_id] : [];
    });
  }, [status.peers]);

  useEffect(() => {
    if (droppedPaths.length > 0) {
      setStagedPaths(prev => [...new Set([...prev, ...droppedPaths])]);
      clearDroppedPaths();
    }
  }, [droppedPaths, clearDroppedPaths]);

  async function pickFiles(directory: boolean) {
    try {
      const res = await open({ multiple: true, directory });
      if (!res) return;
      const list = Array.isArray(res) ? res : [res];
      setStagedPaths(prev => [...new Set([...prev, ...list])]);
    } catch (error) {
      notify("Couldn’t open file picker", String(error));
    }
  }

  async function pickDownloadFolder() {
    try {
      const dir = await open({ directory: true, multiple: false });
      if (typeof dir === "string") {
        await run(() => api.setTransferPrefs(status.auto_accept_files, dir), "Download folder updated");
      }
    } catch (error) {
      notify("Couldn’t choose folder", String(error));
    }
  }

  async function sendNow() {
    if (!selectedPeers.length) {
      notify("Choose at least one paired device");
      return;
    }
    if (!stagedPaths.length) {
      notify("Add files or folders to send");
      return;
    }
    setSending(true);
    try {
      const results = await api.sendFiles(selectedPeers, stagedPaths, note.trim() || null);
      const failed = results.filter(result => result.error);
      notify("File transfer offers", results.map(result => {
        const name = recipients.find(p => p.device_id === result.peer_device_id)?.device_name ?? result.peer_device_id;
        return name + " — " + (result.error ?? "offered");
      }).join("\n"));
      if (failed.length) {
        setSelectedPeers(failed.map(result => result.peer_device_id));
      } else {
        setStagedPaths([]);
        setNote("");
      }
    } catch (error) {
      notify("Couldn’t send files", String(error));
    }
    setSending(false);
  }

  async function acceptIntoFolder(transferId: string) {
    try {
      const dir = await open({ directory: true, multiple: false });
      if (typeof dir === "string") {
        await run(() => api.acceptTransfer(transferId, dir), "Receiving files…");
      }
    } catch (error) {
      notify("Couldn’t choose folder", String(error));
    }
  }

  const finishedCount = transfers.filter(t => ["completed", "declined", "cancelled", "failed"].includes(t.status)).length;

  return <main className="work-page">
    <div className="page-title">
      <div>
        <h1>Send Files</h1>
        <p>Direct, encrypted, unlimited-size file & folder transfers across your connected Circle devices.</p>
      </div>
      <span className="pill accent-pill"><ShieldCheck size={14} />Direct E2EE · No Size Limit</span>
    </div>

    <Section title="1. Choose recipients" icon={<UsersRound size={17} />}>
      {recipients.length === 0 ? (
        <p className="muted">No other devices are paired. Pair one in Device Circle before sending files.</p>
      ) : (
        <div className="pills wrap-row">
          {recipients.map(peer => {
            const active = selectedPeers.includes(peer.device_id);
            const state = peer.connected ? (peer.transport_tier ?? "Direct") : peer.seen_on_lan ? "Seen on LAN" : "Offline";
            return <button
              key={peer.device_id}
              className={"button " + (active ? "primary" : "secondary")}
              aria-pressed={active}
              title={presenceDetail(peer)}
              onClick={() => setSelectedPeers(prev => active ? prev.filter(id => id !== peer.device_id) : [...prev, peer.device_id])}
            >
              <Laptop size={14} />{peer.device_name}
              <small>({state})</small>
            </button>;
          })}
          {recipients.length > 1 && (
            <button
              className="button ghost"
              onClick={() => setSelectedPeers(selectedPeers.length === recipients.length ? [] : recipients.map(p => p.device_id))}
            >
              {selectedPeers.length === recipients.length ? "Clear all" : "Select all paired"}
            </button>
          )}
        </div>
      )}
      {recipients.some(peer => !peer.connected) && <p className="muted">Sending to an offline device reconnects over LAN and iroh first.</p>}
    </Section>

    <Section title="2. Drop or pick any files & folders" icon={<FileUp size={17} />}>
      <div className="row wrap-row">
        <button className="button secondary" onClick={() => void pickFiles(false)}><FileUp size={15} />Add Files…</button>
        <button className="button secondary" onClick={() => void pickFiles(true)}><FolderOpen size={15} />Add Folders…</button>
        {stagedPaths.length > 0 && <button className="button ghost" onClick={() => setStagedPaths([])}><X size={14} />Clear ({stagedPaths.length})</button>}
      </div>
      <small>Tip: Drag and drop files or entire folders anywhere onto this window to queue them immediately.</small>
      {stagedPaths.length > 0 && (
        <ul className="manifest">
          {stagedPaths.map(p => (
            <li key={p}>
              <span className="mono">{p.split(/[\\/]/).pop() || p}</span>
              <button className="icon-button" aria-label={"Remove " + p} onClick={() => setStagedPaths(prev => prev.filter(x => x !== p))}><X size={13} /></button>
            </li>
          ))}
        </ul>
      )}
      <label>Optional note
        <input value={note} onChange={e => setNote(e.target.value)} placeholder="e.g. Project archive or RAW footage…" />
      </label>
      <div className="setting-row">
        <small>Streams directly in 256 KiB chunks (&lt; 1 MiB RAM) with live BLAKE3 integrity verification.</small>
        <button className="button primary" disabled={sending || !selectedPeers.length || !stagedPaths.length} onClick={() => void sendNow()}>
          <Send size={15} />{sending ? "Starting…" : selectedPeers.some(id => recipients.some(peer => peer.device_id === id && !peer.connected)) ? "Reconnect and send" : "Send Now"}
        </button>
      </div>
    </Section>

    <Section title="Receive preferences" icon={<FolderOpen size={17} />}>
      <label className="setting-row">
        <span>Auto-accept files from trusted Circle devices (Quick Save)</span>
        <input className="switch" type="checkbox" role="switch" checked={status.auto_accept_files}
          onChange={e => void run(() => api.setTransferPrefs(e.target.checked, status.download_dir))} />
      </label>
      <div className="setting-row">
        <div className="overflow"><strong>Download folder</strong><small className="mono single-line">{status.download_dir}</small></div>
        <div className="row">
          <button className="button secondary" onClick={() => void pickDownloadFolder()}>Change…</button>
          <button className="button ghost" onClick={() => void run(() => api.openPath(status.download_dir))}>Open</button>
        </div>
      </div>
    </Section>

    <Section title={"Active & recent transfers (" + transfers.length + ")"} icon={<RefreshCw size={17} />}>
      {finishedCount > 0 && (
        <div className="setting-row">
          <small>{finishedCount} finished</small>
          <button className="button ghost" onClick={() => void run(() => api.clearFinishedTransfers())}>Clear finished</button>
        </div>
      )}
      {transfers.length === 0 ? (
        <p className="muted">No transfers yet. Select a connected device above and drop any file or folder to start.</p>
      ) : (
        <div className="stack">
          {transfers.map(t => {
            const pct = t.total_bytes > 0 ? Math.min(100, Math.round((t.transferred_bytes / t.total_bytes) * 100)) : (t.status === "completed" ? 100 : 0);
            const firstSaved = t.saved_paths[0] ?? t.save_dir;
            return <div className="device-row" key={t.transfer_id} style={{ flexDirection: "column", alignItems: "stretch", gap: 8 }}>
              <div className="setting-row">
                <div className="overflow">
                  <strong>{t.direction === "outgoing" ? "To " : "From "}{t.peer_device_name}</strong>
                  <small>{t.total_files} {t.total_files === 1 ? "file" : "files"} · {formatSize(t.total_bytes)}{t.note ? " · “" + t.note + "”" : ""}</small>
                </div>
                <span className={"pill " + (t.status === "completed" ? "cached" : t.status === "transferring" ? "accent-pill" : "")}>{t.status}</span>
              </div>
              {(t.status === "transferring" || t.status === "completed") && (
                <>
                  <progress value={pct} max={100} />
                  <div className="setting-row">
                    <small className="single-line">{t.current_file || (t.completed_files + "/" + t.total_files + " files")}</small>
                    <small>{pct}% · {formatSize(t.transferred_bytes)} / {formatSize(t.total_bytes)}{t.status === "transferring" ? " · " + formatRate(t.bytes_per_sec) + (t.eta_secs != null ? " · " + formatEta(t.eta_secs) : "") : ""}</small>
                  </div>
                </>
              )}
              {t.error && <small className="danger-text">{t.error}</small>}
              <div className="row wrap-row">
                {t.direction === "incoming" && t.status === "offered" && <>
                  <button className="button primary" onClick={() => void run(() => api.acceptTransfer(t.transfer_id))}>Accept</button>
                  <button className="button secondary" onClick={() => void acceptIntoFolder(t.transfer_id)}>Save to…</button>
                  <button className="button ghost danger-text" onClick={() => void run(() => api.declineTransfer(t.transfer_id, "Declined"))}>Decline</button>
                </>}
                {(t.status === "transferring" || (t.direction === "outgoing" && t.status === "offered")) && (
                  <button className="button ghost danger-text" onClick={() => void run(() => api.cancelTransfer(t.transfer_id, "Cancelled by user"))}>Cancel</button>
                )}
                {t.status === "completed" && firstSaved && <>
                  <button className="button secondary" onClick={() => void run(() => api.openPath(firstSaved))}>Open</button>
                  <button className="button ghost" onClick={() => void run(() => api.revealPath(firstSaved))}>Show in folder</button>
                </>}
              </div>
            </div>;
          })}
        </div>
      )}
    </Section>
  </main>;
}

export function Settings({
  status,
  appearance,
  changeAppearance,
  updateInfo,
  updateProgress,
  checkingUpdate,
  installingUpdate,
  onCheckUpdates,
  onInstallUpdate,
  run,
  notify,
  removeUnpinned,
}: {
  status: StatusDto;
  appearance: Appearance;
  changeAppearance: (value: Appearance) => void;
  updateInfo: UpdateCheckDto | null;
  updateProgress: UpdateProgressDto | null;
  checkingUpdate: boolean;
  installingUpdate: boolean;
  onCheckUpdates: (feedOverride?: string, interactiveNative?: boolean) => Promise<void>;
  onInstallUpdate: (feedOverride?: string) => Promise<void>;
  run: Run;
  notify: Notify;
  removeUnpinned: () => void;
}) {
  const [deviceName, setDeviceName] = useState(status.device_name);
  const [hotkeyVal, setHotkeyVal] = useState(status.hotkey);
  const [feedUrl, setFeedUrl] = useState(status.sparkle_feed_url);
  const [ttlDays, setTtlDays] = useState(String(status.media_ttl_days));
  const [maxMb, setMaxMb] = useState(String(status.max_storage_mb));
  const [excluded, setExcluded] = useState("");
  const [relay, setRelay] = useState(status.relay_url ?? "");
  const [token, setToken] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [importPath, setImportPath] = useState("");
  const [plugins, setPlugins] = useState<PluginDto[]>([]);
  const [busy, setBusy] = useState(false);

  useEffect(() => { setDeviceName(status.device_name); }, [status.device_name]);
  useEffect(() => { setHotkeyVal(status.hotkey); }, [status.hotkey]);
  useEffect(() => { setFeedUrl(status.sparkle_feed_url); }, [status.sparkle_feed_url]);
  useEffect(() => {
    void api.listPlugins().then(setPlugins, () => {});
  }, [status.device_id]);

  async function backup(importing: boolean) {
    setBusy(true);
    try {
      const filters = [{ name: "UniSync backup", extensions: ["unisync"] }];
      if (importing) {
        const source = await open({ filters, multiple: false, directory: false });
        if (typeof source === "string") setImportPath(source);
      } else {
        const destination = await save({ defaultPath: "unisync-backup.unisync", filters });
        if (destination) await run(() => api.exportBackup(destination, passphrase), "Encrypted backup saved");
      }
    } catch (error) {
      notify("Couldn’t open backup dialog", String(error));
    } finally {
      setBusy(false);
    }
  }

  const dlPct = updateProgress && updateProgress.total_bytes > 0
    ? Math.min(100, Math.round((updateProgress.downloaded_bytes / updateProgress.total_bytes) * 100))
    : 0;

  return <main className="work-page settings-page">
    <div className="page-title"><div><h1>Settings</h1><p>Make UniSync work the way you do.</p></div></div>

    <Section title="Software Updates (Sparkle)" icon={<Sparkles size={17} />}>
      <div className="setting-row">
        <div><strong>Installed version</strong><small>{status.sparkle_backend}</small></div>
        <span className="pill accent-pill">v{status.app_version}</span>
      </div>
      <label className="setting-row">
        <span>Automatically check for updates</span>
        <input className="switch" type="checkbox" role="switch" checked={status.auto_check_updates}
          onChange={e => void run(() => api.setUpdatePrefs(e.target.checked, feedUrl.trim() || status.sparkle_feed_url))} />
      </label>
      <form className="stack" onSubmit={e => {
        e.preventDefault();
        void run(() => api.setUpdatePrefs(status.auto_check_updates, feedUrl.trim()), "Update feed saved");
      }}>
        <label>Sparkle Appcast feed URL
          <input value={feedUrl} onChange={e => setFeedUrl(e.target.value)} placeholder="https://github.com/.../appcast.xml" />
        </label>
        <div className="row wrap-row">
          <button type="button" className="button primary" disabled={checkingUpdate || installingUpdate}
            onClick={() => void onCheckUpdates(feedUrl.trim() || undefined, true)}>
            <RefreshCw size={15} />{checkingUpdate ? "Checking…" : "Check for Updates"}
          </button>
          <button type="submit" className="button secondary">Save Feed URL</button>
        </div>
      </form>
      {updateInfo && (
        <div className="trust-card" style={{ flexDirection: "column", alignItems: "stretch", gap: 8 }}>
          <div className="setting-row">
            <strong>{updateInfo.update_available ? "Update available: v" + updateInfo.latest_version : "You’re up to date (v" + updateInfo.current_version + ")"}</strong>
            <span className="pill">{updateInfo.signature_verification_ready ? "Ed25519 Verified" : "Dev Keyless"}</span>
          </div>
          {updateInfo.release_notes && <small>{updateInfo.release_notes}</small>}
          {updateInfo.update_available && (
            <button className="button primary" disabled={installingUpdate} onClick={() => void onInstallUpdate(feedUrl.trim() || undefined)}>
              <Download size={15} />{installingUpdate ? "Downloading & verifying…" : "Download & Install v" + updateInfo.latest_version}
            </button>
          )}
        </div>
      )}
      {updateProgress && (
        <div className="stack">
          <progress value={dlPct} max={100} />
          <small>{updateProgress.stage} · {dlPct}% ({formatSize(updateProgress.downloaded_bytes)} / {formatSize(updateProgress.total_bytes)})</small>
        </div>
      )}
    </Section>

    <Section title="Appearance"><AppearanceControls value={appearance} change={changeAppearance} /></Section>

    <Section title="Device & Sync">
      <form className="row" onSubmit={e => {
        e.preventDefault();
        if (deviceName.trim()) void run(() => api.setDeviceName(deviceName.trim()), "Device name updated");
      }}>
        <input value={deviceName} onChange={e => setDeviceName(e.target.value)} maxLength={64} aria-label="Device name" />
        <button className="button secondary" type="submit">Rename</button>
      </form>
      <label className="setting-row"><span>Keep removals on this device</span><input className="switch" type="checkbox" role="switch"
        checked={status.local_only_delete} onChange={event => void run(() => api.setLocalOnlyDelete(event.target.checked))} /></label>
      <label className="setting-row"><span>Fetch safe URL page titles</span><input className="switch" type="checkbox" role="switch"
        checked={status.url_previews_enabled} onChange={event => void run(() => api.setUrlPreviewsEnabled(event.target.checked))} /></label>
      <form className="stack" onSubmit={event => {
        event.preventDefault();
        if (relay.trim() && !/^https?:\/\//i.test(relay.trim())) { notify("Enter an HTTP or HTTPS relay address"); return; }
        void run(() => api.configureRelay(relay.trim() || null, token.trim() || null), "Relay settings saved").then(ok => { if (ok) setToken(""); });
      }}>
        <label>Offline relay URL<input value={relay} onChange={event => setRelay(event.target.value)} placeholder="https://relay.example.com" /></label>
        <label>Relay token<input type="password" autoComplete="off" value={token} onChange={event => setToken(event.target.value)} /></label>
        <div className="setting-row"><small>The relay only sees encrypted data.</small><button className="button secondary">Save relay</button></div>
      </form>
      <details><summary>Transport diagnostics</summary><p className="mono break-word">{status.quic_addr}</p>
        {status.iroh_node_id && <button className="button secondary" onClick={() => copyValue(status.iroh_node_id!, notify, "Node ID copied")}><Copy size={14} />Copy iroh Node ID</button>}
        <div className="stack">{status.peers.filter(peer => !peer.is_self).map(peer =>
          <div className="setting-row" key={peer.device_id}><span>{peer.device_name}<small>{presenceDetail(peer)}</small></span><Transport peer={peer} /></div>)}
          {status.peers.filter(peer => !peer.is_self).length === 0 && <p>No paired devices. This list stays empty until you pair one.</p>}
        </div>
      </details>
    </Section>

    <Section title="Privacy & ignored apps">
      <label className="setting-row"><span>Automatic clipboard capture</span><input className="switch" type="checkbox" role="switch"
        checked={status.capture_enabled} onChange={event => void run(() => api.setCaptureEnabled(event.target.checked))} /></label>
      <label className="setting-row"><span>Show remote arrival toasts</span><input className="switch" type="checkbox" role="switch"
        checked={status.remote_arrivals} onChange={event => void run(() => api.setRemoteArrivals(event.target.checked))} /></label>
      <div className="setting-row"><span>Sensitive clipboard entries</span><span className="pill"><Lock size={12} />Skipped</span></div>
      <div className="stack">
        <strong>Ignored apps</strong>
        <div className="pills wrap-row">{status.excluded_apps.map(app => <button key={app} className="pill removable" aria-label={"Stop ignoring " + app}
          onClick={() => void run(() => api.setExcludedApps(status.excluded_apps.filter(value => value !== app)))}>{app}<Trash2 size={12} /></button>)}</div>
        <form className="row" onSubmit={event => {
          event.preventDefault();
          const name = excluded.trim();
          if (!name || status.excluded_apps.some(existing => existing.toLowerCase() === name.toLowerCase())) return;
          void run(() => api.setExcludedApps([...status.excluded_apps, name])).then(ok => { if (ok) setExcluded(""); });
        }}>
          <input value={excluded} onChange={event => setExcluded(event.target.value)} placeholder="App name" aria-label="App to ignore" />
          <button className="button secondary" disabled={!excluded.trim()}><Plus size={14} />Ignore</button>
        </form>
      </div>
    </Section>

    <Section title="Keyboard shortcuts">
      <form className="row" onSubmit={e => {
        e.preventDefault();
        if (hotkeyVal.trim()) void run(() => api.setHotkey(hotkeyVal.trim()), "Global hotkey updated");
      }}>
        <input value={hotkeyVal} onChange={e => setHotkeyVal(e.target.value)} aria-label="Global toggle shortcut" />
        <button className="button secondary" type="submit">Apply</button>
      </form>
      <details><summary>All shortcuts</summary><dl className="shortcuts">{shortcuts.map(([key, label]) => <div className="setting-row" key={key}><dt>{label}</dt><dd><kbd>{key}</kbd></dd></div>)}</dl></details>
    </Section>

    <Section title="AI / MCP Server & Plugins" icon={<Cpu size={17} />}>
      <label className="setting-row">
        <span>Authenticated Local MCP Server (127.0.0.1)</span>
        <input className="switch" type="checkbox" role="switch" checked={status.mcp_running}
          onChange={e => void run(() => api.setMcpEnabled(e.target.checked), e.target.checked ? "MCP server started" : "MCP server stopped")} />
      </label>
      {status.mcp_running && status.mcp_addr && (
        <div className="stack">
          <div className="setting-row"><small className="mono">{status.mcp_addr}</small>
            <button className="button ghost" onClick={() => copyValue(status.mcp_addr!, notify, "MCP endpoint copied")}><Copy size={14} />Copy URL</button></div>
          {status.mcp_token && <div className="setting-row"><small className="mono">Bearer {status.mcp_token.slice(0, 12)}…</small>
            <button className="button ghost" onClick={() => copyValue(status.mcp_token!, notify, "MCP token copied")}><Copy size={14} />Copy Token</button></div>}
        </div>
      )}
      <div className="stack">
        <div className="row"><Puzzle size={14} /><strong>External Script Plugins ({plugins.length})</strong></div>
        {plugins.length === 0 ? <small>Drop plugin manifests into your UniSync plugins folder to extend clipboard actions.</small> : plugins.map(p => (
          <div className="setting-row" key={p.id}>
            <div><strong>{p.name}</strong> <small>v{p.version} · {p.description}</small></div>
            {p.approved && !p.needs_reapproval ? (
              <button className="button ghost danger-text" onClick={() => void run(() => api.revokePlugin(p.id).then(() => api.listPlugins().then(setPlugins)))}>Revoke</button>
            ) : (
              <button className="button secondary" onClick={() => void run(() => api.approvePlugin(p.id, p.version).then(() => api.listPlugins().then(setPlugins)))}>Approve</button>
            )}
          </div>
        ))}
      </div>
    </Section>

    <Section title="Data, retention & backup">
      <label className="setting-row"><span>Launch at login</span>
        <input className="switch" type="checkbox" role="switch" checked={status.autostart} onChange={event => void run(() => api.setAutostart(event.target.checked))} /></label>
      <form className="row wrap-row" onSubmit={e => {
        e.preventDefault();
        void run(() => api.setRetentionPolicy(Number(ttlDays) || 7, Number(maxMb) || 2048), "Retention policy saved");
      }}>
        <label>Media TTL (days)<input type="number" min={1} max={365} value={ttlDays} onChange={e => setTtlDays(e.target.value)} /></label>
        <label>Max cache (MB)<input type="number" min={128} max={102400} value={maxMb} onChange={e => setMaxMb(e.target.value)} /></label>
        <button className="button secondary" type="submit">Save retention</button>
      </form>
      <div className="setting-row"><span>Clipboard history</span><button className="button ghost danger-text" onClick={removeUnpinned}><Trash2 size={15} />Clear unpinned…</button></div>
      <div className="stack">
        <label>Encrypted backup passphrase<input type="password" autoComplete="new-password" value={passphrase} onChange={event => setPassphrase(event.target.value)} /></label>
        <div className="row wrap-row">
          <button className="button secondary" disabled={busy || !passphrase} onClick={() => void backup(false)}><Download size={15} />Export backup</button>
          <button className="button secondary" disabled={busy || !passphrase} onClick={() => void backup(true)}><Upload size={15} />Import backup</button>
        </div>
      </div>
      <div className="setting-row"><div className="row"><Brand size={20} /><strong>UniSync v{status.app_version}</strong></div><span className="pill">100% free · GPL-3.0</span></div>
    </Section>
    {importPath && <Modal title="Import encrypted backup?" description="UniSync will add the clips from this backup to your history."
      action="Import backup" cancel={() => setImportPath("")}
      confirm={() => {
        const path = importPath;
        setImportPath("");
        void run(async () => notify("Backup imported", (await api.importBackup(path, passphrase)) + " clips added"));
      }} />}
  </main>;
}

export function Setup({ status, appearance, changeAppearance, complete }: {
  status: StatusDto; appearance: Appearance; changeAppearance: (value: Appearance) => void;
  complete: (name: string, capture: boolean, autostart: boolean, pair: boolean) => Promise<boolean>;
}) {
  const [step, setStep] = useState(1);
  const [name, setName] = useState(status.device_name);
  const [capture, setCapture] = useState(true);
  const [autostart, setAutostart] = useState(false);
  const [busy, setBusy] = useState(false);
  async function finish(pair: boolean) {
    setBusy(true);
    await complete(name.trim() || status.device_name, capture, autostart, pair);
    setBusy(false);
  }
  return <main className="setup-shell">
    <section className="setup-card">
      <div className="setup-brand"><Brand size={64} /><span>UniSync</span></div>
      {step === 1 ? <>
        <h1>Your clipboard, everywhere. Encrypted.</h1>
        <p>Keep your recent copies close at hand. Share them only with devices you choose.</p>
        <div className="trust-card">
          <Lock size={19} /><div><strong>Private by default</strong><p>Your history is encrypted on this device. It stays here until you pair another device.</p></div>
        </div>
        <button className="button primary" onClick={() => setStep(2)}>Get started<ArrowRight size={16} /></button>
      </> : <>
        <h1>Set up this device</h1>
        <label>Device name<input value={name} onChange={event => setName(event.target.value)} maxLength={64} /></label>
        <label className="setting-row"><span>Automatically save copies to history</span>
          <input className="switch" type="checkbox" role="switch" checked={capture} onChange={event => setCapture(event.target.checked)} /></label>
        {status.native_clipboard && <label className="setting-row"><span>Launch at login</span>
          <input className="switch" type="checkbox" role="switch" checked={autostart} onChange={event => setAutostart(event.target.checked)} /></label>}
        <AppearanceControls value={appearance} change={changeAppearance} compact />
        <div className="row wrap-row">
          <button className="icon-button" aria-label="Back" onClick={() => setStep(1)}><ArrowLeft size={16} /></button>
          <button className="button secondary" disabled={busy} onClick={() => void finish(false)}><Lock size={15} />Start solo</button>
          <button className="button primary" disabled={busy} onClick={() => void finish(true)}><RefreshCw size={15} />Pair device</button>
        </div>
      </>}
      <small>Step {step} of 2</small>
    </section>
  </main>;
}
