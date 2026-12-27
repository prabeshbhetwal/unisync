# UniSync Architecture & Protocol Specification

> **License:** GPL-3.0-or-later (100% clean-room original implementation)
> **Supported Platforms:** macOS, Windows, Linux, Android, iOS, Chromium/Firefox Extension, Web Companion
> **Cost Model:** $0 forever — zero paywalls, zero subscriptions, zero ads, zero telemetry, zero mandatory central servers.

---

## 1. Design Goals & Engineering Principles

UniSync is an open-source, end-to-end encrypted, universal clipboard, ephemeral OTP bridge, and instant file-sync system designed to combine **native OS clipboard craft** (sub-30 ms automatic bidirectional sync, 100% lossless 7-representation content fidelity, lazy on-demand large-file transfer, fast global-hotkey desktop window with direct auto-paste) with **Intent-Driven Smart Views (Smart Lenses)**, **Actionable Smart Cards (Data Detectors)**, **Ephemeral Cross-Device OTP Sync**, and **modern cryptography and cross-network reachability**:

1. **Mandatory, Always-On E2EE:** Zero cleartext transport mode. Every LAN, VPN, P2P, and relay frame is authenticated and encrypted end-to-end.
2. **Encrypted Local Persistence:** Local clipboard history and peer metadata live in a **SQLCipher 4 encrypted SQLite** database (`crates/unisync-sqlcipher`) whose master key and device identity are persisted through the pluggable `SecretVault` trait (Win32 DPAPI on Windows, Apple Keychain on macOS, and atomic `0600` private vault files for headless/mobile shells until native Keystore/Keychain vault wrappers are registered).
3. **4-Tier Unified Transport (Fast on LAN, Works Everywhere for $0):**
   - **Tier 1 — LAN P2P:** mDNS/DNS-SD (`_unisync._tcp.local.`, IPv4 + IPv6) + direct QUIC (TLS 1.3 mTLS) + multi-homed cross-subnet relay hop (`relay_seen` loop guard).
   - **Tier 2 — Mesh VPN NICs:** First-class detection and priority ranking for **Tailscale (`100.64.0.0/10`)**, **WireGuard**, and **ZeroTier** interfaces directly behind physical LAN NICs.
   - **Tier 3 — Built-in $0 Internet P2P:** **`iroh 1.6` (QUIC hole-punching + free public relay fallback)** — zero accounts, zero servers to host, seamless cellular ↔ home/office sync whenever peers are online.
   - **Tier 4 — Optional User-Self-Hosted Zero-Knowledge Offline Relay:** Users who want async delivery while a device is asleep/closed (or via `apps/web`) can point UniSync at their own free Cloudflare Worker (SQLite-backed Durable Objects) or Docker/Rust relay (`crates/unisync-relay`). The relay sees only opaque XChaCha20-Poly1305 ciphertext envelopes with per-tag monotonic sequences and short TTLs.
4. **Signed Device Circle (Pair Once, Sync With All):** Pairing a new device via **SPAKE2** (6-digit PIN or QR code, with handshake-encrypted identity exchange) or **Nearby LAN approval** introduces it to the user's cryptographically signed **Device Circle** (with instant per-device revocation + epoch key rotation).
5. **True Cross-Device State Convergence:** UniSync uses a **durable SQLite task queue** and **Hybrid Logical Clock (HLC) + CRDT tombstones** so deletes (with 60s undo), pins, tags, OCR text, edits, and ephemeral OTP consume/dismiss states converge cleanly across every device (with a user toggle for local-only deletes).
6. **Tiny Native Footprint:** One shared Rust core (`unisync-core`) compiled natively for every OS, paired with thin native OS clipboard hooks, Tauri 2 desktop UI, and a panic-safe hand-written `crates/unisync-ffi` JNI (Android) & C-ABI (iOS) bridge.

---

## 2. Repository & Workspace Layout

