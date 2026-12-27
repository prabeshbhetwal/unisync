import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { existsSync } from "node:fs";
import { createServer } from "node:net";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { health } from "../src/relay";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const executable = process.platform === "win32" ? "unisync-relay.exe" : "unisync-relay";

async function relayBinary() {
  // Resolve relative target paths against the same cwd used for Cargo below.
  const target = resolve(root, process.env.CARGO_TARGET_DIR || "target");
  for (const dir of new Set([target, join(root, "target")])) {
    for (const profile of ["debug", "release"]) {
      const path = join(dir, profile, executable);
      if (existsSync(path)) return path;
    }
  }
  // Run the executable directly so cleanup owns the relay, even on Windows.
  const build = spawn("cargo", ["build", "--locked", "-p", "unisync-relay", "--target-dir", target], {
    cwd: root,
    stdio: "inherit",
  });
  const [code] = await once(build, "exit");
  if (code !== 0) throw Error(`Building unisync-relay failed (${code})`);
  return join(target, "debug", executable);
}

async function loopbackAddress() {
  const socket = createServer();
  socket.listen(0, "127.0.0.1");
  await once(socket, "listening");
  try {
    const addr = socket.address();
    if (!addr || typeof addr === "string") throw Error("No loopback address");
    return `127.0.0.1:${addr.port}`;
  } finally {
    socket.close();
  }
}

export async function startRelay(origin: string) {
  const binary = await relayBinary();
  const address = await loopbackAddress();
  const baseUrl = `http://${address}`;
  const token = randomUUID();
  const proc = spawn(binary, [
    "--bind", address, "--token", token, "--in-memory", "--allowed-origins", origin,
  ], { cwd: root, stdio: ["ignore", "ignore", "pipe"] });
  let diagnostics = "";
  proc.stderr.on("data", (chunk) => {
    diagnostics = (diagnostics + String(chunk)).slice(-1024);
  });
  await once(proc, "spawn");
  const exited = once(proc, "exit");
  async function stop() {
    if (proc.exitCode !== null || proc.signalCode !== null) return;
    const timer = setTimeout(() => proc.kill("SIGKILL"), 3000);
    try {
      proc.kill("SIGTERM");
      await exited;
    } finally {
      clearTimeout(timer);
    }
  }
  try {
    const deadline = Date.now() + 15_000;
    while (Date.now() < deadline && proc.exitCode === null && proc.signalCode === null) {
      try {
        await health(baseUrl);
        return { baseUrl, token, stop };
      } catch {
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
    }
    throw Error(`Relay failed to start (${proc.exitCode}): ${diagnostics.replaceAll(token, "[redacted]")}`);
  } catch (err) {
    await stop();
    throw err;
  }
}
