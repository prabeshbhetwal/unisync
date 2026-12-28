import { expect, test, type Page } from "@playwright/test";
import { preview, type PreviewServer } from "vite";
import { clip, fileClip } from "../../src/clips";
import { connect, send } from "../../src/relay";
import { startRelay } from "../relay-process";

declare global {
  interface Window { lastCopy?: string }
}

let app: PreviewServer;
let origin: string;
const tag = "42".repeat(32);
const secret = "9f".repeat(32);

test.beforeAll(async () => {
  app = await preview({ preview: { host: "127.0.0.1", port: 0 } });
  origin = new URL(app.resolvedUrls!.local[0]).origin;
});
test.afterAll(async () => { await app?.close(); });

const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });

async function openMailbox(page: Page, relay: Awaited<ReturnType<typeof startRelay>>) {
  // No external update requests, clipboard access, or user data.
  await page.route("https://**/*", (route) => route.abort());
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: async (value: string) => { window.lastCopy = value; } },
    });
  });
  await page.goto(origin);
  await button(page, "Open workspace").click();
  await page.locator(".status-pill").click();
  await page.getByLabel("Relay address").fill(relay.baseUrl);
  await page.getByText("Advanced", { exact: true }).click();
  await button(page, "Enter connection details manually").click();
  await button(page, "Check relay").click();
  await expect(page.getByText("Relay is reachable.")).toBeVisible();
  await page.getByLabel("Access token").fill(relay.token);
  await page.getByLabel("Relay ID").fill(tag);
  await page.getByLabel("Encryption key").fill(secret);
  // React can render the enabled button before the initial sync effect runs.
  // Wait for that read separately from the one-item connection probe.
  const initialRead = page.waitForResponse(
    relay.baseUrl + "/v1/mailboxes/" + tag + "?after_seq=0&limit=100",
  );
  await button(page, "Connect").click();
  expect((await initialRead).ok()).toBe(true);
  await expect(button(page, "Receive clips")).toBeEnabled();
  return connect(relay.baseUrl, relay.token, tag, secret, 1);
}

test("manual errors, retry after failed vault write, and persisted clip actions", async ({ page }) => {
  const relay = await startRelay(origin);
  try {
    const peer = await openMailbox(page, relay);
    const receive = button(page, "Receive clips");
    const mailbox = relay.baseUrl + "/v1/mailboxes/**";
    await page.route(mailbox, (route) => route.fulfill({
      status: 401, headers: { "access-control-allow-origin": origin },
    }));
    await receive.click();
    await expect(page.getByText(/Mailbox returned HTTP 401/)).toBeVisible();
    await page.unroute(mailbox);

    // Fail the actual persistence boundary once. Subsequent requests must replay seq 1.
    await page.evaluate(() => {
      const put = IDBObjectStore.prototype.put;
      IDBObjectStore.prototype.put = function (...args) {
        if (this.name === "clips") {
          IDBObjectStore.prototype.put = put;
          throw new DOMException("Synthetic write failure", "QuotaExceededError");
        }
        return put.apply(this, args);
      };
    });
    const text = clip("Synthetic shopping list");
    const otp = clip("Your GitHub verification code is 739184.");
    const file = fileClip(new Blob(["synthetic attachment"]), "e2e.txt", "work");
    await send(peer, text);
    await receive.click();
    await expect(page.locator(".page").getByRole("alert").filter({ hasText: "Synthetic write failure" })).toBeVisible();
    await expect(page.getByText("No clips received yet", { exact: true })).toBeVisible();
    await send(peer, otp);
    await send(peer, file);
    await receive.click();
    await expect(page.getByText("Received up to item 3")).toBeVisible();
    await page.getByRole("group", { name: "Space filter" }).getByRole("button", { name: /^All/ }).click();
    const row = page.locator("#clip-" + text.id);
    await row.getByRole("button", { name: "Expand inline preview" }).click();
    const action = (name: string) => row.getByRole("button", { name, exact: true });
    await action("Pin").click();
    await action("Unpin").click();
    await action("Move to Work").click();
    await expect(row).toHaveAttribute("data-space", "work");
    await action("Move to Personal").click();
    await action("Delete").click();
    await expect(row).toHaveCount(0);
    await button(page, "Undo").click();
    await expect(row).toHaveCount(1);

    const code = page.locator("#clip-" + otp.id);
    await code.getByRole("button", { name: "Expand inline preview" }).click();
    await code.getByRole("button", { name: "Mask code" }).click();
    await expect(code.locator(".otp-code-value")).not.toContainText("739");
    await code.getByRole("button", { name: "Show code" }).click();
    await expect(code.locator(".otp-code-value")).toContainText("739");
    await code.getByRole("button", { name: "Copy only" }).click();
    await expect.poll(() => page.evaluate(() => window.lastCopy)).toBe("739184");
    await code.getByRole("button", { name: "Copy and delete" }).click();
    await expect(code).toHaveCount(0);
    await page.reload();
    await expect(row).toHaveCount(1);
    await expect(code).toHaveCount(0);
    const attachment = page.locator("#clip-" + file.id);
    await attachment.getByRole("button", { name: "Expand inline preview" }).click();
    const download = page.waitForEvent("download");
    await attachment.locator(".inline-actions").getByRole("button", { name: "Download" }).click();
    const result = await download;
    expect(result.suggestedFilename()).toBe("e2e.txt");
    const chunks = [];
    for await (const chunk of await result.createReadStream()) chunks.push(chunk);
    expect(Buffer.concat(chunks).toString()).toBe("synthetic attachment");
    expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toContain(relay.token);
  } finally {
    await relay.stop();
  }
});

