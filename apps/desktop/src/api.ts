import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { lastCopiedMs } from "./types";
import type {
  ClipSendResult,
  AmbientHudStateDto,
  Appearance,
  Arrival,
  ClipboardDownloadPolicy,
  ClipboardDownloadPolicyState,
  ClipKind,
  DeviceHitCountDto,
  DeviceSpaceRole,
  DeviceTabDto,
  DeviceTabPrefUpdate,
  DiscoveredPeerDto,
  EligibleRemoteControllerDto,
  FileTransferDto,
  HistoryPageDto,
  HistorySummary,
  HotkeyPrefsDto,
  ImapOtpConfigInputDto,
  ImapOtpSummaryDto,
  ImapTestResultDto,
  NativeHostRegistrationDto,
  OtpArrivalEventDto,
  OtpCaptureInputDto,
  OtpCaptureStatusDto,
  OtpConfigDto,
  OtpExpiredEventDto,
  OverlayMode,
  OverlayOpenPayload,
  WorkOverlayOpen,
  PairingJoinDetails,
  PairingOfferDto,
  PasteItemDto,
  PasteStackItemDto,
  PasteStackResultDto,
  PasteStackMode,
  PasteStackStateDto,
  PasteType,
  PeerDto,
  PluginDto,
  RemoteControlGrantDto,
  RemoteControlGrantsStateDto,
  RemoteControlScope,
  RemoteSettingsChangedEventDto,
  RevokeRemoteControlGrantDto,
  ShelfPopoverMode,
  ShelfTabStateDto,
  ShieldFindingDto,
  SmartLens,
  SpaceId,
  SpaceRoutingRuleDto,
  SpaceScope,
  SpacesStateDto,
  StatusDto,
  TeamArrivalOfferDto,
  TeamCircleDto,
  TeamDispatchBatchReceiptDto,
  TeamDispatchPlanDto,
  TeamInboxBundleDto,
  TeamInboxItemDto,
  TeamJoinPolicy,
  TeamTtlMode,
  UpdateCheckDto,
  UpdateProgressDto,
} from "./types";

// =============================================================================
// Plane 3 — Deterministic 8-Slot Device Hardware Tint Palette (CD-13)
// =============================================================================

export interface DeviceTintSpec {
  slot: number;
  name: string;
  dark: string;
  light: string;
}

export const DEVICE_TINTS: readonly DeviceTintSpec[] = [
  { slot: 0, name: "Periwinkle", dark: "#8EA0FF", light: "#3F4CD3" },
  { slot: 1, name: "Coral Copper", dark: "#FB9A65", light: "#B84B14" },
  { slot: 2, name: "Orchid Violet", dark: "#C49BFF", light: "#6D3CC9" },
  { slot: 3, name: "Sage Mint", dark: "#7CE8B4", light: "#1F7A52" },
  { slot: 4, name: "Warm Gold", dark: "#E8C66A", light: "#8F6A08" },
  { slot: 5, name: "Blush Pink", dark: "#F59CC0", light: "#B0356B" },
  { slot: 6, name: "Sky Glacier", dark: "#8AC4FF", light: "#2563EB" },
  { slot: 7, name: "Titanium Slate", dark: "#A6B3C7", light: "#475569" },
] as const;

/** Teammate routing badge slots (never raw Team Cyan). */
export const TEAM_ASSIGNMENT_SLOTS = [0, 1, 2, 4, 5, 6] as const;

function hashStringToByte(input: string): number {
  let h = 2166136261 >>> 0;
  for (let i = 0; i < input.length; i++) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 16777619) >>> 0;
  }
  return h & 0xff;
}

/**
 * Deterministic 8-slot hardware tint index with linear probing `(slot + 1) % 8`
 * to prevent collisions across < 8 active circle devices.
 */
export function getDeviceTintSlot(
  deviceId: string,
  usedSlots?: Iterable<number>,
  overrideSlot?: number | null,
): number {
  if (typeof overrideSlot === "number" && overrideSlot >= 0 && overrideSlot < DEVICE_TINTS.length) {
    return overrideSlot;
  }
  const base = hashStringToByte(deviceId) % DEVICE_TINTS.length;
  if (!usedSlots) return base;
  const taken = new Set<number>();
  for (const s of usedSlots) {
    if (s >= 0 && s < DEVICE_TINTS.length) taken.add(s);
  }
  if (taken.size >= DEVICE_TINTS.length) return base;
  let slot = base;
  for (let i = 0; i < DEVICE_TINTS.length; i++) {
    if (!taken.has(slot)) return slot;
    slot = (slot + 1) % DEVICE_TINTS.length;
  }
  return base;
}

export function getDeviceTint(slot: number): DeviceTintSpec {
  const safe = ((Math.trunc(slot) % DEVICE_TINTS.length) + DEVICE_TINTS.length) % DEVICE_TINTS.length;
  return DEVICE_TINTS[safe];
}

export function computeInitials(name: string): string {
  const parts = name.trim().split(/\s+/).filter(Boolean);
  if (parts.length === 0) return "UN";
  if (parts.length === 1) return parts[0].slice(0, 2).toUpperCase();
  return (parts[0][0] + parts[parts.length - 1][0]).toUpperCase();
}

// =============================================================================
// 6-Layer Local Sensitive Item Shield + Pending OCR Guard (CD-15, CD-19, §6.4)
// =============================================================================

/**
 * Finds a JWT by splitting each token run on its dots. A single regex for this retries at every
 * hyphen, which took seconds on long hyphenated text.
 */
function findJwt(text: string): string | null {
  for (const [run] of text.matchAll(/[A-Za-z0-9_.-]+/g)) {
    if (!run.includes(".eyJ")) continue;
    const parts = run.split(".");
    for (let index = 0; index + 2 < parts.length; index += 1) {
      if (!parts[index + 1].startsWith("eyJ") || parts[index + 1].length < 11 || parts[index + 2].length < 8) continue;
      const header = parts[index].match(/\beyJ[A-Za-z0-9_-]{8,}/);
      if (header) return `${header[0]}.${parts[index + 1]}.${parts[index + 2]}`;
    }
  }
  return null;
}

const AUTH_HEADER_RE = /\bAuthorization\s*:\s*(Bearer|Basic)\s+\S{8,}/i;
const SESSION_COOKIE_RE = /(?:\b(?:connect\.sid|JSESSIONID|session_?id)|(?:^|[^A-Za-z0-9_-])__Secure-[A-Za-z0-9_-]+)=[^\s;]{8,}/i;

const SECRET_PATTERNS: readonly { name: string; re: RegExp }[] = [
  { name: "PEM Private Key", re: /-----BEGIN ([A-Z0-9 ]+ )?PRIVATE KEY-----/ },
  { name: "AWS Access Key", re: /\b(AKIA|ASIA)[0-9A-Z]{16}\b/ },
  { name: "GitHub Token", re: /\b(ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}\b|\bgithub_pat_[A-Za-z0-9_]{20,}\b/ },
  { name: "Stripe Secret Key", re: /\bsk_(live|test)_[A-Za-z0-9]{16,}\b/ },
  { name: "AI Provider API Key", re: /\bsk-(proj|ant)-[A-Za-z0-9_-]{16,}\b/ },
  { name: "Slack Token", re: /\bxox[baprs]-[A-Za-z0-9-]{10,}\b/ },
  { name: "Google API Key", re: /\bAIza[0-9A-Za-z_-]{35}\b/ },
  { name: "npm Token", re: /\bnpm_[A-Za-z0-9]{20,}\b/ },
  { name: "Linear API Key", re: /\blin_api_[A-Za-z0-9]{20,}\b/ },
  { name: "Database URI w/ Password", re: /\b(postgres|postgresql|mysql|mongodb(\+srv)?|redis|amqp):\/\/[^:\s/]+:[^@\s/]+@[^\s/]+/i },
  { name: "Environment Secret", re: /^[A-Z0-9_]*(SECRET|TOKEN|PASSWORD|PASSWD|API_KEY|PRIVATE_KEY|ACCESS_KEY)\s*=\s*\S{4,}/m },
];

const SENSITIVE_FILENAME_PATTERNS: readonly RegExp[] = [
  /^\.env(\..+)?$/i,
  /\.(pem|key|p12|pfx|kdbx)$/i,
  /^id_(ed25519|rsa|ecdsa|dsa)(\.pub)?$/i,
  /^credentials\.json$/i,
  /secret/i,
];

const PASSWORD_MANAGER_APPS = [
  "1password",
  "bitwarden",
  "keepass",
  "keepassxc",
  "keychain",
  "dashlane",
  "lastpass",
  "protonpass",
  "proton pass",
  "enpass",
  "keeper",
];

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const HEX_COLOR_RE = /^#([0-9a-f]{3}|[0-9a-f]{4}|[0-9a-f]{6}|[0-9a-f]{8})$/i;
const HEX_DIGEST_RE = /^(0x)?[0-9a-f]{32,128}$/i;
const URL_LIKE_RE = /^https?:\/\/\S+$/i;
const PATH_LIKE_RE = /^([A-Za-z]:\\|\/|~\/|\.\.?\/)\S+$/;
const CLEAN_OTP_RE = /^\s*\d{3}[\s-]?\d{3}\s*$|^\s*\d{6,8}\s*$/;

function shannonEntropy(str: string): number {
  if (!str.length) return 0;
  const counts = new Map<string, number>();
  for (let i = 0; i < str.length; i++) {
    const ch = str[i];
    counts.set(ch, (counts.get(ch) ?? 0) + 1);
  }
  let entropy = 0;
  const len = str.length;
  for (const count of counts.values()) {
    const p = count / len;
    entropy -= p * Math.log2(p);
  }
  return entropy;
}

function charClassCount(str: string): number {
  let classes = 0;
  if (/[a-z]/.test(str)) classes++;
  if (/[A-Z]/.test(str)) classes++;
  if (/[0-9]/.test(str)) classes++;
  if (/[^A-Za-z0-9\s]/.test(str)) classes++;
  return classes;
}

export function maskSecretPreview(raw: string): string {
  const clean = raw.replace(/\s+/g, " ").trim();
  if (!clean) return "••••••";
  if (CLEAN_OTP_RE.test(clean)) {
    const digits = clean.replace(/\D/g, "");
    return `${digits.slice(0, 3)} •••`;
  }
  if (clean.length <= 8) {
    return `${clean.slice(0, 2)}••••`;
  }
  const head = clean.slice(0, Math.min(8, Math.floor(clean.length / 3)));
  const tail = clean.slice(-3);
  return `${head}•••••${tail}`;
}

