import { expect, test } from "bun:test";
import { encode } from "cborg";
import { inspectUri, openClip, type Session } from "../src/relay";

// Independently sealed with RustCrypto and ciborium using the repository's
// unisync_protocol::WireMessage::PushPaste. All keys and contents are synthetic.
const envelope = {
  envelope_id: "de12e877-9edd-4ada-84c1-6a9577b0cf3a",
  circle_routing_tag: Array(32).fill(0xab),
  epoch: 1,
  nonce: Array(24).fill(0x42),
  ciphertext: Array.from(
    Buffer.from(
      "nSOO09K5hUxgEGMLDi/a0QWtSC3h7E/OMyrbIaZQwox7hPjUUa3Y0g8tfDSfQlJhMEueen2it/6P1WFNpWE0ocvpRDyjBr2IvT0oPKqB7mI37Zc6xRlrYdGsz9sDAsRsSHMTTRDJHUS5IT9vjc13jwIFWfW2kD9ESnxGZLUoAqg2l++Q8JVoNtnoEoCORCIlimGDZAnflHEnO+lsTwJ4YNzlRtlOUdLTTs5buOUWaJGh0/F5QTCG1S+vA72CPDFReYvECxpXwwb/4N8oIYhvPRg8a8PPhE6B/PR7vxcEoC9qOtBeTSlzG5CGfWXYdCAb7gZR7aNbGxwvNmWLEKrBLRHWa+jHnK4CZsgnhRlGsj0B37vzEeqTh/1bMaUyRoqhNqq7mmfsNnHPVYojLrA/7TN6Pj79zhdW7haznV9aQscLYR839bQo0n/YRXuxh2nesIMrnUwZaWP2WUKgjH2Sm5R86gtTyGizB6A1hkwkdje71OvRBmfRyWUbC86NnrBOqmfMZTF4mYOnMqPPknbMN1bEJLCOgFTVDBBbYljmZvhchEPZicfQ01e+6muNDJI53eIL3Kcha5ms8DjFcHVp2m74rY404eOZfjs5P5IZCOroKWRbOkTCNyzuy3BoXLMVCejDgq7FS3DRbX9KvFQxenIPCCWrmWwvbmUOAT1alD9NHP1hiuU7/CFQMLSVp7EtofCExxQd8d0znEFAMU0Q9kZ3OMuWb8C6BbpcPiLTFTTrrzZJMFA3ZipHSfjWCykHLZJrr3g7pvRunufpQ00hGcsZrvtm5dQAH7hoI+IaU/0sCKd/ySlrlGwTODhLCPVHYMK4Sm0jHLZSoTadNqLiQdVCTOZmW7YgXB4y3tad74tLI+0VoIkf9aMLsKaY7q+uSCWKT4njAuImgAke4beJcKMxXYrv",
      "base64",
    ),
  ),
  created_at_ms: 1796620407178,
  ttl_secs: 86400,
};
async function session(): Promise<Session> {
  return {
    base: "https://relay.invalid",
    token: "",
    tag: "ab".repeat(32),
    epoch: 1,
    fingerprint: "",
    key: await crypto.subtle.importKey(
      "raw",
      new Uint8Array(32).fill(0x21),
      "HKDF",
      false,
      ["deriveBits"],
    ),
  };
}
test("opens the native relay's authenticated CBOR clipboard record", async () => {
  const item = await openClip(await session(), envelope);
  expect(item?.text).toBe("Wire protocol fixture");
  expect(item?.kind).toBe("text");
});
test("rejects an altered envelope ID and ignores a different routing tag", async () => {
  const access = await session();
  await expect(
    openClip(access, { ...envelope, envelope_id: crypto.randomUUID() }),
  ).rejects.toThrow();
  expect(
    await openClip({ ...access, tag: "ff".repeat(32) }, envelope),
  ).toBeUndefined();
});
test("inspects the v1 invitation without deriving a Circle identity from its device or secret", () => {
  const raw = encode({
    protocol_version: 1,
    device_name: "Test device",
    device_id: Array(16).fill(1),
    pake_secret: Array(16).fill(2),
    expires_at_ms: 1,
    endpoints: [],
  });
  const invitation = inspectUri(
    "unisync://pair/v1/" + Buffer.from(raw).toString("base64url"),
  );
  expect(invitation.device).toBe("Test device");
  expect(invitation.fingerprint).toBe("01".repeat(16));
  expect(invitation.expired).toBe(true);
  expect(invitation.circle).toBe("Not included in invitation");
  expect(inspectUri.bind(null, "unisync://pair/v1/abc")).toThrow();
});
