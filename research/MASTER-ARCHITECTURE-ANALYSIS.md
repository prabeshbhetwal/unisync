# Master Reverse-Engineering & Architecture Dossier: CrossPaste vs. Syncra

**Date:** 6 December 2026 (Sydney)  
**Methodology:** Static source inspection + **REA (`rea-agents@6.4.0`)** shipped-artifact forensics (Mach-O, ELF, PE32+, MSIX/PKCX, DMG, ASAR, JavaScript AST, Hopper Disassembler on macOS, Ghidra 12.1.4 on Windows x64) across **two machines** (macOS arm64 + **PrabeshPC** Windows x64) and **12 parallel multi-model agent runs**.  
**Safety boundary:** Zero binaries, installers, MSIX packages, or bundled runtimes were executed or installed. Zero Firebase writes or authenticated probes were sent. Every finding below distinguishes **source-verified behavior**, **shipped-binary REA evidence**, **inferences**, and **open unknowns**.

---

## Executive Summary

| Dimension | CrossPaste (`v2.3.2.2845`) | Syncra (`v1.0.67` desktop / `v1.0.38` web / `v1.6.2` mobile) |
|---|---|---|
| **Vendor / Repo** | Shenzhen Compile Future Technology Co., Ltd · AGPL-3.0 open-source [CrossPaste/crosspaste-desktop](https://github.com/CrossPaste/crosspaste-desktop) (`main` `56488e62`, tag `2.3.2.2845` `cefea27e`) | Nomad Devs LLC (`support@nomaddevs.net`) · Closed-source private repo (`github.com/prabhaskumra/starlight`, codename `starlight`) |
| **Core Stack** | Kotlin 2.4.21 + Compose Multiplatform 1.13.0 + JetBrains Runtime 25.0.4.1 + Koin 4.2.2 + SQLDelight 2.4.1 (SQLite) + Ktor CIO 3.6.2 + Okio 3.18.2 + Hydraulic Conveyor 2.0 + Kotlin/Native CLI | Electron 39.8.10 (Chromium 142.0.7444.265 / Node 22.22.1) + local Express 5.2.1 (`localhost:49157`) serving Angular 21.2.16 + AngularFire 20.0.1 + Firebase JS SDK 11.10.0 |
| **Sync Topology** | **Pure LAN peer-to-peer mesh** (JmDNS DNS-SD `_crosspasteService._tcp.local.`, Ktor HTTP + WebSocket on port `13129`, cross-subnet relay hop via `X-Relay-Seen`) | **Pure cloud hub-and-spoke** via Firebase project `starlight-d1ce7` (Firestore `onSnapshot` listeners + Firebase Storage `starlight-d1ce7.firebasestorage.app`) |
| **True Universal Clipboard?** | **Yes (automatic bidirectional).** Copying on Device A immediately writes to paired Device B's OS clipboard (with lazy remote file provisioning via `NSPasteboardItemDataProvider` / `CF_HDROP` delayed rendering) | **No (asymmetric manual pull on desktop).** Desktop polls plain text every 500 ms and pushes to Firestore, but **never auto-writes incoming remote items to the OS clipboard** — user must click/copy from history, tray, or quick picker (`Ctrl+Alt+V`) |
| **Clipboard Capture** | **macOS:** 280 ms `NSPasteboard.changeCount` poll via Swift bridge · **Windows:** event-driven hidden `STATIC` HWND `AddClipboardFormatListener` (`WM_CLIPBOARDUPDATE`) · **Linux:** X11 XFixes / Wayland `ext-data-control` & `zwlr_data_control_v1` | **All desktop OSes:** 500 ms `setInterval` calling Electron `clipboard.readText()` (**plain text only**). Bundled `clipboard-event`, `clipboardy`, `applescript`, and `electron-store` are **dead/unused code** |
| **Supported Types** | **7 stored types** (often multi-representation in one record): Text (0), URL/Link (1), HTML (2), File/Dir (3), Image (4), RTF (5), Color (6) | **Auto-captured:** Plain text only. **Manual upload/drop/paste in UI:** Text, images (compressed client-side), files |
| **Actual Encryption Reality (Audit Surprise!)** | **No `libsignal` at runtime** (org fork unused). **No TLS anywhere** (cleartext Ktor CIO HTTP/WS on `0.0.0.0:13129`). **`enableEncryptSync = false` by default** (cleartext LAN!). When enabled (`secure: 1`), uses raw static ECDH P-256 shared secret directly as **AES-256-CBC** key without HKDF/AEAD/MAC/forward secrecy. **Pairing v3 IS strong:** RFC 9382 SPAKE2-P256 over bundled OpenSSL 3.6.3 `libcrypto`. | **ZERO client-side or E2EE encryption anywhere** (all 22 web chunks & desktop bundles have zero `crypto.subtle` / cipher calls). Text stored **plaintext UTF-8** in Firestore; images/files uploaded **unencrypted** to Firebase Storage. `"secure_encryption"` exists solely as a dead UI/config string in the Premium feature list. |
| **Local Storage At Rest** | **Unencrypted SQLite** (`PasteDatabase`, `SecureDatabase`, FTS index) + plaintext blob cache (`images/`, `files/`). Own private key protected by macOS Keychain / Windows DPAPI / **plaintext file (chmod 600) on Linux**. | Chromium profile under `%APPDATA%\syncra` / `~/Library/Application Support/syncra`: Firebase Auth refresh token & Firestore IndexedDB cache unencrypted (Electron `CookieEncryption` fuse disabled). |
| **Extensibility / Automation** | Kotlin/Native CLI over 0600 Unix domain socket (`crosspaste`), built-in **MCP server** (`127.0.0.1:13130`, unauthenticated, off by default), **external child-process plugins** (unsandboxed), **MV3 Chrome Extension** (standalone local manager + native messaging pause handoff), on-demand **Tesseract 5.5.1 OCR**. | None (no CLI, no MCP, no plugins, no browser extension, no OCR). Web app (`app.syncraapp.com`) is the exact same Angular bundle (`v1.0.38`) minus Electron IPC. |
| **Packaging & Code Signing** | **macOS:** Developer ID `MX2TGWG4UK`, Hardened Runtime, unsandboxed, notarized, Sparkle Ed25519 + binary `.delta` updates. **Windows:** Conveyor self-signed `crosspaste.crt` (`CN=85A51CE1-...`) for Direct MSIX/bootstrapper/Portable ZIP + Store MSIX; all 3 first-party JARs **byte-identical across all 5 OS/arch targets**. | **macOS:** Developer ID `Nomad Devs LLC (L92XY9AC2H)`, notarized, **all 8 Electron fuses unhardened (`10110001`)** + `allow-dyld-environment-variables`. **Windows:** NSIS installer validly signed via Microsoft Artifact Signing, **but 6 NSIS plugin DLLs + 6 runtime DLLs (`ffmpeg.dll`, etc.) are unsigned** → triggers Windows Smart App Control blocks. |
| **Monetization & Telemetry** | **100% Free, AGPL-3.0, zero analytics, zero crash reporting, zero paywalls.** Only 5 outbound internet paths (update check, `meta.json`, URL favicons/previews, on-demand Tesseract `tessdata`, opt-in Google Translate plugin). | **Freemium SaaS** (`$2.99/mo` or `$19.99/yr` shown in UI; contradictory `$4.99/$49.99` in fallback config). Mobile-only IAP (`entitlements/{uid}`). GA4 (`G-YN4W0N9VM9` app, `G-CRVHTSYW7V` site) + Google Ads (`AW-18229910207`). |

---

## PART I — CROSSPASTE DESKTOP (`v2.3.2.2845`): COMPLETE WORKING MECHANISM

> Full granular file-and-line reports: [01 Architecture/DB](crosspaste/01-architecture-di-lifecycle-storage.md) · [02 Clipboard/OCR/Paste](crosspaste/02-clipboard-capture-types-paste-plugins.md) · [03 Networking/Sync](crosspaste/03-networking-discovery-sync-protocol.md) · [04 Crypto/Security](crosspaste/04-cryptography-security-libsignal-e2ee.md) · [05 CLI/MCP/Chrome/Blogs](crosspaste/05-cli-mcp-chrome-extension-ecosystem.md) · [06 macOS/Linux Binaries REA](crosspaste/06-macos-linux-shipped-binaries-rea.md) · [07 Windows Binaries REA](crosspaste/07-windows-shipped-binaries-rea-prabeshpc.md) · [08 Windows Source Deep Dive](crosspaste/08-windows-source-build-deep-dive-prabeshpc.md)

### 1. Multi-Module Architecture, Startup Lifecycle & Koin DI

```mermaid
flowchart TD
    subgraph Repo["CrossPaste/crosspaste-desktop (7 Gradle Modules)"]
        CORE[":core (KMP: commonMain, desktopMain, jsMain, nativeAppMain)<br/>SPAKE2 v3, OpenSSL JNA, Sync DTOs, Crypto"]
        SHARED[":shared (commonMain, desktopMain, nativeMain)<br/>PasteData models, Platform utils, Config"]
        APP[":app (Compose Multiplatform + Ktor CIO + SQLDelight + Swift/JNA/Tesseract)<br/>Main Desktop App + Headless Daemon + MCP Server"]
        CLI[":cli (Kotlin/Native: macos/linux/mingw)<br/>Standalone Native Binary crosspaste-cli"]
        WEB[":web (Vite + React + TS + :core JS)<br/>MV3 Chrome Extension"]
        E2E[":e2e (HeadlessPeer + 13 Protocol Scenarios)<br/>Integration Test Harness"]
        SUI[":shared-ui (Empty placeholder)"]
    end
    APP --> SHARED --> CORE
    WEB --> CORE
    E2E --> APP
    CLI -. "HTTP over 0600 Unix Socket<br/>(cli-endpoint.json)" .-> APP
```

- **Build & Runtime Stack:** Kotlin `2.4.21`, Compose Multiplatform `1.13.0`, JetBrains Runtime (JBR) `25.0.4.1+1-b635.79`, Koin `4.2.2` (9 lazy DI modules in `CrossPasteModule.kt`), SQLDelight `2.4.1` over `sqlite-jdbc 3.53.4.0` + HikariCP, Ktor CIO `3.6.2`, Okio `3.18.2`, JmDNS `3.6.5`, JNA `5.19.1`, JNativeHook, JavaCPP `1.5.12` + Tesseract `5.5.1` + Leptonica `1.85.0`, Skiko, Nucleus Tray `3.0.2` / Dark Mode, packaged with Hydraulic Conveyor `2.0`.
- **Shipped-vs-Source Parity (REA-verified across 5 OS/arch archives):** The three first-party JARs (`app-desktop-2.3.2.jar` `181d2f60...`, `core-desktop-2.3.2.jar` `3568a99d...`, `shared-desktop-2.3.2.jar` `a3c39e03...`) are **100% byte-identical** across Windows x64, macOS arm64, macOS amd64, Linux amd64, and Linux aarch64. Across **3,776 classes**, 3,477 match tagged source filenames directly and 299 are Kotlin inline/generated/Compose/SQLDelight classes. Zero hidden closed-source JARs, zero `Java_com_crosspaste_*` JNI exports in first-party JARs.
- **Startup Sequence (`CrossPaste.startApplication()`):**
  1. Single-instance `app.lock` file check (doubles as first-launch marker; forwards CLI/protocol args to running instance if already locked).
  2. Initializes Koin lazy DI graph (`appModule`, `sqlDelightModule`, `networkModule`, `securityModule`, `pasteTypePluginModule`, `pasteComponentModule`, `uiModule`, `viewModelModule`, plus platform module).
  3. Starts local services in strict order: database migrations (schema v8) → secure store / keypair bootstrap → pasteboard monitor → Ktor LAN server (`0.0.0.0:13129`) → JmDNS advertiser/browser → local Unix-socket CLI server (`cli-endpoint.json`) → optional MCP server (`127.0.0.1:13130`, disabled by default) → tray & Compose windows (skipped in `--headless` daemon mode).
  4. **Graceful Shutdown:** Stops services concurrently with a **5 s timeout**, drains clipboard consumption up to 3 s, and closes SQLite last.

### 2. Database Schema, Blob Storage, Deduplication & Task Queue

- **SQLite / SQLDelight (Schema v8, NO SQLCipher):**
  - 10 core tables + 1 FTS virtual table + 3 triggers + 9 indexes across `PasteDatabase.sq`, `PasteTaskDatabase.sq`, `SecureDatabase.sq`, `SyncRuntimeInfoDatabase.sq`.
  - PRAGMAs: `journal_mode=WAL`, `synchronous=NORMAL`, `busy_timeout=10000`, `IMMEDIATE` transactions. **Foreign keys are declared in schema but never enforced (`PRAGMA foreign_keys=ON` is absent).**
  - **"SecureDatabase" misnomer:** It is a plain, unencrypted SQLite database storing peers' ECDH public keys and trust metadata in plaintext.
- **Content-Addressed Hashing & Blob Layout:**
  - Every item is hashed via **MurmurHash3 x64-128** (`CrossPaste/kotlinx-murmurhash`, fixed seed `13043025`, hex-encoded).
  - Text, URLs, HTML, RTF, and Color payloads are stored **inline as JSON** inside SQLite (`PasteDatabase`).
  - Images and Files are stored on disk under `{images|files}/<deviceId>/<date>/<pasteId>/`.
  - **Large-file rule (> 32 MB):** Local files larger than **32 MiB** are **referenced in place** instead of copied into CrossPaste's storage directory.
- **Deduplication & Garbage Collection:**
  - Re-copying identical content within **24 hours** deletes the older duplicate and promotes the new timestamp.
  - Duplicate local images captured within **±5 seconds** are discarded.
  - Cleanup job runs every **5 minutes**: **only images and files expire by age** (default **7 days**); text/HTML/RTF/links/colors are evicted **only** when total storage crosses the **2,048 MB / 20% disk cap**. Tagged/labeled items are **never auto-deleted**; there is no hard item-count ceiling.
- **Background Task Queue (`PasteTaskDatabase` — Critical Persistence Bug):**
  - Tasks (OCR, thumbnails, sync push/pull, deferred deletes including the 60 s "cut" undo timer) are written to `PasteTaskDatabase` **but executed from an in-memory queue** (max 10 concurrent workers, no priority, no exponential backoff).
  - **Bug:** On restart or crash, **unfinished task rows are NEVER resumed or cleaned up**. If CrossPaste exits before a deferred delete task executes, the "deleted" item's DB row and disk files survive permanently!
- **Export / Import Backup Format (`PasteExportService` / `PasteImportService`):**
  - Creates an **unencrypted plaintext ZIP** named `crosspaste-export-<epochMs>.data` containing:
    - `paste.data`: newline-delimited `Base64(pasteData.toStoredJson())`
    - `<count>.count`: zero-byte marker file
    - `<appInstanceId>/<index>/<filename>`: raw binary files streamed from storage (records exceeding `maxFileSize` or having missing/duplicate filenames are skipped atomically).
  - Import validates paths (`validateImportPaths`), recreates DB rows, re-indexes FTS, moves blobs, and triggers `markDeletePasteData` on per-item failure to avoid orphaned files.

### 3. Per-OS Clipboard Capture, Multi-Type Plugins, Echo Prevention, Auto-Paste & OCR

```mermaid
flowchart LR
    subgraph Capture["OS Capture Layer"]
        MAC["macOS: 280 ms poll<br/>MacosApi.swift NSPasteboard.changeCount"]
        WIN["Windows: Event-driven<br/>Hidden STATIC HWND + AddClipboardFormatListener<br/>(WM_CLIPBOARDUPDATE)"]
        LIN["Linux: Event-driven<br/>X11 XFixes / Wayland ext-data-control &<br/>zwlr_data_control_v1"]
    end
    subgraph Pipeline["ClipboardEventPipeline"]
        COAL["Coalesce burst (100ms→500ms, max 4 restarts)<br/>Verify sequence unchanged before/after read"]
        GUARD["Loop & Privacy Guards<br/>com.crosspaste marker · Concealed/Transient types<br/>Password-manager & Universal Clipboard hints"]
        PLUG["7 PasteType Plugins<br/>0:Text · 1:URL · 2:HTML · 3:File · 4:Image · 5:RTF · 6:Color"]
        DB["SQLite PasteDatabase + MurmurHash3 Dedup + Blob Store"]
    end
    MAC & WIN & LIN --> COAL --> GUARD --> PLUG --> DB
```

- **macOS Capture (`MacosApi.swift` — all 37 `@_cdecl` exports verified via Hopper `ev_f8d4c408...`):**
  - Polls `NSPasteboard.general.changeCount` every **280 ms** (no push API exists on macOS).
  - Double-checks `changeCount` **before and after** reading types (`getPasteboardTypes`) and raw bytes (`getPasteboardData`) to reject torn mid-copy reads.
  - Resolves source app via `org.nspasteboard.source` first, falling back to `NSWorkspace.shared.frontmostApplication`, and renders 256 px PNG app icons via `NSWorkspace.shared.icon`.
  - **Lazy remote file paste (`writeFilesToPasteboard`):** Registers a Swift `NSPasteboardItemDataProvider` for `.fileURL` AND eagerly writes an empty `com.crosspaste` marker type. Remote file bytes are **NOT downloaded over LAN until the target app actually pastes and requests `.fileURL`**!
  - **Direct file paste (`writeFilePathsToPasteboard`):** Writes `NSPasteboardItem` directly via Swift to bypass OpenJDK/JBR `CClipboard`'s legacy empty-item bug.
  - **Non-activating floating panel (`makeWindowNonActivating`):** Mutates `NSPanel.styleMask` with `.nonactivatingPanel` AND invokes Apple's **private selector `_setPreventsActivation:`** via `NSSelectorFromString` + `unsafeBitCast` (required on macOS 27 so clicking the panel doesn't steal focus before Cmd+V!).
  - **Visual effects (`applyAcrylicBackground`):** Uses **macOS 26+ Liquid Glass** (`NSGlassEffectContainerView` + `NSGlassEffectView`) on Apple Silicon, falling back to `NSVisualEffectView` (`Material(rawValue: 26)` / `.hudWindow`).
