import {
  CodeIcon,
  DocumentTextIcon,
  FolderIcon,
  GlobeIcon,
  ImageIcon,
  ShieldKeyholeIcon,
  type SolarIconComponent,
} from "./icons";
import type {
  DetectedEntityDto,
  OtpChannel,
  OtpConfigDto,
  PasteItemDto,
  SmartLens,
} from "./types";

export interface SmartViewDef {
  id: SmartLens;
  name: string;
  shortName: string;
  description: string;
  emptyHint: string;
  tint: string;
  Icon: SolarIconComponent;
}

export const SMART_VIEWS: readonly SmartViewDef[] = [
  {
    id: "codes",
    name: "Codes (OTP)",
    shortName: "Codes",
    description: "Ephemeral verification codes synced across your Circle.",
    emptyHint: "Verification codes captured from SMS, notifications, email, or clipboard appear here and expire automatically.",
    tint: "otp",
    Icon: ShieldKeyholeIcon,
  },
  {
    id: "notes",
    name: "Notes & Docs",
    shortName: "Notes",
    description: "Plain text and formatted notes with instant Formatted / Plain switching.",
    emptyHint: "Plain text, rich text, and formatted documents will appear here as soon as you copy one.",
    tint: "text",
    Icon: DocumentTextIcon,
  },
  {
    id: "web_contacts",
    name: "Web & Contacts",
    shortName: "Web",
    description: "Links, email addresses, phone numbers, and package tracking numbers.",
    emptyHint: "Copied URLs, emails, phone numbers, and parcel tracking numbers will appear here with 1-click actions.",
    tint: "url",
    Icon: GlobeIcon,
  },
  {
    id: "dev_design",
    name: "Dev & Design",
    shortName: "Dev",
    description: "Code snippets, JSON, JWTs, UUIDs, and color tokens.",
    emptyHint: "Code snippets, JSON payloads, JWT tokens, UUIDs, and design colors will appear here.",
    tint: "code",
    Icon: CodeIcon,
  },
  {
    id: "media",
    name: "Media",
    shortName: "Media",
    description: "Images with local OCR text extraction and QR inspection.",
    emptyHint: "Copied screenshots and images will appear here with instant OCR and full-resolution preview.",
    tint: "image",
    Icon: ImageIcon,
  },
  {
    id: "files",
    name: "Files",
    shortName: "Files",
    description: "On-demand and cached files & folders.",
    emptyHint: "Copied files and folders appear here ready for lazy on-demand paste or offline caching.",
    tint: "file",
    Icon: FolderIcon,
  },
] as const;

export const SMART_VIEW_MAP: Record<SmartLens, SmartViewDef> = Object.fromEntries(
  SMART_VIEWS.map(view => [view.id, view]),
) as Record<SmartLens, SmartViewDef>;

export const DEFAULT_OTP_CONFIG: OtpConfigDto = {
  enabled: true,
  auto_copy_incoming: true,
  auto_clear_clipboard_on_expiry: true,
  burn_after_paste: false,
  mask_by_default: false,
  default_ttl_secs: 300,
  dedup_window_secs: 90,
  suppressed_senders: [],
  suppressed_apps: [],
  allowlist_senders: [],
  custom_rules: [],
};

/** Resolves a clip's UniSync Smart Lens using backend classification with deterministic fallback. */
export function smartLensOf(item: PasteItemDto): SmartLens {
  if (item.smart_lens && item.smart_lens in SMART_VIEW_MAP) {
    return item.smart_lens;
  }
  if (item.otp_info) return "codes";
  if (item.primary_type === "Image") return "media";
  if (item.primary_type === "File") return "files";
  if (item.primary_type === "Color" || item.is_code_snippet) return "dev_design";
  const entities = item.detected_entities ?? [];
  if (entities.some(e => e.kind === "json" || e.kind === "jwt" || e.kind === "uuid")) {
    return "dev_design";
  }
  if (
    item.primary_type === "Url" ||
    entities.some(e => e.kind === "email" || e.kind === "phone" || e.kind === "tracking_number")
  ) {
    return "web_contacts";
  }
  return "notes";
}

export function otpChannelLabel(channel: OtpChannel): string {
  switch (channel) {
    case "sms":
      return "SMS";
    case "email":
      return "Email";
    case "notification":
      return "Notification";
    case "imap":
      return "IMAP";
    case "clipboard":
      return "Clipboard";
    case "shortcut":
      return "Shortcut";
  }
}

