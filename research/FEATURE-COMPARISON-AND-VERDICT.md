# Feature Delta Comparison & Engineering Verdict: CrossPaste vs. Syncra

**Target Versions Analyzed:**
- **CrossPaste Desktop:** `v2.3.2.2845` (`CrossPaste/crosspaste-desktop` `56488e62` / tag `cefea27e`)
- **Syncra:** `v1.0.67` Desktop (macOS/Windows/Linux) / `v1.0.38` Web (`app.syncraapp.com`) / `v1.6.2` Mobile

For full line-by-line source citations, REA Evidence IDs, and artifact SHA-256 digests behind every row below, see [MASTER-ARCHITECTURE-ANALYSIS.md](MASTER-ARCHITECTURE-ANALYSIS.md) and [INDEX.md](INDEX.md).

---

## 1. Features CrossPaste Has That Syncra Does NOT

| Category | Feature | CrossPaste (`v2.3.2.2845`) | Syncra (`v1.0.67`) |
|---|---|---|---|
| **Sync & Networking** | **True automatic bidirectional OS clipboard sync** | Yes — copies on Device A automatically write into paired Device B's OS clipboard | **No** — desktop only pushes *outbound* text; remote items never auto-write to OS clipboard (manual click/picker only) |
| | **100% LAN-only / zero-cloud P2P sync** | Yes — JmDNS (`_crosspasteService._tcp.local.`) + direct Ktor HTTP/WS (`:13129`), works with zero internet | **No** — requires internet + Firebase (`starlight-d1ce7`) |
| | **Cross-subnet LAN relay hop** | Yes — multi-homed peers relay across subnets (`X-Relay-Seen` loop guard) | **No** (cloud-routed instead) |
| | **Lazy on-demand remote file transfer** | Yes — registers `NSPasteboardItemDataProvider` (macOS) / delayed `CF_HDROP` (`WM_RENDERFORMAT` on Windows); pulls 1 MiB chunks over LAN only when you actually paste | **No** — files must be manually uploaded in full to Firebase Storage first and downloaded manually |
| **Capture & Types** | **Event-driven Windows & Linux capture** | Yes — Win32 hidden HWND `AddClipboardFormatListener` (`WM_CLIPBOARDUPDATE`); Linux X11 `XFixes` + Wayland `ext-data-control` / `zwlr_data_control_v1` | **No** — 500 ms `clipboard.readText()` timer polling on all OSes (bundled native `clipboard-event` helpers are dead code) |
| | **Automatic capture of Images, Files, HTML, RTF & Colors** | Yes — 7 wire types (`Text`, `URL`, `HTML`, `File`, `Image`, `RTF`, `Color`), with **multiple representations stored in one record** | **No** — background poller captures **plain text only** (images/files require manual paste/drop/file-picker; no RTF or Color types; folders skipped on drop) |
| | **Folder & large-file (> 32 MB) support** | Yes — copies directories and references local files > 32 MiB in place without duplicating | **No** — skips folders (`"Skipped N folders"`), hard file caps (25 MB Free / 50 MB Pro) |
| | **Source-app attribution, app icons & per-app exclusion** | Yes — resolves source app (`org.nspasteboard.source` / frontmost app / Win32 owner / X11 `WM_CLASS`), saves app icon, lets users block specific apps | **No** — records only device name, not source application; no per-app blocklist |
| | **Windows & Linux password-manager / Universal Clipboard filters** | Yes — cross-OS concealment rules + Apple Universal Clipboard conflict hints | **Partial** — macOS checks 5 `NSPasteboard` concealed/transient types; no Windows/Linux equivalents |
| **Productivity & UI** | **Direct auto-paste into active app** | Yes — non-activating floating panel (`_setPreventsActivation:` on macOS) + synthetic Cmd+V / Ctrl+V (`CGEvent` / `SendInput`) | **No** — quick picker (`Ctrl+Alt+V`) copies to clipboard or opens UI; no simulated paste into target app |
| | **Paste-as-plain-text & multi-select sequential paste** | Yes — strips formatting on demand; multi-select pastes items in order at 1 s intervals | **No** |
| | **Drag-and-drop OUT into other apps** | Yes — drag history items/files/images directly out of CrossPaste into other apps | **No** — drag-and-drop is inbound upload only |
| | **Built-in offline OCR** | Yes — on-demand **Tesseract 5.5.1 + Leptonica 1.85.0** (downloads `.traineddata` from GitHub, saves searchable text) | **No** |
| | **Inline Text & HTML editor + URL link previews/favicons** | Yes — edit stored text/HTML items; auto-fetches URL metadata & favicons | **No** — no item editor or URL preview fetcher |
| | **Custom tags/collections & tag-protected retention** | Yes — organize items with tags; tagged items are never auto-evicted | **No** — only boolean `isPinned` (no tags/collections) |
| | **Cut-with-60 s undo window** | Yes — deferred delete task with 60-second recovery window | **No** |
| | **Full-text SQLite FTS search** | Yes — SQLite FTS virtual table indexing text + OCR output | **No** (client-side in-memory list filtering) |
| | **Local backup export & import** | Yes — `PasteExportService` / `PasteImportService` (`crosspaste-export-*.data` ZIP + blobs) | **No** |
| **Dev, AI & Ecosystem** | **Native CLI (`crosspaste`) & headless daemon mode** | Yes — Kotlin/Native binary (14 Clikt commands + stdin piping) talking HTTP over `0600` Unix socket + `--headless` mode | **No** |
| | **Built-in MCP server (AI agent integration)** | Yes — Ktor CIO on `127.0.0.1:13130` (Streamable HTTP `/mcp` + SSE, 5 tools + 2 resources, Glama Docker wrapper) | **No** |
| | **External user plugin system** | Yes — child-process plugins (`doc/plugins/`) + bundled Translate plugin | **No** |
| | **Chrome MV3 Extension** | Yes — standalone local clipboard manager (100-item IndexedDB) with automatic pause handoff to desktop native host | **No** |
| | **HarmonyOS mobile client** | Yes (Huawei AppGallery) | **No** |
| **Security, Crypto & Cost** | **Cryptographic device pairing (SPAKE2-P256) & optional sync encryption** | Yes — strong RFC 9382 SPAKE2-P256 6-digit PIN + ECDSA identity verification + optional AES-256-CBC sync cipher (note: **off by default**, no TLS/AEAD) | **No** — zero client-side crypto anywhere (`secure_encryption` is an unused Premium string) |
| | **OS Keychain / DPAPI key storage** | Yes — macOS Keychain & Windows DPAPI (Linux uses chmod-600 file) | **No** — Electron `CookieEncryption` fuse disabled; tokens sit in standard Chromium profile |
| | **100% Free, AGPL-3.0 open-source, zero analytics, unlimited items/devices** | Yes — no paywall, no item/device limits (only 2 GB / 20% disk & 7-day media TTL), zero telemetry/ads | **No** — proprietary freemium SaaS with history/device/file caps, GA4 telemetry, and mobile ads on Free |

