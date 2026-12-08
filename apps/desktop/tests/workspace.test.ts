import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  bestLocalAddress,
  CircleHub,
  computePinRotationDelayMs,
  deviceInitials,
  extractDroppedPaths,
  formatCountdown,
  hasFileDragPayload,
  middleTruncatePath,
  PairingRequest,
  peerPresenceSummary,
  PIN_ROTATION_DEFAULT_SECS,
  QR_OFFER_DEFAULT_SECS,
  SendFilesPage,
  Settings,
  shouldAutoRotatePin,
  sortCirclePeers,
  sortNearbyPeers,
} from "../src/workspace";
import type {
  Appearance,
  DiscoveredPeerDto,
  FileTransferDto,
  PeerDto,
  StatusDto,
} from "../src/types";

function makePeer(overrides: Partial<PeerDto> = {}): PeerDto {
  return {
    device_id: "dev-self",
    device_name: "Studio Mac",
    platform: "macOS",
    is_self: true,
    connected: true,
    transport_tier: null,
    iroh_node_id: "node-self-123456",
    endpoints: ["192.168.10.20:51820"],
    seen_on_lan: false,
    last_seen_ms: null,
    last_connected_ms: null,
    last_error: null,
    next_retry_ms: null,
    direct_lookup_ready: false,
    direct_close_reason: null,
    iroh_lookup_ready: false,
    iroh_close_reason: null,
    ...overrides,
  };
}

function makeStatus(overrides: Partial<StatusDto> = {}): StatusDto {
  return {
    device_id: "dev-self",
    device_name: "Studio Mac",
    platform: "macOS",
    app_version: "0.3.0",
    circle_id: "circle-synthetic-00112233",
    circle_epoch: 4,
    quic_addr: "0.0.0.0:51820",
    iroh_node_id: "iroh-synthetic-node-987654",
    capture_enabled: true,
    setup_completed: true,
    hotkey: "CmdOrCtrl+Shift+V",
    local_only_delete: false,
    autostart: false,
    url_previews_enabled: false,
    incoming_sync_toasts: true,
    auto_accept_files: true,
    download_dir: "/synthetic/users/demo/Downloads/UniSync",
    media_ttl_days: 7,
    max_storage_mb: 2048,
    sparkle_backend: "Sparkle 2",
    sparkle_feed_url: "https://example.invalid/appcast.xml",
    auto_check_updates: true,
    mcp_running: false,
    mcp_addr: null,
    mcp_token: null,
    relay_url: null,
    excluded_apps: ["Keychain Access"],
    all_tags: [],
    peers: [
      makePeer(),
      makePeer({
        device_id: "dev-lan",
        device_name: "Lab Workstation",
        platform: "Windows",
        is_self: false,
        connected: true,
        transport_tier: "Lan",
        direct_lookup_ready: true,
        iroh_lookup_ready: true,
      }),
      makePeer({
        device_id: "dev-seen",
        device_name: "PocketPhone",
        platform: "Android",
        is_self: false,
        connected: false,
        transport_tier: null,
        seen_on_lan: true,
        direct_lookup_ready: true,
      }),
      makePeer({
        device_id: "dev-offline",
        device_name: "Archive-02",
        platform: "Linux",
        is_self: false,
        connected: false,
        transport_tier: null,
        seen_on_lan: false,
        last_seen_ms: Date.now() - 15 * 60 * 1000,
      }),
    ],
    nearby_pairing: null,
    theme: "dark",
    accent: "indigo",
    density: "comfortable",
    capture_now_available: true,
    native_clipboard: true,
    remote_arrivals: true,
    ...overrides,
  };
}

const noopRun = async () => true;
const noopNotify = () => {};
const defaultAppearance: Appearance = {
  theme: "dark",
  accent: "indigo",
  density: "comfortable",
};

