import { describe, expect, test } from "bun:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  DEVICE_TINTS,
  getDeviceTint,
  getDeviceTintSlot,
  maskSecretPreview,
  screenItemLocally,
  screenItemsLocally,
} from "../src/api";
import { deriveMotifTiles, VerificationMotif } from "../src/motif";
import type { PasteItemDto } from "../src/types";

function makeClip(overrides: Partial<PasteItemDto> = {}): PasteItemDto {
  return {
    id: overrides.id ?? "clip-1",
    primary_type: "Text",
    preview_text: "Quarterly product roadmap notes",
    source_app_name: "Notes",
    source_app_id: "com.apple.Notes",
    origin_device_id: "dev-mac",
    created_ms: 1_750_000_000_000,
    updated_ms: 1_750_000_000_000,
    is_pinned: false,
    is_favorite: false,
    is_kept_offline: false,
    blob_cached_locally: true,
    total_size_bytes: 64,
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

describe("6-Layer Sensitive Item Shield + Pending OCR + Personal Space Guard (CD-15, CD-19)", () => {
  test("Layer 1: catches structured OTP, expiring clips, and bare 6-digit codes", () => {
    const otpClip = makeClip({
      id: "otp-1",
      preview_text: "482913",
      otp_info: {
        code: "482913",
        service_name: "GitHub",
        sender: null,
        channel: "clipboard",
        confidence: 0.98,
        ttl_secs: 300,
        raw_message: null,
      },
      expires_at_ms: Date.now() + 180_000,
    });
    const findings = screenItemLocally(otpClip);
    expect(findings).toHaveLength(1);
    expect(findings[0].layer).toBe(1);
    expect(findings[0].rule_id).toBe("OtpCode");
    expect(findings[0].severity).toBe("block");
    expect(findings[0].masked_preview).toBe("482 •••");

    const bareCode = screenItemLocally(makeClip({ id: "otp-2", preview_text: "719-402" }));
    expect(bareCode[0]?.layer).toBe(1);
    expect(bareCode[0]?.rule_id).toBe("OtpCode");
  });

  test("Layer 2: catches JWTs, Authorization Bearer headers, and session cookies", () => {
    const jwt =
      "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJ1c2VyXzEyMyIsInJvbGUiOiJhZG1pbiJ9.signaturepayload12345";
    expect(screenItemLocally(makeClip({ preview_text: jwt }))[0]).toMatchObject({
      layer: 2,
      rule_id: "JwtOrBearer",
      severity: "block",
    });

    expect(
      screenItemLocally(makeClip({ preview_text: "Authorization: Bearer supersecret_token_98765" }))[0],
    ).toMatchObject({
      layer: 2,
      rule_id: "JwtOrBearer",
    });

    expect(
      screenItemLocally(makeClip({ preview_text: "connect.sid=s%3Aabcdef1234567890" }))[0],
    ).toMatchObject({
      layer: 2,
      rule_id: "JwtOrBearer",
    });
  });

  test("Layer 3: catches PEM keys, cloud/API tokens, DB URIs with passwords, and .env secrets", () => {
    const secretSamples = [
      ["-----BEGIN OPENSSH", "PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjE=\n-----END OPENSSH", "PRIVATE KEY-----"].join(" "),
      ["AKIA", "IOSFODNN7EXAMPLE"].join(""),
      ["ghp", "1234567890abcdefghij1234567890"].join("_"),
      ["sk", "live", "51N9xAbCdEfGhIjKlMnOpQrSt"].join("_"),
      ["sk", "proj", "AbCdEfGhIjKlMnOpQrStUvWxYz"].join("-"),
      "postgres://admin:supersecret@db.internal:5432/prod",
      "STRIPE_API_KEY=live_9988776655",
    ];

    for (const sample of secretSamples) {
      const findings = screenItemLocally(makeClip({ preview_text: sample }));
      expect(findings.length).toBeGreaterThan(0);
      expect(findings[0].layer).toBe(3);
      expect(findings[0].rule_id).toBe("SecretCredential");
      expect(findings[0].severity).toBe("block");
    }
  });

  test("Layer 4: catches password vault apps & high-entropy passwords without false-positiving safe tokens", () => {
    const fromVault = screenItemLocally(
      makeClip({
        source_app_name: "1Password",
        source_app_id: "com.1password.1password",
        preview_text: "correct-horse-battery",
      }),
    );
    expect(fromVault[0]).toMatchObject({
      layer: 4,
      rule_id: "PasswordHeuristic",
      severity: "block",
    });

    const highEntropy = screenItemLocally(makeClip({ preview_text: "K9$mP2#xQ8!vL4@nR7&z" }));
    expect(highEntropy[0]).toMatchObject({
      layer: 4,
      rule_id: "PasswordHeuristic",
    });

    // Safe allowlist items MUST NOT trigger Layer 4 false positives
    const safeSamples = [
      makeClip({ preview_text: "Ship v5.1 release notes by Friday afternoon." }),
      makeClip({ preview_text: "https://unisync.dev/releases/v5-1?ref=changelog", primary_type: "Url" }),
      makeClip({ preview_text: "550e8400-e29b-41d4-a716-446655440000" }),
      makeClip({ preview_text: "#2FE39A", primary_type: "Color" }),
      makeClip({ preview_text: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855" }),
      makeClip({ preview_text: "/Users/prabesh/Projects/unisync/README.md" }),
      makeClip({ preview_text: "const x = fn(a, b);", is_code_snippet: true }),
    ];

    for (const safe of safeSamples) {
      expect(screenItemLocally(safe)).toEqual([]);
    }
  });

  test("Layer 5 + Pending OCR Advisory (CD-15): catches sensitive files, OCR secrets, and pending OCR", () => {
    const envFile = screenItemLocally(
      makeClip({
        primary_type: "File",
        preview_text: ".env.production",
        file_name: ".env.production",
      }),
    );
    expect(envFile[0]).toMatchObject({
      layer: 5,
      rule_id: "SensitiveFileOrOcr",
      severity: "block",
    });

    const sshKeyEntry = screenItemLocally(
      makeClip({
        primary_type: "File",
        preview_text: "keys",
        file_name: "keys.zip",
        file_entries: [{ relative_path: "ssh/id_ed25519", size_bytes: 419, is_dir: false }],
      }),
    );
    expect(sshKeyEntry[0]).toMatchObject({
      layer: 5,
      rule_id: "SensitiveFileOrOcr",
    });

    const ocrSecret = screenItemLocally(
      makeClip({
        primary_type: "Image",
        preview_text: "Screenshot",
        ocr_status: "ready",
        ocr_text: "AWS_ACCESS_KEY=AKIAIOSFODNN7EXAMPLE",
      }),
    );
    expect(ocrSecret[0]).toMatchObject({
      layer: 5,
      rule_id: "SensitiveFileOrOcr",
      severity: "block",
    });

    const pendingOcr = screenItemLocally(
      makeClip({
        primary_type: "Image",
        preview_text: "Screenshot",
        file_name: "screen.png",
        ocr_status: "pending",
        ocr_text: null,
      }),
    );
    expect(pendingOcr).toHaveLength(1);
    expect(pendingOcr[0]).toMatchObject({
      layer: 5,
      rule_id: "PendingOcrAdvisory",
      severity: "advisory",
    });
  });

  test("Layer 6 Personal Space Guard (CD-19): blocks Personal clips when Spaces enabled, allows Work clips", () => {
    const personalClip = makeClip({ id: "p-1", space_id: "personal", preview_text: "Grocery list" });
    const workClip = makeClip({ id: "w-1", space_id: "work", preview_text: "Sprint architecture diagram" });

    // Spaces disabled -> neither triggers Layer 6
    expect(screenItemsLocally([personalClip, workClip], { spacesEnabled: false })).toEqual({});

    // Spaces enabled -> Personal clip is auto-excluded by Layer 6, Work clip is clean
    const map = screenItemsLocally([personalClip, workClip], { spacesEnabled: true });
    expect(Object.keys(map)).toEqual(["p-1"]);
    expect(map["p-1"][0]).toMatchObject({
      layer: 6,
      rule_id: "PersonalSpaceGuard",
      severity: "block",
      overridable: true,
    });
  });

  test("maskSecretPreview redacts middle characters without leaking full credential", () => {
    expect(maskSecretPreview("482913")).toBe("482 •••");
    expect(maskSecretPreview(["ghp", "1234567890abcdefghij"].join("_"))).toBe("ghp_1234•••••hij");
    expect(maskSecretPreview("")).toBe("••••••");
  });
});

describe("Plane 3 Hardware Device Tints (CD-13) & 4-Tile Verification Motif (§6.3)", () => {
  test("DEVICE_TINTS defines 8 unique slots and getDeviceTintSlot is deterministic with collision avoidance", () => {
    expect(DEVICE_TINTS).toHaveLength(8);
    expect(getDeviceTint(0).name).toBe("Periwinkle");
    expect(getDeviceTint(7).name).toBe("Titanium Slate");

    // Deterministic for same device ID
    const slotA = getDeviceTintSlot("macbook-pro-m4");
    expect(getDeviceTintSlot("macbook-pro-m4")).toBe(slotA);
    expect(slotA).toBeGreaterThanOrEqual(0);
    expect(slotA).toBeLessThan(8);

    // Explicit override takes priority
    expect(getDeviceTintSlot("macbook-pro-m4", new Set([slotA]), 5)).toBe(5);

    // Assigning 8 distinct devices fills all 8 unique slots with zero collisions
    const used = new Set<number>();
    for (let i = 0; i < 8; i++) {
      const assigned = getDeviceTintSlot(`circle-device-${i}`, used);
      expect(used.has(assigned)).toBe(false);
      used.add(assigned);
    }
    expect(used.size).toBe(8);
  });

  test("deriveMotifTiles is deterministic, uses EKM bytes [4..8], and produces 4 distinct tones", () => {
    const ekmBytes = new Uint8Array([0xaa, 0xbb, 0xcc, 0xdd, 0x12, 0x34, 0x56, 0x78]);
    const ekmHex = "aabbccdd12345678";
    const fromBytes = deriveMotifTiles(ekmBytes);
    const fromHex = deriveMotifTiles(ekmHex);
    const fromTail4 = deriveMotifTiles(new Uint8Array([0x12, 0x34, 0x56, 0x78]));

    expect(fromBytes).toEqual(fromHex);
    expect(fromBytes).toEqual(fromTail4);
    expect(fromBytes).toHaveLength(4);

    // 4 distinct tone indices across the 4 motif tiles
    expect(new Set(fromBytes.map((t) => t.toneIndex)).size).toBe(4);
    for (const tile of fromBytes) {
      expect(["solid", "dot", "ring", "slash"]).toContain(tile.shape);
      expect(tile.color).toMatch(/^#[0-9A-F]{6}$/i);
    }

    // Different pairing seeds produce different motifs
    expect(deriveMotifTiles("pair-session-alpha")).not.toEqual(deriveMotifTiles("pair-session-beta"));

    // SSR smoke check for VerificationMotif component
    const markup = renderToStaticMarkup(
      React.createElement(VerificationMotif, { seed: ekmHex, size: 48 }),
    );
    expect(markup).toContain("<svg");
    expect(markup).toContain("4-tile verification motif");
    expect(markup).toContain("Verification motif:");
  });
});
