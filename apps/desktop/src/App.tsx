import { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowDownToLine, Check, ChevronDown, ClipboardList, Clock3, Cloud, Columns3, Lock,
  PanelBottom, PanelLeftClose, PanelLeftOpen, PanelRight, Pause, Pin, Play, RefreshCw,
  Search, Settings2, Shield, ShieldCheck, Tag, Trash2, UsersRound, X, Zap,
} from "lucide-react";
import { api } from "./api";
import { capitalize, defaults, useAppearance } from "./appearance";
import { Brand } from "./brand";
import { ClipCard, Inspector, kinds } from "./clips";
import { useHistory } from "./history";
import { CircleHub, Modal, Settings, Setup } from "./workspace";
import type { Appearance, Arrival, ClipKind, DiscoveredPeerDto, PasteItemDto, StatusDto } from "./types";

type View = "history" | "circle" | "settings";
type Surface = "standard" | "popover" | "strip";
type Toast = { id: number; title: string; detail?: string; arrival?: Arrival };
type Confirmation = Omit<React.ComponentProps<typeof Modal>, "cancel">;
const categories = Object.entries(kinds) as [ClipKind, typeof kinds[ClipKind]][];
const hotkey = /Mac/i.test(navigator.platform) ? "⌘K" : "Ctrl+K";