test("background cursor advances do not extend the idle deadline", async ({ page }) => {
  const relay = await startRelay(origin);
  try {
    await page.clock.install();
    const peer = await openMailbox(page, relay);
    await page.clock.fastForward("10:00");
    await send(peer, clip("synthetic background item"));
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    await expect(page.getByText("Received up to item 1")).toBeVisible();
    await page.clock.fastForward("05:01");
    await expect(button(page, "Connect")).toBeVisible();
    await expect(page.getByText("Connected to your Circle mailbox.")).toHaveCount(0);
    await expect(page.getByText("Relay locked after 15 minutes of inactivity.")).toBeVisible();
  } finally {
    await relay.stop();
  }
});

test("resuming after suspension locks before a focus-triggered fetch", async ({ page }) => {
  const relay = await startRelay(origin);
  try {
    const now = Date.now();
    await page.clock.setFixedTime(now);
    await openMailbox(page, relay);
    const reads: string[] = [];
    page.on("request", (request) => {
      if (request.url().includes("/v1/mailboxes/")) reads.push(request.url());
    });
    // Move wall time only, with the inactivity timer still pending.
    await page.clock.setFixedTime(now + 16 * 60_000);
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await expect(button(page, "Connect")).toBeVisible();
    expect(reads).toHaveLength(0);
  } finally {
    await relay.stop();
  }
});

