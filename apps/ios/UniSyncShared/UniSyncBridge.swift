import Darwin
import Foundation

// The native C ABI is available when the XCFramework is linked into the target (`UNISYNC_FFI_LINKED`).
#if UNISYNC_FFI_LINKED && canImport(UniSyncFFI)
import UniSyncFFI
#endif

enum NativeEvent: Sendable {
    case changed, remotePaste(UUID), pairingCompleted
}

#if UNISYNC_FFI_LINKED
private typealias NativeEventCallback = @convention(c) (UInt8, UnsafePointer<CChar>?) -> Void
private typealias KeychainLoadCallback = @convention(c) (
    UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    UnsafeMutablePointer<Int>?
) -> Int32
private typealias KeychainSaveCallback = @convention(c) (UnsafePointer<UInt8>?, Int) -> Int32
private typealias KeychainFreeCallback = @convention(c) (UnsafeMutablePointer<UInt8>?, Int) -> Void

private let sharedKeychainVaultInstance = SharedKeychainVault()

private let keychainLoadTrampoline: KeychainLoadCallback = { outPtr, outLen in
    guard let outPtr, let outLen else { return -1 }
    do {
        guard var secret = try sharedKeychainVaultInstance.load(), !secret.isEmpty else {
            outPtr.pointee = nil
            outLen.pointee = 0
            return 1
        }
        defer { SharedKeychainVault.zeroize(&secret) }
        let buf = UnsafeMutablePointer<UInt8>.allocate(capacity: secret.count)
        secret.copyBytes(to: buf, count: secret.count)
        outPtr.pointee = buf
        outLen.pointee = secret.count
        return 0
    } catch {
        outPtr.pointee = nil
        outLen.pointee = 0
        return -2
    }
}

private let keychainSaveTrampoline: KeychainSaveCallback = { dataPtr, len in
    guard let dataPtr, len > 0 else { return -1 }
    var secret = Data(bytes: dataPtr, count: len)
    defer { SharedKeychainVault.zeroize(&secret) }
    do {
        try sharedKeychainVaultInstance.save(secret)
        return 0
    } catch {
        return -2
    }
}

private let keychainFreeTrampoline: KeychainFreeCallback = { ptr, len in
    guard let ptr else { return }
    if len > 0 {
        _ = memset_s(ptr, len, 0, len)
    }
    ptr.deallocate()
}

private let receiveNativeEvent: NativeEventCallback = { kind, itemID in
    let event: NativeEvent
    switch kind {
    case 1:
        guard let itemID, let id = UUID(uuidString: String(cString: itemID)) else { return }
        event = .remotePaste(id)
    case 2: event = .pairingCompleted
    default: event = .changed
    }
    Task { @MainActor in UniSyncIOSBridge.onEvent?(event) }
}
#endif

