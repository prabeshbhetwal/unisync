import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent,
  type DragEvent,
  type ReactNode,
} from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  ArrowLeft,
  ArrowRight,
  Check,
  ChevronRight,
  CircleDot,
  Copy,
  Cpu,
  Download,
  File,
  FileUp,
  FolderOpen,
  Globe,
  KeyRound,
  Laptop,
  Lock,
  Monitor,
  Plus,
  Puzzle,
  QrCode,
  RefreshCw,
  Send,
  Settings2,
  ShieldCheck,
  Smartphone,
  Sparkles,
  Trash2,
  Upload,
  UsersRound,
  Wifi,
  X,
} from "lucide-react";
import { open, save } from "@tauri-apps/plugin-dialog";
import QRCode from "qrcode";
import { api } from "./api";
import { AppearanceControls } from "./appearance";
import { Brand } from "./brand";
import { copyValue, formatSize, presenceDetail, timeAgo, Transport } from "./clips";
import { OtpSettingsSection } from "./OtpSettingsSection";
import type {
  Appearance,
  ClipboardDownloadMode,
  ClipboardDownloadPolicy,
  ClipboardDownloadPolicyState,
  DiscoveredPeerDto,
  FileTransferDto,
  NearbyPairingPrompt,
  PairingOfferDto,
  PeerDto,
  PluginDto,
  StatusDto,
  UpdateCheckDto,
  UpdateProgressDto,
} from "./types";
import "./workspace.css";

type Notify = (title: string, detail?: string) => void;
type Run = (task: () => Promise<unknown>, success?: string) => Promise<boolean>;

export const PIN_ROTATION_DEFAULT_SECS = 30;
export const QR_OFFER_DEFAULT_SECS = 180;
export const MIB_BYTES = 1024 * 1024;
export const CLIPBOARD_POLICY_PRESETS_MIB = [5, 10, 25, 50, 100, 250] as const;

export function defaultLimitMibForPlatform(platform: string): number {
  const normalized = platform.trim().toLowerCase();
  if (normalized.includes("win")) return 100;
  if (normalized.includes("mac")) return 50;
  if (normalized.includes("linux")) return 25;
  if (normalized.includes("android")) return 10;
  if (normalized.includes("ios")) return 5;
  return 50;
}

export function formatPolicyLimit(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const gib = 1024 * 1024 * 1024;
  if (bytes >= gib && bytes % gib === 0) return `${bytes / gib} GB`;
  if (bytes >= MIB_BYTES) {
    const mb = bytes / MIB_BYTES;
    return Number.isInteger(mb) ? `${mb} MB` : `${Number(mb.toFixed(1))} MB`;
  }
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${Math.round(bytes)} B`;
}

export function describeClipboardPolicy(policy: ClipboardDownloadPolicy): string {
  switch (policy.mode) {
    case "off":
      return "Off (history only)";
    case "text_only":
      return "Text and links only";
    case "size_limit":
      return `Text + attachments up to ${formatPolicyLimit(policy.limit_bytes)}`;
  }
}

export function limitBytesToMibInput(bytes: number, platform: string): string {
  if (Number.isFinite(bytes) && bytes > 0) {
    const mib = bytes / MIB_BYTES;
    return Number.isInteger(mib) ? String(mib) : String(Number(mib.toFixed(2)));
  }
  return String(defaultLimitMibForPlatform(platform));
}

export function parseLimitMibInput(raw: string): { bytes: number; error: string | null } {
  const trimmed = raw.trim();
  if (!trimmed) return { bytes: 0, error: "Enter an attachment size limit in MB." };
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed) || parsed <= 0) {
    return { bytes: 0, error: "Enter a size limit greater than 0 MB." };
  }
  if (parsed > 1_048_576) {
    return { bytes: 0, error: "Size limit is too large. Enter 1,048,576 MB (1 TB) or less." };
  }
  const bytes = Math.round(parsed * MIB_BYTES);
  if (bytes < 1) {
    return { bytes: 0, error: "Enter a size limit greater than 0 MB." };
  }
  return { bytes, error: null };
}

export function buildClipboardPolicy(
  mode: ClipboardDownloadMode,
  limitMibRaw: string,
): { policy: ClipboardDownloadPolicy | null; error: string | null } {
  if (mode === "off" || mode === "text_only") {
    return { policy: { mode, limit_bytes: 0 }, error: null };
  }
  const parsed = parseLimitMibInput(limitMibRaw);
  if (parsed.error) return { policy: null, error: parsed.error };
  return { policy: { mode: "size_limit", limit_bytes: parsed.bytes }, error: null };
}

export function clipboardPoliciesEqual(
  a: ClipboardDownloadPolicy,
  b: ClipboardDownloadPolicy,
): boolean {
  return a.mode === b.mode && a.limit_bytes === b.limit_bytes;
}

const TRANSPORT_ORDER = ["Lan", "MeshVpn", "P2pIroh", "OfflineRelay", null] as const;

export function formatCountdown(seconds: number): string {
  const clamped = Math.max(0, Math.floor(seconds));
  return `${Math.floor(clamped / 60)}:${String(clamped % 60).padStart(2, "0")}`;
}

export type ReleaseNotesBlock =
  | { kind: "heading"; text: string }
  | { kind: "list"; items: string[] }
  | { kind: "paragraph"; text: string };

const CHANGELOG_SECTION_HEADINGS = new Set([
  "added",
  "improved",
  "fixed",
  "changed",
  "deprecated",
  "removed",
  "security",
  "notes",
]);

function stripHtmlBlock(input: string, tag: string): string {
  return input.replace(new RegExp(`<${tag}\\b[^>]*>[\\s\\S]*?<\\/${tag}>`, "gi"), "");
}

function normalizeReleaseNotesText(raw: string): string {
  let text = raw.trim();
  if (!text) return "";
  if (/<\/?[a-z!][\s\S]*?>/i.test(text)) {
    text = stripHtmlBlock(text, "style");
    text = stripHtmlBlock(text, "head");
    text = stripHtmlBlock(text, "script");
    text = text
      .replace(/<\/h1>/gi, "\n\n")
      .replace(/<h[23]\b[^>]*>/gi, "\n\n")
      .replace(/<\/h[23]>/gi, "\n")
      .replace(/<\/p>/gi, "\n")
      .replace(/<br\s*\/?>/gi, "\n")
      .replace(/<li\b[^>]*>/gi, "• ")
      .replace(/<\/li>/gi, "\n")
      .replace(/<\/[uo]l>/gi, "\n")
      .replace(/<[^>]+>/g, "");
    text = text
      .replace(/&quot;/g, "\"")
      .replace(/&apos;|&#39;/g, "'")
      .replace(/&lt;/g, "<")
      .replace(/&gt;/g, ">")
      .replace(/&nbsp;/g, " ")
      .replace(/&amp;/g, "&");
  }
  return text;
}

export function parseReleaseNotes(raw: string): ReleaseNotesBlock[] {
  const normalized = normalizeReleaseNotesText(raw);
  if (!normalized) return [];

  const blocks: ReleaseNotesBlock[] = [];
  let currentList: string[] | null = null;

  const flushList = () => {
    if (currentList && currentList.length > 0) {
      blocks.push({ kind: "list", items: currentList });
    }
    currentList = null;
  };

  for (const rawLine of normalized.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) {
      flushList();
      continue;
    }

    const mdHeading = line.match(/^#{1,4}\s+(.+)$/);
    if (mdHeading) {
      flushList();
      blocks.push({ kind: "heading", text: mdHeading[1].trim() });
      continue;
    }

    const bullet = line.match(/^(?:•|-|\*)\s+(.+)$/);
    if (bullet) {
      if (!currentList) currentList = [];
      currentList.push(bullet[1].trim());
      continue;
    }

    if (CHANGELOG_SECTION_HEADINGS.has(line.toLowerCase())) {
      flushList();
      blocks.push({ kind: "heading", text: line });
      continue;
    }

    flushList();
    blocks.push({ kind: "paragraph", text: line });
  }
  flushList();

  if (
    blocks.length > 1 &&
    (blocks[0].kind === "paragraph" || blocks[0].kind === "heading") &&
    /^what['’]s new in unisync\b/i.test(blocks[0].text)
  ) {
    blocks.shift();
  }

  return blocks;
}

function renderInlineReleaseText(text: string): ReactNode[] {
  const parts: ReactNode[] = [];
  const tokenPattern = /(`[^`]+`|\*\*[^*]+\*\*)/g;
  let lastIndex = 0;
  let key = 0;
  for (const match of text.matchAll(tokenPattern)) {
    const idx = match.index ?? 0;
    if (idx > lastIndex) parts.push(text.slice(lastIndex, idx));
    const token = match[0];
    if (token.startsWith("`") && token.endsWith("`")) {
      parts.push(<code key={key++}>{token.slice(1, -1)}</code>);
    } else if (token.startsWith("**") && token.endsWith("**")) {
      parts.push(<strong key={key++}>{token.slice(2, -2)}</strong>);
    } else {
      parts.push(token);
    }
    lastIndex = idx + token.length;
  }
  if (lastIndex < text.length) parts.push(text.slice(lastIndex));
  return parts;
}

function ReleaseNotes({ notes }: { notes: string }) {
  const blocks = useMemo(() => parseReleaseNotes(notes), [notes]);
  if (blocks.length === 0) return null;
  return (
    <div className="ws-release-notes" role="region" aria-label="Release notes">
      {blocks.map((block, index) => {
        if (block.kind === "heading") {
          return <h4 key={index}>{block.text}</h4>;
        }
        if (block.kind === "list") {
          return (
            <ul key={index}>
              {block.items.map((item, itemIdx) => (
                <li key={itemIdx}>{renderInlineReleaseText(item)}</li>
              ))}
            </ul>
          );
        }
        return <p key={index}>{renderInlineReleaseText(block.text)}</p>;
      })}
    </div>
  );
}

