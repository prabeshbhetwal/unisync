import { useEffect, useRef, useState } from "react";
import { ChevronDownIcon, DownloadIcon, EyeOffIcon, ImageIcon, MaximizeIcon, MoreHorizontalIcon, SparklesIcon, KeyboardIcon } from "./icons";
import type { StatusDto } from "./types";
import { version } from "../package.json";
import changelog from "../../../CHANGELOG.md?raw";
import "./UpgradeGuide.css";

type Tip = {
  id: string;
  changedIn: string;
  title: string;
  instruction: string;
  Icon: typeof DownloadIcon;
};

// The release checklist already requires this section, including for patch releases.
const notes = changelog.split(/^## /m).find(section => section.startsWith(`[${version}]`));
const summary = notes?.split(/\r?\n/).slice(1).find(line => line.trim() && !line.startsWith("#"));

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
    instruction: "In Settings, open Clipboard and privacy and choose Everything. Turn on Limit the size to set a maximum.",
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
    instruction: "Open an image at full size, zoom in and select an area. Copy that part, or only the text in it.",
    Icon: MaximizeIcon,
  },
  {
    id: "privacy-label",
    changedIn: "0.9.0",
    title: "Hide clipboard content",
    instruction: "Choose Hide content at the bottom right before sharing your screen. Use Show content to see your clips again.",
    Icon: EyeOffIcon,
  },
  {
    id: "shortcuts",
    changedIn: "0.14.1",
    title: "Check your shortcuts",
    instruction: "Open Settings → Shortcuts to review your keys. On Mac, you can also allow UniSync to paste for you.",
    Icon: KeyboardIcon,
  },
  {
    id: "shared-images",
    changedIn: "0.15.0",
    title: "Open a photo from a group of files",
    instruction: "Select the clip and click a thumbnail. Choose Fit to see the whole photo or 100% to inspect the original pixels.",
    Icon: ImageIcon,
  },
  {
    id: "android-screenshots",
    changedIn: "0.15.0",
    title: "Receive Android screenshots",
    instruction: "On your phone, open Settings → Clipboard & sync rules. Turn on Add new screenshots to Clips and Share screenshots with paired devices.",
    Icon: MaximizeIcon,
  },
  {
    id: "release",
    changedIn: version,
    title: `UniSync ${version}`,
    instruction: summary?.replace(/^- |\*\*|`/g, "") || "Your update is installed. Check your preferences in Settings.",
    Icon: SparklesIcon,
  },
];

const release = /^\d+\.\d+\.\d+$/;
const { compare } = new Intl.Collator("en", { numeric: true });

type Install = Pick<StatusDto, "app_version" | "device_id" | "setup_completed">;

export function prepareUpgradeGuide(
  { app_version: installed, device_id, setup_completed }: Install,
  storage: Pick<Storage, "getItem" | "setItem">,
  tips = desktopTips,
) {
  if (!release.test(installed)) return null;
  const key = `unisync.upgradeGuide.${device_id}`;
  // 0.8.0 and earlier only recorded whether setup was complete.
  const seen = storage.getItem(key) ?? "0.8.0";
  if (release.test(seen) && compare(installed, seen) <= 0) return null;
  const pending = setup_completed && release.test(seen)
    ? tips.filter(({ changedIn }) => compare(seen, changedIn) < 0 && compare(changedIn, installed) <= 0)
    : [];
  function markSeen() {
    try {
      storage.setItem(key, installed);
    } catch {
      // Read-only storage must not prevent dismissal.
    }
  }
  if (!pending.length) {
    markSeen();
    return null;
  }
  pending.sort((a, b) => Number(b.id === "release") - Number(a.id === "release"));
  return { device_id, installed, tips: pending, markSeen };
}

export function useUpgradeGuide(status: StatusDto | undefined, blocked = false) {
  const [guide, setGuide] = useState<ReturnType<typeof prepareUpgradeGuide>>(null);
  const installed = status?.app_version;
  const device = status?.device_id;
  const ready = status?.setup_completed;
  const pairing = Boolean(status?.nearby_pairing);

  useEffect(() => {
    if (!installed || !device || ready === undefined || (ready && (blocked || pairing))) return;
    const install = { app_version: installed, device_id: device, setup_completed: ready };
    function present() {
      // The main window can start hidden in the tray. Only consume tips on
      // foreground presentation. First-run setup always seeds its baseline.
      if (ready && (document.hidden || !document.hasFocus())) return;
      stop();
      try {
        const pending = prepareUpgradeGuide(install, window.localStorage);
        if (pending) setGuide(pending);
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

  return ready && !blocked && !pairing && guide && guide.device_id === device && guide.installed === installed
    ? <UpgradeDialog tips={guide.tips} onPresented={guide.markSeen} onDismiss={() => setGuide(null)} />
    : null;
}

export function UpgradeDialog({ tips, onPresented, onDismiss }: {
  tips: readonly Tip[];
  onPresented?: () => void;
  onDismiss: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const element = dialog.current!;
    element.showModal();
    onPresented?.();
    return () => element.close();
  }, [onPresented]);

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
