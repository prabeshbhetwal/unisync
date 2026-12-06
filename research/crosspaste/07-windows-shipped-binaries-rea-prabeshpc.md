# CrossPaste Desktop v2.3.2.2845 for Windows x64

## Scope and provenance

W1 reviewed release tag `2.3.2.2845` at `cefea27e62386abe043bfd98d0cb0a417d8aa7c3`, GitHub release 469998298, on PrabeshPC, Windows x64 build 26300, 6 December 2026 Australia/Sydney. W1 acquired the artifacts and inspected them statically. CrossPaste, its runtime, the installer and both MSIXs were unopened as programs. Certificate stores and the registry were untouched. W3 separately reviewed source main at `56488e62e5b1b33fbaa9e7e99bfefe54d560a4b1` and checked selected release metadata against the older tag. [Release](https://github.com/CrossPaste/crosspaste-desktop/releases/tag/2.3.2.2845) · [W3 report](08-windows-source-build-deep-dive-prabeshpc.md)

The [W1 archive report](C:/Users/jarvi/.t3/scratch/unisync-rea/w1-crosspaste-win/report.md) is 29,153,236 bytes, SHA-256 `69898203315988a2c3367e21182a2d7be6b31eec49b8ea346e49951175b91ebc`. Archive paths in this document are relative to `C:\Users\jarvi\.t3\scratch\unisync-rea\w1-crosspaste-win`. The REA index and W1 validation record were copied byte for byte. [REA index](../evidence/rea-evidence-index.tsv) · [Validation](../evidence/report-validation.json)

## Findings

### Acquisition, tools and REA coverage

All nine Windows-scope files match GitHub API size and digest. Eight match the 32-line publisher list. Its divergent self-entry is in the ledger below. All three archives passed 7-Zip and independent ZIP CRC, containment and unique Windows path checks.

Preinstalled REA was unresolved. `npx -y rea-agents@6.4.0 --version` succeeded. Initial doctor and `inspect` failed with unconfigured Ghidra/IDA and Hopper unsupported on Windows. Local Ghidra 12.1.4 and Temurin 25.0.5.1 enabled `inspect`, with 2,153 procedures, 1,248 strings and nine segments (seven on-disk sections, Headers and synthetic tdb). Managed inspection found AMD64 PE32+ and no CLI metadata. The Linux-x64 pwntools layout profile was unavailable. Five text/XML/X.509 targets were unsupported and independently parsed. REA extraction returned 470 contained portable files with zero contradictions. All 197 resource probes matched independent leaf offsets, sizes and digests.

### Installation and signing

Conveyor's 1,810-byte script has 37 LF bytes, 36 preceded by CR. It matches certificate subject alone in Trusted People. Only a missing subject and non-admin caller reach the download and elevated import. An already-admin caller skips that branch. The elevated child imports the temp certificate, then sleeps two seconds. The advertised root certificate is an end-entity leaf. The parent waits, checks no exit code, invokes Add-AppxPackage in the caller and issues the AppsFolder launch without a success guard. The script supplies no thumbprint, issuer or digest pin, retry, explicit error handling, import verification or temp-file cleanup. The package-name variable is unused.

The 1,374-byte Java properties file includes two five-entry Mac version lists and conditional reinstall escape hatch. The short Windows hash algorithm is unresolved. The 4,098-byte UTF-8 AppInstaller has 14 LF separators and 3,408 trailing ASCII spaces. It declares an hourly OnLaunch check, suppresses update prompts and activation blocking, and enables AutomaticBackgroundTask. It has no optional packages, dependencies, alternate update/repair URIs or ForceUpdateFromAnyVersion.

The 1,372-byte DER X.509 v3 `crosspaste.crt` has subject and issuer `CN=85A51CE1-8911-4CD3-94A0-F98F4E742FED`, serial `6830BE80700191EB` (7507710037670859243), SHA-1 `8CBDBB37ABD732E28BBB8C7ECFC95B859DACAB74`, SHA-256 `7da896858869d6c8fc1e00bfbd316934a5640b9dc4236e6961a2996e8ce9c6c9`, validity 2022-01-01 00:00:00 UTC through 2044-04-28 03:28:12 UTC. RSA OID `1.2.840.113549.1.1.1`, 4096 bits, exponent 65537. Inner/outer signature `1.2.840.113549.1.1.11` with NULL parameters. Noncritical SKI and AKI `AEF4AAE1DABDE706EA01A938A244B6B4360657C0` (OIDs 2.5.29.14 and 2.5.29.35). Critical extensions are Basic Constraints (2.5.29.19, CA false, no path length), Key Usage (2.5.29.15, Digital Signature) and EKU (2.5.29.37, Code Signing `1.3.6.1.5.5.7.3.3`). OpenSSL verified the self-signature using the certificate as file-only trust input. Windows Authenticode observed an untrusted root for that signer.

### Package identities, verification and channel changes

Each MSIX has 489 regular files and the same publisher CN, x64 identity, app ID, protocol, UTF-8 setting, logos and Windows.Desktop range. The only identity delta is 2.3.2.2845 versus 2.3.2.0. The full manifest below lists both CLI aliases and their full-trust target. Restricted runFullTrust is the sole capability. No StartupTask, broadFileSystemAccess, network/device capability, file association, package background task, app service or COM server appears. Both package-level rules grant inbound TCP/UDP to bin/CrossPaste.exe on domainAndPrivate, with ports unspecified and no public rule. The separate site AppInstaller supplies the background update declaration.

Both PKCX signatures verified using `.NET SignedCms.CheckSignature(true)` and the release leaf, including the Store-named asset. Windows Authenticode returned UnknownError/untrusted root on both. AXPC, AXCD, AXCT and AXBM independently match the signed inputs. All 8,460 64 KiB uncompressed slices match. This establishes integrity against the shipped key. Store-distributed artifacts were outside W1.

Direct/portable exact paths give 450 identical, 39 direct-only and 20 portable-only. Twenty legal case-only pairs are byte-identical. Case-insensitive matching gives 470 identical and 19 MSIX-only. Store/portable has 353 identical, 97 changed and the same one-sided counts. Direct/Store has 388 identical and 101 changed (95 DLLs, three EXEs, manifest, block map and PKCX signature). All 98 PE pairs have equal size and identical import/export records. Ninety-six differ only within checksum, security directory or WIN_CERTIFICATE exclusions. The remaining two have identical .text. JVM launcher delta is 6,661 .rdata, 43,960 .rsrc, two checksum and 1,135 certificate bytes. Store updater delta is 98 .rdata, two checksum and 1,136 certificate bytes. Revision zero agrees with tagged Store packaging. Data and resource changes can affect behavior.

### Entrypoints, runtime and native boundaries

**Bootstrapper.** GitHub crosspaste.exe equals direct updatecheck.exe. Native AMD64 GUI PE32+, 742,920 bytes, image base 0x140000000, entry RVA 0x2f3a0, COFF 2025-11-14 14:51:50 UTC. Manifest asInvoker/uiAccess false, Common Controls 6.0, DPI aware, PerMonitorV2 and Windows 10 GUID `{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}`. OSS URLs, PackageManager and AppsFolder strings indicate unpackaged installation and packaged update/launch roles. REA saw 11 leaves (MFC layout, two PNGs, five icons, dialog, group, manifest). Icon sizes 16/32/64/128/256 px use zero for 256.

**JVM launcher.** Portable/direct `bin/CrossPaste.exe` and its Store variant are 108,040 bytes, six sections, entry RVA `0x5aa4`, 77 imports and one export. They import `JNI_CreateJavaVM` from `jvm.dll` and export `Java_hydraulic_conveyor_updater_OnlineUpdater_nCheckForUpdates`. Embedded configuration points to `com.crosspaste.CrossPaste`, Conveyor launcher classes, class paths, native library paths, Skiko library path, OSS repository URL, `-DglobalListener=true`, `-Djna.nosys=false` and `-Dapp.revision=2845` or `0`. It references `conveyor-control-1.1.jar`. Actual control and launcher classes are in `lib/modules` alongside the 193 loose JARs.

**CLI and MCP.** `app/bin/crosspaste-cli.exe` is the aliased Kotlin/Native mingwX64 CLI, 8,653,320 bytes, 194 imports from KERNEL32, msvcrt and WS2_32, zero exports. Clikt commands are status, paste, history, pick, copy, edit, delete, devices, pair, token, config, tags, version and watch. The app JAR carries the server/router. Ktor CIO uses a Windows-supported Unix-domain connector and writes PID, socket path, API version and instance ID to its endpoint file. The optional JVM MCP server starts disabled with port 0, binds 127.0.0.1, registers Streamable HTTP at /mcp and legacy SDK SSE, and exposes clipboard tools/resources. No separate MCP server EXE ships.

**Runtime.** Portable has 470 files and 34 explicit directories. Regular counts app/bin/legal/lib/conf are 197/97/110/54/12. App contains 193 JARs, CLI, start.bat, app.ico and app/licenses/openssl/LICENSE.txt. The batch requires a path, optionally polls tasklist/find for a PID once per second, launches the quoted path and returns status. The 95 DLLs cover JVM, CRT, accessibility, native integration, OCR, crypto and storage. jvm.dll reports JetBrains OpenJDK 25.0.4.1+1-b635.79. The 22 JImage modules comprise 20 Java/JDK and two Conveyor modules. The runtime includes fonts, security policies, CA bundle, timezones, jawt.lib and notices.

**Clipboard, hotkeys and tray.** JVM bytecode/tagged code use a hidden HWND, AddClipboardFormatListener, WM_CLIPBOARDUPDATE, sequence checks, event and message pumping and RemoveClipboardFormatListener teardown. AWT reads ordinary transferables and delay-imports clipboard listener/read/write APIs. JNA resolves direct format probes and SendInput. Delayed file rendering registers a CrossPaste marker, advertises `CF_HDROP` with a null data handle, resolves paths on the render message, builds DROPFILES and UTF-16LE names in movable global memory and calls SetClipboardData. The inventory has no separately identified CrossPaste clipboard DLL. DesktopGlobalListener uses GlobalScreen keyboard/mouse hooks. `JNativeHook.dll` imports SetWindowsHookExA, UnhookWindowsHookEx and SendInput. `awt.dll` delay-imports SetWindowsHookExW and SendInput. RegisterHotKey and UnregisterHotKey are absent as PE imports. JNA binds focus/display/window APIs and tray balloons. `nucleus_tray.dll` (nucleus.tray 3.0.2) and `awt.dll` use Shell_NotifyIconW; `nucleus_windows_theme.dll` supplies theme integration.

**DPAPI, network and storage.** WindowsSecureStoreFactory and WindowDapiHelper use JNA Crypt32Util cryptProtectData/cryptUnprotectData to store the serialized key pair in `secure.data`. The PE imports omit those names. Shipped OpenSSL 3 `libcrypto-3-x64.dll` is the pinned tagged SPAKE2 crypto dependency. No Signal JAR, `libsignal_jni.dll` or BCrypt-prefixed names occur in the observed import tables. JNA maps Iphlpapi NotifyIpInterfaceChange, NotifyUnicastIpAddressChange and CancelMibChangeNotify2. WindowsNetworkApi queries network profile/firewall through Ole32, INetworkListManager and INetFwPolicy2 COM vtables. Java mDNS uses JmDNS 3.6.5. DnsServiceBrowse, DnsQuery_A, RoInitialize and RoGetActivationFactory are absent as named PE imports. SQLite JDBC 3.53.4.0 and SQLDelight 2.4.1 ship with `sqlitejdbc.dll` and generated database classes.

**OCR and JNI.** JavaCPP 1.5.12, Tesseract 5.5.1 and Leptonica 1.85.0 ship the JNI and native DLLs recorded below, plus compiler/runtime libraries. Tesseract nests an unsigned x64 EXE. Leptonica nests three static/import libraries and JNA nests two AIX archives. No traineddata, Paddle or ONNX model, or separate Windows OCR bridge was inventoried. Shipped TessBaseAPI classes and tag implementation fetch language data from `https://github.com/tesseract-ocr/tessdata/raw/main/`. Skiko handles Compose rendering. W1 records JNI exports for JNA, JNativeHook, SQLite, Skiko, WebP, accessibility and OCR. No `Java_com_crosspaste_*` export or ACC_NATIVE method in the first-party JARs.

**Startup and updates.** App startup setting configures a current-user Run value, with launcher path in the ordinary branch and AppsFolder command in the Store-classified branch. Windows update selection orders Store classification, Conveyor controller, writable portable directory then unsupported. Portable updates stage and verify the ZIP and launch a batch apply helper with paths and PID in environment variables for replacement and relaunch. W3 details the WindowsApps path heuristic, Store product, downloads, persistence and rollback at its section 5.

### Evidence limits

W1 observed 197 distinct AMD64 PE32+ images (98 direct, 98 Store, one shared nested). Windows recorded 104 Valid, 92 UnknownError/untrusted root and one NotSigned PE. The PS script is separately NotSigned. Five unsupported signature subjects are distinct. The 18,918 import and 85,704 export records include delay, ordinal and forwarded forms. Runtime late binding, COM vtables and JNI registration are outside PE table coverage. W1 performed no full native/third-party decompilation, source rebuild, live clipboard/update/installer tracing, OSS or Store download comparison, Run value query, deployment-trust check or firewall enforcement test.

W1's exact com.crosspaste package plus SourceFile matching against the release tag covers 2,938/3,126 app, 267/270 core and 272/380 shared classes. The 188, 3 and 108 remaining records include Kotlin inline artifacts, Compose resource collectors and generated SQLDelight declarations. Correspondence does not authenticate every method body or rule out compiled additions. The three Manifest-Version 1.0 files have no Main-Class. Product entrypoint comes from the JVM launcher, which has distinct Conveyor provenance. W1 audited 42,357 class entries across the 193 JARs and linked 8,452 of 8,577 ACC_NATIVE declarations to PE exports by exact short/long JNI name. Other platforms, dynamic registrations and the JBR image have separate evidence boundaries.

## Release asset ledger

| File | Bytes | Observed and GitHub SHA-256 | checksum.txt | GitHub asset ID |
|---|---:|---|---|---:|
| checksum.txt | 3,260 | badaad4a0f72bbc2310c1c8aed5a0a4b3d7963bb2c6d52913feda4cdd3e34b14 | Differs, 124e34533db202552181a43c3e9a68a50a60791fc4a023cafa7e3f96e995aa42 | 835141284 |
| crosspaste-2.3.2-2845-windows-amd64.zip | 164,286,024 | f0984e353af0ae535d56c6d9b4c7b4b4b42f6e249866b5629d941a9a8b4a4a22 | Matches | 835160630 |
| crosspaste-2.3.2-2845.x64.msix | 166,309,672 | 08e005010034e4c4749beafdd5877b13214e856302b91b2373178396c94ec718 | Matches | 835163004 |
| crosspaste-2.3.2-store.x64.msix | 166,309,721 | 0be150fb6ec6884a2f2b6f2656df9f65d8d48d45c6d97bef91f87d0deca2216a | Matches | 835165691 |
| crosspaste.appinstaller | 4,098 | 73a5f7fd95da24f528b66526f405289db38b1590f8ea8a3ef9cdd54e085788a1 | Matches | 835167366 |
| crosspaste.crt | 1,372 | 7da896858869d6c8fc1e00bfbd316934a5640b9dc4236e6961a2996e8ce9c6c9 | Matches | 835167443 |
| crosspaste.exe | 742,920 | d3ef59d1cec8295c5b98eb0e4889e630bb4c36be6693be8224aec4d68c866ec5 | Matches | 835167569 |
| install.ps1 | 1,810 | 5d3738c60b3c980ad1981c9aa5c345f9f45c765ced6b34446e0cddc8b395b779 | Matches | 835170256 |
| metadata.properties | 1,374 | 182dee5e6683a4bd91dc1b85ecadcef8f796f52d4fd3c16ae81dc4d19c574159 | Matches | 835170455 |

## Exact deployment artifacts

Script and XML blocks display LF line endings. The AppInstaller block shows its XML content. The byte-exact original includes the terminal padding recorded above.

### install.ps1

```powershell
# Generated by Hydraulic Conveyor: https://www.hydraulic.dev
# Startup script for self-signed MSIX packaged apps.

$CertName = "CN=85A51CE1-8911-4CD3-94A0-F98F4E742FED"
$FSName = "crosspaste"
$PackageName = "ShenzhenCompileFutureTech.CrossPaste"
$Site = "https://oss.crosspaste.com/site"


$CertURL = "${Site}/${FSName}.crt"

# Install the self-signed code signing cert, if necessary. Unfortunately, we can't install to the user-specific cert store, so we have to be admin.
# 1. Do we have it already?
if (!((dir cert:\LocalMachine\TrustedPeople).Subject -contains $CertName))
{
    # 2. No. Are we admin?
    if (-NOT ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole] "Administrator"))
    {
        # No. So we have to elevate.
        Write-Output "Attempting to add root certificate ..."

        # 3. Write the cert to a temp file
        $cert = $Env:Temp + "\${FSName}.crt"
        Invoke-WebRequest -Uri "$CertURL" -OutFile $cert
        $cmd = "Import-Certificate -FilePath '$cert' -CertStoreLocation `"Cert:\LocalMachine\TrustedPeople`";Start-Sleep -s 2"

        # 4. Elevate to local admin and install the cert with that script.
        Start-Process powershell -ArgumentList "$cmd" -Wait -Verb runAs
    }
}

