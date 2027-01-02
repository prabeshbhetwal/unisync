import { screenItemLocally } from "./api";
import { resolveClipSpace } from "./history";
import {
  codeCanBeDeleted,
  contextualActionsFor,
  formatOtpDisplay,
  hasRichFormatting,
  inspectJsonText,
  parseJwtEntity,
} from "./smart";
import { formatColorModes, stripTrackingParams } from "./smart-actions";
import { teamCopyLabel, teamSavedLabel, teamTextIsCut } from "./team-inbox";
import type {
  DetectedEntityDto,
  PasteItemDto,
  ShieldFindingDto,
  SpaceId,
  TeamInboxItemDto,
} from "./types";

// =============================================================================
// Platform, Modifier, Editable-Boundary & Keyboard Invocation Guards
// =============================================================================

export interface PointerModifierLike {
  button?: number;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
}

export interface KeyboardShortcutLike {
  key?: string;
  shiftKey?: boolean;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  isComposing?: boolean;
}

export interface EditableTargetLike {
  nodeType?: number;
  tagName?: string;
  type?: string | null;
  isContentEditable?: boolean;
  contentEditable?: string | null;
  parentElement?: EditableTargetLike | null;
  parentNode?: EditableTargetLike | null;
  getAttribute?: (name: string) => string | null;
  closest?: (selector: string) => EditableTargetLike | null;
}

const NON_TEXT_INPUT_TYPES = new Set([
  "checkbox",
  "radio",
  "button",
  "submit",
  "reset",
  "image",
  "range",
  "color",
  "file",
  "hidden",
]);

/** Returns `true` when running on macOS / Darwin (or matching a provided platform/UA string). */
export function isMacPlatform(platformOrUa?: string): boolean {
  const source =
    platformOrUa !== undefined
      ? platformOrUa
      : typeof navigator !== "undefined"
        ? navigator.platform || navigator.userAgent || ""
        : "";
  return /mac|darwin/i.test(source);
}

/**
 * Returns `true` for macOS `Ctrl+Left-Click`, which triggers a native `contextmenu`
 * event in WKWebView and must NOT toggle selection or activate row click/paste handlers.
 */
export function isMacCtrlContextClick(
  event: PointerModifierLike,
  mac: boolean = isMacPlatform(),
): boolean {
  if (!mac) return false;
  const isPrimaryButton = event.button === undefined || event.button === 0;
  return Boolean(event.ctrlKey) && !event.metaKey && !event.altKey && isPrimaryButton;
}

/**
 * Returns `true` when the platform multi-select click modifier is held:
 * - macOS: `⌘` (`metaKey`) without `ctrlKey` / `altKey`
 * - Windows / Linux: `Ctrl` (`ctrlKey`) without `metaKey` / `altKey`
 */
export function isMultiSelectModifier(
  event: Pick<PointerModifierLike, "metaKey" | "ctrlKey" | "altKey">,
  mac: boolean = isMacPlatform(),
): boolean {
  if (event.altKey) return false;
  return mac
    ? Boolean(event.metaKey) && !event.ctrlKey
    : Boolean(event.ctrlKey) && !event.metaKey;
}

function normalizeTagName(node: EditableTargetLike): string {
  return typeof node.tagName === "string" ? node.tagName.toUpperCase() : "";
}

function readContentEditableState(node: EditableTargetLike): "true" | "false" | "inherit" {
  const attr = node.getAttribute?.("contenteditable");
  const raw = attr !== null && attr !== undefined
    ? attr
    : typeof node.contentEditable === "string"
      ? node.contentEditable
      : null;

  if (raw !== null) {
    const normalized = raw.trim().toLowerCase();
    if (normalized === "false") return "false";
    if (normalized === "" || normalized === "true" || normalized === "plaintext-only") {
      return "true";
    }
  }
  if (node.isContentEditable === true) return "true";
  return "inherit";
}

function isEditableElementNode(node: EditableTargetLike): boolean | "stop-false" {
  const tag = normalizeTagName(node);
  if (tag === "TEXTAREA" || tag === "SELECT") return true;
  if (tag === "INPUT") {
    const rawType = node.getAttribute?.("type") ?? node.type ?? "text";
    const type = (rawType || "text").trim().toLowerCase();
    return !NON_TEXT_INPUT_TYPES.has(type);
  }
  const ce = readContentEditableState(node);
  if (ce === "false") return "stop-false";
  if (ce === "true") return true;
  return false;
}

/**
 * Preserves native OS context menus inside editable text fields (`<textarea>`, `<select>`,
 * text-like `<input>`, and `[contenteditable]` unless explicitly `"false"`), while NOT
 * treating checkboxes, radios, or buttons as text editors.
 */
export function isEditableContextTarget(
  target: EventTarget | EditableTargetLike | null | undefined,
): boolean {
  if (!target || typeof target !== "object") return false;
  let current: EditableTargetLike | null = target as EditableTargetLike;

  // Step out of DOM Text nodes (nodeType === 3) to their containing element.
  if (current.nodeType === 3 || !current.tagName) {
    current = current.parentElement ?? current.parentNode ?? null;
  }
  if (!current) return false;

  const startEl = current;
  let steps = 0;
  let walkedAncestors = false;

  while (current && steps < 64) {
    const verdict = isEditableElementNode(current);
    if (verdict === true) return true;
    if (verdict === "stop-false") return false;
    if (normalizeTagName(current) === "INPUT") return false;

    const next: EditableTargetLike | null = current.parentElement ?? current.parentNode ?? null;
    if (next && next !== current) {
      walkedAncestors = true;
      current = next;
    } else {
      current = null;
    }
    steps += 1;
  }

  // Fallback for minimal DOM/mock elements that expose `closest` without parent links.
  if (!walkedAncestors && typeof startEl.closest === "function") {
    const nearest = startEl.closest("textarea, select, input, [contenteditable]");
    if (nearest) {
      const verdict = isEditableElementNode(nearest);
      return verdict === true;
    }
  }

  return false;
}

/**
 * Matches standard keyboard context-menu invocation:
 * - `ContextMenu` key (with no modifiers)
 * - `Shift+F10` (with no `Ctrl`, `Meta`, or `Alt`)
 */
export function isContextMenuKeyboardShortcut(event: KeyboardShortcutLike): boolean {
  if (event.isComposing) return false;
  if (event.ctrlKey || event.metaKey || event.altKey) return false;
  if (event.key === "ContextMenu") {
    return !event.shiftKey;
  }
  if (event.key === "F10") {
    return Boolean(event.shiftKey);
  }
  return false;
}

export interface FocusedClipTargetLike {
  nodeType?: number;
  id?: string | null;
  dataset?: { clipId?: string | null };
  parentElement?: FocusedClipTargetLike | null;
  parentNode?: FocusedClipTargetLike | null;
  getAttribute?: (name: string) => string | null;
  closest?: (selector: string) => FocusedClipTargetLike | null;
}

