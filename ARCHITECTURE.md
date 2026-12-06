# UniSync Architecture & Protocol Specification

> **License:** GPL-3.0-or-later (100% clean-room original implementation)
> **Priority Platforms:** macOS, Windows, Android (Phase 1–3) → Linux, iOS, Browser Extension (Phase 4–5)
> **Cost Model:** $0 forever — zero paywalls, zero subscriptions, zero ads, zero telemetry, zero mandatory central servers.

---

## 1. Design Goals & Engineering Principles

UniSync is an open-source, end-to-end encrypted, universal clipboard and instant file-sync system designed to combine **native OS clipboard craft** (sub-30 ms automatic bidirectional sync, 7 multi-representation content types, lazy on-demand large-file transfer, non-activating quick-picker with direct auto-paste) with **modern cryptography and cross-network reachability**:

1. **Mandatory, Always-On E2EE:** Zero cleartext transport mode. Every LAN, VPN, P2P, and relay frame is authenticated and encrypted end-to-end.
2. **Encrypted Local Persistence:** Local clipboard history and peer metadata live in a **SQLCipher-encrypted SQLite** database whose master key is sealed by the host OS secure enclave/vault (macOS Keychain, Windows DPAPI, Android Keystore, Linux Secret Service / `libsecret`).
3. **4-Tier Unified Transport (Fast on LAN, Works Everywhere for $0):**
   - **Tier 1 — LAN P2P:** mDNS/DNS-SD (`_unisync._tcp.local.`, IPv4 + IPv6) + direct QUIC (TLS 1.3 mTLS) + multi-homed cross-subnet relay hop (`relay_seen` loop guard).
   - **Tier 2 — Mesh VPN NICs:** First-class detection and priority ranking for **Tailscale (`100.64.0.0/10`)**, **WireGuard**, and **ZeroTier** interfaces directly behind physical LAN NICs.
   - **Tier 3 — Built-in $0 Internet P2P:** **`iroh` (QUIC hole-punching + free public relay fallback)** — zero accounts, zero servers to host, seamless cellular ↔ home/office sync whenever peers are online.
   - **Tier 4 — Optional User-Self-Hosted Zero-Knowledge Offline Relay:** Users who want async delivery while a device is asleep/closed can point UniSync at their own free Cloudflare Worker (+ R2/Durable Objects) or Docker relay (`crates/unisync-relay`). The relay sees only opaque AEAD ciphertext blobs with short TTLs.
4. **Signed Device Circle (Pair Once, Sync With All):** Pairing a new device via **RFC 9382 SPAKE2** (6-digit PIN or QR code, with handshake-encrypted identity exchange) with *any* existing device introduces it to the user's cryptographically signed **Device Circle** (with optional 1-click confirmation on other devices and instant per-device revocation + epoch key rotation).
5. **True Cross-Device State Convergence:** Unlike LAN-only tools that drop pending tasks on crash or leave deletes/pins local, UniSync uses a **durable SQLite task queue** and **Hybrid Logical Clock (HLC) + CRDT tombstones** so deletes, pins, tags, and edits converge cleanly across every device (with a user toggle for local-only deletes).
6. **Tiny Native Footprint:** One shared Rust core (`unisync-core`) compiled natively for every OS, paired with thin native OS clipboard hooks, Tauri 2 desktop UI, Kotlin/Compose Android (via UniFFI), and SwiftUI iOS (via UniFFI).

---

## 2. Repository & Workspace Layout

