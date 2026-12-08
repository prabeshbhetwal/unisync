# UniSync iOS

Open `UniSync.xcodeproj` in Xcode 16 or later. The UniSync scheme targets iOS 17 and later. The release archive already places the matching `UniSyncFFI.xcframework` next to the project. For a source checkout, build the framework with the iOS XCFramework steps in `.github/workflows/release.yml` and place it next to the project before building.

Use the UniSync scheme with an installed iPhone Simulator runtime. The release workflow also links the arm64 device build and runs the simulator test suite against an isolated CLI peer. To run those tests locally, build the matching release-mode `unisync-cli` and run from the repository root.

```sh
bash apps/ios/test-simulator.sh apps/ios/UniSync.xcodeproj "$PWD/target/release/unisync"
```

Running on an iPhone requires a development signing team. The current Rust discovery implementation uses multicast, so signed on-device Nearby discovery also requires Apple's multicast networking capability. Address-and-PIN joining is available when a peer is reachable by unicast. See [Apple's local network privacy notes](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy).

The native app stores clipboard history in Application Support and refreshes it while the app is active. System Paste and Import Files capture the original supported content. File actions retrieve a remote attachment from the Circle on demand and make a local copy available to Quick Look, the Files picker, or the share sheet. Native pin changes persist and sync with the Circle. Use the active Circle screen to offer a rotating six-digit PIN and copy its connection address.

iOS pasteboard access is user initiated. The app surfaces native engine errors and requires the matching framework for its Xcode target. Preview builds can use temporary in-memory history. Peer revocation and editing or deleting synced clips are available on desktop.

## Native engine

The checked-in target links the device or simulator slice of `UniSyncFFI.xcframework` and uses the ABI in `crates/unisync-ffi/include/unisync_ffi.h`. Build the two Rust static libraries from the same commit as the Swift sources. The target links Network, Security, System Configuration, and the system resolver library.

## Extensions

Enable the App Groups entitlement `group.org.unisync.shared` for the app and each extension. Appearance preferences use that suite, falling back to standard defaults if unavailable. Create a Custom Keyboard target and host `KeyboardExtensionView` in a `UIInputViewController`, supplying `textDocumentProxy.insertText`, `advanceToNextInputMode`, Full Access state, and a shared-store reader. Use a system-supported paste action for clipboard access. Create a Share Extension target and host `ShareSheetView` after loading `NSItemProvider` items; its save callback must securely write through the shared engine and complete or cancel the extension request. These views are host-ready components, not complete extension targets or shared-store implementations.

The checked-in target builds the main app. A development team and entitlements are required to build standalone extension targets.
