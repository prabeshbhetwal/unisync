import { attachmentLimit, UNLIMITED_ATTACHMENT_BYTES } from "./clipboard-policy";
import { inspectJsonText, parseJwtEntity } from "./smart";
import type {
  ClipboardDownloadPolicyState,
  ColorInfoDto,
  PasteItemDto,
} from "./types";

const MIB_BYTES = 1024 * 1024;
const LIMIT_PRESETS_MIB = [10, 25, 50, 100, 250, 500] as const;

const TRACKING_PARAMS = new Set([
  "fbclid",
  "gclid",
  "dclid",
  "gbraid",
  "wbraid",
  "msclkid",
  "mc_cid",
  "mc_eid",
  "igshid",
  "yclid",
  "vero_id",
  "_hsenc",
  "_hsmi",
  "hsctatracking",
  "ref_src",
  "ref_url",
  "spm",
  "mkt_tok",
]);

/** Parameters that only track on specific sites and carry meaning elsewhere. */
const SITE_TRACKING_PARAMS: readonly { param: string; hosts: RegExp }[] = [
  { param: "si", hosts: /(^|\.)(youtube\.com|youtu\.be|youtube-nocookie\.com|spotify\.com)$/i },
];

function isTrackingParam(name: string, hostname: string): boolean {
  return name.startsWith("utm_") || TRACKING_PARAMS.has(name) ||
    SITE_TRACKING_PARAMS.some(rule => rule.param === name && rule.hosts.test(hostname));
}

export interface CleanUrlResult {
  cleanUrl: string;
  removedParams: string[];
  changed: boolean;
  hostname: string | null;
}

/** Strips common marketing & analytics tracking query params (`utm_*`, `fbclid`, `gclid`, etc.) locally. */
export function stripTrackingParams(rawUrl: string): CleanUrlResult {
  const trimmed = rawUrl.trim();
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return { cleanUrl: trimmed, removedParams: [], changed: false, hostname: null };
    }
    const removedParams: string[] = [];
    const keys = Array.from(parsed.searchParams.keys());
    for (const key of keys) {
      const lower = key.toLowerCase();
      if (isTrackingParam(lower, parsed.hostname)) {
        if (!removedParams.includes(key)) removedParams.push(key);
        parsed.searchParams.delete(key);
      }
    }
    const cleanUrl = parsed.toString();
    return {
      cleanUrl,
      removedParams,
      changed: removedParams.length > 0 && cleanUrl !== trimmed,
      hostname: parsed.hostname,
    };
  } catch {
    return { cleanUrl: trimmed, removedParams: [], changed: false, hostname: null };
  }
}

export interface ColorFormatBundle {
  hex: string;
  oklch: string;
  rgb: string;
  hsl: string;
  cssVar: string;
  alpha: string;
  ordered: readonly [string, string, string, string];
}

/** Formats a color into HEX, OKLCH, RGB, HSL, and CSS custom property formats. */
export function formatColorModes(color: ColorInfoDto): ColorFormatBundle {
  const srgb = [color.r, color.g, color.b].map(channel => channel / 255);
  const [red, green, blue] = srgb;
  const max = Math.max(...srgb);
  const min = Math.min(...srgb);
  const delta = max - min;
  const lightness = (max + min) / 2;
  const saturation = delta === 0 ? 0 : delta / (1 - Math.abs(2 * lightness - 1));
  let hue = 0;
  if (delta > 0) {
    if (max === red) hue = (green - blue) / delta;
    else if (max === green) hue = (blue - red) / delta + 2;
    else hue = (red - green) / delta + 4;
  }

  const [r, g, b] = srgb.map(x => (x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4));
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  const L = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
  const a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
  const y = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
  const chroma = Math.hypot(a, y);
  const angle = chroma < 0.0001 ? 0 : ((Math.atan2(y, a) * 180) / Math.PI + 360) % 360;
  const alpha = Math.max(0, Math.min(1, color.a / 255));
  const suffix = alpha < 1 ? ` / ${alpha.toFixed(2)}` : "";

  const hex = color.hex.toUpperCase();
  const oklch = `oklch(${L.toFixed(2)} ${chroma.toFixed(2)} ${Math.round(angle)}${suffix})`;
  const rgb = alpha < 1
    ? `rgb(${color.r} ${color.g} ${color.b} / ${alpha.toFixed(2)})`
    : `rgb(${color.r}, ${color.g}, ${color.b})`;
  const hsl = `hsl(${Math.round((hue * 60 + 360) % 360)} ${Math.round(saturation * 100)}% ${Math.round(lightness * 100)}%${suffix})`;
  const cssVar = `--color-${hex.replace(/^#/, "").toLowerCase()}: ${hex};`;

  return {
    hex,
    oklch,
    rgb,
    hsl,
    cssVar,
    alpha: `${Math.round(alpha * 100)}%`,
    ordered: [hex, oklch, rgb, cssVar] as const,
  };
}

function formatCompactSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < MIB_BYTES) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * MIB_BYTES) return `${(bytes / MIB_BYTES).toFixed(1)} MB`;
  return `${(bytes / (1024 * MIB_BYTES)).toFixed(1)} GB`;
}

/** Chooses the next clean auto-sync limit (in bytes) above both the current limit and the item's size. */
export function nextDownloadLimitBytes(currentLimitBytes: number, itemSizeBytes: number): number {
  const floorBytes = Math.max(currentLimitBytes, itemSizeBytes);
  for (const presetMib of LIMIT_PRESETS_MIB) {
    const candidate = presetMib * MIB_BYTES;
    if (candidate >= floorBytes && candidate > currentLimitBytes) {
      return candidate;
    }
  }
  const neededMib = Math.ceil((floorBytes / MIB_BYTES + 1) / 50) * 50;
  return Math.max(25, neededMib) * MIB_BYTES;
}

export type SmartActionKind =
  | "file"
  | "otp"
  | "color"
  | "image"
  | "code"
  | "url"
  | "jwt"
  | "json"
  | "rich"
  | "contact"
  | "text";

export type SmartActionId =
  | "file-download"
  | "file-open"
  | "file-keep"
  | "file-raise-limit"
  | "file-copy"
  | "otp-burn"
  | "otp-copy"
  | "otp-dismiss"
  | "color-copy"
  | "color-hex"
  | "color-oklch"
  | "color-rgb"
  | "color-css"
  | "img-ocr"
  | "img-copy"
  | "img-keep"
  | "img-view"
  | "code-paste"
  | "code-plain"
  | "code-md"
  | "url-clean"
  | "url-open"
  | "url-md"
  | "url-raw"
  | "jwt-decode"
  | "jwt-copy"
  | "json-pretty"
  | "json-minify"
  | "rich-copy"
  | "rich-plain"
  | "contact-action"
  | "text-copy"
  | "text-paste"
  | "open-inspector"
  | "edit-item";

export interface SmartActionChip {
  id: SmartActionId;
  label: string;
  primary?: boolean;
  active?: boolean;
  danger?: boolean;
  detail?: string;
}

export interface SmartActionOption {
  id: SmartActionId;
  title: string;
  subtitle: string;
}

export interface SmartActionSpec {
  kind: SmartActionKind;
  label: string;
  shortLabel: string;
  primaryAction: SmartActionId;
  isOverLimit: boolean;
  raiseLimitBytes: number | null;
  raiseLimitLabel: string | null;
  cleanUrl: CleanUrlResult | null;
  colorFormats: ColorFormatBundle | null;
  chips: SmartActionChip[];
  options: SmartActionOption[];
}