const CLIP_DOM_ID_PREFIX = "clip-";

function readClipIdFromElement(node: FocusedClipTargetLike | null | undefined): string | null {
  if (!node || typeof node !== "object") return null;
  const dataId = node.getAttribute?.("data-clip-id") ?? node.dataset?.clipId ?? null;
  if (typeof dataId === "string") {
    const trimmed = dataId.trim();
    if (trimmed.length > 0) return trimmed;
  }
  const domId = node.getAttribute?.("id") ?? node.id ?? null;
  if (typeof domId === "string" && domId.startsWith(CLIP_DOM_ID_PREFIX)) {
    const stripped = domId.slice(CLIP_DOM_ID_PREFIX.length).trim();
    if (stripped.length > 0) return stripped;
  }
  return null;
}

function resolveFocusedClipIdFromNode(
  candidate: EventTarget | FocusedClipTargetLike | null | undefined,
): string | null {
  if (!candidate || typeof candidate !== "object") return null;
  let current: FocusedClipTargetLike | null = candidate as FocusedClipTargetLike;

  // Step out of DOM Text nodes (nodeType === 3) to their containing element.
  if (current.nodeType === 3) {
    current = current.parentElement ?? current.parentNode ?? null;
  }
  if (!current) return null;

  if (typeof current.closest === "function") {
    const byDataAttr = current.closest("[data-clip-id]");
    const attrId = byDataAttr
      ? (byDataAttr.getAttribute?.("data-clip-id") ?? byDataAttr.dataset?.clipId ?? "").trim()
      : "";
    if (attrId.length > 0) return attrId;

    const byPrefixedId = current.closest('[id^="clip-"]');
    const rawId = byPrefixedId
      ? (byPrefixedId.getAttribute?.("id") ?? byPrefixedId.id ?? "")
      : "";
    if (typeof rawId === "string" && rawId.startsWith(CLIP_DOM_ID_PREFIX)) {
      const stripped = rawId.slice(CLIP_DOM_ID_PREFIX.length).trim();
      if (stripped.length > 0) return stripped;
    }
    return null;
  }

  let steps = 0;
  while (current && steps < 64) {
    const found = readClipIdFromElement(current);
    if (found) return found;
    const next: FocusedClipTargetLike | null = current.parentElement ?? current.parentNode ?? null;
    current = next && next !== current ? next : null;
    steps += 1;
  }

  return null;
}

/**
 * Resolves the focused clip ID from a keyboard event's `target` or `document.activeElement`
 * by finding the nearest enclosing `[data-clip-id]` or `[id^="clip-"]` element.
 */
export function resolveFocusedClipId(
  target: EventTarget | FocusedClipTargetLike | null,
  activeElement?: EventTarget | FocusedClipTargetLike | null,
): string | null {
  return (
    resolveFocusedClipIdFromNode(target) ??
    resolveFocusedClipIdFromNode(activeElement ?? null)
  );
}

// =============================================================================
// Selection & Target Resolution
// =============================================================================

export type ContextMenuTrigger = "pointer" | "keyboard";

export interface ContextMenuTargetResolution<T extends { id: string } = PasteItemDto> {
  mode: "single" | "multi";
  items: T[];
  primaryItem: T;
  anchorItemId: string;
  preserveSelection: boolean;
}

/**
 * Resolves whether a pointer or keyboard context-menu invocation targets a single clip
 * or the active multiselection (preserving `selectedIds` selection order, deduplicated).
 * For keyboard invocations, `focusedId` takes precedence over `activeId`.
 */
export function resolveContextMenuTarget<T extends { id: string }>(params: {
  clickedId?: string | null;
  focusedId?: string | null;
  activeId?: string | null;
  selectedIds: readonly string[];
  visibleItems: readonly T[];
  trigger: ContextMenuTrigger;
}): ContextMenuTargetResolution<T> | null {
  const { clickedId, focusedId, activeId, selectedIds, visibleItems, trigger } = params;
  if (visibleItems.length === 0) return null;

  const visibleById = new Map<string, T>();
  for (const item of visibleItems) {
    visibleById.set(item.id, item);
  }

  // Preserve `selectedIds` order (deduplicated) filtered to visible items so batch actions
  // such as Load Paste Stack and Paste sequentially execute in user selection order.
  const selectedSet = new Set<string>();
  const visibleSelected: T[] = [];
  for (const id of selectedIds) {
    if (selectedSet.has(id)) continue;
    const item = visibleById.get(id);
    if (!item) continue;
    selectedSet.add(id);
    visibleSelected.push(item);
  }

  if (trigger === "pointer") {
    const clickedItem = clickedId ? visibleById.get(clickedId) ?? null : null;
    if (!clickedItem) return null;

    if (visibleSelected.length >= 2 && selectedSet.has(clickedItem.id)) {
      return {
        mode: "multi",
        items: visibleSelected,
        primaryItem: clickedItem,
        anchorItemId: clickedItem.id,
        preserveSelection: true,
      };
    }

    return {
      mode: "single",
      items: [clickedItem],
      primaryItem: clickedItem,
      anchorItemId: clickedItem.id,
      preserveSelection: false,
    };
  }

  // Keyboard invocation (`Shift+F10` / `ContextMenu`): prefer the focused row when present.
  const focusedItem = focusedId ? visibleById.get(focusedId) ?? null : null;
  if (focusedItem) {
    if (visibleSelected.length >= 2 && selectedSet.has(focusedItem.id)) {
      return {
        mode: "multi",
        items: visibleSelected,
        primaryItem: focusedItem,
        anchorItemId: focusedItem.id,
        preserveSelection: true,
      };
    }

    return {
      mode: "single",
      items: [focusedItem],
      primaryItem: focusedItem,
      anchorItemId: focusedItem.id,
      preserveSelection: false,
    };
  }

  if (visibleSelected.length >= 2) {
    const activeSelected =
      activeId && selectedSet.has(activeId) ? visibleById.get(activeId) ?? null : null;
    const anchorItem = activeSelected ?? visibleSelected[0];
    return {
      mode: "multi",
      items: visibleSelected,
      primaryItem: anchorItem,
      anchorItemId: anchorItem.id,
      preserveSelection: true,
    };
  }

  const singleTarget = (activeId ? visibleById.get(activeId) ?? null : null) ?? visibleItems[0];
  return {
    mode: "single",
    items: [singleTarget],
    primaryItem: singleTarget,
    anchorItemId: singleTarget.id,
    preserveSelection: false,
  };
}

// =============================================================================
// Privacy, Shield Screening & Redacted Menu Headers
// =============================================================================

export interface ContextMenuHeader {
  title: string;
  subtitle: string | null;
  sensitive: boolean;
  shieldLabel: string | null;
}

