Requested model claude-opus-5-5; the provider reported running claude-opus-5-5-high.



Static analysis of Syncra 1.0.67 for Windows is complete. Nothing was installed or executed. The full report is below and saved at [report.md](/C:/Users/jarvi/.t3/scratch/unisync-rea/w2-syncra-win/report.md). The REA evidence is in [evidence](/C:/Users/jarvi/.t3/scratch/unisync-rea/w2-syncra-win/evidence) and my helper parsers are in [scripts](/C:/Users/jarvi/.t3/scratch/unisync-rea/w2-syncra-win/scripts).

Main findings:
- **Smart App Control:** the installer itself is validly signed, so the signature is not the problem. The six NSIS plugin DLLs it unpacks to %TEMP% are unsigned, and so are six runtime DLLs, including `ffmpeg.dll`. That is the most likely reason Windows blocks it. I could not confirm this from the Windows event log because nothing was run.
- **No end-to-end encryption:** copied text is stored as plain text in Firestore, and images and files go to Firebase Storage unencrypted. "secure_encryption" appears only as a premium feature label.
- **Clipboard capture:** the app checks the clipboard for text every 500 ms. A bundled .NET listener and the `clipboardy` helpers ship with the app but are never used.
- **Remote items are not applied automatically:** they only appear in a history list, the tray menu and a quick picker, and you copy them by hand.
- **Paywall:** all limits are checked in the app; whether the server also enforces them is unknown. Purchases are only possible in the iOS and Android apps.
- **Electron hardening:** the window settings are good, but every Electron fuse is left at its default, so the signed `Syncra.exe` can be run as a plain Node.js runtime.

What couldn't be done:
- REA's native disassembly needs Ghidra or IDA, which aren't set up here; I parsed import tables instead.
- REA's signature, binary-layout, 7z extraction and JS source-recovery commands are not supported on this setup (macOS-only, Linux-only, no 7z support, or a missing Linux tool). I used PowerShell, 7-Zip, `@electron/asar` and js-beautify instead.
- One REA JS analysis covers a subset I copied out (`package.json` plus `dist/`). Its hash is that folder's, not the shipped file's. The full-ASAR analysis is a separate record.

---

# Syncra for Windows (Nomad Devs LLC): static reverse-engineering report

**Target:** `https://storage.googleapis.com/starlight-d1ce7-desktop-releases/desktop/latest/Syncra-Windows.exe`
**Host:** Windows x64. **Method:** static only. Nothing was installed or executed: no installer, no extracted EXE, DLL or .NET helper, and no app JavaScript.
**Workspace:** `C:\Users\jarvi\.t3\scratch\unisync-rea\w2-syncra-win`. REA evidence is in `evidence\`, extracted layers are in `extracted\`, pretty-printed renderer bundles are in `beautified\`, and the helper parsers I wrote are in `scripts\`.

Each statement carries one of these labels:
- **[REA]**: backed by a REA evidence record (Evidence ID and subject SHA-256 given).
- **[WIN]**: seen with Windows or local static tools (PowerShell `Get-AuthenticodeSignature`, .NET `X509Chain`, `Get-FileHash`, 7-Zip 24.09, `@electron/asar`, js-beautify, and my own Node PE/NSIS/fuse parsers). Shipped source is cited by file and line.
- **[INF]**: an inference. The reasoning is stated.
- **[GAP]**: unresolved.

---

## 0. Summary

1. **Packaging [WIN]:** electron-builder NSIS installer (NSIS v3.04 Unicode, deflate, non-solid, 32-bit stub). It contains `app-64.7z`, which holds Electron **39.8.10** (Chrome **142.0.7444.265**, Node **22.22.1**). The app is **Angular 21.2.16 + AngularFire 20.0.1 + Firebase JS SDK 11.10.0**. There are **no native `.node` addons**.
2. **Signing [WIN]:** The installer, the uninstaller, `Syncra.exe`, `elevate.exe` and the three helper EXEs are all **validly signed** by `CN=Nomad Devs LLC`. The certificate comes from **Microsoft Artifact/Trusted Signing** (`Microsoft ID Verified CS AOC CA 03`), lasts **3 days**, and the signature is RSA/SHA-384 with an RFC3161 timestamp. It is not EV and not self-signed. However, **6 NSIS plugin DLLs** and **6 runtime DLLs are unsigned**. These are the concrete reasons Smart App Control (SAC) blocks the installer and app (§2.4).
3. **Clipboard engine [WIN]:** The main process **polls `clipboard.readText()` every 500 ms**. It does not use a clipboard listener. Only **text** is captured automatically. Copies carrying password-manager or "exclude from history" clipboard formats are skipped. The bundled `clipboard-event` (.NET `AddClipboardFormatListener` helper) and `clipboardy` helpers are **shipped but never loaded**.
4. **Sync model [WIN]:** The renderer writes each new copy as a **plaintext Firestore document** at `users/{uid}/clipboard_items/{uuid}`. Remote items are **never written to the local clipboard automatically**. They appear in a history list, tray menu and quick picker, and the user copies them by hand.
5. **Crypto [WIN] + [INF]:** **No end-to-end encryption exists.** The app has no AES, PBKDF2 or WebCrypto key handling. Text sits in the `content` field and images and files go to Firebase Storage in the clear (beyond Google's at-rest encryption). `"secure_encryption"` appears only as a premium feature label.
6. **Backend [WIN]:** Firebase project **`starlight-d1ce7`**. It uses Firestore, Storage (`starlight-d1ce7.firebasestorage.app`), Auth (Google popup and email/password), GA4 Analytics `G-YN4W0N9VM9`, and five callable Cloud Functions: `redeemPromoCode`, `getOrCreateReferralCode`, `redeemReferralCode`, `getPopup`, `recordPopupEvent`. App Check, FCM and Realtime Database are not used.
7. **Paywall [WIN]:** Free vs Premium limits come from Firestore `config/plan_limits` (1-hour cache) with hard-coded fallbacks. Entitlement is read from `entitlements/{uid}`. **Purchases happen only in the iOS/Android apps.** All limit checks visible in the client run **on the client**.
8. **Electron hardening [WIN]:** Windows use `contextIsolation:true`, `sandbox:true` and `nodeIntegration:false`, with an IPC allow-list in the preload. However, **all Electron fuses are left at their defaults**: RunAsNode ON, NODE_OPTIONS ON, inspect args ON, ASAR integrity validation OFF, OnlyLoadAppFromAsar OFF, cookie encryption OFF. The UI is served from an **Express server on `http://localhost:49157`**.

---

## 1. REA CLI and tool availability

| Item | Result | Label |
|---|---|---|
| `rea --version` | Not installed globally ("not recognized") | [WIN] |
| `npx -y rea-agents@6.4.0 --version` | `6.4.0` (rea@6.4.0) | [WIN] |
| 7-Zip | `C:\Program Files\7-Zip\7z.exe` 24.09 x64 | [WIN] |
| Node | v24.14.0 | [WIN] |
| Python | not available (Store alias only) | [WIN] |
| REA native providers | `rea inspect` fails with `provider_unavailable`. Ghidra is not configured (`GHIDRA_INSTALL_DIR` unset, no Java), Hopper is not supported on win32, and IDA is not configured (`REA_IDA_MCP_CONFIG` unset). File: `evidence/inspect-installer.json` | [REA] (error record, no Evidence ID) |
| `rea inspect-signature` | `capability_unavailable`: "Native macOS utilities require macOS." (`evidence/inspect-signature-installer.json`) | [REA] |
| `rea inspect-binary-layout` | `capability_unavailable`: pwntools profile is Linux x64 only (`evidence/binary-layout-installer.json`) | [REA] |
| `rea extract-artifact app-64.7z` | `target_unavailable`: "unsupported binary format" (`evidence/extract-artifact-app-64-7z.json`). 7-Zip was used instead. | [REA] |
| `rea recover-javascript-sources` | `capability_unavailable`: needs `REA_WAKARU_COMMAND` (a Linux x64 Wakaru binary) (`evidence/recover-js-*.json`). js-beautify 1.15.1 was used instead. | [REA] |

### REA Evidence IDs produced

| Operation | Subject | Subject SHA-256 | Evidence ID |
|---|---|---|---|
| inspect-artifact (installer) | Syncra-Windows.exe | `9f55ee46a80243b69b0634d6e55ddd08514eab989ad5f44c0d8c0e5a7d4530b9` | `ev_4b85a7bd4d4e596e8f89483923c1604c47abe8e45bbd62af753d28da26431c2a` (inventory sub-step `ev_e991cdb92146e93719a7259cc99d1614d8608e18bae92248e7d103cb1bbd2d37`; manifest `agm_e218645b566a632dc21cbd9abddbb1d529c329c989fd4a8719900248d2a917c6`) |
| inspect-pe-resources (installer) | Syncra-Windows.exe | `9f55ee46…4530b9` | `ev_3912652a3252f2cdc15508cd6df2add6989ee44ef03bb1c8e98d85d1cebed3c8` |
| inspect-pe-resources | Syncra.exe | `c89705c176f2fcbe783e1712952e5e1a37f6ecfbefca8542fdb7eae21b9fe897` | `ev_84ac1b5c339a5c0fdee40b7e48a37b2bc00deb11ca19a8a52e36e36f4be4aaf0` |
| inspect-pe-resources | resources/elevate.exe | `5088decd87190e694dc2f45311494af8536d5b53b6147fc4031e23398fbb8634` | `ev_9c4fb355e50f3254292a21c46c3be7c1aaf13ae0b82c31edc42b12a77b050eec` |
| inspect-artifact | resources/app.asar | `dd0b44e90cf10e3f1c9001629f68851d8b09da1bb9edf5c08f3200360a4b592a` | `ev_43bad31888f2f6a1bb3284c520d1aacbe1571318db52ffe1091bf1716c38ef94` (basis `ev_f13c63a7e61fd507f549ba97b22d1caca11a8f096fe0010643aafbd479e9ea9f`; manifest `agm_f207b58070ef18dda4c9241791282e15b54418a78e7e44a2a8dc2b095a974eb6`) |
| analyze-javascript-application (whole ASAR) | resources/app.asar | `dd0b44e9…4b592a` | `ev_0300795be90ab289844e66dd0f114253ac91201957cbbf2d80f4dbeb8d56878b` |
| analyze-javascript-application (app-code subset: `package.json` + `dist/`) | appcode-subset dir | `bb71fe5e24864f36a3549e7910539ba2cb80258a5ff6bfd1e0181fd15d900478` | `ev_3d0bf6203cc6b85505f9d8fade994e9a84f39c0bd0eecc87de784755bba1430f` (manifest `agm_208423bd67b5f48dbf905173943e56fcb4902fbfd2ca15d5b74ea5cf7e24c216`) |
| inspect-managed-artifact | clipboard-event-handler-win32.exe | `71cba1ad1140cb2a9dc8c7aeb33d0008b6f51e55edcea03039c7e32ebb05f56e` | `ev_dcc635e554f40fd8e5e09eef153794c7d7bf78c654dc9b118863f7fd42cc91b5` |
| inspect-managed-native-boundaries | clipboard-event-handler-win32.exe | `71cba1ad…f56e` | `ev_5aaf4ea5d0a62a536fceee490bded32be94684d515aa0d97c9710db5a4d75e24` |
| inspect-managed-artifact | clipboardy clipboard_x86_64.exe | `cc2649ab910d04b6750fa6e4e72405c8ce784df6b7db34c58213053c70d22b79` | `ev_b47cf2efd9651321cf30d9a54319a7328bca5eac3452351b9eff2b273d101694` |

---

## 2. The downloaded installer: hashes, PE, signature, packaging

### 2.1 Download and hashes [WIN]
- HTTP HEAD response: `Content-Type: application/x-msdos-program`, `Content-Length: 113169848`, `Last-Modified: Tue, 24 Nov 2026 07:01:51 GMT`, `ETag "707061ca0c6e067a234b3e62ced84911"`, `x-goog-hash: crc32c=eHekmA==, md5=cHBhygxuBnojSz5izthJEQ==`, `x-goog-generation 1795503711126829`, storage class REGIONAL, `Cache-Control: no-cache, max-age=0`.
- **Size:** 113,169,848 bytes
- **SHA-256:** `9F55EE46A80243B69B0634D6E55DDD08514EAB989AD5F44C0D8C0E5A7D4530B9`
- **SHA-1:** `43EC58D8BD1200A4A0CC87F6F2582ECDF01D4665`
- **MD5:** `707061CA0C6E067A234B3E62CED84911`. This equals the GCS ETag and the base64 MD5 in `x-goog-hash`.
- **SHA-512:** `4c1fb293ae0e0092bb463eb2038750e578c2a827de25e01b5541e29f7c0a0a2773b4e6ad04115951f504a006fad62e75cda3c602d1214441b7e4c6aa37f7d02a`. This is identical to the `sha512` in the live update feed `desktop/latest.yml` (§4.12). The "latest/Syncra-Windows.exe" alias is therefore byte-identical to the updater's `Syncra Setup 1.0.67.exe`.