function capitalizeLang(lang: string | null | undefined): string {
  if (!lang) return "Code";
  const clean = lang.trim();
  if (!clean) return "Code";
  const map: Record<string, string> = {
    ts: "TypeScript",
    tsx: "TSX",
    js: "JavaScript",
    jsx: "JSX",
    rs: "Rust",
    rust: "Rust",
    py: "Python",
    python: "Python",
    sh: "Shell",
    bash: "Bash",
    sql: "SQL",
    json: "JSON",
    html: "HTML",
    css: "CSS",
    swift: "Swift",
    kt: "Kotlin",
    kotlin: "Kotlin",
    go: "Go",
  };
  return map[clean.toLowerCase()] ?? clean[0].toUpperCase() + clean.slice(1);
}

/** Detects the primary smart action kind for a clipboard item. */
export function detectSmartKind(item: PasteItemDto): SmartActionKind {
  if (item.otp_info) return "otp";
  if (item.primary_type === "File") return "file";
  if (item.primary_type === "Image") return "image";
  if (item.primary_type === "Color" && item.color_info) return "color";
  if (item.primary_type === "Url") return "url";
  if (item.primary_type === "Html" || item.primary_type === "Rtf" || Boolean(item.html_content)) {
    return "rich";
  }
  const entities = item.detected_entities ?? [];
  const jwtEnt = entities.find(e => e.kind === "jwt");
  if (jwtEnt && parseJwtEntity(jwtEnt)) return "jwt";
  if (inspectJsonText(item.preview_text)) return "json";
  if (item.is_code_snippet) return "code";
  if (entities.some(e => (e.kind === "email" || e.kind === "phone" || e.kind === "tracking_number") && e.action_url)) {
    return "contact";
  }
  return "text";
}

