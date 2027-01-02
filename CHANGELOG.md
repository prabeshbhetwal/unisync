# Changelog

All notable user-facing changes to UniSync are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and release workflows automatically publish each version's section into both the in-app Software Update dialog and GitHub Releases.

## [Unreleased]

## [0.15.4] - 2027-01-02

Finding clips, sharing with your team and using verification codes is easier across UniSync.

### Changed
- Desktop guides you through joining a team and shows where Team Inbox clips will be saved. Device settings now include browser connections, device names and colors. Pickers and menus are easier to use with a keyboard, several buttons have larger click areas, and Quick Shelf and Copied Stack use the same Space shortcut on Mac.
- Web Companion makes Relay setup links easier to see and copy, shows the capture Space beside **Capture**, and offers the same verification-code actions in the preview and clip details. It’s easier to return to Clips and tap delivery indicators. Bulk deletion removes only the clips included in the confirmation.
- The browser extension follows your desktop Spaces settings, shows the capture destination when Spaces are on, and explains how to connect to the desktop app.
- Android and iOS show incoming file notes in Transfers. Android also shows the active Space and capture destination more clearly and puts Space actions higher in clip details.
- Android keeps your draft while you set up a team. You can copy or share an invite link that fills in the join form and waits for you to submit it. The pairing prompt shows the device name and platform before you confirm.
- Quick Shelf opens a filtered Team Inbox on Android, Settings links to transfer history, and verification-code notifications open the matching code.

### Fixed
- Desktop clears old recipient and device choices when you switch teams, and bulk move shows destinations that would move at least one selected clip.
- Android confirms changes to auto-accept and checks that saved transfer settings are applied before sync shows as ready. Older queued clips, recovered codes and slow copies are less likely to replace newer clipboard content.
- iOS respects your delete-after-copy setting when copying a selection with verification codes and can find new arrivals below pinned clips. Interrupted shares can resume. A device is shown as confirmed once it acknowledges every item, and queued Shortcuts shares skip expired codes.
- On iOS, Undo stays available if you return to the original Space in time and preserves later deletions made on another device.

## [0.15.3] - 2027-01-01

Android adds finished screenshots to Clips faster and recovers new screenshots saved as you unlock.

### Fixed
- UniSync checks the file again after a brief pause instead of waiting two seconds. It keeps checking when Android is still saving the image or extending a scrolling screenshot.
- On supported phones, a new screenshot saved in the same second as unlock can now appear in Clips even when Android rounds its timestamp. If the time could also match a delayed lock-screen save, the image stays on this phone. UniSync skips automatic copying and sharing for that image.

## [0.15.2] - 2026-12-31

Android now resumes screenshot capture after unlocking and asks before deleting clips.

### Fixed
- Some phones, including the Galaxy S24 Ultra, could stop adding screenshots to Clips after the screen turned off. UniSync now waits for the lock screen to close and shows capture status in **Settings → Clipboard & sync rules**. Capture, copying and sharing remain separate choices.
- **Delete clip** is now red and at the bottom of clip details, away from Copy and Share. Swiping and Quick Shelf use the same confirmation. You can skip it for single unpinned clips. The choice is saved only after a successful deletion. Pinned clips and multi-clip deletions always ask.
- Undo waits for removal to finish and stays available when you return to the original Space within the time limit. It preserves newer deletions from paired devices.
- **Copy code** keeps the code. Verification notifications no longer include a one-tap Delete action. Muting a sender keeps the current code’s masking and expiry.
- Clearing the Paste Queue or a saved relay, deleting a custom code rule and resetting a Quick Shelf tab now ask for confirmation.

## [0.15.1] - 2026-12-31

Keep the full scrolling screenshot, send originals to the devices you choose and find older clips under their original dates.

### Changed
- Android has pill-shaped clip filters and a lower, translucent navigation bar. Image details group buttons by task. Tap the magnifier to zoom in and read long screenshots.
- To send a full image or file, choose **Share** and select the receiving device. Accept it in **Transfers** on that device. **Sync to device** still adds a clip to history using the receiver’s download settings.

### Fixed
- Android can pick up consecutive screenshots and follow a scrolling screenshot as the phone finishes saving it. When the same capture grows, the complete image replaces its untouched first frame. UniSync keeps a frame you pinned, edited or copied again.
- Sharing now keeps the original files available while a transfer starts. If the connection drops, UniSync can reconnect on a fresh port and resume from the receiver’s last confirmed position. Slow transfers can continue while data is moving.
- Pinning, deleting and using Undo no longer move an old clip into Today. Restoring a backup also preserves copy dates. A deliberate copy still moves the clip to the top.
- A device that disconnected while saving a clip can catch up on a missed deletion after reconnecting. Update both devices for this fix.