/** Formats an OTP code cleanly (grouped digits for readability) or screen-share-safe dots when masked. */
export function formatOtpDisplay(code: string, masked: boolean): string {
  const clean = code.trim();
  if (!clean) return masked ? "••• •••" : "";
  if (masked) {
    if (/^\d{6}$/.test(clean) || /^\d{3}[-\s]\d{3}$/.test(clean)) {
      return "••• •••";
    }
    if (/^\d{8}$/.test(clean) || /^\d{4}[-\s]\d{4}$/.test(clean)) {
      return "•••• ••••";
    }
    const len = Math.max(4, Math.min(10, clean.replace(/[\s-]/g, "").length));
    const mid = Math.ceil(len / 2);
    return "•".repeat(mid) + " " + "•".repeat(len - mid);
  }
  if (/^\d{6}$/.test(clean)) {
    return `${clean.slice(0, 3)} ${clean.slice(3)}`;
  }
  if (/^\d{8}$/.test(clean)) {
    return `${clean.slice(0, 4)} ${clean.slice(4)}`;
  }
  return clean;
}

/** One-line title for a verification-code clip. Every surface uses this so masking is applied once. */
export function otpTitle(item: Pick<PasteItemDto, "otp_info">, masked: boolean): string {
  const otp = item.otp_info;
  if (!otp) return "";
  return `${otp.service_name || otp.domain_hint || "Verification code"} · ${formatOtpDisplay(otp.code, masked)}`;
}

export interface OtpCountdownState {
  remainingSecs: number;
  label: string;
  shortLabel: string;
  progress: number;
  expired: boolean;
  urgent: boolean;
}

/**
 * Whether deleting the code removes the clip. Copied text that holds a code stays in the history and
 * only its badge expires, so it has no expiry of its own and is removed like any other clip.
 */
export function codeCanBeDeleted(item: { otp_info?: unknown; expires_at_ms?: number | null }): boolean {
  return Boolean(item.otp_info) && item.expires_at_ms != null;
}

/** Computes live countdown text and progress fraction (`0..1`) for an ephemeral OTP. */
export function computeOtpCountdown(
  expiresAtMs: number | null | undefined,
  nowMs: number,
  createdAtMs?: number | null,
  fallbackTtlSecs = 300,
): OtpCountdownState {
  if (!expiresAtMs || !Number.isFinite(expiresAtMs)) {
    return {
      remainingSecs: 0,
      label: "Active",
      shortLabel: "Active",
      progress: 1,
      expired: false,
      urgent: false,
    };
  }
  const remainingMs = Math.max(0, expiresAtMs - nowMs);
  const remainingSecs = Math.ceil(remainingMs / 1000);
  const totalMs =
    createdAtMs && expiresAtMs > createdAtMs
      ? Math.max(10_000, expiresAtMs - createdAtMs)
      : Math.max(10_000, fallbackTtlSecs * 1000);
  const progress = Math.max(0, Math.min(1, remainingMs / totalMs));
  const mins = Math.floor(remainingSecs / 60);
  const secs = remainingSecs % 60;
  const clock = `${mins}:${String(secs).padStart(2, "0")}`;
  return {
    remainingSecs,
    label: remainingSecs > 0 ? `${clock} left` : "Expired",
    shortLabel: remainingSecs > 0 ? clock : "Expired",
    progress,
    expired: remainingSecs <= 0,
    urgent: remainingSecs > 0 && remainingSecs <= 30,
  };
}

export interface DecodedJwtInfo {
  alg: string | null;
  typ: string | null;
  sub: string | null;
  iss: string | null;
  exp: number | null;
  expired: boolean;
  header: Record<string, unknown> | null;
  claims: Record<string, unknown> | null;
}

function decodeBase64UrlJson(segment: string): Record<string, unknown> | null {
  try {
    const padded = segment.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (segment.length % 4)) % 4);
    const binary =
      typeof atob === "function"
        ? atob(padded)
        : Buffer.from(padded, "base64").toString("binary");
    const bytes = Uint8Array.from(binary, ch => ch.charCodeAt(0));
    const text = new TextDecoder("utf-8").decode(bytes);
    const parsed: unknown = JSON.parse(text);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

