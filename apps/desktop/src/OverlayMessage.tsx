import { useCallback, useEffect, useRef, useState } from "react";
import { describeError, isFailureTitle } from "./errors";
import { CloseIcon } from "./icons";

export interface OverlayMessageOptions {
  detail?: string;
  actionLabel?: string;
  onAction?: () => void;
}

/** One short message in an overlay's footer. Failures give their reason and stay until closed. */
export function useOverlayMessage(privacyVeil: boolean) {
  const [message, setMessage] = useState<(OverlayMessageOptions & { title: string; failed: boolean }) | null>(null);
  const timer = useRef(0);
  const veiled = useRef(privacyVeil);
  veiled.current = privacyVeil;

  const showToast = useCallback((title: string, options: OverlayMessageOptions = {}) => {
    const failed = isFailureTitle(title);
    setMessage({ title, failed, ...(veiled.current ? {} : options) });
    window.clearTimeout(timer.current);
    if (!failed) timer.current = window.setTimeout(() => setMessage(null), options.onAction || options.detail ? 6500 : 2600);
  }, []);
  const failed = useCallback(
    (title: string) => (error: unknown) => showToast(title, { detail: describeError(error).message }),
    [showToast],
  );
  const clearMessage = useCallback(() => {
    window.clearTimeout(timer.current);
    setMessage(null);
  }, []);
  useEffect(() => () => window.clearTimeout(timer.current), []);

  const messageNode = message && (
    <span className="qs-message" role={message.failed ? "alert" : "status"}>
      <span className="trunc" title={message.detail} style={{ color: message.failed ? "var(--sig-rose)" : "var(--sig-em)", fontWeight: 600 }}>
        {message.detail ? `${message.title} · ${message.detail}` : message.title}
      </span>
      {message.actionLabel && message.onAction && (
        <button type="button" className="btn xs" style={{ flexShrink: 0 }} onClick={message.onAction}>{message.actionLabel}</button>
      )}
      {message.failed && (
        <button type="button" className="btn xs icon-only" aria-label="Close message" onClick={clearMessage}>
          <CloseIcon size={10} aria-hidden="true" />
        </button>
      )}
    </span>
  );
  return { showToast, failed, clearMessage, messageNode };
}
