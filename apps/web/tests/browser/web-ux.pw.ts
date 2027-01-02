import { expect, test, type Page } from "@playwright/test";
import { preview, type PreviewServer } from "vite";
import { startRelay } from "../relay-process";

let app: PreviewServer;
let origin: string;

test.beforeAll(async () => {
  app = await preview({ preview: { host: "127.0.0.1", port: 0 } });
  origin = new URL(app.resolvedUrls!.local[0]).origin;
});
test.afterAll(async () => {
  await app?.close();
});

async function openApp(page: Page) {
  await page.route("https://**/*", (route) => route.abort());
  await page.addInitScript(() => {
    let clipText = "";
    Object.defineProperty(navigator, "clipboard", {
      value: {
        writeText: async (v: string) => {
          clipText = v;
        },
        readText: async () => clipText,
      },
    });
  });
  await page.goto(origin);
  await expect(page.getByText(/desktop and phone apps don't sync with this web page yet/i)).toBeVisible();
  await page.getByRole("button", { name: "Open workspace", exact: true }).click();
}

async function pasteText(page: Page, text: string) {
  await page.evaluate((value) => {
    const dt = new DataTransfer();
    dt.setData("text/plain", value);
    window.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
  }, text);
}

test("[PRO-239 #5, #16, #23, #9] Relay has one entry on desktop & mobile, Setup link Show/Hide keeps accessible label, and subpages have Back to Clips", async ({ page }) => {
  await openApp(page);

  // Desktop: exactly one visible Relay button in header, clearly named Relay with status in accessible description
  const desktopRelay = page.locator(".status-pill");
  await expect(desktopRelay).toBeVisible();
  await expect(desktopRelay).toContainText("Relay");
  await expect(desktopRelay).toHaveAccessibleName("Relay");
  await expect(desktopRelay).toHaveAccessibleDescription("Clips are saved in this browser.");
  await expect(page.locator(".top-nav-icons button[aria-label='Relay']")).toHaveCount(0);

  await desktopRelay.click();
  await expect(page.getByRole("heading", { name: "Browser-to-browser relay" })).toBeVisible();
  await expect(page.getByText(/Browser-only sync/i)).toBeVisible();

  // Paste a link: getByLabel("Setup link") resolves uniquely to the input and Show/Hide toggles input type
  await page.getByRole("button", { name: "Paste a link", exact: true }).click();
  const linkInput = page.getByLabel("Setup link");
  await expect(linkInput).toHaveAttribute("type", "password");
  await linkInput.fill("https://example.test/#unisync-relay=test");
  await page.getByRole("button", { name: "Show", exact: true }).click();
  await expect(linkInput).toHaveAttribute("type", "text");
  await page.getByRole("button", { name: "Hide", exact: true }).click();
  await expect(linkInput).toHaveAttribute("type", "password");

  // Back to Clips returns to history
  await page.getByRole("button", { name: "Back to Clips", exact: true }).click();
  await expect(page.getByPlaceholder("Search clips…")).toBeVisible();

  // Mobile viewport: top-bar status pill is hidden; Relay is reachable only via bottom nav
  await page.setViewportSize({ width: 430, height: 720 });
  await expect(desktopRelay).toBeHidden();
  const mobileRelay = page.locator(".bottom-nav").getByRole("button", { name: "Relay", exact: true });
  await expect(mobileRelay).toBeVisible();
});

test("[PRO-239 #6, #8, #11, #15, #21] Codes chip hides when empty, falls back to All after deleting last code, and Inspector has one set of code actions", async ({ page }) => {
  await openApp(page);

  // No codes yet: Codes chip must not be shown
  await expect(page.locator(".filter-strip").getByRole("button", { name: /^Codes/ })).toHaveCount(0);

  await pasteText(page, "Ordinary note clip");
  await pasteText(page, "Your Acme verification code is 482910.");
  await expect(page.locator(".clip-item")).toHaveCount(2);

  // Codes chip appears and filters to the code
  const codesChip = page.locator(".filter-strip").getByRole("button", { name: /^Codes/ });
  await expect(codesChip).toBeVisible();
  await codesChip.click();
  await expect(page.locator(".clip-item")).toHaveCount(1);

  // Inspector renders a SINGLE set of code actions (no duplicate Copy / Delete code buttons inside ClipView)
  const inspector = page.locator("aside.detail-pane");
  await expect(inspector.getByRole("button", { name: "Copy and delete", exact: true })).toHaveCount(1);
  await expect(inspector.getByRole("button", { name: "Copy only", exact: true })).toHaveCount(1);
  await expect(inspector.getByRole("button", { name: "Not a code", exact: true })).toHaveCount(1);
  await expect(inspector.getByRole("button", { name: "Copy", exact: true })).toHaveCount(0);
  await expect(inspector.getByRole("button", { name: "Delete code", exact: true })).toHaveCount(0);

  // Copy and delete removes the last code; filter falls back to All and Codes chip disappears
  await inspector.getByRole("button", { name: "Copy and delete", exact: true }).click();
  await expect(page.locator(".filter-strip").getByRole("button", { name: /^Codes/ })).toHaveCount(0);
  await expect(page.locator(".clip-item")).toHaveCount(1);
  await expect(page.locator(".clip-item")).toContainText("Ordinary note clip");

  // Dismissing a code uses "Marked as not a code" (never "OTP")
  await pasteText(page, "Your GitHub verification code is 913402.");
  await expect(page.locator(".clip-item")).toHaveCount(2);
  await inspector.getByRole("button", { name: "Not a code", exact: true }).click();
  await expect(page.locator(".toast-pill")).toContainText("Marked as not a code");
});

test("[PRO-239 #7, #14, #21, #23, PRO-234] Delete saved clips preserves pending Undo, has accessible dialog name, Capture shows Space, and receipt hit target >= 24px", async ({ page }) => {
  await openApp(page);

  // Capture button shows active target Space as user switches spaces
  const captureBtn = page.locator(".capture-btn");
  const spaceSeg = page.getByRole("group", { name: "Space filter" });
  await expect(spaceSeg.getByRole("button", { name: /^All/ })).toHaveAttribute("aria-pressed", "true");
  await expect(captureBtn).toContainText("Personal");
  await spaceSeg.getByRole("button", { name: /^Work/ }).click();
  await expect(captureBtn).toContainText("Work");
  await spaceSeg.getByRole("button", { name: /^Personal/ }).click();
  await expect(captureBtn).toContainText("Personal");
  await spaceSeg.getByRole("button", { name: /^All/ }).click();
  await expect(captureBtn).toContainText("Personal");

  await pasteText(page, "Clip to undo");
  await pasteText(page, "Clip to clear");
  await expect(page.locator(".clip-item")).toHaveCount(2);

  // Delivery receipt button hit target >= 24x24 while visual dot stays 12x12
  const hitBox = await page.locator("button.tick-circle.tick-hit").first().boundingBox();
  const dotBox = await page.locator(".tick-circle.tick-visual").first().boundingBox();
  expect(hitBox!.width).toBeGreaterThanOrEqual(24);
  expect(hitBox!.height).toBeGreaterThanOrEqual(24);
  expect(dotBox!.width).toBe(12);
  expect(dotBox!.height).toBe(12);

  // Delete one clip into 60s Undo window; Undo toast says "Deleted · " (not "Clip removed")
  await page.locator("aside.detail-pane").getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.locator(".undo-toast")).toContainText("Deleted ·");
  await expect(page.locator(".undo-toast")).not.toContainText("Clip removed");

  // Open Settings -> Delete saved clips: counts 1 active clip, dialog has accessible name, and blocks Ctrl+K
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Delete saved clips", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Delete all clips saved in this browser?" });
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText("1 saved clip");
  await expect(dialog).toContainText("Clips already waiting in Undo keep their timer.");

  // Ctrl+K while dialog is open must not navigate away behind the modal
  await page.keyboard.press("Control+k");
  await expect(dialog).toBeVisible();

  await dialog.getByRole("button", { name: "Delete clips", exact: true }).click();
  await expect(dialog).toBeHidden();

  // Pending-undo clip survived bulk delete and can still be restored via Undo
  await expect(page.locator(".undo-toast")).toBeVisible();
  await page.locator(".undo-toast").getByRole("button", { name: "Undo", exact: true }).click();
  await page.getByRole("button", { name: "Back to Clips", exact: true }).click();
  await expect(page.locator(".clip-item")).toHaveCount(1);
});

