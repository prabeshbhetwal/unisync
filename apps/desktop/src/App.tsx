import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  ArrowDownToLine, Check, ChevronDown, ClipboardList, Clock3, Cloud, Download, Lock,
  PanelLeftClose, PanelLeftOpen, PanelRight, Pause, Pin, Play, RefreshCw, Search, Send,
  Settings2, Shield, ShieldCheck, Tag, Trash2, UsersRound, X, Zap,
} from "lucide-react";
import { api } from "./api";
import { capitalize, defaults, useAppearance } from "./appearance";
import { Brand } from "./brand";
import { ClipCard, formatSize, Inspector, kinds } from "./clips";
import { useHistory } from "./history";
import { CircleHub, Modal, PairingRequest, SendFilesPage, Settings, Setup } from "./workspace";
import type {
  Appearance, Arrival, ClipKind, DiscoveredPeerDto, FileTransferDto, PasteItemDto,
  StatusDto, UpdateCheckDto, UpdateProgressDto,
} from "./types";

type View = "history" | "send" | "circle" | "settings";
type Toast = { id: number; title: string; detail?: string; arrival?: Arrival };
type Confirmation = Omit<React.ComponentProps<typeof Modal>, "cancel">;
const categories = Object.entries(kinds) as [ClipKind, typeof kinds[ClipKind]][];
const hotkey = /Mac/i.test(navigator.platform) ? "⌘K" : "Ctrl+K";

function encryption(status: StatusDto, syncing: boolean) {
  const others = status.peers.filter(peer => !peer.is_self);
  const connected = others.filter(peer => peer.connected);
  const seen = others.filter(peer => !peer.connected && peer.seen_on_lan).length;
  const detail = others.length
    ? "End-to-end encrypted. " + connected.length + " of " + others.length + " peers online" +
      (seen ? " · " + seen + " seen on LAN" : "") +
      (connected.length ? " · " + connected.map(peer => peer.device_name).join(", ") : "")
    : "Clipboard history stays on this device";
  if (!others.length) return { label: "Local only", style: "local-only", Icon: Lock, detail };
  if (syncing) return { label: "E2EE · syncing", style: "syncing", Icon: RefreshCw, detail };
  if (connected.length) return { label: "E2EE · " + connected.length + " online", style: "online", Icon: ShieldCheck, detail };
  if (status.relay_url) return { label: "E2EE · via relay", style: "syncing", Icon: Cloud, detail };
  return { label: "E2EE · 0 online", style: "local-only", Icon: Shield, detail };
}

function sectionFor(item: PasteItemDto, now: number) {
  if (item.is_pinned) return "Pinned";
  const today = new Date(now); today.setHours(0, 0, 0, 0);
  const yesterday = new Date(today); yesterday.setDate(yesterday.getDate() - 1);
  if (item.created_ms >= today.getTime()) return "Today";
  return item.created_ms >= yesterday.getTime() ? "Yesterday" : "Earlier";
}

function EncryptionDetails({ detail, onClose }: { detail: string; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => { dialog.current?.showModal(); }, []);
  function close() {
    dialog.current?.close();
    onClose();
  }
  return <dialog ref={dialog} className="confirm-dialog encryption-dialog"
    aria-labelledby="encryption-title" onCancel={event => { event.preventDefault(); close(); }}>
    <div className="row encryption-title">
      <ShieldCheck size={22} /><h2 id="encryption-title">End-to-end encryption</h2>
    </div>
    <p>Your clips and file transfers are encrypted before they leave your device. Only paired devices in your Device Circle can read them.</p>
    <p>If UniSync uses a relay, it carries encrypted data and can’t read your clips or files.</p>
    <div className="encryption-status"><span className="status-dot" />{detail}</div>
    <div className="row end"><button className="button secondary" autoFocus onClick={close}>Done</button></div>
  </dialog>;
}

