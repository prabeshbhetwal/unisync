import { chromium, expect, test as base, type Page } from "@playwright/test";
import { fileURLToPath } from "node:url";

const extension = fileURLToPath(new URL("../../../extension", import.meta.url));
const alarmName = "unisync-bg-sync";

const test = base.extend<{ optionsPage: Page }>({
  optionsPage: async ({}, use) => {
    // An empty profile path creates an ephemeral profile owned by Playwright.
    const context = await chromium.launchPersistentContext("", {
      channel: "chromium",
      headless: true,
      args: [`--disable-extensions-except=${extension}`, `--load-extension=${extension}`],
    });
    try {
      const worker = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");
      const page = await context.newPage();
      await page.goto(new URL("options.html", worker.url()).href);
      await expect(page.locator("#count")).toContainText("stored locally", { timeout: 15_000 });
      await use(page);
    } finally {
      await context.close();
    }
  },
});

async function popup(options: Page, captureText = "Synthetic browser note") {
  const page = await options.context().newPage();
  await page.goto(new URL("popup.html", options.url()).href);
  // Keep this tab open for assertions and never read or replace the OS clipboard.
  await page.evaluate((captureText) => {
    window.close = () => {};
    let buffer = captureText;
    Object.defineProperty(navigator, "clipboard", {
      value: {
        readText: async () => buffer,
        writeText: async (text: string) => { buffer = text; },
      },
    });
  }, captureText);
  return page;
}

test("options persist, popup actions update the encrypted vault, and undo restores a clip", async ({ optionsPage: options }) => {
  const advanced = options.locator("summary").filter({ hasText: /^Advanced$/ });
  await advanced.click();
  for (const preset of ["Personal", "Work", "Work Profile", ""]) {
    await options.locator(`[data-profile-preset="${preset}"]`).click();
    await expect(options.locator("#space-profile-hint")).toHaveValue(preset);
  }
  await options.locator("#space-profile-hint").fill("Synthetic profile");
  await options.locator("#space-profile-save").click();
  await expect(options.locator("#space-status")).toContainText("Synthetic profile");
  await options.locator("#space-default").selectOption("work");
  await expect(options.locator("#space-status")).toContainText("Work Space");
  await options.locator("#otp-enabled").uncheck();
  await expect(options.locator("#otp-status")).toContainText("is off");
  await options.locator("#otp-enabled").check();
  await expect(options.locator("#otp-status")).toContainText("is on");
  await options.locator("#mute-domain-input").fill("example.org");
  await options.locator("#mute-domain-add").click();
  await expect(options.locator("#muted-domains-list")).toContainText("example.org");
  await options.reload();
  await advanced.click();
  await expect(options.locator("#space-profile-hint")).toHaveValue("Synthetic profile");
  await expect(options.locator("#space-default")).toHaveValue("work");
  await options.getByRole("button", { name: "Unmute" }).click();
  await expect(options.locator("#muted-domains-list")).not.toContainText("example.org");
  await expect(options.locator("#otp-status")).toContainText("Unmuted example.org");
  await options.locator("#test").click();
  await expect(options.locator("#bridge")).toContainText("Desktop disconnected");
  await options.locator("#space-default").selectOption("personal");
  await expect(options.locator("#space-status")).toContainText("Personal Space");

  const page = await popup(options);
  await page.locator("#appearance").click();
  await page.locator("#theme").selectOption("dark");
  await page.locator('[data-accent="amber"]').click();
  await expect(options.locator("html")).toHaveAttribute("data-accent", "amber");
  await page.locator("#close-appearance").click();
  await page.locator("#space-all").click();
  await expect(page.locator("#capture")).toHaveAccessibleName("Capture clipboard to Personal");
  await page.locator("#capture").click();
  const card = page.locator("li.clip-item").filter({ hasText: "Synthetic browser note" });
  const action = (name: string) => card.getByRole("button", { name, exact: true });
  await expect(card).toHaveAttribute("data-expanded", "true");
  await action("Pin").click();
  await action("Unpin").click();
  await action("Move to Work").click();
  await expect(card).toHaveAttribute("data-space", "work");
  await page.locator("#space-personal").click();
  await expect(card).toHaveCount(0);
  await page.locator("#space-work").click();
  await expect(card).toHaveCount(1);
  await page.locator("#search").fill("no-match");
  await expect(card).toHaveCount(0);
  await page.locator("#search").press("Escape");
  await expect(card).toHaveCount(1);
  if (await card.getAttribute("data-expanded") !== "true") await card.locator(".card-hit").click();
  await action("Delete").click();
  await expect(card).toHaveCount(0);
  await page.locator("#undo").click();
  await expect(card).toHaveCount(1);
  await page.locator("#space-all").click();
  const chooser = page.waitForEvent("filechooser");
  await page.locator("#choose-file").click();
  await (await chooser).setFiles({ name: "test.bin", mimeType: "application/octet-stream", buffer: Buffer.from([0, 1, 255]) });
  await expect(page.locator("#list")).toContainText("test.bin");
  await expect(options.locator("#count")).toContainText("2 clips");
});