- **Windows Capture (`WindowsPasteboardService.kt` + JNA + JBR AWT):**
  - **Pure event-driven (zero polling fallback):** Creates a zero-size parentless `STATIC` HWND, subclasses `GWL_WNDPROC` via `SetWindowLongPtr` (x64), calls `AddClipboardFormatListener`, and pumps via `MsgWaitForMultipleObjects(INFINITE, QS_ALLINPUT)` + `PeekMessage`/`TranslateMessage`/`DispatchMessage`.
  - Handles `WM_CLIPBOARDUPDATE (0x031D)`, checks `GetClipboardSequenceNumber()`, coalesces bursts (100 ms quiet → 500 ms on burst, up to 4 restarts, 8-slot drop-oldest queue), and retries `OpenClipboard` contention from 20 ms up to 1,000 ms budget.
  - **Delayed file rendering:** Registers a custom CrossPaste marker format, calls `SetClipboardData(CF_HDROP, NULL)` (delayed rendering!), and on `WM_RENDERFORMAT` pulls remote files, allocates movable `GlobalAlloc` `DROPFILES` + UTF-16LE paths, and fulfills `SetClipboardData`.
  - **PE Verification (PrabeshPC W1):** No custom CrossPaste Windows clipboard DLL ships — Win32 clipboard APIs are delay-imported by `awt.dll` and dynamically resolved via JNA (`jnidispatch.dll`).
