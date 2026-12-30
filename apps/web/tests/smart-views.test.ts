import { describe, expect, test } from "bun:test";
import { xchacha20poly1305 } from "@noble/ciphers/chacha";
import { encode } from "cborg";
import {
  classifySmartLens,
  cleanUrl,
  clip,
  colorContrast,
  colorCssVar,
  decodeJwtPreview,
  deriveReceiptState,
  detectEntities,
  detectLocalOtp,
  downloadName,
  fileClip,
  formatOtpCode,
  formatOtpCountdown,
  formats,
  getPrimaryQuickAction,
  isOtpExpired,
  maskOtpCode,
  normalizeOtpCode,
  prettifyJson,
  rankOtpsForHostname,
  smartLenses,
  srgbToOklch,
  stripTrackingParams,
} from "../src/clips";
import { openClip, sealClip, type Session } from "../src/relay";

test("image actions distinguish metadata, relay thumbnails and original files", () => {
  const remote = { ...clip("scan.png", "image"), name: "scan.png", lazy: true };
  expect(getPrimaryQuickAction(remote)).toEqual({ id: "copy-plain", label: "Copy name" });
  expect(downloadName(remote)).toBeUndefined();
  for (const [type, ext] of [["image/jpeg", "jpg"], ["image/webp", "webp"], ["image/png", "png"]]) {
    const preview = { ...remote, blob: new Blob(["preview"], { type }) };
    expect(getPrimaryQuickAction(preview)).toEqual({ id: "copy", label: "Copy preview" });
    expect(downloadName(preview)).toBe("scan-preview." + ext);
  }
  const full = fileClip(new Blob(["original"], { type: "image/png" }), "scan.png");
  expect(getPrimaryQuickAction(full)).toEqual({ id: "copy", label: "Copy PNG" });
  expect(downloadName(full)).toBe("scan.png");
});

async function makeSession(): Promise<Session> {
  return {
    base: "https://relay.invalid",
    token: "",
    tag: "ab".repeat(32),
    epoch: 1,
    fingerprint: "",
    afterSeq: 0,
    key: await crypto.subtle.importKey(
      "raw",
      new Uint8Array(32).fill(0x21),
      "HKDF",
      false,
      ["deriveBits"],
    ),
  };
}

async function sealRawRecord(access: Session, record: Record<string, unknown>) {
  const id = crypto.randomUUID();
  const nonce = crypto.getRandomValues(new Uint8Array(24));
  const tag = Uint8Array.from(access.tag.match(/../g)!, (s) => parseInt(s, 16));
  const uuid = Uint8Array.from(id.replaceAll("-", "").match(/../g)!, (s) =>
    parseInt(s, 16),
  );
  const epoch = new Uint8Array(8);
  new DataView(epoch.buffer).setBigUint64(0, BigInt(access.epoch));
  const suffix = [...uuid, ...epoch];
  const info = Uint8Array.from([
    ...new TextEncoder().encode("unisync-relay-item-key-v1"),
    ...suffix,
  ]);
  const key = new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: "HKDF", hash: "SHA-256", salt: tag, info },
      access.key,
      256,
    ),
  );
  const ciphertext = xchacha20poly1305(
    key,
    nonce,
    Uint8Array.from([...tag, ...suffix]),
  ).encrypt(encode({ PushPaste: record }));
  return {
    envelope_id: id,
    circle_routing_tag: Array.from(tag),
    epoch: access.epoch,
    nonce: Array.from(nonce),
    ciphertext: Array.from(ciphertext),
    created_at_ms: Date.now(),
    ttl_secs: 86400,
  };
}

function makeSampleJwt(payloadObj: Record<string, unknown>, alg = "RS256") {
  const b64u = (obj: Record<string, unknown>) =>
    Buffer.from(JSON.stringify(obj), "utf8").toString("base64url");
  return `${b64u({ alg, typ: "JWT" })}.${b64u(payloadObj)}.signature_segment_ok`;
}