test("a real Chrome alarm restarts the stopped MV3 worker and preserves OTP actions", async ({ optionsPage: options }) => {
  const context = options.context();
  const cdp = await context.newCDPSession(options);
  let versionId: string | undefined;
  const transitions: string[] = [];
  cdp.on("ServiceWorker.workerVersionUpdated", ({ versions }) => {
    for (const version of versions) {
      if (version.scriptURL === new URL("background.js", options.url()).href) {
        transitions.push(version.runningStatus);
        versionId = version.versionId;
      }
    }
  });
  await cdp.send("ServiceWorker.enable");
  await expect.poll(() => versionId).toBeTruthy();
  type VaultItem = {
    text: string;
    otpInfo?: { consumedAtMs?: number };
    otpDismissed?: boolean;
  };
  const state = (): Promise<{ items: VaultItem[] }> =>
    options.evaluate(() => chrome.runtime.sendMessage({ type: "GET_STATE" }));
  const alarm = await options.evaluate(async (name) => {
    await chrome.runtime.sendMessage({ type: "set_otp_settings", settings: { burnAfterPaste: true, maskByDefault: true } });
    await chrome.runtime.sendMessage({ type: "capture_otp", raw_text: "Your verification code is 317842." });
    await chrome.runtime.sendMessage({ type: "SAVE_CLIP", item: { text: "Persistent synthetic clip" } });
    const registered = await chrome.alarms.get(name);
    // Move the one-shot maintenance wake forward without waiting for the code to expire.
    await chrome.alarms.create(name, { when: Date.now() + 2500 });
    return registered;
  }, alarmName);
  expect(alarm?.scheduledTime).toBeGreaterThan(Date.now());
  expect(alarm?.periodInMinutes).toBeUndefined();
  // Playwright retains its Worker handle across MV3 suspensions. Chrome reports
  // actual stops and restarts on the same registration via the CDP lifecycle.
  transitions.length = 0;
  await cdp.send("ServiceWorker.stopWorker", { versionId: versionId! });
  await expect.poll(() => transitions).toContain("stopped");
  await expect.poll(() => transitions.slice(transitions.indexOf("stopped") + 1), {
    timeout: 12_000,
  }).toContain("running");
  expect((await state()).items).toHaveLength(2);
  const page = await popup(options);
  const otp = page.locator("#list .otp-card");
  await otp.getByRole("button", { name: "Expand clip" }).click();
  const action = (name: string) => otp.getByRole("button", { name, exact: true });
  await action("Show").click();
  await action("Hide").click();
  await action("Copy only").click();
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe("317842");
  await expect.poll(async () => (await state()).items.find((item) => item.otpInfo)?.otpInfo?.consumedAtMs).toBeTruthy();
  await action("Copy and delete").click();
  await expect(otp).toHaveCount(0);
  expect((await state()).items.map((item) => item.text)).toEqual(["Persistent synthetic clip"]);
  await options.evaluate(() => chrome.runtime.sendMessage({ type: "capture_otp", raw_text: "Your verification code is 804297." }));
  await otp.getByRole("button", { name: "Expand clip" }).click();
  await action("Not a code").click();
  await expect(otp).toHaveCount(0);
  const dismissed = (await state()).items.find((item) => item.otpDismissed);
  expect(dismissed?.text).toContain("804297");
  expect(dismissed?.otpInfo).toBeUndefined();
});

