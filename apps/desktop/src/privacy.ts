import { useEffect, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

const EVENT = "unisync://content-hidden";
const STORAGE_KEY = "unisync.content-hidden";

// Browser previews have no Tauri runtime. Only store the visibility flag.
function browserHidden() {
  try {
    return typeof window !== "undefined" && window.localStorage.getItem(STORAGE_KEY) === "1";
  } catch {
    return true;
  }
}

/** One session-wide display setting, independent of capture, sync and notifications. */
export function useContentPrivacy() {
  const [hidden, setHidden] = useState<boolean | null>(() => isTauri() ? null : browserHidden());
  const [saving, setSaving] = useState(false);
  const [failed, setFailed] = useState<"read" | "hide" | "show" | null>(null);
  const [readAttempt, setReadAttempt] = useState(0);

  useEffect(() => {
    if (!isTauri()) {
      const refresh = (event: StorageEvent) => {
        if (event.key === STORAGE_KEY) setHidden(browserHidden());
      };
      window.addEventListener("storage", refresh);
      return () => window.removeEventListener("storage", refresh);
    }

    // Subscribe before reading. A late startup response must never undo a hide event.
    let disposed = false;
    let receivedEvent = false;
    const subscription = listen<boolean>(EVENT, ({ payload }) => {
      if (disposed) return;
      receivedEvent = true;
      setFailed(null);
      setHidden(payload);
    });
    void subscription.then(() => invoke<boolean>("get_content_hidden")).then(value => {
      if (!disposed && !receivedEvent) setHidden(value);
    }).catch(() => {
      if (!disposed && !receivedEvent) setFailed("read");
    });
    return () => {
      disposed = true;
      void subscription.then(stop => stop(), () => {});
    };
  }, [readAttempt]);

  async function change(next: boolean) {
    if (saving) return;
    setSaving(true);
    setFailed(null);
    if (next) setHidden(true);
    try {
      if (isTauri()) {
        await invoke("set_content_hidden", { hidden: next });
      } else {
        window.localStorage.setItem(STORAGE_KEY, next ? "1" : "0");
      }
      setHidden(next);
    } catch {
      setFailed(next ? "hide" : "show");
    } finally {
      setSaving(false);
    }
  }

  function retry() {
    if (saving || !failed) return;
    if (failed === "read") {
      setFailed(null);
      setReadAttempt(n => n + 1);
    } else {
      void change(failed === "hide");
    }
  }

  // Cold WebViews must not paint even a single frame before the initial read.
  return { hidden: hidden !== false, loading: hidden === null && !failed, saving, failed, retry, change };
}
