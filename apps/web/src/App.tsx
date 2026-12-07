import { useEffect, useRef, useState } from "react";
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
  Monitor,
  Palette,
  Pin,
  Search,
  Settings,
  ShieldCheck,
  Square,
  Upload,
  X,
  Zap,
} from "lucide-react";
import {
  copyClip,
  kinds,
  labels,
  readClipboard,
  transferred,
  fileClip,
  type Clip,
  type Kind,
} from "./clips";
import { loadClips, purge, saveClips } from "./vault";
import { receive, send, type Session } from "./relay";
import { useAppearance } from "./tokens";
import { Appearance } from "./components/Appearance";
import { ClipView, glyphs } from "./components/ClipView";
import { Inspector } from "./components/Inspector";
import { RelayPanel } from "./components/RelayPanel";
import { Downloads } from "./components/Downloads";

type Filter = Kind | "all" | "pinned";
type Page = "history" | "relay" | "downloads" | "settings";
const destinations = [
  { id: "relay", name: "Relay & Circle", Icon: CircleDot },
  { id: "downloads", name: "Apps & Downloads", Icon: FolderDown },
  { id: "settings", name: "Settings", Icon: Settings },
] as const;
const editable = (el: EventTarget | null) =>
  el instanceof HTMLElement &&
  (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));
