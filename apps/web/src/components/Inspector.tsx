import { useEffect, useMemo, useRef, useState } from "react";
import {
  CheckIcon,
  CloseIcon,
  CopyIcon,
  DownloadIcon,
  EditIcon,
  ExternalLinkIcon,
  ForbiddenIcon,
  PinIcon,
  PlusIcon,
  ScannerIcon,
  SendIcon,
  ShieldWarningIcon,
  SpaceGlyph,
  TrashIcon,
} from "../icons";
import {
  bytes,
  classifySmartLens,
  clipHeadline,
  colorContrast,
  colorCssVar,
  deriveReceiptState,
  detectEntities,
  download,
  formatOtpCountdown,
  formats,
  getPrimaryQuickAction,
  plain,
  prettifyJson,
  resolveClipSpace,
  clipTypeLabel,
  spaceLabels,
  stripTrackingParams,
  type Clip,
  type ClipSpace,
} from "../clips";
import { ClipView, smartLensGlyphs } from "./ClipView";
import { ReceiptGlyph } from "./ReceiptBadge";

interface Props {
  item: Clip;
  relayConnected?: boolean;
  change: (item: Clip) => Promise<boolean>;
  copy: (item: Clip, plain?: boolean) => Promise<boolean>;
  copyAndBurnOtp?: (item: Clip) => void;
  promote?: (item: Clip) => void;
  remove: (item: Clip) => void;
  burnOtp?: (item: Clip) => void;
  dismissOtp?: (item: Clip) => void;
  send?: (item: Clip) => void;
  syncing?: boolean;
  notify: (s: string) => void;
}

