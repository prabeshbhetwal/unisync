# Forensic Reverse Engineering Report: Syncra macOS Desktop (`Syncra-macOS-arm64.dmg` / `v1.0.67`)

**Target:** Syncra by Nomad Devs LLC (`com.syncraapp.syncra`, `syncraapp.com`)  
**Analyzed Artifact:** `/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/downloads/syncra/Syncra-macOS-arm64.dmg`  
**DMG Size / SHA-256:** `141,586,567` bytes / `5cc1751ecc54bd2242cd26b63ceb9a1cff1fdac546e6dbc60190f857bbbf4b08`  
**Extracted Bundle:** `/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/extracted/syncra-mac/Syncra.app`  
**Extracted ASAR Root:** `/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/extracted/syncra-mac/asar-extracted`  
**Analysis Mode:** Static-only extraction and inspection (`Syncra.app` was never executed or installed; DMG mounted read-only as `/Volumes/Syncra 1.0.67-arm64`, copied, and detached).

---

## Executive Summary & Provenance Classification

### Key Takeaways
1. **Architecture:** Syncra Desktop (`1.0.67`) is an **Electron `39.8.10`** (`Chromium 142.0.7444.265`, `Node v22.22.1`) application wrapping an **Angular `21.2.16`** SPA (`dist/desktop/browser/`) served locally over **Express `5.2.1`** on `http://localhost:49157` (not `file://` and not remote `https://app.syncraapp.com`).
2. **Clipboard Monitoring:** Despite shipping `clipboard-event` (`clipboard-event-handler-mac`, an unused x86_64 Swift Mach-O binary), `clipboardy`, `applescript`, and `electron-store` inside `node_modules/`, the shipped main process **does not import any of them**. Background monitoring uses a **`500 ms` `setInterval`** polling Electron's `clipboard.readText()` in `ClipboardMonitorService`, capturing **plain text only** in the background while checking five OS password-manager concealment formats (`org.nspasteboard.ConcealedType`, `org.nspasteboard.TransientType`, etc.). Images and files are only captured via on-demand UI actions (Paste button, `Cmd+V` inside the window, file input, or drag-and-drop).
3. **Cryptography Audit (Critical Finding):** **Syncra performs zero client-side or end-to-end encryption.** Although the renderer's `ConfigService` fallback metadata advertises `"secure_encryption"` in the Premium feature array, neither the Electron main process nor the Angular renderer invokes `crypto.subtle`, Node `crypto` ciphers, `electron.safeStorage`, or any custom encryption/KDF. All clipboard text is stored as plaintext UTF-8 in Cloud Firestore (`users/{uid}/clipboard_items/{id}.content`), and all images/files are uploaded unencrypted to Firebase Cloud Storage (`starlight-d1ce7.firebasestorage.app`).
4. **Electron Security Posture:** While `BrowserWindow` instances enforce `contextIsolation: true`, `nodeIntegration: false`, `sandbox: true`, strict Express CSP headers, and IPC channel whitelisting, **all eight `@electron/fuses` v1 flags remain at their default unhardened values (`10110001`)**: `RunAsNode`, `NodeOptions`, `NodeCliInspect`, and `GrantFileProtocolExtraPrivileges` are **enabled**, while `CookieEncryption`, `EmbeddedAsarIntegrityValidation`, and `OnlyLoadAppFromAsar` are **disabled**. Additionally, all signed Mach-O bundles carry `com.apple.security.cs.allow-dyld-environment-variables = true`.
5. **Backend & Billing:** Syncra uses Firebase project `starlight-d1ce7` (Firestore, Auth, Cloud Storage, Cloud Functions in `us-central1`, and Google Analytics `G-YN4W0N9VM9`). Desktop has **no billing/checkout integration**: upgrades are mobile-only (iOS/Android IAP syncing via Firestore `entitlements/{uid}`), though promo and referral codes can be redeemed via Cloud Functions (`redeemPromoCode`, `redeemReferralCode`).

### Evidence Index (REA Canonical Evidence JSONs)

All canonical Evidence artifacts are stored under `/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/research/evidence/`:

