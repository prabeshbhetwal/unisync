<img src="assets/icon.svg" width="64" height="64" alt="UniSync">

# UniSync

**Free, open-source, end-to-end encrypted universal clipboard & instant file sync across macOS, Windows, Android, Linux, iOS, and Chromium browsers.**

- **100% Free & Open Source (`GPL-3.0-or-later`)** — Zero paywalls, zero subscriptions, zero ads, zero telemetry, $0 hosting cost.
- **Always-On E2EE & Encrypted Local Storage** — RFC 9382 SPAKE2 pairing (6-digit PIN / QR) with `k_handshake_aead`-encrypted identity exchange into a **Signed Device Circle**, mandatory QUIC TLS 1.3 mTLS transport, and SQLCipher 4 encrypted local history protected by OS Keychain / DPAPI / Android Keystore / Secret Service.
- **4-Tier $0 Connectivity** — Tier 1 mDNS LAN P2P → Tier 2 Tailscale / WireGuard / ZeroTier mesh NICs → Tier 3 built-in `iroh 1.6` QUIC NAT/firewall traversal → Tier 4 optional self-hosted zero-knowledge offline mailbox relay (Docker / free Cloudflare Worker).
- **Native OS Fidelity** — 7 multi-representation clipboard types (Text, URL with title previews, HTML, RTF, Image, File/Folder, Color), lazy on-demand 1 MiB BLAKE3-verified remote file streaming, Standard App Window with drag-and-drop in/out, direct auto-paste, native OS OCR (Apple Vision / WinRT), 60-second delete undo, and CRDT cross-device deletes/pins/tags/edits.
- **Unlimited-Size Direct File & Folder Sharing** — SendAnywhere / LocalSend-style streaming transfer directly between any connected Circle devices over LAN, Tailscale, or Tier 3 `iroh` P2P in constant < 1 MiB RAM with live MB/s speed, ETA, auto-accept Quick Save, and streaming BLAKE3-256 verification.
- **Sparkle 2.0 Self-Update Across All Platforms** — Native `Sparkle.framework` (`SPUStandardUpdaterController`) on packaged macOS builds + unified pure Ed25519 Sparkle Appcast (`appcast.xml`) verification & update checks across Windows, Linux, Android, iOS, CLI, and Browser Extension.

---

## Background clipboard and downloads

- On macOS, Windows and Linux, closing the UniSync window leaves sync running in the menu bar or system tray. Choose **Quit UniSync** to stop it. **Start at login** is available in Settings.
- On Android, use **Share → UniSync** from another app. The optional UniSync clipboard keyboard can capture copies while it is selected as the default keyboard. On iPhone and iPad, use **Share → UniSync** to send from another app.
- In **Clipboard & Sync**, choose **Off**, **Text and links only**, or an attachment size limit. **Use on this device** saves a local rule. **Apply to all paired devices** shares the rule across your Circle. A size limit covers the combined attachments in one copied item.
- Larger files still appear in history. Use **Download** or **Keep offline** to get the file from a reachable paired device that has it.

## Quick Start

### 1. Desktop App (macOS, Windows, Linux — Tauri 2 + React 19)
```bash
cd apps/desktop
bun install
bun run build
cd ../..
cargo run -p unisync-desktop
```
- Global show/hide hotkey: `Ctrl+Shift+V` (Windows/Linux) / `Cmd+Shift+V` (macOS, customizable in Settings)
- Runs as a clean, centered **Standard App Window** with close-to-tray background sync, built-in **Send Files** tab for unlimited-size transfers, and **Sparkle** self-update checking in Settings & Tray menu.
- On Linux, X11 captures and pastes clipboard data directly. Wayland uses `wl-clipboard` and depends on compositor support for clipboard access. Install `tesseract-ocr` for Extract Text and `xdg-utils` for Open and Show in Folder. Auto-paste uses `xdotool` on X11 or `wtype` on supported Wayland compositors.

### 2. Native CLI & Headless Daemon
```bash
# Start background E2EE sync daemon
cargo run -p unisync-cli -- daemon --name "My-Workstation"

# Show status, endpoints, iroh NodeId, and connected peers
cargo run -p unisync-cli -- status

# Pair via QR URI or 6-digit PIN (works over LAN, Tailscale, or Tier 3 iroh)
cargo run -p unisync-cli -- pair show-qr
cargo run -p unisync-cli -- pair qr "unisync://pair/v1/..."
cargo run -p unisync-cli -- pair pin <host:port-or-iroh-node-id> <6-DIGIT-PIN>

# Send any-size file or folder directly to a connected Circle device
cargo run -p unisync-cli -- send "PraBookPro" ./4k-video.mkv --note "Raw export"
cargo run -p unisync-cli -- transfers

# Sparkle 2.0 self-update & Ed25519 signing tools
cargo run -p unisync-cli -- update check
cargo run -p unisync-cli -- update keygen
```

