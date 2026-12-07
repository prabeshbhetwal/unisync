import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import QRCode from "qrcode";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  ArrowDownToLine,
  ArrowUpFromLine,
  Ban,
  Bot,
  Check,
  Clipboard,
  Code2,
  Copy,
  Download,
  Edit3,
  ExternalLink,
  File as FileIcon,
  Folder,
  FolderOpen,
  Globe,
  HardDrive,
  Image as ImageIcon,
  Laptop,
  Lock,
  Minimize2,
  Palette,
  Pause,
  Pin,
  Play,
  Plug,
  Plus,
  QrCode,
  RefreshCw,
  RotateCcw,
  ScanText,
  Search,
  Send,
  Settings,
  ShieldCheck,
  Smartphone,
  Sparkles,
  Tag,
  Trash2,
  Upload,
  Wifi,
  X,
} from "lucide-react";
import { api } from "./api";
import type {
  DiscoveredPeerDto,
  FileTransferDto,
  PairingOfferDto,
  PasteItemDto,
  PasteType,
  PluginDto,
  StatusDto,
  TransportTier,
  UpdateCheckDto,
  UpdateProgressDto,
} from "./types";

type Tab = "history" | "send" | "devices" | "settings";

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function formatSpeed(bps: number): string {
  if (bps <= 0) return "—";
  return `${formatSize(bps)}/s`;
}

function formatEta(secs: number | null): string {
  if (secs === null) return "";
  if (secs <= 0) return "done";
  if (secs < 60) return `${secs}s left`;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  if (m < 60) return `${m}m ${s}s left`;
  const h = Math.floor(m / 60);
  return `${h}h ${m % 60}m left`;
}

