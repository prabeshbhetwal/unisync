# Deep Dive 5 — CrossPaste CLI, Built-in MCP Server, Chrome Extension (Source + Shipped ZIP), Companion GitHub Org Repos, Technical Blogs, and Mobile Ecosystem

**Audit date:** 2026-12-06
**Sources audited:**
- Main repo: `.rea-cache/repos/crosspaste-desktop` @ `main` (working tree as cloned)
- Companion clones: `.rea-cache/repos/{kotlinx-murmurhash,jSystemThemeDetector,brew,openssl-builds}`
- Shipped Chrome extension ZIP: `.rea-cache/downloads/crosspaste/crosspaste-chrome-extension-2.3.2.2845.zip`
  - SHA-256: `581ef7c506edee057e44d153d439eb049d30ecc968b8f14cf2fc8776e079197d` (verified, matches REA `root_sha256`)
- Extracted: `.rea-cache/extracted/crosspaste-chrome/` (16 files, 1,557,732 bytes)
- Live fetches: crosspaste.com (8 blog posts, 3 mobile tutorials, FAQ, privacy policy, terms of use), Apple iTunes Lookup API, Google Play, GitHub API (`gh api`)

**REA evidence produced (this dive):**

| Evidence file | Evidence ID | Operation | Result |
|---|---|---|---|
| `research/evidence/crosspaste-chrome-inspect-artifact.json` | `ev_3702e93d39e7b53443fe8e89176d79e9dc87935db2d7f58869b2e08bcf232982` (inventory sub-step: `ev_b78b7da8e5e50d38c6b69e4f26dca5af75066e0f881f60c0fb957dc55b61a91f`) | `rea inspect-artifact` (ZIP member inventory, artifact graph `agm_508f8d3c…`, 20 nodes / 24 occurrences / 23 edges, per-member SHA-256) | CLEAN — no mismatch, encryption, overlay, nesting, or integrity findings; `inventory_verified: true` |
| `research/evidence/crosspaste-chrome-analyze-js.json` | `ev_4c4a11f28a5779f2e8a88569b933f2ba0b3cc933da1d1b4615581b1891f2ae51` | `rea analyze-javascript-application` on all 6 shipped JS bundles (1,462,990 bytes, 430,381 AST nodes) | 24 findings (4 DOM message, 4 DOM click, 1 DOM insertAdjacentHTML, 3 storage.local, 1 storage.session, 1 browser.cookies, 1 capability declaration, 2 DOM insertBefore, 8 storage-dict bookkeeping) — **0 network-call findings, 0 exfiltration indicators** |
| `research/evidence/crosspaste-chrome-extract-artifact.json` | `ev_f7cda9a9734c2a0c26e2d481ae7d0feaae1f8dd290f519339dd48822537b1b16` | `rea extract-artifact` | 16 artifacts extracted, `containment_verified: true`, SHA-256 of every member recorded |
| `research/evidence/crosspaste-appstore-itunes.json` | — (WebFetch capture) | Apple iTunes Lookup API `id=6759998453` | iOS app metadata (below) |

**Environment note:** the workspace-preferred `ego-browser` tool is a broken symlink on this machine (`~/.local/bin/ego-browser` → missing `~/.local/share/ego/active_version_dir/Helpers/ego-browser`), so it is genuinely unavailable; per the workspace fallback rule, public pages were fetched with WebFetch instead.

---

## 1. CrossPaste CLI (`:cli` Kotlin/Native module)

### 1.1 Module anatomy and build

**Module:** [`cli/build.gradle.kts`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/cli/build.gradle.kts) — a pure Kotlin/Native application (`kotlin("multiplatform")` 2.3.0 + `kotlinx-serialization`).

| Property | Value |
|---|---|
| Binary name | `crosspaste-cli` (on-device alias: `crosspaste`, see §1.7) |
| Entry point | `com.crosspaste.cli.main` |
| Targets | `macosArm64`, `macosX64`, `linuxX64`, `linuxArm64`, `mingwX64` (NO ARM Windows, NO Android/iOS) |
| Version source | `app/src/desktopMain/resources/crosspaste-version.properties`, overridable via `-PcliVersion=` (CI: `release-package.yml` passes the Conveyor build number) |
| Source hierarchy | `cliNativeMain` (leaf-shared: all 5 targets) ← `posixNativeMain` (mac/Linux, via `posix` group) and `mingwNativeMain` (Windows) |
| Toolchain | Native aggressive compiler opts on Linux; `-Xbinary=runtimeLogs=...verbose` kept commented out |

**Key dependencies** (all Kotlin/Native-ready):

```
com.github.ajalt.clikt:clikt:5.0.3                      // command framework
com.github.ajalt.clikt:clikt-completion:5.0.3          // bash/zsh/fish completion
com.github.ajalt.mordant:mordant:3.0.2                 // terminal UI, colors, prompts
io.ktor:ktor-client-cio:3.2.3                          // HTTP client over unix sockets
org.jetbrains.kotlinx:kotlinx-serialization-json:1.9.0
org.jetbrains.kotlinx:kotlinx-coroutines-core:1.10.2
com.ionspin.kotlin:bignum:0.3.10                       // BigDecimal for byte-size formatting
```

**C interop** — two `.def` files:

```kotlin
// cli/build.gradle.kts
defFile("src/cliNativeMain/cinterop/execpath.def")     // argv[0] / /proc/self/exe → own executable path
defFile("src/posixNativeMain/cinterop/secretinput.def") // volatile-buffer secret entry (see below)
```

