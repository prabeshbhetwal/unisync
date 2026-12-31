import { memo, useMemo, useState } from "react";
import {
  CheckIcon,
  ChevronDownIcon,
  CopyIcon,
  DownloadIcon,
  ExternalLinkIcon,
  ForbiddenIcon,
  PinIcon,
  SendIcon,
  ShieldWarningIcon,
  SlidersIcon,
  SpaceGlyph,
  SwapIcon,
  TrashIcon,
} from "../icons";
import {
  bytes,
  classifySmartLens,
  clipHeadline,
  clipTimestamp,
  colorCssVar,
  decodeJwtPreview,
  deriveReceiptState,
  download,
  formats,
  getPrimaryQuickAction,
  httpUrl,
  language,
  prettifyJson,
  resolveClipSpace,
  clipTypeLabel,
  spaceLabels,
  stripTrackingParams,
  type Clip,
  type ClipSpace,
} from "../clips";
import { ClipView, OtpCountdown, smartLensGlyphs } from "./ClipView";
import { ReceiptBadge, ReceiptGlyph } from "./ReceiptBadge";

function formatAge(timestamp: number, nowMs: number) {
  const mins = Math.max(0, Math.floor((nowMs - timestamp) / 60000));
  return mins < 1
    ? "now"
    : mins < 60
      ? mins + "m"
      : mins < 1440
        ? Math.floor(mins / 60) + "h"
        : new Date(timestamp).toLocaleDateString(undefined, {
            month: "short",
            day: "numeric",
          });
}

function kindBadgeClass(item: Clip, isOtp: boolean): string {
  if (isOtp) return "kind-badge k-otp";
  switch (item.kind) {
    case "image":
      return "kind-badge k-image";
    case "code":
      return "kind-badge k-code";
    case "url":
      return "kind-badge k-url";
    case "file":
      return "kind-badge k-file";
    case "color":
      return "kind-badge k-color";
    default:
      return "kind-badge";
  }
}

export interface InlineClipRowProps {
  item: Clip;
  focused: boolean;
  expanded: boolean;
  receiptOpen: boolean;
  order: number;
  hasSelection: boolean;
  clockNow: number;
  relayConnected: boolean;
  syncing: boolean;
  onFocusSelect: (id: string) => void;
  onRowClick: (e: React.MouseEvent, item: Clip) => void;
  onToggleExpand: (id: string) => void;
  onToggleOrder: (id: string) => void;
  onToggleReceipt: (id: string) => void;
  onCloseReceipt: () => void;
  onCopy: (item: Clip, plainOnly?: boolean) => void;
  onCopyValue: (value: string, label: string, item?: Clip) => void;
  onCopyAndBurnOtp: (item: Clip) => void;
  onBurnOtp: (item: Clip) => void;
  onDismissOtp: (item: Clip) => void;
  onTogglePin: (item: Clip) => void;
  onChangeSpace: (item: Clip, target: ClipSpace) => void;
  onRemove: (item: Clip) => void;
  onOpenInspector: (item: Clip, trigger?: HTMLElement) => void;
  onSendRelay?: (item: Clip) => void;
}

