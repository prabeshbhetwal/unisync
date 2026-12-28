import Foundation

/// A pairing invitation read on this device, before anything is sent to the inviting device.
///
/// `name` is what the invitation says about itself. Pairing proves the device's identity later,
/// so the interface must present the name as a claim and never as a verified fact.
struct PairingInvitation: Equatable, Sendable {
    enum Route: Equatable, Sendable {
        case link(String)
        case pin(String, address: String)
        case nearby(deviceID: String)
    }

    let route: Route
    var name: String? = nil
    var deviceID: String? = nil

    static let linkPrefix = "unisync://pair/v1/"

    /// Who is asking, in the words the invitation supports.
    var host: String {
        if let name { return name }
        if case .pin(_, let address) = route { return "The device at \(address)" }
        return "A device that did not give its name"
    }

    init(route: Route, name: String? = nil, deviceID: String? = nil) {
        self.route = route
        self.name = name.flatMap(Self.displayName)
        self.deviceID = deviceID
    }

    /// Reads an opened, scanned or pasted link. Returns nil when the link cannot be shown
    /// truthfully, because an invitation the person cannot read must not be joined.
    init?(link: String) {
        let link = link.trimmingCharacters(in: .whitespacesAndNewlines)
        guard link.utf8.count <= 8_192, link.lowercased().hasPrefix(Self.linkPrefix) else { return nil }
        let body = link.dropFirst(Self.linkPrefix.count)
        if body == "pin" || body.hasPrefix("pin?") {
            guard let query = URLComponents(string: link)?.queryItems,
                  let pin = query.first(where: { $0.name == "pin" })?.value,
                  let address = query.first(where: { $0.name == "addr" })?.value else { return nil }
            self.init(pin: pin, address: address)
        } else {
            guard let bytes = Data(base64URL: String(body)),
                  let payload = PairingPayloadReader.read(bytes) else { return nil }
            self.init(route: .link(Self.linkPrefix + body), name: payload.name, deviceID: payload.deviceID)
        }
    }

    init?(pin: String, address: String) {
        let address = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard pin.utf8.count == 6, pin.utf8.allSatisfy({ (48...57).contains($0) }),
              !address.isEmpty, address.utf8.count <= 256,
              address.unicodeScalars.allSatisfy({ $0.isASCII && $0.value > 32 && $0.value < 127 }) else { return nil }
        self.init(route: .pin(pin, address: address))
    }

    /// Removes characters that could reorder or hide text around the name.
    static func displayName(_ raw: String) -> String? {
        let visible = raw.unicodeScalars.filter {
            switch $0.properties.generalCategory {
            case .control, .format, .lineSeparator, .paragraphSeparator, .surrogate, .privateUse, .unassigned: false
            default: true
            }
        }
        let words = String(String.UnicodeScalarView(visible)).split(whereSeparator: \.isWhitespace)
        let name = words.joined(separator: " ")
        guard !name.isEmpty else { return nil }
        return name.count > 64 ? String(name.prefix(63)) + "…" : name
    }
}

/// The Circle this device belongs to at one moment, as shown in the confirmation.
struct PairingCircle: Equatable, Sendable {
    struct Member: Equatable, Sendable {
        let id: String
        let name: String
    }

    var id: String?
    var members: [Member]
    /// The engine's identifier for this Circle and its members. Joining fails if it no longer matches.
    var tag: String?

    init(id: String?, members: [Member], tag: String? = nil) {
        self.id = id
        self.tag = tag
        self.members = members.sorted { $0.id < $1.id }
    }

    /// A rename must not reset a confirmation. A different Circle or member must.
    func sameMembership(as other: PairingCircle) -> Bool {
        id == other.id && tag == other.tag && members.map(\.id) == other.members.map(\.id)
    }
}

/// One invitation waiting for a decision, together with exactly what joining it would change.
struct PairingRequest: Identifiable, Equatable, Sendable {
    let id: UUID
    let invitation: PairingInvitation
    var circle: PairingCircle
    /// The Circle changed after the request was shown, so the person has to read it again.
    var circleChanged = false

    init(id: UUID = UUID(), invitation: PairingInvitation, circle: PairingCircle) {
        self.id = id
        self.invitation = invitation
        self.circle = circle
    }

    private var isNearby: Bool {
        if case .nearby = invitation.route { return true }
        return false
    }

    var replacesCircle: Bool { !circle.members.isEmpty && !isNearby }

    var title: String { isNearby ? "Pair with this device?" : "Join these devices?" }

    var confirmTitle: String {
        if isNearby { return "Ask to pair" }
        return replacesCircle ? "Replace and join" : "Join"
    }

    func sharing(on device: String) -> String {
        "Clipboard history on this \(device) will be shared with it. Only continue if you own it."
    }