/** Builds the complete dynamic smart-action spec (quick-action pill, inline chips, and Shelf split menu). */
export function getSmartActionSpec(
  item: PasteItemDto,
  options: {
    policy?: ClipboardDownloadPolicyState | null;
    colorFmtIndex?: number;
    ocrExtracted?: boolean;
    jwtDecoded?: boolean;
    jsonPretty?: boolean;
    nativeClipboard?: boolean;
  } = {},
): SmartActionSpec {
  const kind = detectSmartKind(item);
  const colorFmtIndex = Math.max(0, Math.min(3, options.colorFmtIndex ?? 0));
  const nativeClipboard = options.nativeClipboard ?? true;
  const limit = attachmentLimit(options.policy?.effective);
  const exceedsLimit = !item.blob_cached_locally && limit !== null && item.total_size_bytes > limit;
  const suggested = exceedsLimit ? nextDownloadLimitBytes(limit, item.total_size_bytes) : null;
  const higherLimit = suggested && suggested < UNLIMITED_ATTACHMENT_BYTES ? suggested : null;

  if (kind === "file") {
    const sizeText = formatCompactSize(item.total_size_bytes);
    const raiseLimitBytes = higherLimit;
    const raiseLimitLabel = raiseLimitBytes
      ? `${Math.round(raiseLimitBytes / MIB_BYTES)} MB`
      : null;
    const name = item.file_name || item.file_entries[0]?.relative_path || "file";
    const ext = name.includes(".") ? name.split(".").at(-1)?.toUpperCase().slice(0, 6) : null;

    if (!item.blob_cached_locally) {
      const chips: SmartActionChip[] = [
        { id: "file-download", label: `Download ${sizeText}`, primary: true },
        { id: "file-keep", label: "Keep offline" },
      ];
      if (raiseLimitLabel) {
        chips.push({ id: "file-raise-limit", label: `Raise limit to ${raiseLimitLabel}` });
      }
      if (nativeClipboard) {
        chips.push({ id: "file-copy", label: "Copy file" });
      }
      return {
        kind,
        label: `Download (${sizeText})`,
        shortLabel: "Download",
        primaryAction: "file-download",
        isOverLimit: exceedsLimit,
        raiseLimitBytes,
        raiseLimitLabel,
        cleanUrl: null,
        colorFormats: null,
        chips,
        options: [
          { id: "file-download", title: "Download to this device", subtitle: `${sizeText}` },
          { id: "file-keep", title: "Download and keep offline", subtitle: "Stays on this device" },
          ...(raiseLimitLabel
            ? [{ id: "file-raise-limit" as const, title: `Raise the download limit to ${raiseLimitLabel}`, subtitle: "Downloads files this size by itself" }]
            : []),
        ],
      };
    }

    const openVerb = ext ? `Open ${ext}` : "Open file";
    const chips: SmartActionChip[] = [
      { id: "file-open", label: openVerb, primary: true },
      { id: "file-download", label: "Save a copy" },
    ];
    if (!item.kept_offline) {
      chips.push({ id: "file-keep", label: "Keep offline" });
    }
    if (nativeClipboard) {
      chips.push({ id: "file-copy", label: "Copy file" });
    }
    return {
      kind,
      label: openVerb,
      shortLabel: openVerb,
      primaryAction: "file-open",
      isOverLimit: false,
      raiseLimitBytes: null,
      raiseLimitLabel: null,
      cleanUrl: null,
      colorFormats: null,
      chips,
      options: [
        { id: "file-open", title: `Open ${name}`, subtitle: "On this device" },
        { id: "file-download", title: "Save a copy to Downloads", subtitle: sizeText },
        ...(!item.kept_offline
          ? [{ id: "file-keep" as const, title: "Keep offline", subtitle: "Stays on this device" }]
          : []),
      ],
    };
  }

  if (kind === "otp") {
    return {
      kind,
      label: "Paste and delete",
      shortLabel: "Paste and delete",
      primaryAction: "otp-burn",
      isOverLimit: false,
      raiseLimitBytes: null,
      raiseLimitLabel: null,
      cleanUrl: null,
      colorFormats: null,
      chips: [
        { id: "otp-burn", label: "Paste and delete", primary: true },
        { id: "otp-copy", label: "Copy only" },
        { id: "otp-dismiss", label: "Dismiss everywhere" },
      ],
      options: [
        { id: "otp-burn", title: "Paste and delete everywhere", subtitle: "Pastes it, then deletes it on all your devices" },
        { id: "otp-copy", title: "Copy and keep", subtitle: "Stays until it expires" },
        { id: "otp-dismiss", title: "Not a code", subtitle: "Dismisses it on all your devices" },
      ],
    };
  }

  if (kind === "color" && item.color_info) {
    const colorFormats = formatColorModes(item.color_info);
    const activeVal = colorFormats.ordered[colorFmtIndex] ?? colorFormats.hex;
    const shortLabels = ["Copy HEX", "Copy OKLCH", "Copy RGB", "Copy CSS"] as const;
    return {
      kind,
      label: `Copy ${activeVal.split(":")[0]}`,
      shortLabel: shortLabels[colorFmtIndex] ?? "Copy HEX",
      primaryAction: "color-copy",
      isOverLimit: false,
      raiseLimitBytes: null,
      raiseLimitLabel: null,
      cleanUrl: null,
      colorFormats,
      chips: [
        { id: "color-hex", label: "HEX", active: colorFmtIndex === 0 },
        { id: "color-oklch", label: "OKLCH", active: colorFmtIndex === 1 },
        { id: "color-rgb", label: "RGB", active: colorFmtIndex === 2 },
        { id: "color-css", label: "CSS variable", active: colorFmtIndex === 3 },
      ],
      options: [
        { id: "color-hex", title: "Copy HEX", subtitle: colorFormats.hex },
        { id: "color-oklch", title: "Copy OKLCH", subtitle: colorFormats.oklch },
        { id: "color-rgb", title: "Copy RGB", subtitle: colorFormats.rgb },
        { id: "color-css", title: "Copy CSS variable", subtitle: colorFormats.cssVar },
      ],
    };
  }

  if (kind === "image") {
    const hasOcr = Boolean(options.ocrExtracted || item.ocr_text);
    const fmt = item.mime_type?.split("/")[1]?.toUpperCase() || "PNG";
    const dims =
      item.image_width && item.image_height
        ? `${item.image_width} × ${item.image_height}`
        : formatCompactSize(item.total_size_bytes);
    const chips: SmartActionChip[] = [
      { id: "img-ocr", label: hasOcr ? "Copy the text" : "Extract text", primary: true },
      { id: "img-copy", label: `Copy ${fmt}` },
      { id: "img-view", label: "View full size" },
    ];
    if (!item.kept_offline) {
      chips.push({ id: "img-keep", label: "Keep offline" });
    }
    return {
      kind,
      label: hasOcr ? "Copy the text" : "Extract text",
      shortLabel: hasOcr ? "Copy text" : "Extract text",
      primaryAction: "img-ocr",
      isOverLimit: exceedsLimit,
      raiseLimitBytes: higherLimit,
      raiseLimitLabel: null,
      cleanUrl: null,
      colorFormats: null,
      chips,
      options: [
        { id: "img-ocr", title: hasOcr ? "Copy the text in this image" : "Extract text", subtitle: "Done on this device" },
        { id: "img-copy", title: `Copy ${fmt}`, subtitle: dims },
        { id: "img-view", title: "View full size", subtitle: "Zoom, select and copy" },
        ...(!item.kept_offline
          ? [{ id: "img-keep" as const, title: "Keep offline", subtitle: "Stays on this device" }]
          : []),
      ],
    };
  }

  if (kind === "code") {
    const lang = capitalizeLang(item.code_language);
    const fence = (item.code_language || "").toLowerCase();
    return {
      kind,
      label: `Paste ${lang}`,
      shortLabel: `Paste ${lang}`,
      primaryAction: "code-paste",
      isOverLimit: false,
      raiseLimitBytes: null,
      raiseLimitLabel: null,
      cleanUrl: null,
      colorFormats: null,
      chips: [
        { id: "code-paste", label: `Paste ${lang}`, primary: true },
        { id: "code-plain", label: "Plain text" },
        { id: "code-md", label: "Markdown code block" },
        { id: "edit-item", label: "Edit" },
      ],
      options: [
        { id: "code-paste", title: `Paste ${lang}`, subtitle: "Keeps formatting" },
        { id: "code-plain", title: "Copy as plain text", subtitle: "Without formatting" },
        { id: "code-md", title: "Copy as Markdown code block", subtitle: `\`\`\`${fence || "code"} … \`\`\`` },
      ],
    };
  }

  if (kind === "url") {
    const cleanUrl = stripTrackingParams(item.preview_text);
    const chips: SmartActionChip[] = [
      {
        id: "url-clean",
        label: cleanUrl.changed
          ? "Copy clean link"
          : "Copy clean link",
        primary: true,
      },
      { id: "url-open", label: "Open" },
      { id: "url-md", label: "Markdown link" },
    ];
    if (cleanUrl.changed) {
      chips.push({ id: "url-raw", label: "Copy original link" });
    }
    return {
      kind,
      label: cleanUrl.changed ? "Copy clean link" : "Copy link",
      shortLabel: cleanUrl.changed ? "Clean link" : "Copy link",
      primaryAction: "url-clean",
      isOverLimit: false,
      raiseLimitBytes: null,
      raiseLimitLabel: null,
      cleanUrl,
      colorFormats: null,
      chips,
      options: [
        {
          id: "url-clean",
          title: cleanUrl.changed ? "Copy without tracking" : "Copy link",
          subtitle: cleanUrl.hostname || cleanUrl.cleanUrl.slice(0, 32),
        },
        { id: "url-open", title: "Open in browser", subtitle: "In your default browser" },
        { id: "url-md", title: "Copy as Markdown link", subtitle: "[title](url)" },
      ],
    };
  }

  if (kind === "jwt") {
    const decoded = Boolean(options.jwtDecoded);
    return {
      kind,
      label: decoded ? "Copy contents" : "Read token",
      shortLabel: decoded ? "Copy contents" : "Read token",
      primaryAction: "jwt-decode",
      isOverLimit: false,
      raiseLimitBytes: null,
      raiseLimitLabel: null,
      cleanUrl: null,
      colorFormats: null,
      chips: [
        { id: "jwt-decode", label: decoded ? "Copy contents" : "Read token", primary: true },
        { id: "jwt-copy", label: "Copy token" },
      ],
      options: [
        { id: "jwt-decode", title: "Read token", subtitle: "Done on this device" },
        { id: "jwt-copy", title: "Copy token", subtitle: "The original text" },
      ],
    };
  }

  if (kind === "json") {
    const pretty = options.jsonPretty ?? true;
    return {
      kind,
      label: "Format JSON",
      shortLabel: "Format",
      primaryAction: "json-pretty",
      isOverLimit: false,
      raiseLimitBytes: null,
      raiseLimitLabel: null,
      cleanUrl: null,
      colorFormats: null,
      chips: [
        { id: "json-pretty", label: "Format JSON", primary: true, active: pretty },
        { id: "json-minify", label: "Compact JSON", active: !pretty },
        { id: "edit-item", label: "Edit" },
      ],
      options: [
        { id: "json-pretty", title: "Copy formatted JSON", subtitle: "Easy to read" },
        { id: "json-minify", title: "Copy compact JSON", subtitle: "On one line" },
      ],
    };
  }

  if (kind === "rich") {
    return {
      kind,
      label: "Copy with formatting",
      shortLabel: "Copy",
      primaryAction: "rich-copy",
      isOverLimit: false,
      raiseLimitBytes: null,
      raiseLimitLabel: null,
      cleanUrl: null,
      colorFormats: null,
      chips: [
        { id: "rich-copy", label: "Copy with formatting", primary: true },
        { id: "rich-plain", label: "Plain text" },
        { id: "edit-item", label: "Edit" },
      ],
      options: [
        { id: "rich-copy", title: "Copy with formatting", subtitle: "Keeps formatting" },
        { id: "rich-plain", title: "Copy plain text", subtitle: "Without formatting" },
      ],
    };
  }

  if (kind === "contact") {
    const first = (item.detected_entities ?? []).find(
      e => (e.kind === "email" || e.kind === "phone" || e.kind === "tracking_number") && e.action_url,
    );
    const verb =
      first?.kind === "email"
        ? "Write an email"
        : first?.kind === "phone"
          ? "Call"
          : "Track";
    const shortVerb =
      first?.kind === "email" ? "Email" : first?.kind === "phone" ? "Call" : "Track";
    return {
      kind,
      label: verb,
      shortLabel: shortVerb,
      primaryAction: "contact-action",
      isOverLimit: false,
      raiseLimitBytes: null,
      raiseLimitLabel: null,
      cleanUrl: null,
      colorFormats: null,
      chips: [
        { id: "contact-action", label: verb, primary: true },
        { id: "text-copy", label: "Copy" },
      ],
      options: [
        { id: "contact-action", title: verb, subtitle: first?.label || first?.value || "" },
        { id: "text-copy", title: "Copy text", subtitle: "Plain text" },
      ],
    };
  }

  return {
    kind: "text",
    label: nativeClipboard ? "Copy text" : "Copy",
    shortLabel: "Copy",
    primaryAction: "text-copy",
    isOverLimit: false,
    raiseLimitBytes: null,
    raiseLimitLabel: null,
    cleanUrl: null,
    colorFormats: null,
    chips: [
      { id: "text-copy", label: "Copy", primary: true },
      ...(nativeClipboard ? [{ id: "text-paste" as const, label: "Paste" }] : []),
      { id: "edit-item", label: "Edit" },
    ],
    options: [
      { id: "text-copy", title: "Copy", subtitle: "Plain text" },
      ...(nativeClipboard
        ? [{ id: "text-paste" as const, title: "Paste", subtitle: "Into the app you were using" }]
        : []),
    ],
  };
}
