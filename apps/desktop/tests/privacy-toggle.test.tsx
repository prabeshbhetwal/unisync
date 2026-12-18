import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { isPrivacyShortcut, PrivacyToggle } from "../src/PrivacyToggle";

describe("Main window privacy control", () => {
  for (const [hidden, action, state] of [
    [false, "Hide content", "visible"],
    [true, "Show content", "hidden"],
  ] as const) {
    test(`offers ${action} when content is ${state}`, () => {
      for (const [isMac, label, keys] of [
        [false, "Ctrl+Shift+H", "Control+Shift+H"],
        [true, "⌘⇧H", "Meta+Shift+H"],
      ] as const) {
        const html = renderToStaticMarkup(
          <PrivacyToggle hidden={hidden} isMac={isMac} onToggle={() => {}} />,
        );
        expect(html).toContain(`>${action}</button>`);
        expect(html).toContain(`aria-label="${action}"`);
        expect(html).toContain(`aria-description="Clipboard content is ${state} in UniSync windows."`);
        if (hidden) {
          expect(html).not.toContain("aria-keyshortcuts");
          expect(html).toContain('title="Show content.');
        } else {
          expect(html).toContain(`aria-keyshortcuts="${keys}"`);
          expect(html).toContain(`title="Hide content (${label}).`);
        }
        expect(html).toContain("Capture and sync settings stay the same.");
      }
    });
  }

  const ctrlShiftH = {
    key: "H", ctrlKey: true, metaKey: false, shiftKey: true, altKey: false,
    repeat: false, isComposing: false, defaultPrevented: false,
  };

  test("uses only the advertised platform shortcut", () => {
    const cmdShiftH = { ...ctrlShiftH, key: "h", ctrlKey: false, metaKey: true };
    expect(isPrivacyShortcut(ctrlShiftH, false)).toBe(true);
    expect(isPrivacyShortcut(cmdShiftH, true)).toBe(true);
    expect(isPrivacyShortcut(ctrlShiftH, true)).toBe(false);
    expect(isPrivacyShortcut(cmdShiftH, false)).toBe(false);
  });

  test("ignores held keys, composition, handled events and other shortcuts", () => {
    for (const change of [
      { repeat: true }, { isComposing: true }, { defaultPrevented: true },
      { key: "I" }, { ctrlKey: false }, { shiftKey: false }, { altKey: true }, { metaKey: true },
    ]) {
      expect(isPrivacyShortcut({ ...ctrlShiftH, ...change }, false)).toBe(false);
    }
  });
});