function scanTextForLayers1to3(text: string): {
  layer: 1 | 2 | 3;
  rule_id: "OtpCode" | "JwtOrBearer" | "SecretCredential";
  label: string;
  reason: string;
  matched: string;
} | null {
  const sample = text.slice(0, 65536);
  const trimmed = sample.trim();
  if (CLEAN_OTP_RE.test(trimmed)) {
    return {
      layer: 1,
      rule_id: "OtpCode",
      label: "Verification code",
      reason: "Ephemeral one-time verification code detected",
      matched: trimmed,
    };
  }
  const jwtMatch = findJwt(sample);
  if (jwtMatch) {
    return {
      layer: 2,
      rule_id: "JwtOrBearer",
      label: "JWT Token",
      reason: "Signed JSON Web Token detected",
      matched: jwtMatch,
    };
  }
  const authMatch = sample.match(AUTH_HEADER_RE);
  if (authMatch) {
    return {
      layer: 2,
      rule_id: "JwtOrBearer",
      label: "Auth Header",
      reason: "Authorization Bearer/Basic credential detected",
      matched: authMatch[0],
    };
  }
  const cookieMatch = sample.match(SESSION_COOKIE_RE);
  if (cookieMatch) {
    return {
      layer: 2,
      rule_id: "JwtOrBearer",
      label: "Session Cookie",
      reason: "Authenticated session cookie detected",
      matched: cookieMatch[0].trim(),
    };
  }
  for (const pat of SECRET_PATTERNS) {
    const m = sample.match(pat.re);
    if (m) {
      return {
        layer: 3,
        rule_id: "SecretCredential",
        label: pat.name,
        reason: `${pat.name} credential detected`,
        matched: m[0],
      };
    }
  }
  return null;
}

const SCREEN_CACHE_LIMIT = 1500;
const screenCache = new Map<string, { item: PasteItemDto; findings: readonly ShieldFindingDto[] }>();

function sameScreenedContent(a: PasteItemDto, b: PasteItemDto): boolean {
  return a === b || (
    a.updated_ms === b.updated_ms && a.updated_logical === b.updated_logical &&
    a.copied_ms === b.copied_ms && a.copied_logical === b.copied_logical && a.preview_text === b.preview_text && a.ocr_text === b.ocr_text &&
    a.ocr_status === b.ocr_status && a.primary_type === b.primary_type && a.file_name === b.file_name &&
    a.file_entries === b.file_entries && a.expires_at_ms === b.expires_at_ms && a.otp_info === b.otp_info &&
    a.is_code_snippet === b.is_code_snippet && a.source_app_id === b.source_app_id &&
    a.source_app_name === b.source_app_name
  );
}

/** Content findings (layers 1 to 5), scanned once per clip revision because every list render asks. */
function screenContent(item: PasteItemDto): readonly ShieldFindingDto[] {
  const cached = screenCache.get(item.id);
  if (cached && sameScreenedContent(cached.item, item)) return cached.findings;
  const findings = scanItemContent(item);
  screenCache.delete(item.id);
  screenCache.set(item.id, { item, findings });
  if (screenCache.size > SCREEN_CACHE_LIMIT) screenCache.delete(screenCache.keys().next().value!);
  return findings;
}

function scanItemContent(item: PasteItemDto): ShieldFindingDto[] {
  const findings: ShieldFindingDto[] = [];
  const preview = (item.preview_text || "").slice(0, 65536);

  // Layer 1: Ephemeral 2FA / OTP
  if (item.otp_info || item.expires_at_ms) {
    findings.push({
      item_id: item.id,
      rule_id: "OtpCode",
      layer: 1,
      severity: "block",
      label: "Verification code",
      reason: item.otp_info?.service_name
        ? `Ephemeral ${item.otp_info.service_name} 2FA code`
        : "Ephemeral time-limited 2FA code",
      masked_preview: maskSecretPreview(item.otp_info?.code || preview),
      overridable: true,
    });
  } else {
    const textHit = scanTextForLayers1to3(preview);
    if (textHit) {
      findings.push({
        item_id: item.id,
        rule_id: textHit.rule_id,
        layer: textHit.layer,
        severity: "block",
        label: textHit.label,
        reason: textHit.reason,
        masked_preview: maskSecretPreview(textHit.matched),
        overridable: true,
      });
    }
  }

  // Layer 4: High-entropy password heuristic or password manager origin
  if (findings.length === 0) {
    const appText = `${item.source_app_id || ""} ${item.source_app_name || ""}`.toLowerCase();
    const fromVault = PASSWORD_MANAGER_APPS.some((p) => appText.includes(p));
    if (fromVault) {
      findings.push({
        item_id: item.id,
        rule_id: "PasswordHeuristic",
        layer: 4,
        severity: "block",
        label: "Password Vault",
        reason: `Copied from password vault (${item.source_app_name || item.source_app_id})`,
        masked_preview: maskSecretPreview(preview),
        overridable: true,
      });
    } else if (item.primary_type === "Text" && !item.is_code_snippet) {
      const trimmed = preview.trim();
      const singleLine = !trimmed.includes("\n") && !trimmed.includes("\r") && !trimmed.includes(" ");
      if (
        singleLine &&
        trimmed.length >= 8 &&
        trimmed.length <= 64 &&
        !UUID_RE.test(trimmed) &&
        !HEX_COLOR_RE.test(trimmed) &&
        !HEX_DIGEST_RE.test(trimmed) &&
        !URL_LIKE_RE.test(trimmed) &&
        !PATH_LIKE_RE.test(trimmed) &&
        charClassCount(trimmed) >= 3 &&
        shannonEntropy(trimmed) >= 3.8
      ) {
        findings.push({
          item_id: item.id,
          rule_id: "PasswordHeuristic",
          layer: 4,
          severity: "block",
          label: "High-Entropy Secret",
          reason: "Single-line high-entropy password pattern detected",
          masked_preview: maskSecretPreview(trimmed),
          overridable: true,
        });
      }
    }
  }

  // Layer 5: Sensitive filenames or Secrets in Screenshot OCR
  const filenames: string[] = [];
  if (item.file_name) filenames.push(item.file_name);
  for (const entry of item.file_entries || []) {
    const base = entry.relative_path.split(/[\\/]/).pop();
    if (base) filenames.push(base);
  }
  const flaggedFile = filenames.find((fn) => SENSITIVE_FILENAME_PATTERNS.some((re) => re.test(fn)));
  if (flaggedFile) {
    findings.push({
      item_id: item.id,
      rule_id: "SensitiveFileOrOcr",
      layer: 5,
      severity: "block",
      label: "Sensitive File",
      reason: `Sensitive credential file (${flaggedFile})`,
      masked_preview: flaggedFile,
      overridable: true,
    });
  } else if (item.ocr_text) {
    const ocrHit = scanTextForLayers1to3(item.ocr_text);
    if (ocrHit) {
      findings.push({
        item_id: item.id,
        rule_id: "SensitiveFileOrOcr",
        layer: 5,
        severity: "block",
        label: `Screenshot OCR: ${ocrHit.label}`,
        reason: `${ocrHit.reason} inside screenshot OCR`,
        masked_preview: maskSecretPreview(ocrHit.matched),
        overridable: true,
      });
    }
  }

  // Pending OCR Guard (CD-15)
  if (item.primary_type === "Image" && item.ocr_status === "pending" && !item.ocr_text) {
    findings.push({
      item_id: item.id,
      rule_id: "PendingOcrAdvisory",
      layer: 5,
      severity: "advisory",
      label: "OCR Pending",
      reason: "OCR still scanning — verify image before sending",
      masked_preview: item.file_name || "Screenshot",
      overridable: true,
    });
  }

  return findings;
}

export function screenItemLocally(
  item: PasteItemDto,
  options?: { spacesEnabled?: boolean; defaultSpace?: SpaceId },
): ShieldFindingDto[] {
  const findings = [...screenContent(item)];

  // Layer 6: Personal Space Guard (CD-19)
  if (options?.spacesEnabled) {
    const itemSpace: SpaceId = item.space_id ?? options.defaultSpace ?? "personal";
    if (itemSpace === "personal") {
      findings.push({
        item_id: item.id,
        rule_id: "PersonalSpaceGuard",
        layer: 6,
        severity: "block",
        label: "Personal Space Guard",
        reason: "Personal clips are left out of team sends",
        masked_preview: maskSecretPreview(item.file_name || (item.preview_text || "").slice(0, 65536) || "Personal clip"),
        overridable: true,
      });
    }
  }

  return findings;
}

export function screenItemsLocally(
  items: PasteItemDto[],
  options?: { spacesEnabled?: boolean; defaultSpace?: SpaceId },
): Record<string, ShieldFindingDto[]> {
  const result: Record<string, ShieldFindingDto[]> = {};
  for (const item of items) {
    const list = screenItemLocally(item, options);
    if (list.length > 0) {
      result[item.id] = list;
    }
  }
  return result;
}

// =============================================================================
// Graceful Wave 1 Fallback State (pre-Wave-2 Tauri command wiring)
// =============================================================================

const STORAGE_SPACES_KEY = "unisync.v5.spaces";
const STORAGE_HOTKEYS_KEY = "unisync.v5.hotkeys";
const STORAGE_TEAM_CIRCLES_KEY = "unisync.v5.team_circles";
const STORAGE_TEAM_INBOX_KEY = "unisync.v5.team_inbox";
const STORAGE_DEVICE_PREFS_KEY = "unisync.v5.device_prefs";
const STORAGE_CLIP_SPACES_KEY = "unisync.v5.clip_spaces";

function loadJson<T>(key: string, fallback: T): T {
  try {
    const raw = window.localStorage.getItem(key);
    if (!raw) return fallback;
    return JSON.parse(raw) as T;
  } catch {
    return fallback;
  }
}

function saveJson(key: string, value: unknown): void {
  try {
    window.localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // ignore storage quota errors
  }
}

function defaultHotkeyPrefs(): HotkeyPrefsDto {
  const ua = typeof navigator !== "undefined" ? navigator.userAgent : "";
  const isMac = /Mac/i.test(ua);
  const isLinux = /Linux/i.test(ua) && !/Android/i.test(ua);
  return {
    preset: isMac ? "plain_text_purist" : "standard",
    copied_stack: "Alt+Shift+V",
    quick_shelf: isMac ? "Alt+Shift+S" : isLinux ? "Super+Shift+V" : "Ctrl+Shift+V",
    paste_next: isMac ? "Control+Shift+V" : "Ctrl+Alt+Shift+V",
    main_window: null,
    bare_digits_fast_paste: false,
    experimental_auto_pop: false,
  };
}

function defaultSpacesState(): SpacesStateDto {
  return {
    enabled: false,
    active_scope: "personal",
    work_safe: false,
    device_roles: {},
    routing_rules: [
      { rule_id: "rule-vscode", match_kind: "app_id", pattern: "Code", target_space: "work", priority: 10, enabled: true },
      { rule_id: "rule-slack", match_kind: "app_id", pattern: "Slack", target_space: "work", priority: 20, enabled: true },
      { rule_id: "rule-figma", match_kind: "app_id", pattern: "Figma", target_space: "work", priority: 30, enabled: true },
      { rule_id: "rule-linear", match_kind: "domain", pattern: "linear.app", target_space: "work", priority: 40, enabled: true },
      { rule_id: "rule-whatsapp", match_kind: "app_id", pattern: "WhatsApp", target_space: "personal", priority: 50, enabled: true },
      { rule_id: "rule-messages", match_kind: "app_id", pattern: "Messages", target_space: "personal", priority: 60, enabled: true },
    ],
    auto_detect_app_space: true,
    require_biometric_personal_unlock: false,
  };
}