# Install the MSIX package (will show an ascii art progress bar).
# Although we could open the GUI AppInstaller app here, and that has some advantages, there's no way to force it to the foreground.
# Every attempt using Win32 fails, presumably because it's running elevated and windows UAC screws things up.
Add-AppxPackage -AppInstallerFile "${Site}/${FSName}.appinstaller"

start "shell:appsFolder\ShenzhenCompileFutureTech.CrossPaste_gphsk9mrjnczc!Crosspaste"
```

### metadata.properties

```properties
#Sat Dec 05 02:12:20 UTC 2026
mac-aarch64.known-versions=2.2.0.2544\:crosspaste-2.2.0-2544-mac-aarch64.zip\:4451c251e111260f,2.2.1.2706\:crosspaste-2.2.1-2706-mac-aarch64.zip\:30d32f056c607925,2.3.0.2767\:crosspaste-2.3.0-2767-mac-aarch64.zip\:2ba39feb774391cc,2.3.1.2781\:crosspaste-2.3.1-2781-mac-aarch64.zip\:03332fecf19a76cc,2.3.2.2845\:crosspaste-2.3.2-2845-mac-aarch64.zip\:0e0ad39d149d682e
internal.windows.package-family-name-changed=false
windows.package-family-name=ShenzhenCompileFutureTech.CrossPaste_gphsk9mrjnczc
app.revision=2845
app.windows.manifests.msix.update-escape-hatch.exe=ms-appx\:///updatecheck.exe?CONVEYOR_INTERNAL_UPDATE_MODE\=3
app.version=2.3.2
app.long-fsname=crosspaste
windows.exe-installer-name=crosspaste.exe
windows.site-base-url=https\://oss.crosspaste.com/site/
app.windows.manifests.msix.update-escape-hatch.run-if=reinstall-required
windows.publisher=CN\=85A51CE1-8911-4CD3-94A0-F98F4E742FED
app.windows.manifests.version-quad=2.3.2.2845
windows.msix.amd64.hash=56aaf7d147264f96
mac-amd64.known-versions=2.2.0.2544\:crosspaste-2.2.0-2544-mac-amd64.zip\:0db43cb22be1c337,2.2.1.2706\:crosspaste-2.2.1-2706-mac-amd64.zip\:d381a89ba8527ffe,2.3.0.2767\:crosspaste-2.3.0-2767-mac-amd64.zip\:bc31f3677d23233a,2.3.1.2781\:crosspaste-2.3.1-2781-mac-amd64.zip\:2b570bb041700dc6,2.3.2.2845\:crosspaste-2.3.2-2845-mac-amd64.zip\:4b6d7a12c2dea5fb
```

### crosspaste.appinstaller

```xml
<?xml version="1.0" encoding="utf-8"?>
<AppInstaller xmlns="http://schemas.microsoft.com/appx/appinstaller/2018" Version="2.3.2.2845" Uri="https://oss.crosspaste.com/site/crosspaste.appinstaller">
    <MainPackage
            Name="ShenzhenCompileFutureTech.CrossPaste"
            Publisher="CN=85A51CE1-8911-4CD3-94A0-F98F4E742FED"
            Version="2.3.2.2845"
            ProcessorArchitecture="x64"
            Uri="https://oss.crosspaste.com/site/crosspaste-2.3.2-2845.x64.msix" />
    

    <UpdateSettings>
        <OnLaunch HoursBetweenUpdateChecks="1" ShowPrompt="false" UpdateBlocksActivation="false"/>
        <AutomaticBackgroundTask />
    </UpdateSettings>
</AppInstaller>
```

### Complete AppxManifest comparison

Direct bytes as XML text follow. The Store manifest replaces line 3 as shown. Every other line is identical.

```xml
<?xml version="1.0" encoding="utf-8"?>
<Package IgnorableNamespaces="uap7 uap8" xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10" xmlns:desktop2="http://schemas.microsoft.com/appx/manifest/desktop/windows10/2" xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities" xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10" xmlns:uap3="http://schemas.microsoft.com/appx/manifest/uap/windows10/3" xmlns:uap7="http://schemas.microsoft.com/appx/manifest/uap/windows10/7" xmlns:uap8="http://schemas.microsoft.com/appx/manifest/uap/windows10/8">
  <Identity Name="ShenzhenCompileFutureTech.CrossPaste" Version="2.3.2.2845"
            Publisher="CN=85A51CE1-8911-4CD3-94A0-F98F4E742FED" ProcessorArchitecture="x64" />
  <Properties>
    <DisplayName>CrossPaste</DisplayName>
    <PublisherDisplayName>Shenzhen Compile Future Technology Co., Ltd</PublisherDisplayName>
    <Logo>ConveyorMsixResources/StoreLogo.png</Logo>
  </Properties>
  <Resources>
    <Resource Language="en" />
  </Resources>
  <Applications>
    <Application Id="Crosspaste" EntryPoint="Windows.FullTrustApplication" Executable="updatecheck.exe">
      <uap:VisualElements AppListEntry="default" DisplayName="CrossPaste" Description="Application" BackgroundColor="transparent" Square150x150Logo="ConveyorMsixResources/Square150x150Logo.png" Square44x44Logo="ConveyorMsixResources/Square44x44Logo.png"/>
      <uap7:Properties><uap8:ActiveCodePage>UTF-8</uap8:ActiveCodePage></uap7:Properties>
      <Extensions>
        <uap:Extension Category="windows.protocol">
          <uap:Protocol Name="crosspaste"><uap:DisplayName>CrossPaste</uap:DisplayName></uap:Protocol>
        </uap:Extension>
        <uap3:Extension Category="windows.appExecutionAlias" Executable="app\bin\crosspaste-cli.exe" EntryPoint="Windows.FullTrustApplication">
          <uap3:AppExecutionAlias>
            <uap8:ExecutionAlias Alias="crosspaste.exe"/>
            <uap8:ExecutionAlias Alias="crosspaste-cli.exe"/>
          </uap3:AppExecutionAlias>
        </uap3:Extension>
      </Extensions>
    </Application>
  </Applications>
  <Capabilities>
    <rescap:Capability Name="runFullTrust" />
  </Capabilities>
  <Extensions>
    <desktop2:Extension Category="windows.firewallRules">
      <desktop2:FirewallRules Executable="bin\CrossPaste.exe">
        <desktop2:Rule Direction="in" IPProtocol="TCP" Profile="domainAndPrivate"/>
        <desktop2:Rule Direction="in" IPProtocol="UDP" Profile="domainAndPrivate"/>
      </desktop2:FirewallRules>
    </desktop2:Extension>
  </Extensions>
  <Dependencies>
    <TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.17763.0" MaxVersionTested="10.0.26200.7623" />
  </Dependencies>
</Package>
```

```diff
-  <Identity Name="ShenzhenCompileFutureTech.CrossPaste" Version="2.3.2.2845"
+  <Identity Name="ShenzhenCompileFutureTech.CrossPaste" Version="2.3.2.0"
```

### MSIX signature and block digests

- **Direct.** CMS SHA-256 `898873f918e2e47d9b2ee861eb1e0501b9e3891d07a7dec4855993eb7b3ef510`, AXPC input 166,264,447 bytes. AXPC `79770501716688226d2882f1c3725fb81e3551f05f898dba96619b47bacdefc9` · AXCT `53de321c211d0ca77b30fc6c7c60a42bc31bad21446d0655d0520254591946d0` · AXBM `75eb20b071a85b5548d27703d830ccb99545a2662f1a6c61cc2a26d40e6b3547` · AXCD `b1d4ce1855e14ab44b44204ff618a13230e57dedad8e429477a358c568fc35d3`.

- **Store.** CMS SHA-256 `aa8abd030af87878ec19bdfc6b3f0cde4a9db0c2ca8ed08e08038da60ee3fe26`, AXPC input 166,264,493 bytes. AXPC `09448afbda044c62c48119970bf843341c2cd96be76f0501ca3e4767402fb6d8` · AXCT `53de321c211d0ca77b30fc6c7c60a42bc31bad21446d0655d0520254591946d0` · AXBM `3ceb6aacc6b4c4044bf467b07cdbd77db59e88c025dd566b5ff71bdf00fb5c44` · AXCD `56fef5f6c0fee97518194c4976886ac99ef457e398432b5d3e2e5ff1e07b3550`.

Both block maps specify `http://www.w3.org/2001/04/xmlenc#sha256`. Each has 486 distinct resolved files, 4,230 verified blocks and zero failed file or block comparisons. The uncovered list is exactly `AppxBlockMap.xml`, `AppxSignature.p7x` and `[Content_Types].xml`. The AXCD reconstruction removes the signature entry and adjusts end-of-directory counts, size and unsigned offset. The attached CMS content uses SHA-256 signer digest OID `2.16.840.1.101.3.4.2.1` and RSA signature OID `1.2.840.113549.1.1.1`. The same four certificate identities occur in both CMS records. The signer is the release leaf and the timestamp chain is Certum. All signed attributes, unsigned timestamp material, certificate details and PKCX wrapper contents appear in W1 appendix 2 and `evidence/msix-pkcx-signedcms.json`.

## Standalone bootstrapper PE detail

Authenticode type `Authenticode`, OS binary `False`. Signer fields equal the X.509 release leaf above. Timestamper issuer `CN=Certum Timestamping 2021 CA, O=Asseco Data Systems S.A., C=PL`, serial `28F077C11C36BDFE5F74324770272E03`, SHA-1 `571468410CA85AF3424EF9164A513610F4D38D98`, SHA-256 `85be90e10ad2438d7cc928b6af48b09ab208177cecf8b0126c58d3910525c43c`, valid `2026-03-11T07:34:54.0000000Z`–`2036-02-27T07:34:54.0000000Z`, signature OID `1.2.840.113549.1.1.12`. The single `WIN_CERTIFICATE` is at file offset 734720, 8,200 bytes, revision `0x0200`, type 2, SHA-256 `2088b3c06fb827c51f3e2f795a3bfffc322c2ac88a0a3c90fc74f973a756583b`.

### Headers, directories and sections

