import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { captureDisplaySpace, inferBrowserSpace } from "../clipboard.js";

const extRoot = fileURLToPath(new URL("../", import.meta.url));
const read = (rel) => readFileSync(join(extRoot, rel), "utf8");

describe("PRO-239 Browser Extension UX regressions", () => {
  test("the setup guide gives the connection path on current and older desktop builds", () => {
    const optionsHtml = read("options.html");
    assert.match(optionsHtml, /Settings → Devices and transfers/);
    assert.match(optionsHtml, /Settings → Verification codes → Browser extension/);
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

    assert.match(ipcRs, /"spaces_enabled": spaces\.enabled/);
    assert.match(bgJs, /desktopSpacesEnabled/);
    assert.match(bgJs, /status\?\.spaces_enabled/);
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

  test("capture previews use Work Safe and leave desktop automatic routing to Desktop", () => {
    const explicit = { explicitSpace: "personal", inferredSpace: "personal" };
    assert.equal(captureDisplaySpace({ ...explicit, linked: true, desktopWorkSafe: true }), "work");
    assert.equal(captureDisplaySpace({ ...explicit, linked: true, desktopWorkSafe: false }), "personal");
    assert.equal(captureDisplaySpace({ ...explicit, linked: true, desktopWorkSafe: null }), "auto");
    const inferredSpace = inferBrowserSpace({ browserProfileHint: "Work Profile" });
    assert.equal(captureDisplaySpace({ linked: true, desktopWorkSafe: false, inferredSpace }), "auto");
    assert.equal(captureDisplaySpace({ linked: false, inferredSpace }), "work");
  });
});
