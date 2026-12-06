# UniSync Reverse-Engineering Research Index & REA Completion Ledger

**Investigation Date:** 6 December 2026 (Sydney)  
**Targets:**
1. **CrossPaste Desktop** (`https://github.com/CrossPaste/crosspaste-desktop`, `main` commit `56488e62e5b1b33fbaa9e7e99bfefe54d560a4b1`, release tag `2.3.2.2845` commit `cefea27e62386abe043bfd98d0cb0a417d8aa7c3`) + `CrossPaste` GitHub org + `crosspaste.com` + shipped macOS arm64, Linux amd64, Windows x64 (Portable ZIP, Direct MSIX, Store MSIX, Bootstrapper, `install.ps1`, `crosspaste.crt`), and Chrome Extension binaries.
2. **Syncra** (`https://syncraapp.com`, `https://app.syncraapp.com`, internal private repo `github.com/prabhaskumra/starlight`, Firebase project `starlight-d1ce7`, Nomad Devs LLC) — shipped macOS arm64 DMG (`v1.0.67`), Windows x64 NSIS EXE (`v1.0.67`), Linux amd64 `.deb` (`v1.0.67`), Live Angular Web App (`v1.0.38`), marketing/legal/guide pages, and App Store/Play Store metadata (`v1.6.2`).

**Safety & Integrity Boundary:** Static analysis ONLY. Zero target binaries, installers, MSIX packages, or bundled runtimes were executed or installed. Zero Firebase writes or authenticated probes were performed. No system certificate stores, registries, or existing user apps were modified.

---

## Master Synthesis

- **[MASTER-ARCHITECTURE-ANALYSIS.md](MASTER-ARCHITECTURE-ANALYSIS.md)** — Complete end-to-end technical dissection of both CrossPaste and Syncra, architecture diagrams, head-to-head comparison matrix, security findings, and concrete design blueprint for UniSync.
- **[FEATURE-COMPARISON-AND-VERDICT.md](FEATURE-COMPARISON-AND-VERDICT.md)** — Exclusive feature-delta comparison tables (CrossPaste-only features, Syncra-only features, shared-feature implementation differences), overall engineering verdict, and strategic takeaway for UniSync.

---

## Complete Report Catalog (11 Specialized Reports Across 2 Machines & 8 Frontier Models)

### Target 1: CrossPaste (`v2.3.2.2845`)