## [0.15.0] - 2026-12-30

Preview shared photos, choose how Android handles new screenshots and keep copying while another device is slow to respond.

### Added
- In Android **Settings → Clipboard & sync rules**, add new screenshots to Clips, copy them on this phone or share them with paired devices. Each choice starts off. Automatic capture requires full photo access and runs while the phone is unlocked with background and automatic sync on.
- View individual pictures in groups of shared files on desktop and Android. Click a desktop thumbnail for Fit or 100%. On Android, tap a picture to open it and choose Zoom.

### Changed
- Android selection actions now sit at the bottom of the screen. The floating navigation bar returns when you finish selecting. The controls support larger text and TalkBack.
- The desktop counts verification codes without reading every clip in history. The update guide waits until the window is visible.

### Fixed
- A slow device could delay later copies. When several copies queue up, UniSync now prioritizes the newest one for pasting and keeps earlier copies in history. Pinning or editing an old clip no longer makes it replace a newer copy.
- Deleting a clip or clearing a used verification code could leave it on a device that confirmed delivery late.
- Files on the clipboard now survive temporary file cleanup. A new image can replace the current one at the storage limit without losing the original if saving fails.
- Mobile and browser extension copies could silently use a shortened text preview. Update the extension and desktop app together for long clips. Web Companion now keeps newer edits when a clip arrives again.
- Android prepares new Team shares on the phone without first syncing them to personal devices. Desktop shows partial results and failures for minimized transfers. On iOS, refreshing keeps drafts and receipts, and the app rechecks recipients and clips before sending.

## [0.14.1] - 2026-12-29

A design and usability release for every app. The overall look stays the same, but text is easier to read, wording matches everywhere, and many controls that were cut off, hidden or misleading are fixed. It also contains the changes prepared for 0.14.0, which was not published.

### Added
- On a Mac, **Settings → Shortcuts** and the setup screen show whether UniSync may paste for you, with a button to allow it. Without permission, the Quick Shelf and Copied Stack say that they only copy.
- Delete a sorting rule for Personal and Work on the desktop, with Undo. Before, you could only switch it off.
- On a wide iPad, the open clip sits beside the list. Choosing another clip asks before dropping unsaved edits.
- In Web Companion, create or paste a private relay setup link, and remove all example clips together.

### Changed
- Small text, outlines and status colors have more contrast in light and dark. Accent colors match in every app.
- The same words are used everywhere: **Devices** for your own, **Team** for other people, **Delete**, and **verification code**. Technical words are gone from menus and messages.
- On phones, every icon in the bottom bar has a name, and Devices, Team and Quick Shelf are easier to find.
- Desktop Settings is grouped into plain categories, and its search finds settings by what they do.
- Setup starts with connecting your own devices.
- On a Mac, clicking the menu bar icon opens the menu. Choose **Open UniSync** there to open the window.
- New Mac installs open the Quick Shelf with ⌥⇧S, so ⇧⌘V still pastes plain text in other apps. Shortcuts you have saved stay as they are.
- On Android, sharing to UniSync while sync is stopped now says that sync is off and saves nothing. Before, it quietly turned sync back on.

### Fixed
- With Work Safe on, the Quick Shelf and Copied Stack use a separate window that only ever holds Work clips, so a Personal clip cannot appear for a moment as they open.
- On Android, hidden verification codes stay private in the clipboard keyboard.
- On iPhone and iPad, pasting a link or plain text works. A paste stops with a message if the space changes, and an app that does not answer no longer holds it up.
- On iPhone and iPad, Team sends show how many devices received the clip, are still waiting, or were not reached. Deleting a pinned clip always asks first.
- At larger text sizes on iPhone and iPad, clip names get more lines and device names always show in full. VoiceOver reaches only the tab you can see.
- On Android, the share screen stays open until the result is known.
- The small paste windows on the desktop fit their content, so menus, buttons and long device names are not cut off.
- Messages about backups on Android, iPhone and iPad say correctly that clips go back to the space they came from. Clips from older backups go into Personal.
- In the browser extension, hidden codes are not read aloud, and the code prompt stays closed after a paste.
- Cleaning up storage on a phone waits briefly when UniSync is saving a clip, and tells you if it could not run. Before, it could finish without cleaning anything.

