import XCTest

final class PaperGraphiteTests: XCTestCase {
    func testPaperSurfacesAndInk() {
        XCTAssertEqual(UniSyncTokens.light["surface.canvas"], "#F6F5F2")
        XCTAssertEqual(UniSyncTokens.light["surface.raised"], "#FFFFFF")
        XCTAssertEqual(UniSyncTokens.light["surface.recess"], "#EEEDE9")
        XCTAssertEqual(UniSyncTokens.light["text.primary"], "#14161A")
    }

    func testGraphiteSurfacesAndInk() {
        XCTAssertEqual(UniSyncTokens.dark["surface.canvas"], "#111317")
        XCTAssertEqual(UniSyncTokens.dark["surface.raised"], "#191C22")
        XCTAssertEqual(UniSyncTokens.dark["surface.recess"], "#22262F")
        XCTAssertEqual(UniSyncTokens.dark["text.primary"], "#F2F4F8")
    }

    func testThemeNamesKeepExistingPreferenceValues() {
        XCTAssertEqual(ThemeMode(rawValue: "light")?.displayName, "Paper")
        XCTAssertEqual(ThemeMode(rawValue: "dark")?.displayName, "Graphite")
        XCTAssertEqual(ThemeMode(rawValue: "system")?.displayName, "System")
    }
}
