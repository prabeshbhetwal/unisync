import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  BoltIcon,
  BrandPrismMark,
  CheckIcon,
  ChevronDownIcon,
  ClipboardIcon,
  ClockIcon,
  CloseIcon,
  CopyIcon,
  DownloadIcon,
  FolderIcon,
  LockIcon,
  PinIcon,
  PlugIcon,
  SearchIcon,
  SettingsIcon,
  ShieldCheckIcon,
  SpaceGlyph,
  UploadIcon,
  type SolarIconComponent,
} from "./icons";
import {
  classifySmartLens,
  clipRevision,
  clipTimestamp,
  copyClip,
  countClipsBySpace,
  fileClip,
  filterClipsBySpace,
  isOtpExpired,
  promoteClipInList,
  readClipboard,
  resolveClipSpace,
  spaceLabels,
  transferred,
  type Clip,
  type ClipSpace,
  type SpaceFilter,
} from "./clips";
import { isExample, loadClips, purge, removedIds, resetVault, sampleClips, saveClips } from "./vault";
import {
  createRelaySyncController,
  matchesTextPreview,
  receive,
  sameRelaySession,
  send,
  type ReceiveResult,
  type RelayReceiveSweepMeta,
  type RelayReceiveSweepSummary,
  type Session,
} from "./relay";
import { useAppearance } from "./tokens";
import { Appearance } from "./components/Appearance";
import { smartLensGlyphs } from "./components/ClipView";
import { InlineClipRow } from "./components/InlineClipRow";
import { Inspector } from "./components/Inspector";
import { RelayPanel } from "./components/RelayPanel";
import { UpdateNotice } from "./components/UpdateNotice";
import { Downloads } from "./components/Downloads";

const contentFilters = [
  ["all", "All", ClockIcon],
  ["codes", "Codes", smartLensGlyphs.codes],
  ["text", "Text", smartLensGlyphs.notes],
  ["url", "Links", smartLensGlyphs.web_contacts],
  ["image", "Images", smartLensGlyphs.media],
  ["file", "Files", smartLensGlyphs.files],
  ["code", "Code", smartLensGlyphs.dev_design],
  ["color", "Colors", smartLensGlyphs.dev_design],
] as const;
type Filter = (typeof contentFilters)[number][0];

function clipContentFilter(clip: Clip): Exclude<Filter, "all"> {
  if (classifySmartLens(clip) === "codes") return "codes";
  return clip.kind === "html" ? "text" : clip.kind;
}

function useMedia(query: string) {
  const [matches, setMatches] = useState(() => matchMedia(query).matches);
  useEffect(() => {
    const media = matchMedia(query);
    const update = () => setMatches(media.matches);
    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, [query]);
  return matches;
}
type Page = "history" | "relay" | "downloads" | "settings";

const destinations: ReadonlyArray<{
  id: Exclude<Page, "history">;
  name: string;
  shortName: string;
  Icon: SolarIconComponent;
}> = [
  { id: "relay", name: "Relay", shortName: "Relay", Icon: PlugIcon },
  {
    id: "downloads",
    name: "Downloads",
    shortName: "Downloads",
    Icon: FolderIcon,
  },
  { id: "settings", name: "Settings", shortName: "Settings", Icon: SettingsIcon },
];

const editable = (el: EventTarget | null) =>
  el instanceof HTMLElement &&
  (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));

const IS_MAC =
  typeof navigator !== "undefined" &&
  /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent);
const MOD_GLYPH = IS_MAC ? "⌘" : "Ctrl+";

/** Isolated countdown leaf so 1s ticks never re-render the feed and never spam screen readers. */
function UndoToast({
  item,
  onUndo,
}: {
  item: Clip;
  onUndo: () => void;
}) {
  const [seconds, setSeconds] = useState(() =>
    item.removedUntil
      ? Math.max(0, Math.ceil((item.removedUntil - Date.now()) / 1000))
      : 0,
  );
  useEffect(() => {
    const expires = item.removedUntil;
    if (!expires) return;
    const update = () =>
      setSeconds(Math.max(0, Math.ceil((expires - Date.now()) / 1000)));
    update();
    const timer = window.setInterval(update, 1000);
    return () => window.clearInterval(timer);
  }, [item.removedUntil]);

  if (seconds <= 0) return null;
  return (
    <div className="undo-toast">
      <span>
        Deleted · <span aria-hidden="true">{seconds}s</span>
      </span>
      <button type="button" className="btn sm" onClick={onUndo}>
        Undo
      </button>
    </div>
  );
}

/** Merge newly loaded clips while keeping stable Blob references for untouched items (prevents ObjectURL flicker). */
function mergePreservingBlobs(previous: Clip[], next: Clip[]): Clip[] {
  if (!previous.length) return next;
  const prevById = new Map(previous.map((c) => [c.id, c]));
  return next.map((item) => {
    const prev = prevById.get(item.id);
    if (
      prev?.blob &&
      item.blob &&
      prev.created === item.created &&
      prev.blob.size === item.blob.size &&
      prev.blob.type === item.blob.type
    ) {
      return { ...item, blob: prev.blob };
    }
    return item;
  });
}

function groupStreamItems(list: Clip[], nowMs: number) {
  const startOfToday = new Date(nowMs);
  startOfToday.setHours(0, 0, 0, 0);
  const todayCutoff = startOfToday.getTime();
  const pinned: Clip[] = [];
  const today: Clip[] = [];
  const earlier: Clip[] = [];
  for (const item of list) {
    if (item.pinned) pinned.push(item);
    else if (clipTimestamp(item) >= todayCutoff) today.push(item);
    else earlier.push(item);
  }
  const sections: Array<{ key: string; label: string; items: Clip[] }> = [];
  if (pinned.length)
    sections.push({ key: "pinned", label: "Pinned", items: pinned });
  if (today.length)
    sections.push({ key: "today", label: "Today", items: today });
  if (earlier.length)
    sections.push({ key: "earlier", label: "Earlier", items: earlier });
  return sections;
}

export interface RelayReceiveCounts {
  added: number;
  updated: number;
  skipped: number;
}

export function formatRelayReceiveNotice({
  added,
  updated,
  skipped,
}: RelayReceiveCounts): string {
  return (
    (added || !updated
      ? added + (added === 1 ? " new clip received" : " new clips received")
      : updated + (updated === 1 ? " clip updated" : " clips updated")) +
    (added && updated ? ` · ${updated} updated` : "") +
    (skipped
      ? " · " + skipped + " unreadable or unsupported envelopes"
      : "")
  );
}

type WorkspaceTransaction = (
  work: (latest: Clip[]) => Promise<Clip[] | void>,
  isCurrent?: () => boolean,
) => Promise<void>;

export function createWorkspaceTransaction(deps: {
  load: () => Promise<{ clips: Clip[] }>;
  publish: (clips: Clip[]) => void;
  reload: () => Promise<void>;
  broadcast: () => void;
  notify: (message: string) => void;
}): WorkspaceTransaction {
  let queue = Promise.resolve();
  return (work, isCurrent = () => true) => {
    const run = async () => {
      if (!isCurrent()) return;
      const { clips } = await deps.load();
      if (!isCurrent()) return;
      const optimistic = await work(clips);
      if (!isCurrent()) return;
      if (optimistic) deps.publish(optimistic);
      else await deps.reload();
      if (isCurrent()) deps.broadcast();
    };
    const next = queue.then(async () => {
      if (globalThis.navigator?.locks)
        await navigator.locks.request("unisync.workspace.write", run);
      else await run();
    });
    queue = next.catch((e) => {
      if (isCurrent()) deps.notify("Workspace update failed. " + String(e));
    });
    return next;
  };
}

export function updateStoredClip(
  item: Clip, fields: Partial<Clip>, save: (items: Clip[]) => Promise<void>,
) {
  return async (latest: Clip[]) => {
    const found = latest.find((i) => i.id === item.id);
    if (!found) {
      if (fields.text !== undefined) throw Error("The clip was deleted. Your draft is still open.");
      return latest;
    }
    const edited = fields.text !== undefined && fields.text !== found.text;
    const updated: Clip = {
      ...found,
      ...fields,
      ...(edited ? {
        updated: Math.max(Date.now(), clipRevision(found) + 1),
        syncedViaRelay: false,
        textIsPreview: undefined,
      } : {}),
    };
    await save([updated]);
    return latest.map((i) => (i.id === item.id ? updated : i));
  };
}

const RELAY_IDLE_MS = 15 * 60_000;

export interface RelayHealth {
  lastOk?: number;
  error?: string;
}

export function describeRelayError(error: unknown): string {
  const text = String(error);
  if (/HTTP 401/.test(text)) return "The relay rejected the access token.";
  if (error instanceof TypeError) return "The relay cannot be reached.";
  return text.replace(/^Error: /, "");
}

export interface RelaySessionRuntimeDeps {
  transaction: WorkspaceTransaction;
  saveClips: (items: Clip[]) => Promise<void>;
  removedIds?: () => Promise<Set<string>>;
  purge?: (ids: string[]) => Promise<void>;
  onHealthChange?: (health: RelayHealth) => void;
  notify: (message: string) => void;
  onSessionChange: (
    next:
      | Session
      | undefined
      | ((prev: Session | undefined) => Session | undefined),
  ) => void;
  onSyncingChange: (syncing: boolean) => void;
  onClockBump: (nowMs: number) => void;
  sendImpl?: (session: Session, item: Clip) => Promise<void | { dropped: number }>;
  receiveImpl?: (session: Session) => Promise<ReceiveResult>;
  visibleIntervalMs?: number;
  hiddenIntervalMs?: number;
  isHidden?: () => boolean;
  now?: () => number;
}

