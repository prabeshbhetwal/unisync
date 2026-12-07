import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import QRCode from "qrcode";
import {
  Check,
  Clipboard,
  Code2,
  Copy,
  Download,
  Edit3,
  File as FileIcon,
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
  Plus,
  QrCode,
  ScanText,
  Search,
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
  PairingOfferDto,
  PasteItemDto,
  PasteType,
  PickerLayout,
  StatusDto,
  TransportTier,
} from "./types";

type Tab = "history" | "devices" | "settings";

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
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
  const [query, setQuery] = useState("");
  const [typeFilter, setTypeFilter] = useState<PasteType | null>(null);
  const [pinnedOnly, setPinnedOnly] = useState(false);
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [multiSelected, setMultiSelected] = useState<string[]>([]);
  const [toast, setToast] = useState<string | null>(null);

  // Pairing UI state
  const [offer, setOffer] = useState<PairingOfferDto | null>(null);
  const [qrDataUrl, setQrDataUrl] = useState<string | null>(null);
  const [joinAddr, setJoinAddr] = useState("");
  const [joinPin, setJoinPin] = useState("");
  const [joinQrUri, setJoinQrUri] = useState("");

  // Inline editor & Tag modal
  const [editingItem, setEditingItem] = useState<PasteItemDto | null>(null);
  const [editDraft, setEditDraft] = useState("");
  const [tagDraft, setTagDraft] = useState("");

  // First-Run Setup drafts
  const [setupDeviceName, setSetupDeviceName] = useState("");
  const [setupCapture, setSetupCapture] = useState(true);
  const [setupAutostart, setSetupAutostart] = useState(false);

  // Settings drafts
  const [relayUrlDraft, setRelayUrlDraft] = useState("");
  const [relayTokenDraft, setRelayTokenDraft] = useState("");
  const [excludedAppInput, setExcludedAppInput] = useState("");
  const [backupPass, setBackupPass] = useState("");
  const [backupPath, setBackupPath] = useState("");

  const searchRef = useRef<HTMLInputElement>(null);

  const showToast = useCallback((msg: string) => {
    setToast(msg);
    setTimeout(() => setToast((cur) => (cur === msg ? null : cur)), 2800);
  }, []);

  const refresh = useCallback(async () => {
    try {
      const [st, list, disc] = await Promise.all([
        api.getStatus(),
        api.searchItems({
          query: query.trim() || undefined,
          pasteType: typeFilter,
          pinnedOnly,
          limit: 80,
        }),
        api.getDiscoveredPeers(),
      ]);
      setStatus(st);
      setItems(list);
      setDiscovered(disc);
      setRelayUrlDraft((prev) => (prev ? prev : st.relay_url ?? ""));
      setSetupDeviceName((prev) => (prev ? prev : st.device_name));
      setSelectedIndex((idx) => Math.min(idx, Math.max(0, list.length - 1)));
    } catch (err) {
      console.error("refresh error:", err);
    }
  }, [query, typeFilter, pinnedOnly]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  useEffect(() => {
    let unlisten1: (() => void) | undefined;
    let unlisten2: (() => void) | undefined;
    api.onEngineChanged(() => {
      refresh();
    }).then((u) => {
      unlisten1 = u;
    });
    api.onPickerShown(() => {
      setTab("history");
      setSelectedIndex(0);
      refresh();
      setTimeout(() => searchRef.current?.focus(), 30);
    }).then((u) => {
      unlisten2 = u;
    });
    return () => {
      unlisten1?.();
      unlisten2?.();
    };
  }, [refresh]);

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

  const layout: PickerLayout = status?.picker_layout ?? "compact_popover";
  const isStrip = layout === "bottom_strip" && tab === "history";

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

  // Keyboard navigation in history view (↑/↓ or ←/→, Enter, Shift+Enter, Cmd/Ctrl+1..9)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (editingItem) {
        if (e.key === "Escape") setEditingItem(null);
        return;
      }
      if (e.key === "Escape") {
        if (query) {
          setQuery("");
        } else if (multiSelected.length > 0) {
          setMultiSelected([]);
        }
        return;
      }
      if (tab !== "history") return;
      const targetTag = (e.target as HTMLElement | null)?.tagName;
      if (targetTag === "INPUT" || targetTag === "TEXTAREA") {
        if (e.key !== "ArrowDown" && e.key !== "ArrowUp" && e.key !== "Enter") {
          return;
        }
      }

      const nextKey = isStrip ? "ArrowRight" : "ArrowDown";
      const prevKey = isStrip ? "ArrowLeft" : "ArrowUp";

      if (e.key === nextKey) {
        e.preventDefault();
        setSelectedIndex((i) => Math.min(i + 1, Math.max(0, items.length - 1)));
      } else if (e.key === prevKey) {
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
  }, [tab, isStrip, items, selectedIndex, multiSelected, editingItem, handlePaste, query]);

  const connectedPeersCount = useMemo(
    () => (status?.peers ?? []).filter((p) => !p.is_self && p.connected).length,
    [status],
  );

  const toggleMultiSelect = (id: string) => {
    setMultiSelected((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  };

  // First-Run Onboarding Screen (pauses clipboard capture until user explicitly finishes setup)
  if (status && !status.setup_completed) {
    const finishSetup = async (openPairing: boolean) => {
      try {
        await api.completeSetup(
          setupDeviceName.trim() || status.device_name,
          setupCapture,
          setupAutostart,
        );
        if (openPairing) {
          setTab("devices");
        }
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
                100% free, open-source, end-to-end encrypted universal clipboard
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
              <li>Password managers & sensitive clipboard entries are automatically skipped.</li>
              <li>Unpaired devices on your network can never read or connect to your clipboard.</li>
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
                  connectedPeersCount > 0
                    ? "bg-sky-500/15 text-sky-300 border-sky-500/25"
                    : "bg-zinc-800/80 text-zinc-400 border-zinc-700"
                }`}
              >
                <Wifi className="w-2.5 h-2.5" />
                {connectedPeersCount} online
              </span>
            </>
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

      {/* TAB 1: CLIPBOARD HISTORY (Compact Vertical Popover Default OR Horizontal Bottom Strip) */}
      {tab === "history" && (
        <div className="flex-1 flex flex-col min-h-0">
          {/* Search + Type Filter Strip */}
          <div className="px-5 py-3 border-b border-zinc-800/70 flex flex-wrap items-center gap-2.5 shrink-0 bg-zinc-950">
            <div className="flex-1 min-w-[220px] flex items-center gap-2 bg-zinc-900/90 border border-zinc-800 rounded-lg px-3 py-2 focus-within:border-indigo-500/60">
              <Search className="w-4 h-4 text-zinc-500 shrink-0" />
              <input
                ref={searchRef}
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="Search encrypted clipboard (FTS5)…"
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
                    : "bg-zinc-900/70 text-zinc-400 border-zinc-800 hover:text-zinc-200"
                }`}
                title="Pinned only"
              >
                <Pin className="w-3 h-3" />
                Pinned
              </button>
            </div>
          </div>

          {multiSelected.length > 0 && (
            <div className="px-3 py-1.5 bg-indigo-500/15 border-b border-indigo-500/30 flex items-center justify-between text-xs">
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

          {/* Items list (standard desktop list OR horizontal bottom strip) */}
          <div
            className={`flex-1 min-h-0 px-5 py-3.5 gap-2.5 ${
              isStrip
                ? "flex flex-row overflow-x-auto overflow-y-hidden items-stretch"
                : "flex flex-col overflow-y-auto overflow-x-hidden"
            }`}
          >
            {items.length === 0 ? (
              <div className="flex-1 flex flex-col items-center justify-center text-center text-zinc-500 py-10">
                <Clipboard className="w-8 h-8 mb-2 opacity-40" />
                <p className="text-xs font-medium text-zinc-400">No clipboard items yet</p>
                <p className="text-[11px] mt-1">
                  Copy anything on Mac, Windows, or Android — it syncs here automatically.
                </p>
              </div>
            ) : (
              items.map((item, idx) => {
                const isSelected = idx === selectedIndex;
                const isMulti = multiSelected.includes(item.id);
                return (
                  <div
                    key={item.id}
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
                    className={`group rounded-xl border transition cursor-pointer flex flex-col justify-between ${
                      isStrip ? "w-72 shrink-0 p-3.5" : "w-full px-4 py-3"
                    } ${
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
                        {item.code_language && (
                          <span className="text-[10px] px-1.5 py-0.2 rounded bg-cyan-500/15 text-cyan-300 uppercase">
                            {item.code_language}
                          </span>
                        )}
                        {item.primary_type === "File" && (
                          <span className="text-[10px] px-1.5 py-0.2 rounded bg-amber-500/15 text-amber-300">
                            {item.blob_cached_locally ? "Cached" : "Lazy"} ·{" "}
                            {formatSize(item.total_size_bytes)}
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
                      ) : (
                        <p
                          className={`text-xs text-zinc-200 break-words whitespace-pre-wrap ${
                            isStrip ? "line-clamp-5" : "line-clamp-2"
                          } ${item.is_code_snippet ? "font-mono text-[11px] text-cyan-100" : ""}`}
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
                          <span
                            key={tag}
                            className="text-[10px] px-1.5 py-0.5 rounded bg-zinc-800 text-zinc-300"
                          >
                            #{tag}
                          </span>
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
                        {(item.primary_type === "Text" ||
                          item.primary_type === "Html" ||
                          item.primary_type === "Url") && (
                          <button
                            onClick={() => {
                              setEditingItem(item);
                              setEditDraft(item.preview_text);
                              setTagDraft(item.tags.join(", "));
                            }}
                            className="p-1 rounded hover:bg-zinc-700 text-zinc-400 hover:text-indigo-300"
                            title="Edit text / tags"
                          >
                            <Edit3 className="w-3 h-3" />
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
                          }}
                          className="p-1 rounded hover:bg-zinc-700 text-zinc-400 hover:text-rose-400"
                          title={
                            status?.local_only_delete
                              ? "Delete locally only"
                              : "Delete across all circle devices"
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

          {/* Bottom hint footer */}
          <footer className="px-5 py-2 border-t border-zinc-800/70 bg-zinc-900/60 flex items-center justify-between text-[11px] text-zinc-500 shrink-0">
            <span>Click: Copy · Double-Click / Enter: Auto-Paste · Shift: Plain Text · Ctrl/Cmd+Click: Multi-Select</span>
            <span className="font-mono text-zinc-400">{status?.hotkey ?? "Ctrl+Shift+V"}</span>
          </footer>
        </div>
      )}

      {/* TAB 2: SIGNED DEVICE CIRCLE & SPAKE2 PAIRING */}
      {tab === "devices" && (
        <div className="flex-1 overflow-y-auto px-5 py-4 space-y-4">
          <div className="p-3 rounded-xl bg-zinc-900/80 border border-zinc-800">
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
          <div className="p-3 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2.5">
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
                        title="Click to copy iroh NodeId (works across firewalls & NAT)"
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
          <div className="p-3 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2.5">
            <h3 className="text-xs font-semibold text-zinc-100">Join Another Device's Circle</h3>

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

      {/* TAB 3: SETTINGS (Layout Toggle, Privacy, Offline Relay, Encrypted Backup) */}
      {tab === "settings" && status && (
        <div className="flex-1 overflow-y-auto px-5 py-4 space-y-3.5 text-xs">
          {/* Window Layout Toggle */}
          <div className="p-3.5 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2.5">
            <div className="font-semibold text-zinc-100">Desktop Window Mode</div>
            <div className="grid grid-cols-2 gap-2.5">
              <button
                onClick={async () => {
                  await api.setPickerLayout("compact_popover");
                  refresh();
                }}
                className={`p-3 rounded-lg border text-left transition ${
                  status.picker_layout === "compact_popover"
                    ? "bg-indigo-500/20 border-indigo-400 text-indigo-100"
                    : "bg-zinc-950 border-zinc-800 text-zinc-400 hover:text-zinc-200"
                }`}
              >
                <div className="font-medium">Standard App Window</div>
                <div className="text-[11px] opacity-80 mt-0.5">
                  Default · Centered, movable, resizable native desktop window
                </div>
              </button>
              <button
                onClick={async () => {
                  await api.setPickerLayout("bottom_strip");
                  refresh();
                }}
                className={`p-3 rounded-lg border text-left transition ${
                  status.picker_layout === "bottom_strip"
                    ? "bg-indigo-500/20 border-indigo-400 text-indigo-100"
                    : "bg-zinc-950 border-zinc-800 text-zinc-400 hover:text-zinc-200"
                }`}
              >
                <div className="font-medium">Horizontal Bottom Strip</div>
                <div className="text-[11px] opacity-80 mt-0.5">
                  Full-width docked bottom bar (HiDPI logical scaling)
                </div>
              </button>
            </div>
          </div>

          {/* Sync & Behavior toggles */}
          <div className="p-3 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2.5">
            <label className="flex items-center justify-between cursor-pointer">
              <div>
                <div className="font-medium text-zinc-200">Local-only delete mode</div>
                <div className="text-[10px] text-zinc-400">
                  Off (default): deleting an item removes it across all paired devices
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
          </div>

          {/* Per-App Exclusion Blocklist */}
          <div className="p-3 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2">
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
          <div className="p-3 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2">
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

          {/* Encrypted Backup Export / Import */}
          <div className="p-3 rounded-xl bg-zinc-900/80 border border-zinc-800 space-y-2">
            <div className="font-semibold text-zinc-100">
              Encrypted Backup (Argon2id + XChaCha20-Poly1305)
            </div>
            <input
              value={backupPath}
              onChange={(e) => setBackupPath(e.target.value)}
              placeholder="Backup file path (e.g. C:\Users\...\backup.unisync-backup)"
              className="w-full px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 font-mono text-[11px] outline-none"
            />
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
                    await api.exportBackup(backupPath.trim(), backupPass);
                    showToast("Encrypted backup exported!");
                  } catch (e) {
                    showToast(`Export error: ${String(e)}`);
                  }
                }}
                className="flex-1 py-1.5 rounded-lg bg-zinc-800 hover:bg-zinc-700 flex items-center justify-center gap-1.5"
              >
                <Download className="w-3.5 h-3.5" /> Export
              </button>
              <button
                onClick={async () => {
                  try {
                    const n = await api.importBackup(backupPath.trim(), backupPass);
                    showToast(`Imported ${n} encrypted items!`);
                    refresh();
                  } catch (e) {
                    showToast(`Import error: ${String(e)}`);
                  }
                }}
                className="flex-1 py-1.5 rounded-lg bg-zinc-800 hover:bg-zinc-700 flex items-center justify-center gap-1.5"
              >
                <Upload className="w-3.5 h-3.5" /> Import
              </button>
            </div>
          </div>

          <div className="text-[10px] text-zinc-500 font-mono space-y-0.5 px-1">
            <div>QUIC Listen: {status.quic_addr}</div>
            {status.iroh_node_id && <div className="truncate">iroh NodeId: {status.iroh_node_id}</div>}
          </div>
        </div>
      )}

      {/* Inline Editor + Tags Modal */}
      {editingItem && (
        <div className="absolute inset-0 bg-black/70 backdrop-blur-sm flex items-center justify-center p-4 z-50">
          <div className="w-full max-w-md bg-zinc-900 border border-zinc-700 rounded-xl p-4 space-y-3 shadow-2xl">
            <div className="flex items-center justify-between">
              <span className="text-xs font-semibold">Edit Item & Synced Tags</span>
              <button onClick={() => setEditingItem(null)} className="text-zinc-400 hover:text-white">
                <X className="w-4 h-4" />
              </button>
            </div>
            <textarea
              rows={5}
              value={editDraft}
              onChange={(e) => setEditDraft(e.target.value)}
              className="w-full p-2.5 rounded-lg bg-zinc-950 border border-zinc-800 text-xs font-mono outline-none focus:border-indigo-500"
            />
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
                  await api.editText(editingItem.id, editDraft, null);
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

      {/* Subtle Toast */}
      {toast && (
        <div className="absolute bottom-8 left-1/2 -translate-x-1/2 px-3 py-1.5 rounded-full bg-zinc-800 border border-zinc-700 text-xs text-zinc-100 shadow-lg z-50">
          {toast}
        </div>
      )}
    </div>
  );
}
