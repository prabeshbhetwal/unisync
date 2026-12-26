import { useState } from "react";
import {
  ArchiveIcon,
  ArrowUpRightIcon,
  GlobeIcon,
  LaptopIcon,
  MonitorIcon,
  SmartphoneIcon,
  TabletIcon,
  type SolarIconComponent,
} from "../icons";

const repo = "https://github.com/prabeshbhetwal/unisync";

const platforms: ReadonlyArray<{
  name: string;
  format: string;
  ext: RegExp;
  folder: string;
  Icon: SolarIconComponent;
}> = [
  {
    name: "macOS",
    format: "DMG disk image",
    ext: /\.dmg$/i,
    folder: "desktop",
    Icon: LaptopIcon,
  },
  {
    name: "Windows",
    format: "EXE installer",
    ext: /\.exe$/i,
    folder: "desktop",
    Icon: MonitorIcon,
  },
  {
    name: "Linux",
    format: "AppImage / Debian package",
    ext: /\.(AppImage|deb)$/i,
    folder: "desktop",
    Icon: MonitorIcon,
  },
  {
    name: "Android",
    format: "APK package",
    ext: /\.apk$/i,
    folder: "android",
    Icon: SmartphoneIcon,
  },
  {
    name: "iOS & iPadOS",
    format: "iOS app",
    ext: /ios.*\.(zip|ipa)$/i,
    folder: "ios",
    Icon: TabletIcon,
  },
  {
    name: "Browser extension",
    format: "Chrome · Edge · Firefox",
    ext: /extension.*\.zip$/i,
    folder: "extension",
    Icon: GlobeIcon,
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
      const rawAssets = Array.isArray(release?.assets) ? release.assets : [];
      const files = rawAssets
        .filter((a: { browser_download_url?: string }) =>
          typeof a?.browser_download_url === "string" &&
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
        <ArchiveIcon size={20} active />
      </div>
      <h1>Apps &amp; Downloads</h1>
      <p>UniSync on every screen. Free and open source (GPL-3.0).</p>
      <div className="actions">
        <button type="button" className="btn pri" onClick={find}>
          Find published installers
        </button>
        <a
          className="btn"
          href={repo + "/releases"}
          target="_blank"
          rel="noreferrer"
        >
          GitHub Releases <ArrowUpRightIcon size={13} />
        </a>
      </div>
      {status && (
        <p role="status" className="muted" style={{ marginTop: 10 }}>
          {status}
        </p>
      )}
      <div className="platforms">
        {platforms.map(({ name, format, ext, folder, Icon }) => (
          <article className="panel" key={name}>
            <Icon size={20} active />
            <h2>{name}</h2>
            <p>{format}</p>
            {assets
              .filter((a) => ext?.test(a.name))
              .map((a) => (
                <a key={a.url} href={a.url}>
                  {a.name}
                  <ArrowUpRightIcon size={13} />
                </a>
              ))}
            <a
              href={repo + "/tree/main/apps/" + folder}
              target="_blank"
              rel="noreferrer"
            >
              View source <ArrowUpRightIcon size={13} />
            </a>
          </article>
        ))}
      </div>
    </section>
  );
}