test("[PRO-239 bulk delete two-tab] confirming Delete saved clips deletes only the snapshotted clip IDs", async ({ context }) => {
  const tabA = await context.newPage();
  await openApp(tabA);
  await pasteText(tabA, "Tab A clip to delete");
  await expect(tabA.locator(".clip-item")).toHaveCount(1);

  // Tab A opens the confirmation dialog showing 1 saved clip.
  await tabA.getByRole("button", { name: "Settings", exact: true }).click();
  await tabA.getByRole("button", { name: "Delete saved clips", exact: true }).click();
  const dialog = tabA.getByRole("dialog", { name: "Delete all clips saved in this browser?" });
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText("1 saved clip");

  // Before Tab A confirms, Tab B saves a new clip in the same browser profile.
  const tabB = await context.newPage();
  await tabB.route("https://**/*", (route) => route.abort());
  await tabB.goto(origin);
  await expect(tabB.getByPlaceholder("Search clips…")).toBeVisible();
  await pasteText(tabB, "Tab B clip saved later");
  await expect(tabB.locator(".clip-item")).toHaveCount(2);

  // Tab A confirms the dialog; only Tab A's snapshotted clip is deleted.
  await dialog.getByRole("button", { name: "Delete clips", exact: true }).click();
  await expect(dialog).toBeHidden();

  await tabA.getByRole("button", { name: "Back to Clips", exact: true }).click();
  await expect(tabA.locator(".clip-item")).toHaveCount(1);
  await expect(tabA.locator(".clip-item")).toContainText("Tab B clip saved later");
  await expect(tabB.locator(".clip-item")).toHaveCount(1);
  await expect(tabB.locator(".clip-item")).toContainText("Tab B clip saved later");
});