- **Linux Capture (`LinuxPasteboardService.kt`):**
  - X11 uses `XFixesSelectSelectionInput` + `_NET_ACTIVE_WINDOW` (`WM_CLASS`); Wayland uses native `ext-data-control` / `zwlr_data_control_v1` protocols where the compositor exposes them.
- **Privacy & Loop Prevention:**
  - Filters macOS `org.nspasteboard.ConcealedType`, `org.nspasteboard.TransientType`, `org.nspasteboard.AutoGeneratedType`, Apple Universal Clipboard hints, Windows `ExcludeClipboardContentFromMonitorProcessing` / `CanIncludeInClipboardHistory`, and configurable source-app exclusion lists.
  - Echo prevention combines: (1) explicit `com.crosspaste` clipboard marker / Java flavor, (2) saved `changeCount` / sequence number tracking, (3) MurmurHash3 history deduplication, and (4) `X-Relay-Seen` loop prevention across multi-hop LAN relays.
  - **Bug caught (M2):** The UI copy button for MCP configuration bypasses CrossPaste's self-write marker guard and gets captured as an ordinary clipboard item.
- **7 Multi-Representation Paste Types:**
  - Wire IDs (`PasteType.kt`): `0=Text`, `1=Link/URL`, `2=HTML`, `3=File`, `4=Image`, `5=RTF`, `6=Color`. (Note: `doc/en/Concepts.md` mistakenly prints preview priorities as if they were wire IDs.)
  - A **single clipboard history record can store multiple representations simultaneously** (e.g., HTML + RTF + Plain Text from Word/Chrome) so pasting into different target apps preserves full fidelity.