```text
unisync/
├── Cargo.toml                         # Rust workspace root
├── LICENSE                            # GNU GPL v3.0 or later
├── ARCHITECTURE.md                    # This specification
├── research/                          # Historical REA research dossier
├── crates/
│   ├── unisync-core/                  # Shared engine (crypto, circle, storage, sync, iroh, mDNS, UniFFI)
│   ├── unisync-protocol/              # Wire DTOs, versioning, canonical binary/CBOR framing
│   ├── unisync-platform-macos/        # Swift bridge (NSPasteboard, NSPanel, CGEvent, Keychain, Vision OCR)
│   ├── unisync-platform-windows/      # Native Win32 (WM_CLIPBOARDUPDATE, delayed CF_HDROP, DPAPI, WinRT OCR)
│   ├── unisync-platform-linux/        # Native X11 XFixes + Wayland ext-data-control / zwlr_data_control + libsecret
│   ├── unisync-cli/                   # Standalone native CLI + --headless daemon client over 0600 Unix socket
│   ├── unisync-mcp/                   # Authenticated local MCP server (token/socket-guarded AI agent tools)
│   ├── unisync-plugins/               # External stdin/stdout process plugin host & manifest validator
│   └── unisync-relay/                 # Optional zero-knowledge offline mailbox relay (Docker / Cloudflare Worker)
├── apps/
│   ├── desktop/                       # Tauri 2 desktop app (macOS, Windows, Linux) — React + TS + Tailwind
│   ├── android/                       # Kotlin + Jetpack Compose app wrapping unisync-core via UniFFI
│   ├── ios/                           # (Phase 5) SwiftUI app + Keyboard/Share/Widget/Shortcut extensions via UniFFI
│   └── extension/                     # (Phase 4) Chrome/Browser MV3 extension (shared React/TS components)
└── .github/workflows/                 # Automated multi-OS GitHub Releases CI ($0 distribution)
```

---

## 3. Cryptography, Identity & Signed Device Circle

### 3.1 Device Identity & Key Storage
Each installation generates two long-term keys on first boot:
- **Identity Signing Key:** `Ed25519` (`device_id = hex(BLAKE3(ed25519_pub))[0..32]`)
- **Key Agreement Key:** `X25519` (static key-exchange key, used alongside ephemeral session keys)
- **Database Master Key:** 32 random bytes sealing the local SQLCipher database

**OS Secret Wrapping (Zero Plaintext Private Keys):**
- **macOS:** Apple Keychain (`SecItemAdd`, `kSecAttrAccessibleWhenUnlockedThisDeviceOnly`)
- **Windows:** Win32 DPAPI (`CryptProtectData` / `CryptUnprotectData`, current-user scope)
- **Android:** Android Keystore hardware-backed AES-256-GCM master key wrapping key material
- **Linux:** Secret Service API (`libsecret` / KWallet) with explicit warning fallback only in headless environments without a keyring daemon

### 3.2 Pairing Protocol (RFC 9382 SPAKE2 + Encrypted Handshake)
- **Supported Flows:**
  1. **6-Digit PIN (SPAKE2-Ed25519 / Ristretto255):** Cryptographically uniform 6-digit PIN (`000000`–`999999`) via rejection sampling. PIN never leaves either device; offline brute-force is impossible.
  2. **QR Code Pairing:** Encodes `{protocol_version, device_id, iroh_node_id, lan_addrs, spake2_ephemeral_token, expires_at}` — scans trigger the exact same SPAKE2 key exchange with high-entropy 128-bit secret instead of 6 digits.
- **Hardened Handshake Rules:**
  - Transcript hash binds: `protocol_version || ciphersuite || session_id || nonces || both device_ids || PAKE shares || capabilities`.
  - Derives 4 domain-separated keys via `HKDF-SHA256`: `k_confirm_init`, `k_confirm_acc`, `k_handshake_aead`, `k_receipt`.
  - **Handshake Encryption:** Unlike CrossPaste (which derived `handshakeAead` and left it unused), UniSync **encrypts all exchanged identity certificates, Ed25519 public keys, and Signed Circle state under `k_handshake_aead` (`ChaCha20-Poly1305`)** with the transcript hash as AAD!
  - **Brute-Force Protection:** 1 attempt per PIN generation; 10 cumulative failures trigger local lockout requiring explicit user reset.

### 3.3 Signed Device Circle (Pair Once, Sync With All)
Instead of forcing $N(N-1)/2$ manual pairings across 5 devices:
- A user's devices form a **Circle** (`circle_id`, `epoch: u64`, `circle_secret_epoch_key: [u8; 32]`, `members: Vec<MemberCert>`, `revoked: Vec<RevocationEntry>`).
- Every membership change (adding a device or revoking a lost device) increments `epoch` and is signed by the authorizing member's `Ed25519` key (referencing the prior epoch hash — a tamper-evident hash chain).
- **Onboarding a new device:** Pair Android ↔ Mac via QR/PIN → Mac signs `epoch + 1` adding Android and sends the circle state + epoch key encrypted inside `k_handshake_aead`.
- **Propagating to existing devices:** Windows receives the signed `epoch + 1` from Mac, verifies Mac's trusted signature, and either auto-trusts Android or shows a 1-click **"Approve Pixel 9 added by PraBookPro?"** confirmation (configurable in Settings; auto-approve inside trusted circle by default, optional 1-click prompt toggle).
- **Revocation:** Revoking any device increments `epoch`, generates a fresh `circle_secret_epoch_key`, distributes it directly over mTLS to all remaining trusted members, and immediately drops connections from the revoked peer.

