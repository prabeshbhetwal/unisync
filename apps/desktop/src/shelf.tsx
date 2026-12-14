import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, File as FileIcon, Image as ImageIcon, KeyRound } from "lucide-react";
import { api } from "./api";
import {
  colorContrast,
  copyValue,
  formatSize,
  kindOf,
  timeAgo,
  type ClipActions,
} from "./clips";
import { inlineRowTitle } from "./inline-stream";
import {
  computeDeliveryReceipt,
  DeliveryReceiptBadge,
  type DeliveryReceiptSummary,
} from "./receipts";
import { computeOtpCountdown, formatOtpDisplay, smartLensOf } from "./smart";
import { getSmartActionSpec, type SmartActionId } from "./smart-actions";
import type {
  ClipboardDownloadPolicyState,
  PasteItemDto,
  PeerDto,
} from "./types";

export type ShelfPinboard = "all" | "pinned" | "code" | "design";

const PINBOARDS: readonly { id: ShelfPinboard; label: string; dotVar?: string }[] = [
  { id: "all", label: "All" },
  { id: "pinned", label: "Pinned", dotVar: "var(--us-status-danger-fg)" },
  { id: "code", label: "Code", dotVar: "var(--us-content-type-code)" },
  { id: "design", label: "Design", dotVar: "var(--us-status-success-fg)" },
];

export function filterShelfItems(
  items: readonly PasteItemDto[],
  pinboard: ShelfPinboard,
): PasteItemDto[] {
  switch (pinboard) {
    case "pinned":
      return items.filter(item => item.is_pinned);
    case "code":
      return items.filter(
        item =>
          item.primary_type !== "Color" &&
          (item.is_code_snippet || smartLensOf(item) === "dev_design"),
      );
    case "design":
      return items.filter(
        item =>
          item.primary_type === "Color" ||
          item.primary_type === "Image",
      );
    default:
      return [...items];
  }
}

function ShelfImageVisual({ item }: { item: PasteItemDto }) {
  const [src, setSrc] = useState<string | null>(item.thumbnail_data_url);
  useEffect(() => {
    if (src || !item.blob_cached_locally) return;
    let mounted = true;
    void api.getImage(item.id, true).then(
      loaded => {
        if (mounted) setSrc(loaded);
      },
      () => {},
    );
    return () => {
      mounted = false;
    };
  }, [item.blob_cached_locally, item.id, src]);

  if (!src) {
    return (
      <div className="shelf-img-placeholder" aria-hidden="true">
        <ImageIcon size={24} />
        <span>{item.blob_cached_locally ? "Image" : "On demand"}</span>
      </div>
    );
  }
  return <img className="shelf-img-fill" src={src} alt="Clipboard image artifact" />;
}

/**
 * Surface 2: Paste-style Translucent Horizontal Visual Artifact Shelf (DESIGN.md §9.1 / §9.5).
 * Features pinboard tabs (All · Pinned · Code · Design) with GPU gliding underline,
 * tactile artifact cards, 12px circular delivery receipts, and split smart-action menus.
 */
