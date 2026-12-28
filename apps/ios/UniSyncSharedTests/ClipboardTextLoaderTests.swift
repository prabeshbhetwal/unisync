import UniformTypeIdentifiers
import XCTest

@MainActor
final class ClipboardTextLoaderTests: XCTestCase {
    private func provider(_ values: [(UTType, Data)]) -> NSItemProvider {
        let provider = NSItemProvider()
        for (type, data) in values {
            provider.registerDataRepresentation(forTypeIdentifier: type.identifier, visibility: .all) { completion in
                completion(data, nil)
                return nil
            }
        }
        return provider
    }

    func testLoadsALinkHoweverItWasCopied() async {
        let link = URL(string: "https://example.com/a?b=1")!
        let native = await ClipboardTextLoader.url(from: NSItemProvider(object: link as NSURL))
        XCTAssertEqual(native, link)
        let bytes = await ClipboardTextLoader.url(from: provider([(.url, Data(link.absoluteString.utf8))]))
        XCTAssertEqual(bytes, link)
        let list = try! PropertyListSerialization.data(fromPropertyList: [link.absoluteString, "", [:]] as [Any], format: .binary, options: 0)
        let archived = await ClipboardTextLoader.url(from: provider([(.url, list)]))
        XCTAssertEqual(archived, link)
    }

    func testAnUnreadableLinkFallsBackToItsText() async {
        let broken = provider([(.url, Data([0xFF, 0xFE, 0x00])), (.utf8PlainText, Data("https://example.com".utf8))])
        let url = await ClipboardTextLoader.url(from: broken)
        XCTAssertNil(url)
        let text = await ClipboardTextLoader.text(from: broken)
        XCTAssertEqual(text, "https://example.com")
    }

    func testLoadsPlainTextInEachRegisteredForm() async {
        for type in [UTType.plainText, .utf8PlainText] {
            let text = await ClipboardTextLoader.text(from: provider([(type, Data("Hello".utf8))]))
            XCTAssertEqual(text, "Hello", type.identifier)
        }
        let native = await ClipboardTextLoader.text(from: NSItemProvider(object: "Hello" as NSString))
        XCTAssertEqual(native, "Hello")
    }

    func testAnAppThatNeverAnswersDoesNotHoldUpAPaste() async {
        let silent = NSItemProvider()
        for type in [UTType.url, .utf8PlainText] {
            silent.registerDataRepresentation(forTypeIdentifier: type.identifier, visibility: .all) { _ in Progress() }
        }
        let start = ContinuousClock.now
        let url = await ClipboardTextLoader.url(from: silent, within: .milliseconds(200))
        XCTAssertNil(url)
        let text = await ClipboardTextLoader.text(from: silent, within: .milliseconds(200))
        XCTAssertNil(text)
        XCTAssertLessThan(start.duration(to: .now), .seconds(5))
    }

    func testOnlyTheFirstAnswerCounts() async {
        let twice: String? = await ProviderReply.wait(until: .now + .seconds(5)) { reply in
            reply.send("first")
            XCTAssertFalse(reply.isWanted)
            reply.send("second")
            return nil
        }
        XCTAssertEqual(twice, "first")

        var late: ProviderReply<String>?
        let missed: String? = await ProviderReply.wait(until: .now + .milliseconds(50)) { reply in
            late = reply
            return nil
        }
        XCTAssertNil(missed)
        late?.send("too late")
    }

    func testReadErrorsAreWrittenForPeople() {
        for error in [ClipboardReadError.empty, .unsupported, .unreadable, .spaceChanged] {
            let text = error.localizedDescription
            XCTAssertFalse(text.contains("NS"), text)
            XCTAssertFalse(text.lowercased().contains("type"), text)
        }
    }
}