/**
 * Synchronous relay session + sweep-aggregation runtime used by App.tsx.
 * - Aggregates added/updated/skipped counts across all catch-up rounds of a sync sweep
 *   so multi-round catch-up emits one accurate summary toast instead of only the final round.
 * - Tracks session lock/reconnect state synchronously via a monotonic generation counter so
 *   late-settling uploads/receives (success OR failure) never overwrite the relay-lock toast
 *   or mutate state for a locked/expired session.
 */
export function createRelaySessionRuntime(deps: RelaySessionRuntimeDeps) {
  const now = deps.now ?? (() => Date.now());
  let idleDeadline = 0;
  let currentSession: Session | undefined;
  let sessionGeneration = 0;
  let controller: ReturnType<typeof createRelaySyncController> | null = null;
  let controllerGeneration = 0;
  const sweepBuckets = new Map<
    number,
    { addedIds: Set<string>; updatedIds: Set<string>; skipped: number }
  >();

  const isSessionActive = (targetSession: Session, targetGen: number) =>
    sessionGeneration === targetGen &&
    sameRelaySession(targetSession, currentSession);

  const stopController = () => {
    if (controller) {
      controller.stop();
      controller = null;
    }
    sweepBuckets.clear();
  };

  const connect = (nextSession: Session) => {
    sessionGeneration += 1;
    idleDeadline = now() + RELAY_IDLE_MS;
    currentSession = nextSession;
    stopController();
    deps.onSyncingChange(false);
    deps.onSessionChange(nextSession);
  };

  const lock = (message?: string) => {
    sessionGeneration += 1;
    currentSession = undefined;
    stopController();
    deps.onSyncingChange(false);
    deps.onSessionChange(undefined);
    if (message) deps.notify(message);
  };

  // Suspended tabs can deliver input, wake events or a poll before the idle
  // timer runs. Check the old deadline before allowing activity to extend it.
  const checkInactivity = (activity = false) => {
    if (!currentSession) return 0;
    const time = now();
    if (time >= idleDeadline) {
      lock("Relay locked after 15 minutes of inactivity.");
      return 0;
    }
    if (activity) idleDeadline = time + RELAY_IDLE_MS;
    return idleDeadline - time;
  };

  const ingestRelayRound = async (
    targetSession: Session,
    targetGen: number,
    { clips, skipped, nextSeq, deleted = [] }: ReceiveResult,
    meta?: RelayReceiveSweepMeta,
  ) => {
    const isCurrent = () => isSessionActive(targetSession, targetGen) && checkInactivity() > 0;
    if (!isCurrent()) return;
    const roundAddedIds = new Set<string>();
    const roundUpdatedIds = new Set<string>();

    await deps.transaction(async (latest) => {
      if (!isCurrent()) return latest;
      const byId = new Map(latest.map((i) => [i.id, i]));
      const toSave = new Map<string, Clip>();
      const gone = new Set(await deps.removedIds?.());
      for (const id of deleted) gone.add(id);
      const toPurge = deleted.filter((id) => byId.delete(id));
      if (deleted.length) await deps.purge?.(deleted);
      for (const { previewOf, ...incoming } of clips) {
        if (gone.has(incoming.id)) continue;
        const existing = byId.get(incoming.id);
        if (!existing) {
          byId.set(incoming.id, incoming);
          toSave.set(incoming.id, incoming);
          roundAddedIds.add(incoming.id);
        } else if (clipRevision(incoming) > clipRevision(existing) ||
          (existing.textIsPreview && !incoming.textIsPreview && clipRevision(incoming) === clipRevision(existing))) {
          const applyText = incoming.kind !== "image" && incoming.kind !== "file" &&
            existing.kind !== "image" && existing.kind !== "file" &&
            !matchesTextPreview(existing, incoming, previewOf);
          const textChanged = applyText && incoming.text !== existing.text;
          const merged: Clip = {
            ...existing,
            ...(applyText ? {
              kind: incoming.kind,
              text: incoming.text,
              textIsPreview: incoming.textIsPreview,
            } : {}),
            updated: clipRevision(incoming),
            copied: Math.max(existing.copied ?? existing.created, incoming.copied ?? incoming.created),
            pinned: incoming.pinned,
            tags: incoming.tags,
            space: resolveClipSpace(incoming),
            syncedViaRelay: true,
            ...(textChanged || incoming.otpInfo ? { otpInfo: incoming.otpInfo } : {}),
            ...(textChanged || incoming.expiresAtMs
              ? { expiresAtMs: incoming.expiresAtMs }
              : {}),
          };
          byId.set(incoming.id, merged);
          toSave.set(incoming.id, merged);
          if (!roundAddedIds.has(incoming.id)) roundUpdatedIds.add(incoming.id);
        } else if (incoming.copied !== undefined &&
          incoming.copied > (existing.copied ?? existing.created) &&
          incoming.copied <= clipRevision(incoming)) {
          // A legacy peer may have delivered this edit without its copy time.
          // Recover only that field, preserving newer content and local promotions.
          const recovered = { ...existing, copied: incoming.copied };
          byId.set(incoming.id, recovered);
          toSave.set(incoming.id, recovered);
          if (!roundAddedIds.has(incoming.id)) roundUpdatedIds.add(incoming.id);
        }
      }
      if (!toSave.size && !toPurge.length) return latest;
      if (toSave.size) await deps.saveClips(Array.from(toSave.values()));
      return Array.from(byId.values());
    }, isCurrent);

    if (!isCurrent()) return;

    if (currentSession && nextSeq > (currentSession.afterSeq ?? 0)) {
      currentSession = { ...currentSession, afterSeq: nextSeq };
    }
    deps.onSessionChange((prev) =>
      isSessionActive(targetSession, targetGen) &&
      sameRelaySession(prev, targetSession) &&
      nextSeq > (prev?.afterSeq ?? 0)
        ? { ...prev!, afterSeq: nextSeq }
        : prev,
    );
    if (roundAddedIds.size || roundUpdatedIds.size) {
      deps.onClockBump((deps.now ?? Date.now)());
    }

    if (meta) {
      let bucket = sweepBuckets.get(meta.sweepId);
      if (!bucket) {
        bucket = {
          addedIds: new Set<string>(),
          updatedIds: new Set<string>(),
          skipped: 0,
        };
        sweepBuckets.set(meta.sweepId, bucket);
      }
      for (const id of roundAddedIds) {
        bucket.addedIds.add(id);
        bucket.updatedIds.delete(id);
      }
      for (const id of roundUpdatedIds) {
        if (!bucket.addedIds.has(id)) {
          bucket.updatedIds.add(id);
        }
      }
      bucket.skipped += skipped;
    } else {
      const added = roundAddedIds.size;
      const updated = roundUpdatedIds.size;
      if (added > 0 || updated > 0 || skipped > 0) {
        deps.notify(formatRelayReceiveNotice({ added, updated, skipped }));
      }
    }
  };

  const completeRelaySweep = (
    targetSession: Session,
    targetGen: number,
    summary: RelayReceiveSweepSummary,
  ) => {
    const bucket = sweepBuckets.get(summary.sweepId);
    sweepBuckets.delete(summary.sweepId);
    if (!isSessionActive(targetSession, targetGen)) return;
    deps.onHealthChange?.(
      summary.error === undefined
        ? { lastOk: (deps.now ?? Date.now)() }
        : { error: describeRelayError(summary.error) },
    );
    // On manual receive error, let transfer()'s catch block report the error directly.
    if (summary.error !== undefined && summary.manual) return;
    const added = bucket?.addedIds.size ?? 0;
    const updated = bucket?.updatedIds.size ?? 0;
    const skipped = bucket?.skipped ?? 0;
    if (summary.manual || added > 0 || updated > 0 || skipped > 0) {
      deps.notify(formatRelayReceiveNotice({ added, updated, skipped }));
    }
  };

  const startSync = (runImmediately = true) => {
    const activeSession = currentSession;
    const activeGen = sessionGeneration;
    if (!activeSession) {
      stopController();
      return () => {};
    }
    stopController();
    const nextController = createRelaySyncController({
      session: activeSession,
      visibleIntervalMs: deps.visibleIntervalMs,
      hiddenIntervalMs: deps.hiddenIntervalMs,
      receiveImpl: async (session) => {
        if (!isSessionActive(activeSession, activeGen) || !checkInactivity()) {
          throw Error("Relay locked.");
        }
        return (deps.receiveImpl ?? receive)(session);
      },
      isHidden: deps.isHidden,
      now: deps.now,
      onSyncingChange: (next) => {
        if (isSessionActive(activeSession, activeGen)) {
          deps.onSyncingChange(next);
        }
      },
      onReceive: (result, _cursorBefore, meta) =>
        ingestRelayRound(activeSession, activeGen, result, meta),
      onReceiveSweepComplete: (summary) =>
        completeRelaySweep(activeSession, activeGen, summary),
      onError: () => {
        // No toast per failed poll: completeRelaySweep records the state shown in the header.
      },
    });
    controller = nextController;
    controllerGeneration = activeGen;
    nextController.start(runImmediately);
    return () => {
      nextController.stop();
      if (controller === nextController) {
        controller = null;
        sweepBuckets.clear();
      }
    };
  };

  const transfer = async (item?: Clip) => {
    const activeSession = currentSession;
    const activeGen = sessionGeneration;
    if (!activeSession) return;
    const isStillActive = () => isSessionActive(activeSession, activeGen) && checkInactivity() > 0;
    if (!isStillActive()) return;
    const activeController =
      controller && controllerGeneration === activeGen ? controller : null;
    const sendFn = deps.sendImpl ?? send;

    try {
      if (item) {
        const upload = async (sessionForUpload: Session) => {
          if (!isStillActive()) return;
          const ack = await sendFn(sessionForUpload, item);
          if (!isStillActive()) return;
          await deps.transaction(
            async (latest) => {
              const stored = latest.find((clip) => clip.id === item.id);
              if (!stored || clipRevision(stored) !== clipRevision(item)) return latest;
              return updateStoredClip(item, { syncedViaRelay: true }, deps.saveClips)(latest);
            },
            isStillActive,
          );
          if (isStillActive())
            deps.notify(
              ack?.dropped
                ? `Uploaded to the relay. It was full, so ${ack.dropped} older ${ack.dropped === 1 ? "item was" : "items were"} removed.`
                : "Uploaded to the relay",
            );
        };
        if (activeController) {
          await activeController.runExclusive(upload);
        } else {
          deps.onSyncingChange(true);
          try {
            await upload(activeSession);
          } finally {
            if (isStillActive()) deps.onSyncingChange(false);
          }
        }
      } else if (activeController) {
        await activeController.triggerReceive({ throwOnError: true });
      }
    } catch (e) {
      if (!isStillActive()) return;
      deps.notify(String(e));
    }
  };

  return {
    connect,
    lock,
    checkInactivity,
    startSync,
    transfer,
    getSession: () => currentSession,
    getGeneration: () => sessionGeneration,
    getController: () => controller,
  };
}

