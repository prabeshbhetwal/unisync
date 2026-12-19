import { api } from "./api";
import type {
  PasteItemDto,
  ShieldFindingDto,
  TeamCircleDto,
  TeamDispatchBatchReceiptDto,
  TeamDispatchDeviceReceiptDto,
  TeamDispatchPlanDto,
  TeamDispatchRouteDto,
  TeamDispatchState,
  TeamMemberUserDto,
} from "./types";

export const undoChoices = [5, 10, 15] as const;
export type UndoSeconds = typeof undoChoices[number];
const undoKey = "unisync.team.undoSeconds";

export function readUndoSeconds(): UndoSeconds {
  try {
    const stored = Number(localStorage.getItem(undoKey));
    return undoChoices.find(value => value === stored) ?? 10;
  } catch {
    return 10;
  }
}

export function saveUndoSeconds(seconds: UndoSeconds) {
  try {
    localStorage.setItem(undoKey, String(seconds));
    return true;
  } catch {
    return false;
  }
}

export function isItemId(id: string) {
  return /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(id);
}

export function activeTeam(circle: TeamCircleDto) {
  return circle.status === "active" && (circle.expires_at_ms == null || circle.expires_at_ms > Date.now());
}

export function teammates(circle: TeamCircleDto) {
  return circle.members.filter(m => !m.is_self).map(member => ({
    ...member, devices: member.devices.filter(device => !device.is_self),
  })).filter(member => member.devices.length > 0);
}

// Presence and ordering change during polling. Neither changes an explicit selection.
export function membershipKey(circle: TeamCircleDto | null) {
  if (!circle) return "";
  return JSON.stringify([circle.team_circle_id, circle.epoch, circle.name,
    circle.members.map(m => JSON.stringify([m.user_id, m.is_self, m.display_name, m.fingerprint_short,
      m.devices.map(d => JSON.stringify([d.device_id, d.is_self, d.device_name])).sort()])).sort(),
  ]);
}

// Compare the reviewed fields in memory only. Delivery and cache metadata may
// change while the dialog is open without changing the content being sent.
export function itemRevision(item: PasteItemDto) {
  return JSON.stringify([
    item.id, item.review_version, item.updated_ms, item.primary_type, item.total_size_bytes, item.space_id,
    item.preview_text, item.html_content, item.rich_source, item.file_name, item.file_entries,
    item.url_title, item.ocr_text, item.ocr_status, item.otp_info, item.expires_at_ms,
    item.source_app_id, item.source_app_name, item.is_code_snippet, item.detected_entities,
  ]);
}

export type Findings = Record<string, ShieldFindingDto[]>;

export async function screenTeamItems(ids: string[]) {
  if (!ids.every(isItemId)) throw new Error("Invalid item ID");
  const result = await api.screenItemsShield(ids);
  // The native command omits items with no findings.
  if (!result || typeof result !== "object" || Array.isArray(result) ||
    !Object.entries(result).every(([id, rows]) => ids.includes(id) && Array.isArray(rows) &&
      rows.every(row => row.item_id === id && (row.severity === "block" || row.severity === "advisory") &&
        typeof row.overridable === "boolean"))) {
    throw new Error("Invalid Shield response");
  }
  return result;
}

// Shield handles known secrets. Also ask about shorter codes, grouped digits,
// key-like strings, code snippets and text that OCR has not checked yet.
const secretLabel = /(?:^|[^a-z])(?:otp|2fa|mfa|pin|pass(?:word|code)|code|key|token|secret|bearer|recovery|verification|auth(?:entication)?)(?![a-z])|(?:api|access|private)[_-]?key/i;
const possibleCode = /(?:\d[\s-]?){4}|\b(?=[\w-]{0,23}\d)(?=[\w-]{0,23}[a-z])[\w-]{4,}\b|[a-z0-9+/_=-]{24,}/i;
const letterCode = /\b[A-Z]{4,12}\b|\b[A-Z]{2,6}(?:-[A-Z]{2,6})+\b/;

