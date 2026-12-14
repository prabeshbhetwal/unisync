import { useEffect, useMemo, useRef, useState } from "react";
import {
  Ban,
  Check,
  Copy,
  Download,
  ExternalLink,
  Flame,
  Pencil,
  Pin,
  Plus,
  ScanText,
  Send,
  Trash2,
  X,
} from "lucide-react";
import {
  bytes,
  classifySmartLens,
  colorContrast,
  colorCssVar,
  deriveReceiptState,
  detectEntities,
  download,
  formatOtpCountdown,
  formats,
  plain,
  prettifyJson,
  smartLensLabels,
  stripTrackingParams,
  type Clip,
} from "../clips";
import { ClipView } from "./ClipView";
import { ReceiptGlyph } from "./ReceiptBadge";

interface Props {
  item?: Clip;
  open?: boolean;
  relayConnected?: boolean;
  change: (item: Clip) => void;
  copy: (item: Clip, plain?: boolean) => void;
  promote?: (item: Clip) => void;
  remove: (item: Clip) => void;
  burnOtp?: (item: Clip) => void;
  dismissOtp?: (item: Clip) => void;
  close: () => void;
  send?: (item: Clip) => void;
  syncing?: boolean;
  notify: (s: string) => void;
}
export function Inspector({
  item,
  open = false,
  relayConnected = false,
  change,
  copy,
  promote,
  remove,
  burnOtp,
  dismissOtp,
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
  const entities = useMemo(() => (item ? detectEntities(item) : []), [item]);
  const isOtp = Boolean(item?.otpInfo && !item?.otpDismissed);
  const cleanUrlInfo = useMemo(
    () => (item?.kind === "url" ? stripTrackingParams(item.text) : null),
    [item?.kind, item?.text],
  );
  const prettyJson = useMemo(
    () =>
      item && (item.kind === "code" || item.kind === "text")
        ? prettifyJson(item.text)
        : undefined,
    [item],
  );
  const receipt = useMemo(
    () =>
      item
        ? deriveReceiptState(item, {
            relayConnected,
            localDeviceName: "This browser",
          })
        : null,
    [item, relayConnected],
  );

  function flashCopied(key: string) {
    setCopiedKey(key);
    window.clearTimeout(copyTimer.current);
    copyTimer.current = window.setTimeout(() => setCopiedKey(null), 1400);
  }

  function copyRawValue(value: string, label: string, key: string) {
    navigator.clipboard.writeText(value).then(
      () => {
        flashCopied(key);
        if (item) promote?.(item);
        notify(label + " copied");
      },
      () => notify("Clipboard permission required"),
    );
  }

  if (!open) return null;

  return (
    <>
      <button
        type="button"
        className="inspector-scrim"
        aria-label="Close inspector"
        onClick={close}
      />
      <aside className="inspector inspector-sheet" aria-label="Clip inspector">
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
                <ClipView
                  item={item}
                  detail
                  onCopyOtp={(clipItem) => {
                    copy(clipItem);
                    flashCopied("main");
                  }}
                  onBurnOtp={burnOtp}
                  onDismissOtp={dismissOtp}
                  onCopyValue={(val, label) => copyRawValue(val, label, "ent-" + val)}
                />
              )}
            </div>
            {item.lazy && (
              <p className="muted" style={{ marginBottom: 12 }}>
                {item.kind === "image"
                  ? "Preview synced over your relay. View or copy the full-resolution image on a paired desktop or mobile device."
                  : "File details synced over your relay. Open or download the full file on a paired desktop or mobile device."}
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
                {[
                  ...Object.entries(formats(item.text)),
                  ["CSS Var", colorCssVar(item.text)] as [string, string],
                ].map(([name, value]) => (
                  <button
                    type="button"
                    className="format"
                    key={name}
                    onClick={() => copyRawValue(value, name, "fmt-" + name)}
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
            {!isOtp && entities.filter((e) => e.kind !== "color").length > 0 && (
              <div style={{ marginBottom: 14 }}>
                <div className="section-label" style={{ marginBottom: 8 }}>
                  Detected entities
                </div>
                <div className="entity-inspector-list">
                  {entities
                    .filter((e) => e.kind !== "color")
                    .map((ent) => {
                      const key = `ins-${ent.kind}-${ent.value}`;
                      return (
                        <div key={key} className="entity-inspector-row">
                          <span className="entity-inspector-label">{ent.label}</span>
                          <div className="actions">
                            {ent.actionUrl && (
                              <a
                                className="pill"
                                href={ent.actionUrl}
                                target={
                                  ent.actionUrl.startsWith("http") ? "_blank" : undefined
                                }
                                rel={
                                  ent.actionUrl.startsWith("http")
                                    ? "noreferrer"
                                    : undefined
                                }
                              >
                                Open
                                <ExternalLink aria-hidden="true" />
                              </a>
                            )}
                            <button
                              type="button"
                              className="pill"
                              onClick={() => copyRawValue(ent.value, ent.label, key)}
                            >
                              {copiedKey === key ? "Copied" : "Copy"}
                            </button>
                          </div>
                        </div>
                      );
                    })}
                </div>
              </div>
            )}
            <div className="actions">
              {cleanUrlInfo?.cleaned && (
                <button
                  type="button"
                  className="primary"
                  onClick={() =>
                    copyRawValue(cleanUrlInfo.url, "Clean URL", "clean-url")
                  }
                >
                  <span
                    aria-hidden="true"
                    className={
                      "icon-morph" +
                      (copiedKey === "clean-url" ? " is-copied" : "")
                    }
                  >
                    {copiedKey === "clean-url" ? (
                      <Check aria-hidden="true" />
                    ) : (
                      <Copy aria-hidden="true" />
                    )}
                  </span>
                  {copiedKey === "clean-url" ? "Copied" : "Copy Clean URL"}
                </button>
              )}
              <button
                type="button"
                className={cleanUrlInfo?.cleaned ? undefined : "primary"}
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
                {copiedKey === "main" ? "Copied" : isOtp ? "Copy code" : "Copy"}
              </button>
              {prettyJson && (
                <button
                  type="button"
                  onClick={() =>
                    copyRawValue(prettyJson, "Prettified JSON", "pretty-json")
                  }
                >
                  Prettify JSON
                </button>
              )}
              {!isOtp && (
                <button type="button" onClick={() => copy(item, true)}>
                  Copy plain
                </button>
              )}
              {isOtp && burnOtp && (
                <button
                  type="button"
                  className="danger"
                  onClick={() => burnOtp(item)}
                >
                  <Flame aria-hidden="true" />
                  Burn
                </button>
              )}
              {isOtp && dismissOtp && (
                <button type="button" onClick={() => dismissOtp(item)}>
                  <Ban aria-hidden="true" />
                  Not an OTP
                </button>
              )}
              {!isOtp && ["html", "text", "code"].includes(item.kind) && (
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
              <dt>Smart View</dt>
              <dd>{smartLensLabels[classifySmartLens(item)]}</dd>
              <dt>Source</dt>
              <dd>{item.source}</dd>
              {isOtp && item.otpInfo && (
                <>
                  <dt>Channel</dt>
                  <dd>{item.otpInfo.channel.toUpperCase()}</dd>
                  {item.otpInfo.serviceName && (
                    <>
                      <dt>Service</dt>
                      <dd>{item.otpInfo.serviceName}</dd>
                    </>
                  )}
                  {item.otpInfo.domainHint && (
                    <>
                      <dt>Domain</dt>
                      <dd>{item.otpInfo.domainHint}</dd>
                    </>
                  )}
                  {item.expiresAtMs && (
                    <>
                      <dt>Expires in</dt>
                      <dd>{formatOtpCountdown(item.expiresAtMs)}</dd>
                    </>
                  )}
                </>
              )}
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
              {receipt && (
                <>
                  <dt>Receipt</dt>
                  <dd className="inspector-receipt-dd">
                    <span
                      className={`tick-circle tick-static rc-${receipt.state}`}
                      aria-hidden="true"
                    >
                      <ReceiptGlyph state={receipt.state} />
                    </span>
                    <span>{receipt.label}</span>
                  </dd>
                </>
              )}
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
              {(!item.lazy || item.blob) && !isOtp && (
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
    </>
  );
}
