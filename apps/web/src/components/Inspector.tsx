import { useEffect, useMemo, useRef, useState } from "react";
import {
  Check,
  Copy,
  Download,
  Pencil,
  Pin,
  Plus,
  Send,
  Trash2,
  X,
  ScanText,
} from "lucide-react";
import {
  bytes,
  colorContrast,
  download,
  formats,
  plain,
  type Clip,
} from "../clips";
import { ClipView } from "./ClipView";

interface Props {
  item?: Clip;
  change: (item: Clip) => void;
  copy: (item: Clip, plain?: boolean) => void;
  promote?: (item: Clip) => void;
  remove: (item: Clip) => void;
  close: () => void;
  send?: (item: Clip) => void;
  syncing?: boolean;
  notify: (s: string) => void;
}
export function Inspector({
  item,
  change,
  copy,
  promote,
  remove,
  close,
  send,
  syncing = false,
  notify,
}: Props) {
  const [editing, edit] = useState(false),
    [draft, setDraft] = useState(""),
    [tag, setTag] = useState(""),
    [tagHint, setTagHint] = useState(""),
    [mode, setMode] = useState("Rendered"),
    [copiedKey, setCopiedKey] = useState<string | null>(null);
  const copyTimer = useRef(0);

  useEffect(() => () => window.clearTimeout(copyTimer.current), []);

  const contrast = useMemo(
    () => (item?.kind === "color" ? colorContrast(item.text) : null),
    [item?.kind, item?.text],
  );

  function flashCopied(key: string) {
    setCopiedKey(key);
    window.clearTimeout(copyTimer.current);
    copyTimer.current = window.setTimeout(() => setCopiedKey(null), 1400);
  }

  return (
    <aside className="inspector" aria-label="Clip inspector">
      <div className="pane-title">
        <ScanText aria-hidden="true" />
        <h2>Inspector</h2>
        <button
          type="button"
          className="icon close-inspector"
          onClick={close}
          aria-label="Close inspector"
          title="Close inspector (Esc)"
        >
          <X aria-hidden="true" />
        </button>
      </div>
      {!item ? (
        <p className="muted">Select a clip to see its contents.</p>
      ) : (
        <>
          <div className="inspector-scroll">
            <div className="section-label">Preview</div>
            {item.kind === "html" && (
              <div className="segment" role="group" aria-label="Rich text mode">
                {["Rendered", "Source", "Plain"].map((m) => (
                  <button
                    type="button"
                    aria-pressed={mode === m}
                    key={m}
                    onClick={() => setMode(m)}
                  >
                    <span data-text={m}>{m}</span>
                  </button>
                ))}
              </div>
            )}
            <div className="detail-preview">
              {editing ? (
                <div
                  onKeyDown={(e) => {
                    if (e.key === "Escape") {
                      e.stopPropagation();
                      edit(false);
                    }
                  }}
                >
                  <textarea
                    autoFocus
                    aria-label="Edit clip"
                    value={draft}
                    onChange={(e) => setDraft(e.target.value)}
                  />
                  <div className="actions" style={{ marginTop: 8 }}>
                    <button
                      type="button"
                      className="primary"
                      onClick={() => {
                        change({ ...item, text: draft });
                        edit(false);
                      }}
                    >
                      <Check aria-hidden="true" />
                      Save
                    </button>
                    <button type="button" onClick={() => edit(false)}>
                      Cancel
                    </button>
                  </div>
                </div>
              ) : item.kind === "html" && mode !== "Rendered" ? (
                <pre>{mode === "Plain" ? plain(item) : item.text}</pre>
              ) : (
                <ClipView item={item} detail />
              )}
            </div>
            {item.lazy && (
              <p className="muted" style={{ marginBottom: 12 }}>
                {item.kind === "image"
                  ? "Preview synced over your Tier 4 relay. View or copy the full-resolution image on a paired desktop or mobile device."
                  : "File metadata synced over your Tier 4 relay. Open or download the full file on a paired desktop or mobile device."}
              </p>
            )}
            {item.fileManifest && item.fileManifest.length > 0 && (
              <details open style={{ marginBottom: 12 }}>
                <summary>Contents ({item.fileManifest.length})</summary>
                <ul className="manifest-list">
                  {item.fileManifest.map((entry, idx) => (
                    <li key={entry.path + idx}>
                      <span>{entry.path}</span>
                      <small>{entry.isDir ? "Folder" : bytes(entry.size)}</small>
                    </li>
                  ))}
                </ul>
              </details>
            )}
            {item.kind === "color" && (
              <>
                {Object.entries(formats(item.text)).map(([name, value]) => (
                  <button
                    type="button"
                    className="format"
                    key={name}
                    onClick={() =>
                      navigator.clipboard.writeText(value).then(
                        () => {
                          flashCopied("fmt-" + name);
                          promote?.(item);
                          notify(name + " copied");
                        },
                        () => notify("Clipboard permission required"),
                      )
                    }
                  >
                    <b>{name}</b>
                    {value}
                    <span
                      aria-hidden="true"
                      className={
                        "icon-morph" +
                        (copiedKey === "fmt-" + name ? " is-copied" : "")
                      }
                    >
                      {copiedKey === "fmt-" + name ? (
                        <Check aria-hidden="true" />
                      ) : (
                        <Copy aria-hidden="true" />
                      )}
                    </span>
                  </button>
                ))}
                {contrast && (
                  <div className="contrast-readout" aria-label="Contrast ratios">
                    <span className="pill">
                      vs White · {contrast.vsWhite}:1 ({contrast.whiteGrade})
                    </span>
                    <span className="pill">
                      vs Dark · {contrast.vsDark}:1 ({contrast.darkGrade})
                    </span>
                  </div>
                )}
              </>
            )}
            <div className="actions">
              <button
                type="button"
                className="primary"
                onClick={() => {
                  copy(item);
                  flashCopied("main");
                }}
              >
                <span
                  aria-hidden="true"
                  className={
                    "icon-morph" + (copiedKey === "main" ? " is-copied" : "")
                  }
                >
                  {copiedKey === "main" ? (
                    <Check aria-hidden="true" />
                  ) : (
                    <Copy aria-hidden="true" />
                  )}
                </span>
                {copiedKey === "main" ? "Copied" : "Copy"}
              </button>
              <button type="button" onClick={() => copy(item, true)}>
                Copy plain
              </button>
              {["html", "text", "code"].includes(item.kind) && (
                <button
                  type="button"
                  onClick={() => {
                    setDraft(item.text);
                    edit(true);
                  }}
                >
                  <Pencil aria-hidden="true" />
                  Edit
                </button>
              )}
            </div>
            <hr />
            <div className="section-label">Details</div>
            <dl>
              <dt>Source</dt>
              <dd>{item.source}</dd>
              <dt>Captured</dt>
              <dd>{new Date(item.created).toLocaleString()}</dd>
              {(item.updated ?? item.created) > item.created + 1000 && (
                <>
                  <dt>Last copied</dt>
                  <dd>{new Date(item.updated!).toLocaleString()}</dd>
                </>
              )}
              <dt>Size</dt>
              <dd>
                {bytes(
                  item.sizeBytes ??
                    item.blob?.size ??
                    new Blob([item.text]).size,
                )}
              </dd>
              <dt>Storage</dt>
              <dd>Encrypted on device</dd>
            </dl>
            <hr />
            <div className="section-label">Tags</div>
            <div className="actions">
              {item.tags.map((t) => (
                <button
                  type="button"
                  key={t}
                  className="pill"
                  title={"Remove tag " + t}
                  aria-label={"Remove tag " + t}
                  onClick={() =>
                    change({ ...item, tags: item.tags.filter((v) => v !== t) })
                  }
                >
                  {t}
                  <X aria-hidden="true" />
                </button>
              ))}
            </div>
            <form
              className="tag-input"
              onSubmit={(e) => {
                e.preventDefault();
                const t = tag.trim();
                if (!t) return;
                if (item.tags.includes(t)) {
                  setTagHint(`Tag “${t}” is already added.`);
                  return;
                }
                setTagHint("");
                change({ ...item, tags: [...item.tags, t] });
                setTag("");
              }}
            >
              <input
                placeholder="Add a tag…"
                aria-label="New tag"
                value={tag}
                maxLength={64}
                onChange={(e) => {
                  setTag(e.target.value);
                  if (tagHint) setTagHint("");
                }}
              />
              <button
                type="submit"
                className="icon"
                title="Add tag"
                aria-label="Add tag"
                disabled={!tag.trim()}
              >
                <Plus aria-hidden="true" />
              </button>
            </form>
            {tagHint && <small role="status">{tagHint}</small>}
            <hr />
            <div className="actions">
              {(!item.lazy || item.blob) && (
                <button type="button" onClick={() => download(item)}>
                  <Download aria-hidden="true" />
                  Download
                </button>
              )}
              <button
                type="button"
                onClick={() => change({ ...item, pinned: !item.pinned })}
              >
                <Pin aria-hidden="true" />
                {item.pinned ? "Unpin" : "Pin"}
              </button>
              <button
                type="button"
                className="danger"
                onClick={() => remove(item)}
              >
                <Trash2 aria-hidden="true" />
                Remove
              </button>
              {send && !item.lazy && (
                <button
                  type="button"
                  disabled={syncing}
                  onClick={() => send(item)}
                >
                  <Send aria-hidden="true" />
                  {syncing ? "Encrypting…" : "Send to Circle"}
                </button>
              )}
            </div>
          </div>
        </>
      )}
    </aside>
  );
}
