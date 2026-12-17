import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
} from "react";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import {
  api,
  computeInitials,
  getClipSpaceOverride,
  screenItemsLocally,
  TEAM_ASSIGNMENT_SLOTS,
} from "./api";
import {
  AlertTriangleIcon,
  ArrowLeftIcon,
  CheckDoubleIcon,
  CheckIcon,
  ChevronDownIcon,
  ClockIcon,
  CloseCircleIcon,
  CloseIcon,
  CodeIcon,
  DocumentTextIcon,
  FileIcon,
  ImageIcon,
  LinkIcon,
  LockIcon,
  MinimizeIcon,
  PlatformIcon,
  PlusIcon,
  RefreshIcon,
  ScannerIcon,
  SearchIcon,
  ShieldCheckIcon,
  ShieldKeyholeIcon,
  ShieldWarningIcon,
  TeamDiamondMark,
  UsersGroupIcon,
} from "./icons";
import { resolveDeviceTintColor } from "./ShelfPopover";
import type {
  BlobAvailability,
  PasteItemDto,
  PeerDto,
  ShieldFindingDto,
  SpaceId,
  TeamCircleDto,
  TeamDispatchBatchReceiptDto,
  TeamDispatchDeviceReceiptDto,
  TeamDispatchPlanDto,
  TeamDispatchState,
  TeamDispatchStudioProps,
  TeamMemberUserDto,
} from "./types";

export type { TeamDispatchStudioProps } from "./types";

type PoolFilter = "unassigned" | "all" | "image" | "file" | "code" | "link";

const TEN_MB = 10 * 1024 * 1024;

const TTL_OPTIONS: readonly { secs: number; label: string }[] = [
  { secs: 900, label: "15m Ephemeral" },
  { secs: 14_400, label: "Session 4h" },
  { secs: 57_600, label: "Today" },
  { secs: 0, label: "Persistent" },
];

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
}

function itemSpace(item: PasteItemDto): SpaceId {
  const ov = getClipSpaceOverride(item.id);
  if (ov) return ov.space_id;
  return item.space_id ?? "personal";
}

function slotColorPair(slot: number): { fg: string; bg: string; bdr: string } {
  const safeSlot = TEAM_ASSIGNMENT_SLOTS[((slot % TEAM_ASSIGNMENT_SLOTS.length) + TEAM_ASSIGNMENT_SLOTS.length) % TEAM_ASSIGNMENT_SLOTS.length];
  const fg = resolveDeviceTintColor(safeSlot);
  return {
    fg,
    bg: `${fg}22`,
    bdr: `${fg}5C`,
  };
}

function matchesPoolSearch(item: PasteItemDto, raw: string): boolean {
  const q = raw.trim().toLowerCase();
  if (!q) return true;
  const hay = [
    item.file_name,
    item.url_title,
    item.preview_text,
    item.origin_device_name,
    item.code_language,
    item.ocr_text,
  ]
    .filter(Boolean)
    .join(" ")
    .toLowerCase();
  return hay.includes(q);
}

function renderItemBadge(item: PasteItemDto) {
  if (item.otp_info) {
    return (
      <span className="kind-badge k-otp">
        <ShieldKeyholeIcon active size={13} color="var(--sig-amber)" />
      </span>
    );
  }
  if (item.primary_type === "Image") {
    return item.thumbnail_data_url ? (
      <span className="kind-badge k-image" style={{ padding: 0 }}>
        <img
          src={item.thumbnail_data_url}
          alt=""
          style={{ width: "100%", height: "100%", objectFit: "cover", display: "block" }}
        />
      </span>
    ) : (
      <span className="kind-badge k-image">
        <ImageIcon size={13} color="var(--sig-iris)" />
      </span>
    );
  }
  if (item.primary_type === "Color" && item.color_info) {
    return (
      <span
        className="kind-badge"
        style={{ background: item.color_info.hex, borderColor: "var(--rim-hi)" }}
      />
    );
  }
  if (item.primary_type === "File") {
    const ext = item.file_name?.split(".").pop()?.toUpperCase().slice(0, 4);
    return (
      <span className="kind-badge k-pdf mono" style={{ fontSize: 8.5 }}>
        {ext || <FileIcon size={13} color="var(--sig-rose)" />}
      </span>
    );
  }
  if (item.is_code_snippet) {
    return (
      <span className="kind-badge k-code mono" style={{ fontSize: 8.5 }}>
        {item.code_language ? item.code_language.slice(0, 3).toUpperCase() : <CodeIcon size={13} color="var(--sig-violet)" />}
      </span>
    );
  }
  if (item.primary_type === "Url") {
    return (
      <span className="kind-badge k-link">
        <LinkIcon size={13} color="var(--sig-em)" />
      </span>
    );
  }
  return (
    <span className="kind-badge">
      <DocumentTextIcon size={13} />
    </span>
  );
}

function itemTitle(item: PasteItemDto): string {
  if (item.otp_info) {
    return `${item.otp_info.service_name || "2FA Code"} · ${item.otp_info.code}`;
  }
  if (item.file_name) return item.file_name;
  if (item.url_title) return item.url_title;
  if (item.color_info) return item.color_info.hex.toUpperCase();
  return item.preview_text.replace(/\s+/g, " ").trim().slice(0, 80) || item.primary_type;
}

function isTerminalState(state: TeamDispatchState): boolean {
  return (
    state === "AcceptedVerified" ||
    state === "Declined" ||
    state === "Failed" ||
    state === "Cancelled"
  );
}

function computeReceiptProgress(receipt: TeamDispatchBatchReceiptDto): {
  activeDevices: number;
  totalDevices: number;
  percent: number;
} {
  const totalDevices = receipt.device_receipts.length;
  if (totalDevices === 0) return { activeDevices: 0, totalDevices: 0, percent: 100 };
  let activeDevices = 0;
  let totalBytes = 0;
  let doneBytes = 0;
  let stateSum = 0;
  for (const r of receipt.device_receipts) {
    if (!isTerminalState(r.state)) activeDevices += 1;
    totalBytes += Math.max(1, r.total_bytes);
    if (r.state === "AcceptedVerified") {
      doneBytes += Math.max(1, r.total_bytes);
      stateSum += 100;
    } else if (r.state === "Streaming") {
      doneBytes += Math.min(r.total_bytes, r.transferred_bytes);
      stateSum += r.total_bytes > 0 ? Math.round((r.transferred_bytes / r.total_bytes) * 100) : 50;
    } else if (r.state === "AwaitingConsent" || r.state === "Offering") {
      stateSum += 20;
    } else if (isTerminalState(r.state)) {
      stateSum += 100;
    }
  }
  const bytePct = totalBytes > 0 ? Math.round((doneBytes / totalBytes) * 100) : 0;
  const avgPct = Math.round(stateSum / totalDevices);
  return {
    activeDevices,
    totalDevices,
    percent: Math.min(100, Math.max(bytePct, avgPct)),
  };
}

