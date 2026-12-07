import Foundation
#if canImport(UIKit)
import UIKit
#endif

// The native C ABI is available only when the XCFramework is linked as UniSyncFFI.
#if canImport(UniSyncFFI)
import UniSyncFFI
#endif
#if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
@_silgen_name("unisync_ffi_start_ios") private func c_start(_ dir: UnsafePointer<CChar>, _ name: UnsafePointer<CChar>, _ port: UInt16) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_get_status") private func c_status() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_search") private func c_search(_ query: UnsafePointer<CChar>?, _ pinned: Bool, _ limit: UInt32) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_capture_text") private func c_capture(_ text: UnsafePointer<CChar>, _ html: UnsafePointer<CChar>?, _ app: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_pair_with_qr") private func c_pair(_ uri: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_free_string") private func c_free(_ ptr: UnsafeMutablePointer<CChar>?)
#endif

public final class UniSyncIOSBridge: @unchecked Sendable {
    public static let shared = UniSyncIOSBridge()
    private init() {}
    #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
    private func take(_ ptr: UnsafeMutablePointer<CChar>?) -> String {
        guard let ptr else { return #"{"ok":false,"error":"null FFI response"}"# }
        defer { c_free(ptr) }
        return String(cString: ptr)
    }
    #endif
    public var available: Bool {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        true
        #else
        false
        #endif
    }
    public func start(dataDir: String, deviceName: String) -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        return dataDir.withCString { dir in deviceName.withCString { take(c_start(dir, $0, 0)) } }
        #else
        return unavailable
        #endif
    }
    public func status() -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        return take(c_status())
        #else
        return unavailable
        #endif
    }
    public func search(query: String? = nil, pinnedOnly: Bool = false, limit: UInt32 = 50) -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        if let query { return query.withCString { take(c_search($0, pinnedOnly, limit)) } }
        return take(c_search(nil, pinnedOnly, limit))
        #else
        return unavailable
        #endif
    }
    public func capture(text: String) -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        return text.withCString { take(c_capture($0, nil, nil)) }
        #else
        return unavailable
        #endif
    }
    public func pairWithQr(_ uri: String) -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        return uri.withCString { take(c_pair($0)) }
        #else
        return unavailable
        #endif
    }
    private var unavailable: String { #"{"ok":false,"error":"Native engine unavailable"}"# }
}