export function Inspector({
  item,
  relayConnected = false,
  change,
  copy,
  copyAndBurnOtp,
  promote,
  remove,
  burnOtp,
  dismissOtp,
  send,
  syncing = false,
  notify,
}: Props) {
  const [editing, edit] = useState(false),
    [saving, setSaving] = useState(false),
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
  const attachment = item.kind === "image" || item.kind === "file";
  const downloadFile = item.kind === "file" && Boolean(item.blob);
  const space: ClipSpace = item ? resolveClipSpace(item) : "personal";
  const lens = item ? classifySmartLens(item) : "notes";
  const LensIcon = smartLensGlyphs[lens];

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

  async function switchSpace(target: ClipSpace) {
    if (!item || target === space) return;
    if (await change({ ...item, space: target })) notify(`Moved to ${spaceLabels[target]} Space`);
  }

  return (
    <aside className="detail-pane inspector" aria-label="Clip details">
      <div className="detail-scroll">
        <div className="detail-hero-card">
          <div className="detail-hero-head">
            <div className="detail-hero-title">
              <span
                className={
                  "kind-badge" +
                  (isOtp
                    ? " k-otp"
                    : item.kind === "image"
                      ? " k-image"
                      : item.kind === "code"
                        ? " k-code"
                        : item.kind === "url"
                          ? " k-url"
                          : item.kind === "file"
                            ? " k-file"
                            : "")
                }
                aria-hidden="true"
              >
                <LensIcon size={15} active />
              </span>
              <div className="detail-hero-meta">
                <div className="detail-hero-kicker">
                  <span className="detail-source">{item.source}</span>
                </div>
                <h2 id="inspector-title" className="trunc">{item.kind === "file" || item.kind === "image" ? clipHeadline(item) : clipTypeLabel(item)}</h2>
              </div>
            </div>

            <div className="detail-hero-controls">
              <div
                className="seg space-toggle-seg"
                role="group"
                aria-label="Clip Space"
              >
                <button
                  type="button"
                  className={space === "personal" ? "on-em" : ""}
                  aria-pressed={space === "personal"}
                  title="Tag clip as Personal Space"
                  onClick={() => switchSpace("personal")}
                >
                  <SpaceGlyph space="personal" size={8} />
                  <span>Personal</span>
                </button>
                <button
                  type="button"
                  className={space === "work" ? "on-work" : ""}
                  aria-pressed={space === "work"}
                  title="Tag clip as Work Space"
                  onClick={() => switchSpace("work")}
                >
                  <SpaceGlyph
                    space="work"
                    variant="icon"
                    size={11}
                    active={space === "work"}
                  />
                  <span>Work</span>
                </button>
              </div>
            </div>
          </div>

          {item.kind === "html" && (
            <div className="seg" role="group" aria-label="Rich text mode">
              {["Rendered", "Source", "Plain"].map((m) => (
                <button
                  type="button"
                  className={mode === m ? "on" : ""}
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
                  if (e.key === "Escape" && !saving) {
                    e.stopPropagation();
                    edit(false);
                  }
                }}
              >
                <textarea
                  autoFocus
                  aria-label="Edit clip"
                  disabled={saving}
                  value={draft}
                  onChange={(e) => setDraft(e.target.value)}
                />
                <div className="actions" style={{ marginTop: 8 }}>
                  <button
                    type="button"
                    className="btn pri"
                    disabled={saving}
                    onClick={async () => {
                      setSaving(true);
                      try {
                        if (await change({ ...item, text: draft })) edit(false);
                      } finally {
                        setSaving(false);
                      }
                    }}
                  >
                    <CheckIcon size={13} />
                    Save
                  </button>
                  <button
                    type="button"
                    className="btn"
                    disabled={saving}
                    onClick={() => edit(false)}
                  >
                    Cancel
                  </button>
                </div>
              </div>
            ) : item.kind === "html" && mode !== "Rendered" ? (
              <pre className="detail-raw-pre">
                {mode === "Plain" ? plain(item) : item.text}
              </pre>
            ) : (
              <ClipView
                item={item}
                detail
                onCopyOtp={async (clipItem) => {
                  if (await copy(clipItem)) flashCopied("main");
                }}
                onBurnOtp={burnOtp}
                onDismissOtp={dismissOtp}
                onCopyValue={(val, label) =>
                  copyRawValue(val, label, "ent-" + val)
                }
              />
            )}
          </div>

          {item.textIsPreview && !isOtp && (
            <p className="muted detail-note">Preview only. Copy the full text on the sending device.</p>
          )}
          {item.lazy && (
            <p className="muted detail-note">
              {item.kind === "image"
                ? "Preview only. Ask the sender for the original image."
                : "File details only. Ask the sender for the original file."}
            </p>
          )}

          {item.fileManifest && item.fileManifest.length > 0 && (
            <details open className="detail-manifest">
              <summary className="caps">
                Contents ({item.fileManifest.length})
              </summary>
              <ul className="manifest-list">
                {item.fileManifest.map((entry, idx) => (
                  <li key={entry.path + idx}>
                    <span>{entry.path}</span>
                    <small>
                      {entry.isDir ? "Folder" : bytes(entry.size)}
                    </small>
                  </li>
                ))}
              </ul>
            </details>
          )}

          <div className="detail-actions">
            <div className="actions">
              {!item.textIsPreview && cleanUrlInfo?.cleaned && (
                <button
                  type="button"
                  className="btn pri"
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
                      <CheckIcon size={13} />
                    ) : (
                      <CopyIcon size={13} />
                    )}
                  </span>
                  {copiedKey === "clean-url" ? "Copied" : "Copy Clean URL"}
                </button>
              )}
              {isOtp ? (
                <>
                  {copyAndBurnOtp && (
                    <button
                      type="button"
                      className="btn pri"
                      onClick={() => copyAndBurnOtp(item)}
                    >
                      <ShieldWarningIcon size={13} />
                      Copy and delete
                    </button>
                  )}
                  <button
                    type="button"
                    className={copyAndBurnOtp ? "btn" : "btn pri"}
                    onClick={async () => {
                      if (await copy(item)) flashCopied("main");
                    }}
                  >
                    <span
                      aria-hidden="true"
                      className={
                        "icon-morph" +
                        (copiedKey === "main" ? " is-copied" : "")
                      }
                    >
                      {copiedKey === "main" ? (
                        <CheckIcon size={13} />
                      ) : (
                        <CopyIcon size={13} />
                      )}
                    </span>
                    {copiedKey === "main" ? "Copied" : "Copy only"}
                  </button>
                  {!copyAndBurnOtp && burnOtp && (
                    <button
                      type="button"
                      className="btn rose"
                      onClick={() => burnOtp(item)}
                    >
                      <ShieldWarningIcon size={13} />
                      Delete code
                    </button>
                  )}
                  {dismissOtp && (
                    <button
                      type="button"
                      className="btn"
                      onClick={() => dismissOtp(item)}
                    >
                      <ForbiddenIcon size={13} />
                      Not a code
                    </button>
                  )}
                </>
              ) : (
                <button
                  type="button"
                  className={cleanUrlInfo?.cleaned ? "btn" : "btn pri"}
                  disabled={item.textIsPreview}
                  onClick={async () => {
                    if (downloadFile) {
                      download(item);
                      return;
                    }
                    if (await copy(item)) flashCopied("main");
                  }}
                >
                  <span
                    aria-hidden="true"
                    className={
                      "icon-morph" +
                      (copiedKey === "main" ? " is-copied" : "")
                    }
                  >
                    {downloadFile ? (
                      <DownloadIcon size={13} />
                    ) : copiedKey === "main" ? (
                      <CheckIcon size={13} />
                    ) : (
                      <CopyIcon size={13} />
                    )}
                  </span>
                  {copiedKey === "main"
                    ? "Copied"
                    : attachment ? getPrimaryQuickAction(item).label : "Copy"}
                </button>
              )}
              {prettyJson && (
                <button
                  type="button"
                  className="btn"
                  onClick={() =>
                    copyRawValue(
                      prettyJson,
                      "Prettified JSON",
                      "pretty-json",
                    )
                  }
                >
                  Prettify JSON
                </button>
              )}
              {!isOtp && !item.textIsPreview && (!attachment || item.blob) && (
                <button
                  type="button"
                  className="btn"
                  onClick={() => copy(item, true)}
                >
                  {attachment ? "Copy name" : "Copy plain"}
                </button>
              )}
              {!isOtp && !item.textIsPreview && ["html", "text", "code"].includes(item.kind) && (
                <button
                  type="button"
                  className="btn"
                  onClick={() => {
                    setDraft(item.text);
                    edit(true);
                  }}
                >
                  <EditIcon size={13} />
                  Edit
                </button>
              )}
            </div>

            <div className="actions">
              {!item.textIsPreview && item.kind !== "file" && (!attachment || item.blob) && !isOtp && (
                <button
                  type="button"
                  className="btn sm"
                  onClick={() => download(item)}
                >
                  <DownloadIcon size={12} />
                  {item.lazy && item.kind === "image" ? "Download preview" : "Download"}
                </button>
              )}
              <button
                type="button"
                className={"btn sm" + (item.pinned ? " em" : "")}
                onClick={() => change({ ...item, pinned: !item.pinned })}
              >
                <PinIcon size={12} active={item.pinned} />
                {item.pinned ? "Pinned" : "Pin"}
              </button>
              {send && !item.lazy && (!attachment || item.blob) && !item.textIsPreview && (
                <button
                  type="button"
                  className="btn sm"
                  disabled={syncing || editing}
                  onClick={() => send(item)}
                >
                  <SendIcon size={12} />
                  {syncing ? "Uploading…" : "Upload to relay"}
                </button>
              )}
              <button
                type="button"
                className="btn sm rose"
                onClick={() => remove(item)}
              >
                <TrashIcon size={12} />
                Delete
              </button>
            </div>
          </div>
        </div>

        {item.kind === "color" && (
          <div className="detail-section-card">
            <div className="caps" style={{ marginBottom: 8 }}>
              Color formats &amp; WCAG contrast
            </div>
            <div className="format-list">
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
                  <span className="mono trunc">{value}</span>
                  <span
                    aria-hidden="true"
                    className={
                      "icon-morph" +
                      (copiedKey === "fmt-" + name ? " is-copied" : "")
                    }
                  >
                    {copiedKey === "fmt-" + name ? (
                      <CheckIcon size={12} active />
                    ) : (
                      <CopyIcon size={12} />
                    )}
                  </span>
                </button>
              ))}
            </div>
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
          </div>
        )}

        {!isOtp && entities.filter((e) => e.kind !== "color").length > 0 && (
          <div className="detail-section-card">
            <div className="caps" style={{ marginBottom: 8 }}>
              Found in this clip
            </div>
            <div className="entity-inspector-list">
              {entities
                .filter((e) => e.kind !== "color")
                .map((ent) => {
                  const key = `ins-${ent.kind}-${ent.value}`;
                  return (
                    <div key={key} className="entity-inspector-row">
                      <span className="entity-inspector-label">
                        {ent.label}
                      </span>
                      <div className="actions">
                        {ent.actionUrl && (
                          <a
                            className="btn xs"
                            href={ent.actionUrl}
                            target={
                              ent.actionUrl.startsWith("http")
                                ? "_blank"
                                : undefined
                            }
                            rel={
                              ent.actionUrl.startsWith("http")
                                ? "noreferrer"
                                : undefined
                            }
                          >
                            Open
                            <ExternalLinkIcon size={11} />
                          </a>
                        )}
                        <button
                          type="button"
                          className="btn xs"
                          onClick={() =>
                            copyRawValue(ent.value, ent.label, key)
                          }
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

        <div className="meta-table">
          {isOtp && item.otpInfo && (
            <>
              <div className="meta-row">
                <span className="meta-k">Channel</span>
                <span className="meta-v">
                  {item.otpInfo.channel.toUpperCase()}
                </span>
              </div>
              {item.otpInfo.serviceName && (
                <div className="meta-row">
                  <span className="meta-k">Service</span>
                  <span className="meta-v">{item.otpInfo.serviceName}</span>
                </div>
              )}
              {item.otpInfo.domainHint && (
                <div className="meta-row">
                  <span className="meta-k">Domain</span>
                  <span className="meta-v">
                    {item.otpInfo.domainHint}
                  </span>
                </div>
              )}
              {item.expiresAtMs && (
                <div className="meta-row">
                  <span className="meta-k">Expires in</span>
                  <span className="meta-v">
                    {formatOtpCountdown(item.expiresAtMs)}
                  </span>
                </div>
              )}
            </>
          )}
          <div className="meta-row">
            <span className="meta-k">Captured</span>
            <span className="meta-v">
              {new Date(item.created).toLocaleString()}
            </span>
          </div>
          {(item.updated ?? item.created) > item.created + 1000 && (
            <div className="meta-row">
              <span className="meta-k">Last copied</span>
              <span className="meta-v">
                {new Date(item.updated!).toLocaleString()}
              </span>
            </div>
          )}
          <div className="meta-row">
            <span className="meta-k">Size</span>
            <span className="meta-v">
              {bytes(
                item.sizeBytes ??
                  item.blob?.size ??
                  new Blob([item.text]).size,
              )}
            </span>
          </div>
          <div className="meta-row">
            <span className="meta-k">Storage</span>
            <span className="meta-v">This browser</span>
          </div>
          {receipt && (
            <div className="meta-row">
              <span className="meta-k">Receipt</span>
              <span className="meta-v inspector-receipt-dd">
                <span
                  className={`tick-circle tick-static rc-${receipt.state}`}
                  aria-hidden="true"
                >
                  <ReceiptGlyph state={receipt.state} />
                </span>
                <span>{receipt.label}</span>
              </span>
            </div>
          )}
        </div>

        <div className="detail-section-card">
          <div className="caps" style={{ marginBottom: 8 }}>
            Tags
          </div>
          {item.tags.length > 0 && (
            <div className="actions" style={{ marginBottom: 8 }}>
              {item.tags.map((t) => (
                <button
                  type="button"
                  key={t}
                  className="btn xs pill"
                  title={"Remove tag " + t}
                  aria-label={"Remove tag " + t}
                  onClick={() =>
                    change({
                      ...item,
                      tags: item.tags.filter((v) => v !== t),
                    })
                  }
                >
                  #{t}
                  <CloseIcon size={10} />
                </button>
              ))}
            </div>
          )}
          <form
            className="tag-input"
            onSubmit={(e) => {
              e.preventDefault();
              const t = tag.trim();
              if (!t) return;
              if (item.tags.includes(t)) {
                setTagHint(`Tag "${t}" is already added.`);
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
              className="btn icon-only"
              title="Add tag"
              aria-label="Add tag"
              disabled={!tag.trim()}
            >
              <PlusIcon size={13} />
            </button>
          </form>
          {tagHint && <small role="status">{tagHint}</small>}
        </div>
      </div>
    </aside>
  );
}
