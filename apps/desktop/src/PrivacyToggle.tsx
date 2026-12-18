import { useEffect, useRef, type Ref } from "react";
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
  buttonRef?: Ref<HTMLButtonElement>;
  disabled?: boolean;
  className?: string;
}

export function PrivacyToggle({ hidden, isMac, onToggle, className, buttonRef, disabled }: PrivacyToggleProps) {
  const action = hidden ? "Show content" : "Hide content";
  const state = `Clipboard content is ${hidden ? "hidden" : "visible"} in UniSync windows.`;
  const shortcut = hidden ? "" : ` (${privacyShortcutLabel(isMac)})`;
  const Icon = hidden ? EyeIcon : EyeOffIcon;
  return (
    <button
      ref={buttonRef}
      disabled={disabled}
      type="button"
      className={className ?? (hidden ? "btn sm amb" : "btn sm")}
      aria-label={action}
      aria-description={state}
      aria-keyshortcuts={hidden ? undefined : isMac ? "Meta+Shift+H" : "Control+Shift+H"}
      title={`${action}${shortcut}. ${state} Capture and sync settings stay the same.`}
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

export function HiddenOverlay({ onDismiss }: { onDismiss: () => void }) {
  const message = useRef<HTMLDivElement>(null);
  useEffect(() => {
    message.current?.focus();
  }, []);
  useEffect(() => {
    const close = (event: KeyboardEvent) => {
      if (event.key === "Escape") onDismiss();
    };
    window.addEventListener("keydown", close);
    return () => window.removeEventListener("keydown", close);
  }, [onDismiss]);

  return (
    <section className="veil-card">
      <div tabIndex={-1} ref={message} role="status">Content hidden. Choose Show content in the main window.</div>
      <button type="button" className="btn sm" onClick={onDismiss}>Close</button>
    </section>
  );
}