function truncateText(text: string, maxLen: number): string {
  const normalized = text.replace(/\s+/g, " ").trim();
  if (normalized.length <= maxLen) return normalized;
  return `${normalized.slice(0, Math.max(1, maxLen - 1)).trimEnd()}…`;
}

function firstNonEmptyLine(text: string | null | undefined): string {
  if (!text) return "";
  for (const line of text.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (trimmed) return trimmed;
  }
  return "";
}

function safeUrlHostname(raw: string | null | undefined): string | null {
  if (!raw) return null;
  try {
    const parsed = new URL(raw.trim());
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
    return parsed.hostname || null;
  } catch {
    return null;
  }
}

function redactUrlsInText(text: string): string {
  return text.replace(/https?:\/\/[^\s"'<>]+/gi, match => {
    const cleaned = match.replace(/[),.;!?]+$/, "");
    const suffix = match.slice(cleaned.length);
    const host = safeUrlHostname(cleaned);
    return `${host ?? "link"}${suffix}`;
  });
}

function getBlockingShieldFindings(item: PasteItemDto): ShieldFindingDto[] {
  return screenItemLocally(item, { spacesEnabled: false }).filter(
    finding => finding.severity === "block",
  );
}

/**
 * Returns `true` when a clip is sensitive for context-menu rendering:
 * structured OTP, expiring clip, or any Layer 1–5 blocking Shield finding.
 */
export function isClipSensitiveForContextMenu(item: PasteItemDto): boolean {
  if (item.otp_info || item.expires_at_ms) return true;
  return getBlockingShieldFindings(item).length > 0;
}

function getSafeSingleHeader(item: PasteItemDto): ContextMenuHeader {
  const blockFindings = getBlockingShieldFindings(item);

  // Layer 1: Structured OTP — NEVER expose raw code or preview_text
  if (item.otp_info) {
    const maskedCode = formatOtpDisplay(item.otp_info.code, true);
    const rawDigits = item.otp_info.code.replace(/\D/g, "");
    const rawService = item.otp_info.service_name?.trim() ?? "";
    const safeService =
      rawService &&
      (!rawDigits || !rawService.replace(/\D/g, "").includes(rawDigits)) &&
      !rawService.includes(item.otp_info.code.trim())
        ? truncateText(rawService, 24)
        : "";
    return {
      title: safeService ? `${safeService} · ${maskedCode}` : `Verification code · ${maskedCode}`,
      subtitle: "Verification code · Hidden",
      sensitive: true,
      shieldLabel: "Verification code",
    };
  }

  // Layer 1–5 sensitive clips — NEVER quote raw text, filenames, or OCR text
  if (item.expires_at_ms || blockFindings.length > 0) {
    const primary = blockFindings[0];
    if (primary?.rule_id === "SensitiveFileOrOcr") {
      if (item.primary_type === "Image") {
        return {
          title: "Protected screenshot",
          subtitle: "It may show private text",
          sensitive: true,
          shieldLabel: "Shielded",
        };
      }
      return {
        title: "Protected file",
        subtitle: "Name hidden",
        sensitive: true,
        shieldLabel: "Sensitive file",
      };
    }
    if (primary?.rule_id === "JwtOrBearer") {
      return {
        title: "Protected token",
        subtitle: primary.label,
        sensitive: true,
        shieldLabel: primary.label,
      };
    }
    if (primary?.rule_id === "SecretCredential") {
      return {
        title: "Protected credential",
        subtitle: primary.label,
        sensitive: true,
        shieldLabel: "Shielded",
      };
    }
    if (primary?.rule_id === "PasswordHeuristic") {
      return {
        title: "Protected password",
        subtitle: "Hidden because it looks private",
        sensitive: true,
        shieldLabel: primary.label,
      };
    }
    if (primary?.rule_id === "OtpCode" || item.expires_at_ms) {
      return {
        title: "Verification code · ••• •••",
        subtitle: "Deleted when it expires",
        sensitive: true,
        shieldLabel: "Verification code",
      };
    }
    return {
      title: "Protected clip",
      subtitle: "Hidden because it looks private",
      sensitive: true,
      shieldLabel: "Shielded",
    };
  }

  // Non-sensitive URL — hostname only (never query strings, hashes, or userinfo)
  if (item.primary_type === "Url") {
    const host = safeUrlHostname(item.preview_text);
    return {
      title: host ? truncateText(host, 40) : "Link",
      subtitle: "Link",
      sensitive: false,
      shieldLabel: null,
    };
  }

  // Non-sensitive Image — never expose raw OCR text in header
  if (item.primary_type === "Image") {
    const dims =
      item.image_width && item.image_height
        ? `${item.image_width} × ${item.image_height}`
        : null;
    const fmt = item.mime_type?.split("/")[1]?.toUpperCase();
    return {
      title: dims ? `Image · ${dims}` : "Image",
      subtitle: fmt ? `${fmt} image` : "Image clip",
      sensitive: false,
      shieldLabel: null,
    };
  }

  // Non-sensitive File (already cleared Layer 5 filename screening)
  if (item.primary_type === "File") {
    const rawName = item.file_name || item.file_entries[0]?.relative_path || "File";
    const baseName = rawName.split(/[\\/]/).pop() || "File";
    return {
      title: truncateText(baseName, 40),
      subtitle:
        item.file_entries.length > 1
          ? `${item.file_entries.length} files`
          : "File clip",
      sensitive: false,
      shieldLabel: null,
    };
  }

  // Color token
  if (item.primary_type === "Color" && item.color_info) {
    return {
      title: item.color_info.hex.toUpperCase(),
      subtitle: "Color",
      sensitive: false,
      shieldLabel: null,
    };
  }

  // Code snippet
  if (item.is_code_snippet) {
    const line = redactUrlsInText(firstNonEmptyLine(item.preview_text));
    return {
      title: line ? truncateText(line, 40) : "Code snippet",
      subtitle: item.code_language ? `${item.code_language} snippet` : "Code snippet",
      sensitive: false,
      shieldLabel: null,
    };
  }

  // Rich text
  if (hasRichFormatting(item)) {
    const line = redactUrlsInText(firstNonEmptyLine(item.preview_text));
    return {
      title: line ? truncateText(line, 40) : "Formatted text",
      subtitle: "Formatted text",
      sensitive: false,
      shieldLabel: null,
    };
  }

  // Plain text
  const line = redactUrlsInText(firstNonEmptyLine(item.preview_text));
  return {
    title: line ? truncateText(line, 40) : "Text clip",
    subtitle: item.source_app_name ? truncateText(item.source_app_name, 28) : "Text clip",
    sensitive: false,
    shieldLabel: null,
  };
}

/**
 * Produces a privacy-safe context menu header for single or multi-selected clips.
 * Never exposes raw OTP codes, credentials/JWTs/passwords, sensitive filenames,
 * raw OCR text, or URL query strings/hashes/userinfo.
 */