```text
unisync/
├── Cargo.toml                         # Rust workspace root (14 workspace members)
├── LICENSE                            # GNU GPL v3.0 or later
├── ARCHITECTURE.md                    # This specification
├── DESIGN.md                          # Visual design system & design/tokens.json
├── plugins/                           # Bundled sample external plugins (e.g. json-pretty/)
├── crates/
│   ├── unisync-sqlcipher/             # Self-contained pure-C SQLCipher 4 + libtomcrypt
│   ├── unisync-protocol/              # Wire DTOs, versioning, canonical CBOR framing, HLC, QR URIs
│   ├── unisync-core/                  # Shared engine (crypto, circle, storage, sync, transfers, iroh, mDNS, updater)
│   ├── unisync-presence/              # Peer presence assembly & single-owner data_dir lock (`instance.lock`)
│   ├── unisync-desktop-clipboard/     # Shared desktop clipboard coordination & policy logic
│   ├── unisync-platform-macos/        # Swift bridge (NSPasteboard, lazy provider, CGEvent, Keychain, Vision OCR)
│   ├── unisync-platform-windows/      # Native Win32 (WM_CLIPBOARDUPDATE, delayed CF_HDROP, SendInput, WinRT OCR)
│   ├── unisync-platform-linux/        # X11 + Wayland (`wl-clipboard`) clipboard, XDG actions/autostart, Tesseract OCR
│   ├── unisync-ffi/                   # Panic-safe Android JNI (`jni 0.21`) & iOS C-ABI (`include/unisync_ffi.h`) bridge
│   ├── unisync-cli/                   # Standalone native CLI + `unisync daemon` over bearer-authenticated loopback IPC
│   ├── unisync-mcp/                   # Authenticated local MCP server (`--stdio` + loopback Streamable HTTP)
│   ├── unisync-plugins/               # External stdin/stdout script plugin host with BLAKE3 tree-digest approval gate
│   └── unisync-relay/                 # Optional zero-knowledge offline mailbox relay (Rust/Docker + Cloudflare Worker)
├── apps/
│   ├── desktop/                       # Tauri 2 desktop app (macOS, Windows, Linux) — React 19 + TS + Tailwind 4
│   ├── android/                       # Kotlin + Jetpack Compose Android app linking `libunisync_ffi.so` via JNI
│   ├── ios/                           # SwiftUI iOS app + `UniSyncShareExtension` linking `UniSyncFFI.xcframework`
│   ├── extension/                     # Chrome / Chromium / Firefox MV3 extension with Native Messaging arbitration
│   └── web/                           # Zero-backend Web Companion syncing encrypted envelopes over Tier 4 relay
└── .github/workflows/                 # ci.yml: pull request and main CI · release.yml: tag-only signed releases
```

---

## 3. Cryptography, Identity & Signed Device Circle

### 3.1 Device Identity & Key Storage
Each installation generates two long-term keys on first boot:
- **Identity Signing Key:** `Ed25519` (`device_id = hex(BLAKE3(ed25519_pub))[0..32]`)
- **Key Agreement Key:** `X25519` (static key-exchange key, used alongside ephemeral session keys)
- **Database Master Key:** 32 random bytes sealing the local SQLCipher 4 database

**OS Secret Wrapping (`SecretVault` trait):**
- **Windows:** Win32 DPAPI (`CryptProtectData` / `CryptUnprotectData`, current-user scope) built into `PlatformSecretVault`.
- **macOS:** Apple Keychain (`KeychainSecretVault` in `crates/unisync-platform-macos`, `kSecAttrAccessibleWhenUnlockedThisDeviceOnly`).
- **Linux / Mobile / Headless:** `EngineConfig.secret_vault` supports injecting platform vaults (`libsecret`, Android Keystore, iOS Keychain); the default `PlatformSecretVault` fallback writes atomically created `0600` private files inside the app-private data directory.

### 3.2 Pairing Protocol (SPAKE2 + Encrypted Handshake)
- **Supported Flows:**
  1. **6-Digit PIN (SPAKE2 over Ed25519):** Cryptographically uniform 6-digit PIN (`000000`–`999999`) via rejection sampling. The PIN never crosses the network, and recorded traffic does not allow guessing it offline.
  2. **QR Code Pairing:** Encodes `{protocol_version, device_id, iroh_node_id, lan_addrs, spake2_ephemeral_token, expires_at}` — scans trigger the exact same SPAKE2 key exchange with a high-entropy secret. The device that answers must be the one named in the code.
  3. **Nearby LAN Pairing:** Local-network discovery with a 6-digit comparison code. Each device commits to a random value before seeing the other's, so neither can steer the code.