- **Auto-Paste Simulation & Global Hotkeys:**
  - **macOS (`MacosApi.swift:782`):** `simulatePasteCommand` injects modifiers **only as `CGEventFlags`** (never synthetic Command down/up events, avoiding corrupting a physically held Command key) using `CGEventSource(.combinedSessionState)` with local-event suppression during the shortcut burst; requires Accessibility (`AXIsProcessTrustedWithOptions`).
  - **Windows:** Uses `JNativeHook.dll` (`SetWindowsHookExA` + `SendInput`) and JNA `SendInput`; does **not** use `RegisterHotKey`.
  - **Multi-select sequential paste:** Search multi-select pastes selected items at **1-second intervals**.
- **Built-in OCR Engine:**
  - Uses **Tesseract `5.5.1` + Leptonica `1.85.0` via JavaCPP `1.5.12`** (shipped on macOS, Windows, and Linux; **no** Apple Vision, **no** WinRT `Windows.Media.Ocr`, **no** PaddleOCR/ONNX).
  - Runs **on demand** (not automatically on every image), downloads `.traineddata` language models from `https://github.com/tesseract-ocr/tessdata/raw/main/` on first use, and saves extracted text as a searchable record.

### 4. LAN Discovery, Wire Protocol, Pairing v3 & Sync Engine

```mermaid
sequenceDiagram
    participant A as Device A (Initiator)
    participant LAN as mDNS 224.0.0.251:5353
    participant B as Device B (Acceptor, :13129)

    B->>LAN: Advertise _crosspasteService._tcp.local.<br/>TXT 0,1,... = Base64(JSON SyncInfo) sliced @128 chars
    A->>LAN: Discover via JmDNS 3.6.5 (IPv4 only, NIC ranked LAN>unknown>tun/utun>cellular)
    Note over A,B: Pairing v3 (RFC 9382 SPAKE2-P256, 6-digit PIN, OpenSSL 3.6.3)
    A->>B: POST /sync/pairing/v3/intent (ephemeral X, identity pubkey)
    B-->>A: Y + transcript HMAC proof + ECDSA identity signature
    A->>B: POST /sync/pairing/v3/proof (client HMAC proof + ECDSA sig)
    A->>B: POST /sync/pairing/v3/commit (persist peer P-256 pubkey in SecureDatabase)
    Note over A,B: Runtime Sync (Cleartext Ktor CIO HTTP + /ws/sync)
    A->>B: WS /ws/sync (HKDF-HMAC mutual auth + strict seq numbers, 1 MiB frames, 30s ping)
    A->>B: Push PasteData JSON metadata only (optional secure:1 = AES-256-CBC on raw ECDH)
    Note over B: User pastes synced file later (lazy pull!)
    B->>A: POST /pull/file (1 MiB chunks, optional X-Relay-Seen cross-subnet hop)
```

- **LAN Discovery:** JmDNS `3.6.5` DNS-SD service `_crosspasteService._tcp.local.`, instance name `crosspaste@{appInstanceId}@{ip_with_underscores}`. TXT keys `0`, `1`, … hold 128-char slices of `Base64(JSON SyncInfo)`. **IPv4 only** (no IPv6 advertisement). Default TCP port **`13129`** (persisted ephemeral fallback if busy). NIC ranking: LAN → unknown → virtual (`tun`/`utun`/`tap`, supporting Tailscale/WireGuard) → cellular. Network/sleep/wake transitions trigger `NWPathMonitor` (macOS), Windows IP Helper (`NotifyIpInterfaceChange` / `NotifyUnicastIpAddressChange`), or Linux `rtnetlink`, debounced 500 ms to rebuild JmDNS.
- **Sync Protocol Versioning:** Requires exact `SyncApi.VERSION = 3`; mismatched peers stay `INCOMPATIBLE`.
- **Three Pairing Flows:**
  1. **v3 SPAKE2-P256 PIN (`/sync/pairing/v3/{intent,proof,commit,cancel}`):** RFC 9382 SPAKE2 over P-256 using uniform 6-digit PIN, transcript-bound HMAC confirmations + ECDSA identity signatures, **1 attempt per PIN generation**, **10 cumulative failures → lockout**. Backed by bundled OpenSSL `3.6.3` `libcrypto` via JNA (`app/openssl.yaml` SHA-256 pinned, fail-closed loader).
  2. **QR Bearer Token (`POST /sync/trust`):** QR payload is raw `Base64(rotated SyncInfo JSON + 4-byte token)` (not a URI).
  3. **Legacy v2 SAS (`POST /sync/trust/v2/*`):** Client-only on current desktop (acceptor routes removed, so a v2-only phone cannot pair via SAS against a desktop acceptor).
