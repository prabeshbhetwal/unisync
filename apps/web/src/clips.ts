export const kinds = [
  "text",
  "url",
  "code",
  "color",
  "image",
  "file",
  "html",
] as const;
export type Kind = (typeof kinds)[number];

export const smartLenses = [
  "codes",
  "notes",
  "web_contacts",
  "dev_design",
  "media",
  "files",
] as const;
export type SmartLens = (typeof smartLenses)[number];

export const smartLensLabels: Record<SmartLens, string> = {
  codes: "Verification code",
  notes: "Text",
  web_contacts: "Link",
  dev_design: "Code",
  media: "Image",
  files: "File",
};

export const clipTypeLabel = (item: Clip) =>
  item.kind === "color" ? "Color" : smartLensLabels[classifySmartLens(item)];

export const smartLensShortLabels: Record<SmartLens, string> = {
  codes: "Codes",
  notes: "Notes",
  web_contacts: "Web",
  dev_design: "Dev",
  media: "Media",
  files: "Files",
};

export type OtpChannel =
  | "sms"
  | "email"
  | "notification"
  | "clipboard"
  | "imap"
  | "shortcut";

export interface OtpInfo {
  code: string;
  normalizedCode: string;
  serviceName?: string;
  domainHint?: string;
  channel: OtpChannel;
  senderLabel?: string;
  confidence: number;
  consumedAtMs?: number;
}

export type DetectedEntityKind =
  | "otp"
  | "email"
  | "phone"
  | "tracking_number"
  | "jwt"
  | "uuid"
  | "json"
  | "color"
  | "url";

export interface DetectedEntity {
  kind: DetectedEntityKind;
  value: string;
  label: string;
  actionUrl?: string;
  metadata?: string;
}

export interface DecodedJwtPreview {
  token: string;
  alg: string;
  typ?: string;
  header: Record<string, unknown>;
  payload: Record<string, unknown>;
  payloadKeys: string[];
  iss?: string;
  sub?: string;
  exp?: number;
  iat?: number;
  expired?: boolean;
}

export interface FileManifestEntry {
  path: string;
  size: number;
  isDir: boolean;
}

export type ReceiptState = "local" | "online" | "limit" | "all";

export interface ReceiptDeviceStatus {
  name: string;
  status: string;
  state: ReceiptState;
}

export interface ReceiptInfo {
  state: ReceiptState;
  label: string;
  shortLabel: string;
  detail: string;
  devices: ReceiptDeviceStatus[];
}

export interface ReceiptContext {
  relayConnected?: boolean;
  desktopActive?: boolean;
  autoSyncLimitBytes?: number;
  circleSize?: number;
  onlinePeers?: number;
  localDeviceName?: string;
}

export interface CleanUrlResult {
  url: string;
  cleaned: boolean;
  removedCount: number;
  removedParams: string[];
}

export const clipSpaces = ["personal", "work"] as const;
export type ClipSpace = (typeof clipSpaces)[number];
export type SpaceFilter = "all" | ClipSpace;

export const spaceLabels: Record<ClipSpace, string> = {
  personal: "Personal",
  work: "Work",
};

export function normalizeClipSpace(raw: unknown): ClipSpace {
  if (raw === 1) return "work";
  if (typeof raw === "string") {
    const norm = raw.trim().toLowerCase();
    if (norm === "work" || norm === "1") return "work";
  }
  return "personal";
}

export function resolveClipSpace(
  item: { space?: unknown; space_id?: unknown } | null | undefined,
): ClipSpace {
  if (!item) return "personal";
  return normalizeClipSpace(item.space ?? item.space_id);
}

export function filterClipsBySpace<T extends { space?: unknown; space_id?: unknown }>(
  items: readonly T[],
  spaceFilter: SpaceFilter,
): T[] {
  if (spaceFilter === "all") return [...items];
  return items.filter((item) => resolveClipSpace(item) === spaceFilter);
}

export function countClipsBySpace(
  items: readonly { space?: unknown; space_id?: unknown }[],
): Record<SpaceFilter, number> {
  let personal = 0;
  let work = 0;
  for (const item of items) {
    if (resolveClipSpace(item) === "work") work += 1;
    else personal += 1;
  }
  return { all: personal + work, personal, work };
}

export interface Clip {
  id: string;
  kind: Kind;
  text: string;
  name?: string;
  blob?: Blob;
  lazy?: boolean;
  sizeBytes?: number;
  imageWidth?: number;
  imageHeight?: number;
  fileManifest?: FileManifestEntry[];
  created: number;
  updated?: number;
  copied?: number;
  promotedAt?: number;
  textIsPreview?: boolean;
  source: string;
  pinned: boolean;
  tags: string[];
  /** UniSync v5.1 Space classification (CD-16/17). Defaults safely to "personal" for v1 records. */
  space?: ClipSpace;
  removedUntil?: number;
  otpInfo?: OtpInfo;
  expiresAtMs?: number;
  otpDismissed?: boolean;
  ackedPeerIds?: string[];
  circlePeerCount?: number;
  syncedViaRelay?: boolean;
  fromDesktop?: boolean;
}

export const labels: Record<Kind, string> = {
  text: "Plain text",
  url: "Links",
  code: "Code",
  color: "Colors",
  image: "Images",
  file: "Files",
  html: "Rich HTML",
};

export const DEFAULT_OTP_TTL_SECS = 300;
export const MIN_OTP_TTL_SECS = 60;
export const MAX_OTP_TTL_SECS = 3600;
const MAX_DETECT_CHARS = 64 * 1024;
const MAX_ENTITIES_PER_RECORD = 16;

export function middleTruncate(text: string, maxLen = 64) {
  if (text.length <= maxLen) return text;
  const head = Math.ceil((maxLen - 1) / 2);
  const tail = Math.floor((maxLen - 1) / 2);
  return text.slice(0, head) + "…" + text.slice(-tail);
}

export function httpUrl(text: string) {
  try {
    const u = new URL(text);
    if (["http:", "https:"].includes(u.protocol)) return u;
  } catch {
    /* Plain text */
  }
}

