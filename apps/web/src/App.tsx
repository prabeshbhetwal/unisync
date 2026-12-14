import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDownToLine,
  Check,
  CircleDot,
  ClipboardList,
  Copy,
  FolderDown,
  History,
  LockKeyhole,
  Menu,
  Pin,
  Search,
  Settings,
  ShieldCheck,
  Upload,
  Zap,
} from "lucide-react";
import {
  classifySmartLens,
  clipTimestamp,
  copyClip,
  fileClip,
  isOtpExpired,
  promoteClipInList,
  readClipboard,
  smartLenses,
  smartLensLabels,
  transferred,
  type Clip,
  type SmartLens,
} from "./clips";
import { loadClips, purge, resetVault, saveClips } from "./vault";
import { receive, send, type Session } from "./relay";
import { useAppearance } from "./tokens";
import { Appearance } from "./components/Appearance";
import { smartLensGlyphs } from "./components/ClipView";
import { InlineClipRow } from "./components/InlineClipRow";
import { Inspector } from "./components/Inspector";
import { RelayPanel } from "./components/RelayPanel";
import { Downloads } from "./components/Downloads";

type Filter = SmartLens | "all" | "pinned";
type Page = "history" | "relay" | "downloads" | "settings";
const destinations = [
  { id: "relay", name: "Relay & Circle", Icon: CircleDot },
  { id: "downloads", name: "Apps & Downloads", Icon: FolderDown },
  { id: "settings", name: "Settings", Icon: Settings },
] as const;
const editable = (el: EventTarget | null) =>
  el instanceof HTMLElement &&
  (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));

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
        Clip removed · <span aria-hidden="true">{seconds}s</span>
      </span>
      <button type="button" onClick={onUndo}>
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
  if (pinned.length) sections.push({ key: "pinned", label: "Pinned", items: pinned });
  if (today.length) sections.push({ key: "today", label: "Today", items: today });
  if (earlier.length) sections.push({ key: "earlier", label: "Earlier", items: earlier });
  return sections;
}

