import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  AlertCircle, ArrowDownToLine, ArrowLeftRight, Check, ClipboardList, Clock3, Cloud, Download, Lock,
  PanelLeftClose, PanelLeftOpen, PanelRight, Pause, Pin, Play, RefreshCw, Search,
  Settings as SettingsIcon, Shield, ShieldCheck, Tag, Trash2, Upload, UsersRound, X, Zap,
} from "lucide-react";
import { api } from "./api";
import { defaults, useAppearance } from "./appearance";
import { Brand } from "./brand";
import { copyValue, formatSize, Inspector } from "./clips";
import { historySectionFor, useHistory, type PendingRemoval } from "./history";
import {
  inlineRowTitle,
  InlineStreamRow,
  LensRibbon,
  PeerFilterStrip,
  type StreamLensTab,
} from "./inline-stream";
import { ReceiptPopover, type DeliveryReceiptSummary } from "./receipts";
import { ShelfSurface } from "./shelf";
import { DEFAULT_OTP_CONFIG, SMART_VIEWS, SMART_VIEW_MAP } from "./smart";
import { getSmartActionSpec } from "./smart-actions";
import { CircleHub, formatPolicyLimit, Modal, PairingRequest, SendFilesPage, Settings, Setup } from "./workspace";
import type {
  Appearance, Arrival, DiscoveredPeerDto, FileTransferDto,
  OtpConfigDto, PasteItemDto, PluginDto, StatusDto, UpdateCheckDto, UpdateProgressDto,
} from "./types";

type View = "history" | "send" | "circle" | "settings";
export type DesktopSurface = "workspace" | "shelf" | "beam";
type ToastTone = "info" | "error";
type Toast = { id: number; title: string; detail?: string; arrival?: Arrival; tone?: ToastTone };
type Confirmation = Omit<React.ComponentProps<typeof Modal>, "cancel">;
const isMac = /Mac/i.test(navigator.platform);
const hotkey = isMac ? "⌘K" : "Ctrl+K";
const settingsHotkey = isMac ? "⌘," : "Ctrl+,";

export function resolveDesktopSurface(
  view: View,
  historySurface: "workspace" | "shelf",
): DesktopSurface {
  if (view === "send") return "beam";
  return historySurface;
}

export function SurfaceSwitcher({
  active,
  onSelect,
}: {
  active: DesktopSurface | null;
  onSelect: (surface: DesktopSurface) => void;
}) {
  const surfaces: readonly { id: DesktopSurface; label: string }[] = [
    { id: "workspace", label: "Workspace" },
    { id: "shelf", label: "Shelf" },
    { id: "beam", label: "Beam" },
  ];
  return (
    <div className="mode-pills" role="tablist" aria-label="UniSync surface">
      {surfaces.map(item => (
        <button
          key={item.id}
          type="button"
          role="tab"
          className="mode-pill"
          data-surface={item.id}
          aria-selected={active === item.id}
          onClick={() => onSelect(item.id)}
        >
          {item.label}
        </button>
      ))}
    </div>
  );
}

export function shouldOpenSettingsShortcut(
  event: Pick<KeyboardEvent, "metaKey" | "ctrlKey" | "altKey" | "key" | "isComposing">,
): boolean {
  return !event.isComposing && !event.altKey && (event.metaKey || event.ctrlKey) && event.key === ",";
}

function encryption(status: StatusDto, syncing: boolean) {
  const others = status.peers.filter(peer => !peer.is_self);
  const connected = others.filter(peer => peer.connected);
  const seen = others.filter(peer => !peer.connected && peer.seen_on_lan).length;
  const detail = others.length
    ? "End-to-end encrypted. " + connected.length + " of " + others.length + " devices online" +
      (seen ? " · " + seen + " nearby" : "") +
      (connected.length ? " · " + connected.map(peer => peer.device_name).join(", ") : "")
    : "Clipboard history stays on this device";
  if (!others.length) return { label: "Local only", style: "local-only", Icon: Lock, detail };
  if (syncing) return { label: "Encrypted · syncing", style: "syncing", Icon: RefreshCw, detail };
  if (connected.length) return { label: "Encrypted · " + connected.length + " online", style: "online", Icon: ShieldCheck, detail };
  if (status.relay_url) return { label: "Encrypted · via relay", style: "syncing", Icon: Cloud, detail };
  return { label: "Encrypted · 0 online", style: "local-only", Icon: Shield, detail };
}

function formatSecCountdown(seconds: number) {
  const clamped = Math.max(0, Math.ceil(seconds));
  return Math.floor(clamped / 60) + ":" + String(clamped % 60).padStart(2, "0");
}

function useCountdownSeconds(expires: number | undefined, intervalMs: number) {
  const [seconds, setSeconds] = useState(() =>
    expires ? Math.max(0, Math.ceil((expires - Date.now()) / 1000)) : 0,
  );
  useEffect(() => {
    if (!expires) {
      setSeconds(0);
      return;
    }
    const update = () => setSeconds(Math.max(0, Math.ceil((expires - Date.now()) / 1000)));
    update();
    const timer = window.setInterval(update, intervalMs);
    return () => window.clearInterval(timer);
  }, [expires, intervalMs]);
  return seconds;
}

/** Isolated countdown leaf so 250ms ticks never re-render App or ClipCard list, and never spam screen readers. */
function UndoToast({ batch, onUndo }: { batch: PendingRemoval; onUndo: () => void }) {
  const seconds = useCountdownSeconds(batch.expires, 250);
  if (seconds <= 52) return null;
  const toastRemaining = Math.max(0, Math.min(8, seconds - 52));
  return <div className="toast undo-toast">
    <Trash2 size={16} aria-hidden="true" />
    <div className="grow">
      <strong>{batch.ids.length === 1 ? "Clip removed" : batch.ids.length + " clips removed"}</strong>
      <small aria-hidden="true">Undo available for {formatSecCountdown(seconds)}</small>
    </div>
    <button type="button" className="button ghost accent-text" onClick={onUndo} title={isMac ? "Undo (⌘Z)" : "Undo (Ctrl+Z)"}>Undo</button>
    <progress aria-hidden="true" max={8} value={toastRemaining} />
  </div>;
}

