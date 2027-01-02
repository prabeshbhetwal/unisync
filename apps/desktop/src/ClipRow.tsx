import { memo, type MouseEvent } from "react";
import { fileName, imageDetails, kindOf, linkDetails } from "./clips";
import { KindBadge, languageName } from "./KindBadge";
import { imageEntries, Thumbnail } from "./FileImageGallery";
import {
  CheckIcon,
  PinIcon,
  ShieldWarningIcon,
} from "./icons";
import type { ReceiptMark } from "./receipts";
import { otpTitle } from "./smart";
import type { PasteItemDto } from "./types";

export function contentAccentColor(item: PasteItemDto): string {
  if (item.otp_info) return "var(--sig-amber)";
  if (item.primary_type === "Color" && item.color_info) return item.color_info.hex;
  if (item.primary_type === "Image") return "var(--sig-iris)";
  if (item.is_code_snippet) return "var(--sig-violet)";
  if (item.primary_type === "Url") return "var(--sig-em)";
  if (item.primary_type === "File") return "var(--sig-rose)";
  return "var(--ink-2)";
}

/** Longest text a one-line title needs to look at. Clips can be megabytes long. */
const TITLE_SCAN_CHARS = 400;

export function clipTypeLabel(item: PasteItemDto): string {
  if (item.otp_info) return "Verification code";
  const kind = kindOf(item);
  if (kind === "Image") return "Image";
  if (kind === "File") {
    const name = fileName(item);
    const extension = name.includes(".") ? name.split(".").pop()!.toUpperCase() : "";
    return extension && extension.length <= 5 ? `${extension} file` : "File";
  }
  if (kind === "Code") return languageName(item.code_language);
  if (kind === "Url") return "Link";
  if (kind === "Color") return "Color";
  if (kind === "Rich") return "Formatted text";
  return "Text";
}

export function clipDisplayTitle(item: PasteItemDto, codeMasked: boolean): string {
  if (item.otp_info) return otpTitle(item, codeMasked);
  if (item.primary_type === "File") return fileName(item);
  if (item.primary_type === "Image") return item.file_name || `Image (${imageDetails(item) || "PNG"})`;
  if (item.primary_type === "Color" && item.color_info) return item.color_info.hex.toUpperCase();
  const start = item.preview_text.slice(0, TITLE_SCAN_CHARS);
  if (item.primary_type === "Url") return item.url_title || linkDetails(item.preview_text.slice(0, 4096))?.hostname || start.slice(0, 60);
  return start.replace(/\s+/g, " ").trim().slice(0, 72) || clipTypeLabel(item);
}

export interface ClipRowHandlers {
  open: (item: PasteItemDto, event: MouseEvent<HTMLElement>) => void;
  copy: (item: PasteItemDto, event: MouseEvent<HTMLElement>) => void;
  menu: (item: PasteItemDto, event: MouseEvent<HTMLElement>) => void;
  toggle: (item: PasteItemDto, event: MouseEvent<HTMLElement>) => void;
}

export interface ClipRowProps {
  item: PasteItemDto;
  title: string;
  /** Device and age, already worded, so a clock tick only renders rows whose text changed. */
  detail: string;
  active: boolean;
  checked: boolean;
  selecting: boolean;
  menuTarget: boolean;
  work: boolean;
  showSpace: boolean;
  sensitive: boolean;
  markKind: ReceiptMark["kind"] | null;
  markGlyph: string;
  markLabel: string;
  position: number;
  total: number;
  /** Must keep the same identity between renders. */
  handlers: ClipRowHandlers;
}

function HistoryBadge({ item, sensitive }: Pick<ClipRowProps, "item" | "sensitive">) {
  if (sensitive) return <KindBadge item={{ ...item, thumbnail_data_url: null }} />;
  if (item.blob_cached_locally && !item.thumbnail_data_url) {
    const index = item.primary_type === "File" ? imageEntries(item)[0]?.index : undefined;
    if (item.primary_type === "Image" || index !== undefined) {
      return <span className="kind-badge k-image"><Thumbnail id={item.id} index={index} badge /></span>;
    }
  }
  return <KindBadge item={item} />;
}

/** One clip in the history list. Selecting a clip renders only the two rows that changed. */
export const ClipRow = memo(function ClipRow({
  item, title, detail, active, checked, selecting, menuTarget, work, showSpace, sensitive,
  markKind, markGlyph, markLabel, position, total, handlers,
}: ClipRowProps) {
  const className = [
    "list-row",
    active ? (work ? "on work-on" : "on") : "",
    checked ? "checked" : "",
    menuTarget ? "ctx-target" : "",
  ].filter(Boolean).join(" ");
  return (
    <div
      id={`clip-${item.id}`}
      data-clip-id={item.id}
      role="option"
      aria-selected={selecting ? checked : active}
      aria-posinset={position}
      aria-setsize={total}
      tabIndex={active ? 0 : -1}
      className={className}
      onClick={event => handlers.open(item, event)}
      onDoubleClick={event => handlers.copy(item, event)}
      onContextMenu={event => handlers.menu(item, event)}
    >
      <button
        type="button"
        tabIndex={active ? 0 : -1}
        className={`row-chk ${checked ? "on" : ""}`}
        aria-label={`Select ${title}`}
        aria-pressed={checked}
        onClick={event => handlers.toggle(item, event)}
      >
        {checked && <CheckIcon size={12} aria-hidden="true" />}
      </button>
      <HistoryBadge item={item} sensitive={sensitive} />
      <div className="row-copy">
        <div className="row-title">
          <span className="trunc">{title}</span>
          {sensitive && <ShieldWarningIcon size={12} color="var(--sig-amber)" role="img" aria-label="Sensitive" />}
          {item.is_pinned && <PinIcon size={11} active color="var(--ink-3)" role="img" aria-label="Pinned" />}
        </div>
        <div className="row-detail">
          {showSpace && <span className={`dot ${work ? "work" : ""}`} role="img" aria-label={work ? "Work" : "Personal"} />}
          <span className="trunc">{detail}</span>
          {item.is_bridged && <span className="row-bridged">· Shared once</span>}
        </div>
      </div>
      {markKind && (
        <span className={`row-mark ${markKind}`} title={markLabel}>
          <span aria-hidden="true">{markGlyph}</span>
          <span className="sr-only">{markLabel}</span>
        </span>
      )}
    </div>
  );
});