export function needsReconfirmation(item: PasteItemDto, findings: ShieldFindingDto[]) {
  return findings.length > 0 || !!item.otp_info || item.is_code_snippet || item.ocr_status === "pending" ||
    item.detected_entities?.some(e => e.kind === "otp" || e.kind === "jwt") ||
    [item.preview_text, item.ocr_text, item.html_content, item.rich_source, item.file_name, item.url_title,
      ...(item.file_entries ?? []).map(entry => entry.relative_path)]
      .some(value => !!value && (secretLabel.test(value) || possibleCode.test(value) || letterCode.test(value)));
}

interface Selection {
  recipients: TeamMemberUserDto[];
  routable: PasteItemDto[];
  routes: Record<string, string[]>;
  pins: Record<string, Record<string, string>>;
  devices: Record<string, string[]>;
  notes: Record<string, string>;
  overrides: string[];
}

// A device gets exactly one offer, even if it also has individually dropped
// items. This gives each receipt one unambiguous set of items to retry.
export function selectedRoutes(selection: Selection): TeamDispatchRouteDto[] | null {
  const { recipients, routable, routes, pins, devices, notes, overrides } = selection;
  const byDevice = new Map<string, TeamDispatchRouteDto>();
  for (const item of routable) {
    for (const userId of routes[item.id] ?? []) {
      const member = recipients.find(m => m.user_id === userId);
      const pinned = pins[item.id]?.[userId];
      const targets = pinned ? [pinned] : devices[userId];
      if (!member || !targets?.length) return null;
      for (const deviceId of targets) {
        if (!member.devices.some(d => d.device_id === deviceId && !d.is_self) || member.is_self) return null;
        const route: TeamDispatchRouteDto = byDevice.get(deviceId) ?? {
          recipient_user_id: userId, recipient_device_ids: [deviceId],
          item_ids: [], note: notes[userId]?.trim() || null, overridden_secret_item_ids: [],
        };
        if (route.recipient_user_id !== userId) return null;
        if (!route.item_ids.includes(item.id)) {
          route.item_ids.push(item.id);
          if (overrides.includes(item.id)) route.overridden_secret_item_ids!.push(item.id);
        }
        byDevice.set(deviceId, route);
      }
    }
  }
  return [...byDevice.values()];
}

export interface ReviewedSend {
  plan: TeamDispatchPlanDto;
  membership: string;
  revisions: Map<string, string>;
  shield: Findings;
}

// Run after Undo, including on retry. A stale/deleted clip can be absent from
// the sparse Shield result, so also require a successful native read for each.
export async function recheckSend(review: ReviewedSend, signal: AbortSignal) {
  const ids = [...new Set(review.plan.routes.flatMap(route => route.item_ids))];
  const versions: Record<string, string> = {};
  let expiry = Infinity;
  for (let start = 0; start < ids.length; start += 8) {
    if (signal.aborted) return false;
    const group = ids.slice(start, start + 8);
    const items = await Promise.all(group.map(id => api.getItem(id)));
    if (items.some((item, index) => item.id !== group[index] ||
      itemRevision(item) !== review.revisions.get(item.id))) return false;
    for (const item of items) {
      if (!item.review_version) return false;
      versions[item.id] = item.review_version;
      expiry = Math.min(expiry, item.expires_at_ms ?? Infinity);
    }
  }
  if (signal.aborted) return false;
  const [shield, circles] = await Promise.all([screenTeamItems(ids), api.listTeamCircles()]);
  const circle = circles.find(c => c.team_circle_id === review.plan.team_circle_id);
  return expiry > Date.now() && !!circle && activeTeam(circle) && membershipKey(circle) === review.membership &&
    ids.every(id => JSON.stringify(shield[id] ?? []) === JSON.stringify(review.shield[id] ?? [])) ? versions : false;
}

export function isTerminalState(state: TeamDispatchState) {
  return state === "AcceptedVerified" || state === "Declined" || state === "Failed" || state === "Cancelled";
}

export function retryable(device: TeamDispatchDeviceReceiptDto) {
  return isTerminalState(device.state) && device.state !== "AcceptedVerified";
}

export function hasVerification(device: TeamDispatchDeviceReceiptDto) {
  return device.state === "AcceptedVerified" && !!device.blake3_receipt &&
    /^[0-9a-f]{64}$/i.test(device.blake3_receipt) &&
    device.accepted_item_count > 0 && device.accepted_item_count <= device.item_count;
}

