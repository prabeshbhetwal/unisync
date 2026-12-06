# CrossPaste Desktop — Deep Dive 1: Architecture, DI, Lifecycle, Storage, Tasks, UI & Settings

| Field | Value |
|---|---|
| Repository | `crosspaste-desktop` (GitHub `CrossPaste/crosspaste-desktop`), AGPL-3.0-or-later (`conveyor.conf:8`) |
| Commit | `56488e62e5b1b33fbaa9e7e99bfefe54d560a4b1` (grafted HEAD, msg ":memo: sync 2.3.2.2845 changelog entries and Glama Dockerfile defaults (#5378)") |
| Release | `2.3.2` (`app/src/desktopMain/resources/crosspaste-version.properties:1` → `version=2.3.2`; revision `2845` is injected by CI via `REVISION` env, `build.conveyor.conf:19`) |
| Local path | `.rea-cache/repos/crosspaste-desktop` (all paths below are relative to this root) |
| Method | Static source reading only (no build/run). Every claim cites file + line where it was read. "Not found" means a repo-wide `grep` returned nothing. |

### Path legend (used throughout)

| Prefix | Expands to |
|---|---|
| `app:dm/` | `app/src/desktopMain/kotlin/com/crosspaste/` |
| `app:cm/` | `app/src/commonMain/kotlin/com/crosspaste/` |
| `app:res/` | `app/src/desktopMain/resources/` |
| `shared:cm/` | `shared/src/commonMain/kotlin/com/crosspaste/` |
| `shared:dm/` | `shared/src/desktopMain/kotlin/com/crosspaste/` |
| `core:cm/` | `core/src/commonMain/kotlin/com/crosspaste/` |
| `sq/` | `shared/src/commonMain/sqldelight/com/crosspaste/db/` |

---

## 0. Executive summary (key findings)