describe("workspace pure helpers", () => {
  test("deviceInitials generates crisp initials for varied synthetic names", () => {
    expect(deviceInitials("Studio Mac")).toBe("SM");
    expect(deviceInitials("PocketPhone")).toBe("PP");
    expect(deviceInitials("Archive-02")).toBe("A0");
    expect(deviceInitials("Alex's Tablet")).toBe("AT");
    expect(deviceInitials("Workstation")).toBe("WO");
    expect(deviceInitials("")).toBe("?");
  });

  test("sortNearbyPeers excludes paired peers, deduplicates, and prioritizes approval-capable devices", () => {
    const discovered: DiscoveredPeerDto[] = [
      {
        device_id: "dev-lan",
        device_name: "Lab Workstation",
        platform: "Windows",
        addr: "192.168.10.21:51820",
        iroh_node_id: null,
        supports_nearby_pairing: true,
      },
      {
        device_id: "unpaired-b",
        device_name: "Zeta Desk",
        platform: "Linux",
        addr: "192.168.10.30:51820",
        iroh_node_id: null,
        supports_nearby_pairing: false,
      },
      {
        device_id: "unpaired-a",
        device_name: "Beta Book",
        platform: "macOS",
        addr: "192.168.10.31:51820",
        iroh_node_id: null,
        supports_nearby_pairing: true,
      },
      {
        device_id: "unpaired-a",
        device_name: "Beta Book",
        platform: "macOS",
        addr: "192.168.10.31:51820",
        iroh_node_id: null,
        supports_nearby_pairing: true,
      },
      {
        device_id: "unpaired-c",
        device_name: "Alpha Pad",
        platform: "iOS",
        addr: "192.168.10.32:51820",
        iroh_node_id: null,
        supports_nearby_pairing: true,
      },
    ];
    const sorted = sortNearbyPeers(discovered, new Set(["dev-lan"]));
    expect(sorted.map(peer => peer.device_id)).toEqual([
      "unpaired-c",
      "unpaired-a",
      "unpaired-b",
    ]);
  });

  test("sortCirclePeers & peerPresenceSummary keep presence truthful", () => {
    const status = makeStatus();
    const sorted = sortCirclePeers(status.peers);
    expect(sorted.map(p => p.device_id)).toEqual([
      "dev-self",
      "dev-lan",
      "dev-seen",
      "dev-offline",
    ]);

    const lan = peerPresenceSummary(sorted[1]);
    expect(lan.statusLabel).toBe("LAN");
    expect(lan.detail).toContain("Online on LAN");

    const seen = peerPresenceSummary(sorted[2]);
    expect(seen.statusLabel).toBe("Seen on LAN");
    expect(seen.detail).not.toContain("Online");

    const offline = peerPresenceSummary(sorted[3], Date.now());
    expect(offline.statusLabel).toBe("Offline");
    expect(offline.detail).toContain("Last seen");
  });

  test("extractDroppedPaths and hasFileDragPayload support native paths and file:// URIs", () => {
    expect(hasFileDragPayload({ types: ["Files"], files: [] })).toBe(true);
    expect(hasFileDragPayload({ types: ["text/uri-list"], files: [] })).toBe(true);
    expect(hasFileDragPayload({ types: ["text/plain"], files: [] })).toBe(false);

    const extracted = extractDroppedPaths({
      files: [{ path: "/synthetic/docs/brief.pdf" }, { path: "/synthetic/docs/brief.pdf" }],
      uriList: [
        "# comment line",
        "file:///synthetic/media/clip%2001.png",
        "file:///C:/Synthetic/Archive/deck.zip",
        "https://example.invalid/ignored",
      ].join("\n"),
    });
    expect(extracted).toEqual([
      "/synthetic/docs/brief.pdf",
      "/synthetic/media/clip 01.png",
      "C:/Synthetic/Archive/deck.zip",
    ]);
  });

  test("middleTruncatePath preserves file extension", () => {
    const res = middleTruncatePath(
      "/synthetic/workspace/exports/very-long-quarterly-architecture-report-2026.pdf",
      28,
    );
    expect(res.displayName.endsWith(".pdf")).toBe(true);
    expect(res.displayName.length).toBeLessThanOrEqual(28);
    expect(res.parent).toBe("…/workspace/exports");
  });

  test("PIN auto-rotation policy enforces active tab, visibility, and lockout guards", () => {
    expect(PIN_ROTATION_DEFAULT_SECS).toBe(30);
    expect(QR_OFFER_DEFAULT_SECS).toBe(180);
    expect(formatCountdown(30)).toBe("0:30");
    expect(formatCountdown(180)).toBe("3:00");
    expect(computePinRotationDelayMs(10_000 + 30_000, 10_000)).toBe(30_080);
    expect(computePinRotationDelayMs(5_000, 10_000)).toBe(250);

    expect(
      shouldAutoRotatePin({
        offerMode: "Pin6",
        visible: true,
        lockedOut: false,
        pausedAfterJoin: false,
        error: null,
      }),
    ).toBe(true);
    expect(
      shouldAutoRotatePin({
        offerMode: "QrSecret",
        visible: true,
        lockedOut: false,
        pausedAfterJoin: false,
        error: null,
      }),
    ).toBe(false);
    expect(
      shouldAutoRotatePin({
        offerMode: "Pin6",
        visible: false,
        lockedOut: false,
        pausedAfterJoin: false,
        error: null,
      }),
    ).toBe(false);
    expect(
      shouldAutoRotatePin({
        offerMode: "Pin6",
        visible: true,
        lockedOut: true,
        pausedAfterJoin: false,
        error: null,
      }),
    ).toBe(false);
    expect(
      shouldAutoRotatePin({
        offerMode: "Pin6",
        visible: true,
        lockedOut: false,
        pausedAfterJoin: true,
        error: null,
      }),
    ).toBe(false);
  });

  test("bestLocalAddress prefers offer listen_addr then self endpoint then quic_addr", () => {
    const status = makeStatus();
    expect(bestLocalAddress(status)).toBe("192.168.10.20:51820");
    expect(
      bestLocalAddress(status, {
        mode: "Pin6",
        pin6: "123456",
        qr_uri: null,
        expires_at_ms: Date.now() + 30_000,
        listen_addr: "192.168.10.99:51820",
      }),
    ).toBe("192.168.10.99:51820");
  });
});

