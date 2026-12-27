import XCTest

final class RelaySettingsTests: XCTestCase {
    private let accepted = #"{"ok":true,"data":{"updated":true,"warning":null}}"#
    private let refused = #"{"ok":true,"data":{"updated":true,"warning":"Not encrypted."}}"#

    private func tokensSent(to address: String, reply: String) throws -> (tokens: [String?], warning: String?) {
        var tokens: [String?] = []
        let result = try RelaySettings.apply(address, token: "token") { _, token in
            tokens.append(token)
            return reply
        }
        return (tokens, result.warning)
    }

    func testAnEncryptedRelayGetsItsTokenAtOnce() throws {
        XCTAssertEqual(try tokensSent(to: "https://relay.example", reply: accepted).tokens, ["token"])
    }

    func testAHomeRelayKeepsItsToken() throws {
        let sent = try tokensSent(to: "http://192.168.1.20:8787", reply: accepted)
        XCTAssertEqual(sent.tokens, [nil, "token"])
        XCTAssertNil(sent.warning)
    }

    func testATokenIsNotSentToAnAddressTheEngineWarnsAbout() throws {
        let sent = try tokensSent(to: "http://relay.example", reply: refused)
        XCTAssertEqual(sent.tokens, [nil])
        XCTAssertEqual(sent.warning, "Not encrypted.")
        XCTAssertEqual(RelaySettings.notice(warning: "Not encrypted.", hasToken: true),
                       "Your access token isn’t sent to this relay. Not encrypted.")
        XCTAssertEqual(RelaySettings.notice(warning: "Not encrypted.", hasToken: false), "Not encrypted.")
    }

    func testOnlyWebAddressesAreAccepted() {
        XCTAssertTrue(RelaySettings.isAddress("http://relay.local:8787"))
        XCTAssertTrue(RelaySettings.isAddress("HTTPS://relay.example"))
        for address in ["relay.example", "ftp://relay.example", "https://", ""] {
            XCTAssertFalse(RelaySettings.isAddress(address), address)
        }
    }
}