    /// What happens to the Circle this device is in now.
    var consequence: String? {
        guard !circle.members.isEmpty else { return nil }
        let names = circle.members.map(\.name).formatted(.list(type: .and))
        if isNearby { return "It will be added to your devices: \(names). They stay paired." }
        if let deviceID = invitation.deviceID, circle.members.contains(where: { $0.id == deviceID }) {
            return "It is already one of your devices: \(names). Joining replaces these with the devices it is paired with now."
        }
        return "This replaces your paired devices: \(names). They stop syncing with this one."
    }

    /// Returns the request to show again when the Circle is no longer the one that was confirmed.
    func updated(for current: PairingCircle) -> PairingRequest? {
        circle.sameMembership(as: current) ? nil : askingAgain(for: current)
    }

    func askingAgain(for current: PairingCircle) -> PairingRequest {
        var next = PairingRequest(invitation: invitation, circle: current)
        next.circleChanged = true
        return next
    }

    /// The engine compares the Circle once more while it joins, and then answers with this error.
    static func isCircleChange(_ error: Error) -> Bool {
        // The engine's own text, not wording for the screen.
        error.localizedDescription.hasPrefix("Your Circle changed.")
    }
}

/// Reads the name and device identifier from a pairing payload, a CBOR map with text keys.
/// Every length is checked against the remaining bytes, because the bytes come from outside.
private struct PairingPayloadReader {
    private let bytes: [UInt8]
    private var position = 0

    private struct Malformed: Error {}

    static func read(_ data: Data) -> (name: String?, deviceID: String?)? {
        var reader = PairingPayloadReader(bytes: Array(data))
        return try? reader.payload()
    }

    private init(bytes: [UInt8]) { self.bytes = bytes }

    private mutating func payload() throws -> (name: String?, deviceID: String?) {
        let (major, count) = try head()
        guard major == 5, count <= 32 else { throw Malformed() }
        var name: String?
        var deviceID: String?
        var hasSecret = false
        for _ in 0..<count {
            switch try text() {
            case "device_name": name = try text()
            case "device_id": deviceID = try identifier()
            case "pake_secret": hasSecret = true; try skip(depth: 0)
            default: try skip(depth: 0)
            }
        }
        guard hasSecret, position == bytes.count else { throw Malformed() }
        return (name, deviceID)
    }

    private mutating func head() throws -> (major: UInt8, value: Int) {
        guard position < bytes.count else { throw Malformed() }
        let first = bytes[position]
        position += 1
        let detail = first & 0x1f
        if detail < 24 { return (first >> 5, Int(detail)) }
        guard detail <= 27 else { throw Malformed() }
        var value: UInt64 = 0
        for byte in try take(1 << Int(detail - 24)) { value = value << 8 | UInt64(byte) }
        // Large numbers are legal values, but never a legal length for this payload.
        return (first >> 5, Int(clamping: value))
    }

    private mutating func take(_ count: Int) throws -> ArraySlice<UInt8> {
        guard count >= 0, count <= bytes.count - position else { throw Malformed() }
        defer { position += count }
        return bytes[position..<position + count]
    }

    private mutating func text() throws -> String {
        let (major, count) = try head()
        guard major == 3, let value = String(bytes: try take(count), encoding: .utf8) else { throw Malformed() }
        return value
    }

    private mutating func identifier() throws -> String {
        let (major, count) = try head()
        guard count == 16 else { throw Malformed() }
        var value: [UInt8] = []
        switch major {
        case 2: value = Array(try take(count))
        case 4:
            for _ in 0..<count {
                let (kind, number) = try head()
                guard kind == 0, let byte = UInt8(exactly: number) else { throw Malformed() }
                value.append(byte)
            }
        default: throw Malformed()
        }
        return value.map { String(format: "%02x", $0) }.joined()
    }

    private mutating func skip(depth: Int) throws {
        guard depth < 8 else { throw Malformed() }
        let (major, count) = try head()
        switch major {
        case 0, 1, 7: break
        case 2, 3: _ = try take(count)
        case 4, 5:
            guard count <= bytes.count - position else { throw Malformed() }
            for _ in 0..<(major == 5 ? count * 2 : count) { try skip(depth: depth + 1) }
        default: throw Malformed()
        }
    }
}

private extension Data {
    init?(base64URL text: String) {
        guard !text.isEmpty, text.utf8.allSatisfy({ byte in
            (48...57).contains(byte) || (65...90).contains(byte) || (97...122).contains(byte) || byte == 45 || byte == 95
        }) else { return nil }
        let standard = text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        self.init(base64Encoded: standard + String(repeating: "=", count: (4 - standard.count % 4) % 4))
    }
}