describe("Smart Views classification", () => {
  test("classifies items into all 6 UniSync Smart Views", () => {
    expect([...smartLenses]).toEqual([
      "codes",
      "notes",
      "web_contacts",
      "dev_design",
      "media",
      "files",
    ]);

    const otpItem = clip("Your GitHub verification code is 482910");
    expect(classifySmartLens(otpItem)).toBe("codes");

    // Dismissing an OTP returns it cleanly to Notes & Docs
    expect(
      classifySmartLens({
        ...otpItem,
        otpInfo: undefined,
        expiresAtMs: undefined,
        otpDismissed: true,
      }),
    ).toBe("notes");

    expect(classifySmartLens(clip("Plain release checklist", "text"))).toBe("notes");
    expect(classifySmartLens(clip("<p><strong>Formatted</strong> note</p>", "html"))).toBe("notes");
    expect(classifySmartLens(clip("https://unisync.org/releases"))).toBe("web_contacts");
    expect(classifySmartLens(clip("Reach support@unisync.org"))).toBe("web_contacts");
    expect(classifySmartLens(clip("Call +1 415-555-0199 now"))).toBe("web_contacts");
    expect(classifySmartLens(clip("UPS parcel 1Z999AA10123456784"))).toBe("web_contacts");
    expect(classifySmartLens(clip("const x = 42;"))).toBe("dev_design");
    expect(classifySmartLens(clip('{"service":"unisync","ok":true}'))).toBe("dev_design");
    expect(classifySmartLens(clip("550e8400-e29b-41d4-a716-446655440000"))).toBe("dev_design");
    expect(classifySmartLens(clip("#14B8A6"))).toBe("dev_design");
    expect(classifySmartLens(clip("rgb(75, 72, 224)"))).toBe("dev_design");
    expect(classifySmartLens(clip("photo.png", "image", "Browser", false))).toBe("media");
    expect(classifySmartLens(clip("bundle.zip", "file", "Browser", false))).toBe("files");
  });
});