## [0.13.0] - 2026-12-28

A reliability, privacy and safety release for every app. The look stays the same. It also contains the changes prepared for 0.12.2, 0.12.3 and 0.12.4, which were not published.

### Added
- Both devices now approve a pairing before anything is shared. You see which device is asking and what will change, and an existing Circle is never replaced without your agreement.
- After restoring or exporting a backup, UniSync tells you which clips were left out.
- On Android, clips copied on another device are ready to paste while UniSync is in the background. You can turn this off in Settings. Received files go to **Downloads/UniSync**.
- On Linux with Wayland, choose whether to save copies when the source app cannot be identified. This is off by default.
- Save the files of a Team Inbox item from the command line with `unisync team save <item> <folder>`.

### Changed
- An ordinary number or a longer text that contains a code stays in your history. Only its verification code label expires.
- Verification codes are offered in the browser only on the site they were sent for.
- Large or executable incoming files ask first. UniSync checks free disk space and reports skipped or renamed files.
- Each attachment in a backup can be up to 32 MiB.
- When clipboard storage is full, the oldest unpinned media from this device is removed first. Text, pinned and tagged clips are kept.
- A Team file you have not saved is removed when its item is dismissed or expires. Files received by earlier versions stay where they are.
- Someone removed from a Team needs the host's approval to join again.
- Phone control permissions expire after 90 days and can be granted again.
- The app refuses a new unencrypted `http://` relay address outside your own network or VPN. A saved address keeps working.
- The standalone relay needs a token to serve other computers, unless you start it with `--allow-open`. For the Docker image, set `UNISYNC_RELAY_TOKEN`. The Cloudflare relay needs `RELAY_TOKEN` or `ALLOW_OPEN_RELAY` before you deploy it again.
- Tools connected through MCP no longer see verification codes, expired clips or removed clips. A clip that is only a six-digit number counts as a code.
- On the command line, `pull` and `backup export` need `--force` to replace a file. The `saved_file_dir` field is empty for newly received Team files.

### Fixed
- Pinned clips no longer expire. Interrupted downloads continue for each attachment, and deleted clips stay deleted.
- Pressing Enter right after typing a search no longer pastes a clip from the previous results. Holding a key acts once.
- Paste and Paste Next check the target window first. If a paste fails, the clip stays in the queue and you see why.
- Damaged desktop settings are backed up and reported instead of being lost.
- Plain text is kept when a copied table or rich format is too large, and apps that mark a copy as private are respected before it is saved.
- Copy and paste stay responsive on Windows while large files are prepared.
- On the desktop, a copied verification code that stays in your history offers **Remove**, and UniSync says a code is deleted only when it is.
- On Android, codes and clips stay hidden from the keyboard on a locked phone. Drafts, selections and tabs survive rotation.
- On iPhone and iPad, actions report what actually happened, unsaved text is protected, and access codes you copy leave the clipboard after a limit.
- Team deliveries and their results are recovered after a restart.
- Mail codes work with more kinds of messages and report sign-in problems.
- Web Companion keeps removed clips removed and shows relay problems.
- Updates check the signed version, platform, size and contents of each download before installing.
- Recover Team sharing decisions and retry pending responses when paired devices reconnect, even after a sender restarts on a new port.
- Keep active transfers running when a connection is redialed and improve recovery after a relay restarts.
- On Android, receive Team offers while UniSync runs in the background and open them from the notification.
- On iOS, reconnect and refresh Team Inbox when you reopen UniSync.

### Before you update
- Update all your devices to pair nearby. Nearby pairing works only between devices on this version. Devices that are already paired keep syncing with 0.12.x, and you can still pair with a 0.12.x device by PIN or QR code.
- Space rules based on hours now use the time zone of each device. Earlier versions read them as UTC, so check the hours of any rule you saved.
- Older Team offers that still need to send their contents may ask you to review them again.

## [0.12.4] - 2026-12-27

This version was not published. Its changes ship in 0.13.0.

## [0.12.3] - 2026-12-27

The hosted iOS compiler stopped before publication. Its changes ship in 0.13.0.

## [0.12.2] - 2026-12-27

Release verification stopped before publication. Its changes ship in 0.13.0.

## [0.12.1] - 2026-12-21

### Added
- Control a paired computer from your phone. On the computer, open **Settings → Devices & Transfers → Trusted Phone Controls** to choose what each phone can change. Access starts off and you can revoke it at any time.
- Open **Paired computers** on your phone to adjust startup, keyboard shortcuts, Work Safe and clipboard sync where permitted. Offline computers show their last known settings. Changes require a live connection.
- Share from Android or iOS to your clipboard, your own devices or several Teams at once. Review recipients and see the result for each Team. A private clipboard description stays separate from the message you send.

