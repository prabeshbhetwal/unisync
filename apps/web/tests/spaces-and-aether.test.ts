import { describe, expect, test } from "bun:test";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { xchacha20poly1305 } from "@noble/ciphers/chacha";
import { encode } from "cborg";
import {
  clip,
  clipSpaces,
  countClipsBySpace,
  filterClipsBySpace,
  normalizeClipSpace,
  resolveClipSpace,
  spaceLabels,
} from "../src/clips";
import { openClip, sealClip, type Session } from "../src/relay";

const webRoot = new URL("../", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");

function collectFiles(dir: string): string[] {
  const results: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) results.push(...collectFiles(full));
    else results.push(full);
  }
  return results;
}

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

async function sealCustomPayload(access: Session, payload: unknown) {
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
  ).encrypt(encode(payload));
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

describe("UniSync Aether v5.1 Space classification & filtering (CD-16 / CD-18)", () => {
  test("normalizes space values and defaults legacy v1 records safely to personal", () => {
    expect([...clipSpaces]).toEqual(["personal", "work"]);
    expect(spaceLabels).toEqual({ personal: "Personal", work: "Work" });

    expect(normalizeClipSpace("personal")).toBe("personal");
    expect(normalizeClipSpace("Personal")).toBe("personal");
    expect(normalizeClipSpace("work")).toBe("work");
    expect(normalizeClipSpace(" WORK ")).toBe("work");
    expect(normalizeClipSpace(1)).toBe("work");
    expect(normalizeClipSpace(0)).toBe("personal");
    expect(normalizeClipSpace(undefined)).toBe("personal");
    expect(normalizeClipSpace(null)).toBe("personal");
    expect(normalizeClipSpace("unknown-value")).toBe("personal");

    // Legacy v1 record with no space field resolves to personal
    expect(resolveClipSpace({} as { space?: "personal" | "work" })).toBe("personal");
    expect(resolveClipSpace({ space_id: "work" })).toBe("work");
    expect(resolveClipSpace({ space: "work" })).toBe("work");
    expect(resolveClipSpace(undefined)).toBe("personal");
  });

  test("filters and counts clips cleanly across All, Personal, and Work Spaces", () => {
    const personalClip = clip("Home groceries list", "text", "Browser", false, "personal");
    const workClip = clip("SELECT * FROM invoices;", "code", "Browser", false, "work");
    const legacyV1Clip = { ...clip("Legacy v1 clip", "text", "Browser", false), space: undefined };
    const workUrl = clip("https://linear.app/unisync", "url", "Browser", false, "work");

    const all = [personalClip, workClip, legacyV1Clip, workUrl];
    expect(countClipsBySpace(all)).toEqual({ all: 4, personal: 2, work: 2 });

    expect(filterClipsBySpace(all, "all").map((c) => c.id)).toEqual(all.map((c) => c.id));
    expect(filterClipsBySpace(all, "personal").map((c) => c.id)).toEqual([
      personalClip.id,
      legacyV1Clip.id,
    ]);
    expect(filterClipsBySpace(all, "work").map((c) => c.id)).toEqual([
      workClip.id,
      workUrl.id,
    ]);
  });

  test("round-trips Work and Personal space metadata over CBOR relay and defaults legacy PushPaste to personal", async () => {
    const access = await makeSession();
    const workItem = clip("Quarterly architecture plan", "text", "Browser", false, "work");
    const sealedWork = await sealClip(access, workItem);
    const openedWork = await openClip(access, sealedWork);
    expect(openedWork?.space).toBe("work");
    expect(openedWork?.text).toBe("Quarterly architecture plan");

    const now = Date.now();
    // Legacy v1 PushPaste record without space_id defaults safely to "personal"
    const legacyEnv = await sealCustomPayload(access, {
      PushPaste: {
        id: new Uint8Array(16).fill(0x71),
        origin_device_id: Array(16).fill(0x22),
        created_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
        updated_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
        primary_type: "Text",
        representations: [
          {
            rep_type: "Text",
            mime_type: "text/plain",
            inline_data: Array.from(new TextEncoder().encode("v1 legacy text")),
            blob_ref: null,
            size_bytes: 14,
          },
        ],
        source_app_name: "Legacy Desktop",
        is_code_snippet: false,
        is_pinned: false,
        is_deleted: false,
        tags: [],
        total_size_bytes: 14,
      },
    });
    const openedLegacy = await openClip(access, legacyEnv);
    expect(openedLegacy?.space).toBe("personal");

    // v5.1 SpacedPaste wrapper preserves space_id="work"
    const spacedEnv = await sealCustomPayload(access, {
      SpacedPaste: {
        space_id: "work",
        is_bridged: false,
        record: {
          id: new Uint8Array(16).fill(0x72),
          origin_device_id: Array(16).fill(0x22),
          created_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
          updated_hlc: { physical_ms: now, logical: 0, node_id: Array(16).fill(0x22) },
          primary_type: "Text",
          representations: [
            {
              rep_type: "Text",
              mime_type: "text/plain",
              inline_data: Array.from(new TextEncoder().encode("Work RFC draft")),
              blob_ref: null,
              size_bytes: 14,
            },
          ],
          source_app_name: "Work MacBook",
          is_code_snippet: false,
          is_pinned: false,
          is_deleted: false,
          tags: ["rfc"],
          total_size_bytes: 14,
        },
      },
    });
    const openedSpaced = await openClip(access, spacedEnv);
    expect(openedSpaced?.space).toBe("work");
    expect(openedSpaced?.text).toBe("Work RFC draft");
  });
});

