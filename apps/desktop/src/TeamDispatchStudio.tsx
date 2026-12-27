import { needsAttachment } from "./clipboard-policy";
import {
  useCallback,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
  type ReactNode,
} from "react";
import {
  activeTeam,
  deliverySummary,
  hasVerification,
  isItemId,
  isTerminalState,
  itemRevision,
  membershipKey,
  needsReconfirmation,
  readUndoSeconds,
  recheckSend,
  recordDelivery,
  retryable,
  retryReview,
  saveUndoSeconds,
  screenTeamItems,
  selectedRoutes,
  teammates,
  undoChoices,
  updateDelivery,
  type Delivery,
  type Findings,
  type ReviewedSend,
} from "./team-sender";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import { getCurrentWindow } from "@tauri-apps/api/window";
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
  TeamDispatchStudioProps,
} from "./types";

export type { TeamDispatchStudioProps } from "./types";

type PoolFilter = "unassigned" | "all" | "image" | "file" | "code" | "link";


const TTL_OPTIONS: readonly { secs: number; label: string }[] = [
  { secs: 900, label: "15 minutes" },
  { secs: 14_400, label: "4 hours" },
  { secs: 57_600, label: "16 hours" },
  { secs: 0, label: "Never" },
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
      <span className="kind-badge k-pdf mono" style={{ fontSize: 12 }}>
        {ext || <FileIcon size={13} color="var(--sig-rose)" />}
      </span>
    );
  }
  if (item.is_code_snippet) {
    return (
      <span className="kind-badge k-code mono" style={{ fontSize: 12 }}>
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
    return "One-time code";
  }
  if (item.file_name) return item.file_name;
  if (item.url_title) return item.url_title;
  if (item.color_info) return item.color_info.hex.toUpperCase();
  return item.preview_text.replace(/\s+/g, " ").trim().slice(0, 80) || item.primary_type;
}

function computeReceiptProgress(receipt: TeamDispatchBatchReceiptDto): {
  activeDevices: number;
  totalDevices: number;
  percent: number;
} {
  const totalDevices = receipt.device_receipts.length;
  let activeDevices = 0;
  let progress = 0;
  for (const r of receipt.device_receipts) {
    if (!isTerminalState(r.state)) activeDevices += 1;
    if (hasVerification(r)) {
      progress += r.accepted_item_count / r.item_count;
    } else if (r.state === "Streaming" && r.total_bytes > 0) {
      // Reserve completion for the native verification receipt.
      progress += Math.min(0.99, r.transferred_bytes / r.total_bytes);
    }
  }
  return {
    activeDevices,
    totalDevices,
    percent: totalDevices ? Math.floor(progress * 100 / totalDevices) : 0,
  };
}

/** The devices a person gets things on unless others are picked: those online, or else the first. */
function defaultDeviceIds(member: TeamCircleDto["members"][number]): string[] {
  const online = member.devices.filter(d => d.online);
  return (online.length ? online : member.devices.slice(0, 1)).map(d => d.device_id);
}

type PendingSend = {
  review: ReviewedSend;
  retryId?: string;
  step: "confirm" | "undo" | "checking" | "sending";
};

export function TeamDispatchStudio(props: TeamDispatchStudioProps) {
  // Keep a minimized delivery alive. A normal close discards all private draft
  // state. Polling may produce fresh arrays with exactly the same selection.
  const key = JSON.stringify([props.activeCircleId, [...new Set(props.stagedItemIds)].sort(), props.initialRecipientId ?? null]);
  const [minimizedKey, setMinimizedKey] = useState<string | null>(null);
  const clearBar = useEffectEvent(() => props.onMinimizeToBar?.(null));
  useLayoutEffect(() => {
    if (minimizedKey && (props.open || minimizedKey !== key)) {
      setMinimizedKey(null);
      clearBar();
    }
  }, [props.open, key]);
  if (!props.open && minimizedKey !== key) return null;
  return (
    <CircleSession key={key} {...props} onMinimizeToBar={props.onMinimizeToBar && (summary => {
      setMinimizedKey(summary ? key : null);
      props.onMinimizeToBar?.(summary);
    })} />
  );
}

function CircleSession(props: TeamDispatchStudioProps) {
  const circles = props.circles.filter(activeTeam);
  const [chosen, setChosen] = useState<string | null>(props.activeCircleId ?? circles[0]?.team_circle_id ?? null);
  const selected = chosen ?? circles[0]?.team_circle_id;
  const activeCircle = circles.find(c => c.team_circle_id === selected) ?? null;
  useEffect(() => {
    if (!chosen && selected) setChosen(selected);
  }, [chosen, selected]);
  return <Sender key={selected} {...props} circles={circles} activeCircle={activeCircle} switchCircle={setChosen} />;
}

