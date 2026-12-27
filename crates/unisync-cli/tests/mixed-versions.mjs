// Run with node mixed-versions.mjs <previous-unisync> <current-unisync>.
// Use two actual binaries so the old decoder and the old handshake are exercised.
import { strict as assert } from "node:assert";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";

const run = promisify(execFile);
const binaries = process.argv.slice(2).map(path => resolve(path));
assert.equal(binaries.length, 2, "Provide paths to the previous and current UniSync CLIs");
const options = { windowsHide: true, timeout: 30_000 };
const versions = await Promise.all(binaries.map(async bin =>
  (await run(bin, ["--version"], options)).stdout.trim()));
assert.notEqual(versions[0], versions[1], "Two distinct releases are required");

async function eventually(description, predicate) {
  const deadline = Date.now() + 30_000;
  do {
    if (await predicate()) return;
    await delay(200);
  } while (Date.now() < deadline);
  throw new Error(`Timed out waiting for ${description}`);
}

async function exercise(hostIndex) {
  const root = await mkdtemp(join(tmpdir(), "unisync-mixed-"));
  const children = [];
  try {
    const peers = binaries.map((bin, i) => {
      const args = ["--data-dir", join(root, String(i))];
      const daemon = spawn(bin, [...args, "daemon", "--port", "0", "--name", "test-peer-" + i,
        "--no-mdns", "--no-iroh"], {
        env: { ...process.env, UNISYNC_RELAY_URL: "", UNISYNC_RELAY_TOKEN: "" },
        windowsHide: true, stdio: "ignore",
      });
      children.push(daemon);
      return async (...command) => {
        if (daemon.exitCode !== null) throw new Error(`${versions[i]} daemon exited early`);
        try {
          const { stdout } = await run(bin, [...args, ...command], options);
          return JSON.parse(stdout);
        } catch (err) {
          // The pair command includes a short-lived PIN. Do not log its arguments.
          throw new Error(`${versions[i]} ${command[0]} failed: ${err.stderr ?? err.code}`);
        }
      };
    });
    for (const peer of peers) {
      await eventually("daemon startup", () => peer("status").then(() => true, () => false));
    }
    const offer = await peers[hostIndex]("pair", "show-pin");
    const port = offer.quic_addr.split(":").at(-1);
    const joining = peers[1 - hostIndex]("pair", "pin", "127.0.0.1:" + port, offer.pin6);
    // The current version asks before a device joins. The previous one has no such command.
    if (hostIndex === 1) {
      let request;
      await Promise.race([joining, eventually("pairing request", async () =>
        (request = (await peers[hostIndex]("pair", "request")).request))]);
      await peers[hostIndex]("pair", "approve", request.request_id);
    }
    await joining;
    for (const peer of peers) {
      await eventually("authenticated presence", async () =>
        (await peer("status")).connected_peers.length === 1);
    }
    for (const i of [0, 1]) {
      const body = "Personal clipboard from " + versions[i];
      await peers[i]("copy", body);
      await eventually("delivery from " + versions[i], async () =>
        (await peers[1 - i]("history", "--json")).some(item => item.preview === body));
    }
    console.log(`${versions[hostIndex]} host and ${versions[1 - hostIndex]} guest passed presence and two-way sync`);
  } finally {
    await Promise.all(children.map(async child => {
      if (child.exitCode !== null || child.signalCode !== null) return;
      const closed = once(child, "close");
      child.kill();
      await closed;
    }));
    await rm(root, { recursive: true, force: true, maxRetries: 3 });
  }
}

await exercise(0);
await exercise(1);