```text
DOS_HEADER e_magic=23117 e_cblp=144 e_cp=3 e_crlc=0 e_cparhdr=4 e_minalloc=0 e_maxalloc=65535 e_ss=0 e_sp=184 e_csum=0 e_ip=0 e_cs=0 e_lfarlc=64 e_ovno=0 e_oemid=0 e_oeminfo=0 e_lfanew=264
FILE_HEADER Machine=34404 NumberOfSections=7 TimeDateStamp=1763131910 PointerToSymbolTable=0 NumberOfSymbols=0 SizeOfOptionalHeader=240 Characteristics=34
OPTIONAL_HEADER Magic=523 MajorLinkerVersion=14 MinorLinkerVersion=44 SizeOfCode=403968 SizeOfInitializedData=275968 SizeOfUninitializedData=0 AddressOfEntryPoint=193440 BaseOfCode=4096 ImageBase=5368709120 SectionAlignment=4096 FileAlignment=512 MajorOperatingSystemVersion=6 MinorOperatingSystemVersion=0 MajorImageVersion=0 MinorImageVersion=0 MajorSubsystemVersion=6 MinorSubsystemVersion=0 Reserved1=0 SizeOfImage=757760 SizeOfHeaders=1024 CheckSum=777490 Subsystem=2 DllCharacteristics=33120 SizeOfStackReserve=1048576 SizeOfStackCommit=4096 SizeOfHeapReserve=1048576 SizeOfHeapCommit=4096 LoaderFlags=0 NumberOfRvaAndSizes=16
DOS reserved fields e_res and e_res2 are all zero.

EXPORT 0 0
IMPORT 578820 300
RESOURCE 684032 61952
EXCEPTION 659456 20388
SECURITY 734720 8200
BASERELOC 749568 4720
DEBUG 505792 112
COPYRIGHT 0 0
GLOBALPTR 0 0
TLS 506368 40
LOAD_CONFIG 505472 320
BOUND_IMPORT 0 0
IAT 409600 1568
DELAY_IMPORT 0 0
COM_DESCRIPTOR 0 0
RESERVED 0 0
```

Directory rows give address and byte count in decimal. SECURITY uses a file offset. All other nonzero addresses are RVAs. The section digest covers raw file bytes.

| Section | RVA | Virtual bytes | File offset | File bytes | Flags | Entropy | SHA-256 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| .text | 0x1000 | 403740 | 1024 | 403968 | 0x60000020 | 6.386063 | b7a1c986ed6bd5197157667a2c4d4f7a70f2151651b79d21e5a0bca2e2bc2bdd |
| .rdata | 0x64000 | 174584 | 404992 | 174592 | 0x40000040 | 4.780106 | 2932e83d804e156c1ac1d143bb6178c9c1e8851dd4be472de7b75de30dd4dc65 |
| .data | 0x8f000 | 71300 | 579584 | 63488 | 0xc0000040 | 4.789877 | 4900bbc9770b219fd1ff60dcb07da69e3065f2436b8244cc70bd9417ee9dd1d9 |
| .pdata | 0xa1000 | 20388 | 643072 | 20480 | 0x40000040 | 5.732729 | 7ef1b472b3102e3987388e6d547036528f07df2ceec0912de628d83ac81a9334 |
| .fptable | 0xa6000 | 256 | 663552 | 512 | 0xc0000040 | 0.000000 | 076a27c79e5ace2a3d47f9dd2e83e4ff6ea8872b3c2218f66c92b89b55f36560 |
| .rsrc | 0xa7000 | 61952 | 672768 | 61952 | 0x40000040 | 7.914422 | fd9b730e1d7cca622a03fd07a53c17a5a1cfaad615224780317b8448063a2344 |
| .reloc | 0xb7000 | 4720 | 667648 | 5120 | 0x42000040 | 5.277616 | 6204fe444b915e4409eaab63441c5ac186d0b5dd4b44b1d9032338af486f678a |

REA resource leaves are all language 1033. Each row gives type, ID, file offset and size. Leaf digests are in `evidence/rea/launcher-resources.json`. The 64 px and 128 px icon leaves duplicate PNGs 112 and 113 byte for byte.

```tsv
AFX_DIALOG_LAYOUT	9	673512	2
PNG	112	673520	4742
PNG	113	678264	11554
3	1	691632	837
3	2	692472	1974
3	3	694448	4742
3	4	699192	11554
3	5	710752	23828
5	9	689824	308
14	2000	691552	76
24	1	690136	1413
```

### All standalone bootstrapper import names and ordinal-only imports

```text
normal KERNEL32.dll
  IsWow64Process2 GetCurrentProcess GetCurrentPackageFullName FormatMessageW LocalFree GetSystemTime GetModuleHandleW GetProcAddress GetTempPathW CreateDirectoryW WideCharToMultiByte MultiByteToWideChar GetLocaleInfoW GetACP OutputDebugStringA GetModuleFileNameW CopyFileW FindResourceW SizeofResource LoadResource LockResource GlobalAlloc GlobalLock TrySubmitThreadpoolCallback ExitProcess SetEvent LoadLibraryW WriteConsoleW HeapSize GetConsoleMode GetConsoleOutputCP FlushFileBuffers SetStdHandle GetProcessHeap FreeEnvironmentStringsW GetEnvironmentStringsW GetCurrentProcessId GetCommandLineA GetOEMCP IsValidCodePage SetFilePointerEx HeapReAlloc SetEnvironmentVariableW EnumSystemLocalesW Sleep SetDefaultDllDirectories CloseHandle WaitForSingleObject GetLastError CreateEventW OpenProcess GetUserDefaultLCID IsValidLocale LCMapStringW CompareStringW VirtualProtect FlsFree FlsSetValue FlsGetValue FlsAlloc GetFileType HeapAlloc HeapFree WriteFile GetStdHandle GetModuleHandleExW LoadLibraryExW FreeLibrary TlsFree TlsSetValue TlsGetValue TlsAlloc GetCommandLineW OutputDebugStringW InitializeCriticalSectionAndSpinCount SetLastError InterlockedPushEntrySList FormatMessageA RtlPcToFileHeader RaiseException GetStringTypeW CreateFileW FindClose FindFirstFileExW FindNextFileW GetFileAttributesW AreFileApisANSI GetLocaleInfoEx SwitchToThread GetCurrentThreadId EncodePointer DecodePointer EnterCriticalSection LeaveCriticalSection InitializeCriticalSectionEx DeleteCriticalSection LCMapStringEx QueryPerformanceCounter ReleaseSRWLockExclusive AcquireSRWLockExclusive WakeAllConditionVariable SleepConditionVariableSRW CompareStringEx GetCPInfo GetSystemTimeAsFileTime RtlCaptureContext RtlLookupFunctionEntry RtlVirtualUnwind UnhandledExceptionFilter SetUnhandledExceptionFilter TerminateProcess IsProcessorFeaturePresent IsDebuggerPresent GetStartupInfoW InitializeSListHead RtlUnwindEx
normal USER32.dll
  LoadCursorW SetCursor SetTimer GetMessageW SetWindowTextW TranslateMessage DispatchMessageW GetDpiForWindow SetWindowPos SendMessageW EnableWindow BeginPaint GetClientRect EndPaint KillTimer PostQuitMessage MessageBoxW ShowWindow GetDlgItem CreateDialogParamW IsDialogMessageW GetDesktopWindow SetWindowLongPtrW GetWindowLongPtrW
normal COMCTL32.dll
  InitCommonControlsEx
normal GDI32.dll
  CreateSolidBrush DeleteObject SetBkColor SetTextColor
normal SHELL32.dll
  ShellExecuteExW SHFileOperationW ShellExecuteW
normal api-ms-win-core-registry-l1-1-0.dll
  RegQueryValueExW RegOpenKeyExW RegCloseKey
normal api-ms-win-core-com-l1-1-0.dll
  CoGetObjectContext CoCreateGuid CoGetApartmentType CreateStreamOnHGlobal CoCreateFreeThreadedMarshaler CoCreateInstance CoInitializeEx CoTaskMemAlloc
normal netutils.dll
  NetApiBufferFree
normal gdiplus.dll
  GdipCreateBitmapFromStream GdipFree GdipAlloc GdipCloneImage GdipDisposeImage GdiplusStartup GdipGetDpiY GdipGetDpiX GdipDeleteGraphics GdipCreateFromHDC GdipBitmapSetResolution GdiplusShutdown GdipDrawImageI
normal NETAPI32.dll
  NetUserGetInfo
normal ADVAPI32.dll
  GetUserNameW
normal UxTheme.dll
  SetWindowTheme
normal dwmapi.dll
  DwmSetWindowAttribute
normal OLEAUT32.dll
  SysAllocString SysStringLen GetErrorInfo SysFreeString SetErrorInfo
```

Exports: none. Full hint, IAT VA, thunk RVA, ordinal and mode columns are retained in the import evidence.

### Bootstrapper strings and URLs

These ASCII and UTF-16LE lexemes are static observations. The WinRT DataTransfer class names occur in the Conveyor bootstrapper. The product clipboard listener and delayed-rendering path were tied to JVM/JNA and AWT in W1 and W3.

```text
bin/CrossPaste.exe
CONVEYOR_INTERNAL_UPDATE_MODE=(\d)\s*(.*)
CONVEYOR_INTERNAL_UPDATE_MODE=
updater.exe
CONVEYOR_APPDATA_LOCAL_FOLDER
CONVEYOR_APPDATA_ROAMING_FOLDER
CONVEYOR_APPDATA_LOCAL_CACHE_FOLDER
CONVEYOR_INTERNAL_ORIGINAL_COMMAND_LINE
appdata.backup
cmd_line.txt
escape-hatch.exe
installer.exe
Windows.ApplicationModel.DataTransfer.Clipboard
Windows.ApplicationModel.DataTransfer.ClipboardContentOptions
Windows.ApplicationModel.DataTransfer.DataPackage
Windows.Management.Deployment.PackageManager
Windows.ApplicationModel.Package
```

```tsv
offset	encoding	url
0x71330	ASCII	https://oss.crosspaste.com/site/
0x7144b	ASCII	https://diagnostics.hydraulic.dev
0xa8a93	ASCII	http://schemas.microsoft.com/SMI/2005/WindowsSettings
0xa8aee	ASCII	http://schemas.microsoft.com/SMI/2016/WindowsSettings
0xb3fe4	ASCII	http://crl.certum.pl/ctnca.crl0k
0xb4020	ASCII	http://subca.ocsp-certum.com01
0xb404a	ASCII	http://repository.certum.pl/ctnca.cer09
0xb4092	ASCII	http://www.certum.pl/CPS0
0xb4502	ASCII	http://subca.repository.certum.pl/ctsca2021.cer0(
0xb453f	ASCII	http://subca.ocsp-certum.com0
0xb459d	ASCII	http://subca.crl.certum.pl/ctsca2021.crl0
0xb4c25	ASCII	http://crl.certum.pl/ctnca2.crl0l
0xb4c62	ASCII	http://subca.ocsp-certum.com02
0xb4c8c	ASCII	http://repository.certum.pl/ctnca2.cer09
0xb4cd5	ASCII	http://www.certum.pl/CPS0
0x77aae	UTF-16LE	https://conveyor.hydraulic.dev/redir/http-range-requests
```

## Complete PE inventory and REA Evidence IDs

Each row in the paired-PE ledger gives the normalized package member, file size, per-image import/export counts, direct SHA-256, direct signer code, direct resource Evidence ID, Store SHA-256, Store signer code and Store resource Evidence ID. A matching portable file has the direct digest and signer. `updatecheck.exe` occurs only in the two MSIXs and is identical to the standalone GitHub EXE in the direct channel. `bin/CrossPaste.exe` and `app/bin/crosspaste-cli.exe` occur in all three. All 95 bin DLLs occur in all three. The 197th distinct PE is the nested Tesseract helper below.

For each resource Evidence ID below the original target is `work/pe/<sha256>/<filename>` relative to W1 and the response is `evidence/rea/pe/<sha256>.json`. For the direct `updatecheck.exe` digest the filename is `crosspaste.exe` and the resource response is `evidence/rea/launcher-resources.json` on the shipped standalone asset. Every resource row succeeded and matched its independent leaf locations, sizes and hashes.

| Code | Windows status | PEs | Signer SHA-1 | Signer subject |
| --- | --- | --- | --- | --- |
| CP | UnknownError | 92 | 8CBDBB37ABD732E28BBB8C7ECFC95B859DACAB74 | CN=85A51CE1-8911-4CD3-94A0-F98F4E742FED |
| M1 | Valid | 50 | 0BD8C56733FDCC06F8CB919FF5A200E39B1ACF71 | CN=Microsoft Corporation, O=Microsoft Corporation, L=Redmond, S=Washington, C=US |
| M2 | Valid | 2 | 1865C35307C0B7C8C5FE1EE98DF4CF6A0C081C30 | CN=Microsoft Windows Software Compatibility Publisher, O=Microsoft Corporation, L=Redmond, S=Washington, C=US |
| M3 | Valid | 2 | 245D262748012A4FE6CE8BA6C951A4C4AFBC3E5D | CN=Microsoft Corporation, O=Microsoft Corporation, L=Redmond, S=Washington, C=US |
| M4 | Valid | 14 | 32B4E7CE92A59C722B8BDF7AE3E66520CFB9DE21 | CN=Microsoft Windows Hardware Compatibility Publisher, O=Microsoft Corporation, L=Redmond, S=Washington, C=US |
| M5 | Valid | 34 | 7920AC8FB05E0FFFE21E8FF4B4F03093BA6AC16E | CN=Microsoft Corporation, O=Microsoft Corporation, L=Redmond, S=Washington, C=US |
| M6 | Valid | 2 | B1CFD0C99D00FC4B8FBCAA1BA24FA48F6770C461 | E=sysadmin@nvaccess.org, CN=NV Access Limited, O=NV Access Limited, L=Camp Mountain, S=Queensland, C=AU |
| U | NotSigned | 1 | — | — |