- **Approval on both devices:** The joining user confirms which device to join, and the other device's user approves the join, before either Circle changes. A device that belongs to a Circle with other devices leaves it only when its user agrees to that.
- **Library:** SPAKE2 comes from the `spake2` crate, which follows python-spake2. It is not the RFC 9382 ciphersuite, does not interoperate with RFC 9382 implementations, and has had no independent audit.
- **Hardened Handshake Rules:**
  - Transcript hash binds: `protocol_version || ciphersuite || session_id || nonces || both device_ids || PAKE shares || capabilities`.
  - Derives 4 domain-separated keys via `HKDF-SHA256`: `k_confirm_init`, `k_confirm_acc`, `k_handshake_aead`, `k_receipt`.
  - **Handshake Encryption:** All exchanged identity certificates, Ed25519 public keys, and Signed Circle state are encrypted under `k_handshake_aead` (`ChaCha20-Poly1305`) with the transcript hash as AAD.
  - **Brute-Force Protection:** Single attempt per PIN generation; cumulative failures trigger local lockout requiring explicit user reset.

### 3.3 Signed Device Circle (Pair Once, Sync With All)
- A user's devices form a **Circle** (`circle_id`, `epoch: u64`, `circle_secret_epoch_key: [u8; 32]`, `members: Vec<MemberCert>`, `revoked: Vec<RevocationEntry>`).
- Every membership change increments `epoch` and is signed by the authorizing member's `Ed25519` key referencing the prior epoch hash (tamper-evident hash chain).
- **Revocation:** Revoking any device increments `epoch`, rotates `circle_secret_epoch_key`, distributes the new key over mTLS to remaining trusted members, rejects stale keys on relay/pairing, and immediately drops revoked peer connections.
- **Limits of revocation:** Every member may add and revoke devices, and there is no recovery key above them. If two histories compete, a revocation at the point where they split wins, then the device that joined first. A revocation made later on the losing history is repeated only while the device that made it is still a member, so check the device list after revoking a device while others are offline. A revoked device keeps what it already received, and the relay token if it had one.
- **Spaces** organise clips between trusted devices. A device's Space list is declared by that device, so it is not an access control against another Circle member.

### 3.4 Transport & Offline Blob Encryption
- **Live P2P (LAN / Tailscale / `iroh`):** Mandatory **QUIC with TLS 1.3 mutual authentication**, pinning exact peer `Ed25519` public keys (no CA trust, no cleartext fallback).
- **Offline Mailbox Relay Blobs:** Encrypted client-side with `XChaCha20-Poly1305` using HKDF-derived per-item keys from `circle_secret_epoch_key || item_id || epoch`, addressed by a 32-byte `circle_routing_tag`. The relay cannot read content, filenames, device names, or source apps. It can see client addresses, the Circle's epoch number, and the time and size of each envelope. The tag is a hash of the Circle ID and epoch, so a former member can recognise and compute it.
- **Third-party servers:** With `iroh` enabled (the default), a device publishes its permanent device key and reachable addresses to the discovery service run by n0, and may connect through n0's relay servers. Those servers see IP addresses and timing, not content.
- **Export / Import Backups:** `.unisync-backup` archives encrypted with **Argon2id** passphrase derivation → **XChaCha20-Poly1305** authenticated payload.

---

## 4. Data Model, Multi-Representation Clipboard & Storage

### 4.1 Atomic Multi-Representation Paste Record (7 Types)
A single clipboard capture produces one `PasteRecord` containing a **primary type** plus **all available representations** (e.g., HTML + RTF + Plain Text) so pasting into any target app preserves full fidelity:

| Type ID | Name | Storage & Sync Strategy |
|---|---|---|
| `0` | `Text` | Inline UTF-8 (spilled to `BlobStore` above threshold) + FTS5 index; auto-classified code snippets |
| `1` | `Url` | Inline URL + opt-in local title preview cache (off by default, SSRF-guarded) |
| `2` | `Html` | Inline/blob HTML + companion plain-text fallback representation |
| `3` | `File` | File/directory manifest (`relative_path`, `size`, `blake3`, `mode`, `is_dir`); local files **> 32 MiB referenced in place**; remote files **lazily pulled in 1 MiB verified chunks** |
| `4` | `Image` | Lossless PNG/WebP/original bytes in encrypted blob cache + thumbnail + dimensions preserved |
| `5` | `Rtf` | Inline/blob RTF bytes + companion plain-text representation |
| `6` | `Color` | Normalized RGBA/HEX/HSL payload + visual swatch |

### 4.1.1 Intent-Driven Smart Views (Smart Lenses) & Actionable Smart Cards
While retaining 100% lossless multi-representation clipboard fidelity (`PasteType 0..=6`) under the hood, UniSync classifies every record into an intent-driven **Smart Lens** and runs local **Data Detectors** (`crates/unisync-core/src/smart.rs`):
- **Smart Lenses:** `Live Stream` (all active items), `Codes (OTP)`, `Notes & Docs` (text/HTML/RTF), `Web & Contacts` (URLs, emails, phone numbers, parcel tracking), `Dev & Design` (colors, code snippets, JSON, JWTs, UUIDs), `Media` (images), and `Files` (files/folders).
- **Actionable Smart Cards (Data Detectors):** Local, zero-network detection of OTPs, `mailto:` emails, `tel:` phones, carrier tracking numbers (UPS/FedEx/USPS/DHL), JWT headers/payloads/expiry (decoded locally without secret verification), UUIDs, JSON structure counts, colors (HEX + OKLCH + WCAG contrast), and URLs.

### 4.1.2 Ephemeral Cross-Device OTP Sync
- **Local Extraction (`crates/unisync-core/src/otp.rs`):** Extracts verification codes locally across `sms`, `email`, `notification`, `clipboard`, `imap`, and `shortcut` channels (WebOTP `@domain #code`, multi-language verification keywords, custom regex rules, sender/app allowlists & suppressions, and strong anti-false-positive guards for currencies, dates, phone numbers, order/invoice numbers, and hex colors).
- **Privacy Invariant:** Full SMS or email message bodies are **never** persisted or transmitted. Synced `PasteRecord`s carry only the verification code, structured `OtpInfo` metadata (`code`, `normalized_code`, `service_name`, `domain_hint`, `channel`, `sender_label`, `confidence`, `consumed_at_ms`), and an explicit `expires_at_ms` TTL.
- **Lifecycle & CRDT Convergence:** Cross-source deduplication merges duplicate captures (e.g. SMS + email with the same `normalized_code` within `dedup_window_secs`), background expiry sweeps purge expired items automatically, and `PasteMutation::ConsumeOtp` / `PasteMutation::DismissOtp` converge consumed/dismissed status across all Circle peers (with optional burn-after-paste).
- **Opt-In Local IMAP Bridge (`crates/unisync-core/src/otp_imap.rs`):** Connects directly over TLS (`rustls`), inspects unseen messages via `BODY.PEEK` without altering `\Seen` flags, extracts codes strictly in memory, and never persists email content.

### 4.2 SQLCipher Schema & Durable Architecture
- **PRAGMAs:** `PRAGMA key = ...`, `journal_mode = WAL`, `synchronous = NORMAL`, `foreign_keys = ON`, `busy_timeout = 10000`, `temp_store = MEMORY`.
- **Core Tables:** `paste_items`, `paste_representations`, `component_sources`, `paste_fts` (`FTS5`), `circle_state`, `peers`, `durable_tasks`, `replica_acks`, `replica_evictions`, `clipboard_download_policy`.
- **Download Policies & Keep Offline:** Receiving devices enforce **Off (history only)**, **Text and links only**, or **Size limit** rules locally or Circle-wide, while individual items can be pinned for persistent offline availability (`Keep Offline`).

---

## 5. Networking, Sync & Direct File Transfers (`unisync-protocol` v1)

