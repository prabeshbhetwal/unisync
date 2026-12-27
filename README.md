<img src="assets/icon.svg" width="64" height="64" alt="UniSync">

# UniSync

**Free, open-source, end-to-end encrypted universal clipboard & instant file sync across macOS, Windows, Android, Linux, iOS, Chromium browsers, and the Web Companion.**

- **100% Free & Open Source (`GPL-3.0-or-later`)** — Zero paywalls, zero subscriptions, zero ads, zero telemetry, $0 hosting cost.
- **Always-On E2EE & Encrypted Local Storage** — RFC 9382 SPAKE2 pairing (6-digit PIN / QR) with `k_handshake_aead`-encrypted identity exchange into a **Signed Device Circle**, mandatory QUIC TLS 1.3 mTLS transport, and SQLCipher 4 encrypted local history (protected by Win32 DPAPI on Windows, Apple Keychain on macOS, and injectable `SecretVault` / `0600` private vault files for headless and mobile shells).
- **4-Tier $0 Connectivity** — Tier 1 mDNS LAN P2P → Tier 2 Tailscale / WireGuard / ZeroTier mesh NICs → Tier 3 built-in `iroh 1.6` QUIC NAT/firewall traversal → Tier 4 optional self-hosted zero-knowledge offline mailbox relay (Docker / free Cloudflare Worker with SQLite Durable Objects).
- **Native OS Fidelity & Intent-Driven Smart Views** — Lossless 7-representation clipboard fidelity under the hood (`Text`, `Url`, `Html`, `Rtf`, `Image`, `File`/`Folder`, `Color`), surfaced through UniSync's **Smart Lenses** (`Live Stream`, `Codes (OTP)`, `Notes & Docs`, `Web & Contacts`, `Dev & Design`, `Media`, `Files`) and **Actionable Smart Cards (Data Detectors)** (one-click OTP paste, `mailto:`/`tel:` actions, parcel tracking, local JWT header/payload inspection, JSON summaries, HEX/OKLCH/WCAG color contrast), plus lazy on-demand 1 MiB BLAKE3-verified remote file streaming, drag-and-drop in/out, direct auto-paste, native OS OCR (Apple Vision, WinRT OCR, Linux Tesseract), 60-second delete undo, and CRDT cross-device deletes/pins/tags/edits.
- **Ephemeral Cross-Device OTP Sync** — Context-aware local extraction of one-time verification codes (WebOTP, multi-language SMS/notification/clipboard codes, Shortcuts, and opt-in local-only IMAP email polling via `BODY.PEEK`) with strict privacy isolation (only the code and safe service metadata sync — never full message bodies), cross-source deduplication, automatic TTL expiry, optional burn-after-paste, and CRDT consume/dismiss convergence across your Circle.
- **Unlimited-Size Direct File & Folder Sharing** — SendAnywhere / LocalSend-style streaming transfer directly between any connected Circle devices over LAN, Tailscale, or Tier 3 `iroh` P2P in constant < 1 MiB RAM with live MB/s speed, ETA, auto-accept Quick Save, and streaming BLAKE3-256 verification.
- **Sparkle 2.0 Self-Update Across All Platforms** — Native `Sparkle.framework` (`SPUStandardUpdaterController`) on packaged macOS builds + unified pure Ed25519 Sparkle Appcast (`appcast.xml`) verification & update checks across Windows, Linux, Android, iOS, CLI, and Browser Extension.

---

## Devices and Teams

**Circle** pairs your own devices for clipboard sync and direct file transfers. On Android and iOS, open **Transfers**, select one or more recipients, then choose the files. Each device gets its own progress and cancellation controls. Check individual results before retrying.

| Feature | Desktop (Mac, Windows, Linux) | Android | iPhone and iPad |
| --- | --- | --- | --- |
| Personal Circle, clipboard history and download rules | Yes | Yes | Yes |
| Direct file transfer recipients | One or more | One or more | One or more |
| LAN Teams, Team Inbox and Split & Route | Yes | Yes | Yes |
| Personal and Work Spaces, Quick Shelf and Copied Stack | Yes | Yes | Yes |
| Encrypted history backup and restore | Yes | Up to 64 MiB | Up to 64 MiB |
| Opt-in IMAP verification codes | Yes | While the engine runs | While the engine runs |
| Image text recognition | Platform OCR | On-device English | Apple Vision |
| Search, tags and local-only deletes | Yes | Yes | Yes |

On desktop, select **+ Team** beside **Devices** to create or join a team. Once you join, the button shows the team name or team count. **Team Inbox** appears when you belong to a team or have an inbox item. Pairing a personal device does not automatically share its clipboard with teammates.