### 3.4 Transport & Offline Blob Encryption
- **Live P2P (LAN / Tailscale / `iroh`):** Mandatory **QUIC with TLS 1.3 mutual authentication**, pinning exact peer `Ed25519` public keys (no CA trust, no cleartext HTTP/WS fallback). Forward secrecy comes automatically from TLS 1.3 ephemeral ECDHE.
- **Offline Mailbox Relay Blobs:** Encrypted client-side with `XChaCha20-Poly1305` using HKDF-derived per-item keys from `circle_secret_epoch_key || item_id || epoch`, with item metadata (excluding routing `circle_hash` and `ttl`) inside the ciphertext. The relay cannot read content, filenames, device names, or source apps.
- **Export / Import Backups:** `.unisync-backup` archives encrypted with **Argon2id** passphrase derivation → **XChaCha20-Poly1305** authenticated stream (with explicit user opt-in if unencrypted export is ever requested).

---

## 4. Data Model, Multi-Representation Clipboard & Storage

### 4.1 Atomic Multi-Representation Paste Record (7 Types)
A single clipboard capture produces one `PasteRecord` containing a **primary type** plus **all available representations** (e.g., HTML + RTF + Plain Text from Word/Chrome) so pasting into any target app preserves full fidelity:

| Type ID | Name | Storage & Sync Strategy |
|---|---|---|
| `0` | `Text` | Inline UTF-8 in SQLCipher + FTS5 index; auto-classified if code snippet detected |
| `1` | `Url` | Inline URL + optional opt-in local title/favicon preview cache |
| `2` | `Html` | Inline HTML + companion plain-text fallback representation |
| `3` | `File` | File/directory manifest (`relative_path`, `size`, `blake3`, `mode`, `is_dir`); local files **> 32 MiB referenced in place**; remote files **lazily pulled in 1 MiB verified chunks only on paste/open** |
| `4` | `Image` | Raw lossless PNG/WebP/original bytes in encrypted blob cache + fast thumbnail + dimensions/DPI preserved (no HiDPI downscale) |
| `5` | `Rtf` | Inline RTF bytes + companion plain-text representation |
| `6` | `Color` | Normalized RGBA/HEX/HSL payload + visual swatch |

### 4.2 SQLCipher Schema & Durable Architecture
- **PRAGMAs:** `PRAGMA key = ...`, `journal_mode = WAL`, `synchronous = NORMAL`, `foreign_keys = ON`, `busy_timeout = 10000`.
- **Core Tables:**
  - `paste_items`: `id (UUIDv7)`, `origin_device_id`, `hlc_ts`, `primary_type`, `content_hash (BLAKE3-256)`, `source_app_id`, `source_app_name`, `size_bytes`, `is_pinned`, `is_deleted (tombstone)`, `deleted_hlc`, `updated_hlc`, `expires_at`, `meta_json`.
  - `paste_representations`: `item_id (FK CASCADE)`, `rep_type`, `mime_type`, `inline_data`, `blob_hash`, `local_ref_path`, `size_bytes`.
  - `paste_fts` (`FTS5`): Indexes plain text, URLs, filenames, OCR text, and tags with CJK-aware tokenization.
  - `tags` & `item_tags`: Synced via CRDT add/remove timestamps.
  - `circle_state` & `peers`: Signed membership log, peer Ed25519/X25519 keys, `iroh` node IDs, recently seen LAN/Tailscale endpoints (LRU-8), per-peer sync cursors.
  - `durable_tasks`: Persistent background job queue (`SYNC_PUSH`, `RELAY_UPLOAD`, `DEFERRED_DELETE`, `BLOB_GC`, `OCR_EXTRACT`, `URL_PREVIEW`) with status, retry count, `next_run_at` exponential backoff — **automatically resumed and reconciled on startup** (zero orphaned tasks or stuck tombstones).