export interface Delivery {
  review: ReviewedSend;
  receipt: TeamDispatchBatchReceiptDto;
  // Retries are independent native batches. Never relabel the other rows.
  batchByDispatch: Map<string, string>;
}

function matchesTarget(route: TeamDispatchRouteDto, dev: TeamDispatchDeviceReceiptDto) {
  return route.recipient_user_id === dev.recipient_user_id &&
    route.recipient_device_ids[0] === dev.recipient_device_id &&
    route.item_ids.length === dev.item_count;
}

export function retryReview(delivery: Delivery, dispatchId: string): ReviewedSend | null {
  const dev = delivery.receipt.device_receipts.find(d => d.dispatch_id === dispatchId);
  if (!dev || !retryable(dev)) return null;
  const route = delivery.review.plan.routes.find(r => matchesTarget(r, dev));
  if (!route) return null;
  return { ...delivery.review, plan: { ...delivery.review.plan, routes: [route] } };
}

export function recordDelivery(
  review: ReviewedSend,
  receipt: TeamDispatchBatchReceiptDto,
  retry?: { delivery: Delivery; dispatchId: string },
): Delivery {
  const rows = receipt.device_receipts;
  if (!receipt.batch_id || receipt.team_circle_id !== review.plan.team_circle_id ||
    !rows.length || rows.length !== review.plan.routes.length ||
    new Set(rows.map(d => d.dispatch_id)).size !== rows.length ||
    rows.some(d => !d.dispatch_id) ||
    !review.plan.routes.every(route => rows.some(d => matchesTarget(route, d)))) {
    throw new Error("Incomplete or unexpected delivery receipt");
  }
  if (!retry) {
    return { review, receipt, batchByDispatch: new Map(rows.map(d => [d.dispatch_id, receipt.batch_id])) };
  }
  const { delivery, dispatchId } = retry;
  const batchByDispatch = new Map(delivery.batchByDispatch);
  batchByDispatch.delete(dispatchId);
  batchByDispatch.set(rows[0].dispatch_id, receipt.batch_id);
  return { ...delivery, batchByDispatch, receipt: {
    ...delivery.receipt,
    device_receipts: delivery.receipt.device_receipts.map(d => d.dispatch_id === dispatchId ? rows[0] : d),
  } };
}

export function updateDelivery(delivery: Delivery, update: TeamDispatchBatchReceiptDto): Delivery {
  const { receipt, batchByDispatch } = delivery;
  if (receipt.team_circle_id !== update.team_circle_id) return delivery;
  let changed = false;
  const rows = receipt.device_receipts.map(prev => {
    if (batchByDispatch.get(prev.dispatch_id) !== update.batch_id || retryable(prev) || hasVerification(prev)) return prev;
    const next = update.device_receipts.find(row => row.dispatch_id === prev.dispatch_id &&
      row.recipient_device_id === prev.recipient_device_id && row.recipient_user_id === prev.recipient_user_id &&
      row.item_count === prev.item_count);
    if (!next || next.updated_at_ms < prev.updated_at_ms ||
      (prev.state === "AcceptedVerified" && !hasVerification(next)) ||
      (next.updated_at_ms === prev.updated_at_ms && !isTerminalState(next.state) &&
        (next.state === "Offering" || prev.transferred_bytes > next.transferred_bytes))) return prev;
    changed = true;
    return next;
  });
  return changed ? { ...delivery, receipt: { ...receipt, device_receipts: rows } } : delivery;
}

export function deliverySummary(receipt: TeamDispatchBatchReceiptDto) {
  const counts = { accepted: 0, partial: 0, unverified: 0, declined: 0, failed: 0, cancelled: 0, pending: 0 };
  for (const dev of receipt.device_receipts) {
    if (dev.state === "AcceptedVerified") {
      if (!hasVerification(dev)) counts.unverified++;
      else if (dev.accepted_item_count === dev.item_count) counts.accepted++;
      else counts.partial++;
    } else if (dev.state === "Failed") counts.failed++;
    else if (dev.state === "Cancelled") counts.cancelled++;
    else if (dev.state === "Declined") counts.declined++;
    else counts.pending++;
  }
  return Object.entries(counts).filter(([, count]) => count).map(([label, count]) => count + " " + label).join(" · ");
}