export function deviceInitials(name: string): string {
  const cleaned = name.trim();
  if (!cleaned) return "?";
  const words = cleaned
    .replace(/['’]s\b/gi, "")
    .split(/[\s\-_./]+/)
    .filter(Boolean);
  if (words.length >= 2) {
    const first = Array.from(words[0])[0] ?? "";
    const second = Array.from(words[1])[0] ?? "";
    return (first + second).toUpperCase();
  }
  const token = words[0] ?? cleaned;
  const camelParts = token.match(/[A-Z][a-z0-9]*|[a-z]+|[0-9]+/g);
  if (camelParts && camelParts.length >= 2) {
    return ((camelParts[0][0] ?? "") + (camelParts[1][0] ?? "")).toUpperCase();
  }
  const chars = Array.from(token);
  return chars.slice(0, 2).join("").toUpperCase();
}

export function sortNearbyPeers(
  peers: DiscoveredPeerDto[],
  pairedIds: ReadonlySet<string>,
): DiscoveredPeerDto[] {
  const seen = new Set<string>();
  const filtered: DiscoveredPeerDto[] = [];
  for (const peer of peers) {
    if (pairedIds.has(peer.device_id) || seen.has(peer.device_id)) continue;
    seen.add(peer.device_id);
    filtered.push(peer);
  }
  return filtered.sort(
    (a, b) =>
      Number(b.supports_nearby_pairing) - Number(a.supports_nearby_pairing) ||
      a.device_name.localeCompare(b.device_name, undefined, { sensitivity: "base" }) ||
      a.device_id.localeCompare(b.device_id),
  );
}

export function sortCirclePeers(peers: PeerDto[]): PeerDto[] {
  return [...peers].sort(
    (a, b) =>
      Number(b.is_self) - Number(a.is_self) ||
      Number(b.connected) - Number(a.connected) ||
      TRANSPORT_ORDER.indexOf(a.transport_tier) - TRANSPORT_ORDER.indexOf(b.transport_tier) ||
      Number(b.seen_on_lan) - Number(a.seen_on_lan) ||
      a.device_name.localeCompare(b.device_name, undefined, { sensitivity: "base" }) ||
      a.device_id.localeCompare(b.device_id),
  );
}

export function peerPresenceSummary(
  peer: PeerDto,
  now = Date.now(),
): { statusLabel: string; detail: string; dotClass: string; stateClass: string } {
  if (peer.is_self) {
    return {
      statusLabel: "This device",
      detail: `${peer.platform} · This device`,
      dotClass: "is-self",
      stateClass: "",
    };
  }
  if (peer.connected) {
    return {
      statusLabel: "Online",
      detail: `${peer.platform} · Online`,
      dotClass: "is-lan",
      stateClass: "is-lan",
    };
  }
  if (peer.seen_on_lan) {
    return {
      statusLabel: "Nearby",
      detail: `${peer.platform} · Nearby on this network`,
      dotClass: "is-lan",
      stateClass: "is-lan",
    };
  }
  const lastTs = peer.last_seen_ms ?? peer.last_connected_ms;
  return {
    statusLabel: "Offline",
    detail: lastTs ? `${peer.platform} · Last seen ${timeAgo(lastTs, now)}` : `${peer.platform} · Offline`,
    dotClass: "",
    stateClass: "",
  };
}

export function middleTruncatePath(
  rawPath: string,
  maxNameLen = 38,
): { name: string; displayName: string; parent: string } {
  const trimmed = rawPath.replace(/[\\/]+$/, "") || rawPath;
  const parts = trimmed.split(/[\\/]/).filter(Boolean);
  const name = parts.at(-1) || rawPath;
  const parentParts = parts.slice(0, -1);
  const parent =
    parentParts.length <= 2
      ? parentParts.join("/")
      : `…/${parentParts.slice(-2).join("/")}`;

  if (name.length <= maxNameLen) {
    return { name, displayName: name, parent };
  }
  const dot = name.lastIndexOf(".");
  if (dot > 0 && name.length - dot <= 10) {
    const ext = name.slice(dot);
    const keepStart = Math.max(8, maxNameLen - ext.length - 5);
    const keepEnd = Math.min(4, Math.max(0, dot - keepStart));
    return {
      name,
      displayName: `${name.slice(0, keepStart)}…${name.slice(dot - keepEnd)}`,
      parent,
    };
  }
  const head = Math.ceil((maxNameLen - 1) / 2);
  const tail = Math.floor((maxNameLen - 1) / 2);
  return {
    name,
    displayName: `${name.slice(0, head)}…${name.slice(-tail)}`,
    parent,
  };
}

export function extractDroppedPaths(data: {
  files?: ArrayLike<{ path?: string }> | null;
  uriList?: string | null;
}): string[] {
  const out: string[] = [];
  const push = (value: string) => {
    const clean = value.trim();
    if (clean && !out.includes(clean)) out.push(clean);
  };
  if (data.files) {
    for (let index = 0; index < data.files.length; index += 1) {
      const file = data.files[index];
      if (file && typeof file.path === "string" && file.path.trim()) {
        push(file.path);
      }
    }
  }
  if (data.uriList) {
    for (const rawLine of data.uriList.split(/\r?\n/)) {
      const line = rawLine.trim();
      if (!line || line.startsWith("#") || !/^file:\/\//i.test(line)) continue;
      try {
        const parsed = new URL(line);
        let decoded = decodeURIComponent(parsed.pathname);
        if (/^\/[A-Za-z]:\//.test(decoded)) {
          decoded = decoded.slice(1);
        }
        if (parsed.hostname && parsed.hostname !== "localhost") {
          decoded = `//${parsed.hostname}${decoded}`;
        }
        push(decoded);
      } catch {
        // Ignore malformed file URIs.
      }
    }
  }
  return out;
}

export function computePinRotationDelayMs(expiresAtMs: number, nowMs: number): number {
  const remaining = expiresAtMs - nowMs;
  if (!Number.isFinite(remaining) || remaining <= 0) return 250;
  return Math.max(250, remaining + 80);
}

export function shouldAutoRotatePin(params: {
  offerMode: "QrSecret" | "Pin6";
  visible: boolean;
  lockedOut: boolean;
  pausedAfterJoin: boolean;
  error: string | null;
}): boolean {
  return (
    params.offerMode === "Pin6" &&
    params.visible &&
    !params.lockedOut &&
    !params.pausedAfterJoin &&
    !params.error
  );
}

export function hasFileDragPayload(dataTransfer: {
  types?: ArrayLike<string> | null;
  files?: ArrayLike<unknown> | null;
} | null | undefined): boolean {
  if (!dataTransfer) return false;
  const types = dataTransfer.types ? Array.from(dataTransfer.types) : [];
  return (
    types.includes("Files") ||
    types.includes("text/uri-list") ||
    Boolean(dataTransfer.files && dataTransfer.files.length > 0)
  );
}

export function bestLocalAddress(status: StatusDto, offer?: PairingOfferDto | null): string {
  if (offer?.listen_addr) return offer.listen_addr;
  const selfEndpoint = status.peers.find(peer => peer.is_self)?.endpoints[0];
  return selfEndpoint || status.quic_addr;
}

function PlatformIcon({ platform, size = 18 }: { platform: string; size?: number }) {
  const lower = platform.toLowerCase();
  if (lower.includes("ios") || lower.includes("android") || lower.includes("phone")) {
    return <Smartphone size={size} aria-hidden="true" />;
  }
  if (lower.includes("windows") || lower.includes("linux") || lower.includes("desktop")) {
    return <Monitor size={size} aria-hidden="true" />;
  }
  if (lower.includes("web") || lower.includes("browser")) {
    return <Globe size={size} aria-hidden="true" />;
  }
  return <Laptop size={size} aria-hidden="true" />;
}

function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

function scrollToElement(element: HTMLElement | null) {
  element?.scrollIntoView({
    block: "start",
    behavior: prefersReducedMotion() ? "auto" : "smooth",
  });
}

function useCopiedFeedback() {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const timer = useRef<number>(0);

  useEffect(() => () => window.clearTimeout(timer.current), []);

  const copyWithFeedback = useCallback((key: string, value: string, notify: Notify, label: string) => {
    copyValue(value, notify, label);
    setCopiedKey(key);
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setCopiedKey(null), 1600);
  }, []);

  return { copiedKey, copyWithFeedback };
}

export function Modal({ title, description, confirm, cancel, action = "Confirm" }: {
  title: string; description: string; confirm: () => void; cancel: () => void; action?: string;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const el = dialog.current;
    if (el && !el.open) el.showModal();
    return () => { if (el?.open) el.close(); };
  }, []);
  return <dialog ref={dialog} className="confirm-dialog" onCancel={event => { event.preventDefault(); cancel(); }}
    aria-labelledby="confirm-title" aria-describedby="confirm-description">
    <h2 id="confirm-title">{title}</h2><p id="confirm-description">{description}</p>
    <div className="row end"><button type="button" className="button secondary" autoFocus onClick={cancel}>Cancel</button>
      <button type="button" className="button danger" onClick={confirm}>{action}</button></div>
  </dialog>;
}

export function PairingRequest({ prompt, run }: { prompt: NearbyPairingPrompt; run: Run }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [busy, setBusy] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const mounted = useRef(true);
  const remainingSecs = prompt.expires_at_ms
    ? Math.max(0, Math.ceil((prompt.expires_at_ms - now) / 1000))
    : null;

  useEffect(() => {
    mounted.current = true;
    const el = dialog.current;
    if (el && !el.open) el.showModal();
    return () => {
      mounted.current = false;
      if (el?.open) el.close();
    };
  }, []);

  useEffect(() => {
    if (!prompt.expires_at_ms) return;
    const interval = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(interval);
  }, [prompt.expires_at_ms]);

  async function respond(approve: boolean) {
    setBusy(true);
    const accepted = await run(() => api.respondToNearbyPairing(prompt.request_id, approve));
    if (mounted.current && !accepted) setBusy(false);
    else if (mounted.current) {
      window.setTimeout(() => { if (mounted.current) setBusy(false); }, 3000);
    }
  }

  const digits = prompt.verification_code.replace(/\s+/g, "").split("");

  return <dialog ref={dialog} className="confirm-dialog" aria-labelledby="pairing-title"
    onCancel={event => { event.preventDefault(); if (!busy) void respond(false); }}>
    <h2 id="pairing-title">Pair with {prompt.device_name}?</h2>
    <p>{prompt.platform} · Confirm this verification code matches the requesting device.</p>
    <div className="ws-pairing-code-boxes" aria-label={"Verification code " + digits.join(" ")} dir="ltr">
      {digits.map((digit, index) => <span key={index}>{digit}</span>)}
    </div>
    {remainingSecs !== null && (
      <p><small>{remainingSecs > 0 ? `Approval window expires in ${formatCountdown(remainingSecs)}` : "Approval window expired."}</small></p>
    )}
    <div className="row end">
      <button type="button" className="button secondary" autoFocus disabled={busy} onClick={() => void respond(false)}>Deny</button>
      <button type="button" className="button primary" disabled={busy || remainingSecs === 0} onClick={() => void respond(true)}>Approve</button>
    </div>
  </dialog>;
}

function Section({
  id,
  title,
  icon,
  headerRight,
  className,
  children,
}: {
  id?: string;
  title: string;
  icon?: ReactNode;
  headerRight?: ReactNode;
  className?: string;
  children: ReactNode;
}) {
  return <section id={id} className={className ? `section ${className}` : "section"}>
    <div className="ws-section-head">
      <h2>{icon}{title}</h2>
      {headerRight && <div className="ws-section-meta">{headerRight}</div>}
    </div>
    <div className="section-body">{children}</div>
  </section>;
}

export function applyPinInputEdit(
  currentValue: string,
  index: number,
  rawInput: string,
): { nextValue: string; nextFocus: number } {
  const slots = currentValue.padEnd(6, " ").slice(0, 6).split("");
  const prevDigit = slots[index]?.trim() ?? "";
  if (rawInput === "") {
    slots[index] = " ";
    return { nextValue: slots.join("").trimEnd(), nextFocus: index };
  }
  const digits = rawInput.replace(/\D/g, "");
  if (!digits) {
    // Ignore non-digit characters without wiping an existing digit.
    return { nextValue: currentValue, nextFocus: index };
  }
  if (digits.length === 1) {
    slots[index] = digits;
    return { nextValue: slots.join("").trimEnd(), nextFocus: Math.min(5, index + 1) };
  }
  if (digits.length === 2 && prevDigit) {
    // User clicked a filled box (caret after/before digit) and typed 1 new digit.
    const typed = digits[0] === prevDigit ? digits[1] : digits[0];
    slots[index] = typed;
    return { nextValue: slots.join("").trimEnd(), nextFocus: Math.min(5, index + 1) };
  }
  const start = digits.length >= 6 ? 0 : index;
  digits.slice(0, 6 - start).split("").forEach((digit, relative) => {
    slots[start + relative] = digit;
  });
  return {
    nextValue: slots.join("").trimEnd(),
    nextFocus: Math.min(5, start + digits.length),
  };
}

function PinInput({
  value,
  setValue,
  first,
  shake,
}: {
  value: string;
  setValue: (value: string) => void;
  first: React.RefObject<HTMLInputElement | null>;
  shake?: boolean;
}) {
  const group = useRef<HTMLDivElement>(null);
  const focus = (index: number) => group.current?.querySelectorAll("input")[Math.min(Math.max(index, 0), 5)]?.focus();
  const paste = (event: ClipboardEvent<HTMLInputElement>, index: number) => {
    const digits = event.clipboardData.getData("text").replace(/\D/g, "").slice(0, 6);
    if (digits) {
      event.preventDefault();
      const { nextValue, nextFocus } = applyPinInputEdit(value, digits.length === 6 ? 0 : index, digits);
      setValue(nextValue);
      focus(nextFocus);
    }
  };
  return <div className={"pin-boxes" + (shake ? " ws-shake" : "")} ref={group} role="group" aria-label="Six-digit pairing PIN" dir="ltr">
    {Array.from({ length: 6 }, (_, index) => <input type="text" inputMode="numeric"
      key={index} ref={index === 0 ? first : undefined} value={value[index]?.trim() ?? ""}
      autoComplete={index === 0 ? "one-time-code" : "off"} aria-label={"PIN digit " + (index + 1)}
      onFocus={event => event.target.select()}
      onMouseUp={event => { event.preventDefault(); event.currentTarget.select(); }}
      onPaste={event => paste(event, index)}
      onChange={event => {
        const { nextValue, nextFocus } = applyPinInputEdit(value, index, event.target.value);
        if (nextValue !== value) setValue(nextValue);
        if (nextFocus !== index) focus(nextFocus);
      }}
      onKeyDown={event => {
        if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
          event.preventDefault();
          focus(index + (event.key === "ArrowLeft" ? -1 : 1));
        }
        if (event.key === "Backspace" && !value[index]?.trim() && index > 0) {
          event.preventDefault();
          const { nextValue } = applyPinInputEdit(value, index - 1, "");
          setValue(nextValue);
          focus(index - 1);
        }
      }} />)}
  </div>;
}

