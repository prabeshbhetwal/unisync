import { describe, expect, test } from "bun:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { OtpCountdownBadge, Transport } from "../src/clips";
import {
  computeRangeSelection,
  historySectionFor,
  promoteClipInList,
  resolveClipSpace,
  sortWithOtpPriority,
} from "../src/history";
import { shouldPromptForUpdate } from "../src/App";
import { OtpPillCard } from "../src/OtpPill";
import { OtpSettingsSection } from "../src/OtpSettingsSection";
import { computeDeliveryReceipt, receiptMark } from "../src/receipts";
import {
  buildClipboardPolicy,
  defaultLimitMibForPlatform,
  describeClipboardPolicy,
  deviceInitials,
  formatCountdown,
  formatPolicyLimit,
  limitBytesToMibInput,
  MIB_BYTES,
  peerPresenceSummary,
  sortCirclePeers,
  sortNearbyPeers,
} from "../src/SettingsModal";
import {
  computeOtpCountdown,
  contextualActionsFor,
  DEFAULT_OTP_CONFIG,
  formatOtpDisplay,
  hasRichFormatting,
  inspectJsonText,
  otpChannelLabel,
  parseJwtEntity,
  SMART_VIEWS,
  smartLensOf,
} from "../src/smart";
import {
  formatColorModes,
  getSmartActionSpec,
  nextDownloadLimitBytes,
  stripTrackingParams,
} from "../src/smart-actions";
import type { ClipboardDownloadPolicyState, DiscoveredPeerDto, PasteItemDto, PeerDto } from "../src/types";

function makeItem(overrides: Partial<PasteItemDto> = {}): PasteItemDto {
  return {
    id: overrides.id ?? "item-1",
    primary_type: "Text",
    preview_text: "Hello UniSync",
    source_app_name: "Notes",
    source_app_id: "com.apple.Notes",
    origin_device_id: "dev-self",
    created_ms: 1_750_000_000_000,
    updated_ms: 1_750_000_000_000,
    is_pinned: false,
    is_favorite: false,
    is_kept_offline: false,
    blob_cached_locally: true,
    total_size_bytes: 16,
    thumbnail_data_url: null,
    image_width: null,
    image_height: null,
    mime_type: "text/plain",
    ocr_text: null,
    qr_payload: null,
    file_name: null,
    file_count: 0,
    file_entries: [],
    color_info: null,
    acked_peer_ids: [],
    is_code_snippet: false,
    code_language: null,
    smart_lens: "notes",
    detected_entities: [],
    has_rich_text: false,
    expires_at_ms: null,
    otp_info: null,
    ...overrides,
  };
}

function makePeer(overrides: Partial<PeerDto> = {}): PeerDto {
  return {
    device_id: overrides.device_id ?? "dev-1",
    device_name: overrides.device_name ?? "MacBook Pro",
    platform: overrides.platform ?? "macOS",
    connected: true,
    transport_tier: "Lan",
    is_self: false,
    last_connected_ms: 1_750_000_000_000,
    last_seen_ms: 1_750_000_000_000,
    seen_on_lan: true,
    direct_lookup_ready: true,
    iroh_lookup_ready: true,
    direct_close_reason: null,
    iroh_close_reason: null,
    next_retry_ms: null,
    ...overrides,
  };
}