```tsv
path	bytes	imp/exp	direct_sha256	sig	direct_resource_evidence_id	store_sha256	sig	store_resource_evidence_id
app/bin/crosspaste-cli.exe	8653320	194/0	3aa0d98571d1d1e725c1db0fb7fabfc26423e29c8a45670b3854172c4e550b1e	CP	ev_b9f9abfce587eb0c8e678385d190a22f79a6c803728b53eb51f2e55df0d5f1fe	5d3a0ff790ca9a1fddff7661884a40522771f0df3a156bdf693bf987e6bec957	CP	ev_b9d2b5a07e60183bf6a77f6f501f11045a71014c6989596446363f04af91f56f
bin/api-ms-win-core-console-l1-1-0.dll	30304	0/14	99123c21d8f2580c361ed87bdfe47cb406bd3bd32b97cea4d1cb939f55353db3	M1	ev_6d8712fb0ede20a04970d40fe2ff58bddade45d9e11dfb2794fa140b2771487d	17043d182760eee0b677a0dcab6d26f11a85e8f2ff1a80eba74c3fed7f05eb13	M1	ev_00917b27b85f575eab21c18631550223f554c7ad27eb662513e68a06283d4cd1
bin/api-ms-win-core-console-l1-2-0.dll	30280	0/17	6f8242bebadf328a8c0a45c76ab0e601824229de30edfa5258e06060b5fc43fc	M1	ev_5cedeb63b3d41392457f0342fb24c4ad4d73368dcf8a061daabce4add8b9e921	867c4c75e660057f7b5a617dcc48154a0c3925eb074affdf74fb47ea473dac65	M1	ev_e67b9badf6eee6ee533500d469bbd8d5d6ee5da046becd6775c53c12c0ab6ec9
bin/api-ms-win-core-datetime-l1-1-0.dll	30304	0/4	487e857c3e7db1b830564bef1e01082608b94449ca6d25a3289b5cb21c53d46b	M1	ev_410bf5a49e1ec0a620870b428fffff2c8badac0760599fbd48d09f22b554a851	25062b0fe6b516ea0f048af47d0bae757c3116c64c0f822d730a22722ca060f9	M1	ev_f4cefe7f95810ee9a5078937e3d3b9dff9c70c6c7b2cdc7d86712fedec55298f
bin/api-ms-win-core-debug-l1-1-0.dll	30304	0/4	dec0de66450363d6eafe14f8951b092330cd841e184993828f45764eb9a9e6b6	M1	ev_c0bfdda000df7bc38d60f5cb57cf7295d53f8bcd02bfa83bc303859a28b54f34	fa9f1fba2d611ad75bce17ef686b22b584fae7d3003c7de2d89d578a16b5dc8a	M1	ev_cf54e747781f742cedbb644500c92b0bf10eabbe4de6e9fcbfc761d8e9cf66b6
bin/api-ms-win-core-errorhandling-l1-1-0.dll	30264	0/7	2186304276643192764346e24066add740ec368fe268acc68bb7d1fe44f26e37	M5	ev_836c93a0ff27d6c98a805373250a4ad3699e5f1186d1d20c595b4c17662347d9	82b6efa9d2f33cf8dc70b8e885d152d0c8be46348279c6177e70b5403ed364a9	M5	ev_f40c73445dffe90c559f79cdb3e9415f9b693a98d32640e8e18d52c3a5d72430
bin/api-ms-win-core-file-l1-1-0.dll	34400	0/77	f8d14185a338b0d04befd2f93bfa6afbe373850e0f7b6694b4bfea0d0263a15b	M1	ev_c1d7be51d3c49951a2c363b4d6d1b89eb09b8d6a26a167a70d9b746747aad9f8	0119ffec0115bb9cdc57a2d908aa048fe6236533d2dd4c8a5449774c5eb51fd7	M1	ev_6c4f39ecd89bb33d8d14cf4004ce9ff46a887c030d07fe7731fca79541fa1f36
bin/api-ms-win-core-file-l1-2-0.dll	30288	0/4	20a6275161fe68f32b0802658e1d7249728c2140b0df14a6f7d26a26a3c4afe6	M5	ev_98ec1bcd85b66efa6a43f9bc411c514e079eeedaa47e17bf2a519b58ecf49664	4cf0aa0151ec18e9f8b36bcddba1c903ed2fd24fbda033130387368620842476	M5	ev_30e88300fb3128ad2de37bcb7d8f5745ff52e41669e34820c3b1f3cf49736935
bin/api-ms-win-core-file-l2-1-0.dll	30304	0/11	f26857e6a0e338c55123e8660bea69270ebe0d6c026a53a9c6acb32407532599	M1	ev_c1c91bb7798d90b7bcd16a5c8b45ab200491541031a4ef119f4bfda9e5f07d7a	cef0ff23db183c0002a355a1445918108ddfe822c895ccdbd7a38ce8efdcd5ac	M1	ev_1a866af665c9f6ca0236ec16d5263b10034ce520da61c607265b8b84b962ff8c
bin/api-ms-win-core-handle-l1-1-0.dll	30264	0/5	b6626e2bbe3f4e7cef801ec31bfe27b6b3e98c74d9eaf35f029c422e04638e0c	M5	ev_3ca3c3bb2d60a450202626927b19350e6970f4a7f1ee78ec3b94cbba3a90be3d	fefadb49435000133c69354333e2361c2c2faefde8baa307c626dce9c4fe65b1	M5	ev_d09e6c3051d8e4cfdcb93b0710110b840baa075e4b837c6e1f975574c80c168c
bin/api-ms-win-core-heap-l1-1-0.dll	30288	0/16	9fc1a2c46bc1d3ff00684dfbd4ab44f2fa310038e7076c661e7eaf5312708672	M5	ev_823169f0b25fabc8e7df5690335feab0130a83ba42457ea84b13bf8bb6b19ea3	32ee00ce3158f7d4a1d03e3c62d606718db42fad657a73503059d0fc15dcd5a0	M5	ev_322a2151b3d8973433a7339e9bdce29137de705a37facc2512af171b5663083d
bin/api-ms-win-core-interlocked-l1-1-0.dll	30304	0/6	b6149456a3c6f15d5850ef7792ed3a45f9bc0974fdb28fcf6189f42771886546	M1	ev_68bc1d52c296e25802afd5de9f25140bdce8d3c35b49260ba60f932fc5f5a412	9dff59df940784f6f96854347794f0fc59e3ed4269bfa24c22cffe91e5f660c8	M1	ev_cdecd2896c7b9820fcdd2c2c20fe4b109d281e03c7afc9c0eb6cf1b343ee1b7d
bin/api-ms-win-core-libraryloader-l1-1-0.dll	30280	0/23	825f046bd81b4d13c51dec2c1076acb28b6861cda4540563b03156610f6f3e90	M1	ev_2abc39ff07974a3227f3bf6c5e0cc4cadbc6b8322595eead58ddbd4d58806edc	a5d2e085f41c688154ba5db9e33658c6dc2765ce837b0f9ef67c29b372175f8f	M1	ev_2d3c9672cbea4893363de6670b48601e53e0ff725254bd6c0f89274b516cd699
bin/api-ms-win-core-localization-l1-2-0.dll	30304	0/59	4bb00666e7d0682e5788c69633c9e2573d5e4e68535851bf407b9f0739cfefe3	M1	ev_328f3bea2a9acbacb2be4af57d3b0974774b8b023560a83b5bf4b83eb79fcb14	e6e5048129dcf15e9ed404a4d212f09b416eb409437c7812fd4f1bc949f993e9	M1	ev_ac56beb1326a1117ed666006198830094b1d187cbdfdd14e509041e454b17e5f
bin/api-ms-win-core-memory-l1-1-0.dll	30288	0/16	fc550d28397789acd506043f8eea33de4091bbfaffa8108ca6aadeb8735ff1af	M5	ev_76396aa2ca10661d322ffe2c9d90ac49d2c3800bd4bc21a2de044683f865b805	af4db5abe1bfcfd155db177ba30b66237532fbaa1d3c1f10b7b86f0712f9468f	M5	ev_747cb1a1d291685b21e712b960ae723b2f396331f52cbf1950d766a9d75d28a8
bin/api-ms-win-core-namedpipe-l1-1-0.dll	30288	0/10	e334d02b1d3976bf7214c17956b2079a37faf3560a676f8046ee993b6a28b350	M5	ev_e104e1bd577cde6570a97df764237b95a9d76aadfbaea0295b44306d86f49546	4d698c4254643abbc67004372a103e64143c6791986db28872d8e595cd6c1549	M5	ev_6f6bb320121f92dc99112cc283443575bc11f77a5f84de597ece2450d89ea96c
bin/api-ms-win-core-processenvironment-l1-1-0.dll	30288	0/21	8de3680520a36946591cc123216516d7da3286777af1d7da753c0f454d6baf3b	M5	ev_cd06e13ac772141a5f1737b9b74c0b7bb7c8b36ae32c623d509ce82849585c69	d2bfc7c3c2ad46eda30b7606342f2df6a811330c46582520eb7c6d7009038250	M5	ev_917e93dc03e71194f7d8c6ff7fb3ed9c4d381cedf4f187040dbcefe19082a805
bin/api-ms-win-core-processthreads-l1-1-0.dll	30264	0/49	2d19018a63c6b4e7235eb6acb764abfcc926e1d8a917b72537eb43ed7243f464	M5	ev_fd0083754c1df4c2d9b898e02422785db0eef7478b00671ffecdb457702addc6	e13f921944bd93565b27ee9e83dbe5cd7a548dcfcb1dd3e59764147b66dd0ba3	M5	ev_a44a4e75016e1d3b6739255d43499a4a10fb0a45320466f86373c9ad7684a4ba
bin/api-ms-win-core-processthreads-l1-1-1.dll	30288	0/14	0df32f3861230d86fc27edece911a0562b09e22612341cdf6a04f31342d56ccc	M5	ev_5504746c9f3e9772f1ac66a47d101fb1b880b1836995ab9560466825dd690d1e	1080331a06675dc8712cc6fe5f3a9667e4218d399e49fdee7b0bb4eacf11e9b9	M5	ev_88fdfa6c6bd50d405fc136774cdb4cb45583013e93017af13b675af102c9a922
bin/api-ms-win-core-profile-l1-1-0.dll	30304	0/2	f2e95f27da59ab328f07044b6e277aebcd8b228310b7536814bdcf1c5d2e8480	M1	ev_eb098fca03da170c3030f4ebb276df3c5427bab76a4a813f44ea35b74d9761bf	70f64802ef7de102a6f7e02908c163abe05acfe12ffa8474911f4b2d24b7e492	M1	ev_342ea10387216d7515e864b26fccd9fcbd34ac0f0a545b61c54bffe4b4114549
bin/api-ms-win-core-rtlsupport-l1-1-0.dll	30304	0/14	d9b64bfb16a4af5735f84d920e28249d8a7b6f248d60b41b53d4f606e8852100	M1	ev_f40e02ff372de24e27a00635ba4c16b0564291d4d20eb688b415234262d49e3e	6560c5e31ab071470c5c39f3b3c1b5f97d5ea1604f03c42c402d8e2557b6c290	M1	ev_004a62235af389c6acfcce1b908179ac11e83758f6e1ebf07fae9e08bd1a66b8
bin/api-ms-win-core-string-l1-1-0.dll	30280	0/8	0116900cc1bdc1b0ef948ee56cbb3ed49788f3d4b6e64bfffa4eecb6f4b48bcd	M1	ev_38c551c416ea81345dd3ca354cff373ff49a5e577004e619cadbaea9fabdbd62	1672ebeb317eb4da1f577ad6ee79a6b0c04306109250af548d4cdad051a46852	M1	ev_cb3bd867b39f8d1dc5180643855388a8fa6cbbcadedf9a364093adff9df21d68
bin/api-ms-win-core-synch-l1-1-0.dll	30304	0/41	122885605d031a8a813328cba7be9786bef7da8735a3d8045624cd5f2d123c84	M1	ev_8b8ad2815f267d6989fbfabf3b4920cc6210af136f16fe1863d5fea2cb335159	cf2c5c96460a72b89865002e65683108bf1cd73a20c03df2bc2205bba283b8cf	M1	ev_843583b45cdb7562a795b228232b0ffb68000649f76043170bc6f2c3fbabf64a
bin/api-ms-win-core-synch-l1-2-0.dll	30304	0/17	8c54ff9afa4239f4bd1329ca195d9c6ffe493b21945e8f7c441e97ee9ca55405	M1	ev_a61b250a8e9f3dbcead059170f4ef567c8c1d118dfbde48039042b6fa0991592	0d3c4db704efc2bf67c8fc358757cc956fd72cfb5d5f170360e765ee2d993840	M1	ev_6766505eda3708e931df0c409989fa4853d6b47be95b107f5fee2e95906e8b54
bin/api-ms-win-core-sysinfo-l1-1-0.dll	30264	0/22	42d7846975dddecf93664a3aabf03a7de425cfbe82b2eef62a317688c7ca70ea	M5	ev_e089a197a03e77887e97997121a68fe2d8800f794c57869191b229512ac04f50	730eee4cd0f81696bb973a9dc62958d2bb2e2c53013dc5f531da09705034b90c	M5	ev_e4e7976aab942a672111397dcca45728752c25ecb1c8d607e8268125d0dc2075
bin/api-ms-win-core-timezone-l1-1-0.dll	30304	0/13	3d30841bd651c6ce3549a288a60422b93cefefe4f017b8e282ffc6e66a519441	M1	ev_981cd86069da3598d11c780d3aaf7751adb6be5bb277c44487929ca3eb7f0c1f	8b9627eca23ffa331ab40be14a6aea889d1070bced54cfa01d0842619287139a	M1	ev_a09b41b7b264e761072b1f23e4d9a097eb84e922f59078399bdd06d8aff96a2c
bin/api-ms-win-core-util-l1-1-0.dll	30288	0/5	d3e335e0f3809f58faeda7044383c9f06db89868318b83012ccb1dc8cd18228d	M5	ev_27e3b148fabb447bb69337cc85970943fc0fa563ac13a46d3e2ff658adef5625	a5052e03da233f9ecba49ce0ba5fff76b2691108ca142438b83dd1b5bac1c882	M5	ev_69cf0881e40e8468afef38c0d9526f208deddf82f20627ea68c6b199d6981ce3
bin/api-ms-win-crt-conio-l1-1-0.dll	30304	0/30	89740615507bb08b60c94b2432e217a32f4793eaedb9ebd5e84f2d7733145fd9	M1	ev_39c394f3278e492fc15a0e95f8fabe331bc11755656a1a6e5e8a54e7b38f164e	b227a0766d53d5486780a6404e2e61fb2cecc8cdf699cdc035f3641f41ddee3c	M1	ev_be761f1a31c73f6e74bf1242ef6ed9a8dc3272d03aaacba4395f01989677873c
bin/api-ms-win-crt-convert-l1-1-0.dll	34376	0/122	9059d0190f2332eea97315a0497131ebe83846b46a2d1b9373f060329a095ee1	M1	ev_efce7e476a8e810bb1534372946a27db7a7762d4503c7ffd81658c9d87beb41a	c56132c3c0f8c440b9bb3c9aabb6199f8bb92f2af35179cd80a80e402f72f97a	M1	ev_7444882e7e0c0bf4124aa27d8a9a8db821eafa6d3c88a814f594e239709c6f01
bin/api-ms-win-crt-environment-l1-1-0.dll	30304	0/18	1cd20015ec60fc97f6f9c24a1ed21570a6647cde308980bce3c798d0f3bd10a7	M1	ev_c5f81619ee6d45c7dd1854cc67f0f7a2a6ad42ad0786856843e7feb076b639b1	11f3ac58d2656354cf00afde0fac7b08c549d5554568b43e8bca9429a6966e9e	M1	ev_59c6c9b54b3c55a266e5426f364625b2279a1a5d78b886a3d788ab2ac94332bd
bin/api-ms-win-crt-filesystem-l1-1-0.dll	30264	0/65	135ed188e7f19a646ff20731a1ee15eab801092259b7774d6548243d06317ee5	M5	ev_cf8a9f55db9944dbfb8dfe1813ff8bf7a56944ef9d84e00fa9e9823972ce12dd	734210fd62a9a5aa3301754dffad307203947416e4e8fc7e85c434af398e779b	M5	ev_d477da50f1b0c00f6aa09c5ed72269641f848c28a9813586788a853e40c46e04
bin/api-ms-win-crt-heap-l1-1-0.dll	30288	0/27	11408da72a429816f9043367927df2ac3af289a25f48ee4ba47c6c6716a318b5	M5	ev_23d4e1091d053482c0d2f76213f73b003e41c0a6889f521cdaeb57ba6dbc9983	34ccdf6f2bd20087ef9c8a9c29bad83dde866b4af9e6c70481584046115cbb9d	M5	ev_f04f64776d786e067993e4df7c150840f7134101cf2a620a956bc4bcbe3f70bb
bin/api-ms-win-crt-locale-l1-1-0.dll	30280	0/20	bccae32daa7d21882c6c0b68cef4e57744efff2801f2ef8527e299587c80248d	M1	ev_b26c7e111327286cd663a7d380d0c85e4a93b5af74e863a93e1f09ad149bff6d	f99e5dd8a9367048f08d3f0e00da65d93bb566a453ebdef457ebf38b4be2283d	M1	ev_2206590acfb6ea6ca632bd6a37aeecde757d0608620c860b8e5758e99ac9222b
bin/api-ms-win-crt-math-l1-1-0.dll	38472	0/290	cf1222df339ef8beb0cacd91e046be7a4fc23ea7aa566ef7562af6313b6accf0	M1	ev_6c446f9f382e8c1234fbab2e1a9ad84b78222884ab0586f2e72376914d6f1238	eb6dd7ed545c89334b75382cfc35174a29e0d789c4003ea88ac0588e1dceb869	M1	ev_466b1deaf5a80fd2000c28892c01500c1dcb0a6c913ca148584ef9874ac2b471
bin/api-ms-win-crt-multibyte-l1-1-0.dll	38480	0/200	80a54e6bf7f0ac5ed359d73ffa994729944323a96d3d9b6ca8136d4d42e2cce8	M5	ev_2206da2514a90b70df778eb9b9d87490c43e2cc1a3ce5b67d2b86854868a2b00	f7917b2a68a8e7869b20b6279e55026ad16a2087aa07d524e54f94d2f6d026b3	M5	ev_f5a18cc058d354889c9e87732091207b17c8b66626f9cad1cfb9d37ba7ec8cf3
bin/api-ms-win-crt-private-l1-1-0.dll	83528	0/1134	e1aae15029f508c9b25649fa46878d509c1384db04523ba0a22aa79179b92bd8	M1	ev_ca37db02786fea8589a26c232a28c623e3e3effb048e56614e77a7998f09d2fa	db0fc73c4cf68774d24b4e9a8791bac386021e5850e53017ea5bec3f4269d2a1	M1	ev_a93fb8aee0c35861d21f7987bdddc58b62331a06f795a4b7421c07224e16510f
bin/api-ms-win-crt-process-l1-1-0.dll	30304	0/36	ce14d785f674d30be556a902771ea92ded9976f9956b2cab612917fe199c17c1	M1	ev_8125b626444d67ae3d218b361d1f6eacbf23c9a7b25340ef7b82f8000d707d2e	dea8e77f895960a379000fae837ef6e5217c8bbc8cbb4695382e48d0f6249bf1	M1	ev_6dca437aa0a53c4ec27625ea67e1cb8033c3a9d2d77536066d4035f415cddac6
bin/api-ms-win-crt-runtime-l1-1-0.dll	34360	0/104	136bb6f532faa22fedc5b11d487ee377de5af9ad2635408756ecf4db2658c8a2	M5	ev_06c61c7690e6aa3110f96a631c32760fff7715d52f2dd9056e89eacd216297e7	c6e87c1885630dca0f0d826157d9e6f857f53ba5ddeb02cb15b9f008105d5e21	M5	ev_86e6c8cf7d72a73fe6807cf5119379f1d012485f18f88a4df652358c20ee4cd1
bin/api-ms-win-crt-stdio-l1-1-0.dll	34376	0/159	7f37861f748df30c5facba982bb423e599ca1cbf7e32817310754003084011b4	M1	ev_30f29152d4dadb5800631e0255ec5bf9f95890551faafcb82337910ac89a37f2	5e5c54ccc138c13e3820f553d73bfc43e1c9302d19c2e5ac01293afd7f045652	M1	ev_080b4ec86822fe3d98de023b7617244a185ef88b257662a4922d66ab24480948
bin/api-ms-win-crt-string-l1-1-0.dll	34400	0/178	7bfae84f3891f15f59fd0d4139e78bab6b27f1a833197e10fda0f9214a155958	M1	ev_2dae818fb07a7257d312ff0379fac1795e202b1225944f4e80e54c3190280dd8	52e10755a0da6f28786f4e1ab4d9ca18ba9bd8954c589d0e20938b1cc3c6949c	M1	ev_e67a7fd87ee79043cb85bfc8936d0889926ac7e6681ab610d7bfe8469e861fec
bin/api-ms-win-crt-time-l1-1-0.dll	30304	0/72	5fbfe6b274009f86ce602904f82fe5573b8fa5dd89b54bbf56484dedd842746b	M1	ev_71c982d87206cbcb23723a4640c297b06e9657dc755f059c9e850e1f003595e6	acb87dbef91be040dcc2cc257f7d24253070c2ccd3cf5e5fc36517e62e49a42a	M1	ev_7be5312ba797e4d843fa9206520162bda09fe31061d79b3048d7a10122bd62e6
bin/api-ms-win-crt-utility-l1-1-0.dll	30288	0/30	e8c707eab8471f9b06e1c2a659102ff3e081aa8f66399ee48f1be2b695c85d94	M5	ev_736492a57f73549deddd82b6e8351b623f55c9faebe26a91a3c3a071f4dad1c2	a81ce2b1e61de2a3faf02b05e663016856da40695367093df81fc6ca25a09e11	M5	ev_53b491801ab2b46766d5f545e61d049427602bcce25d9701295d84ea782c97b3
bin/awt.dll	1678856	627/659	ea433c050be6c72efb731421ddd9dc86b189c6192d4ad83a6c22d76037d6415f	CP	ev_145ff84a51aa76292b488c2e00e46d778d90f10cd30c7a3ae3f2f5ea01726bdb	7566f884c89ce5a9bd14547792697b0c631d2a6205e9ebf712db884e9f7b646c	CP	ev_f58dccb04a458ae7ed7b3425a3b0de7dfcdca3fb8aaa64f03d9b80884543d5c9
bin/concrt140.dll	332912	126/291	32cb4931cc445ea9b9a87a0977d564aa2f2b862ca34b10e13a116345dea10055	M4	ev_49626ea289d113a53e4b7146a22164122b578c5d57ed68001b953bd0c54f431b	a9cf8765dfadc2e22d56c222d90a32fdb13e352b9b17e0b89518ed7768fd578d	M4	ev_9ee0164c1527e2d30e93fd21dd090db97e561c81c2183e5c0e6ab74932fea208
bin/CrossPaste.exe	108040	77/1	adae4493689bd55828f3fe8e9b7e36164bd9de79c3acbed5f7647398a17ecf00	CP	ev_88ef52ea1eab21c8f9cae5d2fafdbefa5d39a8f241ad34b664ac8fea45ecdcc5	eb7d6a300dd337adf2792232e9cae1b756cd5834e3e054097b10644d7de8786a	CP	ev_9b0384edb94bf2c0e09a669f8f8c0fcfa22c0ebfe0aa168e02fc989ced8a7bd8
bin/extnet.dll	22536	36/9	381c80fad6595c0da42245404d8d264c7d67c1b96a89b37aaa9549888caab06d	CP	ev_775a2412b60cb93059ee6643836f9d718255106020715f713a1c0de2538327d0	249dfa81004b767771f405d933798f58453e173b15fbfeb2d673a5e4020e7ded	CP	ev_7d7b0b05ccc0e058417b88ab876b57b600a384a11975f983a7e81f162bb59a02
bin/fontmanager.dll	1024520	154/48	4848f51fb25e71f1c8ec6e6a8299820708f53f5ff35ef624b03f1510817c981e	CP	ev_b3eed34b9a165c623f217a913dc44f0b3a169fd40f76cb2355aef10a23b1eab0	e06a637a54e4dc398d518dd7260e0d7d8f8134644ef68f09c9013ced6d8c0aa9	CP	ev_ae800d0736eab5f2475886a561a9e8803934f15e920076b93cdd3bdf17bbf860
bin/freetype.dll	560648	50/188	2da40c2e30182e1e0168a4ccd764563fef4c62b06a9885f0e8eebc9ee1fac15b	CP	ev_6366fb94c4e59f32e287ae131994bbe2f8f6062f42d5e1c8bc607d865a2c2479	58d464946be41169048d5e5aa8e4fc5ec992dc570a86639fbe7f92631b5d316b	CP	ev_a6d6878a069367281a9aa623be4dd7acb62249c710f24bf220ca154f1fcc9084
bin/j2gss.dll	51208	39/31	e727d1c75173f1e8952929b1a56b07ab10e5c83c0d3c157792317ae0db9c6717	CP	ev_7ca7ceade101fe30e3d26794df6cd118bc1b07f2e52a8e99edaf8c0344b3b621	5c2345507e8363756ebd81d9c6f2fe2a0cfa79985c7b3c7e984469575bec5b81	CP	ev_00befa58b515f798645a5d619f70eee724b2432038c5e8d8a2a50d51ec2b9278
bin/jaas.dll	26632	54/2	ca25b3d4abb9437898da31c4ba19e63e162a8d429fcf6058611bae4e5a0f9ca2	CP	ev_a30a287a0d20f49f825698d0eaf8a63bf109958a4d23243b9fc17741f08e79b4	bbc0bd260ef9c61ffca7ee32fc2e31af28059cf62000f3489614e9d70f78964d	CP	ev_623a5f3da8e87e3fc74aa3f7db8bf760aaea1bbdb04f06a87dc600e466921883
bin/java.dll	118280	324/292	f030543c80fee18f4fd6c4db087e72811b5f7940d4d19c375dc0a3e85eca7767	CP	ev_f4367941b921e668af2209d9d18b8fdc58d513d3e739943bd876e93adb8f88c1	f6101edc9ba78ff30a5ec3c625cbbc7a222b747220f40c8bf40ca4d7e14712a7	CP	ev_e6b4a5d9dacbce487d9945f5d0c96e2fa105c814fec854cd003789f2b6cc7dd4
bin/javaaccessbridge.dll	308232	96/30	97abb2dd44bd8b55acfd34d2df003ede9950dc238f9a6aee75bdab965d087151	CP	ev_e6cddcca1963e3f1c1a1c8026cea1c1c500062506825f488b9dfc3f95a81ed5c	e3e5f8d70bbc3b90af865842bc1b568bbeac2c2c958e0d5e7cda7103a57c4462	CP	ev_80ee69d4d185e4677a46c758f993b10129786fcc08a675d31a011939659aac73
bin/javajpeg.dll	180232	41/22	9c1ff3dcfee94b3d3af39adaa7b46b100cc6adb859a9e888a2a059bafb53797a	CP	ev_8407101c356a61b00a18e9e8060d4b392bb89c1b22962668926c3eee74749214	471c66fc7f1968b3291f5aab6f8c646ab1db6ba6fb1173ead92a054df5ef1b61	CP	ev_a83227c5e83e776a0d008aee92f28b1a778cc30b7be326d2302f594a15c63ba6
bin/jawt.dll	19464	33/1	f440e9ce07afcec5f0713962bc493cd3a2165c3fc88106b38f5dc725287b7db2	CP	ev_fc4c8bc803b53bb52ba3ac4caacea366cc15f49861b8676fa506ef175bc162f8	4817e4308ee7780ad42eb09657a7faa438205ac6f2ee62a0383a5efbd134f20c	CP	ev_e884390273d374b7fa64e84ef9333075f676241f3942cf0cf6d7b3b91f6ade6a
bin/jimage.dll	32264	57/7	e4f23daca844d5db9bb81c057d529c8f979ae1387f341d060b6dc68a9786c48a	CP	ev_f884a11136ee036ce02348112b7b521978eafa6026e891198dbf97615fd32a33	cc1b84d3e83bf9444c8ba581699cff94d2901713cb431ea1aec7708fccf9f33b	CP	ev_040ed8d4aaea68088ec5b0fda0130ff9fc9a2188c42d0490149e8b8ebe0aa734
bin/JNativeHook.dll	90632	74/24	159dcf86adef1bde1314d6537fab0b43023485f5cedad2e8e56f4a64e5792e58	CP	ev_1eb429d877ca8c206d0c0d6094dff825456f79c0ba09fee1d95e83b1702fdf71	32ad77852e8afd0b45edafa54f91ac7384bcc6481b5d91c6492e94ff9af9eea1	CP	ev_84113dbe3508e30dd8568fdefd008ade3d8c8436a6209e2b22e4d9562a9bc1e1
bin/jnidispatch.dll	281608	82/71	3306fa8b22e57d771ccf61667cb07ac2835c7904fef251501e3a44b790ddd3de	CP	ev_fbeef757984755718b22831916dbb26c53a76b89aed46b1d4e86394f400f76bc	a03c018c15b0a33df7e63424044601bc091a7e9fa3a59f157b4081c0968c0acb	CP	ev_0025052274308badf650f958d4ced7d226810e546f6294ca9c43b05d54bb60a3
bin/jnijavacpp.dll	101896	69/324	6e384437e01bd5eaac439ce2cf74946b3581eff4588358f39eb661f7c7f8daa0	CP	ev_24cec0afd23e81519e93d428769e626462ba2339b5704278884373ef8f101321	ffcd7bb174a0a7478950a7401aa3d823378881019dc658d16b5247c7c15eaaa6	CP	ev_0f3bc8401901c725986bb434205ba3a2c97c7d2fc3e19f4f05aa7815c0cfe7cb
bin/jnileptonica.dll	2965000	2820/6301	07a5e2d2a0bb152f8c2a0902660c94b19e296f8e2004566753281fb5a3cdab90	CP	ev_4a60ceec576077fb99aa8bd1d83f5d03d91f1086e594b38db9adfc4fb42195e8	0f7f3b9209a7c299f2be49d72ea045cb0d313281e306344d2fa6f86699003909	CP	ev_3f5b58c283b62f5be0eacac0304c27f15c3429e0011101e199fa62e4ace3304a
bin/jnitesseract.dll	535560	401/867	4405f8eee396da0559f969d302090523a99f6806057ae347442cc590f18f8ceb	CP	ev_f3cbda1161bf6dd7a1fd392d77303c670452efe3e1d456c81704b286ae9d9194	e6effe48780de7ba4b786d4bc49405b67c3985cb1d30799ffead5d13fec12ce6	CP	ev_bf9fc4eb39a0bcf8095375e1b579afaf17dec0dacb7673a9cbcd2baf72ebf515
bin/jsound.dll	59400	93/50	ad56d454f6265168288fcab8cb246d101211809388219c1fe65a9a2d856baa5a	CP	ev_03ab8b61a7deed28da7183cfa66dd5ad24b39cc2c5484991e94c5c2e917a552e	1c8c40a224242132a3ea3d460c55c9b82abbeb0c1fd8877237c2f9756b7070e6	CP	ev_3675b70cb77e9fe646f831d82748d45bd83e50ae7c74efe86b59e42d68c9ee25
bin/jvm.dll	15589384	298/4511	19a5d52256940b05de8f5008d99a9e10b74df0fe70e14f7a18edccf22697d2bb	CP	ev_dd858e43c5d7543922ce033a9fd627d5859b04c6084491869d3cab5a9c63fd26	193d40f50baaadc225332b572e0ab538dfef8c83e6d834ccf7e098403d4056df	CP	ev_c89aa5e3c0787222f2c28c6e863bbb3feb38c0ed8299ea53bdf60f599055c6a1
bin/lcms.dll	260104	67/7	85218ac5d532c8db278042d0900a97d959addbfecdc5c9330c5e13fc84917bd2	CP	ev_10aa328447b0475749d49357cb5bc08a5134a1070f2ae75db93d448b257c4713	3a4ab0a104d525a3db9a706abad3fe47f2d7d7adaa42136a190b0bd4f956509d	CP	ev_b0a0d4c91f8232d238c3307fd23f868be9159876dde66ed2bab2f2e20f20ac40
bin/libcrypto-3-x64.dll	7319560	198/5895	2a840731294c12d787c12fa1c448cb4b034b0632e5ed1a9cf7df93d214f948cd	CP	ev_13efa27864c43a3af1b6175f96c6f376ea96eef90cbd14254323b8d3f4b8750f	2c30a16f80c46a7bc78029daed1c68875624026151e8573b6d7ccbfb906d0e0b	CP	ev_bddc8bdab377a950d6327d4a7d0e426e0ef0d8c391789495fe31adb07ddca6a7
bin/libgcc_s_seh-1.dll	125632	37/124	c49056fd4103f067454f89298de445320da949c30a5bdf2bdd09a7e339bc0e13	CP	ev_557467cb6e857e56065627e13e12b952d3c09f1df15654a90f87a966f61dda22	4ce0d5b1dbe33dd20a3991a0af69c640ef0c3700b868e8551e2d5da68972209b	CP	ev_7fe3119b18416e89de0b443d81524ca7410eb454867317e8c7ce84808c86d328
bin/libgomp-1.dll	301696	89/715	892abfcfc731d08fdcffd0c8e810852d9c8feb43578c604d4d54f71a23d0ab1d	CP	ev_d855e50e5bfe3f3abd93c4a32dc46ed31a76b55f162d444c6a1d6ca9fef3e724	dd8104e8601d7fa840cb14f4403fe1fad702f04798296d106878b613e24475b3	CP	ev_b131d93d9bd8f755a6c445fea67c62db65ddc14f250440d806e93e1b5ae8a3bf
bin/libleptonica.dll	6629112	149/2752	f1f6527b21d23225509dca895cb217487b885ca60c52c5d1f915cbd9dc12e069	CP	ev_7393b0c69544a94ed1e534aff8c438fdb487a3e11a24a558807a93850da1d4c8	b7259552b2500e8b9fa5705315f62b13fdbdc1c2e97def681daf94289dbca2bb	CP	ev_87251cc6291c37e11383d220b99bc06652ac6c0653b71f8a102cb9b4f507883c
bin/libomp140.x86_64.dll	643160	128/756	ba430c8129358ac0e5b9499371795094a426f528ed13860c1a446f2731b422df	M3	ev_5322bedcd14b76f9900fe7ff355ce205706ab9ae3fa652170fe00a95e3100cc8	e461798c7f0bc68dda5f7b345ab0288b352b2ed13b5c40014e270a650941d716	M3	ev_17c1ba46753c8ddec6c88a87ddcf3c539540b70b34320e2839de4b60fe79aaea
bin/libstdc++-6.dll	2353656	168/6856	d7f22a9bb6b5e0cfacf56ebe98efafd88693d5c3a133494e799bed9ba6d33ee0	CP	ev_1ad903149057fae76965522b8485d3dab5e6f2471a8eb922744cbb7ac2d944ca	fd687ae4b46cbfd0a922cf346ec7aeadb00b1cc9823a7f2cde1eaa9c5da5f907	CP	ev_f67b50c95e9a944c9bf9a5e804859899c7ca2b2537ce81e3aa97a35f6f81f9ee
bin/libtesseract55.dll	3961864	356/2259	91e60213c9ddade1f88fbe01ffd637428d556dcd7482b980b6dfe898e50dbf98	CP	ev_d8077be5d3a01fe258673fc801de446419e309d0fb29b5ba90f9090602ae3e5d	2ec738aef4137559d092c023c9c2faa9f15d92a03b1a5c5e45b3f3766036bcca	CP	ev_898b65472337504455789438773158b1e617c9839c5f1df9df4965db54f2ae51
bin/libwinpthread-1.dll	69000	84/137	8655ec3e8164a0e5f30f86e73ce805d4fab049db6964cfb26b73a84580dcf067	CP	ev_5c4adc22c6f44bcbe5051ac6899c756b7b5ca07a22e958f5ef6a22f319fb8add	9eb452a18670f78d933f0690bcc3aadf2b147aab5d054f1132130a091dcbcc8b	CP	ev_af6d5559fbec13ccf70b85f7d19c85dd95c642b2fc78a170e787cfdfcba03b79
bin/management.dll	27656	34/68	d04ba13d1cf28902b4b2704c0100a3302221d26fc2119e3ce182ae96e38d12f0	CP	ev_ad99fce20e0cc254488a806ebda4f9be69585d4ac21009156d7768ef3cc446f8	8036a03a2d45b4b51e993af662faf297bb2dc18d71d6f1331abef89e7d1b1d1e	CP	ev_0ad6b0c2bf686918a3f51dbd3d2d7e78bb7eae3ad60ab45c4018419cf0598f69
bin/mlib_image.dll	520200	29/7	11e0328fe894cbe55f636b03a81ac6cb6321971f2f457c24038d438c862fb977	CP	ev_69dfb1a0d8794cbc388f2af8b1e5e12ee49dae5a2e514e1821fbb03f9a83e5cb	e812e8d2a66c693e45f8fcea43128fe60e02f0cd8a7d0a10ac63536b54316bd8	CP	ev_72777c907773949719655d4053fd5c15b9ce30516227db4102908a5fde5d27f6
bin/msvcp140.dll	565840	198/1515	24cf292f12a2a7115ce0ef2d664e787ce254f1e8a73c8e5588b8c3d94348c45a	M4	ev_30cdf484b8b1a0eaf0ebae9ba2fbe7a5172016accbcc64d7b7f273296b0a5120	867c4488ab5eed707d3daec9919b46b747f24ba478dd07f752361b9679311645	M4	ev_1530e832e7332de48ed3bfaede7e1b8d4b936ab805d2dabb96abf3061cd8e4e0
bin/msvcp140_1.dll	44136	34/7	d4bf53f005a4b4cd2eea46d4df79568a08c16c8a1efaae6a4886779c69598751	M4	ev_f5ddf5e3d6c599eac9012437ed39a38bdc510881ab63ca57e5180ec8df6d2952	b3dc358e8cc23ac4a5dd08603edbe35cafed2a4ddcc0431c80da11d483d3d814	M4	ev_a19bc1157bd6ac8c7ec1ee655356b250b090038b58d7c7e743c9e910adf321dd
bin/msvcp140_2.dll	288368	102/44	b053300e775b299605a70ab843732114d6dd4c67cb266b2b93e1cf2f9296e141	M4	ev_3064bcb2900ed77d3d8afe8d381a8bfde07737bec1299f5d20a8b915eef7ff75	528b273480854cf216f11542a5b0aeb52ba5395efc64c4870d6d40d6a028db0b	M4	ev_77728653d82fc1ae0eff3f2596a0443831ff654a2331676485077dbde8368297
bin/net.dll	59912	126/51	ee044e1b8bae2eb0a8c451d477a811faa1063815260447572c484f4adedcc7e6	CP	ev_e62558b45b605f8b0d97f22022c323db29c872b49a52eb5903b868583688d297	20816db03cde1ab2d863fd1490aaee87be5f8370322366e7ae2cc00d071fff8a	CP	ev_8f4caf967ffe8deda8d2f15e2c82917c2dfe681eff2d5b2a619f9fc64badb739
bin/nio.dll	79880	185/204	bf3854cdaed7c1af45e30990ec6ee3dba93bde1a2e7e209b0ae596247aad6a24	CP	ev_dc57b9e703af06d814a2092c1a74768ab917e15738f831a8b2ae2d08a6827fc9	e7f85ddc45cf17ebabeda1edb82498a8d63207e59c61f1da8a45cd572383694b	CP	ev_ed72152184db986a688fc6c7b980645c578e2695e89a9f309c2da248e8d06b4c
bin/nucleus_tray.dll	122888	113/20	b34130a7830428a3de4688059f38594cd970d7b5c0e30a067a69b6701ea05a19	CP	ev_2575452b42545c06024601b871bf1ee05e3b44ad299e43c72944d7b77d50fecb	d8a34a0d722446f858e5a762b5e06932a83718757ce7a957145a72fa45d55cdb	CP	ev_3c253b728357653af2b47979c4451333dab68ffc645974bff2fcb613bf8a2bbb
bin/nucleus_windows_theme.dll	13832	10/4	0ad36c274fc38a17a950db9bbc6cb6336a2dc9b44a554628bef473a839f9a3e4	CP	ev_9345d09c50d27111b3b767355b5c6bb504cf514864474fffb21859232de9e28f	95c74b22e23631b66851b3c88e8493148970f55eead9482ac49fed558381d4b9	CP	ev_97c5a4416b7e5062d1a58218d8e0945c827196c06c638150c0d5de1e1faf10a8
bin/nvdaControllerClient64.dll	273840	85/4	a0ffb1c5ede24c20dcd98b712ae41c1996eab1a98cacec682a6e66c4746f4375	M6	ev_613b5db16aee1c3aa8a17c9eb3c21d7606f1fd4e9b4054f365cfeca5e90dac17	67c7b14503a76f5a1ef89bb5e97de1937851255b836f7ec1d0b425a4daa76d4c	M6	ev_7db2cba6fb5d672127f107bd836f0d56bf56bc432abfd23037f5e61de1229582
bin/prefs.dll	23560	41/11	f8ae676c8fd2ef94e66a8933afd02573cd0b204c592f0267ed3c4203c33cfe2f	CP	ev_1d55ec98d2567eec90c9c26e9cec1af3a04516da15ea541061781e50d07e98a7	e7ca10aac99017c5bc6673d399ab3ada14e78336c334b5df177b506fef792dd7	CP	ev_96c681fce2b0120c7e272d82a7097ac108db728f4dc12b881d688e2f5b37ee22
bin/skiko-windows-x64.dll	13298696	235/1683	117924923ecda2a97c8fbdc99eefb2c61b83975bedc8d9e5ff0f11ca38f83ef5	CP	ev_a4e2f748f5962e2b6c443699cc613fd92be5eaa303802baf4d3fdde40b03a0a8	2e63125689543990bb7363510f7d7150f77714e90e381db819a473fab55f6e05	CP	ev_7eb5d0bc553f23ae13132b2fe9138a04b7f16f0a890db93c98b0fb575963d83c
bin/splashscreen.dll	211464	116/18	5ac17d558e959d9d7a380c3f8661d557b9c64764cccd954dfad500b84daabec3	CP	ev_48b1f5da0848b121d2e3ff104ff8b2161023bebe685633015c29ffcb8aebf0a4	875d7dc5863483f5faff680a5d4a8bcd0a99dde880bfeda2a41fdcb9459f3984	CP	ev_36135e17bceba8ce9a49af3f21fe8b610f03ccd29e218832d242383e8d0004f4
bin/sqlitejdbc.dll	1022984	127/63	b35d35402dfd6390e149e60638de0e1942e8e995d92002fd0d70098e40a8fe18	CP	ev_6d20e4c6518b631b5a70bf76df25e52e1de1bc03cc6dcc0e6aa77288b852abaf	892547c2c87f197fbb2861aacfb2fdceb3f287a492e4c127f3159024c5a73da4	CP	ev_701d3534c9c40dd227330661c949932ebefbe340eb4bcbd0bfa865e7bea38abd
bin/sspi_bridge.dll	43016	66/28	d2dee19d28822aa0d5d591ee134a02a616d831ae3f46c6047d0f4d241b8a6784	CP	ev_9d6adfacd03cb0a0a5cfe6abf7876992517e943d468a5e3d292a80a723eb1e08	32eb63744bbd54300aee537206a0ee34fee451dfb405cb81834818513ab23acf	CP	ev_306ac07c5e63596bf68ac7de5aa6646ed4ed48b6c3eb078c92b4d3729c5d0d52
bin/syslookup.dll	26632	40/1	483c8db3302ef1b6381bbd6cdb2498a4c985b3ca1a63071d1ab425af2470e110	CP	ev_352f5d2c7dae60df1d5304aa547e1575ff8350314fc3007f7b7f9a1b17589227	3cad4d1e61441c82e198f33f51a59a507f21c16de6dbb5bf3deee38cd2b1110f	CP	ev_985572e757b7050ed3657f35aa59d89ef87642285d913461fa149a9b32bc83ae
bin/ucrtbase.dll	1369680	143/2484	cfabb3119f3a89b763b00d89829e6c22096584e43da658759947fb015fd8ef3d	M5	ev_804812b3767c281f95b6a8460c9a9479b5fa49b9ded23c8fa5c40f724ff0b327	7d0d188fcd224b437e55f10455ab35e00fdaef05b2eb55144b8bc5735a2fe331	M5	ev_d0bd7f18d5ddaf7f34be36bb9a628cd17c61e3de64323c9009c92fca026c3d45
bin/vcomp140.dll	201376	90/113	917ea73fc1f46891e397d22db0d4ad13985ed73d730068d02120e0737a51cb90	M2	ev_46c216d056987e0dce3ba6bd9894d9c85e1e96fa47f1c3a1265e2ceed8fbeb9d	0c0a996043e94fb622161fc49f5e8fa3b9cf9e8100145c48728dc888fa9d2466	M2	ev_a7b428df27285b82d917edf38e6b7062c011f09ef8cb1eaf67ff883a0248268c
bin/vcruntime140.dll	132688	47/71	45bbdab66cd2f6c05f63738bc5cf3b3612bae37d71da6302120f66d8e2a9d0d3	M4	ev_20770b52ead5f10a1ee471775db12cbbaa5a5e8e294abcc0e4f30f910c6d9eb7	731777b385b2f58b5ddcc0e9d5a86ec0076509565e8fb94a92cc74dd3914631d	M4	ev_91438ba41b52165fdb6ebdce72d46f3ec7f82903d694eaf5a665439dfef677d3
bin/vcruntime140_1.dll	57936	41/3	056145fe58c9c194e9f768dcb6a3a27050cc84ab208a1701c0e7fc74e4441d18	M4	ev_3cfdfec310d49ce6ffe4a3721b8bc4a1425657a6a80c6097d089538654036acf	6e9a30297149252ef8a0b2b05d20d8e9fd95b47a26dca01cb1080e8ba2ec3f0b	M4	ev_2cc9ab0ce71e2ccc4adafdd55ab105b82bd5dbbaba81e2cd1b503fdb623f5ccb
bin/vcruntime140_threads.dll	46672	56/28	ce43c39b69f8d7bce6718279ef7f6ef56af89910c076948e1a69c2247c60a10d	M4	ev_ae6d3e7cbeac320fa9654dc98a010f5d37174fb1f499bb4e92b0a19b5c04bb09	12895d245fedb0f55329f7071a6d7e6022e7c056e98d98e66867672ee1aa158f	M4	ev_5c96ea63fdb90a6848bf3d6f1f348bc2d210205920cc48c3c707019e9514fd21
bin/verify.dll	53256	70/1	ed38465d3584f84e00d79f082132258bd562b6030c60af14de94372faf08fb9a	CP	ev_177d86050ea3d5b8f40a257a7f4357b964135775a16e586025948c91c27c719f	4cca439591e42cb3eacfbfbd38e0516c3e3cdb6c3cf1663bdc6822d7120ab0db	CP	ev_089ccc98b4090f3b8bc82f952af470a80a63fa223426f7a911bf406dbb55c629
bin/w2k_lsa_auth.dll	30216	47/4	2636ee9f785ec3b7a480c6336c3a22d0b9d7f173dacdcc25fb6baa5939a5b5b0	CP	ev_711537fe7525cb21f746ed242f445b0bc0cf63d53b6da2cda2073ae3219a69d6	658f4fb051a2ea92b18342d4a557ec8ee64d99d822d031dc49d416fd16a8d11b	CP	ev_31765a2d480f67ba607d4ad189242364386003c7b4795a0a5283e5faee5945a2
bin/webp-imageio.dll	925728	40/92	173301558f40e1f207d4cafda35c3adf1245efe90a913a7b5648ece19564cb04	CP	ev_fadbb19aaffa19f7c825e8857cf65301e99fe991e0b8e62ad16e2bfdeab95937	e13bf1db34cd2ee44043122d09cde6dc1eaae3aa292466671f645bc80acc41af	CP	ev_4110072a0ecc3f743d2786ee46a8a301bbff2f789b12feb796eea1bd8f4a0e6b
bin/windowsaccessbridge-64.dll	70664	61/97	201b9290f530ea951f0da3077966526f9cc3323bf6edb945287c3845e0ac9249	CP	ev_02efdb22e1a2d5529577cca3ce735e180b9e61747841185868876da9b9d78e98	59f74e1a2c9f1578579a297ed01dc3ee7f9b4aedcd8decbec7f17e4e9d760ade	CP	ev_f8d461bcfdd06db170c04ff0ebf23f88f19f2c9b4452c8f5265459761546071e
bin/zip.dll	80392	55/37	17c76df033c3f5cc993b55dc72ac8fe2f6fa4d772ab6317d69b6120497b6bdd7	CP	ev_adc0f64f935fa43db4b5bfb3b34218826f1078f861620f78ee158e9e70128258	809fb07135f28e9e137f88f431a21af09f0fe6ed102c0d50450b0470d4dade09	CP	ev_f1edf505d6349ae8af93f35dbe15763d2bd962acb76e7c427caf56c6ac607df7
updatecheck.exe	742920	182/0	d3ef59d1cec8295c5b98eb0e4889e630bb4c36be6693be8224aec4d68c866ec5	CP	ev_fe739ab6372818311ba9ef1fde2371cb908b4f775d2aa37e1e83579ded8282b2	080214118964acf675337933893da60401a8d0b15a7266c56b9edf0d80484479	CP	ev_cc1898dce9f1ab46232fc002f84673ecb41074fcf6e9a392b600dedbc95464c0
```

