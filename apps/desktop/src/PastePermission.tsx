import { useCallback, useEffect, useState } from "react";
import { api } from "./api";

/** On a Mac without the permission, choosing a clip only copies it. This says so and opens the way to change it. */
export function PastePermissionButton({ onProblem }: { onProblem: (error: unknown) => void }) {
  return (
    <button
      type="button"
      className="foot-link"
      title="Clips are only copied until macOS lets UniSync paste. Turn UniSync on under Privacy & Security, Accessibility."
      onClick={() => void api.requestPastePermission().catch(onProblem)}
    >
      <span className="dot amb" aria-hidden="true" />
      Copies only. Turn on pasting
    </button>
  );
}

/** Explicit macOS Accessibility permission row for Settings and Onboarding. */
export function PastePermissionRow({
  platform,
  initialGranted,
  onProblem,
}: {
  platform: string;
  initialGranted?: boolean;
  onProblem?: (error: unknown) => void;
}) {
  const isMac = platform === "macos";
  const [granted, setGranted] = useState<boolean>(initialGranted ?? true);
  const [requesting, setRequesting] = useState(false);

  useEffect(() => {
    if (typeof initialGranted === "boolean") setGranted(initialGranted);
  }, [initialGranted]);

  const refresh = useCallback(async () => {
    if (!isMac) return;
    try {
      const allowed = await api.checkPastePermission();
      if (typeof allowed === "boolean") setGranted(allowed);
    } catch {
      // Keep last known state if the status probe is unavailable.
    }
  }, [isMac]);

  useEffect(() => {
    if (!isMac) return;
    void refresh();
    const onFocus = () => void refresh();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [isMac, refresh]);

  if (!isMac) return null;

  async function request() {
    setRequesting(true);
    try {
      const allowed = await api.requestPastePermission();
      if (typeof allowed === "boolean") setGranted(allowed);
    } catch (error) {
      onProblem?.(error);
    } finally {
      setRequesting(false);
    }
  }

  return (
    <div className="setting-row" data-testid="macos-paste-permission">
      <span className="setting-label">
        <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
          <span className={`dot ${granted ? "em" : "amb"}`} aria-hidden="true" />
          {granted ? "Automatic paste is allowed" : "Allow automatic paste on Mac"}
        </span>
        <small>
          {granted
            ? "Quick Shelf and Copied Stack can paste straight into the active app."
            : "macOS needs Accessibility permission to paste into other apps. Without it, UniSync copies the clip so you can press ⌘V."}
        </small>
      </span>
      {granted ? (
        <span className="tag" style={{ flexShrink: 0 }}>Allowed</span>
      ) : (
        <button
          type="button"
          className="btn sm"
          disabled={requesting}
          onClick={() => void request()}
        >
          {requesting ? "Opening…" : "Turn on pasting"}
        </button>
      )}
    </div>
  );
}
