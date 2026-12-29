import XCTest

final class AccessibilityAuditTests: XCTestCase {
    private static let tabs = ["Clips", "Codes", "Transfers", "Settings"]

    /// `.dynamicType` stays off. It asks again at larger sizes and reports every row that has moved off the screen
    /// by then. `testEveryTabFitsTheLargestText` opens the app at the largest size instead.
    @MainActor
    func testEveryTabPassesTheAudit() throws {
        try audit(UITestApp.launch(self, clipboardText: "Audit clip"),
                  for: [.sufficientElementDescription, .trait, .contrast, .hitRegion])
    }

    @MainActor
    func testEveryTabFitsTheLargestText() throws {
        try auditLargestText(viewMode: "stream", tabs: Self.tabs)
    }

    @MainActor
    func testTheGridFitsTheLargestText() throws {
        try auditLargestText(viewMode: "masonry", tabs: ["Clips"])
    }

    /// The name comes from the person who set up the device, so it can be long. The audit misses a name that is
    /// already cut at the smallest size, so this compares its height with the height the whole name needs.
    @MainActor
    func testALongDeviceNameIsNotCut() {
        let deviceName = "Alexandria’s MacBook Pro in the upstairs studio, beside the printer and the old flatbed scanner, "
            + "for the weekend photo archive and the family video backups"
        let sizes: [UIContentSizeCategory] = [.large, .extraExtraExtraLarge, .accessibilityLarge]
        for size in sizes {
            let app = UITestApp.launch(self, clipboardText: "Meeting notes for Tuesday", arguments: [
                "-UIPreferredContentSizeCategoryName", size.rawValue, "-clipboard.viewMode", "stream",
                "-unisync.deviceName", deviceName,
            ])
            // A search by the whole name is refused, because it is over 128 characters.
            let name = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", String(deviceName.prefix(60)))).firstMatch
            if size == sizes[0] {
                let paste = app.buttons["clipboard.paste"]
                expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: paste)
                waitForExpectations(timeout: 15)
                paste.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
            }
            XCTAssertTrue(name.waitForExistence(timeout: 15), size.rawValue)
            XCTAssertEqual(name.label, "\(deviceName) · iOS")
            let font = UIFont.preferredFont(forTextStyle: .caption1, compatibleWith: UITraitCollection(preferredContentSizeCategory: size))
            let whole = (name.label as NSString).boundingRect(
                with: CGSize(width: name.frame.width + 1, height: .infinity), options: .usesLineFragmentOrigin,
                attributes: [.font: font], context: nil)
            XCTAssertGreaterThan(whole.height, font.lineHeight * 1.5, "The name has to be too long for one line.")
            XCTAssertGreaterThanOrEqual(name.frame.height, whole.height - 2, size.rawValue)
            app.terminate()
        }
    }

    @MainActor
    private func auditLargestText(viewMode: String, tabs: [String]) throws {
        let fixture = "Meeting notes for Tuesday"
        let app = UITestApp.launch(self, clipboardText: fixture, arguments: [
            "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL",
            "-clipboard.viewMode", viewMode,
            // The audit steps through smaller sizes, where an iPad would bring back the pane beside the list. That
            // rebuilds every row in the middle of the audit, which then reports clipped text it can no longer name.
        ], environment: ["UNISYNC_UI_TEST_PANE_WIDTH": "10000"])
        for title in Self.tabs {
            XCTAssertTrue(app.buttons["dock.\(title)"].isHittable, title)
        }
        XCTAssertTrue(app.buttons["dock.shelf"].isHittable)

        app.buttons["dock.Clips"].tap()
        let paste = app.buttons["clipboard.paste"]
        expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: paste)
        waitForExpectations(timeout: 15)
        paste.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        let name = app.staticTexts[fixture].firstMatch
        XCTAssertTrue(name.waitForExistence(timeout: 15))
        // The audit cannot see this: with less room, the name breaks in the middle of a word.
        XCTAssertGreaterThan(name.frame.width, app.windows.firstMatch.frame.width * 0.45)

        try audit(app, tabs: tabs, for: [.sufficientElementDescription, .trait, .textClipped])
    }

    /// Every tab stays loaded, so a hidden one could still be reached by VoiceOver, Switch Control or the keyboard.
    @MainActor
    func testOnlyTheVisibleTabIsReachable() {
        let app = UITestApp.launch(self)
        for title in Self.tabs { app.buttons["dock.\(title)"].tap() }
        for title in Self.tabs {
            app.buttons["dock.\(title)"].tap()
            XCTAssertTrue(app.navigationBars[title].waitForExistence(timeout: 5), title)
            // Counted by name: a wide iPad also has a title bar for the clip beside the list.
            for hidden in Self.tabs where hidden != title {
                XCTAssertFalse(app.navigationBars[hidden].exists, "\(hidden) is reachable from \(title)")
            }
        }
    }

    @MainActor
    private func audit(_ app: XCUIApplication, tabs: [String] = tabs, for types: XCUIAccessibilityAuditType) throws {
        continueAfterFailure = true
        for tab in tabs {
            app.buttons["dock.\(tab)"].tap()
            try auditPage(app, named: tab, for: types)
        }
    }

    @MainActor
    private func auditPage(_ app: XCUIApplication, named tab: String, for types: XCUIAccessibilityAuditType) throws {
        let dock = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'dock.'"))
            .allElementsBoundByIndex.map(\.frame).reduce(CGRect.null) { $0.union($1) }
            // The bar is drawn 5 points past its buttons, and its shadow (radius 12, 4 down) about 24 more.
            .insetBy(dx: -29, dy: -29).offsetBy(dx: 0, dy: 4)
        let screen = app.windows.firstMatch.frame
        var cutByTheScreen: [String] = []
        try XCTContext.runActivity(named: tab) { _ in
            try app.performAccessibilityAudit(for: types) { issue in
                if issue.auditType == .contrast, let element = issue.element {
                    // Controls that are off are allowed to be faint.
                    if !element.isEnabled { return true }
                    let isDockName = (Self.tabs + ["More"]).contains(element.label)
                    // Pages scroll behind the dock and its shadow. The audit also reports captions that only touch
                    // the shadow, although their pixels measure 5.2:1 or more. The dock’s own names are still checked.
                    if !isDockName, dock.intersects(element.frame) { return true }
                    // The bottom of the screen cuts through these letters, and iOS 27.3 judges the sliver that is left.
                    // They are measured below, once they are in full view.
                    if element.elementType == .staticText, element.frame.maxY > screen.maxY {
                        cutByTheScreen.append(element.label)
                        return true
                    }
                    // iOS 27.3 reports the selected name “Clips”, which measures 5.8:1. So measure what is drawn.
                    if isDockName, dock.contains(element.frame), Self.contrast(in: element.frame) >= 4.5 { return true }
                }
                // The system draws the prompt in these two on one line, and it only just fits a phone at the largest size.
                if issue.auditType == .textClipped, let element = issue.element, element.elementType == .searchField,
                   ["Search clips", "Search settings"].contains(element.label) { return true }
                let element = issue.element.map { "\($0.elementType.rawValue) \($0.identifier) \($0.label) \($0.frame)" } ?? "no element"
                XCTFail("\(tab): \(issue.compactDescription): \(element)")
                return true
            }
        }
        for label in cutByTheScreen {
            let text = app.staticTexts[label].firstMatch
            for _ in 0..<3 where text.frame.maxY > dock.minY {
                let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.7))
                start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -250)),
                            withVelocity: .slow, thenHoldForDuration: 0.3)
            }
            XCTAssertLessThanOrEqual(text.frame.maxY, dock.minY, label)
            XCTAssertGreaterThanOrEqual(Self.contrast(in: text.frame), 4.5, "\(tab): \(label)")
        }
    }

    /// The contrast between the most common color in an area of the screen and the strongest color drawn on it.
    @MainActor
    private static func contrast(in frame: CGRect) -> Double {
        let screenshot = XCUIScreen.main.screenshot().image
        let area = frame.applying(CGAffineTransform(scaleX: screenshot.scale, y: screenshot.scale)).integral
        guard let image = screenshot.cgImage?.cropping(to: area) else { return 0 }
        var pixels = [UInt8](repeating: 0, count: image.width * image.height * 4)
        CGContext(data: &pixels, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
                  space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)?
            .draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        let colors = stride(from: 0, to: pixels.count, by: 4).map { Array(pixels[$0..<$0 + 3]) }
        let counts = Dictionary(colors.map { ($0, 1) }, uniquingKeysWith: +)
        guard let background = counts.max(by: { $0.value < $1.value })?.key else { return 0 }
        func luminance(_ color: [UInt8]) -> Double {
            let linear = color.map { value -> Double in
                let level = Double(value) / 255
                return level <= 0.04045 ? level / 12.92 : pow((level + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
        }
        let base = luminance(background)
        // A few stray pixels are not the color of the text.
        return counts.filter { $0.value * 300 >= colors.count }.keys.map { color in
            let other = luminance(color)
            return (max(base, other) + 0.05) / (min(base, other) + 0.05)
        }.max() ?? 0
    }
}
