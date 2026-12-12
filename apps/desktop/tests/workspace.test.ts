import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ClipCard, colorContrast, Inspector, type ClipActions } from "../src/clips";
import { computeRangeSelection, historySectionFor, promoteClipInList } from "../src/history";
import {
  applyPinInputEdit,
  bestLocalAddress,
  buildClipboardPolicy,
  CircleHub,
  clipboardPoliciesEqual,
  computePinRotationDelayMs,
  defaultLimitMibForPlatform,
  describeClipboardPolicy,
  deviceInitials,
  extractDroppedPaths,
  formatCountdown,
  formatPolicyLimit,
  hasFileDragPayload,
  limitBytesToMibInput,
  MIB_BYTES,
  middleTruncatePath,
  PairingRequest,
  parseLimitMibInput,
  parseReleaseNotes,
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
  PasteItemDto,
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
    automatic_clipboard_sync: true,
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
    clipboard_download_policy: {
      local: { mode: "size_limit", limit_bytes: 50 * MIB_BYTES },
      shared: null,
      effective: { mode: "size_limit", limit_bytes: 50 * MIB_BYTES },
      uses_shared: false,
    },
    ...overrides,
  };
}

function makeClip(overrides: Partial<PasteItemDto> = {}): PasteItemDto {
  return {
    id: "clip-synthetic-1",
    origin_device_id: "dev-lan",
    origin_device_name: "Lab Workstation",
    created_ms: Date.now() - 60_000,
    updated_ms: Date.now() - 60_000,
    primary_type: "File",
    preview_text: "archive.zip",
    html_content: null,
    rich_source: null,
    source_app_id: null,
    source_app_name: "Explorer",
    is_code_snippet: false,
    code_language: null,
    color_info: null,
    is_pinned: false,
    tags: [],
    ocr_text: null,
    url_title: null,
    total_size_bytes: 150 * MIB_BYTES,
    file_name: "archive.zip",
    file_entries: [{ relative_path: "archive.zip", size_bytes: 150 * MIB_BYTES, is_dir: false }],
    thumbnail_data_url: null,
    image_width: null,
    image_height: null,
    mime_type: "application/zip",
    blob_cached_locally: false,
    kept_offline: false,
    ...overrides,
  };
}

