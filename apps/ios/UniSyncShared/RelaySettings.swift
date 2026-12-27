import Foundation

/// Applies a relay address. The engine decides which `http` addresses are private enough for a token.
enum RelaySettings {
    static func isAddress(_ address: String) -> Bool {
        guard let url = URL(string: address), url.host?.isEmpty == false else { return false }
        return ["http", "https"].contains(url.scheme?.lowercased())
    }

    /// An `http` address is first applied without its token. The token follows only when the engine
    /// has no objection, so it never travels unencrypted over a public network.
    static func apply(
        _ address: String, token: String?, configure: (_ address: String, _ token: String?) -> String
    ) throws -> NativeUpdatedResult {
        let encrypted = URL(string: address)?.scheme?.lowercased() == "https"
        let result: NativeUpdatedResult = try SharedNativeCapture.decode(configure(address, encrypted ? token : nil))
        guard !encrypted, result.warning == nil, let token else { return result }
        return try SharedNativeCapture.decode(configure(address, token))
    }

    static func savedMessage(warning: String, hasToken: Bool) -> String {
        "Offline relay saved\(hasToken ? ", but its access token won’t be sent" : ""). \(warning)"
    }
}