export function getSafeContextMenuHeader(items: readonly PasteItemDto[]): ContextMenuHeader {
  if (items.length === 0) {
    return {
      title: "Clip",
      subtitle: null,
      sensitive: false,
      shieldLabel: null,
    };
  }
  if (items.length === 1) {
    return getSafeSingleHeader(items[0]);
  }

  const sensitiveCount = items.filter(isClipSensitiveForContextMenu).length;
  const pinnedCount = items.filter(item => item.is_pinned).length;

  return {
    title: `${items.length} clips selected`,
    subtitle: pinnedCount > 0 ? `${pinnedCount} pinned` : "Batch actions",
    sensitive: sensitiveCount > 0,
    shieldLabel: sensitiveCount > 0 ? `${sensitiveCount} shielded` : null,
  };
}

/**
 * Produces a privacy-safe context menu header for a Team Inbox item.
 * Never exposes unrevealed `marked_sensitive` text/filenames, raw OCR, or URL query/hash/userinfo.
 */
export function getSafeTeamContextMenuHeader(
  item: TeamInboxItemDto,
  revealed: boolean,
): ContextMenuHeader {
  const sender = truncateText(item.sender_display_name || "Teammate", 26);

  if (item.marked_sensitive && !revealed) {
    return {
      title: "Private team item",
      subtitle: `From ${sender} · Hidden`,
      sensitive: true,
      shieldLabel: "Sensitive",
    };
  }

  if (item.primary_type === "Url") {
    const host = safeUrlHostname(item.preview_text);
    return {
      title: host ? truncateText(host, 40) : "Shared link",
      subtitle: `From ${sender}`,
      sensitive: item.marked_sensitive,
      shieldLabel: item.marked_sensitive ? "Sensitive" : null,
    };
  }

  if (item.primary_type === "Image") {
    const dims =
      item.image_width && item.image_height
        ? `${item.image_width} × ${item.image_height}`
        : null;
    return {
      title: dims ? `Shared image · ${dims}` : "Shared image",
      subtitle: `From ${sender}`,
      sensitive: item.marked_sensitive,
      shieldLabel: item.marked_sensitive ? "Sensitive" : null,
    };
  }

  if (item.primary_type === "File") {
    const rawName = item.file_name || item.file_entries?.[0]?.relative_path || "Shared file";
    const baseName = rawName.split(/[\\/]/).pop() || "Shared file";
    return {
      title: truncateText(baseName, 40),
      subtitle: `From ${sender}`,
      sensitive: item.marked_sensitive,
      shieldLabel: item.marked_sensitive ? "Sensitive" : null,
    };
  }

  if (item.primary_type === "Color" && item.color_info) {
    return {
      title: item.color_info.hex.toUpperCase(),
      subtitle: `From ${sender}`,
      sensitive: item.marked_sensitive,
      shieldLabel: item.marked_sensitive ? "Sensitive" : null,
    };
  }

  const line = redactUrlsInText(firstNonEmptyLine(item.preview_text));
  return {
    title: line ? truncateText(line, 40) : "Team clip",
    subtitle: `From ${sender}`,
    sensitive: item.marked_sensitive,
    shieldLabel: item.marked_sensitive ? "Sensitive" : null,
  };
}

// =============================================================================
// Declarative Menu Builder
// =============================================================================

export type ClipContextSurface = "main" | "quick-shelf" | "copied-stack" | "team-inbox";

export type ClipContextActionId =
  // Single OTP
  | "paste-otp"
  | "copy-otp"
  | "toggle-otp-mask"
  | "burn-otp"
  | "dismiss-otp"
  | "dismiss-otp-suppress"
  // Single non-OTP Copy / Paste
  | "copy"
  | "auto-paste"
  | "copy-plain"
  | "paste-plain"
  // Single type-specific smart actions
  | "open-link"
  | "copy-clean-url"
  | "copy-markdown-link"
  | "view-image"
  | "run-ocr"
  | "copy-ocr"
  | "keep-offline"
  | "open-file"
  | "download-file"
  | "copy-color-hex"
  | "copy-color-rgb"
  | "copy-color-oklch"
  | "copy-json-pretty"
  | "copy-json-minify"
  | "toggle-jwt-decode"
  | "copy-jwt-claims"
  | "copy-code-fence"
  | "open-entity-action"
  | "toggle-plain-diff"
  | "edit-text"
  // Single organize & workflow
  | "toggle-pin"
  | "toggle-paste-stack"
  | "move-space-work"
  | "move-space-personal"
  | "bridge-space-once"
  | "quick-look"
  | "open-in-main"
  | "delivery-proof"
  | "toggle-select"
  | "team-dispatch"
  // Single destructive
  | "remove"
  // Multi-selection batch actions
  | "load-paste-stack"
  | "paste-sequential"
  | "batch-pin"
  | "batch-unpin"
  | "batch-move-work"
  | "batch-move-personal"
  | "batch-team-dispatch"
  | "clear-selection"
  | "batch-remove";

export type TeamContextActionId =
  | "team-copy"
  | "team-save"
  | "team-toggle-reveal"
  | "team-dismiss";

export type ClipContextIconName =
  | "copy"
  | "paste"
  | "plain-text"
  | "external-link"
  | "link"
  | "image"
  | "ocr"
  | "download"
  | "offline"
  | "file"
  | "palette"
  | "code"
  | "key"
  | "edit"
  | "pin"
  | "stack"
  | "work-space"
  | "personal-space"
  | "bridge"
  | "eye"
  | "eye-off"
  | "maximize"
  | "shield"
  | "shield-warning"
  | "shield-keyhole"
  | "check"
  | "select"
  | "team"
  | "send"
  | "clear"
  | "trash"
  | "burn"
  | "bell-off"
  | "mail"
  | "phone"
  | "track"
  | "inbox"
  | "sparkles"
  | "diff";

export interface ContextMenuEntryMeta {
  copyValue?: string;
  actionUrl?: string;
  entityKind?: DetectedEntityDto["kind"];
  targetSpace?: SpaceId;
}

export interface ContextMenuEntry<TAction extends string = ClipContextActionId> {
  id: TAction;
  /** Optional unique render key when multiple entries share an action id (e.g., entity actions). */
  key?: string;
  label: string;
  icon: ClipContextIconName;
  shortcut?: string;
  danger?: boolean;
  disabled?: boolean;
  /** Non-rendered execution payload (never displayed in menu text or aria-label). */
  meta?: ContextMenuEntryMeta;
}

export interface ContextMenuSection<TAction extends string = ClipContextActionId> {
  id: string;
  label?: string;
  entries: ContextMenuEntry<TAction>[];
}

