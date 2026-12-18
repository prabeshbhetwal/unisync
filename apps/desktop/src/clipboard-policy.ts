import type { ClipboardDownloadPolicy } from "./types";

// Matches ClipboardDownloadPolicy::UNLIMITED in the signed v1 protocol.
export const UNLIMITED_ATTACHMENT_BYTES = Number.MAX_SAFE_INTEGER;

export function attachmentLimit(policy?: ClipboardDownloadPolicy | null): number | null {
  return policy?.mode === "size_limit" && policy.limit_bytes > 0 && policy.limit_bytes !== UNLIMITED_ATTACHMENT_BYTES
    ? policy.limit_bytes
    : null;
}