---

## 2. Features Syncra Has That CrossPaste Does NOT

| Category | Feature | Syncra (`v1.0.67` / `v1.0.38` web) | CrossPaste (`v2.3.2.2845`) |
|---|---|---|---|
| **Sync & Access** | **Sync over the Internet / WAN / Cellular (different networks)** | **Yes** — works anywhere with internet via Firebase `starlight-d1ce7` (home Mac ↔ office PC ↔ cellular phone) | **No** — LAN-only (requires same subnet, cross-subnet bridge peer, or user-configured VPN like Tailscale) |
| | **Full Web Application (`https://app.syncraapp.com`)** | **Yes** — sign in from any browser (including locked-down/work PCs) to view history, copy items, or manually paste/upload files | **No** — Chrome extension is local-only and desktop requires native install |
| | **Account-based zero-pairing onboarding** | **Yes** — Google OAuth or Email/Password login automatically connects all signed-in devices (no QR scan, PIN entry, mDNS, or LAN firewall rules) | **No** — requires per-device pairing (QR code or 6-digit SPAKE2 PIN) while on the same LAN |
| **Cross-Device State Sync** | **Deletions & Pins sync across all devices** | **Yes** — deleting an item removes its Firestore doc & Storage blobs across every device; `togglePin` updates `isPinned` globally; bulk `clearAllItems` / `clearUnpinnedItems` sync everywhere | **No** — deletions, later pins, tags, and edits remain strictly local and never propagate to peers |
| | **Cloud persistence when all devices are offline** | **Yes** — items stay in Firestore/Storage even if sender goes offline before receiver comes online | **No** — sender must be online on LAN simultaneously with receiver (or within 50-row catch-up once both reconnect) |
| | **Offline outbound queue + IndexedDB read cache** | **Yes** — buffers up to 100 local copies in memory while offline and drains on reconnect (`processOfflineQueue`), plus Firestore IndexedDB persistence | **Partial** — local SQLite always persists locally, and reconnect triggers 50-item `/pull/pasteBatchById` catch-up (no unbounded offline cloud spool) |
| **Media & Classification** | **Automatic HEIC/HEIF → JPEG conversion & image compression** | **Yes** — converts Apple HEIC via `heic2any` (libheif) and compresses uploads to ≤ 1 MB / 1920 px JPEG + 600 px thumbnail | **No** — stores and transfers raw image bytes without HEIC transcoding/lossy compression |
| | **Automatic `code` snippet classification** | **Yes** — heuristic classifier (`function`, `const`, `import`, `class`, etc.) tags items as `code` separately from `text`/`url`/`richText` | **No** — treats code as plain `Text` (type `0`) |
| | **One-click "Lightning Paste" capture button & built-in PDF opener** | **Yes** — explicit button grabs OS clipboard text or full PNG image on demand; PDFs open via dedicated `open-pdf` IPC | **No** (captures automatically instead; opens files via OS default handler) |
| **Notifications & UI** | **Remote "Clipboard Synced" desktop toast alerts & mobile push (FCM)** | **Yes** — desktop toasts on incoming remote items (`"Image from X"`, `"File from X"`, 80-char preview; Premium-gated) + mobile push notifications | **No** — silent background clipboard write (notifications only for pairing/export/import/errors) |
| | **Custom accent color theming** | **Yes** — user-selectable UI `accent` color + system/light/dark mode | **No** — system/light/dark & macOS translucency/Liquid Glass only |
| | **In-app Notifications Inbox & remote campaign banners** | **Yes** — `users/{uid}/notifications` bell inbox + `getPopup` campaign system | **No** |
| **Updates & Growth** | **Silent idle auto-install updates** | **Yes** — `electron-updater` checks GCS and auto-installs silently after 120 s of system idle | **No** — macOS Sparkle / Windows AppInstaller / portable ZIP updater require user prompt or relaunch |
| | **Referral rewards & promo-code trial system** | **Yes** — `getOrCreateReferralCode`, `redeemReferralCode` (`syncraapp.com/r/<code>`), `redeemPromoCode` | **No** (no paid tiers exist) |