const fallbackState: {
  spaces: SpacesStateDto;
  hotkeys: HotkeyPrefsDto;
  teamCircles: TeamCircleDto[];
  teamInbox: TeamInboxBundleDto[];
  devicePrefs: Record<string, DeviceTabPrefUpdate>;
  clipSpaces: Record<string, { space_id: SpaceId; is_bridged?: boolean; bridged_expires_at_ms?: number | null }>;
  pasteStack: PasteStackStateDto;
  pendingTeamOffers: TeamArrivalOfferDto[];
  remoteControlGrants: RemoteControlGrantDto[];
} = {
  spaces: loadJson<SpacesStateDto>(STORAGE_SPACES_KEY, defaultSpacesState()),
  hotkeys: loadJson<HotkeyPrefsDto>(STORAGE_HOTKEYS_KEY, defaultHotkeyPrefs()),
  teamCircles: loadJson<TeamCircleDto[]>(STORAGE_TEAM_CIRCLES_KEY, []),
  teamInbox: loadJson<TeamInboxBundleDto[]>(STORAGE_TEAM_INBOX_KEY, []),
  devicePrefs: loadJson<Record<string, DeviceTabPrefUpdate>>(STORAGE_DEVICE_PREFS_KEY, {}),
  clipSpaces: loadJson<Record<string, { space_id: SpaceId; is_bridged?: boolean; bridged_expires_at_ms?: number | null }>>(
    STORAGE_CLIP_SPACES_KEY,
    {},
  ),
  pasteStack: {
    armed: false,
    mode: "fifo",
    items: [],
    can_undo_last_pop: false,
    last_popped_item: null,
    last_popped_at_ms: null,
    auto_pop_experimental: false,
  },
  pendingTeamOffers: [],
  remoteControlGrants: [],
};

function emitLocalEvent<T>(eventName: string, payload: T): void {
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(eventName, { detail: payload }));
  }
}

function listenWithFallback<T>(
  eventName: string,
  handler: (payload: T) => void,
): Promise<UnlistenFn> {
  const localListener = (ev: Event) => {
    const custom = ev as CustomEvent<T>;
    handler(custom.detail);
  };
  if (typeof window !== "undefined") {
    window.addEventListener(eventName, localListener);
  }
  return listen<T>(eventName, ({ payload }) => handler(payload))
    .then((tauriUnlisten) => () => {
      if (typeof window !== "undefined") {
        window.removeEventListener(eventName, localListener);
      }
      tauriUnlisten();
    })
    .catch(() => () => {
      if (typeof window !== "undefined") {
        window.removeEventListener(eventName, localListener);
      }
    });
}

function isTauriRuntime(): boolean {
  if (isTauri()) return true;
  if (typeof window === "undefined") return false;
  // A packaged app must fail closed even when its bridge is missing. A browser
  // running vite preview serves the same production bundle on a different origin.
  return "__TAURI_INTERNALS__" in window ||
    window.location.protocol === "tauri:" ||
    window.location.hostname === "tauri.localhost";
}

/**
 * Invokes a native Tauri IPC command when running inside the Tauri runtime,
 * propagating any native IPC errors rather than replacing genuine runtime state
 * with simulated preview defaults. Preview fallbacks run strictly in non-Tauri
 * browser-preview mode (`!isTauriRuntime()`).
 */
async function invokeWithFallback<T>(
  command: string,
  args: Record<string, unknown> | undefined,
  fallback: () => T | Promise<T>,
): Promise<T> {
  if (!isTauriRuntime()) {
    return await fallback();
  }
  return await invoke<T>(command, args);
}

// Browser previews may simulate circle management. Native Teams must surface
// every rejection, including missing commands and permission failures.
async function invokeTeam<T>(
  command: string,
  args: Record<string, unknown> | undefined,
  preview: () => T,
): Promise<T> {
  if (import.meta.env.DEV && typeof window !== "undefined" && !("__TAURI_INTERNALS__" in window)) {
    return preview();
  }
  return invoke<T>(command, args);
}

function makeLocalId(prefix: string): string {
  const rand = Math.random().toString(36).slice(2, 10);
  return `${prefix}-${Date.now().toString(36)}-${rand}`;
}

function makeRoomCode(): string {
  const n = Math.floor(100000 + Math.random() * 900000);
  return `${String(n).slice(0, 3)} ${String(n).slice(3)}`;
}

function makeHexDigest(seed: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b9;
  for (let i = 0; i < seed.length; i++) {
    const c = seed.charCodeAt(i);
    h1 = Math.imul(h1 ^ c, 16777619) >>> 0;
    h2 = Math.imul(h2 ^ (c + i), 2246822519) >>> 0;
  }
  return `b3:${h1.toString(16).padStart(8, "0")}${h2.toString(16).padStart(8, "0")}`;
}

export function getClipSpaceOverride(itemId: string): {
  space_id: SpaceId;
  is_bridged?: boolean;
  bridged_expires_at_ms?: number | null;
} | null {
  return fallbackState.clipSpaces[itemId] ?? null;
}

export interface SearchItemsPageParams {
  query?: string;
  tag?: string | null;
  pasteType?: PasteType | null;
  kind?: ClipKind | null;
  smartLens?: SmartLens | null;
  pinnedOnly?: boolean;
  originDeviceId?: string | null;
  spaceId?: SpaceId | null;
  sortOrder?: "pinned_first" | "chronological";
  limit?: number;
  cursor?: string | null;
  includeTotal?: boolean;
}

const FALLBACK_CURSOR_PREFIX = "offset:";
const MAX_FALLBACK_PAGE_LIMIT = 499;

function isMissingCommandError(error: unknown, command: string): boolean {
  const msg = String(error ?? "").toLowerCase();
  return (
    msg.includes(`command ${command.toLowerCase()} not found`) ||
    msg.includes("unknown command")
  );
}

function decodeFallbackOffsetCursor(cursor?: string | null): number {
  if (!cursor) return 0;
  if (!cursor.startsWith(FALLBACK_CURSOR_PREFIX)) return 0;
  const parsed = Number.parseInt(cursor.slice(FALLBACK_CURSOR_PREFIX.length), 10);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : 0;
}

function encodeFallbackOffsetCursor(offset: number): string {
  return `${FALLBACK_CURSOR_PREFIX}${Math.max(0, Math.trunc(offset))}`;
}

export function sliceFallbackSearchPage(params: {
  probePage: readonly PasteItemDto[];
  limit: number;
  offset: number;
  spaceId?: SpaceId | null;
  now?: number;
  resolveOverride?: (itemId: string) => {
    space_id: SpaceId;
    is_bridged?: boolean;
    bridged_expires_at_ms?: number | null;
  } | null;
}): HistoryPageDto {
  const effectiveLimit = Math.max(1, Math.min(MAX_FALLBACK_PAGE_LIMIT, Math.trunc(params.limit)));
  const hasMore = params.probePage.length > effectiveLimit;
  const pageWindow = params.probePage.slice(0, effectiveLimit);
  const now = params.now ?? Date.now();
  const getOverride = params.resolveOverride ?? getClipSpaceOverride;
  const items = params.spaceId
    ? pageWindow.filter((clip) => {
        const override = getOverride(clip.id);
        const clipSpace = override?.space_id ?? clip.space_id ?? "personal";
        if (clipSpace === params.spaceId) return true;
        const bridged = override?.is_bridged ?? clip.is_bridged ?? false;
        const bridgedExp = override?.bridged_expires_at_ms ?? clip.bridged_expires_at_ms ?? null;
        return Boolean(bridged && (!bridgedExp || bridgedExp > now));
      })
    : pageWindow;
  // Older engines overlay bridges only on their first Space page. They
  // consume a display slot but do not advance the underlying database offset.
  const bridges = params.offset === 0 && params.spaceId
    ? pageWindow.filter(clip => clip.is_bridged && clip.space_id && clip.space_id !== params.spaceId).length
    : 0;
  const consumed = Math.max(1, effectiveLimit - bridges);
  return {
    items,
    next_cursor: hasMore ? encodeFallbackOffsetCursor(params.offset + consumed) : null,
    has_more: hasMore,
    total_count: null,
  };
}

async function fallbackSearchItemsPage(
  params: SearchItemsPageParams,
  limit: number,
): Promise<HistoryPageDto> {
  const effectiveLimit = Math.max(1, Math.min(MAX_FALLBACK_PAGE_LIMIT, Math.trunc(limit)));
  const offset = decodeFallbackOffsetCursor(params.cursor);
  const probePage = await invoke<PasteItemDto[]>("search_items", {
    query: params.query || null,
    tag: params.tag || null,
    pasteType: params.pasteType || null,
    kind: params.kind || null,
    smartLens: params.smartLens || null,
    pinnedOnly: params.pinnedOnly ?? false,
    originDeviceId: params.originDeviceId ?? null,
    spaceId: params.spaceId ?? null,
    sortOrder: params.sortOrder ?? null,
    limit: effectiveLimit + 1,
    offset,
  });
  return sliceFallbackSearchPage({
    probePage,
    limit: effectiveLimit,
    offset,
    spaceId: params.spaceId ?? null,
  });
}

