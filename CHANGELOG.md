# Changelog

All notable user-facing changes to UniSync are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and release workflows automatically publish each version's section into both the in-app Software Update dialog and GitHub Releases.

## [Unreleased]

## [0.5.3] - 2026-12-12

### Improved
- Replaced the **Receive settings** dropdown on Desktop **File Transfers** with a 1-click inline bar — toggle **Quick Save**, click the folder chip to open your downloads folder, or click **Change…** without opening a menu.
- Formatted Desktop **Software Updates** release notes with clean section headers, indented bullet lists, and a scrollable view so the **Update** button stays immediately reachable.
- Show clear error indicators on failed notifications instead of a checkmark icon, and clear the update progress bar if an install fails.

### Fixed
- Fixed Windows in-app updates failing with `Access is denied (os error 5)` after downloading by reusing already-verified installers, retrying transient antivirus file locks, and falling back to a unique installer filename when needed.
- Fixed Windows installer handoff by launching verified `.exe` / `.msi` installers through the Windows Shell and cleanly closing UniSync so the installer can replace the running app without file-in-use conflicts.
- Fixed Windows and non-macOS release feeds embedding raw HTML/CSS inside `<description>` — macOS Sparkle continues to receive styled Light/Dark HTML while Windows, Linux, Android, iOS, and Browser feeds receive clean plain-text release notes.

## [0.5.2] - 2026-12-12

### Added
- Detailed, formatted release notes directly inside the Software Update window and GitHub Releases, styled automatically for Light and Dark mode.
- Collapsible **Advanced** section in Settings across desktop and mobile for power-user tools (custom relay server, encrypted backups, local MCP server, plugins, and connection diagnostics).

### Improved
- Streamlined **Software Updates** across Desktop, Android, and Browser Extension — removed unnecessary feed URL inputs and technical signature jargon while keeping automatic cryptographic update verification active in the background.
- Reorganized Desktop Settings into 5 clear groups (**General**, **Sync & Clipboard**, **Privacy**, **Updates & About**, and **Advanced**), with immediate-apply attachment download limits and standardized `MB / KB / GB` units across every platform.
- Simplified **Device Circle**, **File Transfers**, and pairing flows across Desktop, iOS, and Android by showing clean **Online / Nearby / Offline** status badges and keeping manual address entry tucked away until needed.
- Replaced developer jargon with clear everyday language across all five apps, onboarding screens, notifications, and system tray menus.
- Kept the Desktop header uncluttered by showing **Capture now** only when automatic capture is paused (it remains available anytime from the system tray menu).

### Fixed
- Fixed Android in-app updates failing silently after downloading and verifying the APK, added automatic handling of Android's "Install unknown apps" permission prompt, and enabled universal APK matching across all Android CPU architectures.
- Removed internal developer and build messages from iOS Settings and the iOS Share Extension.
- Removed non-interactive placeholder controls from Android Settings and Android link detail views, and fixed raw connection labels in Android File Transfers.
- Removed the read-only pairing-link inspector from the Web Companion and cleaned up Downloads descriptions.

## [0.5.1] - 2026-12-11

### Added
- Re-copied clipboard items automatically move back to the top of history across Desktop, iOS, Android, Web, and Browser Extension while preserving recency across paired devices.
- Device renames propagate live across all paired devices in your Circle.

### Improved
- Renamed **Send Files** to **Transfers / File Transfers** consistently across Desktop, iOS, Android, and the system tray menu.
- Removed the redundant header accent picker on Desktop and Web, and pinned **Settings** to the sidebar footer with global `Cmd+,` / `Ctrl+,` shortcut support.
- Refined Desktop Settings radio option cards, retention form alignment, and visual spacing.

### Fixed
- Hardened stale nearby-device eviction on local networks and isolated iOS Simulator UI tests from LAN discovery.
- Resolved Swift 6 MainActor capture issue in iOS UI test teardown.

## [0.5.0] - 2026-12-11

### Added
- Native Android Keystore vault, CameraX QR scanner, and Material 3 design polish with 16 KB page-aligned native libraries.
- Shared iOS Keychain vault, Share Extension handoff, and Liquid Glass toolbar polish.
- Full-stack security and reliability hardening across Desktop, iOS, Android, Web Companion, Browser Extension, and CLI.

### Improved
- Achieved full WCAG 2.2 AA contrast parity across light and dark themes and all six accent palettes on every platform.
- Hydrated large (>64 KB) text, HTML, and RTF clipboard entries reliably across devices.

### Fixed
- Prevented Linux clipboard helper hangs on Wayland and X11 and fixed graceful shutdown handling on macOS and Desktop.
- Fixed lazy file fulfillment races on macOS when pasting large synced files.
