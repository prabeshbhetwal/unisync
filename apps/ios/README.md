# UniSync iOS

Open `UniSync.xcodeproj` in Xcode 16 or later. The `UniSync` scheme targets iOS 17 and later and embeds the `UniSyncShareExtension` (`org.unisync.ios.share`) Share Extension target alongside the main app (`org.unisync.ios`). The GitHub release archive is an unsigned Xcode-source + `UniSyncFFI.xcframework` bundle with the framework placed next to the project. For a source checkout, build the framework with the iOS XCFramework steps in `.github/workflows/release.yml` and place it next to the project before building.

Use the `UniSync` scheme with an installed iPhone Simulator runtime, or `UniSyncSharedTests` to run the shared queue, migration, owner-lock, policy, and item-extraction unit tests. The release workflow links both the main app and embedded Share Extension for arm64 iOS and iOS Simulator, and runs the simulator test suite against an isolated CLI peer:

```sh
bash apps/ios/test-simulator.sh apps/ios/UniSync.xcodeproj "$PWD/target/release/unisync"
```

## Teams and personal devices

Open **Teams → Teams & members** to create a team or join by invitation. Allow local network access for nearby discovery. Review incoming offers in **Team Inbox** and use **Send to Team** to send clips. Team items stay separate from personal history until explicitly promoted.

Open **Transfers** to send files to several of your own paired devices. Each recipient has an independent result. If you choose recipients in the Share extension, open Transfers to review and send the queued files. Retry failed recipients without resending to those that already accepted the transfer.

**Spaces**, **Quick Shelf** and **Copied Stack** are under Teams. You can open the shelf, inbox or stack from Shortcuts.

## Clipboard & Sync, Keep Offline, and Transfers

- **Clipboard & Sync policy** (Settings → Clipboard & Sync) controls receiving-device behavior:
  - **Off (history only)**: syncs clipboard history only; never auto-downloads attachments or updates the system clipboard.
  - **Text and links only**: applies incoming text/links to `UIPasteboard.general` when there is no newer local clipboard revision; attachments remain manual.
  - **Text + attachments** defaults to **100 MB** per copied selection. Turn off **Set a custom limit** for automatic downloads of any size, or enter a positive MB amount and tap **Save**. Existing local and shared rules are preserved.
  - Choose **Save** for a local override or **Apply to all paired devices** (propagates across the Circle, including devices previously set locally; a later local change overrides until a newer shared rule is applied).
- **Keep Offline**: images and files offer a persistent **Keep Offline** action in item details, context menus, and multi-select mode (`unisync_ios_keep_clipboard_item_offline`) alongside manual **Download**, **Open**, **Save to Files**, and **Share**.
- **Truthful background transfer status**: when iOS moves UniSync to the background, active file transfers receive a bounded `beginBackgroundTask` grace window before UniSync stops the engine and releases ownership. Any transfer that cannot finish before iOS suspends the app is surfaced truthfully under **Interrupted by iOS** instead of remaining stuck as transferring.

## Share Extension (`UniSyncShareExtension`) & App Group Profile Migration

Both `UniSync` (`UniSync.entitlements`) and `UniSyncShareExtension` (`UniSyncShareExtension.entitlements`) declare App Group `group.org.unisync.shared`.

- **Pre-upgrade identity preservation**: on launch with App Group `group.org.unisync.shared` enabled, UniSync copies any existing pre-upgrade profile (`identity.vault`, `unisync.db`, `blobs/`, `clipboard-imports/`, `received-files/`) from `<AppContainer>/Library/Application Support/UniSync` into `<AppGroup>/Library/Application Support/UniSync` via an atomic staging copy, retains the original legacy directory intact as backup, and runs `unisync_ios_rebase_clipboard_paths` under the exclusive owner lock before starting the engine. Existing `UserDefaults.standard` appearance preferences are also migrated to the shared suite.
- **Exclusive owner lock & host suspension handoff**: `DataDirOwnerLock` enforces single-process ownership (`instance.lock` / `instance.owner`, matching `unisync-presence`). When the host app enters the background (`didEnterBackground`), it stops `UniSyncEngine` and releases `instance.lock` before iOS suspends SQLite WAL — avoiding `0xdead10cc` termination and allowing the Share Extension to run even when UniSync was previously opened and minimized.
- **Closed-app Share delivery & durable queue**: `UniSyncShareExtension` extracts text, URLs, images, videos, and files using Apple-supported streaming `NSItemProvider` APIs, writes a durable entry in `SharedImportQueue` first, and attempts brief user-authorised P2P delivery through `UniSyncFFI.xcframework` under `DataDirOwnerLock`. Clipboard delivery is only reported as **Shared** after durable replica ACKs are confirmed via `unisync_ios_clipboard_delivery_status` for every newly captured item; otherwise it truthfully reports **Saved to history · Waiting for a device** or **Queued for UniSync** without claiming delivery.

## Provisioning & Platform Limits

- **Unsigned release archive & Simulator**: CI builds unsigned (`CODE_SIGNING_ALLOWED=NO`) for `generic/platform=iOS` and `generic/platform=iOS Simulator`. On iOS Simulator, Xcode ad-hoc signing activates `group.org.unisync.shared` so App Group container sharing and `UniSyncSharedTests` work locally. If a build runs without the App Group entitlement enabled, UniSync falls back safely to its private Application Support directory and displays the missing-group diagnostic in Settings and the Share Extension.
- **Physical iPhone signing**: running on a physical iPhone requires a paid Apple Developer Team with provisioning profiles for BOTH `org.unisync.ios` and `org.unisync.ios.share` enabling App Group `group.org.unisync.shared`. LAN mDNS discovery on physical iOS devices also requires Apple's multicast networking entitlement (`com.apple.developer.networking.multicast`) per bundle ID; address-and-PIN joining and iroh/relay paths remain available over unicast. See [Apple's local network privacy notes](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy).
- **Extension execution & memory limits**: iOS enforces a strict Share Extension memory ceiling (~120 MB) and terminates extensions shortly after dismissal. Large videos/files and transfers that exceed the brief Share Sheet window remain safely queued in the App Group container for the main app to finish when opened. Public Apple APIs do not allow a Share Extension to launch the containing app automatically.

## Native Engine & Custom Keyboard

`UniSync` and `UniSyncShareExtension` both link `UniSyncFFI.xcframework` (`crates/unisync-ffi/include/unisync_ffi.h`), `Network`, `Security`, `SystemConfiguration`, and `libresolv`. `KeyboardExtensionView` remains a host-ready SwiftUI component for a Custom Keyboard `UIInputViewController` target.