### Changed
- Find older clips with the timeline along the edge of the screen. Open **Quick Shelf** from the mobile dock to reach pinned clips and Team Inbox. On Android, you can also open Copied Stack here.

### Fixed
- Android shares keep all captured text and links in order and report partial deliveries. Pinned verification codes stay out of Quick Shelf previews.
- On iOS, computers with no connection history stay visible. You can choose a shortcut preset even when the computer uses custom bindings.
- On iOS, you can hide or reveal individual verification codes regardless of the default setting. Copied Stack hides cached codes when the original clip is unavailable.

## [0.12.0] - 2026-12-21

The release build stopped during macOS testing. Its changes ship in 0.12.1.

## [0.11.2] - 2026-12-20

### Changed
- Choose **Teams** during setup to share selected clips and files with other people. **Sync my devices** shares clipboard history and is only for devices you own.
- In desktop **Teams**, switch circles to see each inbox, review incoming shares, and check who belongs to the circle and which devices they use.
- Compare the code on both screens when someone nearby asks to join. The owner can choose a circle, create one, or decline.
- Review sensitive items before sending. Choose 5, 10 or 15 seconds for **Undo**. The default is 10 seconds, and nothing is sent until the timer finishes.

### Fixed
- A device removed from personal sync can join as a separate person when it has no other active Teams. Already shared clipboard history remains on the receiving device.
- Desktop reports actual delivery results, including offline devices and partial failures. Retrying keeps the intended devices and items.

## [0.11.1] - 2026-12-19

### Added
- Android and iOS now have a **Teams** tab. Create or join a team, manage members, review offers in **Team Inbox**, and send clips with **Split & Route**.
- Use **Spaces** to separate Personal and Work clips, **Quick Shelf** to search by device, and **Copied Stack** to paste in order. Android launcher shortcuts and iOS Shortcuts open these tools directly.
- Select multiple devices in iPhone and iPad **Transfers** and track the result for each recipient.
- Mobile Settings now includes encrypted history backup and restore, storage limits, and optional email verification codes. The backup limit is 64 MiB. Restored clips enter Personal.
- Search the full mobile history, manage verification code rules and remove sender blocks. Clear unpinned history for one Space on this device.
- Zoom in on Android images, edit tags and extract English text offline. Open, save or share received files on iPhone and iPad.

### Changed
- Android capture methods moved to **Settings**. The lightning button still captures immediately.
- Teams asks you to review a clip again if it changes before you send it.
- Hide the app’s content without changing capture, sync or notification settings.

### Fixed
- A late response from a teammate can no longer reopen a cancelled transfer or prevent a retry.

## [0.10.1] - 2026-12-18

### Fixed
- Android’s launcher and Recents icon now match the UniSync logo. Android and iOS use the same in-app artwork as desktop.
- In Android **Transfers**, choose one or more paired devices before picking files. Each recipient gets a separate transfer. A failed offer leaves that device selected for a retry, and a faster transfer no longer removes files needed by another device.
- iOS now uses the shared light and dark colors, accent palettes and delivery indicators.

## [0.10.0] - 2026-12-18

### Added
- On Android 12 and later, open **Capture → Shizuku capture** to sync new text and supported images in the background while keeping your usual keyboard. This optional feature works in the primary profile with Shizuku running in ADB mode. You must approve shell access and restart Shizuku after a reboot.
- The UniSync notification shows when Shizuku capture needs attention. Manual capture and **Share → UniSync** remain available.

## [0.9.1] - 2026-12-18

### Fixed
- Android can capture Gallery copies while the UniSync keyboard is selected, even when the keyboard is off screen. With another keyboard, choose **Share → UniSync** in Gallery or tap **Capture** in the UniSync notification after copying.
- UniSync recognises supported photos from Gallery providers that report an incorrect file type or offer an unavailable image stream. Captured JPEGs keep a `.jpg` filename.
- Mac offers a PNG alongside common JPEG and TIFF photos for apps that prefer PNG. If the first transfer fails, a download that finishes within 15 seconds can complete the live copy while the clipboard and sync settings remain unchanged.
- Reopening the desktop window refreshes history so photos received while it was hidden appear even if the window missed the sync notification.

## [0.9.0] - 2026-12-18

