import Darwin
import Foundation
import Security

public enum SharedKeychainError: LocalizedError, Equatable, Sendable {
    case unexpectedStatus(OSStatus)
    case invalidData

    public var errorDescription: String? {
        switch self {
        case .unexpectedStatus(let status):
            return "Keychain operation failed (OSStatus \(status))."
        case .invalidData:
            return "Keychain returned unexpected secret data."
        }
    }
}

/// Abstraction over Apple Security framework calls so `SharedKeychainVault` can be verified
/// deterministically even inside unsigned `CODE_SIGNING_ALLOWED=NO` simulator test hosts.
public protocol KeychainStorageBackend: Sendable {
    func add(_ query: [String: Any]) -> OSStatus
    func update(_ query: [String: Any], attributes: [String: Any]) -> OSStatus
    func copyMatching(_ query: [String: Any]) -> (OSStatus, Data?)
    func delete(_ query: [String: Any]) -> OSStatus
}

public struct SystemKeychainBackend: KeychainStorageBackend {
    public init() {}

    public func add(_ query: [String: Any]) -> OSStatus {
        SecItemAdd(query as CFDictionary, nil)
    }

    public func update(_ query: [String: Any], attributes: [String: Any]) -> OSStatus {
        SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
    }

    public func copyMatching(_ query: [String: Any]) -> (OSStatus, Data?) {
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status != errSecSuccess {
            return (status, nil)
        }
        return (status, item as? Data)
    }

    public func delete(_ query: [String: Any]) -> OSStatus {
        SecItemDelete(query as CFDictionary)
    }
}

/// Hardware-backed iOS Keychain vault shared between the main `UniSync` app and
/// `UniSyncShareExtension` using `kSecAttrAccessGroup` and
/// `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` (never backed up to iCloud or Finder).
public final class SharedKeychainVault: Sendable {
    public static let defaultService = "org.unisync.ios"
    public static let defaultAccount = "device-identity-v1"
    public static let defaultAccessGroup = "group.org.unisync.shared"

    public let service: String
    public let account: String
    public let accessGroup: String?
    private let backend: any KeychainStorageBackend

    public init(
        service: String = SharedKeychainVault.defaultService,
        account: String = SharedKeychainVault.defaultAccount,
        accessGroup: String? = SharedKeychainVault.defaultAccessGroup,
        backend: any KeychainStorageBackend = SystemKeychainBackend()
    ) {
        self.service = service
        self.account = account
        self.accessGroup = accessGroup
        self.backend = backend
    }

    public func save(_ secret: Data) throws {
        var copy = secret
        defer { Self.zeroize(&copy) }

        let status = saveInternal(copy, includeAccessGroup: accessGroup != nil)
        if status == errSecMissingEntitlement && accessGroup != nil {
            let fallbackStatus = saveInternal(copy, includeAccessGroup: false)
            guard fallbackStatus == errSecSuccess else {
                throw SharedKeychainError.unexpectedStatus(fallbackStatus)
            }
            return
        }
        guard status == errSecSuccess else {
            throw SharedKeychainError.unexpectedStatus(status)
        }
    }

    public func load() throws -> Data? {
        let primary = loadInternal(includeAccessGroup: accessGroup != nil)
        switch primary {
        case .success(let data):
            return data
        case .failure(let err):
            if err == .unexpectedStatus(errSecMissingEntitlement), accessGroup != nil {
                return try loadInternal(includeAccessGroup: false).get()
            }
            throw err
        }
    }

    public func delete() throws {
        let status = deleteInternal(includeAccessGroup: accessGroup != nil)
        if status == errSecMissingEntitlement && accessGroup != nil {
            let fallbackStatus = deleteInternal(includeAccessGroup: false)
            guard fallbackStatus == errSecSuccess || fallbackStatus == errSecItemNotFound else {
                throw SharedKeychainError.unexpectedStatus(fallbackStatus)
            }
            return
        }
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw SharedKeychainError.unexpectedStatus(status)
        }
    }

    /// Migrates a legacy on-disk secret file into the shared Keychain, then overwrites and deletes
    /// the legacy file. Idempotent if Keychain already holds secrets or the file is absent.
    @discardableResult
    public func migrateFromFile(at legacyURL: URL) throws -> Bool {
        let manager = FileManager.default
        guard manager.fileExists(atPath: legacyURL.path) else { return false }

        if try load() != nil {
            try Self.secureEraseFile(at: legacyURL)
            return false
        }

        var raw = try Data(contentsOf: legacyURL)
        defer { Self.zeroize(&raw) }

        try save(raw)
        try Self.secureEraseFile(at: legacyURL)
        return true
    }

    // MARK: - Internal Security Framework Helpers

    private func baseQuery(includeAccessGroup: Bool) -> [String: Any] {
        var query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        if includeAccessGroup, let group = accessGroup, !group.isEmpty {
            query[kSecAttrAccessGroup as String] = group
        }
        return query
    }

    private func saveInternal(_ secret: Data, includeAccessGroup: Bool) -> OSStatus {
        var addQuery = baseQuery(includeAccessGroup: includeAccessGroup)
        addQuery[kSecValueData as String] = secret
        addQuery[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly

        let status = backend.add(addQuery)
        if status == errSecDuplicateItem {
            let searchQuery = baseQuery(includeAccessGroup: includeAccessGroup)
            let updateAttrs: [String: Any] = [
                kSecValueData as String: secret,
                kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            ]
            return backend.update(searchQuery, attributes: updateAttrs)
        }
        return status
    }

    private func loadInternal(includeAccessGroup: Bool) -> Result<Data?, SharedKeychainError> {
        var query = baseQuery(includeAccessGroup: includeAccessGroup)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne

        let (status, data) = backend.copyMatching(query)
        if status == errSecItemNotFound {
            return .success(nil)
        }
        guard status == errSecSuccess else {
            return .failure(.unexpectedStatus(status))
        }
        guard let data else {
            return .failure(.invalidData)
        }
        return .success(data)
    }

    private func deleteInternal(includeAccessGroup: Bool) -> OSStatus {
        backend.delete(baseQuery(includeAccessGroup: includeAccessGroup))
    }

    @inline(never)
    public static func zeroize(_ data: inout Data) {
        guard !data.isEmpty else { return }
        data.withUnsafeMutableBytes { rawBuf in
            guard let base = rawBuf.baseAddress, rawBuf.count > 0 else { return }
            _ = memset_s(base, rawBuf.count, 0, rawBuf.count)
        }
    }

    private static func secureEraseFile(at url: URL) throws {
        let manager = FileManager.default
        guard manager.fileExists(atPath: url.path) else { return }
        if let attrs = try? manager.attributesOfItem(atPath: url.path),
           let size = (attrs[.size] as? NSNumber)?.intValue,
           size > 0,
           let handle = try? FileHandle(forWritingTo: url) {
            let chunk = Data(repeating: 0, count: min(size, 64 * 1024))
            var remaining = size
            while remaining > 0 {
                let toWrite = min(remaining, chunk.count)
                try? handle.write(contentsOf: chunk.prefix(toWrite))
                remaining -= toWrite
            }
            try? handle.synchronize()
            try? handle.close()
        }
        try manager.removeItem(at: url)
    }
}