Nested in all three: `app/tesseract-5.5.1-1.5.12-windows-x86_64.jar!/org/bytedeco/tesseract/windows-x86_64/tesseract.exe`, 75,776 bytes, 130 imports, 0 exports, signer code U, SHA-256 `5b5df905ee7d4c9197a4c6b4731aa2717d450b10f6d213743c40dbb6dfcaa148`, REA resource ID `ev_986260057ee8790a74609ce4ccf0e9e0565d1050f11fd014c2a78b3aa1e0e790`.

The other archive-nested native hits are these five libraries. The enclosing JAR hashes are retained in W1 appendix 5 and `evidence/nested-native-and-models.tsv`.

```tsv
jna-5.19.1.jar	com/sun/jna/aix-ppc/libjnidispatch.a	613721	f33d3b4c2ca35fac8befc502b408e5b5851f8850c397d59f0094459fe455d0c1
jna-5.19.1.jar	com/sun/jna/aix-ppc64/libjnidispatch.a	657335	be8a1c6a282c637cf0ce217c331ee82a3643c59ef166fdbaabf1f27c3d7fd0dc
leptonica-1.85.0-1.5.12-windows-x86_64.jar	org/bytedeco/leptonica/windows-x86_64/lib/libleptonica.dll.a	1818102	e1b78631f4835b62fbb7905c0ec3d37c528c6620efbf2e1ca372bf0bb45d40dd
leptonica-1.85.0-1.5.12-windows-x86_64.jar	org/bytedeco/leptonica/windows-x86_64/lib/libopenjp2.a	511832	a1461c64a8c39a497a3cdf11ef95a63a4884984967c099f4c3a51587d507813a
leptonica-1.85.0-1.5.12-windows-x86_64.jar	org/bytedeco/leptonica/windows-x86_64/lib/libsharpyuv.a	50254	7a2eba2a0ae4f4cbd514c694c13bd20866fa17304507fbea1b64840a2e5bf41a
```