export function TeamDispatchStudio({
  open,
  onClose,
  stagedItemIds,
  items,
  circles,
  activeCircleId,
  workSafe,
  onMinimizeToBar,
  onBatchCreated,
}: TeamDispatchStudioProps) {
  const [selectedCircleId, setSelectedCircleId] = useState<string | null>(
    activeCircleId ?? circles[0]?.team_circle_id ?? null,
  );
  const [circleMenuOpen, setCircleMenuOpen] = useState(false);
  const [circleSwitchNotice, setCircleSwitchNotice] = useState<string | null>(null);

  // Staged item list (initialized from stagedItemIds; user can remove offline items or add files)
  const [localStagedIds, setLocalStagedIds] = useState<string[]>(stagedItemIds);
  const [extraItems, setExtraItems] = useState<PasteItemDto[]>([]);

  // Peers & Spaces state for RemoteOnline/RemoteOffline & Layer 6 Personal Space Guard
  const [peers, setPeers] = useState<PeerDto[]>([]);
  const [spacesEnabled, setSpacesEnabled] = useState(false);

  // 6-Layer Shield findings + 4s 2-step click override state
  const [backendFindings, setBackendFindings] = useState<Record<string, ShieldFindingDto[]>>({});
  const [shieldExpanded, setShieldExpanded] = useState(false);
  const [confirmOverrideId, setConfirmOverrideId] = useState<string | null>(null);
  const [overriddenIds, setOverriddenIds] = useState<string[]>([]);
  const [offlineDrawerExpanded, setOfflineDrawerExpanded] = useState(true);

  // Zero-Mode-Confusion Split-Route state (CD-11)
  const [poolFilter, setPoolFilter] = useState<PoolFilter>("unassigned");
  const [poolSearch, setPoolSearch] = useState("");
  const [checkedIds, setCheckedIds] = useState<string[]>([]);
  const [lastCheckedAnchor, setLastCheckedAnchor] = useState<string | null>(null);
  const [routes, setRoutes] = useState<Record<string, string[]>>({}); // itemId -> userId[]
  const [deviceOnlyRoutes, setDeviceOnlyRoutes] = useState<Record<string, Record<string, string>>>({}); // itemId -> { userId: deviceId }
  const [selectedDevicesByUser, setSelectedDevicesByUser] = useState<Record<string, string[]>>({});
  const [notesByUser, setNotesByUser] = useState<Record<string, string>>({});
  const [peekUserId, setPeekUserId] = useState<string | null>(null);
  const [openOverlapItemId, setOpenOverlapItemId] = useState<string | null>(null);
  const [dragOverTarget, setDragOverTarget] = useState<{ userId: string; deviceId?: string } | null>(null);

  // Dispatch TTL & Phase (staging -> matrix)
  const [ttlSecs, setTtlSecs] = useState<number>(14_400);
  const [phase, setPhase] = useState<"staging" | "matrix">("staging");
  const [receipt, setReceipt] = useState<TeamDispatchBatchReceiptDto | null>(null);
  const [beaming, setBeaming] = useState(false);
  const [toastMsg, setToastMsg] = useState<string | null>(null);

  const confirmTimer = useRef(0);
  const toastTimer = useRef(0);
  const draggedIdsRef = useRef<string[]>([]);

  const showToast = useCallback((msg: string) => {
    setToastMsg(msg);
    window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToastMsg(null), 2600);
  }, []);

  useEffect(
    () => () => {
      window.clearTimeout(confirmTimer.current);
      window.clearTimeout(toastTimer.current);
    },
    [],
  );

  // Reset staging state cleanly when opened with new stagedItemIds
  useEffect(() => {
    if (!open) return;
    setLocalStagedIds(stagedItemIds);
    setExtraItems([]);
    setCheckedIds([]);
    setRoutes({});
    setDeviceOnlyRoutes({});
    setPeekUserId(null);
    setOpenOverlapItemId(null);
    setOverriddenIds([]);
    setConfirmOverrideId(null);
    setShieldExpanded(false);
    setPhase("staging");
    setReceipt(null);
    setTtlSecs(14_400);
    setCircleSwitchNotice(null);
    if (activeCircleId && circles.some((c) => c.team_circle_id === activeCircleId)) {
      setSelectedCircleId(activeCircleId);
    } else if (circles[0]) {
      setSelectedCircleId(circles[0].team_circle_id);
    }
  }, [open, stagedItemIds, activeCircleId, circles]);

  // Fetch peers + spaces state when opened
  useEffect(() => {
    if (!open) return;
    void api
      .getStatus()
      .then((s) => setPeers(s.peers))
      .catch(() => {});
    void api
      .getSpacesState()
      .then((sp) => setSpacesEnabled(sp.enabled || workSafe))
      .catch(() => setSpacesEnabled(workSafe));
  }, [open, workSafe]);

  const activeCircle: TeamCircleDto | null = useMemo(
    () =>
      circles.find((c) => c.team_circle_id === selectedCircleId) ??
      circles[0] ??
      null,
    [circles, selectedCircleId],
  );

  const recipients: TeamMemberUserDto[] = useMemo(() => {
    if (!activeCircle) return [];
    const nonSelf = activeCircle.members.filter((m) => !m.is_self);
    return nonSelf.length > 0 ? nonSelf : activeCircle.members;
  }, [activeCircle]);

  // Initialize default checked devices per teammate (online devices checked by default)
  useEffect(() => {
    if (!activeCircle) return;
    setSelectedDevicesByUser((prev) => {
      const next: Record<string, string[]> = {};
      for (const m of recipients) {
        if (prev[m.user_id]) {
          next[m.user_id] = prev[m.user_id].filter((id) =>
            m.devices.some((d) => d.device_id === id),
          );
        } else {
          const online = m.devices.filter((d) => d.online).map((d) => d.device_id);
          next[m.user_id] = online.length > 0 ? online : m.devices.slice(0, 1).map((d) => d.device_id);
        }
      }
      return next;
    });
  }, [activeCircle, recipients]);

  // Listen for live BLAKE3 receipt updates during Matrix phase
  useEffect(() => {
    if (!open) return;
    const stop = api.onTeamReceiptUpdated((updated) => {
      setReceipt((prev) => {
        if (!prev || prev.batch_id !== updated.batch_id) return prev;
        return updated;
      });
    });
    void stop.catch(() => {});
    return () => {
      void stop.then((u) => u(), () => {});
    };
  }, [open]);

  // All available items by ID
  const allItemMap = useMemo(() => {
    const map = new Map<string, PasteItemDto>();
    for (const it of items) map.set(it.id, it);
    for (const it of extraItems) map.set(it.id, it);
    return map;
  }, [items, extraItems]);

  const stagedItems: PasteItemDto[] = useMemo(
    () =>
      localStagedIds
        .map((id) => allItemMap.get(id))
        .filter((x): x is PasteItemDto => Boolean(x)),
    [localStagedIds, allItemMap],
  );

  // Trigger backend 6-Layer Shield scan for parity
  useEffect(() => {
    if (!open || stagedItems.length === 0) {
      setBackendFindings({});
      return;
    }
    let cancelled = false;
    void api
      .screenItemsShield(
        stagedItems.map((i) => i.id),
        stagedItems,
      )
      .then((res) => {
        if (!cancelled) setBackendFindings(res);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [open, stagedItems]);

  // Combine local deterministic 6-Layer Shield + backend findings + Remote >10MB availability
  const peerOnlineMap = useMemo(() => {
    const map = new Map<string, boolean>();
    for (const p of peers) map.set(p.device_id, p.is_self || p.connected);
    return map;
  }, [peers]);

  const analyzed = useMemo(() => {
    const localMap = screenItemsLocally(stagedItems, {
      spacesEnabled: spacesEnabled || workSafe,
    });
    const findingsById: Record<string, ShieldFindingDto[]> = {};
    const availabilityById: Record<string, BlobAvailability> = {};

    const quarantinedShield: PasteItemDto[] = [];
    const quarantinedOffline: PasteItemDto[] = [];
    const pendingOcrItems: PasteItemDto[] = [];
    const routable: PasteItemDto[] = [];

    for (const it of stagedItems) {
      const merged: ShieldFindingDto[] = [...(localMap[it.id] ?? [])];
      for (const bf of backendFindings[it.id] ?? []) {
        if (!merged.some((m) => m.rule_id === bf.rule_id)) merged.push(bf);
      }
      findingsById[it.id] = merged;

      const hasPendingOcr =
        it.primary_type === "Image" &&
        (it.ocr_status === "pending" ||
          merged.some((f) => f.rule_id === "PendingOcrAdvisory"));
      if (hasPendingOcr) pendingOcrItems.push(it);

      const isLargeUncached = !it.blob_cached_locally && it.total_size_bytes > TEN_MB;
      const originOnline = peerOnlineMap.get(it.origin_device_id) ?? true;
      const availability: BlobAvailability = !isLargeUncached
        ? "LocalCached"
        : originOnline
          ? "RemoteOnline"
          : "RemoteOffline";
      availabilityById[it.id] = availability;

      const hasBlock = merged.some((f) => f.severity === "block");
      const isOverridden = overriddenIds.includes(it.id);

      if (availability === "RemoteOffline") {
        quarantinedOffline.push(it);
      } else if (hasBlock && !isOverridden) {
        quarantinedShield.push(it);
      } else {
        routable.push(it);
      }
    }

    return {
      findingsById,
      availabilityById,
      quarantinedShield,
      quarantinedOffline,
      pendingOcrItems,
      routable,
    };
  }, [stagedItems, spacesEnabled, workSafe, backendFindings, peerOnlineMap, overriddenIds]);

  const unassignedItems = useMemo(
    () => analyzed.routable.filter((it) => !(routes[it.id] && routes[it.id].length > 0)),
    [analyzed.routable, routes],
  );
  const routedCount = analyzed.routable.length - unassignedItems.length;
  const overlapCount = useMemo(
    () => analyzed.routable.filter((it) => (routes[it.id] || []).length > 1).length,
    [analyzed.routable, routes],
  );

  // Filtered pool list
  const visiblePool = useMemo(() => {
    return analyzed.routable.filter((it) => {
      if (poolFilter === "unassigned" && (routes[it.id] || []).length > 0) return false;
      if (poolFilter === "image" && it.primary_type !== "Image") return false;
      if (poolFilter === "file" && it.primary_type !== "File") return false;
      if (poolFilter === "code" && !it.is_code_snippet) return false;
      if (poolFilter === "link" && it.primary_type !== "Url") return false;
      if (poolSearch.trim() && !matchesPoolSearch(it, poolSearch)) return false;
      return true;
    });
  }, [analyzed.routable, poolFilter, routes, poolSearch]);

  // Compute active target devices & teammates
  const dispatchTotals = useMemo(() => {
    let activeMembers = 0;
    let totalDevices = 0;
    for (const m of recipients) {
      const assigned = analyzed.routable.filter((it) => (routes[it.id] || []).includes(m.user_id));
      if (assigned.length === 0) continue;
      const devSet = new Set<string>();
      for (const it of assigned) {
        const pinnedDev = deviceOnlyRoutes[it.id]?.[m.user_id];
        if (pinnedDev) {
          devSet.add(pinnedDev);
        } else {
          for (const did of selectedDevicesByUser[m.user_id] ?? []) devSet.add(did);
        }
      }
      if (devSet.size > 0) {
        activeMembers += 1;
        totalDevices += devSet.size;
      }
    }
    return { activeMembers, totalDevices };
  }, [recipients, analyzed.routable, routes, deviceOnlyRoutes, selectedDevicesByUser]);

  // Single-Circle Lock Switch (CD-15: warns and clears unsent routes!)
  const handleSwitchCircle = useCallback(
    (nextCircleId: string) => {
      setCircleMenuOpen(false);
      if (nextCircleId === activeCircle?.team_circle_id) return;
      const hadRoutes = Object.values(routes).some((r) => r.length > 0);
      setSelectedCircleId(nextCircleId);
      setRoutes({});
      setDeviceOnlyRoutes({});
      setCheckedIds([]);
      setPeekUserId(null);
      setPhase("staging");
      if (hadRoutes) {
        setCircleSwitchNotice(
          "Single-Circle Lock: unsent routes cleared when switching Team Circles.",
        );
      } else {
        setCircleSwitchNotice(null);
      }
    },
    [activeCircle?.team_circle_id, routes],
  );

  // 4-second 2-step click override for Shield-quarantined items
  const handleOverrideClick = useCallback(
    (itemId: string) => {
      if (confirmOverrideId !== itemId) {
        setConfirmOverrideId(itemId);
        window.clearTimeout(confirmTimer.current);
        confirmTimer.current = window.setTimeout(() => {
          setConfirmOverrideId((cur) => (cur === itemId ? null : cur));
        }, 4000);
        return;
      }
      window.clearTimeout(confirmTimer.current);
      setConfirmOverrideId(null);
      setOverriddenIds((prev) => (prev.includes(itemId) ? prev : [...prev, itemId]));
      // Force/narrow TTL to 15m Ephemeral on secret override (§6.4)
      setTtlSecs(900);
      showToast("Item included with 15m Ephemeral TTL & SECRET warning stripe");
    },
    [confirmOverrideId, showToast],
  );

  // Gesture 1: Select -> Assign (additive, never steals!)
  const assignCheckedToUser = useCallback(
    (userId: string) => {
      if (checkedIds.length === 0) return;
      setRoutes((prev) => {
        const next = { ...prev };
        for (const cid of checkedIds) {
          const cur = next[cid] ?? [];
          if (!cur.includes(userId)) next[cid] = [...cur, userId];
        }
        return next;
      });
      const member = recipients.find((m) => m.user_id === userId);
      showToast(
        `Assigned ${checkedIds.length} item${checkedIds.length === 1 ? "" : "s"} → ${
          member?.display_name ?? "Teammate"
        }`,
      );
      setCheckedIds([]);
    },
    [checkedIds, recipients, showToast],
  );

  // Explicit + Rest (N) (⇧1–9): ONLY when checked == 0 && unassigned > 0
  const assignRestToUser = useCallback(
    (userId: string) => {
      if (checkedIds.length > 0 || unassignedItems.length === 0) return;
      setRoutes((prev) => {
        const next = { ...prev };
        for (const it of unassignedItems) {
          next[it.id] = [userId];
        }
        return next;
      });
      const member = recipients.find((m) => m.user_id === userId);
      showToast(
        `Assigned remaining ${unassignedItems.length} item${
          unassignedItems.length === 1 ? "" : "s"
        } → ${member?.display_name ?? "Teammate"}`,
      );
    },
    [checkedIds.length, unassignedItems, recipients, showToast],
  );

  const toggleItemRouteForUser = useCallback((itemId: string, userId: string) => {
    setRoutes((prev) => {
      const cur = prev[itemId] ?? [];
      const nextList = cur.includes(userId) ? cur.filter((id) => id !== userId) : [...cur, userId];
      return { ...prev, [itemId]: nextList };
    });
    setDeviceOnlyRoutes((prev) => {
      if (!prev[itemId]?.[userId]) return prev;
      const copy = { ...prev[itemId] };
      delete copy[userId];
      return { ...prev, [itemId]: copy };
    });
  }, []);

  const unrouteOne = useCallback((itemId: string, userId: string) => {
    setRoutes((prev) => ({
      ...prev,
      [itemId]: (prev[itemId] ?? []).filter((id) => id !== userId),
    }));
    setDeviceOnlyRoutes((prev) => {
      if (!prev[itemId]?.[userId]) return prev;
      const copy = { ...prev[itemId] };
      delete copy[userId];
      return { ...prev, [itemId]: copy };
    });
  }, []);

  // Build & execute TeamDispatchPlanDto -> switch to Live BLAKE3 Receipt Matrix
  const launchBeamAll = useCallback(async () => {
    if (!activeCircle || dispatchTotals.totalDevices === 0 || beaming) return;
    setBeaming(true);
    try {
      const planRoutes: TeamDispatchPlanDto["routes"] = [];
      for (const m of recipients) {
        const assigned = analyzed.routable.filter((it) =>
          (routes[it.id] || []).includes(m.user_id),
        );
        if (assigned.length === 0) continue;

        // Partition items by single-device override vs user's checked devices
        const byDeviceSet = new Map<string, { deviceIds: string[]; itemIds: string[] }>();
        const userDevs = selectedDevicesByUser[m.user_id] ?? [];

        for (const it of assigned) {
          const singleDev = deviceOnlyRoutes[it.id]?.[m.user_id];
          const targetDevs = singleDev ? [singleDev] : userDevs;
          if (targetDevs.length === 0) continue;
          const key = [...targetDevs].sort().join("|");
          const bucket = byDeviceSet.get(key) ?? { deviceIds: targetDevs, itemIds: [] };
          bucket.itemIds.push(it.id);
          byDeviceSet.set(key, bucket);
        }

        for (const bucket of byDeviceSet.values()) {
          planRoutes.push({
            recipient_user_id: m.user_id,
            recipient_device_ids: bucket.deviceIds,
            item_ids: bucket.itemIds,
            note: notesByUser[m.user_id]?.trim() || null,
            overridden_secret_item_ids: bucket.itemIds.filter((id) => overriddenIds.includes(id)),
          });
        }
      }

      if (planRoutes.length === 0) {
        showToast("Select at least one recipient device before beaming");
        return;
      }

      const effectiveTtl = overriddenIds.length > 0 ? Math.min(ttlSecs || 900, 900) : ttlSecs;
      const plan: TeamDispatchPlanDto = {
        team_circle_id: activeCircle.team_circle_id,
        ttl_secs: effectiveTtl,
        routes: planRoutes,
      };
      const created = await api.dispatchTeamBatch(plan);
      setReceipt(created);
      setPhase("matrix");
      onBatchCreated?.(created);
    } catch (err) {
      showToast(`Dispatch failed: ${String(err)}`);
    } finally {
      setBeaming(false);
    }
  }, [
    activeCircle,
    dispatchTotals.totalDevices,
    beaming,
    recipients,
    analyzed.routable,
    routes,
    selectedDevicesByUser,
    deviceOnlyRoutes,
    notesByUser,
    overriddenIds,
    ttlSecs,
    onBatchCreated,
    showToast,
  ]);

  // Retry a single failed/cancelled/declined device receipt
  const handleRetryDevice = useCallback(
    async (devReceipt: TeamDispatchDeviceReceiptDto) => {
      if (!activeCircle || !receipt) return;
      const assignedIds = analyzed.routable
        .filter((it) => (routes[it.id] || []).includes(devReceipt.recipient_user_id))
        .map((it) => it.id);
      if (assignedIds.length === 0) return;
      try {
        const retried = await api.dispatchTeamBatch({
          team_circle_id: activeCircle.team_circle_id,
          ttl_secs: receipt.ttl_secs,
          routes: [
            {
              recipient_user_id: devReceipt.recipient_user_id,
              recipient_device_ids: [devReceipt.recipient_device_id],
              item_ids: assignedIds,
              note: notesByUser[devReceipt.recipient_user_id]?.trim() || null,
              overridden_secret_item_ids: assignedIds.filter((id) => overriddenIds.includes(id)),
            },
          ],
        });
        const replacement = retried.device_receipts[0];
        if (replacement) {
          setReceipt((prev) =>
            prev
              ? {
                  ...prev,
                  device_receipts: prev.device_receipts.map((r) =>
                    r.dispatch_id === devReceipt.dispatch_id ? replacement : r,
                  ),
                }
              : prev,
          );
          showToast(`Retrying delivery → ${devReceipt.recipient_device_name}`);
        }
      } catch (err) {
        showToast(`Retry failed: ${String(err)}`);
      }
    },
    [activeCircle, receipt, analyzed.routable, routes, notesByUser, overriddenIds, showToast],
  );

  const handleAddFiles = useCallback(async () => {
    try {
      const picked = await openFileDialog({ multiple: true, directory: false });
      if (!picked) return;
      const paths = Array.isArray(picked) ? picked : [picked];
      if (paths.length === 0) return;
      await api.captureDroppedFiles(paths).catch(() => 0);
      const synthetic: PasteItemDto[] = paths.map((p, idx) => {
        const name = p.split(/[\\/]/).pop() || p;
        return {
          id: `staged-file-${Date.now()}-${idx}`,
          origin_device_id: "self",
          origin_device_name: "This Device",
          created_ms: Date.now(),
          updated_ms: Date.now(),
          primary_type: "File",
          preview_text: p,
          html_content: null,
          rich_source: null,
          source_app_id: null,
          source_app_name: "File Picker",
          is_code_snippet: false,
          code_language: null,
          color_info: null,
          is_pinned: false,
          tags: [],
          ocr_text: null,
          url_title: null,
          total_size_bytes: 0,
          file_name: name,
          file_entries: [{ relative_path: name, size_bytes: 0, is_dir: false }],
          thumbnail_data_url: null,
          image_width: null,
          image_height: null,
          mime_type: null,
          blob_cached_locally: true,
          kept_offline: true,
          space_id: "work",
        };
      });
      setExtraItems((prev) => [...prev, ...synthetic]);
      setLocalStagedIds((prev) => [...prev, ...synthetic.map((s) => s.id)]);
      showToast(`Added ${synthetic.length} file${synthetic.length === 1 ? "" : "s"} to staging pool`);
    } catch {
      // File dialog cancelled or unavailable in browser preview
    }
  }, [showToast]);

  // Keyboard shortcuts inside Dispatch Studio (CD-11: 1-9 ONLY when N>0; ⇧1-9 for +Rest when N==0; ⌘↵ Beam All; Esc)
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      const inInput =
        document.activeElement instanceof HTMLInputElement ||
        document.activeElement instanceof HTMLTextAreaElement ||
        document.activeElement instanceof HTMLSelectElement;

      if (e.key === "Escape") {
        e.preventDefault();
        if (circleMenuOpen || openOverlapItemId) {
          setCircleMenuOpen(false);
          setOpenOverlapItemId(null);
          return;
        }
        if (peekUserId) {
          setPeekUserId(null);
          return;
        }
        if (checkedIds.length > 0) {
          setCheckedIds([]);
          return;
        }
        onClose();
        return;
      }

      if (phase === "staging" && mod && e.key === "Enter") {
        e.preventDefault();
        void launchBeamAll();
        return;
      }

      if (inInput || phase !== "staging") return;

      // Keys 1-9: ONLY active when checkedIds.length > 0 (CD-11!)
      if (!mod && !e.altKey && !e.shiftKey && /^[1-9]$/.test(e.key) && checkedIds.length > 0) {
        const target = recipients[Number(e.key) - 1];
        if (target) {
          e.preventDefault();
          assignCheckedToUser(target.user_id);
        }
        return;
      }

      // Shift+1-9: Explicit + Rest (N) ONLY when checkedIds.length === 0 && unassigned > 0 (CD-11!)
      if (!mod && !e.altKey && e.shiftKey && /^Digit[1-9]$/.test(e.code) && checkedIds.length === 0 && unassignedItems.length > 0) {
        const idx = Number(e.code.replace("Digit", "")) - 1;
        const target = recipients[idx];
        if (target) {
          e.preventDefault();
          assignRestToUser(target.user_id);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    open,
    phase,
    circleMenuOpen,
    openOverlapItemId,
    peekUserId,
    checkedIds.length,
    recipients,
    unassignedItems.length,
    onClose,
    launchBeamAll,
    assignCheckedToUser,
    assignRestToUser,
  ]);

  const shieldSummaryBreakdown = useMemo(() => {
    let secrets = 0;
    let personal = 0;
    for (const q of analyzed.quarantinedShield) {
      const fl = analyzed.findingsById[q.id] ?? [];
      if (fl.some((f) => f.layer <= 5 && f.severity === "block")) secrets += 1;
      else if (fl.some((f) => f.rule_id === "PersonalSpaceGuard")) personal += 1;
    }
    return [
      secrets > 0 ? `${secrets} Secret${secrets === 1 ? "" : "s"}` : null,
      personal > 0 ? `${personal} Personal` : null,
    ]
      .filter(Boolean)
      .join(" + ");
  }, [analyzed.quarantinedShield, analyzed.findingsById]);

  // Group receipt rows by recipient user for the Receipt Matrix
  const groupedReceiptRows = useMemo(() => {
    if (!receipt) return [];
    const byUser = new Map<
      string,
      {
        userId: string;
        name: string;
        initials: string;
        slot: number;
        note: string;
        devices: TeamDispatchDeviceReceiptDto[];
      }
    >();
    for (const dv of receipt.device_receipts) {
      const existing = byUser.get(dv.recipient_user_id);
      if (existing) {
        existing.devices.push(dv);
      } else {
        const member = recipients.find((m) => m.user_id === dv.recipient_user_id);
        byUser.set(dv.recipient_user_id, {
          userId: dv.recipient_user_id,
          name: dv.recipient_user_name,
          initials: dv.recipient_initials || computeInitials(dv.recipient_user_name),
          slot: member?.color_slot ?? byUser.size,
          note: notesByUser[dv.recipient_user_id] ?? "",
          devices: [dv],
        });
      }
    }
    return Array.from(byUser.values());
  }, [receipt, recipients, notesByUser]);

  if (!open) return null;

  // Drag & Drop Handlers (Gesture 2: drop 1 or N checked items onto Person Card OR single Device Chip)
  const handleRowDragStart = (e: DragEvent<HTMLDivElement>, itemId: string) => {
    const ids = checkedIds.includes(itemId) ? checkedIds : [itemId];
    draggedIdsRef.current = ids;
    e.dataTransfer.setData("text/plain", ids.join(","));
    e.dataTransfer.effectAllowed = "copy";
  };

  const handleDropOnTarget = (
    e: DragEvent<HTMLElement>,
    userId: string,
    deviceId?: string,
  ) => {
    e.preventDefault();
    e.stopPropagation();
    setDragOverTarget(null);
    const ids = draggedIdsRef.current;
    if (ids.length === 0) return;

    setRoutes((prev) => {
      const next = { ...prev };
      for (const cid of ids) {
        const cur = next[cid] ?? [];
        if (!cur.includes(userId)) next[cid] = [...cur, userId];
      }
      return next;
    });

    if (deviceId) {
      setDeviceOnlyRoutes((prev) => {
        const next = { ...prev };
        for (const cid of ids) {
          next[cid] = { ...(next[cid] ?? {}), [userId]: deviceId };
        }
        return next;
      });
    }

    const member = recipients.find((m) => m.user_id === userId);
    const dev = deviceId
      ? member?.devices.find((d) => d.device_id === deviceId)
      : null;
    showToast(
      `Routed ${ids.length} item${ids.length === 1 ? "" : "s"} → ${member?.display_name ?? "Teammate"}${
        dev ? ` (${dev.device_name})` : ""
      }`,
    );
    setCheckedIds([]);
    draggedIdsRef.current = [];
  };

  const handleRowClick = (itemId: string, shiftKey: boolean) => {
    if (shiftKey && lastCheckedAnchor) {
      const a = visiblePool.findIndex((it) => it.id === lastCheckedAnchor);
      const b = visiblePool.findIndex((it) => it.id === itemId);
      if (a !== -1 && b !== -1) {
        const span = visiblePool.slice(Math.min(a, b), Math.max(a, b) + 1).map((it) => it.id);
        setCheckedIds((prev) => Array.from(new Set([...prev, ...span])));
        return;
      }
    }
    setLastCheckedAnchor(itemId);
    setCheckedIds((prev) =>
      prev.includes(itemId) ? prev.filter((id) => id !== itemId) : [...prev, itemId],
    );
  };

  const renderWireStateBadge = (dv: TeamDispatchDeviceReceiptDto) => {
    const pct =
      dv.total_bytes > 0
        ? Math.min(100, Math.round((dv.transferred_bytes / dv.total_bytes) * 100))
        : 0;

    switch (dv.state) {
      case "QueuedOffline":
        return (
          <span className="receipt-state-badge mono" style={{ color: "var(--sig-amber)", display: "inline-flex", alignItems: "center", gap: 5 }}>
            <ClockIcon size={12} color="var(--sig-amber)" />
            <span>Queued · Offline (Auto-offers on LAN join)</span>
          </span>
        );
      case "Offering":
        return (
          <span className="receipt-state-badge mono" style={{ color: "var(--sig-cyan)" }}>
            Offering manifest ({dv.item_count} item{dv.item_count === 1 ? "" : "s"})…
          </span>
        );
      case "AwaitingConsent":
        return (
          <span className="receipt-state-badge mono" style={{ color: "var(--sig-amber)" }}>
            ● Awaiting Consent · {dv.item_count} item{dv.item_count === 1 ? "" : "s"}
          </span>
        );
      case "Streaming":
        return (
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <div className="prog-track">
              <div className="prog-fill" style={{ width: `${pct}%` }} />
            </div>
            <span className="mono" style={{ fontSize: 10, color: "var(--sig-cyan)" }}>
              {pct}% · {formatBytes(dv.transferred_bytes)} / {formatBytes(dv.total_bytes)}
            </span>
          </div>
        );
      case "AcceptedVerified":
        return (
          <span
            className="receipt-state-badge mono"
            style={{ color: "var(--sig-em)", fontWeight: 620, display: "inline-flex", alignItems: "center", gap: 4 }}
          >
            <CheckDoubleIcon active size={13} color="var(--sig-em)" />
            <span>
              Accepted {dv.accepted_item_count}/{dv.item_count}
              {dv.blake3_receipt ? ` · BLAKE3 ${dv.blake3_receipt.slice(0, 14)}…` : ""}
            </span>
          </span>
        );
      case "Declined":
        return (
          <span className="receipt-state-badge mono" style={{ color: "var(--ink-3)" }}>
            Declined by recipient
          </span>
        );
      case "Failed":
        return (
          <span
            className="receipt-state-badge mono"
            style={{ color: "var(--sig-rose)", display: "inline-flex", alignItems: "center", gap: 5 }}
          >
            <AlertTriangleIcon size={12} color="var(--sig-rose)" />
            <span>Failed{dv.error ? ` · ${dv.error}` : ""}</span>
          </span>
        );
      case "Cancelled":
        return (
          <span
            className="receipt-state-badge mono"
            style={{ color: "var(--ink-3)", display: "inline-flex", alignItems: "center", gap: 5 }}
          >
            <CloseCircleIcon size={12} />
            <span>Cancelled</span>
          </span>
        );
    }
  };

  const peekMember = peekUserId
    ? recipients.find((m) => m.user_id === peekUserId) ?? null
    : null;

  const poolTabs: readonly { id: PoolFilter; label: string }[] = [
    { id: "unassigned", label: `Unassigned (${unassignedItems.length})` },
    { id: "all", label: `All (${analyzed.routable.length})` },
    { id: "image", label: "Images" },
    { id: "file", label: "Files" },
    { id: "code", label: "Code" },
    { id: "link", label: "Links" },
  ];

  return (
    <div
      className="dispatch-modal-scrim"
      role="dialog"
      aria-modal="true"
      aria-label="LAN Team Circle Split-Route Dispatch Studio"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="dispatch-shell">
        {/* HEADER — Single-Circle Lock Switcher + 6-Layer Shield Badge */}
        <header className="dispatch-head">
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", position: "relative" }}>
            <div style={{ display: "flex", alignItems: "center", gap: 6, color: "var(--sig-cyan)", fontSize: 12.5, fontWeight: 660 }}>
              <TeamDiamondMark size={11} />
              <UsersGroupIcon active size={14} color="var(--sig-cyan)" />
              <span>Split &amp; Route Dispatch</span>
            </div>

            {activeCircle ? (
              <div style={{ position: "relative" }}>
                <button
                  type="button"
                  className="btn sm cyan"
                  onClick={() => setCircleMenuOpen((v) => !v)}
                  title="Single-Circle Lock switcher (CD-15)"
                >
                  <span className="mono" style={{ fontWeight: 700 }}>
                    {activeCircle.monogram}
                  </span>
                  <span>
                    {activeCircle.name} · {activeCircle.online_member_count} online
                  </span>
                  <ChevronDownIcon size={11} />
                </button>
                {circleMenuOpen && circles.length > 0 && (
                  <div className="dropdown-menu" style={{ left: 0, right: "auto", minWidth: 220 }}>
                    {circles.map((tc) => (
                      <button
                        key={tc.team_circle_id}
                        type="button"
                        className={`dropdown-item${tc.team_circle_id === activeCircle.team_circle_id ? " on" : ""}`}
                        onClick={() => handleSwitchCircle(tc.team_circle_id)}
                      >
                        <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                          <TeamDiamondMark size={9} />
                          <span className="mono" style={{ fontWeight: 700, color: "var(--sig-cyan)" }}>
                            {tc.monogram}
                          </span>
                          <span>{tc.name}</span>
                        </span>
                        <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                          {tc.online_member_count} on
                        </span>
                      </button>
                    ))}
                  </div>
                )}
              </div>
            ) : (
              <span className="mono" style={{ fontSize: 10.5, color: "var(--sig-amber)" }}>
                No active LAN Team Circle
              </span>
            )}
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
            {analyzed.pendingOcrItems.length > 0 && (
              <span
                className="ocr-advisory-chip btn xs amb"
                style={{ cursor: "default" }}
                title="CD-15: OCR still scanning screenshot(s) — verify image content before sending"
              >
                <ScannerIcon size={11} color="var(--sig-amber)" />
                <span>
                  OCR scanning ({analyzed.pendingOcrItems.length}) — verify before sending
                </span>
              </span>
            )}

            {analyzed.quarantinedShield.length > 0 ? (
              <button
                type="button"
                className="btn sm amb"
                onClick={() => {
                  setShieldExpanded((v) => !v);
                  setConfirmOverrideId(null);
                }}
              >
                <ShieldWarningIcon active size={13} color="var(--sig-amber)" />
                <span>
                  {analyzed.routable.length} Clean · {shieldSummaryBreakdown || `${analyzed.quarantinedShield.length} Shielded`} Auto-Excluded
                </span>
                <ChevronDownIcon size={11} />
              </button>
            ) : (
              <span className="btn sm em" style={{ cursor: "default" }}>
                <ShieldCheckIcon active size={13} color="var(--sig-em)" />
                <span>
                  {analyzed.routable.length}/{stagedItems.length} Screened · Shield Clear
                </span>
              </span>
            )}

            <button
              type="button"
              className="btn sm icon-only"
              aria-label="Close Dispatch Studio"
              onClick={onClose}
            >
              <CloseIcon size={13} />
            </button>
          </div>
        </header>

        {/* Single-Circle Lock Switch Notice */}
        {circleSwitchNotice && (
          <div
            style={{
              padding: "6px 14px",
              background: "var(--sig-cyan-sub)",
              borderBottom: "1px solid var(--sig-cyan-bdr)",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              fontSize: 10.5,
              color: "var(--sig-cyan)",
            }}
          >
            <span>{circleSwitchNotice}</span>
            <button
              type="button"
              className="btn xs icon-only"
              onClick={() => setCircleSwitchNotice(null)}
            >
              <CloseIcon size={10} />
            </button>
          </div>
        )}

        {/* 6-Layer Sensitive Item Shield Amber Drawer (CD-15 & CD-19) */}
        {phase === "staging" && shieldExpanded && analyzed.quarantinedShield.length > 0 && (
          <div className="shield-drawer" role="region" aria-label="6-Layer Sensitive Item Shield quarantined items">
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
              <span className="caps" style={{ color: "var(--sig-amber)" }}>
                6-Layer Shield · Secrets &amp; Personal Space Auto-Excluded (4s 2-Step Override)
              </span>
              <button type="button" className="btn xs amb" onClick={() => setShieldExpanded(false)}>
                Collapse
              </button>
            </div>

            {analyzed.quarantinedShield.map((q) => {
              const findings = analyzed.findingsById[q.id] ?? [];
              const primary =
                findings.find((f) => f.severity === "block") ?? findings[0];
              const isPersonalGuard = primary?.rule_id === "PersonalSpaceGuard";
              const confirming = confirmOverrideId === q.id;
              return (
                <div key={q.id} className="shield-item">
                  <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                    {isPersonalGuard ? (
                      <LockIcon size={13} color="var(--sig-em)" />
                    ) : (
                      <ShieldWarningIcon active size={13} color="var(--sig-amber)" />
                    )}
                    <span className="mono trunc" style={{ fontSize: 11, fontWeight: 650 }}>
                      {primary?.masked_preview || itemTitle(q)}
                    </span>
                    <span
                      className={`btn xs ${isPersonalGuard ? "em" : "amb"}`}
                      style={{ cursor: "default" }}
                    >
                      {primary?.label || "Shielded"}
                    </span>
                    <span className="mono hide-sm" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                      from {q.origin_device_name}
                    </span>
                  </div>
                  <button
                    type="button"
                    className={`btn xs ${confirming ? "rose" : "amb"}`}
                    onClick={() => handleOverrideClick(q.id)}
                  >
                    {confirming
                      ? isPersonalGuard
                        ? "Confirm: Share Personal?"
                        : "Confirm: Send Secret?"
                      : "Include Anyway"}
                  </button>
                </div>
              );
            })}
          </div>
        )}

        {/* PHASE B: LIVE BLAKE3 RECEIPT MATRIX */}
        {phase === "matrix" && receipt ? (
          <>
            <div className="matrix-scroll">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  flexWrap: "wrap",
                }}
              >
                <div>
                  <div style={{ fontSize: 14, fontWeight: 640, display: "flex", alignItems: "center", gap: 6 }}>
                    <TeamDiamondMark size={11} />
                    <span>Live Per-User / Per-Device BLAKE3 Receipt Matrix</span>
                  </div>
                  <div className="mono" style={{ fontSize: 10, color: "var(--ink-3)", marginTop: 2 }}>
                    Independent QUIC /unisync/team/1 offers · Zero cross-recipient metadata leakage
                  </div>
                </div>
                <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                  {onMinimizeToBar && (
                    <button
                      type="button"
                      className="btn sm cyan"
                      onClick={() => {
                        const summary = computeReceiptProgress(receipt);
                        onMinimizeToBar({
                          batchId: receipt.batch_id,
                          ...summary,
                        });
                        onClose();
                      }}
                    >
                      <MinimizeIcon size={12} />
                      <span>Minimize to Bar</span>
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn sm"
                    onClick={() => setPhase("staging")}
                  >
                    <ArrowLeftIcon size={12} />
                    <span>Back to Staging</span>
                  </button>
                </div>
              </div>

              {groupedReceiptRows.map((group) => {
                const pal = slotColorPair(group.slot);
                return (
                  <div key={group.userId} className="matrix-person">
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                        <span
                          className="avatar-2"
                          style={{
                            background: pal.bg,
                            color: pal.fg,
                            border: `1px solid ${pal.bdr}`,
                          }}
                        >
                          {group.initials}
                        </span>
                        <div>
                          <div style={{ fontSize: 12.5, fontWeight: 620 }}>
                            {group.name}{" "}
                            <span className="mono" style={{ fontSize: 10, color: "var(--ink-3)" }}>
                              · {group.devices.length} target device{group.devices.length === 1 ? "" : "s"}
                            </span>
                          </div>
                          {group.note && (
                            <div className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                              Note: &ldquo;{group.note}&rdquo;
                            </div>
                          )}
                        </div>
                      </div>
                    </div>

                    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                      {group.devices.map((dv) => {
                        const canCancel = !isTerminalState(dv.state);
                        const canRetry =
                          dv.state === "Failed" ||
                          dv.state === "Cancelled" ||
                          dv.state === "Declined";
                        return (
                          <div key={dv.dispatch_id} className="matrix-dev-row">
                            <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
                              <span
                                className={`dot${dv.state === "QueuedOffline" ? " off" : ""}`}
                                aria-hidden="true"
                              />
                              <PlatformIcon platform={dv.recipient_platform} size={13} />
                              <span style={{ fontSize: 11.5, fontWeight: 600 }}>
                                {dv.recipient_device_name}
                              </span>
                              <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                                {dv.item_count} item{dv.item_count === 1 ? "" : "s"}
                              </span>
                            </div>

                            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                              {renderWireStateBadge(dv)}
                              {canCancel && (
                                <button
                                  type="button"
                                  className="btn xs rose"
                                  onClick={() => {
                                    void api.cancelTeamDispatch(dv.dispatch_id);
                                    setReceipt((prev) =>
                                      prev
                                        ? {
                                            ...prev,
                                            device_receipts: prev.device_receipts.map((r) =>
                                              r.dispatch_id === dv.dispatch_id
                                                ? { ...r, state: "Cancelled" }
                                                : r,
                                            ),
                                          }
                                        : prev,
                                    );
                                  }}
                                >
                                  Cancel
                                </button>
                              )}
                              {canRetry && (
                                <button
                                  type="button"
                                  className="btn xs cyan"
                                  onClick={() => void handleRetryDevice(dv)}
                                >
                                  <RefreshIcon size={10} />
                                  <span>Retry</span>
                                </button>
                              )}
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  </div>
                );
              })}
            </div>

            <footer className="dispatch-foot">
              <span className="mono" style={{ fontSize: 10.5, color: "var(--ink-2)" }}>
                {toastMsg ||
                  `Batch ${receipt.batch_id.slice(0, 12)} · Push-only QUIC /unisync/team/1 · Personal Circle isolated`}
              </span>
              <div style={{ display: "flex", gap: 6 }}>
                <button type="button" className="btn sm pri" onClick={onClose}>
                  Done
                </button>
              </div>
            </footer>
          </>
        ) : (
          /* PHASE A: ZERO-MODE-CONFUSION SPLIT-ROUTE STAGING WORKSPACE (CD-11) */
          <>
            <div className="dispatch-body">
              {/* LEFT POOL: Staged Items + Offline Uncached Quarantine */}
              <div className="dispatch-left">
                <div className="pool-controls">
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 6,
                      flexWrap: "wrap",
                    }}
                  >
                    <div style={{ display: "flex", alignItems: "center", gap: 3, flexWrap: "wrap" }}>
                      {poolTabs.map((tab) => (
                        <button
                          key={tab.id}
                          type="button"
                          className={`fchip${poolFilter === tab.id ? " on" : ""}`}
                          style={{ height: 23, padding: "0 7px", fontSize: 10 }}
                          onClick={() => setPoolFilter(tab.id)}
                        >
                          {tab.label}
                        </button>
                      ))}
                    </div>
                    <button
                      type="button"
                      className="btn xs"
                      onClick={() => void handleAddFiles()}
                      title="Add local files directly into staging pool"
                    >
                      <PlusIcon size={10} />
                      <span>Add Files</span>
                    </button>
                  </div>

                  <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                    <label className="search-box" style={{ height: 27 }}>
                      <SearchIcon size={12} color="var(--ink-3)" />
                      <input
                        type="text"
                        value={poolSearch}
                        onChange={(e) => setPoolSearch(e.target.value)}
                        placeholder="Filter staged items…"
                        aria-label="Filter staged items"
                      />
                    </label>
                    <button
                      type="button"
                      className="btn xs"
                      onClick={() => {
                        const visIds = visiblePool.map((it) => it.id);
                        const allChecked =
                          visIds.length > 0 && visIds.every((id) => checkedIds.includes(id));
                        setCheckedIds(allChecked ? [] : visIds);
                      }}
                    >
                      Select All ({visiblePool.length})
                    </button>
                  </div>

                  {/* Read-only Peek Banner (CD-11: checkboxes remain 100% unchanged!) */}
                  {peekMember && (
                    <div
                      style={{
                        padding: "5px 8px",
                        borderRadius: 7,
                        background: "var(--sig-cyan-sub)",
                        border: "1px solid var(--sig-cyan-bdr)",
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        fontSize: 10,
                        color: "var(--sig-cyan)",
                      }}
                    >
                      <span>
                        Read-only Peek: highlighting {peekMember.display_name}&rsquo;s{" "}
                        {analyzed.routable.filter((it) => (routes[it.id] || []).includes(peekMember.user_id)).length}{" "}
                        assigned items (checkboxes unchanged)
                      </span>
                      <button
                        type="button"
                        className="mono"
                        style={{ color: "var(--ink-1)" }}
                        onClick={() => setPeekUserId(null)}
                      >
                        Show All ×
                      </button>
                    </div>
                  )}
                </div>

                <div className="pool-list">
                  {visiblePool.length === 0 ? (
                    <div style={{ padding: "24px 12px", textAlign: "center", color: "var(--ink-3)", fontSize: 11.5 }}>
                      {poolFilter === "unassigned" && unassignedItems.length === 0 && analyzed.routable.length > 0 ? (
                        <>
                          <span style={{ color: "var(--sig-em)", fontWeight: 600 }}>
                            All {analyzed.routable.length} clean items are routed.
                          </span>{" "}
                          Switch to <strong>All ({analyzed.routable.length})</strong> to inspect or click{" "}
                          <strong>Beam All</strong>.
                        </>
                      ) : (
                        "No items match this filter."
                      )}
                    </div>
                  ) : (
                    visiblePool.map((it) => {
                      const isChecked = checkedIds.includes(it.id);
                      const assignedUsers = routes[it.id] ?? [];
                      const isOverridden = overriddenIds.includes(it.id);
                      const isPeeked = Boolean(peekUserId && assignedUsers.includes(peekUserId));
                      const isDimmed = Boolean(peekUserId && !isPeeked);
                      const availability = analyzed.availabilityById[it.id];

                      return (
                        <div
                          key={it.id}
                          className={`pool-row${isChecked ? " checked" : ""}${
                            isDimmed ? " dimmed" : ""
                          }${isPeeked ? " peeked" : ""}${
                            isOverridden ? " secret-overridden" : ""
                          }`}
                          draggable
                          onDragStart={(e) => handleRowDragStart(e, it.id)}
                          onClick={(e) => handleRowClick(it.id, e.shiftKey)}
                        >
                          <span className={`row-chk${isChecked ? " on" : ""}`}>
                            {isChecked && <CheckIcon size={10} />}
                          </span>

                          {renderItemBadge(it)}

                          <div style={{ flex: 1, minWidth: 0 }}>
                            <div
                              style={{
                                fontSize: 11.5,
                                fontWeight: 580,
                                display: "flex",
                                alignItems: "center",
                                gap: 5,
                              }}
                            >
                              <span className="trunc">{itemTitle(it)}</span>
                              {isOverridden && (
                                <span
                                  className="btn xs amb"
                                  style={{ height: 16, fontSize: 8.5, padding: "0 4px", cursor: "default" }}
                                >
                                  SECRET · 15m
                                </span>
                              )}
                              {spacesEnabled && itemSpace(it) === "personal" && (
                                <span className="space-pip personal">Personal</span>
                              )}
                            </div>
                            <div
                              className="mono trunc"
                              style={{
                                fontSize: 9.5,
                                color: "var(--ink-3)",
                                display: "flex",
                                alignItems: "center",
                                gap: 5,
                                marginTop: 1,
                              }}
                            >
                              <span>
                                {it.total_size_bytes > 0 ? formatBytes(it.total_size_bytes) : it.primary_type} ·{" "}
                                {it.origin_device_name}
                              </span>
                              {availability === "RemoteOnline" && (
                                <span
                                  style={{
                                    color: "var(--sig-amber)",
                                    padding: "0 4px",
                                    borderRadius: 4,
                                    background: "var(--sig-amber-sub)",
                                  }}
                                >
                                  Fetch from {it.origin_device_name} · {formatBytes(it.total_size_bytes)}
                                </span>
                              )}
                            </div>
                          </div>

                          {/* Assigned Teammate Badges + Hover '+' Overlap Trigger */}
                          <div
                            style={{ display: "flex", alignItems: "center", gap: 3, flexShrink: 0 }}
                            onClick={(e) => e.stopPropagation()}
                          >
                            {assignedUsers.map((uid) => {
                              const m = recipients.find((x) => x.user_id === uid);
                              if (!m) return null;
                              const pal = slotColorPair(m.color_slot);
                              const pinnedDevId = deviceOnlyRoutes[it.id]?.[uid];
                              const pinnedDev = pinnedDevId
                                ? m.devices.find((d) => d.device_id === pinnedDevId)
                                : null;
                              return (
                                <span
                                  key={uid}
                                  className="recip-tag"
                                  style={{
                                    background: pal.bg,
                                    color: pal.fg,
                                    border: `1px solid ${pal.bdr}`,
                                  }}
                                >
                                  <span>
                                    {m.initials}
                                    {pinnedDev ? `·${pinnedDev.device_name.split(" ")[0]}` : ""}
                                  </span>
                                  <button
                                    type="button"
                                    aria-label={`Remove ${m.display_name}`}
                                    title={`Remove ${m.display_name}`}
                                    style={{ color: "inherit", opacity: 0.8, lineHeight: 1 }}
                                    onClick={() => unrouteOne(it.id, uid)}
                                  >
                                    ×
                                  </button>
                                </span>
                              );
                            })}

                            <button
                              type="button"
                              className={`overlap-trigger${openOverlapItemId === it.id ? " open" : ""}`}
                              title="Inline overlap toggle"
                              aria-label="Toggle recipients for this item"
                              onClick={() =>
                                setOpenOverlapItemId((cur) => (cur === it.id ? null : it.id))
                              }
                            >
                              <PlusIcon size={10} />
                            </button>
                          </div>

                          {/* Inline Overlap Toggle Strip ([✓ ML][AR][PN]) */}
                          {openOverlapItemId === it.id && (
                            <div
                              className="overlap-strip"
                              onClick={(e) => e.stopPropagation()}
                            >
                              {recipients.map((m) => {
                                const active = assignedUsers.includes(m.user_id);
                                return (
                                  <button
                                    key={m.user_id}
                                    type="button"
                                    className={`btn xs${active ? " cyan-pri" : ""}`}
                                    onClick={() => toggleItemRouteForUser(it.id, m.user_id)}
                                  >
                                    {active ? "✓ " : ""}
                                    {m.initials}
                                  </button>
                                );
                              })}
                              <button
                                type="button"
                                className="btn xs icon-only"
                                style={{ width: 18 }}
                                aria-label="Close overlap strip"
                                onClick={() => setOpenOverlapItemId(null)}
                              >
                                <CloseIcon size={9} />
                              </button>
                            </div>
                          )}
                        </div>
                      );
                    })
                  )}

                  {/* CD-15: Auto-Quarantined RemoteOffline (>10 MB) Drawer */}
                  {analyzed.quarantinedOffline.length > 0 && (
                    <div
                      style={{
                        marginTop: 8,
                        borderRadius: 10,
                        border: "1px dashed var(--rim-hi)",
                        background: "var(--surface-well)",
                        padding: "7px 9px",
                        display: "flex",
                        flexDirection: "column",
                        gap: 5,
                      }}
                    >
                      <button
                        type="button"
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          width: "100%",
                        }}
                        onClick={() => setOfflineDrawerExpanded((v) => !v)}
                      >
                        <span className="mono" style={{ fontSize: 10, color: "var(--sig-amber)", fontWeight: 600 }}>
                          ○ {analyzed.quarantinedOffline.length} item
                          {analyzed.quarantinedOffline.length === 1 ? "" : "s"} on offline device (&gt;10 MB) — auto-quarantined
                        </span>
                        <ChevronDownIcon size={11} />
                      </button>
                      {offlineDrawerExpanded &&
                        analyzed.quarantinedOffline.map((offItem) => (
                          <div
                            key={offItem.id}
                            style={{
                              display: "flex",
                              alignItems: "center",
                              justifyContent: "space-between",
                              gap: 8,
                              fontSize: 10.5,
                            }}
                          >
                            <span className="trunc" style={{ color: "var(--ink-2)" }}>
                              {itemTitle(offItem)} ({offItem.origin_device_name} ·{" "}
                              {formatBytes(offItem.total_size_bytes)})
                            </span>
                            <button
                              type="button"
                              className="btn xs"
                              onClick={() =>
                                setLocalStagedIds((prev) => prev.filter((id) => id !== offItem.id))
                              }
                            >
                              Remove
                            </button>
                          </div>
                        ))}
                    </div>
                  )}
                </div>
              </div>

              {/* RIGHT PANE: Verified Person -> Devices Cards (CD-11 Zero-Mode-Confusion!) */}
              <div className="dispatch-right">
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                  <span className="caps">
                    Verified Teammates ({recipients.length})
                  </span>
                  <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                    Click header to peek · Drop onto card/device
                  </span>
                </div>

                {recipients.length === 0 ? (
                  <div
                    style={{
                      padding: "24px 14px",
                      borderRadius: 14,
                      border: "1px dashed var(--rim-hi)",
                      textAlign: "center",
                      color: "var(--ink-3)",
                      fontSize: 11.5,
                    }}
                  >
                    Create or join a LAN Team Circle in the Team popover to dispatch items to teammates.
                  </div>
                ) : (
                  recipients.map((member, mIdx) => {
                    const assigned = analyzed.routable.filter((it) =>
                      (routes[it.id] || []).includes(member.user_id),
                    );
                    const totalBytes = assigned.reduce((sum, it) => sum + (it.total_size_bytes || 0), 0);
                    const pal = slotColorPair(member.color_slot);
                    const isPeeking = peekUserId === member.user_id;
                    const checkedDevs = selectedDevicesByUser[member.user_id] ?? [];
                    const isCardDragOver =
                      dragOverTarget?.userId === member.user_id && !dragOverTarget.deviceId;

                    return (
                      <article
                        key={member.user_id}
                        className={`person-card${isPeeking ? " peeking" : ""}${
                          isCardDragOver ? " drag-over" : ""
                        }`}
                        onDragOver={(e) => {
                          e.preventDefault();
                          setDragOverTarget({ userId: member.user_id });
                        }}
                        onDragLeave={() => {
                          if (dragOverTarget?.userId === member.user_id && !dragOverTarget.deviceId) {
                            setDragOverTarget(null);
                          }
                        }}
                        onDrop={(e) => handleDropOnTarget(e, member.user_id)}
                      >
                        {/* Header = Read-Only Peek/Highlight ONLY (CD-11) */}
                        <div
                          className="person-head"
                          title={`Read-only Peek: highlight ${member.display_name}'s assigned items (never mutates checkboxes)`}
                          onClick={() =>
                            setPeekUserId((cur) => (cur === member.user_id ? null : member.user_id))
                          }
                        >
                          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                            <span
                              className="avatar-2"
                              style={{
                                background: pal.bg,
                                color: pal.fg,
                                border: `1px solid ${pal.bdr}`,
                              }}
                            >
                              {member.initials}
                            </span>
                            <div style={{ minWidth: 0 }}>
                              <div style={{ fontSize: 12.5, fontWeight: 620, display: "flex", alignItems: "center", gap: 5 }}>
                                <span className="trunc">{member.display_name}</span>
                                <span className="mono" style={{ fontSize: 9, color: "var(--ink-3)", textTransform: "uppercase" }}>
                                  {member.role === "co_host" ? "CoHost" : member.role}
                                </span>
                              </div>
                              <div className="mono trunc" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                                {assigned.length} item{assigned.length === 1 ? "" : "s"}
                                {totalBytes > 0 ? ` · ${formatBytes(totalBytes)}` : ""} ·{" "}
                                {member.fingerprint_short}
                              </div>
                            </div>
                          </div>

                          <div
                            style={{ flexShrink: 0 }}
                            onClick={(e) => e.stopPropagation()}
                          >
                            {checkedIds.length > 0 ? (
                              <button
                                type="button"
                                className="btn sm cyan-pri"
                                onClick={() => assignCheckedToUser(member.user_id)}
                              >
                                <span>+ Add {checkedIds.length}</span>
                                {mIdx < 9 && (
                                  <span className="mono" style={{ opacity: 0.75 }}>
                                    {mIdx + 1}
                                  </span>
                                )}
                              </button>
                            ) : unassignedItems.length > 0 ? (
                              <button
                                type="button"
                                className="btn sm"
                                onClick={() => assignRestToUser(member.user_id)}
                              >
                                <span>+ Rest ({unassignedItems.length})</span>
                                {mIdx < 9 && (
                                  <span className="mono" style={{ opacity: 0.65 }}>
                                    ⇧{mIdx + 1}
                                  </span>
                                )}
                              </button>
                            ) : (
                              <span className="mono" style={{ fontSize: 10, color: "var(--sig-em)" }}>
                                Ready ✓
                              </span>
                            )}
                          </div>
                        </div>

                        {/* Device Chips (toggle inclusion OR drop directly onto 1 device!) */}
                        <div className="dev-chips">
                          {member.devices.map((dev) => {
                            const devChecked = checkedDevs.includes(dev.device_id);
                            const isChipDragOver =
                              dragOverTarget?.userId === member.user_id &&
                              dragOverTarget.deviceId === dev.device_id;
                            return (
                              <button
                                key={dev.device_id}
                                type="button"
                                className={`dev-chip${devChecked ? " on" : ""}${
                                  !dev.online ? " offline" : ""
                                }${isChipDragOver ? " drag-over" : ""}`}
                                title={`Toggle ${dev.device_name} or drop items to route exclusively to this device`}
                                onClick={() => {
                                  setSelectedDevicesByUser((prev) => {
                                    const cur = prev[member.user_id] ?? [];
                                    const next = cur.includes(dev.device_id)
                                      ? cur.filter((id) => id !== dev.device_id)
                                      : [...cur, dev.device_id];
                                    return { ...prev, [member.user_id]: next };
                                  });
                                }}
                                onDragOver={(e) => {
                                  e.preventDefault();
                                  e.stopPropagation();
                                  setDragOverTarget({
                                    userId: member.user_id,
                                    deviceId: dev.device_id,
                                  });
                                }}
                                onDragLeave={(e) => {
                                  e.stopPropagation();
                                  if (dragOverTarget?.deviceId === dev.device_id) {
                                    setDragOverTarget(null);
                                  }
                                }}
                                onDrop={(e) =>
                                  handleDropOnTarget(e, member.user_id, dev.device_id)
                                }
                              >
                                <span
                                  style={{
                                    width: 12,
                                    display: "inline-flex",
                                    justifyContent: "center",
                                    color: devChecked ? "var(--sig-cyan)" : "var(--ink-3)",
                                  }}
                                >
                                  {devChecked ? <CheckIcon size={10} /> : null}
                                </span>
                                <span className={`dot${dev.online ? "" : " off"}`} style={{ width: 5, height: 5 }} />
                                <PlatformIcon platform={dev.platform} size={11} />
                                <span>{dev.device_name}</span>
                                <span className="mono" style={{ fontSize: 9, color: "var(--ink-3)" }}>
                                  {dev.online
                                    ? dev.latency_ms != null
                                      ? `${dev.latency_ms.toFixed(1)}ms`
                                      : "LAN"
                                    : "Offline"}
                                </span>
                              </button>
                            );
                          })}
                        </div>

                        {/* Optional Private Per-Recipient Note (zero cross-recipient leak!) */}
                        <input
                          type="text"
                          value={notesByUser[member.user_id] ?? ""}
                          onChange={(e) =>
                            setNotesByUser((prev) => ({
                              ...prev,
                              [member.user_id]: e.target.value,
                            }))
                          }
                          placeholder={`Private note for ${member.display_name.split(" ")[0]}…`}
                          aria-label={`Private note for ${member.display_name}`}
                          style={{
                            fontSize: 10.5,
                            padding: "4px 8px",
                            borderRadius: 7,
                            background: "var(--surface-well)",
                            border: "1px solid var(--rim-lo)",
                            color: "var(--ink-2)",
                          }}
                        />
                      </article>
                    );
                  })
                )}
              </div>
            </div>

            {/* FOOTER: Routing Summary + TTL + Clear Routes + Beam All */}
            <footer className="dispatch-foot">
              <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
                <span className="mono" style={{ fontSize: 10.5, color: "var(--ink-2)" }}>
                  {toastMsg ||
                    `${routedCount}/${analyzed.routable.length} routed${
                      overlapCount > 0 ? ` (${overlapCount} overlapping)` : ""
                    } · ${dispatchTotals.activeMembers} teammate${
                      dispatchTotals.activeMembers === 1 ? "" : "s"
                    } · ${dispatchTotals.totalDevices} device${
                      dispatchTotals.totalDevices === 1 ? "" : "s"
                    }`}
                </span>

                <label style={{ display: "inline-flex", alignItems: "center", gap: 5, fontSize: 10.5, color: "var(--ink-3)" }}>
                  <span>TTL:</span>
                  <select
                    value={overriddenIds.length > 0 ? 900 : ttlSecs}
                    disabled={overriddenIds.length > 0}
                    onChange={(e) => setTtlSecs(Number(e.target.value))}
                    style={{
                      background: "var(--surface-well)",
                      color: overriddenIds.length > 0 ? "var(--sig-amber)" : "var(--ink-1)",
                      border: "1px solid var(--rim)",
                      borderRadius: 7,
                      padding: "2px 7px",
                      fontSize: 10.5,
                      fontFamily: "var(--font-mono)",
                    }}
                  >
                    {TTL_OPTIONS.map((opt) => (
                      <option key={opt.secs} value={opt.secs}>
                        {opt.label}
                      </option>
                    ))}
                  </select>
                </label>
              </div>

              <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                <button
                  type="button"
                  className="btn sm"
                  disabled={routedCount === 0}
                  onClick={() => {
                    setRoutes({});
                    setDeviceOnlyRoutes({});
                    setCheckedIds([]);
                    setPeekUserId(null);
                  }}
                >
                  Clear Routes
                </button>
                <button
                  type="button"
                  className="btn sm cyan-pri"
                  disabled={dispatchTotals.totalDevices === 0 || beaming || !activeCircle}
                  onClick={() => void launchBeamAll()}
                  title="Send independent push-only offers (⌘↵)"
                >
                  <TeamDiamondMark size={10} />
                  <span>
                    {beaming
                      ? "Beaming…"
                      : `Beam All (${dispatchTotals.totalDevices} Device${
                          dispatchTotals.totalDevices === 1 ? "" : "s"
                        })`}
                  </span>
                  <span className="mono" style={{ opacity: 0.78 }}>
                    ⌘↵
                  </span>
                </button>
              </div>
            </footer>
          </>
        )}
      </div>
    </div>
  );
}