test("the content script keeps codes private until keyboard acceptance and burns after fill", async ({ optionsPage: options }) => {
  test.setTimeout(120_000);
  if (!(await options.locator("#otp-burn").isChecked())) {
    await options.locator("#otp-burn").check();
    await expect(options.locator("#otp-status")).toContainText("deleted after pasting");
  }
  await options.locator("#otp-mask").check();
  const capturePage = await popup(options, "Your GitHub verification code is 617394.");
  await capturePage.locator("#capture").click();
  await expect(capturePage.locator("#list .otp-card")).toHaveCount(1);
  const tab = await options.context().newPage();
  const url = "https://github.com/synthetic-otp";
  await tab.route(url, (route) => route.fulfill({
    contentType: "text/html",
    body: '<!doctype html><input aria-label="Code" autocomplete="one-time-code" inputmode="numeric">',
  }));
  const response = await tab.goto(url);
  expect(response?.ok()).toBe(true);
  const field = tab.locator('input[autocomplete="one-time-code"]');
  const chip = tab.locator("[data-unisync-otp-host]");
  // A slow browser can finish navigation before the document-idle script listens for focus.
  await tab.waitForLoadState("networkidle");
  await expect(async () => {
    await field.blur();
    await field.click();
    await expect(chip).toHaveCount(1, { timeout: 15_000 });
  }).toPass({ timeout: 45_000 });
  expect(await chip.evaluate((host) => host.shadowRoot === null)).toBe(true);
  const cdp = await tab.context().newCDPSession(tab);
  const { nodes } = await cdp.send("Accessibility.getFullAXTree");
  expect(nodes.some((node) => String(node.name?.value ?? "").includes("617394"))).toBe(false);
  await expect(field).toHaveValue("");
  await field.press("Enter");
  await expect(field).toHaveValue("");
  await field.press("ArrowDown");
  await expect(chip).toBeFocused();
  await tab.keyboard.press("Enter");
  await expect(field).toHaveValue("617394");
  await expect(chip).toHaveCount(0);
  await expect.poll(() => options.evaluate(async () =>
    (await chrome.runtime.sendMessage({ type: "GET_STATE" })).items.length,
  ), { timeout: 30_000 }).toBe(0);
});

