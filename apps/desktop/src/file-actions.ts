import { api } from "./api";
import { opensAsProgram } from "./file-safety";
import type { PasteItemDto } from "./types";

/** Opens a file clip. Programs and scripts are saved and shown in their folder instead. */
export async function openClipFile(item: PasteItemDto): Promise<"opened" | "shown"> {
  if (!opensAsProgram(item)) {
    await api.fileItemAction(item.id, "open");
    return "opened";
  }
  const savedPath = await api.fileItemAction(item.id, "download");
  if (savedPath) await api.revealPath(savedPath);
  return "shown";
}