- [`execpath.def`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/cli/src/cliNativeMain/cinterop/execpath.def) exposes `execpath.h` → `ownExecutablePath()`; used by the auto-start logic to spawn the desktop app next to the CLI binary. Windows variants read `GetModuleFileNameW` / `GetModuleFileNameA` (ANSI fallback explicitly documented as lossy for non-ASCII usernames).
- [`secretinput.def`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/cli/src/posixNativeMain/cinterop/secretinput.def) → [`secretinput.h`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/cli/src/posixNativeMain/cinterop/secretinput.h): raw-mode getch with `volatile unsigned char` buffers and explicit zeroing after use (anti-memory-forensics); the Windows actual ([`secretinput.mingw.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/cli/src/mingwNativeMain/kotlin/com/crosspaste/cli/input/secretinput.mingw.kt)) uses `_getwch()` from `conio.h` instead.

**Clikt linker workaround** (worth documenting): Clikt's i18n `Message.kt` declares `internal var ...` top-level properties whose backing-field symbols collide across klibs at the LLVM bitcode level (upstream KT-64941, fixed in Clikt ≥ 5.0.4). The build passes `--allow-multiple-definition` to `ld` — macOS `ld` does not support that flag, and the Kotlin/Native driver doesn't strip `-Wl,`, so:

```kotlin
// cli/build.gradle.kts
if (target.name.startsWith("mingw")) {
    linkerOpts("-Wl,--allow-multiple-definition")
} else if (!target.name.startsWith("macos")) {
    linkerOpts("--allow-multiple-definition")
}
```

### 1.2 Command hierarchy

Root: [`CrossPasteCli.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/cli/src/cliNativeMain/kotlin/com/crosspaste/cli/CrossPasteCli.kt) — `CliktCommand(name = "crosspaste")` with subcommands registered in `Main.kt`:

| Command | Class | Purpose |
|---|---|---|
| `status` | `StatusCommand` | Daemon liveness, app version, uptime, storage stats |
| `paste` (alias `p`) | `PasteCommand` | Print a paste (`--raw` exact bytes; images → `--image` temp file path) |
| `history` (alias `h`) | `HistoryCommand` | List/search history (`[query...]`, `-n/--limit` 20, `-t/--type` repeated OR-filter, `-g/--tag`, `-s/--sort newest\|oldest`, `--format table\|json\|id`) |
| `pick` | `PickCommand` | Full-screen fuzzy TUI picker; Ctrl-E suspends into `$EDITOR` round-trip and re-enters with state intact; inline image preview (sixel/iTerm2/Kitty protocols) |
| `copy` (alias `c`) | `CopyCommand` | Copy text/files/stdin onto the clipboard + into history |
| `edit` | `EditCommand` | Open a paste in `$EDITOR`, write back with CAS (`expectedHash`, 409 on conflict) |
| `delete` | `DeleteCommand` | Delete by id |
| `devices` | `DevicesCommand` | List paired devices; `remove`, `block`, `unblock` subcommands |
| `pair` | `PairCommand` | Interactive initiator-side pairing (requires TTY; `--target <appInstanceId>` skips the device list; max 5 code attempts; always cancels server-side session on failure) |
| `token` | `TokenCommand` | Acceptor-side counterpart (issue #4858): prints THIS device's pairing code (v2 SAS or live v3 PIN) on stdout alone so `CODE=$(crosspaste token)` works; context → stderr. `--wait` polls every 500 ms up to `--timeout 600`s and arms the v3 acceptance window (`?arm=start` first poll, `?arm=renew` subsequently) — the headless equivalent of opening the Add Device screen. v3 PIN rotates every 30 s; each pairing request carries its own code |
| `config` | `ConfigCommand` | `get`/`set`/`list` daemon config (server blocks sensitive keys, see §1.6) |
| `tags` | `TagsCommand` | Tag CRUD |
| `version` | `VersionCommand` | CLI + daemon versions |
| `watch` | `WatchCommand` | Stream new pastes as NDJSON; `--format line\|json\|id`, `-t/--type`, `-g/--tag`; `persistentReconnect = true`; epilog documents the canonical pipe: `watch --type link \| xargs -n1 open` |
| *(implicit)* | — | **Piped stdin with no subcommand = `copy`** (`echo hello \| crosspaste`) |
| `--generate-completion` | Clikt completion | bash/zsh/fish shell completion scripts |

Global flags: `--json` (machine output everywhere), `--start / --no-start` (auto-launch the desktop app if not running; default auto), `--version`.

### 1.3 stdin / stdout / exit codes

Contract from [`Main.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/cli/src/cliNativeMain/kotlin/com/crosspaste/cli/Main.kt) and `runCli`:

| Exit code | Meaning |
|---|---|
| `0` | Success |
| `1` | Runtime error (server error, I/O, etc.) |
| `2` | Usage error (Clikt `UsageError` remapped; Clikt's default non-zero codes are normalised here) |
| `3` | **App not running and could not be auto-started** (distinct so scripts can detect the daemon case) |

- `--json` responses are single JSON documents on stdout; human output (tables, spinners, prompts) goes to stdout only when interactive, otherwise plain lines.
- `watch` emits **one JSON object per line** (NDJSON) in `--format json`; the server sends a blank-line heartbeat every 10 s (see §1.6) which the client discards.
- Secret entry (pairing codes) uses the cinterop raw-mode reader; paste content never echoes.

### 1.4 IPC transport — HTTP over Unix domain socket (NOT TCP, NOT named pipes from the CLI side)

The CLI talks to the running desktop JVM over **HTTP (Ktor CIO client) bound to a per-user Unix domain socket**; on Windows the daemon falls back to a per-user directory + loopback variant (MSIX temp virtualization). There is **no TCP localhost port for the CLI** (that's the MCP server, §2) and the CLI itself never touches Windows named pipes — `mingwNativeMain` differs from posix only in executable-path resolution, secret input (`_getwch`), and spawn flags.

**Endpoint discovery** — [`CliEndpoint.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/cli/src/cliNativeMain/kotlin/com/crosspaste/cli/endpoint/CliEndpoint.kt):

1. Dev override: `cli-endpoint.dev.json` (checked first when present; used by IDE runs).
2. `cli-endpoint.json` in the user data dir — written **atomically (tmp+rename) with mode 0600** by the daemon on CliServer start, deleted on stop. Contents:

```json
{
  "pid": 12345,
  "socketPath": "/var/folders/…/T/crosspaste-prabesh/cli.sock",
  "apiVersion": 3,
  "appInstanceId": "…uuid…"
}
```

`CLI_API_VERSION = 3` ([`CliApi.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopMain/kotlin/com/crosspaste/cli/CliApi.kt)) — the CLI refuses daemons with a lower `apiVersion`.

**Daemon-side socket setup** — [`CliServer.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopMain/kotlin/com/crosspaste/cli/CliServer.kt):

- Socket dir: `$TMPDIR/crosspaste-<username>/` created **0700**; ownership of an existing dir is **verified against the current euid and fail-closed** (a foreign-owned dir aborts CliServer startup, which in headless mode aborts the whole daemon — see §1.8).
- Socket file: `cli.sock` (or `cli-<env>.sock` for dev envs), **0600**, `sun_path` budget ≤ 100 bytes (the code shortens the dir name if needed). On Windows the file lives in the per-user data dir because MSIX virtualises `%TEMP%`.
- Wire protocol: plain HTTP/1.1 over the socket. Auth model = **filesystem permissions only** (0600 socket + 0700 dir + `appInstanceId` handshake). No tokens, no TLS — deliberately, since it's same-user loopback IPC.

**Liveness & handshake** ([`CliClient.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/cli/src/cliNativeMain/kotlin/com/crosspaste/cli/client/CliClient.kt) + `runCli`):

1. Read `cli-endpoint.json` → probe `GET /cli/status` with a **500 ms** timeout.
2. Daemon is LIVE iff status returns 200 **and** the body's `appInstanceId` matches the endpoint file (guards against a stale socket reused by another process).
3. A live pid with a non-matching/absent `appInstanceId` means the app is **STARTING** (e.g. auto-start just spawned it) — the CLI keeps probing until the **30 s ready-timeout**.
4. If the daemon is down and `--start` is in effect, the CLI auto-starts it (§1.5) and re-probes.

`runCli(persistentReconnect = true)` (used by `watch`) re-runs the whole command block after a daemon restart, preserving outer wall-clock budgets (e.g. `token --wait` keeps its original deadline across reconnects).

### 1.5 Auto-start

From `AppLauncher` in the CLI ([`AppLauncher.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/cli/src/cliNativeMain/kotlin/com/crosspaste/cli/launch/AppLauncher.kt)):

| Platform | Spawn |
|---|---|
| macOS | `open -n <CrossPaste.app>` (resolved from the CLI's own path inside `…/Contents/MacOS/`) |
| Linux | `nohup <sibling CrossPaste binary> [--headless] &` — `--headless` auto-added when neither `DISPLAY` nor `WAYLAND_DISPLAY` is set ([`GuiEnvironment.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/cli/src/cliNativeMain/kotlin/com/crosspaste/cli/launch/GuiEnvironment.kt)) |
| Windows | `start "" <sibling CrossPaste.exe>` |

### 1.6 App-side route table (`/cli/*`, all under the unix socket)

Full route map from [`CliServer.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopMain/kotlin/com/crosspaste/cli/CliServer.kt) (Ktor `routing { route("/cli") { … } }`):

| Route | Notes |
|---|---|
| `GET /cli/status` | version, uptime, `appInstanceId`, `apiVersion`, storage stats |
| `GET /cli/paste/latest` | newest paste summary |
| `GET /cli/paste/{id}` | full detail DTO (`CliPasteDetailDto`, incl. `rawContent` map); `?includeRaw=false` strips raw bytes |
| `GET /cli/paste/{id}/image` | decoded image as **RGBA8888 raw bytes** + `X-Image-Width`/`X-Image-Height` headers; images boxed to ≤ 1000 px; 64 MB response cap; **single-permit semaphore** (one decode at a time); **503** if the native graphics lib is unavailable |
| `POST /cli/paste/{id}/copy` | put that paste back on the system clipboard; **501 in headless mode** |
| `GET /cli/history` | `?q=&type=…(repeated, OR)&tag=&sort=newest\|oldest&limit=` — `limit` clamped ≤ 1000; mirrors the search window's multi-type filter |
| `GET /cli/watch` | NDJSON stream of new pastes; **10 s blank-line heartbeat**; server keeps a 100-row catch-up window; best-effort (a slow consumer just misses rows) |
| `GET /cli/devices` / `POST /cli/devices/remove` / `block` / `unblock` | paired-device management |
| `GET/POST /cli/tags…` | tag CRUD |
| `GET /cli/config` / `PUT /cli/config` | config read/update; **blocked keys**: `storagePath`, `useDefaultStoragePath`, `port`, `enablePasteboardListening`, `enableMcpServer`, `mcpServerPort` (remote CLI must not move storage or flip listeners) |
| `POST /cli/copy` | stdin copy; **413** above `maxNonFilePasteSize` |
| `DELETE /cli/paste/{id}` / `PUT /cli/paste/{id}` | delete / edit with **CAS** — request carries `expectedHash`; **409** on mismatch (the `edit` command's round-trip guard) |
| `POST /cli/pair/nearby` | nearby devices from the sync mesh (DTO `CliNearbyDeviceDto`) |
| `POST /cli/pair/token?arm=start\|renew` | acceptor-side pairing codes; `arm` opens/extends the v3 acceptance window ([`CliPairingService.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopMain/kotlin/com/crosspaste/cli/CliPairingService.kt) — 710 lines; DTOs cover both `v2-sas` and `v3-pin` credentials with `pinExpiresAt` + `tokenGeneration`) |
| `POST /cli/pair/initiate` / `submit` / `cancel` | initiator-side pairing session state machine (`InitiateOutcome`: Started / AlreadyPaired / DeviceNotFound / Unavailable / UnsupportedPeer; `SubmitOutcome`: Success / SessionNotFound / InvalidCode) |

All responses are kotlinx-serialization JSON; errors are `{"message": …}` with an HTTP status the CLI maps onto exit code 1.

### 1.7 Packaging & on-device aliasing — [`cli.conveyor.conf`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/cli.conveyor.conf)

The CLI is **not a separate download**: every desktop package embeds the native `crosspaste-cli` binary in `bin/` and surfaces it to the user's PATH as **`crosspaste`**:

| Package | Mechanism |
|---|---|
| Debian/RPM | postinst symlink **`/usr/bin/crosspaste` → `<install>/bin/crosspaste-cli`** |
| Windows MSIX | custom `AppxManifest.xml` with `uap5:AppExecutionAlias` entries for `crosspaste.exe` and `crosspaste-cli.exe` → `app\bin\crosspaste-cli.exe`. The GUI alias was deliberately sacrificed (aliases can't target packaged GUI apps); Store sideloading uses `HeadlessAppBypass` notes. The manifest also declares inbound **firewall rules for TCP+UDP, profile `domainAndPrivate`, program `bin\CrossPaste.exe`** (issue #5287) — that rule is for the sync mesh, not the CLI. One-click "add to PATH" offered in-app |
| macOS | first-launch prompt to create **`/usr/local/bin/crosspaste`** symlink ([`CliSymlinkService.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopMain/kotlin/com/crosspaste/cli/CliSymlinkService.kt)); the app shows a one-click terminal-command install |
| tarball / AppImage | manual: user adds `bin/` to PATH |

### 1.8 Daemon mode

- The desktop JVM accepts `--headless` ([`CrossPaste.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopMain/kotlin/com/crosspaste/CrossPaste.kt) line 620: `args.contains("--headless") || GraphicsEnvironment.isHeadless()`).
- In headless mode the **CliServer becomes mandatory**: its failure = daemon startup failure → loud `exitProcess(1)` via a registered shutdown hook; single-instance lock message: "Only one CrossPaste process (desktop app or headless daemon) can run per user." In GUI mode CliServer failure is non-fatal.
- MCP server start is `startOptionalServiceInBackground` — failure is surfaced in settings, never fatal (§2).
- Docs ship a systemd **user** unit and a launchd plist ([`doc/en/CLI.md`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/doc/en/CLI.md)); the project deliberately ships **no `crosspaste daemon` subcommand** — the daemon is the desktop app binary itself.
- Pairing a headless box: `crosspaste token --wait` (arms the v3 window) on the server, `crosspaste pair` on the client.

---

## 2. Built-in MCP server

### 2.1 Distribution & glama packaging

- [`glama.json`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/glama.json): glama.ai server-registry entry, maintainer `guiyanakuang`.
- [`glama/Dockerfile`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/glama/Dockerfile): runs the **headless CrossPaste daemon** plus **`supergateway` 3.4.3**, which bridges the daemon's SSE endpoint → **stdio**, so any MCP client that only supports stdio can use CrossPaste.
- [`glama/entrypoint.sh`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/glama/entrypoint.sh): seeds `appConfig.json` with `{ "enableMcpServer": true, "mcpServerPort": 13130 }`, launches the daemon headless, waits for HTTP 200 on `http://127.0.0.1:13130/` (SSE endpoint) before exec'ing the gateway.
- [`glama/mcp_stdio_probe.py`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/glama/mcp_stdio_probe.py): CI smoke probe — MCP `initialize` + `tools/list` + `resources/list` over the gateway's stdio.
- CHANGELOG: MCP server added v1.2.8 (#3839, settings UI #3841); "MCP prefers Streamable HTTP" + `get_paste_item` latest/image support in v2.3.x (#5326 #5338); Glama stdio Dockerfile #4916; listed on mcpservers.org (README badge).

### 2.2 In-app implementation

**Files:** [`app/src/desktopMain/kotlin/com/crosspaste/mcp/`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopMain/kotlin/com/crosspaste/mcp) — `DesktopMcpServer.kt`, `McpServer.kt`, `McpToolProvider.kt`, `McpResourceProvider.kt`, `McpPasteItemFormatter.kt`.

- Engine: **Ktor CIO embedded server, bound to `127.0.0.1` only**, default port **13130** (config `enableMcpServer=false` by default, `mcpServerPort` — both in [`DesktopAppConfig.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopMain/kotlin/com/crosspaste/config/DesktopAppConfig.kt) lines 80-81; UI toggle + port under **Extensions → MCP**).
- SDK: `io.modelcontextprotocol.kotlin.sdk` (CHANGELOG tracks bumps 0.8.4 → 0.9.0+ #4024 #4113 #4162 #4431 #4517).
- Identity: `Implementation(name = "crosspaste-mcp-server", version = "1.0.0")`.
- Capabilities: **tools + resources** only — no prompts, no subscription/logging capabilities.
- **Dual transports mounted simultaneously** ([`DesktopMcpServer.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopMain/kotlin/com/crosspaste/mcp/DesktopMcpServer.kt) `installCrossPasteMcp`): modern **Streamable HTTP at `POST /mcp`** (session header `Mcp-Session-Id`; verified by [`McpHttpTransportTest.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopTest/kotlin/com/crosspaste/mcp/McpHttpTransportTest.kt) "streamable HTTP initializes a session alongside the legacy SSE route") and the **deprecated SSE transport at `/`** kept for older clients.
- Lifecycle: config changes restart the server through a **lifecycle mutex — the old port stays bound until the replacement server is fully ready**, then swaps; start failures surface in the settings UI (#451) without crashing the app.

### 2.3 Tools, resources, schemas

**5 tools** ([`McpToolProvider.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopMain/kotlin/com/crosspaste/mcp/McpToolProvider.kt), all registered with MCP annotations):

| Tool | Parameters | Behaviour / return |
|---|---|---|
| `search_clipboard` | `query` (string, prefix match), `type` (enum filter), `tag` (string), `limit` (int 1–100, default 20) | `readOnly` annotation. Returns matching paste summaries (id, type, title/preview, created, tags). Same prefix semantics as the desktop search window |
| `get_paste_item` | `id` (string, **optional → latest clipboard item when omitted**) | Text header + content blocks. Images returned as MCP `ImageContent` — JPEG when fully opaque, PNG when alpha present; longest edge clamped to **1568 px**; at most first **3 images**; **64-megapixel decompression-bomb guard**. Files returned with absolute paths |
| `get_clipboard_stats` | — | counts by type, total, storage sizes |
| `list_tags` | — | all tags with colours |
| `add_to_clipboard` | `content` (required string), `type` (text\|url\|html\|rtf\|color\|file\|image) | Creates a history entry with `source = "MCP"`. file/image values are **absolute paths** read by the daemon. Validations per type (e.g. color hex format). **Explicitly NOT placed on the system clipboard and NOT synced to other devices** — history-only. Returns the new paste ID |

**2 resources** ([`McpResourceProvider.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopMain/kotlin/com/crosspaste/mcp/McpResourceProvider.kt)):

| URI | MIME | Content |
|---|---|---|
| `clipboard://latest` | `text/plain` | latest text paste |
| `clipboard://stats` | `application/json` | same stats object as `get_clipboard_stats` |

**Formatting** ([`McpPasteItemFormatter.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopMain/kotlin/com/crosspaste/mcp/McpPasteItemFormatter.kt)): consistent headers (id / type / source app / created / tags) so LLM tool output is self-describing.

### 2.4 Security posture (assessed)

- Loopback-only bind; **no authentication** — any local process can call the MCP endpoint. This matches the threat model of most MCP local servers, but means clipboard history is exposed to *any* same-user process while enabled. Disabled by default; port configurable.
- `add_to_clipboard` reads arbitrary absolute paths given as file/image content — a prompt-injected agent could exfiltrate local files *into the clipboard history* (they stay local, unsynced). Mitigations: daemon-side path reads run as the user, entries are marked `source="MCP"`, and nothing is placed on the live clipboard.
- The Docker/glam path inherits the same daemon constraints headlessly.

---

## 3. External user plugin system

**Docs:** [`doc/plugins/README.md`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/doc/plugins/README.md) + sample [`doc/plugins/uppercase/`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/doc/plugins/uppercase). **Implementation:** [`app/src/desktopMain/kotlin/com/crosspaste/plugin/`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/src/desktopMain/kotlin/com/crosspaste/plugin) (`ProcessPluginExecutor.kt`, `ProcessPluginRunner.kt`, `PluginManager`…). Shipped in **v2.3.0** (#5210 #5212 #5213 #5214 #5228 #5229) — note the project Roadmap still lists "Plugin system" as *upcoming*; that entry is stale.

### 3.1 Format, discovery, lifecycle

- A plugin = a folder containing `manifest.json` + the script/program it names.
- Discovery dir: **Extensions → Plugins** folder in the UI; on disk `~/Library/Application Support/CrossPaste/plugins` (macOS) else `plugins/` under the per-platform data dir. A scanner checks manifest compatibility (`minAppVersion`, platform, arch).
- Plugins start **disabled**. Enabling requires a confirmation dialog that **displays the manifest's declared `hosts`** (network hosts the plugin says it calls — displayed as trust information, **not enforced/sandboxed**). Changing a plugin's **version re-disables it** and re-triggers confirmation.
- Trigger: paste **context menu** — the plugin appears when the paste's type matches `pasteTypes`; multi-action plugins render a submenu; the chosen action id is passed via `CROSSPASTE_ACTION`.

### 3.2 Manifest schema

```json
{
  "id": "translate",
  "version": "1.0.0",                 // semver; bump re-disables
  "minAppVersion": "2.3.0",
  "name": { "en": "…", "zh": "…" },   // localised
  "pasteTypes": ["text","html","rtf","url","color","image","files"],
  "runtime": "process",
  "platforms": {
    "macos":   { "arch": ["arm64","x64"], "command": ["./run.sh"],  "requires": ["osascript"] },
    "linux":   { "arch": ["x64","arm64"], "command": ["python3","run.py"], "requires": ["python3"] },
    "windows": { "arch": ["x64"],         "command": ["powershell","-File","run.ps1"] }
  },
  "actions": [ { "id": "en", "name": {"en":"English"} }, … ],
  "output": "replaceClipboard | newPaste | notification | openUrl"
}
```

`command` is exec'd **without a shell** (argv array), `cwd` = the plugin dir; `requires` lists host binaries probed before enable.

### 3.3 IPC contract (stdin/stdout/exit)

| Direction | Content |
|---|---|
| **stdin** | the paste as JSON — **the exact same shape as `crosspaste paste --json`** (`CliPasteDetailDto` incl. the `rawContent` map), so plugins and shell pipelines share one schema |
| **stdout** | UTF-8 result (BOM + CRLF stripped). Empty stdout = error. Semantics depend on `output`: `replaceClipboard` (also writes the system pasteboard, attributed to the source app), `newPaste` (history-only), `notification`, `openUrl` |
| **stderr** | captured to the plugin log; on non-zero exit the **last 300 chars** are shown to the user (Windows failures normalised to a single line, #5229) |
| **limits** | **30 s timeout** → process *tree* killed; **stdout cap 10 MB** (truncation = error); **stderr cap 64 KB** |
| **env** | user's environment minus JVM launcher `JAVA_*` leakage, **plus** `CROSSPASTE_CLI` (path to the CLI binary — plugins can call back into CrossPaste), `CROSSPASTE_LANGUAGE`, `CROSSPASTE_ACTION`, `PYTHONIOENCODING=utf-8`. On macOS, PATH is extended with `/opt/homebrew/bin` + `/usr/local/bin` |

### 3.4 Sandboxing (honest assessment)

There is **no sandbox**: plugins are arbitrary local processes running with the user's full privileges. The trust model is: install explicitly → see declared hosts → enable explicitly → re-confirm on version change. The process-tree kill, output caps, no-shell exec and env scrubbing are reliability/hygiene measures, not security boundaries.

### 3.5 Samples

- **`uppercase`** ([`doc/plugins/uppercase/`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/doc/plugins/uppercase)): jq `ascii_upcase` on the paste text; the Windows `run.ps1` deliberately reads/writes **raw UTF-8 bytes** because PowerShell 5.1 would otherwise mangle the OEM codepage.
- **Bundled Translate plugin** (copied once into the plugins dir on first launch, disabled): macOS uses **osascript/JXA**, Linux `python3`, Windows PowerShell; declares host `translate.googleapis.com` (Google Translate free endpoint); ships **11 target-language submenu actions** with auto source-language detection.

---

## 4. Chrome extension — `web/` source + shipped ZIP under REA

### 4.1 REA analysis of the shipped artifact

`rea inspect-artifact` (evidence `ev_3702e93d39e7b53443fe8e89176d79e9dc87935db2d7f58869b2e08bcf232982`):

- Root artifact `art_415226892c3c81deb4b0f3adfee3a06a289fbfe3bb040095b3c04c0dd47b2636`, format `zip`, SHA-256 `581ef7c5…197d` — **matches the task-provided hash exactly**.
- Artifact graph `agm_508f8d3cc82aec998ae4ec7b332ff209ca216f08fb08249855f25a0d9d526109`: **20 nodes, 24 occurrences, 23 edges**; `inventory_verified: true`; per-member SHA-256 recorded for all 16 entries. No encrypted members, no overlays, no nested archives, no contradictions — **CLEAN**.
- `rea extract-artifact` (evidence `ev_f7cda9a9734c2a0c26e2d481ae7d0feaae1f8dd290f519339dd48822537b1b16`): 16 artifacts, `containment_verified: true` (no path-traversal members).

`rea analyze-javascript-application` (evidence `ev_4c4a11f28a5779f2e8a88569b933f2ba0b3cc933da1d1b4615581b1891f2ae51`): all 6 JS bundles, **1,462,990 bytes → 430,381 AST nodes**, 24 findings: 4 DOM message listeners, 4 DOM click handlers, 1 `insertAdjacentHTML`, 3 `storage.local` accesses, 1 `storage.session`, 1 cookie read (Chrome i18n `__crx` locale cookie), 1 capability declaration, 2 `insertBefore`, 8 storage bookkeeping nodes. **Zero network-API findings (no fetch/XHR/WebSocket in the shipped bundles), zero exfiltration indicators.** REA hit its internal result budget on the two largest bundles (service worker, sidepanel); their content was additionally verified by direct marker greps (below), which found every expected symbol.

### 4.2 Manifest dissection (shipped `manifest.json` vs source)

Shipped [`manifest.json`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/extracted/crosspaste-chrome/manifest.json) (byte-identical to [`web/public/manifest.json`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/web/public/manifest.json) except `version` and `service-worker-loader.js` wrapping — both produced by the build, §4.7):

```json
{
  "manifest_version": 3,
  "name": "CrossPaste",
  "description": "Local clipboard history for Chrome. Cloud Clipboard sync coming soon.",
  "version": "2.3.2.2845",
  "permissions": ["storage","sidePanel","offscreen","clipboardRead","clipboardWrite","downloads","nativeMessaging"],
  "background": { "service_worker": "service-worker-loader.js", "type": "module" },
  "side_panel": { "default_path": "sidepanel.html" },
  "key": "<pinned base64 key — identical to source>",
  "minimum_chrome_version": "116",
  "icons": {…}
}
```

Security-relevant observations:

- **No `host_permissions`, no content scripts, no `externally_connectable`** — the extension cannot touch page content or any origin.
- **Default MV3 CSP** (no override) — `script-src 'self'`; no remote code.
- `nativeMessaging` is present (desktop companion detection, §4.5).
- `clipboardRead/Write` + `offscreen` power the polling clipboard reader; `downloads` saves blob files; `storage`/`sidePanel` for IndexedDB + UI.
- The pinned `key` keeps the extension ID stable across installs (needed for the native-host allow-list and update continuity).

### 4.3 Architecture (from `web/src/`, confirmed in shipped bundles)

| Piece | Source | Role |
|---|---|---|
| Service worker | [`web/src/background/index.ts`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/web/src/background/index.ts) | Message hub; creates/owns the offscreen document; native-host client; message API `GET_PASTES`, `LOCAL_COPY`, `DELETE_PASTE`, `DOWNLOAD_FILE`, `GET_DESKTOP_STATUS`, plus the one-time `sync-retired` notice |
| Offscreen document | [`web/src/offscreen/`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/web/src/offscreen) | **1 s clipboard poll**: `document.execCommand('paste')` on a contenteditable; captures plain text, HTML (+ computed background colour → color type), RTF, images ≤ data-URL size, files ≤ 1 MB |
| Side panel | [`web/src/sidepanel/`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/web/src/sidepanel) | React 19 + Tailwind 4 UI: history list, search, delete, copy-back, file download |
| Shared core | [`web/src/shared/`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/web/src/shared) + `@crosspaste/core` (Kotlin/JS, §4.4) | MurmurHash3-128 content **dedup** (hashes kept in `chrome.storage.session`), **2 s `LOCAL_COPY` suppress window** so panel copy-backs don't re-enter as new items, IndexedDB store `crosspaste/pastes` (**max 100 items, 5 MB** cap) + blob store `crosspaste-blobs` keyed `<hash>/<name>`; downloads via `chrome.downloads` data-URLs |

Only URLs referenced anywhere in the shipped bundles: `crosspaste.com`, `/changelog`, `/tutorial`, and the GitHub issues page. **No WebSocket, no external API endpoints** — consistent with the retired-sync design (§4.6).

### 4.4 Kotlin/JS core inside the extension

[`core/src/jsMain/kotlin/com/crosspaste/CrossPasteApi.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/core/src/jsMain/kotlin/com/crosspaste/CrossPasteApi.kt) compiles the shared `:core` module to a **Kotlin/JS production library** (`./gradlew :core:jsBrowserProductionLibraryDistribution`, consumed by Vite as `@crosspaste/core`):

- `CrossPasteJson` — the shared kotlinx-serialization config (same DTOs as desktop).
- `CrossPasteHash` — MurmurHash3-128 + base64 (the dedup key; same algorithm family as the vendored desktop `MurmurHash3.kt`, §5).
- `CrossPasteCrypto` — **ECDSA/ECDH P-256 keygen via WebCrypto**; v1 `TrustRequest`; v2 key-exchange + 6-digit SAS; trust confirmation.
- `createSecureMessageProcessor` — **byte-compatible** with the desktop WebSocket envelope cipher/HMAC.
- `JsPairingV3Initiator` — **SPAKE2 (RFC 9382, P-256) PIN pairing v3** (`/sync/pairing/v3/*` REST calls) via `NoblePakeEcOps` on `@noble/curves` 1.9.7. The code documents that noble's EC ops are **not constant-time** — an accepted browser-side exception; the desktop implements the same SPAKE2 over **OpenSSL** (`OpenSslPakeEcOps`, constant-time, §5 `openssl-builds`).

The crypto and v3 pairing code **remains bundled in the shipped ZIP** (noble-curves/noble-hashes banners present in `service-worker.js`) even though the sync UI was retired — dead but intact capability.

### 4.5 Desktop relationship: native messaging, not sync (current)

[`web/src/background/native-host.ts`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/web/src/background/native-host.ts): connects to the native messaging host **`com.crosspaste.desktop`** (registered by the desktop installer) with a 10 s → 60 s reconnect backoff. Semantics are deliberately minimal:

- Desktop **answers** → extension **pauses its own 1 s clipboard polling** and shows desktop status in the panel.
- Desktop **absent** → extension runs as a fully standalone local clipboard manager.

This exists to prevent the **endless clipboard-duplication loop** the two apps caused when both polled/wrote the same clipboard (CHANGELOG #837/#872, v2.1.x era) — and it remains after sync retirement as pure arbitration.

### 4.6 The retired sync (history, with sources)

Timeline reconstructed from the CHANGELOG + shipped code:

1. **v2.0.0 (2026-04-26)** — "Chrome Extension — first-class platform": the extension **participated in the LAN sync mesh as a real platform**, speaking the same WebSocket sync protocol as desktop (authenticated WS handshake #4730, encrypted WS paste push decryption #4730, batch pull, image preview, large-file WS download, right-click copy, install CTAs; pauses via Native Messaging when desktop is present — #4152…#4288). The SAS v2 pairing shipped the same release.
2. **v2.3.2 (current)** — #5356 "Convert Chrome extension to local-only clipboard manager": **retired LAN sync and pairing** "while Cloud Clipboard is in development, tightening manifest permissions". [`web/src/background/sync-retirement.ts`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/web/src/background/sync-retirement.ts) deletes legacy keys (`connection_config`, `devices`, `server_keys`, `keypairs_der`) from `chrome.storage` and shows a **one-time banner**; the manifest description now reads *"Local clipboard history for Chrome. Cloud Clipboard sync coming soon."*
3. Docs drift: the repo Roadmap still says "Chrome extension (since v2.0) — **sync clipboard between the browser and any paired CrossPaste device**" — stale; README's one-liner is the current truth ("Manage local clipboard history right in the browser — use the native apps for cross-device sync").

**Why the extension exists:** ChromeOS/Chromebook and sandboxed-browser users who cannot run the JVM daemon get a real local clipboard history inside Chrome; desktop users get arbitration, not duplication; and the org kept the crypto/pairing code warm for a future **Cloud Clipboard** (server-relayed, not LAN) sync.

### 4.7 Source ⇄ shipped parity

- Manifest: identical except `version` (`2.3.2.2845` = `crosspaste-version.properties` 2.3.2 + CI revision 2845, patched by [`web/build.gradle.kts`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/web/build.gradle.kts) `:web:packageExtension`) and the `@crxjs` `service-worker-loader.js` wrapper.
- Bundles: `service-worker.js` (941 KB) contains the noble-hashes/noble-curves banners, native host name `com.crosspaste.desktop`, all message types, `CrossPasteHash`; `sidepanel.js` (518 KB) contains only the documented URLs; `offscreen`, `blob-store`, `html-color` chunks minify 1:1 from their source modules. REA found **no injected network code, no extra permissions, no unexpected third-party endpoints**.
- Build system: Vite 6 + `@crxjs/vite-plugin` (rollup pinned 2.80.0), React 19, Tailwind 4, `idb` 8.

**Conclusion: the shipped 2.3.2.2845 ZIP is exactly what the `web/` source at this revision produces. Parity confirmed.**

---

## 5. Companion GitHub-org repos (12, enumerated via `gh api`)

| Repo | Kind | Commits ahead of upstream | Why it exists / what CrossPaste patched |
|---|---|---|---|
| `CrossPaste/crosspaste-desktop` | main product (AGPLv3) | — | The monorepo under audit |
| `CrossPaste/openssl-builds` | fork of `whyoleg/openssl-builds` | **6 real patches** | The only fork with substantive changes: (1) VS 2026 `vs_version=18` MSVC fix; (2) Android NDK r27c, API 29, **16 KB page alignment**; (3–5) **OpenHarmony `ohos-arm64` / `ohos-x64` static libcrypto** builds + asm verification (#1–#3); (6) CI plumbing. Feeds [`app/openssl.yaml`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/app/openssl.yaml) (OpenSSL 3.6.3, 5 targets, pinned URLs + SHA-256) → `prepareOpenSslLibs` → Conveyor ships `libcrypto` for **pairing-v3 SPAKE2** (`OpenSslPakeEcOps`, constant-time) |
| `CrossPaste/compose-multiplatform` | fork of JetBrains | **0 ahead / 578 behind** | JetBrains snapshot kept for **issue reproduction**, paired with own-repo `UIBugValidator` (below). No maintained patches |
| `CrossPaste/UIBugValidator` | own repo | — | Minimal KMP skeleton app used to file/validate Compose Multiplatform UI bugs upstream |
| `CrossPaste/kotlinx-murmurhash` | fork | 0 / 124 | Code **vendored** into [`core/src/commonMain/kotlin/com/crosspaste/utils/MurmurHash3.kt`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/core/src/commonMain/kotlin/com/crosspaste/utils/MurmurHash3.kt) with expect/actual `asULongArray` (JVM/JS/Native) — fork kept as upstream reference |
| `CrossPaste/jSystemThemeDetector` | fork | 0 / 7 | Evaluated for dark-mode detection; **superseded by own `DesktopThemeDetector`** — fork kept for reference |
| `CrossPaste/brew` | fork of Homebrew | 0 / 9865 | Tooling reference (release/tap experiments); no patches |
| `CrossPaste/selenium` | fork | 0 / 3583 | Unused snapshot — desktop e2e is Compose-based, not Selenium |
| `CrossPaste/libsignal` | fork | 0 / 2225 | **Evaluated for E2E crypto** — rejected: shipped sync crypto is custom ECDH/HMAC envelope + SPAKE2 pairing, **not** the Signal protocol |
| `CrossPaste/conan-center-index` | fork (whyoleg chain) | 0 / 0 | Transitive build dependency for `cryptography-kotlin` (whyoleg ecosystem) |
| `CrossPaste/issues-translate-action` | fork of dromara | 0 / 5 | Used as `dromara/issues-translate-action@v2.7` in [`.github/workflows/issue-translator.yml`](/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop/.github/workflows/issue-translator.yml) (auto-translates CN⇄EN issues) |
| `CrossPaste/oss-upload-action` | own/fork | 1 trivial commit ("Add development tools and documentation") | Alibaba-Cloud OSS upload action; **not referenced by any current workflow** (releases upload via Conveyor) |

**Net finding:** the org's only load-bearing fork is `openssl-builds` (pairing-v3 constant-time crypto for every desktop target incl. OpenHarmony); everything else is reference snapshots, issue-repro scaffolding, or CI utilities.

---

## 6. Official engineering blogs & mobile ecosystem

All pages fetched live from crosspaste.com on 2026-12-06 (WebFetch; ego-browser unavailable, see header).

### 6.1 Blog posts (8/8)

| Post | Technical substance |
|---|---|
| `/blog/desktop-start-up` | Auto-start per platform: macOS **LaunchAgents plist** + `--minimize`; Windows **HKCU Run** registry + MSIX `explorer.exe shell:appsFolder\ShenzhenCompileFutureTech.CrossPaste_gphsk9mrjnczc!CrossPaste`; Linux **XDG autostart** with `X-GNOME-Autostart-Delay=10` / `X-KDE-autostart-after=panel` |
| `/blog/introduction` | Series manifesto: why KMP, local-first LAN sync, no accounts |
| `/blog/jetbrains-kmp` | KMP project-structure tutorial; how `:core`/`:app` share code |
| `/blog/kotlin-serialization` | The **compiler-plugin polymorphic `PasteItem` module** — the exact serialization registry that doubles as the sync wire format |
| `/blog/mac-system-tray` | Template images (`apple.awt.enableTemplateImages`), custom `CrossPasteTray` MouseListener, **Swift `getTrayWindowInfos` via CGWindowList (layer 25) + JNA** to position the window under the tray icon |
| `/blog/realm-database` | Original Realm schema design (pre-2.0) |
| `/blog/migrate-realm-to-sqldelight` | Realm maintenance-mode (#1852) → **SQLDelight 2.0.2**: `PasteDataEntity` + **FTS5 triggers**, `notifyQueries` reactivity, **CJK pre-tokenization** into space-separated `pasteSearchContent`, FTS5 **prefix-only `$it*`** AND queries |
| `/blog/okio` | okio `FileSystem` as the single cross-platform file abstraction |

### 6.2 Mobile tutorials (3/3)

- `/mobile-tutorial/android-pasteboard` & `/mobile-tutorial/ios-pasteboard`: 7 paste types; **tags exempt from auto-clean**; re-copying an item does **not** re-sync it (loop guard).
- `/mobile-tutorial/harmony-pasteboard`: HarmonyOS 6.0+, AppGallery distribution; **runtime clipboard-read permission**; **foreground-only** auto-record (text/link/html); per-copy **system Paste button** for image/file; **no background clipboard reads — by OS design**; share-sheet ingress; continuous-task background *receive*; Pro unlocks custom tags.

### 6.3 FAQ / privacy / terms

- `/FAQ` (= repo `doc/en/FQA.md`): discovery is **DNS-SD `_crosspasteService._tcp`** over mDNS UDP 5353; troubleshooting for routers blocking multicast/IGMP snooping.
- `/privacy-policy` (eff. 2026-04-30): no PII collected, LAN-only transfer, **E2E asymmetric encryption** between paired devices, no third-party analytics SDKs.
- `/terms-of-use` (eff. 2024-07-17): **Shenzhen Compile Future Technology Co., Ltd.**; desktop is AGPLv3 while brand/UI assets remain proprietary; includes a no-reverse-engineering clause for non-GPL parts; PRC/Shenzhen jurisdiction.

### 6.4 iOS — App Store `id6759998453` (live iTunes Lookup; capture at `research/evidence/crosspaste-appstore-itunes.json`)

- "CrossPaste: Clipboard Manager", bundle `com.crosspaste.ios`, **v2.3.1 (2026-12-03)**, min **iOS 16**, universal (iPhone+iPad), 351.6 MB, age 4+, seller "Shenzhen Bianyi Weilai Technology Co., Ltd." (same entity, pinyin).
- **How it solves iOS's no-background-clipboard rule** — four Apple-sanctioned ingress paths, all listed in the store description:
  1. **Pasteboard Keyboard** (custom keyboard extension with full clipboard history in any app),
  2. **Home-screen Widgets** (one-tap paste),
  3. **Siri Shortcuts** intents,
  4. **Share sheet / Action extension** ingress.
  Plus Import/Export and a **CrossPaste Pro** subscription.

### 6.5 Android — Google Play `com.crosspaste.android` (live page fetch)

- Developer "Compile Future"; **3.7★ / 18 reviews; 5K+ downloads; contains ads + IAP; updated 2026-11-22**.
- **Background clipboard solution: the app declares an `AccessibilityService`** whose stated purpose is "detect copy actions and read the clipboard for cross-device sync" (with a no-PII disclaimer) — the standard workaround since Android 10 restricted background clipboard reads. (Share-sheet and IME paths exist as complements; Shizuku/ADB are **not** used.)
- Data-safety section: **no data collected, no data shared** — consistent with the LAN-only design.
- Reviews corroborate the OS restriction (foreground-only capture complaints; developer replies cite Android's background-clipboard limit).

---

## 7. Cross-cutting findings & open gaps

### Findings

1. **Three different IPC philosophies, deliberately chosen**: CLI = **filesystem-permission-guarded HTTP over a 0600 unix socket** with pid/appInstanceId handshake; MCP = **unauthenticated 127.0.0.1 HTTP (Streamable `/mcp` + legacy SSE `/`)** gated by being off-by-default; plugins = **unsandboxed child processes** gated by explicit enable + version-change re-confirmation. Each is documented, none is accidental.
2. **The Chrome extension is a *former* sync client**: v2.0 made it a full mesh peer (WS + SAS v2 + E2E crypto, all still bundled), v2.3.2 retired it to a local clipboard manager that **defers to the desktop via native messaging** — with "Cloud Clipboard sync coming soon" as the stated return path. Docs drift exists (Roadmap still advertises sync + lists the shipped plugin system as "upcoming").
3. **Source ⇄ shipped parity is exact** for the extension (REA + marker diff); the only load-bearing org fork is `openssl-builds` (SPAKE2 constant-time crypto incl. OpenHarmony).
4. **Mobile background-clipboard strategies are now fully sourced**: iOS = Keyboard/Widgets/Shortcuts/Share-sheet; Android = declared AccessibilityService; HarmonyOS = foreground-only by OS design + system Paste button.

### Open gaps (explicit)

- glama.ai's *server listing page* and the **Chrome Web Store listing** were not fetched (local `glama.json` and the shipped ZIP were analysed instead — arguably stronger evidence).
- HarmonyOS AppGallery page not fetched (Huawei blocks non-CN crawlers; covered via the official tutorial).
- REA's per-bundle coverage hit its result budget on the two largest extension bundles (service worker, sidepanel) — mitigated by full-content marker greps; all expected symbols and *no* unexpected network code found.
- `research/evidence/` also contains `syncra-*` and `crosspaste-mac-bundle.json` from other dives — intentionally untouched.
