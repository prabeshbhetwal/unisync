import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "./api";
import type { ClipActions } from "./clips";
import type { ClipKind, HistorySummary, PasteItemDto } from "./types";

const pageSize = 60;
const undoMs = 60_000;
const pendingKey = "unisync.pending-removals";
type Pending = { ids: string[]; expires: number; localOnly: boolean };
type Notice = (title: string, detail?: string) => void;
type Confirm = { title: string; description: string; action: string; confirm: () => void };

function restoreRemovals(): Pending[] {
  try {
    const data: unknown = JSON.parse(localStorage.getItem(pendingKey) ?? "[]");
    if (Array.isArray(data)) return data.filter((entry: Pending) => entry && Number.isFinite(entry.expires) &&
      typeof entry.localOnly === "boolean" && Array.isArray(entry.ids) && entry.ids.every(id => typeof id === "string"));
  } catch { /* Stored state is optional. */ }
  return [];
}

export function useHistory({ enabled, version, localOnly, nativeClipboard, refresh, notify, confirm }: {
  enabled: boolean;
  version: number;
  localOnly: boolean;
  nativeClipboard: boolean;
  refresh: () => void;
  notify: Notice;
  confirm: (value: Confirm) => void;
}) {
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<ClipKind | null>(null);
  const [tag, setTag] = useState("");
  const [pinned, setPinned] = useState(false);
  const [limit, setLimit] = useState(pageSize);
  const [result, setResult] = useState<{ scope: string; records: PasteItemDto[]; hasMore: boolean } | null>(null);
  const [summary, setSummary] = useState<HistorySummary>();
  const [loading, setLoading] = useState(true);
  const [listError, setListError] = useState<{ scope: string; message: string } | null>(null);
  const [active, setActive] = useState<string | null>(null);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [pending, setPending] = useState(restoreRemovals);
  const [now, setNow] = useState(Date.now());
  const [pasting, setPasting] = useState(false);
  const committing = useRef(new Set<Pending>());
  const anchor = useRef<string | null>(null);
  const scope = JSON.stringify([query, kind, tag, pinned]);

  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    const timer = window.setTimeout(async () => {
      setLoading(true);
      setListError(null);
      try {
        const params = { query, kind, tag, pinnedOnly: pinned };
        const batch: PasteItemDto[] = [];
        for (let offset = 0; offset < limit + 1; offset += pageSize) {
          const size = Math.min(pageSize, limit + 1 - offset);
          const page = await api.searchItems({ ...params, offset, limit: size });
          if (disposed) return;
          batch.push(...page);
          if (page.length < size) break;
        }
        if (!disposed) setResult({ scope, records: batch.slice(0, limit), hasMore: batch.length > limit });
      } catch (error) {
        if (!disposed) setListError({ scope, message: String(error) });
      } finally {
        if (!disposed) setLoading(false);
      }
    }, query ? 120 : 0);
    return () => { disposed = true; window.clearTimeout(timer); };
  }, [enabled, version, query, kind, tag, pinned, limit, scope]);

  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    const timer = window.setTimeout(() => {
      void api.historySummary().then(value => { if (!disposed) setSummary(value); }, () => {});
    }, 180);
    return () => { disposed = true; window.clearTimeout(timer); };
  }, [enabled, version]);

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), pending.length ? 250 : 15_000);
    return () => window.clearInterval(timer);
  }, [pending.length]);

  useEffect(() => {
    localStorage.setItem(pendingKey, JSON.stringify(pending));
    if (!enabled) return;
    for (const batch of pending) {
      if (batch.expires > now || committing.current.has(batch)) continue;
      committing.current.add(batch);
      void (async () => {
        let failure: unknown;
        for (const id of batch.ids) {
          try { await api.deleteItem(id, batch.localOnly); }
          catch (error) { failure = error; }
        }
        setPending(previous => previous.filter(item => item !== batch));
        committing.current.delete(batch);
        if (failure) notify("Some clips couldn’t be removed", String(failure));
        refresh();
      })();
    }
  }, [pending, now, enabled, notify, refresh]);

  const hidden = useMemo(() => new Set(pending.flatMap(batch => batch.ids)), [pending]);
  const current = result?.scope === scope ? result : null;
  const currentError = listError?.scope === scope ? listError.message : "";
  const items = useMemo(() => current?.records.filter(clip => !hidden.has(clip.id)) ?? [], [current, hidden]);
  const activeItem = items.find(item => item.id === active) ?? items[0];
  const multi = selectedIds.filter(id => items.some(item => item.id === id));
  const recentRemoval = [...pending].reverse().find(batch => batch.expires > now);

  function filters(next: { query?: string; kind?: ClipKind | null; tag?: string; pinned?: boolean }) {
    if (next.query !== undefined) setQuery(next.query);
    if (next.kind !== undefined) setKind(next.kind);
    if (next.tag !== undefined) setTag(next.tag);
    if (next.pinned !== undefined) setPinned(next.pinned);
    setLimit(pageSize);
    setActive(null);
    setSelectedIds([]);
    anchor.current = null;
  }

  function toggle(id: string) {
    setActive(id);
    anchor.current = id;
    setSelectedIds(previous => previous.includes(id) ? previous.filter(value => value !== id) : [...previous, id]);
  }

  function select(id: string, mode?: "range" | "toggle") {
    if (mode === "toggle") { toggle(id); return; }
    if (mode === "range") {
      const from = items.findIndex(item => item.id === anchor.current);
      const to = items.findIndex(item => item.id === id);
      if (from < 0 || to < 0) { toggle(id); return; }
      const ids = items.slice(Math.min(from, to), Math.max(from, to) + 1).map(item => item.id);
      if (from > to) ids.reverse();
      setSelectedIds(previous => [...new Set([...previous, ...ids])]);
    } else {
      anchor.current = id;
      setSelectedIds([]);
    }
    setActive(id);
  }

  function undo() {
    if (!recentRemoval || committing.current.has(recentRemoval) || recentRemoval.expires <= Date.now()) return;
    setPending(previous => previous.filter(item => item !== recentRemoval));
    notify("Clips restored");
  }

  async function copy(item: PasteItemDto, plain = false, auto = false) {
    try {
      await api.pasteItem(item.id, plain, auto && nativeClipboard);
      if (item.primary_type === "Image" || item.primary_type === "File") refresh();
      if (!auto || !nativeClipboard) notify(plain ? "Copied plain text" : "Copied to clipboard");
    } catch (error) { notify(auto ? "Couldn’t paste clip" : "Couldn’t copy clip", String(error)); }
  }

  function queueRemove(targets: PasteItemDto[], cut = false) {
    const filtered = targets.filter(item => !hidden.has(item.id));
    if (!filtered.length) return;
    const schedule = async () => {
      try {
        if (cut) await api.pasteItem(filtered[0].id, false, false);
        const stamp = Date.now();
        setNow(stamp);
        setPending(previous => [...previous, {
          ids: filtered.map(item => item.id).filter(id => !previous.some(batch => batch.ids.includes(id))),
          expires: stamp + undoMs,
          localOnly,
        }].filter(batch => batch.ids.length));
        setSelectedIds([]);
      } catch (error) { notify("Couldn’t cut clip", String(error)); }
    };
    if (filtered.some(item => item.is_pinned)) {
      confirm({
        title: filtered.length === 1 ? "Remove pinned clip?" : "Remove selected clips?",
        description: "The selection includes pinned clips. You can undo the removal for 60 seconds.",
        action: cut ? "Cut" : "Remove",
        confirm: () => { void schedule(); },
      });
    } else void schedule();
  }

  function clearUnpinned() {
    confirm({ title: "Clear unpinned history?", description: "All unpinned clips will be removed. You can undo the removal for 60 seconds.", action: "Clear unpinned",
      confirm: () => { void (async () => {
        try {
          const unpinned: PasteItemDto[] = [];
          for (let offset = 0; ; offset += 100) {
            const page = await api.searchItems({ limit: 100, offset });
            unpinned.push(...page.filter(item => !item.is_pinned));
            if (page.length < 100) break;
          }
          if (!unpinned.length) notify("No unpinned clips");
          else queueRemove(unpinned);
        } catch (error) { notify("Couldn’t clear history", String(error)); }
      })(); },
    });
  }

  async function pasteOrder(plain = false) {
    if (pasting || !multi.length) return;
    if (!nativeClipboard) { notify("Sequential paste is unavailable on this desktop"); return; }
    setPasting(true);
    try {
      await api.pasteSequential(multi, plain);
      setSelectedIds([]);
    } catch (error) { notify("Couldn’t finish sequential paste", String(error)); }
    finally { setPasting(false); }
  }

  const actions: ClipActions = {
    copy,
    pin: item => {
      void api.setPinned(item.id, !item.is_pinned).then(changed => {
        if (!changed) notify("The clip is no longer available");
        refresh();
      }, error => notify("Couldn’t change pin", String(error)));
    },
    remove: queueRemove, notify, refresh,
  };

  return { query, kind, tag, pinned, filters, items, summary,
    hasMore: current?.hasMore ?? false, loading: loading || (!current && !currentError), listError: currentError,
    loadMore: () => setLimit(current => current + pageSize), activeItem, multi, select, toggle,
    clearSelection: () => { setSelectedIds([]); setActive(null); anchor.current = null; },
    now, recentRemoval, undo, clearUnpinned, pasteOrder, pasting, actions, setActive };
}