export default function App() {
  const [status, setStatus] = useState<StatusDto>();
  const [nearby, setNearby] = useState<DiscoveredPeerDto[]>([]);
  const [transfers, setTransfers] = useState<FileTransferDto[]>([]);
  const [droppedPaths, setDroppedPaths] = useState<string[]>([]);
  const [nativeDragActive, setNativeDragActive] = useState(false);
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckDto | null>(null);
  const [updateProgress, setUpdateProgress] = useState<UpdateProgressDto | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [failure, setFailure] = useState("");
  const [version, setVersion] = useState(0);
  const [appearance, setAppearance] = useState<Appearance>(defaults);
  const [view, setView] = useState<View>("history");
  const [collapsed, setCollapsed] = useState(false);
  const [inspector, setInspector] = useState(() => window.innerWidth >= 860);
  const [startAction, setStartAction] = useState<{ itemId: string; action: "edit" | "ocr" } | null>(null);
  const [pairOnOpen, setPairOnOpen] = useState(false);
  const [confirm, setConfirm] = useState<Confirmation | null>(null);
  const [showEncryption, setShowEncryption] = useState(false);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [syncUntil, setSyncUntil] = useState(0);
  const [captureBusy, setCaptureBusy] = useState(false);
  const search = useRef<HTMLInputElement>(null);
  const startup = useRef(true);
  const updateCheckedOnBoot = useRef(false);
  const viewRef = useRef<View>(view);
  const statusRequest = useRef(0);
  const appearanceWrites = useRef(Promise.resolve());
  const savedAppearance = useRef(defaults);
  const toastId = useRef(0);
  const toastTimers = useRef(new Map<number, number>());
  const syncTimer = useRef(0);
  viewRef.current = view;
  useAppearance(appearance);

  const dismiss = useCallback((id: number) => {
    window.clearTimeout(toastTimers.current.get(id));
    toastTimers.current.delete(id);
    setToasts(previous => previous.filter(toast => toast.id !== id));
  }, []);

  const notify = useCallback((title: string, detail?: string, arrival?: Arrival) => {
    const id = ++toastId.current;
    setToasts(previous => [...previous, { id, title, detail, arrival }].slice(-3));
    toastTimers.current.set(id, window.setTimeout(() => dismiss(id), 3600));
  }, [dismiss]);

  const refresh = useCallback(() => { setVersion(current => current + 1); }, []);
  const history = useHistory({
    enabled: status?.setup_completed === true,
    version,
    localOnly: status?.local_only_delete ?? false,
    nativeClipboard: status?.native_clipboard ?? false,
    refresh,
    notify,
    confirm: setConfirm,
  });

  const loadStatus = useCallback(async () => {
    const request = ++statusRequest.current;
    try {
      const current = await api.getStatus();
      if (request !== statusRequest.current) return;
      setStatus(current);
      setFailure("");
      if (startup.current) {
        const initial = { theme: current.theme, accent: current.accent, density: current.density };
        setAppearance(initial);
        savedAppearance.current = initial;
        startup.current = false;
      }
    } catch (error) {
      if (request === statusRequest.current) setFailure(String(error));
    }
  }, []);

  const loadTransfers = useCallback(async () => {
    try {
      setTransfers(await api.listTransfers());
    } catch { /* Non-fatal */ }
  }, []);

  useEffect(() => {
    void loadStatus();
    void loadTransfers();
  }, [version, loadStatus, loadTransfers]);

  useEffect(() => {
    if (view !== "circle" && view !== "settings") return;
    let disposed = false;
    void api.getDiscoveredPeers().then(peers => { if (!disposed) setNearby(peers); }, () => {});
    return () => { disposed = true; };
  }, [view, version]);

  const checkUpdates = useCallback(async (feedOverride?: string, interactiveNative = false) => {
    setCheckingUpdate(true);
    try {
      const info = await api.checkForUpdates(feedOverride ?? null, interactiveNative);
      setUpdateInfo(info);
      if (interactiveNative) {
        notify(
          info.update_available ? "Update available: v" + info.latest_version : "UniSync is up to date",
          info.update_available ? "Signed with Sparkle Ed25519" : "v" + info.current_version
        );
      }
    } catch (error) {
      if (interactiveNative) notify("Update check failed", String(error));
    } finally {
      setCheckingUpdate(false);
    }
  }, [notify]);

  const installUpdate = useCallback(async (feedOverride?: string) => {
    setInstallingUpdate(true);
    setUpdateProgress(null);
    try {
      const msg = await api.downloadAndInstallUpdate(feedOverride ?? null);
      notify("Update verified & launched", msg);
    } catch (error) {
      notify("Update install failed", String(error));
    } finally {
      setInstallingUpdate(false);
    }
  }, [notify]);

  // Automatic silent Sparkle update check once on startup
  useEffect(() => {
    if (status?.setup_completed && status.auto_check_updates && !updateCheckedOnBoot.current) {
      updateCheckedOnBoot.current = true;
      void checkUpdates(undefined, false);
    }
  }, [status?.setup_completed, status?.auto_check_updates, checkUpdates]);

  useEffect(() => {
    let refreshTimer = 0;
    const stop = [
      api.onEngineChanged(() => {
        window.clearTimeout(refreshTimer);
        refreshTimer = window.setTimeout(refresh, 80);
      }),
      api.onPresenceLag(() => {
        window.clearTimeout(refreshTimer);
        refresh();
      }),
      api.onPickerShown(next => {
        if (next === "send" || next === "circle" || next === "settings") setView(next);
        else setView("history");
      }),
      api.onTransferUpdated(dto => {
        setTransfers(prev => {
          const idx = prev.findIndex(t => t.transfer_id === dto.transfer_id);
          if (idx >= 0) {
            const copy = [...prev];
            copy[idx] = dto;
            return copy;
          }
          return [dto, ...prev];
        });
        if (dto.status === "completed") {
          notify(
            dto.direction === "incoming" ? "Files received from " + dto.peer_device_name : "Sent to " + dto.peer_device_name,
            dto.total_files + (dto.total_files === 1 ? " file · " : " files · ") + formatSize(dto.total_bytes)
          );
        }
      }),
      api.onUpdateProgress(p => setUpdateProgress(p)),
      api.onShowUpdateTab(() => {
        setView("settings");
        void checkUpdates(undefined, true);
      }),
    ];
    for (const listener of stop) void listener.catch(() => {});
    return () => {
      window.clearTimeout(refreshTimer);
      for (const listener of stop) void listener.then(unlisten => unlisten(), () => {});
    };
  }, [refresh, notify, checkUpdates]);

  // Native OS file/folder drag-and-drop IN
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void getCurrentWebview()
      .onDragDropEvent(event => {
        if (event.payload.type === "enter") {
          setNativeDragActive(viewRef.current === "send" && event.payload.paths.length > 0);
        } else if (event.payload.type === "leave" || event.payload.type === "drop") {
          setNativeDragActive(false);
        }
        if (event.payload.type === "drop" && event.payload.paths.length > 0) {
          const paths = event.payload.paths;
          if (viewRef.current === "send") {
            setDroppedPaths(previous => [...previous, ...paths]);
          } else {
            void api.captureDroppedFiles(paths).then(
              count => {
                notify("Added to clipboard history", count + (count === 1 ? " file/folder" : " files/folders"));
                refresh();
              },
              err => notify("Couldn’t add dropped files", String(err))
            );
          }
        }
      })
      .then(fn => { if (disposed) fn(); else unlisten = fn; })
      .catch(() => {});
    return () => { disposed = true; unlisten?.(); };
  }, [notify, refresh]);

  useEffect(() => {
    const stop = api.onArrival(arrival => {
      setSyncUntil(Date.now() + 1200);
      window.clearTimeout(syncTimer.current);
      syncTimer.current = window.setTimeout(() => setSyncUntil(0), 1200);
      if (status?.remote_arrivals && !document.hidden) {
        notify("From " + arrival.origin_device_name, arrival.preview || arrival.primary_type, arrival);
      }
    });
    void stop.catch(() => {});
    return () => { void stop.then(unlisten => unlisten(), () => {}); };
  }, [status?.remote_arrivals, notify]);

  async function run(task: () => Promise<unknown>, success?: string) {
    try {
      await task();
      if (success) notify(success);
      refresh();
      return true;
    } catch (error) {
      notify("Couldn’t complete action", String(error));
      return false;
    }
  }

  function changeAppearance(next: Appearance) {
    setAppearance(next);
    appearanceWrites.current = appearanceWrites.current.then(async () => {
      try {
        await api.setAppearance(next);
        savedAppearance.current = next;
      } catch (error) {
        setAppearance(current => current === next ? savedAppearance.current : current);
        notify("Couldn’t save appearance", String(error));
      }
    });
  }

  function showView(next: View, options?: { pairing?: boolean }) {
    setPairOnOpen(Boolean(options?.pairing));
    setView(next);
  }

  async function capture() {
    setCaptureBusy(true);
    await run(async () => notify(await api.captureNow() ? "Clipboard captured" : "No new clipboard item to capture"));
    setCaptureBusy(false);
  }

  function showDetails(action?: "edit" | "ocr", itemId = history.activeItem?.id) {
    setInspector(true);
    setStartAction(action && itemId ? { itemId, action } : null);
  }

  useEffect(() => {
    const handle = (event: KeyboardEvent) => {
      if (!status?.setup_completed || confirm || event.isComposing || document.querySelector("dialog[open]")) return;
      const target = event.target instanceof HTMLElement ? event.target : null;
      const input = Boolean(target?.closest("input, textarea, select, [contenteditable=true]"));
      const searchInput = target === search.current;
      const interactive = Boolean(target?.closest("button, summary, a"));
      const mod = event.metaKey || event.ctrlKey;
      const key = event.key.toLowerCase();
      if ((mod && (key === "k" || key === "f")) || (!input && key === "/")) {
        event.preventDefault();
        setView("history");
        window.requestAnimationFrame(() => { search.current?.focus(); search.current?.select(); });
        return;
      }
      if (mod && key === ",") { event.preventDefault(); showView("settings"); return; }
      if (mod && key === "\\") { event.preventDefault(); setCollapsed(value => !value); return; }
      if (view !== "history") return;
      if (key === "escape" && (!input || searchInput)) {
        event.preventDefault();
        if (history.query) history.filters({ query: "" });
        else if (history.multi.length) history.clearSelection();
        else { setInspector(false); search.current?.blur(); }
        return;
      }
      if ((!input || searchInput) && (key === "arrowup" || key === "arrowdown")) {
        event.preventDefault();
        const index = history.items.findIndex(item => item.id === history.activeItem?.id);
        const offset = key === "arrowup" ? -1 : 1;
        const next = history.items[Math.min(Math.max(index + offset, 0), history.items.length - 1)];
        if (next) {
          history.select(next.id, event.shiftKey ? "range" : undefined);
          window.requestAnimationFrame(() => document.getElementById("clip-" + next.id)?.scrollIntoView({ block: "nearest", inline: "nearest" }));
        }
        return;
      }
      if (input && !(searchInput && key === "enter")) return;
      if (mod && key === "z") { event.preventDefault(); history.undo(); return; }
      if (mod && /^[1-9]$/.test(key)) {
        const slot = history.items[Number(key) - 1];
        if (slot) {
          event.preventDefault();
          history.actions.copy(slot, event.shiftKey, true);
        }
        return;
      }
      const clip = history.activeItem;
      if (!clip) return;
      if (key === "enter" && !interactive) {
        event.preventDefault();
        if (history.multi.length > 1) void history.pasteOrder(event.shiftKey);
        else history.actions.copy(clip, event.shiftKey, false);
      } else if (key === " " && !interactive) {
        event.preventDefault(); setInspector(value => !value);
      } else if (key === "p") {
        event.preventDefault(); history.actions.pin(clip);
      } else if (mod && key === "e") {
        event.preventDefault(); showDetails("edit");
      } else if (key === "delete" || key === "backspace" || (mod && key === "x")) {
        event.preventDefault();
        const cut = mod && key === "x";
        const targets = history.multi.length && !cut ? history.items.filter(item => history.multi.includes(item.id)) : [clip];
        history.actions.remove(targets, cut);
      }
    };
    window.addEventListener("keydown", handle);
    return () => window.removeEventListener("keydown", handle);
  });

  const undo = history.recentRemoval;
  const seconds = undo ? Math.max(0, Math.ceil((undo.expires - history.now) / 1000)) : 0;
  const countdown = Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
  const pendingOffers = transfers.filter(t => t.direction === "incoming" && t.status === "offered");
  const activeTransfers = transfers.filter(t => t.status === "transferring" || t.status === "offered").length;

  const toastStack = <div className="toast-stack" aria-live="polite">
    {status?.nearby_pairing && !status.nearby_pairing.incoming && <div className="toast" role="status">
      <ShieldCheck size={16} />
      <div className="grow">
        <strong>Waiting for {status.nearby_pairing.device_name}</strong>
        <small>Match this code on both devices · {status.nearby_pairing.verification_code}</small>
      </div>
    </div>}
    {pendingOffers.map(offer => <div className="toast" key={offer.transfer_id} role="status">
      <Download size={16} />
      <div className="grow overflow">
        <strong>Incoming files from {offer.peer_device_name}</strong>
        <small className="single-line">{offer.total_files} {offer.total_files === 1 ? "file" : "files"} · {formatSize(offer.total_bytes)}</small>
      </div>
      <button className="button primary" onClick={() => { setView("send"); void run(() => api.acceptTransfer(offer.transfer_id)); }}>Accept</button>
      <button className="button ghost danger-text" onClick={() => void run(() => api.declineTransfer(offer.transfer_id, "Declined"))}>Decline</button>
    </div>)}
    {undo && seconds > 52 && <div className="toast undo-toast" role="status">
      <Trash2 size={16} /><div className="grow"><strong>{undo.ids.length === 1 ? "Clip removed" : undo.ids.length + " clips removed"}</strong>
        <small>Undo available for {countdown}</small></div>
      <button className="button ghost accent-text" onClick={history.undo}>Undo</button>
      <progress aria-label="Time left to undo" max={60} value={seconds} />
    </div>}
    {toasts.map(toast => <div className="toast" key={toast.id} role="status">
      {toast.arrival ? <ArrowDownToLine size={16} /> : <Check size={16} />}
      <div className="grow overflow"><strong>{toast.title}</strong>{toast.detail && <small className="single-line" title={toast.detail}>{toast.detail}</small>}</div>
      {toast.arrival && <button className="button ghost accent-text" onClick={() => {
        const arrival = toast.arrival!;
        dismiss(toast.id);
        void run(async () => history.actions.copy(await api.getItem(arrival.item_id), false, true));
      }}>Paste</button>}
      <button className="icon-button" aria-label="Dismiss message" onClick={() => dismiss(toast.id)}><X size={15} /></button>
    </div>)}
  </div>;

  const pairing = status?.nearby_pairing;
  const pairingDialog = pairing?.incoming && <PairingRequest key={pairing.request_id} prompt={pairing} run={run} />;

  if (!status) return <main className="startup">
    <Brand size={48} /><h1>UniSync</h1>
    <p role="status">{failure ? "Couldn’t load clipboard history" : "Opening UniSync…"}</p>
    {failure && <><small>{failure}</small><button className="button primary" onClick={() => void loadStatus()}>Try again</button></>}
  </main>;

  if (!status.setup_completed) return <>
    <Setup status={status} appearance={appearance} changeAppearance={changeAppearance}
      complete={(name, enable, autostart, pair) => run(async () => {
        await api.completeSetup(name, enable, autostart);
        if (pair) showView("circle", { pairing: true });
      })} />
    {toastStack}
    {pairingDialog}
  </>;

  const encrypted = encryption(status, syncUntil > 0);
  const onlinePeers = status.peers.filter(peer => !peer.is_self && peer.connected).length;
  const peerCount = status.peers.filter(peer => !peer.is_self).length;
  const historyTitle = history.pinned ? "Pinned" : history.kind ? kinds[history.kind].name : "Clipboard history";
  const hasHistoryFilter = Boolean(history.query || history.tag);
  const clipCount = history.items.length + (history.hasMore ? "+" : "") +
    (history.items.length === 1 && !history.hasMore ? " clip" : " clips");
  const nav = [
    { label: "All History", Icon: ClipboardList, active: view === "history" && !history.pinned && !history.kind, click: () => { showView("history"); history.filters({ pinned: false, kind: null, tag: "", query: "" }); } },
    { label: "Pinned", Icon: Pin, count: history.summary?.pinned, active: view === "history" && history.pinned, click: () => { showView("history"); history.filters({ pinned: true, kind: null, tag: "", query: "" }); } },
    { label: "Send Files", Icon: Send, count: activeTransfers > 0 ? activeTransfers : undefined, active: view === "send", click: () => showView("send") },
    { label: "Circle", Icon: UsersRound, count: peerCount, active: view === "circle", click: () => showView("circle") },
    { label: "Settings", Icon: Settings2, active: view === "settings", click: () => showView("settings") },
  ];
  const activeItem = history.activeItem;

  return <div className={"app-shell surface-standard" + (collapsed ? " rail-collapsed" : "")}>
    <header className="app-header">
      <div className="brand-lockup"><Brand /><strong>UniSync</strong></div>
      <button className={"encryption-chip " + encrypted.style} title={encrypted.detail} onClick={() => setShowEncryption(true)} aria-haspopup="dialog" aria-live="polite">
        <encrypted.Icon size={14} /><span>{encrypted.label}</span>
      </button>
      {view === "history" && <div className="search">
        <Search size={16} /><input ref={search} value={history.query}
          placeholder={history.pinned ? "Search pinned clips…" : history.kind ? "Search " + historyTitle.toLowerCase() + "…" : "Search clipboard…"}
          aria-label={"Search " + (history.pinned ? "pinned clips" : history.kind ? historyTitle.toLowerCase() : "clipboard")}
          onChange={event => history.filters({ query: event.target.value })} />
        {history.query ? <button className="icon-button" title="Clear search" aria-label="Clear search" onClick={() => { history.filters({ query: "" }); search.current?.focus(); }}><X size={14} /></button> : <kbd>{hotkey}</kbd>}
      </div>}
      <div className="header-actions">
        {updateInfo?.update_available && <button className="pill accent-pill" title={"Update to v" + updateInfo.latest_version + " via Sparkle"}
          onClick={() => showView("settings")}>
          <Download size={13} />v{updateInfo.latest_version}
        </button>}
        {status.capture_now_available && <button className="button secondary capture-button" onClick={() => void capture()} disabled={!status.capture_enabled || captureBusy}
          title="Capture now" aria-label="Capture now"><Zap size={15} /><span>{captureBusy ? "Capturing…" : "Capture now"}</span></button>}
        <button className={"icon-button " + (!status.capture_enabled ? "paused" : "")}
          title={status.capture_enabled ? "Pause capture" : "Resume capture"} aria-label={status.capture_enabled ? "Pause capture" : "Resume capture"}
          onClick={() => void run(() => api.setCaptureEnabled(!status.capture_enabled))}>
          {status.capture_enabled ? <Pause size={16} /> : <Play size={16} />}
        </button>
        <button className="appearance-indicator" title={capitalize(appearance.theme) + " theme · " + capitalize(appearance.accent)}
          aria-label="Appearance settings" onClick={() => showView("settings")}><span /><ChevronDown size={13} /></button>
      </div>
    </header>
    <div className="app-body">
      <nav className="rail" aria-label="Clipboard and settings">
        <div className="rail-heading"><span>Workspace</span><button className="icon-button" title={collapsed ? "Expand navigation" : "Collapse navigation"}
          aria-label={collapsed ? "Expand navigation" : "Collapse navigation"} onClick={() => setCollapsed(value => !value)}>
          {collapsed ? <PanelLeftOpen size={16} /> : <PanelLeftClose size={16} />}
        </button></div>
        <div className="nav-group">{nav.map(({ label, Icon, count, active, click }) =>
          <button className="nav-item" key={label} title={label} aria-current={active ? "page" : undefined} onClick={click}>
            <Icon size={17} /><span>{label}</span>{count !== undefined && <small>{count}</small>}
          </button>)}</div>
        <div className="rail-heading"><span>Content types</span></div>
        <div className="nav-group">{categories.map(([key, { name, Icon, tint }]) =>
          <button className="nav-item" key={key} title={name} aria-current={view === "history" && !history.pinned && key === history.kind ? "page" : undefined} onClick={() => {
            showView("history");
            history.filters({ kind: key, pinned: false, tag: "", query: "" });
          }}><Icon size={16} className={"type-" + tint} /><span>{name}</span><small>{history.summary?.counts[key] ?? 0}</small></button>)}</div>
        {!!history.summary?.tags.length && <div className="rail-tags">
          <div className="rail-heading"><span>Quick tags</span></div>
          <div className="nav-group">{history.summary.tags.slice(0, 6).map(([tag, count]) =>
            <button className="nav-item" key={tag} title={tag} aria-pressed={view === "history" && history.tag === tag} onClick={() => {
              showView("history"); history.filters({ tag: tag === history.tag ? "" : tag });
            }}><Tag size={14} /><span>{tag}</span><small>{count}</small></button>)}</div>
        </div>}
        <button className="circle-summary" title={encrypted.detail} onClick={() => showView("circle")}>
          <span className="circle-icon"><UsersRound size={16} /></span>
          <span><strong>Device Circle</strong><small>{peerCount ? onlinePeers + " online" : "Local only"}</small></span>
        </button>
      </nav>
      {view === "history" && <main className="history-workspace">
        <section className="history-feed" aria-label="Clipboard history">
          <div className="feed-heading">
            <div className="feed-title"><h1>{historyTitle}</h1>
              <span className="caption muted">{clipCount}</span></div>
            <div className="row">
              {undo && <button className="button ghost removal-chip" onClick={history.undo} title="Undo removal"><Clock3 size={14} />Recently removed · {countdown}</button>}
              {activeItem && <button className="icon-button" aria-label="Toggle clip details" title="Toggle clip details (Space)" aria-pressed={inspector}
                onClick={() => setInspector(value => !value)}><PanelRight size={17} /></button>}
            </div>
          </div>
          {(history.tag || !status.capture_enabled) && <div className="feed-filters">
            {history.tag && <button className="filter" aria-pressed="true" onClick={() => history.filters({ tag: "" })}>{history.tag}<X size={12} /></button>}
            {!status.capture_enabled && <span className="pill paused"><Pause size={12} />Paused</span>}
          </div>}
          <div className="history-scroll" aria-busy={history.loading}>
            {history.listError && <div className={history.items.length ? "history-error" : "empty"} role="alert">
              <p>Couldn’t refresh clips.</p><small>{history.listError}</small><button className="button secondary" onClick={refresh}>Try again</button>
            </div>}
            {!history.items.length && !history.listError && <div className="empty">
              <ClipboardList size={42} /><h2>{history.loading ? "Loading clips…" : hasHistoryFilter ? "No matching clips" : history.pinned ? "No pinned clips" : history.kind ? "No clips of this type yet" : "Your history is empty"}</h2>
              {!history.loading && <p>{hasHistoryFilter ? "Try a different search or tag." : history.pinned ? "Pin a clip to keep it within reach." : "Copy something and it’ll appear here."}</p>}
            </div>}
            {history.items.map((item, index) => {
              const section = sectionFor(item, history.now);
              const previous = history.items[index - 1];
              return <div className="clip-row" key={item.id}>
                {!history.pinned && (!previous || sectionFor(previous, history.now) !== section) &&
                  <h2 className="feed-section">{section}</h2>}
                <ClipCard item={item} selfId={status.device_id} active={activeItem?.id === item.id} now={history.now}
                  sequence={history.multi.indexOf(item.id) + 1} fresh={Boolean(syncUntil && item.origin_device_id !== status.device_id && history.now - item.created_ms < 2000)}
                  dragItems={history.multi.includes(item.id) ? history.multi.map(id => history.items.find(clip => clip.id === id)!) : []}
                  actions={history.actions} onToggle={() => history.toggle(item.id)}
                  onOcr={() => { history.setActive(item.id); showDetails("ocr", item.id); }}
                  onSelect={event => {
                    history.select(item.id, event.shiftKey ? "range" : event.ctrlKey || event.metaKey ? "toggle" : undefined);
                    if (!event.shiftKey && !event.ctrlKey && !event.metaKey) showDetails();
                  }} />
              </div>;
            })}
            {history.hasMore && <button className="button secondary load-more" disabled={history.loading} onClick={history.loadMore}>Load more clips</button>}
          </div>
          {history.multi.length > 0 && <div className="selection-bar">
            <strong>{history.multi.length} selected</strong>
            {status.native_clipboard && <><button className="button primary" disabled={history.pasting} onClick={() => void history.pasteOrder()}>
              {history.pasting ? "Pasting…" : "Paste in order"}</button>
              <button className="button ghost" disabled={history.pasting} onClick={() => void history.pasteOrder(true)}>Plain</button></>}
            <button className="icon-button danger-text" aria-label="Remove selected clips" title="Remove selected clips" onClick={() => history.actions.remove(history.items.filter(item => history.multi.includes(item.id)))}><Trash2 size={16} /></button>
            <button className="icon-button" aria-label="Clear selection" title="Clear selection" onClick={history.clearSelection}><X size={16} /></button>
          </div>}
        </section>
        {inspector && activeItem && <Inspector item={activeItem} key={activeItem.id} origin={status.peers.find(peer => peer.device_id === activeItem.origin_device_id)}
          onClose={() => { setInspector(false); setStartAction(null); }}
          startAction={startAction?.itemId === activeItem.id ? startAction.action : null}
          actions={history.actions} nativeClipboard={status.native_clipboard} />}
      </main>}
      {view === "send" && <SendFilesPage status={status} transfers={transfers} droppedPaths={droppedPaths}
        nativeDragActive={nativeDragActive}
        clearDroppedPaths={() => setDroppedPaths([])} run={run} notify={notify} />}
      {view === "circle" && <CircleHub status={status} nearby={nearby} run={run} notify={notify} pairOnOpen={pairOnOpen} />}
      {view === "settings" && <Settings status={status} appearance={appearance} changeAppearance={changeAppearance}
        updateInfo={updateInfo} updateProgress={updateProgress} checkingUpdate={checkingUpdate} installingUpdate={installingUpdate}
        onCheckUpdates={checkUpdates} onInstallUpdate={installUpdate}
        run={run} notify={notify} removeUnpinned={history.clearUnpinned} />}
    </div>
    {toastStack}
    {pairingDialog}
    {showEncryption && <EncryptionDetails detail={encrypted.detail} onClose={() => setShowEncryption(false)} />}
    {confirm && <Modal {...confirm} cancel={() => setConfirm(null)} confirm={() => { setConfirm(null); confirm.confirm(); }} />}
  </div>;
}
