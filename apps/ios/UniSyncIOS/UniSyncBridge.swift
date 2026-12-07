import Foundation
#if canImport(UIKit)
import UIKit
#endif

// The native C ABI is available when the XCFramework is linked as UniSyncFFI.
#if canImport(UniSyncFFI)
import UniSyncFFI
#endif

#if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
@_silgen_name("unisync_ffi_start_engine") private func c_start(_ dir: UnsafePointer<CChar>, _ name: UnsafePointer<CChar>, _ port: UInt16) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_stop_engine") private func c_stop() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_get_status") private func c_status() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_refresh_connectivity") private func c_refresh_connectivity() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_search_items") private func c_search(_ query: UnsafePointer<CChar>?, _ pinned: Bool, _ limit: UInt32) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_capture_text") private func c_capture(_ text: UnsafePointer<CChar>, _ html: UnsafePointer<CChar>?, _ app: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_pair_with_qr") private func c_pair(_ uri: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_request_nearby_pairing") private func c_request_nearby(_ id: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_respond_to_nearby_pairing") private func c_respond_nearby(_ id: UnsafePointer<CChar>, _ approve: Bool) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_send_files") private func c_send_files(_ peerId: UnsafePointer<CChar>, _ pathsJson: UnsafePointer<CChar>, _ note: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_list_transfers") private func c_list_transfers() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_accept_transfer") private func c_accept_transfer(_ transferId: UnsafePointer<CChar>, _ saveDir: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_decline_transfer") private func c_decline_transfer(_ transferId: UnsafePointer<CChar>, _ reason: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_cancel_transfer") private func c_cancel_transfer(_ transferId: UnsafePointer<CChar>, _ reason: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_configure_transfers") private func c_configure_transfers(_ autoAccept: Bool, _ downloadDir: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_check_for_updates") private func c_check_for_updates(_ feedUrl: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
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

    public func stop() -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        return take(c_stop())
        #else
        return unavailable
        #endif
    }

    public func refreshConnectivity() -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        return take(c_refresh_connectivity())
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

    public func capture(text: String, sourceApp: String? = "iOS") -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        return text.withCString { tPtr in
            if let sourceApp {
                return sourceApp.withCString { take(c_capture(tPtr, nil, $0)) }
            }
            return take(c_capture(tPtr, nil, nil))
        }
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

    public func requestNearbyPairing(_ id: String) -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        return id.withCString { take(c_request_nearby($0)) }
        #else
        return unavailable
        #endif
    }

    public func respondToNearbyPairing(_ id: String, approve: Bool) -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        return id.withCString { take(c_respond_nearby($0, approve)) }
        #else
        return unavailable
        #endif
    }

    // MARK: - Unlimited-Size Direct File Transfer (SendAnywhere / LocalSend)

    public func sendFiles(toPeerId peerId: String, filePaths: [String], note: String? = nil) -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        let jsonData = (try? JSONSerialization.data(withJSONObject: filePaths)) ?? Data("[]".utf8)
        let pathsJson = String(data: jsonData, encoding: .utf8) ?? "[]"
        return peerId.withCString { pPtr in
            pathsJson.withCString { jPtr in
                if let note {
                    return note.withCString { nPtr in take(c_send_files(pPtr, jPtr, nPtr)) }
                }
                return take(c_send_files(pPtr, jPtr, nil))
            }
        }
        #else
        return unavailable
        #endif
    }

    public func listTransfers() -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        return take(c_list_transfers())
        #else
        return unavailable
        #endif
    }

    public func acceptTransfer(id: String, saveDir: String? = nil) -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        return id.withCString { idPtr in
            if let saveDir {
                return saveDir.withCString { take(c_accept_transfer(idPtr, $0)) }
            }
            return take(c_accept_transfer(idPtr, nil))
        }
        #else
        return unavailable
        #endif
    }

    public func declineTransfer(id: String, reason: String? = nil) -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        return id.withCString { idPtr in
            if let reason {
                return reason.withCString { take(c_decline_transfer(idPtr, $0)) }
            }
            return take(c_decline_transfer(idPtr, nil))
        }
        #else
        return unavailable
        #endif
    }

    public func cancelTransfer(id: String, reason: String? = nil) -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        return id.withCString { idPtr in
            if let reason {
                return reason.withCString { take(c_cancel_transfer(idPtr, $0)) }
            }
            return take(c_cancel_transfer(idPtr, nil))
        }
        #else
        return unavailable
        #endif
    }

    public func configureTransfers(autoAccept: Bool, downloadDir: String? = nil) -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        if let downloadDir {
            return downloadDir.withCString { take(c_configure_transfers(autoAccept, $0)) }
        }
        return take(c_configure_transfers(autoAccept, nil))
        #else
        return unavailable
        #endif
    }

    // MARK: - Sparkle 2.0 Appcast Update Check

    public func checkForUpdates(feedUrl: String? = nil) -> String {
        #if canImport(UniSyncFFI) || UNISYNC_FFI_LINKED
        if let feedUrl {
            return feedUrl.withCString { take(c_check_for_updates($0)) }
        }
        return take(c_check_for_updates(nil))
        #else
        return unavailable
        #endif
    }

    /// Opens the latest verified release / TestFlight / AltStore update link on iOS.
    public func openUpdateUrl(_ urlString: String) {
        #if canImport(UIKit)
        guard let url = URL(string: urlString),
              url.scheme == "https" || url.scheme == "itms-beta" else { return }
        DispatchQueue.main.async {
            UIApplication.shared.open(url, options: [:], completionHandler: nil)
        }
        #endif
    }

    private var unavailable: String { #"{"ok":false,"error":"Native engine unavailable"}"# }
}