- **Deduplication & Retention Defaults (All Configurable):**
  - Non-file identical `content_hash + primary_type` within 24 hours promotes the existing item's timestamp instead of creating a duplicate (tagged/pinned items preserved).
  - Local image capture deduplicates identical frames within ±5 seconds (prevents OS snipping-tool double-writes).
  - Media/File TTL: **7 days** default; total untagged storage cap: **2 GB** (evicts oldest untagged/unpinned items); **pinned and tagged items are never auto-evicted**.
  - Metered-network guard (Android/desktop metered Wi-Fi): metadata + small text sync immediately; images/files above configurable threshold (default 2 MiB) stay lazy until tapped/pasted.

---

## 5. Networking & Sync Protocol (`unisync-protocol` v1)

### 5.1 4-Tier Endpoint Selection & Connection Management
Each peer maintains a prioritized list of candidate transports and automatically upgrades to the lowest-latency direct path:
1. **LAN Direct (`mdns-sd` `_unisync._tcp.local.`):** Physical Ethernet/Wi-Fi interfaces (IPv4 + IPv6).
2. **Mesh VPN Direct:** Interfaces matching Tailscale (`100.64.0.0/10` / `tailscale*` / `utun` with CGNAT), WireGuard (`wg*`), or ZeroTier (`zt*`).
3. **`iroh` P2P QUIC:** Connects by peer `NodeId` with automatic STUN/hole-punching and free public relay fallback across any NAT/5G network.
4. **Optional Zero-Knowledge Offline Relay:** When a target peer is unreachable after retry timeout, the sender uploads an encrypted delta packet (`≤ 1 MiB` metadata/inline; optional chunked blob for files if enabled) to the user's configured relay endpoint.

### 5.2 Live Sync, Lazy File Streaming & Causal Catch-Up
- **Live Push:** Copying on Device A immediately streams a `PasteDelta` (metadata + inline text/HTML/RTF/URL/Color + small thumbnail) over the active QUIC bidirectional stream to all online circle peers.
- **Automatic Bidirectional Clipboard Application:** Receiving a live remote `PasteDelta` writes it directly to the local OS clipboard with UniSync's **self-write origin marker** so it never loops back!
  - For **Files/Folders**, Device B registers a **lazy clipboard offer** (`NSPasteboardItemDataProvider` on macOS; delayed `SetClipboardData(CF_HDROP, NULL)` + `WM_RENDERFORMAT` on Windows) — zero file bytes transfer until the user actually presses Paste!
  - On paste, Device B streams 1 MiB chunks via `PullBlobChunk(item_id, blob_hash, offset, len)` over the fastest available peer (LAN → Tailscale → `iroh`), verifies `BLAKE3(file) == blob_hash`, and hands the local staged file path to the target app.
- **Causal Catch-Up (Reconnect / Offline):** On reconnect, peers exchange `(peer_id -> max_seen_hlc)` vector summaries (`SyncSummary`) and stream only missing `PasteDelta`, `StateMutation` (delete/pin/tag/edit), and `CircleEpoch` records — full convergence with no 50-row cutoff gap.
- **Cross-Subnet Relay Hop:** Multi-homed peers (e.g., desktop bridged to Wi-Fi + Tailscale/hotspot) forward deltas to peers not on the originator's subnet, carrying a `relay_seen: Vec<DeviceId>` loop guard.

---

## 6. Per-Platform Implementation Blueprint

### 6.1 macOS (`crates/unisync-platform-macos` + `apps/desktop`)
- **Capture:** Swift `NSPasteboard.general.changeCount` poller (200 ms interval) with **before/after `changeCount` torn-read verification**. Reads native `public.png`/`public.tiff` bytes directly to preserve 144 DPI HiDPI screenshots.
- **Privacy & Loop Prevention:** Checks `com.unisync.origin` self-write marker; skips `org.nspasteboard.ConcealedType`, `TransientType`, `AutoGeneratedType`, `com.agilebits.onepassword`, and user-blocked apps; handles `com.apple.is-remote-clipboard` (Apple Universal Clipboard) by skipping other Apple peers to prevent ping-pong loops.
- **Lazy File Paste:** `NSPasteboardItemDataProvider` registers `.fileURL` promises and fetches remote chunks on demand when the destination app requests the paste.
- **Non-Activating Quick-Picker & Auto-Paste:** `NSPanel` with `.nonactivatingPanel` so summoning/clicking the popover never steals focus from the target app; `CGEventFlags`-only `Cmd+V` synthesis (`CGEventSource(.combinedSessionState)`) for clean auto-paste (requires Accessibility permission).
- **Native OCR & Vault:** Apple **Vision (`VNRecognizeTextRequest`)** on demand; **Keychain** for master/identity keys; LaunchAgent for login autostart.

