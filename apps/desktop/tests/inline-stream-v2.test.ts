import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { resolveDesktopSurface, SurfaceSwitcher } from "../src/App";
import { accentLabels, AppearanceControls, defaults } from "../src/appearance";
import type { ClipActions } from "../src/clips";
import {
  inlineRowTitle,
  InlineStreamRow,
  LensRibbon,
  PeerFilterStrip,
} from "../src/inline-stream";
import {
  computeDeliveryReceipt,
  DeliveryReceiptBadge,
  ReceiptPopover,
} from "../src/receipts";
import { filterShelfItems, ShelfSurface } from "../src/shelf";
import {
  formatColorModes,
  getSmartActionSpec,
  nextDownloadLimitBytes,
  stripTrackingParams,
} from "../src/smart-actions";
import { MIB_BYTES, SendFilesPage } from "../src/workspace";
import type {
  ClipboardDownloadPolicyState,
  PasteItemDto,
  PeerDto,
  StatusDto,
} from "../src/types";

const noopClipActions: ClipActions = {
  copy: () => {},
  pin: () => {},
  remove: () => {},
  notify: () => {},
  refresh: () => {},
  pasteOtp: () => {},
  copyOtp: () => {},
  burnOtp: () => {},
  dismissOtp: () => {},
  openActionUrl: () => {},
};

const defaultPolicy: ClipboardDownloadPolicyState = {
  local: { mode: "size_limit", limit_bytes: 10 * MIB_BYTES },
  shared: null,
  effective: { mode: "size_limit", limit_bytes: 10 * MIB_BYTES },
  uses_shared: false,
};

function makePeer(overrides: Partial<PeerDto> = {}): PeerDto {
  return {
    device_id: "dev-self",
    device_name: "PraBookPro",
    platform: "macOS",
    is_self: true,
    connected: true,
    transport_tier: null,
    iroh_node_id: "node-self",
    endpoints: ["192.168.1.10:51820"],
    seen_on_lan: false,
    last_seen_ms: null,
    last_connected_ms: null,
    last_error: null,
    next_retry_ms: null,
    direct_lookup_ready: true,
    direct_close_reason: null,
    iroh_lookup_ready: true,
    iroh_close_reason: null,
    ...overrides,
  };
}

const circlePeers: PeerDto[] = [
  makePeer({ device_id: "dev-self", device_name: "PraBookPro", platform: "macOS", is_self: true }),
  makePeer({
    device_id: "dev-pc",
    device_name: "PrabeshPC",
    platform: "Windows",
    is_self: false,
    connected: true,
    transport_tier: "Lan",
  }),
  makePeer({
    device_id: "dev-iphone",
    device_name: "iPhone 16 Pro",
    platform: "iOS",
    is_self: false,
    connected: true,
    transport_tier: "P2pIroh",
  }),
  makePeer({
    device_id: "dev-surface",
    device_name: "Surface 7",
    platform: "Windows",
    is_self: false,
    connected: false,
    transport_tier: null,
  }),
];

function makeClip(overrides: Partial<PasteItemDto> = {}): PasteItemDto {
  const now = 1_760_000_000_000;
  return {
    id: "clip-v2-1",
    origin_device_id: "dev-self",
    origin_device_name: "PraBookPro",
    created_ms: now - 30_000,
    updated_ms: now - 30_000,
    primary_type: "Text",
    preview_text: "Encrypted Precision v2.0",
    html_content: null,
    rich_source: null,
    source_app_id: null,
    source_app_name: "Notes",
    is_code_snippet: false,
    code_language: null,
    color_info: null,
    is_pinned: false,
    tags: [],
    ocr_text: null,
    url_title: null,
    total_size_bytes: 24,
    file_name: null,
    file_entries: [],
    thumbnail_data_url: null,
    image_width: null,
    image_height: null,
    mime_type: "text/plain",
    blob_cached_locally: true,
    kept_offline: false,
    acked_peer_ids: [],
    otp_info: null,
    expires_at_ms: null,
    detected_entities: [],
    ...overrides,
  };
}

