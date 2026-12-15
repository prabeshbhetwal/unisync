import { memo, useMemo, useState } from "react";
import {
  Ban,
  ChevronDown,
  Copy,
  Download,
  ExternalLink,
  Flame,
  Pin,
  Send,
  SlidersHorizontal,
  Square,
  Trash2,
} from "lucide-react";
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
  smartLensLabels,
  stripTrackingParams,
  type Clip,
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

export interface InlineClipRowProps {
  item: Clip;
  focused: boolean;
  expanded: boolean;
  receiptOpen: boolean;
  order: number;
  clockNow: number;
  relayConnected: boolean;
  syncing: boolean;
  onFocusSelect: (id: string) => void;
  onRowClick: (e: React.MouseEvent, item: Clip) => void;
  onToggleOrder: (id: string) => void;
  onToggleReceipt: (id: string) => void;
  onCloseReceipt: () => void;
  onCopy: (item: Clip, plainOnly?: boolean) => void;
  onCopyValue: (value: string, label: string, item?: Clip) => void;
  onCopyAndBurnOtp: (item: Clip) => void;
  onBurnOtp: (item: Clip) => void;
  onDismissOtp: (item: Clip) => void;
  onTogglePin: (item: Clip) => void;
  onRemove: (item: Clip) => void;
  onOpenInspector: (item: Clip) => void;
  onSendRelay?: (item: Clip) => void;
}