1. **Stack**: Kotlin 2.4.21 Multiplatform + Compose Multiplatform 1.13.0 (Material3 1.13.0) on **JetBrains Runtime 25.0.4.1 (b635.79)**, Koin 4.2.2, SQLDelight 2.4.1 (SQLite 3.25 dialect) over **sqlite-jdbc + HikariCP 7.1.0**, Ktor 3.6.2 (CIO server/client + OkHttp client), Okio 3.18.2, kotlinx-coroutines 1.11.0, packaged with **Hydraulic Conveyor 2.0** (not jpackage for releases). Gradle 9.9.3.
2. **7 Gradle modules** but only 3 are in the shipped JVM app: `:app → :shared → :core`. `:shared-ui` is an **empty placeholder** (one constant, nothing depends on it). `:cli` is a **standalone Kotlin/Native** binary that does **not** depend on `:core`/`:shared` (talks to the app over a Unix-domain socket HTTP API). `:web` is a React/Vite Chrome MV3 extension consuming `:core`'s **JS** target. `:e2e` is a JVM test harness depending on `:app`.
3. **Single process, single instance**: file lock on `<pasteUserPath>/app.lock` via `FileChannel.tryLock()` (`app:dm/app/DesktopAppLaunch.kt:44-73`). First launch = lock file absent. GUI second instance exits 0 silently; headless second instance exits 1.
4. **Koin DI**: 9 modules (`appModule, extensionModule, sqlDelightModule, networkModule, securityModule, pasteTypePluginModule, pasteComponentModule, uiModule|headlessUiModule, viewModelModule|headlessViewModelModule`) started via `GlobalContext.startKoin` (`app:dm/DesktopModule.kt:176-206`). All bindings are lazy `single {}`; **no `createdAtStart`**. Startup order is imposed imperatively in `CrossPaste.startApplication()` (`app:dm/CrossPaste.kt:161-306`) and shutdown in `shutdownAllServices()` (5 s timeout, parallel `supervisorScope`, then DB close last; `CrossPaste.kt:356-499`).
5. **Database**: one SQLite file `crosspaste.db` in `<storage>/data/`. **10 tables + 1 FTS5 virtual table**, 3 triggers, 9 indexes, 7 migrations (schema version **8**). **No SQLCipher / no DB encryption anywhere** (repo-wide grep). Pragmas: `journal_mode=WAL`, `synchronous=NORMAL`, `busy_timeout=10000`, `transaction_mode=IMMEDIATE`, pool max 10 / min idle 2 (`app:dm/db/DesktopDriverFactory.kt:25-48`). `foreign_keys` is **off** (FKs declared but never enforced — acknowledged in `sq/TagDatabase.sq:57-58` and `sq/migrations/4.sqm`).
6. **"SecureDatabase" is not encrypted**: table `CryptPublicKey(appInstanceId, serialized BLOB)` stores *peers'* public keys in plaintext. The device's own ECDSA+ECDH P-256 key pair lives in `<pasteUserPath>/encrypt/secure.data`, protected by **macOS Keychain-held AES-256/CBC key**, **Windows DPAPI**, or **Linux plain file chmod 600** (`app:dm/secure/*SecureStoreFactory.kt`).
7. **Content hashing**: **MurmurHash3 x64-128, seed `13043025`**, hex-encoded 32 chars (`core:cm/utils/CodecsUtils.kt:8-31`; streaming file variant `shared:cm/utils/FileUtils.kt:197-214`). SHA-256 used only for module/update downloads. Text/HTML/RTF/URL/color payloads are stored **inline as JSON in SQLite**; images & files are stored on disk at `<storage>/{images|files}/<appInstanceId>/<yyyy-MM-dd>/<pasteId>/<name>`; large files (> `maxBackupFileSize`, default 32 MB) are **referenced in place** (`basePath`), not copied.
8. **Dedup**: (a) non-file items: same `hash+pasteType`, LOADED, untagged, created in the **last 24 h** → older rows are mark-deleted; (b) local non-ref images: **keep-first** within a **±5 s** window (Snipping-Tool double-write fix). Files/images that are *not* ref-copies are never hash-deduped (resource-lifecycle guard #2693).
9. **Eviction**: `CleanScheduler` every **5 min** submits `CLEAN_PASTE_TASK` + `CLEAN_TASK_TASK`. Time-based expiry applies **only to IMAGE and FILE types** (default 7 days each, `CleanTime.entries[6] = ONE_WEEK`). Size-based: if **untagged** total > `maxStorage` (2048 MB) delete oldest untagged rows totalling `cleanupPercentage` (20 %). **Tagged items are never auto-deleted; text/URL/HTML/RTF/color never time-expire.** No count-based limit exists.
10. **Task queue**: persisted in `PasteTaskEntity` (JSON `extraInfo`, polymorphic by `@SerialName`), executed by an in-memory `Channel<Long>(UNLIMITED)` + `Semaphore(10)` on `Dispatchers.Default`. **No priority, no backoff, no startup replay** — PREPARING/EXECUTING rows from a previous run are never resumed *and never purged* (cleanup only deletes SUCCESS>12 h and FAILURE>3 d). 9 executors. No OCR or thumbnail task types (both are on-demand).
11. **UI**: 5 windows (Main, Search, PastePanelButton, PastePanel, Bubble) + tray + mac menu. The search ("pasteboard") window is a **full-width strip docked to the bottom of the display that last received a mouse press** (not caret-anchored), height 332 dp (250–420). Floating panel uses a **non-activating NSPanel / WS_EX_NOACTIVATE / override-redirect X window**. Search = ICU word-break tokenization → FTS5 prefix AND query, 500 ms debounce, 50-row pages.
12. **Settings**: 62 fields in `DesktopAppConfig` (`app:dm/config/DesktopAppConfig.kt:10-94`), persisted as JSON `<pasteUserPath>/appConfig.json` with atomic temp-file+move writes and `.corrupt` quarantine. Full table in §6.6.
13. **Telemetry / licensing / monetization**: **No analytics, no crash reporter, no license check, no Pro gating, no paywall** in desktop code. `RatingPromptManager` desktop impl is a no-op; `PairingV3TelemetryObserver` defaults to `NOOP` and is never bound. Outbound internet calls that *do* exist: update check every 2 h (`oss.crosspaste.com/site/metadata.properties`, fallback `crosspaste.com/api/desktop.json`), `crosspaste.com/api/meta.json` on UI init, favicon fetch (`https://<host>/favicon.ico`, fallback **Google `t1.gstatic.com/faviconV2`**) and Open Graph page fetch for copied URLs (gated by `enableUrlPreview`, default **on**), Tesseract traineddata download from GitHub (on demand), opt-in bundled translate plugin (`translate.googleapis.com`), Conveyor launcher update checks.
14. **Bugs/risks found**: (a) `toggle_encrypt` shortcut writes config key `"isEncryptSync"` which `DesktopAppConfig.copy()` ignores → the shortcut is a **no-op** (`app:dm/listener/DesktopShortKeysAction.kt:258-261`); (b) orphaned PREPARING/EXECUTING task rows accumulate forever; (c) `DELAYED_DELETE_PASTE_TASK` is marked SUCCESS immediately and the real delete lives in an in-memory `delay` → lost on quit, leaving a tombstoned row + files (no sweeper for `pasteState=-1` rows exists); (d) `SimpleConfigFactory` is bound but never used.

---

## 1. Repository & Multi-Module Architecture

### 1.1 Top-level layout

```
crosspaste-desktop/
├── app/            # :app  — JVM desktop app (Compose Desktop) — the shipped product
│   ├── build.gradle.kts, jbr.yaml, openssl.yaml, dylib-mini-sys.properties
│   ├── script/     mac_start.sh, linux_start.sh, win_start.bat   (restart helpers)
│   ├── src/commonMain (shared w/ mobile), desktopMain (JVM), desktopTest, compose-desktop.pro
│   ├── src/desktopMain/swift/MacosApi.swift (1026 lines → libMacosApi.dylib)
│   └── third-party/licenses/openssl/LICENSE.txt
├── cli/            # :cli  — Kotlin/Native CLI (macosArm64/X64, linuxX64/Arm64, mingwX64)
├── core/           # :core — pure KMP logic (JVM "desktop", JS IR, Native "nativeApp")
├── shared/         # :shared — DB (SQLDelight), config, paths, persistence (JVM + Native)
├── shared-ui/      # :shared-ui — placeholder (1 file)
├── web/            # :web  — Chrome MV3 extension (React 19 + Vite 6 + Tailwind 4) via npm
├── e2e/            # :e2e  — JVM e2e harness (clikt CLI, headless peer, scenarios)
├── doc/{en,zh,plugins}, glama/ (MCP registry Dockerfile), scripts/, smoke-test.{sh,ps1}
├── conveyor.conf, build.conveyor.conf, cli.conveyor.conf, extract-native-libraries.conf
├── compose-stability.conf, gradle/libs.versions.toml, gradle.properties, settings.gradle.kts
└── CHANGELOG.md (193 KB, 112 version headers), CLAUDE.md, README.*.md (11 languages)
```

Source file counts (non-test `.kt`): `app` 1068 total incl. tests; `core` 122; `shared` 94; `cli` 82; `e2e` 16; `shared-ui` 1 (from `find … -name "*.kt" | wc -l`).

### 1.2 `settings.gradle.kts`

- `rootProject.name = "crosspaste-desktop"`, `enableFeaturePreview("TYPESAFE_PROJECT_ACCESSORS")`.
- Plugin repos: google, gradlePluginPortal, mavenCentral, `maven.pkg.jetbrains.space/public/p/compose/dev`, `packages.jetbrains.team/maven/p/ij/intellij-dependencies`.
- Dependency repos add: `jitpack.io`, `jogamp.org/deployment/maven`.
- Plugin `org.gradle.toolchains.foojay-resolver-convention` 1.0.0.
- `include(":app", ":cli", ":core", ":e2e", ":shared", ":shared-ui", ":web")` (lines 29-35).

### 1.3 Root `build.gradle.kts`

Declares (apply false) atomicfu, compose-compiler, jetbrainsCompose, kotlinMultiplatform, kotlinSerialization, sqlDelight; `allprojects { configurations.configureEach { resolutionStrategy.componentSelection.all { if (candidate.version.contains("dev", ignoreCase=true)) reject("Skip dev builds") } } }`.

### 1.4 `gradle.properties`

`kotlin.code.style=official`; `org.gradle.jvmargs=-Xmx2048M -Dfile.encoding=UTF-8 -Dkotlin.daemon.jvm.options="-Xmx2048M"`; `development=true`; `kotlin.mpp.stability.nowarn=true`; `kotlin.native.ignoreDisabledTargets=true`; `kotlin.mpp.enableCInteropCommonization.nowarn=true`; commented HTTPS proxy settings. Gradle wrapper: `gradle-9.9.3-bin.zip`.

### 1.5 Module dependency graph

```mermaid
flowchart LR
  app[":app (JVM desktop)"] -->|implementation| shared[":shared (JVM+Native)"]
  shared -->|api| core[":core (JVM+JS+Native)"]
  sharedui[":shared-ui (placeholder)"] -->|implementation| shared
  e2e[":e2e (JVM)"] --> app
  e2e --> shared
  e2e --> core
  web[":web (npm/Vite)"] -.->|"npmBuild dependsOn :core:jsBrowserProductionLibraryDistribution; package.json file:../core/build/dist/js/productionLibrary"| core
  cli[":cli (Kotlin/Native)"] -.->|"no project deps; HTTP over UDS at runtime"| app
```

Evidence: `grep -n "project(" */build.gradle.kts` → `app:74 :shared`, `e2e:33-35 :app :shared :core`, `shared-ui:41 :shared`, `shared:97 api(:core)`. `web/build.gradle.kts:210` npmBuild deps. `cli/build.gradle.kts:142-155` only external libs.

### 1.6 Per-module details

#### `:core` (`core/build.gradle.kts`)
- Plugins: atomicfu (`transformJvm=false`), kotlinMultiplatform, kotlinSerialization, ktlint.
- Targets: `jvm("desktop")`; `js(IR) { browser(); useEsModules(); binaries.library(); generateTypeScriptDefinitions() }`; one native target named **`nativeApp`** chosen from `-Pcli.target` (macosArm64/macosX64/linuxArm64/linuxX64/mingwX64) or host OS (lines 47-71).
- commonMain deps: atomicfu, cryptography-core, coroutines-core, datetime, serialization-json, kotlin-logging.
- desktopMain: `cryptography-provider-jdk`, **JNA** (OpenSSL libcrypto binding for constant-time P-256 in SPAKE2, "ADR D7").
- jsMain: `cryptography-provider-webcrypto`, npm `@noble/curves 1.9.7`.
- nativeAppTest: `cryptography-provider-openssl3-prebuilt`.
- Source sets present: `commonMain, commonTest, desktopMain, desktopTest, jsMain, jsTest, nativeAppMain`.
- Content: data model (`PasteData`, `PasteItem` sealed interface + 7 item types, `PasteType`, `PasteState`, `PasteTag`, `PasteCollection`), DTOs for sync/pairing, pairing-v3 crypto (SPAKE2-P256, transcript, key schedule), `MurmurHash3`, `CodecsUtils`, `CryptographyUtils`, `SecureKeyPair*`, `jsMain/web/CrossPasteApi.kt` (JS façade for the extension).

#### `:shared` (`shared/build.gradle.kts`)
- Plugins: kotlinMultiplatform, kotlinSerialization, ktlint, **sqlDelight** — `sqldelight { databases { create("Database") { packageName = "com.crosspaste"; dialect("app.cash.sqldelight:sqlite-3-25-dialect:2.4.1") } } }` (lines 27-34).
- Targets: `jvm("desktop")` + `nativeApp` (same selection logic). Linux native link opts `-L/usr/lib -L/usr/lib/x86_64-linux-gnu -L/usr/lib/aarch64-linux-gnu --allow-shlib-undefined` (lines 83-93).
- commonMain: `api(:core)`, cryptography-core, coroutines, datetime, serialization-json, **kotlinx-uuid**, kotlin-logging, **ksoup**, ktor-io, **okio**, `api(sqldelight-coroutines-extensions)`.
- desktopMain: cryptography-provider-jdk, **sqlite-driver** (JDBC). nativeAppMain: **sqlite native-driver**.
- Source sets: `commonMain, commonTest, desktopMain, nativeAppMain, nativeMain`.
- Content: all `.sq` files, DAOs, `DriverFactory`, `NativeDriverFactory`, config interfaces (`AppConfig`, `ConfigManager`, `AppMetadataRepository`, `LargeFileDestination`), path providers (`UserDataPathProvider`, `StoredPath` expect/actual), persistence (`OneFilePersist`, `FilesIndex`, `FileTransferResourceLimits`), task model, `FileUtils`, `HtmlUtils`, `RtfUtils`.
- Note: the `nativeApp` target of `:core`/`:shared` (incl. `NativeDriverFactory`) is **not consumed by `:cli`** (which has no project deps); it appears to exist for mobile/iOS parity and native tests.

#### `:shared-ui` (`shared-ui/build.gradle.kts`)
- compose-compiler + jetbrainsCompose; `jvm("desktop")`; deps: `:shared`, compose foundation/material3/runtime/ui, coroutines, serialization. Stability config from root.
- Only file: `shared-ui/src/commonMain/kotlin/com/crosspaste/ui/SharedUiModule.kt` → `object SharedUiModule { const val MODULE_NAME = "shared-ui" }`. **Nothing depends on it.**

#### `:app` (`app/build.gradle.kts`, 984 lines)
- Plugins: atomicfu, compose-compiler, (hot-reload commented: "compose plugin 1.10.0 is not compatible"), **conveyor**, **download** (de.undercouch), jetbrainsCompose, kotlinMultiplatform, kotlinSerialization, ktlint. Buildscript classpath: snakeyaml (to parse `jbr.yaml`/`openssl.yaml`).
- `composeCompiler.stabilityConfigurationFiles += compose-stability.conf`.
- Target: `jvm("desktop")` only. Source sets `commonMain`, `desktopMain`, `desktopTest`.
- **commonMain deps** (lines 73-119): `:shared`, awesome-brans (Font Awesome brands icons), coil-compose, coil-svg, compose components-resources, components-ui-tooling-preview, compose foundation/material3/runtime/ui, cryptography-core, **filekit** dialogs, material-symbols rounded + rounded-filled, koin-compose/core/viewmodel, kotlin-logging, coroutines-core, **coroutines-swing**, datetime, serialization-json, ksoup, ktor-client content-negotiation/core/cio/logging/websockets, ktor-network, ktor-serialization-kotlinx-json, ktor-server compression/content-negotiation/core/status-pages/websockets, lifecycle common/runtime/runtime-compose/viewmodel/viewmodel-compose, material-desktop, navigation-compose, okio, **richeditor** (rich-text editor), **semver**.
- **desktopMain deps** (lines 123-149): `compose.desktop.currentOs`, **caffeine**, compose-shimmer, **conveyor-control** (SoftwareUpdateController), cryptography-provider-jdk, **HikariCP**, **icu4j**, TwelveMonkeys imageio-core + imageio-jpeg, **jmdns**, **dbus-java-core** + transport-native-unixsocket, **JNA** + jna-platform, **jnativehook**, ktor-client-okhttp, ktor-server-cio, **logback-classic**, **MCP kotlin-sdk-server**, **metadata-extractor**, **nucleus.tray** (native tray), sqlite-driver, **tesseract-platform** (bytedeco), **webp-imageio**, **zxing-core**.
- commonTest: koin-test, kotlin-test, coroutines-test, mockk, ktor-client-mock, ktor-server-test-host, turbine. desktopTest: ph-css (differential oracle for `HtmlColorUtils`).
- Global excludes (lines 168-177): `io.opentelemetry`, `io.opentelemetry.semconv`, `jna-jpms`, `jna-platform-jpms`, selenium firefox/edge/ie drivers + selenium-manager. (OpenTelemetry is explicitly **excluded** — a transitive of the MCP SDK/Ktor.)
- Conveyor platform configs: `macAmd64/macAarch64/windowsAmd64/linuxAmd64/linuxAarch64` map to `compose.desktop.*` artifacts; `afterEvaluate` forces kotlinx-serialization-core, coroutines-core, kotlin-stdlib versions and excludes `androidx.compose.runtime/lifecycle/savedstate` duplicates (lines 181-231).
- Tasks: `copyDevProperties` (template → `development.properties` if absent), `verifyChangelogVersion` (fails build unless `whats-new/zh.md` and `en.md` first header `# [2.3.2] - date` matches version; lines 244-295), `desktopProcessResources dependsOn` both.
- `compileSwift` (macOS host, not full-platform): `swiftc -emit-library src/desktopMain/swift/MacosApi.swift -target arm64-apple-macos11|x86_64-apple-macos10.15 -o build/generated/swift/darwin-aarch64|darwin-x86-64/libMacosApi.dylib`, then copied into resources (lines 380-454). `BUILD_FULL_PLATFORM=true` instead copies prebuilt `dylib/` (CI builds both arches).
- `compose.desktop.application`: `mainClass = "com.crosspaste.CrossPaste"`, release ProGuard `compose-desktop.pro`, `packageName="crosspaste"`, `modules("jdk.charsets","java.net.http")` (+`jdk.security.auth` on Linux), targets Dmg/Msi/Deb, macOS `bundleID=com.crosspaste.mac`, `LSUIElement=true`, `NSAccessibilityUsageDescription`, `LSMinimumSystemVersion 10.15.0`. Downloads JBR per arch into `app/jbr/` with SHA-512 verification (lines 684-732).
- Tests: JUnit5; excludes tag `integration` unless `-PintegrationTests`; `systemProperty("appEnv","TEST")`, `project.root`; `--add-opens java.base/java.net`, `java.base/java.lang.reflect`.
- OpenSSL: `prepareOpenSslLibs` (packaging; downloads `openssl.yaml` libs, SHA-256 verify, stage to `app/openssl/<target>/<libName>`), `prepareDevOpenSslLib` + `wireDevLibcrypto()` for DEVELOPMENT runs (`-Dcrosspaste.libcrypto.path`), override via `-Dcrosspaste.libcrypto.path` or `CROSSPASTE_LIBCRYPTO_PATH` (lines 734-984).
- `configurations.all { attribute("ui","awt") }` workaround for compose-jb#1404.

**JVM args injected for every launch** (`initJvmArgs`, lines 301-358):

| Arg | Reason (from comments) |
|---|---|
| `-DappEnv=$appEnv` (default `DEVELOPMENT`; release passes `-PappEnv=PRODUCTION`) | environment switch |
| `-Djava.net.preferIPv4Stack=true`, `-Djava.net.preferIPv6Addresses=false` | LAN sync |
| `-DglobalListener=$globalListener` (default `true`) | jnativehook toggle |
| `-XX:+ExplicitGCInvokesConcurrent` | Skiko `FrameWatcher` calls `System.gc()` every 30 s while rendering >1000 frames; under G1 that is a STW full GC (60–200 ms, outlier 2.3 s) — makes it concurrent |
| `--enable-native-access=ALL-UNNAMED` | JDK 24+ JEP 472 restricted `System.load` (JNA, jnativehook) |
| `--add-opens=java.desktop/sun.awt=ALL-UNNAMED`, `--add-opens=java.desktop/java.awt.peer=ALL-UNNAMED` | single-token form required by Conveyor's `JNI_CreateJavaVM` launcher on JBR 25 |
| macOS: `--add-opens=java.desktop/sun.lwawt[.macosx]=ALL-UNNAMED`, `-Dapple.awt.enableTemplateImages=true`, `-Dmac.bundleID=com.crosspaste.mac` | tray template images, bundle id |

#### `:cli` (`cli/build.gradle.kts`, 305 lines)
- Kotlin/Native, 5 static targets `macosArm64, macosX64, linuxX64, linuxArm64, mingwX64`; cinterops `execpath`, `secretinput` (`cli/src/nativeInterop/cinterop/*.def`); executable `entryPoint="com.crosspaste.cli.main"`, `baseName="crosspaste-cli"`; Clikt duplicate-symbol workaround `--allow-multiple-definition` (GNU ld) / `-Wl,…` (mingw).
- Source dirs are **leaf** unions per target: `src/cliNativeMain/kotlin` + generated `CliVersion.kt` (`const val CLI_VERSION`) + `src/mingwNativeMain` *or* `src/posixNativeMain`; tests `cliNativeTest` + `posixNativeTest`.
- Deps: clikt, coroutines, serialization-json, ktor-client-core + cio, okio. **No `:core`/`:shared`.**
- Tasks: `generateCliVersion`, `cliNativeTest`, `run` (debug CLI against dev app, sets `CROSSPASTE_USER_DATA_DIR=app/.user`; exit codes 0/2/3 tolerated), `assembleDist<Target>` → `cli/dist/<target>/crosspaste-cli(.exe)`, `assembleDist`.
- Commands (files in `cli/src/cliNativeMain/kotlin/com/crosspaste/cli/commands/`): Pair, Status, Token, Paste, History, Version, Delete, Devices, Edit, Tags, Watch, Pick (TUI with fuzzy match + Sixel image previews), Config, Copy; `AppAutoStarter` (launch app/daemon).
- Packaging: `cli.conveyor.conf` ships the binary inside each desktop package at `bin/crosspaste-cli` (mac `Contents/Resources/bin`, win `app\bin`, linux `lib/app/bin`); PATH wiring = deb symlink, MSIX app-execution alias, macOS first-launch symlink prompt (`/usr/local/bin/crosspaste`, `showInstallCliPrompt`).

#### `:web` (`web/build.gradle.kts`, `web/package.json`, `web/manifest.json`)
- Gradle wrapper around npm: `generateVersion` (writes `src/shared/app/version.generated.ts` + manifest version), `generateI18n` (converts `app/src/desktopMain/resources/i18n/*.properties` → `src/shared/i18n/translations.generated.ts`), `npmInstall`, `npmBuild` (dependsOn `:core:jsBrowserProductionLibraryDistribution`), `patchDistManifestRevision`, `packageExtension` → `build/distributions/crosspaste-extension-<ver>.<rev>.zip`.
- npm: react 19, `@crosspaste/core` (file link to core JS build), `@js-joda/core`, `@noble/curves 1.9.7`, `idb`, lucide-react; dev: `@crxjs/vite-plugin`, tailwind 4, vite 6.4, vitest 4.
- Manifest V3 "Local clipboard history manager for Chrome — Cloud Clipboard sync coming soon"; permissions `storage, sidePanel, offscreen, clipboardRead, clipboardWrite, downloads, nativeMessaging`. LAN sync & pairing were **retired** from the extension in 2.3.2 (#5356).

#### `:e2e` (`e2e/build.gradle.kts`)
- `jvm("desktop")`; deps `:app :shared :core`, clikt, cryptography jdk, jmdns, kotlin-logging, coroutines, serialization, ktor-client cio/content-negotiation/core/logging, logback. `run` task (`com.crosspaste.e2e.cli.MainKt`).
- Files: `peer/HeadlessPeer.kt`, `peer/BonjourAdvertiser.kt`, `peer/InMemorySecureIO.kt`, `peer/E2eAppConfig.kt`, `protocol/DiscoveryDriver.kt`, scenarios `Pair, PairV3, Push, PullIcon, Telnet, WrongToken, Discovery`.

### 1.7 Multiplatform target / source-set matrix

| Source set | Module(s) | Platform | Purpose |
|---|---|---|---|
| `commonMain` | core, shared, shared-ui, app, cli | all | shared logic (app's commonMain is **copied to private mobile repos** per `CLAUDE.md`) |
| `desktopMain` | core, shared, app, e2e | JVM (`jvm("desktop")`) | desktop impls (`*.desktop.kt` suffix convention) |
| `jsMain` | core | JS IR browser, ES modules, TS d.ts | Chrome extension crypto/data model |
| `nativeMain` | shared | K/N (intermediate) | `StoredPath.native.kt`, `FileUtils.native.kt`, `PlatformUtils.native.kt`, `RtfUtils.native.kt`, `SystemProperty.native.kt` |
| `nativeAppMain` | core, shared | K/N single host target named `nativeApp` | `CodecsUtils.native.kt`, `JsonUtils.native.kt`, `MurmurHash3.native.kt`, `NativeDriverFactory`, `DispatcherUtils.native.kt` |
| `cliNativeMain` | cli | all 5 K/N targets | CLI commands/client |
| `posixNativeMain` | cli | macOS + Linux targets | termios, editor launch, `ProcessLiveness`, secret input |
| `mingwNativeMain` | cli | Windows | Win32 console equivalents |

### 1.8 Version catalog (`gradle/libs.versions.toml`) — complete `[versions]`

| Key | Version | Key | Version |
|---|---|---|---|
| atomicfu | 0.33.0 | ktlint (gradle plugin) | 14.2.0 |
| awesome-brans | 2.2.1 | **ktor** | **3.6.2** |
| caffeine | 3.3.1 | lifecycle | 2.11.0 |
| clikt | 5.2.1 | logback | 1.6.8 |
| coil | 3.6.3 | material3 | 1.13.0 |
| **compose-plugin** | **1.13.0** | mcp-kotlin-sdk | 0.16.0 |
| compose-shimmer | 1.5.0 | metadata-extractor | 2.22.0 |
| conveyor | 2.0 | mockk | 1.14.13 |
| conveyor-control | 1.1 | navigation | 2.10.0 |
| cryptography (whyoleg) | 0.6.0 | **okio** | **3.18.2** |
| download | 5.7.0 | ph-css | 8.4.1 |
| filekit | 0.17.1 | richeditor | 1.2.1 |
| foojay-resolver | 1.0.0 | semver | 3.1.0 |
| hikaricp | 7.1.0 | **sqldelight** | **2.4.1** |
| hot-reload | 1.3.0 | native-tray (nucleus.tray) | 3.0.2 |
| icons-material-symbols | 2.2.1 | tesseract-platform | 5.5.1-1.5.12 |
| icu4j | 79.1 | turbine | 1.2.1 |
| imageio (TwelveMonkeys) | 3.15.3 | webp-imageio | 0.11.0 |
| jmdns | 3.6.5 | yaml (snakeyaml) | 2.7 |
| dbus-java | 5.2.2 | zxing | 3.5.4 |
| jna | 5.19.1 | jnativehook | 2.2.2 |
| **koin** | **4.2.2** | **kotlin** | **2.4.21** |
| kotlin-logging | 8.0.6 | **kotlinx-coroutines** | **1.11.0** |
| kotlinx-datetime | 0.8.0-0.6.x-compat | kotlinx-serialization | 1.12.0 |
| kotlinx-uuid | 0.1.7 | ksoup | 0.2.6 |

Comment in toml: `native-tray` — "WindowsTrayIcon (hit test + balloon notifications) relies on nucleus.tray internals (window class "NucleusTrayWindow", icon uID 1001); recheck it when bumping."

### 1.9 Third-party library inventory (purpose)

| Library | Artifact | Used for |
|---|---|---|
| Compose Multiplatform | `org.jetbrains.compose.*` 1.13.0, material3 1.13.0, material-desktop | UI |
| Skiko | (transitive) | Compose rendering; `skiko.library.path=<libpath>` (`extract-native-libraries.conf`) |
| Koin | `koin-core/compose/compose-viewmodel` 4.2.2 | DI |
| JetBrains lifecycle / navigation | 2.11.0 / 2.10.0 | ViewModel, NavHost |
| SQLDelight | 2.4.1 (`sqlite-driver`, `native-driver`, `coroutines-extensions`) | DB codegen, Flow queries |
| sqlite-jdbc (xerial) | transitive of sqlite-driver | JDBC `org.sqlite.JDBC` |
| HikariCP | 7.1.0 | JDBC pool (`CrossPastePool`) |
| Okio | 3.18.2 | all file I/O (`FileSystem`, atomic moves) |
| Ktor | 3.6.2 | LAN sync server (CIO), CLI UDS server, HTTP clients (CIO + OkHttp), WebSockets |
| MCP Kotlin SDK | `io.modelcontextprotocol:kotlin-sdk-server` 0.16.0 | local MCP server (opt-in) |
| jmDNS | 3.6.5 | mDNS/DNS-SD `_crosspasteService._tcp` |
| JNA / jna-platform | 5.19.1 | Win32 (User32, Kernel32, Shell32, Dwmapi, Imm32, Iphlpapi), X11/XFixes, Wayland, netlink, OpenSSL libcrypto |
| dbus-java | 5.2.2 | Linux XDG portals (RemoteDesktop for Wayland paste injection) |
| jnativehook | 2.2.2 | global keyboard/mouse hooks |
| nucleus.tray | 3.0.2 | system tray (replaced ComposeNativeTray in 2.3.2) |
| conveyor-control | 1.1 | `SoftwareUpdateController` (Sparkle/Conveyor updater UI) |
| cryptography-kotlin (whyoleg) | 0.6.0 (jdk / webcrypto / openssl3-prebuilt providers) | ECDSA/ECDH P-256, AES, SHA-256 |
| @noble/curves | 1.9.7 (npm) | JS P-256 point ops for SPAKE2 |
| icu4j | 79.1 | `BreakIterator` word tokenization for FTS |
| ksoup | 0.2.6 | HTML parsing (Open Graph, HTML→text) |
| coil3 | 3.6.3 (+svg) | image loading w/ custom fetchers |
| TwelveMonkeys imageio | 3.15.3 core+jpeg | robust JPEG decoding |
| webp-imageio | 0.11.0 | WebP write (`WebpImageWriter`) |
| metadata-extractor | 2.22.0 | EXIF orientation |
| zxing | 3.5.4 | QR code pairing |
| tesseract-platform (bytedeco) | 5.5.1-1.5.12 | OCR |
| caffeine | 3.3.1 | `FilesIndex` cache |
| logback-classic / kotlin-logging | 1.6.8 / 8.0.6 | logging |
| richeditor-compose | 1.2.1 | HTML editing |
| filekit-dialogs | 0.17.1 | native file pickers |
| semver (z4kn4fein) | 3.1.0 | version compare for updates |
| compose-shimmer | 1.5.0 | loading placeholders |
| material-symbols / FA brands icons (composables) | 2.2.1 | icons |
| clikt | 5.2.1 | CLI arg parsing (cli, e2e) |
| kotlinx-uuid / datetime / serialization / atomicfu | see table | utilities |
| Test: mockk 1.14.13, turbine 1.2.1, koin-test, ktor-client-mock, ktor-server-test-host, ph-css | | tests |

### 1.10 Native / bundled binary dependencies

| Item | Source | Details |
|---|---|---|
| **JBR 25.0.4.1 b635.79** | `app/jbr.yaml` | URLs `https://cache-redirector.jetbrains.com/intellij-jbr/jbrsdk-25.0.4.1-<arch>-b635.79.tar.gz` for `osx-x64, osx-aarch64, windows-x64, windows-aarch64, linux-x64, linux-aarch64`, each with a SHA-512. Conveyor inputs (`conveyor.conf:24-30`) use mac x64/aarch64, windows amd64, linux amd64/aarch64 (no Windows ARM). |
| **OpenSSL libcrypto 3.6.3** | `app/openssl.yaml` | Built by `github.com/CrossPaste/openssl-builds` (fork of whyoleg/openssl-builds). Targets & runtime names: macos-arm64/x64 → `libcrypto.3.dylib`; linux-x64/arm64 → `libcrypto.so.3`; windows-x64 → `libcrypto-3-x64.dll`; SHA-256 pinned. Used only by pairing v3 SPAKE2 (`OpenSslPakeEcOps`). Production/beta load **only the bundled** lib, fail-closed → advertise pairing v1 if missing (`app:dm/DesktopNetworkModule.kt:368-437`). |
| **libMacosApi.dylib** | `app/src/desktopMain/swift/MacosApi.swift` | swiftc targets from `app/dylib-mini-sys.properties`: `x86_64=x86_64-apple-macos10.15`, `aarch64=arm64-apple-macos11`. Loaded via JNA (`app:dm/platform/macos/api/MacosApi.kt`). |
| Skiko natives, Tesseract/Leptonica natives (bytedeco), jnativehook, JNA dispatch, sqlite-jdbc natives | jars | Extracted to JVM lib dir by Conveyor (`extract-native-libraries.conf`: `extract-native-libraries=true`, `jna.nosys=false`, `skiko.library.path=<libpath>`, conf-version 1). |
| Tesseract traineddata | runtime download | `https://github.com/tesseract-ocr/tessdata/raw/main/<lang>.traineddata` into `<pasteUserPath>/module/<moduleId>/…` (`app:dm/module/ocr/DesktopOCRModule.kt:135,291-347`), SHA-256 verified by `ModuleLoader` (`app:cm/module/ModuleLoader.kt:23-28`). |

### 1.11 ProGuard & Compose stability

- `app/src/compose-desktop.pro` (2 lines): `-keep class org.cef.** { *; }` and `-keep class kotlinx.coroutines.swing.SwingDispatcherFactory`. Only applied to Compose `buildTypes.release`; Conveyor release packaging uses the plain jars (no evidence of ProGuard in conveyor flow).
- `compose-stability.conf`: marks stable `com.crosspaste.paste.item.PasteItem` (sealed interface moved to non-Compose `:core`), `kotlinx.serialization.json.JsonObject`, `kotlinx.serialization.json.JsonElement`.

### 1.12 Packaging (Conveyor)

`conveyor.conf`: `compression-level=high`, `contact-email=support@crosspaste.com`, `display-name=CrossPaste`, `rdns-name=com.crosspaste`, `url-schemes=[crosspaste]`, `site.base-url="https://oss.crosspaste.com/site"` (OSS/DCDN mirror for mainland China, #4558), JBR & OpenSSL inputs, `inputs += app/third-party`.
- mac: `bundle-extras += app/script/mac_start.sh -> bin/start.sh`, `CFBundleIdentifier=com.crosspaste.mac`, `LSMinimumSystemVersion=14.0.0` (note: differs from the jpackage `10.15.0`), `LSUIElement=true`, `updates=background`, `sparkle-options.SUScheduledCheckInterval=0`.
- windows: `inputs += app/script/win_start.bat -> bin/start.bat`, `updates={launch-check-frequency=1, block-start=false, automatic-updates=true}`.
- linux: `debian.distribution.name=jammy`, Categories `Utility;`, `install-path=/usr/lib/crosspaste`, `root-inputs += linux_start.sh -> /usr/lib/crosspaste/bin/start.sh`.
- `conveyor.compatibility-level = 19`. `build.conveyor.conf` adds machines `windows.amd64, mac.amd64, mac.aarch64, linux.amd64.glibc, linux.aarch64.glibc`, notarization/signing/Store credentials from env.
- Windows channels: Conveyor installer, **portable zip** (custom `WindowsZipUpdater`, 912 lines), **Microsoft Store** MSIX (`ms-windows-store://pdp?productId=9P6X7D7DMCCR`).

---

## 2. Entry Point, Startup/Shutdown Lifecycle & Koin DI Graph

### 2.1 Launchers & restart scripts

- **Main class**: `com.crosspaste.CrossPaste` (companion `@JvmStatic fun main(args)`, `app:dm/CrossPaste.kt:614-681`). Conveyor's native launcher starts the JVM directly; there is no shell wrapper for normal launch.
- **Restart helpers** (shipped by Conveyor, only used by `AppRestartService` in PRODUCTION):
  - `app/script/mac_start.sh` → `bin/start.sh` inside the bundle: `app_path=$(dirname $(dirname $(dirname $0)))`; if arg1 is numeric PID, polls `kill -0 $pid` every 0.5 s until it exits, then `open "$app_path"`.
  - `app/script/linux_start.sh` → `/usr/lib/crosspaste/bin/start.sh`: same PID wait, `export DISPLAY=$DISPLAY`, exec `$(dirname $0)/crosspaste`.
  - `app/script/win_start.bat` → `bin\start.bat <exePath> [pid]`: polls `tasklist /FI "PID eq %PID%"` every 1 s (`timeout /T 1`), then `start "" "%APP_PATH%"`.
- `DesktopAppRestartService` (`app:dm/app/DesktopAppRestartService.kt`): in non-PRODUCTION just calls `exitApplication()`. Mac: `bash <pasteAppPath>/Contents/bin/start.sh <pid>`; Windows: `cmd /c <pasteAppJarPath>/bin/start.bat <pasteAppExePath>/CrossPaste.exe <pid>`; Linux: `bash <pasteAppPath>/bin/start.sh <pid>`; stdout→`<logs>/restart.log`; then exits current process.
- **Autostart** (`app:dm/app/DesktopAppStartUpService.kt`, only in PRODUCTION): macOS LaunchAgent `~/Library/LaunchAgents/com.crosspaste.mac.plist` running `Contents/MacOS/CrossPaste --minimize`; Windows `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\CrossPaste` (or `explorer.exe shell:appsFolder\<PFN>!CrossPaste` for Store installs); Linux `~/.config/autostart/crosspaste.desktop` with `Exec=<appExePath> --minimize`. Driven by `enableAutoStartUp` via `AppStartUpService.followConfig()`.

### 2.2 `main()` sequence

```mermaid
sequenceDiagram
  participant M as main(args)
  participant B as bootstrap()
  participant DB as DesktopBootstrap
  participant K as initModule()/Koin
  participant S as startApplication()
  participant UI as Compose application{} / runHeadless()
  M->>B: appPathProvider, appConfig.json + .metadata persists
  B->>DB: preClassLoad(): JvmSystemPropertiesOverride.apply(), migrateAppInstanceIdIfNeeded()
  B->>B: AppMetadataRepository, DesktopConfigManager, DesktopCrossPasteLogger(logs/crosspaste.log)
  M->>M: headless = "--headless" in args || GraphicsEnvironment.isHeadless()
  M->>DB: preStart(): LanBypassProxySelector.install(), sun.awt.exception.handler, default UncaughtExceptionHandler
  M->>K: DesktopModule(...).initKoinApplication() → GlobalContext.startKoin(modules)
  Note over M: any Throwable so far → StartupFailure.exit(logDir/startup-failure.log, JOptionPane, exit 1)
  M->>S: runBlocking { startApplication() }
  S-->>M: (or exitProcess 0/1 if lock not acquired)
  M->>UI: headless ? runHeadless() (CountDownLatch.await) : application { CrossPasteWindows }
```

Details (`app:dm/CrossPaste.kt`):
- `bootstrap()` (582-605) runs **inside** `main()` deliberately: "a failure there surfaces as ExceptionInInitializerError before main() can catch it, and a packaged app then quits without a trace".
- `DesktopBootstrap.preClassLoad` (`app:dm/bootstrap/DesktopBootstrap.kt:29-44`): applies `<pasteUserPath>/jvm-system-properties.properties` **before any Compose/Skiko/AWT class loads**. Allow-listed prefixes only: `skiko.`, `compose.`, `sun.java2d.`, `sun.awt.`, `awt.`, `swing.`, `crosspaste.` (`JvmSystemPropertiesOverride.kt:24-33`); others are rejected with a stderr log `[CrossPasteBootstrap] reject …`. Then legacy appInstanceId migration (`app:dm/config/DesktopAppMetadataMigration.kt`: copies `appInstanceId` from old `appConfig.json` into `.metadata`; on corrupt `.metadata` restores legacy id and quarantines).
- `DesktopBootstrap.preStart` (52-64): wraps JVM `ProxySelector` so Ktor CIO **bypasses system proxy for LAN** addresses; sets `sun.awt.exception.handler=com.crosspaste.ui.AwtExceptionHandler`; default uncaught handler logs.
- `StartupFailure.exit()` (`app:dm/bootstrap/StartupFailure.kt`): appends `=== <LocalDateTime> ===\n<stacktrace>` to `<logs>/startup-failure.log` (fallback `~/.crosspaste/logs`), prints, shows `JOptionPane` error dialog (GUI only), `exitProcess(1)`.

### 2.3 `startApplication()` — exact service start order (`CrossPaste.kt:161-306`)

1. If PRODUCTION: `System.setProperty("jna.library.path", appPathProvider.pasteAppExePath)` (JVM native lib dir, where libcrypto & libMacosApi live).
2. If GUI: `Toolkit.getDefaultToolkit()` ("prevent potential deadlock issues").
3. `koin.get<AppLaunchState>()` → resolves `DesktopAppLaunch.launchSync()` → **acquires `app.lock`**, computes pid, firstLaunch, macOS accessibility permission (`MacAppUtils.checkAccessibilityPermissions()`), Windows Store detection.
4. If **lock acquired**:
   1. headless → `registerHeadlessShutdownHook()` (only after lock, so a 2nd instance can't delete the daemon's files).
   2. `UserDataPathProvider` (managed), `DriverFactory` (managed; DB not opened until `Database` resolves), `ResourcesClient` (managed).
   3. `DesktopConfigManager.notificationManager = NotificationManager` (late-bound to break a cycle).
   4. `PasteboardService` (managed); `.start()` iff `enablePasteboardListening`.
   5. `QRCodeGenerator` (eager instantiation).
   6. `PasteReleaseService.discardInterruptedReceives()` — marks remote LOADING rows from last run deleted and frees large-file slots ("must run before the sync server starts").
   7. `SyncManager.start()`; `PastePullService.init()`; `PastePullTrigger.start()`.
   8. `Server` (Ktor CIO LAN server): headless → must start (fail = startup failure); GUI → `runCatching`, degraded mode allowed.
   9. `CliServer.start()`: headless → fatal on failure; GUI → background, tolerated.
   10. `McpServer` (managed); `start()` in background iff `enableMcpServer`.
   11. `PasteClient`, `PasteBonjourService` (managed, instantiation registers mDNS).
   12. `CleanScheduler` (managed) + `TaskExecutor` (managed, recorded so its scope is closed) → `cleanScheduler.start()`.
   13. `DesktopPidFileService.start()` → writes `<pasteUserPath>/crosspaste.pid`, registers delete in `beforeExitList`.
   14. GUI only: `DesktopAppWindowManager` (managed) → `AppUpdateService.start()` (2 h loop) → `AppStartUpService.followConfig()` → `NativeMessagingHostService.register()` (Chrome/Chromium/Edge/Brave/Arc manifests `com.crosspaste.desktop.json`) → `GuidePasteDataService.initData()` (onboarding pastes) → async: `CliSymlinkService.refresh()`, `installCrossPasteSourceIcon()`, `BundledPluginInstaller.install()` + `PluginRepository.reload()` → `appWindowManager.startWindowService()` → `FileKit.init(appId="CrossPaste")`.
   15. Async: `RenderingService<String>(named("urlRendering")).start()` (Open Graph service).
5. If **lock not acquired**: headless prints `Error: another CrossPaste instance is already running (pid N)…` and `exitProcess(1)`; GUI `exitProcess(0)`.
6. Any failure: logs; headless `exitProcess(1)` (shutdown hook cleans); GUI `StartupFailure.exit`.

`ManagedService` enum (`CrossPaste.kt:120-138`): `APP_UPDATE, CLEAN_SCHEDULER, CLI_SERVER, DRIVER_FACTORY, GLOBAL_LISTENER, MCP_SERVER, PASTE_PULL_TRIGGER, PASTE_CLIENT, PASTE_SERVER, PASTEBOARD, PASTE_BONJOUR, RENDERING, RESOURCES_CLIENT, SYNC_MANAGER, TASK_EXECUTOR, USER_DATA_PATH, WINDOW_MANAGER`. Services are recorded in a `ConcurrentHashMap` when first resolved; "Shutdown must never use Koin to create a service that was not part of this lifecycle."

### 2.4 Compose `application {}` (GUI)

`CrossPaste.kt:640-679`: injects `DesktopAppWindowManager`, `DesktopAppSize`, `GlobalListener` (managed). `LaunchedEffect(Unit) { if (!globalListener.isRegistered()) globalListener.start() }` (jnativehook). `exitApplication(mode)` hides windows then on `ioCoroutineDispatcher` runs `exitCrossPasteApplication`. Provides `LocalAppSizeValueState`, `LocalDesktopAppSizeValueState`, `LocalExitApplication`, `LocalNavHostController`; renders `DesktopTheme { CrossPasteWindows(exiting) }`.

### 2.5 Shutdown

`exitCrossPasteApplication(mode)` (`CrossPaste.kt:333-354`): run `AppExitService.beforeExitList` → `shutdownAllServices()` → `beforeReleaseLockList` → `AppLock.releaseLock()` (deletes `app.lock` if `resetFirstLaunchFlag()` was called) → if `MIGRATION` hide main window → Compose `exitApplication()`. `ExitMode = EXIT | RESTART | MIGRATION` (`app:cm/app/AppExitService.kt`). `DesktopAppExitService` uses two `CopyOnWriteArrayList<() -> Unit>`.

`shutdownAllServices()` (356-499): `withTimeoutOrNull(5.seconds) { supervisorScope { … awaitAll() } }` — **all in parallel**: `TaskExecutor.shutdown()` (close channel, cancel scope), `RenderingService.stop()`, `PasteboardService.shutdown()`, `PasteBonjourService.close()`, `Server.stop()`, `CliServer.stop()`, `McpServer.stop()`, `PastePullTrigger.stop()`, `SyncManager.stop()`, `CleanScheduler.stop()`, GUI: `AppUpdateService.stop()`, `DesktopAppWindowManager.stopWindowService()`, `GlobalListener.stop()`; `UserDataPathProvider.cleanTemp()` (deletes `<storage>/temp` recursively), `PasteClient.close()`, `ResourcesClient.close()`. **Then, outside the timeout**, `DriverFactory.closeDriver()` (closes SqlDriver + HikariDataSource → WAL checkpoint).

Headless: `Runtime.addShutdownHook` → idempotent `headlessShutdown()` (AtomicBoolean guarded; each step `runCatching`) → `headlessLatch.countDown()`; `runHeadless()` blocks on the latch (`CrossPaste.kt:529-574`).

### 2.6 Crash recovery summary

| Failure | Handling |
|---|---|
| Exception before Koin/logger | `StartupFailure` log + dialog + exit 1 |
| Corrupt `appConfig.json` | `DesktopConfigManager.loadInitialConfig()` quarantines to `appConfig.json.corrupt`, uses defaults; if quarantine fails or I/O error → defaults **without ever saving** this session (`saveBlocked`) (`app:dm/config/DesktopConfigManager.kt:35-59`) |
| Corrupt `.metadata` (device identity) | quarantine + new `appInstanceId` (peers see new device); I/O errors fail startup rather than rotate identity (`shared:cm/config/AppMetadataRepository.kt:16-42`) |
| Unfinished remote receives | `discardInterruptedReceives()` at startup |
| Unfinished local tasks | **not replayed** (see §5) |
| `secure.data` undecryptable | deleted and a **new key pair generated** (peers must re-pair) |
| AWT EDT exceptions | `AwtExceptionHandler`; uncaught thread exceptions logged |
| Coroutine exceptions | every `namedScope` has `SupervisorJob` + logging `CoroutineExceptionHandler` (`app:cm/utils/CoroutineScopes.kt:13-22`) |

### 2.7 Koin module graph — complete bindings

`CrossPasteModule` interface (`app:cm/CrossPasteModule.kt`): `appModule, extensionModule, sqlDelightModule, networkModule, securityModule, pasteTypePluginModule, pasteComponentModule, uiModule, viewModelModule`. Implementation `DesktopModule` (`app:dm/DesktopModule.kt`). `marketingMode = isDevelopment() && DevConfig.marketingMode` swaps in Marketing* fakes. `pairingBackend` = `resolveDesktopPairingBackend(...)` computed once at construction.

#### 2.7.1 `appModule()` → `desktopAppModule(...)` (`app:dm/DesktopAppModule.kt:98-274`)

| Region | Binding (type → impl) |
|---|---|
| App | `AppControl → DesktopAppControl`; `AppEnv → appEnv`; `AppExitService → DesktopAppExitService` (object); `AppInfo → AppInfoFactory.createAppInfo()`; `AppInfoFactory → DesktopAppInfoFactory`; `AppLaunchState → get<DesktopAppLaunchState>()`; `AppLock → get<DesktopAppLaunch>()`; `AppRestartService → DesktopAppRestartService`; `AppStartUpService → DesktopAppStartUpService`; `AppUpdateService → DesktopAppUpdateService(8 deps)`; `AppUrls → DesktopAppUrls`; `ChangelogService`; `CliSymlinkService(appPathProvider, platform, JnaWindowsUserPathManager on Windows)`; `CrossPasteWebService`; `DesktopAppLaunch`; `DesktopAppLaunchState → DesktopAppLaunch.launchSync()`; `DesktopPidFileService`; `EndpointInfoFactory(…, lazy{Server})`; `NativeMessagingHostService`; `ResumableUpdateDownloader(httpClient from ResourcesClient)`; `UpdateMetadataFetcher`; `WindowsZipUpdater(8 deps)` |
| Config | `AppMetadataRepository`; `CommonConfigManager → configManager`; `DesktopConfigManager`; `DesktopPairingBackend`; `PairingCapabilityFlag → pairingBackend.capabilityFlag`; `ReadWriteConfig<Int>(named("readWritePort")) → ReadWritePort`; `SimpleConfigFactory → DesktopSimpleConfigFactory` (**unused**) |
| Image & Coil | `FileExtImageLoader → DesktopFileExtLoader`; `ImageHandler<BufferedImage> → DesktopImageHandler`; 4 × `coil3.ImageLoader` qualified `ImageLoaderQualifiers.APP_SOURCE / FAVICON / GENERATE_IMAGE / USER_IMAGE` (each with its Factory+Keyer, sharing one `MemoryCache`); `MemoryCache` strong+weak refs, **max 256 MiB** (`256L*1024*1024`); `VideoThumbnailLoader → DesktopVideoThumbnailLoader` |
| Module loader | `ModuleDownloadManager`; `ModuleManager(mapOf(ocrModule.moduleId to ocrModule))` |
| Plugin | `BundledPluginInstaller(pluginsDirectory, okio FS)`; `PluginEnvironment(platform, appVersion, runtimes={RUNTIME_PROCESS})`; `PluginRepository(env, PluginStateDao, UserDataPathProvider, FS, findMissingExecutables)` |
| Path | `AppPathProvider`; `DesktopMigration`; `UserDataPathProvider(CommonConfigManager, getPlatformPathProvider(platform))` |
| Infra | `AppShareService → DesktopAppShareService`; `CacheManager → DesktopCacheManager`; `CrossPasteLogger`; `DeviceUtils`; `FilePersist` (object); `FontManager → DesktopFontManager`; `KLogger`; `LocaleUtils → DesktopLocaleUtils`; `NotificationCenter(OneFilePersist(<pasteUserPath>/notifications.json))`; `Platform`; `QRCodeGenerator → DesktopQRCodeGenerator`; `SyncInfoFactory` |

#### 2.7.2 `extensionModule()` (`DesktopModule.kt:102-105`)
`DesktopOCRModule(5 deps) bind OCRModule`.

#### 2.7.3 `sqlDelightModule()` (`DesktopModule.kt:108-129`)

| Type | Impl |
|---|---|
| `Database` | `createDatabase(get<DriverFactory>())` (`shared:cm/db/DriverFactory.kt:17-23`, adapter `PasteTaskEntity.Adapter(Int2LongAdapter, Int2LongAdapter)`) |
| `DriverFactory` | `DesktopDriverFactory(UserDataPathProvider)` |
| `PasteDao` | `SqlPasteDao(appInfo, database, pasteItemReader, searchContentService, taskSubmitter, userDataPathProvider)` |
| `PasteTagDao` | `SqlPasteTagDao` |
| `PluginStateDao` | `PluginStateDao` |
| `QueryPasteTag` | alias of `PasteTagDao` |
| `SearchPasteData` | alias of `PasteDao` |
| `SecureIO` | `SqlSecureDao` |
| `SyncRuntimeInfoDao` | `SqlSyncRuntimeInfoDao` |
| `TaskDao` | `SqlTaskDao` |

#### 2.7.4 `networkModule()` → `desktopNetworkModule(marketingMode, headless)` (`app:dm/DesktopNetworkModule.kt:90-354`)

| Region | Bindings |
|---|---|
| CLI | `CliEndpointFile(UserDataPathProvider, devCliEndpointPointerPath(platform))`; `CliPairingService`; `CliServer(…, supportsPasteCopy = !headless, …)` (19 deps) |
| MCP | `McpPasteItemFormatter`; `McpResourceProvider`; `McpServer → DesktopMcpServer(mcpPort = config.mcpServerPort, …)`; `McpToolProvider` |
| Network core | `ExceptionHandler → DesktopExceptionHandler`; `NetworkInterfaceService → DesktopNetworkInterfaceService`; `NetworkProfileService → DesktopNetworkProfileService`; `NetworkStateMonitor → Macos/Windows/Linux/Noop…NetworkStateMonitor`; `PasteBonjourService → DesktopPasteBonjourService`; `SyncInfoAdvertiser`; `TelnetHelper` |
| HTTP client & API | `FaviconLoader → DesktopFaviconLoader`; `PairingV3ClientApi` (+ alias `PairingV3Transport`); `PasteClient`; `PasteClientApi`; `PullClientApi`; `PushClientApi`; `ResourcesClient → DesktopResourcesClient`; `SyncClientApi` |
| Server | `Server → DesktopPasteServer(named("readWritePort"), …, ServerFactory<CIO…>)`; `ServerFactory → DesktopServerFactory`; `ServerModule → DesktopServerModule(24 deps)`; `SyncApi` (object); `SyncRoutingApi → get<SyncManager>()` |
| Pairing v3 | `PairingAcceptanceWindow`; `PairingV3UiController → DefaultPairingV3UiController`; `PairingProtocolV3Service(…, isPairingV3Enabled = { flag.isPairingV3Enabled })`; `PairingRateLimiter`; `PairingReceiptCache`; `PairingSessionStore`; `PairingVersionCoordinator`; `PakeProvider → pairingBackend.pakeProvider` |
| WebSocket | `WsClientConnector` with dedicated `HttpClient(CIO){ WebSockets { pingIntervalMillis=30_000; maxFrameSize=WS_MAX_PAYLOAD_SIZE } }`; `WsMessageHandler` (lazy deps to break cycles); `WsSessionManager` |
| Sync & devices | `FilePushService`; `NearbyDeviceManager → Marketing… / GeneralNearbyDeviceManager`; `PendingExchangeLedger`; `PushSessionManager`; `SharePushOrchestrator`; `SyncDeviceManager`; `SyncManager → MarketingSyncManager / GeneralSyncManager`; `SyncResolverApi → SyncResolver(16 deps, lazy PasteBonjourService)` |

`resolveDesktopPairingBackend` (368-406): PRODUCTION/BETA load bundled libcrypto (`LibCryptoResolution.Bundled(<pasteAppExePath>/libcrypto…)`), DEVELOPMENT loads from environment if `DevConfig.pairingV3InteropEnabled` (default **true** when key absent; `app:dm/config/DevConfig.kt:42-46`), TEST never. Success → `PairingCapabilityFlag(SyncApi.PAIRING_VERSION)` (3) + `Spake2PakeProvider(OpenSslPakeEcOps)`; failure → `PairingCapabilityFlag(1)` + `UnavailablePakeProvider`.

#### 2.7.5 `securityModule()` (`DesktopModule.kt:134-143`)
`ClientDecryptPlugin`, `ClientEncryptPlugin`, `SecureKeyPairSerializer`, `SecureStore → SecureStoreFactory.createSecureStore()`, `SecureStoreFactory → DesktopSecureStoreFactory(appInfo, appPathProvider, platform, serializer, secureIO)`, `ServerDecryptionPluginFactory`, `ServerEncryptPluginFactory`.

#### 2.7.6 `pasteTypePluginModule()` (`DesktopModule.kt:146-155`)
`ColorTypePlugin → DesktopColorTypePlugin`; `FilesTypePlugin → DesktopFilesTypePlugin(4)`; `HtmlTypePlugin → DesktopHtmlTypePlugin(1)`; `ImageTypePlugin → DesktopImageTypePlugin(4)`; `RtfTypePlugin → DesktopRtfTypePlugin`; `TextTypePlugin → DesktopTextTypePlugin`; `UrlTypePlugin → DesktopUrlTypePlugin(1)`.

#### 2.7.7 `pasteComponentModule()` → `desktopPasteComponentModule(headless)` (`app:dm/DesktopPasteComponentModule.kt:90-296`)

| Region | Bindings |
|---|---|
| Pasteboard & transfer | `CurrentPaste → DesktopCurrentPaste(lazy)`; `DesktopSourceExclusionService`; `ClipboardCapturePolicy(sourceExclusionService, syncManager, ClipboardConflictRules.defaultRules, {APPLE_UNIVERSAL_CLIPBOARD_ID → UniversalClipboardHint::onUniversalClipboardContent})`; `PasteboardService → HeadlessPasteboardService` or `getDesktopPasteboardService(10 deps)` (Mac/Windows/Linux impl); `TransferableConsumer → DesktopTransferableConsumer(… plugins [Color, Files, Html, Rtf, Image, Text, Url])`; `TransferableProducer → DesktopTransferableProducer([Files, Html, Rtf, Image, Text, Url])` |
| Paste menu | `DesktopPasteMenuService(12 deps, contributors=[ExtractTextMenuContributor, PluginMenuContributor])`; `DesktopPasteTagMenuService`; `ExtractTextMenuContributor(6)`; `PluginMenuContributor(3)`; `ProcessPluginExecutor(cliBinaryPath, language, extraPathDirs)`; `ProcessPluginRunner(11)` |
| Import/Export | `PasteExportParamFactory<Path> → DesktopPasteExportParamFactory`; `PasteExportService`; `PasteImportParamFactory<Path> → DesktopPasteImportParamFactory`; `PasteImportSelection`; `PasteImportService` |
| Paste data & items | `GuidePasteDataService → DesktopGuidePasteDataService`; `PasteDataHelper`; `PasteItemReader → DefaultPasteItemReader`; `PasteReleaseService(…, pasteProcessPlugins = [...])`; `PasteSyncProcessManager<Long> → DefaultPasteSyncProcessManager`; `SearchContentService → DesktopSearchContentService`; `PasteContentEditor`; `UpdatePasteItemHelper` |
| Sync pull | `FilePullService`; `PastePullCursorManager`; `PastePullService`; `PastePullTrigger` |
| Tasks | `TaskExecutor([CleanPaste, CleanTask, DelayedDeletePaste, DeletePaste, OpenGraph(lazy RenderingService), PullFile, PullIcon, SwitchLanguage, SyncPaste], TaskDao)`; `TaskSubmitter → DesktopTaskSubmitter(appControl, configManager, taskDao, lazy TaskExecutor)` |
| Misc | `CleanScheduler`; `GenerateImageService`; `RenderingService<String>(named("urlRendering")) → OpenGraphService(7 deps)` |

**Process-plugin pipeline order is load-bearing** (comments lines 218-230): `RemoveInvalidPlugin → DiscardOversizedNonFilePlugin → DistinctPlugin → GenerateTextPlugin → GenerateUrlPlugin → TextToColorPlugin → FilesToImagesPlugin → FileToUrlPlugin → RemoveFolderImagePlugin → RemoveHtmlImagePlugin → SortPlugin`. Rules: RemoveInvalid first; DiscardOversized before Distinct; generators after Distinct (html/rtf→text→url/color) and must never emit items larger than their size-checked source; FilesToImages/FileToUrl rely on merged multi-file items; Remove*Image after any image-producing plugin; **Sort last — the first item determines the row's type/hash/search content**.

#### 2.7.8 `uiModule()` → `desktopUiModule()` (`app:dm/DesktopUiModule.kt:60-131`)

| Region | Bindings |
|---|---|
| App & window | `DesktopAppFileChooser bind AppFileChooser`; `AppSize → DesktopAppSize`; `AppTokenApi → DesktopAppTokenService`; `AppWindowManager → DesktopAppWindowManager`; `DesktopAppSize(…)`; `DesktopAppWindowManager → getDesktopAppWindowManager(…)` (Mac/Win/Linux); `RatingPromptManager → DesktopRatingPromptManager` (no-op); `UserAttentionService → DesktopUserAttentionService` |
| Input & listeners | `ActiveGraphicsDevice → DesktopAppSize`; `DesktopShortcutKeysListener`; `GlobalListener → DesktopGlobalListener`; `NativeKeyListener → DesktopShortcutKeysListener`; `NativeMouseListener → DesktopAppSize`; `ShortcutKeys → DesktopShortcutKeys`; `ShortcutKeysAction → DesktopShortKeysAction(9)`; `ShortcutKeysListener`; `ShortcutKeysLoader → DesktopShortcutKeysLoader` |
| Screens & navigation | `DesktopScreenProvider(6)` (also `NavigationManager`, `ScreenProvider`); `DeviceScopeFactory → DesktopDeviceScopeFactory`; `GlobalCopywriter → DesktopGlobalCopywriter`; `MenuHelper`; `SmartImageDisplayStrategy`; `StoragePathManager → DesktopStoragePathManager`; `SyncScopeFactory → DesktopSyncScopeFactory`; `ThemeDetector → DesktopThemeDetector`; `UISupport → DesktopUISupport(7)` |
| Misc | `AppSourceIconTransformer → DefaultAppSourceIconTransformer`; `DesktopIconColorExtractor`; `NotificationManager → DesktopNotificationManager(4)`; `PlatformContext.INSTANCE`; `SoundService → DesktopSoundService`; `TokenCacheApi → TokenCache` |

#### 2.7.9 `viewModelModule()` (`DesktopModule.kt:162-174`) — all `single`, not `viewModel {}`
`MarketingPasteData`; `PasteSearchViewModel → MarketingPasteSearchViewModel | GeneralPasteSearchViewModel(SearchPasteData, QueryPasteTag, SearchContentService)`; `PastePanelViewModel(3)`; `PasteSelectionViewModel(appWindowManager, pasteboardService, searchViewModel)`.

#### 2.7.10 Headless swaps (`app:dm/headless/HeadlessModule.kt`)
`headlessUiModule()`: `AppTokenApi → HeadlessAppTokenService`, `AppWindowManager → HeadlessAppWindowManager`, `GlobalCopywriter → DesktopGlobalCopywriter`, `NotificationManager → HeadlessNotificationManager`, `PlatformContext.INSTANCE` (needed by coil singles), `RatingPromptManager`, `SoundService → HeadlessSoundService`, `TokenCacheApi`, `UISupport → HeadlessUISupport`, `UserAttentionService → HeadlessUserAttentionService`. `headlessViewModelModule() = module {}`.

### 2.8 Concurrency primitives & memory/GC

- Dispatchers (`shared:dm/utils/DispatcherUtils.desktop.kt`): `ioDispatcher = Dispatchers.IO`, `mainDispatcher = Dispatchers.Main` (Swing via coroutines-swing), `cpuDispatcher = Dispatchers.Default`.
- `GlobalCoroutineScope` (`app:cm/utils/GlobalCoroutineScope.kt`): `mainCoroutineDispatcher`, `ioCoroutineDispatcher`, `cpuCoroutineDispatcher` scopes via `namedScope(dispatcher, name)` = `CoroutineScope(dispatcher + SupervisorJob() + loggingExceptionHandler(name))`.
- Locks: `StripedMutex` (per-key coroutine mutex) used for per-paste/per-hash/per-peer serialization; `createPlatformLock()`; `SqlSyncRuntimeInfoDao.writeMutex` serializes all SyncRuntimeInfo writes (fix for SQLITE_BUSY #3994).
- Daemon threads: `LinuxNetworkStateMonitor` (netlink), `WaylandClipboardMonitor` (2 threads), `WindowsPopupMenu` message loop — all `isDaemon = true`.
- Memory caps: Coil `MemoryCache` 256 MiB; Caffeine `FilesIndex` cache `maximumSize(1000)`, `expireAfterWrite(5 min)` (`app:dm/paste/DesktopCacheManager.kt:18-23`).
- GC: `-XX:+ExplicitGCInvokesConcurrent` (see §1.6). No `-Xmx` set in `initJvmArgs` → JBR default heap ergonomics. No explicit `System.gc()` calls in app code (grep).

### 2.9 Environments & paths decision

`AppEnv { PRODUCTION, BETA, DEVELOPMENT, TEST }` from `-DappEnv`, defaulting to **PRODUCTION** when missing/invalid (`app:dm/utils/AppEnvUtils.desktop.kt`). Version string: DEVELOPMENT `2.3.2-dev`, TEST `-test`, BETA `-beta`, optional `-<prerelease>` from properties (`app:dm/app/DesktopAppInfoFactory.kt:45-78`). `AppInfo(appInstanceId, appVersion, appRevision, userName = basename(user.home), pairingVersion)`.

`DevConfig` (`app:dm/config/DevConfig.kt`) reads optional `development.properties` (excluded from non-DEVELOPMENT jars, `app/build.gradle.kts:516-520`); template: `pasteAppPath=.`, `pasteUserPath=.user`, `pairingV3InteropEnabled=false`; also `marketingMode`, `cliBinaryPath`.

---

## 3. Complete Database Schema (SQLDelight 2.4.1 / SQLite)

### 3.1 Inventory

All SQL lives in **one SQLDelight database** named `Database` (package `com.crosspaste`), generated from 6 `.sq` files + 7 `.sqm` migrations in `sq/` (`shared/build.gradle.kts:27-34`). There are no other `.sq/.sqm` files in the repository.

| File | Lines | Tables / objects |
|---|---|---|
| `sq/PasteDatabase.sq` | 465 | `PasteDataEntityFts` (FTS5), `PasteDataEntity`, `PastePullCursorEntity`, `PasteRemoteCursorEntity`, `PastePendingReceiveEntity`, 3 triggers, 7 indexes |
| `sq/TagDatabase.sq` | 69 | `TagEntity`, `PasteTagEntity`, 1 index |
| `sq/PasteTaskDatabase.sq` | 48 | `PasteTaskEntity` |
| `sq/SyncRuntimeInfoDatabase.sq` | 101 | `SyncRuntimeInfoEntity` |
| `sq/SecureDatabase.sq` | 16 | `CryptPublicKey` |
| `sq/PluginDatabase.sq` | 20 | `PluginStateEntity` |
| `sq/migrations/1.sqm … 7.sqm` | 16/13/4/5/15/7/18 | see §3.6 |

Schema version = highest migration + 1 = **8**. Physical file: `<storage>/data/crosspaste.db` (+ `-wal`, `-shm`) (`app:dm/db/DesktopDriverFactory.kt:16,23`).

### 3.2 Driver, pool & PRAGMAs

**Desktop (JVM)** — `DesktopDriverFactory` (`app:dm/db/DesktopDriverFactory.kt`):

| Setting | Value | Line |
|---|---|---|
| JDBC URL | `jdbc:sqlite:<UserDataPathProvider.resolve("crosspaste.db", DATA)>` | 23-27 |
| Driver | `org.sqlite.JDBC` | 29 |
| Pool | HikariCP `maximumPoolSize=10`, `minimumIdle=2`, `isAutoCommit=true`, `poolName="CrossPastePool"` | 30-33 |
| `journal_mode` | `WAL` (as data-source property — comment: multi-statement `connectionInitSql` silently ran only the first statement, leaving `busy_timeout` at 3 s → SQLITE_BUSY) | 35-40 |
| `synchronous` | `NORMAL` | 41 |
| `busy_timeout` | `10000` ms | 42 |
| `transaction_mode` | `IMMEDIATE` ("Every transaction here writes… waits on busy_timeout instead of failing with SQLITE_BUSY_SNAPSHOT") | 43-47 |
| `foreign_keys` | **not set → OFF** (sqlite default). Confirmed by comment `sq/TagDatabase.sq:57-58` and `sq/migrations/4.sqm:1-2` | — |
| Encryption | **None.** No SQLCipher, no `PRAGMA key`, no `cipher_*` (repo-wide grep returned only unrelated `MAX_CIPHER_OVERHEAD` in network code) | — |

Custom `HikariSqliteDriver extends JdbcDriver` (`app:dm/db/HikariSqliteDriver.kt`): borrows a pooled connection per statement (`getConnection() = dataSource.connection`), keeps its own `linkedMapOf<String, MutableSet<Query.Listener>>` for SQLDelight Flow invalidation (synchronized), and exposes `getVersion()`/`setVersion()` via `PRAGMA user_version`.

Migration routine (`DesktopDriverFactory.migrateIfNeeded`, 59-77): inside one transaction: `version = PRAGMA user_version`; `if (version == 0) Schema.create(driver)`; `if (version < Schema.version) { Schema.migrate(driver, version, Schema.version); setVersion(Schema.version) }`. Note: on a fresh DB this runs `create` **and then** migrations 1→8; it is safe only because every `.sqm` is idempotent (`IF NOT EXISTS`, `INSERT OR IGNORE`, guarded inserts).

**Native (K/N, not used by CLI)** — `NativeDriverFactory` (`shared/src/nativeAppMain/kotlin/com/crosspaste/db/NativeDriverFactory.kt`): `NativeSqliteDriver(Database.Schema, "$dbPath/crosspaste.db", busyTimeout=10000)`, then `PRAGMA journal_mode=WAL`, `PRAGMA synchronous=NORMAL`.

**Column adapter**: only `Int2LongAdapter : ColumnAdapter<Int, Long>` applied to `PasteTaskEntity.taskType` and `.status` (`shared:cm/db/Int2LongAdapter.kt`, `shared:cm/db/DriverFactory.kt:17-23`). `AS Boolean` columns use SQLDelight's built-in boolean mapping (`import kotlin.Boolean`).

### 3.3 Tables (DDL as shipped)

#### 3.3.1 `PasteDataEntity` (`sq/PasteDatabase.sq:9-23`) — one row per clipboard capture / received paste

| Column | Type | Constraints / default | Meaning |
|---|---|---|---|
| `id` | INTEGER | **PRIMARY KEY AUTOINCREMENT NOT NULL** | local paste id (never reused → per-paste dirs safe) |
| `appInstanceId` | TEXT | NOT NULL | originating device id (local or remote peer) |
| `favorite` | INTEGER AS Boolean | NOT NULL | **legacy**; migrated to "Favorite" tag by `2.sqm`, still written (`false`) |
| `pasteAppearItem` | TEXT | nullable | JSON of the **primary** `PasteItem` (first after `SortPlugin`) |
| `pasteCollection` | TEXT | NOT NULL | JSON array of the *remaining* items' stored JSON strings |
| `pasteType` | INTEGER | NOT NULL DEFAULT -1 | `PasteType.type` (-1 invalid, 0 text, 1 url, 2 html, 3 file, 4 image, 5 rtf, 6 color) |
| `source` | TEXT | nullable | source app name (e.g. "Safari") |
| `size` | INTEGER | NOT NULL | sum of item sizes (bytes) |
| `hash` | TEXT | NOT NULL | hash of the primary item (MurmurHash3-128 hex; color = color int string) |
| `createTime` | INTEGER | NOT NULL | epoch ms (display/sort clock; can be bumped by "paste to top") |
| `pasteSearchContent` | TEXT | nullable | pre-tokenized, space-joined search text (source + item text) |
| `pasteState` | INTEGER | NOT NULL DEFAULT 0 | `-1 DELETED` (tombstone), `0 LOADING`, `1 LOADED` (`core:cm/paste/PasteState.kt`) |
| `remote` | INTEGER AS Boolean | NOT NULL | received from another device |

Indexes (`sq/PasteDatabase.sq:68-76`):

| Index | Columns | Partial predicate | Purpose |
|---|---|---|---|
| `IdxPasteDataInstanceStateId` | `(appInstanceId, pasteState, id)` | — | per-peer sync/pull queries (added by `7.sqm`) |
| `IdxPasteDataStateCreateTime` | `(pasteState, createTime)` | — | clean-time scans |
| `IdxPasteDataFavorite` | `(favorite)` | `WHERE pasteState != -1` | legacy |
| `IdxPasteDataHashType` | `(hash, pasteType)` | `WHERE pasteState != -1` | dedup probes (queries repeat `pasteState != -1` literally so planner can use it) |
| `IdxPasteDataInstancePasteId` | `(appInstanceId)` | `WHERE pasteState != -1` | |
| `IdxPasteDataType` | `(pasteType)` | `WHERE pasteState != -1` | type filter |
| `IdxPasteDataActiveCreateTime` | `(createTime, id)` | `WHERE pasteState != -1` | history list walks index and stops at LIMIT (`5.sqm`, #5135) |

#### 3.3.2 `PasteDataEntityFts` — FTS5 external-content table (`sq/PasteDatabase.sq:3-7`)

```sql
CREATE VIRTUAL TABLE IF NOT EXISTS PasteDataEntityFts USING fts5(
    pasteSearchContent, content=PasteDataEntity, content_rowid=id);
```
- Default FTS5 tokenizer (`unicode61`) — CJK/word splitting is done **in Kotlin before insert** with ICU4J `BreakIterator.getWordInstance(Locale.ROOT)` (`app:dm/paste/DesktopSearchContentService.kt:31-47`), tokens joined by spaces, so unicode61 effectively tokenizes ICU words.
- Triggers (`sq/PasteDatabase.sq:47-66`):
  - `PasteDataEntityAI AFTER INSERT` → `INSERT INTO PasteDataEntityFts(rowid, pasteSearchContent) VALUES (new.id, new.pasteSearchContent)`.
  - `PasteData_AD AFTER DELETE` → FTS `'delete'` command with `old.id, old.pasteSearchContent`.
  - `PasteData_AU AFTER UPDATE OF pasteSearchContent … WHEN old.pasteSearchContent IS NOT new.pasteSearchContent` → delete + reinsert (re-created by `5.sqm` so `createTime`/`pasteState` updates no longer re-tokenize).
- Tombstoned rows (`pasteState=-1`) stay in FTS until physical delete; all queries filter `pasteState != -1`.

#### 3.3.3 `PastePullCursorEntity` (`sq/PasteDatabase.sq:25-28`, `3.sqm`)
| Column | Type | |
|---|---|---|
| `appInstanceId` | TEXT | PRIMARY KEY NOT NULL |
| `maxCreateTime` | INTEGER | NOT NULL — legacy time-based pull cursor per peer; upsert keeps `MAX()` |

#### 3.3.4 `PasteRemoteCursorEntity` (`sq/PasteDatabase.sq:31-36`, `7.sqm`)
| Column | Type | |
|---|---|---|
| `appInstanceId` | TEXT | PRIMARY KEY NOT NULL |
| `remotePasteId` | INTEGER | NOT NULL — highest fully-received remote paste **id** per peer. Comment: "Remote IDs are independent of local display timestamps. Never migrate the old time cursor into this table: it belongs to a different clock domain." Upsert keeps `MAX()`. |

#### 3.3.5 `PastePendingReceiveEntity` (`sq/PasteDatabase.sq:38-45`, `7.sqm`)
| Column | Type | |
|---|---|---|
| `appInstanceId` | TEXT | NOT NULL, PK part |
| `remotePasteId` | INTEGER | NOT NULL, PK part |
| `localPasteId` | INTEGER | nullable — bound local row / download task |
PK `(appInstanceId, remotePasteId)`. "Outstanding receives keep a newer completed ID from hiding a failed or unfinished file receive."

#### 3.3.6 `TagEntity` / `PasteTagEntity` (`sq/TagDatabase.sq:1-16`, `1.sqm`)
| Table | Column | Type | Constraints |
|---|---|---|---|
| `TagEntity` | `id` | INTEGER | PK AUTOINCREMENT NOT NULL |
| | `name` | TEXT | NOT NULL |
| | `color` | INTEGER | NOT NULL (ARGB long, e.g. `0xFFFF3B30`) |
| | `sortOrder` | INTEGER | NOT NULL DEFAULT 0 |
| `PasteTagEntity` | `pasteId` | INTEGER | NOT NULL, FK → `PasteDataEntity(id)` ON DELETE CASCADE (**not enforced**) |
| | `tagId` | INTEGER | NOT NULL, FK → `TagEntity(id)` ON DELETE CASCADE (**not enforced**) |
| | PK | | `(pasteId, tagId)` |
Index `IdxPasteTagTagId ON PasteTagEntity(tagId)`. Tag palette (`core:cm/paste/PasteTag.kt`): `0xFFFF3B30, 0xFFFF9500, 0xFFFFCC00, 0xFF4CD964, 0xFF007AFF, 0xFFAF52DE, 0xFFFF2D55, 0xFF8E8E93`; `getColor(sortOrder) = colors[sortOrder % 8]`.

#### 3.3.7 `PasteTaskEntity` (`sq/PasteTaskDatabase.sq:3-11`)
| Column | Type | Constraints |
|---|---|---|
| `taskId` | INTEGER | PK AUTOINCREMENT NOT NULL |
| `pasteDataId` | INTEGER | nullable (null for global tasks: clean) |
| `taskType` | INTEGER AS Int | NOT NULL (`Int2LongAdapter`) |
| `status` | INTEGER AS Int | NOT NULL (0 PREPARING, 1 EXECUTING, 2 SUCCESS, 3 FAILURE) |
| `createTime` | INTEGER | NOT NULL |
| `modifyTime` | INTEGER | NOT NULL |
| `extraInfo` | TEXT | NOT NULL — JSON of sealed `PasteTaskExtraInfo` |
No indexes besides PK (cleanup queries scan on `status, modifyTime`).

#### 3.3.8 `SyncRuntimeInfoEntity` (`sq/SyncRuntimeInfoDatabase.sq:3-23`) — paired/known devices
| Column | Type | Constraints |
|---|---|---|
| `appInstanceId` | TEXT | PK NOT NULL |
| `appVersion`, `userName`, `deviceId`, `deviceName`, `platformName`, `platformArch` | TEXT | NOT NULL |
| `platformBitMode` | INTEGER | NOT NULL |
| `platformVersion` | TEXT | NOT NULL |
| `hostInfo` | TEXT | NOT NULL (JSON list of host addresses) |
| `port` | INTEGER | NOT NULL |
| `noteName` | TEXT | nullable (user alias) |
| `connectNetworkPrefixLength` | INTEGER | nullable |
| `connectHostAddress` | TEXT | nullable |
| `connectState` | INTEGER | NOT NULL |
| `allowSend` | INTEGER AS Boolean | NOT NULL DEFAULT 1 |
| `allowReceive` | INTEGER AS Boolean | NOT NULL DEFAULT 1 |
| `createTime`, `modifyTime` | INTEGER | NOT NULL |

#### 3.3.9 `CryptPublicKey` (`sq/SecureDatabase.sq:1-4`) — trusted peer keys (plaintext)
| Column | Type | |
|---|---|---|
| `appInstanceId` | TEXT | PK NOT NULL |
| `serialized` | BLOB | NOT NULL — serialized peer public key(s) via `SecureKeyPairSerializer` |

#### 3.3.10 `PluginStateEntity` (`sq/PluginDatabase.sq:6-12`, `6.sqm`)
| Column | Type | |
|---|---|---|
| `id` | TEXT | PK NOT NULL (manifest id) |
| `version` | TEXT | NOT NULL (version user consented to) |
| `enabled` | INTEGER AS Boolean | NOT NULL DEFAULT 0 |
| `source` | TEXT | NOT NULL (`PluginState.SOURCE_LOCAL`) |
| `installedAt` | INTEGER | NOT NULL |
Effective enablement: `state != null && state.enabled && state.version == manifest.version` (`app:cm/plugin/PluginRepository.kt:139`) → a plugin version bump requires re-consent.

### 3.4 ER overview

```mermaid
erDiagram
  PasteDataEntity ||--o{ PasteTagEntity : "pasteId (FK not enforced)"
  TagEntity ||--o{ PasteTagEntity : "tagId (FK not enforced)"
  PasteDataEntity ||--|| PasteDataEntityFts : "rowid = id (triggers)"
  PasteDataEntity ||--o{ PasteTaskEntity : "pasteDataId (logical)"
  SyncRuntimeInfoEntity ||--o| CryptPublicKey : "appInstanceId (logical)"
  SyncRuntimeInfoEntity ||--o| PasteRemoteCursorEntity : "appInstanceId"
  SyncRuntimeInfoEntity ||--o| PastePullCursorEntity : "appInstanceId"
  SyncRuntimeInfoEntity ||--o{ PastePendingReceiveEntity : "appInstanceId"
  PastePendingReceiveEntity }o--o| PasteDataEntity : "localPasteId"
```

### 3.5 Query catalog

#### `PasteDatabase.sq`
| Label | Shape |
|---|---|
| `createPasteDataEntity` | INSERT 12 cols |
| `getLastId` | `SELECT last_insert_rowid()` |
| `getBatchPasteData` | `id > :id AND pasteState != -1 ORDER BY id ASC LIMIT :limit` |
| `getBatchExportPasteData` / `getExportNum` | + `pasteType IN :types` + optional `EXISTS(PasteTagEntity)` when `:onlyTagged` |
| `getPasteData` | `id = :id AND pasteState IN :states` |
| `filterExistingIds` | `id IN :ids AND pasteState != -1` |
| `getPasteDataListLimit` | active, `ORDER BY createTime DESC, id DESC LIMIT ?` |
| `getLatestLoadedPasteData` | `pasteState = 1 … LIMIT 1` |
| `queryNoTag` | active & untagged ids, newest first, LIMIT (bulk "clear all except tagged") |
| `queryByCleanTime` | `createTime < :cleanTime AND pasteState = 1 AND (:pasteType IS NULL OR pasteType = :pasteType) AND NOT EXISTS(tag) ORDER BY createTime ASC LIMIT :limit` ("Only finished rows: deleting a LOADING row mid-receive orphans the files") |
| `getRemoteLoadingPasteIds` | `remote = 1 AND pasteState = 0` |
| `markDeletePasteData` | `UPDATE … SET pasteState = -1 WHERE id IN :ids` |
| `deletePasteData` | physical `DELETE … WHERE id IN :ids` |
| `getSize` / `getTaggedSize` / `getMinCreateTime` / `getSizeByTimeLessThan` | aggregates over active rows |
| `getOldestUntaggedCreateTimeAndSize` | keyset pagination `(createTime > :afterTime OR (createTime = :afterTime AND id > :afterId))` ORDER BY createTime, id LIMIT |
| `getSameHashPasteDataIds` | `hash=:hash AND pasteType=:pasteType AND pasteState != -1 AND pasteState = 1 AND createTime > :createTime AND id != :id AND NOT EXISTS(tag) AND EXISTS(probe row :id still LOADED)` |
| `getRecentSameHashLocalPasteId` | `hash, pasteType, pasteState=1, remote=0, createTime BETWEEN (min,max) exclusive, id != :id LIMIT 1` |
| `simpleSearch` / `simpleSearchAsc` | active + optional local/remote filter by `appInstanceId` + `(:filterByPasteType OR pasteType IN ?)` + optional tag EXISTS; fixed `ORDER BY createTime DESC/ASC, id` so `IdxPasteDataActiveCreateTime` replaces the sort; `LIMIT :number` |
| `complexSearch` | JOIN `PasteDataEntityFts` `MATCH (:searchQuery)` + same filters; `ORDER BY CASE WHEN :sort THEN createTime ELSE -createTime END DESC` |
| `searchBySource` / `searchByAllMatch` | exact source / exact type+content |
| `updatePasteDataState`, `updateCreateTime` | |
| `updatePasteContent` | optimistic-concurrency edit: `WHERE id AND pasteState = 1 AND hash = :expectedHash AND pasteAppearItem = :expectedPasteAppearItem AND pasteCollection = :expectedPasteCollection`; `size = size + :addedSize` |
| `updatePasteAppearItemGuarded` | same guard without collection (metadata edits; "Hash alone is insufficient because metadata such as title and name is excluded from several item hashes") |
| `updatePasteDataToLoaded` | sets appear item, collection, `pasteState=1`, type, search content, size, hash |
| `updateRemotePasteDataWithFile` | rewrites item JSON after rename-on-conflict |
| `getActiveCount`, `getDistinctSources` (local only), `getRecentPasteDataByAppInstanceId`, `getRecentPasteDataAfterByCreateTime`, `getRecentPasteDataAfterRemoteId`, `getMaxCreateTimeByRemoteAppInstanceId` | sync/pull support |
| `getPastePullCursorMaxCreateTimes`, `upsertPastePullCursorMaxCreateTime` (`ON CONFLICT … MAX`), `deletePastePullCursor` | legacy time cursor |
| `getRemotePasteCursors`, `upsertRemotePasteCursor` (`MAX`), `getRemotePasteCursor`, `deleteRemotePasteCursor` | id cursor |
| `getPendingPasteReceives`, `reservePasteReceive` (`INSERT OR IGNORE`), `bindPasteReceive`, `completePasteReceive`, `deletePendingPasteReceives`, `getPendingReceivesByLocalIds` | receive ledger |
| `change` | `SELECT changes()` (used to detect whether guarded UPDATEs applied) |

#### `TagDatabase.sq`
`createTag`, `pinPasteTag`, `pinPasteTagIgnore` (`INSERT OR IGNORE`), `unPinPasteTag`, `getPasteTags`, `countTagsForPastes` (`GROUP BY tagId`), `isPinnedPasteTag`, `getAllTags ORDER BY sortOrder ASC`, `updateTagName`, `updateTagColor`, `updateTagSortOrder`, `deleteTag`, `deletePasteTagsByTagId`, `deletePasteTagsByPasteIds` (manual cascade because FKs are off), `maxSortOrder` (`IFNULL(MAX(sortOrder),0)`), `getLastId`.

#### `PasteTaskDatabase.sq`
`createTask`, `getLastId`, `getTask`, `executingTask (status, modifyTime)`, `finishTask`, `finishTaskWithExtraInfo`, `cleanSuccess` (`status = 2 AND modifyTime <= :time`), `cleanFail` (`status = 3 AND modifyTime <= :time`). **No query selects tasks by status for replay.**

#### `SyncRuntimeInfoDatabase.sq`
`createSyncRuntimeInfo` (16 cols), `getAllSyncRuntimeInfos ORDER BY createTime DESC`, `getSyncRuntimeInfo`, `updateSyncInfo` (with `port = CASE WHEN ? != 0 THEN ? ELSE port END`, `connectState = CASE WHEN ? >= 0 THEN ? ELSE connectState END`), `updateConnectInfo`, `updateAllowReceive`, `updateAllowSend`, `updateNoteName`, `deleteSyncRuntimeInfo`, `change`.

#### `SecureDatabase.sq`
`saveCryptPublicKey` (`INSERT OR REPLACE`), `checkKeyExists` (`SELECT EXISTS(...) AS isExist`), `deleteCryptPublicKey`, `getSerialized`.

#### `PluginDatabase.sq`
`getAllPluginStates`, `upsertPluginState` (`ON CONFLICT(id) DO UPDATE SET version, enabled`).

### 3.6 Migrations

| File | DDL/DML | Purpose |
|---|---|---|
| `1.sqm` | create `TagEntity`, `PasteTagEntity` (+FKs), `IdxPasteTagTagId` | tags/collections |
| `2.sqm` | `INSERT INTO TagEntity('Favorite', 4278218495 /*0xFF007AFF*/, max(sortOrder)+1)` if absent and any active favorites; `INSERT OR IGNORE INTO PasteTagEntity` for every `favorite=1` | favorite flag → tag |
| `3.sqm` | create `PastePullCursorEntity` | catch-up pull |
| `4.sqm` | `DELETE FROM PasteTagEntity WHERE tagId NOT IN TagEntity OR pasteId NOT IN PasteDataEntity` | clean orphan links (FKs never enabled) |
| `5.sqm` | create `IdxPasteDataActiveCreateTime`; drop & recreate `PasteData_AU` with `UPDATE OF pasteSearchContent … WHEN changed` | perf (#5135) |
| `6.sqm` | create `PluginStateEntity` | plugin consent |
| `7.sqm` | create `PasteRemoteCursorEntity`, `PastePendingReceiveEntity`, `IdxPasteDataInstanceStateId` | id-based remote cursors |

Historic: v1.1.2 migrated **Realm → SQLDelight** as a non-backward-compatible break; old Realm files left untouched (`CHANGELOG.md:2241-2243`).

### 3.7 DAO / repository patterns

- All DAOs in `shared:cm/db/**`; suspend functions wrap queries in `withContext(ioDispatcher)`; `*Block` variants are synchronous for use inside transactions.
- **Two-phase delete**: `markDelete*` sets `pasteState=-1` and, **in the same transaction**, creates `DELETE_PASTE_TASK` rows via `TaskSubmitter`; the task later calls `SqlPasteDao.deletePasteData(id)` which `PasteData.clear(userDataPathProvider)` (deletes owned files, not ref files), then in a transaction deletes `PasteTagEntity` links and the row (`shared:cm/db/paste/SqlPasteDao.kt:158-244`). Batch variant loops 50 ids per transaction (`markDeleteBatchNum = 50L`).
- **Receipt settlement**: when deleting a row that was a pending receive, `settleDeletedReceipts` upserts the remote id cursor and clears the pending record (190-195).
- **Search**: `createSearchPasteQuery` chooses `complexSearch` (FTS) when there are terms else `simpleSearch[Asc]`; when the type list is empty it passes `filterByPasteType=true` and a dummy `[-1]` list because SQLDelight `IN` requires non-empty (408-464). Flow variants use `asFlow().map { executeAsList() }` and fall back to an unfiltered query on error.
- **Size-threshold cutoff**: `findCleanTimeByCumulativeSize(target)` pages oldest untagged rows 500 at a time, accumulating `size` until ≥ target, returning that row's `createTime` (383-406).
- `SqlSyncRuntimeInfoDao` serializes writes with a `Mutex` (`writeMutex`).
- `GeneralSecureStore` caches `SecureMessageProcessor` per peer in a `ConcurrentMap`, guarded by `StripedMutex` keyed by `appInstanceId` (`app:cm/secure/GeneralSecureStore.kt`).
- Mapping: `PasteData::mapper` turns rows into `PasteData` (`PasteItem.fromStoredJson` dispatches on JSON field `"type"` → `ColorPasteItem/FilesPasteItem/HtmlPasteItem/ImagesPasteItem/RtfPasteItem/TextPasteItem/UrlPasteItem`, `core:cm/paste/item/PasteItem.kt:24-35`); a tolerant parser skips invalid items rather than failing the row.

### 3.8 Key material & "secure" storage (relationship to SecureDatabase)

| Platform | Own key-pair file | Protection | Code |
|---|---|---|---|
| macOS | `<pasteUserPath>/encrypt/secure.data` | AES-256 (`AES/CBC/PKCS5Padding`) with key stored in **Keychain** under service `crosspaste-<APPENV>-<appInstanceId>`, account `userName` | `app:dm/secure/MacosSecureStoreFactory.kt:31-80`, `app:dm/utils/EncryptUtils.kt:14-54` |
| Windows | same path | **DPAPI** (`WindowDapiHelper.encryptData`), throws if DPAPI fails | `WindowsSecureStoreFactory.kt` |
| Linux | same path | none beyond **POSIX `rw-------`** | `LinuxSecureStoreFactory.kt:47-52` |

Key pair = ECDSA P-256 (signing) + ECDH P-256 (encryption) generated via cryptography-kotlin (`core:cm/utils/CryptographyUtils.kt:23-32`). If decode/decrypt fails the file is **deleted and regenerated**. Peer public keys live in `CryptPublicKey` (plaintext BLOB).

---

## 4. Blob / File Storage, Content Hashing, Deduplication & Eviction

### 4.1 Two roots: "user/config path" vs "storage (data) path"

| Concept | Provider | Resolves |
|---|---|---|
| **pasteUserPath** (config, logs, keys, modules, lock) | `AppPathProvider` → `Macos/Windows/Linux/DevelopmentAppPathProvider` (`app:dm/path/DesktopAppPathProvider.kt`) | fixed per OS |
| **storage path** (DB + blobs) | `UserDataPathProvider.getUserDataPath()` (`shared:cm/path/UserDataPathProvider.kt:336-341`) | `useDefaultStoragePath ? PlatformUserDataPathProvider.getUserDefaultStoragePath() : config.storagePath` |
| pasteAppPath / pasteAppJarPath / pasteAppExePath | from `compose.application.resources.dir` system property (Conveyor launcher) | install dir / payload / JVM native-lib dir |

Default locations:

| OS | pasteUserPath | default storage path | pasteAppExePath (natives incl. libcrypto) |
|---|---|---|---|
| macOS | `~/Library/Application Support/CrossPaste` (auto-created) | same | `<App>.app/Contents/runtime/Contents/Home/lib` |
| Windows | `%USERPROFILE%\.crosspaste` | same | `<install>\bin` (exe `CrossPaste.exe`) |
| Linux | `~/.local/share/.crosspaste` | same (one-time migration from typo dir `~/.local/shard/.crosspaste`, move→copy fallback; `app:dm/path/DesktopUserDataPathProvider.kt:110-153`) | `/usr/lib/crosspaste/lib/runtime/lib` |
| Development | `app/.user` (DevConfig `pasteUserPath=.user`, relative to `user.dir`) | same | `app/resources/<platform-arch>` |
| Test | mocked; storage = `createTempDirectory(".crosspaste")` | | |

`PlatformUserDataPathProvider.CROSSPASTE_DIR_NAME = ".crosspaste"`.

### 4.2 Directory layout

Under **pasteUserPath** (`DesktopPathProvider.resolve`, `app:dm/path/DesktopAppPathProvider.kt:40-65`; `AppFileType.USER/LOG/ENCRYPT/MODULE`):

```
<pasteUserPath>/
├── appConfig.json                       # DesktopAppConfig JSON (atomic write; .corrupt on parse failure)
├── .metadata                            # {"appInstanceId": "..."} device identity
├── app.lock                             # single-instance FileLock; absence ⇒ firstLaunch
├── crosspaste.pid                       # PID (read by Windows native-messaging bridge via %~dp0)
├── notifications.json                   # NotificationCenter persistence
├── shortcut-keys.properties             # user shortcut overrides (defaults in resources/shortcut_keys/<OS>.properties)
├── jvm-system-properties.properties     # optional allow-listed JVM overrides
├── native-messaging-host.sh | .bat      # Chrome native-messaging bridge script
├── update/ (Windows portable zip only)  # staging/, backup/, *.source, *.etag, ready.properties, apply-update.log, apply-update.failed
├── logs/  crosspaste.log, crosspaste.log.<yyyy-MM-dd>.log (7 days, 10 MB cap), restart.log, startup-failure.log
├── encrypt/ secure.data                 # own key pair (Keychain-AES / DPAPI / chmod 600)
└── module/<moduleId>/…                  # OCR traineddata (downloaded)
```

Under **storage path** (`UserDataPathProvider.resolve`, `shared:cm/path/UserDataPathProvider.kt:54-86`):

| `AppFileType` | Sub-dir | Content |
|---|---|---|
| DATA | `data/` | `crosspaste.db`, `-wal`, `-shm` |
| IMAGE | `images/` | `<appInstanceId>/<yyyy-MM-dd>/<pasteId>/<name>.png|jpg|…`; video thumbnails `video_thumbnail_<name>.png` (200×200) beside the file |
| FILE | `files/` | `<appInstanceId>/<yyyy-MM-dd>/<pasteId>/<name>` (copied files/dirs) |
| OPEN_GRAPH | `opengraph/` | `<appInstanceId>/<date>/<id>/openGraphImage-<hash>.png` (legacy `openGraphImage.png`) |
| ICON | `icons/` | source-app icons `<appInstanceId>/<source>.png` (fallback `<source>.png`) |
| FAVICON | `favicon/` | `<host>.ico` |
| FILE_EXT_ICON | `file_ext_icons/` | `<ext>.png` |
| HTML | `html/` | **legacy only** (HTML now inline JSON; still in migration list) |
| RTF | `rtf/` | **legacy only** |
| VIDEO | `videos/` | reserved (migration list) |
| TEMP | `temp/` | downloads, import/export staging; **deleted recursively on every shutdown** (`cleanTemp`) |
| MARKETING | `marketing/` | dev marketing fixtures (`data.zip`) |
| PLUGIN | `plugins/` | process plugins (`<dir>/manifest.json`, scripts, `.bundled` marker) |
| USER (via UserDataPathProvider) | root | `cli-endpoint.json` (and `cli.sock` on Windows) |

Path relative format: `FileUtils.createPasteRelativePath(coord, name) = "<appInstanceId>/<yyyy-MM-dd from createTime>/<id>/<fileName>"` (`shared:cm/utils/FileUtils.kt:102-118`). All path components from peers/imports are validated: non-empty, not `.`/`..`, no `/ \ :`, NUL, control chars 1–31, DEL; resolved path must stay directly under its parent (`UserDataPathProvider.kt:312-334`). CLI POSIX socket: `${java.io.tmpdir}/crosspaste-<user>/…` chmod 700 with owner check (fail-closed) (`app:dm/cli/CliServer.kt:243-290`).

### 4.3 Where each payload type is stored

| Type | Storage | Size accounting |
|---|---|---|
| Text, URL, HTML, RTF, Color | **inline in SQLite** — `PasteItem` JSON (`text`, `url`, `html`, `rtf` fields) in `pasteAppearItem`/`pasteCollection` | `size` field = byte length (color = 8) |
| Image (from clipboard bitmap) | written by `DesktopImageTypePlugin` via `ImageHandler.writeImage(image, ext, path)` to `images/…`; name from HTML `<img>` or `UUID.png`; default ext **png** (`app:dm/paste/plugin/type/DesktopImageTypePlugin.kt:105-147`) | file size |
| File(s) copied | `DesktopFilesTypePlugin`: **copy** into `files/…` unless total > `maxBackupFileSize` (32 MB) or the file is already inside CrossPaste storage → then **reference in place** (`basePath = parent dir`, "ref files") (`DesktopFilesTypePlugin.kt:98-152`) | file tree size |
| Remote received file > `maxBackupFileSize` or drag-and-drop flagged | written to **large-file destination** (`largeFileDestinationPath`, default system Downloads) with conflict renaming `big(1).apk` (`PasteReleaseService.bindFilePasteForReceive`, `UserDataPathProvider.resolve(...)`) | |
| Open Graph image | `opengraph/…openGraphImage-<hash>.png` | |

`FilesPasteItem`/`ImagesPasteItem` fields: `identifiers, count, hash, size, basePath?, fileInfoTreeMap: Map<String, FileInfoTree>, relativePathList, extraInfo?` (`core:cm/paste/item/FilesPasteItem.kt:25-33`). `FileInfoTree` = `SingleFileInfoTree(size, hash)` or `DirFileInfoTree` (sorted children).

### 4.4 Hashing

| What | Algorithm | Code |
|---|---|---|
| Byte payloads (text/html/rtf/url bytes) | **MurmurHash3 x64 128-bit**, seed `CROSS_PASTE_SEED = 13043025u`, output 32 lowercase hex chars; empty input → `""` | `core:cm/utils/CodecsUtils.kt:8-31`, `core:cm/utils/MurmurHash3.kt:165` |
| Files | `StreamingMurmurHash3(13043025)` over 80 KiB buffers (`fileBufferSize = 8192*10`) | `shared:cm/utils/FileUtils.kt:197-214`, `shared:dm/utils/FileUtils.desktop.kt:18` |
| Directory / multi-file item | `hashByArray(child hashes in name order)` = hash of concatenated hash strings | `core:cm/paste/item/CreatePasteItemHelper.kt:45,105` |
| Color | `hash = color.toString()` (ARGB int as decimal) | `CreatePasteItemHelper.kt:19` |
| Row hash | hash of the **first** item after `SortPlugin` | `app:cm/paste/PasteReleaseService.kt:237` |
| Module/OCR/update integrity | SHA-256 | `shared:cm/utils/CodecsUtilsExt.kt:16-28`, `WindowsZipUpdater.kt:693` |
| Pairing SAS | SHA-256 | `CryptographyUtils.computeSAS` |

Hashes are content fingerprints for **dedup and sync identity only**; storage is **not content-addressed** (files live under per-paste directories; identical content in two pastes is stored twice). The only content-addressed artifact is the Open Graph image name.

### 4.5 Deduplication

1. **General (non-file and ref-file pastes)** — `PasteReleaseService.markDeleteSameHash` (`app:cm/paste/PasteReleaseService.kt:108-161`) runs after a paste becomes LOADED, inside one write transaction: `getSameHashPasteDataIds(hash, type, now-1 day, id)` → mark those older rows deleted + delete tasks. Conditions: same `hash` and `pasteType`, LOADED, **created within the last 24 h** (`DateUtils.getOffsetDay(days=-1)`, `SqlPasteDao.kt:257-268`), **untagged**, and the new row still LOADED (prevents two concurrent copies retiring each other). For ref-file items, older rows that **own** any of the referenced canonical paths are kept (#5097).
   - Applies to: text, url, html, rtf, color, and file/image items **only when `isRefFiles()`** (line 267-273). Non-ref file/image pastes skip this (resource-lifecycle guard, #2693).
   - Effect: re-copying the same text "moves it to the top" (new row, old row deleted).
2. **Local image keep-first** — `releaseLocalImageDeduped` (363-432): for local, non-ref images, under `StripedMutex` keyed `"type:hash"`, if a LOADED local row with same hash exists with `createTime` within **±5 s** (`IMAGE_DEDUP_WINDOW = 5.seconds`) the **new** row is discarded (written as loaded then mark-deleted + delete task, never synced). Fixes Windows Snipping Tool writing the clipboard twice 30–90 ms apart (#4798).
3. **Process-plugin `DistinctPlugin`** removes duplicate item types *within one capture* (keeps first per type; clears others' files).
4. Search results additionally `distinctBy { it.id }` (mobile cursor bug guard).

### 4.6 Eviction / retention / GC

`CleanScheduler` (`app:cm/clean/CleanScheduler.kt`): scope `namedScope(ioDispatcher,"CleanScheduler")`; loop `while(isActive) { launch{safeCleanPaste()}; launch{safeCleanTask()}; delay(5.minutes) }` (on loop error `delay(1.minutes)`). Starts immediately at startup.

`CleanPasteTaskExecutor` (`app:cm/task/CleanPasteTaskExecutor.kt:32-89`), only if `enableExpirationCleanup || enableThresholdCleanup`:

| Policy | Rule | Defaults |
|---|---|---|
| Expiration (time) | `markDeleteByCleanTime(now - CleanTime.entries[imageCleanTimeIndex].days, IMAGE_TYPE)` and same for `FILE_TYPE` with `fileCleanTimeIndex`. **Only IMAGE and FILE rows**, LOADED, untagged | `enableExpirationCleanup=true`, both indices `6` → `ONE_WEEK` (7 days) |
| Threshold (size) | `untagged = SUM(size active) - SUM(size tagged)`; if `untagged > maxStorage MB` → `cleanSize = untagged * cleanupPercentage / 100`; find cutoff createTime by cumulative oldest-untagged size; `markDeleteByCleanTime(cutoff)` (all types) | `enableThresholdCleanup=true`, `maxStorage=2048` MB, `cleanupPercentage=20` |
| Count | **none** | — |
| Tagged rows | **never auto-deleted** | — |

`CleanTime` enum (`app:cm/clean/CleanTime.kt`), index → days: 0 ONE_DAY 1, 1 TWO_DAY 2, 2 THREE_DAY 3, 3 FOUR_DAY 4, 4 FIVE_DAY 5, 5 SIX_DAY 6, **6 ONE_WEEK 7**, 7 TWO_WEEK 14, 8 THREE_WEEK 21, 9 ONE_MONTH 30, 10 TWO_MONTH 60, 11 THREE_MONTH 90, 12 FOUR_MONTH 120, 13 FIVE_MONTH 150, 14 HALF_YEAR 182, 15 ONE_YEAR 365.

Note that the size accounting uses the DB `size` column, which for **ref files** counts files CrossPaste doesn't own, and deletion of a ref-file row never deletes the user's file (`PasteItem.clear` skips when `basePath != null`, `shared:cm/paste/item/PasteItemExt.kt:69-84`).

Physical reclamation on delete (`SqlPasteDao.deletePasteData` → `PasteData.clear` + `UserDataPathProvider.deletePasteDirectories`): deletes listed owned files and the whole `<appInstanceId>/<date>/<id>` dir under `files/`, `images/`, `opengraph/` (path-escape checked, `UserDataPathProvider.kt:153-188`); received-but-unfinished large-file slots are deleted via `deleteReceivedFilesOutsideStorage`.

Other GC: task-row purge (§5.6); `temp/` wiped on shutdown; favicon/file-ext/icon caches are **never evicted** (no code found); logs roll daily, keep 7, total cap 10 MB (`app:dm/log/DesktopCrossPasteLogger.kt:50-58`).

### 4.7 Storage migration across locations/versions

- **User-initiated storage relocation**: `DesktopMigration.migration(path)` (`app:dm/path/DesktopMigration.kt`): validate (`directory_not_exist`, `not_a_directory`, `cant_select_child_directory`, `cant_select_parent_directory`, `directory_not_empty` ignoring dot-files, `no_write_permission` via probe file) → copy `data/crosspaste.db` (+ `-wal` if present; `-shm` skipped) and all 12 type dirs (FILE, IMAGE, HTML, RTF, ICON, FAVICON, FILE_EXT_ICON, OPEN_GRAPH, VIDEO, TEMP, MARKETING, PLUGIN) → `updateConfigDurably(["storagePath","useDefaultStoragePath"], [path,false])` → only then delete originals. On failure: wipe copy, rethrow, origin untouched (#5131). App exits with `ExitMode.MIGRATION`.
- Linux `shard`→`share` dir fix (above).
- appInstanceId moved from `appConfig.json` to `.metadata` (§2.2).
- Stored base paths go through `expect encodeStoredPath/decodeStoredPath` (identity on desktop; placeholder on iOS) (`shared:cm/path/StoredPath.kt`).
- Realm→SQLite break at 1.1.2 (no data migration).
- Open Graph images: content-addressed name with legacy fallback (`PasteItemExt.kt:11-27`).

---

## 5. Background Task Queue & Concurrency Model

### 5.1 Task model (`shared:cm/db/task/*`)

`TaskType` (`TaskType.kt`): `UNKNOWN_TASK=-1, SYNC_PASTE_TASK=0, DELETE_PASTE_TASK=1, PULL_FILE_TASK=2, CLEAN_PASTE_TASK=3, HTML_TO_IMAGE_TASK=4 (deprecated), PULL_ICON_TASK=5, RTF_TO_IMAGE_TASK=6 (deprecated), CLEAN_TASK_TASK=7, SWITCH_LANGUAGE_TASK=8, OPEN_GRAPH_TASK=9, DELAYED_DELETE_PASTE_TASK=10`.

`TaskStatus`: `PREPARING=0, EXECUTING=1, SUCCESS=2, FAILURE=3`.

`PasteTaskExtraInfo` sealed (JSON class discriminator via `@SerialName`), each holding `executionHistories: MutableList<ExecutionHistory(startTime, endTime, status, message)>`:

| `@SerialName` | Class | Extra fields |
|---|---|---|
| `base` | `BaseExtraInfo` | — |
| `sync` | `SyncExtraInfo` | `appInstanceId`, `targetAppInstanceIds: Set?`, `seenAppInstanceIds: Set` (relay loop guard), `syncFails: MutableSet<String>` |
| `pull` | `PullExtraInfo` | `id` (remote paste id), `seenAppInstanceIds`, `writePasteboard=true`, `historyPull=false`, `pullChunks: IntArray` (completed chunk bitmap for resume within a run) |
| `delayedDelete` | `DelayedDeleteExtraInfo` | `executeAfter` (epoch ms) |
| `switchLanguage` | `SwitchLanguageInfo` | `language` |

Serialized with `SharedJsonUtils.JSON` (`shared:cm/db/task/SqlTaskDao.kt:13`).

### 5.2 Submission

`TaskSubmitter.submit(block: suspend TaskBuilder.() -> Unit)` (`shared:cm/task/TaskSubmitter.kt`). `DesktopTaskSubmitter` (`app:dm/task/DesktopTaskSubmitter.kt`) creates a fresh `DesktopTaskBuilder`; each `add*` **synchronously inserts a PREPARING row** with `taskDao.createTaskBlock()` (so it can participate in the caller's DB transaction, e.g. mark-delete + delete task atomically), collects ids, then after the block `taskExecutor.submitTasks(ids)`.

Builder gates:
| Method | Creates | Gate |
|---|---|---|
| `addDelayedDeletePasteTask(id, delayMillis)` | DELAYED_DELETE (`executeAfter=now+delay`) | — |
| `addDeletePasteTasks(ids)` | one DELETE per id | — |
| `addPullFileTask(id, remoteId, seen, writePasteboard, historyPull)` | PULL_FILE | — |
| `addSyncTask(id, fileSize, appInstanceId, targets)` | SYNC_PASTE | `appControl.isFileSizeSyncEnabled(fileSize)` |
| `addRelaySyncTask(id, appInstanceId, seen)` | SYNC_PASTE | `enableClipboardRelay` (default false) |
| `addPullIconTask(id, existIconFile)` | PULL_ICON | only if icon missing |
| `addRenderingTask(id, pasteType)` | OPEN_GRAPH | `pasteType.isUrl() && enableUrlPreview` |

Other direct creators: `CleanScheduler` (`taskDao.createTask` + `taskExecutor.submitTask`) for CLEAN_PASTE / CLEAN_TASK; SWITCH_LANGUAGE created on language change.

### 5.3 Executor (`app:cm/task/TaskExecutor.kt`)

```
TaskExecutor(executors, taskDao, maxConcurrentTasks = 10,
             scope = namedScope(cpuDispatcher /*Dispatchers.Default*/, "TaskExecutor"))
taskChannel = Channel<Long>(Channel.UNLIMITED); semaphore = Semaphore(10)
init: scope.launch { for (taskId in taskChannel) { semaphore.acquire(); launch { try { executeTask(taskId) } finally { semaphore.release() } } } }
executeTask: getTask → executingTask(status=1) → executorMap[taskType].executeTask(task, success, fail, retry)
  success(newExtra) → successTask (status=2)
  fail(newExtra, needRetry) → failureTask(status = needRetry ? 0 : 3)
  retry → submitTask(taskId)  (immediate re-enqueue, no delay)
  exception → (CancellationException rethrown so row keeps status) else record FAILURE w/ createFailExtraInfo (itself runCatching)
submitTask: taskChannel.trySend(id) (closed channel during shutdown → warn, row stays persisted)
shutdown(): taskChannel.close(); scope.cancel()
```

- **Ordering**: FIFO channel; up to 10 concurrent; **no priority** classes.
- **Per-resource serialization** inside executors via `StripedMutex` (Delete per pasteId, OpenGraph per pasteId, CleanPaste global `Mutex`).
- **Dispatcher**: executors run on `Dispatchers.Default`; DAO calls hop to `Dispatchers.IO`.

`SingleTypeTaskExecutor.executeTask` (`app:cm/task/SingleTypeTaskExecutor.kt`): `doExecuteTask()` → `SuccessPasteTaskResult(newExtraInfo?)` / `FailurePasteTaskResult(newExtraInfo, needRetry)`; on retry calls `retry()`.

### 5.4 Executors & retry policies

| Executor (file) | Type | What it does | Retry policy |
|---|---|---|---|
| `CleanPasteTaskExecutor` | 3 | expiration + threshold cleanup (§4.6) | retry while `executionHistories.size < 2` |
| `CleanTaskTaskExecutor` | 7 | `cleanSuccess(now-12h)`, `cleanFail(now-3d)` | `< 2` |
| `DelayedDeletePasteTaskExecutor` | 10 | launches `scope.launch { delay(remaining); pasteDao.deletePasteData(id) }` on its **own** `namedScope(cpuDispatcher)`, returns SUCCESS immediately | none |
| `DeletePasteTaskExecutor` | 1 | `StripedMutex(pasteId) { deletePasteData }` | `false` |
| `OpenGraphTaskExecutor` | 9 | `urlRenderingService.render(pasteData)` (fetch page, parse OG, store image) | `false` |
| `PullFileTaskExecutor` | 2 | chunked file pull from peer (`FilePullService.CHUNK_SIZE`), records `pullChunks` | `executionHistories.size < 3` (some paths `false`) |
| `PullIconTaskExecutor` | 5 | fetch source-app icon from peer (≤ `MAX_ICON_SIZE` 4 MiB) | `< 2` |
| `SwitchLanguageTaskExecutor` | 8 | if still current language → `GuidePasteDataService.updateData()` | `false` |
| `SyncPasteTaskExecutor` | 0 | push paste to each eligible peer (target set, allowSend, type toggles, size limits; extension caps `EXTENSION_MAX_FILE_SIZE=1 MiB`, `EXTENSION_MAX_TOTAL_FILE_SIZE=32 MiB`) | `retriableFails.isNotEmpty() && executionHistories.size < 3` |

Retries are **immediate** (`submitTask` again) — no exponential backoff in the task layer (backoff exists separately in the sync/polling layer).

### 5.5 Persistence across restarts — what actually happens

- There is **no startup replay**: no query selects PREPARING/EXECUTING tasks and `TaskExecutor` only consumes ids submitted in the current process. Comment in `PasteReleaseService.discardInterruptedReceives()` confirms pull tasks/push sessions "do not survive a restart, and are deliberately not replayed (#4797)".
- Recovery that does exist: remote LOADING rows are discarded at startup (§2.3 step 6); clean tasks are re-created every 5 min.
- **Gaps** (inferred from code, no sweeper found):
  - Rows left in PREPARING(0)/EXECUTING(1) are **never purged** (`cleanSuccess`/`cleanFail` delete only statuses 2/3) → slow table growth after crashes/quits. `CleanScheduler` comment claims "CleanTaskTaskExecutor cleans up stale tasks", which is only true for terminal statuses.
  - A crash between `markDeletePasteData` (state −1, same transaction as the task row) and task execution leaves a **tombstoned row and its files forever** (no query targets `pasteState = -1` for re-deletion).
  - `DELAYED_DELETE_PASTE_TASK` ("cut" semantics via `SqlPasteDao.cutPasteData`, invoked from the paste context menu with `CUT_UNDO_DELAY_MS = 60_000L`, `app:dm/paste/DesktopPasteMenuService.kt:63,95-107`) completes as SUCCESS before the delay elapses; quitting during the 60 s window leaks the row/files the same way.

### 5.6 Task-table hygiene

`CleanTaskTaskExecutor`: SUCCESS rows older than **12 h**, FAILURE rows older than **3 days** deleted every 5 min (`app:cm/task/CleanTaskTaskExecutor.kt:27-44`).

### 5.7 Async work that is *not* task-based

| Work | Mechanism |
|---|---|
| OCR | on demand from paste context menu (`ExtractTextMenuContributor` → `DesktopOCRModule`, Tesseract via bytedeco) — no task type |
| Video thumbnails | `DesktopVideoThumbnailLoader` (`ConcurrentLoader` + `StripedMutex`), lazily when rendered; 200 px PNG |
| Favicons / file-ext icons / app icons | Coil fetchers + `ConcurrentLoader` caches on disk |
| Clipboard capture | `ClipboardEventPipeline` (`app:dm/paste/ClipboardEventPipeline.kt`): conflated `Channel<Unit>` signal → snapshot worker → bounded event channel → consumer; macOS polls `NSPasteboard.changeCount` every **280 ms** (`MacosPasteboardService.kt:75`); Windows clipboard listener; Linux X11 XFixes / Wayland `ext-data-control-v1`/`wlr-data-control` daemon threads |
| Capture → persist | `PasteCollector.createPrePasteData()` inserts a LOADING row with placeholder items → type plugins write files → `completeCollect()` → `PasteReleaseService.releaseLocalPasteData()` (process plugins, dedup, LOADED, then rendering/sync tasks) (`app:cm/paste/PasteCollector.kt:75-129`) |
| Sync polling/WS/pull | `SyncManager`, `PastePullTrigger`, `WsSessionManager` (see Deep Dive on networking) |
| Update check | `DesktopAppUpdateService` loop every 2 h |
| Logger level | `configManager.config.map{enableDebugMode}` flow on its own scope |
| Delayed deletes | `DelayedDeletePasteTaskExecutor` private scope |

---

## 6. UI / Compose Architecture, State, Windowing, Search, Tags, Settings, i18n, Telemetry Audit

### 6.1 Window inventory (`app:dm/ui/CrossPasteWindows.kt:42-119`)

`ApplicationScope.CrossPasteWindows(exiting)` composes (in order): `MacApplicationMenu()` (macOS, when not exiting) → `TrayView(icon)` (nucleus.tray; menu items keyed `open_search_window`, `update_to`, `quit` in `app:dm/ui/tray/TrayView.kt`) → `MainWindow` → `SearchWindow` → `PastePanelButtonWindow` → `PastePanelWindow` → `BubbleWindow` (only while `bubbleWindowInfo.show`). Two `LaunchedEffect`s keep the floating button in sync with `showPastePanelButton` and **suppress it while a fullscreen app covers it** (`fullscreenOverPastePanelButton` via `FullscreenPolling`/`WindowsFullscreenProbe`/`FullscreenStack`). First launch auto-opens the main window (`handleFirstLaunch`).

| Window | File | Geometry (`app:dm/app/DesktopAppSize.kt`) | Notes |
|---|---|---|---|
| Main | `ui/MainWindow.kt` (426 l.) | menu 160×700 dp + content 440×700 dp, decoration 64 dp; centered on default screen, clamped to usable area (`getMainWindowState`, 263-292) | NavHost with routes below; grant-accessibility and install-CLI dialogs |
| Search ("side pasteboard") | `ui/SearchWindow.kt` (664 l.), `ui/search/side/*` | **x = screen.x, width = full screen width, y = screen.bottom − height, height = `searchWindowHeight` (default 332, clamp 250–420)** on the display returned by `getGraphicsDevice()` (294-305) | Horizontal `LazyRow` of cards; per-OS focus sessions (`MacSearchWindowFocusSession`, `SearchWindowFocusSession`, `WindowsSearchWindowActivation`) |
| Paste-panel button | `ui/PastePanelButtonWindow.kt` | docked to **right edge of active display**, vertically centered in usable area; size normal/small; draggable (`movePastePanelButton`) | `NonActivatingWindow` |
| Paste panel | `ui/PastePanelWindow.kt`, `ui/paste/panel/*` | 300×420 dp, rows 44 dp, positioned beside the button on the button's display (`pastePanelPositionBeside`, 323-342) | `NonActivatingWindow` |
| Bubble (edit) | `ui/BubbleWindow.kt` | body 480×360, corner 12, tail 24×12 | text/HTML editing (`ui/paste/edit/*`, richeditor) |
| Paste-panel menu | `ui/PastePanelMenuWindow.kt` | | context menu |

**Multi-monitor**: the "active" display is the one containing the **last native mouse-press point** captured by jnativehook (`DesktopAppSize.nativeMousePressed` is the bound `NativeMouseListener`); on Windows it instead asks AWT `MouseInfo.getPointerInfo().device` to avoid physical-vs-logical pixel mismatch (`DesktopAppSize.kt:235-261`). `isOnAnyDisplay` re-homes windows after a monitor is unplugged. Positioning is **not caret- or cursor-anchored**.

**Non-activating focus tricks** (`app:dm/ui/NonActivatingWindow.kt:1-30` doc): macOS — JBR allocates an `NSPanel` for a root pane marked `Window.hidesOnDeactivate`, then natively sets `NSWindowStyleMaskNonactivatingPanel` **and** AppKit's private `preventsActivation`; Windows — non-focusable + `WS_EX_NOACTIVATE`; Linux — override-redirect X window (`Window.Type.POPUP`) so the WM's click-to-focus never runs (prevents injected Ctrl+V landing nowhere on X11).

**Paste-into-previous-app flow** (macOS example, `app:dm/app/MacAppWindowManager.kt:216-259`): `preparePaste(0)` writes the clipboard → `MacAppUtils.searchToBack(prevBundleId)` → `awaitForeground { frontmost == prevAppId }` → settle `max(MIN_ACTIVATION_SETTLE − elapsed, FRONTMOST_SETTLE)` → `toPaste()` (synthetic ⌘V via Swift dylib); multi-select pastes subsequent items 1 s apart; if the app never returns to front → `notifyManualPasteRequired`. Windows uses `WindowsPasteKeystroke`/`WindowFocusRecorder`/`WindowsPreviousAppFilter`; Linux uses XTest / Wayland RemoteDesktop portal (restore token persisted in `linuxRemoteDesktopRestoreToken`). `WindowTrigger { MENU, SHORTCUT, TRAY_ICON, INIT, SYSTEM, PREVIEW }` (`DesktopAppWindowManager.kt:83-93`) — PREVIEW shows the search window from appearance settings without taking focus.

### 6.2 Navigation (main window)

Routes (`app:dm/ui/DesktopRoute.kt`, `DesktopScreenProvider`): `Pasteboard, Devices, DeviceDetail, NearbyDeviceDetail, PairingCode, Share, Extension (→ CliTool, OCR, MCP, Plugins), Settings (→ AppearanceSettings, PasteboardSettings, NetworkSettings, StorageSettings, SourceControl), ShortcutKeys, About, ChangeLog, Export, Import, NotificationCenterRoute`. `getRootRouteName` maps sub-routes to their menu root for highlight.

### 6.3 State management

- MVVM with Koin-provided **singleton** ViewModels (JetBrains lifecycle `ViewModel`, `viewModelScope`), `StateFlow` everywhere, Compose `collectAsState`. Config itself is a `StateFlow<DesktopAppConfig>` (`DesktopConfigManager.config`) observed directly by UI and services.
- `PasteSearchViewModel` (abstract, `app:cm/ui/model/PasteSearchViewModel.kt`): `QUERY_BATCH_SIZE = 50`, `LOAD_MORE_THROTTLE_MS = 500`; `_inputSearch.debounce { empty ? 0 : 500 ms }` combined with `SearchBaseParams(pasteTypeList, tag, limit)` → `SearchParams`. Paging by **growing LIMIT** (`tryAddLimit` +50, throttled), `checkLoadAll(size < limit)`. `updateTag` toggles (same tag again clears). `resetSearch()` on window open.
- `GeneralPasteSearchViewModel` (`app:cm/ui/model/GeneralPasteSearchViewModel.kt`): `convertTerm = SearchContentService::createSearchTerms`; `tagList = getAllTagsFlow().stateIn(WhileSubscribed(5000))`; auto-clears a deleted selected tag; `searchResults = searchParams.distinctUntilChanged().flatMapLatest { searchPasteDataFlow(...) }.map { filter isValid; distinctBy id }`. The `local` (local/remote) filter exists in the DAO but **is not exposed** by this ViewModel.
- `PasteSelectionViewModel` (`app:dm/ui/model/PasteSelectionViewModel.kt`): focus zone `FocusedElement {SEARCH_INPUT, TYPE_FILTER, TAG_BAR, SETTINGS, PASTE_LIST}`, multi-select (`_selectedIds`, shift-click ranges), tag-bar highlight, type-menu index (`pasteTypeChoices = [null] + PasteType.TYPES`), `toPaste`, `uiEvent` SharedFlow.
- `PastePanelViewModel` (floating panel list).
- `MarketingPasteSearchViewModel`/`MarketingPasteData`/`Marketing*Manager` — fixture data for screenshots in DEVELOPMENT with `marketingMode=true`.

### 6.4 Search syntax & filtering

- **No query operators.** Input → ICU `BreakIterator` word tokens containing ≥1 letter/digit, de-duplicated (`DesktopSearchContentService.createSearchTerms`) → FTS5 MATCH `pasteSearchContent:("t1"* AND "t2"* …)` with `"` escaped as `""` (`shared:cm/db/paste/PasteSearchFtsQuery.kt`). Every term is a **prefix** match; all terms ANDed; punctuation is literal (#5093).
- Indexed text = `source` app name + `PasteItemReader.getSearchContent(primary item)` (`SqlPasteDao.kt:133-136`), so typing an app name finds pastes from that app.
- Filters: one **paste type** (type menu; `null` = all) and one **tag**. Sort newest first (`sort=true`); ascending exists in DAO.
- Ordering for empty query uses `IdxPasteDataActiveCreateTime`; FTS queries order by `createTime` after match.

### 6.5 Keyboard navigation (search window, `app:dm/ui/search/side/SearchWindowKeys.kt`)

| Zone | Keys |
|---|---|
| Any (PREVIEW phase) | `Tab`/`Shift+Tab` cycle SEARCH_INPUT → TYPE_FILTER → TAG_BAR → SETTINGS → PASTE_LIST |
| Search input | `↓` → list; `→` at caret end → type filter |
| Type filter | `Enter/Space` open menu; `←/↑` input; `→` tags; `↓` list; menu: `↑/↓` highlight, `Enter/Space` confirm; all other keys consumed |
| Tag bar | `←/→` highlight, `Enter/Space` activate, `↓` list |
| Settings button | `←` tag bar end, `Enter/Space` open, `↓` list |
| Paste list (BUBBLE phase) | `Enter` paste; `↑` input; `←/→` prev/next; `Ctrl+N`/`Ctrl+P` next/prev; **`Ctrl+1…9` paste the Nth result directly** (`SidePasteboardContentView.kt:275-289`, index badges shown while Ctrl held, `Top9IndexView`); double-click = quick paste; shift-click multi-select |

Global shortcuts (jnativehook; defaults in `app:res/shortcut_keys/{Macos,Windows,Linux}.properties`, user overrides in `<pasteUserPath>/shortcut-keys.properties`; codes are jnativehook VC codes: 42 Shift, 3675 Meta/Cmd/Win, 29 Ctrl, 47 V, 51 `,`, 57 Space, 46 C, 1 Esc):

| Action | macOS default | Windows/Linux default |
|---|---|---|
| `paste` (keystroke CrossPaste synthesizes) | ⌘V (3675+47) | Ctrl+V (29+47) |
| `show_main` | ⇧⌘, | Shift+Win+, |
| `show_search` | ⇧⌘Space | Shift+Win+Space |
| `show_paste_panel` | ⇧⌘C | — |
| `hide_window` | Esc | Esc |
| `paste_plain_text`, `paste_primary_type`, `paste_local_last`, `paste_remote_last`, `toggle_pasteboard_monitoring`, `toggle_encrypt` | unbound | unbound |

Drag & drop: cards are drag sources via `Modifier.thresholdDragAndDropSource(dragThreshold = tiny)` (Compose's default 0.125 dp slop caused accidental drags, #5239) (`app:dm/ui/base/ThresholdDragAndDropSource.kt`); dropping onto the app (`ui/DragTargetContentView.kt`) creates pastes with `sourceContext.dragAndDrop` → files flagged `SYNC_TO_DOWNLOAD` so receivers write them to the large-file destination (`PasteCollector.kt:108-121`).

### 6.6 Every user setting (`DesktopAppConfig`, `app:dm/config/DesktopAppConfig.kt:10-94`)

**Storage**: `<pasteUserPath>/appConfig.json` (kotlinx-serialization JSON of the data class; unknown/missing fields get defaults). Writes: `DesktopConfigManager.updateConfig(key, value)` → `DesktopAppConfig.copy(key, value)` (string-keyed reflection-free switch, lines 95-234) → `OneFilePersist.save` = write `<file>.<random>.tmp` then `atomicMove` (`shared:cm/presist/OneFilePersist.kt:80-98`); on save failure the in-memory value is rolled back and a `failed_to_save_config` error notification is sent. `updateConfigDurably` throws instead (used by storage migration). Interface `AppConfig` (`shared:cm/config/AppConfig.kt`) is the mobile-shared subset. CLI can set keys via `crosspaste config set` except `storagePath, useDefaultStoragePath, port, enablePasteboardListening, enableMcpServer, mcpServerPort` (`app:dm/cli/CliRouting.kt:580-596`).

| # | Key | Default | UI writer | Runtime effect |
|---|---|---|---|---|
| 1 | `language` | `LocaleUtils.getLanguage()` (system) | Settings › language (`AbstractGlobalCopywriter`) | UI strings; triggers `SWITCH_LANGUAGE_TASK` to re-localize guide pastes |
| 2 | `font` | `""` | `FontManager` | UI font family |
| 3 | `enableAutoStartUp` | `true` | `MainSettingsContentView` | login item/registry/autostart (PRODUCTION only) |
| 4 | `enableDebugMode` | `false` | clicking the logo (`CrossPasteLogoView.desktop.kt`) | root log level DEBUG (+jmDNS DEBUG) |
| 5 | `isFollowSystemTheme` | `true` | `DesktopThemeDetector` | follow OS dark mode |
| 6 | `isDarkTheme` | `false` | `DesktopThemeDetector` | manual dark theme |
| 7 | `searchWindowHeight` | `332` (dp) | `AppearanceSettingsContentView` (live preview) | search strip height, clamped 250–420 |
| 8 | `showDockIcon` | `true` | Appearance (macOS) | Dock icon while main window open (`LSUIElement=true` otherwise) |
| 9 | `port` | `13129` | read-only display in Network settings; written by `ReadWritePort` | LAN sync server port; if busy, binds a random port and **persists it** (`DesktopPasteServer.kt:24-51`) |
| 10 | `enableEncryptSync` | `false` | Network › Encrypted sync (shortcut `toggle_encrypt` is broken — §8) | ECDH/AES-encrypt sync bodies (`secure: 1` header); server rejects unencrypted pulls when on (`PullRouting.kt:50`) |
| 11 | `enableExpirationCleanup` | `true` | Storage | time-based image/file expiry |
| 12 | `imageCleanTimeIndex` | `6` (1 week) | Storage | image expiry, `CleanTime` index |
| 13 | `fileCleanTimeIndex` | `6` (1 week) | Storage | file expiry |
| 14 | `enableThresholdCleanup` | `true` | Storage | size-based cleanup |
| 15 | `maxStorage` | `2048` MB | Storage | untagged size ceiling |
| 16 | `cleanupPercentage` | `20` % | Storage | portion of untagged size freed |
| 17 | `enableDiscovery` | `true` | Network ("Discoverable by new devices") | mDNS advertise/browse |
| 18 | `blacklist` | `"[]"` JSON | blocked-device list (`GeneralNearbyDeviceManager`) | hide/refuse devices |
| 19 | `enableSkipPreLaunchPasteboardContent` | `true` | Pasteboard | ignore clipboard content present at launch |
| 20 | `lastPasteboardChangeCount` | `-1` | written by Mac/Win/Linux pasteboard services | persisted change counter for #19 |
| 21 | `enablePasteboardListening` | `true` | toggle (menu/shortcut/CLI-blocked) | start/stop clipboard capture |
| 22 | `sourceExclusions` | `"[]"` | Source control (`DesktopSourceExclusionService`) | exact app names never captured |
| 23 | `sourceExclusionPatterns` | `"[]"` | Source control | case-insensitive substrings excluded |
| 24 | `showTutorial` | `true` | `TutorialButton` | onboarding hint |
| 25 | `maxBackupFileSize` | `32` MB | Storage | copy-vs-reference threshold for local files; received files above go to large-file destination |
| 26 | `largeFileDestinationPath` | `""` (= Downloads) | Storage | where oversized received files land |
| 27 | `enabledSyncFileSizeLimit` | `true` | Network | enforce #28 |
| 28 | `maxSyncFileSize` | `512` MB | Network | max file/image size synced (`AppControl.isFileSizeSyncEnabled`) |
| 29 | `maxNonFilePasteSize` | `8` MB | Storage | `DiscardOversizedNonFilePlugin` drops larger text/html/rtf/url/color |
| 30 | `useDefaultStoragePath` | `true` | Storage (migration) | storage root selector |
| 31 | `storagePath` | `""` | Storage (migration) | custom storage root |
| 32 | `enableSoundEffect` | `true` | Pasteboard | `DesktopSoundService` (`app:res/sound/{Basso,Blow,Glass,Pop}.wav`) |
| 33 | `enableUrlPreview` | `true` | Pasteboard ("Link preview") | favicon + Open Graph network fetches |
| 34 | `legacySoftwareCompatibility` | `false` | Windows pasteboard settings | also write `CF_TEXT` via `WindowClipboard.supplementCFText` (`WindowsPasteboardService.kt:276-300`) |
| 35 | `pastePrimaryTypeOnly` | `true` | Pasteboard | `PasteWriteScope`: write only the primary category (file as file) vs also cross-category representations (file path as text) |
| 36 | `useNetworkInterfaces` | `"[]"` | Network | NIC allow-list (with `enableDiscovery`) |
| 37 | `ocrLanguage` | `""` | OCR extension page (`DesktopOCRModule`) | Tesseract languages to load/download |
| 38 | `useManualProxy` | `false` | Extension › Proxy | manual proxy for internet resources |
| 39 | `proxyType` | `ProxyType.HTTP` | Proxy | HTTP/SOCKS |
| 40 | `proxyHost` | `"127.0.0.1"` | Proxy | |
| 41 | `proxyPort` | `"7890"` | Proxy | |
| 42 | `showGrantAccessibility` | `true` | `GrantAccessibilityDialog`/MainWindow | macOS accessibility prompt shown once |
| 43 | `showInstallCliPrompt` | `true` | MainWindow | macOS `/usr/local/bin/crosspaste` symlink prompt once |
| 44 | `showPastePanelButton` | `false` | Appearance / `show_paste_panel` shortcut | floating button visibility |
| 45 | `pastePanelButtonSize` | `"normal"` | Appearance | `normal`/`small` |
| 46 | `enableClipboardRelay` | `false` | Desktop network settings | forward received pastes to other peers (`seenAppInstanceIds` loop guard) |
| 47 | `enableAutoPastePull` | `true` | Network ("Fetch missed items on reconnect") | catch-up pull via cursors |
| 48 | `enableAutoPullWriteClipboard` | `false` | Network | newest caught-up item also replaces system clipboard |
| 49–55 | `enableSyncText/Url/Html/Rtf/Image/File/Color` | `true` each | Network content types | per-type sync filter |
| 56 | `enableRemoteShowPairingCode` | `true` | Pairing code page | peers may ask this device to show its pairing code (`SyncRouting.kt:202`) |
| 57 | `enableMcpServer` | `false` | MCP extension page | start local MCP server |
| 58 | `mcpServerPort` | `0` (auto) | MCP page (writes actual port back) | |
| 59 | `networkBlockingDismissedFingerprint` | `""` | `DesktopNetworkProfileService` | suppress repeated "network blocks discovery" warning (`profile\|mDnsAllowed`) |
| 60 | `lastSeenChangelogVersion` | `""` | MainMenu/ChangeLog | "what's new" badge |
| 61 | `linuxRemoteDesktopRestoreToken` | `""` | `LinuxAppWindowManager` | XDG RemoteDesktop portal restore token (Wayland paste injection) |
| 62 | `autoDownloadUpdate` | `true` | Main settings | Windows **portable zip** background download |

Computed-only in `AppConfig`: `enableAutoPastePull` default getter `true`, `enableAutoPullWriteClipboard` getter `false` (overridden by stored fields).

**Other persisted preferences (not in AppConfig)**: global shortcuts (`shortcut-keys.properties`), JVM overrides (`jvm-system-properties.properties`), notifications (`notifications.json`), plugin consent (`PluginStateEntity`), tags (`TagEntity`), device notes/allowSend/allowReceive (`SyncRuntimeInfoEntity`), DevConfig (`development.properties`, dev builds only). `SimpleConfig`/`DesktopSimpleConfigFactory` (JSON key/value files in pasteUserPath) is bound in Koin but has **no callers**.

### 6.7 i18n

- Single source of truth `SupportedLanguages.LANGUAGE_LIST = [de, en, es, fa, fr, ko, ja, pt, zh, zh_hant]` (`app:cm/i18n/SupportedLanguages.kt`) — 10 languages incl. RTL Persian.
- Strings: `app:res/i18n/<lang>.properties`, **469 lines each** (all files equal length). Loaded by `DesktopGlobalCopywriter`/`I18n.kt` (+ `ComposeGlobalCopywriter`); `LanguageCache`; zh_hant fallback (#4256). Same files are converted to TS for the extension (`:web:generateI18n`). Style guide `doc/en/I18nStyleGuide.md`; bulk updater `i18n_batch_update.sh`.
- What's-new: `app:res/whats-new/{en,zh}.md` (build-enforced to match version).
- Dates: `I18nDateTimeFormat`, `RelativeTime` in core.

### 6.8 Licensing / Pro / monetization / telemetry / update audit — evidence

Repo-wide greps over `app/src`, `shared/src`, `core/src`, `cli/src`, build files and configs:

| Concern | Finding |
|---|---|
| Analytics / crash SDKs | `telemetry|analytics|sentry|posthog|mixpanel|firebase|amplitude|crashlytics|bugsnag|appcenter|gtag|segment.io|plausible` → only `PairingV3TelemetryObserver` (a `fun interface` with `NOOP`; `PairingProtocolV3Service(… telemetryObserver = PairingV3TelemetryObserver.NOOP)` default, **never overridden in Koin** — no desktop binding found). Comment says the seam exists so a platform "that forwards outcomes to its analytics pipeline" (i.e. mobile) can plug in. **Desktop sends no telemetry.** OpenTelemetry jars are explicitly excluded from the classpath (`app/build.gradle.kts:169-170`). |
| License / Pro / paywall | `licen[cs]e|premium|isPro|subscription|purchase|trial|activation` → no licensing logic (hits are unrelated: AppEnv, Flow subscriptionCount, focus "activation"). No feature flags tied to accounts. App is AGPL-3.0-or-later. |
| Rating prompts | `DesktopRatingPromptManager` all no-ops / `false`. |
| Accounts / cloud | None in desktop. Chrome extension manifest says "Cloud Clipboard sync coming soon"; CHANGELOG 2.3.2 says Cloud Clipboard "is in development". |
| **Update checker** | `DesktopAppUpdateService` (GUI only): every **2 h** `UpdateMetadataFetcher.fetchLatest(checkMetadataUrl = https://oss.crosspaste.com/site/metadata.properties, fallback https://crosspaste.com/api/desktop.json)` reading `app.version`/`app.revision` (plain GET; no device id/params) (`app:dm/app/DesktopAppUpdateService.kt:54-68,184-196`, `UpdateMetadataFetcher.kt`). Trigger paths: Store deep-link, portable-zip downloader (`WindowsZipUpdater`, SHA-256 against release `checksum.txt`, test override `CROSSPASTE_UPDATE_BASE_URL`), Conveyor `SoftwareUpdateController` (Sparkle on mac; Conveyor launcher on Windows with `launch-check-frequency=1`, automatic updates), else open `crosspaste.com/<locale>/download`. macOS Sparkle scheduled checks disabled (`SUScheduledCheckInterval = 0`). |
| Other egress | `CrossPasteWebService.refresh()` → `GET https://crosspaste.com/api/meta.json` on `DesktopUISupport` init (locale paths for web links); favicon `https://<host>/favicon.ico` then **`https://t1.gstatic.com/faviconV2?…&url=http://<host>&size=256`** (Google) and Open Graph fetch of the copied URL — both **only if `enableUrlPreview`** (default true) (`app:cm/image/AbstractFaviconLoader.kt:28-31,64-70`); Tesseract traineddata from `github.com/tesseract-ocr/tessdata` on demand; bundled sample plugin `com.crosspaste.sample.translate` declares host `translate.googleapis.com` (opt-in per plugin consent). `DesktopResourcesClient` sends a **spoofed Chrome 120 Windows User-Agent** for these fetches (`app:dm/net/DesktopResourcesClient.kt:27-28,86`). Share buttons only open browser URLs (X, Facebook, LinkedIn, Reddit, Telegram, Weibo, mail). |
| LAN-only services | Ktor CIO sync server (port 13129), mDNS `_crosspasteService._tcp`, CLI UDS socket, optional MCP localhost server, Chrome native-messaging host. |

---

## 7. Docs & CHANGELOG — architecture rationale and edge cases

- `doc/en/Concepts.md`: one copy = many **paste items** of different types; "Intelligent Pasting" picks the best item per target; preview priority table File 6, Color 5, HTML 4, RTF 3, Image 2, Link 1, Text 0, Invalid −1 (matches `PasteType` priorities, `core:cm/paste/PasteType.kt:21-35`). Note: the doc link still points to an old path `app/src/commonMain/kotlin/com/crosspaste/db/paste/PasteType.kt`.
- `doc/en/FQA.md`: discovery uses DNS-SD; firewall must allow UDP 5353/multicast; diagnose with `dns-sd -B _crosspasteService._tcp` / `avahi-browse -r _crosspasteService._tcp`; devices already in "My Devices" or blacklisted don't appear as nearby. Linux Wayland capture via `ext-data-control-v1`/`wlr-data-control-unstable-v1`; GNOME/Mutter lacks it → XWayland X11 fallback; log line `Compositor offers no data-control protocol`.
- `doc/en/Roadmap.md`: shipped OCR (v1.2.3, "locally, with no network calls"), MCP server (v1.2.8), Chrome extension (v2.0), CLI (v2.2); upcoming **plugin system** (already partially present as process plugins).
- `doc/en/PasteCatchUp.md`, `doc/en/CLI.md` (294 lines), `doc/plugins/README.md` + `uppercase` sample plugin.
- `CHANGELOG.md` relevant entries: Realm→SQLDelight non-compatible migration (1.1.2); HikariCP introduced to fix DB concurrency/UI freezes (#3491); SQLITE_BUSY fixes (#2840 bulk delete, #3994 serialized SyncRuntimeInfo writes, #4799 pragmas via connection properties); keep-first image dedup (#4798); tagged items protected from dedup (#3415); FTS quoting (#5093); createTime index + FTS re-index only on change (#5135); storage migration saves new path before deleting old (#5131); config never overwritten after failed read; startup failure writes log and exits non-zero; headless mode (#3863) + daemon hardening (#4782) + CLI-launched daemon (#4788); `core` module extracted to dedupe app/shared (#4060); Koin regions convention (#4573); JBR 25 single-token `--add-opens` (#5044); tray migrated to `nucleus.tray 3.0.0` (2.3.2); pairing v2 server routes retired, v3 SPAKE2 rolled out (2.3.2); Chrome extension made local-only (#5356).
- `CLAUDE.md` conventions: Koin `single{}` is lazy and there are **no `createdAtStart` singletons**; group bindings by `// region`; prefer `io.ktor.util.collections` concurrent maps in commonMain; always pass `Duration` to `delay`; `commonMain` is copied to the mobile repos (keep platform-agnostic); test tiers (`@IntegrationTest`).

---

## 8. Findings, risks & open gaps

### 8.1 Defects / risks identified from code

| # | Finding | Evidence |
|---|---|---|
| F1 | `toggle_encrypt` global shortcut updates key `"isEncryptSync"`, which `DesktopAppConfig.copy(key, value)` doesn't recognize → config unchanged; the shortcut silently does nothing. | `app:dm/listener/DesktopShortKeysAction.kt:253-262`; only `"enableEncryptSync"` handled at `DesktopAppConfig.kt:109` |
| F2 | Task rows stuck in PREPARING/EXECUTING after quit/crash are never replayed nor purged. | `sq/PasteTaskDatabase.sq:40-48` (only status 2/3 cleaned); no status-select query |
| F3 | Tombstoned (`pasteState=-1`) rows whose DELETE task never ran keep their files forever; no startup sweeper. | only `markDeletePasteData` sets −1; no query re-processes −1 |
| F4 | `DELAYED_DELETE_PASTE_TASK` reports SUCCESS before the delayed delete runs (in-memory `delay`), so quitting within the delay leaks the row/files. | `app:cm/task/DelayedDeletePasteTaskExecutor.kt:25-43` |
| F5 | FKs declared with `ON DELETE CASCADE` but `foreign_keys` is never enabled — integrity is maintained manually (`deletePasteTagsByPasteIds`, `4.sqm` cleanup). | `sq/TagDatabase.sq:57-58` |
| F6 | No DB/at-rest encryption: clipboard history (incl. passwords copied from non-excluded apps) is plaintext SQLite + plaintext files; peer keys plaintext; Linux own key pair only chmod 600. Password-manager hints exist (`app:dm/paste/PasswordManagerHints.kt`) but were not traced in depth here. | §3.2, §3.8 |
| F7 | Same-hash dedup only looks back **24 h**; identical content copied >1 day apart produces duplicates by design. | `SqlPasteDao.kt:266` |
| F8 | Favicon fallback leaks copied URL hosts to Google (`t1.gstatic.com`) when link preview is on (default). | `AbstractFaviconLoader.kt:28-31,69-70` |
| F9 | Fresh-DB path runs `Schema.create` then all migrations 1→7 (safe only because they're idempotent). | `DesktopDriverFactory.kt:65-76` |
| F10 | `SimpleConfigFactory` bound but unused; `:shared-ui` module empty; `HTML`/`RTF`/`VIDEO` storage dirs are legacy/reserved. | §2.7.1, §1.6, §4.2 |
| F11 | `LSMinimumSystemVersion` mismatch: Conveyor `14.0.0` vs jpackage `10.15.0`; Swift dylib targets macOS 10.15/11. Conveyor (release) wins → macOS 14+ required for releases. | `conveyor.conf:51`, `app/build.gradle.kts:553-554` |
| F12 | Search window is always a full-width bottom strip; there is no caret/cursor-relative positioning option. | `DesktopAppSize.kt:294-305` |

### 8.2 Open gaps (not fully read in this deep dive)

- Networking/sync protocol internals (Ktor routes, WS message types, pull/push chunking, pairing v1/v3 handshakes, `SyncResolver`, relay) — only touched where they intersect DI/DB/tasks; recommended for the networking deep dive.
- Per-OS clipboard capture/write internals (`MacosPasteboardService`, `WindowsPasteboardService` message loop, `LinuxPasteboardService`, Wayland data-control, `ClipboardCapturePolicy`/conflict rules for RustDesk/Universal Clipboard/Xcode, `PasswordManagerHints`).
- `MacosApi.swift` (1026 lines) and Windows/Linux paste-keystroke injection specifics.
- MCP tool/resource surface (`McpToolProvider`, `McpResourceProvider`) and CLI HTTP API (`CliRouting.kt`) endpoint list.
- Full `SyncPasteTaskExecutor` (416 l.) / `PullFileTaskExecutor` (250 l.) step-by-step logic.
- Export/import archive format (`PasteExportService`/`PasteImportService`).
- Exact `PasteItemReader.getSearchContent` per type (what text is indexed for files/images: likely file names).
- Runtime verification (no build/run performed): defaults/paths are as coded; behavior under packaged Conveyor launchers not observed.

---

*End of Deep Dive 1.*