- **4-Tier Endpoint Selection:** Physical LAN (`_unisync._tcp.local.`) → Mesh VPN (Tailscale/WireGuard/ZeroTier) → `iroh 1.6` P2P QUIC → Optional Tier 4 zero-knowledge offline relay (`/v1/envelopes`, `/v1/mailboxes/<tag>?after_seq=&limit=`).
- **Live Sync & Causal Catch-Up:** Immediate push over QUIC streams with origin markers to prevent echo loops; full causal catch-up on reconnect via peer vector summaries.
- **Unlimited-Size Direct File & Folder Transfers:** Streaming SendAnywhere/LocalSend-style transfers with progress, speed/ETA, accept/decline/cancel/retry, auto-accept Quick Save, and streaming BLAKE3-256 verification in constant RAM.

---

## 6. Per-Platform & Ecosystem Modules

- **Desktop (`apps/desktop`, `unisync-platform-windows`, `unisync-platform-macos`, `unisync-platform-linux`):**
  - Tauri 2 + React 19 centered **Standard App Window** with close-to-tray background sync, global hotkey (`Ctrl/Cmd+Shift+V`), direct auto-paste, drag-and-drop in/out, inline editor, 60s delete undo, OCR, Send Files tab, and Sparkle 2.0 update verification.
- **Android (`apps/android` + `crates/unisync-ffi` JNI):**
  - Kotlin + Jetpack Compose linking multi-ABI 16 KB page-aligned `libunisync_ffi.so` via panic-safe `jni 0.21` bindings (foreground sync service, Share Sheet, Quick Settings Tile, UniSync Clipboard Keyboard IME, QR/PIN/Nearby pairing, direct file transfers).
- **iOS (`apps/ios` + `crates/unisync-ffi` C-ABI):**
  - SwiftUI app + `UniSyncShareExtension` sharing App Group `group.org.unisync.shared` under an exclusive `DataDirOwnerLock`, linking `UniSyncFFI.xcframework` (`crates/unisync-ffi/include/unisync_ffi.h`) including low-memory extension runtime mode (`unisync_ffi_start_ios_with_options`).
- **Native CLI & Headless Daemon (`crates/unisync-cli`):**
  - Single-owner `unisync daemon` publishes `<data_dir>/cli-endpoint.json` (`0600` on Unix, owner-restricted ACL on Windows) and serves authenticated loopback TCP IPC (`127.0.0.1:0`, hashed constant-time bearer auth, bounded line/timeout/concurrency caps).
  - Subcommands: `daemon`, `status`, `history`, `search`, `copy`, `paste`, `pull`, `delete`, `pin`, `tag`, `otp` (`list`, `capture`, `consume`, `dismiss`), `native-host` (Chrome/Firefox 4-byte LE stdio Native Messaging bridge), `pair` (`show-pin`, `show-qr`, `pin`, `qr`, `revoke`), `backup` (`export`, `import`), `send`, `transfers`, `transfer` (`accept`, `decline`, `cancel`), `update` (`check`, `install`, `keygen`, `pubkey`, `sign`, `generate-appcast`), `android-migration` (`export`, `verify`).
- **Authenticated MCP Server (`crates/unisync-mcp`):**
  - Off by default; runs over bounded `--stdio` JSON-RPC 2.0 or loopback `--http 127.0.0.1:<port>` (`POST /mcp`) guarded by strict loopback `Host` & `Origin` checks (DNS-rebinding / CSRF protection) and an atomic `0600` 256-bit Bearer token (`<data_dir>/mcp-token`).
  - Exposes `search_clipboard`, `get_paste_item`, `list_tags`, `clipboard_stats`, and `add_to_clipboard` (`sync_to_circle` defaults to `false`; when `true`, broadcasts live via embedded `UniSyncEngine` or `OwnerIpc`).
- **External Script Plugins (`crates/unisync-plugins` & `plugins/`):**
  - Folder-based plugins (`<plugins_dir>/<id>/manifest.json`) requiring `manifest.id == folder_name`, zero symlinks, no shell/path escapes, explicit approval bound to `(version, BLAKE3 tree digest)`, sanitized environment, bounded streaming stdout/stderr, strict `http`/`https` `openUrl` validation, and 30 s process-group / Windows Job Object termination.