test("popup keyboard, filter overflow, and connection settings work at 392 pixels", async ({ optionsPage: options }) => {
  await options.setViewportSize({ width: 320, height: 720 });
  expect(await options.evaluate(() => document.documentElement.scrollWidth)).toBe(320);
  await options.locator("#theme").selectOption("light");
  const page = await popup(options);
  await page.setViewportSize({ width: 392, height: 580 });
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await page.locator("#capture").click();
  const card = page.locator("li.clip-item").first();
  const hit = card.locator(".card-hit");
  const title = card.locator(".row-title");
  await expect(card).toHaveAttribute("data-expanded", "true");
  await card.getByRole("button", { name: "Collapse clip" }).click();
  const initialWidth = (await title.boundingBox())!.width;
  await hit.hover();
  expect((await title.boundingBox())!.width).toBe(initialWidth);
  expect(await hit.evaluate((button) => getComputedStyle(button).backgroundColor)).toBe("rgba(0, 0, 0, 0)");
  await hit.press("Enter");
  await expect(card).toHaveAttribute("data-expanded", "false");
  await expect(page.locator("#toast")).toContainText("Copied");
  await hit.press("Space");
  await expect(card).toHaveAttribute("data-expanded", "true");
  await card.locator(".receipt-wrap button").click();
  const receipt = page.locator("#receipt-layer .receipt-flyout");
  await expect(receipt).toBeVisible();
  expect((await receipt.boundingBox())!.y).toBeGreaterThan(0);
  await page.keyboard.press("Escape");
  await expect(receipt).toHaveCount(0);
  await page.locator("#appearance").click();
  await page.locator("#search").click({ position: { x: 8, y: 12 } });
  await expect(page.locator("#preferences")).toBeHidden();
  await expect(page.locator("#search")).toBeFocused();
  await page.locator("#more-filters").click();
  await page.locator("#overflow-filters").getByRole("button", { name: "Files" }).click();
  await expect(page.locator("#more-filters")).toHaveText("Files");
  await expect(card).toHaveCount(0);
  await page.locator('[data-filter="all"]').click();
  await expect(card).toHaveCount(1);
  const opened = options.context().waitForEvent("page");
  await page.locator("#connect-desktop").click();
  const connection = await opened;
  await expect(connection).toHaveURL(/options\.html#desktop-connection$/);
  await options.locator("#clear-clips").click();
  await options.locator("#clear-dialog").getByRole("button", { name: "Cancel" }).click();
  await expect(card).toHaveCount(1);
  await options.locator("#clear-clips").click();
  await options.locator("#confirm-clear").click();
  await expect(options.locator("#clear-status")).toContainText("deleted");
  await expect(card).toHaveCount(0);
});

async function openMockedPopup(
  options: Page,
  config: {
    probe?: { desktopActive: boolean; desktopSpacesEnabled?: boolean | null; desktopWorkSafe?: boolean | null };
    probeAfterReconnect?: { desktopActive: boolean; desktopSpacesEnabled?: boolean | null; desktopWorkSafe?: boolean | null };
    otpReply?: { desktopActive: boolean; items?: unknown[]; settings?: Record<string, unknown>; desktopSpacesEnabled?: boolean | null; desktopWorkSafe?: boolean | null };
    desktopClips?: unknown[];
    vaultCorrupted?: boolean;
    imageBlob?: boolean;
    clipText?: string;
    spaceFilter?: string;
    browserProfileHint?: string;
    tabDomain?: string;
  },
) {
  const page = await options.context().newPage();
  await page.setViewportSize({ width: 392, height: 600 });
  await page.addInitScript((cfg) => {
    window.close = () => {};
    let probeCalls = 0;
    const origSend = chrome.runtime.sendMessage.bind(chrome.runtime);
    (chrome.runtime as unknown as { sendMessage: (...args: unknown[]) => unknown }).sendMessage = (
      ...args: unknown[]
    ) => {
      const msg = args[0] as { type?: string; force?: boolean } | undefined;
      const cb = args[1] as ((reply: unknown) => void) | undefined;
      const finish = (reply: unknown) => {
        if (typeof cb === "function") {
          setTimeout(() => cb(reply), 0);
          return undefined;
        }
        return Promise.resolve(reply);
      };
      if (msg?.type === "PROBE_DESKTOP" && cfg.probe) {
        probeCalls += 1;
        const reply = probeCalls > 1 && cfg.probeAfterReconnect ? cfg.probeAfterReconnect : cfg.probe;
        return finish({ ok: true, hostProblem: "", ...reply });
      }
      if (msg?.type === "get_active_otps" && cfg.otpReply) {
        return finish({ ok: true, items: [], settings: {}, ...cfg.otpReply });
      }
      if (msg?.type === "NATIVE_LIST" && cfg.desktopClips) {
        return finish({ ok: true, items: cfg.desktopClips });
      }
      if (msg?.type === "GET_STATE" && cfg.vaultCorrupted) {
        return finish({ vaultCorrupted: true, error: "Could not unlock vault." });
      }
      if (msg?.type === "get_space_settings" && (cfg.spaceFilter || cfg.browserProfileHint)) {
        return finish({
          ok: true,
          settings: {
            defaultSpace: "auto",
            spaceFilter: cfg.spaceFilter || "all",
            browserProfileHint: cfg.browserProfileHint || "",
          },
          tab_domain: cfg.tabDomain || "",
        });
      }
      return origSend(msg as Parameters<typeof chrome.runtime.sendMessage>[0], cb as never);
    };
    Object.defineProperty(navigator, "clipboard", {
      value: {
        readText: async () => cfg.clipText ?? "",
        read: async () => {
          if (!cfg.imageBlob) return [];
          const png = new Blob([new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10])], { type: "image/png" });
          return [{ types: ["image/png"], getType: async () => png }];
        },
        writeText: async () => {},
      },
    });
  }, config);
  await page.goto(new URL("popup.html", options.url()).href);
  return page;
}