### 6.2 Windows (`crates/unisync-platform-windows` + `apps/desktop`)
- **Capture:** Zero-polling, pure event-driven hidden parentless `STATIC` HWND calling `AddClipboardFormatListener` (`WM_CLIPBOARDUPDATE`), `GetClipboardSequenceNumber()` check, 100 ms quiet / 500 ms burst coalescing, and exponential `OpenClipboard` contention retry (20 ms → 1,000 ms budget).
- **Privacy & Loop Prevention:** Registers custom `UniSyncOrigin` clipboard format; honors `ExcludeClipboardContentFromMonitorProcessing`, `Clipboard Viewer Ignore`, and `CanIncludeInClipboardHistory == 0`; resolves source app via `GetClipboardOwner` → `GetForegroundWindow` + process icon extraction.
- **Lazy File Paste:** Registers `SetClipboardData(CF_HDROP, NULL)` (delayed rendering); on `WM_RENDERFORMAT`, streams remote chunks, verifies BLAKE3, builds movable `GlobalAlloc` `DROPFILES` UTF-16LE list, and fulfills the paste.
- **Non-Activating Quick-Picker & Auto-Paste:** `WS_EX_NOACTIVATE` floating window + Win32 `SendInput` `Ctrl+V` synthesis; **DPAPI** for secret wrapping; **WinRT `Windows.Media.Ocr`** for on-demand OCR; HKCU `Run` for login autostart.

### 6.3 Android (`apps/android` — Kotlin + Jetpack Compose + UniFFI)
- **Shared Core via UniFFI:** `unisync-core` compiles to `arm64-v8a` / `armeabi-v7a` / `x86_64` `.so` libraries with zero-boilerplate Kotlin bindings.
- **Incoming Sync (100% Automatic & Silent):** Persistent low-priority Foreground Service receives live remote deltas and writes directly to Android `ClipboardManager` (marking `ClipDescription` / internal hash to prevent echo).
- **4-Layer Outgoing Capture (All Bundled in One Direct GitHub APK):**
  1. **Standard Always-Available:** Android Share Sheet ingress + Quick Settings Tile ("Sync Clipboard Now") + foreground capture on app open.
  2. **Built-in UniSync Clipboard Keyboard (IME):** Custom `InputMethodService` giving one-tap access to full cross-device clipboard history, search, tags, and instant capture inside any app.
  3. **`AccessibilityService` Capture:** Detects copy events and captures immediately without switching apps (zero external tools required).
  4. **Opt-In Shizuku / One-Time ADB Power Mode:** Optional Settings toggle leveraging Shizuku (`IClipboard`) or `adb` (`READ_LOGS` / `SYSTEM_ALERT_WINDOW` / `appops`) for **100% silent background Android-to-Desktop capture** with zero accessibility overhead.
- **Mobile Polish:** Camera QR scanner + 6-digit SPAKE2 PIN pairing, Android Keystore key wrapping, ML Kit on-demand OCR, metered-cellular download guard, `EXTRA_IS_SENSITIVE` password-manager filtering.

### 6.4 Desktop UX Specification (`apps/desktop`)
- **Silent Mode First:** Runs quietly in Menu Bar / System Tray; copy on any device → immediately paste on any other device.
- **Global Hotkey (`Cmd+Shift+V` / `Ctrl+Shift+V`, customizable):**
  - **Default Layout:** **Compact vertical popover** anchored near the cursor or tray (Raycast/Maccy style) with instant keyboard navigation (`↑/↓`, `Enter` to auto-paste, `Shift+Enter` to paste as plain text, `Space` quick preview, `Cmd/Ctrl+1..9` instant slot paste).
  - **Settings Layout Toggle:** Switch anytime to **CrossPaste's full-width horizontal bottom floating strip** on the active display.