/** Parses local JWT metadata from a detected entity or falls back to safe local base64url decode. */
export function parseJwtEntity(entity: DetectedEntityDto, nowMs = Date.now()): DecodedJwtInfo | null {
  if (entity.kind !== "jwt") return null;
  let header: Record<string, unknown> | null = null;
  let claims: Record<string, unknown> | null = null;
  let alg: string | null = null;
  let typ: string | null = null;
  let sub: string | null = null;
  let iss: string | null = null;
  let exp: number | null = null;
  let expired = false;

  const parts = entity.value.trim().split(".");
  if (parts.length === 3) {
    header = decodeBase64UrlJson(parts[0]);
    claims = decodeBase64UrlJson(parts[1]);
    if (header) {
      if (typeof header.alg === "string") alg = header.alg;
      if (typeof header.typ === "string") typ = header.typ;
    }
    if (claims) {
      if (typeof claims.sub === "string") sub = claims.sub;
      if (typeof claims.iss === "string") iss = claims.iss;
      if (typeof claims.exp === "number") {
        exp = claims.exp;
        expired = claims.exp * 1000 <= nowMs;
      }
    }
  }

  if (entity.metadata) {
    try {
      const meta = JSON.parse(entity.metadata) as Record<string, unknown>;
      if (typeof meta.alg === "string" && !alg) alg = meta.alg;
      if (typeof meta.typ === "string" && !typ) typ = meta.typ;
      if (typeof meta.sub === "string" && !sub) sub = meta.sub;
      if (typeof meta.iss === "string" && !iss) iss = meta.iss;
      if (typeof meta.exp === "number" && exp === null) exp = meta.exp;
      if (typeof meta.expired === "boolean") expired = meta.expired;
    } catch {
      // Non-fatal metadata parse fallback
    }
  }

  if (!header && !claims && !alg && exp === null) return null;
  return { alg, typ, sub, iss, exp, expired, header, claims };
}

/**
 * Re-indents already validated JSON by moving whitespace only. Going through JSON.parse and
 * JSON.stringify would round integers above 2^53 and rewrite numbers such as `1.0`.
 */
function reformatJson(source: string, indent: number): string {
  let out = "";
  let depth = 0;
  const newline = () => (indent ? "\n" + " ".repeat(depth * indent) : "");
  const token = /"[^"\\]*(?:\\.[^"\\]*)*"|[{}[\],:]|[^\s{}[\],:"]+/g;
  let previous = "";
  for (const [text] of source.matchAll(token)) {
    if (text === "}" || text === "]") {
      depth -= 1;
      if (previous !== "{" && previous !== "[") out += newline();
    } else if (previous === "{" || previous === "[" || previous === ",") {
      out += newline();
    }
    out += text === ":" && indent ? ": " : text;
    if (text === "{" || text === "[") depth += 1;
    previous = text;
  }
  return out;
}

/** Safely pretty-prints or minifies a JSON snippet for the Dev & Design inspector. */
export function inspectJsonText(raw: string): {
  formatted: string;
  minified: string;
  summary: string;
} | null {
  const trimmed = raw.trim();
  if (!trimmed || (!trimmed.startsWith("{") && !trimmed.startsWith("["))) return null;
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (parsed === null || typeof parsed !== "object") return null;
    const summary = Array.isArray(parsed)
      ? `JSON array · ${parsed.length} ${parsed.length === 1 ? "item" : "items"}`
      : `JSON object · ${Object.keys(parsed).length} ${Object.keys(parsed).length === 1 ? "key" : "keys"}`;
    return {
      formatted: reformatJson(trimmed, 2),
      minified: reformatJson(trimmed, 0),
      summary,
    };
  } catch {
    return null;
  }
}

export interface ContextualActionChip {
  key: string;
  verb: "Open" | "Email" | "Call" | "Track";
  detail: string;
  actionUrl: string;
  kind: DetectedEntityDto["kind"];
}

/** Extracts 1-click contextual action chips (`Open`, `Email`, `Call`, `Track`) for Web & Contacts cards. */
export function contextualActionsFor(item: PasteItemDto): ContextualActionChip[] {
  const entities = item.detected_entities ?? [];
  const chips: ContextualActionChip[] = [];
  const seen = new Set<string>();

  for (const entity of entities) {
    if (!entity.action_url) continue;
    let verb: ContextualActionChip["verb"] | null = null;
    if (entity.kind === "url") verb = "Open";
    else if (entity.kind === "email") verb = "Email";
    else if (entity.kind === "phone") verb = "Call";
    else if (entity.kind === "tracking_number") verb = "Track";
    if (!verb) continue;

    const key = `${entity.kind}:${entity.action_url}`;
    if (seen.has(key)) continue;
    seen.add(key);
    chips.push({
      key,
      verb,
      detail: entity.label || entity.value,
      actionUrl: entity.action_url,
      kind: entity.kind,
    });
    if (chips.length >= 4) break;
  }
  return chips;
}

/** Returns `true` when an item carries rich HTML/RTF formatting alongside plain text. */
export function hasRichFormatting(item: PasteItemDto): boolean {
  return (
    item.primary_type === "Html" ||
    item.primary_type === "Rtf" ||
    Boolean(item.html_content) ||
    Boolean(item.rich_source)
  );
}
