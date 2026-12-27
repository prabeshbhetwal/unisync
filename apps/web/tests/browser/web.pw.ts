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
  await page.getByLabel("Relay endpoint").fill(relay.baseUrl);
  await button(page, "Test health").click();
  await expect(page.getByText(/Healthy · unisync-relay/)).toBeVisible();
  await page.getByLabel("Access token").fill(relay.token);
  await page.getByLabel("Mailbox ID").fill(tag);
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
    await expect(page.getByText(/Synthetic write failure/)).toBeVisible();
    await expect(page.getByText("Ready", { exact: true })).toBeVisible();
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
    await action("Remove").click();
    await expect(row).toHaveCount(0);
    await button(page, "Undo").click();
    await expect(row).toHaveCount(1);

    const code = page.locator("#clip-" + otp.id);
    await code.getByRole("button", { name: "Expand inline preview" }).click();
    await code.getByRole("button", { name: "Mask code" }).click();
    await expect(code.locator(".otp-code-value")).not.toContainText("739");
    await code.getByRole("button", { name: "Reveal code" }).click();
    await expect(code.locator(".otp-code-value")).toContainText("739");
    await code.getByRole("button", { name: "Copy Only" }).click();
    await expect.poll(() => page.evaluate(() => window.lastCopy)).toBe("739184");
    await code.getByRole("button", { name: "Copy & Burn" }).click();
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
  const relay = await startRelay(origin);
  try {
    const peer = await openMailbox(page, relay);
    // Chromium normally emulates focus for every automation target.
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("Emulation.setFocusEmulationEnabled", { enabled: false });
    const foreground = await page.context().newPage();
    await foreground.bringToFront();
    await expect.poll(() => page.evaluate(() => document.hasFocus())).toBe(false);
    // Headless Chromium can keep unfocused tabs visible. Exercise the page
    // visibility listener with the production timer, network and storage.
    await page.evaluate(() => {
      Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
      document.dispatchEvent(new Event("visibilitychange"));
    });

    const json = clip('{"name":"test","count":42}');
    const others = Array.from({ length: 10 }, (_, i) => clip("Hidden browser clip " + i));
    await Promise.all([json, ...others].map((item) => send(peer, item)));
    await expect(page.getByText("Received up to item 11")).toHaveCount(1, { timeout: 30_000 });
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