test("an unfocused tab receives a burst under simulated hidden visibility and renders JSON controls", async ({ page }) => {
  test.setTimeout(90_000);
  const relay = await startRelay(origin);
  try {
    await page.clock.install();
    const peer = await openMailbox(page, relay);
    // Chromium normally emulates focus for every automation target.
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("Emulation.setFocusEmulationEnabled", { enabled: false });
    const foreground = await page.context().newPage();
    await foreground.bringToFront();
    await expect.poll(() => page.evaluate(() => document.hasFocus())).toBe(false);
    // Headless Chromium can keep unfocused tabs visible. Exercise the page
    // visibility listener with the production scheduler, network and storage.
    await page.evaluate(() => {
      Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
      document.dispatchEvent(new Event("visibilitychange"));
    });

    const json = clip('{"name":"test","count":42}');
    const others = Array.from({ length: 10 }, (_, i) => clip("Hidden browser clip " + i));
    await Promise.all([json, ...others].map((item) => send(peer, item)));
    await page.clock.runFor(45_000);
    await expect(page.getByText("Received up to item 11")).toHaveCount(1, { timeout: 20_000 });
    expect(await page.evaluate(() => document.visibilityState)).toBe("hidden");
    expect(await page.evaluate(() => document.hasFocus())).toBe(false);
    await page.evaluate(() => {
      Reflect.deleteProperty(document, "visibilityState");
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await page.bringToFront();
    await page.getByRole("group", { name: "Space filter" }).getByRole("button", { name: /^All/ }).click();
    for (const item of [json, ...others]) {
      await expect(page.locator("#clip-" + item.id)).toHaveCount(1);
    }
    const row = page.locator("#clip-" + json.id);
    await row.getByRole("button", { name: "Expand inline preview" }).click();
    const format = row.getByRole("group", { name: "JSON view" });
    await format.getByText("Raw").click();
    await expect(format.getByText("Raw")).toHaveAttribute("aria-pressed", "true");
    await format.getByText("Prettified").click();
    await expect(format.getByText("Prettified")).toHaveAttribute("aria-pressed", "true");
    await row.getByText("Copy Prettified").click();
    await expect.poll(() => page.evaluate(() => window.lastCopy)).toBe(JSON.stringify(JSON.parse(json.text), null, 2));
    await row.getByText("Copy Minified").click();
    await expect.poll(() => page.evaluate(() => window.lastCopy)).toBe(json.text);
  } finally {
    await relay.stop();
  }
});

test("phone drawer traps focus and returns it to the clip across narrow widths", async ({ page }) => {
  await page.route("https://**/*", (route) => route.abort());
  await page.setViewportSize({ width: 430, height: 720 });
  await page.goto(origin);
  await button(page, "Open workspace").click();
  await expect(page.getByRole("complementary", { name: "Clip details" })).toHaveCount(0);
  await button(page, "Try examples").click();
  const row = page.locator(".card-hit").first();
  await row.click();
  const drawer = page.locator(".inspector-dialog");
  const close = button(page, "Close clip details");
  await expect(drawer).toBeVisible();
  await expect(close).toBeFocused();
  for (let i = 0; i < 12; i++) {
    await page.keyboard.press("Tab");
    expect(await page.evaluate(() => Boolean(document.activeElement?.closest(".inspector-dialog")))).toBe(true);
  }
  await page.keyboard.press("Escape");
  await expect(drawer).toBeHidden();
  await expect(row).toBeFocused();
  await button(page, "More filters").click();
  await button(page, "Colors").click();
  await expect(button(page, "More filters, Colors selected")).toBeFocused();
  await expect(page.locator(".card-hit")).toHaveCount(1);
  await page.getByRole("searchbox").fill("no match");
  await button(page, "Clear search").click();
  await expect(page.getByRole("searchbox")).toBeFocused();

  for (const width of [320, 430, 768, 1280]) {
    await page.setViewportSize({ width, height: 720 });
    const right = await page.locator(".filter-strip").boundingBox();
    expect(right!.x + right!.width).toBeLessThanOrEqual(width);
  }
  await button(page, "Remove examples").click();
  await expect(row).toHaveCount(0);
});

test("arrow keys follow the order on screen when a pinned example is listed last", async ({ page }) => {
  await page.route("https://**/*", (route) => route.abort());
  await page.goto(origin);
  await button(page, "Open workspace").click();
  await button(page, "Try examples").click();
  await page.locator(".card-hit").last().click();
  await page.locator(".inspector").getByRole("button", { name: "Pin", exact: true }).click();
  await page.evaluate(() => {
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", "a real clip");
    document.body.dispatchEvent(new ClipboardEvent("paste", { clipboardData, bubbles: true, cancelable: true }));
  });
  const rows = page.locator(".card-hit");
  await expect(rows).toHaveCount(5);
  await expect(rows.first()).toHaveAttribute("aria-current", "true");
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.keyboard.press("ArrowUp");
  await expect(rows.first()).toHaveAttribute("aria-current", "true");
  await page.keyboard.press("ArrowDown");
  await expect(rows.nth(1)).toHaveAttribute("aria-current", "true");
});

test("a setup link connects another browser without writing secrets to storage", async ({ page, browser }) => {
  const relay = await startRelay(origin);
  const other = await browser.newPage();
  try {
    for (const browserPage of [page, other]) {
      await browserPage.route("https://**/*", (route) => route.abort());
      await browserPage.addInitScript(() => {
        Object.defineProperty(navigator, "clipboard", {
          value: { writeText: async (value: string) => { window.lastCopy = value; } },
        });
      });
      await browserPage.goto(origin);
      await button(browserPage, "Open workspace").click();
      await browserPage.locator(".status-pill").click();
    }
    await page.getByLabel("Relay address").fill(relay.baseUrl);
    await page.getByText("Advanced", { exact: true }).click();
    await page.getByLabel("Access token").fill(relay.token);
    await button(page, "Create setup link").click();
    await expect(button(page, "Copy setup link")).toBeVisible();
    // Leaving the page must not lose the only copy of the link.
    await button(page, "Settings").click();
    await page.locator(".status-pill").click();
    await button(page, "Copy setup link").click();
    const link = await page.evaluate(() => window.lastCopy!);
    expect(link).toContain("#unisync-relay=");
    await button(other, "Paste a link").click();
    await other.getByLabel("Setup link").fill("invalid");
    await expect(button(other, "Connect")).toBeDisabled();
    await other.getByLabel("Setup link").fill(link);
    await button(other, "Connect").click();
    await expect(button(other, "Receive clips")).toBeEnabled();
    await expect(other.locator(".status-bar")).toContainText("Relay connected");
    const storage = await other.evaluate(() => JSON.stringify(localStorage));
    expect(storage).not.toContain(relay.token);
    expect(storage).not.toContain(new URLSearchParams(decodeURIComponent(link.split("=")[1])).get("secret")!);
  } finally {
    await other.close();
    await relay.stop();
  }
});

test("saved light theme loads with the production policy before the application module", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.addInitScript(() => {
    localStorage.setItem("unisync.appearance", JSON.stringify({ theme: "light", accent: "teal" }));
  });
  await page.route("**/assets/*.js", (route) => route.abort());
  await page.goto(origin);
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await expect(page.locator("html")).toHaveAttribute("data-accent", "teal");
  await expect(page.locator('meta[http-equiv="Content-Security-Policy"]')).toHaveAttribute("content", /script-src 'self'/);
});

test("downloads show the published installer and say when a platform has none", async ({ page }) => {
  await page.route("https://api.github.com/repos/prabeshbhetwal/unisync/releases/latest", (route) => route.fulfill({
    json: {
      tag_name: "v0.0.0-test",
      assets: [{
        name: "UniSync-test.exe",
        browser_download_url: "https://github.com/prabeshbhetwal/unisync/releases/download/v0.0.0-test/UniSync-test.exe",
      }],
    },
  }));
  await page.goto(origin);
  await button(page, "Open workspace").click();
  await button(page, "Downloads").click();
  const windows = page.locator("article").filter({ has: page.getByRole("heading", { name: "Windows" }) });
  await expect(windows.getByRole("link", { name: "UniSync-test.exe" })).toBeVisible();
  const ios = page.locator("article").filter({ has: page.getByRole("heading", { name: "iOS & iPadOS" }) });
  await expect(ios).toContainText("No installer in the latest release.");
});

test("the crash recovery page can scroll on a short phone", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 240 });
  await page.addInitScript(() => {
    const getItem = Storage.prototype.getItem;
    Storage.prototype.getItem = function (key) {
      if (key === "unisync.welcomed") throw new Error("Synthetic recovery check");
      return getItem.call(this, key);
    };
  });
  await page.goto(origin);
  const recovery = page.locator(".crash-page");
  await expect(recovery.getByRole("heading", { name: "Workspace paused to recover" })).toBeVisible();
  await expect(recovery).toContainText("Your clips are saved in this browser.");
  expect(await recovery.evaluate((node) => {
    node.scrollTop = node.scrollHeight;
    return node.scrollTop;
  })).toBeGreaterThan(0);
  await expect(button(page, "Reload workspace")).toBeInViewport();
});
