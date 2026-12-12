import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ClipCard, Inspector, type ClipActions } from "../src/clips";
import { OtpPillCard } from "../src/OtpPill";
import { OtpSettingsSection } from "../src/OtpSettingsSection";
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
import type { OtpCaptureStatusDto, PasteItemDto } from "../src/types";

const noopActions: ClipActions = {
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

function makeItem(overrides: Partial<PasteItemDto> = {}): PasteItemDto {
  const now = 1_750_000_000_000;
  return {
    id: "clip-smart-1",
    origin_device_id: "dev-iphone",
    origin_device_name: "Prabesh iPhone",
    created_ms: now - 28_000,
    updated_ms: now - 28_000,
    primary_type: "Text",
    preview_text: "Sample note",
    html_content: null,
    rich_source: null,
    source_app_id: null,
    source_app_name: "Messages",
    is_code_snippet: false,
    code_language: null,
    color_info: null,
    is_pinned: false,
    tags: [],
    ocr_text: null,
    url_title: null,
    total_size_bytes: 11,
    file_name: null,
    file_entries: [],
    thumbnail_data_url: null,
    image_width: null,
    image_height: null,
    mime_type: "text/plain",
    blob_cached_locally: true,
    kept_offline: false,
    otp_info: null,
    expires_at_ms: null,
    detected_entities: [],
    ...overrides,
  };
}

describe("UniSync Smart Views & intent classification", () => {
  test("SMART_VIEWS defines all 6 intent lenses and replaces legacy Content types in App.tsx", () => {
    expect(SMART_VIEWS.map(v => v.id)).toEqual([
      "codes",
      "notes",
      "web_contacts",
      "dev_design",
      "media",
      "files",
    ]);
    expect(SMART_VIEWS.map(v => v.name)).toEqual([
      "Codes (OTP)",
      "Notes & Docs",
      "Web & Contacts",
      "Dev & Design",
      "Media",
      "Files",
    ]);

    const appSrc = readFileSync(resolve(import.meta.dir, "../src/App.tsx"), "utf8");
    expect(appSrc).toContain("<span>Smart Views</span>");
    expect(appSrc).not.toContain("<span>Content types</span>");
    expect(appSrc).not.toContain("Rich Text / HTML");

    const mainSrc = readFileSync(resolve(import.meta.dir, "../src/main.tsx"), "utf8");
    expect(mainSrc).toContain('params.get("window") === "otp-pill"');
    expect(mainSrc).toContain("<OtpPillWindow />");
  });

  test("smartLensOf maps OTP, Notes/HTML, Web/Contacts, Dev/Design, Media, and Files accurately", () => {
    const otpClip = makeItem({
      preview_text: "482910",
      otp_info: {
        code: "482910",
        normalized_code: "482910",
        service_name: "GitHub",
        domain_hint: "github.com",
        channel: "sms",
        confidence: 95,
      },
    });
    expect(smartLensOf(otpClip)).toBe("codes");

    const richClip = makeItem({
      primary_type: "Html",
      preview_text: "Formatted paragraph",
      html_content: "<p><strong>Formatted</strong> paragraph</p>",
    });
    expect(smartLensOf(richClip)).toBe("notes");
    expect(hasRichFormatting(richClip)).toBe(true);

    const contactClip = makeItem({
      preview_text: "Reach ops@unisync.org or +1 415 555 0199",
      detected_entities: [
        {
          kind: "email",
          value: "ops@unisync.org",
          label: "ops@unisync.org",
          action_url: "mailto:ops@unisync.org",
        },
        {
          kind: "phone",
          value: "+14155550199",
          label: "+1 415 555 0199",
          action_url: "tel:+14155550199",
        },
      ],
    });
    expect(smartLensOf(contactClip)).toBe("web_contacts");

    const jsonClip = makeItem({
      preview_text: '{"ok":true,"count":3}',
      detected_entities: [{ kind: "json", value: '{"ok":true,"count":3}', label: "JSON (2 keys)" }],
    });
    expect(smartLensOf(jsonClip)).toBe("dev_design");
    expect(smartLensOf(makeItem({ primary_type: "Image" }))).toBe("media");
    expect(smartLensOf(makeItem({ primary_type: "File" }))).toBe("files");
  });
});

describe("Smart OTP formatting, countdown, card, inspector & floating pill", () => {
  test("formatOtpDisplay, otpChannelLabel, and computeOtpCountdown handle masked, active, urgent, and expired codes", () => {
    expect(formatOtpDisplay("482910", false)).toBe("482 910");
    expect(formatOtpDisplay("482910", true)).toBe("••• •••");
    expect(formatOtpDisplay("12345678", false)).toBe("1234 5678");
    expect(formatOtpDisplay("12345678", true)).toBe("•••• ••••");
    expect(formatOtpDisplay("G-482910", false)).toBe("G-482910");

    expect(otpChannelLabel("sms")).toBe("SMS");
    expect(otpChannelLabel("imap")).toBe("IMAP");
    expect(otpChannelLabel("notification")).toBe("Notification");
    expect(otpChannelLabel("shortcut")).toBe("Shortcut");

    const now = 1_750_000_000_000;
    const active = computeOtpCountdown(now + 272_000, now, now - 28_000);
    expect(active.label).toBe("4:32 left");
    expect(active.shortLabel).toBe("4:32");
    expect(active.expired).toBe(false);
    expect(active.urgent).toBe(false);
    expect(active.progress).toBeGreaterThan(0.8);

    const urgent = computeOtpCountdown(now + 15_000, now, now - 285_000);
    expect(urgent.label).toBe("0:15 left");
    expect(urgent.urgent).toBe(true);
    expect(urgent.expired).toBe(false);

    const expired = computeOtpCountdown(now - 5_000, now, now - 305_000);
    expect(expired.label).toBe("Expired");
    expect(expired.expired).toBe(true);
    expect(expired.progress).toBe(0);
  });

  test("ClipCard and Inspector render dedicated Smart OTP cards with mask toggle, countdown, Burn, and Not an OTP", () => {
    const now = 1_750_000_000_000;
    const otpItem = makeItem({
      id: "otp-github-1",
      preview_text: "482910",
      smart_lens: "codes",
      expires_at_ms: now + 272_000,
      otp_info: {
        code: "482910",
        normalized_code: "482910",
        service_name: "GitHub",
        domain_hint: "github.com",
        channel: "sms",
        sender_label: "GitHub",
        confidence: 96,
      },
    });

    const revealedHtml = renderToStaticMarkup(
      React.createElement(ClipCard, {
        item: otpItem,
        selfId: "dev-pc",
        active: true,
        sequence: 0,
        fresh: false,
        now,
        onSelect: () => {},
        onToggle: () => {},
        actions: noopActions,
        onOcr: () => {},
        dragItems: [],
        maskByDefault: false,
        nativeClipboard: true,
      }),
    );
    expect(revealedHtml).toContain("otp-card");
    expect(revealedHtml).toContain("GitHub");
    expect(revealedHtml).toContain("github.com");
    expect(revealedHtml).toContain("SMS");
    expect(revealedHtml).toContain("Prabesh iPhone");
    expect(revealedHtml).toContain("482 910");
    expect(revealedHtml).toContain("4:32 left");
    expect(revealedHtml).toContain("Auto-Paste");
    expect(revealedHtml).toContain("Copy");
    expect(revealedHtml).toContain("Burn");
    expect(revealedHtml).toContain("Not an OTP");

    const maskedHtml = renderToStaticMarkup(
      React.createElement(ClipCard, {
        item: otpItem,
        selfId: "dev-pc",
        active: false,
        sequence: 0,
        fresh: false,
        now,
        onSelect: () => {},
        onToggle: () => {},
        actions: noopActions,
        onOcr: () => {},
        dragItems: [],
        maskByDefault: true,
        nativeClipboard: true,
      }),
    );
    expect(maskedHtml).toContain("••• •••");
    expect(maskedHtml).not.toContain("482 910");

    const inspectorHtml = renderToStaticMarkup(
      React.createElement(Inspector, {
        item: otpItem,
        actions: noopActions,
        onClose: () => {},
        startAction: null,
        nativeClipboard: true,
        maskByDefault: false,
      }),
    );
    expect(inspectorHtml).toContain("Burn across Circle");
    expect(inspectorHtml).toContain("Suppress sender");
    expect(inspectorHtml).toContain("Open github.com");
  });

  test("OtpPillCard renders compact floating pill with countdown progress, mask state, pager, and 1-click actions", () => {
    const now = 1_750_000_000_000;
    const otpItem = makeItem({
      id: "otp-pill-1",
      preview_text: "739104",
      expires_at_ms: now + 180_000,
      created_ms: now - 120_000,
      otp_info: {
        code: "739104",
        normalized_code: "739104",
        service_name: "Stripe",
        domain_hint: "stripe.com",
        channel: "notification",
        confidence: 94,
      },
    });

    const html = renderToStaticMarkup(
      React.createElement(OtpPillCard, {
        item: otpItem,
        originDeviceName: "Pixel 9",
        autoCopied: true,
        masked: false,
        nowMs: now,
        index: 0,
        total: 2,
        onToggleMask: () => {},
        onPaste: () => {},
        onCopy: () => {},
        onBurn: () => {},
        onDismiss: () => {},
        onClose: () => {},
      }),
    );
    expect(html).toContain("otp-pill-surface");
    expect(html).toContain("Stripe");
    expect(html).toContain("Notification");
    expect(html).toContain("Pixel 9");
    expect(html).toContain("739 104");
    expect(html).toContain("Ready");
    expect(html).toContain("1/2");
    expect(html).toContain("3:00");
    expect(html).toContain("Paste");
    expect(html).toContain("Copy");
    expect(html).toContain("Burn");
    expect(html).toContain("Not OTP");
    expect(html).toContain("otp-pill-progress-fill");

    const maskedPill = renderToStaticMarkup(
      React.createElement(OtpPillCard, {
        item: otpItem,
        originDeviceName: "Pixel 9",
        autoCopied: false,
        masked: true,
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
    expect(maskedPill).toContain("••• •••");
    expect(maskedPill).not.toContain("739 104");
  });
});

describe("Notes Formatted/Plain switch, Web & Contacts chips, Dev & Design detectors, and OTP Settings", () => {
  test("Formatted note card renders inline Formatted / Plain switch and Web & Contacts chips render Open/Email/Call/Track", () => {
    const richNote = makeItem({
      id: "note-rich-1",
      primary_type: "Html",
      smart_lens: "notes",
      preview_text: "Quarterly release notes",
      html_content: "<p><strong>Quarterly</strong> release notes</p>",
    });
    const richHtml = renderToStaticMarkup(
      React.createElement(ClipCard, {
        item: richNote,
        selfId: "dev-iphone",
        active: false,
        sequence: 0,
        fresh: false,
        now: Date.now(),
        onSelect: () => {},
        onToggle: () => {},
        actions: noopActions,
        onOcr: () => {},
        dragItems: [],
      }),
    );
    expect(richHtml).toContain("notes-format-switch");
    expect(richHtml).toContain(">Formatted<");
    expect(richHtml).toContain(">Plain<");

    const contactsItem = makeItem({
      id: "web-contacts-1",
      primary_type: "Text",
      smart_lens: "web_contacts",
      preview_text: "https://unisync.org ops@unisync.org +14155550199 1Z999AA10123456784",
      detected_entities: [
        { kind: "url", value: "https://unisync.org", label: "unisync.org", action_url: "https://unisync.org" },
        { kind: "email", value: "ops@unisync.org", label: "ops@unisync.org", action_url: "mailto:ops@unisync.org" },
        { kind: "phone", value: "+14155550199", label: "+1 415 555 0199", action_url: "tel:+14155550199" },
        {
          kind: "tracking_number",
          value: "1Z999AA10123456784",
          label: "UPS 1Z999AA10123456784",
          action_url: "https://www.ups.com/track?tracknum=1Z999AA10123456784",
        },
      ],
    });
    const chips = contextualActionsFor(contactsItem);
    expect(chips.map(c => c.verb)).toEqual(["Open", "Email", "Call", "Track"]);

    const contactsHtml = renderToStaticMarkup(
      React.createElement(ClipCard, {
        item: contactsItem,
        selfId: "dev-iphone",
        active: false,
        sequence: 0,
        fresh: false,
        now: Date.now(),
        onSelect: () => {},
        onToggle: () => {},
        actions: noopActions,
        onOcr: () => {},
        dragItems: [],
      }),
    );
    expect(contactsHtml).toContain(">Open<");
    expect(contactsHtml).toContain(">Email<");
    expect(contactsHtml).toContain(">Call<");
    expect(contactsHtml).toContain(">Track<");
  });

  test("Dev & Design helpers decode JWT header/claims/expiry and pretty-print JSON safely", () => {
    const nowSec = Math.floor(1_750_000_000_000 / 1000);
    const enc = (obj: object) =>
      Buffer.from(JSON.stringify(obj), "utf8").toString("base64url");
    const jwt = `${enc({ alg: "RS256", typ: "JWT" })}.${enc({ sub: "user_42", iss: "unisync.org", exp: nowSec + 3600 })}.sig`;

    const decoded = parseJwtEntity(
      { kind: "jwt", value: jwt, label: "JWT (RS256)" },
      nowSec * 1000,
    );
    expect(decoded).not.toBeNull();
    expect(decoded!.alg).toBe("RS256");
    expect(decoded!.sub).toBe("user_42");
    expect(decoded!.expired).toBe(false);

    const expiredJwt = `${enc({ alg: "HS256", typ: "JWT" })}.${enc({ sub: "old", exp: nowSec - 60 })}.sig`;
    const decodedExpired = parseJwtEntity(
      { kind: "jwt", value: expiredJwt, label: "JWT (HS256)" },
      nowSec * 1000,
    );
    expect(decodedExpired!.expired).toBe(true);

    const jsonRes = inspectJsonText('{"service":"unisync","e2ee":true}');
    expect(jsonRes).not.toBeNull();
    expect(jsonRes!.summary).toBe("JSON object · 2 keys");
    expect(jsonRes!.formatted).toContain('\n  "service": "unisync"');
    expect(inspectJsonText("plain text")).toBeNull();

    const jwtItem = makeItem({
      id: "dev-jwt-1",
      smart_lens: "dev_design",
      preview_text: jwt,
      detected_entities: [{ kind: "jwt", value: jwt, label: "JWT (RS256)" }],
    });
    const inspectorHtml = renderToStaticMarkup(
      React.createElement(Inspector, {
        item: jwtItem,
        actions: noopActions,
        onClose: () => {},
        startAction: null,
        nativeClipboard: true,
      }),
    );
    expect(inspectorHtml).toContain("Decoded JWT");
    expect(inspectorHtml).toContain("RS256");
    expect(inspectorHtml).toContain("user_42");
  });

  test("OtpSettingsSection renders toggles, TTL presets, custom rules, suppressed senders, Windows notifications, native host & IMAP bridge", () => {
    const status: OtpCaptureStatusDto = {
      platform: "windows",
      notification_access: "unspecified",
      notification_watcher_running: false,
      notification_detail: "Grant notification access to detect SMS/Email toasts locally.",
      imap_running: true,
      imap_summary: {
        enabled: true,
        host: "imap.example.com",
        port: 993,
        username: "user@example.com",
        has_password: true,
        mailbox: "INBOX",
        poll_interval_secs: 15,
        use_idle: true,
        use_tls: true,
        running: true,
        last_error: null,
      },
      owner_ipc_running: true,
      native_host_registered: true,
      native_host_browsers: ["Chrome", "Edge", "Firefox"],
      native_host_binary: "C:\\Program Files\\UniSync\\unisync.exe",
      native_host_extension_ids: ["abcdefghijklmnopabcdefghijklmnop"],
    };

    const html = renderToStaticMarkup(
      React.createElement(OtpSettingsSection, {
        initialConfig: {
          ...DEFAULT_OTP_CONFIG,
          suppressed_senders: ["PromoAlerts"],
          suppressed_apps: ["com.spam.app"],
          custom_rules: [
            {
              id: "r1",
              name: "Regional Bank",
              pattern: "(?i)netcode[:\\s]+(\\d{6})",
              service_hint: "CommBank",
              enabled: true,
            },
          ],
        },
        initialStatus: status,
        run: async () => true,
        notify: () => {},
      }),
    );

    expect(html).toContain("OTP &amp; Verification Codes");
    expect(html).toContain("Enable smart OTP sync");
    expect(html).toContain("Auto-copy incoming codes to clipboard");
    expect(html).toContain("Auto-clear clipboard on expiry");
    expect(html).toContain("Burn after paste across Circle");
    expect(html).toContain("Mask codes by default (screen-share safe)");
    expect(html).toContain(">2m<");
    expect(html).toContain(">5m<");
    expect(html).toContain(">10m<");
    expect(html).toContain("Regional Bank");
    expect(html).toContain("CommBank");
    expect(html).toContain("PromoAlerts");
    expect(html).toContain("App: com.spam.app");
    expect(html).toContain("Windows Notification OTP Bridge");
    expect(html).toContain("Request Notification Access");
    expect(html).toContain("Browser Extension Native Messaging");
    expect(html).toContain("Registered (3)");
    expect(html).toContain("Local IMAP Email OTP Bridge");
    expect(html).toContain("BODY.PEEK");
    expect(html).toContain("In OS vault");
    expect(html).toContain("Test Connection");
  });
});