describe("Smart Views, OTP Helpers & Entity Parsers", () => {
  test("SMART_VIEWS defines all 6 canonical Solar-backed smart lenses", () => {
    expect(SMART_VIEWS.map((v) => v.id)).toEqual([
      "codes",
      "notes",
      "web_contacts",
      "dev_design",
      "media",
      "files",
    ]);
  });

  test("smartLensOf classifies OTP, images, files, code, color, URLs, and fallback notes", () => {
    expect(
      smartLensOf(
        makeItem({
          smart_lens: null,
          otp_info: {
            code: "482913",
            service_name: "GitHub",
            sender: null,
            channel: "clipboard",
            confidence: 0.99,
            ttl_secs: 300,
            raw_message: null,
          },
        }),
      ),
    ).toBe("codes");
    expect(smartLensOf(makeItem({ smart_lens: null, primary_type: "Image" }))).toBe("media");
    expect(smartLensOf(makeItem({ smart_lens: null, primary_type: "File" }))).toBe("files");
    expect(smartLensOf(makeItem({ smart_lens: null, is_code_snippet: true }))).toBe("dev_design");
    expect(smartLensOf(makeItem({ smart_lens: null, primary_type: "Url" }))).toBe("web_contacts");
    expect(smartLensOf(makeItem({ smart_lens: null, primary_type: "Text" }))).toBe("notes");
  });

  test("OTP formatting, channel labels, countdown, rich-text detection, JSON & JWT decoding", () => {
    expect(formatOtpDisplay("482913", false)).toBe("482 913");
    expect(formatOtpDisplay("482913", true)).toBe("••• •••");
    expect(formatOtpDisplay("84729104", false)).toBe("8472 9104");
    expect(otpChannelLabel("sms")).toBe("SMS");
    expect(otpChannelLabel("email")).toBe("Email");
    expect(otpChannelLabel("imap")).toBe("IMAP");

    const now = 1_750_000_000_000;
    const activeCountdown = computeOtpCountdown(now + 125_000, now);
    expect(activeCountdown.remainingSecs).toBe(125);
    expect(activeCountdown.expired).toBe(false);
    expect(activeCountdown.shortLabel).toBe("2:05");
    expect(computeOtpCountdown(now - 5_000, now).expired).toBe(true);

    expect(hasRichFormatting(makeItem({ primary_type: "Html" }))).toBe(true);
    expect(hasRichFormatting(makeItem({ html_content: "<b>Hi</b>" }))).toBe(true);
    expect(hasRichFormatting(makeItem({ primary_type: "Text" }))).toBe(false);

    const json = inspectJsonText('{"b":2,"a":1}');
    expect(json?.summary).toBe("JSON object · 2 keys");
    expect(json?.formatted).toContain('\n  "b": 2');
    expect(json?.minified).toBe('{"b":2,"a":1}');

    const b64 = (obj: object) =>
      Buffer.from(JSON.stringify(obj)).toString("base64url");
    const jwtRaw = `${b64({ alg: "HS256", typ: "JWT" })}.${b64({ sub: "u_1", exp: 1_900_000_000 })}.sig`;
    const decoded = parseJwtEntity(
      { kind: "jwt", value: jwtRaw, label: "JWT", action_url: null, metadata: null },
      now,
    );
    expect(decoded?.alg).toBe("HS256");
    expect(decoded?.sub).toBe("u_1");
    expect(decoded?.expired).toBe(false);

    const actions = contextualActionsFor(
      makeItem({
        detected_entities: [
          {
            kind: "email",
            value: "team@unisync.dev",
            label: "team@unisync.dev",
            action_url: "mailto:team@unisync.dev",
            metadata: null,
          },
        ],
      }),
    );
    expect(actions[0]?.verb).toBe("Email");
    expect(actions[0]?.actionUrl).toBe("mailto:team@unisync.dev");
  });
});

