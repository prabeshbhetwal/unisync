import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { api } from "./api";
import type { OtpConfigDto } from "./types";

/** How long one code stays readable after someone asks to see it. */
export const OTP_REVEAL_MS = 10_000;

export interface OtpMasking {
  /** The saved settings, or null until they are known. */
  config: OtpConfigDto | null;
  isMasked: (itemId: string) => boolean;
  /** Shows a hidden code for ten seconds, or hides a visible one. */
  toggle: (itemId: string) => void;
}

/**
 * One rule for hiding verification codes in every window. Codes stay hidden until the setting has
 * been read, so a slow or failed read never shows one that should be masked.
 */
export function useOtpMasking(enabled = true): OtpMasking {
  const [config, setConfig] = useState<OtpConfigDto | null>(null);
  const [override, setOverride] = useState<{ itemId: string; masked: boolean } | null>(null);
  const timer = useRef<number | undefined>(undefined);
  const live = useRef(false);

  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    const changes = api.onOtpConfigChanged(next => {
      live.current = true;
      if (!disposed) setConfig(next);
    });
    void changes.catch(() => {});
    void api.getOtpConfig().then(next => { if (!disposed && !live.current) setConfig(next); }, () => {});
    return () => {
      disposed = true;
      void changes.then(stop => stop(), () => {});
    };
  }, [enabled]);

  useEffect(() => () => window.clearTimeout(timer.current), []);

  const maskByDefault = config?.mask_by_default ?? true;
  // A change of the setting wins over codes shown or hidden before it.
  useLayoutEffect(() => {
    window.clearTimeout(timer.current);
    setOverride(null);
  }, [maskByDefault]);
  const isMasked = useCallback(
    (itemId: string) => override !== null && override.itemId === itemId ? override.masked : maskByDefault,
    [override, maskByDefault],
  );
  const toggle = useCallback((itemId: string) => {
    window.clearTimeout(timer.current);
    const next = !isMasked(itemId);
    setOverride({ itemId, masked: next });
    if (!next && maskByDefault) timer.current = window.setTimeout(() => setOverride(null), OTP_REVEAL_MS);
  }, [isMasked, maskByDefault]);

  return { config, isMasked, toggle };
}