describe("OTP extraction, normalization, expiry, and hostname ranking", () => {
  test("extracts standalone, prefixed, prose, and WebOTP verification codes with TTL", () => {
    const now = 1_760_000_000_000;

    const standalone = detectLocalOtp("482910", { now });
    expect(standalone?.otpInfo.normalizedCode).toBe("482910");
    expect(standalone?.expiresAtMs).toBe(now + 300_000);

    const prefixed = detectLocalOtp("G-519284", { now });
    expect(prefixed?.otpInfo.normalizedCode).toBe("519284");
    expect(prefixed?.otpInfo.serviceName).toBe("Google");
    expect(prefixed?.otpInfo.domainHint).toBe("google.com");

    const prose = detectLocalOtp(
      "Your Stripe security code is 839-201. Valid for 10 minutes.",
      { now, channel: "sms" },
    );
    expect(prose?.otpInfo.normalizedCode).toBe("839201");
    expect(prose?.otpInfo.serviceName).toBe("Stripe");
    expect(prose?.otpInfo.domainHint).toBe("stripe.com");
    expect(prose?.ttlSecs).toBe(600);
    expect(prose?.expiresAtMs).toBe(now + 600_000);

    const webOtp = detectLocalOtp("Use 741852 to log in.\n@accounts.example.io #741852", { now });
    expect(webOtp?.otpInfo.normalizedCode).toBe("741852");
    expect(webOtp?.otpInfo.domainHint).toBe("accounts.example.io");

    expect(normalizeOtpCode("WA-482-910")).toBe("482910");
    expect(formatOtpCode("482910")).toBe("482 910");
    expect(maskOtpCode("482910")).toBe("••• •••");
    expect(formatOtpCountdown(now + 125_000, now)).toBe("2:05");
    expect(formatOtpCountdown(now - 500, now)).toBe("Expired");
    expect(isOtpExpired({ expiresAtMs: now - 1 }, now)).toBe(true);
    expect(isOtpExpired({ expiresAtMs: now + 5000 }, now)).toBe(false);
  });

  test("rejects non-OTP false positives like hex colors, currency, years, and order numbers", () => {
    expect(detectLocalOtp("#482910")).toBeUndefined();
    expect(detectLocalOtp("$482910")).toBeUndefined();
    expect(detectLocalOtp("Your order #482910 has shipped")).toBeUndefined();
    expect(detectLocalOtp("Invoice total is $125000 for 2026")).toBeUndefined();
  });

  test("ranks OTPs by domain_hint match and filters expired codes", () => {
    const now = 1_760_000_000_000;
    const list = [
      {
        id: "expired",
        created: now - 1_000,
        expiresAtMs: now - 10,
        otpInfo: { code: "000000", normalizedCode: "000000", domainHint: "github.com", channel: "sms" as const, confidence: 99 },
      },
      {
        id: "newer-other",
        created: now - 2_000,
        expiresAtMs: now + 180_000,
        otpInfo: { code: "111111", normalizedCode: "111111", domainHint: "linear.app", channel: "email" as const, confidence: 95 },
      },
      {
        id: "matching-github",
        created: now - 30_000,
        expiresAtMs: now + 180_000,
        otpInfo: { code: "482910", normalizedCode: "482910", domainHint: "github.com", serviceName: "GitHub", channel: "sms" as const, confidence: 92 },
      },
    ];
    const ranked = rankOtpsForHostname(list, "auth.github.com", now);
    expect(ranked.map((i) => i.id)).toEqual(["matching-github", "newer-other"]);
  });

  test("same-site codes follow real copies even after pin or undo changes a revision", () => {
    const otpInfo = { code: "123456", normalizedCode: "123456", domainHint: "example.org",
      channel: "sms" as const, confidence: 90 };
    const ranked = rankOtpsForHostname([
      { id: "edited", created: 10, updated: 90, otpInfo },
      { id: "recent", created: 30, updated: 30, otpInfo },
      { id: "copied", created_ms: 5, copied_ms: 40, updated_ms: 75, otpInfo },
      { id: "promoted", created: 1, promotedAt: 50, otpInfo },
    ], "example.org", 100);
    expect(ranked.map((item) => item.id)).toEqual(["promoted", "copied", "recent", "edited"]);
  });
});