| Artifact File | REA Operation | Evidence ID | Subject / Scope |
|---|---|---|---|
| [syncra-mac-inspect-artifact.json](file:///Users/prabeshbhetwal/Desktop/People/Prabesh%20Bhetwal/Development/AI%20Projects/UniSync/research/evidence/syncra-mac-inspect-artifact.json) | `inspect_artifact` | `ev_6cfd889264bc56edcf0dfa0046f32dad8aa4d6c5b936a0309f348e75e72b4f00` | `Syncra.app` (`directory`, SHA-256 `205210c51eb8bc50c123b8b39838f38fc4dd5d8603de5fc72186674af04df8d3`, `--integrity-policy record-and-continue`) |
| [syncra-mac-inspect-plist.json](file:///Users/prabeshbhetwal/Desktop/People/Prabesh%20Bhetwal/Development/AI%20Projects/UniSync/research/evidence/syncra-mac-inspect-plist.json) | `inspect_plist` | `ev_342659c6962cbf00cf784f34133548fa7aee9d63cfd13eb2009056f3af2042d1` | `Syncra.app/Contents/Info.plist` (32 entries parsed) |
| [syncra-mac-inspect-signature.json](file:///Users/prabeshbhetwal/Desktop/People/Prabesh%20Bhetwal/Development/AI%20Projects/UniSync/research/evidence/syncra-mac-inspect-signature.json) | `inspect_signature` | `ev_5e78736564eade098a8f6649e6fc48237d95ef54b15915e18a64813e36aa680c` | `Contents/MacOS/Syncra` (`arm64`, SHA-256 `f499689b698cb658366c777cfce00da010ae49f7ca41fb251a749aa71c58d21b`) |
| [syncra-mac-inspect-macho.json](file:///Users/prabeshbhetwal/Desktop/People/Prabesh%20Bhetwal/Development/AI%20Projects/UniSync/research/evidence/syncra-mac-inspect-macho.json) | `inspect_macho` | `ev_b268b404e08bec23d2d8f41bd2409414fa17af21e4c5cba67884648ab1767c47` | `Contents/MacOS/Syncra` Mach-O headers, segments, imports, exports |
| [syncra-mac-trace-dylib.json](file:///Users/prabeshbhetwal/Desktop/People/Prabesh%20Bhetwal/Development/AI%20Projects/UniSync/research/evidence/syncra-mac-trace-dylib.json) | `trace_dylib_resolution` | `ev_4e31874df6c7ba2069da48978f755c17b66f192206551cca7efddb4b274257a6` | Full bundle dyld graph (8 roots, 13 images, 519 edges, 17 findings) |
| [syncra-mac-extract-asar.json](file:///Users/prabeshbhetwal/Desktop/People/Prabesh%20Bhetwal/Development/AI%20Projects/UniSync/research/evidence/syncra-mac-extract-asar.json) | `extract_artifact` | `ev_4f9baee36b319512b1bc3e253bbb9d2eaa0330136a6906098a0fe22dd044bdcb` | `Contents/Resources/app.asar` (9,366 artifacts extracted; 1 integrity contradiction `ic_4c81f931...`) |
| [syncra-mac-analyze-js-app.json](file:///Users/prabeshbhetwal/Desktop/People/Prabesh%20Bhetwal/Development/AI%20Projects/UniSync/research/evidence/syncra-mac-analyze-js-app.json) | `analyze_javascript_application` | `ev_da43f6a33a84709178172a469b119685c0eecba45bc19f3356d5f1e498b98108` | `app.asar` (8,915 relevant files, 5,193 parsed JS files, 6,351,414 AST nodes, 14,675 findings) |
| [syncra-mac-ceh-macho.json](file:///Users/prabeshbhetwal/Desktop/People/Prabesh%20Bhetwal/Development/AI%20Projects/UniSync/research/evidence/syncra-mac-ceh-macho.json) | `inspect_macho` | `ev_9998a68849b67439d312c77c9d81e162bb8834ee3b97e30e4900e3b68202a9cd` | `clipboard-event-handler-mac` (`x86_64`, SHA-256 `0f517484b923a9448082e8f04e0fff5953a07502915f1f78a8e868e3bc5afa8d`) |
| [syncra-mac-ceh-signature.json](file:///Users/prabeshbhetwal/Desktop/People/Prabesh%20Bhetwal/Development/AI%20Projects/UniSync/research/evidence/syncra-mac-ceh-signature.json) | `inspect_signature` | `ev_8c4cd365d6425095aa0c15086d156fa3a571e9c1f1d5f9fcd320a2f399635491` | `clipboard-event-handler-mac` signature & entitlements |

**Methodology Separation:**
- **(a) REA Evidence-backed observations:** Findings directly recorded in the `ev_*` JSON files above.
- **(b) Native tool observations:** Direct readings from `codesign`, `spctl`, `plutil`, `otool`, `xcrun objdump`, `nm`, `shasum`, and direct source inspection of the extracted unminified main-process JS, Swift source, HTML, and pretty-printed Angular chunks.
- **(c) Inferences:** Explicitly labeled where architectural intent or server-side behavior is deduced from client code.
- **(d) Unresolved gaps:** Documented explicitly at the end of the report (including Hopper/Wakaru provider path mismatches and server-side Firestore rules/Cloud Functions).

---

## 1. DMG & App Bundle Identity, Signing, Entitlements & Electron/Framework Fingerprint

### 1.1 DMG & Bundle Overview (Native Tool Observations)
Mounting `Syncra-macOS-arm64.dmg` read-only mounted volume `Syncra 1.0.67-arm64` containing:
- `Syncra.app` (timestamp `Nov 24 17:56`, copied to `.rea-cache/extracted/syncra-mac/Syncra.app`)
- `Applications -> /Applications` (symlink)
- `.VolumeIcon.icns` (`236,995` bytes), `.background.tiff` (`37,298` bytes), `.DS_Store` (`16,388` bytes)

### 1.2 Complete `Info.plist` Dump (`ev_342659c6...` & `plutil`)
All 32 keys in `Syncra.app/Contents/Info.plist`:

| Key | Value |
|---|---|
| `CFBundleDisplayName` | `Syncra` |
| `CFBundleExecutable` | `Syncra` |
| `CFBundleIconFile` | `icon.icns` |
| `CFBundleIdentifier` | `com.syncraapp.syncra` |
| `CFBundleInfoDictionaryVersion` | `6.0` |
| `CFBundleName` | `Syncra` |
| `CFBundlePackageType` | `APPL` |
| `CFBundleShortVersionString` | `1.0.67` |
| `CFBundleVersion` | `1.0.67` |
| `DTCompiler` | `com.apple.compilers.llvm.clang.1_0` |
| `DTSDKBuild` | `24F74` |
| `DTSDKName` | `macosx15.5` |
| `DTXcode` | `1640` |
| `DTXcodeBuild` | `16F6` |
| `ElectronAsarIntegrity` | `{"Resources/app.asar": {"algorithm": "SHA256", "hash": "c99f5606f121e5af3bfc8fc61f93e6802c9f5f41e9c45b609f035ed1cab96534"}}` |
| `LSApplicationCategoryType` | `public.app-category.productivity` |
| `LSEnvironment` | `{"MallocNanoZone": "0"}` |
| `LSMinimumSystemVersion` | `12.0` |
| `NSAppTransportSecurity` | `NSAllowsArbitraryLoads = true`, `NSAllowsLocalNetworking = true`, `NSExceptionDomains` for `127.0.0.1` and `localhost` (`NSTemporaryExceptionAllowsInsecureHTTPLoads = true`, `NSTemporaryExceptionMinimumTLSVersion = "1.0"`) |
| `NSAudioCaptureUsageDescription` | `This app needs access to audio capture` |
| `NSBluetoothAlwaysUsageDescription` | `This app needs access to Bluetooth` |
| `NSBluetoothPeripheralUsageDescription` | `This app needs access to Bluetooth` |
| `NSCameraUsageDescription` | `This app needs access to the camera` |
| `NSMicrophoneUsageDescription` | `This app needs access to the microphone` |
| `NSHighResolutionCapable` | `true` |
| `NSHumanReadableCopyright` | `Copyright © 2026 Nomad Devs LLC` |
| `NSMainNibFile` | `MainMenu` |
| `NSPrefersDisplaySafeAreaCompatibilityMode` | `false` |
| `NSPrincipalClass` | `AtomApplication` |
| `NSQuitAlwaysKeepsWindows` | `false` |
| `NSRequiresAquaSystemAppearance` | `false` |
| `NSSupportsAutomaticGraphicsSwitching` | `true` |

**Notable Plist Observations:**
- **No `LSUIElement`:** The main `Syncra.app` does **not** set `LSUIElement = true` (it appears in the Dock and shows a Dock unread badge via `app.setBadgeCount`). All four `Syncra Helper*.app` bundles do set `LSUIElement = true`.
- **No `CFBundleURLTypes` / Deep Links:** No custom URL scheme (e.g., `syncra://`) is registered.
- **No `NSAppleEventsUsageDescription`:** No AppleEvents permission prompt string is declared.
- **Default Electron Privacy Strings:** Camera, Microphone, Audio Capture, and Bluetooth strings are boilerplate Electron defaults; none are used in Syncra's JS code.
- **Permissive ATS:** `NSAllowsArbitraryLoads = true` disables App Transport Security globally for native URL sessions, though localhost exceptions are also explicitly listed (needed for the local Express server).

### 1.3 Code Signing, Notarization & Entitlements (`ev_5e787365...`, `codesign`, `spctl`)
- **Authority Chain:**
  1. `Developer ID Application: Nomad Devs LLC (L92XY9AC2H)`
  2. `Developer ID Certification Authority`
  3. `Apple Root CA`
- **Team ID:** `L92XY9AC2H`
- **Signing Timestamp:** `24 Nov 2026 at 5:58:12 pm` (helpers at `5:58:10 pm`, `clipboard-event-handler-mac` at `5:57:26 pm`)
- **Hardened Runtime:** Enabled (`flags=0x10000(runtime)`, `Runtime Version=26.0.0` on `Syncra` and helpers; `11.1.0` on `clipboard-event-handler-mac`).
- **Notarization:** Stapled (`Notarization Ticket=stapled`); `spctl -a -vvv -t exec` returns `accepted`, `source=Notarized Developer ID`.
- **Sealed Resources:** `CodeResources` v2, 13 rules, 68 files; `cdhash`: `29d3f9804fa794116eb0dc327de8061abbbd80d6`.
- **Entitlements (identical across `Syncra.app` and all 4 `Syncra Helper*.app` bundles + `clipboard-event-handler-mac`):**
  - `com.apple.security.cs.allow-dyld-environment-variables`: `true` (**security warning:** permits `DYLD_*` injection under Hardened Runtime if library validation were disabled or for same-Team/unsigned interactions)
  - `com.apple.security.cs.allow-jit`: `true`
  - `com.apple.security.cs.allow-unsigned-executable-memory`: `true`
  - `com.apple.security.network.client`: `true`
  - `com.apple.security.network.server`: `true` (required for `localhost` Express server)

### 1.4 Electron, Chromium, Node & Framework Fingerprint
Extracted from `Electron Framework.framework` strings and embedded `Info.plist` files:
- **Electron:** `39.8.10` (`CFBundleVersion: 39.8.10`)
- **Chromium:** `142.0.7444.265`
- **Node.js:** `v22.22.1`
- **Squirrel.framework:** `CFBundleShortVersionString: 1.0`, `CFBundleVersion: 1` (`ShipIt` arm64 binary)
- **Mantle.framework:** `1.0` (`0.0.0`)
- **ReactiveObjC.framework:** `3.1.0` (`0.0.0`)
- **Main Executable (`Contents/MacOS/Syncra`):** `53,232` bytes, `Mach-O thin (arm64)`, `UUID: 4C4C44E2-5555-3144-A1E4-96FF6D8E37B0`, `minos: 12.0`, `sdk: 26.0` (`ev_b268b404...`).

### 1.5 `@electron/fuses` Audit (Binary Sentinel + ARM64 Disassembly Verification)
In `Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework`:
- Fuse sentinel `dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX` located at file offset `0x91dcab6`, followed by version `\x01`, fuse count `\x08`, and ASCII bitmap **`10110001`** at `0x91dcad8`–`0x91dcadf`.
- Verified via `xcrun objdump -d` on all eight exported `electron::fuses::Is*Enabled()` functions (`0x271d948`–`0x271d9d4`), each executing `adrp x8, 0x91dc000; ldrb w8, [x8, #0xad8..#0xadf]; cmp w8, #0x31; cset w0, eq`:

| Index | Address (`0x91dc...`) | Symbol | Observed Byte | State | Security Implication |
|---|---|---|---|---|---|
| `0` | `0xad8` | `IsRunAsNodeEnabled` | `'1'` (`0x31`) | **ENABLED** | `ELECTRON_RUN_AS_NODE=1` executes arbitrary JS via the signed `Syncra` binary (confirmed in `Syncra` `_main` disassembly at `0x100000478`–`0x1000004bc`). |
| `1` | `0xad9` | `IsCookieEncryptionEnabled` | `'0'` (`0x30`) | **DISABLED** | Chromium session cookies are not OS-keychain encrypted via Electron fuse. |
| `2` | `0xada` | `IsNodeOptionsEnabled` | `'1'` (`0x31`) | **ENABLED** | `NODE_OPTIONS` environment variable is honored. |
| `3` | `0xadb` | `IsNodeCliInspectEnabled` | `'1'` (`0x31`) | **ENABLED** | `--inspect` / `--inspect-brk` Node debugging flags are accepted. |
| `4` | `0xadc` | `IsEmbeddedAsarIntegrityValidationEnabled` | `'0'` (`0x30`) | **DISABLED** | Even though `Info.plist` declares `ElectronAsarIntegrity` (`c99f5606...`), Electron's ASAR integrity validation fuse is **turned off**! |
| `5` | `0xadd` | `IsOnlyLoadAppFromAsarEnabled` | `'0'` (`0x30`) | **DISABLED** | Electron will load an unpacked `Resources/app/` folder if present before `app.asar`. |
| `6` | `0xade` | `IsLoadBrowserProcessSpecificV8SnapshotEnabled` | `'0'` (`0x30`) | **DISABLED** | Standard single V8 snapshot. |
| `7` | `0xadf` | `IsGrantFileProtocolExtraPrivilegesEnabled` | `'1'` (`0x31`) | **ENABLED** | `file://` protocol retains extra privileges (relevant for `picker.html` and `pdfWindow.loadFile`). |

### 1.6 `Contents/Resources/` Complete Tree & Integrity Contradiction
`Syncra.app/Contents/Resources/` contains:
- `app.asar` (`139,431,086` bytes; raw file SHA-256: `b2ea17bad0fe7ec1701099634cbde14db75506fe92e9e91d40f043bf3b078d70`; `ElectronAsarIntegrity` header hash in `Info.plist`: `c99f5606f121e5af3bfc8fc61f93e6802c9f5f41e9c45b609f035ed1cab96534`)
- `app-update.yml` (`131` bytes)
- `icon.icns` (`236,995` bytes)
- `47` Chromium/Electron `.lproj` localization directories (`af.lproj` through `zh_TW.lproj`)
- `assets/`:
  - `assets/picker/picker.html` (`7,146` bytes)
  - `assets/images/app_icon.png` (`51,505` bytes)
  - `assets/images/app_icon_transparent_bg.png` (`106,896` bytes)
  - `assets/icons/tray/icon.png` (`2,837` bytes), `icon-16x16.png` (`1,520` bytes), `icon-template.png` (`1,755` bytes), `iconTemplate.png` (`538` bytes), `iconTemplate@2x.png` (`1,542` bytes)
- `app.asar.unpacked/`:
  - `dist/desktop/browser/*` (the complete Angular SPA: `index.html`, `styles-YSTXTRDW.css`, `main-G3LROKQC.js`, `21` `chunk-*.js` files, `favicon.ico`, `images/*`, `icons/tray/*`)
  - `node_modules/clipboard-event/*` (including `platform/clipboard-event-handler-mac`, `clipboard-event-handler-mac.swift`, `clipboard-event-handler-linux`, `clipboard-event-handler-linux.c`, `clipboard-event-handler-win32.cs`, `index.js`, `index.cjs`, `package.json`, `LICENSE`)
  - `node_modules/clipboardy/*` (including `index.js`, `browser.js`, `lib/{macos,linux,wayland,windows,termux}.js`, `fallbacks/linux/xsel`)

**REA Integrity Contradiction (`ic_4c81f9310dcd2178b97a0e79db8040cbdf12bcf846934403efcf3e4ccd08074b` in `ev_6cfd8892...` & `ev_4f9baee3...`):**
- `app.asar` header declares `node_modules/clipboard-event/platform/clipboard-event-handler-mac` as `unpacked: true` with SHA-256 `be6c87140b62e146d6d035d94cdfcef75fca9a7849cc67077746babb357000c9`.
- The actual unpacked binary on disk has SHA-256 `0f517484b923a9448082e8f04e0fff5953a07502915f1f78a8e868e3bc5afa8d` because `electron-builder` code-signed `clipboard-event-handler-mac` (timestamp `17:57:26`) **after** building the `app.asar` archive.

**`trace-dylib-resolution` (`ev_4e31874d...`):**
- Analyzed 8 Mach-O roots (`Syncra`, 4 `Syncra Helper*` binaries, `chrome_crashpad_handler`, `ShipIt`, and `clipboard-event-handler-mac`) across 13 images and 519 dyld edges.
- Emitted 17 `earlier-rpath-candidate-absent` informational findings (standard Electron `@rpath` search checking `Electron Framework.framework/Libraries/` and `Squirrel.framework/Resources/../../` before `Contents/Frameworks/`).

---

## 2. Complete `app.asar` Extraction, Main Process & Preload Reconstruction

### 2.1 REA Static JS Reconstruction (`ev_4f9baee3...`, `ev_da43f6a3...`)
- `rea extract-artifact` materialized **9,366** regular files from `app.asar`.
- `rea analyze-javascript-application` scanned **8,915** relevant files (`137,631,616` bytes), parsed **5,193** JS files (`6,351,414` AST nodes), recorded **14,675** static findings (and `35` parse failures inside third-party `node_modules` such as ESM/TS artifacts), and summarized:
  - `4` BrowserWindow-related sites, `7` explicit `webPreferences` records, `2` `contextBridge` APIs (`window.electron`, `window.picker`), `8` top-level exposed API members (`send`, `on`, `invoke` on `electron`; `platform`, `onItems`, `onReset`, `select`, `close` on `picker`), `41` IPC operations (`35` literal channels).

### 2.2 `package.json` Metadata
```json
{
  "name": "syncra",
  "version": "1.0.67",
  "description": "Syncra Desktop - Clipboard Sync",
  "homepage": "https://github.com/prabhaskumra/starlight",
  "author": { "name": "Nomad Devs LLC", "email": "support@nomaddevs.net" },
  "main": "dist/electron/main.js",
  "private": true,
  "packageManager": "npm@11.4.2",
  "dependencies": {
    "@angular/common": "^21.2.16",
    "@angular/compiler": "^21.2.16",
    "@angular/core": "^21.2.16",
    "@angular/fire": "^20.0.1",
    "@angular/forms": "^21.2.16",
    "@angular/platform-browser": "^21.2.16",
    "@angular/router": "^21.2.16",
    "@ng-icons/core": "^33.0.0",
    "@ng-icons/heroicons": "^33.0.0",
    "auto-launch": "^5.0.6",
    "browser-image-compression": "^2.0.2",
    "clipboard-event": "^1.6.0",
    "clipboardy": "^5.0.2",
    "electron-store": "^11.0.2",
    "electron-updater": "^6.6.2",
    "express": "^5.2.1",
    "firebase": "^11.10.0",
    "heic2any": "^0.0.4",
    "rxjs": "~7.8.0",
    "tslib": "^2.3.0"
  }
}
```
Note: `package.json` reveals the internal project name/GitHub slug **`starlight`** (`github.com/prabhaskumra/starlight`), matching Firebase project ID `starlight-d1ce7`.

### 2.3 Main Process File Inventory (`dist/electron/`)
All main-process files are TypeScript-compiled CommonJS modules with original comments preserved:

| File | Size | Purpose |
|---|---|---|
| `dist/electron/main.js` | `32,295 B` (806 lines) | Express static server, single-instance lock, `mainWindow` & `pdfWindow`, auto-updater & silent idle installer, all 29 `ipcMain.handle` handlers |
| `dist/electron/main-test.js` | `674 B` (17 lines) | Dead dev smoke-test script (`win.loadURL('https://electronjs.org')`) |
| `dist/electron/preload.js` | `4,567 B` (98 lines) | `contextBridge.exposeInMainWorld('electron', ...)` with channel whitelists |
| `dist/electron/picker-preload.js` | `841 B` (18 lines) | `contextBridge.exposeInMainWorld('picker', ...)` for Quick Paste window |
| `dist/electron/update-policy.js` | `899 B` (21 lines) | Pure `shouldAutoInstall(state)` helper (`AUTO_INSTALL_IDLE_SECONDS = 120`) |
| `dist/electron/services/clipboard-monitor.service.js` | `4,434 B` (124 lines) | 500ms `clipboard.readText()` polling & sensitive format filter |
| `dist/electron/services/picker.service.js` | `6,825 B` (174 lines) | Quick Paste floating macOS `panel` window + `picker-select` / `picker-close` IPC |
| `dist/electron/services/tray.service.js` | `10,376 B` (260 lines) | macOS menu bar tray icon, unread count badge, Quick Paste, Pause syncing, 8 Recent items |
| `dist/electron/services/shortcuts.service.js` | `7,340 B` (183 lines) | Global shortcut registration (`CommandOrControl+Alt+V`), validation, `userData/shortcuts.json` |
| `dist/electron/services/auto-launch.service.js` | `2,054 B` (70 lines) | `auto-launch` wrapper (`name: 'Syncra'`, `isHidden: true`) + `app.getLoginItemSettings().wasOpenedAtLogin` |
| `dist/electron/services/context-menu.service.js` | `5,017 B` (145 lines) | Native right-click menus (`clipboard-item`, `clipboard-list`, `text-field`) |
| `dist/electron/services/notification.service.js` | `3,682 B` (121 lines) | Electron `Notification` wrapper (`showClipboardSynced`, `showItemAdded`, `showSyncError`, etc.) |
| `dist/electron/services/recent-items.service.js` | `2,552 B` (70 lines) | Validated in-memory cache of up to 100 recent items (`MAX_CONTENT_CHARS = 200,000`) |

### 2.4 Window Creation, Local Express Server & `webPreferences` Security Posture

Syncra **does not load `https://app.syncraapp.com` and does not load `file://` for the main UI**. Instead, `startLocalServer()` (`main.js:20-71`) launches an Express `5.2.1` server bound strictly to `'localhost'` starting at port `49157` (incrementing by 1 on `error`, or falling back to port `0`), serving static files from `process.resourcesPath/app.asar.unpacked/dist/desktop/browser` with SPA fallback to `index.html`.

**HTTP Security Headers (`main.js:26-48`):**
- `Content-Security-Policy`:
  - `default-src 'self'`
  - `script-src 'self' https://apis.google.com https://www.googletagmanager.com`
  - `style-src 'self' 'unsafe-inline' https://fonts.googleapis.com`
  - `img-src 'self' data: blob: https://firebasestorage.googleapis.com https://storage.googleapis.com https://www.google-analytics.com https://*.google-analytics.com`
  - `connect-src 'self' https://*.googleapis.com https://*.firebaseio.com wss://*.firebaseio.com https://*.cloudfunctions.net https://identitytoolkit.googleapis.com https://securetoken.googleapis.com https://www.google-analytics.com https://*.google-analytics.com https://*.analytics.google.com https://www.googletagmanager.com`
  - `font-src 'self' data: https://fonts.gstatic.com`
  - `worker-src 'self' blob:`
  - `frame-src 'self' https://starlight-d1ce7.firebaseapp.com https://*.firebaseapp.com https://accounts.google.com https://apis.google.com`
  - `object-src 'none'`, `base-uri 'self'`, `form-action 'self'`
- `X-Content-Type-Options: nosniff`
- `X-Frame-Options: DENY`
- `Referrer-Policy: no-referrer`

*(CSP Bug Observed in Renderer: `browser-image-compression@2.0.2` in `chunk-KY753WJ6.js` attempts `self.importScripts("https://cdn.jsdelivr.net/npm/browser-image-compression@2.0.2/dist/browser-image-compression.js")` inside a `blob:` Web Worker; because `cdn.jsdelivr.net` is not in `script-src`, the worker fails and silently falls back to main-thread compression `xa(o, r)`.)*

**All Three `BrowserWindow` Configurations:**

| Window | Origin / Content | `webPreferences` | Navigation / Popup Guards |
|---|---|---|---|
| `mainWindow` (`main.js:94-163`) | `http://localhost:${localPort}` (dev: `:4200`) | `preload: dist/electron/preload.js`, `contextIsolation: true`, `nodeIntegration: false`, `sandbox: true` | `will-navigate` blocks non-localhost & calls `openExternalIfSafe` (`http:`/`https:` only). `setWindowOpenHandler` allows `isAuthPopupUrl` (`starlight-d1ce7.firebaseapp.com`, `*.firebaseapp.com`, `accounts.google.com`, `apis.google.com`), denies & forwards others to `openExternalIfSafe`. Close hides window unless `isQuitting === true`. |
| `pickerWindow` (`picker.service.js:122-166`) | `loadFile(Resources/assets/picker/picker.html)` | `preload: dist/electron/picker-preload.js`, `contextIsolation: true`, `nodeIntegration: false`, `sandbox: true` | `will-navigate` unconditionally `preventDefault()`. `setWindowOpenHandler` returns `{ action: 'deny' }`. macOS `type: 'panel'`, `alwaysOnTop: 'pop-up-menu'`, `visibleOnAllWorkspaces(true, { visibleOnFullScreen: true, skipTransformProcessType: true })`. Hides on `blur`. `picker.html` has `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'">` and renders clipboard previews via `textContent` only. |
| `pdfWindow` (`main.js:766-795`) | `loadFile(os.tmpdir()/syncra-pdf-XXXXXX/<safe>.pdf)` | `sandbox: true`, `nodeIntegration: false`, `contextIsolation: true` (no preload) | Fetches PDF in main process via `net.fetch(url)` only if `isAllowedUrl(url)` (`https:` and host ends with `.googleapis.com` or `.firebasestorage.app`), writes `0o600` temp file, deletes temp dir on `closed`. |

### 2.5 Complete IPC & `contextBridge` Surface

#### A. `window.electron` (`preload.js`)
Exposed methods:
- `send(channel, data)`
- `on(channel, callback)` -> returns unsubscribe function `() => ipcRenderer.removeListener(channel, subscription)`
- `invoke(channel, data)` -> returns Promise (rejects with `Error('Invalid channel: ...')` if not whitelisted)

**Complete IPC Channel Matrix:**

| Channel | Direction | Preload Whitelist | Main Handler / Sender | Arguments & Return Shape | Renderer Callers / Listeners |
|---|---|---|---|---|---|
| `get-app-version` | R -> M (`invoke`) | Yes | `main.js:283` | `()` -> `string` (`"1.0.67"`) | `AppRoot`, `DeviceService`, `PopupService`, `SettingsComponent`, `ElectronService` |
| `read-clipboard-text` | R -> M (`invoke`) | Yes | `main.js:288` | `()` -> `string` (`clipboard.readText() \|\| ''`) | `ClipboardListComponent` (`refreshClipboardPreview`, `lightningPaste`) |
| `read-clipboard-image` | R -> M (`invoke`) | Yes | `main.js:302` | `(opts?: { full?: boolean })` -> `null \| { png: Buffer, width, height } \| { thumbnail: string (dataURL), width, height }`; returns `null` if `text/uri-list` format is present | `ClipboardListComponent` (`refreshClipboardPreview`, `lightningPaste`) |
| `write-clipboard` | R -> M (`invoke`) | Yes | `main.js:346` | `(content: string)` -> `{ success: boolean, error?: string }` | `ElectronService.writeToClipboard` (`ClipboardListComponent.copyToClipboard`) |
| `sync-clipboard` | R -> M (`invoke`) | Yes | `main.js:356` | `()` -> `{ success: boolean, error?: string }` (runs `clipboardMonitor.manualCheck()`) | `SyncManager.checkClipboard()` (on `focus` / `visibilitychange`) |
| `set-auto-launch` | R -> M (`invoke`) | Yes | `main.js:322` | `(enabled: boolean)` -> `{ success: boolean, error?: string }` | `ElectronService.setAutoLaunch` (`SettingsComponent`) |
| `get-auto-launch-status` | R -> M (`invoke`) | Yes | `main.js:337` | `()` -> `boolean` | `ElectronService.getAutoLaunchStatus` (`SettingsComponent`) |
| `show-window` | R -> M (`invoke`) | Yes | `main.js:366` | `()` -> `void` | `ElectronService.showWindow` |
| `hide-window` | R -> M (`invoke`) | Yes | `main.js:372` | `()` -> `void` | `ElectronService.hideWindow` |
| `minimize-window` | R -> M (`invoke`) | Yes | `main.js:377` | `()` -> `void` | `TitlebarComponent` |
| `maximize-window` | R -> M (`invoke`) | Yes | `main.js:382` | `()` -> `void` | `TitlebarComponent` |
| `close-window` | R -> M (`invoke`) | Yes | `main.js:392` | `()` -> `void` (triggers `close` -> hides unless quitting) | `TitlebarComponent` |
| `is-maximized` | R -> M (`invoke`) | Yes | `main.js:397` | `()` -> `boolean` | `TitlebarComponent` |
| `get-platform` | R -> M (`invoke`) | Yes | `main.js:400` | `()` -> `NodeJS.Platform` (`"darwin"`) | `TitlebarComponent`, `MainLayoutComponent`, `ClipboardListComponent` |
| `show-context-menu` | R -> M (`invoke`) | Yes | `main.js:403` | `({ menuType: 'clipboard-item'\|'clipboard-list'\|'text-field', itemId?, text?, url?, image?, file?, isPinned?, canCopy?, canPin?, canDelete? })` -> `void` | `ElectronService.showContextMenu` |
| `show-notification` | R -> M (`invoke`) | Yes | `main.js:421` | `({ title, body, icon?, silent?, urgency?, actions? })` -> `void` | `ClipboardListComponent`, `NotificationBellComponent` |
| `update-tray-unread` | R -> M (`invoke`) | Yes | `main.js:426` | `(count: number)` -> `void` | `NotificationBellComponent` |
| `update-recent-items` | R -> M (`invoke`) | Yes | `main.js:432` | `(items: RecentItem[])` -> `void` (**sender checked:** `event.sender === mainWindow.webContents`) | `RecentItemsBridge` (every 300ms debounced Firestore emission, up to 100 items) |
| `update-sync-state` | R -> M (`invoke`) | Yes | `main.js:444` | `({ autoSync: boolean })` -> `void` (**sender checked**) | `DesktopCommands` |
| `get-quick-picker-shortcut` | R -> M (`invoke`) | Yes | `main.js:450` | `()` -> `string` (e.g. `'CommandOrControl+Alt+V'`) | `SettingsComponent` |
| `set-quick-picker-shortcut` | R -> M (`invoke`) | Yes | `main.js:451` | `(accelerator: string)` -> `{ success: boolean, accelerator?: string, error?: string }` (**sender checked**) | `SettingsComponent` |
| `reset-quick-picker-shortcut` | R -> M (`invoke`) | Yes | `main.js:459` | `()` -> `{ success: boolean, accelerator?: string, error?: string }` (**sender checked**) | `SettingsComponent` |
| `suspend-quick-picker-shortcut` | R -> M (`invoke`) | Yes | `main.js:467` | `(suspend: boolean)` -> `void` (**sender checked**) | `SettingsComponent` |
| `check-for-updates` | R -> M (`invoke`) | Yes | `main.js:609` | `()` -> `{ available?: boolean, message?: string, error?: string }` | `SettingsComponent`, `PopupService` |
| `download-update` | R -> M (`invoke`) | Yes | `main.js:627` | `()` -> `{ success: boolean, error?: string }` | Exposed but unused in Angular UI (auto-downloads) |
| `install-update` | R -> M (`invoke`) | Yes | `main.js:637` | `()` -> `void` (quits & invokes `autoUpdater.quitAndInstall(true, true)`) | `UpdateToastComponent` |
| `copy-image` | R -> M (`invoke`) | Yes | `main.js:726` | `({ url: string })` -> `Promise<void>` (`isAllowedUrl` restricted) | `ClipboardListComponent.copyToClipboard` |
| `download-file` | R -> M (`invoke`) | Yes | `main.js:728` | `({ url: string, filename: string })` -> `Promise<void>` (`isAllowedUrl` restricted, saves to `~/Downloads/<safeFilename>`) | `ClipboardListComponent.downloadItem` |
| `open-external` | R -> M (`invoke`) | Yes | `main.js:756` | `({ url: string })` -> `void` (`http:`/`https:` only) | `ClipboardListComponent.openUrl`, `PopupService` |
| `open-pdf` | R -> M (`invoke`) | Yes | `main.js:766` | `({ url: string, title: string })` -> `Promise<void>` (`isAllowedUrl` restricted) | `ClipboardListComponent.openPdf` |
| `get-settings` | R -> M (`invoke`) | Yes | **NO HANDLER** | Dead whitelist entry | Unused |
| `clipboard-sync` | R -> M (`send`) | Yes | **NO LISTENER** | Dead whitelist entry | Unused |
| `settings-update` | R -> M (`send`) | Yes | **NO LISTENER** | Dead whitelist entry | Unused |
| `clipboard-changed` | M -> R (`on`) | Yes | `clipboard-monitor.service.js:72` | `{ content: string, timestamp: number, source: 'local' }` | `SyncManager` |
| `set-auto-sync` | M -> R (`on`) | Yes | `main.js:202` | `enabled: boolean` | `DesktopCommands` |
| `navigate-to-settings` | M -> R (`on`) | Yes | `tray.service.js:246`, `context-menu.service.js:111` | `void` | `DesktopCommands` |
| `show-about` | M -> R (`on`) | Yes | `tray.service.js:148` | `void` | `DesktopCommands` |
| `open-notifications` | M -> R (`on`) | Yes | `tray.service.js:126` | `void` | `NotificationBellComponent` |
| `clipboard-item-copy` | M -> R (`on`) | Yes | `context-menu.service.js:17` | `{ itemId }` | Dead in Angular UI (no listener found) |
| `clipboard-item-pin` | M -> R (`on`) | Yes | `context-menu.service.js:26` | `{ itemId }` | Dead in Angular UI |
| `clipboard-item-delete` | M -> R (`on`) | Yes | `context-menu.service.js:76` | `{ itemId }` | Dead in Angular UI |
| `clipboard-item-open-url` | M -> R (`on`) | Yes | `context-menu.service.js:46` | `{ itemId, url }` | Dead in Angular UI |
| `clipboard-item-download` | M -> R (`on`) | Yes | `context-menu.service.js:55` | `{ itemId }` | Dead in Angular UI |
| `clipboard-item-share` | M -> R (`on`) | Yes | `context-menu.service.js:65` | `{ itemId }` | Dead in Angular UI |
| `refresh-clipboard` | M -> R (`on`) | Yes | `context-menu.service.js:91` | `void` | Dead in Angular UI |
| `clear-clipboard-except-pinned` | M -> R (`on`) | Yes | `context-menu.service.js:97` | `void` | Dead in Angular UI |
| `clear-clipboard-all` | M -> R (`on`) | Yes | `context-menu.service.js:103` | `void` | Dead in Angular UI |
| `update-available` | M -> R (`on`) | Yes | `main.js:579` | `UpdateInfo` | Unused in Angular UI |
| `update-error` | M -> R (`on`) | Yes | `main.js:587` | `{ message: string }` | Unused in Angular UI |
| `update-download-progress` | M -> R (`on`) | Yes | `main.js:592` | `ProgressInfo` | Unused in Angular UI |
| `update-downloaded` | M -> R (`on`) | Yes | `main.js:597` | `UpdateInfo` | `UpdateToastComponent` |
| `settings-loaded`, `show-quick-popup`, `copy-last-item`, `show-paste-history`, `focus-search` | M -> R (`on`) | Yes | **NO SENDER** | Legacy preload whitelist entries | Legacy |
| `notification-action` | M -> R (`on`) | **NO** (Missing!) | `notification.service.js:42` | `{ index }` | Blocked by preload whitelist |

#### B. `window.picker` (`picker-preload.js`)
Only exposed to `pickerWindow`:
- `platform`: `process.platform`
- `onItems(callback)`: subscribes to `'picker-items'` (`{ id, type, content (truncated to 2000 chars), deviceName, timestamp, isPinned }[]`)
- `onReset(callback)`: subscribes to `'picker-reset'`
- `select(id)`: `ipcRenderer.invoke('picker-select', id)` -> `Promise<boolean>` (sender verified via `isFromPicker`)
- `close()`: `ipcRenderer.invoke('picker-close')` -> `Promise<void>` (sender verified via `isFromPicker`)

### 2.6 Tray, Shortcuts, Auto-Launch, Notifications & Auto-Updater

- **Tray Menu (`tray.service.js`):**
  - Uses `assets/icons/tray/iconTemplate.png` (+ `iconTemplate@2x.png`) with `icon.setTemplateImage(true)`.
  - Menu items: `Show Syncra`, `Quick Paste` (with `registerAccelerator: false` and `80 ms` delay on click so menu dismissal doesn't immediately blur the picker), `Pause syncing` (checkbox synced with renderer `autoSync`), conditional `Notifications (N)` if `unread > 0`, `Recent` list (up to `8` items, first non-empty line truncated to `48` chars, clicking copies via `copyRecentItem(id)`), `Settings`, `About Syncra`, `Quit`.
  - Unread badge updates `tray.setTitle(' N')` (capped at `' 9+'` on macOS) and `app.setBadgeCount(c)`.
- **Global Shortcuts (`shortcuts.service.js`):**
  - Registers a single global hotkey: default `CommandOrControl+Alt+V` (persisted to `app.getPath('userData') + '/shortcuts.json'`).
  - Validator enforces at least one non-Shift modifier (`CommandOrControl`, `Command`, `Control`, `Alt`, `Super`, `Shift`) plus `[A-Z0-9]`, `F1`–`F24`, or `Space`.
  - Toggles `PickerService` (`picker.service.js`).
- **Auto-Launch (`auto-launch.service.js`):**
  - Uses `auto-launch@5.0.6` (`name: 'Syncra'`, `path: app.getPath('exe')`, `isHidden: true`).
  - Checks `app.getLoginItemSettings().wasOpenedAtLogin` to start minimized (`show: false`).
- **Deep Links / Custom Protocols:** **None.** Neither `Info.plist` (`CFBundleURLTypes`) nor `app.setAsDefaultProtocolClient` is present.
- **Notifications (`main.js:165-194`, `notification.service.js`, `NotificationBellComponent`):**
  - On first launch, writes `userData/notification-flag.json` (`{"requested":true}`) and displays a silent `"Syncra is ready"` notification (replacing `electron-store@11.0.2`, which failed to `require()` from CJS because v11 is pure ESM).
  - Live remote clipboard notifications are gated behind **Premium** (`this.isPremium()` in `ClipboardListComponent.checkForRemoteNotifications`) and `localStorage.notifications_enabled !== "false"`.
  - Admin/marketing notifications come from Firestore `users/{uid}/notifications` (`NotificationBellComponent`) and popup campaigns from `getPopup` Cloud Function (`PopupService`).
- **Auto-Updater (`main.js:73-75, 251-259, 499-651`, `update-policy.js`, `app-update.yml`):**
  - `app-update.yml`:
    ```yaml
    provider: generic
    url: https://storage.googleapis.com/starlight-d1ce7-desktop-releases/desktop
    updaterCacheDirName: syncra-updater
    ```
  - `autoDownload: true`, `autoInstallOnAppQuit: true`, polls `autoUpdater.checkForUpdates()` on launch and every **6 hours**.
  - **Silent Idle Auto-Install:** Once `update-downloaded` fires, `startAutoInstallWatch()` checks every `60 s` whether `!quitting && !windowVisible && !pickerVisible && powerMonitor.getSystemIdleTime() >= 120`. When satisfied, it writes `userData/start-hidden-once` (valid for 5 minutes) and executes `autoUpdater.quitAndInstall(true, true)` (relies on Squirrel.Mac / `ShipIt` on macOS). If relaunch hasn't quit within `120 s`, it reverts `isQuitting = false` and deletes the marker.
  - **Signature validation:** Handled natively by `electron-updater` / `Squirrel.framework` (`ShipIt`) against macOS code-signing (`TeamIdentifier: L92XY9AC2H`). No custom Ed25519/custom hash check exists in `main.js`.

---

## 3. Clipboard Monitoring, Reading, Writing, Loop Prevention & Native Modules

### 3.1 Exact Monitoring Mechanism
- **Background Capture (`clipboard-monitor.service.js:24-78`):**
  - Pure JavaScript polling via `setInterval(() => this.checkClipboard(), 500)` (every **500 ms**).
  - Additionally triggered manually via `sync-clipboard` IPC whenever the main window receives `focus` or becomes visible (`visibilitychange`).
  - Calls `electron.clipboard.readText()` directly — **no native addon (`.node`) and no external binary** is invoked.

### 3.2 Supported Clipboard Types
1. **Background Auto-Sync:** **Plain text ONLY** (`clipboard.readText()`).
   - HTML (`readHTML`), RTF (`readRTF`), images (`readImage`), and file URLs (`readBookmark` / `NSFilenamesPboardType`) are **never read** in `ClipboardMonitorService`.
   - When copied text reaches `SyncManager.handleLocalClipboardChange` in the renderer, `chunk-K4BKTVVT.js` classifies it via regex into `"url"`, `"code"`, `"richText"` (only if plain text itself contains HTML tags like `<div...>`), or `"text"`.
2. **On-Demand / Manual Capture (`ClipboardListComponent`):**
   - **Welcome preview & "Paste" button (`lightningPaste`):** First calls `read-clipboard-text`. If empty, calls `read-clipboard-image({ full: true })`. `main.js:304-306` checks `clipboard.availableFormats()` and **returns `null` if `'text/uri-list'` is present** (to avoid mistaking Finder file icons for copied images). Otherwise reads `clipboard.readImage()`, converts to PNG buffer (`image.toPNG()`), and uploads as `Clipboard image <ISO>.png`.
   - **Image processing (`ImageStorageService` in `chunk-KY753WJ6.js`):** Converts `.heic`/`.heif` to JPEG (`quality: 0.92`) using `heic2any@0.0.4`, generates a `600 px` wide JPEG thumbnail (`quality: 0.85`) via `OffscreenCanvas`, and compresses the main image to `maxSizeMB: 1, maxWidthOrHeight: 1920, fileType: "image/jpeg"` via `browser-image-compression@2.0.2`.
   - **DOM `paste` (`Cmd+V`) & Drag-and-Drop / File Picker:** Supports arbitrary files (`uploadFile`) and text (`addPastedText`).
3. **Writing to Clipboard:**
   - **Text (UI Copy / Quick Picker / Tray Recent):** `write-clipboard` IPC or `copyRecentItem` -> `clipboardMonitor.writeToClipboard(content)` -> `electron.clipboard.writeText(content)`.
   - **Images (UI Copy / Quick Picker / Tray Recent):** `copy-image` IPC or `copyRecentItem` -> `copyImageFromUrl(url)` -> validates `isAllowedUrl` (`.googleapis.com` or `.firebasestorage.app`), downloads bytes over `https`, decodes with `nativeImage.createFromBuffer(buffer)`, and calls `clipboard.writeImage(image)`.

### 3.3 Echo / Loop Prevention Algorithm
Syncra avoids clipboard sync loops via **three layers**:
1. **Main Process (`ClipboardMonitorService`):**
   - Stores `this.lastContent = current` (raw string equality, no hashing).
   - Only emits `clipboard-changed` if `current !== this.lastContent && current.trim().length > 0`.
   - `writeToClipboard(content)` sets `this.lastContent = content` immediately after `clipboard.writeText(content)`.
2. **Renderer (`SyncManager` in `main-G3LROKQC.js:219, 268, 252`):**
   - Stores `this.lastSyncedContent`. Ignores incoming `clipboard-changed` events if `!this.syncSettings.autoSync() || e.content === this.lastSyncedContent`.
   - Updates `this.lastSyncedContent = e.content` upon Firestore write or offline-queue insertion.
3. **No Auto-Write of Remote Items:**
   - Remote items received from Firestore `onSnapshot` are **never automatically written to the local macOS `NSPasteboard`**. They appear in the UI, Tray `Recent` menu, and Quick Picker until explicitly clicked by the user. Consequently, no `deviceId` suppression is needed on clipboard write-back (though `checkForRemoteNotifications` filters out `g.deviceName === this.deviceName` to avoid self-notifying).

### 3.4 Password Manager Concealment, Source App Detection & Auto-Paste
- **Password Manager Concealment (`clipboard-monitor.service.js:10-16, 53-63, 80-88`):**
  - Checks `clipboard.has(format)` **before** reading/forwarding text against:
    1. `org.nspasteboard.ConcealedType`
    2. `org.nspasteboard.TransientType`
    3. `ExcludeClipboardContentFromMonitorProcessing`
    4. `Clipboard Viewer Ignore`
    5. `x-kde-passwordManagerHint`
  - When `true`, updates `this.lastContent = current` (so the secret isn't re-checked) and returns without sending `clipboard-changed`.
- **Source App Detection:** **Not implemented.** `deviceName` (default `"Desktop - macOS"`) is attached, not the originating macOS application bundle ID.
- **Auto-Paste (`CGEvent` / AppleScript / `nut.js`):** **Not implemented.** Even though `applescript` is present in `node_modules/`, it is unused. `PickerService` (`picker.service.js:136-139`) relies on `BrowserWindow({ type: 'panel' })` (a non-activating NSPanel on macOS) so selecting an item copies it and hides the panel, returning focus to the user's previous app so the user manually presses `Cmd+V`.

### 3.5 Native / Unpacked Binary Dissection (`clipboard-event-handler-mac` — REA + `otool` Disassembly)
Even though unused at runtime, `app.asar.unpacked/node_modules/clipboard-event/platform/clipboard-event-handler-mac` is a shipped Mach-O executable signed by Nomad Devs LLC (`ev_9998a688...`, `ev_8c4cd365...`):
- **Format:** `Mach-O 64-bit executable x86_64` (runs under Rosetta 2 on Apple Silicon if ever invoked!), `UUID: 1EB12115-4BED-31EF-B484-282DC59D2A53`, `minos/sdk: 11.1`, `76,176` bytes.
- **Signing:** `Developer ID Application: Nomad Devs LLC (L92XY9AC2H)`, `Hardened Runtime` (`11.1.0`), same 5 entitlements as `Syncra.app`.
- **Disassembly (`otool -tvV` + `__TEXT,__cstring` + `__TEXT,__objc_methname`):**
  - `_main` at `0x100003640` matches the bundled `clipboard-event-handler-mac.swift` (`Created by Joonhee Lee on 2021/01/30`):
    - Calls `+[NSPasteboard generalPasteboard]`, caches `changeCount` (`_$s15clipboard_event5countSivp`) and `stringForType: NSPasteboardTypeString` (default `"null"` at `0x100003f80`).
    - Loops calling `_usleep(0x7a120)` (`500,000 µs`), checking `count < pasteboard.changeCount && saved != pasteboard.string(forType: .string)`, sleeping `100,000 µs`, printing `"CLIPBOARD_CHANGE"` (`0x100003f90`), and calling `_fflush(stdout)`.
- **Dead Dependencies in `node_modules/`:** `clipboard-event@1.6.0`, `clipboardy@5.0.2` (plus `xsel` Linux ELF binary), `applescript`, and `electron-store@11.0.2` have **zero references** in `dist/electron/` or `dist/desktop/` (aside from explanatory comments in `main.js:170` and `clipboard-monitor.service.js:112`).

---

## 4. Sync Protocol, Backend (`starlight-d1ce7`), Auth, Cryptography & Monetization

### 4.1 Firebase Configuration (`chunk-M3G4IJ42.js`, `Kv`)
```js
{
  production: false,
  appVersion: "1.0.0-dev",
  firebase: {
    apiKey: "AIzaSyCrYdH09Qa3c0XyYvRrk2PWJTSJOw7Nyco",
    authDomain: "starlight-d1ce7.firebaseapp.com",
    projectId: "starlight-d1ce7",
    storageBucket: "starlight-d1ce7.firebasestorage.app",
    messagingSenderId: "399064197775",
    appId: "1:399064197775:web:57c82b1a494be262b1defa",
    measurementId: "G-YN4W0N9VM9"
  }
}
```
*Note:* Because `Kv.production` is `false`, `AnalyticsService` (`Bc`) sends `"1.0.0-dev"` as `app_version`, while the `main-G3LROKQC.js:437` guard `Y() || (console.log = ()=>{}, ...)` checks Angular's `isDevMode()` (`Y()`) and disables `console.log`/`debug`/`info` in production Angular builds (yet `ConfigService.isProduction()` and `PremiumService.isDevMode()` check `window.location.hostname !== 'localhost'`, which is **always `localhost`** in packaged Electron, leaving `ConfigService.DEBUG` and `PremiumService.DEBUG` set to `true`!).

### 4.2 Firestore Schema, Cloud Storage Paths & Cloud Functions

#### Cloud Firestore Collections (`starlight-d1ce7`)
1. **`users/{uid}`** (`AuthService.ensureUserDocument`):
   - `email`: `string | null`
   - `createdAt`: Firestore `serverTimestamp()` (on creation)
   - `lastActive`: Firestore `serverTimestamp()` (merged on login)
2. **`users/{uid}/clipboard_items/{itemId}`** (`FirestoreService` in `chunk-BDACAMEJ.js`):
   - `id`: `string` (`crypto.randomUUID()`)
   - `content`: `string` (plaintext clipboard text, or `imageId`/`fileId` UUID for media)
   - `timestamp`: ISO-8601 string (`Date.toISOString()`) or Firestore Timestamp
   - `deviceName`: `string` (default `"Desktop - macOS"`)
   - `type`: `'text' | 'richText' | 'url' | 'code' | 'image' | 'file'`
   - `isPinned`: `boolean`
   - Optional media fields: `imageUrl`, `thumbnailUrl`, `fileSize`, `fileName`, `fileMimeType`, `fileExtension`, `fileUrl`
   - Real-time listener: `collectionData(query(col, orderBy('timestamp', 'desc')), { idField: 'id' })`.
3. **`users/{uid}/devices/{deviceId}`** (`DeviceService` in `chunk-HTSVHNOM.js`):
   - `id`: `string` (UUID in `localStorage.device_id`)
   - `name`: `string` (`localStorage.device_name` or `"Desktop - macOS"`)
   - `platform`: `"desktop"` (or `"web"`)
   - `appVersion`: `"1.0.67"` (from `get-app-version` IPC)
   - `osVersion`: `"macOS"` (or `"Windows"` / `"Linux"`)
   - `lastActive`: `serverTimestamp()` (heartbeat checked every `300 s`, written if `>= 3600 s` since last write)
   - `fcmToken`: `null` (hardcoded `null` on desktop)
4. **`users/{uid}/notifications/{notifId}`** (`NotificationBellComponent` in `chunk-RBRZDNE3.js`):
   - `title`, `body`, `type` (`'admin_message' | 'popup'`), `read`, `createdAt`, `campaignId`, `action`, `actionLabel`, `endAt` (streams latest 50 ordered by `createdAt desc`).
5. **`entitlements/{uid}`** (`PremiumService` in `chunk-NQY3GGPC.js`):
   - `tier` (`'free' | 'premium_monthly' | 'premium_yearly'`), `expiresAt`, `lastVerifiedAt` (real-time `docData` listener).
6. **`config/plan_limits`** (`ConfigService` in `chunk-NQY3GGPC.js`):
   - Remote dynamic tier limits (`free`, `premium_monthly`, `premium_yearly`), cached in memory for `3600 s` (1 hour).
7. **`config/features`** (`ReferralService` in `chunk-EB76K4HC.js`):
   - `referralsEnabled`: `boolean`.

#### Firebase Cloud Storage (`starlight-d1ce7.firebasestorage.app`)
- Images: `users/{uid}/images/{imageId}.jpg` (`contentType: "image/jpeg"`)
- Thumbnails: `users/{uid}/thumbnails/{imageId}_thumb.jpg` (`contentType: "image/jpeg"`)
- Files: `users/{uid}/files/{fileId}.{ext}`
- Access mechanism: `getDownloadURL(ref)` returns tokenized `https://firebasestorage.googleapis.com/v0/b/starlight-d1ce7.firebasestorage.app/o/...?alt=media&token=<uuid>`.

#### Cloud Functions (`us-central1-starlight-d1ce7.cloudfunctions.net`)
- `redeemPromoCode({ code })` (`chunk-NQY3GGPC.js:757`)
- `getOrCreateReferralCode({})` (`chunk-EB76K4HC.js:211`)
- `redeemReferralCode({ code })` (`chunk-EB76K4HC.js:225`) — share URL format `https://syncraapp.com/r/${code}`
- `getPopup({ platform, appVersion, supportedActions })` (`chunk-RBRZDNE3.js:264`)
- `recordPopupEvent({ campaignId, event, platform, showNumber?, test? })` (`chunk-RBRZDNE3.js:293, 330`)

*Note:* Firebase Realtime Database (`RTDB`) is **not used** (only permitted in CSP `connect-src`).

### 4.3 Authentication Flow & Local Persistence
- **Auth Providers (`AuthService` in `chunk-M3G4IJ42.js` & `LoginComponent` in `chunk-UCTJRPNJ.js`):**
  - **Email & Password:** `signInWithEmailAndPassword`, `createUserWithEmailAndPassword` + `sendEmailVerification` (enforced by router guard `Ce` in `main-G3LROKQC.js:41-44` redirecting unverified password users to `/verify-email`), and `sendPasswordResetEmail`.
  - **Google OAuth:** `signInWithPopup(auth, new GoogleAuthProvider())`. Because the Angular app is served on `http://localhost:<port>`, `main.js:137-143` intercepts `window.open` via `setWindowOpenHandler` and permits popup Electron windows for `starlight-d1ce7.firebaseapp.com`, `*.firebaseapp.com`, `accounts.google.com`, and `apis.google.com` so the Firebase Auth popup can `postMessage` credentials back to the opener window.
  - **Apple Sign-In:** **Not present** in the desktop app.
- **Local Persistence:**
  - **Firebase Auth & Offline Cache:** Stored in Chromium IndexedDB (`firebaseLocalStorageDb`, `firebase-installations-database`, Firestore IndexedDB persistence via `enableIndexedDbPersistence` in `ConnectivityService`). Electron's `EnableCookieEncryption` fuse is `0`.
  - **`localStorage` (`http://localhost:49157`):** `device_id`, `device_name`, `theme`, `accent`, `notifications_enabled`, `clipboard_auto_sync`, `clipboard-view-mode`, `sidebar_collapsed`, `onboarding_completed`.
  - **Electron `userData` (`~/Library/Application Support/Syncra/`):** `notification-flag.json`, `shortcuts.json`, `start-hidden-once`.
  - **`safeStorage` / macOS Keychain:** **Not used.**

### 4.4 Definitive Crypto Audit
- **Finding:** **Zero end-to-end encryption (E2EE) or client-side payload encryption exists in the shipped macOS desktop binary.**
- **Evidence:**
  1. Exhaustive search across all files in `dist/electron/` and `dist/desktop/browser/` shows **zero** calls to `window.crypto.subtle`, Node `crypto.createCipheriv` / `createDecipheriv` / `pbkdf2` / `scrypt`, `electron.safeStorage`, `keytar`, or any third-party crypto library. (`crypto.randomUUID()` is used solely to generate document, device, image, and file IDs.)
  2. In `SyncManager.addItemToFirestore` (`main-G3LROKQC.js:248-253`) and `ClipboardItem.toFirestore` (`chunk-BDACAMEJ.js:36-41`), `content` is written directly as a plaintext UTF-8 string to `users/${uid}/clipboard_items/${id}`.
  3. In `ImageStorageService.uploadImage` and `FileStorageService.uploadFile` (`chunk-KY753WJ6.js`), raw JPEG/file `Blob`/`File` bytes are uploaded directly via Firebase Storage `uploadBytes` (`Zr`) without encryption, and `getDownloadURL` URLs (including bearer download tokens) are stored in plaintext in Firestore.
  4. `ClipboardMonitorService` holds `this.lastContent` in plaintext in memory, and `RecentItemsService` mirrors up to 100 items in plaintext over IPC to the main process and `picker.html`.
  5. **Marketing/Metadata Discrepancy:** `chunk-NQY3GGPC.js` lines 470 & 477 include the string `"secure_encryption"` in the `features` array for `premium_monthly` and `premium_yearly` fallback configs, even though no E2EE implementation exists in the desktop client.
  6. **Transport & At-Rest:** Protected only by TLS in transit and Google-managed server-side encryption at rest / Firebase Security Rules.

### 4.5 Paywall, Quotas, Billing & Analytics
- **Tiers & Quotas (`ConfigService` & `PremiumService` in `chunk-NQY3GGPC.js`):**

| Metric | Free (`PremiumService` init / Firestore parser default) | Free (`f.free` hardcoded fallback) | Premium (`premium_monthly` / `premium_yearly`) |
|---|---|---|---|
| `maxClipboardHistory` | `5` items | `10` items | `1,000` items |
| `maxDevices` | `2` devices | `2` devices | `10` devices |
| `maxImageSize` | `0` (`imageUploadsEnabled: false`) | `10 MB` (`10,485,760 B`, enabled) | `10 MB` (`10,485,760 B`, enabled) |
| `maxFileSize` | `0` (`fileUploadsEnabled: false`) | `25 MB` (`26,214,400 B`, enabled) | `50 MB` (`52,428,800 B`, enabled) |
| Remote Sync Notifications | Disabled (`!this.isPremium()` check) | Disabled | Enabled |

- **UI vs Config Price Discrepancy:** `PremiumComponent` (`chunk-6ODQERUO.js:63, 85`) hardcodes display prices `$2.99/month` and `$19.99/year` (`Save 44%`), whereas `f.premium_monthly.price.usd` in `chunk-NQY3GGPC.js` is `4.99` and `f.premium_yearly.price.usd` is `49.99` (`save 17%`).
- **Quota Enforcement:**
  - `FirestoreService.canAddClipboardItem()` queries `getCountFromServer` (`Ve`) on `users/${uid}/clipboard_items` **client-side** before calling `setDoc` (bypassed only if `premiumService.isPremium()` is true).
  - `ImageStorageService` and `FileStorageService` check `A.size > maxSize` client-side before `uploadBytes`.
  - `DevicesComponent` shows warning/limit banners at `maxDevices - 1` and `maxDevices`, but `DeviceService.registerDevice()` does **not** enforce the device cap client-side before writing `users/${uid}/devices/${deviceId}`.
- **Billing Provider:** **None on desktop.** `PremiumComponent` renders disabled `"Upgrade on Mobile"` buttons and instructs users to purchase on iOS or Android (so desktop receives entitlements passively via Firestore `entitlements/{uid}`).
- **Analytics & Crash Reporting:**
  - **Firebase Analytics / Google Analytics 4 (`G-YN4W0N9VM9`):** Loads `https://www.googletagmanager.com/gtag/js`, tracks `screen_view`, `sign_up`, `login`, `premium_view`, `popup_shown`, `popup_action`, `popup_not_now`.
  - **Crash Reporting:** No Sentry, Bugsnag, or Electron `crashReporter.start()` in JS; only Electron's built-in `chrome_crashpad_handler` binary is bundled without JS initialization.

---

## 5. Unresolved Gaps & Analysis Limitations

1. **Server-Side Firebase Configuration & Rules:** Firestore Security Rules, Cloud Storage Security Rules, remote values in `config/plan_limits` / `config/features`, and server-side implementations of `redeemPromoCode`, `getOrCreateReferralCode`, `redeemReferralCode`, `getPopup`, and `recordPopupEvent` reside on Google Cloud (`starlight-d1ce7`) and cannot be observed from the client binary.
2. **Hopper & Wakaru Provider Path Mismatch in `rea`:**
   - `rea doctor` reported Hopper at `/Users/prabeshbhetwal/Applications/Hopper Disassembler.app/Contents/MacOS/hopper`, whereas `rea inspect --provider hopper` looked exclusively at `/Applications/Hopper Disassembler.app/Contents/MacOS/hopper` and returned `provider_unavailable`. Native disassembly of `Syncra`, `clipboard-event-handler-mac`, and `Electron Framework` `@electron/fuses` accessors was therefore completed via `otool -tvV` and `xcrun objdump -d` alongside REA's `inspect_macho`, `inspect_signature`, and `trace_dylib_resolution`.
   - `rea recover-javascript-sources` returned `capability_unavailable` because `REA_WAKARU_COMMAND` is not configured. JS analysis was completed using `rea analyze-javascript-application` (`ev_da43f6a3...`) plus direct reading of unminified `dist/electron/*` and pretty-printed `dist/desktop/browser/*.js` chunks.
3. **Mobile Clients (iOS / Android):** Whether the mobile apps enforce server-side quotas, use RevenueCat/StoreKit/Play Billing, or implement any separate encryption cannot be determined from the macOS desktop binary alone (though the desktop client expects `users/{uid}/clipboard_items` and `entitlements/{uid}` to be interoperable and unencrypted).