- **Tier 4 Offline Relay (`crates/unisync-relay`) & Web Companion (`apps/web`):**
  - Rust HTTP server (Docker non-root container + pre-body auth, per-IP rate limiting, concurrency/memory caps, per-tag monotonic sequences, optional `ALLOWED_ORIGINS` CORS) and $0 Cloudflare Worker (SQLite-backed `MailboxDurableObject`, bounded streaming body cutoff, paginated `startAfter` reads, read-only GET zero-write guard, optional `ALLOWED_ORIGINS` CORS).
- **Browser Extension (`apps/extension`):**
  - MV3 Chromium/Firefox extension with encrypted IndexedDB vault, Sparkle Appcast update checks, and Native Messaging arbitration yielding capture to UniSync Desktop when active.

## Security Model: What Is and Is Not Protected

This section states what the design protects and where it does not. Anything
listed under "Not protected" is a limit to plan around, not a bug to hide.

### Protected

- **Clip and file content in transit.** Every LAN, mesh, `iroh` and relay path carries content encrypted end-to-end. Direct QUIC connections use TLS 1.3 mutual authentication between Circle devices. Relay envelopes are encrypted with XChaCha20-Poly1305 before upload (see §3.4).
- **Content on the relay.** The relay stores opaque ciphertext. It cannot read clip content, file names, device names or source apps.
- **Local history at rest.** History lives in a SQLCipher 4 database. The key is held by the platform vault: DPAPI on Windows, the Keychain on macOS and the shared Keychain access group on iOS, and the Android Keystore on Android. Headless shells and platforms without a native store use `0600` vault files (see §3.1).
- **Local control API.** The CLI daemon's IPC and the MCP HTTP transport accept loopback connections only. MCP also checks `Host` and `Origin` and requires a 256-bit Bearer token stored with `0600` permissions.
- **Revocation.** Revoking a device rotates the Circle epoch key for future traffic and drops that device's connections (see §3.3).

### Not protected, or protected only if you configure it

- **Relays need a token to serve other machines.** The Rust relay refuses to start on an address other machines can reach unless a token is set (`--token`, or `UNISYNC_RELAY_TOKEN`). With `--allow-open` it accepts mailbox requests from anyone who can reach it. The Cloudflare Worker refuses mailbox requests without `RELAY_TOKEN` unless `ALLOW_OPEN_RELAY=true` is set. The Worker's `/healthz` and `/health` probes are always open. Set the token before the relay is reachable from the internet. Treat an unauthenticated relay as a public storage service that can be abused.
- **Relay metadata is visible even with a token.** The relay operator, and for the Worker the Cloudflare account holder, can see routing tags, envelope sizes, per-tag sequence numbers, timing and time-to-live. Tags are blind to the Circle members, but activity patterns are not hidden.
- **Delivery is not guaranteed by the relay.** An operator can drop, delay or refuse envelopes.
- **Transport fallbacks reveal network metadata.** Tier 3 `iroh` can use public relay servers for NAT traversal. Those servers see IP addresses and connection timing, not content.
- **The Rust relay does not terminate TLS.** It serves plain HTTP. Put it behind a TLS-terminating reverse proxy. The Cloudflare Worker is served over HTTPS by Cloudflare.
- **A device that is unlocked or compromised exposes its history.** Anyone with the unlocked account, or with the vault key on a headless machine, can read local history. Headless `0600` vault files are protected only by the operating system account.
- **Trusted peers see what they receive.** A Circle member that receives a clip can keep a copy. Revocation protects future traffic, not data that a revoked device already holds.
- **No third-party audit is referenced in this repository.** Do not rely on this document as evidence of an independent review.

### Operator checklist

1. Set a relay token (`--token` or `UNISYNC_RELAY_TOKEN` for Rust; `RELAY_TOKEN` for the Worker) and give the same value to each client.
2. Put the Rust relay behind HTTPS.
3. Restrict `ALLOWED_ORIGINS` to the origins that host your Web Companion.
4. Keep the relay's data directory and Cloudflare account access limited to the people who run the relay.