test("[PRO-239 coarse touch targets] Capture and Relay Show measure at least 44px on a 430px coarse-pointer viewport", async ({ browser }) => {
  const context = await browser.newContext({
    viewport: { width: 430, height: 720 },
    hasTouch: true,
    isMobile: true,
  });
  try {
    const page = await context.newPage();
    await openApp(page);
    const isCoarse = await page.evaluate(() => window.matchMedia("(pointer: coarse)").matches);
    expect(isCoarse).toBe(true);

    const captureBox = await page.locator(".capture-btn").boundingBox();
    expect(captureBox!.height).toBeGreaterThanOrEqual(44);
    expect(captureBox!.width).toBeGreaterThanOrEqual(44);

    await page.locator(".bottom-nav").getByRole("button", { name: "Relay", exact: true }).click();
    await page.getByRole("button", { name: "Paste a link", exact: true }).click();
    const showBtn = page.getByRole("button", { name: "Show", exact: true });
    await expect(showBtn).toBeVisible();
    const showBox = await showBtn.boundingBox();
    expect(showBox!.height).toBeGreaterThanOrEqual(44);
    expect(showBox!.width).toBeGreaterThanOrEqual(44);
  } finally {
    await context.close();
  }
});

test("[PRO-239 relay nav a11y] Relay pill keeps Relay in accessible name and puts status in description when connected or offline", async ({ page, context }) => {
  const relay = await startRelay(origin);
  try {
    await openApp(page);
    const pill = page.locator(".status-pill");
    await expect(pill).toHaveAccessibleName("Relay");
    await expect(pill).toHaveAccessibleDescription("Clips are saved in this browser.");

    await pill.click();
    await page.getByLabel("Relay address").fill(relay.baseUrl);
    await page.getByText("Advanced", { exact: true }).click();
    await page.getByLabel("Access token").fill(relay.token);
    await page.getByRole("button", { name: "Create setup link", exact: true }).click();

    await expect(pill).toHaveAccessibleName("Relay connected");
    await expect(pill).toHaveAccessibleDescription(new RegExp(`Connected to ${relay.baseUrl.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}`));

    await context.setOffline(true);
    await expect(pill).toHaveAccessibleName("Relay problem");
    await expect(pill).toHaveAccessibleDescription(/This browser is offline/);
  } finally {
    await context.setOffline(false);
    await relay.stop();
  }
});