On mobile, open **Teams → Teams & members** to create or join a room. Review offers in **Team Inbox**. Accepted items stay separate from personal history until you choose to save them there. Open **Send to Team** for a batch or use **Split & Route** to choose recipients for individual clips. Room discovery requires local network access. If discovery is unavailable, use a direct invitation.

The same tab contains **Spaces**, **Quick Shelf** and **Copied Stack**. Work Safe hides Personal clips. App-based routing works only when the capture source supplies an app identifier. To paste several items, copy the next item from the stack and paste it in the destination app. Long-press the Android launcher icon or use iOS Shortcuts to open the shelf, inbox or stack directly.

In **Settings**, manage retention, email codes and encrypted backups. Email codes go to Personal even when the foreground filter is Work. Work Safe and Work-only devices pause mail capture. Restoring a history backup merges clips into the current profile. Archives omit Space assignments, so new records enter Personal. The backup does not replace device credentials or Team membership.

Desktop integrations that run external programs, host a local MCP server, register browser native messaging, intercept system-wide keys or simulate paste into other apps remain desktop features. Mobile clients use the system share sheet and shortcuts. Opening a tool or revealing hidden content does not change capture and sync preferences.

## Background clipboard and downloads

- On macOS, Windows, and Linux, closing the UniSync window leaves sync running in the menu bar or system tray. Choose **Quit UniSync** to stop it. **Start at login** is available in Settings.
- On Android 10 and later, background sync keeps paired devices connected. [Android limits clipboard reads](https://developer.android.com/about/versions/10/privacy/changes#clipboard-data) to the focused app or the selected keyboard. To send a photo with your usual keyboard, choose **Gallery → Share → UniSync**. If you already copied it, tap **Sync Clipboard** in Quick Settings or tap the lightning button on UniSync’s Clipboard tab.
- On iPhone and iPad, use **Share → UniSync** (even when closed via the App Group Share Extension) or tap **Paste** inside UniSync.
- In **Clipboard & Sync**, choose **Off (history only)**, **Text and links only**, or **Text + attachments**. New desktop and mobile rules allow automatic downloads up to **100 MB** per copied selection. Existing saved rules stay in effect.
- Under **Text + attachments**, use **Set a custom limit** to change the combined size in MB. Switch it off for unlimited automatic downloads by size. Choose **Apply to all paired devices** to share the rule across your Circle. Older versions can show unlimited as a very large numeric limit.
- The download limit applies after an item reaches the receiving device. If a photo is missing from both histories, try sharing it directly from Gallery. Larger files still appear in history. Use **Download** or **Keep offline** to fetch the file from a reachable paired device that has it.

## Prerequisites

Versions below are the ones CI uses. Newer stable releases are normally fine.

- **Rust:** toolchain `1.100.1` (`rustup toolchain install 1.100.1`). Use Cargo with `--locked` so the committed `Cargo.lock` is used.
- **Bun:** `1.3.10`, for the desktop app, the Web Companion and the relay Worker tests.
- **Linux desktop build:** `sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf libxdo-dev`. Runtime helpers: `tesseract-ocr` (Extract Text), `xdg-utils` (Open and Show in Folder), `wl-clipboard` and `xclip` for clipboard access, and `xdotool` (X11) or `wtype` (Wayland) for auto-paste.
- **Android:** OpenJDK 17, Android SDK 35, NDK `27.3.13750724`, and `cargo-ndk`.
- **iOS:** Xcode 27 (the version CI builds with) and the iOS 17 deployment target. See [apps/ios/README.md](apps/ios/README.md).

Contributor commands for building and testing are in [CONTRIBUTING.md](CONTRIBUTING.md).

## Quick Start

### 1. Desktop App (macOS, Windows, Linux — Tauri 2 + React 19)
```bash
cd apps/desktop
bun install --frozen-lockfile
bun run build
cd ../..
cargo run -p unisync-desktop
```
- Quick Shelf show/hide hotkey: `Cmd+Shift+V` (macOS), `Ctrl+Shift+V` (Windows), `Super+Shift+V` (Linux). Change it in Settings.
- Runs as a centered **Standard App Window** with close-to-tray background sync, built-in **Send Files** tab for unlimited-size transfers, and **Sparkle** self-update checking in Settings & Tray menu.
- On Linux, X11 captures and pastes clipboard data directly. Wayland uses `wl-clipboard` (with automatic XWayland fallback on compositors without data-control support). Install `tesseract-ocr` for Extract Text and `xdg-utils` for Open and Show in Folder. Auto-paste uses `xdotool` on X11 or `wtype` on supported Wayland compositors.

### 2. Native CLI & Headless Daemon
```bash
# Start background E2EE sync daemon (publishes authenticated local IPC in <data_dir>/cli-endpoint.json)
cargo run -p unisync-cli -- daemon --name "My-Workstation"

# Show status, endpoints, iroh NodeId, and connected peers
cargo run -p unisync-cli -- status

# Pair via QR URI or 6-digit PIN (works over LAN, Tailscale, or Tier 3 iroh)
cargo run -p unisync-cli -- pair show-qr
cargo run -p unisync-cli -- pair qr "unisync://pair/v1/..."
cargo run -p unisync-cli -- pair pin <host:port-or-iroh-node-id> <6-DIGIT-PIN>

# Send any-size file or folder directly to a connected Circle device
cargo run -p unisync-cli -- send "my-laptop" ./4k-video.mkv --note "Raw export"
cargo run -p unisync-cli -- transfers

# Ephemeral OTP commands & browser Native Messaging host
cargo run -p unisync-cli -- otp list
cargo run -p unisync-cli -- otp capture "Your GitHub verification code is 482910"
cargo run -p unisync-cli -- native-host

# Sparkle 2.0 self-update & Ed25519 signing tools
cargo run -p unisync-cli -- update check
cargo run -p unisync-cli -- update keygen
```

### 3. Android App (Kotlin + Jetpack Compose + Rust JNI)
Requires OpenJDK 17, Android SDK 35 + NDK 27, and `cargo-ndk`:
```bash
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 -o apps/android/app/src/main/jniLibs build -p unisync-ffi --release
cd apps/android && ./gradlew assembleDebug
adb install -r app/build/outputs/apk/debug/app-debug.apk
```
On Android 10 and later, copy in the source app and open UniSync to capture, use the Quick Settings tile, or share directly to UniSync. You can also capture from the active UniSync Keyboard. Received images and files keep their original data and can be copied, opened, saved, or shared from clip details.

### 4. Authenticated MCP Server (AI Agent Integration)
```bash
# Stdio MCP transport (Claude Desktop / Cursor / T3 Code / Antigravity)
cargo run -p unisync-mcp -- --stdio

# Authenticated loopback Streamable HTTP (256-bit Bearer token saved 0600 in <data_dir>/mcp-token)
cargo run -p unisync-mcp -- --http 127.0.0.1:14130
```
`add_to_clipboard` defaults to `sync_to_circle: false` (local-only) unless explicitly requested; when `sync_to_circle: true`, writes route through the live engine or running daemon IPC so peers receive updates immediately.

### 5. Optional Tier 4 Zero-Knowledge Offline Relay & Web Companion
```bash
# Self-hosted Rust binary or Docker container (configure --allowed-origins for apps/web browser access)
cargo run -p unisync-relay -- --bind 0.0.0.0:8787 --token "your-secret-token" --allowed-origins "https://your-web-host.example"

# Or build the non-root Docker image from repo root
docker build -f crates/unisync-relay/Dockerfile -t unisync-relay .

# Or deploy the $0 Cloudflare Worker from crates/unisync-relay/cloudflare/
# Run `wrangler secret put RELAY_TOKEN` first: without it every request is refused.
# See crates/unisync-relay/cloudflare/README.md for settings and limits.
```

**Set a relay token before exposing a relay.** The token is a shared secret that clients must send as a Bearer token. Without it, the relay accepts requests from anyone who can reach it:

- The Rust relay accepts mailbox requests when `--token` (or `UNISYNC_RELAY_TOKEN`) is not set. An empty token is rejected at startup.
- The Cloudflare Worker refuses mailbox requests when `RELAY_TOKEN` is not set, unless `ALLOW_OPEN_RELAY=true` is set on purpose. Setting the secret is required, not optional.

An open relay still cannot read clip content, because clips are encrypted before they are sent. Anyone who can reach it can still use the mailbox API, which costs you storage and bandwidth. The `/healthz` and `/health` probes are unauthenticated by design, and they do not report mailbox counts or sequences.

Even with a token, the relay operator can see routing tags, envelope sizes, sequence numbers and timing. It cannot see clip content, file names, device names or source apps. See [ARCHITECTURE.md](ARCHITECTURE.md#security-model-what-is-and-is-not-protected).

### 6. External Script Plugins & Browser Extension
- **Plugins:** See [plugins/json-pretty](plugins/json-pretty/manifest.json) and `crates/unisync-plugins` (folder-matched IDs, BLAKE3 directory tree-digest approval gate, symlink/shell blocking, sanitized environment, bounded streaming output, and 30 s process-tree kill).
- **Browser Extension (MV3):** Load `apps/extension/` via `chrome://extensions` → **Load unpacked** (automatically yields capture when UniSync Desktop Native Messaging host is active).

---

## Workspace Structure

| Path | Description |
|---|---|
| `crates/unisync-sqlcipher` | Self-contained pure-C SQLCipher 4 + libtomcrypt (zero OpenSSL/Perl) |
| `crates/unisync-protocol` | Canonical CBOR wire protocol v1, HLC, CRDT mutations, QR URIs |
| `crates/unisync-core` | E2EE sync engine, RFC 9382 SPAKE2, Signed Circle, SQLCipher, BlobStore, mDNS, QUIC mTLS, `iroh 1.6` |
| `crates/unisync-presence` | Shared peer-presence snapshot assembly & single-owner `data_dir` file lock |
| `crates/unisync-desktop-clipboard` | Shared desktop clipboard capture/apply coordination logic |
| `crates/unisync-platform-windows` | Event-driven Win32 clipboard listener, delayed `CF_HDROP`, `SendInput`, WinRT OCR |
| `crates/unisync-platform-macos` | Swift 6 bridge (`NSPasteboard`, lazy `NSPasteboardItemDataProvider`, Apple Vision OCR, Keychain) |
| `crates/unisync-platform-linux` | Typed clipboard capture and paste for X11 and Wayland (`wl-clipboard`), XDG file actions and autostart, Tesseract OCR |
| `crates/unisync-ffi` | Hand-written panic-safe Android JNI (`jni 0.21`) & iOS C-ABI (`include/unisync_ffi.h`) engine bridge |
| `crates/unisync-cli` | Native CLI + `unisync daemon` with bearer-authenticated loopback IPC (`cli-endpoint.json`) |
| `crates/unisync-mcp` | Authenticated MCP server (`--stdio` + loopback `Host`/`Origin`/Bearer-guarded Streamable HTTP) |
| `crates/unisync-plugins` | Folder-based stdin/stdout plugin host with BLAKE3 tree-digest approval gate & process-tree timeout kill |
| `crates/unisync-relay` | Optional Tier 4 zero-knowledge offline mailbox relay (Rust/Docker + Cloudflare Worker SQLite DO) |
| `plugins/` | Built-in sample external plugins (e.g., `plugins/json-pretty`) |
| `apps/desktop` | Tauri 2 + React 19 + TypeScript + Tailwind 4 desktop app |
| `apps/android` | Kotlin + Jetpack Compose Android app (multi-ABI 16 KB page-aligned APK: `arm64-v8a`, `armeabi-v7a`, `x86_64`) |
| `apps/ios` | SwiftUI iOS app + `UniSyncShareExtension` App Group extension linking `UniSyncFFI.xcframework` |
| `apps/extension` | Chrome / Chromium / Firefox MV3 clipboard extension with Native Messaging arbitration |
| `apps/web` | Zero-backend browser Web Companion syncing encrypted clips via Tier 4 offline relay |
| `design/` | Design tokens (`design/tokens.json`), icon manifest and design concept files |
| `assets/` | Brand marks (`assets/icon.svg`, `assets/icon-tray.svg`) |
| `.github/workflows/ci.yml` | Pull request and `main` checks, reused by the release workflow |
| `.github/workflows/release.yml` | Tag-only multi-OS build, signing, notarization and Sparkle appcast release pipeline |

## Documentation

- [CONTRIBUTING.md](CONTRIBUTING.md) — Build and test commands, branch and pull request workflow, and how to report security issues.
- [ARCHITECTURE.md](ARCHITECTURE.md) — Complete system design, [security model](ARCHITECTURE.md#security-model-what-is-and-is-not-protected), protocol specification, and architecture reference.
- [DESIGN.md](DESIGN.md) — Cross-platform visual design language and token specification (`design/tokens.json`).
- [NOTICE](NOTICE) — Third-party components and their licences.
- [apps/UPGRADE_GUIDE.md](apps/UPGRADE_GUIDE.md) — Per-feature upgrade tips for the apps, each tagged with the release that changed it.
- [apps/android/MIGRATION.md](apps/android/MIGRATION.md) — Encrypted profile migration guide from legacy debug-signed Android builds.
- [apps/ios/README.md](apps/ios/README.md) — iOS Xcode build, App Group Share Extension, and Simulator QA guide.
- [LICENSE](LICENSE) — GNU General Public License v3.0 or later.
