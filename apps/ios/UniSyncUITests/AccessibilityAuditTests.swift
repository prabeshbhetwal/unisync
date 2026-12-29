import XCTest

final class AccessibilityAuditTests: XCTestCase {
    private static let tabs = ["Clips", "Codes", "Transfers", "Settings"]
    private static let syncCaption = "Prepare incoming text for Paste while UniSync is open."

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

    /// The audits below trust this measurement, so it must never pass text that a person cannot read.
    func testTheContrastMeasurementRejectsFaintText() throws {
        let area = CGRect(x: 0, y: 0, width: 90, height: 45)
        func contrast(text: Int?, on background: Int, line: Int? = nil, area: CGRect = area) throws -> Double? {
            let format = UIGraphicsImageRendererFormat()
            format.scale = 3
            format.preferredRange = .standard
            func color(_ level: Int) -> UIColor { UIColor(white: Double(level) / 255, alpha: 1) }
            let image = UIGraphicsImageRenderer(size: CGSize(width: 30, height: 15), format: format).image { context in
                color(background).setFill()
                context.fill(CGRect(x: 0, y: 0, width: 30, height: 15))
                if let text {
                    ("Clips" as NSString).draw(at: CGPoint(x: 1, y: 1), withAttributes: [
                        .font: UIFont.systemFont(ofSize: 11, weight: .medium), .foregroundColor: color(text),
                    ])
                }
                if let line {
                    color(line).setFill()
                    context.fill(CGRect(x: 0, y: 7, width: 30, height: 1))
                }
            }
            return Self.textContrast(in: try XCTUnwrap(image.cgImage), area: area)
        }
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(contrast(text: 0x44, on: 0xFF)), 4.5)
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(contrast(text: 0xFF, on: 0x22)), 4.5)
        XCTAssertLessThan(try XCTUnwrap(contrast(text: 0xAA, on: 0xBB)), 1.5)
        XCTAssertLessThan(try XCTUnwrap(contrast(text: 0xAA, on: 0xBB, line: 0x33)), 1.5)

        XCTAssertNil(try contrast(text: nil, on: 0xBB), "nothing is drawn")
        XCTAssertNil(try contrast(text: nil, on: 0xBB, line: 0x33), "a line is not text")
        XCTAssertNil(try contrast(text: 0x44, on: 0xFF, area: .zero), "empty area")
        XCTAssertNil(try contrast(text: 0x44, on: 0xFF, area: area.offsetBy(dx: 0, dy: 20)), "partly outside")
        XCTAssertNil(try contrast(text: 0x44, on: 0xFF, area: area.offsetBy(dx: 0, dy: 100)), "outside")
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
        try XCTContext.runActivity(named: tab) { _ in
            try app.performAccessibilityAudit(for: types) { issue in
                if issue.auditType == .contrast, let element = issue.element {
                    // Controls that are off are allowed to be faint.
                    if !element.isEnabled { return true }
                    let isDockName = (Self.tabs + ["More"]).contains(element.label)
                    // Pages scroll behind the dock and its shadow. The audit also reports captions that only touch
                    // the shadow, although their pixels measure 5.2:1 or more. The dock’s own names are still checked.
                    if !isDockName, dock.intersects(element.frame) { return true }
                    // The bottom of an iPhone 16 screen cuts through this caption, and iOS 27.3 judges the 5 points that
                    // are left. It is checked below, in full view.
                    if tab == "Settings", element.elementType == .staticText, element.label == Self.syncCaption,
                       element.frame.maxY > screen.maxY { return true }
                    // iOS 27.3 reports the selected name “Clips”, which measures 5.8:1. So measure what is drawn.
                    if isDockName, dock.contains(element.frame), let contrast = Self.textContrast(at: element.frame),
                       contrast >= 4.5 { return true }
                }
                // The system draws the prompt in these two on one line, and it only just fits a phone at the largest size.
                if issue.auditType == .textClipped, let element = issue.element, element.elementType == .searchField,
                   ["Search clips", "Search settings"].contains(element.label) { return true }
                let element = issue.element.map { "\($0.elementType.rawValue) \($0.identifier) \($0.label) \($0.frame)" } ?? "no element"
                XCTFail("\(tab): \(issue.compactDescription): \(element)")
                return true
            }
        }
        // Always, because the audit can also miss a caption that is too faint while the screen cuts through it.
        if tab == "Settings", types.contains(.contrast) { try checkSyncCaptionInFullView(app, above: dock) }
    }

    @MainActor
    private func checkSyncCaptionInFullView(_ app: XCUIApplication, above dock: CGRect) throws {
        let captions = app.staticTexts.matching(NSPredicate(format: "label == %@", Self.syncCaption))
        XCTAssertEqual(captions.count, 1)
        let caption = captions.firstMatch
        for _ in 0..<3 where caption.frame.maxY > dock.minY {
            let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.7))
            start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -250)),
                        withVelocity: .slow, thenHoldForDuration: 0.3)
        }
        XCTAssertLessThanOrEqual(caption.frame.maxY, dock.minY)
        XCTAssertGreaterThanOrEqual(caption.frame.minY, app.searchFields["Search settings"].firstMatch.frame.maxY)
        // The audit is right about the caption here. The other rows have moved under the bars, so they are not judged again.
        try app.performAccessibilityAudit(for: .contrast) { issue in
            // The audit can also put a finding about the caption on the switch that holds it.
            let element = issue.element
            if element == nil || element?.label == Self.syncCaption || element?.identifier == "settings.automaticClipboardSync" {
                let name = element.map { "\($0.elementType.rawValue) \($0.identifier) \($0.label) \($0.frame)" } ?? "no element"
                XCTFail("Settings, in full view: \(issue.compactDescription): \(name)")
            }
            return true
        }
    }

    @MainActor
    private static func textContrast(at frame: CGRect) -> Double? {
        let screenshot = XCUIScreen.main.screenshot().image
        guard let image = screenshot.cgImage else { return nil }
        return textContrast(in: image, area: frame.applying(CGAffineTransform(scaleX: screenshot.scale, y: screenshot.scale)))
    }

    /// The contrast that at least half of the drawn pixels reach against what is behind them. It is nil when the area is
    /// not all in the image, or when what is drawn there does not look like text. Soft edges of letters count too, so
    /// this is a little below the contrast of the color itself.
    private static func textContrast(in image: CGImage, area: CGRect) -> Double? {
        let area = area.integral
        // `cropping` gives back a smaller image when part of the area is outside.
        guard area.width >= 1, area.height >= 1,
              CGRect(x: 0, y: 0, width: image.width, height: image.height).contains(area),
              let crop = image.cropping(to: area), crop.width == Int(area.width), crop.height == Int(area.height),
              let space = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(data: nil, width: crop.width, height: crop.height, bitsPerComponent: 8,
                                      bytesPerRow: crop.width * 4, space: space,
                                      bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
        else { return nil }
        context.draw(crop, in: CGRect(x: 0, y: 0, width: crop.width, height: crop.height))
        guard let bytes = context.data?.assumingMemoryBound(to: UInt8.self) else { return nil }

        let luminances = (0..<crop.width * crop.height).map { pixel -> Double in
            let linear = (0..<3).map { channel -> Double in
                let level = Double(bytes[pixel * 4 + channel]) / 255
                return level <= 0.04045 ? level / 12.92 : pow((level + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
        }
        // Text covers well under half of its own frame, so the middle value is the background, also on the dock’s glass.
        let background = luminances.sorted()[luminances.count / 2]
        let drawn = luminances.enumerated().compactMap { pixel, luminance -> (pixel: Int, contrast: Double)? in
            let contrast = (max(luminance, background) + 0.05) / (min(luminance, background) + 0.05)
            return contrast >= 1.1 ? (pixel, contrast) : nil
        }
        // Real labels cover 14 to 31% of the area, over 65% or more of its height and width. A line or a speck does not.
        let share = Double(drawn.count) / Double(luminances.count)
        let rows = Set(drawn.map { $0.pixel / crop.width }).count
        let columns = Set(drawn.map { $0.pixel % crop.width }).count
        guard (0.08...0.45).contains(share), rows * 2 >= crop.height, columns * 2 >= crop.width else { return nil }
        return drawn.map(\.contrast).sorted()[drawn.count / 2]
    }
}