export const InlineClipRow = memo(function InlineClipRow({
  item,
  focused,
  expanded,
  receiptOpen,
  order,
  clockNow,
  relayConnected,
  syncing,
  onFocusSelect,
  onRowClick,
  onToggleOrder,
  onToggleReceipt,
  onCloseReceipt,
  onCopy,
  onCopyValue,
  onCopyAndBurnOtp,
  onBurnOtp,
  onDismissOtp,
  onTogglePin,
  onRemove,
  onOpenInspector,
  onSendRelay,
}: InlineClipRowProps) {
  const [activeColorFmt, setActiveColorFmt] = useState<string>("HEX");

  const lens = classifySmartLens(item);
  const isOtp = Boolean(item.otpInfo && !item.otpDismissed);
  const Icon = smartLensGlyphs[lens];
  const iconColor = isOtp
    ? "var(--accent-fg)"
    : "var(--contentType-" + item.kind + ")";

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
      data-over={receipt.state === "limit" ? "true" : "false"}
      onFocusCapture={() => onFocusSelect(item.id)}
      className={
        "clip-item" +
        (focused ? " selected" : "") +
        (isOtp ? " otp-card" : "") +
        (order >= 0 ? " multi-selected" : "")
      }
    >
      <div className="clip-head">
        <button
          type="button"
          className="card-hit"
          aria-expanded={expanded}
          aria-label={
            (expanded ? "Collapse " : "Expand ") +
            (isOtp ? "OTP code" : smartLensLabels[lens]) +
            " from " +
            item.source +
            ": " +
            headline
          }
          onClick={(e) => onRowClick(e, item)}
        />
        <div className="row-l">
          <button
            type="button"
            className={"order" + (order >= 0 ? " active" : "")}
            title="Select for sequential copy"
            aria-label={
              order >= 0
                ? `Selected #${order + 1} for sequential copy`
                : "Select for sequential copy"
            }
            aria-pressed={order >= 0}
            onClick={(e) => {
              e.stopPropagation();
              onToggleOrder(item.id);
            }}
          >
            {order >= 0 ? order + 1 : <Square aria-hidden="true" />}
          </button>
          {item.kind === "color" && colorInfo ? (
            <span
              className="color-dot"
              aria-hidden="true"
              style={{ backgroundColor: colorInfo.RGB }}
            />
          ) : (
            <Icon
              className="row-type-icon"
              aria-hidden="true"
              style={{ color: iconColor }}
            />
          )}
          <span className="row-title">{headline}</span>
          <span className="row-src">{item.source}</span>
          {item.pinned && (
            <Pin className="row-pin" aria-label="Pinned" />
          )}
        </div>
        <div className="row-r">
          <button
            type="button"
            className="row-quick-act"
            onClick={(e) => {
              e.stopPropagation();
              runQuickAction();
            }}
          >
            {quickAction.label}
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
          <span className="row-chev" aria-hidden="true">
            <ChevronDown />
          </span>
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
                {isOtp ? (
                  <>
                    <button
                      type="button"
                      className="chip-act primary"
                      onClick={() => onCopyAndBurnOtp(item)}
                    >
                      <Flame aria-hidden="true" />
                      Copy &amp; Burn
                    </button>
                    <button
                      type="button"
                      className="chip-act"
                      onClick={() => onCopy(item)}
                    >
                      <Copy aria-hidden="true" />
                      Copy Only
                    </button>
                    <button
                      type="button"
                      className="chip-act"
                      onClick={() => onDismissOtp(item)}
                    >
                      <Ban aria-hidden="true" />
                      Not an OTP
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
                          <Copy aria-hidden="true" />
                          Copy Clean URL (−{cleanUrlInfo.removedCount})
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
                        <Copy aria-hidden="true" />
                        Copy URL
                      </button>
                    )}
                    {urlParsed && (
                      <a
                        className="chip-act"
                        href={cleanUrlInfo?.cleaned ? cleanUrlInfo.url : urlParsed.href}
                        target="_blank"
                        rel="noreferrer"
                      >
                        Open
                        <ExternalLink aria-hidden="true" />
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
                      <Copy aria-hidden="true" />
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
                      <Copy aria-hidden="true" />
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
                      <Copy aria-hidden="true" />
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
                    {(!item.lazy || item.blob) && (
                      <button
                        type="button"
                        className="chip-act primary"
                        onClick={() => download(item)}
                      >
                        <Download aria-hidden="true" />
                        Download {sizeLabel}
                      </button>
                    )}
                    <button
                      type="button"
                      className="chip-act"
                      onClick={() => onCopy(item, true)}
                    >
                      Copy Name
                    </button>
                  </>
                ) : item.kind === "image" ? (
                  <>
                    <button
                      type="button"
                      className="chip-act primary"
                      onClick={() => onCopy(item)}
                    >
                      <Copy aria-hidden="true" />
                      Copy PNG
                    </button>
                    {(!item.lazy || item.blob) && (
                      <button
                        type="button"
                        className="chip-act"
                        onClick={() => download(item)}
                      >
                        <Download aria-hidden="true" />
                        Download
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
                      <Copy aria-hidden="true" />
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
                    <Copy aria-hidden="true" />
                    Copy
                  </button>
                )}

                <span className="inline-act-sep" aria-hidden="true" />

                <button
                  type="button"
                  className="chip-act"
                  onClick={() => onTogglePin(item)}
                >
                  <Pin aria-hidden="true" />
                  {item.pinned ? "Unpin" : "Pin"}
                </button>
                <button
                  type="button"
                  className="chip-act"
                  onClick={() => onOpenInspector(item)}
                >
                  <SlidersHorizontal aria-hidden="true" />
                  Details &amp; Edit
                </button>
                {onSendRelay && !item.lazy && (
                  <button
                    type="button"
                    className="chip-act"
                    disabled={syncing}
                    onClick={() => onSendRelay(item)}
                  >
                    <Send aria-hidden="true" />
                    {syncing ? "Syncing…" : "Send"}
                  </button>
                )}
                <button
                  type="button"
                  className="chip-act danger"
                  onClick={() => onRemove(item)}
                >
                  <Trash2 aria-hidden="true" />
                  Remove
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
                  {smartLensLabels[lens]} ·{" "}
                  {relayConnected ? "E2EE Relay" : "E2EE Local"}
                </span>
              </div>
            </div>
          )}
        </div>
      </div>
    </article>
  );
});
