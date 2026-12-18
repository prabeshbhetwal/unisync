import { expect, test } from "bun:test";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { PNG } from "pngjs";
import { brand } from "../../../design/tokens.json";
import { bundle } from "../src-tauri/tauri.conf.json";

const root = resolve(import.meta.dir, "../../..");
const desktop = join(root, "apps/desktop");
const icons = join(desktop, "src-tauri/icons");

function generate(source: string, output: string, size?: number) {
  // Run the locked CLI in a separate process so its logger and flags stay local.
  execFileSync(process.execPath, [
    require.resolve("@tauri-apps/cli/tauri.js"), "icon", join(root, source), "-o", output,
    ...(size ? ["-p", String(size)] : []),
  ], { cwd: desktop, stdio: "pipe", timeout: 45_000 });
}

function expectPixels(label: string, actual: Buffer, expected: Buffer, tolerance = 0.01) {
  const a = PNG.sync.read(actual);
  const b = PNG.sync.read(expected);
  expect([a.width, a.height], label).toEqual([b.width, b.height]);
  // Compare decoded RGBA, allowing for rounding across resamplers and CPUs.
  let difference = 0;
  for (let i = 0; i < a.data.length; i++) difference += Math.abs(a.data[i] - b.data[i]);
  expect(difference / a.data.length, label).toBeLessThan(tolerance);
}

// ICNS chunk order varies between Tauri runs. The 16/32 px legacy colour and
// mask chunks are separate from the PNG representations.
function icnsFrames(bytes: Buffer) {
  expect(bytes.toString("ascii", 0, 4)).toBe("icns");
  expect(bytes.readUInt32BE(4)).toBe(bytes.length);
  const frames = new Map<string, Buffer>();
  for (let offset = 8; offset < bytes.length;) {
    const tag = bytes.toString("ascii", offset, offset + 4);
    const length = bytes.readUInt32BE(offset + 4);
    expect(length).toBeGreaterThan(8);
    expect(offset + length).toBeLessThanOrEqual(bytes.length);
    expect(frames.has(tag)).toBe(false);
    frames.set(tag, bytes.subarray(offset + 8, offset + length));
    offset += length;
  }
  return frames;
}

function icoFrames(bytes: Buffer) {
  expect(bytes.readUInt32LE(0)).toBe(0x00010000);
  const frames = new Map<number, Buffer>();
  for (let i = 0; i < bytes.readUInt16LE(4); i++) {
    const entry = 6 + i * 16;
    const size = bytes[entry] || 256;
    const length = bytes.readUInt32LE(entry + 8);
    const start = bytes.readUInt32LE(entry + 12);
    expect(bytes[entry + 1] || 256).toBe(size);
    expect(start + length).toBeLessThanOrEqual(bytes.length);
    expect(frames.has(size)).toBe(false);
    frames.set(size, bytes.subarray(start, start + length));
  }
  return frames;
}

test("macOS and Windows bundles, including NSIS setup and uninstall, use the app icons", () => {
  expect(bundle.icon.find(path => path.endsWith(".icns"))).toBe("icons/icon.icns");
  expect(bundle.icon).toContain("icons/icon.png");
  const ico = bundle.icon.find(path => path.endsWith(".ico"));
  expect(ico).toBe("icons/icon.ico");
  expect(bundle.windows?.nsis?.installerIcon).toBe(ico);
  expect(bundle.windows?.nsis?.uninstallerIcon).toBe(ico);
});

test("native icons match the Linked Clipboards artwork at every macOS and Windows size", () => {
  expect(brand.mark).toBe("assets/icon.svg");
  const output = mkdtempSync(join(tmpdir(), "unisync-icons-"));
  try {
    // The checked-in 512px raster is the input used for the native exports.
    generate(brand.mark, output, 512);
    expectPixels(
      "icon-512.png",
      readFileSync(join(root, "assets/icon-512.png")),
      readFileSync(join(output, "512x512.png")),
      0.5, // SVG rasterisers differ slightly at antialiased edges.
    );
    const exported = join(output, "native");
    generate("assets/icon-512.png", exported);
    const pngs = readdirSync(exported).filter(file => file.endsWith(".png"));
    expect(pngs.map(name => `icons/${name}`)).toEqual(
      expect.arrayContaining(bundle.icon.filter(path => path.endsWith(".png"))),
    );
    for (const name of pngs) {
      expectPixels(name, readFileSync(join(icons, name)), readFileSync(join(exported, name)));
    }

    const mac = icnsFrames(readFileSync(join(icons, "icon.icns")));
    const expectedMac = icnsFrames(readFileSync(join(exported, "icon.icns")));
    expect([...mac.keys()].sort()).toEqual([...expectedMac.keys()].sort());
    for (const [tag, frame] of expectedMac) {
      if (tag.startsWith("ic")) expectPixels(tag, mac.get(tag)!, frame);
      else expect(mac.get(tag), tag).toEqual(frame);
    }

    const windows = icoFrames(readFileSync(join(icons, "icon.ico")));
    const expectedWindows = icoFrames(readFileSync(join(exported, "icon.ico")));
    expect([...windows.keys()].sort()).toEqual([...expectedWindows.keys()].sort());
    for (const [size, frame] of expectedWindows) {
      expectPixels(`ICO ${size}px`, windows.get(size)!, frame);
    }
  } finally {
    rmSync(output, { recursive: true, force: true });
  }
}, 60_000);

test("the iOS light, dark and accent colors match the shared design tokens", () => {
  execFileSync(process.execPath, [join(root, "apps/ios/tools/generate-palette.mjs"), "--check"]);
});

test("desktop, Android and iOS display the same in-app artwork", () => {
  const expected = readFileSync(join(icons, "128x128@2x.png"));
  for (const path of [
    "apps/desktop/src/assets/app-icon.png",
    "apps/ios/UniSyncIOS/Assets.xcassets/UniSyncMark.imageset/UniSyncMark.png",
  ]) {
    expectPixels(path, readFileSync(join(root, path)), expected);
  }
  // The 88 dp onboarding mark exceeds 256 px on high-density Android screens.
  expectPixels(
    "Android mark",
    readFileSync(join(root, "apps/android/app/src/main/res/drawable-nodpi/unisync_mark.png")),
    readFileSync(join(root, "assets/icon-512.png")),
  );
});

test("the macOS tray uses its separate monochrome template", () => {
  expect(brand.trayTemplate).toBe("assets/icon-tray.svg");
  const output = mkdtempSync(join(tmpdir(), "unisync-tray-"));
  try {
    generate(brand.trayTemplate, output, 32);
    expectPixels("tray.png", readFileSync(join(icons, "tray.png")), readFileSync(join(output, "32x32.png")));
    const rust = readFileSync(join(desktop, "src-tauri/src/lib.rs"), "utf8");
    expect(rust).toMatch(/icon_templated\([^;]*"\.\.\/icons\/tray\.png"/);
    expect(rust).toContain("tray.icon(app.default_window_icon()");
  } finally {
    rmSync(output, { recursive: true, force: true });
  }
}, 15_000);
