import UIKit
import UniformTypeIdentifiers
import XCTest

final class ClipboardAndCircleTests: XCTestCase {
    @MainActor private static var launchedApps: [XCUIApplication] = []

    override func setUp() {
        super.setUp()
        continueAfterFailure = false
    }

    override func tearDown() async throws {
        await MainActor.run {
            for app in Self.launchedApps {
                app.terminate()
            }
            Self.launchedApps.removeAll()
        }
        try await super.tearDown()
    }

    @MainActor
    func testTeamsAndPersonalCircleAreSeparateDestinations() {
        let app = launchApp()
        for title in ["Clips", "Codes", "Transfers", "Settings"] {
            XCTAssertTrue(app.buttons["dock.\(title)"].exists)
        }
        XCTAssertFalse(app.tabBars.buttons["Teams"].exists)
        app.buttons["dock.shelf"].tap()
        for title in ["Pinned clips", "Copied Stack", "Team Inbox", "Spaces", "Browse all clips",
                      "Personal Circle", "Teams & members", "Send to Team"] {
            let button = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", title)).firstMatch
            scrollToHittable(button, in: app)
        }
        app.buttons["Personal Circle"].firstMatch.tap()
        XCTAssertTrue(app.navigationBars["Circle"].waitForExistence(timeout: 5))
    }

    @MainActor
    private func openCircle(in app: XCUIApplication) {
        app.buttons["dock.shelf"].tap()
        let circle = app.buttons["Personal Circle"].firstMatch
        scrollToHittable(circle, in: app)
        circle.tap()
        XCTAssertTrue(app.navigationBars["Circle"].waitForExistence(timeout: 5))
    }

    @MainActor
    func testJoinOffersNearbyDevicesWithoutAnAdvertisedRoom() {
        let app = launchApp()
        app.buttons["dock.shelf"].tap()
        let members = app.buttons["Teams & members"].firstMatch
        scrollToHittable(members, in: app)
        members.tap()
        let join = app.buttons["Join team"].firstMatch
        XCTAssertTrue(join.waitForExistence(timeout: 10))
        join.tap()
        XCTAssertTrue(app.staticTexts["teams.join.nearby"].waitForExistence(timeout: 5))
        scrollToHittable(app.buttons["Scan team QR"].firstMatch, in: app)
    }