export interface ClipContextCapabilities {
  nativeClipboard?: boolean;
  canAutoPaste?: boolean;
  canToggleOtpMask?: boolean;
  otpMasked?: boolean;
  canImageViewer?: boolean;
  canOcr?: boolean;
  canKeepOffline?: boolean;
  canOpenFile?: boolean;
  canDownloadFile?: boolean;
  canToggleJwtDecode?: boolean;
  jwtDecoded?: boolean;
  canTogglePlainDiff?: boolean;
  richPlainView?: boolean;
  canEdit?: boolean;
  canPasteStack?: boolean;
  inPasteStack?: boolean;
  canSequentialPaste?: boolean;
  spacesEnabled?: boolean;
  workSafe?: boolean;
  canQuickLook?: boolean;
  canOpenInMain?: boolean;
  canDeliveryProof?: boolean;
  canSelectToggle?: boolean;
  isSelected?: boolean;
  canTeamDispatch?: boolean;
  canClearSelection?: boolean;
  canOpenActionUrl?: boolean;
  isMac?: boolean;
}

export interface BuildClipContextMenuParams {
  mode: "single" | "multi";
  items: readonly PasteItemDto[];
  primaryItem: PasteItemDto | null;
  surface: ClipContextSurface;
  capabilities: ClipContextCapabilities;
}

const EDITABLE_PRIMARY_TYPES = new Set(["Text", "Html", "Rtf", "Url"]);
const RAW_JWT_RE = /^eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}$/;

function copyLabelForClip(item: PasteItemDto): string {
  if (item.primary_type === "Image") return "Copy image";
  if (item.primary_type === "File") return "Copy file";
  if (item.primary_type === "Url") return "Copy link";
  if (item.primary_type === "Color") return "Copy color";
  if (item.is_code_snippet) return "Copy code";
  return "Copy";
}

function decodeJwtForClip(item: PasteItemDto) {
  if (item.otp_info) return null;
  const jwtEntity = (item.detected_entities ?? []).find(entity => entity.kind === "jwt");
  if (jwtEntity) {
    const parsed = parseJwtEntity(jwtEntity);
    if (parsed) return parsed;
  }
  const trimmed = item.preview_text.trim();
  if (RAW_JWT_RE.test(trimmed)) {
    return parseJwtEntity({
      kind: "jwt",
      value: trimmed,
      label: "JWT",
      action_url: null,
      metadata: null,
    });
  }
  return null;
}

function entityActionLabelAndIcon(kind: DetectedEntityDto["kind"]): {
  label: string;
  icon: ClipContextIconName;
} {
  switch (kind) {
    case "email":
      return { label: "Compose email", icon: "mail" };
    case "phone":
      return { label: "Call phone number", icon: "phone" };
    case "tracking_number":
      return { label: "Track package", icon: "track" };
    default:
      return { label: "Open detected link", icon: "external-link" };
  }
}

function buildSingleOtpSections(
  item: PasteItemDto,
  capabilities: ClipContextCapabilities,
): ContextMenuSection<ClipContextActionId>[] {
  const primaryEntries: ContextMenuEntry<ClipContextActionId>[] = [];
  if (capabilities.nativeClipboard) {
    primaryEntries.push({
      id: "paste-otp",
      label: "Paste code",
      icon: "paste",
    });
  }
  primaryEntries.push({
    id: "copy-otp",
    label: "Copy code",
    icon: "copy",
  });
  if (capabilities.canToggleOtpMask) {
    const masked = capabilities.otpMasked ?? true;
    primaryEntries.push({
      id: "toggle-otp-mask",
      label: masked ? "Show code" : "Hide code",
      icon: masked ? "eye" : "eye-off",
    });
  }

  const cleanupEntries: ContextMenuEntry<ClipContextActionId>[] = [
    codeCanBeDeleted(item)
      ? {
          id: "burn-otp",
          label: "Delete code on all devices",
          icon: "burn",
          danger: true,
        }
      : {
          id: "remove",
          label: item.is_pinned ? "Delete pinned…" : "Delete",
          icon: "trash",
          danger: true,
        },
    {
      id: "dismiss-otp",
      label: "Not a code",
      icon: "clear",
    },
    {
      id: "dismiss-otp-suppress",
      label: "Stop detecting codes from this sender",
      icon: "bell-off",
    },
  ];

  return [
    { id: "otp-actions", label: "Verification code", entries: primaryEntries },
    { id: "otp-cleanup", label: "This code", entries: cleanupEntries },
  ];
}

function buildMultiClipSections(
  items: readonly PasteItemDto[],
  capabilities: ClipContextCapabilities,
): ContextMenuSection<ClipContextActionId>[] {
  const count = items.length;
  const sections: ContextMenuSection<ClipContextActionId>[] = [];

  const pasteEntries: ContextMenuEntry<ClipContextActionId>[] = [];
  if (capabilities.canPasteStack) {
    pasteEntries.push({
      id: "load-paste-stack",
      label: `Add ${count} to paste queue`,
      icon: "stack",
    });
  }
  if (capabilities.canSequentialPaste && capabilities.canAutoPaste) {
    pasteEntries.push({
      id: "paste-sequential",
      label: `Paste the first of ${count}, queue the rest`,
      icon: "paste",
    });
  }
  if (pasteEntries.length > 0) {
    sections.push({ id: "batch-paste", label: "Paste actions", entries: pasteEntries });
  }

  const organizeEntries: ContextMenuEntry<ClipContextActionId>[] = [];
  const allPinned = items.every(item => item.is_pinned);
  organizeEntries.push(
    allPinned
      ? { id: "batch-unpin", label: `Unpin ${count} clips`, icon: "pin" }
      : { id: "batch-pin", label: `Pin ${count} clips`, icon: "pin" },
  );

  if (capabilities.spacesEnabled) {
    const hasNonWork = items.some(item => resolveClipSpace(item) !== "work");
    const hasNonPersonal = items.some(item => resolveClipSpace(item) !== "personal");
    if (hasNonWork) {
      organizeEntries.push({
        id: "batch-move-work",
        label: `Move ${count} to Work`,
        icon: "work-space",
        meta: { targetSpace: "work" },
      });
    }
    if (!capabilities.workSafe && hasNonPersonal) {
      organizeEntries.push({
        id: "batch-move-personal",
        label: `Move ${count} to Personal`,
        icon: "personal-space",
        meta: { targetSpace: "personal" },
      });
    }
  }

  if (capabilities.canTeamDispatch) {
    organizeEntries.push({
      id: "batch-team-dispatch",
      label: `Send ${count} to team…`,
      icon: "send",
    });
  }

  if (capabilities.canClearSelection) {
    organizeEntries.push({
      id: "clear-selection",
      label: "Clear selection",
      icon: "clear",
    });
  }

  sections.push({ id: "batch-organize", label: "Organize", entries: organizeEntries });

  sections.push({
    id: "batch-danger",
    label: "Delete",
    entries: [
      {
        id: "batch-remove",
        label: `Delete ${count} clips…`,
        icon: "trash",
        danger: true,
      },
    ],
  });

  return sections;
}

/**
 * Builds declarative context menu sections containing ONLY working commands supported
 * by the active surface capabilities and selected clip type(s).
 */