### 2.2 PE header and version info [WIN] / [REA]
- 7-Zip PE parse: PE32 **x86**, Windows GUI, linker 6.0, `Created = 2018-12-16 09:26:14` (the prebuilt NSIS stub's timestamp), code size 26,624, image size 1,789,952, DLL characteristics `Relocated NX-Compatible NoSEH TerminalServerAware`. Data directories: IMPORT, RESOURCE (VA 0x1AB000, size 39,768), SECURITY (file offset 0x6BE98A0, size 15,640), IAT.
- NSIS overlay starts at file offset **74,752**. Header size is 121,310 bytes and archive size is 113,079,456 bytes. Type is `NSIS-3 Unicode`, method Deflate, non-solid.
- VERSIONINFO (`StringFileInfo 040904e4`): CompanyName `Nomad Devs LLC`, FileDescription `Syncra Desktop - Clipboard Sync`, FileVersion `1.0.67`, ProductName `Syncra`, ProductVersion `1.0.67`, LegalCopyright `Copyright © 2026 Nomad Devs LLC`. OriginalFilename and InternalName are empty.
- **[REA] `inspect-pe-resources` (`ev_3912652a…bed3c8`):** format `pe32`, machine 332 (0x14c), 28 resources and 61 directory entries, coverage `complete`. Resource inventory:
  - 7 × RT_ICON (type 3, IDs 1–7, lang 1033). Sizes are 16, 24, 32, 48, 64, 128 px and one more image, all 32-bpp.
  - 18 × RT_DIALOG (type 5, IDs 105, 106, 111, 205, 206, 211, … 611).
  - RT_GROUP_ICON 103 (type 14), RT_VERSION 1 (type 16), RT_MANIFEST 1 (type 24, offset 73,520, 1,059 bytes).
  - Per-resource SHA-256 values are in `evidence/pe-resources-installer.json`, e.g. RT_ICON#1 `47a27b8f…2f0d`, RT_MANIFEST `e4039327…7f16`, RT_VERSION `9c0fcb30…3809`.
- **Manifest (bytes taken from the REA-located payload range) [WIN]:** `assemblyIdentity name="Nullsoft.NSIS.exehead"`, description `Nullsoft Install System v3.04`, Common-Controls v6, `requestedExecutionLevel level="asInvoker" uiAccess="false"`. supportedOS covers Vista, 7, 8, 8.1 and 10. **asInvoker means no UAC prompt and a per-user install.**

### 2.3 Authenticode [WIN]
`Get-AuthenticodeSignature`: **Status `Valid`** ("Signature verified."), SignatureType Authenticode, IsOSBinary False.

| Chain element | Subject | Issuer | Validity | Thumbprint / Serial |
|---|---|---|---|---|
| Leaf | `CN=Nomad Devs LLC, O=Nomad Devs LLC, L=Las Vegas, S=Nevada, C=US` | `CN=Microsoft ID Verified CS AOC CA 03, O=Microsoft Corporation, C=US` | **23/11/2026 13:27:42 → 26/11/2026 13:27:42 (3 days)** | `659AC997C170598F6D24208AE960F888C7AC50CA` / `33000D06AB606B691EF211AD940000000D06AB` |
| Intermediate | Microsoft ID Verified CS AOC CA 03 | Microsoft ID Verified Code Signing PCA 2021 | 27/03/2026 → 27/03/2031 | `06F826F5DDBB0A47AFC6BED6549B936461FFA7D0` |
| Intermediate | Microsoft ID Verified Code Signing PCA 2021 | Microsoft Identity Verification Root Certificate Authority 2020 | 02/04/2021 → 02/04/2036 | `8E750F459DAF9A79D6370DB747AD2226866AD818` |
| Root | Microsoft Identity Verification Root CA 2020 | self | 17/04/2020 → 17/04/2045 | `F40042E2E5F7E8EF8189FED15519AECE42C3BFA2` |
| Timestamp | Microsoft Public RSA Time Stamping Authority (nShield TSS ESN:A500-05E0-D947) | Microsoft Public RSA Timestamping CA 2020 | 18/09/2026 → 15/09/2027 | `97BF33C8C2BD4964F3E22D63AD095162A3754237` |

- All chain signatures use `sha384RSA`. Leaf extensions: Basic Constraints End Entity; Key Usage Digital Signature (0x80); EKU `1.3.6.1.4.1.311.97.1.0` + Code Signing `1.3.6.1.5.5.7.3.3` + `1.3.6.1.4.1.311.97.224320316.450578289.855937268.270504677`; CRL `http://www.microsoft.com/pkiops/crl/Microsoft%20ID%20Verified%20CS%20AOC%20CA%2003.crl`; AIA `…/pkiops/certs/Microsoft%20ID%20Verified%20CS%20AOC%20CA%2003.crt`; CPS `http://www.microsoft.com/pkiops/Docs/Repository.htm`.
- **[INF]** The issuer family (`Microsoft ID Verified …`), the 3-day leaf lifetime and the `311.97.*` EKUs identify **Microsoft Artifact Signing (formerly Azure Trusted Signing)**. This is identity-validated (OV-equivalent), **not EV**, and not self-signed. The leaf expired on 26/11/2026, but the RFC3161 countersignature keeps the signature valid, which matches the `Valid` status.

### 2.4 Why Windows Smart App Control blocks it
**Evidence [WIN]** (Authenticode status per file, from `evidence/file-inventory.tsv`):

| File (inside installer / installed app) | Signed? | SHA-256 |
|---|---|---|
| Syncra-Windows.exe (NSIS stub + payload) | **Valid**, Nomad Devs LLC | `9F55EE46…4530B9` |
| `$PLUGINSDIR\System.dll` | **NotSigned** | `3EB38AE99653A7DBC724132EE240F6E5C4AF4BFE7C01D31D23FAF373F9F2EACA` |
| `$PLUGINSDIR\StdUtils.dll` | **NotSigned** | `B72E9013A6204E9F01076DC38DABBF30870D44DFC66962ADBF73619D4331601E` |
| `$PLUGINSDIR\nsExec.dll` | **NotSigned** | `5D9CEB1CE5F35AEA5F9E5A0C0EDEEEC04DFEFE0C77890C80C70E98209B58B962` |
| `$PLUGINSDIR\nsis7z.dll` | **NotSigned** | `B393F05E8FF919EF071181050E1873C9A776E1A0AE8329AEFFF7007D0CADF592` |
| `$PLUGINSDIR\SpiderBanner.dll` | **NotSigned** | `996A259E53CA18B89EC36D038C40148957C978C0FD600A268497D4C92F882A93` |
| `$PLUGINSDIR\WinShell.dll` | **NotSigned** | `9BE85B986EA66A6997DDE658ABE82B3147ED2A1A3DCB784BB5176F41D22815A6` |
| `$R0\Uninstall Syncra.exe` | Valid, Nomad Devs LLC | `1A27A945317E7A87B16ADE42CF4441814895E04A8E2774F045C24537F020FCC6` |
| app `Syncra.exe` | Valid, Nomad Devs LLC | `C89705C1…B9FE897` |
| app `ffmpeg.dll` (delay-imported by Syncra.exe) | **NotSigned** | `F3705D563D2D8F93A0D497233C01506D5E4ECC66476022588D422D7509694BCA` |
| app `libEGL.dll` | **NotSigned** | `DF2581628FDC5E9CE1A7FAF61E1C685730802E31EF828F2E6EB6AECBFA00B02A` |
| app `libGLESv2.dll` | **NotSigned** | `08888AAFCFFD55B349E528F9979C335276AD0FD8C6CE92448179F97557C03EA1` |
| app `vk_swiftshader.dll` | **NotSigned** | `597CA957C8AAA18911C719F7973DC1628C02E6A4319F1EDA3A15134A403D1D68` |
| app `vulkan-1.dll` | **NotSigned** | `3500028F57BB570F75B6BEF56B13FB788DA0FFB8D0FE1EC61C058C839BE19EB8` |
| app `dxcompiler.dll` | **NotSigned** | `D59F53E6C8A0A02003C414CE3CA11F973B31809008F0C94CF3C2559687A5E6C7` |
| app `d3dcompiler_47.dll`, `dxil.dll` | Valid, Microsoft Corporation | `C8E25ABD…`, `436F128F…` |
| `resources\elevate.exe`, 3 helper EXEs | Valid, Nomad Devs LLC | see §3 |

**Explanation [INF], based on the evidence above and Microsoft's documented SAC logic.** SAC first asks the cloud reputation service. If the service cannot reach a confident verdict, SAC allows code that has a valid signature chaining to a trusted CA and **blocks code that is unsigned**. SAC enforces this on every executable image, **including DLLs loaded at runtime**.
1. **The installer is not unsigned, not self-signed and not invalidly signed.** It has a valid Microsoft-rooted Artifact Signing signature, so the stub `Syncra-Windows.exe` itself passes the signature fallback.
2. **The NSIS installer then extracts six unsigned plugin DLLs** to `%TEMP%\nsXXXX.tmp` (`$PLUGINSDIR`) and calls `LoadLibrary` on them. These are System, StdUtils, nsExec, **nsis7z** (needed to unpack `app-64.7z`), SpiderBanner and WinShell. A new build has no cloud reputation, so SAC sees unsigned DLLs with no verdict and blocks them. The installer fails ("part of this app has been blocked"). The same applies to the uninstaller's four plugin DLLs. **This is the most concrete evidence-backed cause.** electron-builder signs the stub and the EXEs it builds but not the prebuilt NSIS plugin DLLs.
3. **Even if installation succeeded**, `Syncra.exe` delay-imports `ffmpeg.dll` (unsigned; it appears in Syncra.exe's delay-import table, `evidence/pe-imports-Syncra.exe.txt`). The GPU and renderer stack loads `libEGL.dll`, `libGLESv2.dll`, `vk_swiftshader.dll`, `vulkan-1.dll` and `dxcompiler.dll`, all unsigned. Electron-builder only signs these when `win.signExts` or `signDlls` is configured. So the installed app would be blocked or crash under SAC too.
4. **Reputation:** Each release gets a fresh file hash (Last-Modified 24 Nov 2026) and a fresh 3-day leaf certificate. Prevalence is low, so the cloud verdict is unlikely to be "known good", which pushes SAC to the signature-only fallback where the unsigned DLLs fail.
5. **Not causes:** It is not missing EV (EV gives no SAC exemption) and not the 2018 NSIS stub timestamp. **[GAP]** The real SAC/CodeIntegrity event (3077/3033) was not captured because nothing was executed.

### 2.5 Packaging framework and NSIS script facts [WIN]
- 7-Zip listing of the NSIS archive:

| Path | Size | SHA-256 |
|---|---|---|
| `$PLUGINSDIR\System.dll` | 12,288 | `3EB38AE9…ACA` |
| `$PLUGINSDIR\StdUtils.dll` | 102,400 | `B72E9013…601E` |
| `$PLUGINSDIR\SpiderBanner.dll` | 9,216 | `996A259E…A93` |
| `$PLUGINSDIR\nsExec.dll` | 6,656 | `5D9CEB1C…B962` |
| `$PLUGINSDIR\app-64.7z` (dated 2026-11-24 17:57:30) | 112,602,366 | `6C87C1F5ED2BFBC7D6AA3C1C670370E5960B30E66B921314DFB49A11C1D55421` |
| `$PLUGINSDIR\nsis7z.dll` | 434,176 | `B393F05E…F592` |
| `$R0\Uninstall Syncra.exe` (dated 2026-11-24 17:57:36) | 172,440 | `1A27A945…FCC6` |
| `$PLUGINSDIR\WinShell.dll` | 3,072 | `9BE85B98…15A6` |

- I raw-inflated the NSIS header block with `scripts/nsis-header.js`. It decompresses to 121,310 bytes; the strings are in `evidence/nsis-header-installer-strings.txt` and the uninstaller's in `…-uninstaller-strings.txt`. Key strings:
  - Per-user install directory: `SHGetKnownFolderPath({5CD7AEE2-2219-4A67-B85D-6C9CE15660CB})`, which is FOLDERID_UserProgramFiles, plus `\Programs` and `\syncra`. Result: **`%LOCALAPPDATA%\Programs\syncra`**.
  - Registry: `HKCU\Software\307a16bc-e616-5633-8bee-2c7908aae54a` (InstallLocation) and `Software\Microsoft\Windows\CurrentVersion\Uninstall\307a16bc-e616-5633-8bee-2c7908aae54a` with `UninstallString`, `QuietUninstallString`, `DisplayIcon`, `Publisher`, and DisplayName `Syncra 1.0.67`. **[INF]** The GUID is electron-builder's UUIDv5 derived from appId `com.syncraapp.syncra`.
  - Shortcuts: `Syncra.lnk` on the desktop and in the Start Menu. AppUserModelID `com.syncraapp.syncra` is set via `WinShell::SetLnkAUMI`. Option `no-desktop-shortcut`.
  - Close-running-app logic: `cmd.exe /C tasklist /FI "USERNAME eq %USERNAME%" /FI "IMAGENAME eq Syncra.exe" /FO CSV /NH | findstr.exe /B /I /C:"\"Syncra.exe\""`, then `taskkill /IM "Syncra.exe" /FI "PID ne …"`. It also runs `powershell.exe -C "if (Get-Command Get-CimInstance …) { exit 0 } else { exit 1 }"`.
  - Payload handling: `app-64.7z`, `7z-out`, `nsis7z.dll`, `old-uninstaller.exe`, `%LOCALAPPDATA%\syncra-updater\installer.exe`.
  - Flags: `/currentuser`, `/allusers`, `--keep-shortcuts`, `--delete-app-data`, `--updated`, `/S /KEEP_APP_DATA`, `force-run`. The uninstaller with `--delete-app-data` removes `%APPDATA%\syncra` / `Syncra`.
  - Embedded homepage: `https://github.com/prabhaskumra/starlight`.
  - Localized "Syncra is running / cannot be closed" strings in about 25 languages.
- The uninstaller is signed (Valid), but its `$PLUGINSDIR` holds unsigned `nsExec.dll`, `StdUtils.dll`, `System.dll` and `WinShell.dll` (same hashes as above).
- **Imports and exports of the NSIS plugins [WIN]** (`evidence/pe-imports-helpers.txt`):
  - `System.dll` exports Alloc, Call, Copy, Free, Get, Int64Op, Store, StrAlloc (arbitrary Win32 calls).
  - `StdUtils.dll` imports **CRYPT32 `CryptProtectData`/`CryptUnprotectData`** (a standard StdUtils capability, not used by Syncra logic) and MSVCRT.
  - `nsExec.dll` exports Exec, ExecToLog, ExecToStack (CreateProcessW, CreatePipe).
  - `nsis7z.dll` exports Extract, ExtractWithCallback, ExtractWithDetails. It imports ADVAPI32 `AdjustTokenPrivileges`/`SetFileSecurityW`.
  - `SpiderBanner.dll` exports Destroy, Show, ShowPBOnly.
  - `WinShell.dll` exports SetLnkAUMI, UninstAppUserModelId, UninstShortcut (OLE32 CoCreateInstance).

---

## 3. Full extracted contents

### 3.1 Installed layout (`extracted\app` = what lands in `%LOCALAPPDATA%\Programs\syncra`) [WIN]
136 files, 485,163,624 bytes. Notable files (all hashes are in `evidence/file-inventory.tsv`):

| File | Size | SHA-256 | Signature |
|---|---|---|---|
| `Syncra.exe` (Electron host, PE32+ x64, TimeDateStamp 2026-05-05T18:41:17Z, GUI, DllChar 0xC160) | 210,912,536 | `C89705C176F2FCBE783E1712952E5E1A37F6ECFBEFCA8542FDB7EAE21B9FE897` | Valid, Nomad Devs LLC |
| `ffmpeg.dll` | 3,058,176 | `F3705D56…4BCA` | NotSigned |
| `libEGL.dll` | 504,320 | `DF258162…B02A` | NotSigned |
| `libGLESv2.dll` | 8,400,384 | `08888AAF…3EA1` | NotSigned |
| `vk_swiftshader.dll` + `vk_swiftshader_icd.json` (106 B, `32D83FF1…AFD9`) | 5,640,192 | `597CA957…1D68` | NotSigned |
| `vulkan-1.dll` | 944,128 | `3500028F…9EB8` | NotSigned |
| `dxcompiler.dll` | 26,070,528 | `D59F53E6…C6C7` | NotSigned |
| `dxil.dll` | 1,503,600 | `436F128F…4F0A` | Valid, Microsoft |
| `d3dcompiler_47.dll` | 4,741,480 | `C8E25ABD…C03F0` | Valid, Microsoft |
| `icudtl.dat` | 10,467,680 | `5070DE99…D6F1` | n/a |
| `resources.pak` | 6,302,010 | `40AF4117…CDAE6` | n/a |
| `chrome_100_percent.pak` / `chrome_200_percent.pak` | 114,781 / 186,658 | `45D14A42…1A0F` / `AAFC61B8…9496` | n/a |
| `snapshot_blob.bin` / `v8_context_snapshot.bin` | 403,834 / 776,865 | `EB484904…D2E3` / `1FA1CDD0…8665` | n/a |
| `LICENSE.electron.txt` / `LICENSES.chromium.html` | 1,096 / 15,104,326 | `5154E165…087D` / `F9C47587…C3CB` | n/a |
| `locales\*.pak` | 55 files (af … zh-TW) | per-file in TSV | n/a |
| `resources\app.asar` | 139,356,550 | `DD0B44E90CF10E3F1C9001629F68851D8B09DA1BB9EDF5C08F3200360A4B592A` | n/a |
| `resources\app-update.yml` | 165 | `06AB6B33C7343DF94BD876689F509F763A9F21389A5E3F896B7E7F40D17C0CE8` | n/a |
| `resources\elevate.exe` (electron-builder elevation helper; REA `ev_9c4fb355…`: 2 resources, RT_STRING lang 1031 and RT_MANIFEST) | 123,160 | `5088DECD87190E694DC2F45311494AF8536D5B53B6147FC4031E23398FBB8634` | Valid, Nomad Devs LLC |
| `resources\assets\picker\picker.html` | 7,342 | `AD078E54D5B2F326F1B3A481DF2AC835416B847B767809717C69C7C888CA3748` | n/a |
| `resources\assets\icons\tray\icon-16x16.png` (Windows tray), `icon.png`, `icon-template.png`, `iconTemplate.png`, `iconTemplate@2x.png` | 1,520 / 2,837 / 1,755 / 538 / 1,542 | `48ACA18B…`, `949EFF8D…`, `3A3639DC…`, `6CEABFFF…`, `336EACAA…` | n/a |
| `resources\assets\images\app_icon.png` / `app_icon_transparent_bg.png` | 51,505 / 106,896 | `8017DA82…` / `B8093492…` | n/a |
| `resources\app.asar.unpacked\…` | see §3.3 | | |

- **Runtime versions (strings in Syncra.exe) [WIN]:** `Electron/39.8.10`, `Electron v39.8.10`, `Chrome/142.0.7444.265`, `node-v22.22.1` (`evidence/syncra-exe-version-strings.txt`).
- **Syncra.exe VERSIONINFO [WIN]:** FileVersion 1.0.67, ProductVersion 1.0.67.0, FileDescription `Syncra`, InternalName `Syncra`, Company Nomad Devs LLC.
- **REA `inspect-pe-resources` on Syncra.exe (`ev_84ac1b5c…aaf0`):** 23 RT_CURSOR (type 1, IDs 1–23), 7 RT_ICON (type 3, IDs 1–7), 21 RT_GROUP_CURSOR (type 12, IDs 47550–47570), RT_GROUP_ICON (14/1), RT_VERSION (16/1), RT_MANIFEST (24/1), and a **named resource type `INTEGRITY` with entry name `ELECTRONASAR`**. The bytes of that resource (at the REA-reported range) are `[{"file":"resources\\app.asar","alg":"SHA256","value":"9c2c385b1305bb83cc81f56cd1149a56d02162911f9aa455eca7b3361b8e5b6b"}]`. I computed SHA-256 of the ASAR header JSON (2,421,420 bytes) as **`9c2c385b…5b6b`, which matches** [WIN].
- **Syncra.exe manifest [WIN]:** `disableWindowFiltering=true`, `dpiAware true/pm`, `asInvoker`, Common-Controls v6, supportedOS Vista through 10/11, `maxversiontested 10.0.18362.0`.
- **Syncra.exe Win32 imports [WIN]** (`evidence/pe-imports-Syncra.exe.txt`; USER32 and SHELL32 are delay-loaded). These are Chromium/Electron capabilities, not proof of app use:
  - Clipboard: `OpenClipboard`, `GetClipboardData`, `SetClipboardData`, `EmptyClipboard`, `IsClipboardFormatAvailable`, `RegisterClipboardFormatW`, `AddClipboardFormatListener`, `GetClipboardSequenceNumber`.
  - Input and hotkeys: `RegisterHotKey`/`UnregisterHotKey` (globalShortcut), `SetWindowsHookExW`, `SendInput`, `GetForegroundWindow`, `GetLastInputInfo` (powerMonitor idle).
  - Shell and session: `Shell_NotifyIconW` (Tray), `ShellExecuteExW` (openExternal), `DragQueryFileW`, `WTSRegisterSessionNotification`, `RegisterPowerSettingNotification`.
  - Crypto: CRYPT32 `CryptProtectData`/`CryptUnprotectData` (Chromium os_crypt / DPAPI).
  - Delay-loaded DLLs: ffmpeg.dll, UIAutomationCore, WTSAPI32, d3d11/d3d12/dxgi/dcomp, MF*, ncrypt, bcryptprimitives, HID, WINUSB, bthprops.cpl, and others.
- **Electron fuses** (static read of the fuse wire after sentinel `dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX` at file offset 175,389,824, wire version 1, length 8; `evidence/electron-fuses.txt`) [WIN]:

| Fuse | State |
|---|---|
| RunAsNode | **ENABLED** |
| EnableCookieEncryption | **DISABLED** |
| EnableNodeOptionsEnvironmentVariable | **ENABLED** |
| EnableNodeCliInspectArguments | **ENABLED** |
| EnableEmbeddedAsarIntegrityValidation | **DISABLED** (so the ELECTRONASAR integrity resource above is **not enforced**) |
| OnlyLoadAppFromAsar | **DISABLED** |
| LoadBrowserProcessSpecificV8Snapshot | DISABLED |
| GrantFileProtocolExtraPrivileges | ENABLED |

  **[INF]** The signed `Syncra.exe` can be run as a plain Node.js runtime (`ELECTRON_RUN_AS_NODE=1`), which makes it a living-off-the-land binary. The app code can also be swapped (edit the ASAR or drop a `resources\app` directory) without breaking the EXE signature.

### 3.2 `resources/app-update.yml` [WIN]
```yaml
provider: generic
url: https://storage.googleapis.com/starlight-d1ce7-desktop-releases/desktop
updaterCacheDirName: syncra-updater
publisherName:
  - Nomad Devs LLC
```

### 3.3 `app.asar` and `app.asar.unpacked` [WIN] / [REA]
- Extracted with `npx @electron/asar extract` into `extracted\asar`. It holds 9,369 files (140,983,322 bytes) and 194 top-level `node_modules` directories, including dev-only packages: `@angular-devkit`, `@schematics`, `ora`, `yargs`, `chalk`, etc.
- **REA `inspect-artifact` (`ev_43bad318…ef94`) found 3 integrity contradictions** between the ASAR header and the unpacked files:
  - `node_modules/clipboard-event/platform/clipboard-event-handler-win32.exe`: declared `2555114edb7116813c05b78a0e1f05bb7d18ec6f35b4127771928c24e288ab73`, observed `71cba1ad…f56e`.
  - `node_modules/clipboardy/fallbacks/windows/clipboard_i686.exe`: declared `fdaf49d7802993ee6c95e32fc488a4c78a0e69be3d1060749208e84428ab1a79`, observed `893075d07ce9dbee3da867cbed2d25c6787a805e55689e10e549d710421d4971`.
  - `node_modules/clipboardy/fallbacks/windows/clipboard_x86_64.exe`: declared `2f6ba528842c0bbaac9844eee746013dc11fd51fdde0d5632482ccf5d3cc8d98`, observed `cc2649ab…2b79`.
  - **[INF]** electron-builder hashed these files into the ASAR header and **then Authenticode-signed them**, which changed their bytes. It is harmless today because integrity validation is off, but these files would fail if integrity enforcement were turned on. The full-ASAR JS analysis `ev_0300795b…878b` reports the same 3 contradictions.
- **`package.json`** (SHA-256 `3b513f7ae46bfb4243d239e954dfdb02e0b89ef0c05fece9cf995d63337ead85`):
  - `name: "syncra"`, `version: "1.0.67"`, description `Syncra Desktop - Clipboard Sync`, homepage `https://github.com/prabhaskumra/starlight`, author `Nomad Devs LLC <support@nomaddevs.net>`, `main: "dist/electron/main.js"`, packageManager `npm@11.4.2`.
  - Dependencies: @angular/{common, compiler, core, forms, platform-browser, router} ^21.2.16, @angular/fire ^20.0.1, @ng-icons/core + heroicons ^33, auto-launch ^5.0.6, browser-image-compression ^2.0.2, clipboard-event ^1.6.0, clipboardy ^5.0.2, electron-store ^11.0.2, electron-updater ^6.6.2, express ^5.2.1, firebase ^11.10.0, heic2any ^0.0.4, rxjs ~7.8, tslib.
  - **No `productName`.** **[INF]** `app.getName()` is therefore `syncra` and userData is `%APPDATA%\syncra`, which is consistent with the uninstaller strings.
- **Resolved versions [WIN]:** electron-updater 6.6.2, builder-util-runtime 9.3.1, firebase 11.10.0, @firebase/{app 0.13.2, auth 1.10.8, firestore 4.8.0, storage 0.13.14, analytics 0.10.17, functions 0.12.9, database 1.0.20, messaging 0.12.22, app-check 0.10.1}, @angular/core 21.2.16, @angular/fire 20.0.1, rxfire 6.1.0, auto-launch 5.0.6, winreg 1.2.4, clipboardy 5.0.2, express 5.2.1, electron-store 11.0.2, heic2any 0.0.4, browser-image-compression 2.0.2.
- **App code tree (SHA-256 of each file in `evidence/appcode-sha256.txt`):**
  - Main process, plain `tsc` output (readable): `dist/electron/main.js` (32,295 B, `7c715953…3efa`), `preload.js` (`3ad5c5d4…7be9`), `picker-preload.js` (`212ca690…eca8`), `update-policy.js` (`f7e8767f…b508`), `main-test.js` (`225a4202…e744`), and `services/` with auto-launch (`74ec933e…`), clipboard-monitor (`c783491f…`), context-menu (`398c840b…`), notification (`da4523fe…`), picker (`f8a347dc…`), recent-items (`43b251fb…`), shortcuts (`d8b07d1e…`), tray (`739ffab5…`).
  - Renderer (Angular esbuild, minified): `dist/desktop/browser/index.html`, `main-G3LROKQC.js`, 21 `chunk-*.js`, `styles-YSTXTRDW.css`, and icons. `dist/desktop/3rdpartylicenses.txt`, `prerendered-routes.json` (`{"routes":{}}`).
  - **The served renderer is the copy in `app.asar.unpacked/dist/desktop/browser`.** I compared all 30 files with the in-ASAR copies and they are byte-identical.
- **`app.asar.unpacked/node_modules`**:
  - `clipboard-event` 1.6.0 (sudhakar3697/node-clipboard-event): `index.cjs`/`index.js` spawn `platform/clipboard-event-handler-win32.exe` via `execFile` and emit `change` on stdout `CLIPBOARD_CHANGE`. Linux/mac helpers and sources are also shipped.
  - `clipboardy` 5.0.2: `lib/windows.js` plus `fallbacks/windows/clipboard_x86_64.exe` and `clipboard_i686.exe`, and `fallbacks/linux/xsel`.
  - **Neither module is `require`d by any app code** (§4.3).

### 3.4 Helper executables [REA] + [WIN]
- **`clipboard-event-handler-win32.exe`** (23,320 B, `71cba1ad…f56e`, signed Nomad Devs LLC):
  - **REA `ev_dcc635e5…91b5`:** managed **.NET Framework 4.5** (`TargetFrameworkAttribute .NETFramework,Version=v4.5`), CLI runtime 2.5, flags il-only, 32-bit-required, strong-name-signed, 32-bit-preferred. Assembly `clipboard-event-handler-win32` 1.0.0.0, public key token `ef44ecb700b874d5`, MVID `04391106-281a-4d31-8e2c-4e560202bfae`. 7 TypeDefs, 17 MethodDefs. Entry token 0x06000007.
  - **REA `ev_5aaf4ea5…5e24`:** P/Invoke to `user32.dll` `AddClipboardFormatListener` and `SetParent` (winapi, SetLastError).
  - **[WIN]** It imports only `mscoree!_CorExeMain`. Its shipped source `.cs` creates a message-only window (`SetParent(Handle, HWND_MESSAGE=-3)`), registers `AddClipboardFormatListener`, and prints `CLIPBOARD_CHANGE` on `WM_CLIPBOARDUPDATE (0x031D)`.
  - **Status: shipped, never spawned.**
- **`clipboardy` `clipboard_x86_64.exe`** (347,080 B, `cc2649ab…2b79`, signed): REA `ev_b47cf2ef…1694` classifies it as not managed. [WIN] It is a MinGW-style native PE32+ with TimeDateStamp 2017-11-09 that imports USER32 `OpenClipboard`/`GetClipboardData`/`SetClipboardData`/`EmptyClipboard`/`CloseClipboard`, KERNEL32 `GlobalAlloc`/`Lock`, msvcrt and `CommandLineToArgvW`. **[INF]** It is the Rust "win-clipboard" CLI that clipboardy bundles. `clipboard_i686.exe` (459,544 B, `893075d0…4971`) is the 32-bit variant. **Shipped, never used.** `main.js` has a comment saying the Windows copy previously broke because clipboardy's helper "couldn't execute from inside the asar".
- **`elevate.exe`** (signed; REA `ev_9c4fb355…`): electron-builder's helper for per-machine installs.
- **Native `.node` addons:** none. I found 0 files, and REA `native_addon_bindings: 0` in `ev_0300795b…` and `ev_3d0bf620…`.

---

## 4. Main process (Electron) in detail. Source: `dist/electron/*.js` [WIN]

### 4.1 Boot sequence (`main.js`)
1. `require`s electron (`app, BrowserWindow, ipcMain, shell, clipboard, powerMonitor`), path, fs, url, **express**, `electron-updater` and the 8 services.
2. Sets `autoUpdater.logger = console`, `autoDownload = true` and `autoInstallOnAppQuit = true`.
3. On Windows it calls `app.setAppUserModelId('com.syncraapp.syncra')`, so toasts are attributed correctly.
4. Calls `app.requestSingleInstanceLock()`. A second instance quits; the first instance gets `second-instance` and restores, shows and focuses its window.
5. `app.whenReady()` runs `startLocalServer()` (unless `NODE_ENV=development`), then `createWindow()`. In packaged builds it calls `autoUpdater.checkForUpdates()` at once and then **every 6 h** via `setInterval`.
6. `window-all-closed` quits on non-darwin. `before-quit` sets `isQuitting`, stops the clipboard monitor, unregisters shortcuts and destroys the picker and tray.

### 4.2 Local HTTP server (`startLocalServer`)
- Express 5 serves `process.resourcesPath/app.asar.unpacked/dist/desktop/browser`, with an SPA fallback `get('*path')` returning `index.html`.
- It binds to **`localhost:49157`**. On error it tries **49158**, then **an OS-assigned port**.
- Headers on every response:
  - `Content-Security-Policy`:
    - `default-src 'self'`
    - `script-src 'self' https://apis.google.com https://www.googletagmanager.com`
    - `style-src 'self' 'unsafe-inline' https://fonts.googleapis.com`
    - `img-src 'self' data: blob: https://firebasestorage.googleapis.com https://storage.googleapis.com https://www.google-analytics.com https://*.google-analytics.com`
    - `connect-src 'self' https://*.googleapis.com https://*.firebaseio.com wss://*.firebaseio.com https://*.cloudfunctions.net https://identitytoolkit.googleapis.com https://securetoken.googleapis.com https://www.google-analytics.com https://*.google-analytics.com https://*.analytics.google.com https://www.googletagmanager.com`
    - `font-src 'self' data: https://fonts.gstatic.com`
    - `worker-src 'self' blob:`
    - `frame-src 'self' https://starlight-d1ce7.firebaseapp.com https://*.firebaseapp.com https://accounts.google.com https://apis.google.com`
    - `object-src 'none'; base-uri 'self'; form-action 'self'`
  - `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`.
- **[INF] Origin instability.** The renderer origin is `http://localhost:<port>`. localStorage, IndexedDB (where the Firebase Auth session lives) and `device_id` are all scoped to that origin. If 49157 is taken, the app falls back to 49158 or a random port and starts with **empty storage**. The user appears signed out, gets a **new `device_id`**, and is counted as a new device.
- **[INF]** The CSP does not allow `https://cdn.jsdelivr.net`. The browser-image-compression web worker `importScripts`s that CDN (§5.14), so it probably fails and falls back to main-thread compression.

### 4.3 Clipboard monitor (`services/clipboard-monitor.service.js`). This is the capture engine.
- `start(win)` reads the current text as `lastContent`, then **`setInterval(checkClipboard, 500)`**. The source comment says "Poll every 500ms for cross-platform compatibility".
- Each `checkClipboard()` tick:
  1. `isSensitiveCopy()` returns true if `clipboard.has(fmt)` for any `SENSITIVE_FORMATS` entry: `org.nspasteboard.ConcealedType`, `org.nspasteboard.TransientType`, **`ExcludeClipboardContentFromMonitorProcessing`**, **`Clipboard Viewer Ignore`**, `x-kde-passwordManagerHint`. Errors count as not sensitive.
  2. `clipboard.readText()`.
  3. If sensitive: `lastContent = current` and return. The secret never leaves the main process.
  4. If `current !== lastContent && current.trim().length > 0`, it sends `webContents.send('clipboard-changed', {content, timestamp: Date.now(), source:'local'})`.
- `writeToClipboard(content)` calls `electron.clipboard.writeText` and then sets `lastContent = content`. This is the **local echo suppression**: text the app writes is never re-captured.
- `manualCheck()` runs the same check on demand (IPC `sync-clipboard`, triggered by window focus or visibility).
- **Not captured automatically:** images, files, HTML/RTF formats. Image reading happens only through IPC `read-clipboard-image` when the user clicks (§4.5).
- **[INF]** Windows' other opt-out formats (`CanIncludeInClipboardHistory`, `CanUploadToCloudClipboard`) are **not checked**.
- **Unused:** `clipboard-event` (event-driven `AddClipboardFormatListener` .NET helper) and `clipboardy`. `grep require(` shows only electron, path, fs, url, express, electron-updater, auto-launch, events, https, http and os.

### 4.4 Windows (BrowserWindows) and navigation policy
| Window | Options | Content |
|---|---|---|
| Main | 1200×800, min 800×600, icon `resources/assets/images/app_icon.png`, `frame:false`, `titleBarStyle:'hidden'` (win32), `show:!startMinimized`, **webPreferences `{preload: preload.js, contextIsolation:true, nodeIntegration:false, sandbox:true}`** (webSecurity default true) | `http://localhost:<port>` (dev: `http://localhost:4200` + DevTools) |
| Quick picker (`picker.service.js`) | 560×440, `frame:false`, not resizable, minimizable, maximizable or fullscreenable, `skipTaskbar`, `alwaysOnTop` + `setAlwaysOnTop(true,'pop-up-menu')`, `setVisibleOnAllWorkspaces(true,{visibleOnFullScreen:true})`, bg `#1c1c1e`/`#ffffff` by theme, `{preload: picker-preload.js, contextIsolation:true, nodeIntegration:false, sandbox:true}` | `loadFile(resources/assets/picker/picker.html)`. Page CSP `default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'` |
| PDF preview (IPC `open-pdf`) | 900×1000, `autoHideMenuBar`, `{sandbox:true, nodeIntegration:false, contextIsolation:true}`, no preload. Title fixed (`page-title-updated` prevented) | PDF fetched with `net.fetch` into `%TEMP%\syncra-pdf-XXXX\<sanitized>.pdf` (mode 0o600), loaded with `loadFile`, temp dir deleted on close |
| `main-test.js` (dead code, shipped) | default prefs | `loadURL('https://electronjs.org')` |

- **Main window `will-navigate`:** blocked unless the URL `startsWith("http://localhost:"+port)`. Blocked URLs go to `openExternalIfSafe`, which allows http/https only.
- **`setWindowOpenHandler`:** allows popups only for `starlight-d1ce7.firebaseapp.com`, `*.firebaseapp.com`, `accounts.google.com` and `apis.google.com` (Firebase `signInWithPopup`). Everything else goes to the external browser and is denied in-app.
- Closing the window **hides** it unless `isQuitting` is set (tray app).
- Picker: all `will-navigate` events prevented, `window.open` denied, hides on `blur` unless DevTools is open, re-pushes items on `did-finish-load`, and is positioned centred and one-third down on the display under the cursor.
- **[INF] Navigation check weakness.** The check is a string prefix, so `http://localhost:49157@evil.example/` passes it (userinfo trick). The preload bridge attaches to the window, not the origin, so any page that got into the main window would get `window.electron`. Only `update-recent-items`, `update-sync-state` and the shortcut setters check `event.sender`, and they check webContents identity, not URL. Exploiting this needs a prior injection or navigation primitive.

### 4.5 IPC surface (complete)
REA counts for the full app (`ev_0300795b…878b`): 33 main handlers, 35 literal channels, 5 renderer transmissions, 3 renderer listeners, 2 context-bridge APIs, 8 exposed members, `sender_validation_observations: 0`. The last figure is a REA limitation, because the code does compare `event.sender`. REA's list of 34 literal channels for the app-code subset (`ev_3d0bf620…`) is in `evidence/analyze-js-appcode-subset.ipc-summary.txt`.

**Preload `window.electron`** (`contextBridge.exposeInMainWorld('electron', {send, on, invoke})`) with three allow-lists:
- `send` (renderer→main fire-and-forget): `clipboard-sync`, `settings-update`. **Neither has an `ipcMain.on` handler**, so both are dead.
- `on` (main→renderer, returns an unsubscribe function): `clipboard-changed`, `settings-loaded`, `show-quick-popup`, `copy-last-item`, `navigate-to-settings`, `show-about`, `open-notifications`, `clipboard-item-copy`, `clipboard-item-pin`, `clipboard-item-delete`, `clipboard-item-open-url`, `clipboard-item-download`, `clipboard-item-share`, `refresh-clipboard`, `clear-clipboard-except-pinned`, `clear-clipboard-all`, `show-paste-history`, `focus-search`, `set-auto-sync`, `update-available`, `update-error`, `update-download-progress`, `update-downloaded`.
- `invoke` (request/response): `get-app-version`, `read-clipboard-text`, `read-clipboard-image`, `sync-clipboard`, `get-settings`, `set-auto-launch`, `get-auto-launch-status`, `write-clipboard`, `show-window`, `hide-window`, `minimize-window`, `maximize-window`, `close-window`, `is-maximized`, `get-platform`, `show-context-menu`, `show-notification`, `check-for-updates`, `download-update`, `install-update`, `download-file`, `copy-image`, `open-external`, `open-pdf`, `update-tray-unread`, `update-recent-items`, `update-sync-state`, `get-quick-picker-shortcut`, `set-quick-picker-shortcut`, `reset-quick-picker-shortcut`, `suspend-quick-picker-shortcut`. A non-listed channel rejects with `Invalid channel`.

**Picker preload `window.picker`:** `platform`, `onItems(cb)` (`picker-items`), `onReset(cb)` (`picker-reset`), `select(id)` → invoke `picker-select`, `close()` → invoke `picker-close`.

**`ipcMain.handle` handlers (32) and their behaviour:**

| Channel | Behaviour | Sender check |
|---|---|---|
| `get-app-version` | `app.getVersion()` | no |
| `read-clipboard-text` | `clipboard.readText()` or `''` | no |
| `read-clipboard-image` `{full}` | Returns null if formats include `text/uri-list` (file copy) or the image is empty. Otherwise `{png: toPNG(), w, h}` when full, or `{thumbnail: dataURL (≤240 px wide, 'good'), w, h}` | no |
| `set-auto-launch` (bool) | `AutoLaunchService.enable/disable` → `{success}` | no |
| `get-auto-launch-status` | `isEnabled()` | no |
| `write-clipboard` (text) | `clipboardMonitor.writeToClipboard` (echo-suppressed) | no |
| `sync-clipboard` | `clipboardMonitor.manualCheck()` | no |
| `show-window`, `hide-window`, `minimize-window`, `maximize-window` (toggle), `close-window` (hides), `is-maximized`, `get-platform` | window controls / `process.platform` | no |
| `show-context-menu` `{menuType,itemId,…}` | Native menus `clipboard-item`, `clipboard-list`, `text-field` (§4.8). **Never invoked by the renderer** | no |
| `show-notification` `{title,body,icon,silent,urgency,actions}` | Electron `Notification`. Click shows and focuses. `action` sends `notification-action` (not in preload allow-list, so dropped) | no |
| `update-tray-unread` (n) | Tray tooltip `Syncra — n new` and menu item; `app.setBadgeCount` | no |
| `update-recent-items` (items[]) | Mirrors the renderer's items into the tray and picker after validation (§4.7) | **yes** (`event.sender === mainWindow.webContents`) |
| `update-sync-state` `{autoSync}` | Tray "Pause syncing" checkbox | **yes** |
| `get-quick-picker-shortcut` | Current accelerator | no |
| `set-quick-picker-shortcut` (acc) | Validates, rebinds, persists to `shortcuts.json` | **yes** |
| `reset-quick-picker-shortcut` | Back to default, deletes `shortcuts.json` | **yes** |
| `suspend-quick-picker-shortcut` (bool) | Releases or re-takes the hotkey while the user records a new one | **yes** |
| `check-for-updates` | `{available: result.isUpdateAvailable}`. In dev it returns a message | no |
| `download-update` | `autoUpdater.downloadUpdate()` | no |
| `install-update` | `isQuitting=true`, destroy window, `setImmediate(quitAndInstall(true,true))` | no |
| `copy-image` `{url}` | `isAllowedUrl` (https and host ends with `.googleapis.com` or `.firebasestorage.app`), `https.get`, `nativeImage.createFromBuffer`, `clipboard.writeImage` | no |
| `download-file` `{url, filename}` | `isAllowedUrl`. The filename is reduced to `basename` and characters outside `[a-zA-Z0-9._-]` become `_`. `session.once('will-download')` saves to `%USERPROFILE%\Downloads\<name>` | no |
| `open-external` `{url}` | `shell.openExternal` only for `http:`/`https:` | no |
| `open-pdf` `{url,title}` | `isAllowedUrl`, then fetch to temp file and open in a sandboxed window | no |
| `picker-select` (id) | Only from the picker webContents; `copyRecentItem(id)`, hide on success | **yes** |
| `picker-close` | Only from the picker | **yes** |

**`webContents.send` main→renderer emissions:**
- From main.js: `clipboard-changed`, `set-auto-sync`, `update-available`, `update-error` `{message}`, `update-download-progress`, `update-downloaded`.
- From the tray: `navigate-to-settings`, `show-about`, `open-notifications`.
- From the context menu: `clipboard-item-copy|pin|open-url|download|share|delete`, `refresh-clipboard`, `clear-clipboard-except-pinned`, `clear-clipboard-all`.
- From the notification service: `notification-action`.
- To the picker: `picker-items`, `picker-reset`.

**Dead or mismatched channels [WIN]:**
- Invoke `get-settings` has no handler.
- `settings-loaded`, `show-quick-popup`, `copy-last-item`, `show-paste-history` and `focus-search` are allow-listed but never emitted. The renderer's `onShowQuickPopup` and `onCopyLastItem` wrappers exist but are never subscribed.
- `notification-action` is emitted but not allow-listed.
- None of the `clipboard-item-*` events have renderer listeners.

### 4.6 Tray (`services/tray.service.js`)
- Icon `resources/assets/icons/tray/icon-16x16.png` on win32. Tooltip `Syncra - Clipboard Sync`, or `Syncra — N new` when there are unread notifications. **Left-click toggles the window** on Windows and Linux.
- Context menu, rebuilt on every state change:
  - `Show Syncra`
  - `Quick Paste` (shows the accelerator, display only, opens the picker after 80 ms)
  - `Pause syncing` (checkbox = `!autoSync`, sends `set-auto-sync` to the renderer, which owns the setting)
  - `Notifications (N)` when unread > 0 (shows the window and sends `open-notifications`)
  - Separator, `Recent` header, then up to **8** recent items. Labels: the first non-empty line clipped to 48 characters, or `Image from <device>`, with `&` escaped to `&&`. Click calls `copyRecentItem`.
  - `Settings` (sends `navigate-to-settings`), `About Syncra` (sends `show-about`), `Quit` (`app.quit()`).

### 4.7 Recent items and quick picker (`recent-items.service.js`, `picker.service.js`, `picker.html`)
- `RecentItemsService.set(raw)` validates each item:
  - `id` is a non-empty string.
  - `type` is one of `text`, `richText`, `url`, `code`, `image`.
  - `content` is at most **200,000** characters, and non-image content must be non-empty.
  - Images need a string `imageUrl`.
  - At most **100** items, sorted newest first. It emits `changed`. `clear()` empties the list on sign-out.
- The picker receives items with content clipped to **2,000** characters.
- `picker.html` (inline script):
  - Search over content, deviceName and type label, sorted pinned first then newest, with labels TEXT/HTML/URL/CODE/IMG.
  - Keys: ↑/↓, Enter copies, Esc closes, **Ctrl+1–9** quick pick. A failed copy shows "Couldn't copy that item".
- `copyRecentItem(id)`: images go through `copyImageFromUrl(imageUrl)` (allow-listed hosts only). Text goes through `clipboardMonitor.writeToClipboard`, so it is not re-captured.
- **No paste simulation:** the app never sends keystrokes. The user presses Ctrl+V.

### 4.8 Context menus (`context-menu.service.js`). Implemented but unreachable.
- `clipboard-item`: Copy (Ctrl+C), Pin/Unpin, Copy as Plain Text (writes `options.text` directly), Open URL, Save Image/File As…, Share, Delete (Del).
- `clipboard-list`: Refresh (Ctrl+R), Clear All (Keep Pinned), Clear All, Settings (Ctrl+,).
- `text-field`: Cut, Copy, Paste roles and more.

### 4.9 Global shortcut (`shortcuts.service.js`)
- The default **`CommandOrControl+Alt+V`** (Ctrl+Alt+V on Windows) toggles the quick picker.
- `isValidAccelerator`: modifiers come from `{CommandOrControl, Command, Control, Alt, Super, Shift}` with no duplicates and at least one non-Shift modifier. The key must match `[A-Z0-9]`, `F1`–`F24` or `Space`.
- The binding persists in **`%APPDATA%\syncra\shortcuts.json`** as `{"quickPicker": "<acc>"}`. If the saved combo is taken, the app falls back to the default. If a new combo fails, the previous one is kept with "Another app is already using that shortcut".
- **[INF]** On keyboard layouts with AltGr (Polish, German and others), Ctrl+Alt+V equals **AltGr+V**, so typing that character opens the picker instead.

### 4.10 Auto-start (`services/auto-launch.service.js` + `auto-launch` 5.0.6 + `winreg` 1.2.4)
- Constructed as `new AutoLaunch({name:'Syncra', path: app.getPath('exe'), isHidden:true})`.
- On Windows it writes **`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value `Syncra` = `"<…>\Syncra.exe" --hidden`**. The write spawns `%windir%\system32\reg.exe` via `child_process.spawn`. If a Squirrel `update.exe` sat beside the app it would use `update.exe --processStart … --process-start-args "--hidden"` instead (not the case here).
- It is enabled only from Settings via IPC. Nothing enables it automatically at first run.
- **[INF] Bug.** `wasLaunchedAtLogin()` uses `app.getLoginItemSettings().wasOpenedAtLogin`, which Electron documents as macOS-only. No code reads `process.argv` for `--hidden`. On Windows, a login start therefore **shows the window**. Only the updater's `start-hidden-once` marker hides it.

### 4.11 Notifications (`services/notification.service.js` + `requestNotificationPermission`)
- Electron `Notification` = Windows toast under AUMID `com.syncraapp.syncra`.
- First run shows a silent toast "Syncra is ready / You'll be notified when clipboard items sync from your other devices." The flag persists in **`%APPDATA%\syncra\notification-flag.json`** (`{"requested":true}`). The source comment explains that electron-store v11 is ESM-only, could not be `require`d, and threw "is not a constructor".
- Helper templates defined (only `show()` is used via IPC): `showClipboardSynced`, `showItemAdded`, `showSyncError` (urgency critical), `showPremiumLimitReached` (Upgrade/Dismiss actions), `showUpdateAvailable`. Actions only work on macOS, as the source notes.

### 4.12 Auto-update (`main.js` + `update-policy.js` + electron-updater 6.6.2)
- Generic provider. **Feed:** `https://storage.googleapis.com/starlight-d1ce7-desktop-releases/desktop/latest.yml`. I fetched it read-only and saved it as `evidence/remote-latest.yml`:
  ```yaml
  version: 1.0.67
  files:
    - url: Syncra Setup 1.0.67.exe
      sha512: TB+yk64OAJK7Rj6yA4dQ5XjCqCfeJeAbVUHin3wKCidztOatBBFZUfUEoAb61i51zaPGAtEhREG35MaqN/fQKg==
      size: 113169848
  path: Syncra Setup 1.0.67.exe
  sha512: TB+yk64OAJK7Rj6yA4dQ5XjCqCfeJeAbVUHin3wKCidztOatBBFZUfUEoAb61i51zaPGAtEhREG35MaqN/fQKg==
  releaseDate: '2026-11-24T06:57:50.767Z'
  ```
  The base64 sha512 decodes to the downloaded file's SHA-512.
- **Integrity checks:**
  1. The download is checked against the feed's sha512.
  2. **Authenticode publisher check** (`windowsExecutableCodeSignatureVerifier.js`) runs `set "PSModulePath=" & chcp 65001 >NUL & powershell.exe -NoProfile -NonInteractive -InputFormat None -Command "Get-AuthenticodeSignature -LiteralPath '<tmp>' | ConvertTo-Json -Compress"`. It requires `Status==0` (Valid) and a Subject CN that matches `publisherName: ["Nomad Devs LLC"]`. It logs a warning when it validates using CN only.
  - Cache directory: `%LOCALAPPDATA%\syncra-updater` (`installer.exe` per the NSIS strings).
- **Schedule:** check at launch and every 6 h. `autoDownload=true`, `autoInstallOnAppQuit=true`.
- **Silent install policy** (`update-policy.js`, `AUTO_INSTALL_IDLE_SECONDS = 120`): when `update-downloaded` fires and the platform is not Linux, a watch runs every **60 s**. It installs when `updateReady && !quitting && !windowVisible && !pickerVisible && powerMonitor.getSystemIdleTime() ≥ 120`. Before installing it writes **`%APPDATA%\syncra\start-hidden-once`** (epoch ms, honoured for 5 min) and calls `quitAndInstall(isSilent=true, isForceRunAfter=true)`. If the app has not quit within **2 min**, it gives up and clears the marker.
- The renderer `UpdateToast` shows "Update ready / vX has been downloaded. Restart to apply it." with Restart now (invoke `install-update`) and Later.
- There is no delta, blockmap or differential use visible. **[GAP]** Whether a `.blockmap` exists on the bucket was not checked.

### 4.13 Other main-process facts
- Deep links and protocol handlers: **none**. No `setAsDefaultProtocolClient`, and no `URL Protocol` in the NSIS strings.
- File drop: handled in the **renderer** (§5.14), not the main process.
- Active-window detection, keyboard hooks, paste injection: **none in app code**.
- Credential storage: no `safeStorage`, keytar or DPAPI calls in app code (§7.3).

---

## 5. Renderer (Angular) architecture. Source: `dist/desktop/browser` (pretty-printed in `beautified\`) [WIN]

### 5.1 Bootstrap and providers (`main-G3LROKQC.js`, `8f6418a4…c37f`)
- `bootstrapApplication(AppComponent, {providers})` with:
  - zone change detection
  - `provideRouter(routes)`
  - `provideFirebaseApp(() => initializeApp(environment.firebase))`
  - `provideAuth(() => getAuth())`, `provideFirestore(() => getFirestore())`, `provideStorage(() => getStorage())`
  - **`provideFunctions(() => getFunctions())`**. No region argument, so **[INF] `us-central1`**.
  - `provideAnalytics(() => getAnalytics())` and `ScreenTrackingService`
  - **No App Check, Messaging or Database providers.**
- In production (`!isDevMode()`), `console.log`, `console.debug` and `console.info` are no-ops.
- **Routes:**
  - `''` → `/splash`
  - `splash` (chunk-ICD5ZJ3S): authenticated → `/home`; else `onboarding_completed` → `/login`; else `/onboarding`
  - `onboarding` (YUUZOUPF): sets `onboarding_completed=true`
  - `verify-email` (AGXIMC7M)
  - `login` (UCTJRPNJ)
  - `''` MainLayout (RBRZDNE3) with `canActivate`, which waits for `authStateReady`. Unauthenticated → `/login`; password provider with unverified email → `/verify-email`. Children: `home` (KY753WJ6 ClipboardList), `devices` (TKBU2GHS), `settings` (EB76K4HC), `premium` (6ODQERUO)
  - `**` → `/splash`
- **AppComponent:** applies the theme, starts the accent service and reads the app version over IPC. On a user change (`distinctUntilChanged(uid)`) it runs `deviceService.registerDevice()` and `startPeriodicUpdates()`, and in Electron also `syncManager.start()`, `desktopCommands.start()` and `recentItemsBridge.start()`. On sign-out it stops all of them and sends an empty recent list. `window` `focus` and `visibilitychange` trigger `syncManager.checkClipboard()` (IPC `sync-clipboard`).
- **Environment object (chunk-M3G4IJ42):** `{production:false, appVersion:"1.0.0-dev", firebase:{…}}` (§6.1). **[INF]** A non-production environment file was shipped; it is used for analytics `app_version` and web fallbacks.

### 5.2 Clipboard sync manager (`main-G3LROKQC.js` class `L`). This is the cloud upload path.
- **State:** `isRunning`, **`lastSyncedContent`** (dedupe and loop guard), `offlineQueue[]` (in memory only), `lastBlockedContent`.
- `start()`: subscribes to IPC `clipboard-changed` and calls `handleLocalClipboardChange(e)`, which:
  1. Returns if auto-sync is off (`localStorage clipboard_auto_sync === "false"`) or **`e.content === lastSyncedContent`**.
  2. If `!navigator.onLine` (connectivity signal): pushes `{content, type: detectType(content), timestamp}` onto `offlineQueue`, sets `lastSyncedContent`, and returns.
  3. If `!await firestoreService.canAddClipboardItem()`: logs `Clipboard limit reached: current/limit` and shows the toast **"Not synced — history full / Delete items or upgrade to keep syncing"** (5 s, once per distinct content).
  4. Otherwise `addItemToFirestore(content, type)` builds `ClipboardItem{id: randomUUID, content, type, deviceName: localStorage device_name || "Desktop - Windows", timestamp: new Date(), isPinned:false}`, calls `firestoreService.addClipboardItem`, and sets `lastSyncedContent`.
  5. On error while offline, the item is queued.
- `processOfflineQueue()` runs when connectivity goes offline→online (Angular `effect`). It drains up to **100** items while online and `canAddClipboardItem()` holds, and re-queues failures.
- `syncItem()` is the same logic for explicit adds. `getQueuedOperationsCount()`.
- **Type detection (chunk-K4BKTVVT `c(s)`):**
  - **`url`**: trimmed text with no whitespace that parses as an `http:`/`https:` URL.
  - **`code`**: matches any of `function x(`, `const x =`, `let x =`, `var x =`, `class X`, `import … from`, `export default|const|class|function`, `{…;…}`, `x(...) {`.
  - **`richText`**: contains HTML tags (a, b, i, u, p, br, hr, div, span, img, ul, ol, li, h1–6, table, tr, td, th, em, strong, code, pre, html, body, head, style, script).
  - Otherwise **`text`**.

### 5.3 Inbound path and how a remote item is "applied"
- `ClipboardListComponent` (chunk-KY753WJ6) subscribes to `firestoreService.getClipboardItems$()`. This is `collectionData(query(users/{uid}/clipboard_items, orderBy('timestamp','desc')), {idField:'id'})`, a **realtime Firestore listener over the WebChannel transport**.
- The first snapshot primes `knownItemIds`. Later snapshots run `checkForRemoteNotifications`. Notifications go only to **Electron + Premium + `notifications_enabled !== "false"`** users, and only for new ids whose `deviceName !== this.deviceName`. The toast is either "Clipboard Synced" with an 80-character preview, "Image from X", "File from X: name", or "N new items from X".
- **Remote items are never written to the OS clipboard automatically.** Clicking a card calls `copyToClipboard`:
  - Images: IPC `copy-image` (in a browser, `fetch` + `navigator.clipboard.write`).
  - Text: IPC `write-clipboard`, so it is not re-captured.
- `RecentItemsBridge` (main-G3LROKQC class `V`) subscribes to the same stream with `debounceTime(300)`. It excludes `type==='file'`, puts pinned items first, takes the first 100, maps them to `{id, type, content ('' for images), deviceName, timestamp ms, isPinned, imageUrl}`, and invokes `update-recent-items`. This feeds the tray and the picker.

### 5.4 Loop prevention and dedupe (summary)
| Layer | Mechanism |
|---|---|
| Main poller | `lastContent` compare; `writeToClipboard` pre-sets `lastContent` |
| Renderer sync | `lastSyncedContent` compare (single-slot) |
| Manual paste | `addPastedText` rejects text already present (`items().some(a => a.content === text)`): "Already in your history" |
| Inbound | No auto-apply, so there is no echo loop |
| Notifications | Own-device filter by **name** (`deviceName`), not id. **[INF]** Two devices with the same name suppress each other's notifications |

### 5.5 Firestore service (chunk-BDACAMEJ class `Ot`, `13fc62d3…73ae3`)
- `getClipboardItems$()`: described above. Returns `[]` with a warning when there is no uid.
- `canAddClipboardItem()`:
  - No uid → false.
  - **Premium → true without counting** (unlimited).
  - Otherwise `getCountFromServer(users/{uid}/clipboard_items).count < limits.maxClipboardHistory`.
  - **Any error → false.** **[INF]** A network or permission failure therefore shows the misleading "history full" toast.
- `getClipboardItemCount()` is the count aggregation, and `getClipboardLimitInfo()` returns `{current, limit}`.
- `addClipboardItem(item)` re-checks the limit (throws `Clipboard history limit reached`), then `setDoc(users/{uid}/clipboard_items/{item.id}, item.toFirestore())`.
- `updateClipboardItem(id, patch)` is `updateDoc`. `togglePin` updates `{isPinned: !current}`.
- `deleteClipboardItem(id)` calls `getDoc`, then deletes the Storage objects for `imageUrl`, `fileUrl` and `thumbnailUrl` (path parsed from `/o/<path>?`), then `deleteDoc`.
- `clearItems({includePinned, includeMedia})` and `deleteItems(items)` go through `deleteItemsWithMedia`: Storage deletes run in parallel, then **`writeBatch` in chunks of 500** deletes. `clearAllItems` and `clearUnpinnedItems` also exist.
- **ClipboardItem model** (chunk-BDACAMEJ class `V`):
  - Enum: `text`, `richText`, `image`, `url`, `code`, `file`.
  - `toFirestore()` writes `{id, content, timestamp: ISO-8601 string, deviceName, type, isPinned}` plus optional `imageUrl`, `thumbnailUrl`, `fileSize`, `fileName`, `fileMimeType`, `fileExtension`, `fileUrl`.
  - `fromFirestore()` accepts a Firestore `Timestamp` or a string for `timestamp`. Defaults: `deviceName "Unknown Device"`, `type "text"`.
- **SyncSettings** (class `J`): signal `autoSync` persisted in `localStorage['clipboard_auto_sync']`, default true.
- **DesktopCommands** (class `xt`):
  - An `effect` mirrors `autoSync` to IPC `update-sync-state`.
  - Subscribes to `navigate-to-settings`, `show-about` and `set-auto-sync`.
  - Ctrl/Cmd+F focuses search on `/home`.
  - Pending flags handle requests made from other routes.

### 5.6 Connectivity (chunk-ILSKEEXL)
- `isOnline` signal from `window` `online`/`offline` events plus `navigator.onLine`.
- At startup it calls **`enableIndexedDbPersistence(firestore)`**, a deprecated API. I confirmed the minified symbol `$1 = K(gv)`: `gv` logs "enableIndexedDbPersistence() will be deprecated…". Errors handled: `failed-precondition` (multiple tabs) and `unimplemented`.
- When coming online it calls `enableNetwork`.

### 5.7 Device service (chunk-HTSVHNOM)
- `device_id`: `localStorage` value, or `crypto.randomUUID()` stored on first use.
- `device_name`: `localStorage` value, or `"Desktop - " + platformName`, where platformName comes from `navigator.platform`/userAgent: macOS, Windows, Linux or Unknown.
- `registerDevice()` runs `setDoc(users/{uid}/devices/{deviceId}, {id, name, platform: 'desktop'|'web', appVersion (IPC get-app-version), osVersion: platformName, lastActive: serverTimestamp(), fcmToken: null}, {merge:true})`.
- `startPeriodicUpdates()` checks every **5 min** and writes `lastActive` only if **≥1 h** has passed since the last write.
- `getDeviceCount(uid)` is a count aggregation. `getPlatformsByName()` maps name → platform (`mixed` on conflict).
- **No device-limit enforcement at registration** (§8).

### 5.8 Devices page (chunk-TKBU2GHS)
- Lists `users/{uid}/devices` with the current device first, then by `lastActive` descending. A device is **inactive after 30 days** (`720 h`).
- Rename: `updateDoc {name}`, also updating localStorage when it is the current device.
- Remove: `deleteDoc`.
- Limit UI:
  - "N of M devices on the Free plan".
  - "One device left…" when `count ≥ max-1`.
  - "Over your device limit…" / "Device Limit Reached" upgrade dialog, which uses premium figures from `config/plan_limits`.

### 5.9 Notifications inbox and admin pop-up campaigns (chunk-RBRZDNE3)
- **NotificationsService:**
  - `users/{uid}/notifications`: `orderBy('createdAt','desc')`, `limit(50)` stream.
  - Unread stream: `where('read','==',false)`.
  - `markRead` is `updateDoc {read:true}`; `markAllRead` uses a `writeBatch`; `delete` is `deleteDoc`.
  - Model: `{id, title, body, type (default 'admin_message'; 'popup'), read, createdAt, campaignId, action{type,…}, actionLabel, endAt}`.
- The bell component shows a desktop toast for each **new, unread, non-popup** notification and pushes the unread count to IPC `update-tray-unread`. The tray's `open-notifications` opens the popover.
- **PopupService:**
  - Calls the **`getPopup`** callable `{platform:'desktop'|'web', appVersion (validated /^\d+(\.\d+){0,3}$/), supportedActions:[open_premium, open_devices, open_settings, open_referral, open_link, got_it, (+update_app on desktop)]}` and gets `data.campaign`.
  - Preloads `campaign.imageUrl` with a 3 s timeout. Records events via **`recordPopupEvent`** `{campaignId, event: 'shown'|'action'|'not_now'|'inbox_action', platform, showNumber, test}`. Analytics events `popup_shown`, `popup_action` and `popup_not_now` are skipped when `test` is set.
  - Actions route to `/premium`, `/devices` or `/settings`. `update_app` invokes `check-for-updates`. `open_link` is allowed only for https on `syncraapp.com`, `apps.apple.com` or `play.google.com` (and subdomains) and opens via IPC `open-external`.
  - The check is scheduled **2 s** after MainLayout init when visible, and again after the window has been away **≥ 30 min** (`RESUME_AFTER_MS = 1,800,000`).

### 5.10 Settings (chunk-EB76K4HC)
- Auto-launch toggle (IPC), theme (`theme`: system/light/dark), accent (`accent`), auto-sync toggle, and a notifications toggle (`notifications_enabled`, **effective only for Premium**).
- Quick-picker shortcut recorder: suspends the hotkey, then runs set or reset over IPC.
- Usage bar: count / `maxClipboardHistory`. Device count. App version. Clear-history request. "Check for updates".
- **Referral:**
  - Feature flag `config/features.referralsEnabled !== false`.
  - **`getOrCreateReferralCode`** `{}` returns `{code, rewardDays, …}` (the UI says "You both get N days of Premium").
  - Share URL **`https://syncraapp.com/r/<code>`**.
  - **`redeemReferralCode`** `{code}`: input uppercased with spaces and dashes removed. Error mapping: not-found, failed-precondition, resource-exhausted, unauthenticated, invalid-argument.
- **Promo:** **`redeemPromoCode`** `{code}` with errors not-found, failed-precondition, resource-exhausted ("reached its redemption limit") and unauthenticated. Success shows "Promo code redeemed — enjoy your trial!".

### 5.11 Login, verify email, onboarding (UCTJRPNJ, AGXIMC7M, YUUZOUPF)
- **Auth providers:** **Google** (`GoogleAuthProvider`, popup; main.js's window-open allow-list exists for this), **Email/Password** (sign in; sign up followed by `sendEmailVerification`), and **password reset**.
- Links shown: `https://syncraapp.com/privacy-policy` and `https://syncraapp.com/terms`.
- Verify-email screen: reload the user and check `emailVerified`; resend; sign out.
- Every successful sign-in waits 500 ms, then navigates to `/home`.

### 5.12 AuthService and Analytics (chunk-M3G4IJ42 classes `Dw`, `Bc`)
- `user$ = authState(auth)`, plus `authStateReady` promise and a `currentUser` signal.
- **`ensureUserDocument`:** `users/{uid}`. If the document exists it does `setDoc({email, lastActive: serverTimestamp()}, {merge:true})`; otherwise `setDoc({email, createdAt: serverTimestamp(), lastActive: serverTimestamp()})`.
- `needsEmailVerification()` returns true when the provider is `password` and the email is not verified.
- Auth error mapping covers invalid-email, user-disabled, user-not-found, wrong-password, email-already-in-use, weak-password ("at least 6 characters"), too-many-requests and network-request-failed.
- **AnalyticsService `track(name, params)`:** `logEvent(analytics, name, {platform: 'desktop'|'web', app_version: environment.appVersion, …params})`.
  - **[INF] Bug:** `app_version` is always **`"1.0.0-dev"`**.
  - Events: `sign_up {method: google|email}`, `login {method}`, `premium_view` (Premium page opened by a non-premium user), `popup_shown`, `popup_action`, `popup_not_now` `{campaign_id, type, show_number}`.
  - AngularFire `ScreenTrackingService` sends `screen_view` on router navigation.
  - **[INF]** GA4 `page_view` is sent by default, Firebase Installations is used, and gtag.js loads from `www.googletagmanager.com` (allowed by the CSP).

### 5.13 Premium / paywall (chunk-NQY3GGPC `xe` PremiumService, `N` ConfigService; chunk-6ODQERUO page)
- **Fallback plan table (hard-coded):**

| Tier | maxClipboardHistory | maxDevices | maxImageSize | maxFileSize | image / file uploads | features | price |
|---|---|---|---|---|---|---|---|
| free | **10** | 2 | 10,485,760 (10 MB) | 26,214,400 (25 MB) | true / true | basic_sync | — |
| premium_monthly | 1000 | 10 | 10 MB | 52,428,800 (50 MB) | true / true | unlimited_history, cross_device_notifications, image_clipboard, secure_encryption | USD 4.99 |
| premium_yearly | 1000 | 10 | 10 MB | 50 MB | true / true | + priority_support | USD 49.99 ("save 17%") |

- **ConfigService** reads Firestore **`config/plan_limits`** after a 500 ms delay, caches it for **1 h**, and retries once after 2 s on failure.
  - Parse defaults for `free` when fields are missing: maxClipboardHistory **5**, maxDevices 2, image and file size **0**, uploads **false**.
  - Missing tiers are merged from the fallback table.
  - Debug logging is enabled when `hostname !== localhost`. Because the app runs on localhost, `DEBUG` is effectively off. The `isProduction()` check uses the hostname, a quirk.
- **PremiumService:**
  - The initial `limits` signal is `{5, 2, 0, 0, false, false}`.
  - `getPremiumStatus$()` maps `user$` to `docData(entitlements/{uid})` and then `PremiumStatus.fromEntitlement`. That function takes `tier` (default `free`), `expiresAt` (Timestamp or string) and `lastVerifiedAt`. It is premium when `tier !== 'free'` and the subscription has not expired. `autoRenew` is always false.
  - Also exposes `getLimits`, `getMaxClipboardHistory`, `getMaxDevices`, `getMaxImageSize`, `getMaxFileSize`, `canUploadImages/Files`, `getDaysUntilExpiration` (999999 if no expiry), `refreshPremiumStatus()` (only re-reads config) and `redeemPromoCode()`.
- **Premium page:**
  - Plan comparison table.
  - **Displayed prices $2.99/month and $19.99/year ("Save 44%")**, which **contradict** the fallback table's $4.99 and $49.99.
  - Buttons read **"Upgrade on Mobile"**: "For now, upgrades are only available on the iOS or Android app…; your Premium status will sync to this device automatically."
  - "Already purchased? Sync status" calls `refreshPremiumStatus()` and toasts "Premium confirmed" or "No subscription found / Purchase in the iOS or Android app".
- **Enforcement points (client):**
  - Auto-sync checks `canAddClipboardItem`.
  - Manual add and paste use `itemCount() >= maxItems()`, which shows "You've reached your clipboard limit (N items). Upgrade to Premium for M items!".
  - Uploads check `maxImageSize` and `maxFileSize` ("Image/File size exceeds the X MB limit for your plan"). Multi-file uploads are truncated to the remaining slots.
  - The device limit is **UI only**.
  - Remote-item notifications are **Premium only**.
- **[INF] Inconsistency:** Premium bypasses the count check during auto-sync (unlimited), while the list UI still caps manual adds at 1000.

### 5.14 Uploads: images and files (chunk-KY753WJ6 `Ur` ImageStorage, `jr` FileStorage, ClipboardList)
- **Sources:** the Paste button (`lightningPaste`, which reads clipboard text first and then `read-clipboard-image {full:true}` as a PNG named `Clipboard image YYYY-MM-DD HH:MM:SS.png`), the DOM `paste` event (files or `text/plain`), the file picker, and **drag-and-drop**. Drop uses `webkitGetAsEntry` and skips folders with "Skipped N folders".
- **Images:**
  1. Check size ≤ `maxImageSize` and MIME `image/*`.
  2. HEIC/HEIF is converted to JPEG q0.92 via **heic2any** (emscripten libheif, blob worker).
  3. Thumbnail: `createImageBitmap` scaled to 600 px wide on an `OffscreenCanvas`, JPEG q0.85.
  4. Compression with browser-image-compression `{maxSizeMB:1, maxWidthOrHeight:1920, useWebWorker:true, fileType:'image/jpeg'}`. The default `libURL` is `https://cdn.jsdelivr.net/npm/browser-image-compression@2.0.2/dist/browser-image-compression.js`.
  5. Upload to **`users/{uid}/images/{uuid}.jpg`** and **`users/{uid}/thumbnails/{uuid}_thumb.jpg`** (contentType image/jpeg), then `getDownloadURL()`.
  6. Write a ClipboardItem with `content = imageId`, `type='image'`, `imageUrl`, `thumbnailUrl` and `fileSize`.
- **Files:**
  1. Check size ≤ `maxFileSize`.
  2. Upload to **`users/{uid}/files/{uuid}.{ext}`** (ext from the filename, default `bin`).
  3. Write a ClipboardItem with `content = fileId`, `type='file'`, `fileName`, `fileUrl`, `fileSize`, `fileMimeType` (default `application/octet-stream`) and `fileExtension`.
- **Downloads:** Electron uses IPC `download-file`; browsers fall back to fetch plus a blob anchor. PDFs open through IPC `open-pdf`. URLs open through IPC `open-external` after `normalizeUrl`, which adds `https://` when there is no scheme.

---

## 6. Firebase / backend integration: complete endpoint and schema map

### 6.1 Project configuration (chunk-M3G4IJ42 `Kv`) [WIN]
```
apiKey:            AIzaSyCrYdH09Qa3c0XyYvRrk2PWJTSJOw7Nyco
authDomain:        starlight-d1ce7.firebaseapp.com
projectId:         starlight-d1ce7
storageBucket:     starlight-d1ce7.firebasestorage.app
messagingSenderId: 399064197775
appId:             1:399064197775:web:57c82b1a494be262b1defa
measurementId:     G-YN4W0N9VM9
(environment.production = false, environment.appVersion = "1.0.0-dev")
```
No `databaseURL`, so the Realtime Database is not configured. Desktop releases bucket: `gs://starlight-d1ce7-desktop-releases`, path `desktop/` (`latest.yml`, `Syncra Setup 1.0.67.exe`, `latest/Syncra-Windows.exe`).

### 6.2 Firestore collections and documents [WIN]
| Path | Ops (client) | Fields |
|---|---|---|
| `users/{uid}` | getDoc, setDoc (merge when it exists) | `email`, `createdAt` (serverTimestamp), `lastActive` (serverTimestamp) |
| `users/{uid}/clipboard_items/{itemId}` | realtime query `orderBy(timestamp desc)`, count aggregation, setDoc, updateDoc, getDoc, deleteDoc, getDocs, writeBatch (≤500) | `id` (UUIDv4), `content` (plaintext text / imageId / fileId), `timestamp` (ISO string), `deviceName`, `type` ∈ {text, richText, url, code, image, file}, `isPinned`, opt. `imageUrl`, `thumbnailUrl`, `fileSize`, `fileName`, `fileMimeType`, `fileExtension`, `fileUrl` |
| `users/{uid}/devices/{deviceId}` | getDocs, count, setDoc merge, updateDoc `{name}`, deleteDoc | `id`, `name`, `platform` (desktop/web), `appVersion`, `osVersion`, `lastActive` (serverTimestamp), `fcmToken: null` |
| `users/{uid}/notifications/{id}` | query `orderBy(createdAt desc) limit 50`, `where(read==false)`, updateDoc, writeBatch update, deleteDoc | `title`, `body`, `type` (admin_message / popup / …), `read`, `createdAt`, `campaignId`, `action {type, url?…}`, `actionLabel`, `endAt` |
| `entitlements/{uid}` | docData (realtime read) | `tier` (free / premium_monthly / premium_yearly), `expiresAt`, `lastVerifiedAt` |
| `config/plan_limits` | getDoc (1 h cache) | `{free, premium_monthly, premium_yearly}: {name, displayName, limits{maxClipboardHistory, maxDevices, maxImageSize, maxFileSize, imageUploadsEnabled, fileUploadsEnabled}, features[], description, price}` |
| `config/features` | getDoc | `referralsEnabled` |

The only localStorage/IndexedDB-persisted Firestore state is the offline cache (`enableIndexedDbPersistence`).

### 6.3 Cloud Storage objects [WIN]
`users/{uid}/images/{uuid}.jpg`, `users/{uid}/thumbnails/{uuid}_thumb.jpg`, `users/{uid}/files/{uuid}.{ext}`. They are referenced by **tokenized download URLs** (`https://firebasestorage.googleapis.com/v0/b/starlight-d1ce7.firebasestorage.app/o/<path>?alt=media&token=…`) stored in Firestore. Deletion parses `/o/<path>?`.

### 6.4 Cloud Functions (callable via `httpsCallable`) [WIN] + [INF: region]
Endpoint pattern from the SDK: `https://{region}-{projectId}.cloudfunctions.net/{name}`. With the default region this is **`https://us-central1-starlight-d1ce7.cloudfunctions.net/<name>`**.

| Name | Request | Response / errors |
|---|---|---|
| `redeemPromoCode` | `{code}` | null on success; `functions/not-found`, `failed-precondition`, `resource-exhausted`, `unauthenticated` |
| `getOrCreateReferralCode` | `{}` | `data: {code, rewardDays, …}` |
| `redeemReferralCode` | `{code}` (normalized) | `not-found`, `failed-precondition`, `resource-exhausted`, `unauthenticated`, `invalid-argument` |
| `getPopup` | `{platform, appVersion, supportedActions[]}` | `data.campaign: {id, type, title?, body?, imageUrl?, action{type,url?}, showNumber, test, …}` |
| `recordPopupEvent` | `{campaignId, event, platform, showNumber?, test?}` | ignored |

### 6.5 Firebase Auth [WIN] + [INF]
- Providers: Google (popup through the `*.firebaseapp.com/__/auth/handler` iframe and popup, `apis.google.com` gapi) and Email/Password (with verification and reset).
- REST hosts in the CSP: `identitytoolkit.googleapis.com` and `securetoken.googleapis.com`.
- **Token persistence [INF]:** `getAuth()` in a browser environment uses **`indexedDBLocalPersistence`** (`firebaseLocalStorageDb`), falling back to browserLocal and then session. In Electron this lives in the Chromium profile, **`%APPDATA%\syncra\IndexedDB\http_localhost_49157.indexeddb.leveldb`**. **The refresh token sits in plaintext LevelDB**, because Chromium does not encrypt IndexedDB and cookie encryption is off.

### 6.6 Other outbound hosts [WIN]
- `firestore.googleapis.com` (WebChannel), `firebasestorage.googleapis.com`, `firebaseinstallations.googleapis.com`, `www.googletagmanager.com` / `*.google-analytics.com` / `*.analytics.google.com`, `content-firebaseappcheck.googleapis.com` (code present, unused), `fonts.googleapis.com` / `fonts.gstatic.com`.
- `cdn.jsdelivr.net` (image-compression worker; probably CSP-blocked).
- `storage.googleapis.com/starlight-d1ce7-desktop-releases` (updater).
- `syncraapp.com` (`/r/<code>`, `/privacy-policy`, `/terms`, pop-up links), `apps.apple.com`, `play.google.com`.

---

## 7. Crypto, security and storage model

### 7.1 End-to-end encryption: none [WIN]
- The app chunks contain no `crypto.subtle`, `importKey`, `deriveKey`, AES or PBKDF2 usage. The only crypto calls are `crypto.randomUUID()` (ids) and `crypto.getRandomValues` inside third-party code. The single "AES" string match is in bundled library code in chunk-KY753WJ6 (emscripten). "encrypt" matches only the feature string `secure_encryption`.
- Clipboard text is written verbatim into `content`. Images (re-encoded JPEG) and files are uploaded as-is.
- **[INF]** Confidentiality relies entirely on TLS, Google's at-rest encryption and Firestore/Storage security rules ([GAP]). Anyone holding a Storage download URL token can fetch the object.

### 7.2 Secrets filtering [WIN]
Copies flagged with the password-manager formats in §4.3 are dropped in the main process before they reach the renderer or Firestore. There is no content-based secret detection.

### 7.3 Local storage locations [INF], from Electron conventions and app code
- `%APPDATA%\syncra\`:
  - Chromium profile with `Local Storage` and `IndexedDB` for origin `http://localhost:49157`, holding: Firebase Auth user and refresh token, Firestore offline cache (all clipboard items in plaintext), localStorage keys `device_id`, `device_name`, `clipboard_auto_sync`, `notifications_enabled`, `onboarding_completed`, `sidebar_collapsed`, `theme`, `accent`, `clipboard-view-mode`.
  - `shortcuts.json`, `notification-flag.json`, `start-hidden-once`.
- `%LOCALAPPDATA%\syncra-updater\` (downloaded installers), `%LOCALAPPDATA%\Programs\syncra\` (app), `%TEMP%\syncra-pdf-*` (transient).
- HKCU `Run\Syncra` (if enabled), HKCU `Software\307a16bc-…` and `…\Uninstall\307a16bc-…`.
- **No `safeStorage`, DPAPI or keytar use by the app.** Syncra.exe imports `CryptProtectData`/`CryptUnprotectData` for Chromium os_crypt, but the cookie-encryption fuse is disabled.

### 7.4 Hardening scorecard
- ✅ contextIsolation, sandbox, no nodeIntegration, IPC allow-list, http(s)-only openExternal, host allow-list for fetch, download and PDF IPCs, filename sanitization, sender checks on 7 handlers, single-instance lock, CSP and security headers on the local server, picker CSP, signed EXEs, updater publisher verification.
- ❌ Fuses at defaults (RunAsNode, NODE_OPTIONS, inspect, no ASAR integrity, OnlyLoadAppFromAsar off), unsigned DLLs, prefix-based navigation check, preload exposed to any page loaded in the main window, no App Check, dev-only dependencies and `main-test.js` shipped, localhost origin instability.

---

## 8. Error handling, offline behaviour, rate and limit logic
- **Offline:** the in-memory `offlineQueue` is lost on quit. It flushes up to 100 items when the app comes back online, gated by `canAddClipboardItem` each time. Firestore's own IndexedDB persistence also buffers writes.
- **Limit reached:** auto-sync stops for new copies (no FIFO eviction of old items) and shows the toast once per distinct content.
- **Count failures** return false, which shows the misleading "history full" toast.
- **Update failures:** errors go to the renderer as `update-error` and are logged. The silent install gives up after 2 min.
- **Device `lastActive` throttling:** at most one write per hour, checked every 5 min. This keeps Firestore writes low.
- **No explicit client-side rate limiting** of clipboard writes beyond the 500 ms poll and single-slot dedupe. Rapid distinct copies each create a document.
- **Device limit:** `registerDevice()` writes unconditionally. Enforcement, if any, happens server-side ([GAP]).

---

## 9. Windows-specific hooks (summary)
| Area | Mechanism |
|---|---|
| Clipboard read | Electron `clipboard.readText()` every 500 ms (Chromium `ui::Clipboard` → OpenClipboard/GetClipboardData); `clipboard.has(fmt)` → RegisterClipboardFormatW/IsClipboardFormatAvailable |
| Clipboard write | `clipboard.writeText`, `clipboard.writeImage(nativeImage)` |
| Image read | `clipboard.readImage()` → PNG; `availableFormats()` check for `text/uri-list` |
| Listener | AddClipboardFormatListener helper (.NET) **shipped, unused** |
| Hotkey | `globalShortcut` (RegisterHotKey), default Ctrl+Alt+V |
| Tray | Electron `Tray` (Shell_NotifyIconW), 16×16 PNG |
| Toasts | Electron `Notification` + AUMID `com.syncraapp.syncra` (also set on shortcuts by NSIS WinShell) |
| Autostart | HKCU Run via `reg.exe` (winreg), `--hidden` arg (ignored) |
| Idle | `powerMonitor.getSystemIdleTime()` (GetLastInputInfo) |
| Updates | electron-updater NSIS: PowerShell `Get-AuthenticodeSignature`, silent `/S --updated --force-run` |
| Installer | Per-user NSIS; taskkill/tasklist/findstr via cmd; PowerShell `Get-CimInstance` probe |

---

## 10. Inferences (consolidated) [INF]
1. SAC blocks the installer because of unsigned NSIS plugin DLLs, and would block the installed app because of unsigned Chromium/ffmpeg DLLs. Low reputation for each fresh build forces the signature fallback (§2.4).
2. Artifact Signing (formerly Trusted Signing) is used, which is OV-like and not EV.
3. Functions run in the default region `us-central1`.
4. The Auth refresh token and Firestore cache sit in plaintext in the Chromium profile under `%APPDATA%\syncra`.
5. If the port falls back, the origin changes, which looks like a logout and creates a new device id.
6. The `--hidden` autostart flag has no effect on Windows.
7. The image-compression worker CDN import is probably CSP-blocked, so compression falls back to the main thread.
8. Unpacked EXEs fail ASAR integrity because they were signed after hashing.
9. Prefix-based navigation can be bypassed with userinfo URLs.
10. Ctrl+Alt+V conflicts with AltGr+V on AltGr keyboard layouts.
11. Analytics `app_version` is always "1.0.0-dev".
12. The pricing in the UI ($2.99 / $19.99) contradicts the fallback config ($4.99 / $49.99). The free fallback limit is 10 in one place and 5 in another.
13. The GUID `307a16bc-e616-5633-8bee-2c7908aae54a` is a UUIDv5 of appId `com.syncraapp.syncra`.
14. `clipboard_x86_64.exe` is the Rust win-clipboard CLI that clipboardy bundles.

## 11. Unresolved gaps [GAP]
1. **Server-side Firestore and Storage security rules** are unknown. This includes whether item, device or upload limits are enforced on the server, and whether `entitlements` and `config` are client-read-only.
2. **Cloud Functions source, actual region, and how `entitlements/{uid}` is written** are unknown. It is presumably mobile IAP (App Store / Play) verification, but the client shows nothing of it.
3. **The live values of `config/plan_limits` and `config/features`** are unknown. I did not query the backend.
4. **The real SAC / Code Integrity verdict and events** (3077/3033) were not observed, because nothing was executed.
5. **Native disassembly** of Syncra.exe, elevate.exe and the NSIS plugins was not possible. REA's native providers (Ghidra, IDA) are not configured and Hopper is macOS-only. Import tables were parsed instead.
6. REA `inspect-signature` (macOS-only), `inspect-binary-layout` (Linux-only), `extract-artifact` (no 7z support) and `recover-javascript-sources` (needs Wakaru) were unavailable. I used 7-Zip, @electron/asar and js-beautify instead.
7. REA JS analysis coverage is **partial** (result budgets; 35 parse failures in third-party `node_modules`). REA reports `sender_validation_observations: 0` even though `event.sender` checks exist in the code.
8. The meaning of "AOC" in the issuing CA name is unknown.
9. Mobile apps (iOS/Android), the web build, the macOS/Linux builds and the `syncraapp.com/r/` deep-link handling were out of scope.
10. Whether the update bucket hosts `.blockmap` files (differential updates) was not checked.
11. The behaviour of `enableIndexedDbPersistence` under Firebase 11 with multiple windows is untested.

## 12. Evidence files (in `evidence\`)
- **REA records:** `inspect-artifact-installer.json`, `pe-resources-installer.json`, `pe-resources-Syncra.exe.json`, `pe-resources-elevate.json`, `inspect-artifact-app-asar.json`, `analyze-js-app.json` (275 MB, full ASAR), `analyze-js-appcode-subset.json` (+ `.ipc-summary.txt`, `.nodes.txt`), `managed-clipboard-event-win32.json`, `managed-boundaries-clipboard-event-win32.json`, `managed-clipboardy-x64.json`.
- **REA failure records:** `inspect-installer.json`, `inspect-signature-installer.json`, `binary-layout-installer.json`, `extract-artifact-app-64-7z.json`, `recover-js-*.json`.
- **Local static outputs:** `file-inventory.tsv` (every extracted file: size, SHA-256, Authenticode), `appcode-sha256.txt`, `pe-imports-helpers.txt`, `pe-imports-Syncra.exe.txt`, `electron-fuses.txt`, `syncra-exe-version-strings.txt`, `nsis-header-installer.bin` / `-strings.txt`, `nsis-header-uninstaller.bin` / `-strings.txt`, `ctx-users.txt`, `remote-latest.yml`.
- **Scripts:** `scripts/pe-imports.js`, `nsis-header.js`, `electron-fuses.js`, `exe-strings.js`, `ctx.js`, `rea-js-*.js`.