#if UNISYNC_FFI_LINKED && canImport(UniSyncFFI)
private let c_register_keychain_vault = unisync_ffi_register_keychain_vault
private let c_start_with_options = unisync_ffi_start_ios_with_options
private let c_stop = unisync_ffi_stop_engine
private let c_status = unisync_ffi_get_status
private let c_refresh_connectivity = unisync_ffi_refresh_connectivity
private let c_search = unisync_ffi_search_items
private let c_workspace = unisync_ffi_workspace
private let c_capture_text = unisync_ffi_capture_ios_text
private let c_capture_image = unisync_ffi_capture_ios_image
private let c_capture_files = unisync_ffi_capture_ios_files
private let c_cleanup_imports = unisync_ffi_cleanup_ios_clipboard_imports
private let c_item_text = unisync_ffi_item_text
private let c_materialize = unisync_ffi_materialize_item
private let c_pin = unisync_ffi_set_pinned
private let c_delete_item = unisync_ffi_delete_item
private let c_restore_item = unisync_ffi_restore_item
private let c_promote_item = unisync_ffi_promote_item
private let c_edit_text = unisync_ffi_edit_text
private let c_set_tags = unisync_ffi_set_tags
private let c_set_ocr_text = unisync_ffi_set_ocr_text
private let c_set_device_name = unisync_ffi_set_device_name
private let c_start_pairing = unisync_ffi_start_pairing
private let c_offer_pin = unisync_ffi_offer_ios_pin
private let c_cancel_pin = unisync_ffi_cancel_ios_pin
private let c_join_pin = unisync_ffi_join_ios_pin
private let c_pair = unisync_ffi_pair_with_qr
private let c_join_details = unisync_ffi_pairing_join_details
private let c_join_with_pin = unisync_ffi_join_with_pin
private let c_join_with_qr = unisync_ffi_join_with_qr
private let c_request_nearby = unisync_ffi_request_nearby_pairing
private let c_respond_nearby = unisync_ffi_respond_to_nearby_pairing
private let c_revoke_device = unisync_ffi_revoke_device
private let c_configure_relay = unisync_ffi_configure_relay
private let c_send_files = unisync_ffi_send_files
private let c_list_transfers = unisync_ffi_list_transfers
private let c_accept_transfer = unisync_ffi_accept_transfer
private let c_decline_transfer = unisync_ffi_decline_transfer
private let c_cancel_transfer = unisync_ffi_cancel_transfer
private let c_configure_transfers = unisync_ffi_configure_transfers
private let c_check_for_updates = unisync_ffi_check_for_updates
private let c_get_clipboard_download_policy = unisync_ios_get_clipboard_download_policy
private let c_set_clipboard_download_policy = unisync_ios_set_clipboard_download_policy
private let c_keep_clipboard_item_offline = unisync_ios_keep_clipboard_item_offline
private let c_rebase_clipboard_paths = unisync_ios_rebase_clipboard_paths
private let c_clipboard_delivery_status = unisync_ios_clipboard_delivery_status
private let c_capture_otp = unisync_ffi_capture_otp
private let c_consume_otp = unisync_ffi_consume_otp
private let c_dismiss_otp = unisync_ffi_dismiss_otp
private let c_list_active_otps = unisync_ffi_list_active_otps
private let c_get_otp_config = unisync_ffi_get_otp_config
private let c_set_otp_config = unisync_ffi_set_otp_config
private let c_smart_lens_counts = unisync_ffi_smart_lens_counts
private let c_free = unisync_ffi_free_string
#elseif UNISYNC_FFI_LINKED
@_silgen_name("unisync_ffi_register_keychain_vault") private func c_register_keychain_vault(_ loadCb: KeychainLoadCallback?, _ saveCb: KeychainSaveCallback?, _ freeCb: KeychainFreeCallback?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_start_ios_with_options") private func c_start_with_options(_ dir: UnsafePointer<CChar>, _ name: UnsafePointer<CChar>, _ port: UInt16, _ callback: NativeEventCallback?, _ lowMemory: Bool) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_stop_engine") private func c_stop() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_get_status") private func c_status() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_refresh_connectivity") private func c_refresh_connectivity() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_search_items") private func c_search(_ query: UnsafePointer<CChar>?, _ pinned: Bool, _ limit: UInt32) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_workspace") private func c_workspace(_ operation: UnsafePointer<CChar>, _ args: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_capture_ios_text") private func c_capture_text(_ json: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_capture_ios_image") private func c_capture_image(_ bytes: UnsafePointer<UInt8>?, _ length: Int, _ json: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_capture_ios_files") private func c_capture_files(_ json: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_cleanup_ios_clipboard_imports") private func c_cleanup_imports() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_item_text") private func c_item_text(_ id: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_materialize_item") private func c_materialize(_ id: UnsafePointer<CChar>, _ path: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_set_pinned") private func c_pin(_ id: UnsafePointer<CChar>, _ pinned: Bool) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_delete_item") private func c_delete_item(_ id: UnsafePointer<CChar>, _ localOnly: Bool) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_restore_item") private func c_restore_item(_ id: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_promote_item") private func c_promote_item(_ id: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_edit_text") private func c_edit_text(_ id: UnsafePointer<CChar>, _ newText: UnsafePointer<CChar>, _ newHtml: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_set_tags") private func c_set_tags(_ id: UnsafePointer<CChar>, _ tagsJson: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_set_ocr_text") private func c_set_ocr_text(_ id: UnsafePointer<CChar>, _ ocrText: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_set_device_name") private func c_set_device_name(_ deviceName: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_start_pairing") private func c_start_pairing(_ qrMode: Bool) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_offer_ios_pin") private func c_offer_pin() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_cancel_ios_pin") private func c_cancel_pin()
@_silgen_name("unisync_ffi_join_ios_pin") private func c_join_pin(_ address: UnsafePointer<CChar>, _ pin: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_pair_with_qr") private func c_pair(_ uri: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_pairing_join_details") private func c_join_details(_ uri: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_join_with_pin") private func c_join_with_pin(_ address: UnsafePointer<CChar>, _ pin: UnsafePointer<CChar>, _ replaceCircle: Bool, _ circle: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_join_with_qr") private func c_join_with_qr(_ uri: UnsafePointer<CChar>, _ replaceCircle: Bool, _ circle: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_request_nearby_pairing") private func c_request_nearby(_ id: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_respond_to_nearby_pairing") private func c_respond_nearby(_ id: UnsafePointer<CChar>, _ approve: Bool) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_revoke_device") private func c_revoke_device(_ deviceId: UnsafePointer<CChar>, _ reason: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_configure_relay") private func c_configure_relay(_ url: UnsafePointer<CChar>?, _ token: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_send_files") private func c_send_files(_ peerId: UnsafePointer<CChar>, _ pathsJson: UnsafePointer<CChar>, _ note: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_list_transfers") private func c_list_transfers() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_accept_transfer") private func c_accept_transfer(_ transferId: UnsafePointer<CChar>, _ saveDir: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_decline_transfer") private func c_decline_transfer(_ transferId: UnsafePointer<CChar>, _ reason: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_cancel_transfer") private func c_cancel_transfer(_ transferId: UnsafePointer<CChar>, _ reason: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_configure_transfers") private func c_configure_transfers(_ autoAccept: Bool, _ downloadDir: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_check_for_updates") private func c_check_for_updates(_ feedUrl: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ios_get_clipboard_download_policy") private func c_get_clipboard_download_policy() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ios_set_clipboard_download_policy") private func c_set_clipboard_download_policy(_ mode: UnsafePointer<CChar>, _ limitBytes: UInt64, _ applyToCircle: Bool) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ios_keep_clipboard_item_offline") private func c_keep_clipboard_item_offline(_ id: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ios_rebase_clipboard_paths") private func c_rebase_clipboard_paths(_ oldDir: UnsafePointer<CChar>, _ sharedDir: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ios_clipboard_delivery_status") private func c_clipboard_delivery_status(_ id: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_capture_otp") private func c_capture_otp(_ inputJson: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_consume_otp") private func c_consume_otp(_ itemId: UnsafePointer<CChar>, _ burn: Bool) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_dismiss_otp") private func c_dismiss_otp(_ itemId: UnsafePointer<CChar>, _ suppressSender: Bool) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_list_active_otps") private func c_list_active_otps() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_get_otp_config") private func c_get_otp_config() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_set_otp_config") private func c_set_otp_config(_ configJson: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_smart_lens_counts") private func c_smart_lens_counts() -> UnsafeMutablePointer<CChar>?
@_silgen_name("unisync_ffi_free_string") private func c_free(_ ptr: UnsafeMutablePointer<CChar>?)
#endif

// Shutdown closes admission before waiting, so callers cannot keep the native
// engine alive indefinitely by starting more work while it is draining.
final class NativeCallGate: @unchecked Sendable {
    private let condition = NSCondition()
    private var accepting = false
    private var inFlight = 0

    func begin() -> Bool {
        condition.lock()
        defer { condition.unlock() }
        guard accepting else { return false }
        inFlight += 1
        return true
    }

    func end() {
        condition.lock()
        inFlight -= 1
        if inFlight == 0 { condition.broadcast() }
        condition.unlock()
    }

    func close() {
        condition.lock()
        accepting = false
        condition.unlock()
    }

    func waitUntilIdle() {
        condition.lock()
        while inFlight != 0 { condition.wait() }
        condition.unlock()
    }

    func open() {
        condition.lock()
        accepting = true
        condition.unlock()
    }
}

public final class UniSyncIOSBridge: @unchecked Sendable {
    public static let shared = UniSyncIOSBridge()
    @MainActor static var onEvent: ((NativeEvent) -> Void)?
    private init() {}

    #if UNISYNC_FFI_LINKED
    private let calls = NativeCallGate()

    private func take(_ call: @autoclosure () -> UnsafeMutablePointer<CChar>?) -> String {
        guard !Task.isCancelled, calls.begin() else { return unavailable }
        defer { calls.end() }
        return takeRaw(call())
    }

    private func takeRaw(_ ptr: UnsafeMutablePointer<CChar>?) -> String {
        guard let ptr else { return #"{"ok":false,"error":"null FFI response"}"# }
        defer { c_free(ptr) }
        return String(cString: ptr)
    }
    #endif

    public var available: Bool {
        #if UNISYNC_FFI_LINKED
        true
        #else
        false
        #endif
    }

    @discardableResult
    public func registerSharedKeychainVault() -> Bool {
        #if UNISYNC_FFI_LINKED
        // Probe Keychain access first so unsigned test environments without Keychain entitlements
        // fall back cleanly to the hardened 0600 excluded-from-backup file vault.
        do {
            _ = try sharedKeychainVaultInstance.load()
        } catch {
            _ = takeRaw(c_register_keychain_vault(nil, nil, nil))
            return false
        }
        let resp = takeRaw(
            c_register_keychain_vault(
                keychainLoadTrampoline,
                keychainSaveTrampoline,
                keychainFreeTrampoline
            )
        )
        return resp.contains(#""ok":true"#)
        #else
        return false
        #endif
    }

    public func start(dataDir: String, deviceName: String, lowMemory: Bool = false) -> String {
        #if UNISYNC_FFI_LINKED
        let response = dataDir.withCString { dir in
            deviceName.withCString {
                takeRaw(c_start_with_options(dir, $0, 0, receiveNativeEvent, lowMemory))
            }
        }
        if let started = try? JSONDecoder().decode(NativeResult<NativeStart>.self, from: Data(response.utf8)),
           started.ok {
            let enabled = UniSyncSharedContainer.sharedDefaults()
                .object(forKey: UniSyncSharedContainer.autoAcceptTransfersKey) as? Bool
            if let policy = enabled ?? (lowMemory ? false : nil) {
                _ = takeRaw(c_configure_transfers(policy, nil))
            }
            if !Task.isCancelled { calls.open() }
        }
        return response
        #else
        return unavailable
        #endif
    }

    public func stop() -> String {
        #if UNISYNC_FFI_LINKED
        calls.close()
        calls.waitUntilIdle()
        return takeRaw(c_stop())
        #else
        return unavailable
        #endif
    }

    // The profile owner calls this synchronously before scheduling the blocking stop.
    func closeEngineAdmission() {
        #if UNISYNC_FFI_LINKED
        calls.close()
        #endif
    }

    public func refreshConnectivity() -> String {
        #if UNISYNC_FFI_LINKED
        return take(c_refresh_connectivity())
        #else
        return unavailable
        #endif
    }

    public func status() -> String {
        #if UNISYNC_FFI_LINKED
        return take(c_status())
        #else
        return unavailable
        #endif
    }

    func workspace(_ operation: String, _ arguments: String) -> String {
        #if UNISYNC_FFI_LINKED
        return operation.withCString { op in
            arguments.withCString { args in take(c_workspace(op, args)) }
        }
        #else
        return unavailable
        #endif
    }

    public func search(query: String? = nil, pinnedOnly: Bool = false, limit: UInt32 = 50) -> String {
        #if UNISYNC_FFI_LINKED
        if let query { return query.withCString { take(c_search($0, pinnedOnly, limit)) } }
        return take(c_search(nil, pinnedOnly, limit))
        #else
        return unavailable
        #endif
    }

    func capture(_ text: NativeTextInput) -> String {
        #if UNISYNC_FFI_LINKED
        return withJSON(text) { take(c_capture_text($0)) }
        #else
        return unavailable
        #endif
    }

    func capture(image: Data, metadata: NativeImageInput) -> String {
        #if UNISYNC_FFI_LINKED
        return withJSON(metadata) { json in
            image.withUnsafeBytes { buffer in
                take(c_capture_image(buffer.bindMemory(to: UInt8.self).baseAddress, buffer.count, json))
            }
        }
        #else
        return unavailable
        #endif
    }

    func capture(files: NativeFilesInput) -> String {
        #if UNISYNC_FFI_LINKED
        return withJSON(files) { take(c_capture_files($0)) }
        #else
        return unavailable
        #endif
    }

    func cleanupClipboardImports() {
        #if UNISYNC_FFI_LINKED
        _ = take(c_cleanup_imports())
        #endif
    }

    func itemText(_ id: UUID) -> String {
        #if UNISYNC_FFI_LINKED
        return id.uuidString.withCString { take(c_item_text($0)) }
        #else
        return unavailable
        #endif
    }

    func materialize(_ id: UUID, to url: URL) -> String {
        #if UNISYNC_FFI_LINKED
        return id.uuidString.withCString { itemID in url.path.withCString { take(c_materialize(itemID, $0)) } }
        #else
        return unavailable
        #endif
    }

    func setPinned(_ id: UUID, pinned: Bool) -> String {
        #if UNISYNC_FFI_LINKED
        return id.uuidString.withCString { take(c_pin($0, pinned)) }
        #else
        return unavailable
        #endif
    }

    // MARK: - Clipboard Download Policy & Persistent Keep Offline

    public func clipboardDownloadPolicy() -> String {
        #if UNISYNC_FFI_LINKED
        return take(c_get_clipboard_download_policy())
        #else
        return unavailable
        #endif
    }

    public func setClipboardDownloadPolicy(mode: String, limitBytes: UInt64, applyToCircle: Bool) -> String {
        #if UNISYNC_FFI_LINKED
        return mode.withCString { take(c_set_clipboard_download_policy($0, limitBytes, applyToCircle)) }
        #else
        return unavailable
        #endif
    }

    public func keepClipboardItemOffline(_ id: UUID) -> String {
        #if UNISYNC_FFI_LINKED
        return id.uuidString.withCString { take(c_keep_clipboard_item_offline($0)) }
        #else
        return unavailable
        #endif
    }

    public func rebaseClipboardPaths(oldDir: String, sharedDir: String) -> String {
        #if UNISYNC_FFI_LINKED
        return oldDir.withCString { oldPtr in
            sharedDir.withCString { sharedPtr in
                takeRaw(c_rebase_clipboard_paths(oldPtr, sharedPtr))
            }
        }
        #else
        return unavailable
        #endif
    }

    public func clipboardDeliveryStatus(_ id: UUID) -> String {
        #if UNISYNC_FFI_LINKED
        return id.uuidString.withCString { take(c_clipboard_delivery_status($0)) }
        #else
        return unavailable
        #endif
    }

    /// Parses a `clipboardDeliveryStatus` JSON envelope into acknowledged peer device IDs.
    public static func parseDeliveryAckPeerIDs(from json: String) -> [String]? {
        parseDeliveryStatus(from: json)?.acknowledged_device_ids
    }

    static func parseDeliveryStatus(from json: String) -> NativeClipboardDeliveryStatus? {
        guard let result = try? JSONDecoder().decode(
            NativeResult<NativeClipboardDeliveryStatus>.self,
            from: Data(json.utf8)
        ), result.ok, let data = result.data else {
            return nil
        }
        return data
    }

    /// Fetches and decodes live delivery ack peer IDs for an item when the native engine is linked.
    public func decodedDeliveryAckPeerIDs(for id: UUID) -> [String]? {
        Self.parseDeliveryAckPeerIDs(from: clipboardDeliveryStatus(id))
    }

    // MARK: - Pairing

    func offerPin() -> String {
        #if UNISYNC_FFI_LINKED
        return take(c_offer_pin())
        #else
        return unavailable
        #endif
    }

    func cancelPin() {
        #if UNISYNC_FFI_LINKED
        guard calls.begin() else { return }
        defer { calls.end() }
        c_cancel_pin()
        #endif
    }

    func joinPin(address: String, pin: String) -> String {
        #if UNISYNC_FFI_LINKED
        return address.withCString { target in pin.withCString { take(c_join_pin(target, $0)) } }
        #else
        return unavailable
        #endif
    }

    #if UNISYNC_FFI_LINKED
    private func withJSON<Value: Encodable>(_ value: Value, perform: (UnsafePointer<CChar>) -> String) -> String {
        guard let data = try? JSONEncoder().encode(value) else {
            return #"{"ok":false,"error":"Could not encode clipboard data."}"#
        }
        return String(decoding: data, as: UTF8.self).withCString(perform)
    }
    #endif

    public func pairWithQr(_ uri: String) -> String {
        #if UNISYNC_FFI_LINKED
        return uri.withCString { take(c_pair($0)) }
        #else
        return unavailable
        #endif
    }

    /// What joining would do: the name in the link, whether it leaves the current Circle, and `circle`
    /// to pass back when joining. Use an empty link for a PIN. Contacts no device.
    func pairingJoinDetails(_ uri: String) -> String {
        #if UNISYNC_FFI_LINKED
        return uri.withCString { take(c_join_details($0)) }
        #else
        return unavailable
        #endif
    }

    /// `replaceCircle` is the person's agreement to leave a Circle that has other devices. `circle` is the
    /// Circle they were shown. If it changed, nothing is saved and the call fails.
    func joinWithPin(address: String, pin: String, replaceCircle: Bool, circle: String? = nil) -> String {
        #if UNISYNC_FFI_LINKED
        return address.withCString { target in
            pin.withCString { code in
                guard let circle else { return take(c_join_with_pin(target, code, replaceCircle, nil)) }
                return circle.withCString { take(c_join_with_pin(target, code, replaceCircle, $0)) }
            }
        }
        #else
        return unavailable
        #endif
    }

    /// See `joinWithPin`.
    func joinWithQr(_ uri: String, replaceCircle: Bool, circle: String? = nil) -> String {
        #if UNISYNC_FFI_LINKED
        return uri.withCString { link in
            guard let circle else { return take(c_join_with_qr(link, replaceCircle, nil)) }
            return circle.withCString { take(c_join_with_qr(link, replaceCircle, $0)) }
        }
        #else
        return unavailable
        #endif
    }

    public func requestNearbyPairing(_ id: String) -> String {
        #if UNISYNC_FFI_LINKED
        return id.withCString { take(c_request_nearby($0)) }
        #else
        return unavailable
        #endif
    }

    public func respondToNearbyPairing(_ id: String, approve: Bool) -> String {
        #if UNISYNC_FFI_LINKED
        return id.withCString { take(c_respond_nearby($0, approve)) }
        #else
        return unavailable
        #endif
    }

    // MARK: - Unlimited-Size Direct File Transfer (SendAnywhere / LocalSend)

    public func sendFiles(toPeerId peerId: String, filePaths: [String], note: String? = nil) -> String {
        #if UNISYNC_FFI_LINKED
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
        #if UNISYNC_FFI_LINKED
        return take(c_list_transfers())
        #else
        return unavailable
        #endif
    }

    public func acceptTransfer(id: String, saveDir: String? = nil) -> String {
        #if UNISYNC_FFI_LINKED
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
        #if UNISYNC_FFI_LINKED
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
        #if UNISYNC_FFI_LINKED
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
        #if UNISYNC_FFI_LINKED
        if let downloadDir {
            return downloadDir.withCString { take(c_configure_transfers(autoAccept, $0)) }
        }
        return take(c_configure_transfers(autoAccept, nil))
        #else
        return unavailable
        #endif
    }

    func setAutoAcceptPreference(_ enabled: Bool) -> String {
        #if UNISYNC_FFI_LINKED
        guard !Task.isCancelled, calls.begin() else { return unavailable }
        defer { calls.end() }
        let result = takeRaw(c_configure_transfers(enabled, nil))
        if let response = try? JSONDecoder().decode(NativeResult<NativeUpdatedResult>.self, from: Data(result.utf8)),
           response.ok, response.data?.updated == true {
            UniSyncSharedContainer.sharedDefaults().set(enabled, forKey: UniSyncSharedContainer.autoAcceptTransfersKey)
        }
        return result
        #else
        return unavailable
        #endif
    }

    // MARK: - Wave 2 Native FFI Mutations & Pairing Parity

    public var wave2MutationsSupported: Bool { available }

    public func deleteItem(_ id: UUID, localOnly: Bool = false) -> String {
        #if UNISYNC_FFI_LINKED
        return id.uuidString.withCString { take(c_delete_item($0, localOnly)) }
        #else
        return unavailable
        #endif
    }

    public func restoreItem(_ id: UUID) -> String {
        #if UNISYNC_FFI_LINKED
        return id.uuidString.withCString { take(c_restore_item($0)) }
        #else
        return unavailable
        #endif
    }

    public func promoteItem(_ id: UUID) -> String {
        #if UNISYNC_FFI_LINKED
        return id.uuidString.withCString { take(c_promote_item($0)) }
        #else
        return unavailable
        #endif
    }

    public func editText(_ id: UUID, newText: String, newHtml: String? = nil) -> String {
        #if UNISYNC_FFI_LINKED
        return id.uuidString.withCString { idPtr in
            newText.withCString { textPtr in
                if let newHtml {
                    return newHtml.withCString { htmlPtr in
                        take(c_edit_text(idPtr, textPtr, htmlPtr))
                    }
                }
                return take(c_edit_text(idPtr, textPtr, nil))
            }
        }
        #else
        return unavailable
        #endif
    }

    public func setTags(_ id: UUID, tags: [String]) -> String {
        #if UNISYNC_FFI_LINKED
        let jsonData = (try? JSONSerialization.data(withJSONObject: tags)) ?? Data("[]".utf8)
        let tagsJson = String(data: jsonData, encoding: .utf8) ?? "[]"
        return id.uuidString.withCString { idPtr in
            tagsJson.withCString { tagsPtr in take(c_set_tags(idPtr, tagsPtr)) }
        }
        #else
        return unavailable
        #endif
    }

    public func setOcrText(_ id: UUID, ocrText: String) -> String {
        #if UNISYNC_FFI_LINKED
        return id.uuidString.withCString { idPtr in
            ocrText.withCString { ocrPtr in take(c_set_ocr_text(idPtr, ocrPtr)) }
        }
        #else
        return unavailable
        #endif
    }

    public func setDeviceName(_ deviceName: String) -> String {
        #if UNISYNC_FFI_LINKED
        return deviceName.withCString { take(c_set_device_name($0)) }
        #else
        return unavailable
        #endif
    }

    public func startPairing(qrMode: Bool) -> String {
        #if UNISYNC_FFI_LINKED
        return take(c_start_pairing(qrMode))
        #else
        return unavailable
        #endif
    }

    public func revokeDevice(_ deviceId: String, reason: String? = nil) -> String {
        #if UNISYNC_FFI_LINKED
        return deviceId.withCString { idPtr in
            if let reason {
                return reason.withCString { reasonPtr in take(c_revoke_device(idPtr, reasonPtr)) }
            }
            return take(c_revoke_device(idPtr, nil))
        }
        #else
        return unavailable
        #endif
    }

    public func configureRelay(url: String?, token: String?) -> String {
        #if UNISYNC_FFI_LINKED
        let call: (UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> String = { u, t in
            self.take(c_configure_relay(u, t))
        }
        switch (url, token) {
        case (let u?, let t?): return u.withCString { uPtr in t.withCString { tPtr in call(uPtr, tPtr) } }
        case (let u?, nil): return u.withCString { call($0, nil) }
        case (nil, let t?): return t.withCString { call(nil, $0) }
        case (nil, nil): return call(nil, nil)
        }
        #else
        return unavailable
        #endif
    }

    // MARK: - Ephemeral Cross-Device OTP Bridge & Smart Views

    public func captureOtp(_ input: OtpCaptureInput) -> String {
        #if UNISYNC_FFI_LINKED
        return withJSON(input) { take(c_capture_otp($0)) }
        #else
        return unavailable
        #endif
    }

    public func consumeOtp(_ id: UUID, burn: Bool) -> String {
        #if UNISYNC_FFI_LINKED
        return id.uuidString.withCString { take(c_consume_otp($0, burn)) }
        #else
        return unavailable
        #endif
    }

    public func dismissOtp(_ id: UUID, suppressSender: Bool) -> String {
        #if UNISYNC_FFI_LINKED
        return id.uuidString.withCString { take(c_dismiss_otp($0, suppressSender)) }
        #else
        return unavailable
        #endif
    }

    public func listActiveOtps() -> String {
        #if UNISYNC_FFI_LINKED
        return take(c_list_active_otps())
        #else
        return unavailable
        #endif
    }

    public func getOtpConfig() -> String {
        #if UNISYNC_FFI_LINKED
        return take(c_get_otp_config())
        #else
        return unavailable
        #endif
    }

    public func setOtpConfig(_ config: OtpConfig) -> String {
        #if UNISYNC_FFI_LINKED
        return withJSON(config) { take(c_set_otp_config($0)) }
        #else
        return unavailable
        #endif
    }

    public func smartLensCounts() -> String {
        #if UNISYNC_FFI_LINKED
        return take(c_smart_lens_counts())
        #else
        return unavailable
        #endif
    }

    // MARK: - Sparkle 2.0 Appcast Update Check

    public func checkForUpdates(feedUrl: String? = nil) -> String {
        #if UNISYNC_FFI_LINKED
        if let feedUrl {
            return feedUrl.withCString { take(c_check_for_updates($0)) }
        }
        return take(c_check_for_updates(nil))
        #else
        return unavailable
        #endif
    }

    private var unavailable: String { #"{"ok":false,"error":"Native engine unavailable"}"# }
}
