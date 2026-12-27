import { describe, expect, test } from "bun:test";
import { screenItemLocally } from "../src/api";
import { highlight, textStats } from "../src/clips";
import { inspectJsonText, otpTitle } from "../src/smart";
import { stripTrackingParams } from "../src/smart-actions";
import type { PasteItemDto } from "../src/types";

let nextId = 0;
const clip = (preview_text: string, patch: Partial<PasteItemDto> = {}) => ({
  id: `clip-${nextId += 1}`, primary_type: "Text", preview_text, updated_ms: 1, created_at_ms: 1,
  tags: [], file_entries: [], otp_info: null, ...patch,
}) as unknown as PasteItemDto;

const elapsed = (work: () => void) => {
  const start = performance.now();
  work();
  return performance.now() - start;
};

describe("clip content cannot stall the window", () => {
  const repeat = (part: string) => part.repeat(Math.ceil(65536 / part.length));
  for (const [name, text] of [
    ["hyphenated token starts", repeat("-eyJ")],
    ["token starts with dots", repeat("-eyJabcdefgh.eyJabcdefg-")],
    ["cookie prefixes", repeat("-__Secure-")],
    ["cookie prefixes after spaces", repeat(" __Secure-a")],
    ["key names", repeat("SECRET_")],
    ["key headers", repeat("-----BEGIN A ")],
    ["database addresses", repeat("redis://a:")],
    ["one long word", repeat("a")],
  ] as const) {
    test(`scanning ${name} stays fast`, () => {
      expect(elapsed(() => screenItemLocally(clip(text)))).toBeLessThan(500);
    });
  }

  test("colouring a very long line stays fast and keeps its text", () => {
    const line = "\"\\".repeat(40_000);
    let output: unknown[] = [];
    expect(elapsed(() => { output = highlight(line); })).toBeLessThan(500);
    expect(output).toEqual([line]);
  });

  test("an unchanged clip is scanned once and an edited one again", () => {
    const token = `eyJ${"a".repeat(12)}.eyJ${"b".repeat(12)}.${"c".repeat(12)}`;
    const item = clip("plain");
    expect(screenItemLocally(item)).toEqual([]);
    expect(screenItemLocally({ ...item, preview_text: token, updated_ms: 2 }).map(f => f.label)).toEqual(["JWT Token"]);
    expect(screenItemLocally(item)).toEqual([]);
  });
});

describe("sensitive text is still recognised", () => {
  const token = `eyJ${"a".repeat(12)}.eyJ${"b".repeat(12)}.${"c".repeat(12)}`;
  for (const [label, text] of [
    ["JWT Token", token],
    ["JWT Token", `Bearer: ${token}.`],
    ["JWT Token", `prefix-${token}`],
    ["JWT Token", `www.example.com?t=${token}`],
    ["Session Cookie", "Cookie: __Secure-next-auth=abcdefgh1234"],
    ["Session Cookie", "x-session_id=abcdefgh1234"],
  ] as const) {
    test(`${label} in ${text.slice(0, 22)}…`, () => {
      expect(screenItemLocally(clip(text))[0]?.label).toBe(label);
    });
  }

  test("reasons shown to people carry no internal codes", () => {
    const findings = screenItemLocally(clip("note", { space_id: "personal" }), { spacesEnabled: true });
    expect(findings.map(f => f.rule_id)).toContain("PersonalSpaceGuard");
    for (const finding of findings) expect(finding.reason).not.toMatch(/CD-\d/);
  });
});

describe("JSON formatting", () => {
  test("keeps large integers, decimals and escapes exactly as written", () => {
    const result = inspectJsonText('{"id":9007199254740993,"rate":1.0,"note":"a: {b, \\"c\\"}","list":[],"o":{},"n":[1,2]}');
    expect(result?.formatted).toBe([
      "{", '  "id": 9007199254740993,', '  "rate": 1.0,', '  "note": "a: {b, \\"c\\"}",', '  "list": [],', '  "o": {},',
      '  "n": [', "    1,", "    2", "  ]", "}",
    ].join("\n"));
    expect(result?.minified).toBe('{"id":9007199254740993,"rate":1.0,"note":"a: {b, \\"c\\"}","list":[],"o":{},"n":[1,2]}');
  });

  test("matches JSON.stringify for ordinary documents", () => {
    const value = { a: [1, [true, null], { b: "x\ny\\" }], c: { d: {} }, e: "é" };
    const result = inspectJsonText(JSON.stringify(value));
    expect(result?.formatted).toBe(JSON.stringify(value, null, 2));
    expect(result?.minified).toBe(JSON.stringify(value));
  });
});

describe("link cleaning", () => {
  test("removes si only where it is a share tracker", () => {
    expect(stripTrackingParams("https://youtu.be/abc?si=XYZ").cleanUrl).toBe("https://youtu.be/abc");
    expect(stripTrackingParams("https://open.spotify.com/track/1?si=XYZ").cleanUrl).toBe("https://open.spotify.com/track/1");
    const other = stripTrackingParams("https://shop.example.com/item?si=42&utm_source=mail");
    expect(other.cleanUrl).toBe("https://shop.example.com/item?si=42");
    expect(other.removedParams).toEqual(["utm_source"]);
  });
});

describe("clip labels", () => {
  test("a code title hides every digit when masked", () => {
    const item = clip("482913", { otp_info: { code: "482913", service_name: "GitHub" } as PasteItemDto["otp_info"] });
    expect(otpTitle(item, false)).toBe("GitHub · 482 913");
    expect(otpTitle(item, true)).toStartWith("GitHub · ");
    expect(otpTitle(item, true)).not.toMatch(/\d/);
  });

  test("counts use the singular for one", () => {
    expect(textStats("word", true)).toBe("4 chars · 1 word · 1 line");
    expect(textStats("a\nb", true)).toBe("3 chars · 2 words · 2 lines");
  });
});
