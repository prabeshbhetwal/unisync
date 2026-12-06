// UniSync iOS SwiftUI Bridge — binds directly to `crates/unisync-ffi` C-ABI (`libunisync_ffi.a` / XCFramework).
//
// Build XCFramework on macOS:
//   cargo build -p unisync-ffi --target aarch64-apple-ios --release
//   cargo build -p unisync-ffi --target aarch64-apple-ios-sim --release
//   xcodebuild -create-xcframework -library target/aarch64-apple-ios/release/libunisync_ffi.a \
//     -library target/aarch64-apple-ios-sim/release/libunisync_ffi.a -output UniSyncFFI.xcframework

import Foundation
import UIKit

@_silgen_name("unisync_ffi_start_engine")
private func c_start_engine(_ dataDir: UnsafePointer<CChar>, _ deviceName: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_stop_engine")
private func c_stop_engine() -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_get_status")
private func c_get_status() -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_search_items")
private func c_search_items(_ query: UnsafePointer<CChar>?, _ pinnedOnly: Bool, _ limit: UInt32) -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_capture_text")
private func c_capture_text(_ text: UnsafePointer<CChar>, _ isSensitive: Bool) -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_pair_with_qr")
private func c_pair_with_qr(_ uri: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_free_string")
private func c_free_string(_ ptr: UnsafeMutablePointer<CChar>?)

public final class UniSyncIOSBridge {
    public static let shared = UniSyncIOSBridge()
    private init() {}

    private func takeString(_ ptr: UnsafeMutablePointer<CChar>?) -> String {
        guard let ptr else { return #"{"ok":false,"error":"null ffi pointer"}"# }
        defer { c_free_string(ptr) }
        return String(cString: ptr)
    }

    public func start(dataDir: String, deviceName: String = UIDevice.current.name) -> String {
        dataDir.withCString { dirPtr in
            deviceName.withCString { namePtr in
                takeString(c_start_engine(dirPtr, namePtr))
            }
        }
    }

    public func stop() -> String { takeString(c_stop_engine()) }
    public func status() -> String { takeString(c_get_status()) }

    public func search(query: String? = nil, pinnedOnly: Bool = false, limit: UInt32 = 50) -> String {
        if let query {
            return query.withCString { qPtr in takeString(c_search_items(qPtr, pinnedOnly, limit)) }
        }
        return takeString(c_search_items(nil, pinnedOnly, limit))
    }

    public func captureLocalPasteboard() -> String? {
        guard let text = UIPasteboard.general.string, !text.isEmpty else { return nil }
        return text.withCString { tPtr in takeString(c_capture_text(tPtr, false)) }
    }

    public func pairWithQr(_ uri: String) -> String {
        uri.withCString { uPtr in takeString(c_pair_with_qr(uPtr)) }
    }
}
