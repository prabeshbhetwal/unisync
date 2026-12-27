import { defineConfig } from "@playwright/test";

// One-time setup: bunx playwright install chromium --no-shell
// The full Chromium build supports unpacked extensions in headless mode.
export default defineConfig({
  testDir: "./tests/browser",
  testMatch: "**/*.pw.ts",
  outputDir: "./node_modules/.cache/playwright-results",
  workers: 1,
  reporter: "list",
  timeout: 60_000,
  use: {
    channel: "chromium",
    actionTimeout: 10_000,
    launchOptions: {
      ignoreDefaultArgs: [
        "--disable-backgrounding-occluded-windows",
        "--disable-background-timer-throttling",
        "--disable-renderer-backgrounding",
      ],
    },
  },
});
