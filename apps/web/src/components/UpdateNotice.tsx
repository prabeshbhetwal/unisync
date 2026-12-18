import { useEffect, useState } from "react";
import { version } from "../../package.json";

const dismissalKey = "unisync.web.dismissedVersion";

export function newerDeployment(candidate: unknown, dismissed: string | null): candidate is string {
  if (typeof candidate !== "string" || !/^\d+\.\d+\.\d+$/.test(candidate) || candidate === dismissed) {
    return false;
  }
  const installed = version.split(".").map(Number);
  for (const [index, value] of candidate.split(".").map(Number).entries()) {
    if (value !== installed[index]) return value > installed[index];
  }
  return false;
}

export function UpdateNotice() {
  const [available, setAvailable] = useState<string | null>(null);
  useEffect(() => {
    if (!import.meta.env.PROD || !/^https?:$/.test(location.protocol)) return;
    const controller = new AbortController();
    const check = async () => {
      try {
        // Only offer a refresh when this host actually serves the newer build.
        const response = await fetch("./version.json", {
          cache: "no-store", mode: "same-origin", signal: controller.signal,
        });
        if (!response.ok) return;
        const latest = (await response.json()).version;
        setAvailable(newerDeployment(latest, localStorage.getItem(dismissalKey)) ? latest : null);
      } catch { /* Offline and older deployments remain usable. */ }
    };
    void check();
    const timer = window.setInterval(check, 60 * 60 * 1000);
    return () => { controller.abort(); window.clearInterval(timer); };
  }, []);
  if (!available) return null;
  return (
    <div role="status">
      <span>UniSync Web v{available} available</span>
      <button type="button" className="btn xs" onClick={() => location.reload()}>Reload</button>
      <button type="button" className="btn xs" onClick={() => {
        setAvailable(null);
        try { localStorage.setItem(dismissalKey, available); } catch { /* Storage unavailable. */ }
      }}>Not now</button>
    </div>
  );
}
