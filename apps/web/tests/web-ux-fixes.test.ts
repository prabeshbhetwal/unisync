import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const webSrc = join(new URL("../src", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1"));
const read = (rel: string) => readFileSync(join(webSrc, rel), "utf8");

describe("PRO-239 Web UX regressions", () => {
  test("[#8] Space switching uses Ctrl+` instead of macOS Cmd+` and footer hint matches", () => {
    const app = read("App.tsx");
    expect(app).toContain('e.ctrlKey && !e.metaKey && !e.altKey && (e.key === "`" || e.code === "Backquote")');
    expect(app).toContain('IS_MAC ? "⌃`" : "Ctrl+`"');
    expect(app).not.toContain("{MOD_GLYPH}` Space");
  });

  test("[#11] Codes filter chip is hidden when there are no codes", () => {
    const app = read("App.tsx");
    expect(app).toContain('id !== "codes" || filterCounts.codes > 0 || filter === "codes"');
  });

  test("[#14] Receipt button has >=24px fine and >=44px coarse hit target with 12px visual dot", () => {
    const badge = read("components/ReceiptBadge.tsx");
    const css = read("styles.css");
    expect(badge).toContain("tick-circle tick-hit");
    expect(badge).toContain("tick-circle tick-visual");
    expect(css).toContain(".app button.tick-circle.tick-hit");
    expect(css).toContain("min-width: 24px;");
    expect(css).toContain("min-width: 44px;");
    expect(css).toContain("min-height: 44px;");
  });

  test("[#15] Inline preview and Inspector share the same verification code action set", () => {
    const inlineRow = read("components/InlineClipRow.tsx");
    const inspector = read("components/Inspector.tsx");
    const app = read("App.tsx");
    expect(app).toContain("copyAndBurnOtp={copyAndBurnOtp}");
    for (const label of ["Copy and delete", "Copy only", "Not a code"]) {
      expect(inlineRow).toContain(label);
      expect(inspector).toContain(label);
    }
    expect(inspector).not.toContain('"Copy code"');
  });

  test("[#16] Relay setup link has Show/Hide toggle, Copy setup link stays available, and browser-only scope is stated", () => {
    const relayPanel = read("components/RelayPanel.tsx");
    const app = read("App.tsx");
    expect(relayPanel).toContain('showJoinLink ? "text" : "password"');
    expect(relayPanel).toContain('showJoinLink ? "Hide setup link" : "Show setup link"');
    expect(relayPanel).toContain("secret: setup.secret.trim()");
    expect(relayPanel).toContain("tag: s.tag");
    expect(relayPanel).toContain("Browser-only sync");
    expect(app).toContain("desktop\n          and phone apps don&apos;t sync with this web page yet");
  });

  test("[#21] No 'Clip removed' or 'OTP' jargon in user-facing Web copy", () => {
    const app = read("App.tsx");
    expect(app).not.toContain("Clip removed");
    expect(app).not.toContain("not an OTP");
    expect(app).toContain("Deleted ·");
    expect(app).toContain("Marked as not a code");
  });

  test("[#23] Duplicate desktop Relay icon is removed, subpages show Back to Clips, and Settings has confirmed Delete saved clips", () => {
    const app = read("App.tsx");
    expect(app).toContain('.filter(({ id }) => id !== "relay")');
    expect(app).toContain("Back to Clips");
    expect(app).toContain("Delete saved clips");
    expect(app).toContain("Delete all clips saved in this browser?");
    expect(app).toContain("welcome || confirmRemove || confirmClearAll || drawerOpen");
  });

  test("[PRO-234] Capture button displays the target Space beside Capture", () => {
    const app = read("App.tsx");
    expect(app).toContain("Capture clipboard to ${spaceLabels[captureSpace]}");
    expect(app).toContain("capture-space-tag");
    expect(app).toContain("{spaceLabels[captureSpace]}");
  });
});