- **Productivity Features:** Multi-select sequential paste, drag-and-drop OUT into other apps, inline Text/HTML editor, automatic code-snippet classification & syntax highlighting, tags/pins, cut-with-60s undo, opt-in URL previews/favicons, source-app attribution & per-app blocklist, and live peer transport indicator (`LAN` / `Tailscale` / `P2P` / `Relay`).

### 6.5 Ecosystem Modules (Phases 4–5)
- **Native CLI (`crates/unisync-cli`):** Standalone binary talking over a per-user `0600` Unix domain socket (macOS/Linux/Windows `AF_UNIX`) to the running app or `--headless` daemon (`status`, `history`, `search`, `copy`, `paste`, `devices`, `pair`, `tags`, `export`, `import`, `watch`).
- **Authenticated MCP Server (`crates/unisync-mcp`):** Off by default; when enabled, requires a per-user bearer token (stored `0600`) or Unix-socket transport—never unauthenticated localhost HTTP. Exposes `search_clipboard`, `get_item`, `list_tags`, `add_to_clipboard` (marked unsynced by default unless requested), and `clipboard_stats`.
- **External Script Plugins (`crates/unisync-plugins`):** Folder-based `manifest.json` plugins receiving item JSON on `stdin` and emitting transformed output on `stdout` (`replaceClipboard`, `newPaste`, `notification`, `openUrl`) with explicit enable confirmation, version-change re-confirm, 30 s timeout, and process-tree cleanup.
- **Browser Extension (`apps/extension`):** MV3 Chrome/Chromium extension sharing React/TS components for Chromebook or desktop-less environments, automatically pausing via Native Messaging when the desktop app is active.
- **Linux (`crates/unisync-platform-linux`) & iOS (`apps/ios`):** Phase 5 adds native Wayland/X11 capture and SwiftUI iOS with Keyboard Extension, Share Sheet, Home/Lock Widgets, and Siri Shortcuts over `unisync-core` XCFramework.

---

## 7. Phased Execution Roadmap

| Phase | Scope & Deliverables | Verification Gate |
|---|---|---|
| **Phase 0** | Spec (`ARCHITECTURE.md`), `GPL-3.0` `LICENSE`, toolchain provisioning on **PrabeshPC** (Rust + MSVC) & **PraBookPro** (Rust + Xcode + Android SDK). | Both machines compile `cargo test` cleanly. |
| **Phase 1** | Cargo workspace + `unisync-protocol` + `unisync-core` (identity, SPAKE2 pairing, Signed Device Circle, SQLCipher + FTS5 + durable queue + CRDT sync, mDNS + Tailscale NIC ranking + `iroh` QUIC mTLS, lazy 1 MiB chunked file pull, encrypted export/import). | Automated multi-peer E2E test suite passes on both Windows & macOS. |
| **Phase 2** | `unisync-platform-windows`, `unisync-platform-macos`, and `apps/desktop` (Tauri 2 UI: compact vertical popover default + horizontal bottom strip toggle, tray, pairing UI, 7-type multi-rep clipboard, lazy file paste, auto-paste, privacy filters). | **Live bidirectional Mac ↔ Windows sync verified between PraBookPro and PrabeshPC** (text, HTML, RTF, images, and lazy large files). |
| **Phase 3** | UniFFI bindings + `apps/android` (Kotlin + Jetpack Compose, incoming foreground service, Share Sheet, Quick Tile, Clipboard Keyboard IME, `AccessibilityService`, opt-in Shizuku/ADB mode, QR/PIN pairing). | Signed sideloadable APK built & verified syncing with Mac & Windows. |
| **Phase 4** | `unisync-relay` (Cloudflare Worker / Docker zero-knowledge offline mailbox), Native OS OCR (Vision/WinRT/ML Kit), drag-drop out, inline editor, URL previews, `unisync-cli` + `--headless`, authenticated `unisync-mcp`, `unisync-plugins`, `apps/extension`. | End-to-end tests across offline relay, CLI, MCP, OCR, and plugins. |
| **Phase 5** | `unisync-platform-linux` (X11/Wayland + `libsecret`), `apps/ios` (SwiftUI + extensions via UniFFI), and GitHub Actions multi-OS release CI (`DMG`, `EXE/ZIP`, `AppImage/deb`, `APK`). | Tagged v1.0.0 multi-platform GitHub Release built at $0 cost. |