describe("Aether v5.1 visual parity & static hygiene audits", () => {
  test("zero legacy camelCase accent hover token drift across apps/web", () => {
    const legacyHoverToken = ["--accent", "solidHover"].join("-");
    const files = [
      ...collectFiles(join(webRoot, "src")),
      join(webRoot, "index.html"),
      join(webRoot, "scripts", "sync-design.mjs"),
    ];
    for (const file of files) {
      const content = readFileSync(file, "utf8");
      expect(content).not.toContain(legacyHoverToken);
    }
  });

  test("zero legacy icon pack imports and zero raw Unicode symbol icons or emojis in apps/web/src & index.html", () => {
    const legacyPkg = ["lucide", "react"].join("-");
    const legacyImportRe = new RegExp(`from\\s+["']${legacyPkg}["']`);
    const forbiddenSymbols = new RegExp(
      "[\\u26A1\\u25D0\\u2699\\u25C8\\u2605\\u2606\\u{1F4CC}\\u{1F4CB}\\u{1F50D}\\u{1F512}\\u2713\\u2715\\u{1F5D1}\\u{1F680}\\u{1F525}\\u{1F389}\\u2728\\u25CF\\u25A0\\u25C6]",
      "u",
    );
    const files = [
      ...collectFiles(join(webRoot, "src")),
      join(webRoot, "index.html"),
    ];
    for (const file of files) {
      const content = readFileSync(file, "utf8");
      expect(content).not.toMatch(legacyImportRe);
      expect(content).not.toMatch(forbiddenSymbols);
    }
  });

  test("design.css aligns 1:1 with Aether v5.1 Obsidian Dark & Liquid Pearl Light --us-* tokens", () => {
    const css = readFileSync(join(webRoot, "src", "design.css"), "utf8");
    expect(css).toContain("--us-void: #07090C;");
    expect(css).toContain("--us-void: #EBE9E4;");
    expect(css).toContain("--us-sig-em: #2FE39A;");
    expect(css).toContain("--us-sig-em: #0E8A58;");
    expect(css).toContain("--us-sig-work: #60A5FA;");
    expect(css).toContain("--us-sig-work: #1D4ED8;");
    expect(css).toContain("--us-sig-cyan: #67E3F9;");
    expect(css).toContain("--us-sig-cyan: #0D799E;");
    expect(css).toContain("--us-sig-amber: #F5B94E;");
    expect(css).toContain("--us-sig-amber: #A66109;");
    expect(css).toContain("--us-sig-rose: #F47E96;");
    expect(css).toContain("--us-sig-rose: #BE3B58;");
    expect(css).toContain("--us-sig-iris: #93A8FF;");
    expect(css).toContain("--us-sig-iris: #4353D8;");
    expect(css).toContain("--us-sig-violet: #C49BFF;");
    expect(css).toContain("--us-sig-violet: #6D3CC9;");
    expect(css).toContain("--us-accent-solid-hover:");
    expect(css).toContain("--us-rim-hi:");
    expect(css).toContain("--us-solar-secondary-opacity: 0.38;");
    expect(css).toContain("--us-solar-secondary-opacity: 0.3;");
  });
});