async function assertHeaderFits392(page: Page) {
  for (const selector of ["#status", "#capture", "#appearance", "#open-options"]) {
    const el = page.locator(selector);
    await expect(el).toBeVisible();
    const box = await el.boundingBox();
    expect(box, `${selector} boundingBox`).not.toBeNull();
    expect(box!.x, `${selector} left >= 0`).toBeGreaterThanOrEqual(0);
    expect(box!.x + box!.width, `${selector} right <= 392`).toBeLessThanOrEqual(392.1);
  }
  for (const selector of ["#capture", "#appearance", "#open-options"]) {
    const box = (await page.locator(selector).boundingBox())!;
    expect(box.width, `${selector} width >= 24`).toBeGreaterThanOrEqual(24);
    expect(box.height, `${selector} height >= 24`).toBeGreaterThanOrEqual(24);
  }
  // Connection status text must never truncate and header text must stay >= 12px (DESIGN.md).
  const metrics = await page.evaluate(() => {
    const status = document.getElementById("status")!;
    const capture = document.getElementById("capture")!;
    const badge = document.getElementById("capture-space-badge")!;
    return {
      statusScrollWidth: status.scrollWidth,
      statusClientWidth: status.clientWidth,
      statusFontSize: parseFloat(getComputedStyle(status).fontSize),
      captureFontSize: parseFloat(getComputedStyle(capture).fontSize),
      badgeHidden: badge.hidden,
      badgeFontSize: parseFloat(getComputedStyle(badge).fontSize),
    };
  });
  expect(metrics.statusScrollWidth, "#status must not truncate").toBeLessThanOrEqual(metrics.statusClientWidth);
  expect(metrics.statusFontSize, "#status font-size >= 12px").toBeGreaterThanOrEqual(12);
  expect(metrics.captureFontSize, "#capture font-size >= 12px").toBeGreaterThanOrEqual(12);
  if (!metrics.badgeHidden) {
    expect(metrics.badgeFontSize, "#capture-space-badge font-size >= 12px").toBeGreaterThanOrEqual(12);
  }
}