function formatRelative(ms: number): string {
  const diff = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (diff < 5) return "just now";
  if (diff < 60) return `${diff}s`;
  if (diff < 3600) return `${Math.floor(diff / 60)}m`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h`;
  return `${Math.floor(diff / 86400)}d`;
}

function tierBadge(tier: TransportTier | null): { label: string; cls: string } {
  switch (tier) {
    case "Lan":
      return { label: "LAN", cls: "bg-emerald-500/20 text-emerald-300 border-emerald-500/30" };
    case "MeshVpn":
      return { label: "Tailscale", cls: "bg-sky-500/20 text-sky-300 border-sky-500/30" };
    case "P2pIroh":
      return { label: "P2P", cls: "bg-violet-500/20 text-violet-300 border-violet-500/30" };
    case "OfflineRelay":
      return { label: "Relay", cls: "bg-amber-500/20 text-amber-300 border-amber-500/30" };
    default:
      return { label: "Offline", cls: "bg-zinc-700/40 text-zinc-400 border-zinc-600/30" };
  }
}

function TypeIcon({ item }: { item: PasteItemDto }) {
  if (item.is_code_snippet) return <Code2 className="w-3.5 h-3.5 text-cyan-400" />;
  switch (item.primary_type) {
    case "Url":
      return <Globe className="w-3.5 h-3.5 text-sky-400" />;
    case "Image":
      return <ImageIcon className="w-3.5 h-3.5 text-fuchsia-400" />;
    case "File":
      return <FileIcon className="w-3.5 h-3.5 text-amber-400" />;
    case "Color":
      return <Palette className="w-3.5 h-3.5 text-pink-400" />;
    case "Html":
    case "Rtf":
      return <Sparkles className="w-3.5 h-3.5 text-indigo-400" />;
    default:
      return <Clipboard className="w-3.5 h-3.5 text-zinc-400" />;
  }
}

export default function App() {
  const [tab, setTab] = useState<Tab>("history");
  const [status, setStatus] = useState<StatusDto | null>(null);
  const [items, setItems] = useState<PasteItemDto[]>([]);
  const [discovered, setDiscovered] = useState<DiscoveredPeerDto[]>([]);
  const [transfers, setTransfers] = useState<FileTransferDto[]>([]);
  const [plugins, setPlugins] = useState<PluginDto[]>([]);
  const [query, setQuery] = useState("");
  const [typeFilter, setTypeFilter] = useState<PasteType | null>(null);
  const [tagFilter, setTagFilter] = useState<string | null>(null);
  const [pinnedOnly, setPinnedOnly] = useState(false);
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [multiSelected, setMultiSelected] = useState<string[]>([]);
  const [toast, setToast] = useState<{ msg: string; undoItemId?: string } | null>(null);
  const [isDraggingOver, setIsDraggingOver] = useState(false);

  // Direct File Send state (SendAnywhere / LocalSend style)
  const [selectedPeerIds, setSelectedPeerIds] = useState<string[]>([]);
  const [queuedSendPaths, setQueuedSendPaths] = useState<string[]>([]);
  const [sendNote, setSendNote] = useState("");
  const [sendingFiles, setSendingFiles] = useState(false);

  // Pairing UI state
  const [offer, setOffer] = useState<PairingOfferDto | null>(null);
  const [qrDataUrl, setQrDataUrl] = useState<string | null>(null);
  const [joinAddr, setJoinAddr] = useState("");
  const [joinPin, setJoinPin] = useState("");
  const [joinQrUri, setJoinQrUri] = useState("");

  // Inline editor & Tag modal (works on ALL item types)
  const [editingItem, setEditingItem] = useState<PasteItemDto | null>(null);
  const [editDraft, setEditDraft] = useState("");
  const [editHtmlDraft, setEditHtmlDraft] = useState("");
  const [tagDraft, setTagDraft] = useState("");

  // First-Run Setup drafts
  const [setupDeviceName, setSetupDeviceName] = useState("");
  const [setupCapture, setSetupCapture] = useState(true);
  const [setupAutostart, setSetupAutostart] = useState(false);

  // Settings drafts
  const [deviceNameDraft, setDeviceNameDraft] = useState("");
  const [hotkeyDraft, setHotkeyDraft] = useState("");
  const [downloadDirDraft, setDownloadDirDraft] = useState("");
  const [mediaTtlDraft, setMediaTtlDraft] = useState("7");
  const [maxStorageDraft, setMaxStorageDraft] = useState("2048");
  const [relayUrlDraft, setRelayUrlDraft] = useState("");
  const [relayTokenDraft, setRelayTokenDraft] = useState("");
  const [excludedAppInput, setExcludedAppInput] = useState("");
  const [backupPass, setBackupPass] = useState("");
  const [backupPath, setBackupPath] = useState("");

  // Sparkle Update state
  const [updateFeedDraft, setUpdateFeedDraft] = useState("");
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckDto | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [updateProgress, setUpdateProgress] = useState<UpdateProgressDto | null>(null);

  const searchRef = useRef<HTMLInputElement>(null);
  const tabRef = useRef<Tab>(tab);
  tabRef.current = tab;

  const showToast = useCallback((msg: string, undoItemId?: string) => {
    setToast({ msg, undoItemId });
    const ms = undoItemId ? 8000 : 3000;
    setTimeout(() => {
      setToast((cur) => (cur?.msg === msg ? null : cur));
    }, ms);
  }, []);

  const refresh = useCallback(async () => {
    try {
      const [st, list, disc, txList, plugList] = await Promise.all([
        api.getStatus(),
        api.searchItems({
          query: query.trim() || undefined,
          tag: tagFilter,
          pasteType: typeFilter,
          pinnedOnly,
          limit: 80,
        }),
        api.getDiscoveredPeers(),
        api.listTransfers(),
        api.listPlugins().catch(() => [] as PluginDto[]),
      ]);
      setStatus(st);
      setItems(list);
      setDiscovered(disc);
      setTransfers(txList);
      setPlugins(plugList);
      setRelayUrlDraft((prev) => (prev ? prev : st.relay_url ?? ""));
      setSetupDeviceName((prev) => (prev ? prev : st.device_name));
      setDeviceNameDraft((prev) => (prev ? prev : st.device_name));
      setHotkeyDraft((prev) => (prev ? prev : st.hotkey));
      setDownloadDirDraft((prev) => (prev ? prev : st.download_dir));
      setUpdateFeedDraft((prev) => (prev ? prev : st.sparkle_feed_url));
      setMediaTtlDraft(String(st.media_ttl_days));
      setMaxStorageDraft(String(st.max_storage_mb));
      setSelectedIndex((idx) => Math.min(idx, Math.max(0, list.length - 1)));
    } catch (err) {
      console.error("refresh error:", err);
    }
  }, [query, tagFilter, typeFilter, pinnedOnly]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  // Listen to backend engine, transfer, Sparkle progress, remote toasts, and Tauri native Drag-Drop
  useEffect(() => {
    const unsubs: (() => void)[] = [];
    api.onEngineChanged(() => refresh()).then((u) => unsubs.push(u));
    api.onPickerShown(() => {
      refresh();
      setTimeout(() => searchRef.current?.focus(), 30);
    }).then((u) => unsubs.push(u));
    api.onTransferUpdated((tx) => {
      setTransfers((prev) => {
        const idx = prev.findIndex((p) => p.transfer_id === tx.transfer_id);
        if (idx >= 0) {
          const next = [...prev];
          next[idx] = tx;
          return next;
        }
        return [tx, ...prev];
      });
    }).then((u) => unsubs.push(u));
    api.onUpdateProgress((p) => setUpdateProgress(p)).then((u) => unsubs.push(u));
    api.onRemoteSyncToast((msg) => showToast(msg)).then((u) => unsubs.push(u));
    api.onShowUpdateTab(() => setTab("settings")).then((u) => unsubs.push(u));

    // Native OS file/folder Drag & Drop into UniSync window
    getCurrentWebview()
      .onDragDropEvent(async (event) => {
        if (event.payload.type === "over") {
          setIsDraggingOver(true);
        } else if (event.payload.type === "leave") {
          setIsDraggingOver(false);
        } else if (event.payload.type === "drop") {
          setIsDraggingOver(false);
          const dropped = event.payload.paths;
          if (!dropped || dropped.length === 0) return;
          if (tabRef.current === "send") {
            setQueuedSendPaths((prev) => Array.from(new Set([...prev, ...dropped])));
            showToast(`Added ${dropped.length} item(s) ready to send`);
          } else {
            try {
              const n = await api.captureDroppedFiles(dropped);
              showToast(`Copied ${n} file/folder item(s) to Circle clipboard`);
              refresh();
            } catch (e) {
              showToast(`Drop failed: ${String(e)}`);
            }
          }
        }
      })
      .then((u) => unsubs.push(u))
      .catch(() => {});

    return () => {
      for (const u of unsubs) u();
    };
  }, [refresh, showToast]);

  // Background silent Sparkle Appcast check on boot (if auto-check is enabled)
  useEffect(() => {
    if (!status?.auto_check_updates || !status.setup_completed) return;
    let cancelled = false;
    const timer = setTimeout(async () => {
      try {
        const res = await api.checkForUpdates(null, false);
        if (!cancelled) setUpdateInfo(res);
      } catch {
        // Silent ignore when offline or before first release tag is published
      }
    }, 3000);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [status?.auto_check_updates, status?.setup_completed]);

  // Render scannable QR code when QR offer is active
  useEffect(() => {
    if (offer?.qr_uri) {
      QRCode.toDataURL(offer.qr_uri, {
        width: 210,
        margin: 1,
        color: { dark: "#111827", light: "#ffffff" },
      })
        .then(setQrDataUrl)
        .catch(() => setQrDataUrl(null));
    } else {
      setQrDataUrl(null);
    }
  }, [offer]);

  const handleCopyOnly = useCallback(
    async (item: PasteItemDto, plainTextOnly = false) => {
      try {
        await api.pasteItem(item.id, plainTextOnly, false);
        showToast(plainTextOnly ? "Copied plain text" : "Copied to clipboard");
      } catch (e) {
        showToast(`Copy failed: ${String(e)}`);
      }
    },
    [showToast],
  );

  const handlePaste = useCallback(
    async (item: PasteItemDto, plainTextOnly = false) => {
      try {
        await api.pasteItem(item.id, plainTextOnly, true);
      } catch (e) {
        showToast(`Paste failed: ${String(e)}`);
      }
    },
    [showToast],
  );

  // Keyboard navigation in Clipboard view (↑/↓, Enter, Shift+Enter, Cmd/Ctrl+1..9)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (editingItem) {
        if (e.key === "Escape") setEditingItem(null);
        return;
      }
      if (e.key === "Escape") {
        if (query) setQuery("");
        else if (multiSelected.length > 0) setMultiSelected([]);
        return;
      }
      if (tab !== "history") return;
      const targetTag = (e.target as HTMLElement | null)?.tagName;
      if (targetTag === "INPUT" || targetTag === "TEXTAREA") {
        if (e.key !== "ArrowDown" && e.key !== "ArrowUp" && e.key !== "Enter") return;
      }

      if (e.key === "ArrowDown") {
        e.preventDefault();
        setSelectedIndex((i) => Math.min(i + 1, Math.max(0, items.length - 1)));
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        setSelectedIndex((i) => Math.max(0, i - 1));
      } else if (e.key === "Enter" && items[selectedIndex]) {
        e.preventDefault();
        if (multiSelected.length > 1) {
          api.pasteSequential(multiSelected, e.shiftKey);
          setMultiSelected([]);
        } else {
          handlePaste(items[selectedIndex], e.shiftKey);
        }
      } else if ((e.metaKey || e.ctrlKey) && e.key >= "1" && e.key <= "9") {
        const slot = Number(e.key) - 1;
        if (items[slot]) {
          e.preventDefault();
          handlePaste(items[slot], e.shiftKey);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [tab, items, selectedIndex, multiSelected, editingItem, handlePaste, query]);

  const onlinePeers = useMemo(
    () => (status?.peers ?? []).filter((p) => !p.is_self && p.connected),
    [status],
  );

  const pendingIncomingOffers = useMemo(
    () =>
      transfers.filter(
        (t) => t.direction === "incoming" && t.status === "offered",
      ),
    [transfers],
  );

  const activeTransferCount = useMemo(
    () =>
      transfers.filter(
        (t) => t.status === "offered" || t.status === "transferring",
      ).length,
    [transfers],
  );

  const approvedPlugins = useMemo(
    () => plugins.filter((p) => p.approved),
    [plugins],
  );

  const toggleMultiSelect = (id: string) => {
    setMultiSelected((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  };

  const toggleSendRecipient = (deviceId: string) => {
    setSelectedPeerIds((prev) =>
      prev.includes(deviceId) ? prev.filter((x) => x !== deviceId) : [...prev, deviceId],
    );
  };

  const pickFilesToSend = async (directory: boolean) => {
    try {
      const selected = await openDialog({
        multiple: true,
        directory,
        title: directory ? "Select Folder(s) to Send" : "Select File(s) to Send (Any Size)",
      });
      if (!selected) return;
      const list = Array.isArray(selected) ? selected : [selected];
      setQueuedSendPaths((prev) => Array.from(new Set([...prev, ...list])));
    } catch (e) {
      showToast(`Picker failed: ${String(e)}`);
    }
  };

  const handleSendQueuedFiles = async () => {
    const targets =
      selectedPeerIds.length > 0
        ? selectedPeerIds
        : onlinePeers.length === 1
          ? [onlinePeers[0].device_id]
          : [];
    if (targets.length === 0) {
      showToast("Select at least one online Circle device");
      return;
    }
    if (queuedSendPaths.length === 0) {
      showToast("Choose or drop files/folders to send");
      return;
    }
    setSendingFiles(true);
    try {
      const started = await api.sendFiles(
        targets,
        queuedSendPaths,
        sendNote.trim() || null,
      );
      setTransfers((prev) => [...started, ...prev]);
      setQueuedSendPaths([]);
      setSendNote("");
      showToast(`Sending to ${started.length} device(s) over E2EE stream…`);
    } catch (e) {
      showToast(`Send failed: ${String(e)}`);
    } finally {
      setSendingFiles(false);
    }
  };

  const handleCheckUpdates = async (interactiveNative = false) => {
    setCheckingUpdate(true);
    try {
      const res = await api.checkForUpdates(updateFeedDraft.trim() || null, interactiveNative);
      setUpdateInfo(res);
      if (res.update_available) {
        showToast(`UniSync v${res.latest_version} is available!`);
      } else {
        showToast(`You're up to date (v${res.current_version})`);
      }
    } catch (e) {
      showToast(`Update check failed: ${String(e)}`);
    } finally {
      setCheckingUpdate(false);
    }
  };

  const handleInstallUpdate = async () => {
    setInstallingUpdate(true);
    setUpdateProgress({ downloaded_bytes: 0, total_bytes: 0, stage: "starting" });
    try {
      const msg = await api.downloadAndInstallUpdate(updateFeedDraft.trim() || null);
      showToast(msg);
    } catch (e) {
      showToast(`Update install: ${String(e)}`);
    } finally {
      setInstallingUpdate(false);
      setUpdateProgress(null);
    }
  };

  // First-Run Onboarding Screen
  if (status && !status.setup_completed) {
    const finishSetup = async (openPairing: boolean) => {
      try {
        await api.completeSetup(
          setupDeviceName.trim() || status.device_name,
          setupCapture,
          setupAutostart,
        );
        if (openPairing) setTab("devices");
        await refresh();
        showToast(
          openPairing
            ? "Setup complete — pair your other devices below"
            : "UniSync is ready (Local only until you pair a device)",
        );
      } catch (e) {
        showToast(`Setup failed: ${String(e)}`);
      }
    };

    return (
      <div className="h-screen w-screen flex flex-col items-center justify-center bg-zinc-950 text-zinc-100 p-6 overflow-y-auto">
        <div className="w-full max-w-lg rounded-2xl bg-zinc-900/85 border border-zinc-800 p-6 space-y-5 shadow-2xl">
          <div className="flex items-center gap-3">
            <div className="w-11 h-11 rounded-xl bg-gradient-to-br from-indigo-500 to-cyan-400 flex items-center justify-center shadow-md shrink-0">
              <ShieldCheck className="w-6 h-6 text-zinc-950" />
            </div>
            <div>
              <h1 className="text-lg font-semibold tracking-tight">Welcome to UniSync</h1>
              <p className="text-xs text-zinc-400">
                100% free, open-source E2EE universal clipboard &amp; unlimited direct file sharing
              </p>
            </div>
          </div>

          <div className="p-3.5 rounded-xl bg-zinc-950/90 border border-zinc-800/90 space-y-2 text-xs text-zinc-300">
            <div className="flex items-center gap-2 text-emerald-300 font-medium">
              <Lock className="w-3.5 h-3.5 shrink-0" />
              Private by default — nothing leaves this device until you pair
            </div>
            <ul className="space-y-1 text-[11px] text-zinc-400 list-disc pl-4">
              <li>Local history is encrypted at rest with SQLCipher + OS Keychain/DPAPI.</li>
              <li>Send files &amp; folders of any size directly between connected Circle devices.</li>
              <li>Password managers &amp; sensitive clipboard entries are skipped automatically.</li>
            </ul>
          </div>

          <div className="space-y-3">
            <div>
              <label className="block text-xs font-medium text-zinc-300 mb-1.5">
                This device&apos;s name
              </label>
              <input
                value={setupDeviceName}
                onChange={(e) => setSetupDeviceName(e.target.value)}
                placeholder="e.g. PraBookPro or PrabeshPC"
                className="w-full px-3 py-2 rounded-lg bg-zinc-950 border border-zinc-800 text-xs text-zinc-100 outline-none focus:border-indigo-500"
              />
            </div>

            <label className="flex items-start justify-between gap-3 p-3 rounded-xl bg-zinc-950/70 border border-zinc-800/80 cursor-pointer">
              <div>
                <div className="text-xs font-medium text-zinc-200">
                  Enable automatic local clipboard capture
                </div>
                <div className="text-[11px] text-zinc-400 mt-0.5">
                  Saves copied text, links, images, and files to your encrypted local history
                </div>
              </div>
              <input
                type="checkbox"
                checked={setupCapture}
                onChange={(e) => setSetupCapture(e.target.checked)}
                className="accent-indigo-500 mt-0.5"
              />
            </label>

            <label className="flex items-start justify-between gap-3 p-3 rounded-xl bg-zinc-950/70 border border-zinc-800/80 cursor-pointer">
              <div>
                <div className="text-xs font-medium text-zinc-200">Launch UniSync at login</div>
                <div className="text-[11px] text-zinc-400 mt-0.5">
                  Starts quietly in the System Tray / Menu Bar (toggle anytime in Settings)
                </div>
              </div>
              <input
                type="checkbox"
                checked={setupAutostart}
                onChange={(e) => setSetupAutostart(e.target.checked)}
                className="accent-indigo-500 mt-0.5"
              />
            </label>
          </div>

          <div className="flex items-center gap-2.5 pt-1">
            <button
              onClick={() => finishSetup(false)}
              className="flex-1 py-2.5 rounded-xl bg-zinc-800 hover:bg-zinc-700 text-zinc-100 text-xs font-medium transition"
            >
              Start Locally Only
            </button>
            <button
              onClick={() => finishSetup(true)}
              className="flex-1 py-2.5 rounded-xl bg-indigo-500 hover:bg-indigo-400 text-white text-xs font-medium transition"
            >
              Start &amp; Pair a Device
            </button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="h-screen w-screen flex flex-col bg-zinc-950 overflow-hidden text-zinc-100 relative">
      {/* Drag-and-drop overlay */}
      {isDraggingOver && (
        <div className="absolute inset-0 z-50 bg-indigo-950/75 backdrop-blur-sm border-2 border-dashed border-indigo-400 flex flex-col items-center justify-center pointer-events-none">
          <Upload className="w-10 h-10 text-indigo-300 mb-2" />
          <p className="text-sm font-semibold text-white">
            {tab === "send"
              ? "Drop files or folders to queue for direct Circle transfer"
              : "Drop files or folders to copy to your Circle clipboard"}
          </p>
        </div>
      )}

      {/* Header / Top Bar */}
      <header className="flex items-center justify-between gap-3 px-5 py-3 border-b border-zinc-800/80 bg-zinc-900/75 shrink-0">
        <div className="flex items-center gap-2.5 min-w-0">
          <div className="w-7 h-7 rounded-lg bg-gradient-to-br from-indigo-500 to-cyan-400 flex items-center justify-center shadow-sm shrink-0">
            <ShieldCheck className="w-4 h-4 text-zinc-950" />
          </div>
          <span className="font-semibold text-sm tracking-tight">UniSync</span>
          {(status?.peers.length ?? 1) <= 1 ? (
            <span
              className="text-[11px] px-2 py-0.5 rounded-full bg-zinc-800 text-zinc-300 border border-zinc-700 flex items-center gap-1 shrink-0"
              title="No other devices paired yet — clipboard stays strictly on this machine"
            >
              <Lock className="w-2.5 h-2.5 text-emerald-400" />
              Local only
            </span>
          ) : (
            <>
              <span className="text-[11px] px-2 py-0.5 rounded-full bg-emerald-500/15 text-emerald-300 border border-emerald-500/25 flex items-center gap-1 shrink-0">
                <Lock className="w-2.5 h-2.5" />
                E2EE
              </span>
              <span
                className={`text-[11px] px-2 py-0.5 rounded-full border flex items-center gap-1 shrink-0 ${
                  onlinePeers.length > 0
                    ? "bg-sky-500/15 text-sky-300 border-sky-500/25"
                    : "bg-zinc-800/80 text-zinc-400 border-zinc-700"
                }`}
              >
                <Wifi className="w-2.5 h-2.5" />
                {onlinePeers.length} online
              </span>
            </>
          )}
          {updateInfo?.update_available && (
            <button
              onClick={() => setTab("settings")}
              className="text-[11px] px-2 py-0.5 rounded-full bg-indigo-500/20 text-indigo-200 border border-indigo-400/40 hover:bg-indigo-500/30 flex items-center gap-1 shrink-0"
            >
              <RefreshCw className="w-2.5 h-2.5" />
              v{updateInfo.latest_version} available
            </button>
          )}
        </div>

        <div className="flex items-center gap-1.5 shrink-0">
          <button
            onClick={() => setTab("history")}
            className={`px-3 py-1.5 rounded-lg text-xs font-medium transition ${
              tab === "history"
                ? "bg-zinc-800 text-white"
                : "text-zinc-400 hover:text-zinc-200 hover:bg-zinc-800/50"
            }`}
          >
            Clipboard
          </button>
          <button
            onClick={() => setTab("send")}
            className={`px-3 py-1.5 rounded-lg text-xs font-medium transition flex items-center gap-1.5 ${
              tab === "send"
                ? "bg-zinc-800 text-white"
                : "text-zinc-400 hover:text-zinc-200 hover:bg-zinc-800/50"
            }`}
          >
            <Send className="w-3 h-3" />
            Send Files
            {activeTransferCount > 0 && (
              <span className="px-1.5 py-0.2 rounded-full bg-indigo-500 text-white text-[10px]">
                {activeTransferCount}
              </span>
            )}
          </button>
          <button
            onClick={() => setTab("devices")}
            className={`px-3 py-1.5 rounded-lg text-xs font-medium transition ${
              tab === "devices"
                ? "bg-zinc-800 text-white"
                : "text-zinc-400 hover:text-zinc-200 hover:bg-zinc-800/50"
            }`}
          >
            Circle ({status?.peers.length ?? 1})
          </button>
          <button
            onClick={() => setTab("settings")}
            className={`px-2.5 py-1.5 rounded-lg text-xs font-medium transition flex items-center gap-1.5 ${
              tab === "settings"
                ? "bg-zinc-800 text-white"
                : "text-zinc-400 hover:text-zinc-200 hover:bg-zinc-800/50"
            }`}
            title="Settings"
          >
            <Settings className="w-3.5 h-3.5" />
            Settings
          </button>
          <div className="w-px h-4 bg-zinc-800 mx-0.5" />
          <button
            onClick={() => api.setCaptureEnabled(!(status?.capture_enabled ?? true))}
            className={`p-1.5 rounded-lg transition ${
              status?.capture_enabled === false
                ? "bg-amber-500/20 text-amber-300"
                : "text-zinc-400 hover:text-zinc-200 hover:bg-zinc-800/50"
            }`}
            title={status?.capture_enabled === false ? "Resume capture" : "Pause capture"}
          >
            {status?.capture_enabled === false ? (
              <Play className="w-3.5 h-3.5" />
            ) : (
              <Pause className="w-3.5 h-3.5" />
            )}
          </button>
          <button
            onClick={() => api.hidePicker()}
            className="p-1.5 rounded-lg text-zinc-400 hover:text-zinc-100 hover:bg-zinc-800/60"
            title="Hide to System Tray / Menu Bar (keeps syncing)"
          >
            <Minimize2 className="w-3.5 h-3.5" />
          </button>
        </div>
      </header>

      {/* Global Incoming File Transfer Prompt Banner (when Auto-Accept is off) */}
      {pendingIncomingOffers.length > 0 && (
        <div className="px-5 py-2.5 bg-indigo-950/90 border-b border-indigo-500/40 space-y-2 shrink-0">
          {pendingIncomingOffers.map((tx) => (
            <div
              key={tx.transfer_id}
              className="flex items-center justify-between gap-3 text-xs"
            >
              <div className="flex items-center gap-2 min-w-0">
                <ArrowDownToLine className="w-4 h-4 text-indigo-300 shrink-0" />
                <div className="min-w-0">
                  <span className="font-semibold text-white">{tx.peer_device_name}</span>{" "}
                  wants to send{" "}
                  <span className="font-medium text-indigo-200">
                    {tx.total_files} file(s) ({formatSize(tx.total_bytes)})
                  </span>
                  {tx.note && <span className="text-zinc-300"> — &ldquo;{tx.note}&rdquo;</span>}
                </div>
              </div>
              <div className="flex items-center gap-1.5 shrink-0">
                <button
                  onClick={async () => {
                    await api.acceptTransfer(tx.transfer_id);
                    setTab("send");
                  }}
                  className="px-2.5 py-1 rounded-lg bg-emerald-500 hover:bg-emerald-400 text-zinc-950 font-semibold"
                >
                  Accept
                </button>
                <button
                  onClick={async () => {
                    const dir = await openDialog({
                      directory: true,
                      title: "Choose Folder to Save Received Files",
                    });
                    if (typeof dir === "string" && dir) {
                      await api.acceptTransfer(tx.transfer_id, dir);
                      setTab("send");
                    }
                  }}
                  className="px-2.5 py-1 rounded-lg bg-zinc-800 hover:bg-zinc-700 text-zinc-100"
                >
                  Save to…
                </button>
                <button
                  onClick={() => api.declineTransfer(tx.transfer_id, "Declined by user")}
                  className="px-2.5 py-1 rounded-lg bg-rose-500/20 hover:bg-rose-500/30 text-rose-200"
                >
                  Decline
                </button>
              </div>
            </div>
          ))}
        </div>
      )}

      {/* TAB 1: CLIPBOARD HISTORY (Standard App Window) */}
      {tab === "history" && (
        <div className="flex-1 flex flex-col min-h-0">
          {/* Search + Type Filter Strip */}
          <div className="px-5 py-3 border-b border-zinc-800/70 space-y-2 shrink-0 bg-zinc-950">
            <div className="flex flex-wrap items-center gap-2.5">
              <div className="flex-1 min-w-[220px] flex items-center gap-2 bg-zinc-900/90 border border-zinc-800 rounded-lg px-3 py-2 focus-within:border-indigo-500/60">
                <Search className="w-4 h-4 text-zinc-500 shrink-0" />
                <input
                  ref={searchRef}
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder="Search encrypted clipboard (FTS5, OCR, tags, URL titles)…"
                  className="w-full bg-transparent text-xs text-zinc-100 placeholder:text-zinc-500 outline-none"
                />
                {query && (
                  <button onClick={() => setQuery("")} className="text-zinc-500 hover:text-zinc-300">
                    <X className="w-3 h-3" />
                  </button>
                )}
              </div>

              <div className="flex items-center gap-1.5 flex-wrap">
                {(["Text", "Url", "Image", "File", "Color"] as PasteType[]).map((t) => (
                  <button
                    key={t}
                    onClick={() => setTypeFilter((cur) => (cur === t ? null : t))}
                    className={`px-2.5 py-1.5 rounded-lg text-xs transition ${
                      typeFilter === t
                        ? "bg-indigo-500/25 text-indigo-200 border border-indigo-400/40"
                        : "bg-zinc-900/70 text-zinc-400 border border-zinc-800 hover:text-zinc-200"
                    }`}
                  >
                    {t}
                  </button>
                ))}
                <button
                  onClick={() => setPinnedOnly((p) => !p)}
                  className={`px-2.5 py-1.5 rounded-lg border text-xs transition flex items-center gap-1 ${
                    pinnedOnly
                      ? "bg-amber-500/20 text-amber-300 border-amber-500/40"
                      : "bg-zinc-900/70 text-zinc-400 border border-zinc-800 hover:text-zinc-200"
                  }`}
                  title="Pinned only"
                >
                  <Pin className="w-3 h-3" />
                  Pinned
                </button>
              </div>
            </div>

            {/* Tag Collections Filter Row */}
            {(status?.all_tags.length ?? 0) > 0 && (
              <div className="flex items-center gap-1.5 flex-wrap">
                <Tag className="w-3 h-3 text-zinc-500 shrink-0" />
                {status!.all_tags.map((tg) => (
                  <button
                    key={tg}
                    onClick={() => setTagFilter((cur) => (cur === tg ? null : tg))}
                    className={`px-2 py-0.5 rounded-full text-[11px] border transition ${
                      tagFilter === tg
                        ? "bg-indigo-500/25 text-indigo-200 border-indigo-400/50"
                        : "bg-zinc-900 text-zinc-400 border-zinc-800 hover:text-zinc-200"
                    }`}
                  >
                    #{tg}
                  </button>
                ))}
                {tagFilter && (
                  <button
                    onClick={() => setTagFilter(null)}
                    className="text-[11px] text-zinc-500 hover:text-zinc-300 ml-1"
                  >
                    Clear tag
                  </button>
                )}
              </div>
            )}
          </div>

          {multiSelected.length > 0 && (
            <div className="px-5 py-1.5 bg-indigo-500/15 border-b border-indigo-500/30 flex items-center justify-between text-xs">
              <span className="text-indigo-200">
                {multiSelected.length} selected — press Enter for sequential paste (1s gap)
              </span>
              <div className="flex items-center gap-2">
                <button
                  onClick={() => {
                    api.pasteSequential(multiSelected, false);
                    setMultiSelected([]);
                  }}
                  className="px-2 py-0.5 rounded bg-indigo-500 text-white font-medium hover:bg-indigo-400"
                >
                  Paste All
                </button>
                <button
                  onClick={() => setMultiSelected([])}
                  className="text-zinc-400 hover:text-zinc-200"
                >
                  Clear
                </button>
              </div>
            </div>
          )}

          {/* Items list (Standard App Window vertical list with Drag-Out) */}
          <div className="flex-1 min-h-0 px-5 py-3.5 gap-2.5 flex flex-col overflow-y-auto overflow-x-hidden">
            {items.length === 0 ? (
              <div className="flex-1 flex flex-col items-center justify-center text-center text-zinc-500 py-10">
                <Clipboard className="w-8 h-8 mb-2 opacity-40" />
                <p className="text-xs font-medium text-zinc-400">No clipboard items yet</p>
                <p className="text-[11px] mt-1">
                  Copy anything on Mac, Windows, Linux, or Android — or drop files right here.
                </p>
              </div>
            ) : (
              items.map((item, idx) => {
                const isSelected = idx === selectedIndex;
                const isMulti = multiSelected.includes(item.id);
                return (
                  <div
                    key={item.id}
                    draggable
                    onDragStart={(e) => {
                      if (item.preview_text) {
                        e.dataTransfer.setData("text/plain", item.preview_text);
                      }
                      if (item.html_content) {
                        e.dataTransfer.setData("text/html", item.html_content);
                      }
                      if (item.primary_type === "Url" && item.preview_text) {
                        e.dataTransfer.setData("text/uri-list", item.preview_text);
                      }
                      e.dataTransfer.effectAllowed = "copy";
                    }}
                    onMouseEnter={() => setSelectedIndex(idx)}
                    onClick={(e) => {
                      if (e.ctrlKey || e.metaKey) {
                        toggleMultiSelect(item.id);
                      } else {
                        setSelectedIndex(idx);
                        handleCopyOnly(item, e.shiftKey);
                      }
                    }}
                    onDoubleClick={(e) => handlePaste(item, e.shiftKey)}
                    className={`group rounded-xl border transition cursor-pointer flex flex-col justify-between w-full px-4 py-3 ${
                      isMulti
                        ? "bg-indigo-500/18 border-indigo-400/60"
                        : isSelected
                          ? "bg-zinc-800/90 border-indigo-500/50 shadow-md"
                          : "bg-zinc-900/65 border-zinc-800/80 hover:bg-zinc-800/60"
                    }`}
                  >
                    {/* Card top meta */}
                    <div className="flex items-center justify-between gap-2 mb-1">
                      <div className="flex items-center gap-1.5 min-w-0">
                        <TypeIcon item={item} />
                        <span className="text-[11px] font-medium text-zinc-300 truncate">
                          {item.source_app_name || item.origin_device_name}
                        </span>
                        {item.source_app_name && (
                          <span className="text-[10px] text-zinc-500 truncate">
                            · {item.origin_device_name}
                          </span>
                        )}
                        {item.code_language && (
                          <span className="text-[10px] px-1.5 py-0.2 rounded bg-cyan-500/15 text-cyan-300 uppercase">
                            {item.code_language}
                          </span>
                        )}
                        {item.primary_type === "File" && (
                          <span className="text-[10px] px-1.5 py-0.2 rounded bg-amber-500/15 text-amber-300">
                            {item.blob_cached_locally ? "Cached" : "Lazy"} ·{" "}
                            {formatSize(item.total_size_bytes)}
                            {item.file_entries.length > 1
                              ? ` · ${item.file_entries.filter((f) => !f.is_dir).length} files`
                              : ""}
                          </span>
                        )}
                      </div>

                      <div className="flex items-center gap-1 shrink-0">
                        <span className="text-[10px] text-zinc-500">
                          {formatRelative(item.updated_ms)}
                        </span>
                        {idx < 9 && (
                          <span className="text-[10px] px-1 rounded bg-zinc-800 text-zinc-400 font-mono">
                            {idx + 1}
                          </span>
                        )}
                      </div>
                    </div>

                    {/* Card body */}
                    <div className="min-w-0">
                      {item.color_info ? (
                        <div className="flex items-center gap-2.5 py-1">
                          <div
                            className="w-7 h-7 rounded-lg border border-white/20 shrink-0 shadow-inner"
                            style={{ backgroundColor: item.color_info.hex }}
                          />
                          <span className="font-mono text-xs text-zinc-100">
                            {item.color_info.hex}
                          </span>
                          <span className="text-[11px] text-zinc-500 font-mono">
                            rgb({item.color_info.r}, {item.color_info.g}, {item.color_info.b})
                          </span>
                        </div>
                      ) : item.thumbnail_data_url ? (
                        <div className="flex items-center gap-2.5 py-1">
                          <img
                            src={item.thumbnail_data_url}
                            alt="Clipboard preview"
                            className="h-14 w-20 object-cover rounded-lg border border-zinc-700"
                          />
                          <div className="text-[11px] text-zinc-400 truncate">
                            <div>{item.file_name || "Image"}</div>
                            <div>{formatSize(item.total_size_bytes)}</div>
                            {item.ocr_text && (
                              <div className="text-zinc-300 truncate mt-0.5">
                                OCR: {item.ocr_text}
                              </div>
                            )}
                          </div>
                        </div>
                      ) : item.primary_type === "Url" ? (
                        <div className="space-y-0.5">
                          {item.url_title && (
                            <div className="text-xs font-medium text-sky-200 truncate">
                              {item.url_title}
                            </div>
                          )}
                          <p className="text-[11px] text-zinc-400 truncate font-mono">
                            {item.preview_text}
                          </p>
                        </div>
                      ) : (
                        <p
                          className={`text-xs text-zinc-200 break-words whitespace-pre-wrap line-clamp-2 ${
                            item.is_code_snippet ? "font-mono text-[11px] text-cyan-100" : ""
                          }`}
                        >
                          {item.preview_text || item.file_name || "(binary item)"}
                        </p>
                      )}
                    </div>

                    {/* Footer: tags + quick actions */}
                    <div
                      className="flex items-center justify-between gap-2 mt-2 pt-1.5 border-t border-zinc-800/60"
                      onClick={(e) => e.stopPropagation()}
                    >
                      <div className="flex items-center gap-1 flex-wrap min-w-0">
                        {item.is_pinned && (
                          <span className="text-[10px] px-1.5 py-0.5 rounded bg-amber-500/20 text-amber-300">
                            Pinned
                          </span>
                        )}
                        {item.tags.map((tag) => (
                          <button
                            key={tag}
                            onClick={() => setTagFilter(tag)}
                            className="text-[10px] px-1.5 py-0.5 rounded bg-zinc-800 hover:bg-zinc-700 text-zinc-300"
                          >
                            #{tag}
                          </button>
                        ))}
                      </div>

                      <div className="flex items-center gap-1 opacity-80 group-hover:opacity-100">
                        <button
                          onClick={() => handleCopyOnly(item, false)}
                          className="p-1 rounded hover:bg-zinc-700 text-zinc-400 hover:text-emerald-300"
                          title="Copy to clipboard"
                        >
                          <Copy className="w-3 h-3" />
                        </button>
                        {item.primary_type === "Image" && (
                          <button
                            onClick={async () => {
                              showToast("Running native OS OCR…");
                              try {
                                const text = await api.runOcr(item.id);
                                showToast(text ? `OCR saved (${text.length} chars)` : "No text found");
                                refresh();
                              } catch (e) {
                                showToast(`OCR error: ${String(e)}`);
                              }
                            }}
                            className="p-1 rounded hover:bg-zinc-700 text-zinc-400 hover:text-cyan-300"
                            title="Extract text (Native OS OCR)"
                          >
                            <ScanText className="w-3 h-3" />
                          </button>
                        )}
                        {approvedPlugins.map((pl) => (
                          <button
                            key={pl.id}
                            onClick={async () => {
                              try {
                                const msg = await api.runPluginOnItem(pl.id, item.id);
                                showToast(msg);
                                refresh();
                              } catch (e) {
                                showToast(`Plugin ${pl.name}: ${String(e)}`);
                              }
                            }}
                            className="p-1 rounded hover:bg-zinc-700 text-zinc-400 hover:text-violet-300"
                            title={`Run plugin: ${pl.name}`}
                          >
                            <Plug className="w-3 h-3" />
                          </button>
                        ))}
                        <button
                          onClick={() => {
                            setEditingItem(item);
                            setEditDraft(item.preview_text);
                            setEditHtmlDraft(item.html_content ?? "");
                            setTagDraft(item.tags.join(", "));
                          }}
                          className="p-1 rounded hover:bg-zinc-700 text-zinc-400 hover:text-indigo-300"
                          title="Edit content / manage synced tags"
                        >
                          <Edit3 className="w-3 h-3" />
                        </button>
                        {item.source_app_name && (
                          <button
                            onClick={async () => {
                              if (!status) return;
                              const appName = item.source_app_name!;
                              if (!status.excluded_apps.includes(appName)) {
                                await api.setExcludedApps([...status.excluded_apps, appName]);
                                showToast(`Excluded "${appName}" from future captures`);
                                refresh();
                              }
                            }}
                            className="p-1 rounded hover:bg-zinc-700 text-zinc-500 hover:text-amber-300"
                            title={`Exclude "${item.source_app_name}" from capture`}
                          >
                            <Ban className="w-3 h-3" />
                          </button>
                        )}
                        <button
                          onClick={async () => {
                            await api.setPinned(item.id, !item.is_pinned);
                            refresh();
                          }}
                          className={`p-1 rounded hover:bg-zinc-700 ${
                            item.is_pinned
                              ? "text-amber-400"
                              : "text-zinc-400 hover:text-amber-300"
                          }`}
                          title={item.is_pinned ? "Unpin (synced)" : "Pin (synced)"}
                        >
                          <Pin className="w-3 h-3" />
                        </button>
                        <button
                          onClick={async () => {
                            await api.deleteItem(item.id);
                            refresh();
                            showToast("Deleted item", item.id);
                          }}
                          className="p-1 rounded hover:bg-zinc-700 text-zinc-400 hover:text-rose-400"
                          title={
                            status?.local_only_delete
                              ? "Delete locally only (Undo available)"
                              : "Delete across all Circle devices (Undo available)"
                          }
                        >
                          <Trash2 className="w-3 h-3" />
                        </button>
                      </div>
                    </div>
                  </div>
                );
              })
            )}
          </div>

          <footer className="px-5 py-2 border-t border-zinc-800/70 bg-zinc-900/60 flex items-center justify-between text-[11px] text-zinc-500 shrink-0">
            <span>
              Click: Copy · Double-Click / Enter: Auto-Paste · Drag Card Out · Shift: Plain Text · Ctrl/Cmd+Click: Multi-Select
            </span>
            <span className="font-mono text-zinc-400">{status?.hotkey ?? "Ctrl+Shift+V"}</span>
          </footer>
        </div>
      )}

      {/* TAB 2: DIRECT UNLIMITED-SIZE FILE TRANSFER (SendAnywhere / LocalSend Style) */}
      {tab === "send" && (
        <div className="flex-1 overflow-y-auto px-5 py-4 space-y-4">
          {/* Step 1: Pick Online Circle Device(s) */}
          <div className="p-4 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-3">
            <div className="flex items-center justify-between">
              <div>
                <h2 className="text-xs font-semibold text-zinc-100">
                  Direct File &amp; Folder Transfer (Unlimited Size · E2EE)
                </h2>
                <p className="text-[11px] text-zinc-400 mt-0.5">
                  Stream any file or folder (from KB to 100+ GB) directly between connected Circle devices over LAN, Tailscale, or P2P iroh with BLAKE3 integrity verification.
                </p>
              </div>
              {onlinePeers.length > 1 && (
                <button
                  onClick={() =>
                    setSelectedPeerIds(
                      selectedPeerIds.length === onlinePeers.length
                        ? []
                        : onlinePeers.map((p) => p.device_id),
                    )
                  }
                  className="text-[11px] px-2.5 py-1 rounded-lg bg-zinc-800 hover:bg-zinc-700 text-zinc-200 shrink-0"
                >
                  {selectedPeerIds.length === onlinePeers.length ? "Clear Selection" : "Select All Online"}
                </button>
              )}
            </div>

            {onlinePeers.length === 0 ? (
              <div className="p-4 rounded-xl bg-zinc-950/70 border border-zinc-800 text-center space-y-2">
                <Wifi className="w-5 h-5 text-zinc-500 mx-auto" />
                <div className="text-xs text-zinc-300 font-medium">
                  No Circle devices online right now
                </div>
                <p className="text-[11px] text-zinc-500">
                  Open UniSync on your other paired device (or pair one in the Circle tab) to send files directly.
                </p>
                <button
                  onClick={() => setTab("devices")}
                  className="px-3 py-1.5 rounded-lg bg-indigo-500 hover:bg-indigo-400 text-white text-xs font-medium"
                >
                  Open Circle &amp; Pairing
                </button>
              </div>
            ) : (
              <div className="grid grid-cols-2 gap-2.5">
                {onlinePeers.map((peer) => {
                  const badge = tierBadge(peer.transport_tier);
                  const chosen =
                    selectedPeerIds.includes(peer.device_id) ||
                    (selectedPeerIds.length === 0 && onlinePeers.length === 1);
                  return (
                    <button
                      key={peer.device_id}
                      onClick={() => toggleSendRecipient(peer.device_id)}
                      className={`p-3 rounded-xl border text-left transition flex items-center justify-between gap-2 ${
                        chosen
                          ? "bg-indigo-500/20 border-indigo-400 text-white"
                          : "bg-zinc-950/70 border-zinc-800 text-zinc-300 hover:bg-zinc-800/70"
                      }`}
                    >
                      <div className="flex items-center gap-2.5 min-w-0">
                        {peer.platform === "Android" || peer.platform === "iOS" ? (
                          <Smartphone className="w-4 h-4 text-indigo-300 shrink-0" />
                        ) : (
                          <Laptop className="w-4 h-4 text-indigo-300 shrink-0" />
                        )}
                        <div className="min-w-0">
                          <div className="text-xs font-semibold truncate">{peer.device_name}</div>
                          <div className="text-[10px] text-zinc-400">{peer.platform}</div>
                        </div>
                      </div>
                      <div className="flex items-center gap-1.5 shrink-0">
                        <span className={`text-[10px] px-1.5 py-0.5 rounded border ${badge.cls}`}>
                          {badge.label}
                        </span>
                        {chosen && <Check className="w-3.5 h-3.5 text-indigo-300" />}
                      </div>
                    </button>
                  );
                })}
              </div>
            )}

            {/* Step 2: Drop Zone + Native OS Pickers */}
            <div className="p-4 rounded-xl bg-zinc-950/80 border border-dashed border-zinc-700 space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="text-xs text-zinc-300">
                  Drag &amp; drop any files or folders into this window, or choose below:
                </div>
                <div className="flex items-center gap-2">
                  <button
                    onClick={() => pickFilesToSend(false)}
                    className="px-3 py-1.5 rounded-lg bg-zinc-800 hover:bg-zinc-700 text-zinc-100 text-xs font-medium flex items-center gap-1.5"
                  >
                    <FileIcon className="w-3.5 h-3.5 text-amber-400" />
                    Choose Files…
                  </button>
                  <button
                    onClick={() => pickFilesToSend(true)}
                    className="px-3 py-1.5 rounded-lg bg-zinc-800 hover:bg-zinc-700 text-zinc-100 text-xs font-medium flex items-center gap-1.5"
                  >
                    <Folder className="w-3.5 h-3.5 text-sky-400" />
                    Choose Folder…
                  </button>
                </div>
              </div>

              {queuedSendPaths.length > 0 && (
                <div className="space-y-1 max-h-36 overflow-y-auto">
                  {queuedSendPaths.map((p) => {
                    const name = p.split(/[\\/]/).pop() || p;
                    return (
                      <div
                        key={p}
                        className="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg bg-zinc-900 border border-zinc-800 text-xs"
                      >
                        <span className="truncate font-mono text-[11px] text-zinc-200" title={p}>
                          {name}
                        </span>
                        <button
                          onClick={() =>
                            setQueuedSendPaths((prev) => prev.filter((x) => x !== p))
                          }
                          className="text-zinc-500 hover:text-rose-400"
                        >
                          <X className="w-3.5 h-3.5" />
                        </button>
                      </div>
                    );
                  })}
                </div>
              )}

              <div className="flex items-center gap-2">
                <input
                  value={sendNote}
                  onChange={(e) => setSendNote(e.target.value)}
                  placeholder="Optional note (e.g. Raw 4K footage)"
                  className="flex-1 px-3 py-2 rounded-lg bg-zinc-900 border border-zinc-800 text-xs outline-none focus:border-indigo-500"
                />
                <button
                  disabled={sendingFiles || onlinePeers.length === 0 || queuedSendPaths.length === 0}
                  onClick={handleSendQueuedFiles}
                  className="px-4 py-2 rounded-lg bg-indigo-500 hover:bg-indigo-400 disabled:opacity-40 disabled:cursor-not-allowed text-white text-xs font-semibold flex items-center gap-1.5 transition"
                >
                  <Send className="w-3.5 h-3.5" />
                  {sendingFiles ? "Starting…" : `Send (${queuedSendPaths.length})`}
                </button>
              </div>
            </div>
          </div>

          {/* Active & Recent Transfers Queue */}
          <div className="p-4 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-3">
            <div className="flex items-center justify-between">
              <h3 className="text-xs font-semibold text-zinc-100">
                Transfers ({transfers.length})
              </h3>
              <div className="flex items-center gap-2">
                {status?.download_dir && (
                  <button
                    onClick={() => api.openPath(status.download_dir)}
                    className="text-[11px] text-zinc-400 hover:text-zinc-200 flex items-center gap-1"
                    title={status.download_dir}
                  >
                    <FolderOpen className="w-3.5 h-3.5" />
                    Open Downloads Folder
                  </button>
                )}
                {transfers.some(
                  (t) =>
                    t.status === "completed" ||
                    t.status === "cancelled" ||
                    t.status === "declined" ||
                    t.status === "failed",
                ) && (
                  <button
                    onClick={async () => {
                      await api.clearFinishedTransfers();
                      refresh();
                    }}
                    className="text-[11px] px-2 py-0.5 rounded bg-zinc-800 hover:bg-zinc-700 text-zinc-300"
                  >
                    Clear Finished
                  </button>
                )}
              </div>
            </div>

            {transfers.length === 0 ? (
              <p className="text-xs text-zinc-500 py-4 text-center">
                No transfers yet. Select a device and pick or drop any file/folder above.
              </p>
            ) : (
              <div className="space-y-2.5">
                {transfers.map((tx) => {
                  const pct =
                    tx.total_bytes > 0
                      ? Math.min(100, Math.round((tx.transferred_bytes / tx.total_bytes) * 100))
                      : tx.status === "completed"
                        ? 100
                        : 0;
                  return (
                    <div
                      key={tx.transfer_id}
                      className="p-3 rounded-xl bg-zinc-950/80 border border-zinc-800 space-y-2"
                    >
                      <div className="flex items-center justify-between gap-2">
                        <div className="flex items-center gap-2 min-w-0">
                          {tx.direction === "outgoing" ? (
                            <ArrowUpFromLine className="w-4 h-4 text-indigo-400 shrink-0" />
                          ) : (
                            <ArrowDownToLine className="w-4 h-4 text-emerald-400 shrink-0" />
                          )}
                          <div className="min-w-0">
                            <div className="text-xs font-medium text-zinc-100 truncate">
                              {tx.direction === "outgoing" ? "Sending to" : "Receiving from"}{" "}
                              <span className="text-indigo-300">{tx.peer_device_name}</span>
                              {" · "}
                              {tx.total_files} file(s) · {formatSize(tx.total_bytes)}
                            </div>
                            <div className="text-[11px] text-zinc-400 truncate">
                              {tx.current_file
                                ? `Streaming: ${tx.current_file}`
                                : tx.note ||
                                  tx.entries
                                    .filter((e) => !e.is_dir)
                                    .slice(0, 3)
                                    .map((e) => e.relative_path)
                                    .join(", ")}
                            </div>
                          </div>
                        </div>

                        <div className="flex items-center gap-1.5 shrink-0">
                          <span
                            className={`text-[10px] px-2 py-0.5 rounded-full uppercase font-semibold ${
                              tx.status === "completed"
                                ? "bg-emerald-500/20 text-emerald-300"
                                : tx.status === "transferring"
                                  ? "bg-indigo-500/20 text-indigo-200"
                                  : tx.status === "offered"
                                    ? "bg-amber-500/20 text-amber-200"
                                    : "bg-rose-500/20 text-rose-300"
                            }`}
                          >
                            {tx.status}
                          </span>
                          {(tx.status === "offered" || tx.status === "transferring") && (
                            <button
                              onClick={() => api.cancelTransfer(tx.transfer_id, "Cancelled by user")}
                              className="text-[11px] px-2 py-0.5 rounded bg-zinc-800 hover:bg-rose-500/30 text-zinc-300 hover:text-rose-200"
                            >
                              Cancel
                            </button>
                          )}
                        </div>
                      </div>

                      {/* Progress Bar */}
                      {(tx.status === "transferring" || tx.status === "completed") && (
                        <div className="space-y-1">
                          <div className="w-full h-1.5 rounded-full bg-zinc-800 overflow-hidden">
                            <div
                              className={`h-full transition-all duration-150 ${
                                tx.status === "completed" ? "bg-emerald-400" : "bg-indigo-500"
                              }`}
                              style={{ width: `${pct}%` }}
                            />
                          </div>
                          <div className="flex items-center justify-between text-[10px] text-zinc-400 font-mono">
                            <span>
                              {formatSize(tx.transferred_bytes)} / {formatSize(tx.total_bytes)} ({pct}%)
                              {" · "}
                              {tx.completed_files}/{tx.total_files} files
                            </span>
                            <span>
                              {tx.status === "transferring"
                                ? `${formatSpeed(tx.bytes_per_sec)} ${formatEta(tx.eta_secs)}`
                                : "BLAKE3 verified ✓"}
                            </span>
                          </div>
                        </div>
                      )}

                      {tx.error && (
                        <div className="text-[11px] text-rose-300">{tx.error}</div>
                      )}

                      {tx.status === "completed" &&
                        tx.direction === "incoming" &&
                        tx.saved_paths.length > 0 && (
                          <div className="flex items-center gap-2 pt-1">
                            <button
                              onClick={() => api.openPath(tx.saved_paths[0])}
                              className="text-[11px] px-2.5 py-1 rounded-lg bg-zinc-800 hover:bg-zinc-700 text-zinc-100 flex items-center gap-1"
                            >
                              <ExternalLink className="w-3 h-3" /> Open File
                            </button>
                            <button
                              onClick={() => api.revealPath(tx.saved_paths[0])}
                              className="text-[11px] px-2.5 py-1 rounded-lg bg-zinc-800 hover:bg-zinc-700 text-zinc-100 flex items-center gap-1"
                            >
                              <FolderOpen className="w-3 h-3" /> Show in Folder
                            </button>
                          </div>
                        )}
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      )}

      {/* TAB 3: SIGNED DEVICE CIRCLE & SPAKE2 PAIRING */}
      {tab === "devices" && (
        <div className="flex-1 overflow-y-auto px-5 py-4 space-y-4">
          <div className="p-3.5 rounded-xl bg-zinc-900/80 border border-zinc-800">
            <div className="flex items-center justify-between mb-2">
              <div>
                <h2 className="text-xs font-semibold text-zinc-100">Signed Device Circle</h2>
                <p className="text-[11px] text-zinc-400">
                  Pair a new device once via SPAKE2 PIN or QR — it joins your encrypted circle automatically.
                </p>
              </div>
              <span className="text-[10px] font-mono px-2 py-0.5 rounded bg-zinc-800 text-zinc-300">
                Epoch #{status?.circle_epoch ?? 0}
              </span>
            </div>

            <div className="space-y-1.5 mt-3">
              {(status?.peers ?? []).map((peer) => {
                const badge = tierBadge(peer.transport_tier);
                return (
                  <div
                    key={peer.device_id}
                    className="flex items-center justify-between px-2.5 py-2 rounded-lg bg-zinc-950/70 border border-zinc-800/80"
                  >
                    <div className="flex items-center gap-2.5 min-w-0">
                      {peer.platform === "Android" || peer.platform === "iOS" ? (
                        <Smartphone className="w-4 h-4 text-zinc-400 shrink-0" />
                      ) : (
                        <Laptop className="w-4 h-4 text-zinc-400 shrink-0" />
                      )}
                      <div className="min-w-0">
                        <div className="text-xs font-medium text-zinc-100 flex items-center gap-1.5">
                          <span className="truncate">{peer.device_name}</span>
                          {peer.is_self && (
                            <span className="text-[10px] px-1.5 py-0.2 rounded bg-indigo-500/20 text-indigo-300">
                              This device
                            </span>
                          )}
                        </div>
                        <div className="text-[10px] text-zinc-500 font-mono truncate">
                          {peer.platform} · {peer.device_id.slice(0, 12)}
                        </div>
                      </div>
                    </div>

                    <div className="flex items-center gap-2 shrink-0">
                      {!peer.is_self && (
                        <>
                          <span className={`text-[10px] px-1.5 py-0.5 rounded border ${badge.cls}`}>
                            {badge.label}
                          </span>
                          {peer.connected && (
                            <button
                              onClick={() => {
                                setSelectedPeerIds([peer.device_id]);
                                setTab("send");
                              }}
                              className="text-[10px] px-2 py-0.5 rounded bg-indigo-500/20 text-indigo-200 hover:bg-indigo-500/30 border border-indigo-500/30 flex items-center gap-1"
                            >
                              <Send className="w-2.5 h-2.5" /> Send File
                            </button>
                          )}
                          <button
                            onClick={async () => {
                              await api.revokeDevice(peer.device_id, "user revoked");
                              showToast(`Revoked ${peer.device_name} & rotated circle key`);
                              refresh();
                            }}
                            className="text-[10px] px-2 py-0.5 rounded bg-rose-500/15 text-rose-300 hover:bg-rose-500/25 border border-rose-500/30"
                          >
                            Revoke
                          </button>
                        </>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>

          {/* Add a Device: Display PIN or QR Code */}
          <div className="p-3.5 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2.5">
            <div className="flex items-center justify-between">
              <h3 className="text-xs font-semibold text-zinc-100">Add a New Device (Acceptor)</h3>
              <div className="flex items-center gap-1.5">
                <button
                  onClick={async () => {
                    const o = await api.startPairingAcceptor("Pin6");
                    setOffer(o);
                  }}
                  className="px-2.5 py-1 rounded-lg bg-indigo-500 hover:bg-indigo-400 text-white text-[11px] font-medium flex items-center gap-1"
                >
                  <Plus className="w-3 h-3" /> 6-Digit PIN
                </button>
                <button
                  onClick={async () => {
                    const o = await api.startPairingAcceptor("QrSecret");
                    setOffer(o);
                  }}
                  className="px-2.5 py-1 rounded-lg bg-zinc-800 hover:bg-zinc-700 text-zinc-100 text-[11px] font-medium flex items-center gap-1 border border-zinc-700"
                >
                  <QrCode className="w-3 h-3" /> Show QR
                </button>
              </div>
            </div>

            {offer && (
              <div className="p-3 rounded-lg bg-zinc-950 border border-indigo-500/30 flex flex-col items-center gap-2">
                {offer.pin6 && (
                  <>
                    <div className="text-2xl font-mono tracking-[0.35em] font-bold text-indigo-300">
                      {offer.pin6}
                    </div>
                    <div className="text-[11px] text-zinc-400 font-mono text-center break-all">
                      LAN/VPN: {offer.listen_addr}
                    </div>
                    {status?.iroh_node_id && (
                      <button
                        onClick={() => {
                          navigator.clipboard.writeText(status.iroh_node_id!);
                          showToast("Copied iroh NodeId");
                        }}
                        className="text-[11px] text-indigo-300 hover:underline font-mono max-w-full truncate"
                      >
                        Copy iroh P2P ID: {status.iroh_node_id.slice(0, 20)}…
                      </button>
                    )}
                  </>
                )}
                {qrDataUrl && (
                  <img
                    src={qrDataUrl}
                    alt="UniSync Pairing QR"
                    className="rounded-lg bg-white p-1.5"
                  />
                )}
                {offer.qr_uri && (
                  <div className="flex flex-col items-center gap-1">
                    <button
                      onClick={() => {
                        navigator.clipboard.writeText(offer.qr_uri!);
                        showToast("Copied QR pairing URI");
                      }}
                      className="px-3 py-1 rounded-lg bg-indigo-500/20 text-indigo-200 hover:bg-indigo-500/30 text-xs font-medium"
                    >
                      Copy QR Pairing URI
                    </button>
                    <span className="text-[10px] text-zinc-500">
                      Works over LAN, Tailscale, or Tier 3 iroh P2P through firewalls automatically
                    </span>
                  </div>
                )}
              </div>
            )}
          </div>

          {/* Join an Existing Circle (Initiator) */}
          <div className="p-3.5 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2.5">
            <h3 className="text-xs font-semibold text-zinc-100">Join Another Device&apos;s Circle</h3>

            {discovered.length > 0 && (
              <div className="space-y-1">
                <div className="text-[10px] text-zinc-400 uppercase tracking-wider">
                  Nearby Discovered on LAN
                </div>
                {discovered.map((d) => (
                  <button
                    key={d.device_id}
                    onClick={() => setJoinAddr(d.addr)}
                    className="w-full text-left px-2.5 py-1.5 rounded-lg bg-zinc-950/70 hover:bg-zinc-800 border border-zinc-800 flex items-center justify-between gap-2 text-xs"
                  >
                    <span className="truncate">
                      {d.device_name} <span className="text-zinc-500">({d.platform})</span>
                    </span>
                    <span className="flex items-center gap-1.5 shrink-0">
                      {d.iroh_node_id && (
                        <span className="text-[10px] px-1.5 py-0.2 rounded bg-violet-500/15 text-violet-300 border border-violet-500/25">
                          P2P
                        </span>
                      )}
                      <span className="font-mono text-[10px] text-emerald-300">{d.addr}</span>
                    </span>
                  </button>
                ))}
              </div>
            )}

            <div className="grid grid-cols-2 gap-2">
              <input
                value={joinAddr}
                onChange={(e) => setJoinAddr(e.target.value)}
                placeholder="Host:Port or iroh NodeId"
                className="px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 text-xs outline-none focus:border-indigo-500"
              />
              <input
                value={joinPin}
                onChange={(e) => setJoinPin(e.target.value)}
                placeholder="6-digit SPAKE2 PIN"
                className="px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 text-xs font-mono outline-none focus:border-indigo-500"
              />
            </div>
            <button
              onClick={async () => {
                try {
                  const name = await api.pairWithPin(joinAddr.trim(), joinPin.trim());
                  showToast(`Paired with ${name}!`);
                  setJoinPin("");
                  refresh();
                } catch (e) {
                  showToast(`Pairing failed: ${String(e)}`);
                }
              }}
              className="w-full py-1.5 rounded-lg bg-indigo-500 hover:bg-indigo-400 text-white text-xs font-medium"
            >
              Pair with PIN
            </button>

            <div className="flex gap-2 pt-1">
              <input
                value={joinQrUri}
                onChange={(e) => setJoinQrUri(e.target.value)}
                placeholder="Or paste unisync://pair/v1/... URI"
                className="flex-1 px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 text-xs font-mono outline-none focus:border-indigo-500"
              />
              <button
                onClick={async () => {
                  try {
                    const name = await api.pairWithQrUri(joinQrUri.trim());
                    showToast(`Joined ${name}'s circle!`);
                    setJoinQrUri("");
                    refresh();
                  } catch (e) {
                    showToast(`QR join failed: ${String(e)}`);
                  }
                }}
                className="px-3 py-1.5 rounded-lg bg-zinc-800 hover:bg-zinc-700 text-xs font-medium"
              >
                Join QR
              </button>
            </div>
          </div>
        </div>
      )}

      {/* TAB 4: SETTINGS (Sparkle Updates, File Transfer, General, Plugins, MCP, Privacy, Relay, Backup) */}
      {tab === "settings" && status && (
        <div className="flex-1 overflow-y-auto px-5 py-4 space-y-3.5 text-xs">
          {/* Software Updates (Sparkle 2 / Sparkle Appcast Ed25519) */}
          <div className="p-3.5 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <div>
                <div className="font-semibold text-zinc-100 flex items-center gap-1.5">
                  <RefreshCw className="w-3.5 h-3.5 text-indigo-400" />
                  Software Updates (Sparkle)
                </div>
                <div className="text-[11px] text-zinc-400 mt-0.5">
                  Current version <span className="font-mono text-zinc-200">v{status.app_version}</span> ·{" "}
                  {status.sparkle_backend}
                </div>
              </div>
              <button
                disabled={checkingUpdate}
                onClick={() => handleCheckUpdates(true)}
                className="px-3 py-1.5 rounded-lg bg-indigo-500 hover:bg-indigo-400 disabled:opacity-50 text-white font-medium flex items-center gap-1.5 shrink-0"
              >
                <RefreshCw className={`w-3.5 h-3.5 ${checkingUpdate ? "animate-spin" : ""}`} />
                {checkingUpdate ? "Checking…" : "Check for Updates"}
              </button>
            </div>

            {updateInfo && (
              <div className="p-3 rounded-lg bg-zinc-950 border border-zinc-800 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="font-medium text-zinc-100">
                    {updateInfo.update_available
                      ? `Update Ready: v${updateInfo.latest_version}`
                      : `Up to date (v${updateInfo.current_version})`}
                  </span>
                  <span className="text-[10px] font-mono text-emerald-300">
                    {updateInfo.signature_verification_ready
                      ? "Ed25519 Key Pinned ✓"
                      : "Dev Build (Unsigned)"}
                  </span>
                </div>
                {updateInfo.release_notes && (
                  <p className="text-[11px] text-zinc-400 whitespace-pre-wrap">
                    {updateInfo.release_notes.replace(/<[^>]+>/g, " ").trim()}
                  </p>
                )}
                {updateInfo.update_available && (
                  <div className="flex items-center gap-2 pt-1">
                    <button
                      disabled={installingUpdate}
                      onClick={handleInstallUpdate}
                      className="px-3 py-1.5 rounded-lg bg-emerald-500 hover:bg-emerald-400 text-zinc-950 font-semibold flex items-center gap-1.5"
                    >
                      <Download className="w-3.5 h-3.5" />
                      {installingUpdate
                        ? "Downloading & Verifying…"
                        : `Download & Install v${updateInfo.latest_version}`}
                    </button>
                    {updateInfo.download_size_bytes ? (
                      <span className="text-[10px] text-zinc-500 font-mono">
                        {formatSize(updateInfo.download_size_bytes)}
                      </span>
                    ) : null}
                  </div>
                )}
                {updateProgress && (
                  <div className="space-y-1">
                    <div className="w-full h-1.5 rounded-full bg-zinc-800 overflow-hidden">
                      <div
                        className="h-full bg-indigo-400 transition-all"
                        style={{
                          width: `${
                            updateProgress.total_bytes > 0
                              ? Math.min(
                                  100,
                                  Math.round(
                                    (updateProgress.downloaded_bytes / updateProgress.total_bytes) *
                                      100,
                                  ),
                                )
                              : 50
                          }%`,
                        }}
                      />
                    </div>
                    <div className="text-[10px] text-zinc-400 font-mono">
                      {updateProgress.stage} · {formatSize(updateProgress.downloaded_bytes)}
                      {updateProgress.total_bytes > 0
                        ? ` / ${formatSize(updateProgress.total_bytes)}`
                        : ""}
                    </div>
                  </div>
                )}
              </div>
            )}

            <label className="flex items-center justify-between cursor-pointer pt-1">
              <div>
                <div className="font-medium text-zinc-200">Check for updates automatically</div>
                <div className="text-[10px] text-zinc-400">
                  Verifies Sparkle 2.0 Appcast Ed25519 signatures before installing anything
                </div>
              </div>
              <input
                type="checkbox"
                checked={status.auto_check_updates}
                onChange={async (e) => {
                  await api.setUpdatePrefs(e.target.checked, updateFeedDraft);
                  refresh();
                }}
                className="accent-indigo-500"
              />
            </label>

            <div className="flex gap-2">
              <input
                value={updateFeedDraft}
                onChange={(e) => setUpdateFeedDraft(e.target.value)}
                placeholder="Sparkle Appcast URL (appcast.xml)"
                className="flex-1 px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 font-mono text-[11px] outline-none"
              />
              <button
                onClick={async () => {
                  await api.setUpdatePrefs(status.auto_check_updates, updateFeedDraft);
                  showToast("Sparkle feed URL saved");
                  refresh();
                }}
                className="px-3 py-1.5 rounded-lg bg-zinc-800 hover:bg-zinc-700"
              >
                Save Feed
              </button>
            </div>
          </div>

          {/* Direct File Transfer Settings */}
          <div className="p-3.5 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2.5">
            <div className="font-semibold text-zinc-100 flex items-center gap-1.5">
              <Send className="w-3.5 h-3.5 text-emerald-400" />
              Direct File Transfers (Any Size)
            </div>
            <label className="flex items-center justify-between cursor-pointer">
              <div>
                <div className="font-medium text-zinc-200">
                  Auto-accept files from trusted Circle devices (Quick Save)
                </div>
                <div className="text-[10px] text-zinc-400">
                  When on, files sent from your paired Circle devices save seamlessly to your folder below
                </div>
              </div>
              <input
                type="checkbox"
                checked={status.auto_accept_files}
                onChange={async (e) => {
                  await api.setTransferPrefs(e.target.checked, downloadDirDraft);
                  refresh();
                }}
                className="accent-indigo-500"
              />
            </label>
            <div className="flex gap-2">
              <input
                value={downloadDirDraft}
                onChange={(e) => setDownloadDirDraft(e.target.value)}
                placeholder="Download folder"
                className="flex-1 px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 font-mono text-[11px] outline-none"
              />
              <button
                onClick={async () => {
                  const chosen = await openDialog({
                    directory: true,
                    title: "Choose Default Received Files Folder",
                  });
                  if (typeof chosen === "string" && chosen) {
                    setDownloadDirDraft(chosen);
                    await api.setTransferPrefs(status.auto_accept_files, chosen);
                    showToast("Download folder updated");
                    refresh();
                  }
                }}
                className="px-3 py-1.5 rounded-lg bg-zinc-800 hover:bg-zinc-700 shrink-0"
              >
                Browse…
              </button>
            </div>
          </div>

          {/* Device Identity, Hotkey, Sync & Retention */}
          <div className="p-3.5 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-3">
            <div className="font-semibold text-zinc-100">General, Shortcuts &amp; Retention</div>

            <div className="grid grid-cols-2 gap-2.5">
              <div className="space-y-1">
                <label className="text-[11px] text-zinc-400">Device Name</label>
                <div className="flex gap-1.5">
                  <input
                    value={deviceNameDraft}
                    onChange={(e) => setDeviceNameDraft(e.target.value)}
                    className="flex-1 px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 text-xs outline-none"
                  />
                  <button
                    onClick={async () => {
                      await api.setDeviceName(deviceNameDraft);
                      showToast("Device name updated");
                      refresh();
                    }}
                    className="px-2.5 py-1.5 rounded-lg bg-zinc-800 hover:bg-zinc-700"
                  >
                    Save
                  </button>
                </div>
              </div>

              <div className="space-y-1">
                <label className="text-[11px] text-zinc-400">Global Window Hotkey</label>
                <div className="flex gap-1.5">
                  <input
                    value={hotkeyDraft}
                    onChange={(e) => setHotkeyDraft(e.target.value)}
                    className="flex-1 px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 font-mono text-[11px] outline-none"
                  />
                  <button
                    onClick={async () => {
                      try {
                        await api.setHotkey(hotkeyDraft);
                        showToast(`Hotkey set to ${hotkeyDraft}`);
                        refresh();
                      } catch (e) {
                        showToast(String(e));
                      }
                    }}
                    className="px-2.5 py-1.5 rounded-lg bg-zinc-800 hover:bg-zinc-700"
                  >
                    Apply
                  </button>
                </div>
              </div>
            </div>

            <label className="flex items-center justify-between cursor-pointer">
              <div>
                <div className="font-medium text-zinc-200">Local-only delete mode</div>
                <div className="text-[10px] text-zinc-400">
                  Off (default): deleting an item removes it across all paired devices (with 60s Undo)
                </div>
              </div>
              <input
                type="checkbox"
                checked={status.local_only_delete}
                onChange={async (e) => {
                  await api.setLocalOnlyDelete(e.target.checked);
                  refresh();
                }}
                className="accent-indigo-500"
              />
            </label>

            <label className="flex items-center justify-between cursor-pointer">
              <div>
                <div className="font-medium text-zinc-200">Fetch URL page title previews</div>
                <div className="text-[10px] text-zinc-400">
                  Fetches page &lt;title&gt; for copied links (capped at 64 KB, 3s timeout)
                </div>
              </div>
              <input
                type="checkbox"
                checked={status.url_previews_enabled}
                onChange={async (e) => {
                  await api.setUrlPreviewsEnabled(e.target.checked);
                  refresh();
                }}
                className="accent-indigo-500"
              />
            </label>

            <label className="flex items-center justify-between cursor-pointer">
              <div>
                <div className="font-medium text-zinc-200">Incoming clipboard sync alerts</div>
                <div className="text-[10px] text-zinc-400">
                  Shows a subtle toast when another Circle device syncs a new item
                </div>
              </div>
              <input
                type="checkbox"
                checked={status.incoming_sync_toasts}
                onChange={async (e) => {
                  await api.setIncomingSyncToasts(e.target.checked);
                  refresh();
                }}
                className="accent-indigo-500"
              />
            </label>

            <label className="flex items-center justify-between cursor-pointer">
              <div>
                <div className="font-medium text-zinc-200">Launch UniSync at login</div>
                <div className="text-[10px] text-zinc-400">
                  Starts minimized in system tray / menu bar
                </div>
              </div>
              <input
                type="checkbox"
                checked={status.autostart}
                onChange={async (e) => {
                  await api.setAutostart(e.target.checked);
                  refresh();
                }}
                className="accent-indigo-500"
              />
            </label>

            <div className="grid grid-cols-3 gap-2 items-end pt-1">
              <div>
                <label className="text-[10px] text-zinc-400">Media Retention (days)</label>
                <input
                  type="number"
                  min={1}
                  max={365}
                  value={mediaTtlDraft}
                  onChange={(e) => setMediaTtlDraft(e.target.value)}
                  className="w-full mt-1 px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 text-xs outline-none"
                />
              </div>
              <div>
                <label className="text-[10px] text-zinc-400">Untagged Cache Cap (MB)</label>
                <input
                  type="number"
                  min={128}
                  max={102400}
                  value={maxStorageDraft}
                  onChange={(e) => setMaxStorageDraft(e.target.value)}
                  className="w-full mt-1 px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 text-xs outline-none"
                />
              </div>
              <button
                onClick={async () => {
                  await api.setRetentionPolicy(
                    parseInt(mediaTtlDraft, 10) || 7,
                    parseInt(maxStorageDraft, 10) || 2048,
                  );
                  showToast("Retention policy saved (pinned & tagged items are never evicted)");
                  refresh();
                }}
                className="py-1.5 rounded-lg bg-zinc-800 hover:bg-zinc-700 font-medium"
              >
                Save Policy
              </button>
            </div>
          </div>

          {/* Authenticated MCP Server (AI Agent Integration) */}
          <div className="p-3.5 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2">
            <div className="flex items-center justify-between">
              <div className="font-semibold text-zinc-100 flex items-center gap-1.5">
                <Bot className="w-3.5 h-3.5 text-cyan-400" />
                Built-in Authenticated MCP Server
              </div>
              <button
                onClick={async () => {
                  try {
                    const updated = await api.setMcpEnabled(!status.mcp_running);
                    setStatus(updated);
                    showToast(
                      updated.mcp_running
                        ? `MCP listening on ${updated.mcp_addr}`
                        : "MCP server stopped",
                    );
                  } catch (e) {
                    showToast(`MCP error: ${String(e)}`);
                  }
                }}
                className={`px-3 py-1 rounded-lg font-medium ${
                  status.mcp_running
                    ? "bg-rose-500/20 text-rose-200 hover:bg-rose-500/30"
                    : "bg-indigo-500 hover:bg-indigo-400 text-white"
                }`}
              >
                {status.mcp_running ? "Stop MCP" : "Start MCP"}
              </button>
            </div>
            <p className="text-[10px] text-zinc-400">
              Loopback-only Streamable HTTP with mandatory 256-bit Bearer authentication (strictly more secure than CrossPaste&apos;s unauthenticated MCP).
            </p>
            {status.mcp_running && status.mcp_addr && status.mcp_token && (
              <div className="p-2.5 rounded-lg bg-zinc-950 border border-zinc-800 space-y-1.5 font-mono text-[11px]">
                <div className="text-emerald-300 truncate">Endpoint: {status.mcp_addr}</div>
                <div className="flex items-center gap-2">
                  <button
                    onClick={() => {
                      navigator.clipboard.writeText(status.mcp_token!);
                      showToast("Copied MCP Bearer Token");
                    }}
                    className="px-2 py-1 rounded bg-zinc-800 hover:bg-zinc-700 text-zinc-200"
                  >
                    Copy Bearer Token
                  </button>
                  <button
                    onClick={() => {
                      const snippet = JSON.stringify(
                        {
                          mcpServers: {
                            unisync: {
                              url: status.mcp_addr,
                              headers: { Authorization: `Bearer ${status.mcp_token}` },
                            },
                          },
                        },
                        null,
                        2,
                      );
                      navigator.clipboard.writeText(snippet);
                      showToast("Copied MCP JSON config");
                    }}
                    className="px-2 py-1 rounded bg-zinc-800 hover:bg-zinc-700 text-zinc-200"
                  >
                    Copy Client JSON
                  </button>
                </div>
              </div>
            )}
          </div>

          {/* External Script Plugins (Version-Pinned Approval Gate) */}
          <div className="p-3.5 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2">
            <div className="font-semibold text-zinc-100 flex items-center gap-1.5">
              <Plug className="w-3.5 h-3.5 text-violet-400" />
              External Script Plugins ({plugins.length})
            </div>
            <p className="text-[10px] text-zinc-400">
              Drop manifest.json plugins into your UniSync plugins folder. Plugins require explicit approval and auto-revoke on version changes.
            </p>
            {plugins.length === 0 ? (
              <div className="text-[11px] text-zinc-500">No external plugins discovered yet.</div>
            ) : (
              <div className="space-y-1.5">
                {plugins.map((pl) => (
                  <div
                    key={pl.id}
                    className="flex items-center justify-between gap-2 p-2.5 rounded-lg bg-zinc-950 border border-zinc-800"
                  >
                    <div className="min-w-0">
                      <div className="font-medium text-zinc-200">
                        {pl.name} <span className="text-[10px] text-zinc-500">v{pl.version}</span>
                      </div>
                      <div className="text-[10px] text-zinc-400 truncate">{pl.description}</div>
                    </div>
                    {pl.approved ? (
                      <button
                        onClick={async () => {
                          await api.revokePlugin(pl.id);
                          refresh();
                        }}
                        className="px-2.5 py-1 rounded-lg bg-rose-500/20 text-rose-200 hover:bg-rose-500/30 shrink-0"
                      >
                        Disable
                      </button>
                    ) : (
                      <button
                        onClick={async () => {
                          await api.approvePlugin(pl.id, pl.version);
                          showToast(`Approved ${pl.name} v${pl.version}`);
                          refresh();
                        }}
                        className="px-2.5 py-1 rounded-lg bg-emerald-500/20 text-emerald-200 hover:bg-emerald-500/30 shrink-0"
                      >
                        {pl.needs_reapproval ? "Re-Approve" : "Approve"}
                      </button>
                    )}
                  </div>
                ))}
              </div>
            )}
          </div>

          {/* Per-App Exclusion Blocklist */}
          <div className="p-3.5 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2">
            <div className="font-semibold text-zinc-100">Excluded Apps (Privacy Blocklist)</div>
            <p className="text-[10px] text-zinc-400">
              Password managers advertising concealed/sensitive formats are already blocked automatically.
            </p>
            <div className="flex gap-1.5">
              <input
                value={excludedAppInput}
                onChange={(e) => setExcludedAppInput(e.target.value)}
                placeholder="App name substring (e.g. 1Password, KeePass)"
                className="flex-1 px-2.5 py-1 rounded-lg bg-zinc-950 border border-zinc-800 outline-none"
              />
              <button
                onClick={async () => {
                  const val = excludedAppInput.trim();
                  if (!val) return;
                  await api.setExcludedApps([...status.excluded_apps, val]);
                  setExcludedAppInput("");
                  refresh();
                }}
                className="px-2.5 py-1 rounded-lg bg-zinc-800 hover:bg-zinc-700"
              >
                Add
              </button>
            </div>
            <div className="flex flex-wrap gap-1">
              {status.excluded_apps.map((app) => (
                <span
                  key={app}
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded bg-zinc-800 text-zinc-200"
                >
                  {app}
                  <button
                    onClick={async () => {
                      await api.setExcludedApps(status.excluded_apps.filter((x) => x !== app));
                      refresh();
                    }}
                  >
                    <X className="w-2.5 h-2.5" />
                  </button>
                </span>
              ))}
            </div>
          </div>

          {/* Optional Tier 4 Self-Hosted Offline Relay */}
          <div className="p-3.5 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2">
            <div className="font-semibold text-zinc-100 flex items-center gap-1.5">
              <HardDrive className="w-3.5 h-3.5 text-amber-400" />
              Optional Zero-Knowledge Offline Relay (Tier 4)
            </div>
            <p className="text-[10px] text-zinc-400">
              Point to your own free Cloudflare Worker or Docker relay for async sync while devices sleep.
            </p>
            <input
              value={relayUrlDraft}
              onChange={(e) => setRelayUrlDraft(e.target.value)}
              placeholder="https://unisync-relay.your-subdomain.workers.dev"
              className="w-full px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 font-mono text-[11px] outline-none"
            />
            <input
              type="password"
              value={relayTokenDraft}
              onChange={(e) => setRelayTokenDraft(e.target.value)}
              placeholder="Optional relay bearer token"
              className="w-full px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 font-mono text-[11px] outline-none"
            />
            <button
              onClick={async () => {
                await api.configureRelay(
                  relayUrlDraft.trim() || null,
                  relayTokenDraft.trim() || null,
                );
                showToast("Offline relay updated");
                refresh();
              }}
              className="px-3 py-1 rounded-lg bg-indigo-500 hover:bg-indigo-400 text-white font-medium"
            >
              Save Relay
            </button>
          </div>

          {/* Encrypted Backup Export / Import (with Native OS File Picker!) */}
          <div className="p-3.5 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2">
            <div className="font-semibold text-zinc-100">
              Encrypted Backup (Argon2id + XChaCha20-Poly1305)
            </div>
            <input
              type="password"
              value={backupPass}
              onChange={(e) => setBackupPass(e.target.value)}
              placeholder="Encryption passphrase"
              className="w-full px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 text-[11px] outline-none"
            />
            <div className="flex gap-2">
              <button
                onClick={async () => {
                  try {
                    const target =
                      (await saveDialog({
                        defaultPath: "unisync-backup.unisync-backup",
                        filters: [{ name: "UniSync Backup", extensions: ["unisync-backup"] }],
                      })) || backupPath.trim();
                    if (!target) return;
                    setBackupPath(target);
                    await api.exportBackup(target, backupPass);
                    showToast("Encrypted backup exported!");
                  } catch (e) {
                    showToast(`Export error: ${String(e)}`);
                  }
                }}
                className="flex-1 py-1.5 rounded-lg bg-zinc-800 hover:bg-zinc-700 flex items-center justify-center gap-1.5"
              >
                <Download className="w-3.5 h-3.5" /> Export Backup…
              </button>
              <button
                onClick={async () => {
                  try {
                    const chosen = await openDialog({
                      multiple: false,
                      filters: [{ name: "UniSync Backup", extensions: ["unisync-backup"] }],
                    });
                    const target = typeof chosen === "string" ? chosen : backupPath.trim();
                    if (!target) return;
                    setBackupPath(target);
                    const n = await api.importBackup(target, backupPass);
                    showToast(`Imported ${n} encrypted items!`);
                    refresh();
                  } catch (e) {
                    showToast(`Import error: ${String(e)}`);
                  }
                }}
                className="flex-1 py-1.5 rounded-lg bg-zinc-800 hover:bg-zinc-700 flex items-center justify-center gap-1.5"
              >
                <Upload className="w-3.5 h-3.5" /> Import Backup…
              </button>
            </div>
          </div>

          <div className="text-[10px] text-zinc-500 font-mono space-y-0.5 px-1">
            <div>QUIC Listen: {status.quic_addr}</div>
            {status.iroh_node_id && <div className="truncate">iroh NodeId: {status.iroh_node_id}</div>}
          </div>
        </div>
      )}

      {/* Inline Editor (Text + HTML) + Synced Tags Modal (works on ALL item types) */}
      {editingItem && (
        <div className="absolute inset-0 bg-black/70 backdrop-blur-sm flex items-center justify-center p-4 z-50">
          <div className="w-full max-w-md bg-zinc-900 border border-zinc-700 rounded-xl p-4 space-y-3 shadow-2xl">
            <div className="flex items-center justify-between">
              <span className="text-xs font-semibold">Edit Item &amp; Synced Tags</span>
              <button onClick={() => setEditingItem(null)} className="text-zinc-400 hover:text-white">
                <X className="w-4 h-4" />
              </button>
            </div>
            {(editingItem.primary_type === "Text" ||
              editingItem.primary_type === "Html" ||
              editingItem.primary_type === "Url") && (
              <>
                <textarea
                  rows={4}
                  value={editDraft}
                  onChange={(e) => setEditDraft(e.target.value)}
                  className="w-full p-2.5 rounded-lg bg-zinc-950 border border-zinc-800 text-xs font-mono outline-none focus:border-indigo-500"
                />
                {editingItem.html_content !== null && (
                  <div className="space-y-1">
                    <div className="text-[10px] text-zinc-400">HTML Source</div>
                    <textarea
                      rows={3}
                      value={editHtmlDraft}
                      onChange={(e) => setEditHtmlDraft(e.target.value)}
                      className="w-full p-2.5 rounded-lg bg-zinc-950 border border-zinc-800 text-[11px] font-mono outline-none focus:border-indigo-500"
                    />
                  </div>
                )}
              </>
            )}
            <div className="flex items-center gap-2">
              <Tag className="w-3.5 h-3.5 text-zinc-400" />
              <input
                value={tagDraft}
                onChange={(e) => setTagDraft(e.target.value)}
                placeholder="Comma-separated tags (e.g. work, snippet)"
                className="flex-1 px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 text-xs outline-none"
              />
            </div>
            <div className="flex justify-end gap-2">
              <button
                onClick={() => setEditingItem(null)}
                className="px-3 py-1.5 rounded-lg bg-zinc-800 text-xs"
              >
                Cancel
              </button>
              <button
                onClick={async () => {
                  const tags = tagDraft
                    .split(",")
                    .map((s) => s.trim())
                    .filter(Boolean);
                  if (
                    editingItem.primary_type === "Text" ||
                    editingItem.primary_type === "Html" ||
                    editingItem.primary_type === "Url"
                  ) {
                    await api.editText(
                      editingItem.id,
                      editDraft,
                      editingItem.html_content !== null ? editHtmlDraft : null,
                    );
                  }
                  await api.setTags(editingItem.id, tags);
                  setEditingItem(null);
                  showToast("Updated & synced across circle");
                  refresh();
                }}
                className="px-3 py-1.5 rounded-lg bg-indigo-500 hover:bg-indigo-400 text-white text-xs font-medium flex items-center gap-1"
              >
                <Check className="w-3.5 h-3.5" /> Save
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Subtle Toast (with optional 60s Undo action on delete!) */}
      {toast && (
        <div className="absolute bottom-8 left-1/2 -translate-x-1/2 px-3.5 py-1.5 rounded-full bg-zinc-800 border border-zinc-700 text-xs text-zinc-100 shadow-lg z-50 flex items-center gap-2.5">
          <span>{toast.msg}</span>
          {toast.undoItemId && (
            <button
              onClick={async () => {
                const id = toast.undoItemId!;
                setToast(null);
                await api.restoreItem(id);
                showToast("Restored item across Circle");
                refresh();
              }}
              className="px-2 py-0.5 rounded-full bg-indigo-500 hover:bg-indigo-400 text-white font-semibold flex items-center gap-1"
            >
              <RotateCcw className="w-3 h-3" /> Undo
            </button>
          )}
        </div>
      )}
    </div>
  );
}