### Added
- Right-click a clip or a selection in desktop history to see the actions available for those items.
- In Full Size, zoom and pan, select an area, then copy the crop or extract text from just that area.
- After an upgrade, a short guide introduces new or changed features available on that device. It skips tips you have already seen.

### Changed
- Scroll down in desktop history to load older clips. The selection count follows the clips currently loaded.
- Automatic attachment downloads start at 100 MB on new desktop and mobile profiles. In Sync & Privacy, choose a custom limit or switch it off for unlimited downloads by size. Use **Apply to all paired devices** to share the rule. Existing saved preferences are preserved.
- **Hide content** and **Show content** replace Live and Veil in the main window. Hiding content leaves capture and sync settings unchanged.

### Fixed
- Selecting a downloaded screenshot now shows it immediately, including when you return to it. Windows can preview TIFF screenshots from a Mac even when the original filename ends in .png.
- The desktop header and Windows installer use the UniSync app icon. Highlight colours apply to interactive controls, and settings buttons line up with their fields.
- Personal sync continues with older compatible peers. Update suggestions are dismissible. Features that need a newer peer are handled separately.

## [0.8.0] - 2026-12-18

### Added
- **Aether v5.1 Ground-Up Redesign & Solar Iconography**: Rebuilt the Desktop, Web Companion, and Browser Extension experience with `design/tokens.json` v5.1 (Obsidian Chrome Dark & Liquid Pearl Light), Solar Icons (CC-BY-4.0), self-hosted Inter & Geist Mono variable fonts, and strict 4-Plane color + shape semantics (`Personal` Emerald `●`, `Work` Executive Cobalt `■`, `Team` Aether Cyan `◆`, and 8 non-colliding hardware device tints).
- **UniSync Spaces (Personal vs. Work Separation)**: Automatic 4-tier context routing (`<0.5ms`), domain-separated HKDF encryption keys (`k_space_personal` / `k_space_work`), per-device `allowed_spaces` sync grants, instant cross-space flip/peek (`⌘\`` / `Ctrl+\``), **Work Safe** lock, temporary 1-item **Bridge Once (15m)** handoff, and Layer-6 Personal Space Guard in Team Dispatch.
- **Quick Shelf & Quick Copied Stack Native Overlays**: Added a lean 4-label Tauri overlay topology (`main`, pre-warmed `quick-overlay`, lazy `ambient-hud`, ephemeral `shelf-popover`) with a Paste-style bottom **Quick Shelf** (`⌘⇧V` / `Ctrl+Shift+V` / `Super+Shift+V`, `All` + scalable Device Tab Groups), a caret/cursor-anchored **Quick Copied Stack** (`⌥⇧V` / `Alt+Shift+V`) with `Space` Mini-Peek, user-paced **FIFO/LIFO Paste Stack** (`⌘E` / `⌘⇧E` / `⌃⇧V`), and native macOS non-activating `NSPanel` + `AXUIElement` caret anchoring, Windows UIA/Win32 caret + instant DWM transitions, and Linux X11/Wayland overlay triggers.
- **LAN Team Circle & Selective Batch Dispatch**: Cryptographically isolated `/unisync/team/*` QUIC ALPN and wire protocol, Person → Devices tree with signed `UserDeviceBinding`, blinded `_unisync-team._tcp.local.` mDNS discovery, 6-Layer Local Sensitive Item Shield, Split-Route Dispatch Studio for multi-user/multi-device batches, live BLAKE3 Receipt Matrix, Veil-aware Arrival HUD, and quarantined `team_inbox_items`.
- **CLI, Browser Extension & Web Parity**: Added `unisync stack`, `unisync shelf`, `unisync paste-next`, `unisync space`, and `unisync team` CLI commands bridged directly to the live desktop owner over `owner_ipc`, Space-aware Browser Extension Solar UI, and Aether v5.1 Web Companion & Android palette parity.

### Improved
- Simplified the main desktop app into a dedicated **Master–Detail Split Studio** with covering SQLCipher FTS5 search indexes and retired the legacy `920ms` sequential paste sleep loop in favor of zero-focus user-paced Paste Next.

## [0.7.1] - 2026-12-15

