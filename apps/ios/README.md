# UniSync iOS

Open Xcode 15 or later on macOS and create an iOS 17+ SwiftUI app target. Add the Swift files in `UniSyncIOS` to the app target. The app target owns `UniSyncApp.swift`; exclude that file from extension targets.

The current UI is a local, in-memory preview: captured items are not persisted or synchronized, and pairing, peer management, automatic capture, and remote arrivals are not wired. Do not ship it as a complete encrypted sync client. Pasteboard reads are user initiated. Sequential copy writes each selected text item at one-second intervals; another app must paste each one separately.

## Native engine

Build the Rust `crates/unisync-ffi` static libraries for device and simulator on a Mac, package them into an XCFramework with a module named `UniSyncFFI`, and add it to the app target. The Swift bridge uses the C ABI in that crate and compiles without the module. The store does not yet start or consume the bridge, and the C ABI currently lacks the iOS exports needed for acceptor PINs, deletion, pinning, and peer revocation. Complete those contracts and securely integrate the engine before enabling sync or persistence. Avoid linking multiple engine instances across processes without a coordinated storage design.

## Extensions

Enable the App Groups entitlement `group.org.unisync.shared` for the app and each extension. Appearance preferences use that suite, falling back to standard defaults if unavailable. Create a Custom Keyboard target and host `KeyboardExtensionView` in a `UIInputViewController`, supplying `textDocumentProxy.insertText`, `advanceToNextInputMode`, Full Access state, and a shared-store reader. Use a system-supported paste action for clipboard access. Create a Share Extension target and host `ShareSheetView` after loading `NSItemProvider` items; its save callback must securely write through the shared engine and complete or cancel the extension request. These views are host-ready components, not complete extension targets or shared-store implementations.

Test on an iOS device and simulator, including paste permission, Full Access disabled, extension lifecycle, Dynamic Type, VoiceOver, and both themes. No Xcode project or signing configuration is included.
