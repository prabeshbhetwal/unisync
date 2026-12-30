import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { desktopTips, prepareUpgradeGuide, UpgradeDialog } from "../src/UpgradeGuide";
import { version } from "../package.json";

function profile() {
  const values = new Map<string, string>();
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value); },
  };
  return (app_version: string, setup_completed = true, tips = desktopTips, device_id = "mac") =>
  {
    const guide = prepareUpgradeGuide({ app_version, setup_completed, device_id }, storage, tips);
    guide?.markSeen();
    return guide?.tips ?? [];
  };
}

test("first-run setup and the transition to the main window stay quiet", () => {
  const open = profile();
  expect(open("0.9.0", false)).toEqual([]);
  expect(open("0.9.0")).toEqual([]);
  expect(open("0.9.1")).toEqual([]);
  expect(open("0.9.1", true, desktopTips, "another-profile")).toHaveLength(5);
});

test("a pre-guide profile sees the five 0.9.0 changes once, including a direct jump to a patch", () => {
  const open = profile();
  expect(open("0.9.1").map(tip => tip.id)).toEqual([
    "clip-menu", "attachment-limit", "history-scroll", "image-viewer", "privacy-label",
  ]);
  expect(open("0.9.1")).toEqual([]);
  expect(open("0.9.2")).toEqual([]);
  expect(open("0.8.0")).toEqual([]);
  expect(open("0.9.1")).toEqual([]);
});

test("skipped releases include earlier changes and only the current instructions for a revised feature", () => {
  const open = profile();
  const [menu, limit, scroll] = desktopTips;
  const revisedMenu = { ...menu, changedIn: "0.10.0", instruction: "Updated action" };
  const future = { ...scroll, changedIn: "1.0.0" };
  const laterCatalog = [revisedMenu, limit, future];
  expect(open("0.8.0")).toEqual([]);
  expect(open("dev")).toEqual([]);
  expect(open("0.10.1", true, laterCatalog)).toEqual([revisedMenu, limit]);
  expect(open("1.0.0", true, laterCatalog)).toEqual([future]);

  const returning = profile();
  expect(returning("0.9.0", true, [menu, limit])).toEqual([menu, limit]);
  expect(returning("0.10.0", true, laterCatalog)).toEqual([revisedMenu]);
});

test("the dismissible guide renders only the selected instructions", () => {
  const [menu, limit] = desktopTips;
  const html = renderToStaticMarkup(<UpgradeDialog tips={[menu]} onDismiss={() => {}} />);
  expect(html).toContain("<dialog");
  expect(html).toContain(menu.instruction);
  expect(html).not.toContain(limit.title);
  expect(html).toContain(">Done</button>");
});

test("an existing Mac or Windows profile gets the installed release once, even without a new hand-written tip", () => {
  const open = profile();
  for (const device of ["mac", "windows"]) {
    open("0.13.0", false, desktopTips, device);
    const tips = open(version, true, desktopTips, device);
    expect(tips.some(tip => tip.changedIn === version && tip.title.includes(version))).toBe(true);
    expect(tips.every(tip => tip.changedIn !== "0.9.0")).toBe(true);
    expect(open(version, true, desktopTips, device)).toEqual([]);
    expect(open("0.13.0", true, desktopTips, device)).toEqual([]);
  }
});

test("an upgrade is only consumed once the foreground dialog has opened", () => {
  let seen = "0.13.0";
  const storage = { getItem: () => seen, setItem: (_: string, value: string) => { seen = value; } };
  const install = { device_id: "mac", app_version: version, setup_completed: true };
  const pending = prepareUpgradeGuide(install, storage);
  expect(seen).toBe("0.13.0");
  expect(pending?.tips[0].title).toContain(version);
  expect(pending?.tips[0].instruction).not.toContain("Your update is installed.");
  pending?.markSeen();
  expect(prepareUpgradeGuide(install, storage)).toBeNull();
});

test("upgrading from 0.14.1 shows the new photo controls once", () => {
  const open = profile();
  open("0.14.1", false);
  const ids = open(version).map(tip => tip.id);
  expect(ids[0]).toBe("release");
  expect(ids).toContain("shared-images");
  expect(ids).toContain("android-screenshots");
  expect(ids).not.toContain("shortcuts");
  expect(open(version)).toEqual([]);
});