function makeStatus(overrides: Partial<StatusDto> = {}): StatusDto {
  return {
    device_id: "dev-self",
    device_name: "PraBookPro",
    platform: "macOS",
    app_version: "0.6.0",
    circle_id: "circle-v2-test",
    circle_epoch: 5,
    quic_addr: "0.0.0.0:51820",
    iroh_node_id: "node-self",
    capture_enabled: true,
    automatic_clipboard_sync: true,
    setup_completed: true,
    hotkey: "CmdOrCtrl+Shift+V",
    local_only_delete: false,
    autostart: false,
    url_previews_enabled: false,
    incoming_sync_toasts: true,
    auto_accept_files: true,
    download_dir: "/Users/demo/Downloads/UniSync",
    media_ttl_days: 7,
    max_storage_mb: 2048,
    sparkle_backend: "Sparkle 2",
    sparkle_feed_url: "https://example.invalid/appcast.xml",
    auto_check_updates: true,
    mcp_running: false,
    mcp_addr: null,
    mcp_token: null,
    relay_url: null,
    excluded_apps: [],
    all_tags: [],
    peers: circlePeers,
    nearby_pairing: null,
    theme: "dark",
    accent: "indigo",
    density: "comfortable",
    capture_now_available: true,
    native_clipboard: true,
    remote_arrivals: true,
    clipboard_download_policy: defaultPolicy,
    ...overrides,
  };
}

describe("v2.0 12px Translucent Circular Delivery Receipts", () => {
  test("computeDeliveryReceipt distinguishes all 4 truthful states (local, online, limit, all)", () => {
    // 1. local — 0 peer acks
    const localClip = makeClip({ acked_peer_ids: [] });
    const localReceipt = computeDeliveryReceipt(localClip, circlePeers, defaultPolicy);
    expect(localReceipt.state).toBe("local");
    expect(localReceipt.deliveredCount).toBe(1);
    expect(localReceipt.totalCircleCount).toBe(4);
    expect(localReceipt.countLabel).toBe("1/4");
    expect(localReceipt.summaryText).toContain("Local only");

    // 1b. local — solo device (no paired peers)
    const soloReceipt = computeDeliveryReceipt(localClip, [circlePeers[0]], defaultPolicy);
    expect(soloReceipt.state).toBe("local");
    expect(soloReceipt.summaryText).toBe("Local only");

    // 2. online — online peers acked, sleeping peer queued
    const onlineClip = makeClip({ acked_peer_ids: ["dev-pc", "dev-iphone"] });
    const onlineReceipt = computeDeliveryReceipt(onlineClip, circlePeers, defaultPolicy);
    expect(onlineReceipt.state).toBe("online");
    expect(onlineReceipt.ackedRemoteCount).toBe(2);
    expect(onlineReceipt.countLabel).toBe("3/4");
    expect(onlineReceipt.summaryText).toContain("1 queued");
    expect(onlineReceipt.rows.find(r => r.deviceId === "dev-surface")?.statusLabel).toBe("Sleeping · Queued");
    expect(onlineReceipt.rows.find(r => r.deviceId === "dev-pc")?.statusLabel).toBe("LAN · Cached");

    // 3. limit — remote file above auto-sync limit (not cached locally)
    const limitClip = makeClip({
      id: "clip-pdf-limit",
      origin_device_id: "dev-pc",
      origin_device_name: "PrabeshPC",
      primary_type: "File",
      file_name: "release-notes-v2.4.pdf",
      total_size_bytes: Math.round(14.2 * MIB_BYTES),
      blob_cached_locally: false,
      acked_peer_ids: ["dev-pc", "dev-iphone"],
    });
    const limitReceipt = computeDeliveryReceipt(limitClip, circlePeers, defaultPolicy);
    expect(limitReceipt.state).toBe("limit");
    expect(limitReceipt.isOverLimit).toBe(true);
    expect(limitReceipt.exceedsPolicyBytes).toBe(true);
    expect(limitReceipt.summaryText).toContain(">10 MB");
    expect(limitReceipt.rows[0].statusLabel).toContain("On demand");

    // 4. all — 100% of non-self Circle peers in acked_peer_ids
    const allClip = makeClip({
      acked_peer_ids: ["dev-pc", "dev-iphone", "dev-surface"],
    });
    const allReceipt = computeDeliveryReceipt(allClip, circlePeers, defaultPolicy);
    expect(allReceipt.state).toBe("all");
    expect(allReceipt.deliveredCount).toBe(4);
    expect(allReceipt.countLabel).toBe("4/4");
    expect(allReceipt.summaryText).toBe("All 4 devices received");
  });

  test("DeliveryReceiptBadge and ReceiptPopover render exact translucent classes, glyphs, and peer breakdown", () => {
    const allReceipt = computeDeliveryReceipt(
      makeClip({ acked_peer_ids: ["dev-pc", "dev-iphone", "dev-surface"] }),
      circlePeers,
      defaultPolicy,
    );
    const badgeAllHtml = renderToStaticMarkup(
      React.createElement(DeliveryReceiptBadge, {
        receipt: allReceipt,
        promoted: true,
      }),
    );
    expect(badgeAllHtml).toContain('class="tick-circle rc-all promoted"');
    expect(badgeAllHtml).toContain('data-receipt-state="all"');

    const limitReceipt = computeDeliveryReceipt(
      makeClip({
        primary_type: "File",
        file_name: "archive.pdf",
        total_size_bytes: 18 * MIB_BYTES,
        blob_cached_locally: false,
      }),
      circlePeers,
      defaultPolicy,
    );
    const badgeLimitHtml = renderToStaticMarkup(
      React.createElement(DeliveryReceiptBadge, { receipt: limitReceipt }),
    );
    expect(badgeLimitHtml).toContain('class="tick-circle rc-limit"');
    expect(badgeLimitHtml).toContain('data-receipt-state="limit"');

    const popoverHtml = renderToStaticMarkup(
      React.createElement(ReceiptPopover, {
        title: "release-notes-v2.4.pdf",
        receipt: computeDeliveryReceipt(
          makeClip({ acked_peer_ids: ["dev-pc", "dev-iphone"] }),
          circlePeers,
          defaultPolicy,
        ),
        anchorRect: { top: 100, bottom: 112, left: 400, right: 412 },
        onClose: () => {},
      }),
    );
    expect(popoverHtml).toContain('role="dialog"');
    expect(popoverHtml).toContain("Delivery receipt breakdown");
    expect(popoverHtml).toContain("PraBookPro");
    expect(popoverHtml).toContain("PrabeshPC");
    expect(popoverHtml).toContain("iPhone 16 Pro");
    expect(popoverHtml).toContain("Surface 7");
    expect(popoverHtml).toContain("Sleeping · Queued");
    expect(popoverHtml).toContain("3/4");
    expect(popoverHtml).toContain("E2EE");
  });
});