export function buildClipContextMenuSections({
  mode,
  items,
  primaryItem,
  surface,
  capabilities,
}: BuildClipContextMenuParams): ContextMenuSection<ClipContextActionId>[] {
  if (mode === "multi") {
    if (items.length === 0) return [];
    return buildMultiClipSections(items, capabilities);
  }

  const item = primaryItem ?? items[0] ?? null;
  if (!item) return [];

  // Single OTP uses dedicated ephemeral 2FA command set.
  if (item.otp_info) {
    return buildSingleOtpSections(item, capabilities);
  }

  const isMac = capabilities.isMac ?? isMacPlatform();
  const isOverlay = surface === "quick-shelf" || surface === "copied-stack";
  const sensitive = isClipSensitiveForContextMenu(item);
  const rich = hasRichFormatting(item);
  const sections: ContextMenuSection<ClipContextActionId>[] = [];

  // 1. Copy / Paste section
  const clipboardEntries: ContextMenuEntry<ClipContextActionId>[] = [
    {
      id: "copy",
      label: copyLabelForClip(item),
      icon: "copy",
      shortcut: isOverlay ? undefined : "↵",
    },
  ];

  if (capabilities.canAutoPaste) {
    clipboardEntries.push({
      id: "auto-paste",
      label: "Paste",
      icon: "paste",
      shortcut: isOverlay ? "↵" : undefined,
    });
  }

  if (rich || item.is_code_snippet || item.primary_type === "Url") {
    clipboardEntries.push({
      id: "copy-plain",
      label: "Copy as plain text",
      icon: "plain-text",
      shortcut: isOverlay ? undefined : "⇧↵",
    });
  }

  if (capabilities.canAutoPaste && (rich || item.is_code_snippet)) {
    clipboardEntries.push({
      id: "paste-plain",
      label: "Paste as plain text",
      icon: "paste",
      shortcut: isOverlay ? "⇧↵" : undefined,
    });
  }

  sections.push({
    id: "clipboard",
    label: "Copy and paste",
    entries: clipboardEntries,
  });

  // 2. Type-specific smart actions
  const smartEntries: ContextMenuEntry<ClipContextActionId>[] = [];

  if (item.primary_type === "Url") {
    const cleanUrl = stripTrackingParams(item.preview_text);
    const linkTarget = cleanUrl.changed ? cleanUrl.cleanUrl : item.preview_text.trim();
    const mdTitle =
      item.url_title && !/https?:\/\//i.test(item.url_title)
        ? item.url_title.trim()
        : cleanUrl.hostname || "Link";

    smartEntries.push({
      id: "open-link",
      label: "Open link",
      icon: "external-link",
    });
    if (cleanUrl.changed) {
      smartEntries.push({
        id: "copy-clean-url",
        label: "Copy clean link",
        icon: "sparkles",
        meta: { copyValue: cleanUrl.cleanUrl },
      });
    }
    smartEntries.push({
      id: "copy-markdown-link",
      label: "Copy as Markdown link",
      icon: "link",
      meta: { copyValue: `[${mdTitle}](${linkTarget})` },
    });
  }

  if (item.primary_type === "Image") {
    if (capabilities.canImageViewer) {
      smartEntries.push({
        id: "view-image",
        label: "View full size",
        icon: "image",
      });
    }
    if (capabilities.canOcr && !item.ocr_text) {
      smartEntries.push({
        id: "run-ocr",
        label: "Extract text",
        icon: "ocr",
      });
    }
    if (item.ocr_text) {
      smartEntries.push({
        id: "copy-ocr",
        label: "Copy extracted text",
        icon: "plain-text",
      });
    }
    if (capabilities.canKeepOffline && !item.kept_offline) {
      smartEntries.push({
        id: "keep-offline",
        label: "Keep offline",
        icon: "offline",
      });
    }
  }

  if (item.primary_type === "File") {
    if (capabilities.canOpenFile) {
      smartEntries.push({
        id: "open-file",
        label: "Open file",
        icon: "file",
      });
    }
    if (capabilities.canDownloadFile) {
      smartEntries.push({
        id: "download-file",
        label: item.blob_cached_locally ? "Save copy…" : "Download file…",
        icon: "download",
      });
    }
    if (capabilities.canKeepOffline && !item.kept_offline) {
      smartEntries.push({
        id: "keep-offline",
        label: "Keep offline",
        icon: "offline",
      });
    }
  }

  if (item.color_info) {
    const colorModes = formatColorModes(item.color_info);
    smartEntries.push(
      {
        id: "copy-color-hex",
        label: "Copy HEX",
        icon: "palette",
        meta: { copyValue: colorModes.hex },
      },
      {
        id: "copy-color-rgb",
        label: "Copy RGB",
        icon: "palette",
        meta: { copyValue: colorModes.rgb },
      },
      {
        id: "copy-color-oklch",
        label: "Copy OKLCH",
        icon: "palette",
        meta: { copyValue: colorModes.oklch },
      },
    );
  }

  const jsonInfo = inspectJsonText(item.preview_text);
  if (jsonInfo) {
    smartEntries.push(
      {
        id: "copy-json-pretty",
        label: "Copy formatted JSON",
        icon: "code",
        meta: { copyValue: jsonInfo.formatted },
      },
      {
        id: "copy-json-minify",
        label: "Copy compact JSON",
        icon: "code",
        meta: { copyValue: jsonInfo.minified },
      },
    );
  }

  const jwtInfo = decodeJwtForClip(item);
  if (jwtInfo) {
    if (capabilities.canToggleJwtDecode) {
      smartEntries.push({
        id: "toggle-jwt-decode",
        label: capabilities.jwtDecoded ? "Hide token contents" : "Read token",
        icon: "key",
      });
    }
    smartEntries.push({
      id: "copy-jwt-claims",
      label: "Copy token contents",
      icon: "key",
      meta: {
        copyValue: JSON.stringify(jwtInfo.claims ?? jwtInfo.header ?? {}, null, 2),
      },
    });
  }

  if (item.is_code_snippet) {
    const lang = (item.code_language || "").trim().toLowerCase();
    smartEntries.push({
      id: "copy-code-fence",
      label: "Copy as Markdown code block",
      icon: "code",
      meta: { copyValue: `\`\`\`${lang}\n${item.preview_text}\n\`\`\`` },
    });
  }

  if (!sensitive && capabilities.canOpenActionUrl !== false) {
    const chips = contextualActionsFor(item).filter(
      chip => !(item.primary_type === "Url" && chip.kind === "url"),
    );
    for (const chip of chips) {
      const { label, icon } = entityActionLabelAndIcon(chip.kind);
      smartEntries.push({
        id: "open-entity-action",
        key: `open-entity-action:${chip.key}`,
        label,
        icon,
        meta: {
          actionUrl: chip.actionUrl,
          entityKind: chip.kind,
        },
      });
    }
  }

  if (rich && capabilities.canTogglePlainDiff) {
    smartEntries.push({
      id: "toggle-plain-diff",
      label: capabilities.richPlainView ? "Show formatted view" : "Show plain text",
      icon: "diff",
    });
  }

  if (capabilities.canEdit && EDITABLE_PRIMARY_TYPES.has(item.primary_type)) {
    smartEntries.push({
      id: "edit-text",
      label: "Edit text",
      icon: "edit",
    });
  }

  if (smartEntries.length > 0) {
    sections.push({
      id: "smart",
      label: "Smart actions",
      entries: smartEntries,
    });
  }

  // 3. Organize & workflow
  const organizeEntries: ContextMenuEntry<ClipContextActionId>[] = [
    {
      id: "toggle-pin",
      label: item.is_pinned ? "Unpin" : "Pin",
      icon: "pin",
      shortcut: isOverlay ? (isMac ? "⌘P" : "Ctrl+P") : "P",
    },
  ];

  if (capabilities.canPasteStack) {
    organizeEntries.push({
      id: "toggle-paste-stack",
      label: capabilities.inPasteStack ? "Remove from paste queue" : "Add to paste queue",
      icon: "stack",
      shortcut: isOverlay ? (isMac ? "⌘E" : "Ctrl+E") : undefined,
    });
  }

  if (capabilities.spacesEnabled) {
    const currentSpace = resolveClipSpace(item);
    if (currentSpace !== "work") {
      organizeEntries.push({
        id: "move-space-work",
        label: "Move to Work",
        icon: "work-space",
        meta: { targetSpace: "work" },
      });
    }
    if (!capabilities.workSafe && currentSpace !== "personal") {
      organizeEntries.push({
        id: "move-space-personal",
        label: "Move to Personal",
        icon: "personal-space",
        meta: { targetSpace: "personal" },
      });
    }
    if (!capabilities.workSafe) {
      const bridgeTarget: SpaceId = currentSpace === "work" ? "personal" : "work";
      organizeEntries.push({
        id: "bridge-space-once",
        label:
          bridgeTarget === "work"
            ? "Share once for 15 min"
            : "Bridge to Personal (15m)",
        icon: "bridge",
        meta: { targetSpace: bridgeTarget },
      });
    }
  }

  if (capabilities.canQuickLook) {
    organizeEntries.push({
      id: "quick-look",
      label: "Preview",
      icon: "eye",
      shortcut: isOverlay ? "Space" : undefined,
    });
  }

  if (capabilities.canOpenInMain) {
    organizeEntries.push({
      id: "open-in-main",
      label: "Open in main window",
      icon: "maximize",
      shortcut: isOverlay ? (isMac ? "⌘O" : "Ctrl+O") : undefined,
    });
  }

  if (capabilities.canDeliveryProof) {
    organizeEntries.push({
      id: "delivery-proof",
      label: "Delivery details",
      icon: "shield",
    });
  }

  if (capabilities.canSelectToggle) {
    organizeEntries.push({
      id: "toggle-select",
      label: capabilities.isSelected ? "Deselect clip" : "Select clip",
      icon: "select",
      shortcut: isOverlay ? undefined : "X",
    });
  }

  if (capabilities.canTeamDispatch) {
    organizeEntries.push({
      id: "team-dispatch",
      label: "Send to team…",
      icon: "send",
    });
  }

  sections.push({
    id: "organize",
    label: "Organize",
    entries: organizeEntries,
  });

  // 4. Destructive
  sections.push({
    id: "danger",
    label: "Delete",
    entries: [
      {
        id: "remove",
        label: item.is_pinned ? "Delete pinned…" : "Delete",
        icon: "trash",
        shortcut: isMac ? "⌘⌫" : "Del",
        danger: true,
      },
    ],
  });

  return sections;
}