function Sender({
  open,
  onClose,
  stagedItemIds,
  initialRecipientId,
  items,
  circles,
  activeCircle,
  switchCircle,
  workSafe,
  onMinimizeToBar,
  onBatchCreated,
}: TeamDispatchStudioProps & { activeCircle: TeamCircleDto | null; switchCircle: (id: string) => void }) {
  const [circleMenuOpen, setCircleMenuOpen] = useState(false);
  const membership = membershipKey(activeCircle);
  const recipients = useMemo(() => activeCircle ? teammates(activeCircle) : [], [activeCircle]);

  const initialRecipient = recipients.find(member => member.user_id === initialRecipientId);

  // Staged item list (initialized from stagedItemIds; user can remove offline items or add files)
  const [localStagedIds, setLocalStagedIds] = useState(() => [...new Set(stagedItemIds)]);
  const [extraItems, setExtraItems] = useState<PasteItemDto[]>([]);

  // Peers & Spaces state for RemoteOnline/RemoteOffline & Layer 6 Personal Space Guard
  const [peers, setPeers] = useState<PeerDto[]>([]);
  const [spacesEnabled, setSpacesEnabled] = useState(false);

  // 6-Layer Shield findings + 4s 2-step click override state
  const [scan, setScan] = useState<{ key: string; findings: Findings | null } | null>(null);
  const [rescan, setRescan] = useState(0);
  const [shieldExpanded, setShieldExpanded] = useState(false);
  const [confirmOverrideId, setConfirmOverrideId] = useState<string | null>(null);
  const [overriddenIds, setOverriddenIds] = useState<string[]>([]);
  const [offlineDrawerExpanded, setOfflineDrawerExpanded] = useState(true);

  // Zero-Mode-Confusion Split-Route state (CD-11)
  const [poolFilter, setPoolFilter] = useState<PoolFilter>("all");
  const [poolSearch, setPoolSearch] = useState("");
  const [checkedIds, setCheckedIds] = useState<string[]>([]);
  const [lastCheckedAnchor, setLastCheckedAnchor] = useState<string | null>(null);
  const [routes, setRoutes] = useState<Record<string, string[]>>(() => // itemId -> userId[]
    initialRecipient ? Object.fromEntries(localStagedIds.map(id => [id, [initialRecipient.user_id]])) : {});
  const [deviceOnlyRoutes, setDeviceOnlyRoutes] = useState<Record<string, Record<string, string>>>({}); // itemId -> { userId: deviceId }
  const [selectedDevicesByUser, setSelectedDevicesByUser] = useState<Record<string, string[]>>(() =>
    initialRecipient ? { [initialRecipient.user_id]: defaultDeviceIds(initialRecipient) } : {});
  const [notesByUser, setNotesByUser] = useState<Record<string, string>>({});
  const [peekUserId, setPeekUserId] = useState<string | null>(null);
  const [openOverlapItemId, setOpenOverlapItemId] = useState<string | null>(null);
  const [dragOverTarget, setDragOverTarget] = useState<{ userId: string; deviceId?: string } | null>(null);

  // Dispatch TTL & Phase (staging -> matrix)
  const [ttlSecs, setTtlSecs] = useState<number>(14_400);
  const [phase, setPhase] = useState<"staging" | "matrix">("staging");
  const [delivery, setDelivery] = useState<Delivery | null>(null);
  const receipt = delivery?.receipt;
  const [error, setError] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [undoSeconds, setUndoSeconds] = useState(readUndoSeconds);
  const [pending, setPending] = useState<PendingSend | null>(null);
  const [remaining, setRemaining] = useState<number>(undoSeconds);
  const [listening, setListening] = useState(false);
  const [listenFailed, setListenFailed] = useState(false);
  const [cancelling, setCancelling] = useState<string[]>([]);
  const earlyReceipts = useRef<TeamDispatchBatchReceiptDto[] | null>(null);
  const mounted = useRef(false);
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

  useLayoutEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  useEffect(() => {
    void api.getStatus().then(s => setPeers(s.peers), () => {});
    void api.getSpacesState().then(sp => setSpacesEnabled(sp.enabled), () => {});
  }, []);

  const lastMembership = useRef(membership);
  useLayoutEffect(() => {
    if (lastMembership.current !== membership) {
      lastMembership.current = membership;
      setRoutes({});
      setDeviceOnlyRoutes({});
      setNotesByUser({});
      setSelectedDevicesByUser({});
      setCheckedIds([]);
      setPeekUserId(null);
      setOpenOverlapItemId(null);
      setConfirmOverrideId(null);
      setOverriddenIds([]);
      draggedIdsRef.current = [];
      setError("Team membership changed. Choose your recipients again.");
    }
  }, [membership]);

  // Subscribe before enabling Send. Native events can beat the command reply.
  useEffect(() => {
    let disposed = false;
    const stop = api.onTeamReceiptUpdated(update => {
      if (disposed) return;
      earlyReceipts.current?.push(update);
      setDelivery(prev => prev ? updateDelivery(prev, update) : null);
    });
    void stop.then(() => { if (!disposed) setListening(true); }, () => {
      if (!disposed) setListenFailed(true);
    });
    return () => {
      disposed = true;
      void stop.then(unlisten => unlisten(), () => {});
    };
  }, []);

  const updateBar = useEffectEvent((batch: TeamDispatchBatchReceiptDto) => {
    onMinimizeToBar?.({ batchId: batch.batch_id, ...computeReceiptProgress(batch) });
  });
  useEffect(() => {
    if (!open && receipt) updateBar(receipt);
  }, [open, receipt]);

  // All available items by ID
  const allItemMap = useMemo(() => {
    const map = new Map<string, PasteItemDto>();
    for (const it of extraItems) map.set(it.id, it);
    for (const it of items) map.set(it.id, it);
    return map;
  }, [items, extraItems]);

  // Once the live list takes ownership, a later deletion must not resurrect a stale file.
  useEffect(() => {
    if (!extraItems.length) return;
    const live = new Set(items.map(item => item.id));
    if (extraItems.some(item => live.has(item.id))) {
      setExtraItems(prev => prev.filter(item => !live.has(item.id)));
    }
  }, [items, extraItems]);

  const stagedItems: PasteItemDto[] = useMemo(
    () =>
      localStagedIds
        .map((id) => allItemMap.get(id))
        .filter((x): x is PasteItemDto => Boolean(x)),
    [localStagedIds, allItemMap],
  );

  const revisions = useMemo(() => new Map(stagedItems.map(it => [it.id, itemRevision(it)])), [stagedItems]);
  const missingIds = localStagedIds.filter(id => !revisions.has(id));
  const scanKey = useMemo(() => JSON.stringify([rescan, workSafe, spacesEnabled, [...revisions]]),
    [rescan, workSafe, spacesEnabled, revisions]);
  const backendFindings = scan?.key === scanKey ? scan.findings : undefined;
  const screenReady = !!backendFindings && !missingIds.length;
  const lastRevisions = useRef(revisions);
  useLayoutEffect(() => {
    const previous = lastRevisions.current;
    lastRevisions.current = revisions;
    const stale = [...previous.keys()].filter(id => previous.get(id) !== revisions.get(id));
    if (!stale.length) return;
    const keep = (id: string) => !stale.includes(id);
    setOverriddenIds(prev => prev.filter(keep));
    setCheckedIds(prev => prev.filter(keep));
    setRoutes(prev => Object.fromEntries(Object.entries(prev).filter(([id]) => keep(id))));
    setDeviceOnlyRoutes(prev => Object.fromEntries(Object.entries(prev).filter(([id]) => keep(id))));
    setConfirmOverrideId(null);
    draggedIdsRef.current = [];
    setError("Your items changed. Review the selection again.");
  }, [revisions]);

  const runScan = useEffectEvent(() => screenTeamItems([...revisions.keys()]));
  useEffect(() => {
    if (!stagedItems.length) return;
    let cancelled = false;
    void runScan().then(findings => {
      if (!cancelled) setScan({ key: scanKey, findings });
    }, () => {
      if (!cancelled) setScan({ key: scanKey, findings: null });
    });
    return () => { cancelled = true; };
  }, [scanKey, stagedItems.length]);

  // Combine local deterministic 6-Layer Shield + backend findings + remote attachment availability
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
      for (const bf of backendFindings?.[it.id] ?? []) merged.push(bf);
      findingsById[it.id] = merged;

      const hasPendingOcr =
        it.primary_type === "Image" &&
        (it.ocr_status === "pending" ||
          merged.some((f) => f.rule_id === "PendingOcrAdvisory"));
      if (hasPendingOcr) pendingOcrItems.push(it);

      const requiresDownload = needsAttachment(it);
      const originOnline = peerOnlineMap.get(it.origin_device_id) ?? true;
      const availability: BlobAvailability = !requiresDownload
        ? "LocalCached"
        : originOnline
          ? "RemoteOnline"
          : "RemoteOffline";
      availabilityById[it.id] = availability;

      const hasBlock = merged.some((f) => f.severity === "block");
      const isOverridden = overriddenIds.includes(it.id) && merged.every(f => f.overridable);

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

  const planRoutes = selectedRoutes({
    recipients, routable: analyzed.routable, routes, pins: deviceOnlyRoutes,
    devices: selectedDevicesByUser, notes: notesByUser, overrides: overriddenIds,
  });
  const totalDevices = planRoutes?.length ?? 0;
  const activeMembers = new Set(planRoutes?.map(r => r.recipient_user_id)).size;
  const canSend = !!activeCircle && !!totalDevices && screenReady && listening && !adding && !pending && !checkedIds.length;

  const handleSwitchCircle = (id: string) => {
    setCircleMenuOpen(false);
    if (id !== activeCircle?.team_circle_id) switchCircle(id);
  };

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
      showToast("Included for 15 minutes. Check the recipients before sending.");
    },
    [confirmOverrideId, showToast],
  );

  const selectDefaults = useCallback((userId: string) => {
    const member = recipients.find(m => m.user_id === userId);
    if (!member) return;
    setSelectedDevicesByUser(prev => {
      if (prev[userId]?.length) return prev;
      return { ...prev, [userId]: defaultDeviceIds(member) };
    });
  }, [recipients]);

  // Gesture 1: Select -> Assign (additive, never steals!)
  const assignCheckedToUser = useCallback(
    (userId: string, deviceId?: string) => {
      if (checkedIds.length === 0) return;
      if (!deviceId) selectDefaults(userId);
      else if (!analyzed.routable.some(it => routes[it.id]?.includes(userId))) {
        setSelectedDevicesByUser(prev => ({ ...prev, [userId]: [deviceId] }));
      }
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
    [checkedIds, recipients, showToast, selectDefaults, analyzed.routable, routes],
  );

  // Explicit + Rest (N) (⇧1–9): ONLY when checked == 0 && unassigned > 0
  const assignRestToUser = useCallback(
    (userId: string) => {
      if (checkedIds.length > 0 || unassignedItems.length === 0) return;
      selectDefaults(userId);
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
    [checkedIds.length, unassignedItems, recipients, showToast, selectDefaults],
  );

  const toggleItemRouteForUser = useCallback((itemId: string, userId: string) => {
    if (!routes[itemId]?.includes(userId)) selectDefaults(userId);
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
  }, [routes, selectDefaults]);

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

  function togglePerson(userId: string, assigned: PasteItemDto[]) {
    if (checkedIds.length) return assignCheckedToUser(userId);
    if (assigned.length) {
      for (const item of assigned) unrouteOne(item.id, userId);
      setSelectedDevicesByUser(prev => ({ ...prev, [userId]: [] }));
      return;
    }
    selectDefaults(userId);
    setRoutes(prev => {
      const next = { ...prev };
      for (const item of visiblePool) next[item.id] = [...(prev[item.id] ?? []), userId];
      return next;
    });
  }

  function toggleDevice(userId: string, deviceId: string, assigned: PasteItemDto[]) {
    if (checkedIds.length) {
      pinToDevice(userId, deviceId, checkedIds);
      assignCheckedToUser(userId, deviceId);
      return;
    }
    if (!assigned.length) {
      togglePerson(userId, assigned);
      setSelectedDevicesByUser(prev => ({ ...prev, [userId]: [deviceId] }));
      return;
    }

    const pinned = assigned.filter(it => deviceOnlyRoutes[it.id]?.[userId] === deviceId);
    const current = selectedDevicesByUser[userId] ?? [];
    const removing = current.includes(deviceId) || pinned.length > 0;
    for (const item of pinned) unrouteOne(item.id, userId);
    setSelectedDevicesByUser(prev => ({
      ...prev, [userId]: removing ? current.filter(id => id !== deviceId) : [...current, deviceId],
    }));
  }

  function pinToDevice(userId: string, deviceId: string, ids: string[]) {
    setDeviceOnlyRoutes(prev => {
      const next = { ...prev };
      for (const id of ids) next[id] = { ...next[id], [userId]: deviceId };
      return next;
    });
  }

  function beginSend(retryId?: string) {
    if (!activeCircle || !activeTeam(activeCircle) || !backendFindings || !screenReady || !listening || pending || adding) return;
    const review: ReviewedSend | null = retryId
      ? delivery && retryReview(delivery, retryId)
      : canSend && planRoutes ? {
          plan: { team_circle_id: activeCircle.team_circle_id, ttl_secs: overriddenIds.length ? 900 : ttlSecs, routes: planRoutes },
          membership, revisions, shield: backendFindings,
        } : null;
    if (!review) return;
    const ids = new Set(review.plan.routes.flatMap(route => route.item_ids));
    const selected = analyzed.routable.filter(it => ids.has(it.id));
    if (review.membership !== membership || selected.length !== ids.size ||
      selected.some(item => revisions.get(item.id) !== review.revisions.get(item.id))) {
      setError("Items or recipients changed. Start a new send.");
      return;
    }
    const confirm = review.plan.routes.some(r => !!r.note || !!r.overridden_secret_item_ids?.length) ||
      selected.some(item => needsReconfirmation(item, analyzed.findingsById[item.id]));
    setError(null);
    setRemaining(undoSeconds);
    setPending({ review, retryId, step: confirm ? "confirm" : "undo" });
  }

  // The only path to dispatch, shared by clicks, keyboard shortcuts and retry.
  // The cleanup invalidates even a native recheck already in progress.
  const checking = useRef<AbortController | null>(null);
  function undo() {
    if (earlyReceipts.current) return;
    checking.current?.abort();
    setPending(null);
  }

  const commitSend = useEffectEvent(async (send: PendingSend, signal: AbortSignal) => {
    let failure = "Couldn't check the items or team. Nothing sent. Try again.";
    try {
      const versions = await recheckSend(send.review, signal);
      if (!versions) {
        failure = "The items, safety checks or team changed. Nothing sent. Review the selection again.";
        return;
      }
      if (signal.aborted) return;
      // Closing the main desktop window can hide it without unmounting React.
      if (!await getCurrentWindow().isVisible() || document.hidden || signal.aborted) {
        failure = "The sender was hidden. Nothing sent.";
        return;
      }
      checking.current = null;
      setPending({ ...send, step: "sending" });
      failure = "Send failed. No delivery was confirmed. Check the team and try again.";
      const early: TeamDispatchBatchReceiptDto[] = [];
      earlyReceipts.current = early;
      const receipt = await api.dispatchTeamBatch({ ...send.review.plan, review_versions: versions });
      if (!mounted.current) return;
      failure = "Incomplete delivery receipt. Check with your recipients before sending again.";
      const retryId = send.retryId;
      const created = recordDelivery(send.review, receipt);
      const batch = early.reduce(updateDelivery, created).receipt;
      if (retryId) {
        setDelivery(prev => prev ? recordDelivery(send.review, batch, { delivery: prev, dispatchId: retryId }) : prev);
      } else {
        setDelivery({ ...created, receipt: batch });
        setPhase("matrix");
        if (batch.device_receipts.every(d => !retryable(d) &&
          (d.state !== "AcceptedVerified" || (hasVerification(d) && d.accepted_item_count === d.item_count)))) {
          onBatchCreated?.(batch);
        }
      }
      failure = "";
    } catch {
      // Native errors can contain private paths and clip details.
    } finally {
      if (!signal.aborted && mounted.current) {
        earlyReceipts.current = null;
        setPending(null);
        if (failure) setError(failure);
      }
    }
  });

  useLayoutEffect(() => {
    if (pending?.step !== "checking") return;
    const controller = new AbortController();
    checking.current = controller;
    void commitSend(pending, controller.signal);
    return () => { if (checking.current === controller) controller.abort(); };
  }, [pending]);

  useLayoutEffect(() => {
    if (pending && pending.step !== "sending" && !earlyReceipts.current) {
      undo();
      setError("Your selection changed. Nothing sent.");
    }
  }, [scanKey, membership, open]);

  useEffect(() => {
    if (pending?.step !== "undo") return;
    const end = Date.now() + undoSeconds * 1000;
    const tick = window.setInterval(() => setRemaining(Math.max(1, Math.ceil((end - Date.now()) / 1000))), 250);
    const timer = window.setTimeout(() => {
      setPending(current => current === pending ? { ...current, step: "checking" } : current);
    }, undoSeconds * 1000);
    return () => {
      window.clearInterval(tick);
      window.clearTimeout(timer);
    };
  }, [pending, undoSeconds]);

  useEffect(() => {
    if (!pending || pending.step === "sending") return;
    const stopHiddenSend = () => {
      if (document.hidden) undo();
    };
    document.addEventListener("visibilitychange", stopHiddenSend);
    window.addEventListener("pagehide", undo);
    return () => {
      document.removeEventListener("visibilitychange", stopHiddenSend);
      window.removeEventListener("pagehide", undo);
    };
  }, [pending]);

  async function cancelDispatch(dispatchId: string) {
    setCancelling(prev => [...prev, dispatchId]);
    try {
      await api.cancelTeamDispatch(dispatchId);
      // Only a native receipt can tell us which terminal state won the race.
    } catch {
      setError("Couldn't cancel this delivery. Check its latest status.");
    } finally {
      setCancelling(prev => prev.filter(id => id !== dispatchId));
    }
  }

  async function handleAddFiles() {
    setAdding(true);
    setError(null);
    try {
      const picked = await openFileDialog({ multiple: true, directory: false });
      if (!picked || !mounted.current) return;
      const paths = Array.isArray(picked) ? picked : [picked];
      if (!paths.length) return;
      const staged = await api.stageTeamFiles(paths);
      if (!staged.length || staged.some(item => !isItemId(item.id))) throw new Error("Invalid staged files");
      setExtraItems(prev => [...prev, ...staged]);
      setLocalStagedIds(prev => [...new Set([...prev, ...staged.map(item => item.id)])]);
      setPoolFilter("all");
      setPoolSearch("");
    } catch {
      setError("Couldn't add the files. Choose available local files and try again.");
    } finally {
      setAdding(false);
    }
  }

  function close() {
    if (pending?.step === "sending" || earlyReceipts.current) return;
    undo();
    onClose();
  }

  const onKeyDown = useEffectEvent((e: KeyboardEvent) => {
    if (!open || e.defaultPrevented || e.isComposing || e.repeat) return;
    const mod = e.metaKey || e.ctrlKey;
    if (e.key === "Escape") {
      e.preventDefault();
      if (pending) {
        if (pending.step !== "sending") undo();
      } else if (circleMenuOpen || openOverlapItemId) {
        setCircleMenuOpen(false);
        setOpenOverlapItemId(null);
      } else if (peekUserId) setPeekUserId(null);
      else if (checkedIds.length) setCheckedIds([]);
      else close();
      return;
    }
    if (mod && e.key === "Enter") {
      e.preventDefault();
      if (phase === "staging" && canSend) beginSend();
      return;
    }
    if (pending || adding || phase !== "staging" || mod || e.altKey ||
      document.activeElement?.matches("input, textarea, select, [contenteditable]")) return;
    if (!e.shiftKey && /^[1-9]$/.test(e.key) && checkedIds.length) {
      const target = recipients[Number(e.key) - 1];
      if (target) {
        e.preventDefault();
        assignCheckedToUser(target.user_id);
      }
    } else if (e.shiftKey && /^Digit[1-9]$/.test(e.code) && !checkedIds.length && unassignedItems.length) {
      const target = recipients[Number(e.code.slice(-1)) - 1];
      if (target) {
        e.preventDefault();
        assignRestToUser(target.user_id);
      }
    }
  });
  useEffect(() => {
    const handler = (e: KeyboardEvent) => onKeyDown(e);
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, []);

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
    if (ids.length === 0 || ids.some(id => !analyzed.routable.some(it => it.id === id))) return;
    if (!deviceId) selectDefaults(userId);
    else if (!analyzed.routable.some(it => routes[it.id]?.includes(userId))) {
      setSelectedDevicesByUser(prev => ({ ...prev, [userId]: [deviceId] }));
    }

    setRoutes((prev) => {
      const next = { ...prev };
      for (const cid of ids) {
        const cur = next[cid] ?? [];
        if (!cur.includes(userId)) next[cid] = [...cur, userId];
      }
      return next;
    });

    if (deviceId) pinToDevice(userId, deviceId, ids);
    else setDeviceOnlyRoutes(prev => {
      const next = { ...prev };
      for (const id of ids) {
        next[id] = { ...next[id] };
        delete next[id][userId];
      }
      return next;
    });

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
            <span>Queued · Device offline</span>
          </span>
        );
      case "Offering":
        return (
          <span className="receipt-state-badge mono" style={{ color: "var(--sig-cyan)" }}>
            Offering {dv.item_count} item{dv.item_count === 1 ? "" : "s"}…
          </span>
        );
      case "AwaitingConsent":
        return (
          <span className="receipt-state-badge mono" style={{ color: "var(--sig-amber)" }}>
            Waiting for a response · {dv.item_count} item{dv.item_count === 1 ? "" : "s"}
          </span>
        );
      case "Streaming":
        return (
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <div className="prog-track">
              <div className="prog-fill" style={{ width: `${pct}%` }} />
            </div>
            <span className="mono" style={{ fontSize: 12, color: "var(--sig-cyan)" }}>
              {pct}% · {formatBytes(dv.transferred_bytes)} / {formatBytes(dv.total_bytes)}
            </span>
          </div>
        );
      case "AcceptedVerified":
        if (!hasVerification(dv)) return <span style={{ color: "var(--sig-amber)" }}>Verification unavailable</span>;
        return (
          <span
            className="receipt-state-badge mono"
            style={{ color: "var(--sig-em)", fontWeight: 620, display: "inline-flex", alignItems: "center", gap: 4 }}
          >
            <CheckDoubleIcon active size={13} color="var(--sig-em)" />
            <span>
              Accepted {dv.accepted_item_count}/{dv.item_count}
              {" · Verified"}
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

  const dialog = (content: ReactNode) => (
    <div
      className="dispatch-modal-scrim"
      role="dialog"
      aria-modal="true"
      aria-label="Send to team"
      onClick={(e) => {
        if (e.target === e.currentTarget) close();
      }}
    >
      <div className="dispatch-shell">{content}</div>
    </div>
  );

  if (pending) {
    return dialog(
      <>
        <header className="dispatch-head">
          <strong>{pending.retryId ? "Retry delivery" : "Send to " + activeCircle?.name}</strong>
          <button type="button" className="btn sm icon-only" aria-label="Close sender"
            disabled={pending.step === "sending"} onClick={close}>
            <CloseIcon size={13} />
          </button>
        </header>
        <div className="matrix-scroll">
          {pending.step === "confirm" && (
            <div className="shield-drawer" role="alert">
              <strong>Check for private keys or codes</strong>
              <span>These items or notes may contain a password, access key or one-time code.
                Only share them if you trust every recipient listed here.</span>
            </div>
          )}
          <div role="status">
            {pending.step === "confirm" ? "Review who will receive these items." :
              pending.step === "undo" ? "Sending in " + remaining + " seconds…" :
              pending.step === "checking" ? "Checking items and recipients…" : "Sending…"}
          </div>
          {pending.review.plan.routes.map(route => {
            const member = recipients.find(m => m.user_id === route.recipient_user_id);
            const device = member?.devices.find(d => d.device_id === route.recipient_device_ids[0]);
            return (
              <div key={route.recipient_device_ids[0]} className="matrix-dev-row">
                <span>{member?.display_name} · {device?.device_name}{device && !device.online ? " (offline)" : ""}</span>
                <span>{route.item_ids.length} item{route.item_ids.length === 1 ? "" : "s"}{route.note ? " + private note" : ""}</span>
              </div>
            );
          })}
        </div>
        <footer className="dispatch-foot">
          <span>{pending.step === "sending" ? "Waiting for a delivery receipt." : "Nothing has been sent yet."}</span>
          {pending.step !== "sending" && (
            <div style={{ display: "flex", gap: 8 }}>
              <button type="button" className="btn sm cyan-pri" onClick={undo} autoFocus>
                {pending.step === "confirm" ? "Go back" : "Undo"}
              </button>
              {pending.step === "confirm" && (
                <button type="button" className="btn sm amb"
                  onClick={() => setPending({ ...pending, step: "undo" })}>Confirm send</button>
              )}
            </div>
          )}
        </footer>
      </>,
    );
  }

  return dialog(
    <>
        {/* HEADER — Single-Circle Lock Switcher + 6-Layer Shield Badge */}
        <header className="dispatch-head">
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", position: "relative" }}>
            <div style={{ display: "flex", alignItems: "center", gap: 6, color: "var(--sig-cyan)", fontSize: 12.5, fontWeight: 660 }}>
              <TeamDiamondMark size={11} />
              <UsersGroupIcon active size={14} color="var(--sig-cyan)" />
              <span>Send to team</span>
            </div>

            {activeCircle || circles.length ? (
              <div style={{ position: "relative" }}>
                <button
                  type="button"
                  className="btn sm cyan"
                  onClick={() => setCircleMenuOpen((v) => !v)}
                  title="Change team and clear this draft"
                  disabled={phase === "matrix" || adding}
                >
                  <span className="mono" style={{ fontWeight: 700 }}>
                    {activeCircle?.monogram}
                  </span>
                  <span>
                    {activeCircle ? activeCircle.name + " · " + activeCircle.online_member_count + " online" : "Choose another team"}
                  </span>
                  <ChevronDownIcon size={11} />
                </button>
                {circleMenuOpen && circles.length > 0 && (
                  <div className="dropdown-menu" style={{ left: 0, right: "auto", minWidth: 220 }}>
                    {circles.map((tc) => (
                      <button
                        key={tc.team_circle_id}
                        type="button"
                        className={`dropdown-item${tc.team_circle_id === activeCircle?.team_circle_id ? " on" : ""}`}
                        onClick={() => handleSwitchCircle(tc.team_circle_id)}
                      >
                        <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                          <TeamDiamondMark size={9} />
                          <span className="mono" style={{ fontWeight: 700, color: "var(--sig-cyan)" }}>
                            {tc.monogram}
                          </span>
                          <span>{tc.name}</span>
                        </span>
                        <span className="mono" style={{ fontSize: 12, color: "var(--ink-3)" }}>
                          {tc.online_member_count} on
                        </span>
                      </button>
                    ))}
                  </div>
                )}
              </div>
            ) : (
              <span className="mono" style={{ fontSize: 12, color: "var(--sig-amber)" }}>
                Team unavailable
              </span>
            )}
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
            {analyzed.pendingOcrItems.length > 0 && (
              <span
                className="ocr-advisory-chip btn xs amb"
                style={{ cursor: "default" }}
                title="Check the image before sending"
              >
                <ScannerIcon size={11} color="var(--sig-amber)" />
                <span>
                  Checking {analyzed.pendingOcrItems.length} image(s)
                </span>
              </span>
            )}

            {phase === "staging" && stagedItems.length > 0 && !backendFindings ? (
              <span role="status">{backendFindings === null ? "Check failed" : "Checking items…"}</span>
            ) : phase === "staging" && analyzed.quarantinedShield.length > 0 ? (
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
                  {shieldSummaryBreakdown || `${analyzed.quarantinedShield.length} sensitive`} excluded · Review
                </span>
                <ChevronDownIcon size={11} />
              </button>
            ) : phase === "staging" && !!stagedItems.length && (
              <span className="btn sm em" style={{ cursor: "default" }}>
                <ShieldCheckIcon active size={13} color="var(--sig-em)" />
                <span>
                  {stagedItems.length} checked{overriddenIds.length > 0 && " · Sensitive items included"}
                </span>
              </span>
            )}

            <button
              type="button"
              className="btn sm icon-only"
              aria-label="Close sender"
              onClick={close}
            >
              <CloseIcon size={13} />
            </button>
          </div>
        </header>

        {(error || listenFailed || backendFindings === null || missingIds.length > 0) && (
          <div className="shield-drawer" role="alert">
            {error && <span>{error}</span>}
            {listenFailed && <span>Live delivery updates are unavailable. Reopen the sender to reconnect.</span>}
            {backendFindings === null && (
              <div>Safety check failed. Sending is paused.{" "}
                <button type="button" className="btn xs amb" onClick={() => setRescan(n => n + 1)}>Check again</button>
              </div>
            )}
            {missingIds.length > 0 && (
              <div>{missingIds.length} selected item(s) are unavailable.{" "}
                {phase === "staging" && <button type="button" className="btn xs amb"
                  onClick={() => setLocalStagedIds(prev => prev.filter(id => !missingIds.includes(id)))}>Remove unavailable</button>}
              </div>
            )}
          </div>
        )}

        {/* 6-Layer Sensitive Item Shield Amber Drawer (CD-15 & CD-19) */}
        {phase === "staging" && shieldExpanded && analyzed.quarantinedShield.length > 0 && (
          <div className="shield-drawer" role="region" aria-label="6-Layer Sensitive Item Shield quarantined items">
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
              <span className="caps" style={{ color: "var(--sig-amber)" }}>
                Shield excluded these items. Click twice within 4 seconds to include one.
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
                    <span className="mono trunc" style={{ fontSize: 12, fontWeight: 650 }}>
                      {primary?.masked_preview || "Sensitive item"}
                    </span>
                    <span
                      className={`btn xs ${isPersonalGuard ? "em" : "amb"}`}
                      style={{ cursor: "default" }}
                    >
                      {primary?.label || "Shielded"}
                    </span>
                    <span className="mono hide-sm" style={{ fontSize: 12, color: "var(--ink-3)" }}>
                      from {q.origin_device_name}
                    </span>
                  </div>
                  <button
                    type="button"
                    className={`btn xs ${confirming ? "rose" : "amb"}`}
                    disabled={!screenReady || findings.some(f => !f.overridable)}
                    onClick={() => handleOverrideClick(q.id)}
                  >
                    {confirming
                      ? isPersonalGuard
                        ? "Include personal item?"
                        : "Include sensitive item?"
                      : "Include anyway"}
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
                    <span>Delivery status</span>
                  </div>
                  <div className="mono" style={{ fontSize: 12, color: "var(--ink-3)", marginTop: 2 }}>
                    {deliverySummary(receipt)}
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
                      <span>Minimize</span>
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn sm"
                    onClick={() => {
                      setDelivery(null);
                      setPhase("staging");
                      setError(null);
                    }}
                  >
                    <ArrowLeftIcon size={12} />
                    <span>Back to items</span>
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
                            <span className="mono" style={{ fontSize: 12, color: "var(--ink-3)" }}>
                              · {group.devices.length} target device{group.devices.length === 1 ? "" : "s"}
                            </span>
                          </div>
                          {group.note && (
                            <div className="mono" style={{ fontSize: 12, color: "var(--ink-3)" }}>
                              Private note included
                            </div>
                          )}
                        </div>
                      </div>
                    </div>

                    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                      {group.devices.map((dv) => {
                        const canCancel = !isTerminalState(dv.state);
                        const canRetry = retryable(dv);
                        return (
                          <div key={dv.dispatch_id} className="matrix-dev-row">
                            <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
                              <span
                                className={`dot${dv.state === "QueuedOffline" ? " off" : ""}`}
                                aria-hidden="true"
                              />
                              <PlatformIcon platform={dv.recipient_platform} size={13} />
                              <span style={{ fontSize: 12, fontWeight: 600 }}>
                                {dv.recipient_device_name}
                              </span>
                              <span className="mono" style={{ fontSize: 12, color: "var(--ink-3)" }}>
                                {dv.item_count} item{dv.item_count === 1 ? "" : "s"}
                              </span>
                            </div>

                            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                              {renderWireStateBadge(dv)}
                              {canCancel && (
                                <button
                                  type="button"
                                  className="btn xs rose"
                                  disabled={cancelling.includes(dv.dispatch_id)}
                                  onClick={() => void cancelDispatch(dv.dispatch_id)}
                                >
                                  Cancel
                                </button>
                              )}
                              {canRetry && (
                                <button
                                  type="button"
                                  className="btn xs cyan"
                                  disabled={!screenReady || delivery?.review.membership !== membership || !listening}
                                  onClick={() => beginSend(dv.dispatch_id)}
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
              <span className="mono" style={{ fontSize: 12, color: "var(--ink-2)" }}>
                {deliverySummary(receipt)}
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
                          style={{ height: 23, padding: "0 7px", fontSize: 12 }}
                          onClick={() => { setPoolFilter(tab.id); setCheckedIds([]); }}
                        >
                          {tab.label}
                        </button>
                      ))}
                    </div>
                    <button
                      type="button"
                      className="btn xs"
                      onClick={() => void handleAddFiles()}
                      disabled={adding}
                      title="Choose local files to share"
                    >
                      <PlusIcon size={10} />
                      <span>{adding ? "Adding…" : "Add files"}</span>
                    </button>
                  </div>

                  <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                    <label className="search-box" style={{ height: 27 }}>
                      <SearchIcon size={12} color="var(--ink-3)" />
                      <input
                        type="text"
                        value={poolSearch}
                        onChange={(e) => { setPoolSearch(e.target.value); setCheckedIds([]); }}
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
                        fontSize: 12,
                        color: "var(--sig-cyan)",
                      }}
                    >
                      <span>
                        Showing highlighting {peekMember.display_name}&rsquo;s{" "}
                        {analyzed.routable.filter((it) => (routes[it.id] || []).includes(peekMember.user_id)).length}{" "}
                        items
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
                    <div style={{ padding: "24px 12px", textAlign: "center", color: "var(--ink-3)", fontSize: 12 }}>
                      {poolFilter === "unassigned" && unassignedItems.length === 0 && analyzed.routable.length > 0 ? (
                        <>
                          <span style={{ color: "var(--sig-em)", fontWeight: 600 }}>
                            Every item has a recipient.
                          </span>{" "}
                          Switch to <strong>All ({analyzed.routable.length})</strong> to inspect or click{" "}
                          <strong>Send</strong>.
                        </>
                      ) : (
                        !stagedItems.length ? "Choose Add files to share a file." :
                          analyzed.quarantinedShield.length ? "Review excluded items above or add files." :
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
                          onDragEnd={() => { draggedIdsRef.current = []; setDragOverTarget(null); }}
                          onClick={(e) => handleRowClick(it.id, e.shiftKey)}
                        >
                          <span className={`row-chk${isChecked ? " on" : ""}`}>
                            {isChecked && <CheckIcon size={10} />}
                          </span>

                          {isOverridden ? <ShieldWarningIcon size={13} /> : renderItemBadge(it)}

                          <div style={{ flex: 1, minWidth: 0 }}>
                            <div
                              style={{
                                fontSize: 12,
                                fontWeight: 580,
                                display: "flex",
                                alignItems: "center",
                                gap: 5,
                              }}
                            >
                              <span className="trunc">{isOverridden ? "Sensitive " + it.primary_type.toLowerCase() : itemTitle(it)}</span>
                              {isOverridden && (
                                <span
                                  className="btn xs amb"
                                  style={{ height: 16, fontSize: 12, padding: "0 4px", cursor: "default" }}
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
                                fontSize: 12,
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
                              title="Choose recipients for this item"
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

                  {/* CD-15: Auto-Quarantined RemoteOffline Drawer */}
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
                        <span className="mono" style={{ fontSize: 12, color: "var(--sig-amber)", fontWeight: 600 }}>
                          ○ {analyzed.quarantinedOffline.length} item
                          {analyzed.quarantinedOffline.length === 1 ? "" : "s"} unavailable while offline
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
                              fontSize: 12,
                            }}
                          >
                            <span className="trunc" style={{ color: "var(--ink-2)" }}>
                              {analyzed.findingsById[offItem.id].length ? "Sensitive item" : itemTitle(offItem)} ({offItem.origin_device_name} ·{" "}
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
                    Choose recipients ({recipients.length})
                  </span>
                  <span className="mono" style={{ fontSize: 12, color: "var(--ink-3)" }}>
                    Choose a person or device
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
                      fontSize: 12,
                    }}
                  >
                    {activeCircle ? "Invite a teammate to share items." : "Choose or join a team to send items."}
                  </div>
                ) : (
                  recipients.map(member => {
                    const assigned = analyzed.routable.filter((it) =>
                      (routes[it.id] || []).includes(member.user_id),
                    );
                    const totalBytes = assigned.reduce((sum, it) => sum + (it.total_size_bytes || 0), 0);
                    const pal = slotColorPair(member.color_slot);
                    const isPeeking = peekUserId === member.user_id;
                    const checkedDevs = new Set(assigned.flatMap(it =>
                      deviceOnlyRoutes[it.id]?.[member.user_id] ?? selectedDevicesByUser[member.user_id] ?? [],
                    ));
                    const pinnedOnly = assigned.length > 0 && assigned.every(it => !!deviceOnlyRoutes[it.id]?.[member.user_id]);
                    const noSelection = !assigned.length && !checkedIds.length && !visiblePool.length;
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
                          title="Highlight items for this person"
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
                                <span className="mono" style={{ fontSize: 12, color: "var(--ink-3)", textTransform: "uppercase" }}>
                                  {member.role === "co_host" ? "CoHost" : member.role}
                                </span>
                              </div>
                              <div className="mono trunc" style={{ fontSize: 12, color: "var(--ink-3)" }}>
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
                            <button
                              type="button"
                              className={`btn sm${assigned.length ? " cyan-pri" : ""}`}
                              aria-pressed={assigned.length > 0}
                              disabled={noSelection}
                              onClick={() => togglePerson(member.user_id, assigned)}
                            >
                              {checkedIds.length ? "Add selected (" + checkedIds.length + ")" :
                                assigned.length ? "Selected ✓" : "Select " + (member.display_name.split(" ")[0] || "person")}
                            </button>
                            {assigned.length > 0 && !checkedIds.length && unassignedItems.length > 0 && (
                              <button type="button" className="btn xs" onClick={() => assignRestToUser(member.user_id)}>
                                Add remaining ({unassignedItems.length})
                              </button>
                            )}
                          </div>
                        </div>

                        {/* Device Chips (toggle inclusion OR drop directly onto 1 device!) */}
                        <div className="dev-chips">
                          {member.devices.map((dev) => {
                            const devChecked = checkedDevs.has(dev.device_id);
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
                                title={`Choose ${dev.device_name} or drop items here for this device only`}
                                aria-pressed={devChecked}
                                disabled={noSelection || (pinnedOnly && !checkedIds.length && !devChecked)}
                                onClick={() => toggleDevice(member.user_id, dev.device_id, assigned)}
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
                                <span className="mono" style={{ fontSize: 12, color: "var(--ink-3)" }}>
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

                        {pinnedOnly && (
                          <span style={{ color: "var(--ink-3)", fontSize: 12 }}>Items assigned to specific devices. Drop them on the person to share across devices.</span>
                        )}
                        {assigned.length > 0 && !checkedDevs.size && (
                          <span style={{ color: "var(--sig-amber)", fontSize: 12 }}>Choose a device for this person.</span>
                        )}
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
                            fontSize: 12,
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

            {/* Recipients, expiry and Undo */}
            <footer className="dispatch-foot">
              <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
                <span className="mono" style={{ fontSize: 12, color: "var(--ink-2)" }}>
                  {checkedIds.length ? "Choose who gets the checked items." :
                    !planRoutes ? "Choose a device for each recipient." : toastMsg ||
                    `${routedCount}/${analyzed.routable.length} items selected${
                      overlapCount > 0 ? ` (${overlapCount} overlapping)` : ""
                    } · ${activeMembers} teammate${
                      activeMembers === 1 ? "" : "s"
                    } · ${totalDevices} device${
                      totalDevices === 1 ? "" : "s"
                    }`}
                </span>

                <label style={{ display: "inline-flex", alignItems: "center", gap: 5, fontSize: 12, color: "var(--ink-3)" }}>
                  <span>Expires</span>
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
                      fontSize: 12,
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
                <label style={{ display: "inline-flex", alignItems: "center", gap: 5, fontSize: 12 }}>
                  Undo
                  <select value={undoSeconds} onChange={e => {
                    const seconds = undoChoices.find(value => value === Number(e.target.value)) ?? 10;
                    setUndoSeconds(seconds);
                    if (!saveUndoSeconds(seconds)) showToast("Undo time changed for this send only.");
                  }} style={{ background: "var(--surface-well)", color: "var(--ink-1)", borderRadius: 7 }}>
                    {undoChoices.map(seconds => <option key={seconds} value={seconds}>{seconds} seconds</option>)}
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
                    setSelectedDevicesByUser({});
                    setCheckedIds([]);
                    setPeekUserId(null);
                  }}
                >
                  Clear recipients
                </button>
                <button
                  type="button"
                  className="btn sm cyan-pri"
                  disabled={!canSend}
                  onClick={() => beginSend()}
                  title="Send to selected recipients (Ctrl or Command + Enter)"
                >
                  <TeamDiamondMark size={10} />
                  <span>{totalDevices ? "Send to " + totalDevices + (totalDevices === 1 ? " device" : " devices") : "Send"}</span>
                </button>
              </div>
            </footer>
          </>
        )}
    </>,
  );
}