export const api = {
  // ===========================================================================
  // Existing UniSync IPC Commands (100% Preserved)
  // ===========================================================================

  getStatus: () => invoke<StatusDto>("get_status"),
  /** What went wrong before the window opened. Each notice is handed over once. */
  takeStartupNotices: () => invoke<string[]>("take_startup_notices"),
  getAppearance: () => invoke<Appearance>("get_appearance"),

  searchItems: (params: {
    query?: string;
    tag?: string | null;
    pasteType?: PasteType | null;
    kind?: ClipKind | null;
    smartLens?: SmartLens | null;
    pinnedOnly?: boolean;
    originDeviceId?: string | null;
    spaceId?: SpaceId | null;
    sortOrder?: "pinned_first" | "chronological";
    limit?: number;
    offset?: number;
  }) =>
    invoke<PasteItemDto[]>("search_items", {
      query: params.query || null,
      tag: params.tag || null,
      pasteType: params.pasteType || null,
      kind: params.kind || null,
      smartLens: params.smartLens || null,
      pinnedOnly: params.pinnedOnly ?? false,
      originDeviceId: params.originDeviceId ?? null,
      spaceId: params.spaceId ?? null,
      sortOrder: params.sortOrder ?? null,
      limit: params.limit ?? 80,
      offset: params.offset ?? 0,
    }),

  searchItemsPage: async (params: SearchItemsPageParams): Promise<HistoryPageDto> => {
    const limit = Math.max(1, Math.min(500, params.limit ?? 60));
    const args = {
      query: params.query || null,
      tag: params.tag || null,
      pasteType: params.pasteType || null,
      kind: params.kind || null,
      smartLens: params.smartLens || null,
      pinnedOnly: params.pinnedOnly ?? false,
      originDeviceId: params.originDeviceId ?? null,
      spaceId: params.spaceId ?? null,
      sortOrder: params.sortOrder ?? null,
      limit,
      cursor: params.cursor ?? null,
      includeTotal: params.includeTotal ?? null,
    };
    try {
      return await invoke<HistoryPageDto>("search_items_page", args);
    } catch (error) {
      if (!isMissingCommandError(error, "search_items_page")) {
        throw error;
      }
      return fallbackSearchItemsPage(params, limit);
    }
  },

  listItems: (params: {
    query?: string;
    tag?: string | null;
    pasteType?: PasteType | null;
    kind?: ClipKind | null;
    smartLens?: SmartLens | null;
    pinnedOnly?: boolean;
    originDeviceId?: string | null;
    spaceId?: SpaceId | null;
    sortOrder?: "pinned_first" | "chronological";
    limit?: number;
    offset?: number;
  }) =>
    invoke<PasteItemDto[]>("list_items", {
      query: params.query || null,
      tag: params.tag || null,
      pasteType: params.pasteType || null,
      kind: params.kind || null,
      smartLens: params.smartLens || null,
      pinnedOnly: params.pinnedOnly ?? false,
      originDeviceId: params.originDeviceId ?? null,
      spaceId: params.spaceId ?? null,
      sortOrder: params.sortOrder ?? null,
      limit: params.limit ?? 80,
      offset: params.offset ?? 0,
    }),

  historySummary: (originDeviceId: string | null, spaceId: SpaceId | null) =>
    invoke<HistorySummary>("history_summary", { originDeviceId, spaceId }),
  setAppearance: (value: Appearance) => invoke<void>("set_appearance", { ...value }),
  setClipboardDownloadPolicy: (
    policy: ClipboardDownloadPolicy,
    applyToCircle: boolean,
  ) =>
    invoke<ClipboardDownloadPolicyState>("set_clipboard_download_policy", {
      policy,
      applyToCircle,
    }),
  keepClipboardItemOffline: (itemId: string) =>
    invoke<PasteItemDto>("keep_clipboard_item_offline", { itemId }),
  syncClipToPeer: (itemId: string, deviceId: string) =>
    invoke<boolean>("sync_clip_to_peer", { itemId, deviceId }),
  sendClipsToPeer: (itemIds: string[], deviceId: string) =>
    invoke<ClipSendResult[]>("send_clips_to_peer", { itemIds, deviceId }),
  captureNow: () => invoke<boolean>("capture_now"),
  getItem: (itemId: string) => invoke<PasteItemDto>("get_item", { itemId }),
  fileImagePage: (itemId: string, offset: number, limit: number) =>
    invoke<{ entries: { index: number; relative_path: string; size_bytes: number }[]; total: number }>(
      "file_image_page", { itemId, offset, limit }),
  getImage: (itemId: string, cachedOnly = false, fileIndex?: number, badge = false) =>
    invoke<string>("get_image", { itemId, cachedOnly, fileIndex, badge }),
  fileItemAction: (itemId: string, action: "open" | "download") =>
    invoke<string | null>("file_item_action", { itemId, action }),
  openLink: (itemId: string) => invoke<void>("open_link", { itemId }),
  openActionUrl: (url: string) => invoke<void>("open_action_url", { url }),

  // Ephemeral OTP Bridge & Floating Pill
  listActiveOtps: () => invoke<PasteItemDto[]>("list_active_otps"),
  captureOtp: (input: OtpCaptureInputDto) => invoke<PasteItemDto | null>("capture_otp", { input }),
  copyOtpItem: (itemId: string) => invoke<string>("copy_otp_item", { itemId }),
  /** With `burn`, resolves to whether the code was deleted; otherwise to whether it changed. */
  consumeOtp: (itemId: string, burn = false) =>
    invoke<boolean>("consume_otp", { itemId, burn }),
  dismissOtp: (itemId: string, suppressSender = false) =>
    invoke<boolean>("dismiss_otp", { itemId, suppressSender }),
  pasteOtpItem: (itemId: string) => invoke<void>("paste_otp_item", { itemId }),
  getOtpConfig: () => invoke<OtpConfigDto>("get_otp_config"),
  validateOtpRegex: (pattern: string) => invoke<void>("validate_otp_regex", { pattern }),
  setOtpConfig: (config: OtpConfigDto) => invoke<OtpConfigDto>("set_otp_config", { config }),
  testImapOtp: (config: ImapOtpConfigInputDto) =>
    invoke<ImapTestResultDto>("test_imap_otp", { config }),
  configureImapOtp: (config: ImapOtpConfigInputDto) =>
    invoke<ImapOtpSummaryDto>("configure_imap_otp", { config }),
  getOtpCaptureStatus: () => invoke<OtpCaptureStatusDto>("get_otp_capture_status"),
  requestNotificationAccess: () => invoke<OtpCaptureStatusDto>("request_notification_access"),
  registerBrowserNativeHost: (chromeExtensionIds?: string[] | null) =>
    invoke<NativeHostRegistrationDto>("register_browser_native_host", {
      chromeExtensionIds: chromeExtensionIds ?? null,
    }),
  hideOtpPill: (itemId: string) => invoke<void>("hide_otp_pill", { itemId }),
  copyValue: (value: string, promoteItemId?: string | null) =>
    invoke<PasteItemDto | null>("copy_value", {
      value,
      promoteItemId: promoteItemId ?? null,
    }),
  setRemoteArrivals: (enabled: boolean) => invoke<void>("set_remote_arrivals", { enabled }),

  pasteItem: (itemId: string, plainTextOnly = false, autoPaste = true, promote = true) =>
    invoke<PasteItemDto | null>("paste_item", {
      itemId,
      plainTextOnly,
      autoPaste,
      promote,
    }),

  pasteSequential: (itemIds: string[], plainTextOnly = false) =>
    invoke<void>("paste_sequential", {
      itemIds,
      plainTextOnly,
    }),

  captureDroppedFiles: (paths: string[]) =>
    invoke<number>("capture_dropped_files", { paths }),

  deleteItem: (itemId: string, localOnly?: boolean) =>
    invoke<boolean>("delete_item", {
      itemId,
      localOnly: localOnly ?? null,
    }),

  restoreItem: (itemId: string) =>
    invoke<boolean>("restore_item", { itemId }),

  setPinned: (itemId: string, pinned: boolean) =>
    invoke<boolean>("set_pinned", { itemId, pinned }),

  setTags: (itemId: string, tags: string[]) =>
    invoke<boolean>("set_tags", { itemId, tags }),

  editText: (itemId: string, newText: string, newHtml?: string | null) =>
    invoke<boolean>("edit_text", {
      itemId,
      newText,
      newHtml: newHtml ?? null,
    }),

  runOcr: (itemId: string, thorough = false) => invoke<string>("run_ocr", { itemId, thorough }),
  copyImageBytes: (imageBase64: string, mimeType?: string | null) =>
    invoke<void>("copy_image_bytes", {
      imageBase64,
      mimeType: mimeType ?? null,
    }),
  runOcrImageBytes: (imageBase64: string, thorough = false) =>
    invoke<string>("run_ocr_image_bytes", {
      imageBase64,
      thorough,
    }),

  // Pairing & Circle
  startPairingAcceptor: (mode: "Pin6" | "QrSecret") =>
    invoke<PairingOfferDto>("start_pairing_acceptor", { mode }),

  cancelPairingAcceptor: (mode?: "Pin6" | "QrSecret" | null) =>
    invoke<void>("cancel_pairing_acceptor", { mode: mode ?? null }),

  resetPairingLockout: () => invoke<void>("reset_pairing_lockout"),

  /** `agreed` is what the user was shown. Without it, joining never leaves a shared Circle. */
  pairWithPin: (addr: string, pin: string, agreed?: PairingJoinDetails) =>
    invoke<string>("pair_with_pin", {
      addr, pin, replaceCircle: agreed?.leaves_circle ?? false, circle: agreed?.circle ?? null,
    }),

  pairWithQrUri: (uri: string, agreed?: PairingJoinDetails) =>
    invoke<string>("pair_with_qr_uri", {
      uri, replaceCircle: agreed?.leaves_circle ?? false, circle: agreed?.circle ?? null,
    }),

  /** What joining would do. Omit `uri` for a PIN. */
  pairingJoinDetails: (uri?: string) =>
    invoke<PairingJoinDetails>("pairing_join_details", { uri: uri ?? null }),

  getDiscoveredPeers: (refresh?: boolean) =>
    invoke<DiscoveredPeerDto[]>("get_discovered_peers", refresh ? { refresh: true } : undefined),

  requestNearbyPairing: (deviceId: string) => invoke<string>("request_nearby_pairing", { deviceId }),

  respondToNearbyPairing: (requestId: string, approve: boolean) =>
    invoke<void>("respond_to_nearby_pairing", { requestId, approve }),

  revokeDevice: (deviceId: string, reason: string) =>
    invoke<void>("revoke_device", { deviceId, reason }),

  // Setup & Preferences
  completeSetup: (deviceName: string, enableCapture: boolean, autostart: boolean) =>
    invoke<void>("complete_setup", { deviceName, enableCapture, autostart }),

  setDeviceName: (deviceName: string) =>
    invoke<void>("set_device_name", { deviceName }),

  setAutomaticClipboardSync: (enabled: boolean) =>
    invoke<void>("set_automatic_clipboard_sync", { enabled }),
  setCaptureEnabled: (enabled: boolean) =>
    invoke<void>("set_capture_enabled", { enabled }),

  setHotkey: (hotkey: string) => invoke<void>("set_hotkey", { hotkey }),

  setLocalOnlyDelete: (localOnly: boolean) =>
    invoke<void>("set_local_only_delete", { localOnly }),

  setUrlPreviewsEnabled: (enabled: boolean) =>
    invoke<void>("set_url_previews_enabled", { enabled }),

  setRetentionPolicy: (mediaTtlDays: number, maxStorageMb: number) =>
    invoke<void>("set_retention_policy", { mediaTtlDays, maxStorageMb }),

  setWaylandCaptureUnknownSource: (enabled: boolean) =>
    invoke<void>("set_wayland_capture_unknown_source", { enabled }),

  setExcludedApps: (apps: string[]) =>
    invoke<void>("set_excluded_apps", { apps }),

  setAutostart: (enabled: boolean) =>
    invoke<void>("set_autostart", { enabled }),

  configureRelay: (url: string | null, token: string | null, clearToken = false) =>
    invoke<void>("configure_relay", { url, token, clearToken }),

  exportBackup: (path: string, passphrase: string) =>
    invoke<Array<{ itemId: string; fileName: string | null }>>("export_backup", { path, passphrase }),

  importBackup: (path: string, passphrase: string) =>
    invoke<{ imported: number; skipped: Array<{ itemId: string; fileName: string | null }> }>("import_backup", { path, passphrase }),

  // Direct Any-Size File Transfer
  listTransfers: () => invoke<FileTransferDto[]>("list_transfers"),

  sendFiles: (peerIds: string[], paths: string[], note?: string | null) =>
    invoke<{ peer_device_id: string; error: string | null }[]>("send_files", {
      peerIds,
      paths,
      note: note ?? null,
    }),

  acceptTransfer: (transferId: string, saveDir?: string | null) =>
    invoke<void>("accept_transfer", {
      transferId,
      saveDir: saveDir ?? null,
    }),

  declineTransfer: (transferId: string, reason?: string | null) =>
    invoke<void>("decline_transfer", {
      transferId,
      reason: reason ?? null,
    }),

  cancelTransfer: (transferId: string, reason?: string | null) =>
    invoke<void>("cancel_transfer", {
      transferId,
      reason: reason ?? null,
    }),

  clearFinishedTransfers: () => invoke<void>("clear_finished_transfers"),

  setTransferPrefs: (autoAcceptFiles: boolean, downloadDir: string) =>
    invoke<void>("set_transfer_prefs", { autoAcceptFiles, downloadDir }),

  revealPath: (path: string) => invoke<void>("reveal_path", { path }),

  openPath: (path: string) => invoke<void>("open_path", { path }),

  // Sparkle Self-Update
  checkForUpdates: (feedUrlOverride?: string | null, interactiveNative?: boolean) =>
    invoke<UpdateCheckDto>("check_for_updates", {
      feedUrlOverride: feedUrlOverride ?? null,
      interactiveNative: interactiveNative ?? false,
    }),

  downloadAndInstallUpdate: (feedUrlOverride?: string | null) =>
    invoke<string>("download_and_install_update", {
      feedUrlOverride: feedUrlOverride ?? null,
    }),

  setUpdatePrefs: (autoCheckUpdates: boolean, feedUrl: string) =>
    invoke<void>("set_update_prefs", { autoCheckUpdates, feedUrl }),

  // External Plugins
  listPlugins: () => invoke<PluginDto[]>("list_plugins"),

  approvePlugin: (pluginId: string, version: string) =>
    invoke<void>("approve_plugin", { pluginId, version }),

  revokePlugin: (pluginId: string) =>
    invoke<void>("revoke_plugin", { pluginId }),

  runPluginOnItem: (pluginId: string, itemId: string) =>
    invoke<string>("run_plugin_on_item", { pluginId, itemId }),

  // Authenticated MCP Server
  setMcpEnabled: (enabled: boolean) =>
    invoke<StatusDto>("set_mcp_enabled", { enabled }),

  // ===========================================================================
  // Aether v5.1 IPC Commands (Graceful Fallbacks Ready for Wave 2 Wiring)
  // ===========================================================================

  // --- Quick Shelf Device Tabs ---
  getShelfTabState: (spaceScope?: SpaceScope | null) =>
    invokeWithFallback<ShelfTabStateDto>(
      "get_shelf_tab_state",
      { spaceScope: spaceScope ?? null },
      async () => {
        let status: StatusDto | null = null;
        let items: PasteItemDto[] = [];
        try {
          [status, items] = await Promise.all([
            invoke<StatusDto>("get_status"),
            invoke<PasteItemDto[]>("list_items", { limit: 200, offset: 0 }),
          ]);
        } catch {
          status = null;
          items = [];
        }
        const now = Date.now();
        const clipCounts = new Map<string, { total: number; recent24h: number; lastMs: number | null; otp: boolean }>();
        for (const it of items) {
          const prev = clipCounts.get(it.origin_device_id) ?? { total: 0, recent24h: 0, lastMs: null, otp: false };
          prev.total += 1;
          const copiedMs = lastCopiedMs(it);
          if (now - copiedMs <= 86_400_000) prev.recent24h += 1;
          if (prev.lastMs == null || copiedMs > prev.lastMs) prev.lastMs = copiedMs;
          if (it.otp_info && (!it.expires_at_ms || it.expires_at_ms > now)) prev.otp = true;
          clipCounts.set(it.origin_device_id, prev);
        }

        const usedSlots = new Set<number>();
        const allDevices: DeviceTabDto[] = (status?.peers ?? []).map((peer) => {
          const pref = fallbackState.devicePrefs[peer.device_id];
          const stats = clipCounts.get(peer.device_id) ?? { total: 0, recent24h: 0, lastMs: null, otp: false };
          const slot = getDeviceTintSlot(peer.device_id, usedSlots, pref?.color_slot ?? peer.color_slot ?? null);
          usedSlots.add(slot);
          const hoursSince = stats.lastMs != null ? Math.max(0, (now - stats.lastMs) / 3_600_000) : 999;
          const score =
            Math.exp(-hoursSince / 18) +
            0.3 * Math.log(1 + stats.recent24h) +
            (peer.connected || peer.is_self ? 0.12 : 0) +
            (stats.otp ? 0.05 : 0);
          return {
            device_id: peer.device_id,
            display_name: pref?.local_alias || peer.device_name,
            raw_device_name: peer.device_name,
            local_alias: pref?.local_alias ?? null,
            platform: peer.platform,
            is_self: peer.is_self,
            online: peer.is_self || peer.connected,
            is_revoked: false,
            is_pinned_tab: Boolean(pref?.is_pinned_tab),
            pin_order: pref?.pin_order ?? null,
            color_slot: slot,
            space_role: fallbackState.spaces.device_roles[peer.device_id] ?? peer.space_role ?? "dual",
            total_clips: stats.total,
            clips_24h: stats.recent24h,
            has_active_otp: stats.otp,
            last_clip_ms: stats.lastMs,
            last_seen_ms: peer.last_seen_ms,
            latency_ms: peer.latency_ms ?? null,
            score,
          };
        });

        const activeSpace = spaceScope ?? fallbackState.spaces.active_scope;
        const spaceFiltered = fallbackState.spaces.enabled && activeSpace !== "both"
          ? allDevices.filter((d) => d.space_role === "dual" || d.space_role === activeSpace)
          : allDevices;

        const eligible = spaceFiltered
          .filter((d) => d.is_self || d.is_pinned_tab || d.total_clips > 0)
          .sort((a, b) => {
            if (a.is_pinned_tab !== b.is_pinned_tab) return a.is_pinned_tab ? -1 : 1;
            if (a.is_pinned_tab && b.is_pinned_tab) {
              return (a.pin_order ?? 99) - (b.pin_order ?? 99);
            }
            if (a.is_self !== b.is_self) return a.is_self ? -1 : 1;
            if (Math.abs(b.score - a.score) > 0.0001) return b.score - a.score;
            return (b.last_clip_ms ?? 0) - (a.last_clip_ms ?? 0);
          });

        const zeroClip = spaceFiltered.filter((d) => !d.is_self && !d.is_pinned_tab && d.total_clips === 0);
        const unreadTeam = fallbackState.teamInbox.reduce((acc, b) => acc + (b.unread ? b.items.length : 0), 0);

        return {
          devices: eligible,
          archived_devices: [],
          zero_clip_devices: zeroClip,
          active_team_circles_count: fallbackState.teamCircles.filter((c) => c.status === "active").length,
          unread_team_inbox_count: unreadTeam,
          pinned_count: items.filter((i) => i.is_pinned).length,
          total_personal_clips: items.length,
          spaces_enabled: fallbackState.spaces.enabled,
          active_space: fallbackState.spaces.work_safe ? "work" : activeSpace,
          work_safe: fallbackState.spaces.work_safe,
        };
      },
    ),

  searchDeviceHitCounts: (query: string, spaceScope?: SpaceScope | null) =>
    invokeWithFallback<DeviceHitCountDto[]>(
      "search_device_hit_counts",
      { query, spaceScope: spaceScope ?? null },
      async () => {
        const trimmed = query.trim().toLowerCase();
        if (!trimmed) return [];
        let items: PasteItemDto[] = [];
        try {
          items = await invoke<PasteItemDto[]>("search_items", { query, limit: 200, offset: 0 });
        } catch {
          items = [];
        }
        const byDevice = new Map<string, DeviceHitCountDto>();
        for (const it of items) {
          const existing = byDevice.get(it.origin_device_id);
          if (existing) {
            existing.hit_count += 1;
          } else {
            byDevice.set(it.origin_device_id, {
              device_id: it.origin_device_id,
              device_name: it.origin_device_name,
              hit_count: 1,
            });
          }
        }
        return Array.from(byDevice.values()).sort((a, b) => b.hit_count - a.hit_count);
      },
    ),

  setDeviceTabPref: (update: DeviceTabPrefUpdate) =>
    invokeWithFallback<void>(
      "set_device_tab_pref",
      { update },
      () => {
        const prev = fallbackState.devicePrefs[update.device_id] ?? { device_id: update.device_id };
        fallbackState.devicePrefs[update.device_id] = { ...prev, ...update };
        saveJson(STORAGE_DEVICE_PREFS_KEY, fallbackState.devicePrefs);
      },
    ),

  // --- Team Circles & Split-Route Dispatch ---
  openTeamDispatchWithItems: (itemIds: string[]) =>
    invokeTeam<void>(
      "open_team_dispatch_with_items",
      { itemIds },
      () => {
        emitLocalEvent("unisync://open-team-dispatch", { itemIds });
      },
    ),

  listTeamCircles: () =>
    invokeTeam<TeamCircleDto[]>(
      "list_team_circles",
      undefined,
      () => fallbackState.teamCircles.filter((c) => c.status === "active"),
    ),

  createTeamCircle: (params: {
    name: string;
    monogram?: string;
    ttlMode?: TeamTtlMode;
    joinPolicy?: TeamJoinPolicy;
    lanOnly?: boolean;
    allowMeshVpn?: boolean;
    stealthMdns?: boolean;
  }) =>
    invokeTeam<TeamCircleDto>(
      "create_team_circle",
      {
        name: params.name,
        monogram: params.monogram ?? null,
        ttlMode: params.ttlMode ?? "ephemeral_4h",
        joinPolicy: params.joinPolicy ?? "code_and_nearby",
        lanOnly: params.lanOnly ?? true,
        allowMeshVpn: params.allowMeshVpn ?? false,
        stealthMdns: params.stealthMdns ?? false,
      },
      () => {
        const now = Date.now();
        const ttlMode = params.ttlMode ?? "ephemeral_4h";
        const ttlMs =
          ttlMode === "ephemeral_4h"
            ? 4 * 3_600_000
            : ttlMode === "today"
              ? 16 * 3_600_000
              : null;
        const circleId = makeLocalId("team");
        const monogram = (params.monogram?.trim() || computeInitials(params.name)).slice(0, 2).toUpperCase();
        const roomCode = makeRoomCode();
        const circle: TeamCircleDto = {
          team_circle_id: circleId,
          name: params.name.trim() || "LAN Team",
          monogram,
          local_role: "host",
          ttl_mode: ttlMode,
          expires_at_ms: ttlMs ? now + ttlMs : null,
          join_policy: params.joinPolicy ?? "code_and_nearby",
          lan_only: params.lanOnly ?? true,
          allow_mesh_vpn: params.allowMeshVpn ?? false,
          allow_self_device_addition: true,
          stealth_mdns: params.stealthMdns ?? false,
          auto_accept_policy: "ask_every_time",
          room_code: roomCode,
          qr_uri: `unisync://team/v1/${circleId}?code=${roomCode.replace(/\s+/g, "")}`,
          epoch: 1,
          status: "active",
          members: [
            {
              user_id: "self-user",
              display_name: "You (Host)",
              initials: "YO",
              fingerprint_short: "#Aether",
              avatar_seed: circleId,
              role: "host",
              color_slot: 0,
              is_self: true,
              devices: [
                {
                  device_id: "self-device",
                  device_name: "This Device",
                  platform: "Desktop",
                  online: true,
                  latency_ms: 0.4,
                  color_slot: 0,
                  is_self: true,
                },
              ],
            },
          ],
          pending_join_requests: [],
          online_member_count: 1,
          online_device_count: 1,
          created_at_ms: now,
        };
        fallbackState.teamCircles = [circle, ...fallbackState.teamCircles];
        saveJson(STORAGE_TEAM_CIRCLES_KEY, fallbackState.teamCircles);
        return circle;
      },
    ),

  joinTeamCircleCode: (codeOrQr: string) =>
    invokeTeam<TeamCircleDto>(
      "join_team_circle_code",
      { codeOrQr },
      () => {
        const clean = codeOrQr.trim();
        const now = Date.now();
        const circleId = makeLocalId("team");
        const circle: TeamCircleDto = {
          team_circle_id: circleId,
          name: clean.startsWith("unisync://") ? "Joined team" : `Room ${clean.slice(0, 7)}`,
          monogram: "TC",
          local_role: "member",
          ttl_mode: "ephemeral_4h",
          expires_at_ms: now + 4 * 3_600_000,
          join_policy: "code_and_nearby",
          lan_only: true,
          allow_mesh_vpn: false,
          allow_self_device_addition: true,
          stealth_mdns: false,
          auto_accept_policy: "ask_every_time",
          room_code: clean.startsWith("unisync://") ? null : clean,
          qr_uri: clean.startsWith("unisync://") ? clean : null,
          epoch: 1,
          status: "active",
          members: [],
          pending_join_requests: [],
          online_member_count: 1,
          online_device_count: 1,
          created_at_ms: now,
        };
        fallbackState.teamCircles = [circle, ...fallbackState.teamCircles];
        saveJson(STORAGE_TEAM_CIRCLES_KEY, fallbackState.teamCircles);
        return circle;
      },
    ),

  requestTeamNearbyJoin: (teamCircleId: string, hostAddr?: string | null) =>
    invokeTeam<{ request_id: string; verification_code: string; motif_seed: string }>(
      "request_team_nearby_join",
      { teamCircleId, hostAddr: hostAddr ?? null },
      () => ({
        request_id: makeLocalId("req"),
        verification_code: makeRoomCode(),
        motif_seed: `${teamCircleId}:${Date.now()}`,
      }),
    ),

  respondTeamNearbyJoin: (requestId: string, approve: boolean) =>
    invokeTeam<void>(
      "respond_team_nearby_join",
      { requestId, approve },
      () => {
        for (const circle of fallbackState.teamCircles) {
          const req = circle.pending_join_requests.find((r) => r.request_id === requestId);
          if (req) {
            circle.pending_join_requests = circle.pending_join_requests.filter((r) => r.request_id !== requestId);
            if (approve) {
              const slot = TEAM_ASSIGNMENT_SLOTS[circle.members.length % TEAM_ASSIGNMENT_SLOTS.length];
              circle.members.push({
                user_id: req.user_id,
                display_name: req.display_name,
                initials: computeInitials(req.display_name),
                fingerprint_short: `#${req.motif_seed.slice(0, 4).toUpperCase()}`,
                avatar_seed: req.motif_seed,
                role: "member",
                color_slot: slot,
                devices: [
                  {
                    device_id: makeLocalId("dev"),
                    device_name: req.device_name,
                    platform: req.platform,
                    online: true,
                    latency_ms: 1.4,
                    color_slot: slot,
                  },
                ],
              });
              circle.online_member_count = circle.members.length;
              circle.online_device_count += 1;
              circle.epoch += 1;
            }
          }
        }
        saveJson(STORAGE_TEAM_CIRCLES_KEY, fallbackState.teamCircles);
      },
    ),

  revokeTeamMember: (teamCircleId: string, userId: string, deviceId?: string | null) =>
    invokeTeam<void>(
      "revoke_team_member",
      { teamCircleId, userId, deviceId: deviceId ?? null },
      () => {
        for (const circle of fallbackState.teamCircles) {
          if (circle.team_circle_id !== teamCircleId) continue;
          if (deviceId) {
            circle.members = circle.members
              .map((m) =>
                m.user_id === userId
                  ? { ...m, devices: m.devices.filter((d) => d.device_id !== deviceId) }
                  : m,
              )
              .filter((m) => m.devices.length > 0);
          } else {
            circle.members = circle.members.filter((m) => m.user_id !== userId);
          }
          circle.epoch += 1;
          circle.online_member_count = circle.members.filter((m) => m.devices.some((d) => d.online)).length;
          circle.online_device_count = circle.members.reduce(
            (sum, m) => sum + m.devices.filter((d) => d.online).length,
            0,
          );
        }
        saveJson(STORAGE_TEAM_CIRCLES_KEY, fallbackState.teamCircles);
      },
    ),

  leaveTeamCircle: (teamCircleId: string, dissolve = false) =>
    invokeTeam<void>(
      "leave_team_circle",
      { teamCircleId, dissolve },
      () => {
        fallbackState.teamCircles = fallbackState.teamCircles.filter(
          (c) => c.team_circle_id !== teamCircleId,
        );
        saveJson(STORAGE_TEAM_CIRCLES_KEY, fallbackState.teamCircles);
      },
    ),

  stageTeamFiles: (paths: string[]): Promise<PasteItemDto[]> =>
    invoke<PasteItemDto[]>("stage_team_files", { paths }),

  dispatchTeamBatch: (plan: TeamDispatchPlanDto) =>
    invoke<TeamDispatchBatchReceiptDto>("dispatch_team_batch", { plan }),

  cancelTeamDispatch: (dispatchId: string) =>
    invoke<void>("cancel_team_dispatch", { dispatchId }),

  listTeamInbox: (teamCircleId?: string | null) =>
    invokeTeam<TeamInboxBundleDto[]>(
      "list_team_inbox",
      { teamCircleId: teamCircleId ?? null },
      () => {
        const bundles = fallbackState.teamInbox.filter((b) =>
          b.items.some((it) => !it.is_dismissed),
        );
        if (!teamCircleId) return bundles;
        return bundles.filter((b) => b.team_circle_id === teamCircleId);
      },
    ),

  respondTeamOffer: (params: {
    dispatchId: string;
    action: "accept_all" | "accept_subset" | "decline";
    acceptedItemIds?: string[];
    autoAcceptSender?: boolean;
  }) =>
    invokeTeam<void>(
      "respond_team_offer",
      {
        dispatchId: params.dispatchId,
        action: params.action,
        acceptedItemIds: params.acceptedItemIds ?? null,
        autoAcceptSender: params.autoAcceptSender ?? false,
      },
      () => {
        const offer = fallbackState.pendingTeamOffers.find((o) => o.dispatch_id === params.dispatchId);
        fallbackState.pendingTeamOffers = fallbackState.pendingTeamOffers.filter(
          (o) => o.dispatch_id !== params.dispatchId,
        );
        if (offer && params.action !== "decline") {
          const acceptedSet = params.acceptedItemIds ? new Set(params.acceptedItemIds) : null;
          const items: TeamInboxItemDto[] = offer.items
            .filter((it) => !acceptedSet || acceptedSet.has(it.item_id))
            .map((it) => ({
              team_item_id: makeLocalId("titem"),
              dispatch_id: offer.dispatch_id,
              team_circle_id: offer.team_circle_id,
              team_circle_name: offer.team_circle_name,
              team_circle_monogram: offer.team_circle_monogram,
              sender_user_id: offer.sender_user_id,
              sender_display_name: offer.sender_display_name,
              sender_device_name: offer.sender_device_name,
              received_at_ms: Date.now(),
              expires_at_ms: offer.expires_at_ms,
              primary_type: it.primary_type,
              preview_text: it.preview_text,
              is_code_snippet: false,
              file_name: it.file_name ?? null,
              thumbnail_data_url: it.thumbnail_data_url ?? null,
              total_size_bytes: it.total_size_bytes,
              marked_sensitive: it.marked_sensitive,
              blake3_receipt: makeHexDigest(`${offer.dispatch_id}:${it.item_id}`),
              promoted_paste_id: null,
              is_dismissed: false,
              note: offer.note,
            }));
          if (items.length > 0) {
            fallbackState.teamInbox = [
              {
                dispatch_id: offer.dispatch_id,
                team_circle_id: offer.team_circle_id,
                team_circle_name: offer.team_circle_name,
                team_circle_monogram: offer.team_circle_monogram,
                sender_user_id: offer.sender_user_id,
                sender_display_name: offer.sender_display_name,
                sender_initials: offer.sender_initials,
                sender_device_name: offer.sender_device_name,
                received_at_ms: Date.now(),
                expires_at_ms: offer.expires_at_ms,
                note: offer.note,
                items,
                has_sensitive_items: items.some((i) => i.marked_sensitive),
                unread: true,
              },
              ...fallbackState.teamInbox,
            ];
            saveJson(STORAGE_TEAM_INBOX_KEY, fallbackState.teamInbox);
          }
        }
      },
    ),

  promoteTeamItem: (teamItemId: string, targetSpace?: SpaceId | null) =>
    invokeTeam<string>(
      "promote_team_item",
      { teamItemId, targetSpace: targetSpace ?? null },
      () => {
        const promotedId = makeLocalId("promoted");
        for (const bundle of fallbackState.teamInbox) {
          for (const item of bundle.items) {
            if (item.team_item_id === teamItemId) {
              item.promoted_paste_id = promotedId;
              item.promoted_space_id = targetSpace ?? null;
              bundle.unread = false;
            }
          }
        }
        saveJson(STORAGE_TEAM_INBOX_KEY, fallbackState.teamInbox);
        return promotedId;
      },
    ),

  dismissTeamInboxItem: (teamItemId: string) =>
    invokeTeam<void>(
      "dismiss_team_inbox_item",
      { teamItemId },
      () => {
        for (const bundle of fallbackState.teamInbox) {
          for (const item of bundle.items) {
            if (item.team_item_id === teamItemId) {
              item.is_dismissed = true;
            }
          }
          bundle.items = bundle.items.filter((i) => !i.is_dismissed);
        }
        fallbackState.teamInbox = fallbackState.teamInbox.filter((b) => b.items.length > 0);
        saveJson(STORAGE_TEAM_INBOX_KEY, fallbackState.teamInbox);
      },
    ),

  screenItemsShield: (itemIds: string[]) =>
    invoke<Record<string, ShieldFindingDto[]>>("screen_items_shield", { itemIds }),

  // --- v5.1 UniSync Spaces (CD-16 – CD-19) ---
  getSpacesState: () =>
    invokeWithFallback<SpacesStateDto>(
      "get_spaces_state",
      undefined,
      () => ({ ...fallbackState.spaces }),
    ),

  setSpacesEnabled: (enabled: boolean) =>
    invokeWithFallback<SpacesStateDto>(
      "set_spaces_enabled",
      { enabled },
      () => {
        fallbackState.spaces = {
          ...fallbackState.spaces,
          enabled,
          work_safe: enabled ? fallbackState.spaces.work_safe : false,
        };
        saveJson(STORAGE_SPACES_KEY, fallbackState.spaces);
        emitLocalEvent("unisync://spaces-changed", fallbackState.spaces);
        return { ...fallbackState.spaces };
      },
    ),

  setClipSpace: (itemId: string, spaceId: SpaceId) =>
    invokeWithFallback<void>(
      "set_clip_space",
      { itemId, spaceId },
      () => {
        fallbackState.clipSpaces[itemId] = {
          ...(fallbackState.clipSpaces[itemId] ?? { space_id: spaceId }),
          space_id: spaceId,
        };
        saveJson(STORAGE_CLIP_SPACES_KEY, fallbackState.clipSpaces);
      },
    ),

  bridgeClipOnce: (itemId: string, targetSpace: SpaceId, ttlSecs = 900) =>
    invokeWithFallback<{ expires_at_ms: number }>(
      "bridge_clip_once",
      { itemId, targetSpace, ttlSecs },
      () => {
        const expiresAt = Date.now() + ttlSecs * 1000;
        const existing = fallbackState.clipSpaces[itemId];
        fallbackState.clipSpaces[itemId] = {
          space_id: existing?.space_id ?? (targetSpace === "work" ? "personal" : "work"),
          is_bridged: true,
          bridged_expires_at_ms: expiresAt,
        };
        saveJson(STORAGE_CLIP_SPACES_KEY, fallbackState.clipSpaces);
        return { expires_at_ms: expiresAt };
      },
    ),

  setWorkSafe: (enabled: boolean) =>
    invokeWithFallback<SpacesStateDto>(
      "set_work_safe",
      { enabled },
      () => {
        fallbackState.spaces = {
          ...fallbackState.spaces,
          work_safe: enabled,
          active_scope: enabled ? "work" : fallbackState.spaces.active_scope,
        };
        saveJson(STORAGE_SPACES_KEY, fallbackState.spaces);
        emitLocalEvent("unisync://spaces-changed", fallbackState.spaces);
        return { ...fallbackState.spaces };
      },
    ),

  // A native refusal must not be replaced with an unsigned local role.
  setDeviceSpaceRole: (deviceId: string, role: DeviceSpaceRole) =>
    invoke<SpacesStateDto>("set_device_space_role", { deviceId, role }),

  upsertSpaceRoutingRule: (rule: SpaceRoutingRuleDto) =>
    invokeWithFallback<SpacesStateDto>(
      "upsert_space_routing_rule",
      { rule },
      () => {
        const rules = fallbackState.spaces.routing_rules;
        const routing_rules = rules.some(r => r.rule_id === rule.rule_id)
          ? rules.map(r => r.rule_id === rule.rule_id ? rule : r)
          : [...rules, rule];
        fallbackState.spaces = { ...fallbackState.spaces, routing_rules };
        saveJson(STORAGE_SPACES_KEY, fallbackState.spaces);
        emitLocalEvent("unisync://spaces-changed", fallbackState.spaces);
        return { ...fallbackState.spaces };
      },
    ),

  deleteSpaceRoutingRule: (ruleId: string) =>
    invokeWithFallback<SpacesStateDto>(
      "delete_space_routing_rule",
      { ruleId },
      () => {
        const routing_rules = fallbackState.spaces.routing_rules.filter(rule => rule.rule_id !== ruleId);
        fallbackState.spaces = { ...fallbackState.spaces, routing_rules };
        saveJson(STORAGE_SPACES_KEY, fallbackState.spaces);
        emitLocalEvent("unisync://spaces-changed", fallbackState.spaces);
        return { ...fallbackState.spaces };
      },
    ),

  // --- Sequential Paste Stack (FIFO / LIFO · CD-04, CD-07) ---
  getPasteStackState: () =>
    invokeWithFallback<PasteStackStateDto>(
      "get_paste_stack_state",
      undefined,
      () => ({ ...fallbackState.pasteStack, items: [...fallbackState.pasteStack.items] }),
    ),

  armPasteStack: (armed: boolean) =>
    invokeWithFallback<PasteStackStateDto>(
      "arm_paste_stack",
      { armed },
      () => {
        fallbackState.pasteStack = { ...fallbackState.pasteStack, armed };
        emitLocalEvent("unisync://paste-stack-changed", fallbackState.pasteStack);
        return { ...fallbackState.pasteStack };
      },
    ),

  enqueuePasteStack: (itemId: string, itemHint?: Partial<PasteStackItemDto>) =>
    invokeWithFallback<PasteStackStateDto>(
      "enqueue_paste_stack",
      { itemId },
      () => {
        const exists = fallbackState.pasteStack.items.some((i) => i.item_id === itemId);
        if (!exists) {
          fallbackState.pasteStack.items = [
            ...fallbackState.pasteStack.items,
            {
              item_id: itemId,
              preview_text: itemHint?.preview_text ?? itemId,
              primary_type: itemHint?.primary_type ?? "Text",
              origin_device_name: itemHint?.origin_device_name ?? "This Device",
              is_otp: Boolean(itemHint?.is_otp),
              expires_at_ms: itemHint?.expires_at_ms ?? null,
              enqueued_at_ms: Date.now(),
            },
          ];
        }
        fallbackState.pasteStack.armed = true;
        emitLocalEvent("unisync://paste-stack-changed", fallbackState.pasteStack);
        return { ...fallbackState.pasteStack, items: [...fallbackState.pasteStack.items] };
      },
    ),

  dequeuePasteStack: (itemId: string) =>
    invokeWithFallback<PasteStackStateDto>(
      "dequeue_paste_stack",
      { itemId },
      () => {
        fallbackState.pasteStack.items = fallbackState.pasteStack.items.filter((i) => i.item_id !== itemId);
        emitLocalEvent("unisync://paste-stack-changed", fallbackState.pasteStack);
        return { ...fallbackState.pasteStack, items: [...fallbackState.pasteStack.items] };
      },
    ),

  setPasteStackMode: (mode: PasteStackMode) =>
    invokeWithFallback<PasteStackStateDto>(
      "set_paste_stack_mode",
      { mode },
      () => {
        fallbackState.pasteStack = { ...fallbackState.pasteStack, mode };
        emitLocalEvent("unisync://paste-stack-changed", fallbackState.pasteStack);
        return { ...fallbackState.pasteStack };
      },
    ),

  loadPasteStack: (itemIds: string[], mode: PasteStackMode = "fifo", itemHints?: PasteItemDto[]) =>
    invokeWithFallback<PasteStackStateDto>(
      "load_paste_stack",
      { itemIds, mode },
      () => {
        const hintMap = new Map<string, PasteItemDto>((itemHints ?? []).map((it) => [it.id, it]));
        const now = Date.now();
        fallbackState.pasteStack = {
          armed: itemIds.length > 0,
          mode,
          items: itemIds.map((id) => {
            const h = hintMap.get(id);
            return {
              item_id: id,
              preview_text: h?.preview_text || h?.file_name || id,
              primary_type: h?.primary_type ?? "Text",
              origin_device_name: h?.origin_device_name ?? "This Device",
              is_otp: Boolean(h?.otp_info),
              expires_at_ms: h?.expires_at_ms ?? null,
              enqueued_at_ms: now,
            };
          }),
          can_undo_last_pop: false,
          last_popped_item: null,
          last_popped_at_ms: null,
          auto_pop_experimental: fallbackState.pasteStack.auto_pop_experimental,
        };
        emitLocalEvent("unisync://paste-stack-changed", fallbackState.pasteStack);
        return { ...fallbackState.pasteStack, items: [...fallbackState.pasteStack.items] };
      },
    ),

  pasteStackNext: (plainTextOnly = false) =>
    invokeWithFallback<{ popped: PasteStackItemDto | null; state: PasteStackStateDto } & PasteStackResultDto>(
      "paste_stack_next",
      { plainTextOnly },
      async () => {
        const list = [...fallbackState.pasteStack.items];
        if (list.length === 0) {
          fallbackState.pasteStack.armed = false;
          return { popped: null, state: { ...fallbackState.pasteStack } };
        }
        const popped = fallbackState.pasteStack.mode === "fifo" ? list.shift()! : list.pop()!;
        try {
          await invoke("paste_item", {
            itemId: popped.item_id,
            plainTextOnly,
            autoPaste: true,
            promote: false,
          });
        } catch {
          // fallback no-op when running outside Tauri
        }
        fallbackState.pasteStack = {
          ...fallbackState.pasteStack,
          items: list,
          armed: list.length > 0,
          can_undo_last_pop: true,
          last_popped_item: popped,
          last_popped_at_ms: Date.now(),
        };
        emitLocalEvent("unisync://paste-stack-changed", fallbackState.pasteStack);
        return { popped, state: { ...fallbackState.pasteStack, items: [...list] } };
      },
    ),

  /** Copies the whole text of the queued clips as one, and takes those clips out of the queue. */
  copyPasteStackJoined: (separator: string) =>
    invokeWithFallback<{ copied: number; state: PasteStackStateDto }>(
      "copy_paste_stack_joined",
      { separator },
      () => {
        const joinable = (item: PasteStackItemDto) => !item.is_otp && item.primary_type !== "Image" && item.primary_type !== "File";
        const copied = fallbackState.pasteStack.items.filter(joinable).length;
        fallbackState.pasteStack = { ...fallbackState.pasteStack, items: fallbackState.pasteStack.items.filter(item => !joinable(item)) };
        emitLocalEvent("unisync://paste-stack-changed", fallbackState.pasteStack);
        return { copied, state: { ...fallbackState.pasteStack } };
      },
    ),

  clearPasteStack: () =>
    invokeWithFallback<PasteStackStateDto>(
      "clear_paste_stack",
      undefined,
      () => {
        fallbackState.pasteStack = {
          ...fallbackState.pasteStack,
          armed: false,
          items: [],
          can_undo_last_pop: false,
          last_popped_item: null,
          last_popped_at_ms: null,
        };
        emitLocalEvent("unisync://paste-stack-changed", fallbackState.pasteStack);
        return { ...fallbackState.pasteStack };
      },
    ),

  undoPasteStackPop: () =>
    invokeWithFallback<PasteStackStateDto>(
      "undo_paste_stack_pop",
      undefined,
      () => {
        const last = fallbackState.pasteStack.last_popped_item;
        if (last) {
          const items =
            fallbackState.pasteStack.mode === "fifo"
              ? [last, ...fallbackState.pasteStack.items]
              : [...fallbackState.pasteStack.items, last];
          fallbackState.pasteStack = {
            ...fallbackState.pasteStack,
            armed: true,
            items,
            can_undo_last_pop: false,
            last_popped_item: null,
            last_popped_at_ms: null,
          };
          emitLocalEvent("unisync://paste-stack-changed", fallbackState.pasteStack);
        }
        return { ...fallbackState.pasteStack, items: [...fallbackState.pasteStack.items] };
      },
    ),

  // --- Lean 4-Label Window Orchestration & Hotkeys ---
  openQuickOverlay: (payload: OverlayOpenPayload) =>
    invokeWithFallback<void>(
      "open_quick_overlay",
      { payload },
      () => {
        emitLocalEvent("unisync://overlay-open", payload);
      },
    ),

  /** Checks whether macOS currently allows UniSync to paste without showing a prompt. */
  checkPastePermission: () =>
    invokeWithFallback<boolean>("check_paste_permission", undefined, () => true),

  /** Asks macOS to let UniSync paste for you. Resolves to whether it already may. */
  requestPastePermission: () => invoke<boolean>("request_paste_permission"),

  /** Tells the pop-up cards' window how tall its cards are, so none is cut off. */
  resizeAmbientHud: (logicalHeight: number) =>
    invokeWithFallback<void>("resize_ambient_hud", { logicalHeight }, () => undefined),

  hideQuickOverlay: () =>
    invokeWithFallback<void>("hide_quick_overlay", undefined, () => undefined),

  pendingWorkOverlay: () => invoke<WorkOverlayOpen | null>("pending_work_overlay"),

  acknowledgeWorkOverlay: (id: number) => invoke<void>("acknowledge_work_overlay", { id }),

  switchQuickOverlayMode: (mode: OverlayMode, payload?: Partial<OverlayOpenPayload>) =>
    invokeWithFallback<void>(
      "switch_quick_overlay_mode",
      { mode, payload: payload ?? null },
      () => {
        emitLocalEvent("unisync://overlay-open", { mode, ...payload });
      },
    ),

  openShelfPopover: (mode: ShelfPopoverMode, anchorRect?: { x: number; y: number; width: number; height: number }) =>
    invokeWithFallback<void>(
      "open_shelf_popover",
      { mode, anchorRect: anchorRect ?? null },
      () => {
        emitLocalEvent("unisync://shelf-popover", mode);
      },
    ),

  hideShelfPopover: () =>
    invokeWithFallback<void>("hide_shelf_popover", undefined, () => undefined),

  focusMainItem: (itemId: string) =>
    invokeWithFallback<void>(
      "focus_main_item",
      { itemId },
      () => {
        emitLocalEvent("unisync://focus-main-item", { itemId });
      },
    ),

  getHotkeyPrefs: () =>
    invokeWithFallback<HotkeyPrefsDto>(
      "get_hotkey_prefs",
      undefined,
      () => ({ ...fallbackState.hotkeys }),
    ),

  setHotkeyPrefs: (prefs: HotkeyPrefsDto) =>
    invokeWithFallback<HotkeyPrefsDto>(
      "set_hotkey_prefs",
      // Older versions could save this on. It is refused now, and would block every other change.
      { prefs: { ...prefs, experimental_auto_pop: false } },
      () => {
        fallbackState.hotkeys = { ...prefs };
        saveJson(STORAGE_HOTKEYS_KEY, fallbackState.hotkeys);
        return { ...fallbackState.hotkeys };
      },
    ),

  stageItemsForDrag: (itemIds: string[]) =>
    invokeWithFallback<{ staged_paths: string[]; expires_at_ms: number }>(
      "stage_items_for_drag",
      { itemIds },
      () => ({
        staged_paths: [],
        expires_at_ms: Date.now() + 15 * 60_000,
      }),
    ),

  // --- Opt-In Remote Computer Controls (PRO-86) ---
  listRemoteControlGrants: () =>
    invokeWithFallback<RemoteControlGrantsStateDto>(
      "list_remote_control_grants",
      undefined,
      async () => {
        let peers: PeerDto[] = [];
        try {
          const status = await invoke<StatusDto>("get_status");
          peers = status?.peers ?? [];
        } catch {
          peers = [];
        }
        const grantsById = new Map(
          fallbackState.remoteControlGrants.map((g) => [g.controller_device_id, g]),
        );
        const eligible_peers: EligibleRemoteControllerDto[] = peers
          .filter((p) => !p.is_self && /^(android|ios)$/i.test((p.platform || "").trim()))
          .map((p) => {
            const grant = grantsById.get(p.device_id) ?? null;
            return {
              device_id: p.device_id,
              device_name: p.device_name,
              platform: p.platform,
              connected: p.connected,
              last_seen_ms: p.last_seen_ms,
              grant: grant ? { ...grant, granted_scopes: [...grant.granted_scopes] } : null,
            };
          });
        return {
          grants: fallbackState.remoteControlGrants.map((g) => ({
            ...g,
            granted_scopes: [...g.granted_scopes],
          })),
          eligible_peers,
        };
      },
    ),

  setRemoteControlGrant: (
    controllerDeviceId: string,
    grantedScopes: RemoteControlScope[],
    label: string,
  ) =>
    invokeWithFallback<RemoteControlGrantDto>(
      "set_remote_control_grant",
      { controllerDeviceId, grantedScopes, label },
      () => {
        const uniqueScopes = Array.from(new Set(grantedScopes));
        if (uniqueScopes.length === 0) {
          throw new Error("Select at least one permission scope.");
        }
        const grant: RemoteControlGrantDto = {
          controller_device_id: controllerDeviceId,
          granted_scopes: uniqueScopes,
          granted_at_ms: Date.now(),
          label,
        };
        fallbackState.remoteControlGrants = [
          ...fallbackState.remoteControlGrants.filter(
            (g) => g.controller_device_id !== controllerDeviceId,
          ),
          grant,
        ];
        emitLocalEvent<RemoteSettingsChangedEventDto>("remote-settings-changed", {
          change: "grant_updated",
        });
        return { ...grant, granted_scopes: [...grant.granted_scopes] };
      },
    ),

  revokeRemoteControlGrant: (controllerDeviceId: string) =>
    invokeWithFallback<RevokeRemoteControlGrantDto>(
      "revoke_remote_control_grant",
      { controllerDeviceId },
      () => {
        const before = fallbackState.remoteControlGrants.length;
        fallbackState.remoteControlGrants = fallbackState.remoteControlGrants.filter(
          (g) => g.controller_device_id !== controllerDeviceId,
        );
        const revoked = fallbackState.remoteControlGrants.length < before;
        if (revoked) {
          emitLocalEvent<RemoteSettingsChangedEventDto>("remote-settings-changed", {
            change: "grant_revoked",
          });
        }
        return { revoked };
      },
    ),

  // ===========================================================================
  // Events (Existing + Aether v5.1)
  // ===========================================================================

  onEngineChanged: (handler: () => void): Promise<UnlistenFn> =>
    listen("unisync://changed", () => handler()),

  onPresenceLag: (handler: () => void): Promise<UnlistenFn> =>
    listen("unisync://presence-lag", () => handler()),

  onPickerShown: (handler: (surface: "standard" | "send" | "circle" | "settings") => void): Promise<UnlistenFn> =>
    listen<"standard" | "send" | "circle" | "settings">("unisync://picker-shown", ({ payload }) => handler(payload)),

  onArrival: (handler: (arrival: Arrival) => void): Promise<UnlistenFn> =>
    listen<Arrival>("unisync://item-arrived", ({ payload }) => handler(payload)),

  onTransferUpdated: (handler: (t: FileTransferDto) => void): Promise<UnlistenFn> =>
    listen<FileTransferDto>("unisync://transfer", (e) => handler(e.payload)),

  onUpdateProgress: (handler: (p: UpdateProgressDto) => void): Promise<UnlistenFn> =>
    listen<UpdateProgressDto>("unisync://update-progress", (e) => handler(e.payload)),

  onShowUpdateTab: (handler: () => void): Promise<UnlistenFn> =>
    listen("unisync://open-updates", () => handler()),

  onOtpArrival: (handler: (event: OtpArrivalEventDto) => void): Promise<UnlistenFn> =>
    listen<OtpArrivalEventDto>("otp-arrival", ({ payload }) => handler(payload)),

  onOtpExpired: (handler: (event: OtpExpiredEventDto) => void): Promise<UnlistenFn> =>
    listen<OtpExpiredEventDto>("otp-expired", ({ payload }) => handler(payload)),

  onOtpConfigChanged: (handler: (config: OtpConfigDto) => void): Promise<UnlistenFn> =>
    listen<OtpConfigDto>("otp-config-changed", ({ payload }) => handler(payload)),

  // Aether v5.1 Events
  onOverlayOpen: (handler: (payload: OverlayOpenPayload) => void): Promise<UnlistenFn> =>
    listenWithFallback<OverlayOpenPayload>("unisync://overlay-open", handler),

  onWorkOverlayOpen: (handler: (event: WorkOverlayOpen) => void): Promise<UnlistenFn> =>
    listenWithFallback("unisync://work-overlay-open", handler),

  /** The other quick overlay window opened in place of this one. */
  onOverlayReplaced: (handler: () => void): Promise<UnlistenFn> =>
    listenWithFallback("unisync://overlay-replaced", handler),

  onAmbientHudUpdated: (handler: (state: AmbientHudStateDto) => void): Promise<UnlistenFn> =>
    listenWithFallback<AmbientHudStateDto>("unisync://ambient-hud", handler),

  onShelfPopoverOpen: (handler: (mode: ShelfPopoverMode) => void): Promise<UnlistenFn> =>
    listenWithFallback<ShelfPopoverMode>("unisync://shelf-popover", handler),

  onTeamDispatchOpen: (handler: (payload: { itemIds: string[] }) => void): Promise<UnlistenFn> =>
    listenWithFallback<{ itemIds: string[] }>("unisync://open-team-dispatch", handler),

  onTeamOfferArrival: (handler: (offer: TeamArrivalOfferDto) => void): Promise<UnlistenFn> =>
    listenWithFallback<TeamArrivalOfferDto>("unisync://team-offer", handler),

  onTeamReceiptUpdated: (handler: (receipt: TeamDispatchBatchReceiptDto) => void): Promise<UnlistenFn> =>
    listen<TeamDispatchBatchReceiptDto>("unisync://team-receipt", ({ payload }) => handler(payload)),

  onFocusMainItem: (handler: (payload: { itemId: string }) => void): Promise<UnlistenFn> =>
    listenWithFallback<{ itemId: string }>("unisync://focus-main-item", handler),

  onPasteStackChanged: (handler: (state: PasteStackStateDto) => void): Promise<UnlistenFn> =>
    listenWithFallback<PasteStackStateDto>("unisync://paste-stack-changed", handler),

  onPasteStackResult: (handler: (result: PasteStackResultDto) => void): Promise<UnlistenFn> =>
    listenWithFallback<PasteStackResultDto>("unisync://paste-stack-result", handler),

  onSpacesChanged: (handler: (state: SpacesStateDto) => void): Promise<UnlistenFn> =>
    listenWithFallback<SpacesStateDto>("unisync://spaces-changed", handler),

  onAppearanceChanged: (handler: (appearance: Appearance) => void): Promise<UnlistenFn> =>
    listenWithFallback<Appearance>("unisync://appearance-changed", handler),

  onRemoteSettingsChanged: (
    handler: (payload: RemoteSettingsChangedEventDto) => void,
  ): Promise<UnlistenFn> =>
    listenWithFallback<RemoteSettingsChangedEventDto>("remote-settings-changed", handler),
};