### All other REA Evidence IDs

Targets below are relative to W1. The archive IDs with occurrence and node counts are inventory substeps of their corresponding outer IDs. The original TSV has 217 probe rows, including the 197 resource probes above.

```tsv
command	target	evidence_id	response
inspect-artifact	assets/crosspaste-2.3.2-2845-windows-amd64.zip	ev_1655cfc55a9a8bbd7e22da86ea71c440f766e48e0afa06a684708b81fbcf701c	rea/asset-crosspaste-2.3.2-2845-windows-amd64.zip.json
inspect-artifact	assets/crosspaste-2.3.2-2845.x64.msix	ev_e842618995f9cc4f83a0efa8efd3e1a52df3cfacf9cc69d6d209c107baffb5de	rea/asset-crosspaste-2.3.2-2845.x64.msix.json
inspect-artifact	assets/crosspaste-2.3.2-store.x64.msix	ev_92819057510005b2164f83cdab3191a697128b58d10633af8f449527e4f308fc	rea/asset-crosspaste-2.3.2-store.x64.msix.json
inspect-artifact	assets/crosspaste.exe	ev_b43947b6c05103dc2d9af390981385b9d0ba9afc1e47b82b08ebf763058ac4c7	rea/asset-crosspaste.exe.json
inspect-artifact	work/portable/app/app-desktop-2.3.2.jar	ev_176814817fbc0aa2f998d37d2a2091c54b650d28a0d525ae65286cfe84c0adb9	rea/jar-app-desktop-2.3.2.jar.json
inspect-artifact	work/portable/app/core-desktop-2.3.2.jar	ev_2e8248c9c081e068d19b47e62c49f95b76074c59325b7c5765fbfb32c437dae6	rea/jar-core-desktop-2.3.2.jar.json
inspect-artifact	work/portable/app/shared-desktop-2.3.2.jar	ev_3c8ed2667b23a696a82bec8f9290eb521fe723aec85123614e96c4cbaeef0672	rea/jar-shared-desktop-2.3.2.jar.json
inspect	assets/crosspaste.exe	ev_2f04b6c3a4aaeaf7a0c9a1f7550a1eb20fac4a9363a6c4216a68fc4e01432c43	rea/launcher-inspect-ghidra.json
inspect-managed-artifact	assets/crosspaste.exe	ev_af18bc4544a3594a62910fc556c0781a482a4641aec0af4f3efd4a4efbdaf1fd	rea/launcher-managed.json
extract-artifact	assets/crosspaste-2.3.2-2845-windows-amd64.zip	ev_da0b5d42d50fc5e71540be1b547604470d422603e3dad993eb3d565ae275e942	rea/portable-extract.json

inventory_target	substep_evidence_id	occurrences/nodes/contradictions
crosspaste-2.3.2-2845-windows-amd64.zip	ev_8782172947735fcbe72ea6667d7deb270ebd68818c4b8e2f72e8372330fe7fd5	505/416/0
crosspaste-2.3.2-2845.x64.msix	ev_1ed2b0a0320153fd0da431bcd65d047f7a0b1dd7d949f1109a2db4109d854120	490/408/0
crosspaste-2.3.2-store.x64.msix	ev_de7aebb59e643ee9b15886791976d1940757798300bef042f2e0cc4768c84e3f	490/408/0
crosspaste.exe	ev_84c70fe61c3f954ff0eedb4538c89915f490d5611cb5fd139cd743d9cd2882ad	1/1/0
app-desktop-2.3.2.jar	ev_95633b04d7aa186cb7824e640b24c7244591bb50f67c3cdb7006f7cefff99d2c	3273/3271/0
core-desktop-2.3.2.jar	ev_ddcb027bf10fc394e64eec5a100262a5c72c5009a7a370626feed9281af701d5	297/297/0
shared-desktop-2.3.2.jar	ev_21d3813102b0ef6dda60498270c8ef6f655040b03ff05a9a7e185fdb3e40beae	403/403/0
```