export default function App() {
  const appearance = useAppearance();
  const [items, setItems] = useState<Clip[]>([]),
    [ready, setReady] = useState(false),
    [failure, setFailure] = useState(""),
    [corrupted, setCorrupted] = useState(0);
  const [page, setPage] = useState<Page>("history"),
    [filter, setFilter] = useState<Filter>("all"),
    [query, search] = useState("");
  const [cursor, select] = useState(""),
    [expandedId, setExpandedId] = useState(""),
    [receiptOpenId, setReceiptOpenId] = useState(""),
    [ordered, setOrdered] = useState<string[]>([]),
    [inspectorOpen, setInspectorOpen] = useState(false),
    [nav, setNav] = useState(false);
  const [notice, notify] = useState(""),
    [srAnnouncement, setSrAnnouncement] = useState(""),
    [drag, setDrag] = useState(false),
    [clockNow, setClockNow] = useState(() => Date.now());
  const [session, setSession] = useState<Session>(),
    [syncing, sync] = useState(false);
  const [welcome, setWelcome] = useState(
    () => !localStorage.getItem("unisync.welcomed"),
  );
  const [confirmRemove, setConfirmRemove] = useState<Clip | null>(null);
  const [pendingCopy, setPendingCopy] = useState<{
    items: Clip[];
    index: number;
    plainOnly: boolean;
  } | null>(null);

  const dialog = useRef<HTMLDialogElement>(null),
    confirmDialog = useRef<HTMLDialogElement>(null),
    searchInput = useRef<HTMLInputElement>(null),
    upload = useRef<HTMLInputElement>(null);
  const channel = useRef<BroadcastChannel | null>(null),
    queue = useRef(Promise.resolve()),
    sessionRef = useRef(session),
    anchorRef = useRef<string | null>(null),
    rangeBaseRef = useRef<string[]>([]);
  sessionRef.current = session;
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

  const filterCounts = useMemo(() => {
    const counts: Record<Filter, number> = {
      all: active.length,
      pinned: 0,
      codes: 0,
      notes: 0,
      web_contacts: 0,
      dev_design: 0,
      media: 0,
      files: 0,
    };
    for (const item of active) {
      if (item.pinned) counts.pinned += 1;
      counts[classifySmartLens(item)] += 1;
    }
    return counts;
  }, [active]);

  const visible = useMemo(() => {
    const q = query.toLowerCase();
    return active.filter(
      (i) =>
        (filter === "all" ||
          (filter === "pinned"
            ? i.pinned
            : classifySmartLens(i) === filter)) &&
        (!q ||
          [
            i.text,
            i.source,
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
  }, [active, filter, query]);

  const sections = useMemo(
    () => groupStreamItems(visible, clockNow),
    [visible, clockNow],
  );

  const current = useMemo(
    () => visible.find((i) => i.id === cursor) || visible[0],
    [visible, cursor],
  );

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
    // Low-frequency 30s clock for relative timestamps (never 1s global re-render storm).
    const timer = window.setInterval(() => setClockNow(Date.now()), 30_000);
    return () => {
      channel.current?.close();
      channel.current = null;
      window.clearInterval(timer);
    };
  }, [reload]);

  const transaction = useCallback(
    (work: (latest: Clip[]) => Promise<Clip[] | void>) => {
      const run = async () => {
        const { clips: latest } = await loadClips();
        const optimistic = await work(latest);
        if (optimistic) {
          setItems((prev) => mergePreservingBlobs(prev, optimistic));
        } else {
          await reload();
        }
        channel.current?.postMessage("updated");
      };
      const next = queue.current.then(async () => {
        if (navigator.locks)
          await navigator.locks.request("unisync.workspace.write", run);
        else await run();
      });
      queue.current = next.catch((e) =>
        notify("Workspace update failed. " + String(e)),
      );
      return next;
    },
    [reload],
  );

  // Schedule a single precise purge timer for the earliest removedUntil deadline.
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

  // Schedule a single precise timer to auto-hide & purge expired OTP items.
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

  // Clear stuck drag overlay if drag is cancelled with Escape or window loses focus.
  useEffect(() => {
    const clearDrag = () => setDrag(false);
    window.addEventListener("dragend", clearDrag);
    window.addEventListener("blur", clearDrag);
    return () => {
      window.removeEventListener("dragend", clearDrag);
      window.removeEventListener("blur", clearDrag);
    };
  }, []);

  useEffect(() => {
    if (!session) return;
    let timer: ReturnType<typeof setTimeout>;
    const reset = () => {
      clearTimeout(timer);
      timer = setTimeout(() => {
        setSession(undefined);
        notify("Relay locked after 15 minutes of inactivity.");
      }, 900000);
    };
    reset();
    window.addEventListener("pointerdown", reset);
    window.addEventListener("keydown", reset);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("pointerdown", reset);
      window.removeEventListener("keydown", reset);
    };
  }, [session]);

  function dismiss() {
    if (dialog.current?.open) dialog.current.close();
    localStorage.setItem("unisync.welcomed", "1");
    setWelcome(false);
  }
  function go(p: Page, f: Filter = "all") {
    setPage(p);
    setFilter(f);
    setNav(false);
    setInspectorOpen(false);
    setReceiptOpenId("");
    setOrdered([]);
    setPendingCopy(null);
    anchorRef.current = null;
    rangeBaseRef.current = [];
  }
  function focusSearch() {
    go("history");
    if (searchInput.current) searchInput.current.focus();
    else requestAnimationFrame(() => searchInput.current?.focus());
  }
  function update(item: Clip, fields: Partial<Clip>) {
    void transaction(async (latest) => {
      const found = latest.find((i) => i.id === item.id);
      if (!found) return latest;
      const updated = { ...found, ...fields };
      await saveClips([updated]);
      return latest.map((i) => (i.id === item.id ? updated : i));
    }).catch(() => {});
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
    setSrAnnouncement("Clip removed. Undo available for 60 seconds.");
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
    setSrAnnouncement("Verification code burned.");
    notify("Verification code burned");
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
        setSrAnnouncement("Verification code copied and burned.");
        notify("Code copied & burned");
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
    setSrAnnouncement("Marked as not an OTP.");
    notify("Marked as not an OTP");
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
      notify("Clipboard is empty. Paste text or drop a file here.");
      return;
    }
    await transaction(async (latest) => {
      await saveClips(incoming);
      const ids = new Set(incoming.map((c) => c.id));
      return [...incoming, ...latest.filter((c) => !ids.has(c.id))];
    });
    go("history");
    search("");
    select(incoming[0].id);
    setExpandedId(incoming[0].id);
    notify(
      incoming.length === 1
        ? "Clip captured"
        : incoming.length + " clips captured",
    );
  }
  async function capture() {
    try {
      await add(await readClipboard());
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
    if (copyBusy.current || !list.length) return;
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
              `Browser paused sequential copy at ${index + 1} of ${list.length}. Click “Copy next” when back in this tab.`,
            );
            return;
          }
          throw err;
        }
        await promote(list[index]);
        if (list[index].otpInfo && !list[index].otpDismissed) {
          update(list[index], {
            otpInfo: { ...list[index].otpInfo!, consumedAtMs: Date.now() },
          });
        }
        notify(
          list.length === 1
            ? list[index].otpInfo && !list[index].otpDismissed
              ? "Verification code copied"
              : "Copied to clipboard"
            : "Copied " + (index + 1) + " of " + list.length,
        );
      }
      setPendingCopy(null);
    } catch (e) {
      notify(String(e));
    } finally {
      copyBusy.current = false;
      setCopying(false);
    }
  }
  async function transfer(item?: Clip) {
    if (!session) return;
    if (syncing) {
      notify("A relay sync is already in progress.");
      return;
    }
    sync(true);
    try {
      if (item) {
        await send(session, item);
        update(item, { syncedViaRelay: true });
        notify("Sent · Encrypted");
      } else {
        const { clips, skipped, nextSeq } = await receive(session);
        if (session !== sessionRef.current) return;
        let added = 0;
        let updatedCount = 0;
        await transaction(async (latest) => {
          const byId = new Map(latest.map((i) => [i.id, i]));
          const toSave: Clip[] = [];
          for (const incoming of clips) {
            const existing = byId.get(incoming.id);
            if (!existing) {
              byId.set(incoming.id, incoming);
              toSave.push(incoming);
              added += 1;
            } else if (clipTimestamp(incoming) > clipTimestamp(existing)) {
              const merged: Clip = {
                ...existing,
                updated: clipTimestamp(incoming),
                pinned: incoming.pinned,
                tags: incoming.tags,
                syncedViaRelay: true,
                ...(incoming.otpInfo ? { otpInfo: incoming.otpInfo } : {}),
                ...(incoming.expiresAtMs
                  ? { expiresAtMs: incoming.expiresAtMs }
                  : {}),
              };
              byId.set(incoming.id, merged);
              toSave.push(merged);
              updatedCount += 1;
            }
          }
          if (!toSave.length) return latest;
          await saveClips(toSave);
          return Array.from(byId.values());
        });
        if (session !== sessionRef.current) return;
        if (nextSeq > session.afterSeq) {
          setSession((prev) =>
            prev === session ? { ...prev, afterSeq: nextSeq } : prev,
          );
        }
        if (added || updatedCount) setClockNow(Date.now());
        notify(
          (added || !updatedCount
            ? added + (added === 1 ? " new clip received" : " new clips received")
            : updatedCount +
              (updatedCount === 1 ? " clip updated" : " clips updated")) +
            (added && updatedCount ? ` · ${updatedCount} updated` : "") +
            (skipped
              ? " · " + skipped + " unreadable or unsupported envelopes"
              : ""),
        );
      }
    } catch (e) {
      notify(String(e));
    } finally {
      sync(false);
    }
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
      setExpandedId((prev) => (prev === item.id ? "" : item.id));
    }
  }

  // Stable global paste/keydown listener via ref — zero teardown/rebind churn.
  const eventHandlersRef = useRef<{
    paste: (e: ClipboardEvent) => void;
    key: (e: KeyboardEvent) => void;
  }>({ paste: () => {}, key: () => {} });

  eventHandlersRef.current = {
    paste(e: ClipboardEvent) {
      if (editable(e.target) || welcome || confirmRemove || !e.clipboardData)
        return;
      const clips = transferred(e.clipboardData);
      if (clips.length) {
        e.preventDefault();
        void add(clips).catch(() => {});
      }
    },
    key(e: KeyboardEvent) {
      const mod = e.ctrlKey || e.metaKey;
      if (welcome || confirmRemove) return;
      if (
        (mod && ["k", "f"].includes(e.key.toLowerCase())) ||
        (e.key === "/" && !editable(e.target))
      ) {
        e.preventDefault();
        focusSearch();
        return;
      }
      if (mod && !e.altKey && e.key === ",") {
        e.preventDefault();
        go("settings");
        return;
      }
      if (e.key === "Escape") {
        // Progressive Escape: receipt flyout -> deep inspector -> mobile nav -> search -> multi-selection -> expanded accordion.
        if (receiptOpenId) {
          setReceiptOpenId("");
        } else if (inspectorOpen) {
          setInspectorOpen(false);
        } else if (nav) {
          setNav(false);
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
        inspectorOpen ||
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
      if (e.key === "Delete" || e.key === "Backspace") {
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

  const title =
    filter === "all"
      ? "Live Stream"
      : filter === "pinned"
        ? "Pinned"
        : smartLensLabels[filter];
  const status = syncing
    ? "E2EE · syncing"
    : session
      ? "E2EE · via relay"
      : "Local only";
  const statusDetail = session
    ? `End-to-end encrypted via ${session.base}. Keys stay in this browser tab.`
    : "End-to-end encrypted locally in this browser. Connect a relay to sync with your Circle.";
  const filters: Filter[] = ["all", "pinned", ...smartLenses];
  function filterButton(f: Filter) {
    const Icon =
      f === "all" ? History : f === "pinned" ? Pin : smartLensGlyphs[f];
    return (
      <button
        type="button"
        key={f}
        onClick={() => go("history", f)}
        aria-current={page === "history" && filter === f ? "page" : undefined}
        className={page === "history" && filter === f ? "active" : ""}
      >
        <Icon aria-hidden="true" />
        {f === "all"
          ? "Live Stream"
          : f === "pinned"
            ? "Pinned"
            : smartLensLabels[f]}
        <small>{filterCounts[f]}</small>
      </button>
    );
  }
  return (
    <div
      className="app"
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
        if (!welcome) void add(transferred(e.dataTransfer)).catch(() => {});
      }}
    >
      <div className="sr-only" aria-live="polite" aria-atomic="true">
        {srAnnouncement}
      </div>
      <header>
        <button
          type="button"
          className="icon menu"
          onClick={() => setNav(!nav)}
          aria-label="Show navigation"
          aria-expanded={nav}
        >
          <Menu aria-hidden="true" />
        </button>
        <div className="brand">
          <img src="./icon.svg" alt="" />
          UniSync <span>Web</span>
        </div>
        <button
          type="button"
          className={"status " + (session ? "connected" : "")}
          title={statusDetail}
          aria-label={statusDetail}
          onClick={() => go("relay")}
        >
          {session ? (
            <ShieldCheck aria-hidden="true" />
          ) : (
            <LockKeyhole aria-hidden="true" />
          )}
          <span>{status}</span>
        </button>
        <div className="header-tools">
          <button type="button" className="header-search" onClick={focusSearch}>
            <Search aria-hidden="true" />
            Search{" "}
            <kbd>{navigator.platform.includes("Mac") ? "⌘" : "Ctrl"} K</kbd>
          </button>
          <button
            type="button"
            className="primary"
            aria-label="Capture clipboard"
            title="Capture clipboard"
            onClick={capture}
            disabled={!ready}
          >
            <Zap aria-hidden="true" />
            <span>Capture now</span>
          </button>
          {session && (
            <button
              type="button"
              className="icon"
              title="Lock relay"
              aria-label="Lock relay"
              onClick={() => {
                setSession(undefined);
                notify("Relay locked.");
              }}
            >
              <LockKeyhole aria-hidden="true" />
            </button>
          )}
        </div>
      </header>
      <div className="workspace">
        {nav && (
          <button
            type="button"
            className="backdrop"
            aria-label="Close navigation"
            onClick={() => setNav(false)}
          />
        )}
        <nav className={nav ? "rail open" : "rail"} aria-label="Workspace">
          <div className="section-label">Workspace</div>
          {filters.slice(0, 2).map(filterButton)}
          <div className="section-label">Smart Views</div>
          {filters.slice(2).map(filterButton)}
          <div className="rail-end">
            <hr />
            {destinations.map(({ id, name, Icon }) => (
              <button
                type="button"
                key={id}
                aria-current={page === id ? "page" : undefined}
                className={page === id ? "active" : ""}
                onClick={() => go(id)}
              >
                <Icon aria-hidden="true" />
                {name}
              </button>
            ))}
          </div>
        </nav>
        {page === "history" ? (
          <>
            <main className="feed">
              <div className="stream-shell">
                <div className="feed-head">
                  <div className="heading">
                    <h1>{title}</h1>
                    <span className="count">{visible.length}</span>
                    <span className="stream-hint">
                      Click or <kbd>Space</kbd> to expand · <kbd>↵</kbd> copy
                    </span>
                  </div>
                  <label className="search">
                    <Search aria-hidden="true" />
                    <input
                      ref={searchInput}
                      value={query}
                      onChange={(e) => search(e.target.value)}
                      type="search"
                      placeholder="Filter clipboard, URLs, colors, OTPs, files…"
                      aria-label="Search clipboard"
                    />
                    <kbd>/</kbd>
                  </label>
                </div>
                <div className="feed-list">
                  {failure && (
                    <div className="vault-alert" role="alert">
                      <p>{failure}</p>
                      <div className="actions">
                        <button type="button" onClick={() => void reload()}>
                          Retry
                        </button>
                        <button
                          type="button"
                          className="danger"
                          onClick={() =>
                            void resetVault()
                              .then(({ clips }) => {
                                setItems(clips);
                                setCorrupted(0);
                                setFailure("");
                                setReady(true);
                                notify("Local encrypted vault reset.");
                              })
                              .catch((e) => setFailure(String(e)))
                          }
                        >
                          Reset local vault
                        </button>
                      </div>
                    </div>
                  )}
                  {corrupted > 0 && !failure && (
                    <div className="vault-alert" role="status">
                      <p>
                        {corrupted} unreadable{" "}
                        {corrupted === 1 ? "entry was" : "entries were"} skipped
                        while opening local storage. Your other clips are
                        intact.
                      </p>
                    </div>
                  )}
                  {(multi.length > 0 || pendingCopy) && (
                    <div className="selection-bar">
                      {pendingCopy ? (
                        <>
                          <button
                            type="button"
                            className="primary"
                            disabled={copying}
                            onClick={() =>
                              void copy(
                                pendingCopy.items,
                                pendingCopy.plainOnly,
                                pendingCopy.index,
                              )
                            }
                          >
                            <Copy aria-hidden="true" />
                            Copy next ({pendingCopy.index + 1} of{" "}
                            {pendingCopy.items.length})
                          </button>
                          <button
                            type="button"
                            onClick={() => setPendingCopy(null)}
                          >
                            Stop
                          </button>
                        </>
                      ) : (
                        <>
                          <button
                            type="button"
                            className="primary"
                            disabled={copying}
                            onClick={() => void copy(multi)}
                          >
                            <Copy aria-hidden="true" />
                            Copy {multi.length} in order
                          </button>
                          <button
                            type="button"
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
                  <div className="stream-list">
                    {sections.map((section) => (
                      <div key={section.key} className="stream-group">
                        <div className="group-lbl">{section.label}</div>
                        {section.items.map((item) => (
                          <InlineClipRow
                            key={item.id}
                            item={item}
                            focused={current?.id === item.id}
                            expanded={expandedId === item.id}
                            receiptOpen={receiptOpenId === item.id}
                            order={multi.findIndex((i) => i.id === item.id)}
                            clockNow={clockNow}
                            relayConnected={Boolean(session)}
                            syncing={syncing}
                            onFocusSelect={select}
                            onRowClick={handleRowClick}
                            onToggleOrder={toggle}
                            onToggleReceipt={(id) =>
                              setReceiptOpenId((prev) =>
                                prev === id ? "" : id,
                              )
                            }
                            onCloseReceipt={() => setReceiptOpenId("")}
                            onCopy={(i, p) => void copy([i], p)}
                            onCopyValue={copyValue}
                            onCopyAndBurnOtp={copyAndBurnOtp}
                            onBurnOtp={burnOtp}
                            onDismissOtp={dismissOtp}
                            onTogglePin={(i) =>
                              update(i, { pinned: !i.pinned })
                            }
                            onRemove={remove}
                            onOpenInspector={(i) => {
                              select(i.id);
                              setInspectorOpen(true);
                            }}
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
                      <ClipboardList aria-hidden="true" />
                      <h2>
                        {ready
                          ? query
                            ? "No matching clips"
                            : "No clips here"
                          : "Opening workspace…"}
                      </h2>
                      {ready && (
                        <>
                          <p>
                            {query
                              ? "Try a different search or clear your filter to browse all clips."
                              : "Capture your clipboard, paste with Ctrl/⌘+V, or drop a file below."}
                          </p>
                          {query ? (
                            <button type="button" onClick={() => search("")}>
                              Clear search
                            </button>
                          ) : (
                            <button
                              type="button"
                              className="primary"
                              onClick={capture}
                            >
                              <Zap aria-hidden="true" />
                              Capture now
                            </button>
                          )}
                        </>
                      )}
                    </div>
                  )}
                </div>
                <button
                  type="button"
                  className="dropzone"
                  onClick={() => upload.current?.click()}
                >
                  <Upload aria-hidden="true" />
                  <span>
                    Paste or drop here <small>or choose a file</small>
                  </span>
                  <kbd>
                    {navigator.platform.includes("Mac") ? "⌘" : "Ctrl"} V
                  </kbd>
                </button>
              </div>
            </main>
            <Inspector
              key={current?.id}
              item={current}
              open={inspectorOpen}
              relayConnected={Boolean(session)}
              close={() => setInspectorOpen(false)}
              change={(item) => {
                if (!current) return;
                const changes: Partial<Clip> = {};
                if (item.text !== current.text) changes.text = item.text;
                if (item.pinned !== current.pinned)
                  changes.pinned = item.pinned;
                if (item.tags !== current.tags) changes.tags = item.tags;
                update(item, changes);
              }}
              copy={(i, p) => void copy([i], p)}
              promote={(i) => void promote(i)}
              remove={remove}
              burnOtp={burnOtp}
              dismissOtp={dismissOtp}
              send={session ? (i) => void transfer(i) : undefined}
              syncing={syncing}
              notify={notify}
            />
          </>
        ) : (
          <main className="page-wrap">
            {page === "relay" ? (
              <RelayPanel
                session={session}
                syncing={syncing}
                onConnect={setSession}
                refresh={() => void transfer()}
              />
            ) : page === "downloads" ? (
              <Downloads />
            ) : (
              <section className="page">
                <div className="page-icon">
                  <Settings aria-hidden="true" />
                </div>
                <h1>Settings</h1>
                <div className="panel">
                  <Appearance value={appearance} />
                </div>
                <div className="panel">
                  <h2>
                    <ShieldCheck aria-hidden="true" />
                    Browser workspace
                  </h2>
                  <p>
                    {active.length} clips stored locally in encrypted browser
                    storage.
                  </p>
                  <button type="button" onClick={() => setWelcome(true)}>
                    About local storage
                  </button>
                </div>
              </section>
            )}
          </main>
        )}
      </div>
      <footer>
        <LockKeyhole aria-hidden="true" /> Zero-knowledge E2EE: your relay only
        sees ciphertext. Keys never leave this browser.{" "}
        <span>UniSync Web</span>
      </footer>
      <nav className="bottom-nav" aria-label="Mobile tabs">
        <button
          type="button"
          className={page === "history" ? "active" : ""}
          aria-current={page === "history" ? "page" : undefined}
          onClick={() => go("history")}
        >
          <History aria-hidden="true" />
          Stream
        </button>
        {destinations.map(({ id, name, Icon }) => (
          <button
            type="button"
            key={id}
            className={page === id ? "active" : ""}
            aria-current={page === id ? "page" : undefined}
            onClick={() => go(id)}
          >
            <Icon aria-hidden="true" />
            {name.split(" ")[0]}
          </button>
        ))}
      </nav>
      <input
        hidden
        multiple
        type="file"
        ref={upload}
        onChange={(e) => {
          const list = Array.from(e.target.files || [], (f) =>
            fileClip(f, f.name),
          );
          e.target.value = "";
          void add(list).catch(() => {});
        }}
      />
      {drag && (
        <div className="drop-overlay" aria-hidden="true">
          <ArrowDownToLine />
          Drop to capture
        </div>
      )}
      <div className="toasts">
        {removed[0] && (
          <UndoToast key={removed[0].id} item={removed[0]} onUndo={undo} />
        )}
        {notice && (
          <div role="status" aria-live="polite">
            <Check aria-hidden="true" />
            {notice}
          </div>
        )}
      </div>
      <dialog ref={dialog} onCancel={dismiss}>
        <img src="./icon.svg" width="48" alt="UniSync" />
        <h1>Your private clipboard</h1>
        <p>
          Clips and attachments stay encrypted in this browser. Your browser
          profile holds the local key. Clearing site data removes the workspace.
        </p>
        <p>
          Click any row or press Space to expand inline previews and smart
          actions. Connect a self-hosted relay when you want to sync encrypted
          clips with your Circle.
        </p>
        <button type="button" className="primary" onClick={dismiss}>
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
        <h1>Remove pinned clip?</h1>
        <p>
          This clip is pinned. You can undo the removal for 60 seconds.
        </p>
        <div className="actions">
          <button
            type="button"
            autoFocus
            onClick={() => setConfirmRemove(null)}
          >
            Cancel
          </button>
          <button
            type="button"
            className="danger"
            onClick={() => {
              const target = confirmRemove;
              setConfirmRemove(null);
              if (target) commitRemove(target);
            }}
          >
            Remove
          </button>
        </div>
      </dialog>
    </div>
  );
}