export const InlineClipRow = memo(function InlineClipRow({
  item,
  focused,
  expanded,
  receiptOpen,
  order,
  hasSelection,
  clockNow,
  relayConnected,
  syncing,
  onFocusSelect,
  onRowClick,
  onToggleExpand,
  onToggleOrder,
  onToggleReceipt,
  onCloseReceipt,
  onCopy,
  onCopyValue,
  onCopyAndBurnOtp,
  onBurnOtp,
  onDismissOtp,
  onTogglePin,
  onChangeSpace,
  onRemove,
  onOpenInspector,
  onSendRelay,
}: InlineClipRowProps) {
  const [activeColorFmt, setActiveColorFmt] = useState<string>("HEX");

  const lens = classifySmartLens(item);
  const isOtp = Boolean(item.otpInfo && !item.otpDismissed);
  const space = resolveClipSpace(item);
  const nextSpace: ClipSpace = space === "work" ? "personal" : "work";
  const Icon = smartLensGlyphs[lens];

  const headline = useMemo(() => clipHeadline(item), [item]);
  const quickAction = useMemo(() => getPrimaryQuickAction(item), [item]);
  const receipt = useMemo(
    () =>
      deriveReceiptState(item, {
        relayConnected,
        localDeviceName: "This browser",
      }),
    [item, relayConnected],
  );

  const colorInfo = useMemo(
    () => (item.kind === "color" ? formats(item.text) : null),
    [item.kind, item.text],
  );
  const cleanUrlInfo = useMemo(
    () => (item.kind === "url" ? stripTrackingParams(item.text) : null),
    [item.kind, item.text],
  );
  const urlParsed = useMemo(
    () => (item.kind === "url" ? httpUrl(item.text) : undefined),
    [item.kind, item.text],
  );
  const jwtDecoded = useMemo(
    () =>
      !isOtp && (item.kind === "text" || item.kind === "code")
        ? decodeJwtPreview(item.text)
        : undefined,
    [isOtp, item.kind, item.text],
  );
  const prettyJson = useMemo(
    () =>
      !isOtp && !jwtDecoded && (item.kind === "code" || item.kind === "text")
        ? prettifyJson(item.text)
        : undefined,
    [isOtp, jwtDecoded, item.kind, item.text],
  );

  const sizeLabel = bytes(
    item.sizeBytes ?? item.blob?.size ?? new Blob([item.text]).size,
  );

  function runQuickAction() {
    switch (quickAction.id) {
      case "copy-burn-otp":
        onCopyAndBurnOtp(item);
        return;
      case "copy-clean-url":
        if (cleanUrlInfo) {
          onCopyValue(cleanUrlInfo.url, "Clean URL", item);
          return;
        }
        onCopy(item);
        return;
      case "copy-hex":
        if (colorInfo) {
          setActiveColorFmt("HEX");
          onCopyValue(colorInfo.HEX, "HEX", item);
          return;
        }
        onCopy(item);
        return;
      case "download":
        download(item);
        return;
      case "copy-json-pretty":
        if (prettyJson) {
          onCopyValue(prettyJson, "Prettified JSON", item);
          return;
        }
        onCopy(item);
        return;
      case "copy-plain":
        onCopy(item, true);
        return;
      default:
        onCopy(item);
    }
  }

  return (
    <article
      id={"clip-" + item.id}
      data-focused={focused ? "true" : "false"}
      data-expanded={expanded ? "true" : "false"}
      data-space={space}
      data-over={receipt.state === "limit" ? "true" : "false"}
      onFocusCapture={() => onFocusSelect(item.id)}
      className={
        "clip-item list-row-card" +
        (focused ? " on" : "") +
        (focused && space === "work" ? " work-on" : "") +
        (isOtp ? " otp-card" : "") +
        (order >= 0 ? " multi-selected" : "") +
        (hasSelection ? " has-selection" : "")
      }
    >
      <div className="clip-head">
        <button
          type="button"
          className="card-hit"
          aria-current={focused ? "true" : undefined}
          aria-label={
            clipTypeLabel(item) +
            " (" +
            spaceLabels[space] +
            ") from " +
            item.source +
            ": " +
            headline
          }
          onClick={(e) => onRowClick(e, item)}
        />
        <div className="row-l">
          <button
            type="button"
            className={"row-chk" + (order >= 0 ? " on" : "")}
            title="Select for sequential copy (X or Cmd/Ctrl+Click)"
            aria-label={
              order >= 0
                ? `Selected #${order + 1} for batch actions`
                : "Select clip"
            }
            aria-pressed={order >= 0}
            onClick={(e) => {
              e.stopPropagation();
              onToggleOrder(item.id);
            }}
          >
            {order >= 0 ? (
              <span>{order + 1}</span>
            ) : (
              <CheckIcon size={10} />
            )}
          </button>

          {item.kind === "color" && colorInfo ? (
            <span
              className="kind-badge k-color checker"
              aria-hidden="true"
              title={colorInfo.HEX}
            >
              <span
                className="kind-color-fill"
                style={{ backgroundColor: colorInfo.RGB }}
              />
            </span>
          ) : (
            <span className={kindBadgeClass(item, isOtp)} aria-hidden="true">
              <Icon size={14} active={focused || isOtp} />
            </span>
          )}

          <div className="row-body">
            <div className="row-top-line">
              <span className="row-title">{headline}</span>
              {item.pinned && (
                <PinIcon
                  size={11}
                  active
                  className="row-pin"
                  alt="Pinned"
                />
              )}
            </div>
            <div className="row-sub-line">
              <span
                className={`space-pip ${space}`}
                title={`${spaceLabels[space]} Space`}
              >
                <SpaceGlyph
                  space={space}
                  size={space === "work" ? 9 : 7}
                  variant={space === "work" ? "icon" : "pip"}
                  active={focused}
                />
                <span>{spaceLabels[space]}</span>
              </span>
              <span className="row-src">{item.source}</span>
              {item.tags.length > 0 && (
                <span className="row-tag-hint">#{item.tags[0]}</span>
              )}
            </div>
          </div>
        </div>

        <div className="row-r">
          <button
            type="button"
            className="row-quick-act"
            disabled={item.textIsPreview && !isOtp}
            aria-label={quickAction.label}
            title={quickAction.label}
            onClick={(e) => {
              e.stopPropagation();
              runQuickAction();
            }}
          >
            {quickAction.id === "download" ? <DownloadIcon size={14} /> : <CopyIcon size={14} />}
          </button>
          {isOtp && item.expiresAtMs ? (
            <OtpCountdown expiresAtMs={item.expiresAtMs} compact />
          ) : (
            <time
              className="row-t"
              dateTime={new Date(clipTimestamp(item)).toISOString()}
            >
              {formatAge(clipTimestamp(item), clockNow)}
            </time>
          )}
          <ReceiptBadge
            receipt={receipt}
            open={receiptOpen}
            onToggle={() => onToggleReceipt(item.id)}
            onClose={onCloseReceipt}
          />
          <button
            type="button"
            className="row-chev-btn"
            title={expanded ? "Collapse inline preview" : "Expand inline preview"}
            aria-label={expanded ? "Collapse inline preview" : "Expand inline preview"}
            aria-expanded={expanded}
            onClick={(e) => {
              e.stopPropagation();
              onToggleExpand(item.id);
            }}
          >
            <ChevronDownIcon size={13} />
          </button>
        </div>
      </div>

      <div className="acc-wrap" aria-hidden={!expanded}>
        <div className="acc-inner">
          {expanded && (
            <div className="acc-body">
              <div className="acc-preview">
                <ClipView
                  item={item}
                  inline
                  onCopyOtp={(c) => onCopy(c)}
                  onBurnOtp={onBurnOtp}
                  onDismissOtp={onDismissOtp}
                  onCopyValue={(val, lbl) => onCopyValue(val, lbl, item)}
                />
              </div>

              <div
                className="inline-actions"
                onClick={(e) => e.stopPropagation()}
              >
                {item.textIsPreview && !isOtp ? (
                  <span>Preview only. Copy the full text on the sending device.</span>
                ) : isOtp ? (
                  <>
                    <button
                      type="button"
                      className="chip-act primary"
                      onClick={() => onCopyAndBurnOtp(item)}
                    >
                      <ShieldWarningIcon size={12} />
                      Copy and delete
                    </button>
                    <button
                      type="button"
                      className="chip-act"
                      onClick={() => onCopy(item)}
                    >
                      <CopyIcon size={12} />
                      Copy only
                    </button>
                    <button
                      type="button"
                      className="chip-act"
                      onClick={() => onDismissOtp(item)}
                    >
                      <ForbiddenIcon size={12} />
                      Not a code
                    </button>
                  </>
                ) : item.kind === "url" ? (
                  <>
                    {cleanUrlInfo?.cleaned ? (
                      <>
                        <button
                          type="button"
                          className="chip-act primary"
                          onClick={() =>
                            onCopyValue(cleanUrlInfo.url, "Clean URL", item)
                          }
                        >
                          <CopyIcon size={12} />
                          Copy Clean URL (-{cleanUrlInfo.removedCount})
                        </button>
                        <button
                          type="button"
                          className="chip-act"
                          onClick={() => onCopy(item)}
                        >
                          Copy Original
                        </button>
                      </>
                    ) : (
                      <button
                        type="button"
                        className="chip-act primary"
                        onClick={() => onCopy(item)}
                      >
                        <CopyIcon size={12} />
                        Copy URL
                      </button>
                    )}
                    {urlParsed && (
                      <a
                        className="chip-act"
                        href={
                          cleanUrlInfo?.cleaned
                            ? cleanUrlInfo.url
                            : urlParsed.href
                        }
                        target="_blank"
                        rel="noreferrer"
                      >
                        Open
                        <ExternalLinkIcon size={11} />
                      </a>
                    )}
                  </>
                ) : item.kind === "color" && colorInfo ? (
                  <>
                    {(
                      [
                        ["HEX", colorInfo.HEX],
                        ["OKLCH", colorInfo.OKLCH],
                        ["RGB", colorInfo.RGB],
                        ["CSS Var", colorCssVar(item.text)],
                        ["HSL", colorInfo.HSL],
                      ] as const
                    ).map(([label, val]) => (
                      <button
                        key={label}
                        type="button"
                        className={
                          "chip-act" +
                          (activeColorFmt === label ? " active-fmt" : "")
                        }
                        onClick={() => {
                          setActiveColorFmt(label);
                          onCopyValue(val, label, item);
                        }}
                      >
                        {label}
                      </button>
                    ))}
                  </>
                ) : jwtDecoded ? (
                  <>
                    <button
                      type="button"
                      className="chip-act primary"
                      onClick={() =>
                        onCopyValue(
                          JSON.stringify(jwtDecoded.payload, null, 2),
                          "JWT payload",
                          item,
                        )
                      }
                    >
                      <CopyIcon size={12} />
                      Copy Payload JSON
                    </button>
                    <button
                      type="button"
                      className="chip-act"
                      onClick={() =>
                        onCopyValue(
                          JSON.stringify(jwtDecoded.header, null, 2),
                          "JWT header",
                          item,
                        )
                      }
                    >
                      Copy Header
                    </button>
                    <button
                      type="button"
                      className="chip-act"
                      onClick={() => onCopy(item)}
                    >
                      Copy Token
                    </button>
                  </>
                ) : prettyJson ? (
                  <>
                    <button
                      type="button"
                      className="chip-act primary"
                      onClick={() =>
                        onCopyValue(prettyJson, "Prettified JSON", item)
                      }
                    >
                      <CopyIcon size={12} />
                      Copy Prettified
                    </button>
                    <button
                      type="button"
                      className="chip-act"
                      onClick={() => {
                        try {
                          onCopyValue(
                            JSON.stringify(JSON.parse(item.text.trim())),
                            "Minified JSON",
                            item,
                          );
                        } catch {
                          onCopy(item);
                        }
                      }}
                    >
                      Copy Minified
                    </button>
                  </>
                ) : item.kind === "code" ? (
                  <>
                    <button
                      type="button"
                      className="chip-act primary"
                      onClick={() => onCopy(item)}
                    >
                      <CopyIcon size={12} />
                      Copy {language(item.text)}
                    </button>
                    <button
                      type="button"
                      className="chip-act"
                      onClick={() => {
                        const lang = language(item.text);
                        const fence =
                          "```" +
                          (lang === "code" ? "" : lang) +
                          "\n" +
                          item.text +
                          "\n```";
                        onCopyValue(fence, "Markdown fence", item);
                      }}
                    >
                      Markdown Fence
                    </button>
                    <button
                      type="button"
                      className="chip-act"
                      onClick={() => onCopy(item, true)}
                    >
                      Plain Text
                    </button>
                  </>
                ) : item.kind === "file" ? (
                  <>
                    {item.blob && (
                      <button
                        type="button"
                        className="chip-act primary"
                        onClick={() => download(item)}
                      >
                        <DownloadIcon size={12} />
                        Download {sizeLabel}
                      </button>
                    )}
                    <button
                      type="button"
                      className="chip-act"
                      onClick={() => onCopy(item, true)}
                    >
                      Copy name
                    </button>
                  </>
                ) : item.kind === "image" ? (
                  <>
                    <button
                      type="button"
                      className="chip-act primary"
                      onClick={runQuickAction}
                    >
                      <CopyIcon size={12} />
                      {quickAction.label}
                    </button>
                    {item.blob && (
                      <button
                        type="button"
                        className="chip-act"
                        onClick={() => download(item)}
                      >
                        <DownloadIcon size={12} />
                        {item.lazy ? "Download preview" : "Download"}
                      </button>
                    )}
                  </>
                ) : item.kind === "html" ? (
                  <>
                    <button
                      type="button"
                      className="chip-act primary"
                      onClick={() => onCopy(item)}
                    >
                      <CopyIcon size={12} />
                      Copy Rich
                    </button>
                    <button
                      type="button"
                      className="chip-act"
                      onClick={() => onCopy(item, true)}
                    >
                      Copy Plain
                    </button>
                  </>
                ) : (
                  <button
                    type="button"
                    className="chip-act primary"
                    onClick={() => onCopy(item)}
                  >
                    <CopyIcon size={12} />
                    Copy
                  </button>
                )}

                <span className="inline-act-sep" aria-hidden="true" />

                <button
                  type="button"
                  className="chip-act"
                  onClick={() => onChangeSpace(item, nextSpace)}
                >
                  <SwapIcon size={12} />
                  Move to {spaceLabels[nextSpace]}
                </button>
                <button
                  type="button"
                  className="chip-act"
                  onClick={() => onTogglePin(item)}
                >
                  <PinIcon size={12} active={item.pinned} />
                  {item.pinned ? "Unpin" : "Pin"}
                </button>
                <button
                  type="button"
                  className="chip-act mobile-only-act"
                  onClick={(e) => onOpenInspector(item, e.currentTarget)}
                >
                  <SlidersIcon size={12} />
                  Inspect
                </button>
                {onSendRelay && !item.lazy && !item.textIsPreview && (
                  <button
                    type="button"
                    className="chip-act"
                    disabled={syncing}
                    onClick={() => onSendRelay(item)}
                  >
                    <SendIcon size={12} />
                    {syncing ? "Syncing…" : "Send"}
                  </button>
                )}
                <button
                  type="button"
                  className="chip-act danger"
                  onClick={() => onRemove(item)}
                >
                  <TrashIcon size={12} />
                  Delete
                </button>
              </div>

              <div className="inline-meta">
                <span className="inline-meta-l">
                  <button
                    type="button"
                    className="meta-receipt-btn"
                    onClick={(e) => {
                      e.stopPropagation();
                      onToggleReceipt(item.id);
                    }}
                  >
                    <span
                      className={`tick-circle tick-static rc-${receipt.state}`}
                      aria-hidden="true"
                    >
                      <ReceiptGlyph state={receipt.state} />
                    </span>
                    {receipt.shortLabel}
                  </button>
                  <span>·</span>
                  <span>{sizeLabel}</span>
                  {item.tags.map((t) => (
                    <span key={t} className="inline-tag">
                      #{t}
                    </span>
                  ))}
                </span>
                <span className="inline-meta-r">
                  {clipTypeLabel(item)} ·{" "}
                  {relayConnected ? "Relay connected" : "This browser"}
                </span>
              </div>
            </div>
          )}
        </div>
      </div>
    </article>
  );
});
