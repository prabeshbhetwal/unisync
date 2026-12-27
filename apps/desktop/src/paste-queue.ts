import { api } from "./api";
import type { PasteStackItemDto, PasteStackStateDto } from "./types";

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
