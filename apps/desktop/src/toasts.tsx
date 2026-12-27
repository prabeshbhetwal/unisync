import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "./api";
import { describeError, isFailureTitle } from "./errors";
import { AlertTriangleIcon, CheckIcon, ClockIcon, CloseIcon, TeamDiamondMark } from "./icons";
import type { Arrival } from "./types";

export type ToastTone = "info" | "em" | "cyan" | "amb" | "error";

export interface ToastOptions {
  arrival?: Arrival;
  tone?: ToastTone;
  actionLabel?: string;
  onAction?: () => void;
}

export type Notify = (title: string, detail?: string, options?: ToastOptions) => void;

export interface Toast {
  id: number;
  title: string;
  detail?: string;
  arrival?: Arrival;
  tone: ToastTone;
  actionLabel?: string;
  onAction?: () => void;
}

const MAX_TOASTS = 3;

/** Keeps the newest messages, dropping passing news before an error nobody has read. */
export function trimToasts(toasts: readonly Toast[], limit = MAX_TOASTS): Toast[] {
  const kept = [...toasts];
  while (kept.length > limit) {
    const passing = kept.findIndex((toast, index) => toast.tone !== "error" && index < kept.length - 1);
    kept.splice(Math.max(0, passing), 1);
  }
  return kept;
}

/** Messages for one window. Errors stay until closed; everything else leaves by itself. */
export function useToasts(isHidden: () => boolean) {
  const [toasts, setToasts] = useState<Toast[]>([]);
  const nextId = useRef(0);
  const timers = useRef(new Map<number, number>());
  const hidden = useRef(isHidden);
  hidden.current = isHidden;

  const dismiss = useCallback((id: number) => {
    window.clearTimeout(timers.current.get(id));
    timers.current.delete(id);
    setToasts(current => current.filter(toast => toast.id !== id));
  }, []);

  const clear = useCallback(() => {
    for (const timer of timers.current.values()) window.clearTimeout(timer);
    timers.current.clear();
    setToasts([]);
  }, []);

  useEffect(() => () => {
    for (const timer of timers.current.values()) window.clearTimeout(timer);
  }, []);

  const notify = useCallback<Notify>((title, detail, options) => {
    if (hidden.current()) return;
    const id = nextId.current += 1;
    const tone = options?.tone ?? (isFailureTitle(title) ? "error" : "em");
    const toast: Toast = { id, title, detail, tone, arrival: options?.arrival, actionLabel: options?.actionLabel, onAction: options?.onAction };
    if (tone === "error" && detail) {
      const described = describeError(detail);
      toast.detail = described.message;
      if (!toast.onAction && described.message !== described.raw) {
        toast.actionLabel = "Copy details";
        toast.onAction = () => { void api.copyValue(described.raw).catch(() => {}); };
      }
    }
    setToasts(current => trimToasts([...current, toast]));
    if (tone !== "error") timers.current.set(id, window.setTimeout(() => dismiss(id), toast.onAction ? 6500 : 3400));
  }, [dismiss]);

  return { toasts, notify, dismiss, clear };
}

export function ToastHost({ toasts, onDismiss }: { toasts: readonly Toast[]; onDismiss: (id: number) => void }) {
  return (
    <div className="toast-host">
      {toasts.map(toast => (
        <div
          key={toast.id}
          role={toast.tone === "error" ? "alert" : "status"}
          className={`toast-pill ${toast.tone === "error" ? "rose is-error" : toast.tone === "amb" ? "amb" : toast.tone === "cyan" ? "cyan" : ""}`}
        >
          {toast.tone === "error" ? <AlertTriangleIcon size={13} color="var(--sig-rose)" aria-hidden="true" /> :
            toast.tone === "cyan" ? <TeamDiamondMark size={9} /> :
            toast.tone === "amb" ? <ClockIcon size={12} color="var(--sig-amber)" aria-hidden="true" /> :
            <CheckIcon size={12} color="var(--sig-em)" aria-hidden="true" />}
          <span className="toast-copy" title={toast.detail}>
            <strong>{toast.title}</strong>
            {toast.detail ? ` · ${toast.detail}` : ""}
          </span>
          {toast.actionLabel && toast.onAction && (
            <button type="button" className="btn xs em" onClick={() => { toast.onAction?.(); onDismiss(toast.id); }}>
              {toast.actionLabel}
            </button>
          )}
          <button type="button" className="toast-close" aria-label="Dismiss" onClick={() => onDismiss(toast.id)}>
            <CloseIcon size={12} aria-hidden="true" />
          </button>
        </div>
      ))}
    </div>
  );
}
