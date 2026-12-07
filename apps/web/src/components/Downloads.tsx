import { useState } from "react";
import {
  AppWindow,
  Apple,
  ArrowUpRight,
  Globe,
  Laptop,
  Monitor,
  PackageOpen,
  Smartphone,
} from "lucide-react";
const repo = "https://github.com/prabeshbhetwal/unisync";
const platforms = [
  {
    name: "macOS",
    format: "DMG disk image",
    ext: /\.dmg$/i,
    folder: "desktop",
    Icon: Apple,
  },
  {
    name: "Windows",
    format: "EXE installer",
    ext: /\.exe$/i,
    folder: "desktop",
    Icon: AppWindow,
  },
  {
    name: "Linux",
    format: "AppImage / Debian package",
    ext: /\.(AppImage|deb)$/i,
    folder: "desktop",
    Icon: Laptop,
  },
  {
    name: "Android",
    format: "APK package",
    ext: /\.apk$/i,
    folder: "android",
    Icon: Smartphone,
  },
  {
    name: "iOS",
    format: "XCFramework & SwiftUI app",
    ext: /ios.*\.(zip|ipa)$/i,
    folder: "ios",
    Icon: Monitor,
  },
  {
    name: "Browser extension",
    format: "Chrome · Edge · Firefox (MV3 zip)",
    ext: /extension.*\.zip$/i,
    folder: "extension",
    Icon: Globe,
  },
];
export function Downloads() {
  const [assets, setAssets] = useState<{ name: string; url: string }[]>([]),
    [status, message] = useState("");
  async function find() {
    message("Checking releases…");
    try {
      const response = await fetch(
        "https://api.github.com/repos/prabeshbhetwal/unisync/releases/latest",
        { credentials: "omit", referrerPolicy: "no-referrer" },
      );
      if (!response.ok) throw Error();
      const release = await response.json();
      const files = release.assets
        .filter((a: { browser_download_url: string }) =>
          a.browser_download_url.startsWith(repo + "/releases/download/"),
        )
        .map((a: { name: string; browser_download_url: string }) => ({
          name: a.name,
          url: a.browser_download_url,
        }));
      setAssets(files);
      message(
        files.length
          ? "Showing published assets for " + release.tag_name
          : "This release has no published installers.",
      );
    } catch {
      message(
        "Release assets are unavailable here. Open GitHub Releases to check available builds.",
      );
    }
  }
  return (
    <section className="page">
      <div className="page-icon">
        <PackageOpen />
      </div>
      <h1>Apps &amp; Downloads</h1>
      <p>
        UniSync on every screen. 100% free and open source under
        GPL-3.0-or-later. $0 forever.
      </p>
      <div className="actions">
        <button onClick={find}>Find published installers</button>
        <a href={repo + "/releases"} target="_blank" rel="noreferrer">
          GitHub Releases <ArrowUpRight />
        </a>
        <a
          href={repo + "/releases/latest/download/appcast.xml"}
          target="_blank"
          rel="noreferrer"
        >
          Sparkle Appcast <ArrowUpRight />
        </a>
      </div>
      <p role="status">{status}</p>
      <div className="platforms">
        {platforms.map(({ name, format, ext, folder, Icon }) => (
          <article className="panel" key={name}>
            <Icon />
            <h2>{name}</h2>
            <p>{format}</p>
            {assets
              .filter((a) => ext?.test(a.name))
              .map((a) => (
                <a key={a.url} href={a.url}>
                  {a.name}
                  <ArrowUpRight />
                </a>
              ))}
            <a
              href={repo + "/tree/main/apps/" + folder}
              target="_blank"
              rel="noreferrer"
            >
              View source <ArrowUpRight />
            </a>
          </article>
        ))}
      </div>
    </section>
  );
}