| # | Report | Machine | Provider / Model | Scope & Key Evidence |
|---|---|---|---|---|
| 01 | [01-architecture-di-lifecycle-storage.md](crosspaste/01-architecture-di-lifecycle-storage.md) | Local Mac | Antigravity / `claude-opus-5-5-high` | 7 Gradle modules, Koin DI (9 modules), startup/shutdown lifecycle, full SQLDelight schema (10 tables + FTS), MurmurHash3 (`13043025`) blob storage, task queue persistence bug, all 62 config settings, zero telemetry/paywall audit, `toggle_encrypt` bug (1,175 lines) |
| 02 | [02-clipboard-capture-types-paste-plugins.md](crosspaste/02-clipboard-capture-types-paste-plugins.md) | Local Mac | Codex / `gpt-6.2-sol` (xhigh) | macOS 280 ms poll, Windows `WM_CLIPBOARDUPDATE`, Linux XFixes/Wayland data-control, 7 multi-representation paste plugins, loop/privacy guards, Tesseract 5.5.1 OCR, auto-paste simulation, JNativeHook hotkeys, drag-drop, external plugins (340 citations across 204 files) |
| 03 | [03-networking-discovery-sync-protocol.md](crosspaste/03-networking-discovery-sync-protocol.md) | Local Mac | Cursor / `grok-4.7` (xhigh) | JmDNS `_crosspasteService._tcp.local.` IPv4 discovery, NIC ranking, Ktor CIO cleartext HTTP/WS (`13129`), QR/SAS/SPAKE2 v3 pairing, lazy 1 MiB chunked file pull, `PasteCatchUp` 50-row watermark, `X-Relay-Seen` subnet relay (948 lines) |
| 04 | [04-cryptography-security-libsignal-e2ee.md](crosspaste/04-cryptography-security-libsignal-e2ee.md) | Local Mac | Cursor / `muse-wonder-1.0` (xhigh) | Proves `libsignal` absent at runtime, no TLS anywhere, `enableEncryptSync=false` default, raw ECDH P-256 → AES-256-CBC without AEAD/HKDF, RFC 9382 SPAKE2-P256 over OpenSSL 3.6.3, unencrypted SQLite, Linux chmod-600 key storage, full threat matrix (89.5 KB) |
| 05 | [05-cli-mcp-chrome-extension-ecosystem.md](crosspaste/05-cli-mcp-chrome-extension-ecosystem.md) | Local Mac | Cursor / `kimi-k3` (max) | Kotlin/Native CLI over `0600` Unix socket, unauthenticated MCP server (`127.0.0.1:13130`), external plugins, **REA audit of Chrome Extension ZIP** (`ev_3702e93d...`, `ev_4c4a11f2...`, `ev_f7cda9a9...`), all 12 GitHub org repos, engineering blogs, iOS/Android/HarmonyOS background clipboard mechanics (481 lines) |
| 06 | [06-macos-linux-shipped-binaries-rea.md](crosspaste/06-macos-linux-shipped-binaries-rea.md) | Local Mac | Codex / `gpt-6.2-astra` (xhigh) | **REA + Hopper Disassembler** audit of macOS arm64 ZIP & Linux amd64 tar.gz: 185 REA JSONs, **271 authenticated Evidence IDs**, 52 Mach-O + 48 ELF images, 387 JAR occurrences, byte-identical first-party JARs (3,776 classes), Developer ID `MX2TGWG4UK`, Sparkle Ed25519 + 5 deltas, all 37 Swift exports & Hopper `NSPasteboard.changeCount` (`ev_f8d4c408...`) |
| 07 | [07-windows-shipped-binaries-rea-prabeshpc.md](crosspaste/07-windows-shipped-binaries-rea-prabeshpc.md) | **PrabeshPC (Windows x64)** | Codex / `gpt-6.2-sol` (xhigh) | **REA + Ghidra 12.1.4** audit of all 9 Windows assets (distilled from 29.2 MB archive): **214 REA Evidence IDs**, 197 PE32+ images, 8,460 verified MSIX blocks, exact `install.ps1` / `crosspaste.crt` / `crosspaste.appinstaller` / `AppxManifest.xml` Direct-vs-Store-vs-Portable diffs, byte-identical 5-platform JAR parity |
| 08 | [08-windows-source-build-deep-dive-prabeshpc.md](crosspaste/08-windows-source-build-deep-dive-prabeshpc.md) | **PrabeshPC (Windows x64)** | Codex / `gpt-6.2-astra` (xhigh) | Exhaustive Win32 source/JBR/Conveyor/CI audit: hidden `STATIC` HWND, `AddClipboardFormatListener`, `CF_HDROP` delayed rendering, DPAPI, COM `INetworkListManager`/`INetFwPolicy2`, Store vs Portable updater, complete cross-OS branching matrix (320 validated citations) |

### Target 2: Syncra (`v1.0.67` Desktop / `v1.0.38` Web / `v1.6.2` Mobile)