    @MainActor
    func testClipboardPasteAndIndependentPinnedDestination() {
        let fixture = "UniSync simulator clipboard " + UUID().uuidString
        UIPasteboard.general.string = fixture
        let app = launchApp()

        let paste = app.buttons["clipboard.paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 10))
        waitForEnabled(paste, timeout: 10)
        paste.tap()

        let clip = app.staticTexts[fixture]
        XCTAssertTrue(clip.waitForExistence(timeout: 10))

        selectLibraryFilter("Pinned", in: app)
        XCTAssertFalse(clip.exists)

        selectLibraryFilter("All", in: app)
        XCTAssertTrue(clip.waitForExistence(timeout: 5))
    }

    @MainActor
    func testSmartViewsAndOtpCaptureMaskAndBurnFlow() {
        let app = launchApp()

        // The test action should open the dedicated Codes destination.
        let settingsTab = app.buttons["dock.Settings"]
        XCTAssertTrue(settingsTab.waitForExistence(timeout: 10))
        settingsTab.tap()

        let testCapture = app.buttons["settings.otp.testCapture"].firstMatch
        scrollToHittable(testCapture, in: app, maxSwipes: 8)
        testCapture.tap()
        XCTAssertTrue(app.navigationBars["Codes"].waitForExistence(timeout: 10))
        let otpCode = app.staticTexts["otp.codeText"].firstMatch
        XCTAssertTrue(otpCode.waitForExistence(timeout: 10))
        let initialCodeText = otpCode.label

        // Toggle mask/reveal button on the OTP Smart Card.
        let toggleMask = app.buttons["otp.toggleMask"].firstMatch
        XCTAssertTrue(toggleMask.waitForExistence(timeout: 5))
        toggleMask.tap()

        // Burn button removes the active OTP code cleanly.
        let burnButton = app.buttons["otp.burn"].firstMatch
        XCTAssertTrue(burnButton.waitForExistence(timeout: 5))
        burnButton.tap()

        let disappeared = NSPredicate(format: "exists == false")
        expectation(for: disappeared, evaluatedWith: app.staticTexts[initialCodeText])
        waitForExpectations(timeout: 10)
    }

    @MainActor
    func testEncryptionHelpAndWorkspaceControlsAreReachable() {
        let app = launchApp()
        let help = app.buttons["app.encryptionHelp"].firstMatch
        XCTAssertTrue(help.waitForExistence(timeout: 10))
        help.tap()
        XCTAssertTrue(app.staticTexts["End-to-end encryption"].waitForExistence(timeout: 5))
        app.buttons["Done"].firstMatch.tap()
        XCTAssertTrue(app.navigationBars["Clips"].waitForExistence(timeout: 5))

        openCircle(in: app)
        let nearby = app.staticTexts.matching(NSPredicate(format: "label ==[c] %@", "Nearby on this network"))
        XCTAssertTrue(nearby.firstMatch.waitForExistence(timeout: 5))
        app.buttons["circle.done"].tap()
        app.buttons["dock.Transfers"].tap()
        XCTAssertTrue(app.navigationBars["File Transfers"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["send.chooseFiles"].firstMatch.waitForExistence(timeout: 5))
        app.buttons["dock.Settings"].tap()
        let appearance = app.staticTexts.matching(NSPredicate(format: "label ==[c] %@", "Appearance"))
        XCTAssertTrue(appearance.firstMatch.waitForExistence(timeout: 5))
        let clipboardSync = app.staticTexts.matching(NSPredicate(format: "label ==[c] %@", "Clipboard & Sync"))
        for _ in 0..<3 where !clipboardSync.firstMatch.exists { app.swipeUp() }
        XCTAssertTrue(clipboardSync.firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["settings.policy.effectiveSummary"].waitForExistence(timeout: 5))
        let applyCircle = app.buttons["settings.policy.applyCircle"].firstMatch
        for _ in 0..<3 where !applyCircle.isHittable { app.swipeUp() }
        XCTAssertTrue(applyCircle.exists)
        applyCircle.tap()
    }

    @MainActor
    func testAutomaticClipboardSyncCanBeDisabledWithoutDisablingManualPaste() {
        let app = launchApp()
        let settingsTab = app.buttons["dock.Settings"]
        XCTAssertTrue(settingsTab.waitForExistence(timeout: 10))
        settingsTab.tap()

        let setting = app.switches["settings.automaticClipboardSync"].firstMatch
        scrollToHittable(setting, in: app)
        if setting.value as? String != "1" {
            tapSwitchControl(setting)
            waitForSwitchValue(setting, expected: "1", timeout: 5)
        }
        tapSwitchControl(setting)
        waitForSwitchValue(setting, expected: "0", timeout: 5)

        // Press Home and settle briefly so cfprefsd flushes UserDefaults and SQLite WAL checkpoints cleanly.
        XCUIDevice.shared.press(.home)
        RunLoop.current.run(until: Date().addingTimeInterval(1.5))

        app.terminate()
        app.launch()
        let relaunchedSettings = app.buttons["dock.Settings"]
        XCTAssertTrue(relaunchedSettings.waitForExistence(timeout: 10))
        relaunchedSettings.tap()
        let relaunchedSetting = app.switches["settings.automaticClipboardSync"].firstMatch
        scrollToHittable(relaunchedSetting, in: app)
        waitForSwitchValue(relaunchedSetting, expected: "0", timeout: 5)

        let clipboardTab = app.buttons["dock.Clips"]
        XCTAssertTrue(clipboardTab.waitForExistence(timeout: 10))
        clipboardTab.tap()
        let fixture = "Manual paste while automatic sync is off " + UUID().uuidString
        UIPasteboard.general.string = fixture
        let paste = app.buttons["clipboard.paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 10))
        waitForEnabled(paste, timeout: 10)
        paste.tap()
        XCTAssertTrue(app.staticTexts[fixture].waitForExistence(timeout: 10))

        relaunchedSettings.tap()
        scrollToHittable(relaunchedSetting, in: app)
        tapSwitchControl(relaunchedSetting)
        waitForSwitchValue(relaunchedSetting, expected: "1", timeout: 5)
    }

    @MainActor
    func testImagePasteOpensViewerAndExtractsText() {
        let sampleText = "BLUE OCEAN"
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let canvasSize = CGSize(width: 1600, height: 500)
        let bounds = CGRect(origin: .zero, size: canvasSize)
        let lightTraits = UITraitCollection(userInterfaceStyle: .light)
        let bgColor = UIColor.systemBackground.resolvedColor(with: lightTraits)
        let fgColor = UIColor.label.resolvedColor(with: lightTraits)
        let png = UIGraphicsImageRenderer(size: bounds.size, format: format).pngData { context in
            bgColor.setFill()
            context.fill(bounds)
            let renderFont = UIFont.preferredFont(forTextStyle: .largeTitle).withSize(96)
            (sampleText as NSString).draw(at: CGPoint(x: 100, y: 100), withAttributes: [
                .font: renderFont,
                .foregroundColor: fgColor,
            ])
        }
        UIPasteboard.general.setData(png, forPasteboardType: UTType.png.identifier)
        let app = launchApp()

        let paste = app.buttons["clipboard.paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 10))
        waitForEnabled(paste, timeout: 10)
        paste.tap()
        selectLibraryFilter("Media", in: app)
        let clip = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Media,")).firstMatch
        XCTAssertTrue(clip.waitForExistence(timeout: 10))
        clip.tap()
        let openDetails = app.buttons["inline.openDetails"].firstMatch
        if openDetails.waitForExistence(timeout: 3) {
            openDetails.tap()
        }

        let view = app.buttons["View Actual Size"].firstMatch
        scrollToHittable(view, in: app)
        view.tap()
        XCTAssertTrue(app.buttons["Fit to Screen"].waitForExistence(timeout: 5))
        app.buttons["Fit to Screen"].tap()
        app.buttons["Actual Size"].tap()
        app.buttons["imageViewer.done"].tap()

        XCTAssertTrue(app.navigationBars["Image details"].waitForExistence(timeout: 10))
        let extract = app.buttons["Extract Text"].firstMatch
        scrollToHittable(extract, in: app)
        extract.tap()
        let extracted = app.staticTexts[sampleText].firstMatch
        if !extracted.waitForExistence(timeout: 10) {
            app.swipeUp()
        }
        XCTAssertTrue(extracted.waitForExistence(timeout: 10))
    }

    @MainActor
    func testNativePairingOffersRotateAndExposeTheirAddress() throws {
        let app = launchApp()
        openCircle(in: app)

        let showPIN = app.buttons["circle.showPIN"]
        for _ in 0..<3 where !showPIN.isHittable { app.swipeUp() }
        XCTAssertTrue(showPIN.isHittable)
        showPIN.tap()

        let pin = app.staticTexts["circle.activePIN"]
        XCTAssertTrue(pin.waitForExistence(timeout: 10))
        let first = try XCTUnwrap(pin.value as? String)
        XCTAssertEqual(first.count, 6)
        XCTAssertTrue(app.staticTexts["circle.connectionAddress"].exists)
        XCTAssertTrue(app.buttons["circle.copyAddress"].exists)

        let changed = NSPredicate { _, _ in
            guard let digits = pin.value as? String, digits.count == 6 else { return false }
            return digits != first
        }
        expectation(for: changed, evaluatedWith: pin)
        waitForExpectations(timeout: 38)
    }

    @MainActor
    func testPeerFileDownloadsAsAnAttachment() throws {
        let environment = ProcessInfo.processInfo.environment
        try XCTSkipUnless(environment["UNISYNC_QA_PEER_ADDR"] != nil, "The live peer fixture is started by test-simulator.sh.")
        let address = try XCTUnwrap(environment["UNISYNC_QA_PEER_ADDR"])
        let code = try XCTUnwrap(environment["UNISYNC_QA_PEER_PIN"])
        let name = try XCTUnwrap(environment["UNISYNC_QA_FILE_NAME"])
        let app = launchApp()
        openCircle(in: app)
        let joinCircle = app.buttons["Join a Circle"].firstMatch
        for _ in 0..<3 where !joinCircle.isHittable { app.swipeUp() }
        XCTAssertTrue(joinCircle.isHittable)
        joinCircle.tap()

        let pin = app.textFields["6-digit PIN"].firstMatch
        XCTAssertTrue(pin.waitForExistence(timeout: 10))
        pin.tap()
        pin.typeText(code)
        let addressField = app.descendants(matching: .any)["circle.joinAddress"].firstMatch
        if addressField.waitForExistence(timeout: 5) {
            addressField.tap()
            addressField.typeText(address)
        } else {
            let fallbackField = app.descendants(matching: .any)["Device address"].firstMatch
            fallbackField.tap()
            fallbackField.typeText(address)
        }
        let submit = app.buttons["Join with PIN"].firstMatch
        for _ in 0..<2 where !submit.isHittable { app.swipeUp() }
        XCTAssertTrue(submit.isEnabled)
        submit.tap()
        let dismiss = app.alerts.buttons["OK"].firstMatch
        if dismiss.waitForExistence(timeout: 10) { dismiss.tap() }

        if !app.buttons["circle.done"].isHittable {
            app.navigationBars["Join a Circle"].buttons.firstMatch.tap()
        }
        app.buttons["circle.done"].tap()
        XCTAssertTrue(app.navigationBars["Clips"].waitForExistence(timeout: 5))
        let matchingFiles = app.staticTexts.matching(identifier: name)
        let file = matchingFiles.firstMatch
        XCTAssertTrue(file.waitForExistence(timeout: 25))
        XCTAssertEqual(matchingFiles.count, 1)
        file.tap()
        let openDetails = app.buttons["inline.openDetails"].firstMatch
        if openDetails.waitForExistence(timeout: 3) {
            openDetails.tap()
        }
        XCTAssertTrue(app.navigationBars["File details"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["Open"].firstMatch.waitForExistence(timeout: 10))
        XCTAssertTrue(app.buttons["Save to Files"].firstMatch.exists)
        let keepOffline = app.buttons["detail.keepOffline"].firstMatch
        if keepOffline.waitForExistence(timeout: 5) {
            keepOffline.tap()
            XCTAssertTrue(app.staticTexts["Kept offline"].firstMatch.waitForExistence(timeout: 10))
        }
        let download = app.buttons["Download"].firstMatch
        if download.exists {
            download.tap()
        } else {
            // Core prefetch already cached the attachment; open it to materialize into clipboard-materialized.
            app.buttons["Open"].firstMatch.tap()
        }
        XCTAssertTrue(app.staticTexts["On this device"].firstMatch.waitForExistence(timeout: 10)
                      || app.buttons["Done"].firstMatch.waitForExistence(timeout: 10))
    }

    @MainActor
    private func selectLibraryFilter(_ title: String, in app: XCUIApplication) {
        let chip = app.buttons["smartView.\(title)"].firstMatch
        XCTAssertTrue(chip.waitForExistence(timeout: 10))
        let anchorChip = app.buttons["smartView.All"].firstMatch
        let barY = (anchorChip.exists ? anchorChip.frame.midY : chip.frame.midY) / max(1, app.frame.height)
        for _ in 0..<8 {
            let frame = chip.frame
            if frame.width > 0 && frame.minX >= 4 && frame.maxX <= app.frame.width - 4 && chip.isHittable {
                break
            }
            if frame.minX < 4 {
                let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: barY))
                let end = app.coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: barY))
                start.press(forDuration: 0.05, thenDragTo: end)
            } else {
                let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: barY))
                let end = app.coordinate(withNormalizedOffset: CGVector(dx: 0.15, dy: barY))
                start.press(forDuration: 0.05, thenDragTo: end)
            }
            RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        }
        XCTAssertTrue(chip.isHittable)
        chip.tap()
    }

    @MainActor
    private func scrollToHittable(
        _ element: XCUIElement,
        in app: XCUIApplication,
        maxSwipes: Int = 5,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        if !element.exists {
            _ = element.waitForExistence(timeout: 5)
        }
        for _ in 0..<maxSwipes where !element.isHittable {
            app.swipeUp()
        }
        XCTAssertTrue(element.waitForExistence(timeout: 5), file: file, line: line)
        XCTAssertTrue(element.isHittable, file: file, line: line)
    }

    @MainActor
    private func tapSwitchControl(_ setting: XCUIElement) {
        let initial = setting.value as? String
        let innerSwitch = setting.switches.firstMatch
        if innerSwitch.exists && innerSwitch.isHittable {
            innerSwitch.tap()
        } else {
            setting.coordinate(withNormalizedOffset: CGVector(dx: 0.90, dy: 0.5)).tap()
        }
        if initial != nil, (setting.value as? String) == initial {
            RunLoop.current.run(until: Date().addingTimeInterval(0.35))
            if (setting.value as? String) == initial {
                setting.coordinate(withNormalizedOffset: CGVector(dx: 0.92, dy: 0.5)).tap()
            }
        }
    }

    @MainActor
    private func waitForSwitchValue(
        _ element: XCUIElement,
        expected: String,
        timeout: TimeInterval,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if (element.value as? String) == expected {
                return
            }
            RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        }
        XCTAssertEqual(element.value as? String, expected, file: file, line: line)
    }

    @MainActor
    private func waitForEnabled(_ element: XCUIElement, timeout: TimeInterval) {
        let predicate = NSPredicate(format: "isEnabled == true")
        expectation(for: predicate, evaluatedWith: element)
        waitForExpectations(timeout: timeout)
    }

    @MainActor
    private func launchApp() -> XCUIApplication {
        let app = XCUIApplication()
        // Keep automated simulator UI tests off the real LAN mDNS bus, public iroh relays,
        // and host UDP port 14129 unless explicitly opted in for live LAN QA.
        if ProcessInfo.processInfo.environment["UNISYNC_QA_ALLOW_LAN"] != "1" {
            app.launchEnvironment["UNISYNC_LOOPBACK_ONLY"] = "1"
            app.launchEnvironment["UNISYNC_DISABLE_MDNS"] = "1"
            app.launchEnvironment["UNISYNC_DISABLE_IROH"] = "1"
        }
        Self.launchedApps.append(app)
        app.launch()
        let startLocal = app.buttons["Start Local"]
        if startLocal.waitForExistence(timeout: 5) { startLocal.tap() }
        XCTAssertTrue(app.buttons["dock.Clips"].waitForExistence(timeout: 10))
        return app
    }
}