describe("v2.0 Dynamic Content-Aware Smart Actions", () => {
  test("stripTrackingParams strips utm_*, fbclid, gclid, si while preserving legitimate query params & hashes", () => {
    const res = stripTrackingParams(
      "https://linear.app/changelog?utm_source=x&utm_medium=social&fbclid=abc123&page=2&q=sync#v2",
    );
    expect(res.changed).toBe(true);
    expect(res.removedParams).toEqual(["utm_source", "utm_medium", "fbclid"]);
    expect(res.cleanUrl).toBe("https://linear.app/changelog?page=2&q=sync#v2");
    expect(res.hostname).toBe("linear.app");

    const clean = stripTrackingParams("https://unisync.dev/docs?tab=desktop");
    expect(clean.changed).toBe(false);
    expect(clean.cleanUrl).toBe("https://unisync.dev/docs?tab=desktop");
  });

  test("formatColorModes and nextDownloadLimitBytes produce accurate formats and clean MB presets", () => {
    const formats = formatColorModes({ r: 15, g: 98, b: 254, a: 255, hex: "#0f62fe" });
    expect(formats.hex).toBe("#0F62FE");
    expect(formats.oklch).toMatch(/^oklch\(/);
    expect(formats.rgb).toBe("rgb(15, 98, 254)");
    expect(formats.cssVar).toBe("--color-0f62fe: #0F62FE;");

    expect(nextDownloadLimitBytes(10 * MIB_BYTES, Math.round(14.2 * MIB_BYTES))).toBe(25 * MIB_BYTES);
    expect(nextDownloadLimitBytes(25 * MIB_BYTES, 42 * MIB_BYTES)).toBe(50 * MIB_BYTES);
    expect(nextDownloadLimitBytes(50 * MIB_BYTES, 120 * MIB_BYTES)).toBe(250 * MIB_BYTES);
  });

  test("getSmartActionSpec tailors primary verbs & chips for File>limit, OTP, Color, Image OCR, Code, URL, JWT, and JSON", () => {
    const fileSpec = getSmartActionSpec(
      makeClip({
        primary_type: "File",
        file_name: "release-notes-v2.4.pdf",
        total_size_bytes: Math.round(14.2 * MIB_BYTES),
        blob_cached_locally: false,
      }),
      { policy: defaultPolicy },
    );
    expect(fileSpec.shortLabel).toBe("Download");
    expect(fileSpec.isOverLimit).toBe(true);
    expect(fileSpec.chips.map(c => c.label)).toContain("Download 14.2 MB");
    expect(fileSpec.chips.map(c => c.label)).toContain("Keep Offline");
    expect(fileSpec.chips.map(c => c.label)).toContain("Raise Limit → 25 MB");

    const otpSpec = getSmartActionSpec(
      makeClip({
        preview_text: "842910",
        otp_info: {
          code: "842910",
          normalized_code: "842910",
          service_name: "GitHub",
          domain_hint: "github.com",
          channel: "sms",
          confidence: 98,
        },
      }),
    );
    expect(otpSpec.label).toBe("Auto-Fill & Burn");
    expect(otpSpec.shortLabel).toBe("Fill & Burn");
    expect(otpSpec.chips.map(c => c.id)).toEqual(["otp-burn", "otp-copy", "otp-dismiss"]);

    const colorSpec = getSmartActionSpec(
      makeClip({
        primary_type: "Color",
        preview_text: "#0F62FE",
        color_info: { r: 15, g: 98, b: 254, a: 255, hex: "#0F62FE" },
      }),
    );
    expect(colorSpec.shortLabel).toBe("Copy HEX");
    expect(colorSpec.chips.map(c => c.label)).toEqual(["HEX", "OKLCH", "RGB", "CSS Var"]);

    const imgSpec = getSmartActionSpec(
      makeClip({
        primary_type: "Image",
        mime_type: "image/png",
        image_width: 1440,
        image_height: 900,
        total_size_bytes: 1_800_000,
      }),
    );
    expect(imgSpec.shortLabel).toBe("Extract OCR");
    expect(imgSpec.chips.map(c => c.id)).toContain("img-ocr");

    const codeSpec = getSmartActionSpec(
      makeClip({
        primary_type: "Text",
        is_code_snippet: true,
        code_language: "rust",
        preview_text: "pub fn best_route() {}",
      }),
    );
    expect(codeSpec.shortLabel).toBe("Paste Rust");
    expect(codeSpec.chips.map(c => c.id)).toContain("code-md");

    const urlSpec = getSmartActionSpec(
      makeClip({
        primary_type: "Url",
        preview_text: "https://linear.app/changelog?utm_source=x",
      }),
    );
    expect(urlSpec.shortLabel).toBe("Clean URL");
    expect(urlSpec.chips[0].label).toContain("strip ?utm_source=");

    const nowSec = Math.floor(1_760_000_000_000 / 1000);
    const enc = (obj: object) => Buffer.from(JSON.stringify(obj), "utf8").toString("base64url");
    const jwt = `${enc({ alg: "EdDSA", typ: "JWT" })}.${enc({ sub: "circle-01", exp: nowSec + 3600 })}.sig`;
    const jwtSpec = getSmartActionSpec(
      makeClip({
        preview_text: jwt,
        detected_entities: [{ kind: "jwt", value: jwt, label: "JWT (EdDSA)" }],
      }),
    );
    expect(jwtSpec.shortLabel).toBe("Decode JWT");

    const jsonSpec = getSmartActionSpec(
      makeClip({ preview_text: '{"accent":"#245EE2","radius":12}' }),
    );
    expect(jsonSpec.shortLabel).toBe("Prettify");
    expect(jsonSpec.chips.map(c => c.id)).toContain("json-minify");
  });
});

describe("v2.0 Zero-Eye-Travel Single-Stream Inline Accordion", () => {
  test("InlineStreamRow renders 0px-travel quick action when collapsed and hides duplicate pill when expanded", () => {
    const fileClip = makeClip({
      id: "clip-pdf-acc",
      origin_device_id: "dev-pc",
      origin_device_name: "PrabeshPC",
      source_app_name: "Explorer",
      primary_type: "File",
      file_name: "release-notes-v2.4.pdf",
      total_size_bytes: Math.round(14.2 * MIB_BYTES),
      blob_cached_locally: false,
      acked_peer_ids: ["dev-pc", "dev-iphone"],
    });

    const collapsedHtml = renderToStaticMarkup(
      React.createElement(InlineStreamRow, {
        item: fileClip,
        selfId: "dev-self",
        peers: circlePeers,
        policy: defaultPolicy,
        active: true,
        expanded: false,
        sequence: 0,
        fresh: false,
        now: 1_760_000_000_000,
        dragItems: [],
        actions: noopClipActions,
        onSelect: () => {},
        onToggleExpand: () => {},
        onToggleSelect: () => {},
        onOpenInspector: () => {},
      }),
    );

    expect(collapsedHtml).toContain('data-expanded="false"');
    expect(collapsedHtml).toContain('data-over="true"');
    expect(collapsedHtml).toContain("release-notes-v2.4.pdf");
    expect(collapsedHtml).toContain("PrabeshPC · Explorer");
    expect(collapsedHtml).toContain('class="row-quick-act"');
    expect(collapsedHtml).toContain(">Download<");
    expect(collapsedHtml).toContain('class="tick-circle rc-limit"');
    expect(collapsedHtml).not.toContain('class="acc-body"');

    const expandedHtml = renderToStaticMarkup(
      React.createElement(InlineStreamRow, {
        item: fileClip,
        selfId: "dev-self",
        peers: circlePeers,
        policy: defaultPolicy,
        active: true,
        expanded: true,
        sequence: 0,
        fresh: false,
        now: 1_760_000_000_000,
        dragItems: [],
        actions: noopClipActions,
        onSelect: () => {},
        onToggleExpand: () => {},
        onToggleSelect: () => {},
        onOpenInspector: () => {},
      }),
    );

    expect(expandedHtml).toContain('data-expanded="true"');
    // Zero duplicate quick-action pill on header when expanded!
    expect(expandedHtml).not.toContain('class="row-quick-act"');
    expect(expandedHtml).toContain('class="acc-body"');
    expect(expandedHtml).toContain("Held above 10 MB auto-sync limit");
    expect(expandedHtml).toContain("Download 14.2 MB");
    expect(expandedHtml).toContain("Keep Offline");
    expect(expandedHtml).toContain("Raise Limit → 25 MB");
    expect(expandedHtml).toContain('class="meta-receipt-btn"');
  });

  test("InlineStreamRow renders rich inline previews for Color, OTP, URL, and Code items", () => {
    const now = 1_760_000_000_000;
    const colorRow = renderToStaticMarkup(
      React.createElement(InlineStreamRow, {
        item: makeClip({
          id: "c1",
          primary_type: "Color",
          preview_text: "#0F62FE",
          color_info: { r: 15, g: 98, b: 254, a: 255, hex: "#0F62FE" },
          acked_peer_ids: ["dev-pc", "dev-iphone", "dev-surface"],
        }),
        selfId: "dev-self",
        peers: circlePeers,
        policy: defaultPolicy,
        active: true,
        expanded: true,
        sequence: 0,
        fresh: false,
        now,
        dragItems: [],
        actions: noopClipActions,
        onSelect: () => {},
        onToggleExpand: () => {},
        onToggleSelect: () => {},
        onOpenInspector: () => {},
      }),
    );
    expect(colorRow).toContain('class="swatch-pill checker"');
    expect(colorRow).toContain("Contrast");
    expect(colorRow).toContain("OKLCH");
    expect(colorRow).toContain("CSS Var");
    expect(colorRow).toContain('class="tick-circle rc-all"');

    const otpRow = renderToStaticMarkup(
      React.createElement(InlineStreamRow, {
        item: makeClip({
          id: "o1",
          preview_text: "842910",
          expires_at_ms: now + 24_000,
          otp_info: {
            code: "842910",
            normalized_code: "842910",
            service_name: "GitHub 2FA",
            channel: "sms",
            confidence: 99,
          },
          acked_peer_ids: ["dev-pc", "dev-iphone", "dev-surface"],
        }),
        selfId: "dev-self",
        peers: circlePeers,
        policy: defaultPolicy,
        active: false,
        expanded: true,
        sequence: 0,
        fresh: false,
        now,
        dragItems: [],
        actions: noopClipActions,
        maskByDefault: false,
        onSelect: () => {},
        onToggleExpand: () => {},
        onToggleSelect: () => {},
        onOpenInspector: () => {},
      }),
    );
    expect(otpRow).toContain("inline-otp-ring");
    expect(otpRow).toContain("842 910");
    expect(otpRow).toContain("Auto-Fill &amp; Burn");

    const urlRow = renderToStaticMarkup(
      React.createElement(InlineStreamRow, {
        item: makeClip({
          id: "u1",
          primary_type: "Url",
          preview_text: "https://linear.app/changelog?utm_source=x",
        }),
        selfId: "dev-self",
        peers: circlePeers,
        policy: defaultPolicy,
        active: false,
        expanded: true,
        sequence: 0,
        fresh: false,
        now,
        dragItems: [],
        actions: noopClipActions,
        onSelect: () => {},
        onToggleExpand: () => {},
        onToggleSelect: () => {},
        onOpenInspector: () => {},
      }),
    );
    expect(urlRow).toContain("Clean target:");
    expect(urlRow).toContain("https://linear.app/changelog");
    expect(urlRow).toContain("strips ?utm_source");

    expect(
      inlineRowTitle(
        makeClip({
          preview_text: "842910",
          otp_info: { code: "842910", normalized_code: "842910", service_name: "GitHub", channel: "sms", confidence: 99 },
        }),
        true,
      ),
    ).toBe("••• ••• · GitHub");
  });

  test("PeerFilterStrip and LensRibbon render circular peer avatars, fleet overflow, and lens tabs", () => {
    const manyPeers = [
      ...circlePeers,
      makePeer({ device_id: "dev-5", device_name: "ThinkPad X1", platform: "Linux", is_self: false, connected: true }),
      makePeer({ device_id: "dev-6", device_name: "Mac Studio", platform: "macOS", is_self: false, connected: true }),
    ];
    const stripHtml = renderToStaticMarkup(
      React.createElement(PeerFilterStrip, {
        peers: manyPeers,
        selectedPeerId: null,
        onSelectPeer: () => {},
      }),
    );
    expect(stripHtml).toContain('class="peer-strip"');
    expect(stripHtml).toContain("All devices");
    expect(stripHtml).toContain("+2");

    const ribbonHtml = renderToStaticMarkup(
      React.createElement(LensRibbon, {
        activeTab: "dev_design",
        onSelectTab: () => {},
      }),
    );
    expect(ribbonHtml).toContain('data-lens-tab="dev_design" aria-selected="true"');
    expect(ribbonHtml).toContain("Code &amp; Design");
  });
});

describe("v2.0 3 Seamless Desktop Surfaces (Workspace | Shelf | Beam) & Motion Gates", () => {
  test("SurfaceSwitcher & resolveDesktopSurface map Workspace, Shelf, and Beam cleanly", () => {
    expect(resolveDesktopSurface("history", "workspace")).toBe("workspace");
    expect(resolveDesktopSurface("history", "shelf")).toBe("shelf");
    expect(resolveDesktopSurface("send", "workspace")).toBe("beam");

    const switcherHtml = renderToStaticMarkup(
      React.createElement(SurfaceSwitcher, {
        active: "shelf",
        onSelect: () => {},
      }),
    );
    expect(switcherHtml).toContain('role="tablist" aria-label="UniSync surface"');
    expect(switcherHtml).toContain('data-surface="workspace" aria-selected="false">Workspace</button>');
    expect(switcherHtml).toContain('data-surface="shelf" aria-selected="true">Shelf</button>');
    expect(switcherHtml).toContain('data-surface="beam" aria-selected="false">Beam</button>');
  });

  test("ShelfSurface renders Paste-style horizontal visual cards, pinboards, receipts, and filters accurately", () => {
    const clips: PasteItemDto[] = [
      makeClip({
        id: "sh-color",
        is_pinned: true,
        primary_type: "Color",
        preview_text: "#0F62FE",
        color_info: { r: 15, g: 98, b: 254, a: 255, hex: "#0F62FE" },
        acked_peer_ids: ["dev-pc", "dev-iphone", "dev-surface"],
      }),
      makeClip({
        id: "sh-code",
        is_code_snippet: true,
        code_language: "rust",
        preview_text: "match peer.latency() { Lan(ms) => Direct }",
        acked_peer_ids: ["dev-pc"],
      }),
      makeClip({
        id: "sh-file",
        primary_type: "File",
        file_name: "release-notes.pdf",
        total_size_bytes: 15 * MIB_BYTES,
        blob_cached_locally: false,
      }),
    ];

    expect(filterShelfItems(clips, "all").length).toBe(3);
    expect(filterShelfItems(clips, "pinned").map(c => c.id)).toEqual(["sh-color"]);
    expect(filterShelfItems(clips, "code").map(c => c.id)).toEqual(["sh-code"]);
    expect(filterShelfItems(clips, "design").map(c => c.id)).toEqual(["sh-color"]);

    const shelfHtml = renderToStaticMarkup(
      React.createElement(ShelfSurface, {
        items: clips,
        selfId: "dev-self",
        peers: circlePeers,
        policy: defaultPolicy,
        activeItemId: "sh-color",
        now: 1_760_000_000_000,
        actions: noopClipActions,
        onSelectItem: () => {},
      }),
    );
    expect(shelfHtml).toContain("Edge Shelf");
    expect(shelfHtml).toContain('data-pb="all" aria-selected="true"');
    expect(shelfHtml).toContain('data-pb="pinned"');
    expect(shelfHtml).toContain('data-pb="code"');
    expect(shelfHtml).toContain('data-pb="design"');
    expect(shelfHtml).toContain("#0F62FE");
    expect(shelfHtml).toContain("Paste Rust");
    expect(shelfHtml).toContain("release-notes.pdf");
    expect(shelfHtml).toContain('class="tick-circle rc-all"');
    expect(shelfHtml).toContain('class="tick-circle rc-online"');
    expect(shelfHtml).toContain('class="tick-circle rc-limit"');
    expect(shelfHtml).toContain("split-cta-wrap");
  });

  test("SendFilesPage (Beam) renders circular peer targets, fanned stack dropover, action sheet, and wake queue", () => {
    const beamHtml = renderToStaticMarkup(
      React.createElement(SendFilesPage, {
        status: makeStatus(),
        transfers: [],
        droppedPaths: [],
        clearDroppedPaths: () => {},
        nativeDragActive: false,
        run: async () => true,
        notify: () => {},
      }),
    );
    expect(beamHtml).toContain("beam-avatar-ring-box");
    expect(beamHtml).toContain("beam-transfer-svg");
    expect(beamHtml).toContain("beam-stack-visual");
    expect(beamHtml).toContain("beam-stack-card c1");
    expect(beamHtml).toContain("beam-action-sheet");
    expect(beamHtml).toContain("Choose files to beam");
    expect(beamHtml).toContain("beam-wake-queue");
    expect(beamHtml).not.toContain("Send Files");
  });

  test("v2.0 CSS & appearance enforce zero transition: all, Cobalt label, 2-RAF guard, and Zero-Eye-Travel default", () => {
    const stylesCss = readFileSync(resolve(import.meta.dir, "../src/styles.css"), "utf8");
    const workspaceCss = readFileSync(resolve(import.meta.dir, "../src/workspace.css"), "utf8");
    const appSrc = readFileSync(resolve(import.meta.dir, "../src/App.tsx"), "utf8");

    const strippedStyles = stylesCss.replace(/\/\*[\s\S]*?\*\//g, "");
    const strippedWorkspace = workspaceCss.replace(/\/\*[\s\S]*?\*\//g, "");

    expect(strippedStyles).not.toMatch(/transition\s*:\s*all/i);
    expect(strippedWorkspace).not.toMatch(/transition\s*:\s*all/i);
    expect(strippedStyles).toContain("grid-template-rows: 0fr;");
    expect(strippedStyles).toContain("--us-surface-recess");
    expect(strippedStyles).toContain("--us-receipt-all-bg");
    expect(strippedStyles).toContain(".theme-switching *");
    expect(strippedStyles).toContain("@media (prefers-reduced-motion: reduce)");
    expect(strippedStyles).toContain("@media (hover: hover) and (pointer: fine)");

    // Default inspector is closed (Zero-Eye-Travel single-stream default)
    expect(appSrc).toContain("const [inspector, setInspector] = useState(false);");
    expect(appSrc).toContain("<SurfaceSwitcher");
    expect(appSrc).toContain("<InlineStreamRow");
    expect(appSrc).toContain("<ShelfSurface");
    expect(appSrc).toContain("<ReceiptPopover");

    // Cobalt default accent label from tokens.json v2.0
    expect(accentLabels.indigo).toBe("Cobalt");
    const appearanceHtml = renderToStaticMarkup(
      React.createElement(AppearanceControls, { value: defaults, change: () => {} }),
    );
    expect(appearanceHtml).toContain(">Cobalt<");
  });
});
