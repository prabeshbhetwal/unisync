import { useEffect, useRef, useState } from "react";
import { ChevronDownIcon, DownloadIcon, EyeOffIcon, MaximizeIcon, MoreHorizontalIcon } from "./icons";
import type { StatusDto } from "./types";
import "./UpgradeGuide.css";

type Tip = {
  id: string;
  changedIn: string;
  title: string;
  instruction: string;
  Icon: typeof DownloadIcon;
};

// Keep one current instruction per feature. Update changedIn only when its use
// changes. Skipping releases then always yields the latest instructions.
export const desktopTips: readonly Tip[] = [
  {
    id: "clip-menu",
    changedIn: "0.9.0",
    title: "Right-click for clip actions",
    instruction: "Right-click a clip in history or select several first to act on them together.",
    Icon: MoreHorizontalIcon,
  },
  {
    id: "attachment-limit",
    changedIn: "0.9.0",
    title: "Choose an automatic download limit",
    instruction: "In Settings → Sync & Privacy, choose text and attachments. Turn on the size limit to set a maximum, or turn it off for unlimited downloads.",
    Icon: DownloadIcon,
  },
  {
    id: "history-scroll",
    changedIn: "0.9.0",
    title: "Scroll back through history",
    instruction: "Keep scrolling to load older clips automatically, even in search results.",
    Icon: ChevronDownIcon,
  },
  {
    id: "image-viewer",
    changedIn: "0.9.0",
    title: "Copy part of an image",
    instruction: "Open Full Size, zoom in and select an area to copy the image crop or extract just its text with OCR.",
    Icon: MaximizeIcon,
  },
  {
    id: "privacy-label",
    changedIn: "0.9.0",
    title: "Hide clipboard content",
    instruction: "Choose Hide content at the bottom right before sharing your screen. Use Show content to see your clips again.",
    Icon: EyeOffIcon,
  },
];

const release = /^\d+\.\d+\.\d+$/;
const { compare } = new Intl.Collator("en", { numeric: true });

type Install = Pick<StatusDto, "app_version" | "device_id" | "setup_completed">;

export function takeUpgradeTips(
  { app_version: installed, device_id, setup_completed }: Install,
  storage: Pick<Storage, "getItem" | "setItem">,
  tips = desktopTips,
): readonly Tip[] {
  if (!release.test(installed)) return [];
  const key = `unisync.upgradeGuide.${device_id}`;
  // 0.8.0 and earlier only recorded whether setup was complete.
  const seen = storage.getItem(key) ?? "0.8.0";
  if (release.test(seen) && compare(installed, seen) <= 0) return [];
  storage.setItem(key, installed);
  if (!setup_completed || !release.test(seen)) return [];
  return tips.filter(({ changedIn }) => compare(seen, changedIn) < 0 && compare(changedIn, installed) <= 0);
}

export function useUpgradeGuide(status: StatusDto | undefined, blocked = false) {
  const [tips, setTips] = useState<readonly Tip[]>([]);
  const installed = status?.app_version;
  const device = status?.device_id;
  const ready = status?.setup_completed;
  const pairing = status?.nearby_pairing?.incoming;

  useEffect(() => {
    if (!installed || !device || ready === undefined || (ready && (blocked || pairing))) return;
    const install = { app_version: installed, device_id: device, setup_completed: ready };
    function present() {
      // The main window can start hidden in the tray. Only consume tips on
      // foreground presentation. First-run setup always seeds its baseline.
      if (ready && (document.hidden || !document.hasFocus())) return;
      stop();
      try {
        const pending = takeUpgradeTips(install, window.localStorage);
        if (pending.length) setTips(pending);
      } catch {
        // If storage is disabled, leave setup and the clipboard usable.
      }
    }
    function stop() {
      window.removeEventListener("focus", present);
      document.removeEventListener("visibilitychange", present);
    }
    window.addEventListener("focus", present);
    document.addEventListener("visibilitychange", present);
    present();
    return stop;
  }, [installed, device, ready, pairing, blocked]);

  return ready && !blocked && !pairing && tips.length > 0
    ? <UpgradeDialog tips={tips} onDismiss={() => setTips([])} />
    : null;
}

export function UpgradeDialog({ tips, onDismiss }: { tips: readonly Tip[]; onDismiss: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const element = dialog.current!;
    element.showModal();
    return () => element.close();
  }, []);

  return (
    <dialog ref={dialog} className="modal-glass upgrade-guide" aria-labelledby="upgrade-title"
      onCancel={onDismiss} onKeyDown={event => event.stopPropagation()}>
      <h2 id="upgrade-title">What’s new in UniSync</h2>
      <ul tabIndex={0} aria-label="Changes since your last version">
        {tips.map(({ id, Icon, title, instruction }) => (
          <li key={id}>
            <Icon size={18} aria-hidden="true" />
            <div><strong>{title}</strong><p>{instruction}</p></div>
          </li>
        ))}
      </ul>
      <button className="btn pri" type="button" onClick={onDismiss}>Done</button>
    </dialog>
  );
}
