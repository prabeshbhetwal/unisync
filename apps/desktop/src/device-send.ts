import { describeError } from "./errors";
import type { ClipSendResult } from "./types";

export function describeClipSend(results: readonly ClipSendResult[], deviceName: string) {
  let transfers = 0;
  let delivered = 0;
  let pending = 0;
  const errors: string[] = [];
  for (const result of results) {
    switch (result.status) {
      case "transfer_started": transfers++; break;
      case "history_delivered": delivered++; break;
      case "history_pending": pending++; break;
      case "failed": errors.push(describeError(result.error).message); break;
    }
  }
  const clipCount = (count: number) => `${count} ${count === 1 ? "clip" : "clips"}`;
  if (errors.length === results.length) {
    return { title: `Couldn't send to ${deviceName}`, detail: errors[0], tone: "error" as const };
  }
  if (transfers === results.length) {
    return {
      title: transfers === 1 ? `Transfer started to ${deviceName}` : `${transfers} transfers started to ${deviceName}`,
      detail: "Check Transfers for progress and delivery",
      tone: "info" as const,
    };
  }
  if (delivered === results.length) {
    return { title: `Delivered${delivered > 1 ? ` ${clipCount(delivered)}` : ""} to ${deviceName}`, tone: "em" as const };
  }
  if (pending === results.length) {
    return {
      title: `Waiting for ${deviceName}`,
      detail: pending === 1 ? "UniSync keeps trying until it arrives" : `${clipCount(pending)} awaiting confirmation`,
      tone: "amb" as const,
    };
  }

  const detail = [
    transfers && `${clipCount(transfers)} queued for transfer`,
    delivered && `${clipCount(delivered)} delivered`,
    pending && `${clipCount(pending)} awaiting confirmation`,
    errors.length && `${clipCount(errors.length)} failed`,
    errors[0],
  ].filter(Boolean).join(" · ");
  return { title: `Send to ${deviceName}`, detail, tone: "amb" as const };
}