/**
 * Menu for one Team Inbox item. The inbox holds a short summary, so an image has no
 * copy action and text cut short offers to save and copy the whole clip instead.
 */
export function buildTeamInboxContextMenuSections(
  item: TeamInboxItemDto,
  options: { revealed: boolean; saveDestination?: string },
): ContextMenuSection<TeamContextActionId>[] {
  const primaryEntries: ContextMenuEntry<TeamContextActionId>[] = [];
  const concealed = item.marked_sensitive && !options.revealed;

  if (!concealed && item.primary_type === "File") {
    const trimmedFileName = item.file_name?.trim() ?? "";
    if (trimmedFileName.length > 0) {
      primaryEntries.push({
        id: "team-copy",
        label: teamCopyLabel(item),
        icon: "copy",
        meta: { copyValue: trimmedFileName },
      });
    }
  } else if (!concealed && item.primary_type !== "Image") {
    if (item.preview_text.trim().length > 0) {
      primaryEntries.push({
        id: "team-copy",
        label: teamCopyLabel(item, options.saveDestination),
        icon: "copy",
        meta: teamTextIsCut(item) ? undefined : { copyValue: item.preview_text },
      });
    }
  }

  primaryEntries.push({
    id: "team-save",
    label: item.promoted_paste_id ? teamSavedLabel(item, Boolean(options.saveDestination)) :
      options.saveDestination ? `Save to ${options.saveDestination}` : "Save to My Clips",
    icon: item.promoted_paste_id ? "check" : "inbox",
    disabled: concealed || Boolean(item.promoted_paste_id),
  });

  if (item.marked_sensitive) {
    primaryEntries.push({
      id: "team-toggle-reveal",
      label: options.revealed ? "Hide sensitive preview" : "Reveal sensitive preview",
      icon: options.revealed ? "eye-off" : "eye",
    });
  }

  return [
    {
      id: "team-actions",
      label: "Team Inbox actions",
      entries: primaryEntries,
    },
    {
      id: "team-danger",
      label: "Dismiss",
      entries: [
        {
          id: "team-dismiss",
          label: "Dismiss from Team Inbox",
          icon: "trash",
          danger: true,
        },
      ],
    },
  ];
}

// =============================================================================
// Viewport-Clamped Edge Placement Math
// =============================================================================

export type ClipContextMenuAnchor =
  | { kind: "point"; x: number; y: number }
  | {
      kind: "rect";
      left: number;
      top: number;
      right: number;
      bottom: number;
      width?: number;
      height?: number;
    };

export interface ContextMenuSize {
  width: number;
  height: number;
}

export interface ContextMenuViewport {
  width: number;
  height: number;
}

export interface ContextMenuPosition {
  left: number;
  top: number;
  maxHeight: number;
  placementX: "right" | "left";
  placementY: "bottom" | "top";
}

export function anchorFromPointer(x: number, y: number): ClipContextMenuAnchor {
  return { kind: "point", x, y };
}

export function anchorFromElementRect(rect: {
  left: number;
  top: number;
  right: number;
  bottom: number;
  width?: number;
  height?: number;
}): ClipContextMenuAnchor {
  return {
    kind: "rect",
    left: rect.left,
    top: rect.top,
    right: rect.right,
    bottom: rect.bottom,
    width: rect.width ?? rect.right - rect.left,
    height: rect.height ?? rect.bottom - rect.top,
  };
}

