import { EyeIcon, EyeOffIcon } from "./icons";

export function privacyShortcutLabel(isMac: boolean) {
  return isMac ? "⌘⇧H" : "Ctrl+Shift+H";
}

export function isPrivacyShortcut(
  event: Pick<KeyboardEvent,
    "key" | "metaKey" | "ctrlKey" | "shiftKey" | "altKey" | "isComposing" | "repeat" | "defaultPrevented"
  >,
  isMac: boolean,
) {
  if (event.defaultPrevented || event.isComposing || event.repeat) return false;
  const modifier = isMac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  return modifier && event.shiftKey && !event.altKey && event.key.toLowerCase() === "h";
}

interface PrivacyToggleProps {
  hidden: boolean;
  isMac: boolean;
  onToggle: () => void;
  className?: string;
}

export function PrivacyToggle({ hidden, isMac, onToggle, className }: PrivacyToggleProps) {
  const action = hidden ? "Show content" : "Hide content";
  const state = `Clipboard history and Team previews are ${hidden ? "hidden" : "visible"} in this window.`;
  const Icon = hidden ? EyeIcon : EyeOffIcon;
  return (
    <button
      type="button"
      className={className ?? (hidden ? "btn sm amb" : "btn sm")}
      aria-label={action}
      aria-description={state}
      aria-keyshortcuts={isMac ? "Meta+Shift+H" : "Control+Shift+H"}
      title={`${action} (${privacyShortcutLabel(isMac)}). ${state} Capture and sync settings stay the same.`}
      onClick={onToggle}
      onKeyDown={event => {
        // Leave activation to the button, bypassing the clip list's Enter and Space shortcuts.
        if (event.key === "Enter" || event.key === " ") {
          event.stopPropagation();
          if (event.repeat) event.preventDefault();
        }
      }}
    >
      <Icon size={13} aria-hidden="true" />
      {action}
    </button>
  );
}