- **Live Sync, Catch-Up (`PasteCatchUp`), Relay & File Transfer:**
  - Live sync pushes **`PasteData` JSON metadata only**; binary files are pulled lazily on demand via `POST /pull/file` in **1 MiB chunks** (not re-hashed after write!). Share-extension push uploads use `X-Sync-Mode: push`.
  - **Catch-Up (`POST /pull/pasteBatchById`):** Watermark by sender SQLite row ID, capped at **50 items**, **not** a vector clock, and does not backfill history prior to the first settled receipt.
  - **Cross-subnet Relay:** Peers bridging two subnets forward messages with `X-Relay-Seen` loop tracking.
  - **Non-propagating mutations:** Deletes, later pins/tags, and item edits **do not sync** across devices.

### 5. Cryptography & Security Audit (Critical Findings!)

1. **`libsignal` is NOT used at runtime:** Despite `CrossPaste/libsignal` existing in the GitHub org (an unmodified shallow clone of upstream Signal v0.54.1), `libsignal` is completely absent from `gradle/libs.versions.toml`, source code, and all shipped macOS/Windows/Linux binaries. No X3DH, no Double Ratchet, no prekeys, no Sealed Sender.
2. **NO TLS anywhere:** Zero `SSLContext`, `TrustManager`, or TLS listener bindings. Ktor CIO serves **cleartext HTTP/1.1 & WS** on `0.0.0.0:13129`. Bundled OpenSSL `3.6.3` (`libcrypto`) is used **exclusively for SPAKE2-P256 pairing math**, NOT transport TLS.
3. **Encryption is OFF BY DEFAULT (`DesktopAppConfig.kt:23`):** `enableEncryptSync = false`! Out of the box, **all synced clipboard items traverse the LAN in cleartext**, and HTTP peer authentication degrades to trusting the public `appInstanceId` header!
4. **Broken Encryption Toggle Shortcut Bug (M1):** The `toggle_encrypt` shortcut writes key `"isEncryptSync"`, which `DesktopAppConfig` never reads (`enableEncryptSync`) — silently leaving encryption off!
5. **Weak Application-Layer Cipher when Enabled (`secure: 1`):** Uses the **raw static ECDH P-256 shared secret directly as an AES-256-CBC key** — **no HKDF**, **no AEAD (GCM/ChaCha20-Poly1305)**, **no ciphertext MAC on HTTP**, **no forward secrecy**, **no post-compromise security**, and **no HTTP replay protection**. (WebSocket frames separately have HKDF-HMAC mutual authentication + strict sequence numbers, though `WsRouting.kt:71` retains a legacy loopback bypass.)
6. **Unused PAKE AEAD Key:** Pairing v3 derives `handshakeAead` cleanly from SPAKE2, then **never uses it**; pairing identity keys travel in cleartext (authenticated by transcript HMAC + ECDSA sig, so safe from MITM, but readable passively on LAN).
7. **Unauthenticated Endpoints & Local Surface:**
   - `/pull/icon/{source}` is unauthenticated on `0.0.0.0:13129` (leaks installed app icons/bundle IDs on LAN).
   - `/sync/showPairingCode` is enabled by default for remote LAN callers.
   - Built-in **MCP server (`127.0.0.1:13130`)** has **zero authentication** (off by default, but once enabled, any local process or DNS-rebinding/CSRF vector can read full clipboard history or inject items via `add_to_clipboard`).
   - **External plugins (`doc/plugins/`)** execute unsandboxed child processes with full user privileges; declared `hosts` in `manifest.json` are displayed in UI but **never enforced** at runtime.
   - **Linux Key Storage:** Own identity private key is stored plaintext with `chmod 600` (`LinuxSecureStoreFactory.kt:47`), whereas macOS uses Keychain (`kSecAttrAccessibleWhenUnlocked`) and Windows uses DPAPI (`CryptProtectData` → `secure.data`).

### 6. CLI, Built-in MCP Server, Chrome Extension, Companion Repos & Mobile Ecosystem

- **Kotlin/Native CLI (`:cli`, `crosspaste-cli`):** 5 native targets (`macosArm64`, `macosX64`, `linuxX64`, `linuxArm64`, `mingwX64`, 8.65 MB PE on Windows). Talks **HTTP over a per-user `0600` Unix domain socket** (even on Windows, via Winsock `AF_UNIX`!) discovered via `cli-endpoint.json` inside a `0700` ownership-verified directory (`pid`, `socketPath`, `apiVersion=3`, `appInstanceId`). Supports 14 Clikt commands (`status`, `paste`, `history`, `pick`, `copy`, `edit`, `delete`, `devices`, `pair`, `token`, `config`, `tags`, `version`, `watch`) + implicit stdin copy; exit code `3` = daemon not running; can auto-launch headless daemon (`--headless`).
- **Built-in MCP Server (`glama.json`, Ktor CIO on `127.0.0.1:13130`):** Dual transports — Streamable HTTP (`/mcp`) and legacy SSE (`/`). Exposes **5 tools** (`search_clipboard`, `get_paste_item` with latest fallback & `ImageContent` ≤ 1568 px, `get_clipboard_stats`, `list_tags`, `add_to_clipboard` marked unsynced/`source="MCP"`) + **2 resources**. Glama container wraps headless daemon + `supergateway 3.4.3` SSE→stdio.
- **Chrome Extension (`web/` + Shipped `crosspaste-chrome-extension-2.3.2.2845.zip`, REA `ev_3702e93d...` / `ev_4c4a11f2...`):**
  - Manifest V3, zero host permissions, zero content scripts, **0 network calls / 0 exfiltration** across 430,381 AST nodes.
  - Standalone local clipboard manager (1 s offscreen document poll, MurmurHash3 dedup, IndexedDB 100-item cap) that **automatically pauses** when Desktop native messaging host `com.crosspaste.desktop` answers.
  - Retired its v2.0 LAN peer sync (placeholder says "Cloud Clipboard coming soon"), though Kotlin/JS `:core` + `@noble/curves` SPAKE2 v3 code remains bundled inside the shipped ZIP. Exact source-to-ZIP parity confirmed.