| # | Report | Machine | Provider / Model | Scope & Key Evidence |
|---|---|---|---|---|
| 01 | [01-macos-desktop-binary-asar-rea.md](syncra/01-macos-desktop-binary-asar-rea.md) | Local Mac | Antigravity / `gemini-4-hydrogen-high` | **REA** audit of `Syncra-macOS-arm64.dmg` (9 REA JSONs, `ev_6cfd8892...`, `ev_da43f6a3...` covering 9,366 files / 6.35M AST nodes): Developer ID `L92XY9AC2H`, unhardened Electron fuses (`10110001`), `allow-dyld-environment-variables`, Express `localhost:49157`, 500 ms text-only poll, zero E2EE, dead unpacked helpers (538 lines) |
| 02 | [02-webapp-backend-firebase-protocol-rea.md](syncra/02-webapp-backend-firebase-protocol-rea.md) | Local Mac | OpenCode `deepseek-v4.1-flash-free` (capture & REA AST) + Cursor `grok-4.7` (xhigh synthesis) | **REA** per-file AST analysis of all 28 `app.syncraapp.com` artifacts (`aasa.json`, `assetlinks.json`, 21 JS chunks), complete Firebase `starlight-d1ce7` schema & Cloud Functions, world-listable GCS release bucket, full `syncraapp.com` claims-vs-code contradiction audit (887 lines) |
| 03 | [03-windows-desktop-binary-rea-prabeshpc.md](syncra/03-windows-desktop-binary-rea-prabeshpc.md) | **PrabeshPC (Windows x64)** | Antigravity / `claude-opus-5-5-high` | **REA** audit of `Syncra-Windows.exe` (NSIS v3.04 + `app-64.7z` + `app.asar` `ev_43bad318...`, `ev_0300795b...`, `ev_84ac1b5c...`): proves exact Windows Smart App Control block cause (6 unsigned NSIS DLLs + 6 unsigned runtime DLLs despite valid Microsoft Artifact Signing cert), byte-identical `main.js`, unhardened fuses, dead .NET/Rust clipboard helpers (790 lines) |

---

## Verified Artifact Digest Manifest (SHA-256)

| Artifact | Platform / Source | SHA-256 |
|---|---|---|
| `crosspaste-2.3.2-2845-mac-aarch64.zip` | CrossPaste macOS arm64 | `ad79aee2a1d828fce598a9dc0910c9a85a0bca44d470778ec70a263103901099` |
| `crosspaste-2.3.2-2845-linux-amd64.tar.gz` | CrossPaste Linux x64 | `23f6593f169ce0cd55a83c7fa97d2b78540ec141b987663fc7a8f7af46fb842c` |
| `crosspaste-2.3.2-2845-windows-amd64.zip` | CrossPaste Windows Portable | `f0984e353af0ae535d56c6d9b4c7b4b4b42f6e249866b5629d941a9a8b4a4a22` |
| `crosspaste-2.3.2-2845.x64.msix` | CrossPaste Windows Direct MSIX | `08e005010034e4c4749beafdd5877b13214e856302b91b2373178396c94ec718` |
| `crosspaste-2.3.2-store.x64.msix` | CrossPaste Windows Store MSIX | `0be150fb6ec6884a2f2b6f2656df9f65d8d48d45c6d97bef91f87d0deca2216a` |
| `crosspaste.exe` | CrossPaste Windows Bootstrapper | `d3ef59d1cec8295c5b98eb0e4889e630bb4c36be6693be8224aec4d68c866ec5` |
| `crosspaste.crt` | CrossPaste Windows Self-Signed Cert | `7da896858869d6c8fc1e00bfbd316934a5640b9dc4236e6961a2996e8ce9c6c9` |
| `crosspaste-chrome-extension-2.3.2.2845.zip` | CrossPaste Chrome MV3 Extension | `581ef7c506edee057e44d153d439eb049d30ecc968b8f14cf2fc8776e079197d` |
| `app-desktop-2.3.2.jar` (all 5 OS/arch targets) | CrossPaste 1st-party JVM App | `181d2f60f165592e82ce5168ab46066e3c4c5b7d648252116c8e36b7691aa90f` |
| `core-desktop-2.3.2.jar` (all 5 OS/arch targets) | CrossPaste 1st-party Core | `3568a99de550aef414a0b23a44c0d193a26823466122b1075d9e7d710c4c92b4` |
| `shared-desktop-2.3.2.jar` (all 5 OS/arch targets) | CrossPaste 1st-party Shared | `a3c39e0312fad4689fdb4f71250a59d988a116cd21830836404493436b4d640f` |
| `Syncra-macOS-arm64.dmg` | Syncra macOS arm64 (`v1.0.67`) | `5cc1751ecc54bd2242cd26b63ceb9a1cff1fdac546e6dbc60190f857bbbf4b08` |
| `Syncra-Linux.deb` | Syncra Linux amd64 (`v1.0.67`) | *(verified unpacked `app.asar` matches macOS byte-for-byte)* |
| `Syncra-macOS` & `Syncra-Linux` `app.asar` | Syncra Electron ASAR | `b2ea17bad0fe7ec1701099634cbde14db75506fe92e9e91d40f043bf3b078d70` |
| `Syncra-Windows` `app.asar` | Syncra Windows Electron ASAR | `dd0b44e90cf10e3f1c9001629f68851d8b09da1bb9edf5c08f3200360a4b592a` |
| `Syncra` `dist/electron/main.js` (macOS + Windows + Linux) | Syncra Main Process | `7c715953f3180ad78acbd44dce80a0ad8cdbc5f8c6588670698802d58c8e3efa` |