export default function App() {
  const appearance = useAppearance();
  const compact = useMedia("(width < 768px)");
  const narrow = useMedia("(width < 480px)");
  const fullFilters = useMedia("(width >= 1100px)");
  const touch = useMedia("(pointer: coarse)");
  const [items, setItems] = useState<Clip[]>([]),
    [ready, setReady] = useState(false),
    [failure, setFailure] = useState(""),
    [corrupted, setCorrupted] = useState(0);
  const [page, setPage] = useState<Page>("history"),
    [spaceFilter, setSpaceFilter] = useState<SpaceFilter>("all"),
    [filter, setFilter] = useState<Filter>("all"),
    [pinnedOnly, setPinnedOnly] = useState(false),
    [moreFiltersOpen, setMoreFiltersOpen] = useState(false),
    [query, search] = useState("");
  const [cursor, select] = useState(""),
    [expandedId, setExpandedId] = useState(""),
    [receiptOpenId, setReceiptOpenId] = useState(""),
    [ordered, setOrdered] = useState<string[]>([]),
    [inspectorOpen, setInspectorOpen] = useState(false);
  // Kept here, in memory only, so leaving the Relay page does not lose it.
  const [relayLink, setRelayLink] = useState("");
  const [notice, notify] = useState(""),
    [srAnnouncement, setSrAnnouncement] = useState(""),
    [drag, setDrag] = useState(false),
    [clockNow, setClockNow] = useState(() => Date.now());
  const [session, setSession] = useState<Session>(),
    [sessionGeneration, setSessionGeneration] = useState(0),
    [syncing, sync] = useState(false);
  const [welcome, setWelcome] = useState(
    () => !localStorage.getItem("unisync.welcomed"),
  );
  const [confirmRemove, setConfirmRemove] = useState<Clip | null>(null);
  const [confirmClearAllIds, setConfirmClearAllIds] = useState<string[] | null>(null);
  const confirmClearAll = confirmClearAllIds !== null;
  const [pendingCopy, setPendingCopy] = useState<{
    items: Clip[];
    index: number;
    plainOnly: boolean;
  } | null>(null);

  const dialog = useRef<HTMLDialogElement>(null),
    confirmDialog = useRef<HTMLDialogElement>(null),
    clearAllDialog = useRef<HTMLDialogElement>(null),
    inspectorDialog = useRef<HTMLDialogElement>(null),
    inspectorTrigger = useRef<HTMLElement | null>(null),
    moreFilterButton = useRef<HTMLButtonElement>(null),
    searchInput = useRef<HTMLInputElement>(null),
    upload = useRef<HTMLInputElement>(null);
  const channel = useRef<BroadcastChannel | null>(null),
    anchorRef = useRef<string | null>(null),
    rangeBaseRef = useRef<string[]>([]);
  const [copying, setCopying] = useState(false),
    copyBusy = useRef(false);

  const active = useMemo(
    () =>
      items
        .filter((i) => !i.removedUntil && !isOtpExpired(i, clockNow))
        .sort(
          (a, b) =>
            Number(b.pinned) - Number(a.pinned) ||
            clipTimestamp(b) - clipTimestamp(a),
        ),
    [items, clockNow],
  );

  const realClips = useMemo(() => active.filter((item) => !isExample(item)), [active]);
  const spaceCounts = useMemo(() => countClipsBySpace(realClips), [realClips]);

  const spaceScoped = useMemo(
    () => filterClipsBySpace(active, spaceFilter),
    [active, spaceFilter],
  );

  const filterCounts = useMemo(() => {
    const counts = { all: 0, codes: 0, text: 0, url: 0, image: 0, file: 0, code: 0, color: 0 };
    for (const item of spaceScoped) {
      if (isExample(item)) continue;
      counts.all += 1;
      counts[clipContentFilter(item)] += 1;
    }
    return counts;
  }, [spaceScoped]);

  const matching = useMemo(() => {
    const q = query.trim().toLowerCase();
    return spaceScoped.filter(
      (i) =>
        (filter === "all" || clipContentFilter(i) === filter) &&
        (!pinnedOnly || i.pinned) &&
        (!q ||
          [
            i.text,
            i.source,
            spaceLabels[resolveClipSpace(i)],
            ...i.tags,
            i.otpInfo?.serviceName,
            i.otpInfo?.domainHint,
            i.otpInfo?.code,
            i.otpInfo?.channel,
          ]
            .filter(Boolean)
            .join(" ")
            .toLowerCase()
            .includes(q)),
    );
  }, [spaceScoped, filter, pinnedOnly, query]);

  const sections = useMemo(
    () => {
      const groups = groupStreamItems(matching.filter((item) => !isExample(item)), clockNow);
      const examples = matching.filter(isExample);
      return examples.length ? [...groups, { key: "examples", label: "Examples", items: examples }] : groups;
    },
    [matching, clockNow],
  );
  // Arrow keys and range selection follow the order on screen.
  const visible = useMemo(() => sections.flatMap((section) => section.items), [sections]);

  const current = useMemo(
    () => visible.find((i) => i.id === cursor) || visible[0],
    [visible, cursor],
  );

  useEffect(() => {
    if (!session) setRelayLink("");
  }, [session]);

  const drawerOpen = compact && inspectorOpen && page === "history" && Boolean(current);
  const inspectedId = current?.id;
  useLayoutEffect(() => {
    const el = inspectorDialog.current;
    if (!drawerOpen || !el) return;
    const trigger = inspectorTrigger.current;
    el.showModal();
    el.querySelector<HTMLElement>(".mobile-close-btn")?.focus();
    return () => {
      el.close();
      if (trigger?.isConnected) trigger.focus({ preventScroll: true });
      else if (trigger) searchInput.current?.focus({ preventScroll: true });
    };
  }, [drawerOpen, inspectedId]);

  const removed = useMemo(
    () =>
      items
        .filter((i) => i.removedUntil && i.removedUntil > Date.now())
        .sort((a, b) => b.removedUntil! - a.removedUntil!),
    [items],
  );

  const multi = useMemo(
    () =>
      ordered
        .map((id) => visible.find((i) => i.id === id))
        .filter((i): i is Clip => Boolean(i)),
    [ordered, visible],
  );

  const captureSpace: ClipSpace =
    spaceFilter === "work" ? "work" : "personal";

  const reload = useCallback(async () => {
    const { clips, corrupted: bad } = await loadClips();
    setItems((prev) => mergePreservingBlobs(prev, clips));
    setCorrupted(bad);
    setFailure("");
    setReady(true);
  }, []);

  useEffect(() => {
    void reload().catch((e) =>
      setFailure(
        "Unable to open the encrypted workspace. " +
          (e instanceof Error ? e.message : String(e)),
      ),
    );
    if (typeof BroadcastChannel !== "undefined") {
      channel.current = new BroadcastChannel("unisync.workspace");
      channel.current.onmessage = () =>
        void reload().catch((e) => notify(String(e)));
    }
    const timer = window.setInterval(() => setClockNow(Date.now()), 30_000);
    return () => {
      channel.current?.close();
      channel.current = null;
      window.clearInterval(timer);
    };
  }, [reload]);

  const [transaction] = useState(() => createWorkspaceTransaction({
    load: loadClips,
    publish: (clips) => setItems((prev) => mergePreservingBlobs(prev, clips)),
    reload,
    broadcast: () => channel.current?.postMessage("updated"),
    notify,
  }));

  useEffect(() => {
    const pending = items.filter((i) => typeof i.removedUntil === "number");
    if (!pending.length) return;
    const nowMs = Date.now();
    const dueNow = pending.filter((i) => i.removedUntil! <= nowMs);
    const runPurge = () => {
      void transaction(async (latest) => {
        const cutoff = Date.now();
        const dueIds = latest
          .filter((i) => i.removedUntil && i.removedUntil <= cutoff)
          .map((i) => i.id);
        if (!dueIds.length) return latest;
        await purge(dueIds);
        const dueSet = new Set(dueIds);
        return latest.filter((i) => !dueSet.has(i.id));
      }).catch(() => {});
    };
    if (dueNow.length) {
      runPurge();
      return;
    }
    const earliest = Math.min(...pending.map((i) => i.removedUntil!));
    const delay = Math.max(0, earliest - nowMs) + 30;
    const timer = window.setTimeout(runPurge, delay);
    return () => window.clearTimeout(timer);
  }, [items, transaction]);

  useEffect(() => {
    const expiring = items.filter(
      (i) =>
        !i.removedUntil &&
        Boolean(i.otpInfo && !i.otpDismissed) &&
        typeof i.expiresAtMs === "number" &&
        i.expiresAtMs > 0,
    );
    if (!expiring.length) return;
    const nowMs = Date.now();
    const runExpire = () => {
      const cutoff = Date.now();
      setClockNow(cutoff);
      void transaction(async (latest) => {
        const dueIds = latest
          .filter(
            (i) => i.otpInfo && !i.otpDismissed && isOtpExpired(i, cutoff),
          )
          .map((i) => i.id);
        if (!dueIds.length) return latest;
        await purge(dueIds);
        const dueSet = new Set(dueIds);
        return latest.filter((i) => !dueSet.has(i.id));
      }).catch(() => {});
    };
    if (expiring.some((i) => i.expiresAtMs! <= nowMs)) {
      runExpire();
      return;
    }
    const earliest = Math.min(...expiring.map((i) => i.expiresAtMs!));
    const delay = Math.max(0, earliest - nowMs) + 50;
    const timer = window.setTimeout(runExpire, delay);
    return () => window.clearTimeout(timer);
  }, [items, transaction]);

  useEffect(() => {
    if (!notice) return;
    const t = window.setTimeout(() => notify(""), 3600);
    return () => window.clearTimeout(t);
  }, [notice]);

  useEffect(() => {
    const el = dialog.current;
    if (welcome) {
      if (el && !el.open) el.showModal();
    } else if (el?.open) {
      el.close();
    }
    return () => {
      if (el?.open) el.close();
    };
  }, [welcome]);

  useEffect(() => {
    const el = confirmDialog.current;
    if (confirmRemove) {
      if (el && !el.open) el.showModal();
    } else if (el?.open) {
      el.close();
    }
    return () => {
      if (el?.open) el.close();
    };
  }, [confirmRemove]);

  useEffect(() => {
    const el = clearAllDialog.current;
    if (confirmClearAll) {
      if (el && !el.open) el.showModal();
    } else if (el?.open) {
      el.close();
    }
    return () => {
      if (el?.open) el.close();
    };
  }, [confirmClearAll]);

  useEffect(() => {
    const clearDrag = () => setDrag(false);
    window.addEventListener("dragend", clearDrag);
    window.addEventListener("blur", clearDrag);
    return () => {
      window.removeEventListener("dragend", clearDrag);
      window.removeEventListener("blur", clearDrag);
    };
  }, []);

  const sessionKey = session
    ? `${session.base}|${session.tag}|${session.epoch}|${session.fingerprint}`
    : "";
  const sessionInstanceKey = session
    ? `${sessionGeneration}|${sessionKey}`
    : "";

  const [persisted, setPersisted] = useState<boolean>();
  useEffect(() => {
    void globalThis.navigator?.storage?.persisted?.().then(setPersisted);
  }, [page]);
  const [retried, setRetried] = useState(false);
  const [resetWord, setResetWord] = useState("");
  const [relayHealth, setRelayHealth] = useState<RelayHealth>({});
  const [online, setOnline] = useState(() => globalThis.navigator?.onLine !== false);
  useEffect(() => {
    const update = () => setOnline(navigator.onLine !== false);
    window.addEventListener("online", update);
    window.addEventListener("offline", update);
    return () => {
      window.removeEventListener("online", update);
      window.removeEventListener("offline", update);
    };
  }, []);
  const relayProblem = !session
    ? undefined
    : !online
      ? "This browser is offline."
      : relayHealth.error;
  const relayRuntimeRef = useRef<ReturnType<
    typeof createRelaySessionRuntime
  > | null>(null);
  if (!relayRuntimeRef.current) {
    relayRuntimeRef.current = createRelaySessionRuntime({
      transaction,
      saveClips,
      removedIds,
      purge,
      onHealthChange: (next) =>
        setRelayHealth((prev) => ({ lastOk: next.lastOk ?? prev.lastOk, error: next.error })),
      notify,
      onSessionChange: setSession,
      onSyncingChange: sync,
      onClockBump: setClockNow,
    });
  }

  const connectRelay = useCallback((next: Session) => {
    setRelayHealth({});
    relayRuntimeRef.current!.connect(next);
    setSessionGeneration(relayRuntimeRef.current!.getGeneration());
  }, []);

  const lockRelay = useCallback((message?: string) => {
    relayRuntimeRef.current!.lock(message);
    setSessionGeneration(relayRuntimeRef.current!.getGeneration());
  }, []);

  useEffect(() => {
    if (!sessionInstanceKey) return;
    const runtime = relayRuntimeRef.current!;
    let timer: ReturnType<typeof setTimeout>;
    const check = (activity: boolean) => {
      if (runtime.getGeneration() !== sessionGeneration) return;
      clearTimeout(timer);
      const remaining = runtime.checkInactivity(activity);
      if (remaining) timer = setTimeout(onWake, remaining);
    };
    const onWake = () => check(false);
    const onInput = () => check(true);
    const wakeEvents = ["focus", "online", "pageshow", "visibilitychange"];
    onWake();
    for (const event of wakeEvents) window.addEventListener(event, onWake, true);
    window.addEventListener("pointerdown", onInput, true);
    window.addEventListener("keydown", onInput, true);
    return () => {
      clearTimeout(timer);
      for (const event of wakeEvents) window.removeEventListener(event, onWake, true);
      window.removeEventListener("pointerdown", onInput, true);
      window.removeEventListener("keydown", onInput, true);
    };
  }, [sessionInstanceKey, sessionGeneration]);

  function dismiss() {
    if (dialog.current?.open) dialog.current.close();
    localStorage.setItem("unisync.welcomed", "1");
    setWelcome(false);
  }
  function go(p: Page, f?: Filter) {
    setPage(p);
    if (f !== undefined) setFilter(f);
    setMoreFiltersOpen(false);
    setInspectorOpen(false);
    setReceiptOpenId("");
    setOrdered([]);
    setPendingCopy(null);
    anchorRef.current = null;
    rangeBaseRef.current = [];
  }
  function focusSearch() {
    if (page !== "history") go("history");
    if (searchInput.current) searchInput.current.focus();
    else requestAnimationFrame(() => searchInput.current?.focus());
  }
  function update(item: Clip, fields: Partial<Clip>) {
    void transaction(updateStoredClip(item, fields, saveClips)).catch(() => {});
  }
  function updateBatchSpace(targets: Clip[], space: ClipSpace) {
    if (!targets.length) return;
    const ids = new Set(targets.map((c) => c.id));
    void transaction(async (latest) => {
      const updatedList: Clip[] = [];
      const next = latest.map((item) => {
        if (!ids.has(item.id)) return item;
        const patched = { ...item, space };
        updatedList.push(patched);
        return patched;
      });
      if (updatedList.length) await saveClips(updatedList);
      return next;
    }).catch(() => {});
    notify(
      `Moved ${targets.length} ${targets.length === 1 ? "clip" : "clips"} to ${spaceLabels[space]} Space`,
    );
  }
  function toggle(id: string) {
    anchorRef.current = id;
    setOrdered((old) => {
      const next = old.includes(id)
        ? old.filter((n) => n !== id)
        : [...old, id];
      rangeBaseRef.current = next;
      return next;
    });
  }
  function undo() {
    if (removed[0] && removed[0].removedUntil! > Date.now()) {
      update(removed[0], { removedUntil: undefined });
      setSrAnnouncement("Clip restored.");
    }
  }
  function commitRemove(item: Clip) {
    update(item, { removedUntil: Date.now() + 60000 });
    if (expandedId === item.id) setExpandedId("");
    if (receiptOpenId === item.id) setReceiptOpenId("");
    setInspectorOpen(false);
    setSrAnnouncement("Deleted. Undo available for 60 seconds.");
  }
  function remove(item: Clip) {
    if (item.pinned) {
      setConfirmRemove(item);
      return;
    }
    commitRemove(item);
  }
  function burnOtp(item: Clip) {
    void transaction(async (latest) => {
      await purge([item.id]);
      return latest.filter((i) => i.id !== item.id);
    }).catch(() => {});
    if (expandedId === item.id) setExpandedId("");
    setInspectorOpen(false);
    setSrAnnouncement("Verification code deleted.");
    notify("Verification code deleted");
  }
  function copyAndBurnOtp(item: Clip) {
    const code = item.otpInfo?.normalizedCode || item.otpInfo?.code || item.text;
    navigator.clipboard.writeText(code).then(
      () => {
        void transaction(async (latest) => {
          await purge([item.id]);
          return latest.filter((i) => i.id !== item.id);
        }).catch(() => {});
        if (expandedId === item.id) setExpandedId("");
        setInspectorOpen(false);
        setSrAnnouncement("Verification code copied and deleted.");
        notify("Code copied and deleted");
      },
      () => notify("Clipboard permission required"),
    );
  }
  function dismissOtp(item: Clip) {
    update(item, {
      otpInfo: undefined,
      expiresAtMs: undefined,
      otpDismissed: true,
    });
    setSrAnnouncement("Marked as not a code.");
    notify("Marked as not a code");
  }
  async function deleteAllSavedClips(snapshotIds: string[]) {
    if (!snapshotIds.length) return;
    const requested = new Set(snapshotIds);
    let deletedCount = 0;
    await transaction(async (latest) => {
      const targetIds = latest
        .filter((i) => requested.has(i.id) && !isExample(i) && !i.removedUntil)
        .map((i) => i.id);
      deletedCount = targetIds.length;
      if (targetIds.length) await purge(targetIds);
      const purged = new Set(targetIds);
      return latest.filter((i) => !purged.has(i.id));
    });
    if (expandedId && requested.has(expandedId)) setExpandedId("");
    if (receiptOpenId && requested.has(receiptOpenId)) setReceiptOpenId("");
    setOrdered((prev) => prev.filter((id) => !requested.has(id)));
    if (current && requested.has(current.id)) setInspectorOpen(false);
    if (deletedCount > 0) {
      setSrAnnouncement(
        `Deleted ${deletedCount} saved ${deletedCount === 1 ? "clip" : "clips"}.`,
      );
      notify("Deleted saved clips");
    }
  }
  function copyValue(value: string, label: string, item?: Clip) {
    navigator.clipboard.writeText(value).then(
      () => {
        if (item) void promote(item);
        notify(`${label} copied`);
      },
      () => notify("Clipboard permission required"),
    );
  }
  async function add(incoming: Clip[]) {
    if (!incoming.length) {
      notify("Clipboard is empty. Paste text or choose a file.");
      return;
    }
    const tagged = incoming.map((c) => ({
      ...c,
      space: c.space ?? captureSpace,
    }));
    await transaction(async (latest) => {
      await saveClips(tagged);
      const ids = new Set(tagged.map((c) => c.id));
      return [...tagged, ...latest.filter((c) => !ids.has(c.id))];
    });
    go("history", "all");
    setPinnedOnly(false);
    search("");
    select(tagged[0].id);
    notify(
      tagged.length === 1
        ? `Clip captured · ${spaceLabels[resolveClipSpace(tagged[0])]}`
        : `${tagged.length} clips captured`,
    );
  }
  async function capture() {
    try {
      await add(await readClipboard(captureSpace));
    } catch (e) {
      notify(
        e instanceof DOMException
          ? "Clipboard unavailable. Paste into the workspace or choose a file."
          : String(e),
      );
    }
  }
  async function promote(item: Clip) {
    const now = Date.now();
    setClockNow(now);
    await transaction(async (latest) => {
      const next = promoteClipInList(latest, item.id, now);
      const updated = next.find((i) => i.id === item.id);
      if (updated) await saveClips([updated]);
      return next;
    });
  }
  async function copy(list: Clip[], plainOnly = false, startIndex = 0) {
    if (copyBusy.current || !list.length) return false;
    copyBusy.current = true;
    setCopying(true);
    setPendingCopy(null);
    try {
      for (let index = startIndex; index < list.length; index++) {
        if (index > startIndex)
          await new Promise((r) => setTimeout(r, 1000));
        try {
          await copyClip(list[index], plainOnly);
        } catch (err) {
          if (
            err instanceof DOMException &&
            err.name === "NotAllowedError" &&
            list.length > 1
          ) {
            setPendingCopy({ items: list, index, plainOnly });
            notify(
              `Browser paused sequential copy at ${index + 1} of ${list.length}. Click "Copy next" when back in this tab.`,
            );
            return false;
          }
          throw err;
        }
        await promote(list[index]);
        if (list[index].otpInfo && !list[index].otpDismissed) {
          update(list[index], {
            otpInfo: { ...list[index].otpInfo!, consumedAtMs: Date.now() },
          });
        }
        const item = list[index];
        if (list.length > 1) notify("Copied " + (index + 1) + " of " + list.length);
        else if (item.otpInfo && !item.otpDismissed) notify("Verification code copied");
        else if ((item.kind === "image" || item.kind === "file") && (plainOnly || !item.blob))
          notify("File name copied");
        else if (item.kind === "image" && item.lazy) notify("Image preview copied");
        else notify("Copied to clipboard");
      }
      setPendingCopy(null);
      return true;
    } catch (e) {
      notify(String(e));
      return false;
    } finally {
      copyBusy.current = false;
      setCopying(false);
    }
  }

  useEffect(() => {
    if (!sessionInstanceKey) return;
    return relayRuntimeRef.current!.startSync(true);
  }, [sessionInstanceKey]);

  async function transfer(item?: Clip) {
    await relayRuntimeRef.current!.transfer(item);
  }

  function openInspector(item: Clip, trigger?: HTMLElement) {
    inspectorTrigger.current = trigger ?? document.getElementById("clip-" + item.id)?.querySelector(".card-hit") ?? null;
    select(item.id);
    setInspectorOpen(true);
  }

  async function removeExamples() {
    await transaction(async (latest) => {
      await purge(latest.filter(isExample).map((item) => item.id));
      return latest.filter((item) => !isExample(item));
    });
    notify("Examples removed");
  }

  function handleRowClick(e: React.MouseEvent, item: Clip) {
    select(item.id);
    setReceiptOpenId("");
    if (e.metaKey || e.ctrlKey) {
      toggle(item.id);
    } else if (e.shiftKey) {
      if (!anchorRef.current) {
        const startId = current?.id ?? visible[0]?.id ?? item.id;
        anchorRef.current = startId;
        rangeBaseRef.current = ordered.filter((id) => id !== startId);
      }
      const from = visible.findIndex((c) => c.id === anchorRef.current);
      const to = visible.findIndex((c) => c.id === item.id);
      if (from >= 0 && to >= 0) {
        const span = visible
          .slice(Math.min(from, to), Math.max(from, to) + 1)
          .map((c) => c.id);
        if (from > to) span.reverse();
        setOrdered(Array.from(new Set([...rangeBaseRef.current, ...span])));
      }
    } else {
      anchorRef.current = item.id;
      rangeBaseRef.current = [];
      if (compact) openInspector(item, e.currentTarget as HTMLElement);
    }
  }

  // Stable global paste/keydown listener via ref — zero teardown/rebind churn.
  const eventHandlersRef = useRef<{
    paste: (e: ClipboardEvent) => void;
    key: (e: KeyboardEvent) => void;
  }>({ paste: () => {}, key: () => {} });

  eventHandlersRef.current = {
    paste(e: ClipboardEvent) {
      if (editable(e.target) || welcome || confirmRemove || confirmClearAll || drawerOpen || !e.clipboardData)
        return;
      const clips = transferred(e.clipboardData, captureSpace);
      if (clips.length) {
        e.preventDefault();
        void add(clips).catch(() => {});
      }
    },
    key(e: KeyboardEvent) {
      const mod = e.ctrlKey || e.metaKey;
      if (welcome || confirmRemove || confirmClearAll || drawerOpen || e.defaultPrevented) return;
      if (
        (mod && e.key.toLowerCase() === "k") ||
        (e.key === "/" && !editable(e.target))
      ) {
        e.preventDefault();
        focusSearch();
        return;
      }
      if (mod && !e.altKey && e.key === ",") {
        e.preventDefault();
        go(page === "settings" ? "history" : "settings");
        return;
      }
      // CD-18: Cmd+` / Ctrl+` cycles Space filter (Personal -> Work -> All)
      if (mod && e.key === "`") {
        e.preventDefault();
        setPage("history");
        setSpaceFilter((prev) =>
          prev === "personal" ? "work" : prev === "work" ? "all" : "personal",
        );
        return;
      }
      if (e.key === "Escape") {
        if (moreFiltersOpen) {
          setMoreFiltersOpen(false);
          moreFilterButton.current?.focus();
        } else if (receiptOpenId) {
          setReceiptOpenId("");
        } else if (inspectorOpen) {
          setInspectorOpen(false);
        } else if (query) {
          search("");
        } else if (ordered.length || pendingCopy) {
          setOrdered([]);
          setPendingCopy(null);
          anchorRef.current = null;
          rangeBaseRef.current = [];
        } else if (expandedId) {
          setExpandedId("");
        } else {
          searchInput.current?.blur();
        }
        return;
      }
      if (
        page !== "history" ||
        (editable(e.target) && e.target !== searchInput.current)
      )
        return;
      const targetEl = e.target instanceof Element ? e.target : null;
      const isCardHit = Boolean(targetEl?.matches(".card-hit"));
      const interactive = Boolean(
        !isCardHit && targetEl?.closest("button,a,summary"),
      );
      const i = current ? visible.indexOf(current) : 0;
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const next =
          visible[
            Math.min(
              visible.length - 1,
              Math.max(0, i + (e.key === "ArrowDown" ? 1 : -1)),
            )
          ];
        if (next) {
          select(next.id);
          if (e.shiftKey) {
            if (!anchorRef.current) {
              const startId = current?.id ?? visible[0]?.id ?? next.id;
              anchorRef.current = startId;
              rangeBaseRef.current = ordered.filter((id) => id !== startId);
            }
            const from = visible.findIndex((c) => c.id === anchorRef.current);
            const to = visible.findIndex((c) => c.id === next.id);
            if (from >= 0 && to >= 0) {
              const span = visible
                .slice(Math.min(from, to), Math.max(from, to) + 1)
                .map((c) => c.id);
              if (from > to) span.reverse();
              setOrdered(Array.from(new Set([...rangeBaseRef.current, ...span])));
            }
          } else {
            anchorRef.current = next.id;
            rangeBaseRef.current = [];
          }
          const row = document.getElementById("clip-" + next.id);
          if (e.target !== searchInput.current) {
            row
              ?.querySelector<HTMLButtonElement>(".card-hit")
              ?.focus({ preventScroll: true });
          }
          row?.scrollIntoView({ block: "nearest" });
        }
        return;
      }
      if (e.key === "Enter" && current && !interactive) {
        e.preventDefault();
        void copy(multi.length ? multi : [current], e.shiftKey);
        return;
      }
      if (editable(e.target)) return;
      // CD-03: Bare X toggles selection in Main Split list
      if (e.key.toLowerCase() === "x" && !mod && !e.altKey && current && !interactive) {
        e.preventDefault();
        toggle(current.id);
        return;
      }
      if (e.key === " " && current && !interactive) {
        e.preventDefault();
        setReceiptOpenId("");
        setExpandedId((prev) => (prev === current.id ? "" : current.id));
        return;
      }
      if (mod && e.key.toLowerCase() === "z") {
        if (removed[0]) {
          e.preventDefault();
          undo();
        }
        return;
      }
      if (!current || interactive) return;
      if (e.key.toLowerCase() === "p" && !e.altKey) {
        e.preventDefault();
        update(current, { pinned: !current.pinned });
      }
      // Only from the clip list, never while another control has focus.
      if (
        (e.key === "Delete" || e.key === "Backspace") &&
        !e.repeat &&
        (isCardHit || targetEl === document.body)
      ) {
        e.preventDefault();
        remove(current);
      }
    },
  };

  useEffect(() => {
    const onPaste = (e: ClipboardEvent) => eventHandlersRef.current.paste(e);
    const onKey = (e: KeyboardEvent) => eventHandlersRef.current.key(e);
    window.addEventListener("paste", onPaste);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("paste", onPaste);
      window.removeEventListener("keydown", onKey);
    };
  }, []);

  const status = !session
    ? "This browser"
    : relayProblem
      ? "Relay problem"
      : syncing
        ? "Checking relay"
        : "Relay connected";
  const statusDetail = !session
    ? "Clips are saved in this browser."
    : relayProblem
      ? `${relayProblem} Retrying automatically.`
      : `Connected to ${session.base}. Uploaded clips reach only browsers using the same ID and key.`;

  useEffect(() => {
    if (filter === "codes" && filterCounts.codes === 0) {
      setFilter("all");
    }
  }, [filter, filterCounts.codes]);

  const availableFilters = useMemo(
    () => contentFilters.filter(([id]) => id !== "codes" || filterCounts.codes > 0),
    [filterCounts.codes],
  );
  const filterLimit = fullFilters ? availableFilters.length : narrow ? 2 : 4;
  const primaryChips = availableFilters.slice(0, filterLimit);
  const overflowChips = availableFilters.slice(filterLimit);
  const overflowActive = overflowChips.find(([id]) => id === filter);
  const hasFilters = Boolean(query || pinnedOnly || filter !== "all" || spaceFilter !== "all");
  const inspector = current && (
    <Inspector
      key={current?.id}
      item={current}
      relayConnected={Boolean(session)}
      change={(item) => {
        const changes: Partial<Clip> = {};
        if (item.text !== current.text) changes.text = item.text;
        if (item.pinned !== current.pinned) changes.pinned = item.pinned;
        if (item.tags !== current.tags) changes.tags = item.tags;
        if (item.space !== current.space) changes.space = item.space;
        return transaction(updateStoredClip(item, changes, saveClips)).then(
          () => true,
          () => false,
        );
      }}
      copy={(i, p) => copy([i], p)}
      copyAndBurnOtp={copyAndBurnOtp}
      promote={(i) => void promote(i)}
      remove={remove}
      burnOtp={burnOtp}
      dismissOtp={dismissOtp}
      send={session ? (i) => void transfer(i) : undefined}
      syncing={syncing}
      notify={notify}
    />
  );

  return (
    <div
      className="app aether-shell"
      data-space={spaceFilter}
      onClick={() => {
        if (moreFiltersOpen) setMoreFiltersOpen(false);
      }}
      onDragOver={(e) => {
        if (
          !welcome &&
          e.dataTransfer.types.some((t) =>
            ["Files", "text/plain", "text/html", "text/uri-list"].includes(t),
          )
        ) {
          e.preventDefault();
          setDrag(true);
        }
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null))
          setDrag(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setDrag(false);
        if (!welcome)
          void add(transferred(e.dataTransfer, captureSpace)).catch(() => {});
      }}
    >
      <div className="sr-only" aria-live="polite" aria-atomic="true">
        {srAnnouncement}
      </div>

      {/* =================================================================
          ROW 1 — LOCKED 46px TOP BAR (Brand · Space Filter · Controls)
          ================================================================= */}
      <header className="top-bar">
        <div className="top-left">
          <button
            type="button"
            className="brand brand-btn"
            onClick={() => go("history")}
            title="UniSync Web Companion"
          >
            <BrandPrismMark size={20} />
            <span className="brand-name">UniSync</span>
            <span className="brand-tag hide-sm">Web</span>
          </button>

          <div
            className="seg space-filter-seg"
            role="group"
            aria-label="Space filter"
          >
            <button
              type="button"
              aria-pressed={page === "history" && spaceFilter === "personal"}
              className={
                page === "history" && spaceFilter === "personal" ? "on-em" : ""
              }
              title="Personal Space"
              onClick={() => {
                setPage("history");
                setSpaceFilter("personal");
              }}
            >
              <SpaceGlyph space="personal" size={8} />
              <span>Personal</span>
              <span className="seg-cnt">{spaceCounts.personal}</span>
            </button>
            <button
              type="button"
              aria-pressed={page === "history" && spaceFilter === "work"}
              className={
                page === "history" && spaceFilter === "work" ? "on-work" : ""
              }
              title="Work Space"
              onClick={() => {
                setPage("history");
                setSpaceFilter("work");
              }}
            >
              <SpaceGlyph
                space="work"
                variant="icon"
                size={12}
                active={page === "history" && spaceFilter === "work"}
              />
              <span>Work</span>
              <span className="seg-cnt">{spaceCounts.work}</span>
            </button>
            <button
              type="button"
              aria-pressed={page === "history" && spaceFilter === "all"}
              className={
                page === "history" && spaceFilter === "all" ? "on" : ""
              }
              title="All Spaces"
              onClick={() => {
                setPage("history");
                setSpaceFilter("all");
              }}
            >
              <SpaceGlyph space="both" size={8} />
              <span>All</span>
              <span className="seg-cnt hide-sm">{spaceCounts.all}</span>
            </button>
          </div>
        </div>

        <div className="top-right">
          <button
            type="button"
            className={"btn pill status-pill hide-mobile " + (session ? "em" : "") + (page === "relay" ? " on-nav" : "")}
            title={session ? statusDetail : "Open browser-to-browser relay (currently saving in this browser only)"}
            aria-label={session ? status : "Relay"}
            aria-describedby="relay-status-desc"
            aria-current={page === "relay" ? "page" : undefined}
            onClick={() => go(page === "relay" ? "history" : "relay")}
          >
            {session ? (
              <ShieldCheckIcon size={13} active />
            ) : (
              <PlugIcon size={13} active={page === "relay"} />
            )}
            <span className="hide-sm">{session ? status : "Relay"}</span>
          </button>
          <span id="relay-status-desc" className="sr-only">
            {statusDetail}
          </span>

          <button
            type="button"
            className={"btn pill capture-btn" + (page === "history" ? " pri" : "")}
            aria-label={`Capture clipboard to ${spaceLabels[captureSpace]}`}
            title={`Capture clipboard to ${spaceLabels[captureSpace]} Space`}
            onClick={capture}
            disabled={!ready}
          >
            <BoltIcon size={13} active />
            <span className="hide-sm">Capture</span>
            <span className={`capture-space-tag is-${captureSpace}`}>
              <SpaceGlyph space={captureSpace} size={8} />
              <span>{spaceLabels[captureSpace]}</span>
            </span>
          </button>

          {session && (
            <button
              type="button"
              className="btn icon-only"
              title="Lock relay"
              aria-label="Lock relay"
              onClick={() => {
                lockRelay("Relay locked.");
              }}
            >
              <LockIcon size={13} />
            </button>
          )}

          <div className="top-nav-icons hide-mobile" role="navigation" aria-label="Workspace pages">
            {destinations
              .filter(({ id }) => id !== "relay")
              .map(({ id, name, Icon }) => {
              const isCurrent = page === id;
              return (
                <button
                  type="button"
                  key={id}
                  className={"btn icon-only" + (isCurrent ? " on-nav" : "")}
                  title={name}
                  aria-label={name}
                  aria-current={isCurrent ? "page" : undefined}
                  onClick={() => go(isCurrent ? "history" : id)}
                >
                  <Icon size={14} active={isCurrent} />
                </button>
              );
            })}
          </div>
        </div>
      </header>

      {/* =================================================================
          ROW 2 — LOCKED 46px FEED TOOLBAR (Search + Responsive Chips)
          Zero cluttered 3rd row, zero horizontal scrollbar (CD-09).
          ================================================================= */}
      {page === "history" && (
        <div
          className="dash-toolbar"
          onClick={(e) => e.stopPropagation()}
        >
          <div className="search-box">
            <SearchIcon size={13} color="var(--us-ink-3)" />
            <input
              ref={searchInput}
              value={query}
              onChange={(e) => search(e.target.value)}
              type="search"
              placeholder="Search clips…"
              aria-label="Search clipboard"
            />
            {query ? (
              <button
                type="button"
                className="search-clear"
                aria-label="Clear search"
                onClick={() => {
                  search("");
                  searchInput.current?.focus();
                }}
              >
                <CloseIcon size={11} />
              </button>
            ) : (
              !touch && <kbd className="hide-sm">/</kbd>
            )}
          </div>

          <div className="filter-strip" role="group" aria-label="Content filters">
            {primaryChips.map(([id, label, Icon]) => (
              <button
                type="button"
                key={id}
                className={"fchip" + (filter === id ? " on" : "")}
                aria-pressed={filter === id}
                aria-label={label}
                onClick={() => {
                  setFilter(id);
                  setMoreFiltersOpen(false);
                }}
              >
                <Icon size={12} active={filter === id} />
                <span>{label}</span>
                {id !== "all" && filterCounts[id] > 0 && <span className="fchip-cnt">{filterCounts[id]}</span>}
              </button>
            ))}
            {overflowChips.length > 0 && (
              <div className="more-wrap">
                <button
                  ref={moreFilterButton}
                  type="button"
                  className={"fchip" + (overflowActive ? " on" : "")}
                  aria-expanded={moreFiltersOpen}
                  aria-label={overflowActive ? "More filters, " + overflowActive[1] + " selected" : "More filters"}
                  onClick={() => setMoreFiltersOpen((v) => !v)}
                >
                  <span>{overflowActive?.[1] ?? "More"}</span>
                  <ChevronDownIcon size={11} />
                </button>
                {moreFiltersOpen && (
                  <div className="dropdown-menu" role="group" aria-label="More filters">
                    {overflowChips.map(([id, label, Icon]) => (
                      <button
                        type="button"
                        aria-pressed={filter === id}
                        aria-label={label}
                        key={id}
                        className={"dropdown-item" + (filter === id ? " on" : "")}
                        onClick={() => {
                          setFilter(id);
                          setMoreFiltersOpen(false);
                          moreFilterButton.current?.focus();
                        }}
                      >
                        <span className="row"><Icon size={13} active={filter === id} />{label}</span>
                        <span className="muted">{filterCounts[id]}</span>
                      </button>
                    ))}
                  </div>
                )}
              </div>
            )}
            <button
              type="button"
              className={"fchip pinned-filter" + (pinnedOnly ? " on" : "")}
              aria-label="Pinned"
              title="Pinned"
              aria-pressed={pinnedOnly}
              onClick={() => {
                setPinnedOnly((value) => !value);
                setMoreFiltersOpen(false);
              }}
            >
              <PinIcon size={14} active={pinnedOnly} />
            </button>
          </div>
        </div>
      )}

      {/* =================================================================
          MAIN STAGE — MASTER–DETAIL SPLIT OR SUBPAGE
          ================================================================= */}
      {page === "history" ? (
        <div className="split-layout">
          <main className={"master-pane" + (!current ? " master-empty" : "")} aria-label="Clips">
            <div className="master-scroll">
              {failure && (
                <div className="vault-alert" role="alert">
                  <p>{failure}</p>
                  <div className="actions">
                    <button
                      type="button"
                      className="btn sm"
                      onClick={() => {
                        setRetried(true);
                        void reload().catch((e) => setFailure(String(e)));
                      }}
                    >
                      Retry
                    </button>
                  </div>
                  {retried && (
                    <div className="vault-reset">
                      <p>
                        Resetting deletes every clip stored in this browser and
                        cannot be undone. Type RESET to confirm.
                      </p>
                      <input
                        aria-label="Type RESET to confirm"
                        value={resetWord}
                        onChange={(e) => setResetWord(e.target.value)}
                        autoComplete="off"
                      />
                      <button
                      type="button"
                      className="btn sm rose"
                      disabled={resetWord !== "RESET"}
                      onClick={() =>
                        void resetVault()
                          .then(({ clips }) => {
                            setItems(clips);
                            setCorrupted(0);
                            setFailure("");
                            setReady(true);
                            notify("Local vault reset.");
                          })
                          .catch((e) => setFailure(String(e)))
                      }
                    >
                      Reset local vault
                    </button>
                    </div>
                  )}
                </div>
              )}

              {corrupted > 0 && !failure && (
                <div className="vault-alert" role="status">
                  <p>
                    {corrupted} unreadable{" "}
                    {corrupted === 1 ? "entry was" : "entries were"} skipped
                    while opening local storage. Your other clips are intact.
                  </p>
                </div>
              )}

              <div className="stream-list">
                {sections.map((section) => (
                  <div key={section.key} className="stream-group">
                    <div className="group-lbl">
                      <span>{section.label}</span>
                      {section.key === "examples" ? (
                        <button className="btn sm" type="button" onClick={() => void removeExamples().catch(() => {})}>
                          Remove examples
                        </button>
                      ) : <span>{section.items.length}</span>}
                    </div>
                    {section.items.map((item) => (
                      <InlineClipRow
                        key={item.id}
                        item={item}
                        focused={current?.id === item.id}
                        expanded={expandedId === item.id}
                        receiptOpen={receiptOpenId === item.id}
                        order={multi.findIndex((i) => i.id === item.id)}
                        hasSelection={multi.length > 0}
                        clockNow={clockNow}
                        relayConnected={Boolean(session)}
                        syncing={syncing}
                        onFocusSelect={select}
                        onRowClick={handleRowClick}
                        onToggleExpand={(id) =>
                          setExpandedId((prev) => (prev === id ? "" : id))
                        }
                        onToggleOrder={toggle}
                        onToggleReceipt={(id) =>
                          setReceiptOpenId((prev) => (prev === id ? "" : id))
                        }
                        onCloseReceipt={() => setReceiptOpenId("")}
                        onCopy={(i, p) => void copy([i], p)}
                        onCopyValue={copyValue}
                        onCopyAndBurnOtp={copyAndBurnOtp}
                        onBurnOtp={burnOtp}
                        onDismissOtp={dismissOtp}
                        onTogglePin={(i) => update(i, { pinned: !i.pinned })}
                        onChangeSpace={(i, target) => {
                          update(i, { space: target });
                          notify(`Moved to ${spaceLabels[target]} Space`);
                        }}
                        onRemove={remove}
                        onOpenInspector={openInspector}
                        onSendRelay={
                          session ? (i) => void transfer(i) : undefined
                        }
                      />
                    ))}
                  </div>
                ))}
              </div>

              {!visible.length && !failure && (
                <div className="empty">
                  <ClipboardIcon size={30} active color="var(--us-ink-3)" />
                  <h2>{!ready ? "Opening workspace…" : hasFilters ? "No matching clips" : "Paste or choose a file to add a clip"}</h2>
                  {ready && (
                    <div className="actions" style={{ justifyContent: "center" }}>
                      {hasFilters ? (
                        <button type="button" className="btn" onClick={() => {
                          search("");
                          setFilter("all");
                          setPinnedOnly(false);
                          setSpaceFilter("all");
                        }}>Show all clips</button>
                      ) : (
                        <>
                          <button type="button" className="btn" onClick={capture}>Paste</button>
                          <button type="button" className="btn" onClick={() => upload.current?.click()}>Choose a file</button>
                          {!items.some(isExample) && (
                            <button type="button" className="btn" onClick={() => void add(sampleClips()).catch(() => {})}>Try examples</button>
                          )}
                        </>
                      )}
                    </div>
                  )}
                </div>
              )}
            </div>

            {current && <button
              type="button"
              className="dropzone"
              onClick={() => upload.current?.click()}
            >
              <UploadIcon size={14} color="var(--us-accent-fg)" />
              <span className="trunc">
                Paste or drop into {spaceLabels[captureSpace]}
              </span>
              {!touch && <kbd>{MOD_GLYPH}V</kbd>}
            </button>}
          </main>

          {current && (compact ? (
            <dialog
              ref={inspectorDialog}
              className="inspector-dialog"
              aria-labelledby="inspector-title"
              onKeyDown={(e) => {
                if (e.key !== "Tab") return;
                const focusable = [...e.currentTarget.querySelectorAll<HTMLElement>(
                  "button, a[href], input, textarea, select, summary, [tabindex]",
                )].filter((el) => el.tabIndex >= 0 && !el.matches(":disabled") && el.getClientRects().length);
                const first = focusable[0];
                const last = focusable.at(-1);
                if (e.shiftKey && document.activeElement === first) {
                  e.preventDefault();
                  last?.focus();
                } else if (!e.shiftKey && document.activeElement === last) {
                  e.preventDefault();
                  first?.focus();
                }
              }}
              onCancel={(e) => {
                e.preventDefault();
                if (receiptOpenId) setReceiptOpenId("");
                else setInspectorOpen(false);
              }}
              onClick={(e) => {
                if (e.target === e.currentTarget) setInspectorOpen(false);
              }}
            >
              {drawerOpen && (
                <>
                  <button className="btn icon-only mobile-close-btn" type="button"
                    aria-label="Close clip details" onClick={() => setInspectorOpen(false)}>
                    <CloseIcon size={16} />
                  </button>
                  {inspector}
                </>
              )}
              {drawerOpen && notice && <div className="drawer-notice" role="status">{notice}</div>}
            </dialog>
          ) : inspector)}

          {(multi.length > 0 || pendingCopy) && (
            <div className="selection-dock" role="region" aria-label="Selection actions">
              {pendingCopy ? (
                <>
                  <button
                    type="button"
                    className="btn pri sm"
                    disabled={copying}
                    onClick={() =>
                      void copy(
                        pendingCopy.items,
                        pendingCopy.plainOnly,
                        pendingCopy.index,
                      )
                    }
                  >
                    <CopyIcon size={12} />
                    Copy next ({pendingCopy.index + 1} of{" "}
                    {pendingCopy.items.length})
                  </button>
                  <button
                    type="button"
                    className="btn sm"
                    onClick={() => setPendingCopy(null)}
                  >
                    Stop
                  </button>
                </>
              ) : (
                <>
                  <span className="dock-count">
                    {multi.length} selected
                  </span>
                  <button
                    type="button"
                    className="btn pri sm"
                    disabled={copying}
                    onClick={() => void copy(multi)}
                  >
                    <CopyIcon size={12} />
                    Copy in order
                  </button>
                  <button
                    type="button"
                    className="btn sm em"
                    onClick={() => updateBatchSpace(multi, "personal")}
                  >
                    <SpaceGlyph space="personal" size={8} />
                    Personal
                  </button>
                  <button
                    type="button"
                    className="btn sm work"
                    onClick={() => updateBatchSpace(multi, "work")}
                  >
                    <SpaceGlyph space="work" variant="icon" size={11} />
                    Work
                  </button>
                  <button
                    type="button"
                    className="btn sm ghost"
                    onClick={() => {
                      setOrdered([]);
                      anchorRef.current = null;
                      rangeBaseRef.current = [];
                    }}
                  >
                    Clear
                  </button>
                </>
              )}
            </div>
          )}
        </div>
      ) : (
        <main className="page-wrap">
          <div className="page-back-bar">
            <button
              type="button"
              className="btn sm"
              onClick={() => go("history")}
            >
              Back to Clips
            </button>
          </div>
          {page === "relay" ? (
            <RelayPanel
              session={session}
              problem={relayProblem}
              lastOk={relayHealth.lastOk}
              syncing={syncing}
              shareLink={relayLink}
              setShareLink={setRelayLink}
              onConnect={(next) => {
                if (next) connectRelay(next);
                else lockRelay();
              }}
              refresh={() => void transfer()}
            />
          ) : page === "downloads" ? (
            <Downloads />
          ) : (
            <section className="page">
              <div className="page-icon">
                <SettingsIcon size={20} active />
              </div>
              <h1>Settings</h1>
              <div className="panel">
                <Appearance value={appearance} />
              </div>
              <div className="panel">
                <h2>
                  <ShieldCheckIcon size={16} active color="var(--us-sig-em)" />
                  Browser workspace
                </h2>
                <p>
                  {realClips.length} clips saved in this browser (
                  {spaceCounts.personal} Personal · {spaceCounts.work} Work).
                  They are scrambled with a key kept in the same browser profile,
                  so anyone who can use this profile can read them.
                </p>
                {persisted !== undefined && (
                  <p className="muted">
                    {persisted
                      ? "The browser has agreed to keep this data when space runs low."
                      : "The browser may delete this data when space runs low."}
                  </p>
                )}
                <div className="actions">
                  <button
                    type="button"
                    className="btn"
                    onClick={() => setWelcome(true)}
                  >
                    About local storage
                  </button>
                  <button
                    type="button"
                    className="btn rose"
                    disabled={realClips.length === 0}
                    onClick={() => {
                      const ids = realClips.map((c) => c.id);
                      if (ids.length) setConfirmClearAllIds(ids);
                    }}
                  >
                    Delete saved clips
                  </button>
                </div>
              </div>
            </section>
          )}
        </main>
      )}

      {/* =================================================================
          BOTTOM STATUS BAR (38px)
          ================================================================= */}
      <footer className="status-bar">
        <span className="row status-bar-left">
          <span
            className={"dot" + (session ? "" : " off")}
            aria-hidden="true"
          />
          <LockIcon size={12} color="var(--us-ink-3)" />
          <span className="trunc">
            {session ? status : "This browser"}
          </span>
        </span>
        <span className="status-bar-hints hide-md">
          {MOD_GLYPH}K Search · {MOD_GLYPH}` Space · ↵ Copy
        </span>
        <span className="status-bar-right">UniSync Web</span>
      </footer>

      <nav className="bottom-nav" aria-label="Mobile tabs">
        <button
          type="button"
          className={page === "history" ? "active" : ""}
          aria-current={page === "history" ? "page" : undefined}
          onClick={() => go("history")}
        >
          <ClockIcon size={16} active={page === "history"} />
          <span>Clips</span>
        </button>
        {destinations.map(({ id, shortName, Icon }) => {
          const activePage = page === id;
          return (
            <button
              type="button"
              key={id}
              className={activePage ? "active" : ""}
              aria-current={activePage ? "page" : undefined}
              onClick={() => go(id)}
            >
              <Icon size={16} active={activePage} />
              <span>{shortName}</span>
            </button>
          );
        })}
      </nav>

      <input
        hidden
        multiple
        type="file"
        ref={upload}
        onChange={(e) => {
          const list = Array.from(e.target.files || [], (f) =>
            fileClip(f, f.name, captureSpace),
          );
          e.target.value = "";
          void add(list).catch(() => {});
        }}
      />

      {drag && (
        <div className="drop-overlay" aria-hidden="true">
          <DownloadIcon size={28} active color="var(--us-accent-fg)" />
          <span>Drop to capture into {spaceLabels[captureSpace]}</span>
        </div>
      )}

      <div className="toasts">
        <UpdateNotice />
        {removed[0] && (
          <UndoToast key={removed[0].id} item={removed[0]} onUndo={undo} />
        )}
        {notice && !drawerOpen && (
          <div role="status" aria-live="polite" className="toast-pill">
            <CheckIcon size={13} active color="var(--us-sig-em)" />
            <span>{notice}</span>
          </div>
        )}
      </div>

      <dialog ref={dialog} onCancel={dismiss}>
        <BrandPrismMark size={40} />
        <h1>Your private clipboard</h1>
        <p>
          Clips and attachments are saved in this browser. Organize them in
          Personal and Work, or link another browser through a relay — desktop
          and phone apps don&apos;t sync with this web page yet.
        </p>
        <p>
          Select a clip to see its details or move it between spaces.
        </p>
        <button type="button" className="btn pri" onClick={dismiss}>
          Open workspace
        </button>
      </dialog>

      <dialog
        ref={confirmDialog}
        onCancel={(e) => {
          e.preventDefault();
          setConfirmRemove(null);
        }}
      >
        <h1>Delete pinned clip?</h1>
        <p>This clip is pinned. You can undo the removal for 60 seconds.</p>
        <div className="actions">
          <button
            type="button"
            className="btn"
            autoFocus
            onClick={() => setConfirmRemove(null)}
          >
            Cancel
          </button>
          <button
            type="button"
            className="btn rose confirm-delete"
            onClick={() => {
              const target = confirmRemove;
              setConfirmRemove(null);
              if (target) commitRemove(target);
            }}
          >
            Delete
          </button>
        </div>
      </dialog>

      <dialog
        ref={clearAllDialog}
        aria-labelledby="clear-all-title"
        onCancel={(e) => {
          e.preventDefault();
          setConfirmClearAllIds(null);
        }}
      >
        <h1 id="clear-all-title">Delete all clips saved in this browser?</h1>
        <p>
          This permanently deletes all {confirmClearAllIds?.length ?? 0} saved{" "}
          {(confirmClearAllIds?.length ?? 0) === 1 ? "clip" : "clips"} from this
          browser profile, including pinned clips.
          {removed.length > 0 ? " Clips already waiting in Undo keep their timer." : ""}
        </p>
        <div className="actions">
          <button
            type="button"
            className="btn"
            autoFocus
            onClick={() => setConfirmClearAllIds(null)}
          >
            Cancel
          </button>
          <button
            type="button"
            className="btn rose confirm-delete"
            onClick={() => {
              const targetIds = confirmClearAllIds ?? [];
              setConfirmClearAllIds(null);
              if (targetIds.length) {
                void deleteAllSavedClips(targetIds).catch((e) => notify(String(e)));
              }
            }}
          >
            Delete clips
          </button>
        </div>
      </dialog>
    </div>
  );
}