### 3. Android App (Kotlin + Jetpack Compose + Rust JNI)
Requires OpenJDK 17, Android SDK 35 + NDK 27, and `cargo-ndk`:
```bash
cargo ndk -t arm64-v8a -o apps/android/app/src/main/jniLibs build -p unisync-ffi --release
cd apps/android && ./gradlew assembleDebug
adb install -r app/build/outputs/apk/debug/app-debug.apk
```
On Android 10 and later, copy in the source app and open UniSync to capture, use the Quick Settings tile, or share directly to UniSync. You can also capture from the active UniSync Keyboard. Received images and files keep their original data and can be copied, opened, saved or shared from the clip details.

### 4. Authenticated MCP Server (AI Agent Integration)
```bash
# Stdio MCP transport (Claude Desktop / Cursor / T3 Code / Antigravity)
cargo run -p unisync-mcp -- --stdio

# Authenticated loopback Streamable HTTP (256-bit Bearer token saved 0600 in <data_dir>/mcp-token)
cargo run -p unisync-mcp -- --http 127.0.0.1:14130
```
`add_to_clipboard` defaults to `sync_to_circle: false` (local-only) unless explicitly requested.

### 5. Optional Tier 4 Zero-Knowledge Offline Relay
```bash
# Self-hosted Rust binary or Docker container
cargo run -p unisync-relay -- --bind 0.0.0.0:8787 --token "your-secret-token"
# Or deploy $0 Cloudflare Worker from crates/unisync-relay/cloudflare/
```

### 6. External Script Plugins & Browser Extension
- **Plugins:** See [plugins/json-pretty](plugins/json-pretty/manifest.json) and `crates/unisync-plugins` (explicit approval gate + automatic re-approval on version bump + 30 s timeout kill).
- **Browser Extension (MV3):** Load `apps/extension/` via `chrome://extensions` → **Load unpacked** (automatically yields capture when UniSync Desktop Native Messaging host is active).

---

## Workspace Structure

| Path | Description |
|---|---|
| `crates/unisync-sqlcipher` | Self-contained pure-C SQLCipher 4 + libtomcrypt (zero OpenSSL/Perl) |
| `crates/unisync-protocol` | Canonical CBOR wire protocol v1, HLC, CRDT mutations, QR URIs |
| `crates/unisync-core` | E2EE sync engine, RFC 9382 SPAKE2, Signed Circle, SQLCipher, BlobStore, mDNS, QUIC mTLS, `iroh 1.6` |
| `crates/unisync-platform-windows` | Event-driven Win32 clipboard listener, delayed `CF_HDROP`, `SendInput`, DPAPI, WinRT OCR |
| `crates/unisync-platform-macos` | Swift 6 bridge (`NSPasteboard`, lazy `NSPasteboardItemDataProvider`, `.nonactivatingPanel`, Apple Vision OCR, Keychain) |
| `crates/unisync-platform-linux` | Typed clipboard capture and paste for X11 and Wayland (`wl-clipboard`), XDG file actions and autostart, local Tesseract OCR |
| `crates/unisync-ffi` | JNI (Android) & C-ABI (iOS) native engine bridge |
| `crates/unisync-cli` | Native CLI + `--headless` daemon with bearer-authenticated local IPC |
| `crates/unisync-mcp` | Authenticated MCP server (stdio + loopback bearer-token Streamable HTTP) |
| `crates/unisync-plugins` | Folder-based stdin/stdout plugin host with version-pinned approval gate |
| `crates/unisync-relay` | Optional Tier 4 zero-knowledge offline mailbox relay (Rust/Docker + Cloudflare Worker) |
| `apps/desktop` | Tauri 2 + React 19 + TypeScript + Tailwind 4 desktop app |
| `apps/android` | Kotlin + Jetpack Compose Android app (16 KB page-aligned `arm64-v8a` APK) |
| `apps/ios` | SwiftUI iOS bridge targeting `unisync-ffi` C-ABI |
| `apps/extension` | Chrome / Chromium MV3 clipboard extension with Native Messaging arbitration |
| `.github/workflows/release.yml` | $0 multi-OS GitHub Actions test & release pipeline |

## Documentation

- [ARCHITECTURE.md](ARCHITECTURE.md) — Complete system design, security & protocol specification, and phased roadmap.
- [research/INDEX.md](research/INDEX.md) — Clean-room reverse-engineering research dossier that informed UniSync's design.
- [LICENSE](LICENSE) — GNU General Public License v3.0 or later.
