import { expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { defaults } from "../src/appearance";
import { SettingsModal, type SettingsModalProps } from "../src/SettingsModal";

test("the retention form groups both fields with Save and keeps Clear Unpinned separate", () => {
  const html = renderToStaticMarkup(createElement(SettingsModal, {
    open: true,
    appearance: defaults,
    status: { platform: "windows", peers: [], media_ttl_days: 14, max_storage_mb: 4096 },
    transfers: [],
  } as SettingsModalProps));
  function matches(selector: string) {
    let count = 0;
    new HTMLRewriter().on(`.retention-card ${selector}`, {
      element() { count++; },
    }).transform(html);
    return count;
  }

  expect(matches('form input[type="number"][min="1"][max="365"][value="14"]')).toBe(1);
  expect(matches('form input[type="number"][min="128"][max="102400"][value="4096"]')).toBe(1);
  expect(matches('form button.btn[type="submit"]:not(.sm)')).toBe(1);
  expect(matches('> .setting-row button.btn.rose[type="button"]:not(.sm)')).toBe(1);
  expect(html).toContain("undo this for 60 seconds");
});

test("retention buttons use the same height as settings inputs", async () => {
  const css = await Bun.file(new URL("../src/styles.css", import.meta.url)).text();
  const inputHeight = css.match(/\.settings-content input:not[^{]+\{[^}]*?\bheight:\s*([^;]+);/)?.[1];
  const buttonHeight = css.match(/\.retention-card \.btn\s*\{[^}]*?\bheight:\s*([^;]+);/)?.[1];
  expect(inputHeight).toBeDefined();
  expect(buttonHeight).toBe(inputHeight);
});