- **Companion Org Repos (12 total):** Only `CrossPaste/openssl-builds` carries meaningful patches (6 commits adding VS2026, Android 16 KB page alignment, and **OpenHarmony `libcrypto`** for SPAKE2). `compose-multiplatform` is a 0-ahead issue-repro snapshot paired with `UIBugValidator`; `libsignal` is an unused v0.54.1 clone.
- **Mobile Background Clipboard Solutions (Private Mobile Repos, verified via App Store `com.crosspaste.ios` v2.3.1 351.6 MB, Google Play `com.crosspaste.android`, Huawei AppGallery, and `crosspaste.com/mobile-tutorial/*`):**
  - **iOS:** Keyboard extension + Home/Lock Screen Widgets + Siri Shortcuts automation + Share Sheet (cannot monitor clipboard silently in background due to iOS privacy limits; 351.6 MB bundle size strongly reflects KMP/Compose/Skiko + bundled assets).
  - **Android:** Declared `AccessibilityService` to work around Android 10+ background clipboard read restrictions (Play Data Safety declares zero data collected).
  - **HarmonyOS:** Foreground-only by OS design + HarmonyOS system Paste button control.

### 7. Cross-Platform Packaging, Signing & Update Mechanics (REA Verified)

- **macOS (`crosspaste-2.3.2-2845-mac-aarch64.zip`, 52 Mach-O binaries):** Developer ID signed by Team `MX2TGWG4UK`, Hardened Runtime enabled, **App Sandbox disabled**, notarization ticket stapled and valid. Updates via **Sparkle 2** (`appcast-aarch64.rss`) with **Ed25519 signature verification** and 5 verified binary `.delta` patches (from `2.1.7`–`2.3.1` → `2.3.2`).
- **Windows (`windows-amd64.zip`, `.x64.msix`, `-store.x64.msix`, `crosspaste.exe`, `install.ps1`, `crosspaste.crt`, `crosspaste.appinstaller` — 197 PE32+ images, Ghidra 12.1.4 + REA on PrabeshPC):**
  - **Self-signed `crosspaste.crt`:** 4096-bit RSA leaf (`CN=85A51CE1-8911-4CD3-94A0-F98F4E742FED`, Basic Constraints `CA:FALSE`, valid 2022–2044), timestamped via Certum.
  - **`install.ps1` security & logic flaws:** Checks only certificate Subject CN in `LocalMachine\TrustedPeople` (no thumbprint/digest pin!), skips elevation & import entirely if already running as Administrator (!), ignores child exit codes, leaves temp cert file behind.
  - **`AppxManifest.xml` (Direct vs Store):** Identical except Version (`2.3.2.2845` Direct vs `2.3.2.0` Store). Declares **only** `rescap:runFullTrust`, `crosspaste://` protocol, `AppExecutionAlias` (`crosspaste.exe`, `crosspaste-cli.exe`), and inbound TCP/UDP firewall rules for `bin\CrossPaste.exe` on `domainAndPrivate` profiles (no `StartupTask` — autostart uses HKCU `Run` registry key).
  - **Direct MSIX vs Store MSIX PE Diff:** All 98 PE pairs have identical sizes, identical `.text` code sections, and identical import/export tables; 96 differ solely in checksum/signature/cert bytes, while `bin/CrossPaste.exe` and `updatecheck.exe` differ only in `.rdata`/`.rsrc` revision metadata (`2845` vs `0`).
  - **Nested unsigned binary:** `tesseract-5.5.1-1.5.12-windows-x86_64.jar` embeds an unsigned 75 KB `tesseract.exe` (`5b5df905...`).
- **Linux (`crosspaste-2.3.2-2845-linux-amd64.tar.gz`, 48 ELF images):** Ships JBR 25, JNA, JNativeHook, SQLite, Skiko, Tesseract/Leptonica, OpenSSL `libcrypto.so.3`, and `crosspaste-cli` ELF, with identical first-party JARs.

---

## PART II — SYNCRA (`v1.0.67` DESKTOP / `v1.0.38` WEB / `v1.6.2` MOBILE): COMPLETE WORKING MECHANISM

> Full granular REA reports: [01 macOS DMG & ASAR REA](syncra/01-macos-desktop-binary-asar-rea.md) · [02 Web App, Marketing & Firebase REA](syncra/02-webapp-backend-firebase-protocol-rea.md) · [03 Windows EXE & Smart App Control REA](syncra/03-windows-desktop-binary-rea-prabeshpc.md)

### 1. Application Architecture & Cross-Platform Parity

```mermaid
flowchart TD
    subgraph Desktop["Syncra Desktop v1.0.67 (macOS / Windows / Linux)"]
        MAIN["Electron 39.8.10 Main Process<br/>dist/electron/main.js (byte-identical across all 3 OSes!)"]
        EXP["Local Express 5.2.1 HTTP Server<br/>http://localhost:49157"]
        POLL["ClipboardMonitorService<br/>500 ms setInterval → clipboard.readText() (Plain Text Only)"]
        PRE["Preload Bridges (contextIsolation:true, sandbox:true)<br/>preload.js & picker-preload.js"]
        ANG["Angular 21.2.16 SPA (app.asar.unpacked/dist/desktop/browser)<br/>Identical to live https://app.syncraapp.com except appVersion"]
    end
    subgraph Cloud["Firebase Project starlight-d1ce7 (Nomad Devs LLC)"]
        AUTH["Firebase Auth<br/>Google OAuth Popup + Email/Password"]
        FS["Cloud Firestore<br/>users/{uid}/clipboard_items (PLAINTEXT UTF-8)<br/>devices, notifications, entitlements, config"]
        GCS["Firebase Storage (starlight-d1ce7.firebasestorage.app)<br/>users/{uid}/images|thumbnails|files (UNENCRYPTED)"]
        FN["Cloud Functions (us-central1)<br/>redeemPromoCode, getOrCreateReferralCode,<br/>redeemReferralCode, getPopup, recordPopupEvent"]
    end
    MAIN --> EXP --> ANG
    POLL -- "IPC: clipboard-changed" --> PRE --> ANG
    ANG <--> AUTH & FS & GCS & FN
```