---

## 3. Features Both Have — Where Implementation Differs Sharply

| Feature | CrossPaste (`v2.3.2.2845`) | Syncra (`v1.0.67`) |
|---|---|---|
| **Mobile Apps (iOS & Android)** | Private KMP apps (`com.crosspaste.ios` 351.6 MB, `com.crosspaste.android`): LAN sync; iOS uses Keyboard/Widgets/Shortcuts/Share Sheet; Android uses `AccessibilityService` | Private apps (`com.syncraapp.syncra` v1.6.2, 47.1 MB): Cloud Firebase sync + FCM push + handles all IAP Premium billing (desktop cannot purchase) |
| **Quick Picker / History Hotkey** | Full-width bottom floating strip on active screen, non-activating, search + multi-select + direct paste | Global `Ctrl+Alt+V` (collides with `AltGr+V`) popup picker showing up to 100 pinned-first non-file items (manual copy only) |
| **Encryption / Privacy** | **Unencrypted by default** (`enableEncryptSync=false`, cleartext HTTP/WS); optional AES-256-CBC on raw ECDH P-256; strong SPAKE2-P256 pairing | **Zero E2EE** (plaintext Firestore & Storage; TLS in transit only) despite `"secure_encryption"` appearing in Premium feature strings |
| **Windows Packaging & Trust** | Self-signed Conveyor MSIX (`install.ps1` cert import), Microsoft Store MSIX, and Portable ZIP; all 1st-party JARs identical across OSes | NSIS installer validly signed via Microsoft Artifact Signing, but 6 unsigned NSIS plugin DLLs + 6 unsigned runtime DLLs trigger **Windows Smart App Control** blocks |

---

## 4. Overall Engineering Verdict & Strategic Takeaway for UniSync

**Technically and engineering-wise, CrossPaste is in a completely different league, and there is nothing technically innovative in Syncra's code.**

- **Syncra** is essentially a thin Angular + Firebase Firestore CRUD app wrapped in Electron (`localhost:49157`) with a 500 ms plain-text poller, dead unpacked native helpers, no auto-paste, no E2EE, unhardened Electron fuses, and unsigned Windows runtime DLLs.
- **CrossPaste** actually solves the hard OS-level systems problems (Win32 `WM_CLIPBOARDUPDATE`, macOS Swift lazy file provisioning + `_setPreventsActivation:`, Wayland data-control, 7 multi-representation types, OCR, CLI, MCP, SPAKE2-P256 pairing) — and ships it free and AGPL-3.0 open-source.

### Syncra's 4 Practical User Advantages (All Consequences of Cloud Hosting, Not Technical Breakthroughs)
1. **Works across different networks (Internet / cellular / work ↔ home)** without setting up Tailscale or a VPN, and without corporate Wi-Fi AP isolation blocking mDNS/port `13129`.
2. **Async delivery when devices aren't online together** — copy on your phone while away, turn it off, and the item is still waiting when you open your laptop hours later.
3. **Zero-install Web App + zero-pairing onboarding** — Google login works immediately (including on locked-down work/school machines where you cannot install apps or open firewall ports).
4. **Global delete & pin sync** — deleting or pinning an item propagates to all devices, whereas CrossPaste keeps deletes, pins, tags, and edits strictly local.

### CrossPaste Caveats Not to Overlook
- Sync encryption is **OFF by default** (`enableEncryptSync = false`), with **no TLS** anywhere on `:13129`.
- When enabled, sync encryption uses raw static ECDH P-256 → **AES-256-CBC** with **no HKDF, no AEAD/MAC, and no forward secrecy**.
- The `toggle_encrypt` shortcut has a **key-name mismatch bug** (writes `"isEncryptSync"` instead of `enableEncryptSync`).
- Local SQLite database (`SecureDatabase`) is **plaintext at rest** (no SQLCipher), and the built-in MCP server (`127.0.0.1:13130`) has **zero authentication**.

### The Strategic Takeaway for `UniSync`
Syncra proves users will pay for **zero-friction cloud convenience** even when desktop engineering is barebones. Combining **CrossPaste's native OS clipboard/file/auto-paste craft** with **real E2EE on by default** and an **optional zero-knowledge cloud relay + web client** beats both decisively.