describe("Local Data Detectors (JWT, JSON, UUID, Color+OKLCH, Contacts, Tracking)", () => {
  test("decodes active and expired JWTs safely client-side", () => {
    const now = 1_760_000_000_000;
    const activeToken = makeSampleJwt({
      sub: "user_123",
      iss: "https://auth.unisync.org",
      exp: Math.floor(now / 1000) + 3600,
    });
    const expiredToken = makeSampleJwt({
      sub: "user_old",
      exp: Math.floor(now / 1000) - 60,
    });

    const activePreview = decodeJwtPreview(activeToken, now);
    expect(activePreview?.alg).toBe("RS256");
    expect(activePreview?.sub).toBe("user_123");
    expect(activePreview?.expired).toBe(false);

    const expiredPreview = decodeJwtPreview(expiredToken, now);
    expect(expiredPreview?.expired).toBe(true);

    const jwtClip = clip(activeToken, "text", "Browser", false);
    expect(classifySmartLens(jwtClip)).toBe("dev_design");
    const entities = detectEntities(jwtClip, now);
    expect(entities.some((e) => e.kind === "jwt" && e.label.includes("active"))).toBe(true);
  });

  test("detects JSON summaries, UUIDs, URLs, emails, phones, tracking numbers, and OKLCH colors", () => {
    const jsonEntities = detectEntities(clip('{"name":"UniSync","stage":"2B"}', "code", "Browser", false));
    expect(jsonEntities.some((e) => e.kind === "json" && e.label === "JSON object (2 keys)")).toBe(true);

    const uuidEntities = detectEntities(clip("ID: 550e8400-e29b-41d4-a716-446655440000", "text", "Browser", false));
    expect(uuidEntities.some((e) => e.kind === "uuid" && e.label === "UUID v4")).toBe(true);

    const webEntities = detectEntities(
      clip(
        "Email alice@unisync.org, call +1 415-555-0199, track 1Z999AA10123456784 at https://unisync.org/help",
        "text",
        "Browser",
        false,
      ),
    );
    expect(webEntities.some((e) => e.kind === "email" && e.actionUrl === "mailto:alice@unisync.org")).toBe(true);
    expect(webEntities.some((e) => e.kind === "phone" && e.actionUrl === "tel:+14155550199")).toBe(true);
    expect(
      webEntities.some(
        (e) =>
          e.kind === "tracking_number" &&
          e.value === "1Z999AA10123456784" &&
          e.actionUrl?.includes("ups.com"),
      ),
    ).toBe(true);
    expect(webEntities.some((e) => e.kind === "url" && e.label === "unisync.org")).toBe(true);

    const [okL, okC, okH] = srgbToOklch(75, 72, 224);
    expect(okL).toBeGreaterThan(0.45);
    expect(okL).toBeLessThan(0.6);
    expect(okC).toBeGreaterThan(0.2);
    expect(okH).toBeGreaterThan(250);

    const colorFmt = formats("#4B48E0");
    expect(colorFmt.HEX).toBe("#4B48E0");
    expect(colorFmt.OKLCH).toMatch(/^oklch\(/);
    const wcag = colorContrast("#4B48E0");
    expect(wcag.vsWhite).toBeGreaterThan(4.5);
    expect(wcag.whiteGrade).toBe("AA");
  });
});

describe("Encrypted Circle CBOR relay otp_info & expires_at_ms decoding", () => {
  test("decodes native CBOR PushPaste envelope with otp_info and future expires_at_ms", async () => {
    const access = await makeSession();
    const now = Date.now();
    const expires = now + 240_000;
    const env = await sealRawRecord(access, {
      id: new Uint8Array(16).fill(0x55),
      origin_device_id: Array(16).fill(0x22),
      created_hlc: { physical_ms: now, logical: 1, node_id: Array(16).fill(0x22) },
      updated_hlc: { physical_ms: now, logical: 1, node_id: Array(16).fill(0x22) },
      primary_type: "Text",
      representations: [
        {
          rep_type: "Text",
          mime_type: "text/plain; charset=utf-8",
          inline_data: Array.from(new TextEncoder().encode("482910")),
          blob_ref: null,
          size_bytes: 6,
        },
      ],
      source_app_name: "Galaxy S24",
      is_code_snippet: false,
      is_pinned: false,
      is_deleted: false,
      tags: [],
      total_size_bytes: 6,
      expires_at_ms: expires,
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

    const opened = await openClip(access, env);
    expect(opened).toBeDefined();
    expect(opened?.text).toBe("482910");
    expect(opened?.expiresAtMs).toBe(expires);
    expect(opened?.otpInfo).toEqual({
      code: "482910",
      normalizedCode: "482910",
      serviceName: "GitHub",
      domainHint: "github.com",
      channel: "sms",
      senderLabel: "GitHub",
      confidence: 96,
      consumedAtMs: undefined,
    });
    expect(classifySmartLens(opened!)).toBe("codes");
  });

  test("automatically drops expired CBOR OTP envelopes", async () => {
    const access = await makeSession();
    const now = Date.now();
    const expiredEnv = await sealRawRecord(access, {
      id: new Uint8Array(16).fill(0x66),
      origin_device_id: Array(16).fill(0x22),
      created_hlc: { physical_ms: now - 600_000, logical: 0, node_id: Array(16).fill(0x22) },
      updated_hlc: { physical_ms: now - 600_000, logical: 0, node_id: Array(16).fill(0x22) },
      primary_type: "Text",
      representations: [
        {
          rep_type: "Text",
          mime_type: "text/plain",
          inline_data: Array.from(new TextEncoder().encode("999111")),
          blob_ref: null,
          size_bytes: 6,
        },
      ],
      source_app_name: "Messages",
      is_code_snippet: false,
      is_pinned: false,
      is_deleted: false,
      tags: [],
      total_size_bytes: 6,
      expires_at_ms: now - 10_000,
      otp_info: {
        code: "999111",
        normalized_code: "999111",
        channel: "sms",
        confidence: 95,
      },
    });

    const opened = await openClip(access, expiredEnv);
    expect(opened).toBeUndefined();
  });

  test("round-trips OTP clip through sealClip -> openClip preserving otp_info and expires_at_ms", async () => {
    const access = await makeSession();
    const otpClip = clip("Your GitHub verification code is 640128");
    const sealed = await sealClip(access, otpClip);
    const opened = await openClip(access, sealed);
    expect(opened?.otpInfo?.normalizedCode).toBe("640128");
    expect(opened?.otpInfo?.serviceName).toBe("GitHub");
    expect(opened?.otpInfo?.domainHint).toBe("github.com");
    expect(opened?.expiresAtMs).toBe(otpClip.expiresAtMs);
    expect(classifySmartLens(opened!)).toBe("codes");
  });
});

describe("v2.0 Clean URL stripping & Translucent Circular Receipt derivation", () => {
  test("strips ?utm_* and tracking query params while preserving meaningful params & hash", () => {
    const dirty =
      "https://unisync.org/releases?utm_source=hn&utm_medium=social&ref=frontpage&v=2.0#changelog";
    const result = stripTrackingParams(dirty);
    expect(result.cleaned).toBe(true);
    expect(result.removedCount).toBe(3);
    expect(result.removedParams).toEqual(["utm_source", "utm_medium", "ref"]);
    expect(result.url).toBe("https://unisync.org/releases?v=2.0#changelog");
    expect(cleanUrl(dirty)).toBe("https://unisync.org/releases?v=2.0#changelog");
    expect(getPrimaryQuickAction(clip(dirty)).id).toBe("copy-clean-url");

    const clean = "https://unisync.org/releases?v=2.0";
    expect(stripTrackingParams(clean).cleaned).toBe(false);
    expect(getPrimaryQuickAction(clip(clean)).id).toBe("copy");

    expect(colorCssVar("#245EE2")).toBe("--color-swatch: #245EE2;");
    expect(prettifyJson('{"ok":true}')).toBe('{\n  "ok": true\n}');
  });

  test("derives local, online, limit, and all receipt badge states accurately", () => {
    const base = clip("Encrypted precision", "text", "Browser", false);
    expect(deriveReceiptState(base).state).toBe("local");
    // A connected relay says nothing about a clip that was never uploaded or received.
    expect(deriveReceiptState(base, { relayConnected: true }).state).toBe("local");
    // Uploading is not delivery; only a clip read from the relay counts as remote.
    expect(deriveReceiptState({ ...base, syncedViaRelay: true }).state).toBe("local");
    expect(deriveReceiptState({ ...base, syncedViaRelay: true, source: "Circle · Mac" }).state).toBe("online");
    expect(
      deriveReceiptState({ ...base, ackedPeerIds: ["Mac"], circlePeerCount: 3 }).state,
    ).toBe("online");
    expect(
      deriveReceiptState({ ...base, ackedPeerIds: ["Mac", "PC"], circlePeerCount: 2 }).state,
    ).toBe("all");
    expect(
      deriveReceiptState(
        { ...clip("archive.zip", "file", "Circle · Mac", false), lazy: true, sizeBytes: 15_000_000 },
        { relayConnected: true },
      ).state,
    ).toBe("limit");
  });
});