- **100% Unified Codebase Proven by SHA-256:**
  - `dist/electron/main.js` (`7c715953f3180ad78acbd44dce80a0ad8cdbc5f8c6588670698802d58c8e3efa`) is **byte-for-byte identical** across macOS arm64, Windows x64, and Linux amd64!
  - `app.asar` on macOS and Linux is **byte-for-byte identical** (`b2ea17bad0fe7ec1701099634cbde14db75506fe92e9e91d40f043bf3b078d70`).
  - The desktop renderer served from `app.asar.unpacked/dist/desktop/browser` is the **exact same Angular 21.2.16 app** deployed at `https://app.syncraapp.com`, differing in JavaScript solely by `appVersion` (`"1.0.0-dev"` in desktop vs `"1.0.38"` on web)!
- **Local Express Architecture Quirk (Session-Wiping Bug):**
  - Electron spins up Express `5.2.1` on `http://localhost:49157` to serve the unpacked Angular bundle (necessary for Firebase Auth popup origin matching!).
  - **Bug:** If port `49157` is occupied and Express falls back to another port, the browser origin changes (`localhost:<other>`) — abandoning Chromium's `localStorage` and IndexedDB Firestore/Auth persistence, causing an apparent logout and minting a duplicate `deviceId`!

### 2. Clipboard Capture, Sync Flow & Dead Dependencies

- **Polling-Only Plain-Text Capture (`ClipboardMonitorService`):**
  - Polls Electron `clipboard.readText()` every **500 ms**. Does **not** auto-capture images, HTML, RTF, or files on desktop (images/files can only be uploaded manually via UI paste/drop/file picker).
  - On macOS, checks 5 password-manager concealment pasteboard formats (`org.nspasteboard.ConcealedType`, `TransientType`, `AutoGeneratedType`, `com.agilebits.onepassword`, etc.) before syncing.
  - Loop prevention uses raw string equality (`lastContent` in main + `lastSyncedContent` in `SyncManager`).
- **Incoming Sync Does NOT Auto-Populate OS Clipboard:**
  - Remote clipboard changes arrive in real time via Firestore `onSnapshot` on `users/{uid}/clipboard_items` (unbounded listener!).
  - **Critical difference vs CrossPaste:** Incoming items from other devices are **NOT automatically written to the local OS clipboard**. They appear in the desktop UI list, system tray menu, and quick picker (`Ctrl+Alt+V`, which collides with `AltGr+V` on European layouts), requiring manual click/selection to copy locally.
- **On `https://app.syncraapp.com` (Web):**
  - Because `window.electron` is undefined, background clipboard monitoring never starts (`main-O2UHIRR5.pretty.js:216`). Users can only manually paste, drag-drop, or pick files into the web UI.