/**
 * Computes fixed viewport coordinates and `maxHeight` for a floating context menu,
 * flipping horizontally/vertically near edges and clamping safely inside compact
 * overlay windows (256px QuickShelf / 426px CopiedStack) as well as main windows.
 */
export function computeContextMenuPosition(params: {
  anchor: ClipContextMenuAnchor;
  menu: ContextMenuSize;
  viewport: ContextMenuViewport;
  padding?: number;
  gap?: number;
}): ContextMenuPosition {
  const { anchor, menu, viewport } = params;
  const safeViewportW = Math.max(0, viewport.width);
  const safeViewportH = Math.max(0, viewport.height);
  const requestedPad = params.padding ?? 8;
  const pad = Math.max(
    0,
    Math.min(requestedPad, Math.floor(Math.min(safeViewportW, safeViewportH) / 4)),
  );
  const gap = params.gap ?? (anchor.kind === "rect" ? 4 : 0);

  const maxWidth = Math.max(0, safeViewportW - pad * 2);
  const maxHeight = Math.max(0, safeViewportH - pad * 2);
  const effectiveW = Math.min(Math.max(0, menu.width), maxWidth);
  const effectiveH = Math.min(Math.max(0, menu.height), maxHeight);

  let left: number;
  let placementX: "right" | "left";

  if (anchor.kind === "point") {
    const rightStart = anchor.x + gap;
    const spaceRight = safeViewportW - pad - rightStart;
    const spaceLeft = anchor.x - gap - pad;
    if (spaceRight >= effectiveW || spaceRight >= spaceLeft) {
      left = rightStart;
      placementX = "right";
    } else {
      left = anchor.x - gap - effectiveW;
      placementX = "left";
    }
  } else {
    const spaceFromLeft = safeViewportW - pad - anchor.left;
    const spaceFromRight = anchor.right - pad;
    if (spaceFromLeft >= effectiveW || spaceFromLeft >= spaceFromRight) {
      left = anchor.left;
      placementX = "right";
    } else {
      left = anchor.right - effectiveW;
      placementX = "left";
    }
  }

  let top: number;
  let placementY: "bottom" | "top";

  if (anchor.kind === "point") {
    const belowStart = anchor.y + gap;
    const spaceBelow = safeViewportH - pad - belowStart;
    const spaceAbove = anchor.y - gap - pad;
    if (spaceBelow >= effectiveH || spaceBelow >= spaceAbove) {
      top = belowStart;
      placementY = "bottom";
    } else {
      top = anchor.y - gap - effectiveH;
      placementY = "top";
    }
  } else {
    const belowStart = anchor.bottom + gap;
    const spaceBelow = safeViewportH - pad - belowStart;
    const spaceAbove = anchor.top - gap - pad;
    if (spaceBelow >= effectiveH || spaceBelow >= spaceAbove) {
      top = belowStart;
      placementY = "bottom";
    } else {
      top = anchor.top - gap - effectiveH;
      placementY = "top";
    }
  }

  const maxLeft = Math.max(pad, safeViewportW - pad - effectiveW);
  const maxTop = Math.max(pad, safeViewportH - pad - effectiveH);

  return {
    left: Math.round(Math.max(pad, Math.min(maxLeft, left))),
    top: Math.round(Math.max(pad, Math.min(maxTop, top))),
    maxHeight: Math.round(maxHeight),
    placementX,
    placementY,
  };
}

// =============================================================================
// Keyboard Navigation Math
// =============================================================================

export type MenuNavigationMove = "next" | "prev" | "first" | "last";

/**
 * Computes the next focusable menu item index, wrapping at ends and skipping
 * any disabled entries. Returns `-1` when no enabled entry exists.
 */
export function findNextEnabledMenuIndex(
  entries: readonly Pick<ContextMenuEntry<string>, "disabled">[],
  currentIndex: number,
  move: MenuNavigationMove,
): number {
  const len = entries.length;
  if (len === 0) return -1;

  if (move === "first") {
    for (let i = 0; i < len; i += 1) {
      if (!entries[i].disabled) return i;
    }
    return -1;
  }

  if (move === "last") {
    for (let i = len - 1; i >= 0; i -= 1) {
      if (!entries[i].disabled) return i;
    }
    return -1;
  }

  if (move === "next") {
    if (currentIndex < 0 || currentIndex >= len) {
      return findNextEnabledMenuIndex(entries, 0, "first");
    }
    for (let step = 1; step <= len; step += 1) {
      const idx = (currentIndex + step) % len;
      if (!entries[idx].disabled) return idx;
    }
    return -1;
  }

  // move === "prev"
  if (currentIndex < 0 || currentIndex >= len) {
    return findNextEnabledMenuIndex(entries, 0, "last");
  }
  for (let step = 1; step <= len; step += 1) {
    const idx = (currentIndex - step + len) % len;
    if (!entries[idx].disabled) return idx;
  }
  return -1;
}

/**
 * Computes the minimal nearest-edge `scrollTop` required to keep a focused menu item
 * fully inside its scrollable menu container. Returns `containerScrollTop` unchanged when
 * the item is already fully visible.
 */
export function computeScrollTopForItem(params: {
  containerScrollTop: number;
  containerClientHeight: number;
  itemOffsetTop: number;
  itemOffsetHeight: number;
  padding?: number;
}): number {
  const { containerScrollTop, containerClientHeight, itemOffsetTop, itemOffsetHeight } = params;
  const safeScrollTop = Number.isFinite(containerScrollTop) ? Math.max(0, containerScrollTop) : 0;
  if (
    !Number.isFinite(containerClientHeight) ||
    !Number.isFinite(itemOffsetTop) ||
    !Number.isFinite(itemOffsetHeight) ||
    containerClientHeight <= 0 ||
    itemOffsetHeight <= 0
  ) {
    return safeScrollTop;
  }

  const rawPadding = params.padding ?? 0;
  const maxSafePadding = Math.max(0, Math.floor((containerClientHeight - itemOffsetHeight) / 2));
  const pad = Number.isFinite(rawPadding)
    ? Math.max(0, Math.min(rawPadding, maxSafePadding))
    : 0;

  const itemTop = Math.max(0, itemOffsetTop);
  const itemBottom = itemTop + itemOffsetHeight;
  const viewTop = safeScrollTop + pad;
  const viewBottom = safeScrollTop + containerClientHeight - pad;

  if (itemTop >= viewTop && itemBottom <= viewBottom) {
    return safeScrollTop;
  }

  if (itemOffsetHeight >= containerClientHeight || itemTop < viewTop) {
    return Math.max(0, itemTop - pad);
  }

  return Math.max(0, itemBottom + pad - containerClientHeight);
}