Independent archive cross-checks matched 470/470 portable and 489/489 per MSIX with zero discrepancies. W1 checked 157 local links.

## Exact package diff by path

The 98 PE rows above include all 97 three-way PE matches with a changed Store digest and the MSIX-only changed `updatecheck.exe`. In addition to the PE rows, these are the non-PE package-only entries and the remaining Store changes. A dash indicates absence. The `legal` aliases follow separately.

```tsv
normalized_path	direct_sha256	store_sha256_if_different
[Content_Types].xml	53de321c211d0ca77b30fc6c7c60a42bc31bad21446d0655d0520254591946d0	=
AppxBlockMap.xml	75eb20b071a85b5548d27703d830ccb99545a2662f1a6c61cc2a26d40e6b3547	3ceb6aacc6b4c4044bf467b07cdbd77db59e88c025dd566b5ff71bdf00fb5c44
AppxManifest.xml	8ea36213d0f2f6cd7f33b8dbbd1d71d81b991cfbebe3f880d89a79f2563d8ce9	901e09dbf1a7147627e1372712842acb3f88f4f175128e485f3938a356ff39be
AppxSignature.p7x	30d21589f758115e4da1d5c1ebc6fd73f723d35bb600c5e988733b00b40bbf91	2f79aaf9e932cc23e8693134f0f03895df9d842a4b5416fef3cea3fa6c0b6911
ConveyorMsixResources/Square150x150Logo.targetsize-128.png	cb84a1fa208b78bad64e2b935926d61838bdfe6d96f1ae1f7c5f14c44a2537fe	=
ConveyorMsixResources/Square150x150Logo.targetsize-128_altform-lightunplated.png	cb84a1fa208b78bad64e2b935926d61838bdfe6d96f1ae1f7c5f14c44a2537fe	=
ConveyorMsixResources/Square150x150Logo.targetsize-128_altform-unplated.png	cb84a1fa208b78bad64e2b935926d61838bdfe6d96f1ae1f7c5f14c44a2537fe	=
ConveyorMsixResources/Square150x150Logo.targetsize-256.png	11bf4c3196806cbae60dec8cd4a89ff624e07fe47eac14839f2c207d7a15469d	=
ConveyorMsixResources/Square150x150Logo.targetsize-256_altform-lightunplated.png	11bf4c3196806cbae60dec8cd4a89ff624e07fe47eac14839f2c207d7a15469d	=
ConveyorMsixResources/Square150x150Logo.targetsize-256_altform-unplated.png	11bf4c3196806cbae60dec8cd4a89ff624e07fe47eac14839f2c207d7a15469d	=
ConveyorMsixResources/Square44x44Logo.targetsize-32.png	02ca50c60197dbdefdc4c936758290af1e2106e14b9fd6b16548155d81fa0c02	=
ConveyorMsixResources/Square44x44Logo.targetsize-32_altform-lightunplated.png	02ca50c60197dbdefdc4c936758290af1e2106e14b9fd6b16548155d81fa0c02	=
ConveyorMsixResources/Square44x44Logo.targetsize-32_altform-unplated.png	02ca50c60197dbdefdc4c936758290af1e2106e14b9fd6b16548155d81fa0c02	=
ConveyorMsixResources/Square44x44Logo.targetsize-64.png	b7164677b6a047ac54d244a497144596f9c8b39794fc0495921306fcafcf6c28	=
ConveyorMsixResources/Square44x44Logo.targetsize-64_altform-lightunplated.png	b7164677b6a047ac54d244a497144596f9c8b39794fc0495921306fcafcf6c28	=
ConveyorMsixResources/Square44x44Logo.targetsize-64_altform-unplated.png	b7164677b6a047ac54d244a497144596f9c8b39794fc0495921306fcafcf6c28	=
ConveyorMsixResources/StoreLogo.png	11bf4c3196806cbae60dec8cd4a89ff624e07fe47eac14839f2c207d7a15469d	=
resources.pri	100c06966d8f068a68cc6edbbf791aa50d529b652f74389d3f7f5a036f5ea2ba	=
```