- **Dead Bundled Native Dependencies (Shipped Bloat + Integrity Breakage):**
  - Syncra unpacks `clipboard-event` (`clipboard-event-handler-mac` `x86_64`, `clipboard-event-handler-win32.exe` .NET, `clipboard-event-handler-linux`), `clipboardy` (`clipboard_x86_64.exe` / `clipboard_i686.exe`), `applescript`, and `electron-store` — **NONE of which are executed at runtime!** (`main.js` explicitly comments that `clipboardy` broke Windows when packed inside ASAR, so they fell back to Electron's built-in `clipboard.readText()` polling while leaving the dead binaries in `app.asar.unpacked`!)

### 3. Firebase Backend (`starlight-d1ce7`), Data Schema & Zero-E2EE Audit

- **Firestore Collections & Document Structure:**
  - `users/{uid}` — account profile
  - `users/{uid}/clipboard_items/{id}` — **`content` stored as plaintext UTF-8**, `type`, `deviceId`, `deviceName`, timestamps, metadata (live `onSnapshot` listener with no query limit!)
  - `users/{uid}/devices/{deviceId}` — registered devices (`fcmToken: null` on desktop, 5-min check / 1-hour heartbeat)
  - `users/{uid}/notifications` — queried with limit 50
  - `entitlements/{uid}` — Pro subscription state (written server-side from mobile App Store / Google Play IAP; desktop has no Stripe/payment flow and displays disabled `"Upgrade on Mobile"` buttons)
  - `config/plan_limits` & `config/features` — remote feature flags & quotas
- **Firebase Storage (`starlight-d1ce7.firebasestorage.app`):**
  - Raw unencrypted bytes uploaded to `users/{uid}/images/...`, `users/{uid}/thumbnails/...`, `users/{uid}/files/...`.
- **Cloud Functions (`us-central1`):** `redeemPromoCode`, `getOrCreateReferralCode`, `redeemReferralCode`, `getPopup`, `recordPopupEvent`.
- **Cryptography Verdict (100% Proven Across macOS, Windows, Linux & Web):**
  - Across **all 22 live web scripts** and **all desktop bundles**, there are **ZERO `crypto.subtle` calls and ZERO symmetric/asymmetric encryption routines**.
  - `"secure_encryption"` appears **only twice** — as an unread string entry in `ConfigService`'s fallback `premium_*` feature list (`chunk-3OAUMB2W.pretty.js:376,382`).
  - Only standard HTTPS/TLS transport and Google Cloud default server-side storage encryption exist — Nomad Devs LLC (and anyone with Firebase admin access) can read every synced clipboard item and file in plaintext.

### 4. Security Posture, Windows Smart App Control Root Cause & Marketing-vs-Code Audit

- **Electron Hardening & Entitlements:**
  - BrowserWindow settings are good (`contextIsolation: true`, `nodeIntegration: false`, `sandbox: true`, strict CSP), **HOWEVER**:
  - **All 8 `@electron/fuses` v1 flags are left unhardened (`10110001`)** on both macOS (ARM64 disassembly `0x91dcab6`) and Windows: `RunAsNode=1`, `NodeOptions=1`, `NodeCliInspect=1`, `CookieEncryption=0`, `EmbeddedAsarIntegrityValidation=0`, `OnlyLoadAppFromAsar=0` — meaning signed `Syncra.exe` / `Syncra.app` can be abused as a signed Node.js LOLBin (`ELECTRON_RUN_AS_NODE=1`)!
  - On macOS, all 5 signed Mach-O bundles carry `com.apple.security.cs.allow-dyld-environment-variables = true`.
  - Unpacked binaries fail ASAR hash verification (`ic_4c81f931...` caught by REA on macOS; Windows unpacked EXEs signed *after* ASAR integrity hash generation).
  - Prefix-based navigation allowlist in `main.js` is bypassable via userinfo URLs (`https://allowed.host@attacker.tld`).
  - Auto-updater pulls from **world-listable GCS bucket** `https://storage.googleapis.com/starlight-d1ce7-desktop-releases/desktop` (publishing `1.0.66` and `1.0.67`) and triggers **silent idle auto-install after 120 seconds** (`powerMonitor.getSystemIdleTime()`).
- **Exact Root Cause of Windows Smart App Control Blocking Syncra (Proven on PrabeshPC W2):**
  - `Syncra-Windows.exe` (NSIS v3.04 Unicode stub wrapping `app-64.7z`), `Syncra.exe`, `elevate.exe`, and the 3 unused helper EXEs **ARE validly signed** by `CN=Nomad Devs LLC` via Microsoft Artifact/Trusted Signing (`Microsoft ID Verified CS AOC CA 03`, 3-day cert, RFC3161 timestamp).
  - **Why SAC blocks it:** The **6 NSIS plugin DLLs** unpacked to `%TEMP%` during installation are **unsigned**, AND **6 runtime DLLs** (including `ffmpeg.dll`) are **unsigned**, combined with low Microsoft reputation for short-lived fresh builds forcing strict signature enforcement.
- **Marketing & Legal Claims vs. Shipped Code Discrepancies:**

| Claim (`syncraapp.com` / Stores) | Observed Reality in Shipped Code | Verdict |
|---|---|---|
| Premium lists `"secure_encryption"` / implies secure cloud clipboard | Zero client-side crypto; plaintext UTF-8 Firestore & unencrypted Storage; Play Store itself says *"Data isn't encrypted"* on the same page as *"encrypted in transit"* | **Contradicted (No E2EE)** |
| Marketing & Play Store: **3 free devices** | Every desktop/web client fallback default hardcodes **2 free devices** (live `config/plan_limits` may override) | **Discrepancy (unless overridden server-side)** |
| Pricing consistency | UI shows **`$2.99/mo` / `$19.99/yr`**; unused fallback config says **`$4.99` / `$49.99`**; free history limit is `10` in one fallback and `5` in parser default | **Internal inconsistency** |
| Terms describe iOS, Android, macOS + Apple ID sign-in | Desktop ships for macOS, Windows & Linux; web/desktop Auth supports **only Google + Email/Password** (no Apple Sign-In) | **Outdated / inaccurate Terms** |
| Privacy Policy cites Crashlytics, AdMob, FCM tokens | Desktop/web bundles contain **none** of Crashlytics/AdMob and explicitly set `fcmToken: null` (mobile-only legacy policy) | **Mobile-only claims applied globally** |
| Windows autostart `--hidden` flag & analytics version | HKCU `Run` passes `--hidden` which Windows `main.js` ignores; GA4 `app_version` hardcoded `"1.0.0-dev"` in desktop | **Implementation bugs** |

---

## PART III — ARCHITECTURAL LESSONS & BLUEPRINT FOR `UniSync`

If you are designing **UniSync** to surpass both CrossPaste and Syncra, here is the exact engineering synthesis from both reverse-engineering audits:

1. **Hybrid Transport (Best of Both Worlds, Fixing Both Weaknesses):**
   - **LAN-first (like CrossPaste):** mDNS DNS-SD + direct peer-to-peer WebSocket/HTTP for sub-50 ms zero-cloud latency, large files, and offline LAN reliability — **with mandatory TLS 1.3 (mTLS / cert pinning) OR Noise Protocol (`IK`/`XX`) / X25519 + ChaCha20-Poly1305 AEAD + Double Ratchet / per-session HKDF keys ON BY DEFAULT** (never cleartext default, never raw static ECDH + unauthenticated CBC!).
   - **Optional E2EE Cloud Relay (fixing CrossPaste's LAN-only limitation & Syncra's plaintext Firebase flaw):** Zero-knowledge encrypted relay/blob store (client-side AEAD with keys derived from user-verified recovery key/device group key; server sees only opaque ciphertext blobs and expiry TTLs).
2. **Pairing Protocol (Adopt CrossPaste v3's Best Idea, Finish What It Started):**
   - CrossPaste's **RFC 9382 SPAKE2-P256** 6-digit PIN + transcript-bound HMAC + ECDSA identity signature + 1-attempt-per-PIN + 10-failure lockout is genuinely world-class — **just actually encrypt the pairing exchange under the derived `handshakeAead` key** (which CrossPaste derived and forgot to use!).
3. **Clipboard Engine & OS Fidelity (Follow CrossPaste's Native Hooks, Avoid Syncra's 500 ms Text-Only Polling):**
   - **macOS:** Fast native `NSPasteboard.changeCount` monitor (with before/after sequence guard + `NSPasteboardItemDataProvider` lazy remote file fetching + `_setPreventsActivation:` non-activating panel + `CGEventFlags`-only paste simulation).
   - **Windows:** Event-driven hidden HWND `AddClipboardFormatListener` (`WM_CLIPBOARDUPDATE`) + burst coalescing + `OpenClipboard` contention retry + delayed `CF_HDROP` rendering (`SetClipboardData(CF_HDROP, NULL)` + `WM_RENDERFORMAT`).
   - **Linux:** Native X11 XFixes + Wayland `ext-data-control` / `zwlr_data_control_v1`.
   - **Multi-representation records & Privacy:** Capture all representations (Text + HTML + RTF + Image + Files) in one atomic record, filter concealed/transient/password-manager pasteboard markers on ALL OSes, and enforce one unified self-write marker across *every* copy path (including settings/UI buttons!).
4. **Storage, Reliability & Local Security (Avoid Every Bug Found Above):**
   - Encrypt local SQLite DB at rest (**SQLCipher** with OS Keychain / Windows DPAPI / Linux `libsecret` / Secret Service — never chmod-600 plaintext on Linux, never unencrypted FTS!).
   - **Persistent durable task queue:** Resume or reconcile pending deletes, sync retries, and catch-up watermarks on restart; use real **vector clocks / causal IDs** so deletes, pins, edits, and full offline catch-up converge cleanly.
   - **Authenticated local IPC & MCP:** Follow CrossPaste's excellent `0600` Unix domain socket CLI design, and apply the **exact same per-user token/socket authentication to any built-in MCP server** (never unauthenticated `127.0.0.1:13130`!).
   - **Distribution & Signing Hygiene:** If using Electron, enable **all `@electron/fuses`** (`RunAsNode=0`, `CookieEncryption=1`, `EmbeddedAsarIntegrityValidation=1`, `OnlyLoadAppFromAsar=1`) and strip dead unpacked binaries. On Windows, sign **every single shipped EXE and DLL** (including installer plugins and runtime DLLs) with a trusted EV/Artifact Signing certificate so Windows Smart App Control never blocks installation!
