import { expect, test } from "bun:test";
import type { ComponentProps } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import App from "../src/App";
import { Brand } from "../src/brand";
import { ErrorBoundary } from "../src/ErrorBoundary";
import { SettingsModal } from "../src/SettingsModal";

// Compare the rendered icon element, excluding any React image preload links.
function expectBrand(html: string, size: number) {
  const tag = renderToStaticMarkup(<Brand size={size} />).match(/<(?:img|svg)\b[^>]*>/)?.[0];
  expect(tag).toBeDefined();
  expect(html).toContain(tag!);
}

test("startup shows the desktop brand before the engine responds", () => {
  expectBrand(renderToStaticMarkup(<App />), 48);
});

test("error recovery keeps the desktop brand when the main UI fails", () => {
  const recovery = new ErrorBoundary({ children: null });
  recovery.state = { error: new Error("test failure"), copied: false };
  expectBrand(renderToStaticMarkup(recovery.render()), 28);
});

test("the Updates panel uses the same desktop brand", () => {
  const settings = {
    open: true, initialTab: "updates", transfers: [], plugins: [],
    status: { platform: "windows", peers: [], app_version: "test" },
  } as ComponentProps<typeof SettingsModal>;
  expectBrand(renderToStaticMarkup(<SettingsModal {...settings} />), 20);
});