export function CircleHub({ status, nearby, run, notify, pairOnOpen }: {
  status: StatusDto; nearby: DiscoveredPeerDto[]; run: Run; notify: Notify; pairOnOpen: boolean;
}) {
  const [liveNearby, setLiveNearby] = useState<DiscoveredPeerDto[]>(nearby);
  const [refreshingNearby, setRefreshingNearby] = useState(false);
  const [requestingPeerId, setRequestingPeerId] = useState<string | null>(null);

  const [offer, setOffer] = useState<PairingOfferDto | null>(null);
  const [offerMode, setOfferMode] = useState<"QrSecret" | "Pin6">("QrSecret");
  const [offerTotalSecs, setOfferTotalSecs] = useState(QR_OFFER_DEFAULT_SECS);
  const [offerLoading, setOfferLoading] = useState(false);
  const [offerError, setOfferError] = useState<string | null>(null);
  const [lockedOut, setLockedOut] = useState(false);
  const [pausedAfterJoin, setPausedAfterJoin] = useState(false);
  const [qr, setQr] = useState("");
  const [statusTime, setStatusTime] = useState(() => Date.now());
  const [docVisible, setDocVisible] = useState(() =>
    typeof document === "undefined" ? true : !document.hidden,
  );

  const [addr, setAddr] = useState("");
  const [pin, setPin] = useState("");
  const [pinShake, setPinShake] = useState(false);
  const [joinMode, setJoinMode] = useState<"qr" | "pin">("pin");
  const [uri, setUri] = useState("");
  const [busy, setBusy] = useState(false);
  const [revoke, setRevoke] = useState<PeerDto | null>(null);
  const pinShakeTimer = useRef(0);

  const pairSection = useRef<HTMLDivElement>(null);
  const joinSection = useRef<HTMLDivElement>(null);
  const first = useRef<HTMLInputElement>(null);
  const joined = useRef(status.peers.length);
  const offerSeq = useRef(0);
  const offerModeRef = useRef<"QrSecret" | "Pin6">(offerMode);
  const mountedRef = useRef(true);
  const docVisibleRef = useRef(docVisible);
  const pausedAfterJoinRef = useRef(pausedAfterJoin);

  offerModeRef.current = offerMode;
  docVisibleRef.current = docVisible;
  pausedAfterJoinRef.current = pausedAfterJoin;

  const { copiedKey, copyWithFeedback } = useCopiedFeedback();

  useEffect(() => {
    setLiveNearby(nearby);
  }, [nearby]);

  useEffect(() => {
    setStatusTime(Date.now());
  }, [status]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      offerSeq.current += 1;
      window.clearTimeout(pinShakeTimer.current);
      // Disarm any active pairing acceptor (PIN or QR) when navigating away from Circle.
      void api.cancelPairingAcceptor(null).catch(() => {});
    };
  }, []);

  useEffect(() => {
    if (typeof document === "undefined") return;
    const onVisibilityChange = () => setDocVisible(!document.hidden);
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => document.removeEventListener("visibilitychange", onVisibilityChange);
  }, []);

  const refreshNearby = useCallback(async () => {
    setRefreshingNearby(true);
    try {
      const discovered = await api.getDiscoveredPeers(true);
      if (mountedRef.current) setLiveNearby(discovered);
    } catch (error) {
      notify("Couldn’t refresh nearby devices", String(error));
    } finally {
      if (mountedRef.current) setRefreshingNearby(false);
    }
  }, [notify]);

  const pairedIds = useMemo(
    () => new Set(status.peers.map(member => member.device_id)),
    [status.peers],
  );
  const onlyUnpaired = useMemo(
    () => sortNearbyPeers(liveNearby, pairedIds),
    [liveNearby, pairedIds],
  );
  const peers = useMemo(() => sortCirclePeers(status.peers), [status.peers]);
  const connected = peers.filter(peer => !peer.is_self && peer.connected).length;
  const seenOnLan = peers.filter(peer => !peer.is_self && !peer.connected && peer.seen_on_lan).length;

  const expiry = offer ? Math.max(0, Math.ceil((offer.expires_at_ms - statusTime) / 1000)) : 0;
  const nearbyApprovalSecs = status.nearby_pairing?.expires_at_ms
    ? Math.max(0, Math.ceil((status.nearby_pairing.expires_at_ms - statusTime) / 1000))
    : null;
  const displayAddress = bestLocalAddress(status, offer);

  useEffect(() => {
    if (pairOnOpen) scrollToElement(pairSection.current);
  }, [pairOnOpen]);

  useEffect(() => {
    if (!offer && !status.nearby_pairing?.expires_at_ms) return;
    const interval = window.setInterval(() => setStatusTime(Date.now()), 1000);
    return () => window.clearInterval(interval);
  }, [offer, status.nearby_pairing?.expires_at_ms]);

  useEffect(() => {
    let current = true;
    if (offer?.mode === "QrSecret" && offer.qr_uri) {
      void QRCode.toDataURL(offer.qr_uri, {
        width: 200,
        margin: 4,
        errorCorrectionLevel: "H",
        color: { dark: "#0B0D12", light: "#FFFFFF" },
      }).then(
        value => { if (current) setQr(value); },
        () => { if (current) setQr(""); },
      );
    } else {
      setQr("");
    }
    return () => { current = false; };
  }, [offer]);

  useEffect(() => {
    if (status.peers.length > joined.current) {
      offerSeq.current += 1;
      pausedAfterJoinRef.current = true;
      setOffer(null);
      setOfferError(null);
      setLockedOut(false);
      setPausedAfterJoin(true);
    }
    joined.current = status.peers.length;
  }, [status.peers.length]);

  const issueOffer = useCallback(async (mode: "QrSecret" | "Pin6") => {
    const seq = ++offerSeq.current;
    pausedAfterJoinRef.current = false;
    setOfferLoading(true);
    setOfferError(null);
    if (mode === "QrSecret") setQr("");
    try {
      const issuedAt = Date.now();
      const next = await api.startPairingAcceptor(mode);
      const abandoned =
        !mountedRef.current ||
        offerModeRef.current !== mode ||
        pausedAfterJoinRef.current ||
        (mode === "Pin6" && !docVisibleRef.current);
      const superseded = seq !== offerSeq.current;
      if (abandoned || superseded) {
        // Disarm an orphaned acceptor (Pin6 or QrSecret) when abandoned,
        // but never cancel when superseded by a newer same-mode offer.
        if (abandoned) {
          void api.cancelPairingAcceptor(mode).catch(() => {});
        }
        return;
      }
      const totalSecs = Math.max(
        1,
        Math.round((next.expires_at_ms - issuedAt) / 1000) ||
          (mode === "Pin6" ? PIN_ROTATION_DEFAULT_SECS : QR_OFFER_DEFAULT_SECS),
      );
      setOffer(next);
      setOfferTotalSecs(totalSecs);
      setStatusTime(Date.now());
      setLockedOut(false);
      setPausedAfterJoin(false);
    } catch (error) {
      if (!mountedRef.current || seq !== offerSeq.current) return;
      const message = String(error);
      const isLocked = /locked out|lockout|too many failed/i.test(message);
      setLockedOut(isLocked);
      setOfferError(message);
      setOffer(null);
      notify("Couldn’t start pairing offer", message);
    } finally {
      if (mountedRef.current && seq === offerSeq.current) {
        setOfferLoading(false);
      }
    }
  }, [notify]);

  const selectOfferMode = useCallback((nextMode: "QrSecret" | "Pin6") => {
    if (nextMode === offerModeRef.current) {
      if (nextMode === "Pin6" && !offerLoading && (pausedAfterJoin || offerError || !offer)) {
        setPausedAfterJoin(false);
        setOfferError(null);
        void issueOffer("Pin6");
      }
      return;
    }
    const prevMode = offerModeRef.current;
    offerSeq.current += 1;
    offerModeRef.current = nextMode;
    pausedAfterJoinRef.current = false;
    void api.cancelPairingAcceptor(prevMode).catch(() => {});
    setOfferMode(nextMode);
    setOffer(null);
    setOfferError(null);
    setPausedAfterJoin(false);
  }, [issueOffer, offer, offerError, offerLoading, pausedAfterJoin]);

  // PIN auto-reveal when PIN tab is selected and active; disarm immediately when hidden.
  useEffect(() => {
    if (offerMode !== "Pin6") return;
    if (!docVisible) {
      offerSeq.current += 1;
      setOffer(current => (current?.mode === "Pin6" ? null : current));
      void api.cancelPairingAcceptor("Pin6").catch(() => {});
      return;
    }
    if (
      shouldAutoRotatePin({
        offerMode,
        visible: docVisible,
        lockedOut,
        pausedAfterJoin,
        error: offerError,
      }) &&
      (!offer || offer.mode !== "Pin6") &&
      !offerLoading
    ) {
      void issueOffer("Pin6");
    }
  }, [offerMode, docVisible, lockedOut, pausedAfterJoin, offerError, offer, offerLoading, issueOffer]);

  // Auto-rotate active PIN every ~30s ONLY while PIN tab is active & visible.
  useEffect(() => {
    if (
      !shouldAutoRotatePin({
        offerMode,
        visible: docVisible,
        lockedOut,
        pausedAfterJoin,
        error: offerError,
      })
    ) {
      return;
    }
    if (!offer || offer.mode !== "Pin6") return;
    const delayMs = computePinRotationDelayMs(offer.expires_at_ms, Date.now());
    const timer = window.setTimeout(() => {
      void issueOffer("Pin6");
    }, delayMs);
    return () => window.clearTimeout(timer);
  }, [offerMode, docVisible, lockedOut, pausedAfterJoin, offerError, offer, issueOffer]);

  async function resetLockoutAndRetry() {
    setBusy(true);
    const ok = await run(() => api.resetPairingLockout(), "Pairing lockout reset");
    setBusy(false);
    if (ok) {
      setLockedOut(false);
      setOfferError(null);
      setPausedAfterJoin(false);
      if (offerMode === "Pin6") void issueOffer("Pin6");
    }
  }

  async function join() {
    setBusy(true);
    const ok = await run(async () => {
      const name =
        joinMode === "pin"
          ? await api.pairWithPin(addr.trim(), pin)
          : await api.pairWithQrUri(uri.trim());
      setPin("");
      setUri("");
      setAddr("");
      notify("Device paired", name);
    });
    if (!ok && joinMode === "pin") {
      setPinShake(true);
      window.clearTimeout(pinShakeTimer.current);
      pinShakeTimer.current = window.setTimeout(() => setPinShake(false), 380);
    }
    setBusy(false);
  }

  const pinOfferActive = offer?.mode === "Pin6" && Boolean(offer.pin6) && expiry > 0;
  const qrOfferActive = offer?.mode === "QrSecret" && expiry > 0;
  const progressFraction = offerTotalSecs > 0 ? Math.max(0, Math.min(1, expiry / offerTotalSecs)) : 0;

  return <main className="work-page ws-page ws-circle-page">
    <div className="ws-shell">
      <div className="page-title">
        <div>
          <h1>Device Circle</h1>
          <p>Discover nearby devices on this network, or pair with a QR code or 6-digit PIN.</p>
        </div>
        <span className="pill accent-pill">
          <ShieldCheck size={14} />
          {connected} online · {peers.length} {peers.length === 1 ? "device" : "devices"}
        </span>
      </div>

      <Section
        title="Nearby on this network"
        icon={<Wifi size={17} />}
        className="ws-nearby-section"
        headerRight={
          <>
            <span className={"pill " + (onlyUnpaired.length > 0 ? "accent-pill" : "")} role="status">
              {onlyUnpaired.length > 0
                ? `${onlyUnpaired.length} nearby`
                : "Listening"}
            </span>
            <button
              type="button"
              className="button ghost"
              disabled={refreshingNearby}
              onClick={() => void refreshNearby()}
              aria-label="Refresh nearby devices"
            >
              <RefreshCw size={14} className={refreshingNearby ? "ws-spin" : undefined} />
              {refreshingNearby ? "Refreshing…" : "Refresh"}
            </button>
          </>
        }
      >
        {status.nearby_pairing && (
          <div className="ws-nearby-banner" role="status" aria-live="polite">
            <div className="ws-nearby-banner-lead">
              <ShieldCheck size={18} />
              <div>
                <strong>
                  {status.nearby_pairing.incoming
                    ? `Incoming pairing request from ${status.nearby_pairing.device_name}`
                    : `Waiting for ${status.nearby_pairing.device_name} to approve`}
                </strong>
                <small style={{ display: "block" }}>
                  {status.nearby_pairing.platform} · Match this code on both devices
                  {nearbyApprovalSecs !== null ? ` · ${formatCountdown(nearbyApprovalSecs)} left` : ""}
                </small>
              </div>
            </div>
            <span className="ws-nearby-banner-code" dir="ltr">
              {status.nearby_pairing.verification_code.slice(0, 3)}{" "}
              {status.nearby_pairing.verification_code.slice(3)}
            </span>
          </div>
        )}

        {onlyUnpaired.length === 0 ? (
          <div className="ws-nearby-empty">
            <Wifi size={20} />
            <div>
              <strong>No unpaired devices found on this network</strong>
              <small>
                Open UniSync on another device connected to the same Wi-Fi or local network, or pair below with a QR code or 6-digit PIN.
              </small>
            </div>
          </div>
        ) : (
          <div className="ws-nearby-grid">
            {onlyUnpaired.map(peer => {
              const isRequesting = requestingPeerId === peer.device_id;
              return <div className="ws-nearby-card ws-reveal" key={peer.device_id}>
                <div className="device-icon"><PlatformIcon platform={peer.platform} size={18} /></div>
                <div className="grow overflow">
                  <strong className="single-line" title={peer.device_name}>{peer.device_name}</strong>
                  <small className="single-line">{peer.platform}</small>
                </div>
                <button
                  type="button"
                  className={"button " + (peer.supports_nearby_pairing ? "primary" : "secondary")}
                  disabled={busy || Boolean(status.nearby_pairing) || Boolean(requestingPeerId)}
                  onClick={async () => {
                    if (peer.supports_nearby_pairing) {
                      setRequestingPeerId(peer.device_id);
                      setBusy(true);
                      await run(() => api.requestNearbyPairing(peer.device_id), "Device paired");
                      setBusy(false);
                      setRequestingPeerId(null);
                      return;
                    }
                    setJoinMode("pin");
                    setAddr(peer.addr);
                    scrollToElement(joinSection.current);
                    window.requestAnimationFrame(() => first.current?.focus());
                  }}
                >
                  {isRequesting
                    ? "Waiting…"
                    : peer.supports_nearby_pairing
                      ? "Pair"
                      : "Use PIN"}
                  <ChevronRight size={14} />
                </button>
              </div>;
            })}
          </div>
        )}
      </Section>

      <div className="ws-pair-grid" ref={pairSection}>
        <Section title="Add a device" icon={<Plus size={17} />}>
          <p>
            {offerMode === "Pin6"
              ? "PIN activates immediately and rotates automatically every 30 seconds while this tab is open."
              : "Show a scannable QR code or switch to 6-digit PIN for quick pairing."}
          </p>
          <div className="segments" role="group" aria-label="Pairing offer type">
            <button
              type="button"
              aria-pressed={offerMode === "QrSecret"}
              onClick={() => selectOfferMode("QrSecret")}
            >
              <QrCode size={15} />QR code
            </button>
            <button
              type="button"
              aria-pressed={offerMode === "Pin6"}
              onClick={() => selectOfferMode("Pin6")}
            >
              <KeyRound size={15} />6-digit PIN
            </button>
          </div>

          {lockedOut && (
            <div className="ws-lockout-card" role="alert">
              <strong>Pairing locked after repeated failed attempts</strong>
              <small>Automatic PIN rotation is paused to protect your Circle. Reset lockout locally to issue a new code.</small>
              <button
                type="button"
                className="button secondary"
                disabled={busy}
                onClick={() => void resetLockoutAndRetry()}
              >
                Reset pairing lockout
              </button>
            </div>
          )}

          {offerError && !lockedOut && (
            <div className="stack" role="alert">
              <small className="danger-text">{offerError}</small>
              <button
                type="button"
                className="button secondary"
                disabled={offerLoading}
                onClick={() => void issueOffer(offerMode)}
              >
                Try again
              </button>
            </div>
          )}

          {offerMode === "Pin6" && !lockedOut && (
            <div className="ws-pair-offer">
              {pausedAfterJoin ? (
                <div className="ws-pin-panel">
                  <strong>Device paired with your Circle</strong>
                  <small>PIN rotation stopped automatically once your device joined.</small>
                  <button
                    type="button"
                    className="button primary"
                    disabled={offerLoading}
                    onClick={() => {
                      setPausedAfterJoin(false);
                      void issueOffer("Pin6");
                    }}
                  >
                    <KeyRound size={15} />Generate another PIN
                  </button>
                </div>
              ) : !docVisible ? (
                <div className="ws-pin-panel" role="status">
                  <strong>PIN paused while window is hidden</strong>
                  <small>A fresh 30-second PIN will appear automatically when this window is visible.</small>
                </div>
              ) : (
                <div className="ws-pin-panel">
                  {pinOfferActive && offer?.pin6 ? (
                    <div
                      key={offer.pin6 + offer.expires_at_ms}
                      className="ws-pin-boxes ws-reveal"
                      aria-label={"Pairing PIN " + offer.pin6.split("").join(" ")}
                      dir="ltr"
                    >
                      {offer.pin6.split("").map((digit, index) => <span key={index}>{digit}</span>)}
                    </div>
                  ) : (
                    <div className="ws-pin-boxes ws-pin-loading" aria-busy="true" aria-label="Generating pairing PIN" dir="ltr">
                      {Array.from({ length: 6 }, (_, index) => <span key={index}>•</span>)}
                    </div>
                  )}

                  <div className="ws-pin-status">
                    <div className="ws-pin-status-row">
                      <small>
                        {offerLoading && !pinOfferActive
                          ? "Generating 6-digit PIN…"
                          : expiry > 0
                            ? `Rotates in ${formatCountdown(expiry)}`
                            : "Rotating PIN…"}
                      </small>
                      <small>Active tab only · 30s rotation</small>
                    </div>
                    <div
                      className="ws-progress-track"
                      role="progressbar"
                      aria-label="Seconds until pairing PIN rotates"
                      aria-valuemin={0}
                      aria-valuemax={offerTotalSecs}
                      aria-valuenow={expiry}
                    >
                      <div
                        className="ws-progress-fill"
                        style={{ transform: `scaleX(${progressFraction})` }}
                      />
                    </div>
                  </div>

                  <div className="row wrap-row">
                    {pinOfferActive && offer?.pin6 && (
                      <button
                        type="button"
                        className="button primary"
                        onClick={() => copyWithFeedback("pin", offer.pin6!, notify, "Pairing PIN copied")}
                      >
                        {copiedKey === "pin" ? <Check size={14} /> : <Copy size={14} />}
                        {copiedKey === "pin" ? "Copied PIN" : "Copy PIN"}
                      </button>
                    )}
                    <button
                      type="button"
                      className="button secondary"
                      disabled={offerLoading}
                      onClick={() => void issueOffer("Pin6")}
                    >
                      <RefreshCw size={14} className={offerLoading ? "ws-spin" : undefined} />
                      Rotate now
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}

          {offerMode === "QrSecret" && !lockedOut && (
            <div className="ws-pair-offer">
              {pausedAfterJoin && !qrOfferActive && (
                <div className="ws-pin-panel" role="status">
                  <strong>Device paired with your Circle</strong>
                  <small>Your new device has joined. Generate a new QR code if you want to pair another device.</small>
                </div>
              )}
              {qrOfferActive && offer && (
                <div className="ws-qr-stage ws-reveal">
                  {qr && (
                    <div className="ws-qr-plate">
                      <img src={qr} alt="Scan this QR code on the other device" />
                      <div><Brand size={30} /></div>
                    </div>
                  )}
                  <div className="stack grow">
                    <small>
                      Waiting for the other device · Expires in {formatCountdown(expiry)}
                    </small>
                    <div
                      className="ws-progress-track"
                      role="progressbar"
                      aria-label="Pairing QR offer time remaining"
                      aria-valuemin={0}
                      aria-valuemax={offerTotalSecs}
                      aria-valuenow={expiry}
                    >
                      <div
                        className="ws-progress-fill"
                        style={{ transform: `scaleX(${progressFraction})` }}
                      />
                    </div>
                    <div className="row wrap-row">
                      {offer.qr_uri && (
                        <button
                          type="button"
                          className="button secondary"
                          onClick={() =>
                            copyWithFeedback("qr_uri", offer.qr_uri!, notify, "Pairing link copied")
                          }
                        >
                          {copiedKey === "qr_uri" ? <Check size={14} /> : <Copy size={14} />}
                          {copiedKey === "qr_uri" ? "Link copied" : "Copy link"}
                        </button>
                      )}
                      <button
                        type="button"
                        className="button ghost"
                        disabled={offerLoading}
                        onClick={() => void issueOffer("QrSecret")}
                      >
                        <RefreshCw size={14} className={offerLoading ? "ws-spin" : undefined} />
                        New QR code
                      </button>
                    </div>
                  </div>
                </div>
              )}
              {offer?.mode === "QrSecret" && expiry === 0 && (
                <p className="muted">This QR pairing offer has expired.</p>
              )}
              {!qrOfferActive && (
                <button
                  type="button"
                  className="button primary"
                  disabled={offerLoading}
                  onClick={() => void issueOffer("QrSecret")}
                >
                  <QrCode size={15} />
                  {offer?.mode === "QrSecret" ? "Create new QR code" : "Show QR code"}
                </button>
              )}
            </div>
          )}

          <details className="ws-manual-pair">
            <summary>Pair manually with device address</summary>
            <div className="ws-address-card" aria-label="Manual connection details">
              <div className="ws-address-row">
                <div className="ws-address-value">
                  <span className="ws-address-label">Device address</span>
                  <span className="ws-address-code" title={displayAddress}>{displayAddress}</span>
                </div>
                <button
                  type="button"
                  className="button secondary"
                  onClick={() =>
                    copyWithFeedback("listen_addr", displayAddress, notify, "Device address copied")
                  }
                >
                  {copiedKey === "listen_addr" ? <Check size={14} /> : <Copy size={14} />}
                  {copiedKey === "listen_addr" ? "Copied" : "Copy address"}
                </button>
              </div>
              {status.iroh_node_id && (
                <div className="ws-address-row">
                  <div className="ws-address-value">
                    <span className="ws-address-label">Remote device ID</span>
                    <span className="ws-address-code" title={status.iroh_node_id}>
                      {status.iroh_node_id}
                    </span>
                  </div>
                  <button
                    type="button"
                    className="button ghost"
                    onClick={() =>
                      copyWithFeedback("self_iroh", status.iroh_node_id!, notify, "Device ID copied")
                    }
                  >
                    {copiedKey === "self_iroh" ? <Check size={14} /> : <Copy size={14} />}
                    {copiedKey === "self_iroh" ? "Copied" : "Copy ID"}
                  </button>
                </div>
              )}
            </div>
          </details>
        </Section>

        <div ref={joinSection}>
          <Section title="Join a circle" icon={<CircleDot size={17} />}>
            <p>Enter the device address and 6-digit PIN, or paste a pairing link from another device.</p>
            <div className="segments" role="group" aria-label="Join method">
              <button type="button" aria-pressed={joinMode === "pin"} onClick={() => setJoinMode("pin")}>
                <KeyRound size={15} />Address + PIN
              </button>
              <button type="button" aria-pressed={joinMode === "qr"} onClick={() => setJoinMode("qr")}>
                <QrCode size={15} />Pairing link
              </button>
            </div>
            <form className="stack" onSubmit={event => { event.preventDefault(); void join(); }}>
              {joinMode === "pin" ? <>
                <label>
                  Device address
                  <input
                    value={addr}
                    onChange={event => setAddr(event.target.value)}
                    placeholder="Address or device ID"
                  />
                </label>
                <PinInput value={pin} setValue={setPin} first={first} shake={pinShake} />
              </> : <label>
                Pairing link
                <input
                  value={uri}
                  onChange={event => setUri(event.target.value)}
                  placeholder="Paste the pairing link"
                />
              </label>}
              <button
                className="button secondary"
                type="submit"
                disabled={busy || (joinMode === "pin" ? !/^\d{6}$/.test(pin) || !addr.trim() : !uri.trim())}
              >
                Join circle<ArrowRight size={14} />
              </button>
            </form>
          </Section>
        </div>
      </div>

      <Section
        title="Your devices"
        icon={<UsersRound size={17} />}
        headerRight={
          <span className="pill">
            {connected} online{seenOnLan > 0 ? ` · ${seenOnLan} nearby` : ""} · {peers.length}{" "}
            {peers.length === 1 ? "device" : "devices"}
          </span>
        }
      >
        {peers.length === 1 && peers[0]?.is_self && (
          <p>Only this device is in your Circle. Pair a nearby device above or share your QR code or PIN.</p>
        )}
        <div className="ws-device-list">
          {peers.map(peer => {
            const summary = peerPresenceSummary(peer, statusTime);
            return <div className="ws-device-row" key={peer.device_id}>
              <div className="ws-device-avatar">
                <PlatformIcon platform={peer.platform} size={17} />
                <span className={"ws-device-dot " + summary.dotClass} aria-hidden="true" />
              </div>
              <div className="grow overflow">
                <strong className="single-line">{peer.device_name}</strong>
                <small className="single-line">{summary.detail}</small>
              </div>
              {peer.is_self
                ? <span className="pill cached"><Check size={12} />This device</span>
                : <Transport peer={peer} />}
              {!peer.is_self && (
                <button
                  type="button"
                  className="icon-button danger-text"
                  title="Remove device"
                  aria-label={"Remove " + peer.device_name}
                  onClick={() => setRevoke(peer)}
                >
                  <Trash2 size={16} />
                </button>
              )}
            </div>;
          })}
        </div>
      </Section>

      {revoke && <Modal title={"Revoke " + revoke.device_name + "?"}
        description="This device will lose access to future clipboard sync. You can pair it again later."
        action="Revoke device" cancel={() => setRevoke(null)} confirm={() => {
          const peer = revoke;
          setRevoke(null);
          void run(() => api.revokeDevice(peer.device_id, "Removed through UniSync desktop"), "Device revoked");
        }} />}
    </div>
  </main>;
}

export const shortcuts = [
  ["Ctrl/⌘ + K or /", "Focus search"],
  ["↑ / ↓", "Select a clip"],
  ["Enter / Shift + Enter", "Copy / copy plain text"],
  ["Space", "Toggle clip details"],
  ["Ctrl/⌘ + click or Shift + click", "Multi-select clips in paste order"],
  ["Ctrl/⌘ + 1–9", "Paste a recent clip by position"],
  ["P / Ctrl/⌘ + P", "Pin or unpin clip"],
  ["Ctrl/⌘ + E", "Edit clip"],
  ["Delete / Backspace", "Remove with 60-second undo"],
  ["Ctrl/⌘ + X / Ctrl/⌘ + Z", "Cut / undo remove"],
  ["Escape", "Clear search or selection"],
];

function formatRate(bps: number) {
  if (!Number.isFinite(bps) || bps <= 0) return "—";
  return formatSize(bps) + "/s";
}

function formatEta(secs: number | null) {
  if (secs == null || !Number.isFinite(secs) || secs < 0) return "";
  if (secs < 60) return Math.ceil(secs) + "s left";
  const mins = Math.floor(secs / 60);
  const rem = Math.ceil(secs % 60);
  return mins + "m " + rem + "s left";
}

export function SendFilesPage({
  status,
  transfers,
  droppedPaths,
  clearDroppedPaths,
  nativeDragActive,
  run,
  notify,
}: {
  status: StatusDto;
  transfers: FileTransferDto[];
  droppedPaths: string[];
  clearDroppedPaths: () => void;
  nativeDragActive?: boolean;
  run: Run;
  notify: Notify;
}) {
  const recipients = useMemo(
    () => sortCirclePeers(status.peers.filter(peer => !peer.is_self)),
    [status.peers],
  );
  const [recipientSelection, setSelectedPeers] = useState<string[] | null>(null);
  const selectedPeers = recipientSelection ?? [];
  const [stagedPaths, setStagedPaths] = useState<string[]>([]);
  const [note, setNote] = useState("");
  const [sending, setSending] = useState(false);
  const [sendErrors, setSendErrors] = useState<{ peerId: string; peerName: string; error: string }[]>([]);
  const [busyTransfers, setBusyTransfers] = useState<Record<string, boolean>>({});
  const [localNativeDrag, setLocalNativeDrag] = useState(false);
  const [webDragActive, setWebDragActive] = useState(false);
  const [stackFanned, setStackFanned] = useState(false);
  const webDragDepth = useRef(0);

  useEffect(() => {
    setSelectedPeers(prev => {
      if (prev === null) {
        const preferred = recipients.find(peer => peer.connected) ?? recipients[0];
        return preferred ? [preferred.device_id] : null;
      }
      const valid = prev.filter(id => recipients.some(p => p.device_id === id));
      return valid.length === prev.length ? prev : valid;
    });
  }, [recipients]);

  useEffect(() => {
    if (droppedPaths.length > 0) {
      setStagedPaths(prev => [...new Set([...prev, ...droppedPaths])]);
      setLocalNativeDrag(false);
      setWebDragActive(false);
      webDragDepth.current = 0;
      clearDroppedPaths();
    }
  }, [droppedPaths, clearDroppedPaths]);

  // Fallback native Tauri hover listener only when App.tsx does not supply nativeDragActive.
  useEffect(() => {
    if (nativeDragActive !== undefined) {
      setLocalNativeDrag(false);
      return;
    }
    let disposed = false;
    let unlisten: (() => void) | null = null;
    try {
      void getCurrentWebview()
        .onDragDropEvent(event => {
          if (disposed) return;
          if (event.payload.type === "enter" || event.payload.type === "over") {
            setLocalNativeDrag(true);
          } else if (event.payload.type === "leave" || event.payload.type === "drop") {
            setLocalNativeDrag(false);
          }
        })
        .then(fn => {
          if (disposed) fn();
          else unlisten = fn;
        })
        .catch(() => {});
    } catch {
      // Non-Tauri / web environment: HTML5 drag handlers remain active.
    }
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [nativeDragActive]);

  useEffect(() => {
    const clearWebDrag = () => {
      webDragDepth.current = 0;
      setWebDragActive(false);
    };
    window.addEventListener("dragend", clearWebDrag);
    window.addEventListener("blur", clearWebDrag);
    return () => {
      window.removeEventListener("dragend", clearWebDrag);
      window.removeEventListener("blur", clearWebDrag);
    };
  }, []);

  const dragActive = (nativeDragActive ?? localNativeDrag) || webDragActive;

  function handleWebDragEnter(event: DragEvent<HTMLDivElement>) {
    if (!hasFileDragPayload(event.dataTransfer)) return;
    event.preventDefault();
    webDragDepth.current += 1;
    setWebDragActive(true);
  }

  function handleWebDragOver(event: DragEvent<HTMLDivElement>) {
    if (!hasFileDragPayload(event.dataTransfer)) return;
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "copy";
    if (!webDragActive) setWebDragActive(true);
  }

  function handleWebDragLeave(event: DragEvent<HTMLDivElement>) {
    if (webDragDepth.current === 0) return;
    event.preventDefault();
    webDragDepth.current = Math.max(0, webDragDepth.current - 1);
    if (webDragDepth.current === 0) {
      setWebDragActive(false);
    }
  }

  function handleWebDrop(event: DragEvent<HTMLDivElement>) {
    event.preventDefault();
    event.stopPropagation();
    webDragDepth.current = 0;
    setWebDragActive(false);
    const dt = event.dataTransfer;
    if (!dt) return;
    const paths = extractDroppedPaths({
      files: dt.files as unknown as ArrayLike<{ path?: string }>,
      uriList: dt.getData("text/uri-list"),
    });
    if (paths.length > 0) {
      setStagedPaths(prev => [...new Set([...prev, ...paths])]);
      notify(`Queued ${paths.length} ${paths.length === 1 ? "item" : "items"} to send`);
    } else if (dt.files && dt.files.length > 0) {
      notify(
        "Drop files from your file manager or use Add Files",
        "Browser drops do not expose local filesystem paths.",
      );
    }
  }

  async function pickFiles(directory: boolean) {
    try {
      const res = await open({ multiple: true, directory });
      if (!res) return;
      const list = Array.isArray(res) ? res : [res];
      setStagedPaths(prev => [...new Set([...prev, ...list])]);
    } catch (error) {
      notify("Couldn’t open file picker", String(error));
    }
  }

  async function pickDownloadFolder() {
    try {
      const dir = await open({ directory: true, multiple: false });
      if (typeof dir === "string") {
        await run(() => api.setTransferPrefs(status.auto_accept_files, dir), "Download folder updated");
      }
    } catch (error) {
      notify("Couldn’t choose folder", String(error));
    }
  }

  async function sendNow() {
    if (!selectedPeers.length) {
      notify("Choose at least one paired device");
      return;
    }
    if (!stagedPaths.length) {
      notify("Add files or folders to send");
      return;
    }
    setSending(true);
    setSendErrors([]);
    const sentPeers = [...selectedPeers];
    const sentPaths = [...stagedPaths];
    const sentNote = note;
    try {
      const results = await api.sendFiles(sentPeers, sentPaths, sentNote.trim() || null);
      const failed = results.filter(result => result.error);
      const succeeded = results.length - failed.length;
      if (failed.length) {
        const errors = failed.map(result => ({
          peerId: result.peer_device_id,
          peerName:
            recipients.find(p => p.device_id === result.peer_device_id)?.device_name ??
            result.peer_device_id,
          error: result.error!,
        }));
        setSendErrors(errors);
        notify(
          succeeded > 0
            ? `Offered to ${succeeded}, ${failed.length} failed`
            : `Couldn’t reach ${failed.length === 1 ? errors[0].peerName : failed.length + " devices"}`,
          errors.map(item => `${item.peerName}: ${item.error}`).join(" · "),
        );
        const failedIds = failed.map(result => result.peer_device_id);
        setSelectedPeers(current => {
          const cur = current ?? [];
          const unchanged = cur.length === sentPeers.length && cur.every((id, idx) => id === sentPeers[idx]);
          return unchanged ? failedIds : cur;
        });
      } else {
        notify(
          "Transfer offer sent",
          results
            .map(result => recipients.find(p => p.device_id === result.peer_device_id)?.device_name ?? result.peer_device_id)
            .join(", "),
        );
        setStagedPaths(current => current.filter(path => !sentPaths.includes(path)));
        setNote(current => (current === sentNote ? "" : current));
      }
    } catch (error) {
      notify("Couldn’t send files", String(error));
    } finally {
      setSending(false);
    }
  }

  async function withTransferBusy(transferId: string, action: () => Promise<unknown>) {
    if (busyTransfers[transferId]) return;
    setBusyTransfers(prev => ({ ...prev, [transferId]: true }));
    try {
      await action();
    } finally {
      setBusyTransfers(prev => {
        const next = { ...prev };
        delete next[transferId];
        return next;
      });
    }
  }

  async function acceptIntoFolder(transferId: string) {
    await withTransferBusy(transferId, async () => {
      try {
        const dir = await open({ directory: true, multiple: false });
        if (typeof dir === "string") {
          await run(() => api.acceptTransfer(transferId, dir), "Receiving files…");
        }
      } catch (error) {
        notify("Couldn’t choose folder", String(error));
      }
    });
  }

  const finishedCount = transfers.filter(t =>
    ["completed", "declined", "cancelled", "failed"].includes(t.status),
  ).length;
  const anyOfflineSelected = selectedPeers.some(id =>
    recipients.some(peer => peer.device_id === id && !peer.connected),
  );
  const offlineSelectedPeers = recipients.filter(
    peer => selectedPeers.includes(peer.device_id) && !peer.connected,
  );
  const activePeerObjects = recipients.filter(peer => selectedPeers.includes(peer.device_id));
  const primaryBeamTarget = activePeerObjects[0] ?? recipients[0] ?? null;
  const transferringPeerIds = useMemo(
    () =>
      new Set(
        transfers
          .filter(t => t.status === "transferring")
          .map(t => t.peer_device_id),
      ),
    [transfers],
  );
  const downloadSummary = middleTruncatePath(status.download_dir, 28);
  const stagedExtensions = useMemo(() => {
    return stagedPaths.slice(0, 2).map(path => {
      const name = path.split(/[\\/]/).filter(Boolean).at(-1) || "FILE";
      const dot = name.lastIndexOf(".");
      return dot > 0 ? name.slice(dot + 1).toUpperCase().slice(0, 4) : "ITEM";
    });
  }, [stagedPaths]);

  return <main className="work-page ws-page ws-send-page">
    <div className="ws-shell">
      <div className="page-title">
        <div>
          <h1>File Transfers</h1>
          <p>Send and receive files and folders directly with paired devices.</p>
        </div>
        <div className="ws-receive-bar" role="region" aria-label="Receive preferences">
          <label
            className="ws-receive-toggle"
            title="Automatically accept and save incoming files from paired devices"
          >
            <input
              className="switch"
              type="checkbox"
              role="switch"
              aria-label="Quick Save from Circle"
              checked={status.auto_accept_files}
              onChange={event =>
                void run(() => api.setTransferPrefs(event.target.checked, status.download_dir))
              }
            />
            <span>Quick Save</span>
          </label>
          <span className="ws-receive-divider" aria-hidden="true" />
          <div className="ws-receive-folder">
            <button
              type="button"
              className="ws-receive-path"
              title={`Open folder: ${status.download_dir}`}
              aria-label={`Open receive folder ${downloadSummary.displayName}`}
              onClick={() => void run(() => api.openPath(status.download_dir))}
            >
              <FolderOpen size={13} aria-hidden="true" />
              <span>{downloadSummary.displayName}</span>
            </button>
            <button
              type="button"
              className="button ghost ws-receive-change"
              title="Choose receive folder"
              onClick={() => void pickDownloadFolder()}
            >
              Change…
            </button>
          </div>
        </div>
      </div>

      <section className="ws-send-stage" aria-label="Compose file transfer">
        <div className="ws-recipients-block">
          <div className="ws-recipients-head">
            <h3><UsersRound size={15} />Recipients</h3>
            {recipients.length > 1 && (
              <button
                type="button"
                className="button ghost"
                onClick={() =>
                  setSelectedPeers(
                    selectedPeers.length === recipients.length
                      ? []
                      : recipients.map(peer => peer.device_id),
                  )
                }
              >
                {selectedPeers.length === recipients.length ? "Clear all" : "Select all paired"}
              </button>
            )}
          </div>
          {recipients.length === 0 ? (
            <p className="muted">
              No other devices are paired yet. Pair a device in Device Circle to send or receive files.
            </p>
          ) : (
            <div className="ws-recipient-grid beam-peers-grid" role="group" aria-label="Select recipient devices">
              {recipients.map(peer => {
                const active = selectedPeers.includes(peer.device_id);
                const summary = peerPresenceSummary(peer);
                const initials = deviceInitials(peer.device_name);
                const isTransferring =
                  transferringPeerIds.has(peer.device_id) || (sending && active);
                return <button
                  type="button"
                  key={peer.device_id}
                  className={
                    "ws-recipient-tile beam-avatar-tile" +
                    (!peer.connected ? " is-offline" : "") +
                    (isTransferring ? " is-transferring" : "")
                  }
                  aria-pressed={active}
                  title={summary.detail}
                  onClick={() =>
                    setSelectedPeers(prev => {
                      const selected = prev ?? [];
                      return selected.includes(peer.device_id)
                        ? selected.filter(id => id !== peer.device_id)
                        : [...selected, peer.device_id];
                    })
                  }
                >
                  {active && (
                    <span className="ws-recipient-check" aria-hidden="true">
                      <Check size={11} />
                    </span>
                  )}
                  <span className="beam-avatar-ring-box" aria-hidden="true">
                    <svg className="beam-transfer-svg" viewBox="0 0 60 60">
                      <circle
                        className="beam-transfer-arc"
                        cx="30"
                        cy="30"
                        r="27"
                        transform="rotate(-90 30 30)"
                      />
                    </svg>
                    <span className="ws-recipient-avatar">
                      {initials}
                      <span className={"ws-recipient-status-dot " + summary.dotClass} />
                    </span>
                  </span>
                  <span className="ws-recipient-name">{peer.device_name}</span>
                  <span className={"ws-recipient-state " + summary.stateClass}>
                    {summary.statusLabel}
                  </span>
                </button>;
              })}
            </div>
          )}
        </div>

        <div className="beam-compose-grid">
          <div
            className={
              "ws-dropzone beam-dropover" +
              (stagedPaths.length > 0 ? " has-items" : "") +
              (stackFanned ? " is-fanned" : "")
            }
            data-drag-active={dragActive ? "true" : "false"}
            aria-label="Drop files or folders to queue for sending"
            onClick={event => {
              if ((event.target as HTMLElement).closest("button")) return;
              setStackFanned(v => !v);
            }}
            onDragEnter={handleWebDragEnter}
            onDragOver={handleWebDragOver}
            onDragLeave={handleWebDragLeave}
            onDrop={handleWebDrop}
          >
            <div className="beam-stack-visual" aria-hidden="true">
              <div className="beam-stack-card c1">
                <span>{stagedExtensions[0] ?? "PDF"}</span>
              </div>
              <div className="beam-stack-card c2">
                <span>{stagedExtensions[1] ?? "PNG"}</span>
              </div>
              <div className="beam-stack-card c3">
                <FileUp size={16} />
                <strong>
                  {stagedPaths.length > 0
                    ? `${stagedPaths.length} ${stagedPaths.length === 1 ? "item" : "items"}`
                    : "Drop Stack"}
                </strong>
              </div>
            </div>
            <div className="ws-dropzone-copy">
              <h2>{dragActive ? "Release to add to transfer queue" : "Drop files or folders here"}</h2>
              <small>
                {stagedPaths.length > 0
                  ? "Hover or click the stack to fan · Direct E2EE transfer"
                  : "Hover or drop onto the stack to stage files for instant beaming"}
              </small>
            </div>
            <div className="ws-dropzone-actions">
              <button type="button" className="button secondary" onClick={() => void pickFiles(false)}>
                <FileUp size={15} />Add Files…
              </button>
              <button type="button" className="button secondary" onClick={() => void pickFiles(true)}>
                <FolderOpen size={15} />Add Folders…
              </button>
            </div>
          </div>

          <div className="beam-action-sheet" aria-label="Beam quick actions">
            <div className="beam-sheet-head">
              <strong>
                {primaryBeamTarget
                  ? `${primaryBeamTarget.device_name} · ${primaryBeamTarget.platform}`
                  : "Ambient Beam"}
              </strong>
              <span className={anyOfflineSelected || (primaryBeamTarget && !primaryBeamTarget.connected) ? "is-offline" : "is-online"}>
                {!primaryBeamTarget
                  ? "No peers paired"
                  : activePeerObjects.length > 1
                    ? `${activePeerObjects.length} targets selected`
                    : primaryBeamTarget.connected
                      ? "Online · Direct"
                      : "Sleeping · Wake Queue"}
              </span>
            </div>
            <div className="beam-sheet-actions">
              <button
                type="button"
                className="beam-sheet-row"
                onClick={() => void pickFiles(false)}
              >
                <span className="beam-sr-l">
                  <FileUp size={14} aria-hidden="true" />
                  <span>Choose files to beam</span>
                </span>
                <span className="beam-sr-r">Any size</span>
              </button>
              <button
                type="button"
                className="beam-sheet-row"
                onClick={() => void pickFiles(true)}
              >
                <span className="beam-sr-l">
                  <FolderOpen size={14} aria-hidden="true" />
                  <span>Choose folder to beam</span>
                </span>
                <span className="beam-sr-r">Recursive</span>
              </button>
              {status.capture_now_available && (
                <button
                  type="button"
                  className="beam-sheet-row"
                  onClick={() =>
                    void run(
                      async () =>
                        notify(
                          (await api.captureNow())
                            ? "Clipboard synced to Circle"
                            : "No new clipboard item to capture",
                        ),
                    )
                  }
                >
                  <span className="beam-sr-l">
                    <Sparkles size={14} aria-hidden="true" />
                    <span>Capture &amp; beam clipboard</span>
                  </span>
                  <span className="beam-sr-r">E2EE</span>
                </button>
              )}
              <button
                type="button"
                className="beam-sheet-row"
                onClick={() => void run(() => api.openPath(status.download_dir))}
              >
                <span className="beam-sr-l">
                  <Download size={14} aria-hidden="true" />
                  <span>Open received folder</span>
                </span>
                <span className="beam-sr-r">{downloadSummary.displayName}</span>
              </button>
            </div>
            {(anyOfflineSelected || recipients.some(peer => !peer.connected)) && (
              <div className="beam-wake-queue">
                <span>
                  {offlineSelectedPeers.length > 0
                    ? `Wake queue active · Reconnects automatically when ${offlineSelectedPeers[0].device_name}${offlineSelectedPeers.length > 1 ? ` +${offlineSelectedPeers.length - 1}` : ""} wakes.`
                    : "Sending to an offline device reconnects automatically when it’s reachable."}
                </span>
              </div>
            )}
          </div>
        </div>

        {stagedPaths.length > 0 && (
          <div className="ws-queue" aria-label="Queued files and folders">
            <div className="ws-queue-head">
              <strong>
                Queued ({stagedPaths.length} {stagedPaths.length === 1 ? "item" : "items"})
              </strong>
              <button type="button" className="button ghost" onClick={() => setStagedPaths([])}>
                <X size={14} />Clear all
              </button>
            </div>
            <ul className="ws-queue-list">
              {stagedPaths.map(path => {
                const { name, displayName, parent } = middleTruncatePath(path);
                return <li className="ws-queue-item" key={path}>
                  <File size={15} className="ws-queue-item-icon" aria-hidden="true" />
                  <div className="ws-queue-item-text" title={path}>
                    <span className="ws-queue-item-name">{displayName}</span>
                    {parent && <span className="ws-queue-item-parent">{parent}</span>}
                  </div>
                  <button
                    type="button"
                    className="icon-button"
                    aria-label={"Remove " + name}
                    onClick={() => setStagedPaths(prev => prev.filter(item => item !== path))}
                  >
                    <X size={13} />
                  </button>
                </li>;
              })}
            </ul>
          </div>
        )}

        <div className="ws-send-footer">
          <input
            value={note}
            onChange={event => setNote(event.target.value)}
            aria-label="Optional transfer note"
            placeholder="Optional note (e.g. Design exports or project folder)…"
          />
          <div className="ws-send-submit">
            <button
              type="button"
              className="button primary"
              disabled={sending || !selectedPeers.length || !stagedPaths.length}
              onClick={() => void sendNow()}
            >
              <Send size={15} />
              {sending
                ? "Starting…"
                : anyOfflineSelected
                  ? "Reconnect & send"
                  : selectedPeers.length > 1
                    ? `Send to ${selectedPeers.length} devices`
                    : "Send Now"}
            </button>
          </div>
        </div>
        {sendErrors.length > 0 && (
          <div className="ws-send-errors" role="alert">
            <div className="setting-row">
              <strong>Some devices couldn’t be reached</strong>
              <button type="button" className="icon-button" aria-label="Dismiss transfer errors" onClick={() => setSendErrors([])}>
                <X size={14} />
              </button>
            </div>
            <ul className="ws-error-list">
              {sendErrors.map(item => (
                <li key={item.peerId}>
                  <strong>{item.peerName}:</strong> <span>{item.error}</span>
                </li>
              ))}
            </ul>
          </div>
        )}
      </section>

      <Section
        title={`Active & recent transfers (${transfers.length})`}
        icon={<RefreshCw size={17} />}
        headerRight={
          finishedCount > 0 ? (
            <button
              type="button"
              className="button ghost"
              onClick={() => void run(() => api.clearFinishedTransfers())}
            >
              Clear finished ({finishedCount})
            </button>
          ) : undefined
        }
      >
        {transfers.length === 0 ? (
          <p className="muted">No transfers yet. Drop files or folders above to send, or incoming transfers from your Circle will appear here.</p>
        ) : (
          <div className="stack">
            {transfers.map(t => {
              const pct =
                t.total_bytes > 0
                  ? Math.min(100, Math.round((t.transferred_bytes / t.total_bytes) * 100))
                  : t.status === "completed"
                    ? 100
                    : 0;
              const firstSaved = t.saved_paths[0] ?? t.save_dir;
              const transferBusy = Boolean(busyTransfers[t.transfer_id]);
              const statusLabel =
                t.status === "completed"
                  ? "Completed"
                  : t.status === "transferring"
                    ? "Transferring"
                    : t.status === "offered"
                      ? "Offered"
                      : t.status === "declined"
                        ? "Declined"
                        : t.status === "cancelled"
                          ? "Cancelled"
                          : "Failed";
              const statusPillClass =
                t.status === "completed"
                  ? "cached"
                  : t.status === "transferring"
                    ? "accent-pill"
                    : t.status === "offered"
                      ? "lazy"
                      : t.status === "failed"
                        ? "danger-pill"
                        : "paused";
              return <div className="ws-transfer-card" key={t.transfer_id}>
                <div className="setting-row">
                  <div className="overflow">
                    <strong>
                      {t.direction === "outgoing" ? "To " : "From "}
                      {t.peer_device_name}
                    </strong>
                    <small style={{ display: "block" }}>
                      {t.total_files} {t.total_files === 1 ? "file" : "files"} · {formatSize(t.total_bytes)}
                      {t.note ? ` · “${t.note}”` : ""}
                    </small>
                  </div>
                  <span className={"pill " + statusPillClass}>
                    {statusLabel}
                  </span>
                </div>
                {(t.status === "transferring" || t.status === "completed") && (
                  <>
                    <progress value={pct} max={100} />
                    <div className="setting-row">
                      <small className="single-line">
                        {t.current_file || `${t.completed_files}/${t.total_files} files`}
                      </small>
                      <small>
                        {pct}% · {formatSize(t.transferred_bytes)} / {formatSize(t.total_bytes)}
                        {t.status === "transferring"
                          ? ` · ${formatRate(t.bytes_per_sec)}${t.eta_secs != null ? " · " + formatEta(t.eta_secs) : ""}`
                          : ""}
                      </small>
                    </div>
                  </>
                )}
                {t.error && <small className="danger-text">{t.error}</small>}
                <div className="row wrap-row">
                  {t.direction === "incoming" && t.status === "offered" && <>
                    <button
                      type="button"
                      className="button primary"
                      disabled={transferBusy}
                      onClick={() => void withTransferBusy(t.transfer_id, () => run(() => api.acceptTransfer(t.transfer_id)))}
                    >
                      {transferBusy ? "Working…" : "Accept"}
                    </button>
                    <button
                      type="button"
                      className="button secondary"
                      disabled={transferBusy}
                      onClick={() => void acceptIntoFolder(t.transfer_id)}
                    >
                      Save to…
                    </button>
                    <button
                      type="button"
                      className="button ghost danger-text"
                      disabled={transferBusy}
                      onClick={() => void withTransferBusy(t.transfer_id, () => run(() => api.declineTransfer(t.transfer_id, "Declined")))}
                    >
                      Decline
                    </button>
                  </>}
                  {(t.status === "transferring" || (t.direction === "outgoing" && t.status === "offered")) && (
                    <button
                      type="button"
                      className="button ghost danger-text"
                      disabled={transferBusy}
                      onClick={() =>
                        void withTransferBusy(t.transfer_id, () => run(() => api.cancelTransfer(t.transfer_id, "Cancelled by user")))
                      }
                    >
                      {transferBusy ? "Cancelling…" : "Cancel"}
                    </button>
                  )}
                  {t.status === "completed" && firstSaved && <>
                    <button
                      type="button"
                      className="button secondary"
                      onClick={() => void run(() => api.openPath(firstSaved))}
                    >
                      Open
                    </button>
                    <button
                      type="button"
                      className="button ghost"
                      onClick={() => void run(() => api.revealPath(firstSaved))}
                    >
                      Show in folder
                    </button>
                  </>}
                </div>
              </div>;
            })}
          </div>
        )}
      </Section>
    </div>
  </main>;
}

const settingsAnchors = [
  ["settings-general", "General"],
  ["settings-clipboard", "Sync & Clipboard"],
  ["settings-otp", "OTP & Codes"],
  ["settings-privacy", "Privacy"],
  ["settings-updates", "Updates & About"],
  ["settings-advanced", "Advanced"],
] as const;

function passphraseStrength(passphrase: string): { label: string; level: "weak" | "good" | "strong" } | null {
  const trimmed = passphrase.trim();
  if (!trimmed) return null;
  let score = 0;
  if (trimmed.length >= 10) score += 1;
  if (trimmed.length >= 14) score += 1;
  if (/[a-z]/.test(trimmed) && /[A-Z]/.test(trimmed)) score += 1;
  if (/\d/.test(trimmed)) score += 1;
  if (/[^a-zA-Z0-9\s]/.test(trimmed)) score += 1;
  if (trimmed.length < 8 || score <= 1) return { label: "Weak passphrase (use 12+ characters)", level: "weak" };
  if (score <= 3) return { label: "Good passphrase", level: "good" };
  return { label: "Strong passphrase", level: "strong" };
}

function BackupPassphraseModal({
  mode,
  busy,
  onSubmit,
  onCancel,
}: {
  mode: "export" | "import";
  busy: boolean;
  onSubmit: (passphrase: string) => void;
  onCancel: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [passphrase, setPassphrase] = useState("");
  const strength = mode === "export" ? passphraseStrength(passphrase) : null;

  useEffect(() => {
    const el = dialog.current;
    if (el && !el.open) el.showModal();
    return () => { if (el?.open) el.close(); };
  }, []);

  function close() {
    if (dialog.current?.open) dialog.current.close();
    onCancel();
  }

  return <dialog ref={dialog} className="confirm-dialog" aria-labelledby="backup-dialog-title"
    onCancel={event => { event.preventDefault(); if (!busy) close(); }}>
    <h2 id="backup-dialog-title">
      {mode === "export" ? "Export encrypted backup" : "Import encrypted backup"}
    </h2>
    <p>
      {mode === "export"
        ? "Choose a passphrase to encrypt your backup file. You’ll need this passphrase to restore it later."
        : "Enter the passphrase used when this backup file was created."}
    </p>
    <form className="stack" onSubmit={event => {
      event.preventDefault();
      if (passphrase.trim() && !busy) onSubmit(passphrase);
    }}>
      <label>
        Backup passphrase
        <input
          type="password"
          autoFocus
          autoComplete={mode === "export" ? "new-password" : "current-password"}
          placeholder="Enter backup passphrase"
          value={passphrase}
          onChange={event => setPassphrase(event.target.value)}
        />
      </label>
      {strength && (
        <div className={"ws-passphrase-meter is-" + strength.level} role="status">
          <span className="ws-passphrase-bar" aria-hidden="true"><i /></span>
          <small>{strength.label}</small>
        </div>
      )}
      <div className="row end">
        <button type="button" className="button secondary" disabled={busy} onClick={close}>Cancel</button>
        <button type="submit" className="button primary" disabled={busy || !passphrase.trim()}>
          {mode === "export" ? "Choose destination…" : "Choose backup file…"}
        </button>
      </div>
    </form>
  </dialog>;
}

export function Settings({
  status,
  appearance,
  changeAppearance,
  updateInfo,
  updateProgress,
  checkingUpdate,
  installingUpdate,
  onCheckUpdates,
  onInstallUpdate,
  focusSection,
  onFocusSectionHandled,
  plugins: sharedPlugins,
  onRefreshPlugins,
  run,
  notify,
  removeUnpinned,
}: {
  status: StatusDto;
  appearance: Appearance;
  changeAppearance: (value: Appearance) => void;
  updateInfo: UpdateCheckDto | null;
  updateProgress: UpdateProgressDto | null;
  checkingUpdate: boolean;
  installingUpdate: boolean;
  onCheckUpdates: (interactiveNative?: boolean) => Promise<void>;
  onInstallUpdate: () => Promise<void>;
  focusSection?: string | null;
  onFocusSectionHandled?: () => void;
  plugins?: PluginDto[];
  onRefreshPlugins?: () => Promise<void>;
  run: Run;
  notify: Notify;
  removeUnpinned: () => void;
}) {
  const [deviceName, setDeviceName] = useState(status.device_name);
  const [hotkeyVal, setHotkeyVal] = useState(status.hotkey);
  const [ttlDays, setTtlDays] = useState(String(status.media_ttl_days));
  const [maxMb, setMaxMb] = useState(String(status.max_storage_mb));
  const [excluded, setExcluded] = useState("");
  const [excludedHint, setExcludedHint] = useState("");
  const [relay, setRelay] = useState(status.relay_url ?? "");
  const [token, setToken] = useState("");
  const [backupModal, setBackupModal] = useState<"export" | "import" | null>(null);
  const [importRequest, setImportRequest] = useState<{ path: string; passphrase: string } | null>(null);
  const [localPlugins, setLocalPlugins] = useState<PluginDto[]>([]);
  const [refreshingPlugins, setRefreshingPlugins] = useState(false);
  const [busy, setBusy] = useState(false);
  const [advancedOpen, setAdvancedOpen] = useState(focusSection === "settings-advanced");
  const [activeAnchor, setActiveAnchor] = useState<string>(focusSection ?? settingsAnchors[0][0]);
  const plugins = sharedPlugins ?? localPlugins;

  const policyState: ClipboardDownloadPolicyState = status.clipboard_download_policy ?? {
    local: {
      mode: "size_limit",
      limit_bytes: defaultLimitMibForPlatform(status.platform) * MIB_BYTES,
    },
    shared: null,
    effective: {
      mode: "size_limit",
      limit_bytes: defaultLimitMibForPlatform(status.platform) * MIB_BYTES,
    },
    uses_shared: false,
  };
  const [draftPolicyMode, setDraftPolicyMode] = useState<ClipboardDownloadMode>(
    policyState.effective.mode,
  );
  const [draftPolicyLimitMib, setDraftPolicyLimitMib] = useState<string>(() =>
    limitBytesToMibInput(
      policyState.effective.mode === "size_limit"
        ? policyState.effective.limit_bytes
        : policyState.local.limit_bytes,
      status.platform,
    ),
  );
  const [policySavingTarget, setPolicySavingTarget] = useState<"local" | "circle" | null>(null);
  const [policyError, setPolicyError] = useState("");

  const effectivePolicyKey = `${policyState.effective.mode}:${policyState.effective.limit_bytes}:${policyState.uses_shared ? "1" : "0"}`;
  useEffect(() => {
    setDraftPolicyMode(policyState.effective.mode);
    if (policyState.effective.mode === "size_limit") {
      setDraftPolicyLimitMib(limitBytesToMibInput(policyState.effective.limit_bytes, status.platform));
    }
    setPolicyError("");
  }, [effectivePolicyKey, status.platform]);

  useEffect(() => { setDeviceName(status.device_name); }, [status.device_name]);
  useEffect(() => { setHotkeyVal(status.hotkey); }, [status.hotkey]);
  useEffect(() => { setTtlDays(String(status.media_ttl_days)); }, [status.media_ttl_days]);
  useEffect(() => { setMaxMb(String(status.max_storage_mb)); }, [status.max_storage_mb]);
  useEffect(() => { setRelay(status.relay_url ?? ""); }, [status.relay_url]);

  useEffect(() => {
    if (!focusSection) return;
    if (focusSection === "settings-advanced") setAdvancedOpen(true);
    setActiveAnchor(focusSection);
    window.requestAnimationFrame(() => {
      scrollToElement(document.getElementById(focusSection));
      onFocusSectionHandled?.();
    });
  }, [focusSection, onFocusSectionHandled]);

  const reloadPlugins = useCallback(async () => {
    setRefreshingPlugins(true);
    try {
      if (onRefreshPlugins) {
        await onRefreshPlugins();
      } else {
        setLocalPlugins(await api.listPlugins());
      }
    } catch { /* Non-fatal */ }
    finally {
      setRefreshingPlugins(false);
    }
  }, [onRefreshPlugins]);

  useEffect(() => {
    if (sharedPlugins !== undefined) return;
    void api.listPlugins().then(setLocalPlugins, () => {});
  }, [status.device_id, sharedPlugins]);

  async function saveClipboardPolicy(
    applyToCircle: boolean,
    modeOverride: ClipboardDownloadMode = draftPolicyMode,
    limitOverride: string = draftPolicyLimitMib,
  ) {
    const built = buildClipboardPolicy(modeOverride, limitOverride);
    if (!built.policy) {
      setPolicyError(built.error ?? "Invalid clipboard download policy.");
      return;
    }
    if (!applyToCircle && clipboardPoliciesEqual(built.policy, policyState.effective)) {
      setPolicyError("");
      return;
    }
    setPolicyError("");
    setPolicySavingTarget(applyToCircle ? "circle" : "local");
    try {
      await api.setClipboardDownloadPolicy(built.policy, applyToCircle);
      notify(
        applyToCircle
          ? "Clipboard rule applied to all paired devices"
          : "Clipboard rule updated",
      );
      await run(async () => {});
    } catch (error) {
      const message = String(error);
      setPolicyError(message);
      notify("Couldn’t save clipboard rule", message);
    } finally {
      setPolicySavingTarget(null);
    }
  }

  const draftBuilt = buildClipboardPolicy(draftPolicyMode, draftPolicyLimitMib);
  const selectedPresetMib =
    draftPolicyMode === "size_limit" && draftBuilt.policy
      ? draftBuilt.policy.limit_bytes / MIB_BYTES
      : null;

  async function handleBackupSubmit(mode: "export" | "import", secret: string) {
    setBusy(true);
    try {
      const filters = [{ name: "UniSync backup", extensions: ["unisync"] }];
      if (mode === "import") {
        const source = await open({ filters, multiple: false, directory: false });
        setBackupModal(null);
        if (typeof source === "string") setImportRequest({ path: source, passphrase: secret });
      } else {
        const destination = await save({ defaultPath: "unisync-backup.unisync", filters });
        setBackupModal(null);
        if (destination) {
          await run(() => api.exportBackup(destination, secret), "Encrypted backup saved");
        }
      }
    } catch (error) {
      notify("Couldn’t open backup dialog", String(error));
    } finally {
      setBusy(false);
    }
  }

  const dlPct =
    updateProgress && updateProgress.total_bytes > 0
      ? Math.min(100, Math.round((updateProgress.downloaded_bytes / updateProgress.total_bytes) * 100))
      : 0;

  return <main className="work-page settings-page ws-page ws-settings-page">
    <div className="ws-shell">
      <div className="page-title">
        <div>
          <h1>Settings</h1>
          <p>Configure your device, sync behavior, privacy, and updates.</p>
        </div>
        <span className="pill">v{status.app_version}</span>
      </div>

      <nav className="ws-settings-nav" aria-label="Settings sections">
        {settingsAnchors.map(([id, label]) => (
          <button
            type="button"
            key={id}
            aria-current={activeAnchor === id ? "location" : undefined}
            onClick={() => {
              if (id === "settings-advanced") setAdvancedOpen(true);
              setActiveAnchor(id);
              scrollToElement(document.getElementById(id));
            }}
          >
            {label}
          </button>
        ))}
      </nav>

      <div className="ws-settings-columns">
        <div className="ws-settings-col">
          <Section id="settings-general" title="General">
            <form className="row" onSubmit={e => {
              e.preventDefault();
              if (deviceName.trim()) void run(() => api.setDeviceName(deviceName.trim()), "Device name updated");
            }}>
              <input value={deviceName} onChange={e => setDeviceName(e.target.value)} maxLength={64} placeholder="Device name" aria-label="Device name" />
              <button className="button secondary" type="submit">Rename</button>
            </form>
            <label className="setting-row">
              <span>Launch at login</span>
              <input
                className="switch"
                type="checkbox"
                role="switch"
                checked={status.autostart}
                onChange={event => void run(() => api.setAutostart(event.target.checked))}
              />
            </label>
            <div className="stack ws-settings-divider">
              <strong>Global shortcut</strong>
              <form className="row" onSubmit={e => {
                e.preventDefault();
                if (hotkeyVal.trim()) void run(() => api.setHotkey(hotkeyVal.trim()), "Global hotkey updated");
              }}>
                <input value={hotkeyVal} onChange={e => setHotkeyVal(e.target.value)} aria-label="Global toggle shortcut" />
                <button className="button secondary" type="submit">Apply</button>
              </form>
              {status.hotkey_registered === false && (
                <small className="danger-text" role="alert">
                  This global shortcut couldn’t be registered (another app may already use it). Try a different combination.
                </small>
              )}
              <details>
                <summary>All keyboard shortcuts</summary>
                <dl className="shortcuts">
                  {shortcuts.map(([key, label]) => (
                    <div className="setting-row" key={key}>
                      <dt>{label}</dt>
                      <dd><kbd>{key}</kbd></dd>
                    </div>
                  ))}
                </dl>
              </details>
            </div>
            <div className="stack ws-settings-divider">
              <strong>Appearance</strong>
              <AppearanceControls value={appearance} change={changeAppearance} />
            </div>
          </Section>

          <Section
            id="settings-clipboard"
            title="Sync & Clipboard"
            icon={<Settings2 size={17} />}
            headerRight={
              <span className={policyState.uses_shared ? "pill accent-pill" : "pill"}>
                {policyState.uses_shared ? "Shared rule" : "This device"}
              </span>
            }
          >
            <label className="setting-row">
              <span>
                Save clipboard history
                <small style={{ display: "block" }}>Automatically record items you copy on this device.</small>
              </span>
              <input
                className="switch"
                type="checkbox"
                role="switch"
                aria-label="Save clipboard history"
                checked={status.capture_enabled}
                onChange={event => void run(() => api.setCaptureEnabled(event.target.checked))}
              />
            </label>
            <label className="setting-row">
              <span>
                Sync clipboard with paired devices
                <small style={{ display: "block" }}>Share new copies and apply incoming clips across your Circle.</small>
              </span>
              <input
                className="switch"
                type="checkbox"
                role="switch"
                aria-label="Automatic clipboard sync"
                checked={status.automatic_clipboard_sync}
                onChange={event => void run(() => api.setAutomaticClipboardSync(event.target.checked))}
              />
            </label>
            {!status.automatic_clipboard_sync && (
              <div className="ws-lockout-card" role="status">
                <strong>Automatic clipboard sync is turned off</strong>
                <small>Incoming clips still appear in history, while automatic clipboard updates stay paused on this device.</small>
                <button
                  type="button"
                  className="button secondary"
                  onClick={() => void run(() => api.setAutomaticClipboardSync(true), "Automatic clipboard sync enabled")}
                >
                  Enable automatic sync
                </button>
              </div>
            )}

            <div className="stack ws-settings-divider">
              <div className="ws-policy-summary">
                <div className="setting-row">
                  <strong>Automatic paste &amp; downloads</strong>
                  <span className="pill">{describeClipboardPolicy(policyState.effective)}</span>
                </div>
                <small>
                  {policyState.uses_shared
                    ? "Following your Circle’s shared rule. Any change here overrides it on this device."
                    : policyState.shared
                      ? `Using this device’s rule (${describeClipboardPolicy(policyState.local)}), overriding the shared Circle rule (${describeClipboardPolicy(policyState.shared)}).`
                      : `Default for ${status.platform}: ${defaultLimitMibForPlatform(status.platform)} MB. Larger items stay available on demand.`}
                </small>
              </div>

              <div className="ws-policy-options" role="radiogroup" aria-label="Incoming clipboard rule">
                {(
                  [
                    {
                      mode: "off",
                      title: "Off (history only)",
                      detail:
                        "Save incoming clips to history without changing this device’s clipboard.",
                    },
                    {
                      mode: "text_only",
                      title: "Text and links only",
                      detail:
                        "Automatically apply incoming text and links. Images and files download on demand.",
                    },
                    {
                      mode: "size_limit",
                      title: "Text + attachments up to limit",
                      detail:
                        "Automatically apply incoming text and images or files up to the size limit below.",
                    },
                  ] as const
                ).map(option => {
                  const selected = draftPolicyMode === option.mode;
                  return (
                    <label
                      key={option.mode}
                      className={"ws-policy-option" + (selected ? " is-selected" : "")}
                    >
                      <input
                        type="radio"
                        name="clipboard-download-mode"
                        value={option.mode}
                        checked={selected}
                        disabled={policySavingTarget !== null}
                        onChange={() => {
                          setDraftPolicyMode(option.mode);
                          setPolicyError("");
                          void saveClipboardPolicy(false, option.mode, draftPolicyLimitMib);
                        }}
                      />
                      <span className="ws-policy-option-copy">
                        <strong>{option.title}</strong>
                        <small>{option.detail}</small>
                      </span>
                    </label>
                  );
                })}
              </div>

              {draftPolicyMode === "size_limit" && (
                <div className="ws-policy-limit stack">
                  <div className="ws-policy-presets" role="group" aria-label="Attachment size presets">
                    {CLIPBOARD_POLICY_PRESETS_MIB.map(mb => (
                      <button
                        key={mb}
                        type="button"
                        className="filter"
                        aria-pressed={selectedPresetMib === mb}
                        disabled={policySavingTarget !== null}
                        onClick={() => {
                          const next = String(mb);
                          setDraftPolicyLimitMib(next);
                          setPolicyError("");
                          void saveClipboardPolicy(false, "size_limit", next);
                        }}
                      >
                        {mb} MB
                      </button>
                    ))}
                  </div>
                  <form className="row" onSubmit={event => {
                    event.preventDefault();
                    void saveClipboardPolicy(false, "size_limit", draftPolicyLimitMib);
                  }}>
                    <label className="grow">
                      Custom limit (MB)
                      <input
                        type="number"
                        inputMode="decimal"
                        min={0.1}
                        max={1048576}
                        step="any"
                        value={draftPolicyLimitMib}
                        onChange={event => {
                          setDraftPolicyLimitMib(event.target.value);
                          setPolicyError("");
                        }}
                        onBlur={() => {
                          void saveClipboardPolicy(false, "size_limit", draftPolicyLimitMib);
                        }}
                      />
                    </label>
                  </form>
                </div>
              )}

              <div className="ws-policy-actions">
                <button
                  type="button"
                  className="button secondary"
                  disabled={policySavingTarget !== null}
                  onClick={() => void saveClipboardPolicy(true)}
                >
                  {policySavingTarget === "circle"
                    ? "Applying to paired devices…"
                    : "Apply to all paired devices"}
                </button>
              </div>
              {policySavingTarget && (
                <small role="status">
                  {policySavingTarget === "circle"
                    ? "Sharing this clipboard rule with your paired devices…"
                    : "Saving clipboard rule…"}
                </small>
              )}
              {policyError && <small role="alert" className="danger-text">{policyError}</small>}
            </div>

            <div className="stack ws-settings-divider">
              <strong>Storage &amp; retention</strong>
              <form className="ws-retention-form" onSubmit={e => {
                e.preventDefault();
                const parsedDays = Number(ttlDays);
                const parsedMb = Number(maxMb);
                const days = Number.isFinite(parsedDays) ? Math.max(1, Math.min(365, Math.round(parsedDays))) : 7;
                const mb = Number.isFinite(parsedMb) ? Math.max(128, Math.min(102_400, Math.round(parsedMb))) : 2048;
                setTtlDays(String(days));
                setMaxMb(String(mb));
                void run(
                  () => api.setRetentionPolicy(days, mb),
                  "Storage settings saved",
                );
              }}>
                <label>
                  Keep media for (days)
                  <input type="number" min={1} max={365} value={ttlDays} onChange={e => setTtlDays(e.target.value)} />
                </label>
                <label>
                  Storage limit (MB)
                  <input type="number" min={128} max={102400} value={maxMb} onChange={e => setMaxMb(e.target.value)} />
                </label>
                <button className="button secondary" type="submit">Save</button>
              </form>
              <div className="setting-row">
                <span>Clipboard history</span>
                <button type="button" className="button ghost danger-text" onClick={removeUnpinned}>
                  <Trash2 size={15} />Clear unpinned…
                </button>
              </div>
            </div>
          </Section>

          <OtpSettingsSection run={run} notify={notify} />
        </div>

        <div className="ws-settings-col">
          <Section id="settings-privacy" title="Privacy">
            <label className="setting-row">
              <span>Notify when clips arrive</span>
              <input
                className="switch"
                type="checkbox"
                role="switch"
                checked={status.remote_arrivals}
                onChange={event => void run(() => api.setRemoteArrivals(event.target.checked))}
              />
            </label>
            <label className="setting-row">
              <span>
                Show link titles
                <small style={{ display: "block" }}>Fetches page titles for copied links.</small>
              </span>
              <input
                className="switch"
                type="checkbox"
                role="switch"
                checked={status.url_previews_enabled}
                onChange={event => void run(() => api.setUrlPreviewsEnabled(event.target.checked))}
              />
            </label>
            <label className="setting-row">
              <span>
                Keep removals on this device
                <small style={{ display: "block" }}>Removing a clip here won’t remove it from paired devices.</small>
              </span>
              <input
                className="switch"
                type="checkbox"
                role="switch"
                checked={status.local_only_delete}
                onChange={event => void run(() => api.setLocalOnlyDelete(event.target.checked))}
              />
            </label>
            <div className="setting-row">
              <span>
                Sensitive clipboard entries
                <small style={{ display: "block" }}>Passwords and items marked sensitive are always skipped.</small>
              </span>
              <span className="pill"><Lock size={12} />Protected</span>
            </div>
            <div className="stack ws-settings-divider">
              <strong>Ignored apps</strong>
              {status.wayland_exclusion_limited && (
                <small>On Wayland, the compositor restricts source-app identification, so per-app exclusions may not match every window.</small>
              )}
              <div className="pills wrap-row">
                {status.excluded_apps.map(app => (
                  <button
                    type="button"
                    key={app}
                    className="pill removable"
                    aria-label={"Stop ignoring " + app}
                    onClick={() =>
                      void run(() => api.setExcludedApps(status.excluded_apps.filter(value => value !== app)))
                    }
                  >
                    {app}<Trash2 size={12} />
                  </button>
                ))}
              </div>
              <form className="row" onSubmit={event => {
                event.preventDefault();
                const name = excluded.trim();
                if (!name) return;
                if (status.excluded_apps.some(existing => existing.toLowerCase() === name.toLowerCase())) {
                  setExcludedHint(`“${name}” is already ignored.`);
                  return;
                }
                setExcludedHint("");
                void run(() => api.setExcludedApps([...status.excluded_apps, name])).then(ok => {
                  if (ok) setExcluded("");
                });
              }}>
                <input
                  value={excluded}
                  onChange={event => { setExcluded(event.target.value); if (excludedHint) setExcludedHint(""); }}
                  placeholder="App name"
                  aria-label="App to ignore"
                />
                <button className="button secondary" type="submit" disabled={!excluded.trim()}>
                  <Plus size={14} />Ignore
                </button>
              </form>
              {excludedHint && <small role="status">{excludedHint}</small>}
            </div>
          </Section>

          <Section
            id="settings-updates"
            title="Software Updates"
            icon={<Sparkles size={17} />}
            headerRight={<span className="pill accent-pill">v{status.app_version}</span>}
          >
            <label className="setting-row">
              <span>
                Automatically check for updates
                <small style={{ display: "block" }}>Checks in the background and notifies you when a new version is ready.</small>
              </span>
              <input
                className="switch"
                type="checkbox"
                role="switch"
                checked={status.auto_check_updates}
                onChange={e =>
                  void run(() => api.setUpdatePrefs(e.target.checked, ""))
                }
              />
            </label>
            <div className="row wrap-row">
              <button
                type="button"
                className="button primary"
                disabled={checkingUpdate || installingUpdate}
                onClick={() => void onCheckUpdates(true)}
              >
                <RefreshCw size={15} className={checkingUpdate ? "ws-spin" : undefined} />
                {checkingUpdate ? "Checking…" : "Check for Updates"}
              </button>
            </div>
            {updateInfo && (
              <div className="trust-card" style={{ flexDirection: "column", alignItems: "stretch", gap: 8 }}>
                <div className="setting-row">
                  <strong>
                    {updateInfo.update_available
                      ? "Version " + updateInfo.latest_version + " is available"
                      : "You’re up to date (v" + updateInfo.current_version + ")"}
                  </strong>
                  {!updateInfo.update_available && <span className="pill cached">Up to date</span>}
                </div>
                {updateInfo.release_notes && (
                  <ReleaseNotes notes={updateInfo.release_notes} />
                )}
                {updateInfo.update_available && (
                  <button
                    type="button"
                    className="button primary"
                    disabled={installingUpdate}
                    onClick={() => void onInstallUpdate()}
                  >
                    <Download size={15} />
                    {installingUpdate ? "Downloading & verifying…" : "Update to v" + updateInfo.latest_version}
                  </button>
                )}
              </div>
            )}
            {updateProgress && (
              <div className="stack">
                <progress value={dlPct} max={100} />
                <small>
                  {updateProgress.stage} · {dlPct}% ({formatSize(updateProgress.downloaded_bytes)} /{" "}
                  {formatSize(updateProgress.total_bytes)})
                </small>
              </div>
            )}
            <div className="setting-row ws-settings-divider">
              <div className="row"><Brand size={20} /><strong>UniSync v{status.app_version}</strong></div>
              <span className="pill">Open Source · GPL-3.0</span>
            </div>
          </Section>

          <Section id="settings-advanced" title="Advanced">
            <details
              className="ws-advanced-details"
              open={advancedOpen}
              onToggle={event => setAdvancedOpen(event.currentTarget.open)}
            >
              <summary>Backups, custom relay, developer tools &amp; diagnostics</summary>
              <div className="stack ws-advanced-body">
                <div className="stack">
                  <strong>Encrypted backup</strong>
                  <small>Export or restore your clipboard history as a passphrase-encrypted archive.</small>
                  <div className="row wrap-row">
                    <button
                      type="button"
                      className="button secondary"
                      disabled={busy}
                      onClick={() => setBackupModal("export")}
                    >
                      <Download size={15} />Export backup…
                    </button>
                    <button
                      type="button"
                      className="button secondary"
                      disabled={busy}
                      onClick={() => setBackupModal("import")}
                    >
                      <Upload size={15} />Import backup…
                    </button>
                  </div>
                </div>

                <div className="stack ws-settings-divider">
                  <strong>Custom relay server</strong>
                  <form className="stack" onSubmit={event => {
                    event.preventDefault();
                    const cleanUrl = relay.trim();
                    if (cleanUrl && !/^https?:\/\//i.test(cleanUrl)) {
                      notify("Enter an HTTP or HTTPS relay address");
                      return;
                    }
                    const nextToken = token.trim();
                    void run(
                      () => api.configureRelay(cleanUrl || null, nextToken || null, false),
                      cleanUrl ? "Relay settings saved" : "Relay cleared",
                    ).then(ok => { if (ok) setToken(""); });
                  }}>
                    <div className="ws-field-grid">
                      <label>
                        Relay URL
                        <input value={relay} onChange={event => setRelay(event.target.value)} placeholder="https://relay.example.com" />
                      </label>
                      <label>
                        <span>
                          Access token {status.relay_token_configured ? <span className="pill cached" style={{ marginInlineStart: 6 }}>Saved</span> : null}
                        </span>
                        <input
                          type="password"
                          autoComplete="off"
                          value={token}
                          placeholder={status.relay_token_configured ? "Leave blank to keep saved token" : "Optional access token"}
                          onChange={event => setToken(event.target.value)}
                        />
                      </label>
                    </div>
                    <div className="setting-row wrap-row">
                      <small>Your relay only sees encrypted data. Leaving the token blank keeps your saved token.</small>
                      <div className="row">
                        {status.relay_token_configured && (
                          <button
                            type="button"
                            className="button ghost danger-text"
                            onClick={() =>
                              void run(
                                () => api.configureRelay(status.relay_url, null, true),
                                "Saved relay token cleared",
                              )
                            }
                          >
                            Clear token
                          </button>
                        )}
                        <button className="button secondary" type="submit">Save relay</button>
                      </div>
                    </div>
                  </form>
                </div>

                <div className="stack ws-settings-divider">
                  <div className="row"><Cpu size={15} aria-hidden="true" /><strong>Developer &amp; integrations</strong></div>
                  <label className="setting-row">
                    <span>Local MCP server (127.0.0.1)</span>
                    <input
                      className="switch"
                      type="checkbox"
                      role="switch"
                      checked={status.mcp_running}
                      onChange={e =>
                        void run(
                          () => api.setMcpEnabled(e.target.checked),
                          e.target.checked ? "MCP server started" : "MCP server stopped",
                        )
                      }
                    />
                  </label>
                  {status.mcp_running && status.mcp_addr && (
                    <div className="stack">
                      <div className="setting-row">
                        <small className="mono">{status.mcp_addr}</small>
                        <button
                          type="button"
                          className="button ghost"
                          onClick={() => copyValue(status.mcp_addr!, notify, "MCP endpoint copied")}
                        >
                          <Copy size={14} />Copy URL
                        </button>
                      </div>
                      {status.mcp_token && (
                        <div className="setting-row">
                          <small className="mono">Token {status.mcp_token.slice(0, 12)}…</small>
                          <button
                            type="button"
                            className="button ghost"
                            onClick={() => copyValue(status.mcp_token!, notify, "MCP token copied")}
                          >
                            <Copy size={14} />Copy Token
                          </button>
                        </div>
                      )}
                    </div>
                  )}
                  <div className="stack">
                    <div className="setting-row">
                      <div className="row"><Puzzle size={14} aria-hidden="true" /><strong>Script plugins ({plugins.length})</strong></div>
                      <button type="button" className="button ghost" disabled={refreshingPlugins} onClick={() => void reloadPlugins()}>
                        <RefreshCw size={13} className={refreshingPlugins ? "ws-spin" : undefined} aria-hidden="true" />
                        {refreshingPlugins ? "Refreshing…" : "Refresh"}
                      </button>
                    </div>
                    {plugins.length === 0 ? (
                      <small>Place plugin manifests in your UniSync plugins folder, then click Refresh to approve and run them from Clip Details.</small>
                    ) : (
                      plugins.map(p => (
                        <div className="setting-row" key={p.id}>
                          <div><strong>{p.name}</strong> <small>v{p.version} · {p.description}</small></div>
                          {p.approved && !p.needs_reapproval ? (
                            <button
                              type="button"
                              className="button ghost danger-text"
                              onClick={() =>
                                void run(() => api.revokePlugin(p.id).then(() => reloadPlugins()))
                              }
                            >
                              Revoke
                            </button>
                          ) : (
                            <button
                              type="button"
                              className="button secondary"
                              onClick={() =>
                                void run(() =>
                                  api.approvePlugin(p.id, p.version).then(() => reloadPlugins()),
                                )
                              }
                            >
                              Approve
                            </button>
                          )}
                        </div>
                      ))
                    )}
                  </div>
                </div>

                <div className="stack ws-settings-divider">
                  <strong>Connection diagnostics</strong>
                  <small className="mono break-word">
                    Listen: {status.quic_addr} · Circle: {status.circle_id.slice(0, 12) || "—"} (epoch {status.circle_epoch})
                  </small>
                  {status.iroh_node_id && (
                    <button
                      type="button"
                      className="button secondary"
                      onClick={() => copyValue(status.iroh_node_id!, notify, "Device ID copied")}
                    >
                      <Copy size={14} />Copy remote device ID
                    </button>
                  )}
                  <div className="stack">
                    {status.peers.filter(peer => !peer.is_self).map(peer => (
                      <div className="setting-row" key={peer.device_id}>
                        <span>
                          {peer.device_name}
                          <small style={{ display: "block" }}>{presenceDetail(peer)}</small>
                        </span>
                        <Transport peer={peer} showTier />
                      </div>
                    ))}
                    {status.peers.filter(peer => !peer.is_self).length === 0 && (
                      <small>No paired devices yet.</small>
                    )}
                  </div>
                </div>
              </div>
            </details>
          </Section>
        </div>
      </div>

      {backupModal && (
        <BackupPassphraseModal
          mode={backupModal}
          busy={busy}
          onCancel={() => setBackupModal(null)}
          onSubmit={secret => void handleBackupSubmit(backupModal, secret)}
        />
      )}

      {importRequest && <Modal title="Import encrypted backup?" description="UniSync will add the clips from this backup to your history."
        action="Import backup" cancel={() => setImportRequest(null)}
        confirm={() => {
          const req = importRequest;
          setImportRequest(null);
          void run(async () => {
            const added = await api.importBackup(req.path, req.passphrase);
            notify("Backup imported", added + " clips added");
          });
        }} />}
    </div>
  </main>;
}

export function Setup({ status, appearance, changeAppearance, complete }: {
  status: StatusDto; appearance: Appearance; changeAppearance: (value: Appearance) => void;
  complete: (name: string, capture: boolean, autostart: boolean, pair: boolean) => Promise<boolean>;
}) {
  const [step, setStep] = useState(1);
  const [name, setName] = useState(status.device_name);
  const [capture, setCapture] = useState(true);
  const [autostart, setAutostart] = useState(false);
  const [busy, setBusy] = useState(false);
  async function finish(pair: boolean) {
    setBusy(true);
    await complete(name.trim() || status.device_name, capture, autostart, pair);
    setBusy(false);
  }
  return <main className="setup-shell">
    <section className="setup-card">
      <div className="setup-brand"><Brand size={64} /><span>UniSync</span></div>
      {step === 1 ? <>
        <h1>Your clipboard, everywhere. Encrypted.</h1>
        <p>Keep your recent copies close at hand. Share them only with devices you choose.</p>
        <div className="trust-card">
          <Lock size={19} /><div><strong>Private by default</strong><p>Your history is encrypted on this device. It stays here until you pair another device.</p></div>
        </div>
        <button className="button primary" onClick={() => setStep(2)}>Get started<ArrowRight size={16} /></button>
      </> : <>
        <h1>Set up this device</h1>
        <label>Device name<input value={name} onChange={event => setName(event.target.value)} maxLength={64} /></label>
        <label className="setting-row"><span>Automatically save copies to history</span>
          <input className="switch" type="checkbox" role="switch" checked={capture} onChange={event => setCapture(event.target.checked)} /></label>
        {status.native_clipboard && <label className="setting-row"><span>Launch at login</span>
          <input className="switch" type="checkbox" role="switch" checked={autostart} onChange={event => setAutostart(event.target.checked)} /></label>}
        <AppearanceControls value={appearance} change={changeAppearance} compact />
        <div className="row wrap-row">
          <button className="icon-button" aria-label="Back" onClick={() => setStep(1)}><ArrowLeft size={16} /></button>
          <button className="button secondary" disabled={busy} onClick={() => void finish(false)}><Lock size={15} />Start solo</button>
          <button className="button primary" disabled={busy} onClick={() => void finish(true)}><RefreshCw size={15} />Pair device</button>
        </div>
      </>}
      <small>Step {step} of 2</small>
    </section>
  </main>;
}
