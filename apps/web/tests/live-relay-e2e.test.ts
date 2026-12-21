import { describe, expect, test } from "bun:test";
import { spawn, type ChildProcess } from "node:child_process";
import { existsSync } from "node:fs";
import { createServer } from "node:net";
import { join } from "node:path";
import { clip, fileClip } from "../src/clips";
import {
  connect,
  createRelaySyncController,
  health,
  receive,
  send,
} from "../src/relay";

const repoRoot = new URL("../../../", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");

async function pickEphemeralPort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = createServer();
    srv.unref();
    srv.on("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      if (addr && typeof addr === "object") {
        const port = addr.port;
        srv.close(() => resolve(port));
      } else {
        srv.close(() => reject(new Error("Could not acquire ephemeral port")));
      }
    });
  });
}

function findPrebuiltRelay(): string | null {
  const candidates = [
    join(repoRoot, "target", "debug", process.platform === "win32" ? "unisync-relay.exe" : "unisync-relay"),
    join(repoRoot, "target", "release", process.platform === "win32" ? "unisync-relay.exe" : "unisync-relay"),
  ];
  for (const p of candidates) {
    if (existsSync(p)) return p;
  }
  return null;
}

async function waitForHealth(baseUrl: string, timeoutMs = 90_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  let lastErr: unknown;
  while (Date.now() < deadline) {
    try {
      const service = await health(baseUrl);
      if (service.startsWith("unisync-relay")) return;
    } catch (err) {
      lastErr = err;
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error(`unisync-relay did not become healthy in ${timeoutMs}ms: ${String(lastErr)}`);
}

async function terminateProcess(proc: ChildProcess): Promise<void> {
  if (proc.exitCode !== null || proc.killed) return;
  await new Promise<void>((resolve) => {
    const timer = setTimeout(() => {
      try {
        proc.kill("SIGKILL");
      } catch {
        /* ignore */
      }
      resolve();
    }, 3000);
    proc.once("exit", () => {
      clearTimeout(timer);
      resolve();
    });
    try {
      proc.kill("SIGTERM");
    } catch {
      clearTimeout(timer);
      resolve();
    }
  });
}

describe("Live unisync-relay end-to-end encrypted delivery", () => {
  test(
    "delivers text, binary attachments, OTPs, and bursts between two Web clients while backgrounded",
    async () => {
      const port = await pickEphemeralPort();
      const baseUrl = `http://127.0.0.1:${port}`;
      const token = "e2e-live-bearer-token-w1";
      const origin = "http://127.0.0.1:5173";
      const tag = "42".repeat(32);
      const secret = "9f".repeat(32);
      const epoch = 1;

      const prebuilt = findPrebuiltRelay();
      const relayArgs = [
        "--bind",
        `127.0.0.1:${port}`,
        "--token",
        token,
        "--in-memory",
        "--allowed-origins",
        origin,
      ];
      const proc = prebuilt
        ? spawn(prebuilt, relayArgs, { cwd: repoRoot, stdio: ["ignore", "pipe", "pipe"] })
        : spawn("cargo", ["run", "-p", "unisync-relay", "--", ...relayArgs], {
            cwd: repoRoot,
            stdio: ["ignore", "pipe", "pipe"],
          });

      try {
        await waitForHealth(baseUrl, prebuilt ? 15_000 : 120_000);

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

        // 3. Prepare Client B background sync controller (simulated hidden tab)
        const receivedByB = new Map<string, Awaited<ReturnType<typeof receive>>["clips"][number]>();
        const seqHistory: number[] = [];
        let hidden = true;
        const syncB = createRelaySyncController({
          session: clientB,
          visibleIntervalMs: 120,
          hiddenIntervalMs: 150,
          isHidden: () => hidden,
          onReceive: (res) => {
            if (res.nextSeq > 0) seqHistory.push(res.nextSeq);
            for (const c of res.clips) {
              receivedByB.set(c.id, c);
            }
          },
        });
        syncB.start(true);

        // 4. Send Personal text, Work text, OTP, and Binary attachment while Client B is hidden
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

        // 5. Burst of 20 concurrent encrypted text clips while Client B is backgrounded & busy
        const burstClips = Array.from({ length: 20 }, (_, i) =>
          clip(`Burst message #${i + 1}`, "text", "Web A", i % 5 === 0, i % 2 === 0 ? "work" : "personal"),
        );
        await Promise.all(burstClips.map((c) => send(clientA, c)));

        // Simulate tab wake (visibilitychange -> visible) and trigger immediate reconciliation
        hidden = false;
        await syncB.triggerReceive();

        // Wait briefly if a poll cycle was already in flight
        const deadline = Date.now() + 5_000;
        const expectedCount = 4 + burstClips.length;
        while (receivedByB.size < expectedCount && Date.now() < deadline) {
          await new Promise((r) => setTimeout(r, 100));
        }

        syncB.stop();

        // 6. Assert 100% encrypted round-trip delivery with zero drops or duplicates
        expect(receivedByB.size).toBe(expectedCount);
        expect(syncB.getAfterSeq()).toBeGreaterThanOrEqual(expectedCount);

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
        await terminateProcess(proc);
      }
    },
    180_000,
  );
});