---

## REA Completion & Open Unknowns Ledger

| Investigation Question | Status | Evidence Basis | Bounded Open Unknowns |
|---|---|---|---|
| CrossPaste desktop architecture, DI, SQLite DB, storage, settings, UI, telemetry | **Answered** | Full source inspection (`56488e62`) + shipped JAR parity | Live runtime timing/UI behavior not executed |
| CrossPaste clipboard capture, types, echo prevention, OCR, auto-paste, hotkeys, Swift bridge, export/import | **Answered** | Full source (`MacosApi.swift`, `WindowsPasteboardService.kt`, `LinuxPasteboardService.kt`, `PasteExportService.kt`) + Hopper `NSPasteboard` confirmation + PE/ELF/Mach-O symbol audits | Live third-party app paste fidelity & Wayland compositor quirks untested |
| CrossPaste LAN discovery, pairing v3, wire protocol, catch-up, relay, file streaming | **Answered** | Full source + `:e2e` harness + `OpenSslPakeEcOps` + shipped binaries | Missing private design doc `ai/docs/PAIRING_PROTOCOL_V3.md`; private mobile v2 server code |
| CrossPaste E2EE, `libsignal` fork, OpenSSL, TLS, local IPC/MCP/plugin security | **Answered** | Full source + companion repos + shipped macOS/Windows/Linux binaries | Shallow clones prevent full historical fork diff; `whyoleg` crypto provider internals unaudited |
| CrossPaste shipped binaries parity across macOS, Windows (Direct/Store/Portable), Linux, Chrome Ext | **Answered** | **485+ REA Evidence IDs** across Mac + PrabeshPC (Hopper + Ghidra 12.1.4 + ZIP/MSIX/ASAR/JS AST) | Whole-program bytecode-to-source semantic equivalence not formally proven; Linux `inspect-binary-layout` requires Linux x64 host (covered by GNU `readelf`) |
| CrossPaste mobile apps (iOS / Android / HarmonyOS) | **Partially Answered** | Official tutorials, App Store/Play metadata, desktop protocol code | Private mobile source repos & IPA/APK binaries not publicly hosted |
| Syncra desktop (macOS, Windows, Linux) & Web App working mechanism | **Answered** | **REA** DMG/NSIS/deb/ASAR/JS-AST forensics across Mac + PrabeshPC | Live execution, Windows Event Log SAC codes 3077/3033 not dynamically triggered |
| Syncra cryptography, Firebase schema, monetization & marketing claims | **Answered** | Complete JS AST & prettified source reconstruction of all 22 web chunks & desktop bundles | Server-side Firestore/Storage security rules, Cloud Function server code, and live `config/plan_limits` document values (not queried by passive policy) |
| Syncra mobile apps (iOS / Android `v1.6.2`) | **Partially Answered** | `aasa.json`, `assetlinks.json`, App Store/Play metadata, shared Firebase schema | Mobile IPA/APK binaries (mobile IAP verification, AdMob/Crashlytics, mobile background sync tricks) out of static desktop/web scope |