export function ShelfSurface({
  items,
  selfId,
  peers,
  policy,
  activeItemId,
  now,
  actions,
  maskByDefault = false,
  nativeClipboard = true,
  onSelectItem,
  onOpenReceipt,
  onSwitchMode,
}: {
  items: readonly PasteItemDto[];
  selfId: string;
  peers: readonly PeerDto[];
  policy?: ClipboardDownloadPolicyState | null;
  activeItemId?: string | null;
  now: number;
  actions: ClipActions;
  maskByDefault?: boolean;
  nativeClipboard?: boolean;
  onSelectItem: (itemId: string) => void;
  onOpenReceipt?: (
    item: PasteItemDto,
    receipt: DeliveryReceiptSummary,
    anchor: HTMLButtonElement,
  ) => void;
  onSwitchMode?: (mode: "workspace" | "beam") => void;
}) {
  const [pinboard, setPinboard] = useState<ShelfPinboard>("all");
  const [menuItemId, setMenuItemId] = useState<string | null>(null);
  const [lastActionPreview, setLastActionPreview] = useState<{ text: string; source: string } | null>(null);
  const pbRef = useRef<HTMLDivElement>(null);
  const [underline, setUnderline] = useState<{ left: number; width: number } | null>(null);

  const visibleCards = useMemo(
    () => filterShelfItems(items, pinboard),
    [items, pinboard],
  );

  useEffect(() => {
    const bar = pbRef.current;
    if (!bar) return;
    const activeEl = bar.querySelector<HTMLButtonElement>(`[data-pb="${pinboard}"]`);
    if (!activeEl) return;
    setUnderline({ left: activeEl.offsetLeft, width: activeEl.offsetWidth });
  }, [pinboard]);

  useEffect(() => {
    if (!menuItemId) return;
    const close = () => setMenuItemId(null);
    window.addEventListener("click", close);
    return () => window.removeEventListener("click", close);
  }, [menuItemId]);

  const policyLabel =
    policy?.effective.mode === "size_limit" && policy.effective.limit_bytes > 0
      ? `Auto-sync ≤ ${Math.round(policy.effective.limit_bytes / (1024 * 1024))} MB`
      : policy?.effective.mode === "text_only"
        ? "Text & links only"
        : "Auto-download off";

  async function executeCardAction(item: PasteItemDto, actionId: SmartActionId) {
    setMenuItemId(null);
    const spec = getSmartActionSpec(item, { policy, nativeClipboard });
    setLastActionPreview({
      text: inlineRowTitle(item, maskByDefault),
      source: `${item.origin_device_name} · ${spec.shortLabel}`,
    });

    if (actionId === "file-download" || actionId === "file-open") {
      try {
        await api.fileItemAction(item.id, actionId === "file-open" ? "open" : "download");
        actions.refresh();
        actions.notify(actionId === "file-open" ? "Opened file" : "Downloaded file");
      } catch (err) {
        actions.notify("Couldn’t complete file action", String(err));
      }
      return;
    }
    if (actionId === "file-keep" || actionId === "img-keep") {
      try {
        const updated = await api.keepClipboardItemOffline(item.id);
        if (updated) actions.patchItem?.(updated);
        actions.refresh();
        actions.notify("Kept offline on this device");
      } catch (err) {
        actions.notify("Couldn’t keep offline", String(err));
      }
      return;
    }
    if (actionId === "file-raise-limit" && spec.raiseLimitBytes) {
      try {
        await api.setClipboardDownloadPolicy(
          { mode: "size_limit", limit_bytes: spec.raiseLimitBytes },
          Boolean(policy?.uses_shared),
        );
        await api.fileItemAction(item.id, "download");
        actions.refresh();
        actions.notify(`Auto-sync limit raised to ${spec.raiseLimitLabel}`);
      } catch (err) {
        actions.notify("Couldn’t raise limit", String(err));
      }
      return;
    }
    if (actionId === "otp-burn") {
      if (nativeClipboard && actions.pasteOtp) actions.pasteOtp(item);
      else actions.copyOtp?.(item);
      actions.burnOtp?.(item);
      return;
    }
    if (actionId === "otp-copy") {
      actions.copyOtp?.(item);
      return;
    }
    if (actionId === "otp-dismiss") {
      actions.dismissOtp?.(item, false);
      return;
    }
    if (
      (actionId === "color-copy" ||
        actionId === "color-hex" ||
        actionId === "color-oklch" ||
        actionId === "color-rgb" ||
        actionId === "color-css") &&
      spec.colorFormats
    ) {
      const idx =
        actionId === "color-oklch"
          ? 1
          : actionId === "color-rgb"
            ? 2
            : actionId === "color-css"
              ? 3
              : 0;
      const val = spec.colorFormats.ordered[idx];
      copyValue(val, actions.notify, `Copied ${val}`, {
        itemId: item.id,
        onPromoted: actions.promoteItem,
        refresh: actions.refresh,
      });
      return;
    }
    if (actionId === "img-ocr") {
      if (item.ocr_text) {
        copyValue(item.ocr_text, actions.notify, "Copied OCR text");
        return;
      }
      try {
        const res = await api.runOcr(item.id, false);
        actions.refresh();
        actions.notify(res ? "Extracted text via native OCR" : "No text found");
      } catch (err) {
        actions.notify("Couldn’t extract text", String(err));
      }
      return;
    }
    if (actionId === "url-clean" && spec.cleanUrl) {
      copyValue(spec.cleanUrl.cleanUrl, actions.notify, "Copied clean URL");
      return;
    }
    if (actionId === "url-open") {
      void api.openLink(item.id).catch(err => actions.notify("Couldn’t open link", String(err)));
      return;
    }
    if (actionId === "url-md" && spec.cleanUrl) {
      const label = item.url_title || spec.cleanUrl.hostname || spec.cleanUrl.cleanUrl;
      copyValue(`[${label}](${spec.cleanUrl.cleanUrl})`, actions.notify, "Copied Markdown link");
      return;
    }
    if (actionId === "code-plain" || actionId === "rich-plain") {
      actions.copy(item, true, false);
      return;
    }
    if (actionId === "code-md") {
      const fence = item.code_language?.trim() || "";
      copyValue(`\`\`\`${fence}\n${item.preview_text}\n\`\`\``, actions.notify, "Copied Markdown fence");
      return;
    }
    actions.copy(item, false, false);
  }

  const activeItem = items.find(i => i.id === activeItemId) ?? visibleCards[0] ?? null;

  return (
    <main className="shelf-workspace" aria-label="UniSync Edge Shelf">
      <section className="shelf-stage-card">
        <div className="shelf-stage-head">
          <div>
            <h1>Edge Shelf</h1>
            <p>Visual artifact cards with tactile pinboards, circular delivery receipts, and split smart actions.</p>
          </div>
          <div className="row">
            <span className="pill">{policyLabel}</span>
            {onSwitchMode && (
              <button
                type="button"
                className="button ghost"
                onClick={() => onSwitchMode("workspace")}
              >
                Back to Workspace
              </button>
            )}
          </div>
        </div>
        <div className={"shelf-paste-slot" + (lastActionPreview ? " is-active" : "")}>
          <span className="single-line mono">
            {lastActionPreview
              ? lastActionPreview.text
              : activeItem
                ? inlineRowTitle(activeItem, maskByDefault)
                : "Click any artifact card below to copy or trigger its smart action…"}
          </span>
          <span className="caption muted">
            {lastActionPreview ? lastActionPreview.source : activeItem?.origin_device_name || "Ready"}
          </span>
        </div>
      </section>

      <section className="spatial-dock" aria-label="Pinboards and visual shelf">
        <div className="shelf-nav">
          <div className="pinboards" ref={pbRef} role="tablist" aria-label="Shelf pinboards">
            {PINBOARDS.map(pb => (
              <button
                key={pb.id}
                type="button"
                role="tab"
                className="pb-btn"
                data-pb={pb.id}
                aria-selected={pinboard === pb.id}
                onClick={() => setPinboard(pb.id)}
              >
                {pb.dotVar && (
                  <span className="pb-dot" style={{ background: pb.dotVar }} aria-hidden="true" />
                )}
                {pb.label}
              </button>
            ))}
            {underline && (
              <span
                className="pb-underline"
                aria-hidden="true"
                style={{
                  transform: `translate3d(${underline.left}px, 0, 0) scaleX(${Math.max(0.5, underline.width / 24)})`,
                }}
              />
            )}
          </div>
          <span className="caption muted mono">
            {visibleCards.length} {visibleCards.length === 1 ? "card" : "cards"}
          </span>
        </div>

        {visibleCards.length === 0 ? (
          <div className="shelf-empty">
            <p>No clips in {PINBOARDS.find(p => p.id === pinboard)?.label} yet.</p>
          </div>
        ) : (
          <div className="shelf-track" role="listbox" aria-label="Visual clipboard shelf">
            {visibleCards.slice(0, 24).map(item => {
              const kind = kindOf(item);
              const receipt = computeDeliveryReceipt(item, peers, policy);
              const spec = getSmartActionSpec(item, { policy, nativeClipboard });
              const selected = item.id === activeItemId;
              const menuOpen = menuItemId === item.id;
              const isRemote = item.origin_device_id !== selfId;
              const originShort = isRemote ? item.origin_device_name : "This device";

              let bodyContent: React.ReactNode;
              let cardClass = "artifact-card";
              let colorOnLight = false;

              if (spec.kind === "color" && item.color_info && spec.colorFormats) {
                const c = colorContrast(item.color_info);
                colorOnLight = c.vsBlack > c.vsWhite;
                cardClass += " is-color-card";
                bodyContent = (
                  <div
                    className={"art-body full color-art-body " + (colorOnLight ? "on-light-swatch" : "on-dark-swatch")}
                    style={{ background: spec.colorFormats.rgb }}
                  >
                    <strong className="mono art-color-hex">{spec.colorFormats.hex}</strong>
                    <span className="art-color-wcag">
                      {c.vsWhite}:1 {c.whiteGrade} · OKLCH
                    </span>
                    <div className="shelf-card-act" onClick={e => e.stopPropagation()}>
                      <div className="split-cta-wrap compact">
                        <button
                          type="button"
                          className="split-main on-swatch"
                          onClick={() => void executeCardAction(item, spec.primaryAction)}
                        >
                          {spec.shortLabel}
                        </button>
                        <button
                          type="button"
                          className="split-chev on-swatch"
                          aria-label="More color actions"
                          aria-expanded={menuOpen}
                          onClick={() => setMenuItemId(menuOpen ? null : item.id)}
                        >
                          <ChevronDown size={11} />
                        </button>
                      </div>
                    </div>
                  </div>
                );
              } else if (spec.kind === "otp" && item.otp_info) {
                const cd = computeOtpCountdown(item.expires_at_ms, now, item.created_ms);
                const circ = 2 * Math.PI * 10;
                const offset = circ * (1 - cd.progress);
                bodyContent = (
                  <div className="art-body centered">
                    <div className="art-otp-ring">
                      <svg width="24" height="24" viewBox="0 0 24 24" aria-hidden="true">
                        <circle cx="12" cy="12" r="10" fill="none" stroke="var(--us-border-subtle)" strokeWidth="2" />
                        <circle
                          cx="12"
                          cy="12"
                          r="10"
                          fill="none"
                          stroke={cd.urgent ? "var(--us-status-danger-fg)" : "var(--us-status-success-fg)"}
                          strokeWidth="2"
                          strokeDasharray={circ.toFixed(2)}
                          strokeDashoffset={offset.toFixed(2)}
                          strokeLinecap="round"
                          transform="rotate(-90 12 12)"
                        />
                      </svg>
                      <KeyRound size={11} className="art-otp-key" aria-hidden="true" />
                    </div>
                    <strong className="mono art-otp-code" dir="ltr">
                      {formatOtpDisplay(item.otp_info.code, maskByDefault)}
                    </strong>
                    <div className="shelf-card-act" onClick={e => e.stopPropagation()}>
                      <div className="split-cta-wrap compact">
                        <button
                          type="button"
                          className="split-main"
                          onClick={() => void executeCardAction(item, spec.primaryAction)}
                        >
                          {spec.shortLabel}
                        </button>
                        <button
                          type="button"
                          className="split-chev"
                          aria-label="More OTP actions"
                          aria-expanded={menuOpen}
                          onClick={() => setMenuItemId(menuOpen ? null : item.id)}
                        >
                          <ChevronDown size={11} />
                        </button>
                      </div>
                    </div>
                  </div>
                );
              } else if (spec.kind === "image") {
                bodyContent = (
                  <div className="art-body full image-art-body">
                    <ShelfImageVisual item={item} />
                    <div className="art-img-overlay" onClick={e => e.stopPropagation()}>
                      <div className="split-cta-wrap compact">
                        <button
                          type="button"
                          className="split-main"
                          onClick={() => void executeCardAction(item, spec.primaryAction)}
                        >
                          {spec.shortLabel}
                        </button>
                        <button
                          type="button"
                          className="split-chev"
                          aria-label="More image actions"
                          aria-expanded={menuOpen}
                          onClick={() => setMenuItemId(menuOpen ? null : item.id)}
                        >
                          <ChevronDown size={11} />
                        </button>
                      </div>
                    </div>
                  </div>
                );
              } else if (spec.kind === "file") {
                const name = item.file_name || item.file_entries[0]?.relative_path || "File";
                bodyContent = (
                  <div className="art-body centered">
                    <FileIcon size={20} className="type-file" aria-hidden="true" />
                    <strong className="single-line art-file-name" title={name}>
                      {name}
                    </strong>
                    <span className={"mono art-file-meta" + (receipt.isOverLimit ? " is-limit" : " is-ready")}>
                      {receipt.isOverLimit
                        ? `${formatSize(item.total_size_bytes)} · On demand`
                        : `${formatSize(item.total_size_bytes)} · Cached`}
                    </span>
                    <div className="shelf-card-act" onClick={e => e.stopPropagation()}>
                      <div className="split-cta-wrap compact">
                        <button
                          type="button"
                          className="split-main"
                          onClick={() => void executeCardAction(item, spec.primaryAction)}
                        >
                          {spec.shortLabel}
                        </button>
                        <button
                          type="button"
                          className="split-chev"
                          aria-label="More file options"
                          aria-expanded={menuOpen}
                          onClick={() => setMenuItemId(menuOpen ? null : item.id)}
                        >
                          <ChevronDown size={11} />
                        </button>
                      </div>
                    </div>
                  </div>
                );
              } else {
                bodyContent = (
                  <div className="art-body spread">
                    <div className={kind === "Code" ? "mono art-snippet" : "art-snippet"}>
                      {item.preview_text.slice(0, 120)}
                    </div>
                    <div className="shelf-card-act" onClick={e => e.stopPropagation()}>
                      <div className="split-cta-wrap compact">
                        <button
                          type="button"
                          className="split-main"
                          onClick={() => void executeCardAction(item, spec.primaryAction)}
                        >
                          {spec.shortLabel}
                        </button>
                        <button
                          type="button"
                          className="split-chev"
                          aria-label="More smart actions"
                          aria-expanded={menuOpen}
                          onClick={() => setMenuItemId(menuOpen ? null : item.id)}
                        >
                          <ChevronDown size={11} />
                        </button>
                      </div>
                    </div>
                  </div>
                );
              }

              return (
                <div
                  key={item.id}
                  className={cardClass}
                  role="option"
                  tabIndex={0}
                  aria-selected={selected}
                  data-sid={item.id}
                  onClick={() => {
                    onSelectItem(item.id);
                    void executeCardAction(item, spec.primaryAction);
                  }}
                  onKeyDown={event => {
                    if (event.key === "Enter" || event.key === " ") {
                      event.preventDefault();
                      onSelectItem(item.id);
                      void executeCardAction(item, spec.primaryAction);
                    }
                  }}
                >
                  <div className="art-top">
                    <span className="single-line">{item.source_app_name || kind}</span>
                    <span>{timeAgo(item.updated_ms, now)}</span>
                  </div>
                  {bodyContent}
                  <div className="art-foot">
                    <span className="single-line">
                      {originShort} · {formatSize(item.total_size_bytes)}
                    </span>
                    <DeliveryReceiptBadge
                      receipt={receipt}
                      onClick={anchor => onOpenReceipt?.(item, receipt, anchor)}
                    />
                  </div>

                  {menuOpen && (
                    <div
                      className="smart-menu open"
                      role="menu"
                      onClick={event => event.stopPropagation()}
                    >
                      {spec.options.map(opt => (
                        <button
                          key={opt.id}
                          type="button"
                          className="sm-item"
                          role="menuitem"
                          onClick={() => void executeCardAction(item, opt.id)}
                        >
                          <span>{opt.title}</span>
                          <small>{opt.subtitle}</small>
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </section>
    </main>
  );
}