function encryption(status: StatusDto, syncing: boolean) {
  const others = status.peers.filter(peer => !peer.is_self);
  const connected = others.filter(peer => peer.connected);
  const detail = others.length ? "End-to-end encrypted. " + connected.length + " of " + others.length + " peers online" +
    (connected.length ? " · " + connected.map(peer => peer.device_name).join(", ") : "") : "Clipboard history stays on this device";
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

export default function App() {
  const [status, setStatus] = useState<StatusDto>();
  const [nearby, setNearby] = useState<DiscoveredPeerDto[]>([]);
  const [failure, setFailure] = useState("");
  const [version, setVersion] = useState(0);
  const [appearance, setAppearance] = useState<Appearance>(defaults);
  const [view, setView] = useState<View>("history");
  const [surface, setSurface] = useState<Surface>("standard");
  const [collapsed, setCollapsed] = useState(false);
  const [inspector, setInspector] = useState(() => window.innerWidth >= 860);
  const [startAction, setStartAction] = useState<"edit" | "ocr" | null>(null);
  const [pairOnOpen, setPairOnOpen] = useState(false);
  const [confirm, setConfirm] = useState<Confirmation | null>(null);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [syncUntil, setSyncUntil] = useState(0);
  const [captureBusy, setCaptureBusy] = useState(false);
  const search = useRef<HTMLInputElement>(null);
  const startup = useRef(true);
  const statusRequest = useRef(0);
  const appearanceWrites = useRef(Promise.resolve());
  const savedAppearance = useRef(defaults);
  const toastId = useRef(0);
  const toastTimers = useRef(new Map<number, number>());
  const syncTimer = useRef(0);
  useAppearance(appearance);

  const dismiss = useCallback((id: number) => {
    window.clearTimeout(toastTimers.current.get(id));
    toastTimers.current.delete(id);
    setToasts(previous => previous.filter(toast => toast.id !== id));
  }, []);
  const notify = useCallback((title: string, detail?: string, arrival?: Arrival) => {
    const id = ++toastId.current;
    setToasts(previous => [...previous, { id, title, detail, arrival }].slice(-3));
    toastTimers.current.set(id, window.setTimeout(() => dismiss(id), 3200));
  }, [dismiss]);

  const refresh = useCallback(() => { setVersion(current => current + 1); }, []);
  const history = useHistory({
    enabled: status?.setup_completed === true, version, localOnly: status?.local_only_delete ?? false,
    nativeClipboard: status?.native_clipboard ?? false, refresh, notify, confirm: setConfirm,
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

  useEffect(() => { void loadStatus(); }, [version, loadStatus]);

  useEffect(() => {
    if (view !== "circle" && view !== "settings") return;
    let disposed = false;
    void api.getDiscoveredPeers().then(peers => { if (!disposed) setNearby(peers); }, () => {});
    return () => { disposed = true; };
  }, [view, version]);

  useEffect(() => {
    let refreshTimer = 0;
    const stop = [
      api.onEngineChanged(() => {
        window.clearTimeout(refreshTimer);
        refreshTimer = window.setTimeout(refresh, 80);
      }),
      api.onPickerShown(next => {
        setSurface(next === "popover" || next === "strip" ? next : "standard");
        setView(next === "circle" || next === "settings" ? next : "history");
        setInspector(next !== "strip" && next !== "popover" && window.innerWidth >= 860);
        if (next === "popover" || next === "strip") window.requestAnimationFrame(() => search.current?.focus());
      }),
    ];
    for (const listener of stop) void listener.catch(() => {});
    return () => {
      window.clearTimeout(refreshTimer);
      for (const listener of stop) void listener.then(unlisten => unlisten(), () => {});
    };
  }, [refresh]);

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
    if (surface !== "standard") void run(() => api.openStandard(next));
    else setView(next);
  }

  async function capture() {
    setCaptureBusy(true);
    await run(async () => notify(await api.captureNow() ? "Clipboard captured" : "No new clipboard item to capture"));
    setCaptureBusy(false);
  }

  function showDetails(action: "edit" | "ocr" | null = null) {
    setInspector(true);
    setStartAction(action);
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
        else if (surface !== "standard" && !inspector) void api.hidePicker();
        else { setInspector(false); search.current?.blur(); }
        return;
      }
      const direction = surface === "strip" ? ["arrowleft", "arrowright"] : ["arrowup", "arrowdown"];
      if ((!input || searchInput && surface !== "strip") && direction.includes(key)) {
        event.preventDefault();
        const index = history.items.findIndex(item => item.id === history.activeItem?.id);
        const offset = key === direction[0] ? -1 : 1;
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
        else history.actions.copy(clip, event.shiftKey, surface !== "standard");
      } else if (key === " " && !interactive) {
        event.preventDefault(); setInspector(value => !value);
      } else if (key === "p") {
        event.preventDefault(); history.actions.pin(clip);
      } else if (mod && key === "e") {
        event.preventDefault(); showDetails("edit");
      } else if (key === "delete" || key === "backspace" || mod && key === "x") {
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
  const toastStack = <div className="toast-stack" aria-live="polite">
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
  </>;

  const encrypted = encryption(status, syncUntil > 0);
  const onlinePeers = status.peers.filter(peer => !peer.is_self && peer.connected).length;
  const peerCount = status.peers.filter(peer => !peer.is_self).length;
  const standard = surface === "standard";
  const nav = [
    { label: "All History", Icon: ClipboardList, active: view === "history" && !history.pinned, click: () => { showView("history"); history.filters({ pinned: false, kind: null, tag: "" }); } },
    { label: "Pinned", Icon: Pin, count: history.summary?.pinned, active: view === "history" && history.pinned, click: () => { showView("history"); history.filters({ pinned: true, kind: null, tag: "" }); } },
    { label: "Circle", Icon: UsersRound, count: peerCount, active: view === "circle", click: () => showView("circle") },
    { label: "Settings", Icon: Settings2, active: view === "settings", click: () => showView("settings") },
  ];
  const layoutName = standard ? "Bottom Strip" : "Standard window";
  const activeItem = history.activeItem;

  return <div className={"app-shell surface-" + surface + (collapsed ? " rail-collapsed" : "")}>
    <header className="app-header">
      <div className="brand-lockup"><Brand /><strong>UniSync</strong></div>
      <button className={"encryption-chip " + encrypted.style} title={encrypted.detail} onClick={() => showView("circle")} aria-live="polite">
        <encrypted.Icon size={14} /><span>{encrypted.label}</span>
      </button>
      {view === "history" && <div className="search">
        <Search size={16} /><input ref={search} value={history.query} placeholder="Search clipboard…" aria-label="Search clipboard"
          onChange={event => history.filters({ query: event.target.value })} />
        {history.query ? <button className="icon-button" title="Clear search" aria-label="Clear search" onClick={() => { history.filters({ query: "" }); search.current?.focus(); }}><X size={14} /></button> : <kbd>{hotkey}</kbd>}
      </div>}
      <div className="header-actions">
        {standard && status.capture_now_available && <button className="button secondary capture-button" onClick={() => void capture()} disabled={!status.capture_enabled || captureBusy}
          title="Capture now" aria-label="Capture now"><Zap size={15} /><span>{captureBusy ? "Capturing…" : "Capture now"}</span></button>}
        {standard && <button className={"icon-button " + (!status.capture_enabled ? "paused" : "")}
          title={status.capture_enabled ? "Pause capture" : "Resume capture"} aria-label={status.capture_enabled ? "Pause capture" : "Resume capture"}
          onClick={() => void run(() => api.setCaptureEnabled(!status.capture_enabled))}>
          {status.capture_enabled ? <Pause size={16} /> : <Play size={16} />}
        </button>}
        <button className="icon-button" title={layoutName} aria-label={layoutName} onClick={() => void run(standard ? api.showStrip : () => api.openStandard())}>
          {standard ? <PanelBottom size={17} /> : <Columns3 size={17} />}
        </button>
        {standard && <button className="appearance-indicator" title={capitalize(appearance.theme) + " theme · " + capitalize(appearance.accent)}
          aria-label="Appearance settings" onClick={() => showView("settings")}><span /><ChevronDown size={13} /></button>}
        {!standard && <button className="icon-button" title="Close picker" aria-label="Close picker" onClick={() => void api.hidePicker()}><X size={17} /></button>}
      </div>
    </header>
    <div className="app-body">
      {standard && <nav className="rail" aria-label="Clipboard and settings">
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
          <button className="nav-item" key={key} title={name} aria-pressed={view === "history" && key === history.kind} onClick={() => {
            showView("history");
            history.filters({ kind: key === history.kind ? null : key, tag: "" });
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
      </nav>}
      {view === "history" && <main className="history-workspace">
        <section className="history-feed" aria-label="Clipboard history">
          <div className="feed-heading">
            {standard ? <div className="feed-title"><h1>{history.pinned ? "Pinned" : "Clipboard history"}</h1>
              <span className="caption muted">{history.items.length}{history.hasMore ? "+" : ""} clips</span></div> :
              <div className="filters" aria-label="Content filters">
                <button className="filter" aria-pressed={history.kind === null && !history.pinned} onClick={() => history.filters({ kind: null, pinned: false, tag: "" })}>All</button>
                {categories.map(([kind, { name }]) => <button className="filter" key={kind} aria-pressed={history.kind === kind}
                  onClick={() => history.filters({ kind: history.kind === kind ? null : kind })}>{kind === "Rich" ? "Rich" : name}</button>)}
                <button className="filter" aria-pressed={history.pinned} onClick={() => history.filters({ pinned: !history.pinned })}>Pinned</button>
              </div>}
            <div className="row">
              {undo && <button className="button ghost removal-chip" onClick={history.undo} title="Undo removal"><Clock3 size={14} />Recently removed · {countdown}</button>}
              {standard && activeItem && <button className="icon-button" aria-label="Toggle clip details" title="Toggle clip details (Space)" aria-pressed={inspector}
                onClick={() => setInspector(value => !value)}><PanelRight size={17} /></button>}
            </div>
          </div>
          {standard && (history.kind || history.tag || !status.capture_enabled) && <div className="feed-filters">
            {history.kind && <button className="filter" aria-pressed="true" onClick={() => history.filters({ kind: null })}>{kinds[history.kind].name}<X size={12} /></button>}
            {history.tag && <button className="filter" aria-pressed="true" onClick={() => history.filters({ tag: "" })}>{history.tag}<X size={12} /></button>}
            {!status.capture_enabled && <span className="pill paused"><Pause size={12} />Paused</span>}
          </div>}
          <div className="history-scroll" aria-busy={history.loading}>
            {history.listError && <div className="empty"><p>Couldn’t load clips.</p><small>{history.listError}</small><button className="button secondary" onClick={refresh}>Try again</button></div>}
            {!history.items.length && !history.listError && <div className="empty">
              <ClipboardList size={42} /><h2>{history.loading ? "Loading clips…" : history.query || history.kind || history.tag ? "No matching clips" : history.pinned ? "No pinned clips" : "Your history is empty"}</h2>
              {!history.loading && <p>{history.query || history.kind || history.tag ? "Try a different search or filter." : history.pinned ? "Pin a clip to keep it within reach." : "Copy something and it’ll appear here, encrypted."}</p>}
            </div>}
            {history.items.map((item, index) => {
              const section = sectionFor(item, history.now);
              const previous = history.items[index - 1];
              return <div className="clip-row" key={item.id}>
                {surface !== "strip" && (!previous || sectionFor(previous, history.now) !== section) && <h2 className="feed-section">{section}</h2>}
                <ClipCard item={item} selfId={status.device_id} active={activeItem?.id === item.id} now={history.now}
                  sequence={history.multi.indexOf(item.id) + 1} fresh={Boolean(syncUntil && item.origin_device_id !== status.device_id && history.now - item.created_ms < 2000)}
                  dragItems={history.multi.includes(item.id) ? history.multi.map(id => history.items.find(clip => clip.id === id)!) : []}
                  actions={history.actions} onToggle={() => history.toggle(item.id)}
                  onOcr={() => { history.setActive(item.id); showDetails("ocr"); }}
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
          {surface === "popover" && <div className="picker-hints"><kbd>↵</kbd> Paste <kbd>⇧↵</kbd> Plain <kbd>Space</kbd> Preview <kbd>Esc</kbd> Close</div>}
        </section>
        {inspector && activeItem && <Inspector item={activeItem} key={activeItem.id} origin={status.peers.find(peer => peer.device_id === activeItem.origin_device_id)}
          onClose={() => { setInspector(false); setStartAction(null); }} startAction={startAction}
          actions={history.actions} nativeClipboard={status.native_clipboard} />}
      </main>}
      {view === "circle" && <CircleHub status={status} nearby={nearby} run={run} notify={notify} pairOnOpen={pairOnOpen} />}
      {view === "settings" && <Settings status={status} appearance={appearance} changeAppearance={changeAppearance}
        run={run} notify={notify} removeUnpinned={history.clearUnpinned} />}
    </div>
    {toastStack}
    {confirm && <Modal {...confirm} cancel={() => setConfirm(null)} confirm={() => { setConfirm(null); confirm.confirm(); }} />}
  </div>;
}
