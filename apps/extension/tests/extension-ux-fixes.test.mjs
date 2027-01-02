import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const extRoot = join(new URL("../", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1"));
const read = (rel) => readFileSync(join(extRoot, rel), "utf8");

describe("PRO-239 Browser Extension UX regressions", () => {
  test("[#7] Extension desktop setup guide names Settings -> Devices and transfers -> Browser extension -> Connect browsers", () => {
    const optionsHtml = read("options.html");
    assert.match(optionsHtml, /Settings → Devices and transfers/);
    assert.match(optionsHtml, /Browser extension/);
    assert.match(optionsHtml, /Connect browsers/);
    assert.doesNotMatch(optionsHtml, /Place it beside the desktop app or on your PATH/);
  });

  test("[#8] Extension Space shortcut uses Ctrl+` (never hijacking macOS Cmd+`)", () => {
    const popupJs = read("popup.js");
    assert.match(popupJs, /e\.ctrlKey && !e\.metaKey && !e\.altKey && \(e\.key === "`" \|\| e\.code === "Backquote"\)/);
    assert.doesNotMatch(popupJs, /if \(mod && e\.key === "`"\)/);
  });

  test("[#19] Extension propagates desktop spaces_enabled and explains why desktop clips cannot be managed in popup", () => {
    const bgJs = read("background.js");
    const popupJs = read("popup.js");
    const ipcRs = readFileSync(join(extRoot, "../../crates/unisync-cli/src/ipc.rs"), "utf8");

    assert.match(ipcRs, /"spaces_enabled": engine\.spaces_enabled\(\)/);
    assert.match(bgJs, /desktopSpacesEnabled/);
    assert.match(bgJs, /reply\.data\?\.status\?\.spaces_enabled/);
    assert.match(popupJs, /function spacesVisible\(\)/);
    assert.match(popupJs, /bar\.hidden = !showSpaces/);
    assert.match(popupJs, /Manage pin, Space, and delete in UniSync Desktop/);
    assert.match(popupJs, /Manage desktop clips in UniSync Desktop/);
  });

  test("[#21] No 'Clip removed' or 'OTP' jargon in user-facing Extension copy", () => {
    const popupJs = read("popup.js");
    const optionsJs = read("options.js");
    assert.doesNotMatch(popupJs, /Clip removed/);
    assert.doesNotMatch(popupJs, /not an OTP/);
    assert.doesNotMatch(optionsJs, /Could not load OTP settings/);
    assert.match(popupJs, /Deleted · /);
    assert.match(popupJs, /Marked as not a code/);
    assert.match(optionsJs, /Could not load verification code settings/);
  });

  test("[PRO-234] Capture button displays target Space badge beside Capture", () => {
    const popupHtml = read("popup.html");
    const popupJs = read("popup.js");
    assert.match(popupHtml, /id="capture-space-badge"/);
    assert.match(popupJs, /Capture clipboard to \$\{targetSpaceLabel\}/);
    assert.match(popupJs, /captureBadge\.textContent = targetSpaceLabel/);
  });
});