describe("workspace SSR regressions", () => {
  test("CircleHub places Nearby on this network first, shows connection address & copy controls, and displays pending approval", () => {
    const status = makeStatus({
      nearby_pairing: {
        request_id: "req-1",
        device_name: "Alpha Pad",
        platform: "iOS",
        verification_code: "654321",
        expires_at_ms: Date.now() + 45_000,
        incoming: false,
      },
    });
    const nearby: DiscoveredPeerDto[] = [
      {
        device_id: "unpaired-alpha",
        device_name: "Alpha Pad",
        platform: "iOS",
        addr: "192.168.10.44:51820",
        iroh_node_id: null,
        supports_nearby_pairing: true,
      },
    ];
    const html = renderToStaticMarkup(
      React.createElement(CircleHub, {
        status,
        nearby,
        run: noopRun,
        notify: noopNotify,
        pairOnOpen: false,
      }),
    );

    const nearbyIdx = html.indexOf("Nearby on this network");
    const addIdx = html.indexOf("Add a device");
    const devicesIdx = html.indexOf("Your devices");
    expect(nearbyIdx).toBeGreaterThan(-1);
    expect(addIdx).toBeGreaterThan(nearbyIdx);
    expect(devicesIdx).toBeGreaterThan(addIdx);

    expect(html).toContain("Alpha Pad");
    expect(html).toContain("654 321");
    expect(html).toContain("Connection address");
    expect(html).toContain("192.168.10.20:51820");
    expect(html).toContain("Copy address");
    expect(html).toContain("Copy ID");
    expect(html).toContain(">Windows · Online on LAN<");
    expect(html).toContain(">Android · Seen on LAN<");
    expect(html).not.toMatch(/<small[^>]*>[^<]*Direct lookup ready/);
  });

  test("SendFilesPage renders centered dropzone with nativeDragActive highlight, avatar initials & statuses, and compact receive bar", () => {
    const status = makeStatus();
    const transfers: FileTransferDto[] = [];
    const activeHtml = renderToStaticMarkup(
      React.createElement(SendFilesPage, {
        status,
        transfers,
        droppedPaths: [],
        clearDroppedPaths: () => {},
        nativeDragActive: true,
        run: noopRun,
        notify: noopNotify,
      }),
    );
    expect(activeHtml).toContain('data-drag-active="true"');
    expect(activeHtml).toContain("Release to add to transfer queue");
    expect(activeHtml).toContain("Quick Save from Circle");
    expect(activeHtml).toContain("LW");
    expect(activeHtml).toContain("PP");
    expect(activeHtml).toContain("A0");
    expect(activeHtml).toContain("Lab Workstation");
    expect(activeHtml).toContain("Seen on LAN");
    expect(activeHtml).toContain("Offline");

    const idleHtml = renderToStaticMarkup(
      React.createElement(SendFilesPage, {
        status,
        transfers,
        droppedPaths: [],
        clearDroppedPaths: () => {},
        nativeDragActive: false,
        run: noopRun,
        notify: noopNotify,
      }),
    );
    expect(idleHtml).toContain('data-drag-active="false"');
    expect(idleHtml).toContain("Drop files or folders here");
  });

  test("Settings renders responsive multi-column layout and preserves all sections", () => {
    const html = renderToStaticMarkup(
      React.createElement(Settings, {
        status: makeStatus(),
        appearance: defaultAppearance,
        changeAppearance: () => {},
        updateInfo: null,
        updateProgress: null,
        checkingUpdate: false,
        installingUpdate: false,
        onCheckUpdates: async () => {},
        onInstallUpdate: async () => {},
        run: noopRun,
        notify: noopNotify,
        removeUnpinned: () => {},
      }),
    );
    expect(html).toContain("ws-settings-page");
    expect(html).toContain("ws-settings-columns");
    expect(html).toContain("Appearance");
    expect(html).toContain("Device &amp; Sync");
    expect(html).toContain("Privacy &amp; ignored apps");
    expect(html).toContain("Software Updates (Sparkle)");
    expect(html).toContain("Keyboard shortcuts");
    expect(html).toContain("AI / MCP Server &amp; Plugins");
    expect(html).toContain("Data, retention &amp; backup");
  });

  test("PairingRequest renders verification code digits and expiry text", () => {
    const html = renderToStaticMarkup(
      React.createElement(PairingRequest, {
        prompt: {
          request_id: "req-42",
          device_name: "Alpha Pad",
          platform: "iOS",
          verification_code: "918273",
          expires_at_ms: Date.now() + 55_000,
          incoming: true,
        },
        run: noopRun,
      }),
    );
    expect(html).toContain("Pair with Alpha Pad?");
    expect(html).toContain("ws-pairing-code-boxes");
    expect(html).toContain("Approval window expires in");
  });

  test("workspace.css respects tokens, container queries, reduced motion, and avoids transition: all", () => {
    const css = readFileSync(resolve(import.meta.dir, "../src/workspace.css"), "utf8");
    const stripped = css.replace(/\/\*[\s\S]*?\*\//g, "");
    expect(stripped).toContain("@container (min-width: 720px)");
    expect(stripped).toContain("@media (prefers-reduced-motion: reduce)");
    expect(stripped).toContain('[data-drag-active="true"]');
    expect(stripped).toContain(".work-page.settings-page.ws-settings-page .section");
    expect(stripped).toContain("max-width: none;");
    expect(stripped).not.toMatch(/transition\s*:\s*all/i);
  });
});
