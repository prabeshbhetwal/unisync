import { useState } from "react";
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
import { bytes, download, formats, plain, type Clip } from "../clips";
import { ClipView } from "./ClipView";

interface Props {
  item?: Clip;
  change: (item: Clip) => void;
  copy: (item: Clip, plain?: boolean) => void;
  remove: (item: Clip) => void;
  close: () => void;
  send?: (item: Clip) => void;
  notify: (s: string) => void;
}
export function Inspector({
  item,
  change,
  copy,
  remove,
  close,
  send,
  notify,
}: Props) {
  const [editing, edit] = useState(false),
    [draft, setDraft] = useState(""),
    [tag, setTag] = useState(""),
    [mode, setMode] = useState("Rendered");
  return (
    <aside className="inspector">
      <div className="pane-title">
        <ScanText />
        <h2>Inspector</h2>
        <button
          className="icon close-inspector"
          onClick={close}
          title="Close inspector"
        >
          <X />
        </button>
      </div>
      {!item ? (
        <p className="muted">Select a clip to see its contents.</p>
      ) : (
        <>
          <div className="inspector-scroll">
            <div className="section-label">Preview</div>
            {item.kind === "html" && (
              <div className="segment">
                {["Rendered", "Source", "Plain"].map((m) => (
                  <button
                    aria-pressed={mode === m}
                    key={m}
                    onClick={() => setMode(m)}
                  >
                    {m}
                  </button>
                ))}
              </div>
            )}
            <div className="detail-preview">
              {editing ? (
                <>
                  <textarea
                    autoFocus
                    aria-label="Edit clip"
                    value={draft}
                    onChange={(e) => setDraft(e.target.value)}
                  />
                  <div className="actions">
                    <button
                      onClick={() => {
                        change({ ...item, text: draft });
                        edit(false);
                      }}
                    >
                      <Check />
                      Save
                    </button>
                    <button onClick={() => edit(false)}>Cancel</button>
                  </div>
                </>
              ) : item.kind === "html" && mode !== "Rendered" ? (
                <pre>{mode === "Plain" ? plain(item) : item.text}</pre>
              ) : (
                <ClipView item={item} detail />
              )}
            </div>
            {item.kind === "color" &&
              Object.entries(formats(item.text)).map(([name, value]) => (
                <button
                  className="format"
                  key={name}
                  onClick={() =>
                    navigator.clipboard.writeText(value).then(
                      () => notify(name + " copied"),
                      () => notify("Clipboard permission required"),
                    )
                  }
                >
                  <b>{name}</b>
                  {value}
                  <Copy />
                </button>
              ))}
            <div className="actions">
              <button onClick={() => copy(item)}>
                <Copy />
                Copy
              </button>
              <button onClick={() => copy(item, true)}>Copy plain</button>
              {["html", "text", "code"].includes(item.kind) && (
                <button
                  onClick={() => {
                    setDraft(item.text);
                    edit(true);
                  }}
                >
                  <Pencil />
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
              <dt>Size</dt>
              <dd>{bytes(item.blob?.size ?? new Blob([item.text]).size)}</dd>
              <dt>Storage</dt>
              <dd>Encrypted on device</dd>
            </dl>
            <hr />
            <div className="section-label">Tags</div>
            <div className="actions">
              {item.tags.map((t) => (
                <button
                  key={t}
                  className="pill"
                  title={"Remove tag " + t}
                  onClick={() =>
                    change({ ...item, tags: item.tags.filter((v) => v !== t) })
                  }
                >
                  {t}
                  <X />
                </button>
              ))}
            </div>
            <form
              className="tag-input"
              onSubmit={(e) => {
                e.preventDefault();
                const t = tag.trim();
                if (t && !item.tags.includes(t))
                  change({ ...item, tags: [...item.tags, t] });
                setTag("");
              }}
            >
              <input
                placeholder="Add a tag…"
                aria-label="New tag"
                value={tag}
                maxLength={64}
                onChange={(e) => setTag(e.target.value)}
              />
              <button className="icon" title="Add tag">
                <Plus />
              </button>
            </form>
            <hr />
            <div className="actions">
              <button onClick={() => download(item)}>
                <Download />
                Download
              </button>
              <button onClick={() => change({ ...item, pinned: !item.pinned })}>
                <Pin />
                {item.pinned ? "Unpin" : "Pin"}
              </button>
              <button className="danger" onClick={() => remove(item)}>
                <Trash2 />
                Remove
              </button>
              {send && (
                <button onClick={() => send(item)}>
                  <Send />
                  Send to Circle
                </button>
              )}
            </div>
          </div>
        </>
      )}
    </aside>
  );
}