function RemovalChip({ batch, onUndo }: { batch: PendingRemoval; onUndo: () => void }) {
  const seconds = useCountdownSeconds(batch.expires, 1000);
  if (seconds <= 0) return null;
  return <button type="button" className="button ghost removal-chip" onClick={onUndo} title={isMac ? "Restore removed clips (⌘Z)" : "Restore removed clips (Ctrl+Z)"}>
    <Clock3 size={14} aria-hidden="true" />
    <span>Recently removed · <span aria-hidden="true">{formatSecCountdown(seconds)}</span></span>
  </button>;
}

function EncryptionDetails({ detail, onClose }: { detail: string; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const el = dialog.current;
    if (el && !el.open) el.showModal();
    return () => { if (el?.open) el.close(); };
  }, []);
  function close() {
    if (dialog.current?.open) dialog.current.close();
    onClose();
  }
  return <dialog ref={dialog} className="confirm-dialog encryption-dialog"
    aria-labelledby="encryption-title" onCancel={event => { event.preventDefault(); close(); }}>
    <div className="row encryption-title">
      <ShieldCheck size={22} aria-hidden="true" /><h2 id="encryption-title">End-to-end encryption</h2>
    </div>
    <p>Your clips and file transfers are encrypted before they leave your device. Only paired devices in your Device Circle can read them.</p>
    <p>If UniSync uses a relay, it carries encrypted data and can’t read your clips or files.</p>
    <div className="encryption-status"><span className="status-dot" aria-hidden="true" />{detail}</div>
    <div className="row end"><button type="button" className="button secondary" autoFocus onClick={close}>Done</button></div>
  </dialog>;
}

export function RailFooter({
  view,
  encryptedDetail,
  peerCount,
  onlinePeers,
  settingsShortcut = settingsHotkey,
  settingsKeyShortcuts = isMac ? "Meta+," : "Control+,",
  onOpenCircle,
  onOpenSettings,
}: {
  view: View;
  encryptedDetail: string;
  peerCount: number;
  onlinePeers: number;
  settingsShortcut?: string;
  settingsKeyShortcuts?: string;
  onOpenCircle: () => void;
  onOpenSettings: () => void;
}) {
  const statusCopy = peerCount ? onlinePeers + " online" : "Local only";
  return <div className="rail-footer">
    <button
      type="button"
      className={"circle-summary" + (view === "circle" ? " is-active" : "")}
      title={encryptedDetail}
      aria-label={"Device Circle, " + statusCopy}
      onClick={onOpenCircle}
    >
      <span className="circle-icon"><UsersRound size={16} aria-hidden="true" /></span>
      <span className="circle-copy">
        <strong>Device Circle</strong>
        <small className={onlinePeers > 0 ? "is-online" : "is-local"}>{statusCopy}</small>
      </span>
    </button>
    <button
      type="button"
      className="nav-item rail-settings"
      title={`Settings (${settingsShortcut})`}
      aria-label="Settings"
      aria-keyshortcuts={settingsKeyShortcuts}
      aria-current={view === "settings" ? "page" : undefined}
      onClick={onOpenSettings}
    >
      <SettingsIcon size={17} aria-hidden="true" />
      <span>Settings</span>
      <kbd aria-hidden="true">{settingsShortcut}</kbd>
    </button>
  </div>;
}

