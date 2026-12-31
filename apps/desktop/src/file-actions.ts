import { api } from "./api";
import { opensAsProgram } from "./file-safety";
import type { FileTransferDto, PasteItemDto } from "./types";

export function incomingTransferLabel(transfers: readonly FileTransferDto[]): string {
  let offered = 0;
  let receiving = 0;
  let received = 0;
  for (const transfer of transfers) {
    if (transfer.direction !== "incoming") continue;
    if (transfer.status === "offered") offered++;
    if (transfer.status === "transferring") receiving++;
    if (transfer.status === "completed" && transfer.saved_paths.length) received++;
  }
  return [
    offered && `${offered} incoming ${offered === 1 ? "transfer" : "transfers"}`,
    receiving && `${receiving} receiving`,
    received && `${received} ${received === 1 ? "transfer" : "transfers"} received`,
  ].filter(Boolean).join(" · ");
}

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
