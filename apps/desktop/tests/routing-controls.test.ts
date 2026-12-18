import { expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { canSubmitSpaceRoutingRule, SettingsModal, type SettingsModalProps } from "../src/SettingsModal";

test("routing rules require a nonempty pattern and prevent duplicate submission", () => {
  expect(canSubmitSpaceRoutingRule("  ")).toBe(false);
  expect(canSubmitSpaceRoutingRule("example.org", true)).toBe(false);
  expect(canSubmitSpaceRoutingRule("example.org")).toBe(true);
});

test("routing fields are named and Add uses the full-height style", () => {
  const html = renderToStaticMarkup(createElement(SettingsModal, {
    open: true,
    initialTab: "spaces",
    status: { platform: "windows", peers: [] },
    spacesState: { enabled: true, device_roles: {}, routing_rules: [] },
    transfers: [],
  } as SettingsModalProps));
  const fields: string[] = [];
  new HTMLRewriter().on(".routing-controls-form [aria-label]", {
    element(el) { fields.push(el.getAttribute("aria-label")!); },
  }).transform(html);
  expect(fields).toEqual(["Routing match type", "Routing match pattern", "Target space"]);
  expect(html).toMatch(/<button type="submit" class="btn" disabled=""/);
});