export default function App() {
  const [status, setStatus] = useState<StatusDto>();
  const [nearby, setNearby] = useState<DiscoveredPeerDto[]>([]);
  const [transfers, setTransfers] = useState<FileTransferDto[]>([]);
  const [plugins, setPlugins] = useState<PluginDto[]>([]);
  const [otpConfig, setOtpConfig] = useState<OtpConfigDto>(DEFAULT_OTP_CONFIG);
  const [droppedPaths, setDroppedPaths] = useState<string[]>([]);
  const [nativeDragActive, setNativeDragActive] = useState(false);
  const [historyDragActive, setHistoryDragActive] = useState(false);
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckDto | null>(null);
  const [updateProgress, setUpdateProgress] = useState<UpdateProgressDto | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [failure, setFailure] = useState("");
  const [version, setVersion] = useState(0);
  const [appearance, setAppearance] = useState<Appearance>(defaults);
  const [view, setView] = useState<View>("history");
  const [historySurface, setHistorySurface] = useState<"workspace" | "shelf">("workspace");
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const [peerFilter, setPeerFilter] = useState<string | null>(null);
  const [receiptPopover, setReceiptPopover] = useState<{
    item: PasteItemDto;
    receipt: DeliveryReceiptSummary;
    rect: { top: number; bottom: number; left: number; right: number };
  } | null>(null);
  const [settingsAnchor, setSettingsAnchor] = useState<string | null>(null);
  const [collapsed, setCollapsed] = useState(false);
  const [inspector, setInspector] = useState(false);
  const [startAction, setStartAction] = useState<{ seq: number; itemId: string; action: "edit" | "ocr" } | null>(null);
  const [pairOnOpen, setPairOnOpen] = useState(false);
  const [confirm, setConfirm] = useState<Confirmation | null>(null);
  const [showEncryption, setShowEncryption] = useState(false);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [syncUntil, setSyncUntil] = useState(0);
  const [captureBusy, setCaptureBusy] = useState(false);
  const [e2eeAnnouncement, setE2eeAnnouncement] = useState("");

  const search = useRef<HTMLInputElement>(null);
  const startup = useRef(true);
  const updateCheckedOnBoot = useRef(false);
  const viewRef = useRef<View>(view);
  const setupCompletedRef = useRef(false);
  const statusRequest = useRef(0);
  const transferRequest = useRef(0);
  const notifiedTransfers = useRef(new Set<string>());
  const appearanceWrites = useRef(Promise.resolve());
  const savedAppearance = useRef(defaults);
  const toastId = useRef(0);
  const toastTimers = useRef(new Map<number, number>());
  const syncTimer = useRef(0);
  const startActionSeq = useRef(0);
  const lastE2eeAnnounceMs = useRef(0);
  const lastE2eeLabel = useRef("");

  viewRef.current = view;
  setupCompletedRef.current = Boolean(status?.setup_completed);
  useAppearance(appearance);

  useEffect(() => () => {
    for (const timer of toastTimers.current.values()) window.clearTimeout(timer);
    toastTimers.current.clear();
    window.clearTimeout(syncTimer.current);
  }, []);

  const dismiss = useCallback((id: number) => {
    window.clearTimeout(toastTimers.current.get(id));
    toastTimers.current.delete(id);
    setToasts(previous => previous.filter(toast => toast.id !== id));
  }, []);

  const notify = useCallback((title: string, detail?: string, arrival?: Arrival, tone: ToastTone = "info") => {
    const id = ++toastId.current;
    setToasts(previous => {
      const next = [...previous, { id, title, detail, arrival, tone }];
      if (next.length > 3) {
        const dropped = next.slice(0, next.length - 3);
        for (const item of dropped) {
          window.clearTimeout(toastTimers.current.get(item.id));
          toastTimers.current.delete(item.id);
        }
        return next.slice(-3);
      }
      return next;
    });
    toastTimers.current.set(id, window.setTimeout(() => dismiss(id), 3600));
  }, [dismiss]);

  const refresh = useCallback(() => { setVersion(current => current + 1); }, []);
  const clearDroppedPaths = useCallback(() => setDroppedPaths([]), []);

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
    const request = ++transferRequest.current;
    try {
      const fetched = await api.listTransfers();
      if (request !== transferRequest.current) return;
      setTransfers(previous => {
        if (!previous.length) return fetched;
        const prevMap = new Map(previous.map(item => [item.transfer_id, item]));
        return fetched.map(item => {
          const existing = prevMap.get(item.transfer_id);
          return existing && existing.updated_at_ms > item.updated_at_ms ? existing : item;
        });
      });
    } catch { /* Non-fatal */ }
  }, []);

  const refreshPlugins = useCallback(async () => {
    try {
      setPlugins(await api.listPlugins());
    } catch { /* Non-fatal */ }
  }, []);

  useEffect(() => {
    void loadStatus();
    void loadTransfers();
  }, [version, loadStatus, loadTransfers]);

  useEffect(() => {
    if (!status?.setup_completed) return;
    void refreshPlugins();
    void api.getOtpConfig().then(setOtpConfig, () => {});
  }, [status?.setup_completed, status?.device_id, refreshPlugins]);

  useEffect(() => {
    if (view !== "circle" && view !== "settings") return;
    let disposed = false;
    void api.getDiscoveredPeers().then(peers => { if (!disposed) setNearby(peers); }, () => {});
    return () => { disposed = true; };
  }, [view, version]);

  const checkUpdates = useCallback(async (interactiveNative = false) => {
    setCheckingUpdate(true);
    try {
      const info = await api.checkForUpdates(null, interactiveNative);
      setUpdateInfo(info);
      if (interactiveNative) {
        notify(
          info.update_available ? "Update available: v" + info.latest_version : "UniSync is up to date",
          info.update_available ? "Ready to install" : "v" + info.current_version,
        );
      }
    } catch (error) {
      if (interactiveNative) notify("Update check failed", String(error), undefined, "error");
    } finally {
      setCheckingUpdate(false);
    }
  }, [notify]);

  const installUpdate = useCallback(async () => {
    setInstallingUpdate(true);
    setUpdateProgress(null);
    try {
      const msg = await api.downloadAndInstallUpdate(null);
      notify("Update ready", msg);
    } catch (error) {
      setUpdateProgress(null);
      notify("Update install failed", String(error), undefined, "error");
    } finally {
      setInstallingUpdate(false);
    }
  }, [notify]);

  useEffect(() => {
    if (status?.setup_completed && status.auto_check_updates && !updateCheckedOnBoot.current) {
      updateCheckedOnBoot.current = true;
      void checkUpdates(false);
    }
  }, [status?.setup_completed, status?.auto_check_updates, checkUpdates]);

  const showView = useCallback((next: View, options?: { pairing?: boolean; anchor?: string }) => {
    setPairOnOpen(Boolean(options?.pairing));
    setSettingsAnchor(next === "settings" ? (options?.anchor ?? null) : null);
    setReceiptPopover(null);
    setView(next);
  }, []);

  const selectSurface = useCallback((surface: DesktopSurface) => {
    setReceiptPopover(null);
    if (surface === "beam") {
      showView("send");
      return;
    }
    setHistorySurface(surface);
    showView("history");
  }, [showView]);

  const openReceiptPopover = useCallback(
    (item: PasteItemDto, receipt: DeliveryReceiptSummary, anchor: HTMLButtonElement) => {
      const box = anchor.getBoundingClientRect();
      setReceiptPopover(current =>
        current && current.item.id === item.id
          ? null
          : {
              item,
              receipt,
              rect: { top: box.top, bottom: box.bottom, left: box.left, right: box.right },
            },
      );
    },
    [],
  );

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
        if (next === "send" || next === "circle" || next === "settings") showView(next);
        else showView("history");
      }),
      api.onTransferUpdated(dto => {
        transferRequest.current += 1;
        setTransfers(prev => {
          const idx = prev.findIndex(t => t.transfer_id === dto.transfer_id);
          if (idx >= 0) {
            if (prev[idx].updated_at_ms > dto.updated_at_ms && prev[idx].status === dto.status) return prev;
            const copy = [...prev];
            copy[idx] = dto;
            return copy;
          }
          return [dto, ...prev];
        });
        const terminalKey = `${dto.transfer_id}:${dto.status}`;
        if (!notifiedTransfers.current.has(terminalKey)) {
          if (dto.status === "completed") {
            notifiedTransfers.current.add(terminalKey);
            notify(
              dto.direction === "incoming" ? "Files received from " + dto.peer_device_name : "Sent to " + dto.peer_device_name,
              dto.total_files + (dto.total_files === 1 ? " file · " : " files · ") + formatSize(dto.total_bytes),
            );
          } else if (dto.status === "failed" || dto.status === "declined" || dto.status === "cancelled") {
            notifiedTransfers.current.add(terminalKey);
            if (viewRef.current !== "send") {
              const label =
                dto.status === "failed"
                  ? `Transfer with ${dto.peer_device_name} failed`
                  : dto.status === "declined"
                    ? `${dto.peer_device_name} declined transfer`
                    : `Transfer with ${dto.peer_device_name} cancelled`;
              notify(label, dto.error || undefined);
            }
          }
        }
      }),
      api.onUpdateProgress(p => setUpdateProgress(p)),
      api.onShowUpdateTab(() => {
        showView("settings", { anchor: "settings-updates" });
        void checkUpdates(true);
      }),
      api.onOtpArrival(() => {
        refresh();
      }),
      api.onOtpExpired(() => {
        refresh();
      }),
      api.onOtpConfigChanged(nextCfg => {
        setOtpConfig(nextCfg);
      }),
    ];
    for (const listener of stop) void listener.catch(() => {});
    return () => {
      window.clearTimeout(refreshTimer);
      for (const listener of stop) void listener.then(unlisten => unlisten(), () => {});
    };
  }, [refresh, notify, checkUpdates, showView]);

  // Native OS file/folder drag-and-drop IN: strictly gated to File Transfers or History (post-setup).
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void getCurrentWebview()
      .onDragDropEvent(event => {
        const type = event.payload.type;
        if (type === "enter" || type === "over") {
          const hasPaths = "paths" in event.payload ? event.payload.paths.length > 0 : true;
          setNativeDragActive(setupCompletedRef.current && viewRef.current === "send" && hasPaths);
          setHistoryDragActive(setupCompletedRef.current && viewRef.current === "history" && hasPaths);
        } else if (type === "leave" || type === "drop") {
          setNativeDragActive(false);
          setHistoryDragActive(false);
        }
        if (type === "drop" && event.payload.paths.length > 0 && setupCompletedRef.current) {
          const paths = event.payload.paths;
          if (viewRef.current === "send") {
            setDroppedPaths(previous => [...previous, ...paths]);
          } else if (viewRef.current === "history") {
            void api.captureDroppedFiles(paths).then(
              count => {
                notify("Added to clipboard history", count + (count === 1 ? " file/folder" : " files/folders"));
                refresh();
              },
              err => notify("Couldn’t add dropped files", String(err)),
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

  // Throttle E2EE screen-reader announcements to at most once every 5s (DESIGN.md §14.3).
  const encryptedState = status ? encryption(status, syncUntil > 0) : null;
  useEffect(() => {
    if (!encryptedState) return;
    if (encryptedState.label === lastE2eeLabel.current) return;
    const nowMs = Date.now();
    if (!lastE2eeLabel.current) {
      lastE2eeLabel.current = encryptedState.label;
      return;
    }
    if (nowMs - lastE2eeAnnounceMs.current >= 5000) {
      lastE2eeLabel.current = encryptedState.label;
      lastE2eeAnnounceMs.current = nowMs;
      setE2eeAnnouncement(encryptedState.detail);
    }
  }, [encryptedState?.label, encryptedState?.detail]);

  const run = useCallback(async (task: () => Promise<unknown>, success?: string) => {
    try {
      await task();
      if (success) notify(success);
      refresh();
      return true;
    } catch (error) {
      notify("Couldn’t complete action", String(error));
      return false;
    }
  }, [notify, refresh]);

  const changeAppearance = useCallback((next: Appearance) => {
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
  }, [notify]);

  async function capture() {
    setCaptureBusy(true);
    await run(async () => notify(await api.captureNow() ? "Clipboard captured" : "No new clipboard item to capture"));
    setCaptureBusy(false);
  }

  const showDetails = useCallback((action?: "edit" | "ocr", itemId?: string) => {
    setInspector(true);
    if (action && itemId) {
      setStartAction({ seq: ++startActionSeq.current, itemId, action });
    } else {
      setStartAction(null);
    }
  }, []);

  // Stable global keyboard handler via ref — zero add/remove churn on renders.
  const keydownRef = useRef<(event: KeyboardEvent) => void>(() => {});
  keydownRef.current = (event: KeyboardEvent) => {
    if (!status?.setup_completed || confirm || event.isComposing || document.querySelector("dialog[open]")) return;
    const target = event.target instanceof HTMLElement ? event.target : null;
    const input = Boolean(target?.isContentEditable || target?.closest("input, textarea, select, [contenteditable]"));
    const searchInput = target === search.current;
    const inInspectorScroll = Boolean(target?.closest(".inspector-scroll"));
    const cardHit = Boolean(target?.matches(".clip-card-hit"));
    const interactive = Boolean(!cardHit && target?.closest("button, summary, a"));
    const mod = event.metaKey || event.ctrlKey;
    const key = event.key.toLowerCase();

    if ((mod && (key === "k" || key === "f")) || (!input && key === "/")) {
      event.preventDefault();
      showView("history");
      window.requestAnimationFrame(() => { search.current?.focus(); search.current?.select(); });
      return;
    }
    if (shouldOpenSettingsShortcut(event)) { event.preventDefault(); showView("settings"); return; }
    if (mod && key === "\\") { event.preventDefault(); setCollapsed(value => !value); return; }
    if (view !== "history") return;
    if (key === "escape" && (!input || searchInput)) {
      event.preventDefault();
      if (receiptPopover) setReceiptPopover(null);
      else if (history.query) history.filters({ query: "" });
      else if (history.multi.length) history.clearSelection();
      else if (inspector) setInspector(false);
      else if (expandedId) setExpandedId(null);
      else search.current?.blur();
      return;
    }
    if ((!input || searchInput) && (key === "arrowup" || key === "arrowdown")) {
      event.preventDefault();
      const index = visibleHistoryItems.findIndex(item => item.id === activeVisibleItem?.id);
      const offset = key === "arrowup" ? -1 : 1;
      const next = visibleHistoryItems[Math.min(Math.max(index + offset, 0), visibleHistoryItems.length - 1)];
      if (next) {
        history.select(next.id, event.shiftKey ? "range" : undefined);
        window.requestAnimationFrame(() => {
          const card = document.getElementById("clip-" + next.id);
          card?.scrollIntoView({ block: "nearest", inline: "nearest" });
          if (!searchInput) card?.querySelector<HTMLButtonElement>(".clip-card-hit")?.focus({ preventScroll: true });
        });
      }
      return;
    }
    if (input && !(searchInput && key === "enter")) return;
    if (mod && key === "z") {
      if (history.canUndo()) {
        event.preventDefault();
        history.undo();
      }
      return;
    }
    if (mod && /^[1-9]$/.test(key)) {
      const slot = visibleHistoryItems[Number(key) - 1];
      if (slot) {
        event.preventDefault();
        history.actions.copy(slot, event.shiftKey, true);
      }
      return;
    }
    const clip = activeVisibleItem;
    if (!clip) return;
    if (key === "enter" && !interactive) {
      event.preventDefault();
      if (history.multi.length > 1) void history.pasteOrder(event.shiftKey);
      else history.actions.copy(clip, event.shiftKey, false);
    } else if (key === " " && !interactive && !inInspectorScroll) {
      event.preventDefault();
      if (historySurface === "workspace") {
        setExpandedId(current => (current === clip.id ? null : clip.id));
      } else {
        setInspector(value => !value);
      }
    } else if (key === "p" && !interactive && !event.altKey) {
      event.preventDefault();
      history.actions.pin(clip);
    } else if (mod && key === "e") {
      event.preventDefault();
      showDetails("edit", clip.id);
    } else if (!interactive && (key === "delete" || key === "backspace" || (mod && key === "x"))) {
      event.preventDefault();
      const cut = mod && key === "x";
      const targets = history.multi.length
        ? visibleHistoryItems.filter(item => history.multi.includes(item.id))
        : [clip];
      history.actions.remove(targets, cut);
    }
  };

  useEffect(() => {
    const handle = (event: KeyboardEvent) => keydownRef.current(event);
    window.addEventListener("keydown", handle);
    return () => window.removeEventListener("keydown", handle);
  }, []);

  const visibleHistoryItems = useMemo(
    () =>
      peerFilter
        ? history.items.filter(item => item.origin_device_id === peerFilter)
        : history.items,
    [history.items, peerFilter],
  );
  const activeVisibleItem = useMemo(
    () =>
      visibleHistoryItems.find(item => item.id === history.activeItem?.id) ??
      visibleHistoryItems[0],
    [visibleHistoryItems, history.activeItem?.id],
  );

  const undo = history.recentRemoval;
  const pendingOffers = transfers.filter(t => t.direction === "incoming" && t.status === "offered");
  const activeTransfers = transfers.filter(t => t.status === "transferring" || t.status === "offered").length;

  const toastStack = <div className="toast-stack">
    {status?.nearby_pairing && !status.nearby_pairing.incoming && <div className="toast" role="status">
      <ShieldCheck size={16} aria-hidden="true" />
      <div className="grow">
        <strong>Waiting for {status.nearby_pairing.device_name}</strong>
        <small>Match this code on both devices · {status.nearby_pairing.verification_code}</small>
      </div>
    </div>}
    {pendingOffers.map(offer => <div className="toast" key={offer.transfer_id} role="status">
      <Download size={16} aria-hidden="true" />
      <div className="grow overflow">
        <strong>Incoming files from {offer.peer_device_name}</strong>
        <small className="single-line">{offer.total_files} {offer.total_files === 1 ? "file" : "files"} · {formatSize(offer.total_bytes)}</small>
      </div>
      <button type="button" className="button primary" onClick={() => { showView("send"); void run(() => api.acceptTransfer(offer.transfer_id)); }}>Accept</button>
      <button type="button" className="button ghost danger-text" onClick={() => void run(() => api.declineTransfer(offer.transfer_id, "Declined"))}>Decline</button>
    </div>)}
    {undo && <UndoToast key={undo.id} batch={undo} onUndo={history.undo} />}
    {toasts.map(toast => <div
      className={"toast" + (toast.tone === "error" ? " toast-error" : "")}
      key={toast.id}
      role={toast.tone === "error" ? "alert" : "status"}
      aria-live={toast.tone === "error" ? "assertive" : "polite"}
    >
      {toast.tone === "error"
        ? <AlertCircle size={16} aria-hidden="true" />
        : toast.arrival
          ? <ArrowDownToLine size={16} aria-hidden="true" />
          : <Check size={16} aria-hidden="true" />}
      <div className="grow overflow"><strong>{toast.title}</strong>{toast.detail && <small className="toast-detail" title={toast.detail}>{toast.detail}</small>}</div>
      {toast.arrival && <button type="button" className="button ghost accent-text" onClick={() => {
        const arrival = toast.arrival!;
        dismiss(toast.id);
        void run(async () => history.actions.copy(await api.getItem(arrival.item_id), false, true));
      }}>Paste</button>}
      <button type="button" className="icon-button" aria-label="Dismiss message" onClick={() => dismiss(toast.id)}><X size={15} /></button>
    </div>)}
  </div>;

  const pairing = status?.nearby_pairing;
  const pairingDialog = pairing?.incoming && <PairingRequest key={pairing.request_id} prompt={pairing} run={run} />;

  if (!status) return <main className="startup">
    <Brand size={48} /><h1>UniSync</h1>
    <p role="status">{failure ? "Couldn’t load clipboard history" : "Opening UniSync…"}</p>
    {failure && <>
      <p>Your encrypted history and Circle keys are safe on disk.</p>
      <small className="mono break-word">{failure}</small>
      <button type="button" className="button primary" onClick={() => void loadStatus()}>Try again</button>
    </>}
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

  const encrypted = encryptedState!;
  const onlinePeers = status.peers.filter(peer => !peer.is_self && peer.connected).length;
  const peerCount = status.peers.filter(peer => !peer.is_self).length;
  const capturePaused = !status.capture_enabled || !status.automatic_clipboard_sync;
  const activeSmartView = history.smartLens ? SMART_VIEW_MAP[history.smartLens] : null;
  const historyTitle = history.pinned ? "Pinned" : activeSmartView ? activeSmartView.name : "Clipboard history";
  const hasHistoryFilter = Boolean(history.query || history.tag || history.smartLens || history.pinned || peerFilter);
  const clipCount = visibleHistoryItems.length + (history.hasMore && !peerFilter ? "+" : "") +
    (visibleHistoryItems.length === 1 && !history.hasMore ? " clip" : " clips");
  const nav = [
    { label: "All History", Icon: ClipboardList, active: view === "history" && !history.pinned && !history.smartLens, click: () => { setPeerFilter(null); showView("history"); history.filters({ pinned: false, kind: null, smartLens: null, tag: "", query: "" }); } },
    { label: "Pinned", Icon: Pin, count: history.summary?.pinned, active: view === "history" && history.pinned, click: () => { showView("history"); history.filters({ pinned: true, kind: null, smartLens: null, tag: "", query: "" }); } },
    { label: "Transfers", Icon: ArrowLeftRight, count: activeTransfers > 0 ? activeTransfers : undefined, active: view === "send", click: () => showView("send") },
    { label: "Circle", Icon: UsersRound, count: peerCount, active: view === "circle", click: () => showView("circle") },
  ];
  const activeItem = activeVisibleItem;
  const activeSurface: DesktopSurface | null =
    view === "history" || view === "send"
      ? resolveDesktopSurface(view, historySurface)
      : null;
  const activeLensTab: StreamLensTab = history.pinned
    ? "pinned"
    : history.smartLens === "dev_design"
      ? "dev_design"
      : history.smartLens === "media"
        ? "media"
        : history.smartLens === "codes"
          ? "codes"
          : history.smartLens === "files"
            ? "files"
            : "all";
  const focusedSpec = activeItem
    ? getSmartActionSpec(activeItem, {
        policy: status.clipboard_download_policy,
        nativeClipboard: status.native_clipboard,
      })
    : null;
  const policyFooterSummary =
    status.clipboard_download_policy.effective.mode === "size_limit"
      ? `Auto-sync ≤ ${formatPolicyLimit(status.clipboard_download_policy.effective.limit_bytes)}`
      : status.clipboard_download_policy.effective.mode === "text_only"
        ? "Text & links only"
        : "History only";
  const filteredPeerName = peerFilter
    ? status.peers.find(p => p.device_id === peerFilter)?.device_name
    : null;

  const runFooterPrimaryAction = useCallback(async () => {
    if (!activeItem || !focusedSpec) return;
    const act = focusedSpec.primaryAction;
    if (act === "file-download" || act === "file-open") {
      await run(
        () => api.fileItemAction(activeItem.id, act === "file-open" ? "open" : "download"),
        act === "file-open" ? "Opened file" : "Downloaded file",
      );
      return;
    }
    if (act === "otp-burn") {
      if (status.native_clipboard) history.actions.pasteOtp?.(activeItem);
      else history.actions.copyOtp?.(activeItem);
      history.actions.burnOtp?.(activeItem);
      return;
    }
    if (act === "url-clean" && focusedSpec.cleanUrl) {
      copyValue(focusedSpec.cleanUrl.cleanUrl, notify, "Copied clean URL");
      return;
    }
    if (act === "color-copy" && focusedSpec.colorFormats) {
      copyValue(focusedSpec.colorFormats.hex, notify, `Copied ${focusedSpec.colorFormats.hex}`);
      return;
    }
    if (act === "img-ocr") {
      if (activeItem.ocr_text) {
        copyValue(activeItem.ocr_text, notify, "Copied OCR text");
      } else {
        setExpandedId(activeItem.id);
        await run(() => api.runOcr(activeItem.id, false), "Extracted text via native OCR");
      }
      return;
    }
    history.actions.copy(activeItem, false, false);
  }, [activeItem, focusedSpec, history.actions, notify, run, status.native_clipboard]);

  return <div className={"app-shell surface-standard" + (collapsed ? " rail-collapsed" : "")}>
    <div className="sr-only" aria-live="polite" aria-atomic="true">
      {history.announcement?.text || e2eeAnnouncement}
    </div>
    <header className="app-header">
      <div className="brand-lockup"><Brand /><strong>UniSync</strong></div>
      <SurfaceSwitcher active={activeSurface} onSelect={selectSurface} />
      <button type="button" className={"encryption-chip " + encrypted.style} title={encrypted.detail} onClick={() => setShowEncryption(true)} aria-haspopup="dialog">
        <encrypted.Icon size={14} aria-hidden="true" /><span>{encrypted.label}</span>
      </button>
      {view === "history" && <div className="search">
        <Search size={16} aria-hidden="true" /><input ref={search} value={history.query}
          placeholder={history.pinned ? "Search pinned clips…" : activeSmartView ? "Search " + activeSmartView.name.toLowerCase() + "…" : "Search clipboard…"}
          aria-label={"Search " + (history.pinned ? "pinned clips" : activeSmartView ? activeSmartView.name.toLowerCase() : "clipboard")}
          onChange={event => history.filters({ query: event.target.value })} />
        {history.query ? <button type="button" className="icon-button" title="Clear search (Esc)" aria-label="Clear search" onClick={() => { history.filters({ query: "" }); search.current?.focus(); }}><X size={14} /></button> : <kbd>{hotkey}</kbd>}
      </div>}
      <div className="header-actions">
        {updateInfo?.update_available && <button type="button" className="pill accent-pill" title={"Update to v" + updateInfo.latest_version}
          onClick={() => showView("settings", { anchor: "settings-updates" })}>
          <Download size={13} aria-hidden="true" />v{updateInfo.latest_version}
        </button>}
        {status.capture_now_available && capturePaused && <button
          type="button"
          className="button capture-button primary"
          onClick={() => void capture()}
          disabled={captureBusy}
          title="Capture current clipboard now (automatic capture is paused)"
          aria-label="Capture now"
        >
          <Zap size={15} aria-hidden="true" /><span>{captureBusy ? "Capturing…" : "Capture now"}</span>
        </button>}
        <button type="button" className={"icon-button " + (capturePaused ? "paused" : "")}
          title={
            !status.capture_enabled
              ? "Resume automatic capture"
              : !status.automatic_clipboard_sync
                ? "Resume automatic clipboard sync"
                : "Pause automatic capture"
          }
          aria-label={capturePaused ? "Resume capture" : "Pause capture"}
          onClick={() => {
            if (!status.automatic_clipboard_sync && status.capture_enabled) {
              void run(() => api.setAutomaticClipboardSync(true), "Automatic clipboard sync enabled");
            } else {
              void run(() => api.setCaptureEnabled(!status.capture_enabled));
            }
          }}>
          {capturePaused ? <Play size={16} /> : <Pause size={16} />}
        </button>
      </div>
    </header>
    <div className="app-body">
      <nav className="rail" aria-label="Clipboard and settings">
        <div className="rail-scroll">
          <div className="rail-heading"><span>Workspace</span><button type="button" className="icon-button"
            title={(collapsed ? "Expand navigation" : "Collapse navigation") + (isMac ? " (⌘\\)" : " (Ctrl+\\)")}
            aria-label={collapsed ? "Expand navigation" : "Collapse navigation"} onClick={() => setCollapsed(value => !value)}>
            {collapsed ? <PanelLeftOpen size={16} /> : <PanelLeftClose size={16} />}
          </button></div>
          <div className="nav-group">{nav.map(({ label, Icon, count, active, click }) =>
            <button type="button" className="nav-item" key={label} title={label} aria-current={active ? "page" : undefined} onClick={click}>
              <Icon size={17} aria-hidden="true" /><span>{label}</span>{count !== undefined && <small>{count}</small>}
            </button>)}</div>
          <div className="rail-heading"><span>Smart Views</span></div>
          <div className="nav-group">{SMART_VIEWS.map(({ id, name, Icon, tint }) => {
            const count = history.summary?.smart_lens_counts?.[id] ?? 0;
            const isLiveOtp = id === "codes" && count > 0;
            return <button type="button" className="nav-item" key={id} title={name} aria-current={view === "history" && !history.pinned && id === history.smartLens ? "page" : undefined} onClick={() => {
              showView("history");
              history.filters({ smartLens: id, kind: null, pinned: false, tag: "", query: "" });
            }}><Icon size={16} className={"type-" + tint} aria-hidden="true" /><span>{name}</span><small className={isLiveOtp ? "otp-live-badge" : undefined}>{count}</small></button>;
          })}</div>
          {!!history.summary?.tags.length && <div className="rail-tags">
            <div className="rail-heading"><span>Quick tags</span></div>
            <div className="nav-group">{history.summary.tags.slice(0, 6).map(([tag, count]) =>
              <button type="button" className="nav-item" key={tag} title={tag} aria-pressed={view === "history" && history.tag === tag} onClick={() => {
                showView("history"); history.filters({ tag: tag === history.tag ? "" : tag });
              }}><Tag size={14} aria-hidden="true" /><span>{tag}</span><small>{count}</small></button>)}</div>
          </div>}
        </div>
        <RailFooter
          view={view}
          encryptedDetail={encrypted.detail}
          peerCount={peerCount}
          onlinePeers={onlinePeers}
          onOpenCircle={() => showView("circle")}
          onOpenSettings={() => showView("settings")}
        />
      </nav>
      {view === "history" && historySurface === "shelf" && (
        <ShelfSurface
          items={visibleHistoryItems}
          selfId={status.device_id}
          peers={status.peers}
          policy={status.clipboard_download_policy}
          activeItemId={activeItem?.id ?? null}
          now={history.now}
          actions={history.actions}
          maskByDefault={otpConfig.mask_by_default}
          nativeClipboard={status.native_clipboard}
          onSelectItem={id => history.select(id)}
          onOpenReceipt={openReceiptPopover}
          onSwitchMode={mode => selectSurface(mode)}
        />
      )}
      {view === "history" && historySurface === "workspace" && <main className="history-workspace">
        <section className="history-feed" aria-label="Clipboard history">
          <div className="feed-heading">
            <div className="feed-title"><h1>{historyTitle}</h1>
              <span className="caption muted">{history.searching && visibleHistoryItems.length > 0 ? "Updating…" : clipCount}</span></div>
            <div className="row">
              <PeerFilterStrip
                peers={status.peers}
                selectedPeerId={peerFilter}
                onSelectPeer={setPeerFilter}
              />
              {undo && <RemovalChip key={undo.id} batch={undo} onUndo={history.undo} />}
              {activeItem && <button type="button" className="icon-button" aria-label="Toggle clip details" title="Toggle deep inspector drawer" aria-pressed={inspector}
                onClick={() => setInspector(value => !value)}><PanelRight size={17} /></button>}
            </div>
          </div>
          {status.nearby_pairing && (
            <div className="sas-inline" role="status">
              <div className="sas-txt">
                <strong>
                  {status.nearby_pairing.device_name} · SAS{" "}
                  <span className="mono accent-text">
                    {status.nearby_pairing.verification_code.slice(0, 3)}-
                    {status.nearby_pairing.verification_code.slice(3)}
                  </span>
                </strong>
                <span className="sas-sub">Verify to complete Circle sync</span>
              </div>
              <button type="button" className="chip-act primary" onClick={() => showView("circle")}>
                Verify
              </button>
            </div>
          )}
          <LensRibbon
            activeTab={activeLensTab}
            onSelectTab={tab => {
              if (tab === "all") {
                history.filters({ pinned: false, smartLens: null, kind: null });
              } else if (tab === "pinned") {
                history.filters({ pinned: true, smartLens: null, kind: null });
              } else {
                history.filters({ pinned: false, smartLens: tab, kind: null });
              }
            }}
          />
          {(history.tag || filteredPeerName || capturePaused) && <div className="feed-filters">
            {history.tag && <button type="button" className="filter" aria-pressed="true" onClick={() => history.filters({ tag: "" })}>{history.tag}<X size={12} aria-hidden="true" /></button>}
            {filteredPeerName && <button type="button" className="filter" aria-pressed="true" onClick={() => setPeerFilter(null)}>From {filteredPeerName}<X size={12} aria-hidden="true" /></button>}
            {!status.capture_enabled && <span className="pill paused"><Pause size={12} aria-hidden="true" />Capture paused</span>}
            {status.capture_enabled && !status.automatic_clipboard_sync && <button type="button" className="pill paused" title="Automatic clipboard sync is off. Click to open Sync & Clipboard settings." onClick={() => showView("settings", { anchor: "settings-clipboard" })}><Pause size={12} aria-hidden="true" />Manual sync only</button>}
          </div>}
          <div className="history-scroll" aria-busy={history.loading || history.searching}>
            <div className="inline-stream-container">
              {history.listError && <div className={visibleHistoryItems.length ? "history-error" : "empty"} role="alert">
                <p>Couldn’t refresh clips. Your saved history is intact.</p><small>{history.listError}</small><button type="button" className="button secondary" onClick={refresh}>Try again</button>
              </div>}
              {!visibleHistoryItems.length && !history.listError && <div className="empty">
                <ClipboardList size={42} aria-hidden="true" />
                <h2>{history.loading ? "Loading clips…" : hasHistoryFilter ? "No matching clips" : "Copy anything to start"}</h2>
                {!history.loading && <p>
                  {history.query || history.tag || filteredPeerName
                    ? "No clips match the current filter. Clear your filters to view full history."
                    : history.pinned
                      ? "Pin important text, links, or images so they stay at the top of your feed."
                      : activeSmartView
                        ? activeSmartView.emptyHint
                        : "Copied text, links, code, colors, images, and files appear here, encrypted on this device."}
                </p>}
                {!history.loading && (hasHistoryFilter ? (
                  <button type="button" className="button secondary" onClick={() => { setPeerFilter(null); history.filters({ query: "", tag: "", kind: null, smartLens: null, pinned: false }); }}>
                    Show all history
                  </button>
                ) : status.capture_now_available ? (
                  <button type="button" className="button primary" disabled={captureBusy} onClick={() => void capture()}>
                    <Zap size={15} aria-hidden="true" />{captureBusy ? "Capturing…" : "Capture current clipboard"}
                  </button>
                ) : null)}
              </div>}
              <div className="inline-stream-list" role="listbox" aria-label="Synced clipboard stream">
                {visibleHistoryItems.map((item, index) => {
                  const section = historySectionFor(item, history.now);
                  const previous = visibleHistoryItems[index - 1];
                  return <div className="inline-stream-group" key={item.id}>
                    {!history.pinned && (!previous || historySectionFor(previous, history.now) !== section) &&
                      <h2 className="feed-section">{section}</h2>}
                    <InlineStreamRow
                      item={item}
                      selfId={status.device_id}
                      peers={status.peers}
                      policy={status.clipboard_download_policy}
                      active={activeItem?.id === item.id}
                      expanded={expandedId === item.id}
                      sequence={history.multi.indexOf(item.id) + 1}
                      fresh={Boolean(syncUntil && history.now - item.updated_ms < 2000)}
                      now={history.now}
                      dragItems={history.multi.includes(item.id) ? history.multi.map(id => visibleHistoryItems.find(clip => clip.id === id)!).filter(Boolean) : []}
                      actions={history.actions}
                      maskByDefault={otpConfig.mask_by_default}
                      nativeClipboard={status.native_clipboard}
                      onToggleSelect={() => history.toggle(item.id)}
                      onToggleExpand={() => setExpandedId(current => (current === item.id ? null : item.id))}
                      onOpenInspector={action => {
                        history.setActive(item.id);
                        showDetails(action, item.id);
                      }}
                      onOpenReceipt={openReceiptPopover}
                      onSelect={event => {
                        history.select(item.id, event.shiftKey ? "range" : event.ctrlKey || event.metaKey ? "toggle" : undefined);
                      }}
                    />
                  </div>;
                })}
              </div>
              {history.hasMore && <button type="button" className="button secondary load-more" disabled={history.searching} onClick={history.loadMore}>{history.searching ? "Loading…" : "Load more clips"}</button>}
            </div>
          </div>
          {historyDragActive && <div className="history-drop-overlay" aria-hidden="true">
            <Upload size={28} />
            <strong>Drop files or folders to add to clipboard history</strong>
          </div>}
          {history.multi.length > 0 ? <div className="selection-bar">
            <strong>{history.multi.length} selected</strong>
            {status.native_clipboard && <><button type="button" className="button primary" disabled={history.pasting} onClick={() => void history.pasteOrder()}>
              {history.pasting ? "Pasting…" : "Paste in order"}</button>
              <button type="button" className="button ghost" disabled={history.pasting} onClick={() => void history.pasteOrder(true)}>Plain</button></>}
            <button type="button" className="icon-button danger-text" aria-label="Remove selected clips" title="Remove selected clips (Del)" onClick={() => history.actions.remove(visibleHistoryItems.filter(item => history.multi.includes(item.id)))}><Trash2 size={16} /></button>
            <button type="button" className="icon-button" aria-label="Clear selection" title="Clear selection (Esc)" onClick={history.clearSelection}><X size={16} /></button>
          </div> : (
            <footer className="ws-stream-footer">
              <div className="ws-foot-l">
                <span className={"s-dot" + (onlinePeers > 0 ? "" : " off")} aria-hidden="true" />
                <span className="single-line">
                  {onlinePeers > 0 ? `${onlinePeers} online` : "Local only"} · {policyFooterSummary} · Click row or Space to expand
                </span>
              </div>
              {activeItem && focusedSpec && (
                <div className="ws-foot-r">
                  <button
                    type="button"
                    className="ws-foot-btn"
                    onClick={() => void runFooterPrimaryAction()}
                  >
                    <span>{focusedSpec.label}</span>
                    <kbd>↵</kbd>
                  </button>
                  <button
                    type="button"
                    className="ws-foot-btn muted"
                    onClick={() => setInspector(value => !value)}
                  >
                    <span>Inspector</span>
                  </button>
                </div>
              )}
            </footer>
          )}
        </section>
        {inspector && activeItem && <Inspector item={activeItem} key={activeItem.id} origin={status.peers.find(peer => peer.device_id === activeItem.origin_device_id)}
          onClose={() => { setInspector(false); setStartAction(null); }}
          startAction={startAction?.itemId === activeItem.id ? { seq: startAction.seq, action: startAction.action } : null}
          onStartActionHandled={() => setStartAction(null)}
          actions={history.actions} nativeClipboard={status.native_clipboard} plugins={plugins}
          maskByDefault={otpConfig.mask_by_default} peers={status.peers} policy={status.clipboard_download_policy} />}
      </main>}
      {view === "send" && <SendFilesPage status={status} transfers={transfers} droppedPaths={droppedPaths}
        nativeDragActive={nativeDragActive}
        clearDroppedPaths={clearDroppedPaths} run={run} notify={notify} />}
      {view === "circle" && <CircleHub status={status} nearby={nearby} run={run} notify={notify} pairOnOpen={pairOnOpen} />}
      {view === "settings" && <Settings status={status} appearance={appearance} changeAppearance={changeAppearance}
        updateInfo={updateInfo} updateProgress={updateProgress} checkingUpdate={checkingUpdate} installingUpdate={installingUpdate}
        onCheckUpdates={checkUpdates} onInstallUpdate={installUpdate}
        focusSection={settingsAnchor} onFocusSectionHandled={() => setSettingsAnchor(null)}
        plugins={plugins} onRefreshPlugins={refreshPlugins}
        run={run} notify={notify} removeUnpinned={history.clearUnpinned} />}
    </div>
    {receiptPopover && (
      <ReceiptPopover
        title={inlineRowTitle(receiptPopover.item, otpConfig.mask_by_default)}
        receipt={receiptPopover.receipt}
        anchorRect={receiptPopover.rect}
        onClose={() => setReceiptPopover(null)}
      />
    )}
    {toastStack}
    {pairingDialog}
    {showEncryption && <EncryptionDetails detail={encrypted.detail} onClose={() => setShowEncryption(false)} />}
    {confirm && <Modal {...confirm} cancel={() => setConfirm(null)} confirm={() => { setConfirm(null); confirm.confirm(); }} />}
  </div>;
}
