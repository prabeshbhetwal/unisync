import { api } from "./api";
import { describeError } from "./errors";
import type { PasteStackItemDto, PasteStackResultDto, PasteStackStateDto } from "./types";

/** The next items to paste, in the order they will be pasted. */
export function queueInOrder(stack: PasteStackStateDto): PasteStackItemDto[] {
  return stack.mode === "fifo" ? stack.items : [...stack.items].reverse();
}

export function queueOrderLabel(stack: PasteStackStateDto): string {
  return stack.mode === "fifo" ? "oldest first" : "newest first";
}

/** A one-line name for a queued item. Verification codes are never written out. */
export function queueItemTitle(item: PasteStackItemDto): string {
  if (item.is_otp) return "Verification code";
  return item.preview_text.slice(0, 200).replace(/\s+/g, " ").trim() || "Clip";
}

/**
 * Copies the queued text clips as one text. The clips copied leave the queue. Codes, images and
 * files can't be joined, so they stay in it.
 */
export async function copyQueueAsOneText(
  stack: PasteStackStateDto,
  separator: string,
): Promise<{ copied: number; left: number; state: PasteStackStateDto }> {
  const clips = [];
  for (const queued of queueInOrder(stack)) {
    if (queued.is_otp || queued.primary_type === "Image" || queued.primary_type === "File") continue;
    // The queue may hold a shortened preview, so read the whole clip.
    const clip = await api.getItem(queued.item_id);
    if (!clip.otp_info) clips.push(clip);
  }
  if (!clips.length) throw new Error("Only text clips can be joined.");
  await api.copyValue(clips.map(clip => clip.preview_text).join(separator), null);
  let state = stack;
  if (clips.length === stack.items.length) state = await api.clearPasteStack();
  else for (const clip of clips) state = await api.dequeuePasteStack(clip.id);
  return { copied: clips.length, left: stack.items.length - clips.length, state };
}

export function joinedMessage({ copied, left }: { copied: number; left: number }): string {
  return `Copied ${copied} ${copied === 1 ? "clip" : "clips"} as one text${left ? ` · ${left} still queued` : ""}`;
}

/**
 * Says what a paste that did not happen left behind. When the clip reached the clipboard the
 * person only has to paste it, so that is said first.
 */
export function pasteProblem(error: unknown, title = "Couldn't paste"): { title: string; detail: string; copied: boolean } {
  const { message } = describeError(error);
  const rest = message.replace(/^Copied to the clipboard\.\s*/i, "");
  const copied = rest !== message;
  return { title: copied ? "Copied, paste it yourself" : title, detail: rest, copied };
}

/** The notice for a queue paste, or null when it simply worked. */
export function queuePasteNotice(result: PasteStackResultDto | null | undefined): { title: string; detail: string } | null {
  if (!result?.message) return null;
  if (result.outcome === "pasted") return { title: "Pasted, but something went wrong", detail: result.message };
  const { title, detail } = pasteProblem(result.message);
  return { title: result.outcome === "copied_only" ? "Copied, paste it yourself" : title, detail };
}

/** True when the queue emptied because every code left in it ran out, not because it was pasted. */
export function queueExpired(before: PasteStackStateDto, after: PasteStackStateDto, now = Date.now()): boolean {
  return before.items.length > 0 && after.items.length === 0 &&
    before.items.every(item => item.is_otp && item.expires_at_ms != null && item.expires_at_ms <= now);
}