describe("Smart Actions, History & Spaces Helpers", () => {
  test("stripTrackingParams strips utm_* and fbclid while preserving real query params", () => {
    const cleaned = stripTrackingParams(
      "https://unisync.dev/docs?page=2&utm_source=x&fbclid=abc123",
    );
    expect(cleaned.changed).toBe(true);
    expect(cleaned.removedParams).toEqual(["utm_source", "fbclid"]);
    expect(cleaned.cleanUrl).toBe("https://unisync.dev/docs?page=2");
  });

  test("formatColorModes outputs HEX, OKLCH, RGB, HSL, and CSS var", () => {
    const bundle = formatColorModes({ hex: "#2fe39a", r: 47, g: 227, b: 154, a: 255 });
    expect(bundle.hex).toBe("#2FE39A");
    expect(bundle.rgb).toBe("rgb(47, 227, 154)");
    expect(bundle.oklch).toMatch(/^oklch\(/);
    expect(bundle.cssVar).toBe("--color-2fe39a: #2FE39A;");
  });

  test("nextDownloadLimitBytes and getSmartActionSpec handle over-limit remote files", () => {
    expect(nextDownloadLimitBytes(10 * MIB_BYTES, 32 * MIB_BYTES)).toBe(50 * MIB_BYTES);

    const policy: ClipboardDownloadPolicyState = {
      effective: { mode: "size_limit", limit_bytes: 10 * MIB_BYTES },
      local: { mode: "size_limit", limit_bytes: 10 * MIB_BYTES },
      shared: null,
      uses_shared: false,
    };
    const overLimitFile = makeItem({
      primary_type: "File",
      file_name: "design-kit.zip",
      blob_cached_locally: false,
      total_size_bytes: 28 * MIB_BYTES,
    });
    const spec = getSmartActionSpec(overLimitFile, { policy });
    expect(spec.kind).toBe("file");
    expect(spec.chips.map((c) => c.id)).toEqual(
      expect.arrayContaining(["file-download", "file-keep", "file-raise-limit"]),
    );
  });

  test("history helpers: range selection, promotion, sectioning, Spaces inference & OTP Slot-1 priority", () => {
    const rows = [{ id: "a" }, { id: "b" }, { id: "c" }, { id: "d" }];
    expect(
      computeRangeSelection({
        items: rows,
        anchorId: "b",
        targetId: "d",
        baseSelection: ["b"],
      }),
    ).toEqual(["b", "c", "d"]);

    const now = new Date(2026, 6, 15, 14, 0, 0).getTime();
    const older = makeItem({ id: "old", updated_ms: now - 3600_000 });
    const pinned = makeItem({ id: "pin", is_pinned: true, updated_ms: now - 7200_000 });
    const promoted = promoteClipInList([pinned, older], { ...older, copied_ms: now, updated_ms: now });
    expect(promoted.map((r) => r.id)).toEqual(["pin", "old"]);

    expect(historySectionFor({ is_pinned: true, created_ms: now - 999_999_999 }, now)).toBe("Pinned");
    expect(historySectionFor({ is_pinned: false, created_ms: now - 10_000 }, now)).toBe("Today");
    expect(historySectionFor({ is_pinned: false, created_ms: now - 24 * 3600_000 }, now)).toBe("Yesterday");
    expect(historySectionFor({ is_pinned: false, created_ms: now - 5 * 24 * 3600_000 }, now)).toBe("Earlier");

    // The Space is read from the clip and never guessed from the app it came from
    expect(resolveClipSpace(makeItem({ id: "sp-1", space_id: "work" }))).toBe("work");
    expect(resolveClipSpace(makeItem({ id: "sp-2", source_app_name: "VS Code" }))).toBe("personal");
    expect(resolveClipSpace(makeItem({ id: "sp-3", source_app_name: "Safari" }))).toBe("personal");

    // OTP Slot-1 priority (CD-14)
    const regular = makeItem({ id: "reg", updated_ms: now });
    const activeOtp = makeItem({
      id: "otp-active",
      updated_ms: now - 30_000,
      expires_at_ms: now + 60_000,
      otp_info: {
        code: "123456",
        service_name: "Linear",
        sender: null,
        channel: "clipboard",
        confidence: 1,
        ttl_secs: 300,
        raw_message: null,
      },
    });
    const expiredOtp = makeItem({
      id: "otp-expired",
      updated_ms: now - 90_000,
      expires_at_ms: now - 5_000,
      otp_info: {
        code: "654321",
        service_name: "Old",
        sender: null,
        channel: "clipboard",
        confidence: 1,
        ttl_secs: 300,
        raw_message: null,
      },
    });
    expect(sortWithOtpPriority([regular, activeOtp, expiredOtp], now).map((r) => r.id)).toEqual([
      "otp-active",
      "reg",
      "otp-expired",
    ]);
  });
});

describe("Delivery Receipts & SettingsModal Helpers", () => {
  test("computeDeliveryReceipt distinguishes local, online, all, and limit states", () => {
    const selfPeer = makePeer({ device_id: "dev-self", device_name: "PraBookPro", is_self: true });
    const remote1 = makePeer({ device_id: "dev-pc", device_name: "PrabeshPC", connected: true });
    const remote2 = makePeer({ device_id: "dev-phone", device_name: "Pixel", connected: false, transport_tier: null });
    const peers = [selfPeer, remote1, remote2];

    expect(computeDeliveryReceipt(makeItem({ acked_peer_ids: [] }), peers).state).toBe("local");
    expect(computeDeliveryReceipt(makeItem({ acked_peer_ids: ["dev-pc"] }), peers).state).toBe("online");
    expect(computeDeliveryReceipt(makeItem({ acked_peer_ids: ["dev-pc", "dev-phone"] }), peers).state).toBe("all");
    expect(
      computeDeliveryReceipt(
        makeItem({ primary_type: "File", blob_cached_locally: false, total_size_bytes: 80 * MIB_BYTES }),
        peers,
      ).state,
    ).toBe("limit");
  });

  test("receipts only claim what the acknowledgements prove", () => {
    const self = makePeer({ device_id: "self", is_self: true });
    const laptop = makePeer({ device_id: "laptop", device_name: "Laptop", connected: true });
    const phone = makePeer({ device_id: "phone", device_name: "Phone", connected: false });
    const text = (acked: string[]) => makeItem({ acked_peer_ids: acked });

    expect(computeDeliveryReceipt(text([]), [self]).summaryText).toBe("Only on this device");
    expect(computeDeliveryReceipt(text([]), [self, laptop]).summaryText).toBe("Waiting to reach Laptop");
    expect(computeDeliveryReceipt(text(["laptop"]), [self, laptop]).summaryText).toBe("Delivered to Laptop");
    expect(computeDeliveryReceipt(text(["laptop"]), [self, laptop, phone]).summaryText).toBe("Delivered to 1 of 2 other devices");
    expect(computeDeliveryReceipt(text(["laptop", "phone"]), [self, laptop, phone]).summaryText).toBe("Delivered to all 2 other devices");
    // An attachment acknowledgement covers its details only, so it never reads as delivered.
    const file = makeItem({ primary_type: "File", blob_cached_locally: true, acked_peer_ids: ["laptop"] });
    expect(computeDeliveryReceipt(file, [self, laptop]).summaryText).toBe("Details received by Laptop");
  });

  test("list marks appear only while something is still missing", () => {
    const self = makePeer({ device_id: "self", is_self: true });
    const laptop = makePeer({ device_id: "laptop", device_name: "Laptop" });
    const mark = (item: PasteItemDto, peers: PeerDto[]) => receiptMark(computeDeliveryReceipt(item, peers));
    expect(mark(makeItem({ acked_peer_ids: [] }), [self])).toBeNull();
    expect(mark(makeItem({ acked_peer_ids: ["laptop"] }), [self, laptop])).toBeNull();
    expect(mark(makeItem({ acked_peer_ids: [] }), [self, laptop])).toMatchObject({ kind: "waiting", label: "Waiting to reach Laptop" });
    expect(mark(makeItem({ primary_type: "File", blob_cached_locally: false, acked_peer_ids: ["laptop"] }), [self, laptop]))
      .toMatchObject({ kind: "remote", label: "Not downloaded yet" });
  });

  test("custom caps round-trip bytes and never interpret malformed input as unlimited", () => {
    for (const bytes of [1, 1024, 100 * MIB_BYTES, 251 * MIB_BYTES + 1, 2048 * MIB_BYTES, Number.MAX_SAFE_INTEGER - 1]) {
      const input = limitBytesToMibInput(bytes, "Linux");
      expect(buildClipboardPolicy("size_limit", input).policy?.limit_bytes).toBe(bytes);
    }
    expect(buildClipboardPolicy("size_limit", "317,5").policy?.limit_bytes).toBe(317.5 * MIB_BYTES);
    for (const input of ["", "0", "-1", "NaN", "Infinity", "1e3", "0xff", "0.0000001", "8589934592", "8589934591.99999904632568359375"]) {
      expect(buildClipboardPolicy("size_limit", input).policy).toBeNull();
    }
  });

  test("only attachment mode can opt into unlimited and only real caps can be raised", () => {
    const item = makeItem({ primary_type: "File", blob_cached_locally: false, total_size_bytes: 512 * MIB_BYTES });
    for (const mode of ["size_limit", "off", "text_only"] as const) {
      const effective = buildClipboardPolicy(mode, "", false).policy!;
      expect(effective.limit_bytes).toBe(mode === "size_limit" ? Number.MAX_SAFE_INTEGER : 0);
      const policy = { effective, local: effective, shared: null, uses_shared: false };
      expect(getSmartActionSpec(item, { policy }).raiseLimitBytes).toBeNull();
      expect(getSmartActionSpec(item, { policy }).isOverLimit).toBe(false);
      const receipt = computeDeliveryReceipt(item, [], policy);
      expect(receipt.exceedsPolicyBytes).toBe(false);
      expect(receipt.limitLabel).toBeNull();
    }
    expect(describeClipboardPolicy(buildClipboardPolicy("size_limit", "0", false).policy!)).toContain("Unlimited");
  });

  test("automatic update prompts dismiss one release without suppressing later updates", () => {
    const release = { current_version: "0.7.1", latest_version: "0.8.0", update_available: true };
    expect(shouldPromptForUpdate(release, null)).toBe(true);
    expect(shouldPromptForUpdate(release, "0.8.0")).toBe(false);
    expect(shouldPromptForUpdate({ ...release, latest_version: "0.8.1" }, "0.8.0")).toBe(true);
    expect(shouldPromptForUpdate({ ...release, update_available: false }, null)).toBe(false);
    expect(shouldPromptForUpdate(null, null)).toBe(false);
  });

  test("presence and revision receipts remain independent for an older Android peer", () => {
    const desktop = makePeer({ device_id: "desktop", connected: true });
    const self = makePeer({ device_id: "self", is_self: true });
    const phone = makePeer({ device_id: "phone", platform: "Android", connected: false, seen_on_lan: true });
    const item = makeItem({ origin_device_id: "self", acked_peer_ids: ["desktop"] });
    const pending = computeDeliveryReceipt(item, [self, desktop, phone]);
    expect(pending.countLabel).toBe("2/3");
    expect(pending.summaryText).toBe("Delivered to 1 of 2 other devices");
    expect(pending.rows.find(row => row.deviceId === "phone")?.connected).toBe(false);
    const connected = computeDeliveryReceipt(item, [self, desktop, { ...phone, connected: true }]);
    expect(connected.countLabel).toBe("2/3");
    const received = computeDeliveryReceipt({ ...item, acked_peer_ids: ["desktop", "phone"] }, [self, desktop, phone]);
    expect(received.countLabel).toBe("3/3");
    expect(received.onlineRemoteCount).toBe(1);
    const work = computeDeliveryReceipt({
      ...item, origin_device_id: "phone", gated_peer_ids: ["phone"], acked_peer_ids: ["desktop", "phone"],
    }, [self, desktop, phone]);
    expect(work.countLabel).toBe("2/2");
    expect(work.rows.map(row => row.deviceId)).toEqual(["self", "desktop", "phone"]);
    expect(work.rows.find(row => row.deviceId === "phone")).toMatchObject({
      gated: true, acked: false, statusLabel: "Not shared with this device",
    });
    const edited = computeDeliveryReceipt({ ...item, origin_device_id: "phone" }, [self, desktop, phone]);
    expect(edited.rows.find(row => row.deviceId === "phone")?.acked).toBe(false);
    expect(edited.countLabel).toBe("2/3");
    const incompatible = peerPresenceSummary({
      ...phone, last_error: "signed Circle history contains Space roles; update the peer to reconcile",
    });
    expect(incompatible.online).toBe(false);
    expect(incompatible.statusLabel).toBe("Update needed");
  });

  test("SettingsModal policy, countdown, initials, and peer sorting helpers", () => {
    expect(defaultLimitMibForPlatform("Windows")).toBe(100);
    expect(defaultLimitMibForPlatform("macOS")).toBe(100);
    expect(defaultLimitMibForPlatform("iOS")).toBe(100);
    expect(formatPolicyLimit(50 * MIB_BYTES)).toBe("50 MB");
    expect(formatPolicyLimit(1024 * MIB_BYTES)).toBe("1 GB");
    expect(describeClipboardPolicy({ mode: "off", limit_bytes: 0 })).toBe("Off (history only)");
    expect(describeClipboardPolicy({ mode: "size_limit", limit_bytes: 25 * MIB_BYTES })).toBe(
      "Text + attachments up to 25 MB",
    );
    expect(limitBytesToMibInput(25 * MIB_BYTES, "macOS")).toBe("25");
    expect(buildClipboardPolicy("size_limit", "50")).toEqual({
      policy: { mode: "size_limit", limit_bytes: 50 * MIB_BYTES },
      error: null,
    });
    expect(buildClipboardPolicy("size_limit", "0").policy).toBeNull();
    expect(formatCountdown(125)).toBe("2:05");
    expect(deviceInitials("Prabesh's MacBook")).toBe("PM");

    const nearby: DiscoveredPeerDto[] = [
      {
        device_id: "paired-1",
        device_name: "Already Paired",
        platform: "macOS",
        host: "10.0.0.2",
        port: 4444,
        supports_nearby_pairing: true,
        pairing_port: 4445,
        fingerprint_short: "AAAA",
      },
      {
        device_id: "new-b",
        device_name: "Beta",
        platform: "Linux",
        host: "10.0.0.3",
        port: 4444,
        supports_nearby_pairing: false,
        pairing_port: null,
        fingerprint_short: "BBBB",
      },
      {
        device_id: "new-a",
        device_name: "Alpha",
        platform: "Windows",
        host: "10.0.0.4",
        port: 4444,
        supports_nearby_pairing: true,
        pairing_port: 4445,
        fingerprint_short: "CCCC",
      },
    ];
    expect(sortNearbyPeers(nearby, new Set(["paired-1"])).map((p) => p.device_id)).toEqual([
      "new-a",
      "new-b",
    ]);

    const sortedCircle = sortCirclePeers([
      makePeer({ device_id: "offline", connected: false, transport_tier: null, seen_on_lan: false }),
      makePeer({ device_id: "self", is_self: true }),
      makePeer({ device_id: "lan", connected: true, transport_tier: "Lan" }),
    ]);
    expect(sortedCircle.map((p) => p.device_id)).toEqual(["self", "lan", "offline"]);

    expect(
      peerPresenceSummary(makePeer({ connected: true, transport_tier: "Lan", latency_ms: 1.4 })).detail,
    ).toContain("1.4 ms");
  });
});

describe("Component smoke renders", () => {
  test("OtpPillCard, OtpSettingsSection, OtpCountdownBadge, and Transport render cleanly", () => {
    const now = 1_750_000_000_000;
    const otpItem = makeItem({
      id: "otp-ssr",
      preview_text: "482913",
      expires_at_ms: now + 180_000,
      otp_info: {
        code: "482913",
        service_name: "Stripe",
        sender: "Stripe",
        channel: "clipboard",
        confidence: 0.99,
        ttl_secs: 300,
        raw_message: null,
      },
    });

    const pillHtml = renderToStaticMarkup(
      React.createElement(OtpPillCard, {
        item: otpItem,
        originDeviceName: "iPhone 16 Pro",
        autoCopied: true,
        masked: false,
        nowMs: now,
        index: 0,
        total: 1,
        onToggleMask: () => {},
        onPaste: () => {},
        onCopy: () => {},
        onBurn: () => {},
        onDismiss: () => {},
        onClose: () => {},
      }),
    );
    expect(pillHtml).toContain("Stripe");
    expect(pillHtml).toContain("4");
    expect(pillHtml).toContain("3:00");

    const otpSettingsHtml = renderToStaticMarkup(
      React.createElement(OtpSettingsSection, {
        config: DEFAULT_OTP_CONFIG,
        saving: false,
        onSave: () => {},
        onReset: () => {},
        onNotify: () => {},
      }),
    );
    expect(otpSettingsHtml).toContain("Find verification codes");

    const badgeHtml = renderToStaticMarkup(
      React.createElement(OtpCountdownBadge, { expiresAtMs: now + 90_000, initialNow: now }),
    );
    expect(badgeHtml).toContain("1:30");

    const transportHtml = renderToStaticMarkup(
      React.createElement(Transport, { peer: makePeer({ transport_tier: "Lan" }), showTier: true }),
    );
    expect(transportHtml).toContain("Your network");
  });
});