### Fixed
- **Desktop Launch Crash (React Error #310)**: Fixed a startup crash where the desktop UI paused to recover immediately after loading clipboard status on launch, caused by a React hook invoked after early startup return guards in `App.tsx`.
- **Rules-of-Hooks Regression Guard**: Added an automated TypeScript AST test across all desktop source files so conditional or post-return hook calls fail CI before release.

## [0.7.0] - 2026-12-15

### Added
- **Zero-Eye-Travel Inline Stream (Desktop, Web, Extension, Mobile)**: Replaced the always-open right inspector default with a single focal clipboard stream where hovering or arrow-selecting reveals an instant 1-click primary action right at the cursor, and clicking or pressing `Space` smoothly expands a recessed inline preview and action drawer directly beneath that item.
- **12px Translucent Circular Delivery Receipts (All Platforms)**: Exposed live QUIC `replica_ack` delivery receipts (`acked_peer_ids`) across Tauri and mobile FFI, rendering whisper-subtle circular badges for local-only, online peers acked, attachments held above the auto-sync size limit, and 100% Circle delivery (translucent Cobalt glass fill) with a clickable per-device breakdown popover.
- **Three Seamless Desktop Surfaces (`Workspace | Shelf | Beam`)**: Added a unified top switcher bridging the Inline Stream Workspace, a translucent Paste-style horizontal Edge Shelf with pinboard tabs and visual cards, and an Ambient Beam transfer experience with circular peer target avatars and a hover-fanned Dropover file stack.
- **Dynamic Content-Aware Actions**: Tailored per-type inline controls across every platform — over-limit file decisions (`Download`, `Keep Offline`, `Raise Limit`), OTP `Auto-Fill & Burn`, Color `HEX / OKLCH / RGB / CSS Var` with WCAG contrast, local Image OCR extraction, URL tracking parameter stripping (`?utm_*`), syntax-colored Code formatting, and local JWT/JSON inspection.
- **iOS & Android v2.0 Craft Upgrades**: Added an iOS `Stream | Masonry` floating Liquid Glass capsule, peer avatar filter strip, and upgraded 2-column Keyboard Extension; added Android inline expandable M3 cards, circular peer filter strip, and a 44dp UniSync IME clip bar with circular receipt dots and quick smart chips.

### Improved
- Updated the unified design system (`DESIGN.md` v2.0 and `design/tokens.json` v2.0) to Obsidian Monochrome (Dark) and Alabaster Paper (Light) with surgical Cobalt as the default accent, verified WCAG 2.2 AA contrast across all surface pairings, and 120fps compositor-only motion with full Reduced Motion support.

## [0.6.0] - 2026-12-13

### Added
- **Cross-Device OTP Bridge**: Automatically detects one-time verification codes across Android notifications/SMS, iOS Shortcuts Personal Automations, Windows notifications, macOS Messages, clipboard copies, and optional local IMAP email, then syncs only the extracted code, service name, and expiry timer over end-to-end encryption — never raw message bodies.
- **Floating OTP Pill & Auto-Clear on Desktop**: Incoming verification codes appear in an always-on-top, non-focus-stealing pill with a live countdown, mask/reveal toggle, 1-click Auto-Paste, Copy, Burn, and **Not an OTP** suppression. Codes auto-copy with OS ephemeral privacy markers and clear automatically on expiry or burn without overwriting newer copies.
- **Smart Web OTP Auto-Fill (Browser Extension)**: Shows an inline autofill chip right above single-field and split 4/6/7/8-box verification code inputs, ranked by matching website domain and bridged locally through `unisync native-host`.
- **Intent-Driven Smart Views (All Platforms)**: Replaced static content-type filters across Desktop, Web, Browser Extension, iOS, and Android with Smart Views — **Live Stream**, **Codes (OTP)**, **Notes & Docs**, **Web & Contacts**, **Dev & Design**, **Media**, and **Files** — while preserving lossless multi-format clipboard fidelity with an inline **Formatted / Plain** switch on rich notes.
- **Actionable Smart Cards**: Zero-network local detectors for OTP countdown cards, Email (`mailto:`), Phone (`tel:`), parcel tracking links, client-side JWT header/claims/expiry decoding, JSON inspection, UUIDs, and OKLCH + WCAG color contrast.
- **Mobile OTP Upgrades**: Added Android multi-layer notification/SMS capture with Android 15 redaction guidance, Samsung One UI battery health checks, 1-tap Active OTP chips in the UniSync Android & iOS keyboards, and iOS `CaptureOtpIntent` App Shortcuts.

### Improved
- Added cross-source OTP deduplication (merging duplicate SMS + email codes for the same login automatically) and instant cross-device CRDT burn/dismiss synchronization.
- Added OTP Settings with customizable expiry presets, custom extraction rules, suppressed sender management, and optional local-only TLS IMAP email bridge (`BODY.PEEK`, never marks messages as read).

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
