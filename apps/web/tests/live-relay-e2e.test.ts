import { describe, expect, test } from "bun:test";
import { startRelay } from "./relay-process";
import { clip, fileClip, type Clip } from "../src/clips";
import {
  connect,
  createRelaySyncController,
  send,
} from "../src/relay";

describe("Live unisync-relay end-to-end encrypted delivery", () => {
  test(
    "delivers text, binary attachments, OTPs, and bursts between two Web clients while always hidden",
    async () => {
      const origin = "http://127.0.0.1:5173";
      const tag = "42".repeat(32);
      const secret = "9f".repeat(32);
      const epoch = 1;

      const { baseUrl, token, stop } = await startRelay(origin);
      let syncB: ReturnType<typeof createRelaySyncController> | undefined;
      try {
        // 1. Verify Bearer auth enforcement (401 without token) and CORS origin header
        const unauth = await fetch(`${baseUrl}/v1/mailboxes/${tag}?after_seq=0&limit=1`);
        expect(unauth.status).toBe(401);

        const corsCheck = await fetch(`${baseUrl}/healthz`, {
          headers: { Origin: origin },
        });
        expect(corsCheck.status).toBe(200);
        expect(corsCheck.headers.get("access-control-allow-origin")).toBe(origin);

        // 2. Connect two independent Web Companion sessions
        const clientA = await connect(baseUrl, token, tag, secret, epoch);
        const clientB = await connect(baseUrl, token, tag, secret, epoch);
        expect(clientA.fingerprint).toBe(clientB.fingerprint);

        // Count deliveries before indexing by ID so a repeated envelope fails the test.
        const receivedByB = new Map<string, Clip>();
        let totalDeliveries = 0;
        const seqHistory: number[] = [];
        syncB = createRelaySyncController({
          session: clientB,
          visibleIntervalMs: 120,
          hiddenIntervalMs: 150,
          isHidden: () => true,
          onReceive: (res) => {
            if (res.nextSeq > 0) seqHistory.push(res.nextSeq);
            for (const c of res.clips) {
              totalDeliveries += 1;
              receivedByB.set(c.id, c);
            }
          },
        });
        syncB.start(true);

        // 4. Send Personal text, Work text, OTP, and Binary attachment while Client B stays hidden
        const personalText = clip("Personal grocery list", "text", "Web A", false, "personal");
        const workText = clip("Q4 API design RFC", "text", "Web A", false, "work");
        const otpClip = clip("Your GitHub verification code is 739184. Valid for 10 minutes.");
        const binBytes = new Uint8Array(8192);
        for (let i = 0; i < binBytes.length; i++) {
          binBytes[i] = (i * 73 + 19) & 0xff;
        }
        const binClip = fileClip(
          new Blob([binBytes], { type: "application/octet-stream" }),
          "e2e-binary.bin",
          "work",
        );

        await send(clientA, personalText);
        await send(clientA, workText);
        await send(clientA, otpClip);
        await send(clientA, binClip);

        // 5. Burst of 20 concurrent encrypted text clips while Client B stays strictly hidden
        const burstClips = Array.from({ length: 20 }, (_, i) =>
          clip(`Burst message #${i + 1}`, "text", "Web A", i % 5 === 0, i % 2 === 0 ? "work" : "personal"),
        );
        await Promise.all(burstClips.map((c) => send(clientA, c)));

        // Wait for an additional scheduled poll after delivery to catch replays.
        const deadline = Date.now() + 8_000;
        const expectedCount = 4 + burstClips.length;
        while (seqHistory.at(-2) !== expectedCount && Date.now() < deadline) {
          await new Promise((r) => setTimeout(r, 100));
        }

        expect(seqHistory.at(-2)).toBe(expectedCount);

        // Inspect the relay's wire response separately from the decrypted results.
        const mailbox = await fetch(`${baseUrl}/v1/mailboxes/${tag}?after_seq=0&limit=100`, {
          headers: { Authorization: "Bearer " + token },
        });
        expect(mailbox.status).toBe(200);
        const wire = await mailbox.text();
        expect(JSON.parse(wire)).toHaveLength(expectedCount);
        for (const value of [personalText.text, workText.text, otpClip.text, "739184", "e2e-binary.bin"]) {
          expect(wire.includes(value)).toBe(false);
        }
        expect(receivedByB.size).toBe(expectedCount);
        expect(totalDeliveries).toBe(expectedCount);
        expect(syncB.getAfterSeq()).toBe(expectedCount);

        // Sequence monotonicity check
        for (let i = 1; i < seqHistory.length; i++) {
          expect(seqHistory[i]).toBeGreaterThanOrEqual(seqHistory[i - 1]);
        }

        // Verify Personal & Work text + spaces
        expect(receivedByB.get(personalText.id)?.text).toBe("Personal grocery list");
        expect(receivedByB.get(personalText.id)?.space).toBe("personal");
        expect(receivedByB.get(workText.id)?.text).toBe("Q4 API design RFC");
        expect(receivedByB.get(workText.id)?.space).toBe("work");

        // Verify OTP metadata round-trip
        const gotOtp = receivedByB.get(otpClip.id);
        expect(gotOtp?.otpInfo?.normalizedCode).toBe("739184");
        expect(gotOtp?.otpInfo?.serviceName).toBe("GitHub");
        expect(gotOtp?.otpInfo?.domainHint).toBe("github.com");
        expect(gotOtp?.expiresAtMs).toBe(otpClip.expiresAtMs);

        // Verify binary attachment byte-for-byte integrity
        const gotBin = receivedByB.get(binClip.id);
        expect(gotBin?.kind).toBe("file");
        expect(gotBin?.space).toBe("work");
        expect(gotBin?.blob?.type).toBe("application/octet-stream");
        const roundTrippedBytes = new Uint8Array(await gotBin!.blob!.arrayBuffer());
        expect(roundTrippedBytes).toEqual(binBytes);

        // Verify all 20 burst clips decrypted cleanly with pin & space preserved
        for (const sent of burstClips) {
          const got = receivedByB.get(sent.id);
          expect(got).toBeDefined();
          expect(got?.text).toBe(sent.text);
          expect(got?.pinned).toBe(sent.pinned);
          expect(got?.space).toBe(sent.space);
        }
      } finally {
        syncB?.stop();
        await stop();
      }
    },
    180_000,
  );
});
