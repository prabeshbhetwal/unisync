import { api } from "./api";
import type { PasteItemDto, SpaceId } from "./types";

/** Moves clips one at a time, carries on after a failure, and reports what really moved. */
export async function moveClips(
  items: readonly PasteItemDto[],
  target: SpaceId,
  onMoved: (item: PasteItemDto) => void = () => {},
): Promise<{ moved: PasteItemDto[]; error: unknown }> {
  const moved: PasteItemDto[] = [];
  let error: unknown = null;
  for (const item of items) {
    try {
      await api.setClipSpace(item.id, target);
      moved.push(item);
      onMoved(item);
    } catch (reason) {
      error ??= reason;
    }
  }
  return { moved, error };
}