function age(timestamp: number) {
  const mins = Math.max(0, Math.floor((Date.now() - timestamp) / 60000));
  return mins < 1
    ? "Now"
    : mins < 60
      ? mins + "m"
      : mins < 1440
        ? Math.floor(mins / 60) + "h"
        : new Date(timestamp).toLocaleDateString(undefined, {
            month: "short",
            day: "numeric",
          });
}
export default function App() {
  const appearance = useAppearance();
  const [items, setItems] = useState<Clip[]>([]),
    [ready, setReady] = useState(false),
    [failure, setFailure] = useState("");
  const [page, setPage] = useState<Page>("history"),
    [filter, setFilter] = useState<Filter>("all"),
    [query, search] = useState("");
  const [cursor, select] = useState(""),
    [ordered, setOrdered] = useState<string[]>([]),
    [mobileDetail, detail] = useState(false),
    [nav, setNav] = useState(false);
  const [palette, setPalette] = useState(false),
    [notice, notify] = useState(""),
    [drag, setDrag] = useState(false),
    [tick, now] = useState(Date.now());
  const [session, setSession] = useState<Session>(),
    [syncing, sync] = useState(false);
  const [welcome, setWelcome] = useState(
    () => !localStorage.getItem("unisync.welcomed"),
  );
  const dialog = useRef<HTMLDialogElement>(null),
    searchInput = useRef<HTMLInputElement>(null),
    upload = useRef<HTMLInputElement>(null);
  const channel = useRef<BroadcastChannel | null>(null),
    queue = useRef(Promise.resolve()),
    sessionRef = useRef(session);
  sessionRef.current = session;
  const [copying, setCopying] = useState(false),
    copyBusy = useRef(false);
  const active = items
    .filter((i) => !i.removedUntil)
    .sort(
      (a, b) => Number(b.pinned) - Number(a.pinned) || b.created - a.created,
    );
  const visible = active.filter(
    (i) =>
      (filter === "all" ||
        (filter === "pinned" ? i.pinned : i.kind === filter)) &&
      [i.text, i.source, ...i.tags]
        .join(" ")
        .toLowerCase()
        .includes(query.toLowerCase()),
  );
  const current = visible.find((i) => i.id === cursor) || visible[0];
  const removed = items
    .filter((i) => i.removedUntil && i.removedUntil > tick)
    .sort((a, b) => b.removedUntil! - a.removedUntil!);
  const multi = ordered
    .map((id) => visible.find((i) => i.id === id))
    .filter((i): i is Clip => !!i);
  async function reload() {
    setItems(await loadClips());
    setReady(true);
  }
  useEffect(() => {
    void reload().catch((e) =>
      setFailure("Unable to open the encrypted workspace. " + e.message),
    );
    channel.current = new BroadcastChannel("unisync.workspace");
    channel.current.onmessage = () =>
      void reload().catch((e) => notify(String(e)));
    const timer = setInterval(() => now(Date.now()), 1000);
    return () => {
      channel.current?.close();
      clearInterval(timer);
    };
  }, []);
  function transaction(work: (latest: Clip[]) => Promise<void>) {
    const run = async () => {
      await work(await loadClips());
      await reload();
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
  }
  const expired = items
    .filter((i) => i.removedUntil && i.removedUntil <= tick)
    .map((i) => i.id)
    .join(",");
  useEffect(() => {
    if (expired)
      void transaction(async (latest) => {
        await purge(
          latest
            .filter((i) => i.removedUntil && i.removedUntil <= Date.now())
            .map((i) => i.id),
        );
      }).catch(() => {});
  }, [expired]);
  useEffect(() => {
    if (!notice) return;
    const t = setTimeout(() => notify(""), 3600);
    return () => clearTimeout(t);
  }, [notice]);
  useEffect(() => {
    if (welcome) dialog.current?.showModal();
  }, [welcome]);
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
    dialog.current?.close();
    localStorage.setItem("unisync.welcomed", "1");
    setWelcome(false);
  }
  function go(p: Page, f: Filter = "all") {
    setPage(p);
    setFilter(f);
    setNav(false);
    detail(false);
    setPalette(false);
    setOrdered([]);
  }
  function focusSearch() {
    go("history");
    if (searchInput.current) searchInput.current.focus();
    else requestAnimationFrame(() => searchInput.current?.focus());
  }
  function update(item: Clip, fields: Partial<Clip>) {
    void transaction(async (latest) => {
      const found = latest.find((i) => i.id === item.id);
      if (found) await saveClips([{ ...found, ...fields }]);
    }).catch(() => {});
  }
  function toggle(id: string) {
    setOrdered((old) =>
      old.includes(id) ? old.filter((n) => n !== id) : [...old, id],
    );
  }
  function undo() {
    if (removed[0] && removed[0].removedUntil! > Date.now())
      update(removed[0], { removedUntil: undefined });
  }
  function remove(item: Clip) {
    update(item, { removedUntil: Date.now() + 60000 });
    detail(false);
  }
  async function add(incoming: Clip[]) {
    if (!incoming.length) {
      notify("Clipboard is empty. Paste text or drop a file here.");
      return;
    }
    await transaction(async () => saveClips(incoming));
    go("history");
    search("");
    select(incoming[0].id);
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
  async function copy(list: Clip[], plainOnly = false) {
    if (copyBusy.current || !list.length) return;
    copyBusy.current = true;
    setCopying(true);
    try {
      for (const [index, item] of list.entries()) {
        if (index) await new Promise((r) => setTimeout(r, 1000));
        await copyClip(item, plainOnly);
        notify(
          list.length === 1
            ? "Copied to clipboard"
            : "Copied " + (index + 1) + " of " + list.length,
        );
      }
    } catch (e) {
      notify(String(e));
    } finally {
      copyBusy.current = false;
      setCopying(false);
    }
  }
  async function transfer(item?: Clip) {
    if (!session || syncing) return;
    sync(true);
    try {
      if (item) {
        await send(session, item);
        notify("Sent · E2EE");
      } else {
        const { clips, skipped } = await receive(session);
        if (session !== sessionRef.current) return;
        let added = 0;
        await transaction(async (latest) => {
          const ids = new Set(latest.map((i) => i.id));
          const fresh = clips.filter((i) => {
            if (ids.has(i.id)) return false;
            ids.add(i.id);
            return true;
          });
          added = fresh.length;
          await saveClips(fresh);
        });
        notify(
          added +
            " new clips received" +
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
  useEffect(() => {
    function paste(e: ClipboardEvent) {
      if (editable(e.target) || welcome || !e.clipboardData) return;
      const clips = transferred(e.clipboardData);
      if (clips.length) {
        e.preventDefault();
        void add(clips).catch(() => {});
      }
    }
    function key(e: KeyboardEvent) {
      const mod = e.ctrlKey || e.metaKey;
      if (welcome) return;
      if (
        (mod && ["k", "f"].includes(e.key.toLowerCase())) ||
        (e.key === "/" && !editable(e.target))
      ) {
        e.preventDefault();
        focusSearch();
        return;
      }
      if (e.key === "Escape") {
        setPalette(false);
        setNav(false);
        detail(false);
        search("");
        setOrdered([]);
        searchInput.current?.blur();
        return;
      }
      if (
        page !== "history" ||
        (editable(e.target) && e.target !== searchInput.current)
      )
        return;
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
          if (e.shiftKey)
            setOrdered((old) =>
              Array.from(new Set([...old, current.id, next.id])),
            );
          const row = document.getElementById("clip-" + next.id);
          row
            ?.querySelector<HTMLButtonElement>(".card-hit")
            ?.focus({ preventScroll: true });
          row?.scrollIntoView({ block: "nearest" });
        }
        return;
      }
      if (
        e.key === "Enter" &&
        current &&
        (!(e.target instanceof Element) ||
          e.target.matches(".card-hit") ||
          !e.target.closest("button,a"))
      ) {
        e.preventDefault();
        void copy(multi.length ? multi : [current], e.shiftKey);
        return;
      }
      if (editable(e.target)) return;
      if (mod && e.key.toLowerCase() === "z") {
        e.preventDefault();
        undo();
      }
      if (!current) return;
      if (e.key.toLowerCase() === "p") {
        e.preventDefault();
        update(current, { pinned: !current.pinned });
      }
      if (e.key === "Delete") {
        e.preventDefault();
        remove(current);
      }
    }
    window.addEventListener("paste", paste);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("paste", paste);
      window.removeEventListener("keydown", key);
    };
  });
  const title =
    filter === "all"
      ? "All history"
      : filter === "pinned"
        ? "Pinned"
        : labels[filter];
  const status = syncing
    ? "Syncing…"
    : session
      ? "E2EE · Relay connected"
      : "Local only";
  const filters: Filter[] = ["all", "pinned", ...kinds];
  function filterButton(f: Filter) {
    const Icon = f === "all" ? History : f === "pinned" ? Pin : glyphs[f];
    return (
      <button
        key={f}
        onClick={() => go("history", f)}
        className={page === "history" && filter === f ? "active" : ""}
      >
        <Icon />
        {f === "all" ? "All history" : f === "pinned" ? "Pinned" : labels[f]}
        <small>
          {
            active.filter(
              (i) => f === "all" || (f === "pinned" ? i.pinned : i.kind === f),
            ).length
          }
        </small>
      </button>
    );
  }
  return (
    <div
      className={"app" + (mobileDetail ? " showing-detail" : "")}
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
      <header>
        <button
          className="icon menu"
          onClick={() => setNav(!nav)}
          aria-label="Show navigation"
        >
          <Menu />
        </button>
        <div className="brand">
          <img src="./icon.svg" alt="" />
          UniSync <span>Web</span>
        </div>
        <button
          className={"status " + (session ? "connected" : "")}
          onClick={() => go("relay")}
        >
          {session ? <ShieldCheck /> : <LockKeyhole />}
          {status}
        </button>
        <div className="header-tools">
          <button className="header-search" onClick={focusSearch}>
            <Search />
            Search{" "}
            <kbd>{navigator.platform.includes("Mac") ? "⌘" : "Ctrl"} K</kbd>
          </button>
          <button
            className="primary"
            aria-label="Capture clipboard"
            onClick={capture}
            disabled={!ready}
          >
            <Zap />
            <span>Capture clipboard</span>
          </button>
          {session && (
            <button
              className="icon"
              title="Lock relay"
              onClick={() => setSession(undefined)}
            >
              <LockKeyhole />
            </button>
          )}
          <button
            className="icon"
            title="Appearance"
            aria-expanded={palette}
            onClick={() => setPalette(!palette)}
          >
            <Palette />
          </button>
        </div>
        {palette && (
          <div className="popover">
            <button
              className="icon pop-close"
              title="Close appearance"
              onClick={() => setPalette(false)}
            >
              <X />
            </button>
            <Appearance value={appearance} />
          </div>
        )}
      </header>
      <div className="workspace">
        {nav && (
          <button
            className="backdrop"
            aria-label="Close navigation"
            onClick={() => setNav(false)}
          />
        )}
        <nav className={nav ? "rail open" : "rail"} aria-label="Workspace">
          <div className="section-label">Workspace</div>
          {filters.slice(0, 2).map(filterButton)}
          <div className="section-label">Content types</div>
          {filters.slice(2).map(filterButton)}
          <div className="rail-end">
            <hr />
            {destinations.map(({ id, name, Icon }) => (
              <button
                key={id}
                className={page === id ? "active" : ""}
                onClick={() => go(id)}
              >
                <Icon />
                {name}
              </button>
            ))}
          </div>
        </nav>
        {page === "history" ? (
          <>
            <main className="feed">
              <div className="feed-head">
                <div className="heading">
                  <h1>{title}</h1>
                  <span className="count">{visible.length}</span>
                </div>
                <label className="search">
                  <Search />
                  <input
                    ref={searchInput}
                    value={query}
                    onChange={(e) => search(e.target.value)}
                    type="search"
                    placeholder="Search clipboard…"
                    aria-label="Search clipboard"
                  />
                  <kbd>/</kbd>
                </label>
              </div>
              <div className="feed-list">
                {failure && <div role="alert">{failure}</div>}
                {multi.length > 0 && (
                  <div className="selection-bar">
                    <button disabled={copying} onClick={() => void copy(multi)}>
                      <Copy />
                      Copy {multi.length} in order
                    </button>
                    <button onClick={() => setOrdered([])}>Clear</button>
                  </div>
                )}
                {visible.map((item) => {
                  const Icon = glyphs[item.kind],
                    order = multi.findIndex((i) => i.id === item.id);
                  return (
                    <article
                      key={item.id}
                      id={"clip-" + item.id}
                      onFocusCapture={() => select(item.id)}
                      className={
                        "card " + (current?.id === item.id ? "selected" : "")
                      }
                    >
                      <div className="card-meta">
                        <Icon
                          style={{
                            color: "var(--contentType-" + item.kind + ")",
                          }}
                        />
                        <b>
                          {item.kind === "html"
                            ? "Rich HTML"
                            : item.kind === "url"
                              ? "Link"
                              : item.kind}
                        </b>
                        <time dateTime={new Date(item.created).toISOString()}>
                          {age(item.created)}
                        </time>
                        {item.pinned && <Pin />}
                        <button
                          className="order"
                          title="Select for sequential copy"
                          aria-pressed={order >= 0}
                          onClick={() => toggle(item.id)}
                        >
                          {order >= 0 ? order + 1 : <Square />}
                        </button>
                      </div>
                      <button
                        className="card-hit"
                        aria-label={
                          "Inspect " + item.kind + " from " + item.source
                        }
                        onClick={(e) => {
                          select(item.id);
                          if (e.metaKey || e.ctrlKey) toggle(item.id);
                          else detail(true);
                        }}
                      />
                      <div className="card-body">
                        <ClipView item={item} />
                      </div>
                      <div className="card-foot">
                        <span>
                          <Monitor />
                          {item.source}
                        </span>
                        {item.tags.map((t) => (
                          <small key={t}>#{t}</small>
                        ))}
                        {item.kind === "html" && <small>Rich + Plain</small>}
                      </div>
                    </article>
                  );
                })}
                {!visible.length && !failure && (
                  <div className="empty">
                    <ClipboardList />
                    <h2>{ready ? "No clips here" : "Opening workspace…"}</h2>
                    {ready && (
                      <p>
                        {query
                          ? "Try a different search."
                          : "Capture your clipboard or drop a file below."}
                      </p>
                    )}
                  </div>
                )}
              </div>
              <button
                className="dropzone"
                onClick={() => upload.current?.click()}
              >
                <Upload />
                <span>
                  Paste or drop here <small>or choose a file</small>
                </span>
                <kbd>{navigator.platform.includes("Mac") ? "⌘" : "Ctrl"} V</kbd>
              </button>
            </main>
            <Inspector
              key={current?.id}
              item={current}
              close={() => detail(false)}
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
              remove={remove}
              send={session ? (i) => void transfer(i) : undefined}
              notify={notify}
            />
          </>
        ) : (
          <main className="page-wrap">
            {page === "relay" ? (
              <RelayPanel
                session={session}
                onConnect={setSession}
                refresh={() => void transfer()}
              />
            ) : page === "downloads" ? (
              <Downloads />
            ) : (
              <section className="page">
                <div className="page-icon">
                  <Settings />
                </div>
                <h1>Settings</h1>
                <div className="panel">
                  <Appearance value={appearance} />
                </div>
                <div className="panel">
                  <h2>
                    <ShieldCheck />
                    Browser workspace
                  </h2>
                  <p>
                    {active.length} clips stored in encrypted IndexedDB on this
                    device.
                  </p>
                  <button onClick={() => setWelcome(true)}>
                    About local storage
                  </button>
                </div>
              </section>
            )}
          </main>
        )}
      </div>
      <footer>
        <LockKeyhole /> Encrypted on this device <span>UniSync Web</span>
      </footer>
      <nav className="bottom-nav" aria-label="Mobile tabs">
        <button
          onClick={() => {
            go("history");
            setNav(true);
          }}
        >
          <History />
          History
        </button>
        {destinations.map(({ id, name, Icon }) => (
          <button key={id} onClick={() => go(id)}>
            <Icon />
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
        <div className="drop-overlay">
          <ArrowDownToLine />
          Drop to capture
        </div>
      )}
      <div className="toasts" aria-live="polite">
        {removed[0] && (
          <div>
            Clip removed · {Math.ceil((removed[0].removedUntil! - tick) / 1000)}
            s<button onClick={undo}>Undo</button>
          </div>
        )}
        {notice && (
          <div>
            <Check />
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
          Explore the sample clips, then paste your own. Connect a self-hosted
          relay when you want to send encrypted clips to your Circle.
        </p>
        <button className="primary" onClick={dismiss}>
          Open workspace
        </button>
      </dialog>
    </div>
  );
}