The portable-only `legal/<module>/README.JAVASE` and MSIX-only `legal/<module>/README.javase` are byte-identical for each of these 20 modules. Their SHA-256 values are in the full diff. `java.base`, `java.compiler`, `java.datatransfer`, `java.desktop`, `java.logging`, `java.management`, `java.naming`, `java.prefs`, `java.security.jgss`, `java.security.sasl`, `java.sql.rowset`, `java.sql`, `java.transaction.xa`, `java.xml`, `jdk.accessibility`, `jdk.crypto.ec`, `jdk.net`, `jdk.security.auth`, `jdk.unsupported`, `jdk.zipfs`.

The remaining 353 exact normalized paths are identical in all three packages. The unabridged `evidence/package-file-sha256-diff.tsv` (W1 appendix 4, lines 4065–4581) has one row per union path. Filter `portable_vs_store == identical` for all 353 unchanged paths and their exact byte counts and digests. In the raw-name columns MSIX preserves `bin/libstdc%2b%2b-6.dll`. The comparison ledger decodes to `bin/libstdc++-6.dll` once. `evidence/package-file-sha256-differences-only.tsv` is the corresponding changed-path projection.

## Windows symbol evidence

Join symbols to the inventory by PE SHA-256. Complete normal, delay, ordinal and forwarded records are `evidence/pe-all-imports.tsv` and `evidence/pe-all-exports.tsv`.

Named import hits for clipboard, hooks, tray, protected data, address discovery and the JVM entry point. Where a PE appears under two digests, the pair identity is recorded above.

```tsv
AddClipboardFormatListener	awt.dll@USER32.dll/delay
CallNextHookEx	JNativeHook.dll@USER32.dll/normal awt.dll@USER32.dll/delay
CloseClipboard	awt.dll@USER32.dll/delay
EmptyClipboard	awt.dll@USER32.dll/delay
GetAdaptersAddresses	net.dll@IPHLPAPI.DLL/delay
GetClipboardData	awt.dll@USER32.dll/delay
GetClipboardFormatNameW	awt.dll@USER32.dll/delay
GetClipboardOwner	awt.dll@USER32.dll/delay
GetOpenClipboardWindow	awt.dll@USER32.dll/delay
GetUpdatedClipboardFormats	awt.dll@USER32.dll/delay
IsClipboardFormatAvailable	awt.dll@USER32.dll/delay
JNI_CreateJavaVM	CrossPaste.exe@jvm.dll/normal
OpenClipboard	awt.dll@USER32.dll/delay
RegisterClipboardFormatW	awt.dll@USER32.dll/delay
RemoveClipboardFormatListener	awt.dll@USER32.dll/delay
SendInput	JNativeHook.dll@USER32.dll/normal awt.dll@USER32.dll/delay
SetClipboardData	awt.dll@USER32.dll/delay
SetWindowsHookExA	JNativeHook.dll@USER32.dll/normal
SetWindowsHookExW	awt.dll@USER32.dll/delay
Shell_NotifyIconGetRect	nucleus_tray.dll@SHELL32.dll/normal
Shell_NotifyIconW	awt.dll@SHELL32.dll/delay nucleus_tray.dll@SHELL32.dll/normal
UnhookWindowsHookEx	JNativeHook.dll@USER32.dll/normal awt.dll@USER32.dll/delay
```

Named JNI export counts by image, shown as `Java_ / JNI_OnLoad / JNI_OnUnload`. W1's JNI declaration crosswalk preserves JNI short/long linkage, exact method descriptors and all matching image, ordinal and exported name tuples. W1 records 125 JAR native declarations without an exact name linkage.

```tsv
CrossPaste.exe	1/0/0
JNativeHook.dll	10/1/1
awt.dll	603/1/0
extnet.dll	9/0/0
fontmanager.dll	39/0/0
j2gss.dll	29/1/1
jaas.dll	2/0/0
java.dll	246/1/0
javaaccessbridge.dll	30/0/0
javajpeg.dll	21/1/0
jimage.dll	1/0/0
jnidispatch.dll	69/1/1
jnijavacpp.dll	322/1/1
jnileptonica.dll	6257/1/1
jnitesseract.dll	803/1/1
jsound.dll	50/0/0
lcms.dll	6/1/0
management.dll	67/1/0
net.dll	35/1/0
nio.dll	203/1/0
nucleus_tray.dll	19/1/0
nucleus_windows_theme.dll	3/1/0
prefs.dll	11/0/0
skiko-windows-x64.dll	1021/1/1
splashscreen.dll	9/1/0
sqlitejdbc.dll	61/1/1
w2k_lsa_auth.dll	2/1/1
webp-imageio.dll	92/0/0
zip.dll	27/0/0
```

## First-party JAR parity and member checks

| JAR | Bytes | Files | Directory entries | Major 65 classes | SHA-256 |
| --- | --- | --- | --- | --- | --- |
| app-desktop-2.3.2.jar | 9609315 | 3183 | 89 | 3126 | 181d2f60f165592e82ce5168ab46066e3c4c5b7d648252116c8e36b7691aa90f |
| core-desktop-2.3.2.jar | 598313 | 272 | 24 | 270 | 3568a99de550aef414a0b23a44c0d193a26823466122b1075d9e7d710c4c92b4 |
| shared-desktop-2.3.2.jar | 794560 | 382 | 20 | 380 | a3c39e0312fad4689fdb4f71250a59d988a116cd21830836404493436b4d640f |

The 3,776 classes are among 3,837 regular members and 133 explicit directory entries. Each JAR passed a full member CRC check. The audit found zero duplicate or unsafe member paths, zero mixed class major versions, zero `META-INF` signature members and zero members with native binary suffixes. Each of the four extra public archives was acquired independently, verified against GitHub API size/SHA-256 and `checksum.txt`, and contained each first-party JAR exactly once. All twelve cross-platform JAR hashes matched the Windows baseline. These parity checks cover the specified portable artifacts and three JARs.

| Additional asset | GitHub asset ID | Archive SHA-256 | Directory containing all three JARs |
| --- | --- | --- | --- |
| crosspaste-2.3.2-2845-linux-aarch64.tar.gz | 835155714 | d6952efcf7998e9e49386dab9fad782a54e6d9aa1ee4f519a8cdca70cbafb1f0 | crosspaste-2.3.2/lib/app |
| crosspaste-2.3.2-2845-linux-amd64.tar.gz | 835156855 | 23f6593f169ce0cd55a83c7fa97d2b78540ec141b987663fc7a8f7af46fb842c | crosspaste-2.3.2/lib/app |
| crosspaste-2.3.2-2845-mac-aarch64.zip | 835158094 | ad79aee2a1d828fce598a9dc0910c9a85a0bca44d470778ec70a263103901099 | CrossPaste.app/Contents/Resources |
| crosspaste-2.3.2-2845-mac-amd64.zip | 835159382 | 44fa6cc8fdd43898dac9905083c4277ace2644177ecb89acad0454bed7870d06 | CrossPaste.app/Contents/Resources |

## W1 evidence archive and line anchors

Full record-level evidence is in the SHA-256-pinned W1 archive. Line numbers are one-based.

| Appendix | Report lines | Files under `evidence/` |
| --- | --- | --- |
| 1 / 7 | 148–277 / 200818+ | release-api.json, asset-verification.tsv, windows-tool-versions.txt and tool hashes |
| 2 | 278–2184 | install-powershell-ast.json, appinstaller-elements.json, crosspaste-crt.{certutil,openssl}.txt, crosspaste-crt-dotnet.json, {direct,store}-AppxManifest.xml, direct-vs-store-manifest.diff, msix-pkcx-signedcms.json, msix-pkcx-zip-digest-comparison.json, {direct,store}-AppxSignature.p7b |
| 3 | 2185–2556 | rea-evidence-index.tsv, rea-substep-index.json, rea-archive-crosscheck.json, rea/*.json and rea/pe/<sha256>.json |
| 4 | 2557–4851 | {portable,direct,store}-inventory.tsv, package-file-sha256-{diff,differences-only}.tsv, store-direct-pe-byte-comparison.{tsv,json} |
| 4 | 4852–13327 | {direct,store}-blockmap-verification.json (8,460 blocks) |
| 5 | 13328–25799 | {app,core,shared}-desktop-2.3.2.jar-all-entries.tsv, product-jvm-class-source-map.tsv, jar-overview.json |
| 5 | 25800–54733 | product-jvm-os-symbol-references.tsv, nested-native-and-models.tsv, nested-native-service-config.tsv, jbr-jimage-full.txt, javap-selected-classes.txt, all-jar-class-native-audit.tsv, all-jar-native-method-declarations.tsv, native-loader-resource-contents.json |
| 6 | 54734–196962 | pe-index.json, authenticode.json, pe-all-{imports,exports,resources}.tsv, pe/<sha256>.json |
| 6 | 196963–200817 | pe/<sha256>-manifest-*.xml, pe/<sha256>-{strings,urls,string-indicators}.tsv |