test("[PRO-239 #1] popup header fits within 392px in disconnected, connected, Work, Auto, and Spaces-off states", async ({ optionsPage: options }) => {
  // 1. Disconnected + Personal / Work badge
  const localPage = await openMockedPopup(options, {
    probe: { desktopActive: false },
    spaceFilter: "personal",
  });
  await expect(localPage.locator("#status")).toHaveText("Browser");
  await expect(localPage.locator("#status")).toHaveAttribute("title", "This browser");
  await expect(localPage.locator("#status")).toHaveAccessibleName("This browser");
  await expect(localPage.locator("#capture-space-badge")).toHaveText("Personal");
  await assertHeaderFits392(localPage);
  await localPage.locator("#space-work").click();
  await expect(localPage.locator("#capture-space-badge")).toHaveText("Work");
  await assertHeaderFits392(localPage);
  await localPage.close();

  // 2. Connected + Personal / Work / Auto badge
  const connectedPage = await openMockedPopup(options, {
    probe: { desktopActive: true, desktopSpacesEnabled: true, desktopWorkSafe: false },
    otpReply: { desktopActive: true, desktopSpacesEnabled: true, desktopWorkSafe: false },
    spaceFilter: "personal",
  });
  await expect(connectedPage.locator("#status")).toHaveText("Desktop");
  await expect(connectedPage.locator("#status")).toHaveAttribute("title", "Desktop connected");
  await expect(connectedPage.locator("#status")).toHaveAccessibleName("Desktop connected");
  await expect(connectedPage.locator("#capture-space-badge")).toHaveText("Personal");
  await assertHeaderFits392(connectedPage);

  await connectedPage.locator("#space-work").click();
  await expect(connectedPage.locator("#capture-space-badge")).toHaveText("Work");
  await assertHeaderFits392(connectedPage);

  await connectedPage.locator("#space-all").click();
  await expect(connectedPage.locator("#capture-space-badge")).toHaveText("Auto");
  await assertHeaderFits392(connectedPage);
  await connectedPage.close();

  // 3. Connected + Work Safe + Personal filter
  const workSafePage = await openMockedPopup(options, {
    probe: { desktopActive: true, desktopSpacesEnabled: true, desktopWorkSafe: true },
    otpReply: { desktopActive: true, desktopSpacesEnabled: true, desktopWorkSafe: true },
    spaceFilter: "personal",
  });
  await expect(workSafePage.locator("#capture-space-badge")).toHaveText("Work");
  await assertHeaderFits392(workSafePage);
  await workSafePage.close();

  // 4. Connected + Spaces off on Desktop
  const noSpacesPage = await openMockedPopup(options, {
    probe: { desktopActive: true, desktopSpacesEnabled: false, desktopWorkSafe: false },
    otpReply: { desktopActive: true, desktopSpacesEnabled: false, desktopWorkSafe: false },
  });
  await expect(noSpacesPage.locator("#status")).toHaveText("Desktop");
  await expect(noSpacesPage.locator("#status")).toHaveAccessibleName("Desktop connected");
  await expect(noSpacesPage.locator("#space-bar")).toBeHidden();
  await expect(noSpacesPage.locator("#capture-space-badge")).toBeHidden();
  await assertHeaderFits392(noSpacesPage);
  await noSpacesPage.close();
});

