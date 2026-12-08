# UniSync iOS

Open `UniSync.xcodeproj` in Xcode 16 or later. The UniSync scheme targets iOS 17 and later. The release archive already places the matching `UniSyncFFI.xcframework` next to the project. For a source checkout, build the framework with the iOS XCFramework steps in `.github/workflows/release.yml` and place it next to the project before building.

Use the UniSync scheme with an installed iPhone Simulator runtime. The release workflow also links the arm64 device build and runs the simulator test suite against an isolated CLI peer. To run those tests locally, build the matching release-mode `unisync-cli` and run from the repository root.

```sh
bash apps/ios/test-simulator.sh apps/ios/UniSync.xcodeproj "$PWD/target/release/unisync"
```

Running on an iPhone requires a development signing team. The current Rust discovery implementation uses multicast, so signed on-device Nearby discovery also requires Apple's multicast networking capability. Address-and-PIN joining is available when a peer is reachable by unicast. See [Apple's local network privacy notes](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy).

Without the native framework, or in Xcode Previews, the UI uses a temporary in-memory history. With the native framework, the store starts the engine in Application Support and calls its capture, search, status and QR-join C ABI exports. Search loads up to 200 records and filters those locally. Records provide previews, not guaranteed full content; pinning, editing and deletion are disabled in native mode because the iOS C ABI does not export those operations. Status and history refresh on app activation and after capture or pairing; no native event subscription is wired. Native errors are shown and do not silently switch to memory storage. Pasteboard reads are user initiated. Sequential copy writes each selected preview at one-second intervals; another app must paste each separately.

This is not a complete production sync client. Secure acceptor PIN generation, full-content retrieval, peer revocation, automatic capture, remote-arrival events and extension integration remain unfinished.

## Native engine

Build the Rust `crates/unisync-ffi` static libraries for device and simulator on a Mac, package them into an XCFramework, and add it to the app target. The bridge is enabled when `canImport(UniSyncFFI)` succeeds. For a linked C library without a Swift-importable module, add `UNISYNC_FFI_LINKED` to the target's Active Compilation Conditions only when the required library symbols are linked. Without either condition the app uses the in-memory fallback. Avoid linking multiple engine instances across processes without a coordinated storage design.

## Extensions

Enable the App Groups entitlement `group.org.unisync.shared` for the app and each extension. Appearance preferences use that suite, falling back to standard defaults if unavailable. Create a Custom Keyboard target and host `KeyboardExtensionView` in a `UIInputViewController`, supplying `textDocumentProxy.insertText`, `advanceToNextInputMode`, Full Access state, and a shared-store reader. Use a system-supported paste action for clipboard access. Create a Share Extension target and host `ShareSheetView` after loading `NSItemProvider` items; its save callback must securely write through the shared engine and complete or cancel the extension request. These views are host-ready components, not complete extension targets or shared-store implementations.

Test on an iOS device and simulator, including native and fallback modes, paste permission, Full Access disabled, extension lifecycle, Dynamic Type, VoiceOver, and both themes. No Xcode project or signing configuration is included.
