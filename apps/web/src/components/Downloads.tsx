import { useEffect, useState } from "react";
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
  Icon: SolarIconComponent;
}> = [
  {
    name: "macOS",
    format: "DMG disk image",
    ext: /\.dmg$/i,
    Icon: LaptopIcon,
  },
  {
    name: "Windows",
    format: "EXE installer",
    ext: /\.exe$/i,
    Icon: MonitorIcon,
  },
  {
    name: "Linux",
    format: "AppImage / Debian package",
    ext: /\.(AppImage|deb)$/i,
    Icon: MonitorIcon,
  },
  {
    name: "Android",
    format: "APK package",
    ext: /\.apk$/i,
    Icon: SmartphoneIcon,
  },
  {
    name: "iOS & iPadOS",
    format: "iOS app",
    ext: /ios.*\.(zip|ipa)$/i,
    Icon: TabletIcon,
  },
  {
    name: "Browser extension",
    format: "Chrome · Edge · Firefox",
    ext: /extension.*\.zip$/i,
    Icon: GlobeIcon,
  },
];

export function Downloads() {
  const [assets, setAssets] = useState<{ name: string; url: string }[]>([]),
    [status, message] = useState("");
  const [checked, setChecked] = useState(false);
  const [checking, setChecking] = useState(true);

  useEffect(() => {
    const controller = new AbortController();
    void find(controller.signal);
    return () => controller.abort();
  }, []);

  async function find(signal?: AbortSignal) {
    setChecking(true);
    message("Checking releases…");
    try {
      const response = await fetch(
        "https://api.github.com/repos/prabeshbhetwal/unisync/releases/latest",
        { credentials: "omit", referrerPolicy: "no-referrer", signal },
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
      setChecked(true);
      message(
        files.length
          ? "Showing published assets for " + release.tag_name
          : "This release has no published installers.",
      );
    } catch {
      if (signal?.aborted) return;
      message(
        "Could not check available installers. Try again or open GitHub Releases.",
      );
    } finally {
      if (!signal?.aborted) setChecking(false);
    }
  }
  return (
    <section className="page">
      <div className="page-icon">
        <ArchiveIcon size={20} active />
      </div>
      <h1>Downloads</h1>
      <p>UniSync on every screen. Free and open source (GPL-3.0).</p>
      <div className="actions">
        {!checked && !checking && (
          <button type="button" className="btn pri" onClick={() => void find()}>
            Check again
          </button>
        )}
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
        {platforms.map(({ name, format, ext, Icon }) => (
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
            {checked && !assets.some((a) => ext.test(a.name)) && (
              <p>No installer in the latest release.</p>
            )}
          </article>
        ))}
      </div>
    </section>
  );
}