export function language(s: string) {
  if (/^\s*(export |import |const |let |function |interface )/m.test(s))
    return "javascript";
  if (/^\s*(fn |pub fn |use |impl )/m.test(s)) return "rust";
  if (/^\s*(def |from \w+ import |class \w+\s*:)/m.test(s)) return "python";
  if (/^\s*(SELECT|INSERT INTO|CREATE TABLE)\s/i.test(s)) return "sql";
  if (/^\s*(#!\/|\$ |git |bun |npm )/m.test(s)) return "shell";
  if (/^\s*[{[]\s*["{]/.test(s)) return "json";
  return "code";
}

function clampByte(n: number) {
  return Math.max(0, Math.min(255, Math.round(n)));
}

function parseRgbCss(value: string): [number, number, number, number] | undefined {
  const m =
    /^rgba?\(\s*([\d.]+%?)\s*[,\s]\s*([\d.]+%?)\s*[,\s]\s*([\d.]+%?)(?:\s*[,/]\s*([\d.]+%?))?\s*\)$/i.exec(
      value,
    );
  if (!m) return;
  const ch = (raw: string) =>
    raw.endsWith("%") ? (parseFloat(raw) / 100) * 255 : parseFloat(raw);
  const r = ch(m[1]),
    g = ch(m[2]),
    b = ch(m[3]);
  let a = 255;
  if (m[4] !== undefined) {
    const rawA = m[4];
    a = rawA.endsWith("%") ? (parseFloat(rawA) / 100) * 255 : parseFloat(rawA) * 255;
  }
  if ([r, g, b, a].some((v) => !Number.isFinite(v))) return;
  if (r > 255 || g > 255 || b > 255 || a > 255) return;
  return [clampByte(r), clampByte(g), clampByte(b), clampByte(a)];
}

function parseHslCss(value: string): [number, number, number, number] | undefined {
  const m =
    /^hsla?\(\s*(-?[\d.]+)(?:deg)?\s*[,\s]\s*([\d.]+)%\s*[,\s]\s*([\d.]+)%(?:\s*[,/]\s*([\d.]+%?))?\s*\)$/i.exec(
      value,
    );
  if (!m) return;
  const h = (((parseFloat(m[1]) % 360) + 360) % 360) / 360;
  const s = Math.max(0, Math.min(1, parseFloat(m[2]) / 100));
  const l = Math.max(0, Math.min(1, parseFloat(m[3]) / 100));
  let a = 255;
  if (m[4] !== undefined) {
    const rawA = m[4];
    a = rawA.endsWith("%") ? (parseFloat(rawA) / 100) * 255 : parseFloat(rawA) * 255;
  }
  const hue2rgb = (p: number, q: number, t: number) => {
    let tt = t;
    if (tt < 0) tt += 1;
    if (tt > 1) tt -= 1;
    if (tt < 1 / 6) return p + (q - p) * 6 * tt;
    if (tt < 1 / 2) return q;
    if (tt < 2 / 3) return p + (q - p) * (2 / 3 - tt) * 6;
    return p;
  };
  let r: number, g: number, b: number;
  if (s === 0) {
    r = g = b = l;
  } else {
    const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
    const p = 2 * l - q;
    r = hue2rgb(p, q, h + 1 / 3);
    g = hue2rgb(p, q, h);
    b = hue2rgb(p, q, h - 1 / 3);
  }
  return [clampByte(r * 255), clampByte(g * 255), clampByte(b * 255), clampByte(a)];
}

function linearToSrgbByte(c: number): number {
  const clamped = Math.max(0, Math.min(1, c));
  const srgb =
    clamped <= 0.0031308
      ? 12.92 * clamped
      : 1.055 * clamped ** (1 / 2.4) - 0.055;
  return clampByte(srgb * 255);
}

function parseOklchCss(value: string): [number, number, number, number] | undefined {
  const m =
    /^oklch\(\s*([\d.]+%?)\s+([\d.]+)\s+(-?[\d.]+)(?:deg)?(?:\s*\/\s*([\d.]+%?))?\s*\)$/i.exec(
      value,
    );
  if (!m) return;
  const L = m[1].endsWith("%") ? parseFloat(m[1]) / 100 : parseFloat(m[1]);
  const C = parseFloat(m[2]);
  const H = (parseFloat(m[3]) * Math.PI) / 180;
  let a = 255;
  if (m[4] !== undefined) {
    const rawA = m[4];
    a = rawA.endsWith("%") ? (parseFloat(rawA) / 100) * 255 : parseFloat(rawA) * 255;
  }
  if (!Number.isFinite(L) || !Number.isFinite(C) || !Number.isFinite(H) || L < 0 || L > 1 || C < 0) {
    return;
  }
  const okA = C * Math.cos(H);
  const okB = C * Math.sin(H);
  const l_ = L + 0.3963377774 * okA + 0.2158037573 * okB;
  const m_ = L - 0.1055613458 * okA - 0.0638541728 * okB;
  const s_ = L - 0.0894841775 * okA - 1.291485548 * okB;
  const l = l_ * l_ * l_;
  const mm = m_ * m_ * m_;
  const s = s_ * s_ * s_;
  const lr = +4.0767416621 * l - 3.3077115913 * mm + 0.2309699292 * s;
  const lg = -1.2684380046 * l + 2.6097574011 * mm - 0.3413193965 * s;
  const lb = -0.0041960863 * l - 0.7034186147 * mm + 1.707614701 * s;
  return [linearToSrgbByte(lr), linearToSrgbByte(lg), linearToSrgbByte(lb), clampByte(a)];
}

function rgbaToHex(rgba: [number, number, number, number]): string {
  const [r, g, b, a] = rgba;
  const channels = a === 255 ? [r, g, b] : [r, g, b, a];
  return channels
    .map((byte) => clampByte(byte).toString(16).padStart(2, "0"))
    .join("")
    .toUpperCase();
}

export function hexColor(text: string): string | undefined {
  const value = text.trim();
  if (/^#(?:[\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})$/i.test(value)) {
    const hex = value.slice(1).toUpperCase();
    return hex.length <= 4
      ? Array.from(hex, (digit) => digit + digit).join("")
      : hex;
  }
  const rgb = parseRgbCss(value);
  if (rgb) return rgbaToHex(rgb);
  const hsl = parseHslCss(value);
  if (hsl) return rgbaToHex(hsl);
  const oklch = parseOklchCss(value);
  if (oklch) return rgbaToHex(oklch);
  if (
    typeof CSS === "undefined" ||
    typeof document === "undefined" ||
    !/^(?:rgb|hsl|oklch)a?\([\d\s.,/+%deg-]+\)$/i.test(value) ||
    !CSS.supports("color", value)
  )
    return;
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 1;
  const context = canvas.getContext("2d");
  if (!context) return;
  context.fillStyle = value;
  context.fillRect(0, 0, 1, 1);
  const rgba = context.getImageData(0, 0, 1, 1).data;
  return rgbaToHex([rgba[0], rgba[1], rgba[2], rgba[3]]);
}

function srgbChannelToLinear(c: number): number {
  const v = c / 255;
  return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
}

/** Bjorn Ottosson sRGB -> OKLCH conversion (L in 0..1, C >= 0, H in 0..360). */
export function srgbToOklch(r: number, g: number, b: number): [number, number, number] {
  const lr = srgbChannelToLinear(r);
  const lg = srgbChannelToLinear(g);
  const lb = srgbChannelToLinear(b);
  const l = 0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb;
  const m = 0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb;
  const s = 0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb;
  const l_ = Math.cbrt(l);
  const m_ = Math.cbrt(m);
  const s_ = Math.cbrt(s);
  const okL = Math.max(0, Math.min(1, 0.2104542553 * l_ + 0.793617785 * m_ - 0.0040720468 * s_));
  const okA = 1.9779984951 * l_ - 2.428592205 * m_ + 0.4505937099 * s_;
  const okB = 0.0259040371 * l_ + 0.7827717662 * m_ - 0.808675766 * s_;
  const chroma = Math.hypot(okA, okB);
  let hue = (Math.atan2(okB, okA) * 180) / Math.PI;
  if (hue < 0) hue += 360;
  if (chroma < 1e-4) hue = 0;
  return [okL, chroma, hue];
}

export function normalizeOtpChannel(raw: unknown): OtpChannel {
  const s = String(raw || "")
    .trim()
    .toLowerCase();
  if (s === "sms" || s === "text" || s === "messages") return "sms";
  if (s === "email" || s === "mail") return "email";
  if (s === "notification" || s === "notif") return "notification";
  if (s === "imap") return "imap";
  if (s === "shortcut" || s === "shortcuts") return "shortcut";
  return "clipboard";
}

export function normalizeOtpCode(raw: string): string {
  const trimmed = String(raw || "").trim();
  const dashIdx = trimmed.indexOf("-");
  if (dashIdx > 0 && dashIdx <= 3) {
    const prefix = trimmed.slice(0, dashIdx);
    const restCompact = trimmed.slice(dashIdx + 1).replace(/[\s-\u00A0]/g, "");
    if (/^[A-Za-z]{1,3}$/.test(prefix) && /^\d{4,8}$/.test(restCompact)) {
      return restCompact;
    }
  }
  return trimmed.replace(/[\s-\u00A0]/g, "");
}

export function formatOtpCode(raw: string): string {
  const norm = normalizeOtpCode(raw);
  if (/^\d{6}$/.test(norm)) return norm.slice(0, 3) + " " + norm.slice(3);
  if (/^\d{8}$/.test(norm)) return norm.slice(0, 4) + " " + norm.slice(4);
  return norm || String(raw || "").trim();
}

export function maskOtpCode(raw: string): string {
  const formatted = formatOtpCode(raw);
  return formatted.replace(/[A-Za-z0-9]/g, "•");
}

export function isOtpExpired(
  item: { expiresAtMs?: number; expires_at_ms?: number } | null | undefined,
  now = Date.now(),
): boolean {
  const exp = item?.expiresAtMs ?? item?.expires_at_ms;
  return typeof exp === "number" && Number.isFinite(exp) && exp > 0 && exp <= now;
}

export function formatOtpCountdown(expiresAtMs: number | undefined, now = Date.now()): string {
  if (!expiresAtMs || !Number.isFinite(expiresAtMs)) return "";
  const remainingSecs = Math.max(0, Math.ceil((expiresAtMs - now) / 1000));
  if (remainingSecs <= 0) return "Expired";
  const mins = Math.floor(remainingSecs / 60);
  const secs = remainingSecs % 60;
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

export function normalizeOtpInfo(raw: unknown): OtpInfo | undefined {
  if (!raw || typeof raw !== "object") return undefined;
  const obj = raw as Record<string, unknown>;
  const code = typeof obj.code === "string" ? obj.code.trim() : "";
  const normalizedRaw =
    typeof obj.normalizedCode === "string"
      ? obj.normalizedCode.trim()
      : typeof obj.normalized_code === "string"
        ? obj.normalized_code.trim()
        : "";
  const normalizedCode = normalizedRaw || normalizeOtpCode(code);
  if (!code && !normalizedCode) return undefined;
  const serviceName =
    typeof obj.serviceName === "string"
      ? obj.serviceName.trim() || undefined
      : typeof obj.service_name === "string"
        ? obj.service_name.trim() || undefined
        : undefined;
  const domainHint =
    typeof obj.domainHint === "string"
      ? obj.domainHint.trim().toLowerCase() || undefined
      : typeof obj.domain_hint === "string"
        ? obj.domain_hint.trim().toLowerCase() || undefined
        : undefined;
  const senderLabel =
    typeof obj.senderLabel === "string"
      ? obj.senderLabel.trim() || undefined
      : typeof obj.sender_label === "string"
        ? obj.sender_label.trim() || undefined
        : undefined;
  const confidenceRaw = Number(obj.confidence);
  const confidence = Number.isFinite(confidenceRaw)
    ? Math.max(0, Math.min(100, Math.round(confidenceRaw)))
    : 85;
  const consumedRaw = obj.consumedAtMs ?? obj.consumed_at_ms;
  const consumedAtMs =
    typeof consumedRaw === "number" && Number.isFinite(consumedRaw) && consumedRaw > 0
      ? consumedRaw
      : undefined;
  return {
    code: code || normalizedCode,
    normalizedCode,
    serviceName,
    domainHint,
    channel: normalizeOtpChannel(obj.channel),
    senderLabel,
    confidence,
    consumedAtMs,
  };
}

const KNOWN_OTP_SERVICES: ReadonlyArray<readonly [RegExp, string, string]> = [
  [/\bgithub\b/i, "GitHub", "github.com"],
  [/\bgoogle\b|\bg-\d{6}\b/i, "Google", "google.com"],
  [/\bapple\b|\bicloud\b/i, "Apple", "apple.com"],
  [/\bmicrosoft\b|\bazure\b|\boutlook\b/i, "Microsoft", "microsoft.com"],
  [/\bstripe\b/i, "Stripe", "stripe.com"],
  [/\bamazon\b|\baws\b/i, "Amazon", "amazon.com"],
  [/\bpaypal\b/i, "PayPal", "paypal.com"],
  [/\bdiscord\b/i, "Discord", "discord.com"],
  [/\bslack\b/i, "Slack", "slack.com"],
  [/\bcloudflare\b/i, "Cloudflare", "cloudflare.com"],
  [/\blinear\b/i, "Linear", "linear.app"],
  [/\bopenai\b|\bchatgpt\b/i, "OpenAI", "openai.com"],
  [/\banthropic\b|\bclaude\b/i, "Anthropic", "anthropic.com"],
  [/\bchase\b/i, "Chase", "chase.com"],
  [/\bcoinbase\b/i, "Coinbase", "coinbase.com"],
  [/\bnotion\b/i, "Notion", "notion.so"],
  [/\bvercel\b/i, "Vercel", "vercel.com"],
  [/\bfigma\b/i, "Figma", "figma.com"],
  [/\bshopify\b/i, "Shopify", "shopify.com"],
  [/\bwhatsapp\b/i, "WhatsApp", "whatsapp.com"],
  [/\blinkedin\b/i, "LinkedIn", "linkedin.com"],
  [/\bdropbox\b/i, "Dropbox", "dropbox.com"],
  [/\bsteam\b/i, "Steam", "steampowered.com"],
  [/\bfacebook\b|\bmeta\b/i, "Meta", "facebook.com"],
  [/\binstagram\b/i, "Instagram", "instagram.com"],
  [/\buber\b/i, "Uber", "uber.com"],
  [/\bairbnb\b/i, "Airbnb", "airbnb.com"],
  [/\bgitlab\b/i, "GitLab", "gitlab.com"],
  [/\bbitbucket\b/i, "Bitbucket", "bitbucket.org"],
  [/\bokta\b/i, "Okta", "okta.com"],
  [/\bauth0\b/i, "Auth0", "auth0.com"],
];

function inferServiceAndDomain(
  text: string,
  sender?: string,
  title?: string,
): { serviceName?: string; domainHint?: string } {
  const combined = [sender, title, text].filter(Boolean).join(" ");
  for (const [pattern, name, domain] of KNOWN_OTP_SERVICES) {
    if (pattern.test(combined)) {
      return { serviceName: name, domainHint: domain };
    }
  }
  // Check explicit @domain in sender/text (e.g., no-reply@acme.io or @acme.io #482910)
  const webOtpDomain = /@([a-z0-9-]+(?:\.[a-z0-9-]+)+)/i.exec(combined);
  if (webOtpDomain) {
    const domainHint = webOtpDomain[1].toLowerCase().replace(/^www\./, "");
    const parts = domainHint.split(".");
    const stem = parts.length >= 2 ? parts[parts.length - 2] : parts[0];
    const serviceName = stem ? stem[0].toUpperCase() + stem.slice(1) : undefined;
    return { serviceName, domainHint };
  }
  const urlMatch = /\bhttps?:\/\/([a-z0-9-]+(?:\.[a-z0-9-]+)+)/i.exec(combined);
  if (urlMatch) {
    const domainHint = urlMatch[1].toLowerCase().replace(/^www\./, "");
    const parts = domainHint.split(".");
    const stem = parts.length >= 2 ? parts[parts.length - 2] : parts[0];
    const serviceName = stem ? stem[0].toUpperCase() + stem.slice(1) : undefined;
    return { serviceName, domainHint };
  }
  if (sender && sender.trim().length >= 2 && sender.trim().length <= 40) {
    return { serviceName: sender.trim() };
  }
  return {};
}

export function isCleanSingleTokenOtp(raw: string): boolean {
  const trimmed = String(raw || "").trim();
  if (!trimmed || trimmed.length > 16 || /[\r\n]/.test(trimmed)) return false;
  if (/^[#$+€£]/.test(trimmed)) return false;
  return /^(?:[A-Z]{1,2}-\d{6}|\d{6}|\d{3}[-\s]\d{3})$/.test(trimmed);
}

export interface LocalOtpExtraction {
  otpInfo: OtpInfo;
  expiresAtMs: number;
  ttlSecs: number;
}

export function detectLocalOtp(
  rawText: string,
  options?: {
    sender?: string;
    title?: string;
    channel?: OtpChannel;
    now?: number;
    ttlSecs?: number;
  },
): LocalOtpExtraction | undefined {
  const text = String(rawText || "").slice(0, 16 * 1024);
  const trimmed = text.trim();
  if (!trimmed) return undefined;

  const now = options?.now ?? Date.now();
  const baseTtl = Math.max(
    MIN_OTP_TTL_SECS,
    Math.min(MAX_OTP_TTL_SECS, options?.ttlSecs ?? DEFAULT_OTP_TTL_SECS),
  );
  const channel = normalizeOtpChannel(options?.channel ?? "clipboard");
  const senderLabel = options?.sender?.trim().slice(0, 64) || undefined;

  // Case 1: Clean single-token OTP (e.g. "482910", "482 910", "482-910", "G-482910")
  if (isCleanSingleTokenOtp(trimmed)) {
    const normalizedCode = normalizeOtpCode(trimmed);
    const { serviceName, domainHint } = inferServiceAndDomain(
      trimmed,
      options?.sender,
      options?.title,
    );
    return {
      otpInfo: {
        code: trimmed,
        normalizedCode,
        serviceName,
        domainHint,
        channel,
        senderLabel,
        confidence: /^[A-Z]{1,2}-\d{6}$/.test(trimmed) ? 94 : 84,
      },
      ttlSecs: baseTtl,
      expiresAtMs: now + baseTtl * 1000,
    };
  }

  // Case 2: Context-aware verification message (max 1024 chars for clipboard heuristics)
  if (trimmed.length > 2048) return undefined;

  const hasOtpKeyword =
    /\b(?:otp|one[\s-]?time(?:[\s-]?(?:code|pass(?:code|word)|pin))?|verification[\s-]?code|verify[\s-]?code|security[\s-]?code|2fa|two[\s-]?factor|mfa|passcode|auth(?:entication)?[\s-]?code|login[\s-]?code|sign[\s-]?in[\s-]?code|confirm(?:ation)?[\s-]?code|access[\s-]?code|temporary[\s-]?code|use[\s-]+code|your[\s-]+code)\b/i.test(
      trimmed,
    );
  // WebOTP format: "@domain.com #123456"
  const webOtpMatch = /(?:^|\s)@([a-z0-9-]+(?:\.[a-z0-9-]+)+)\s+#([A-Za-z0-9]{4,8})\b/i.exec(
    trimmed,
  );
  if (webOtpMatch) {
    const domainHint = webOtpMatch[1].toLowerCase().replace(/^www\./, "");
    const code = webOtpMatch[2];
    const normalizedCode = normalizeOtpCode(code);
    const inferred = inferServiceAndDomain(trimmed, options?.sender, options?.title);
    return {
      otpInfo: {
        code,
        normalizedCode,
        serviceName: inferred.serviceName,
        domainHint,
        channel,
        senderLabel,
        confidence: 97,
      },
      ttlSecs: baseTtl,
      expiresAtMs: now + baseTtl * 1000,
    };
  }

  if (!hasOtpKeyword) return undefined;

  // Reject messages that look strictly like order/invoice/tracking confirmations without a code phrase
  const codePattern =
    /(?:^|[\s:(\["'])(?:([A-Z]{1,3}-\d{4,8})|(\d{3}[-\s]\d{3})|(\d{4}[-\s]\d{4})|(\d{4,8}))(?=$|[\s.,;!?\])"'])/g;
  let bestCode: string | undefined;
  let bestScore = -1;
  let match: RegExpExecArray | null;
  while ((match = codePattern.exec(trimmed)) !== null) {
    const rawCandidate = (match[1] || match[2] || match[3] || match[4] || "").trim();
    if (!rawCandidate) continue;
    const matchStart = match.index;
    const prefixCtx = trimmed.slice(Math.max(0, matchStart - 24), matchStart).toLowerCase();
    // Skip currency, phone, order/invoice/account IDs, years, or "for N minutes"
    if (
      /[$€£¥]\s*$/.test(prefixCtx) ||
      /\b(?:order|invoice|receipt|account|acct|ref|ticket|case|tracking|tel|phone|call|\+)\s*#?\s*$/i.test(
        prefixCtx,
      )
    ) {
      continue;
    }
    const suffixCtx = trimmed
      .slice(matchStart + match[0].length, matchStart + match[0].length + 16)
      .toLowerCase();
    if (/^\s*(?:minutes?|mins?|seconds?|secs?|hours?|hrs?|days?|usd|eur|gbp|aud)\b/.test(suffixCtx)) {
      continue;
    }
    const norm = normalizeOtpCode(rawCandidate);
    if (norm.length < 4 || norm.length > 8) continue;
    if (/^(?:19|20)\d{2}$/.test(norm)) continue; // Avoid calendar years like 2026
    let score = 70;
    if (norm.length === 6) score += 18;
    else if (norm.length === 8) score += 10;
    else if (norm.length === 4) score += 4;
    if (/^[A-Z]{1,3}-\d{4,8}$/.test(rawCandidate)) score += 12;
    if (/\b(?:code|otp|passcode|pin|2fa|mfa)\b\s*(?:is|:|=)?\s*$/i.test(prefixCtx)) {
      score += 12;
    }
    if (score > bestScore) {
      bestScore = score;
      bestCode = rawCandidate;
    }
  }

  if (!bestCode) return undefined;

  // Parse explicit TTL mention like "valid for 10 minutes" or "expires in 5 min"
  let ttlSecs = baseTtl;
  const ttlMatch = /\b(?:valid|expires?)\s+(?:for|in)\s+(\d{1,2})\s*(minutes?|mins?|seconds?|secs?)\b/i.exec(
    trimmed,
  );
  if (ttlMatch) {
    const qty = parseInt(ttlMatch[1], 10);
    const isSec = /^sec/i.test(ttlMatch[2]);
    if (Number.isFinite(qty) && qty > 0) {
      ttlSecs = Math.max(
        MIN_OTP_TTL_SECS,
        Math.min(MAX_OTP_TTL_SECS, isSec ? qty : qty * 60),
      );
    }
  }

  const normalizedCode = normalizeOtpCode(bestCode);
  const { serviceName, domainHint } = inferServiceAndDomain(
    trimmed,
    options?.sender,
    options?.title,
  );
  return {
    otpInfo: {
      code: bestCode,
      normalizedCode,
      serviceName,
      domainHint,
      channel,
      senderLabel,
      confidence: Math.min(99, Math.max(75, bestScore)),
    },
    ttlSecs,
    expiresAtMs: now + ttlSecs * 1000,
  };
}

export function normalizeHostname(raw: string | undefined): string {
  if (!raw) return "";
  let host = String(raw).trim().toLowerCase();
  if (host.includes("://")) {
    try {
      host = new URL(host).hostname.toLowerCase();
    } catch {
      /* keep raw */
    }
  }
  host = host.split(/[/?#:]/)[0].replace(/^\.+|\.+$/g, "");
  return host.replace(/^www\./, "");
}

export function domainMatchScore(
  pageHostname: string,
  domainHint?: string,
  serviceName?: string,
): number {
  const host = normalizeHostname(pageHostname);
  if (!host) return 0;
  const hint = normalizeHostname(domainHint);
  if (hint) {
    if (host === hint) return 300;
    if (host.endsWith("." + hint) || hint.endsWith("." + host)) return 200;
    const hintStem = hint.split(".")[0];
    if (hintStem && hintStem.length >= 3 && host.split(".").includes(hintStem)) {
      return 120;
    }
  }
  if (serviceName) {
    const svc = serviceName.trim().toLowerCase().replace(/[^a-z0-9]/g, "");
    if (svc.length >= 3) {
      const hostCompact = host.replace(/[^a-z0-9.]/g, "");
      if (hostCompact.split(".").some((part) => part === svc || part.includes(svc))) {
        return 100;
      }
    }
  }
  return 0;
}

export interface RankableOtpItem {
  id: string;
  copied?: number;
  copiedAt?: number;
  copied_ms?: number;
  promotedAt?: number;
  otpInfo?: OtpInfo;
  otp_info?: unknown;
  expiresAtMs?: number;
  expires_at_ms?: number;
  created?: number;
  updated?: number;
  createdAt?: number;
  updatedAt?: number;
  created_ms?: number;
  updated_ms?: number;
}

export function rankOtpsForHostname<T extends RankableOtpItem>(
  items: readonly T[],
  hostname: string,
  now = Date.now(),
): T[] {
  const scored: Array<{ item: T; score: number; ts: number; conf: number }> = [];
  for (const item of items) {
    const otp = item.otpInfo ?? normalizeOtpInfo(item.otp_info);
    if (!otp || !otp.normalizedCode) continue;
    if (isOtpExpired(item, now)) continue;
    const score = domainMatchScore(hostname, otp.domainHint, otp.serviceName);
    const ts = Math.max(
      item.promotedAt ?? 0,
      item.copied ?? item.copiedAt ?? item.copied_ms ??
        item.created ?? item.createdAt ?? item.created_ms ??
        item.updated ?? item.updatedAt ?? item.updated_ms ?? 0,
    );
    scored.push({ item, score, ts, conf: otp.confidence ?? 0 });
  }
  scored.sort(
    (a, b) => b.score - a.score || b.ts - a.ts || b.conf - a.conf,
  );
  return scored.map((entry) => entry.item);
}

function decodeBase64UrlJson(segment: string): Record<string, unknown> | undefined {
  if (!segment || segment.length > 16 * 1024) return undefined;
  try {
    const base64 = segment.replace(/-/g, "+").replace(/_/g, "/");
    const padded = base64 + "=".repeat((4 - (base64.length % 4)) % 4);
    const binary = atob(padded);
    const bytesArr = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) bytesArr[i] = binary.charCodeAt(i);
    const parsed = JSON.parse(new TextDecoder().decode(bytesArr));
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return parsed as Record<string, unknown>;
    }
  } catch {
    /* invalid base64url or JSON */
  }
  return undefined;
}

export function decodeJwtPreview(token: string, now = Date.now()): DecodedJwtPreview | undefined {
  const parts = token.trim().split(".");
  if (parts.length !== 3) return undefined;
  const header = decodeBase64UrlJson(parts[0]);
  const payload = decodeBase64UrlJson(parts[1]);
  if (!header || !payload) return undefined;
  const alg = typeof header.alg === "string" ? header.alg : "unknown";
  const typ = typeof header.typ === "string" ? header.typ : undefined;
  const exp = typeof payload.exp === "number" && Number.isFinite(payload.exp) ? payload.exp : undefined;
  const iat = typeof payload.iat === "number" && Number.isFinite(payload.iat) ? payload.iat : undefined;
  const iss = typeof payload.iss === "string" ? payload.iss : undefined;
  const sub = typeof payload.sub === "string" ? payload.sub : undefined;
  const nowSecs = Math.floor(now / 1000);
  const expired = exp !== undefined ? exp <= nowSecs : undefined;
  return {
    token: token.trim(),
    alg,
    typ,
    header,
    payload,
    payloadKeys: Object.keys(payload).slice(0, 16),
    iss,
    sub,
    exp,
    iat,
    expired,
  };
}

export function detectJwts(text: string, now = Date.now()): DetectedEntity[] {
  const re = /\b(eyJ[A-Za-z0-9_-]{4,})\.([A-Za-z0-9_-]{4,})\.([A-Za-z0-9_-]*)\b/g;
  const out: DetectedEntity[] = [];
  let match: RegExpExecArray | null;
  while ((match = re.exec(text)) !== null && out.length < 4) {
    const preview = decodeJwtPreview(match[0], now);
    if (!preview) continue;
    const statusSuffix =
      preview.expired === true
        ? " · expired"
        : preview.expired === false
          ? " · active"
          : "";
    out.push({
      kind: "jwt",
      value: preview.token,
      label: `JWT (${preview.alg})${statusSuffix}`,
      metadata: JSON.stringify(preview),
    });
  }
  return out;
}

export function detectJsonSummary(trimmed: string): DetectedEntity | undefined {
  if (
    !((trimmed.startsWith("{") && trimmed.endsWith("}")) ||
      (trimmed.startsWith("[") && trimmed.endsWith("]")))
  ) {
    return undefined;
  }
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (Array.isArray(parsed)) {
      const count = parsed.length;
      return {
        kind: "json",
        value: `json:array:${count}`,
        label: count === 1 ? "JSON array (1 item)" : `JSON array (${count} items)`,
        metadata: JSON.stringify({ kind: "array", count }),
      };
    }
    if (parsed && typeof parsed === "object") {
      const allKeys = Object.keys(parsed as Record<string, unknown>);
      const count = allKeys.length;
      return {
        kind: "json",
        value: `json:object:${count}`,
        label: count === 1 ? "JSON object (1 key)" : `JSON object (${count} keys)`,
        metadata: JSON.stringify({ kind: "object", count, keys: allKeys.slice(0, 8) }),
      };
    }
  } catch {
    /* not valid JSON */
  }
  return undefined;
}

export function detectUuids(text: string): DetectedEntity[] {
  const re =
    /\b([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-([1-8])[0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12})\b/g;
  const out: DetectedEntity[] = [];
  let match: RegExpExecArray | null;
  while ((match = re.exec(text)) !== null && out.length < 6) {
    const val = match[1];
    const version = match[2];
    out.push({
      kind: "uuid",
      value: val,
      label: `UUID v${version}`,
      metadata: `version:${version}`,
    });
  }
  return out;
}

export function detectUrls(text: string): DetectedEntity[] {
  const re = /\bhttps?:\/\/[^\s<>"'{}|\\^`[\]]+/gi;
  const out: DetectedEntity[] = [];
  let match: RegExpExecArray | null;
  while ((match = re.exec(text)) !== null && out.length < 6) {
    const cleaned = match[0].replace(/[.,;:!?)\]]+$/, "");
    const parsed = httpUrl(cleaned);
    if (!parsed || !parsed.hostname || parsed.hostname.startsWith(".")) continue;
    out.push({
      kind: "url",
      value: parsed.href,
      label: parsed.hostname,
      actionUrl: parsed.href,
    });
  }
  return out;
}

export function detectEmails(text: string): DetectedEntity[] {
  const re = /\b([A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,24})\b/g;
  const out: DetectedEntity[] = [];
  let match: RegExpExecArray | null;
  while ((match = re.exec(text)) !== null && out.length < 6) {
    const email = match[1];
    out.push({
      kind: "email",
      value: email,
      label: `Email ${email}`,
      actionUrl: `mailto:${email}`,
    });
  }
  return out;
}

export function detectTrackingNumbers(text: string): DetectedEntity[] {
  const out: DetectedEntity[] = [];
  const seen = new Set<string>();
  const push = (carrier: string, value: string, actionUrl: string) => {
    if (seen.has(value) || out.length >= 6) return;
    seen.add(value);
    out.push({
      kind: "tracking_number",
      value,
      label: `${carrier} ${value}`,
      actionUrl,
      metadata: carrier,
    });
  };
  const lower = text.toLowerCase();
  const hasFedexCtx =
    lower.includes("fedex") ||
    lower.includes("tracking") ||
    lower.includes("shipment") ||
    lower.includes("parcel") ||
    lower.includes("package");
  const hasDhlCtx = lower.includes("dhl");

  for (const m of text.matchAll(/\b(1Z[0-9A-Z]{16})\b/g)) {
    push("UPS", m[1], `https://www.ups.com/track?tracknum=${m[1]}`);
  }
  for (const m of text.matchAll(/\b((?:94|93|92|95)\d{18,20}|[A-Z]{2}\d{9}US)\b/g)) {
    push("USPS", m[1], `https://tools.usps.com/go/TrackConfirmAction?tLabels=${m[1]}`);
  }
  for (const m of text.matchAll(/\b(96\d{18,20})\b/g)) {
    push("FedEx", m[1], `https://www.fedex.com/fedextrack/?trknbr=${m[1]}`);
  }
  if (hasFedexCtx) {
    for (const m of text.matchAll(/\b(\d{12}|\d{15})\b/g)) {
      push("FedEx", m[1], `https://www.fedex.com/fedextrack/?trknbr=${m[1]}`);
    }
  }
  for (const m of text.matchAll(/\b(JD\d{18})\b/g)) {
    push("DHL", m[1], `https://www.dhl.com/global-en/home/tracking.html?tracking-id=${m[1]}`);
  }
  if (hasDhlCtx) {
    for (const m of text.matchAll(/\b(\d{10})\b/g)) {
      push("DHL", m[1], `https://www.dhl.com/global-en/home/tracking.html?tracking-id=${m[1]}`);
    }
  }
  return out;
}

export function detectPhones(text: string, excludeValues = new Set<string>()): DetectedEntity[] {
  // Match international (+...) or formatted phone numbers like (415) 555-0199 or 415-555-0199
  const re =
    /(?:^|[\s,(])(\+\d{1,3}[\s.-]?(?:\(?\d{2,4}\)?[\s.-]?){2,4}\d{2,4}|\(\d{3}\)[\s.-]?\d{3}[\s.-]\d{4}|\b\d{3}[-.\s]\d{3}[-.\s]\d{4}\b)/g;
  const out: DetectedEntity[] = [];
  let match: RegExpExecArray | null;
  while ((match = re.exec(text)) !== null && out.length < 6) {
    const raw = match[1].trim();
    const digits = raw.replace(/\D/g, "");
    if (digits.length < 7 || digits.length > 15) continue;
    // Exclude dates like 2026-12-12 or tracking numbers
    if (/^\d{4}[-/.]\d{2}[-/.]\d{2}$/.test(raw)) continue;
    if (Array.from(excludeValues).some((v) => v.includes(digits) || digits.includes(v))) {
      continue;
    }
    const telHref = raw.startsWith("+") ? `+${digits}` : digits;
    out.push({
      kind: "phone",
      value: raw,
      label: `Call ${raw}`,
      actionUrl: `tel:${telHref}`,
    });
  }
  return out;
}

export function detectEntities(
  item: Pick<Clip, "kind" | "text" | "otpInfo" | "expiresAtMs" | "otpDismissed">,
  now = Date.now(),
): DetectedEntity[] {
  const entities: DetectedEntity[] = [];
  const seen = new Set<string>();
  const push = (entity: DetectedEntity) => {
    if (entities.length >= MAX_ENTITIES_PER_RECORD) return;
    const key = `${entity.kind}:${entity.value}`;
    if (seen.has(key)) return;
    seen.add(key);
    entities.push(entity);
  };

  if (item.otpInfo && !item.otpDismissed) {
    const otp = item.otpInfo;
    const label = otp.serviceName ? `${otp.serviceName} code` : "Verification code";
    const actionUrl =
      otp.domainHint && !/\s/.test(otp.domainHint)
        ? `https://${otp.domainHint}`
        : undefined;
    push({
      kind: "otp",
      value: otp.normalizedCode,
      label,
      actionUrl,
      metadata: JSON.stringify({
        channel: otp.channel,
        serviceName: otp.serviceName,
        domainHint: otp.domainHint,
        confidence: otp.confidence,
        consumedAtMs: otp.consumedAtMs,
        expiresAtMs: item.expiresAtMs,
      }),
    });
    return entities;
  }

  if (item.kind === "image" || item.kind === "file") {
    return entities;
  }

  const rawText = (item.kind === "html" ? plain(item as Clip) : item.text || "").slice(
    0,
    MAX_DETECT_CHARS,
  );
  const trimmed = rawText.trim();
  if (!trimmed) return entities;

  if (item.kind === "color" || (trimmed.length <= 48 && hexColor(trimmed))) {
    const fmt = formats(trimmed);
    const contrast = colorContrast(trimmed);
    push({
      kind: "color",
      value: fmt.HEX,
      label: `${fmt.HEX} · ${fmt.OKLCH}`,
      metadata: JSON.stringify({
        hex: fmt.HEX,
        rgb: fmt.RGB,
        hsl: fmt.HSL,
        oklch: fmt.OKLCH,
        wcagWhite: `${contrast.vsWhite}:1 (${contrast.whiteGrade})`,
        wcagDark: `${contrast.vsDark}:1 (${contrast.darkGrade})`,
      }),
    });
  }

  for (const jwt of detectJwts(rawText, now)) push(jwt);
  const jsonSummary = detectJsonSummary(trimmed);
  if (jsonSummary) push(jsonSummary);
  for (const u of detectUuids(rawText)) push(u);
  for (const url of detectUrls(rawText)) push(url);
  for (const email of detectEmails(rawText)) push(email);

  const tracking = detectTrackingNumbers(rawText);
  const trackingValues = new Set(tracking.map((e) => e.value));
  for (const t of tracking) push(t);
  for (const phone of detectPhones(rawText, trackingValues)) push(phone);

  return entities;
}

export function classifySmartLens(
  item: Pick<Clip, "kind" | "text" | "otpInfo" | "expiresAtMs" | "otpDismissed"> & {
    smart_lens?: string;
    smartLens?: SmartLens;
  },
): SmartLens {
  if (item.otpInfo && !item.otpDismissed) return "codes";
  if (item.kind === "image") return "media";
  if (item.kind === "file") return "files";
  if (item.kind === "color" || item.kind === "code") return "dev_design";

  const entities = detectEntities(item);
  if (
    entities.some(
      (e) =>
        e.kind === "json" ||
        e.kind === "jwt" ||
        e.kind === "uuid" ||
        e.kind === "color",
    )
  ) {
    return "dev_design";
  }
  if (
    item.kind === "url" ||
    entities.some(
      (e) =>
        e.kind === "email" ||
        e.kind === "phone" ||
        e.kind === "tracking_number",
    )
  ) {
    return "web_contacts";
  }
  return "notes";
}

export function classify(text: string): Kind {
  if (hexColor(text)) return "color";
  if (httpUrl(text.trim()) && !/\s/.test(text.trim())) return "url";
  return language(text) !== "code" ? "code" : "text";
}

export function clip(
  text: string,
  kind = classify(text),
  source = "Browser",
  detectOtp = true,
  space: ClipSpace = "personal",
): Clip {
  const now = Date.now();
  const base: Clip = {
    id: crypto.randomUUID(),
    kind,
    text,
    created: now,
    updated: now,
    pinned: false,
    tags: [],
    space: normalizeClipSpace(space),
    source,
  };
  if (detectOtp && (kind === "text" || kind === "code")) {
    const extracted = detectLocalOtp(text, { channel: "clipboard", now });
    if (extracted) {
      base.kind = "text";
      base.otpInfo = extracted.otpInfo;
      base.expiresAtMs = extracted.expiresAtMs;
    }
  }
  return base;
}

export function clipRevision(item: Pick<Clip, "created" | "updated">) {
  return item.updated ?? item.created;
}

export function clipTimestamp(item: Pick<Clip, "created" | "copied" | "promotedAt">) {
  return Math.max(item.copied ?? item.created, item.promotedAt ?? 0);
}

export function promoteClipInList(
  clips: readonly Clip[],
  id: string,
  now = Date.now(),
): Clip[] {
  const maxTs = clips.reduce((max, item) => Math.max(max, clipTimestamp(item)), 0);
  const bumped = Math.max(now, maxTs + 1);
  let matched = false;
  const next = clips.map((item) => {
    if (item.id !== id) return item;
    matched = true;
    return { ...item, promotedAt: bumped };
  });
  if (!matched) return [...clips];
  return next.sort(
    (a, b) =>
      Number(b.pinned) - Number(a.pinned) ||
      clipTimestamp(b) - clipTimestamp(a),
  );
}

export function fileClip(file: Blob, name: string, space: ClipSpace = "personal") {
  const image = /^image\/(png|jpeg|webp|gif|avif|bmp)$/i.test(file.type);
  return {
    ...clip(name, image ? "image" : "file", "Browser", false, space),
    blob: file,
    sizeBytes: file.size,
    name,
  };
}

// A detached template keeps embedded resources inert, including remote image URLs.
export function plain(item: Pick<Clip, "kind" | "text">) {
  if (item.kind !== "html") return item.text;
  if (typeof document === "undefined")
    return item.text.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();
  const template = document.createElement("template");
  template.innerHTML = item.text;
  template.content
    .querySelectorAll("style,script,iframe,object,template")
    .forEach((node) => node.remove());
  template.content
    .querySelectorAll("br,p,div,li,h1,h2,h3")
    .forEach((node) => node.append("\n"));
  return (template.content.textContent || "").trim();
}

export function formats(text: string) {
  const hex = hexColor(text) || "000000";

  const [r, g, b, a = 255] = (hex.match(/../g) || []).map((x) =>
    parseInt(x, 16),
  );
  const [R, G, B] = [r, g, b].map((x) => x / 255);
  const hi = Math.max(R, G, B),
    lo = Math.min(R, G, B),
    d = hi - lo,
    l = (hi + lo) / 2;
  let h = 0;
  if (d)
    h = hi === R ? (G - B) / d : hi === G ? (B - R) / d + 2 : (R - G) / d + 4;
  const alphaPct = Math.round((a / 255) * 100);
  const alpha = a < 255 ? " / " + alphaPct + "%" : "";
  const [okL, okC, okH] = srgbToOklch(r, g, b);
  return {
    HEX: "#" + hex,
    RGB: `rgb(${r} ${g} ${b}${alpha})`,
    HSL: `hsl(${Math.round((h * 60 + 360) % 360)} ${d ? Math.round((d / (1 - Math.abs(2 * l - 1))) * 100) : 0}% ${Math.round(l * 100)}%${alpha})`,
    OKLCH: `oklch(${(okL * 100).toFixed(1)}% ${okC.toFixed(3)} ${okH.toFixed(1)}${alpha})`,
    Alpha: `${alphaPct}%`,
  };
}

export function colorContrast(text: string) {
  const hex = hexColor(text) || "000000";
  const [r, g, b, a = 255] = (hex.match(/../g) || []).map((x) =>
    parseInt(x, 16),
  );
  const alpha = a / 255;
  const lum = (cr: number, cg: number, cb: number) => {
    const [lr, lg, lb] = [cr, cg, cb].map((v) => {
      const x = v / 255;
      return x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * lr + 0.7152 * lg + 0.0722 * lb;
  };
  const blend = (bg: number) =>
    lum(
      Math.round(r * alpha + bg * (1 - alpha)),
      Math.round(g * alpha + bg * (1 - alpha)),
      Math.round(b * alpha + bg * (1 - alpha)),
    );
  const ratio = (l1: number, l2: number) =>
    Number(((Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05)).toFixed(2));
  const grade = (v: number) =>
    v >= 7 ? "AAA" : v >= 4.5 ? "AA" : v >= 3 ? "AA Large" : "Fail";
  const vsWhite = ratio(blend(255), 1);
  const vsDark = ratio(blend(11), lum(11, 13, 18));
  return {
    vsWhite,
    whiteGrade: grade(vsWhite),
    vsDark,
    darkGrade: grade(vsDark),
  };
}

export function bytes(n: number) {
  if (!Number.isFinite(n) || n <= 0) return "0 B";
  return n < 1024
    ? n + " B"
    : n < 1048576
      ? (n / 1024).toFixed(1) + " KB"
      : n < 1073741824
        ? (n / 1048576).toFixed(1) + " MB"
        : (n / 1073741824).toFixed(1) + " GB";
}

export function transferred(data: DataTransfer, space: ClipSpace = "personal") {
  if (data.files.length)
    return Array.from(data.files, (f) => fileClip(f, f.name, space));
  const html = data.getData("text/html"),
    text = data.getData("text/plain") || data.getData("text/uri-list");
  return html
    ? [clip(html, "html", "Browser", false, space)]
    : text
      ? [clip(text, classify(text), "Browser", true, space)]
      : [];
}

export async function readClipboard(space: ClipSpace = "personal"): Promise<Clip[]> {
  if (!navigator.clipboard)
    throw Error("Paste into the workspace to capture your clipboard.");
  if (navigator.clipboard.read) {
    const result: Clip[] = [];
    for (const item of await navigator.clipboard.read()) {
      const type =
        item.types.find((t) => t.startsWith("image/")) ||
        (item.types.includes("text/html") ? "text/html" : item.types[0]);
      if (!type) continue;
      const blob = await item.getType(type);
      if (type.startsWith("text/"))
        result.push(
          clip(
            await blob.text(),
            type === "text/html" ? "html" : undefined,
            "Browser",
            type !== "text/html",
            space,
          ),
        );
      else
        result.push(
          fileClip(blob, "Clipboard." + (type.split("/")[1] || "bin"), space),
        );
    }
    return result;
  }
  const text = await navigator.clipboard.readText();
  return text ? [clip(text, classify(text), "Browser", true, space)] : [];
}

export async function copyClip(item: Clip, textOnly = false) {
  if (item.otpInfo && !item.otpDismissed) {
    return navigator.clipboard.writeText(item.otpInfo.normalizedCode || item.otpInfo.code);
  }
  if (item.textIsPreview) {
    throw Error("Only a preview is available. Copy the full clip on the sending device.");
  }
  if ((item.kind === "image" || item.kind === "file") && (textOnly || !item.blob)) {
    return navigator.clipboard.writeText(item.name || item.text);
  }
  if (!textOnly && item.blob) {
    if (item.kind === "image" && typeof ClipboardItem !== "undefined") {
      const png =
        item.blob.type === "image/png" ? item.blob : await toPng(item.blob);
      return navigator.clipboard.write([
        new ClipboardItem({ "image/png": png }),
      ]);
    }
    const type = item.blob.type;
    if (typeof ClipboardItem !== "undefined" && ClipboardItem.supports?.(type))
      return navigator.clipboard.write([
        new ClipboardItem({ [type]: item.blob }),
      ]);
    throw Error(
      "This file format needs Download. Copy plain copies the filename.",
    );
  }
  if (!textOnly && item.kind === "html" && typeof ClipboardItem !== "undefined")
    return navigator.clipboard.write([
      new ClipboardItem({
        "text/html": new Blob([item.text], { type: "text/html" }),
        "text/plain": new Blob([plain(item)], { type: "text/plain" }),
      }),
    ]);
  return navigator.clipboard.writeText(plain(item));
}

async function toPng(blob: Blob): Promise<Blob> {
  const bitmap = await createImageBitmap(blob);
  const canvas = document.createElement("canvas");
  canvas.width = bitmap.width;
  canvas.height = bitmap.height;
  const ctx = canvas.getContext("2d");
  if (!ctx) {
    bitmap.close();
    throw Error("2D canvas context is unavailable for image conversion.");
  }
  ctx.drawImage(bitmap, 0, 0);
  bitmap.close();
  return new Promise((resolve, reject) =>
    canvas.toBlob(
      (b) => (b ? resolve(b) : reject(Error("Image conversion failed"))),
      "image/png",
    ),
  );
}

export function downloadName(item: Clip): string | undefined {
  if ((item.kind === "image" || item.kind === "file") && !item.blob) return;
  if (item.kind === "image" && item.lazy && item.blob) {
    // The relay preview can have a different format from the original.
    const ext = item.blob.type === "image/jpeg" ? "jpg" : item.blob.type.slice("image/".length);
    const stem = (item.name || "image").replace(/\.[^.]+$/, "") || "image";
    return stem + "-preview." + ext;
  }
  return item.name || "clip." + (item.kind === "html" ? "html" : "txt");
}

export function download(item: Clip) {
  const name = downloadName(item);
  if (!name) return;
  const blob =
    item.blob ||
    new Blob([item.text], {
      type: item.kind === "html" ? "text/html" : "text/plain",
    });
  const url = URL.createObjectURL(blob),
    link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 30000);
}

const TRACKING_QUERY_KEYS = new Set([
  "fbclid",
  "gclid",
  "dclid",
  "gbraid",
  "wbraid",
  "msclkid",
  "mc_cid",
  "mc_eid",
  "igshid",
  "si",
  "ref",
  "ref_src",
  "ref_url",
  "spm",
  "yclid",
  "_hsenc",
  "_hsmi",
  "mkt_tok",
  "vero_id",
  "oly_enc_id",
  "oly_anon_id",
  "s_cid",
  "twclid",
  "ttclid",
]);

function isTrackingQueryParam(key: string): boolean {
  const lower = key.toLowerCase();
  return lower.startsWith("utm_") || TRACKING_QUERY_KEYS.has(lower);
}

/** Strips UTM and common analytics/tracking query parameters from an HTTP(S) URL. */
export function stripTrackingParams(rawUrl: string): CleanUrlResult {
  const trimmed = String(rawUrl || "").trim();
  const parsed = httpUrl(trimmed);
  if (!parsed) {
    return { url: trimmed, cleaned: false, removedCount: 0, removedParams: [] };
  }
  const removedParams: string[] = [];
  const kept: Array<[string, string]> = [];
  for (const [k, v] of parsed.searchParams.entries()) {
    if (isTrackingQueryParam(k)) {
      removedParams.push(k);
    } else {
      kept.push([k, v]);
    }
  }
  if (!removedParams.length) {
    return { url: parsed.href, cleaned: false, removedCount: 0, removedParams: [] };
  }
  const next = new URL(parsed.href);
  next.search = "";
  for (const [k, v] of kept) {
    next.searchParams.append(k, v);
  }
  return {
    url: next.href,
    cleaned: true,
    removedCount: removedParams.length,
    removedParams,
  };
}

export function cleanUrl(rawUrl: string): string {
  return stripTrackingParams(rawUrl).url;
}

/** Returns pretty-printed JSON (2-space indent) if the input is a valid JSON object or array. */
export function prettifyJson(rawText: string): string | undefined {
  const trimmed = String(rawText || "").trim();
  if (
    !((trimmed.startsWith("{") && trimmed.endsWith("}")) ||
      (trimmed.startsWith("[") && trimmed.endsWith("]")))
  ) {
    return undefined;
  }
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (parsed !== null && typeof parsed === "object") {
      return JSON.stringify(parsed, null, 2);
    }
  } catch {
    /* Not valid JSON */
  }
  return undefined;
}

/** Formats a detected color into a clean CSS custom property declaration. */
export function colorCssVar(text: string, tokenName = "color-swatch"): string {
  const fmt = formats(text);
  const slug = tokenName
    .toLowerCase()
    .replace(/[^a-z0-9-]+/g, "-")
    .replace(/^-+|-+$/g, "") || "color-swatch";
  return `--${slug}: ${fmt.HEX};`;
}

export const DEFAULT_AUTO_SYNC_LIMIT_BYTES = 10 * 1024 * 1024;

/**
 * Derives the v2.0 12px Translucent Circular Delivery Receipt state (`local` | `online` | `limit` | `all`)
 * plus progressive-disclosure breakdown metadata per DESIGN.md §3.2b.
 */
export function deriveReceiptState(
  item: Pick<
    Clip,
    | "kind"
    | "lazy"
    | "sizeBytes"
    | "blob"
    | "source"
    | "ackedPeerIds"
    | "circlePeerCount"
    | "syncedViaRelay"
    | "fromDesktop"
  > & { size?: number },
  context: ReceiptContext = {},
): ReceiptInfo {
  const localName = context.localDeviceName || "This browser";
  const limitBytes = context.autoSyncLimitBytes ?? DEFAULT_AUTO_SYNC_LIMIT_BYTES;
  const itemBytes = item.sizeBytes ?? item.size ?? item.blob?.size ?? 0;
  const isOverLimit =
    Boolean(item.lazy) ||
    ((item.kind === "file" || item.kind === "image") &&
      limitBytes > 0 &&
      itemBytes > limitBytes &&
      !item.blob);

  if (isOverLimit) {
    const originName =
      item.source && !["Browser", "Sample"].includes(item.source)
        ? item.source.replace(/^Circle · /, "")
        : "Origin device";
    return {
      state: "limit",
      label: "Held above auto-sync limit",
      shortLabel: itemBytes > 0 ? `Lazy · ${bytes(itemBytes)}` : "Metadata only",
      detail:
        itemBytes > 0
          ? `Metadata received · ${bytes(itemBytes)} exceeds auto-sync limit`
          : "Metadata received · Payload held on origin device until downloaded",
      devices: [
        { name: originName, status: "Origin · Cached", state: "all" },
        { name: localName, status: "Lazy (> limit)", state: "limit" },
      ],
    };
  }

  const ackedIds = Array.isArray(item.ackedPeerIds) ? item.ackedPeerIds : [];
  const circleSize = item.circlePeerCount ?? context.circleSize ?? 0;

  if (ackedIds.length > 0) {
    if (circleSize > 0 && ackedIds.length >= circleSize) {
      return {
        state: "all",
        label: "Delivered to all your devices",
        shortLabel: `${ackedIds.length}/${circleSize} Circle`,
        detail: `100% of Circle confirmed receipt (${ackedIds.length}/${circleSize})`,
        devices: [
          { name: localName, status: "Cached · local", state: "all" },
          ...ackedIds.map((peer) => ({
            name: peer,
            status: "Cached · acked",
            state: "all" as ReceiptState,
          })),
        ],
      };
    }
    const pendingCount = Math.max(0, circleSize - ackedIds.length);
    return {
      state: "online",
      label: "Delivered to online peers",
      shortLabel:
        circleSize > 0
          ? `${ackedIds.length}/${circleSize} online`
          : `${ackedIds.length} online`,
      detail:
        pendingCount > 0
          ? `Delivered to ${ackedIds.length} online ${ackedIds.length === 1 ? "peer" : "peers"} · ${pendingCount} not yet confirmed`
          : `Delivered to ${ackedIds.length} online ${ackedIds.length === 1 ? "peer" : "peers"}`,
      devices: [
        { name: localName, status: "Cached · local", state: "all" },
        ...ackedIds.map((peer) => ({
          name: peer,
          status: "Cached · online",
          state: "online" as ReceiptState,
        })),
        ...(pendingCount > 0
          ? [
              {
                name: pendingCount === 1 ? "1 other device" : `${pendingCount} other devices`,
                status: "Not yet confirmed",
                state: "local" as ReceiptState,
              },
            ]
          : []),
      ],
    };
  }

  // Each receipt states only what this program has seen happen. A relay upload
  // is not delivery: no UniSync app reads what a browser uploads yet.
  const here = (state: ReceiptState, status: string) => ({ name: localName, status, state });
  if (item.fromDesktop) {
    return {
      state: "online",
      label: "Held by UniSync Desktop",
      shortLabel: "On desktop",
      detail: "Read from UniSync Desktop on this computer",
      devices: [{ name: "UniSync Desktop", status: "Has this clip", state: "online" }],
    };
  }
  if (item.syncedViaRelay) {
    const received = Boolean(item.source?.startsWith("Circle"));
    return {
      state: received ? "online" : "local",
      label: received ? "Received from the relay" : "Uploaded to the relay",
      shortLabel: received ? "From relay" : "On relay",
      detail: received
        ? "Read from your relay mailbox"
        : "Browsers using the same key can read it. UniSync apps cannot yet.",
      devices: [here("local", "Saved here")],
    };
  }
  if (context.desktopActive) {
    return {
      state: "local",
      label: "Saved in this browser",
      shortLabel: "In browser",
      detail: "Kept in this browser. UniSync Desktop is running.",
      devices: [here("local", "Saved here")],
    };
  }
  return {
    state: "local",
    label: "Saved in this browser",
    shortLabel: "This browser",
    detail: context.relayConnected
      ? "Kept in this browser. Not uploaded to the relay."
      : "Kept in this browser only",
    devices: [here("local", "Saved here")],
  };
}

/** Single-line scannable headline for collapsed Zero-Eye-Travel stream rows. */
export function clipHeadline(
  item: Pick<
    Clip,
    "kind" | "text" | "name" | "otpInfo" | "otpDismissed" | "imageWidth" | "imageHeight" | "sizeBytes" | "blob"
  >,
): string {
  if (item.otpInfo && !item.otpDismissed) {
    const formatted = formatOtpCode(item.otpInfo.normalizedCode || item.otpInfo.code);
    return item.otpInfo.serviceName
      ? `${formatted} · ${item.otpInfo.serviceName}`
      : `${formatted} · Verification code`;
  }
  if (item.kind === "color") {
    const fmt = formats(item.text);
    return `${fmt.HEX} · ${fmt.OKLCH}`;
  }
  if (item.kind === "url") {
    const u = httpUrl(item.text);
    if (u) {
      const pathPart = u.pathname === "/" && !u.search ? "" : u.pathname + u.search;
      return middleTruncate(u.hostname + pathPart, 62);
    }
    return middleTruncate(item.text.trim(), 62);
  }
  if (item.kind === "image") {
    const name = middleTruncate(item.name || item.text || "Clipboard image", 42);
    const dims =
      item.imageWidth && item.imageHeight
        ? `${item.imageWidth}×${item.imageHeight}`
        : "";
    return dims ? `${name} · ${dims}` : name;
  }
  if (item.kind === "file") {
    const name = middleTruncate(item.name || item.text || "Attachment", 44);
    const sz = item.sizeBytes ?? item.blob?.size ?? 0;
    return sz > 0 ? `${name} · ${bytes(sz)}` : name;
  }
  const jwt = decodeJwtPreview(item.text);
  if (jwt) {
    const expState = jwt.expired === true ? "Expired" : jwt.expired === false ? "Active" : "Token";
    return `JWT (${jwt.alg}) · ${expState}${jwt.sub ? ` · ${jwt.sub}` : ""}`;
  }
  const sourceText = item.kind === "html" ? plain(item as Clip) : item.text;
  const firstLine =
    sourceText
      .split(/\r?\n/)
      .map((line) => line.trim())
      .find(Boolean) || sourceText.trim();
  return middleTruncate(firstLine || "Empty clip", 72);
}

export interface QuickActionSpec {
  id:
    | "copy-burn-otp"
    | "copy-clean-url"
    | "copy-hex"
    | "download"
    | "copy-json-pretty"
    | "copy-plain"
    | "copy";
  label: string;
}

/** Dynamic per-type 1-click hover quick-action pill for collapsed stream rows. */
export function getPrimaryQuickAction(
  item: Pick<Clip, "kind" | "text" | "otpInfo" | "otpDismissed" | "lazy" | "blob">,
): QuickActionSpec {
  if (item.otpInfo && !item.otpDismissed) {
    return { id: "copy-burn-otp", label: "Copy and delete" };
  }
  if (item.kind === "color") {
    return { id: "copy-hex", label: "Copy HEX" };
  }
  if (item.kind === "url") {
    if (stripTrackingParams(item.text).cleaned) {
      return { id: "copy-clean-url", label: "Clean URL" };
    }
    return { id: "copy", label: "Copy URL" };
  }
  if ((item.kind === "file" || item.kind === "image") && !item.blob) {
    return { id: "copy-plain", label: "Copy name" };
  }
  if (item.kind === "file") {
    return { id: "download", label: "Download" };
  }
  if (item.kind === "image") {
    return { id: "copy", label: item.lazy ? "Copy preview" : "Copy PNG" };
  }
  if (item.kind === "code") {
    const lang = language(item.text);
    if (lang === "json" && prettifyJson(item.text)) {
      return { id: "copy-json-pretty", label: "Prettify JSON" };
    }
    const langLabels: Record<string, string> = {
      javascript: "Copy JS",
      rust: "Copy Rust",
      python: "Copy Python",
      sql: "Copy SQL",
      shell: "Copy Shell",
      json: "Copy JSON",
      code: "Copy Code",
    };
    return { id: "copy", label: langLabels[lang] || "Copy Code" };
  }
  if (item.kind === "html") {
    return { id: "copy", label: "Copy Rich" };
  }
  if (prettifyJson(item.text)) {
    return { id: "copy-json-pretty", label: "Prettify JSON" };
  }
  return { id: "copy", label: "Copy" };
}