const noopClipActions: ClipActions = {
  copy: () => {},
  pin: () => {},
  remove: () => {},
  notify: () => {},
  refresh: () => {},
};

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
    expect(lan.statusLabel).toBe("Online");
    expect(lan.detail).toBe("Windows · Online");

    const seen = peerPresenceSummary(sorted[2]);
    expect(seen.statusLabel).toBe("Nearby");
    expect(seen.detail).toBe("Android · Nearby on this network");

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

  test("clipboard download policy helpers match core defaults, formatting, and validation", () => {
    expect(defaultLimitMibForPlatform("Windows")).toBe(100);
    expect(defaultLimitMibForPlatform("macOS")).toBe(50);
    expect(defaultLimitMibForPlatform("Linux")).toBe(25);
    expect(defaultLimitMibForPlatform("Android")).toBe(10);
    expect(defaultLimitMibForPlatform("iOS")).toBe(5);

    expect(formatPolicyLimit(100 * MIB_BYTES)).toBe("100 MB");
    expect(formatPolicyLimit(1024 * MIB_BYTES)).toBe("1 GB");
    expect(describeClipboardPolicy({ mode: "off", limit_bytes: 0 })).toBe("Off (history only)");
    expect(describeClipboardPolicy({ mode: "text_only", limit_bytes: 0 })).toBe("Text and links only");
    expect(describeClipboardPolicy({ mode: "size_limit", limit_bytes: 25 * MIB_BYTES })).toBe(
      "Text + attachments up to 25 MB",
    );

    expect(limitBytesToMibInput(50 * MIB_BYTES, "Windows")).toBe("50");
    expect(limitBytesToMibInput(0, "Windows")).toBe("100");

    expect(buildClipboardPolicy("off", "999")).toEqual({
      policy: { mode: "off", limit_bytes: 0 },
      error: null,
    });
    expect(buildClipboardPolicy("text_only", "100")).toEqual({
      policy: { mode: "text_only", limit_bytes: 0 },
      error: null,
    });
    expect(buildClipboardPolicy("size_limit", "25")).toEqual({
      policy: { mode: "size_limit", limit_bytes: 25 * MIB_BYTES },
      error: null,
    });
    expect(buildClipboardPolicy("size_limit", "0").policy).toBeNull();
    expect(parseLimitMibInput("-5").error).toBeTruthy();
    expect(parseLimitMibInput("abc").error).toBeTruthy();
    expect(
      clipboardPoliciesEqual(
        { mode: "size_limit", limit_bytes: 10 * MIB_BYTES },
        { mode: "size_limit", limit_bytes: 10 * MIB_BYTES },
      ),
    ).toBe(true);
  });

  test("applyPinInputEdit handles click-and-type overwrite, non-digits, deletion, and 6-digit paste", () => {
    expect(applyPinInputEdit("", 0, "4")).toEqual({ nextValue: "4", nextFocus: 1 });
    // Clicking filled slot 1 ('2') and typing '9' replaces slot 1 without overwriting slot 2 ('3')
    expect(applyPinInputEdit("123456", 1, "29")).toEqual({ nextValue: "193456", nextFocus: 2 });
    expect(applyPinInputEdit("123456", 1, "92")).toEqual({ nextValue: "193456", nextFocus: 2 });
    // Typing a letter into a filled box keeps the existing digit intact
    expect(applyPinInputEdit("123456", 2, "a")).toEqual({ nextValue: "123456", nextFocus: 2 });
    // Clearing a slot preserves remaining digits
    expect(applyPinInputEdit("123456", 5, "")).toEqual({ nextValue: "12345", nextFocus: 5 });
    // Pasting a full 6-digit PIN populates all slots cleanly
    expect(applyPinInputEdit("12", 2, "654321")).toEqual({ nextValue: "654321", nextFocus: 5 });
  });

  test("computeRangeSelection builds forward/reverse spans and supports shrinking against baseSelection", () => {
    const items = [{ id: "a" }, { id: "b" }, { id: "c" }, { id: "d" }];
    // Forward span from a to c
    expect(computeRangeSelection({ items, anchorId: "a", targetId: "c", baseSelection: [] })).toEqual([
      "a",
      "b",
      "c",
    ]);
    // Shrinking back from c to b against empty base drops c cleanly
    expect(computeRangeSelection({ items, anchorId: "a", targetId: "b", baseSelection: [] })).toEqual([
      "a",
      "b",
    ]);
    // Reverse span from d to b preserves anchor-first order
    expect(computeRangeSelection({ items, anchorId: "d", targetId: "b", baseSelection: [] })).toEqual([
      "d",
      "c",
      "b",
    ]);
    // Preserves pre-existing base selection outside the span
    expect(computeRangeSelection({ items, anchorId: "b", targetId: "c", baseSelection: ["d"] })).toEqual([
      "d",
      "b",
      "c",
    ]);
  });

  test("colorContrast returns accurate WCAG 2.2 ratios and grades", () => {
    const black = colorContrast({ hex: "#000000", r: 0, g: 0, b: 0, a: 255 });
    expect(black.vsWhite).toBeCloseTo(21, 1);
    expect(black.whiteGrade).toBe("AAA");
    expect(black.blackGrade).toBe("Fail");

    const white = colorContrast({ hex: "#FFFFFF", r: 255, g: 255, b: 255, a: 255 });
    expect(white.vsWhite).toBe(1);
    expect(white.whiteGrade).toBe("Fail");
    expect(white.vsBlack).toBeGreaterThan(19);
    expect(white.blackGrade).toBe("AAA");
  });

  test("promoteClipInList and historySectionFor promote older clips to Today index 0 without duplication", () => {
    const now = new Date(2026, 6, 15, 14, 30, 0).getTime();
    const yesterday = now - 24 * 60 * 60 * 1000;
    const pinnedOld = makeClip({
      id: "pinned-old",
      is_pinned: true,
      created_ms: yesterday - 10_000,
      updated_ms: yesterday - 10_000,
    });
    const pinnedNew = makeClip({
      id: "pinned-new",
      is_pinned: true,
      created_ms: now - 5_000,
      updated_ms: now - 5_000,
    });
    const todayClip = makeClip({
      id: "today-clip",
      is_pinned: false,
      created_ms: now - 2_000,
      updated_ms: now - 2_000,
    });
    const yesterdayClip = makeClip({
      id: "yesterday-clip",
      is_pinned: false,
      created_ms: yesterday,
      updated_ms: yesterday,
    });

    expect(historySectionFor(yesterdayClip, now)).toBe("Yesterday");
    expect(historySectionFor(todayClip, now)).toBe("Today");
    expect(historySectionFor(pinnedOld, now)).toBe("Pinned");

    // Promote yesterday's unpinned clip to now: stays unpinned (after pinned), beats todayClip, groups under Today.
    const bumpedYesterday: PasteItemDto = { ...yesterdayClip, updated_ms: now };
    expect(historySectionFor(bumpedYesterday, now)).toBe("Today");
    const afterUnpinned = promoteClipInList(
      [pinnedNew, pinnedOld, todayClip, yesterdayClip],
      bumpedYesterday,
    );
    expect(afterUnpinned.map(c => c.id)).toEqual([
      "pinned-new",
      "pinned-old",
      "yesterday-clip",
      "today-clip",
    ]);

    // Promote older pinned clip to now + 1000: moves to index 0 among pinned items with no duplicate.
    const bumpedPinned: PasteItemDto = { ...pinnedOld, updated_ms: now + 1000 };
    const afterPinned = promoteClipInList(afterUnpinned, bumpedPinned);
    expect(afterPinned.map(c => c.id)).toEqual([
      "pinned-old",
      "pinned-new",
      "yesterday-clip",
      "today-clip",
    ]);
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
    expect(html).toContain("Pair manually with device address");
    expect(html).toContain("192.168.10.20:51820");
    expect(html).toContain("Copy address");
    expect(html).toContain("Copy ID");
    expect(html).toContain(">Windows · Online<");
    expect(html).toContain(">Android · Nearby on this network<");
    expect(html).not.toContain("Signed epoch");
    expect(html).not.toContain("Copy iroh Node ID");
    expect(html).not.toContain("Address or iroh Node ID");
    expect(html).not.toContain("Circle circle-synth");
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
    expect(activeHtml).toContain("<h1>File Transfers</h1>");
    expect(activeHtml).toContain("Send and receive files and folders directly with paired devices.");
    expect(activeHtml).toContain("No transfers yet. Drop files or folders above to send, or incoming transfers from your Circle will appear here.");
    expect(activeHtml).not.toContain("Send Files");
    expect(activeHtml).toContain('data-drag-active="true"');
    expect(activeHtml).toContain("Release to add to transfer queue");
    expect(activeHtml).toContain("Quick Save from Circle");
    expect(activeHtml).toContain('class="ws-receive-bar"');
    expect(activeHtml).toContain("Open receive folder");
    expect(activeHtml).toContain("Change…");
    expect(activeHtml).not.toContain("Receive settings");
    expect(activeHtml).not.toContain("ws-receive-menu");
    expect(activeHtml).toContain("LW");
    expect(activeHtml).toContain("PP");
    expect(activeHtml).toContain("A0");
    expect(activeHtml).toContain("Lab Workstation");
    expect(activeHtml).toContain("Nearby");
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

    const unpairedHtml = renderToStaticMarkup(
      React.createElement(SendFilesPage, {
        status: makeStatus({ peers: status.peers.filter(p => p.is_self) }),
        transfers,
        droppedPaths: [],
        clearDroppedPaths: () => {},
        nativeDragActive: false,
        run: noopRun,
        notify: noopNotify,
      }),
    );
    expect(unpairedHtml).toContain("Pair a device in Device Circle to send or receive files.");
  });

  test("Desktop sidebar navigation and tray menu label File Transfers consistently", () => {
    const appSource = readFileSync(resolve(import.meta.dir, "../src/App.tsx"), "utf8");
    expect(appSource).toContain('{ label: "Transfers", Icon: ArrowLeftRight');
    expect(appSource).not.toContain("Send Files");

    const traySource = readFileSync(resolve(import.meta.dir, "../src-tauri/src/lib.rs"), "utf8");
    expect(traySource).toContain('MenuItem::with_id(app, "send", "File Transfers…"');
    expect(traySource).not.toContain("Send Files");
  });

  test("Settings renders streamlined 5-section layout without Sparkle/Appcast clutter", () => {
    const html = renderToStaticMarkup(
      React.createElement(Settings, {
        status: makeStatus(),
        appearance: defaultAppearance,
        changeAppearance: () => {},
        updateInfo: {
          current_version: "0.5.1",
          latest_version: "0.5.1",
          update_available: false,
          feed_url: "https://example.invalid/appcast.xml",
          backend: "Automatic updates (macOS)",
          native_sparkle_active: true,
          signature_verification_ready: true,
          release_notes: null,
          pub_date: null,
          download_url: null,
          download_size_bytes: null,
          ed_signature: null,
          sha256: null,
        },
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
    expect(html).toContain("General");
    expect(html).toContain("Appearance");
    expect(html).toContain('<span data-text="Dark">Dark</span>');
    expect(html).toContain("Sync &amp; Clipboard");
    expect(html).toContain("Save clipboard history");
    expect(html).toContain("Sync clipboard with paired devices");
    expect(html).toContain('aria-label="Automatic clipboard sync" checked=""');
    expect(html).toContain("Automatic paste &amp; downloads");
    expect(html).toContain("Apply to all paired devices");
    expect(html).toContain("Off (history only)");
    expect(html).toContain("Text and links only");
    expect(html).toContain("Text + attachments up to limit");
    expect(html).toContain("Privacy");
    expect(html).toContain("Software Updates");
    expect(html).toContain("Advanced");
    expect(html).toContain("ws-advanced-details");
    // Removed internal/developer clutter from primary consumer Settings
    expect(html).not.toContain("Software Updates (Sparkle)");
    expect(html).not.toContain("Sparkle Appcast feed URL");
    expect(html).not.toContain("Save Feed URL");
    expect(html).not.toContain("Ed25519 Verified");
    expect(html).not.toContain("Dev Keyless");
    expect(html).not.toContain("Media TTL (days)");
    expect(html).not.toContain("Use on this device");
  });

  test("Settings renders structured release notes cleanly for both plain-text and raw HTML payloads", () => {
    const rawHtmlNotes = [
      "<!doctype html><html><head><style>:root { color-scheme: light dark; }</style></head>",
      "<body><h1>What&apos;s New in UniSync 0.5.2</h1>",
      "<h3>Added</h3><ul><li>Detailed release notes &amp; dark mode.</li></ul>",
      "<h3>Fixed</h3><ul><li>Windows &quot;Access is denied&quot; installer lock.</li></ul>",
      "</body></html>",
    ].join("\n");

    const parsed = parseReleaseNotes(rawHtmlNotes);
    expect(parsed).toEqual([
      { kind: "heading", text: "Added" },
      { kind: "list", items: ["Detailed release notes & dark mode."] },
      { kind: "heading", text: "Fixed" },
      { kind: "list", items: ['Windows "Access is denied" installer lock.'] },
    ]);

    const plainNotes = [
      "What's New in UniSync 0.5.3",
      "",
      "Added",
      "• Structured release notes in **Windows** `Settings`.",
      "",
      "Fixed",
      "• Clean installer handoff on Windows.",
    ].join("\n");

    for (const notes of [rawHtmlNotes, plainNotes]) {
      const html = renderToStaticMarkup(
        React.createElement(Settings, {
          status: makeStatus({ platform: "Windows" }),
          appearance: defaultAppearance,
          changeAppearance: () => {},
          updateInfo: {
            current_version: "0.5.2",
            latest_version: "0.5.3",
            update_available: true,
            feed_url: "https://example.invalid/appcast.xml",
            backend: "Automatic updates (Windows)",
            native_sparkle_active: false,
            signature_verification_ready: true,
            release_notes: notes,
            pub_date: null,
            download_url: "https://example.invalid/UniSync_0.5.3_x64-setup.exe",
            download_size_bytes: 10_377_590,
            ed_signature: "sig",
            sha256: null,
          },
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
      expect(html).toContain('class="ws-release-notes"');
      expect(html).toContain("<h4>Added</h4>");
      expect(html).toContain("<h4>Fixed</h4>");
      expect(html).toContain("<ul><li>");
      expect(html).not.toContain("<!doctype html");
      expect(html).not.toContain("color-scheme");
      expect(html).not.toContain("&lt;h3&gt;");
    }
  });

  test("Settings shows shared rule badge vs local override of shared rule clearly", () => {
    const sharedHtml = renderToStaticMarkup(
      React.createElement(Settings, {
        status: makeStatus({
          platform: "Windows",
          clipboard_download_policy: {
            local: { mode: "size_limit", limit_bytes: 100 * MIB_BYTES },
            shared: { mode: "text_only", limit_bytes: 0 },
            effective: { mode: "text_only", limit_bytes: 0 },
            uses_shared: true,
          },
        }),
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
    expect(sharedHtml).toContain("Shared rule");
    expect(sharedHtml).toContain("Following your Circle’s shared rule");
    expect(sharedHtml).toContain("Text and links only");

    const overriddenHtml = renderToStaticMarkup(
      React.createElement(Settings, {
        status: makeStatus({
          platform: "Windows",
          clipboard_download_policy: {
            local: { mode: "size_limit", limit_bytes: 25 * MIB_BYTES },
            shared: { mode: "off", limit_bytes: 0 },
            effective: { mode: "size_limit", limit_bytes: 25 * MIB_BYTES },
            uses_shared: false,
          },
        }),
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
    expect(overriddenHtml).toContain("This device");
    expect(overriddenHtml).toContain("overriding the shared Circle rule");
    expect(overriddenHtml).toContain("Off (history only)");
    expect(overriddenHtml).toContain("Text + attachments up to 25 MB");
  });

  test("ClipCard and Inspector show on-demand, offline, and Keep offline states for files and images", () => {
    const onDemandFile = makeClip({ blob_cached_locally: false, kept_offline: false });
    const fileInspectorHtml = renderToStaticMarkup(
      React.createElement(Inspector, {
        item: onDemandFile,
        actions: noopClipActions,
        onClose: () => {},
        startAction: null,
        nativeClipboard: true,
      }),
    );
    expect(fileInspectorHtml).toContain("Available on demand");
    expect(fileInspectorHtml).toContain("Download");
    expect(fileInspectorHtml).toContain("Keep offline");
    expect(fileInspectorHtml).toContain("Copy file");

    const keptFileHtml = renderToStaticMarkup(
      React.createElement(Inspector, {
        item: makeClip({ blob_cached_locally: true, kept_offline: true }),
        actions: noopClipActions,
        onClose: () => {},
        startAction: null,
        nativeClipboard: true,
      }),
    );
    expect(keptFileHtml).toContain("Kept offline");
    expect(keptFileHtml).not.toContain(">Keep offline<");

    const onDemandImage = makeClip({
      id: "clip-img-1",
      primary_type: "Image",
      file_name: null,
      file_entries: [],
      mime_type: "image/png",
      total_size_bytes: 40 * MIB_BYTES,
      image_width: 3840,
      image_height: 2160,
      thumbnail_data_url: null,
      blob_cached_locally: false,
      kept_offline: false,
    });
    const imageCardHtml = renderToStaticMarkup(
      React.createElement(ClipCard, {
        item: onDemandImage,
        selfId: "dev-self",
        active: false,
        sequence: 0,
        fresh: false,
        now: Date.now(),
        onSelect: () => {},
        onToggle: () => {},
        actions: noopClipActions,
        onOcr: () => {},
        dragItems: [],
      }),
    );
    expect(imageCardHtml).toContain("Available on demand");
    expect(imageCardHtml).toContain("thumbnail-empty");
    expect(imageCardHtml).not.toContain("<img");

    const imageInspectorHtml = renderToStaticMarkup(
      React.createElement(Inspector, {
        item: onDemandImage,
        actions: noopClipActions,
        onClose: () => {},
        startAction: null,
        nativeClipboard: true,
      }),
    );
    expect(imageInspectorHtml).toContain("Available on demand");
    expect(imageInspectorHtml).toContain("View image");
    expect(imageInspectorHtml).toContain("Keep offline");
    expect(imageInspectorHtml).toContain("Copy image");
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

  test("Settings surfaces relay token status, paused sync banner, hotkey warning, and Wayland privacy note", () => {
    const html = renderToStaticMarkup(
      React.createElement(Settings, {
        status: makeStatus({
          automatic_clipboard_sync: false,
          relay_url: "https://relay.example.invalid",
          relay_token_configured: true,
          hotkey_registered: false,
          wayland_exclusion_limited: true,
        }),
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
    expect(html).toContain("Clear token");
    expect(html).toContain("Automatic clipboard sync is turned off");
    expect(html).toContain("Enable automatic sync");
    expect(html).toContain("couldn’t be registered");
    expect(html).toContain("Wayland");
  });

  test("ClipCard prevents URL domain spoofing, disables broken file/image HTML5 drag, and Inspector exposes plugins & color contrast", () => {
    const urlItem = makeClip({
      id: "clip-url-1",
      primary_type: "Url",
      preview_text: "https://real-domain.example/docs/auth",
      url_title: "Fake Bank Login — verify now",
      file_name: null,
      file_entries: [],
      mime_type: null,
      total_size_bytes: 38,
    });
    const urlHtml = renderToStaticMarkup(
      React.createElement(ClipCard, {
        item: urlItem,
        selfId: "dev-self",
        active: false,
        sequence: 0,
        fresh: false,
        now: Date.now(),
        onSelect: () => {},
        onToggle: () => {},
        actions: noopClipActions,
        onOcr: () => {},
        dragItems: [],
      }),
    );
    expect(urlHtml).toContain("clip-card-hit");
    expect(urlHtml).toContain('draggable="true"');
    expect(urlHtml.indexOf("real-domain.example")).toBeGreaterThan(-1);
    expect(urlHtml.indexOf("Fake Bank Login")).toBeGreaterThan(urlHtml.indexOf("real-domain.example"));

    const fileHtml = renderToStaticMarkup(
      React.createElement(ClipCard, {
        item: makeClip({ primary_type: "File" }),
        selfId: "dev-self",
        active: false,
        sequence: 0,
        fresh: false,
        now: Date.now(),
        onSelect: () => {},
        onToggle: () => {},
        actions: noopClipActions,
        onOcr: () => {},
        dragItems: [],
      }),
    );
    expect(fileHtml).toContain('draggable="false"');

    const colorItem = makeClip({
      id: "clip-color-1",
      primary_type: "Color",
      preview_text: "#4F46E5",
      color_info: { hex: "#4F46E5", r: 79, g: 70, b: 229, a: 255 },
      file_name: null,
      file_entries: [],
      mime_type: null,
      total_size_bytes: 7,
    });
    const inspectorHtml = renderToStaticMarkup(
      React.createElement(Inspector, {
        item: colorItem,
        actions: noopClipActions,
        onClose: () => {},
        startAction: null,
        nativeClipboard: true,
        plugins: [
          {
            id: "fmt-color",
            name: "Token Formatter",
            version: "1.0.0",
            description: "Formats colors",
            supported_types: ["Color"],
            approved: true,
            needs_reapproval: false,
          },
        ],
      }),
    );
    expect(inspectorHtml).toContain('aria-label="Contrast ratios"');
    expect(inspectorHtml).toContain("vs White");
    expect(inspectorHtml).toContain("vs Dark");
    expect(inspectorHtml).toContain("Token Formatter");

    // Promoted clip created yesterday and re-copied now displays "Just now" on ClipCard
    // and both "Captured" and "Last copied" in Inspector.
    const now = Date.now();
    const promotedClip = makeClip({
      id: "clip-promoted-1",
      primary_type: "Text",
      preview_text: "Re-copied text from yesterday",
      file_name: null,
      file_entries: [],
      mime_type: null,
      total_size_bytes: 29,
      created_ms: now - 36 * 60 * 60 * 1000,
      updated_ms: now - 1000,
    });
    const promotedCardHtml = renderToStaticMarkup(
      React.createElement(ClipCard, {
        item: promotedClip,
        selfId: "dev-self",
        active: false,
        sequence: 0,
        fresh: false,
        now,
        onSelect: () => {},
        onToggle: () => {},
        actions: noopClipActions,
        onOcr: () => {},
        dragItems: [],
      }),
    );
    expect(promotedCardHtml).toContain(">Just now<");
    const promotedInspectorHtml = renderToStaticMarkup(
      React.createElement(Inspector, {
        item: promotedClip,
        actions: noopClipActions,
        onClose: () => {},
        startAction: null,
        nativeClipboard: true,
      }),
    );
    expect(promotedInspectorHtml).toContain("<dt>Captured</dt>");
    expect(promotedInspectorHtml).toContain("<dt>Last copied</dt>");
  });

  test("design/tokens.json maintains WCAG AA >= 4.5:1 contrast for light tertiary text and code comments", () => {
    const tokens = JSON.parse(
      readFileSync(resolve(import.meta.dir, "../../../design/tokens.json"), "utf8"),
    );
    const parseHex = (hex: string) => {
      const clean = hex.replace("#", "");
      return [0, 2, 4].map(i => parseInt(clean.slice(i, i + 2), 16));
    };
    const lum = (hex: string) => {
      const [r, g, b] = parseHex(hex).map(v => {
        const x = v / 255;
        return x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    const contrast = (a: string, b: string) => {
      const la = lum(a);
      const lb = lum(b);
      return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
    };
    expect(contrast(tokens.color.light.text.tertiary, tokens.color.light.surface.sunken)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(tokens.color.light.transport.offline, tokens.color.light.surface.sunken)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(tokens.color.light.code.comment, tokens.color.light.code.bg)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(tokens.color.dark.text.tertiary, tokens.color.dark.surface.floating)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(tokens.color.dark.text.tertiary, tokens.accent.palettes.amber.dark.subtle)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(tokens.color.dark.transport.offline, tokens.accent.palettes.amber.dark.subtle)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(tokens.color.dark.transport.offline, tokens.accent.palettes.teal.dark.subtle)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(tokens.color.dark.code.comment, tokens.color.dark.code.bg)).toBeGreaterThanOrEqual(4.5);
    // Disabled secondary buttons use text.tertiary on surface.base at full opacity (WCAG 2.2 AA)
    expect(contrast(tokens.color.light.text.tertiary, tokens.color.light.surface.base)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(tokens.color.dark.text.tertiary, tokens.color.dark.surface.base)).toBeGreaterThanOrEqual(4.5);
  });

  test("Settings radio option cards and retention/backup form markup & CSS prevent layout regressions", () => {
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

    // Automatic paste & downloads radio option cards
    const radioOptionMatches = html.match(/class="ws-policy-option(?:\s+is-selected)?"/g) ?? [];
    expect(radioOptionMatches.length).toBe(3);
    expect(html).toContain('class="ws-policy-option is-selected"');
    const radioInputMatches = html.match(/type="radio" name="clipboard-download-mode"/g) ?? [];
    expect(radioInputMatches.length).toBe(3);
    const copyMatches = html.match(/class="ws-policy-option-copy"/g) ?? [];
    expect(copyMatches.length).toBe(3);

    // Storage & retention markup and modal-driven backup buttons under Advanced
    expect(html).toContain('class="ws-retention-form"');
    expect(html).toContain("Keep media for (days)");
    expect(html).toContain("Storage limit (MB)");
    expect(html).toContain("Export backup…");
    expect(html).toContain("Import backup…");

    // styles.css excludes radio inputs from text-input/full-width label rules & scopes form button alignment to form.stack
    const stylesCss = readFileSync(resolve(import.meta.dir, "../src/styles.css"), "utf8");
    expect(stylesCss).toContain("input:not([type=checkbox]):not([type=radio])");
    expect(stylesCss).toContain("label:not(.clip-check):not(.setting-row) > input:not([type=checkbox]):not([type=radio])");
    expect(stylesCss).toContain("input[type=checkbox], input[type=radio] { width: 16px; height: 16px; }");
    expect(stylesCss).toContain(".section-body > .button, .section-body form.stack > .button { align-self: flex-start; }");
    expect(stylesCss).not.toContain(".section-body form > .button { align-self: flex-start; }");
    expect(stylesCss).toContain("button.secondary:disabled");

    // workspace.css pins radio sizing, copy flex growth, and retention bottom-alignment + control height
    const workspaceCss = readFileSync(resolve(import.meta.dir, "../src/workspace.css"), "utf8");
    expect(workspaceCss).toMatch(/\.ws-policy-option input\[type="radio"\][\s\S]*width:\s*16px;[\s\S]*height:\s*16px;/);
    expect(workspaceCss).toMatch(/\.ws-policy-option-copy[\s\S]*flex:\s*1;[\s\S]*min-width:\s*0;/);
    expect(workspaceCss).toMatch(/\.ws-settings-page \.ws-retention-form[\s\S]*align-items:\s*end;/);
    expect(workspaceCss).toMatch(/\.ws-settings-page \.ws-retention-form > \.button[\s\S]*align-self:\s*end;/);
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
