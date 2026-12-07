import { useEffect, useRef, useState, type ClipboardEvent, type ReactNode } from "react";
import {
  ArrowLeft, ArrowRight, Check, ChevronRight, CircleDot, Copy, Download, KeyRound, Laptop,
  Lock, Plus, QrCode, RefreshCw, ShieldCheck, Trash2, Upload, UsersRound, Wifi,
} from "lucide-react";
import { open, save } from "@tauri-apps/plugin-dialog";
import QRCode from "qrcode";
import { api } from "./api";
import { AppearanceControls } from "./appearance";
import { Brand } from "./brand";
import { copyValue, Transport } from "./clips";
import type { Appearance, DiscoveredPeerDto, PairingOfferDto, PeerDto, StatusDto } from "./types";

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
      {peers.map(peer => <div className="device-row" key={peer.device_id}>
        <div className="device-icon"><Laptop size={18} /></div>
        <div className="grow overflow"><strong>{peer.device_name}</strong><small>{peer.platform}{peer.is_self && " · This device"}</small></div>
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
      {onlyUnpaired.length === 0 && <p>No nearby devices found. Open UniSync on the other device and check that it’s on the same network.</p>}
      {onlyUnpaired.map(peer => <div className="device-row" key={peer.device_id}>
        <div className="device-icon"><Laptop size={18} /></div>
        <div className="grow"><strong>{peer.device_name}</strong><small>{peer.platform} · {peer.addr}</small></div>
        <button className="button secondary" onClick={() => {
          setJoinMode("pin"); setAddr(peer.addr);
          window.requestAnimationFrame(() => first.current?.focus());
        }}>Pair<ChevronRight size={14} /></button>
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
  ["← / →", "Select a clip in Bottom Strip"],
  ["Enter / Shift + Enter", "Copy / copy plain text in the standard window"],
  ["Space", "Toggle clip details"],
  ["Ctrl/⌘ + click or Shift + click", "Multi-select clips in paste order"],
  ["Ctrl/⌘ + 1–9", "Paste a recent clip by position"],
  ["P / Ctrl/⌘ + P", "Pin or unpin clip"],
  ["Ctrl/⌘ + E", "Edit clip"],
  ["Delete / Backspace", "Remove with 60-second undo"],
  ["Ctrl/⌘ + X / Ctrl/⌘ + Z", "Cut / undo remove"],
  ["Escape", "Clear search, clear selection, or close picker"],
];

export function Settings({ status, appearance, changeAppearance, run, notify, removeUnpinned }: {
  status: StatusDto; appearance: Appearance; changeAppearance: (value: Appearance) => void;
  run: Run; notify: Notify; removeUnpinned: () => void;
}) {
  const [excluded, setExcluded] = useState("");
  const [relay, setRelay] = useState(status.relay_url ?? "");
  const [token, setToken] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [importPath, setImportPath] = useState("");
  const [busy, setBusy] = useState(false);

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

  return <main className="work-page settings-page">
    <div className="page-title"><div><h1>Settings</h1><p>Make UniSync work the way you do.</p></div></div>
    <Section title="Appearance"><AppearanceControls value={appearance} change={changeAppearance} /></Section>
    <Section title="Sync & transport">
      <label className="setting-row"><span>Keep removals on this device</span><input className="switch" type="checkbox" role="switch"
        checked={status.local_only_delete} onChange={event => void run(() => api.setLocalOnlyDelete(event.target.checked))} /></label>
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
          <div className="setting-row" key={peer.device_id}><span>{peer.device_name}</span><Transport peer={peer} /></div>)}</div>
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
      <div className="setting-row"><span>Global quick picker</span><kbd>{status.hotkey}</kbd></div>
      <div className="setting-row"><span>Quick picker layout</span>
        <div className="segments" role="group" aria-label="Quick picker layout">
          <button aria-pressed={status.picker_layout === "compact_popover"} onClick={() => void run(() => api.setPickerLayout("compact_popover"))}>Popover</button>
          <button aria-pressed={status.picker_layout === "bottom_strip"} onClick={() => void run(() => api.setPickerLayout("bottom_strip"))}>Bottom Strip</button>
        </div></div>
      <details><summary>All shortcuts</summary><dl className="shortcuts">{shortcuts.map(([key, label]) => <div className="setting-row" key={key}><dt>{label}</dt><dd><kbd>{key}</kbd></dd></div>)}</dl></details>
    </Section>
    <Section title="Data & storage">
      {status.native_clipboard && <label className="setting-row"><span>Launch at login</span>
        <input className="switch" type="checkbox" role="switch" checked={status.autostart} onChange={event => void run(() => api.setAutostart(event.target.checked))} /></label>}
      <div className="setting-row"><span>Clipboard history</span><button className="button ghost danger-text" onClick={removeUnpinned}><Trash2 size={15} />Clear unpinned…</button></div>
      <div className="stack">
        <label>Encrypted backup passphrase<input type="password" autoComplete="new-password" value={passphrase} onChange={event => setPassphrase(event.target.value)} /></label>
        <div className="row wrap-row">
          <button className="button secondary" disabled={busy || !passphrase} onClick={() => void backup(false)}><Download size={15} />Export backup</button>
          <button className="button secondary" disabled={busy || !passphrase} onClick={() => void backup(true)}><Upload size={15} />Import backup</button>
        </div>
      </div>
      <div className="setting-row"><div className="row"><Brand size={20} /><strong>UniSync</strong></div><span className="pill">100% free · GPL-3.0</span></div>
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
