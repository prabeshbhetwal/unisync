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
private func c_capture_text(
    _ text: UnsafePointer<CChar>,
    _ html: UnsafePointer<CChar>?,
    _ sourceApp: UnsafePointer<CChar>?
) -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_pair_with_qr")
private func c_pair_with_qr(_ uri: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_send_files")
private func c_send_files(
    _ peerId: UnsafePointer<CChar>,
    _ pathsJson: UnsafePointer<CChar>,
    _ note: UnsafePointer<CChar>?
) -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_list_transfers")
private func c_list_transfers() -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_accept_transfer")
private func c_accept_transfer(
    _ transferId: UnsafePointer<CChar>,
    _ saveDir: UnsafePointer<CChar>?
) -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_decline_transfer")
private func c_decline_transfer(
    _ transferId: UnsafePointer<CChar>,
    _ reason: UnsafePointer<CChar>?
) -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_cancel_transfer")
private func c_cancel_transfer(
    _ transferId: UnsafePointer<CChar>,
    _ reason: UnsafePointer<CChar>?
) -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_configure_transfers")
private func c_configure_transfers(
    _ autoAccept: Bool,
    _ downloadDir: UnsafePointer<CChar>?
) -> UnsafeMutablePointer<CChar>?

@_silgen_name("unisync_ffi_check_for_updates")
private func c_check_for_updates(_ feedUrl: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?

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

    public func captureLocalPasteboard(sourceApp: String = "iOS") -> String? {
        guard let text = UIPasteboard.general.string, !text.isEmpty else { return nil }
        return text.withCString { tPtr in
            sourceApp.withCString { sPtr in
                takeString(c_capture_text(tPtr, nil, sPtr))
            }
        }
    }

    public func pairWithQr(_ uri: String) -> String {
        uri.withCString { uPtr in takeString(c_pair_with_qr(uPtr)) }
    }

    // MARK: - Unlimited-Size Direct File Transfer (SendAnywhere / LocalSend)

    public func sendFiles(toPeerId peerId: String, filePaths: [String], note: String? = nil) -> String {
        let jsonData = (try? JSONSerialization.data(withJSONObject: filePaths)) ?? Data("[]".utf8)
        let pathsJson = String(data: jsonData, encoding: .utf8) ?? "[]"
        return peerId.withCString { pPtr in
            pathsJson.withCString { jPtr in
                if let note {
                    return note.withCString { nPtr in
                        takeString(c_send_files(pPtr, jPtr, nPtr))
                    }
                }
                return takeString(c_send_files(pPtr, jPtr, nil))
            }
        }
    }

    public func listTransfers() -> String { takeString(c_list_transfers()) }

    public func acceptTransfer(id: String, saveDir: String? = nil) -> String {
        id.withCString { idPtr in
            if let saveDir {
                return saveDir.withCString { dPtr in
                    takeString(c_accept_transfer(idPtr, dPtr))
                }
            }
            return takeString(c_accept_transfer(idPtr, nil))
        }
    }

    public func declineTransfer(id: String, reason: String? = nil) -> String {
        id.withCString { idPtr in
            if let reason {
                return reason.withCString { rPtr in
                    takeString(c_decline_transfer(idPtr, rPtr))
                }
            }
            return takeString(c_decline_transfer(idPtr, nil))
        }
    }

    public func cancelTransfer(id: String, reason: String? = nil) -> String {
        id.withCString { idPtr in
            if let reason {
                return reason.withCString { rPtr in
                    takeString(c_cancel_transfer(idPtr, rPtr))
                }
            }
            return takeString(c_cancel_transfer(idPtr, nil))
        }
    }

    public func configureTransfers(autoAccept: Bool, downloadDir: String? = nil) -> String {
        if let downloadDir {
            return downloadDir.withCString { dPtr in
                takeString(c_configure_transfers(autoAccept, dPtr))
            }
        }
        return takeString(c_configure_transfers(autoAccept, nil))
    }

    // MARK: - Sparkle 2.0 Appcast Update Check

    public func checkForUpdates(feedUrl: String? = nil) -> String {
        if let feedUrl {
            return feedUrl.withCString { fPtr in
                takeString(c_check_for_updates(fPtr))
            }
        }
        return takeString(c_check_for_updates(nil))
    }

    /// Opens the latest verified release / TestFlight / AltStore update link on iOS.
    public func openUpdateUrl(_ urlString: String) {
        guard let url = URL(string: urlString),
              url.scheme == "https" || url.scheme == "itms-beta" else { return }
        DispatchQueue.main.async {
            UIApplication.shared.open(url, options: [:], completionHandler: nil)
        }
    }
}