test("[PRO-239 #2, #3, #4, #8, #19, #21] image capture space, reconnect Spaces-off, vault-locked Space bar, Ctrl+` shortcut, and desktop-clip copy", async ({ optionsPage: options }) => {
  // Finding 2a: Work Safe on + Personal filter + image on clipboard saves as Work in browser and matches badge
  const workSafeImg = await openMockedPopup(options, {
    probe: { desktopActive: true, desktopSpacesEnabled: true, desktopWorkSafe: true },
    otpReply: { desktopActive: true, desktopSpacesEnabled: true, desktopWorkSafe: true },
    spaceFilter: "personal",
    imageBlob: true,
    clipText: "",
  });
  await expect(workSafeImg.locator("#capture-space-badge")).toHaveText("Work");
  await expect(workSafeImg.locator("#capture")).toHaveAccessibleName(
    "Capture clipboard to Work (text to Desktop; images in this browser)",
  );
  await workSafeImg.locator("#capture").click();
  await expect(workSafeImg.locator("#toast")).toHaveText("Captured in Work Space in this browser");
  await expect(workSafeImg.locator("li.clip-item")).toHaveCount(0);
  await workSafeImg.locator("#space-work").click();
  await expect(workSafeImg.locator("li.clip-item").first()).toHaveAttribute("data-space", "work");
  await workSafeImg.close();

  // Finding 2b + #3: Desktop Spaces off on a work profile/site saves as Personal (not Work) and says "Captured in this browser"
  const spacesOffImg = await openMockedPopup(options, {
    probe: { desktopActive: true, desktopSpacesEnabled: false, desktopWorkSafe: false },
    otpReply: { desktopActive: true, desktopSpacesEnabled: false, desktopWorkSafe: false },
    browserProfileHint: "Work Profile",
    tabDomain: "linear.app",
    imageBlob: true,
    clipText: "",
  });
  await expect(spacesOffImg.locator("#space-bar")).toBeHidden();
  await expect(spacesOffImg.locator("#capture")).toHaveAccessibleName(
    "Capture clipboard (text to Desktop; images in this browser)",
  );
  await spacesOffImg.locator("#capture").click();
  await expect(spacesOffImg.locator("#toast")).toHaveText("Captured in this browser");
  await expect(spacesOffImg.locator("li.clip-item").first()).toHaveAttribute("data-space", "personal");
  await spacesOffImg.close();

  // Finding 3: Reconnect via get_active_otps (omitting desktopSpacesEnabled) triggers a fresh probe and keeps Spaces hidden
  const reconnectPage = await openMockedPopup(options, {
    probe: { desktopActive: false },
    probeAfterReconnect: { desktopActive: true, desktopSpacesEnabled: false, desktopWorkSafe: false },
    otpReply: { desktopActive: true, items: [], settings: {} },
  });
  await expect(reconnectPage.locator("#status")).toHaveText("Desktop");
  await expect(reconnectPage.locator("#status")).toHaveAccessibleName("Desktop connected");
  await expect(reconnectPage.locator("#space-bar")).toBeHidden();
  await reconnectPage.close();

  // Finding 4: Vault corruption error on GET_STATE still renders the Space bar
  const lockedVault = await openMockedPopup(options, {
    probe: { desktopActive: false },
    vaultCorrupted: true,
  });
  await expect(lockedVault.locator("#vault-recovery")).toBeVisible();
  await expect(lockedVault.locator("#space-bar")).toBeVisible();
  await lockedVault.close();

  // #8 + #19 + #21: Ctrl+` cycles Space (Meta+` does not), desktop clip explains management, delete says "Deleted ·"
  const uxPage = await openMockedPopup(options, {
    probe: { desktopActive: true, desktopSpacesEnabled: true, desktopWorkSafe: false },
    otpReply: { desktopActive: true, desktopSpacesEnabled: true, desktopWorkSafe: false },
    desktopClips: [
      {
        id: "desk-clip-1",
        text: "Desktop synced clip",
        kind: "text",
        copiedAt: Date.now(),
        fromDesktop: true,
        space: "work",
      },
    ],
    spaceFilter: "all",
  });
  await expect(uxPage.locator("#space-all")).toHaveAttribute("aria-pressed", "true");
  await uxPage.keyboard.press("Meta+Backquote");
  await expect(uxPage.locator("#space-all")).toHaveAttribute("aria-pressed", "true");
  await uxPage.keyboard.press("Control+Backquote");
  await expect(uxPage.locator("#space-work")).toHaveAttribute("aria-pressed", "true");
  await uxPage.keyboard.press("Control+Backquote");
  await expect(uxPage.locator("#space-personal")).toHaveAttribute("aria-pressed", "true");
  await uxPage.keyboard.press("Control+Backquote");
  await expect(uxPage.locator("#space-work")).toHaveAttribute("aria-pressed", "true");
  await uxPage.locator("#space-all").click();

  const deskCard = uxPage.locator("li.clip-item").filter({ hasText: "Desktop synced clip" });
  await deskCard.locator(".card-hit").click();
  await expect(deskCard).toContainText("Manage pin, Space, and delete in UniSync Desktop");
  await expect(deskCard.getByRole("button", { name: "Delete", exact: true })).toHaveCount(0);

  // Local clip deletion uses "Deleted · " (not "Clip removed")
  const localCard = uxPage.locator("li.clip-item").filter({ hasNotText: "Desktop synced clip" }).first();
  await localCard.locator(".card-hit").click();
  await localCard.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(uxPage.locator("#undo-bar")).toContainText("Deleted ·");
  await expect(uxPage.locator("#undo-bar")).not.toContainText("Clip removed");
  await uxPage.close();
});
