import UIKit
import UniformTypeIdentifiers
import XCTest

final class ClipboardAndCircleTests: XCTestCase {
    override func setUp() {
        super.setUp()
        continueAfterFailure = false
    }

    @MainActor
    func testClipboardPasteAndIndependentPinnedDestination() {
        let fixture = "UniSync simulator clipboard " + UUID().uuidString
        UIPasteboard.general.string = fixture
        let app = launchApp()

        let paste = app.buttons["clipboard.paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 10))
        XCTAssertTrue(paste.isEnabled)
        paste.tap()

        let clip = app.staticTexts[fixture]
        XCTAssertTrue(clip.waitForExistence(timeout: 10))

        let library = app.buttons["clipboard.libraryView"]
        library.tap()
        app.buttons["Pinned"].firstMatch.tap()
        XCTAssertFalse(clip.exists)

        library.tap()
        app.buttons["All History"].firstMatch.tap()
        XCTAssertTrue(clip.waitForExistence(timeout: 5))
    }

    @MainActor
    func testEncryptionHelpAndWorkspaceControlsAreReachable() {
        let app = launchApp()
        let help = app.buttons["app.encryptionHelp"].firstMatch
        XCTAssertTrue(help.waitForExistence(timeout: 10))
        help.tap()
        XCTAssertTrue(app.staticTexts["End-to-end encryption"].waitForExistence(timeout: 5))
        app.buttons["Done"].firstMatch.tap()
        XCTAssertTrue(app.navigationBars["Clipboard"].waitForExistence(timeout: 5))

        app.tabBars.buttons["Circle"].tap()
        let nearby = app.staticTexts.matching(NSPredicate(format: "label ==[c] %@", "Nearby on this network"))
        XCTAssertTrue(nearby.firstMatch.waitForExistence(timeout: 5))
        app.tabBars.buttons["Send"].tap()
        XCTAssertTrue(app.buttons["send.chooseFiles"].firstMatch.waitForExistence(timeout: 5))
        app.tabBars.buttons["Settings"].tap()
        let appearance = app.staticTexts.matching(NSPredicate(format: "label ==[c] %@", "Appearance"))
        XCTAssertTrue(appearance.firstMatch.waitForExistence(timeout: 5))
        let clipboardSync = app.staticTexts.matching(NSPredicate(format: "label ==[c] %@", "Clipboard & Sync"))
        for _ in 0..<3 where !clipboardSync.firstMatch.exists { app.swipeUp() }
        XCTAssertTrue(clipboardSync.firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["settings.policy.effectiveSummary"].waitForExistence(timeout: 5))
        let useLocal = app.buttons["settings.policy.useLocal"].firstMatch
        for _ in 0..<3 where !useLocal.isHittable { app.swipeUp() }
        XCTAssertTrue(useLocal.exists)
        let applyCircle = app.buttons["settings.policy.applyCircle"].firstMatch
        XCTAssertTrue(applyCircle.exists)
        useLocal.tap()
    }

    @MainActor
    func testAutomaticClipboardSyncCanBeDisabledWithoutDisablingManualPaste() {
        let app = launchApp()
        app.tabBars.buttons["Settings"].tap()
        let setting = app.switches["settings.automaticClipboardSync"].firstMatch
        XCTAssertTrue(setting.waitForExistence(timeout: 5))
        let switchControl = setting.coordinate(withNormalizedOffset: CGVector(dx: 0.86, dy: 0.5))
        if setting.value as? String != "1" { switchControl.tap() }
        XCTAssertEqual(setting.value as? String, "1")
        switchControl.tap()
        XCTAssertEqual(setting.value as? String, "0")

        app.terminate()
        app.launch()
        app.tabBars.buttons["Settings"].tap()
        XCTAssertTrue(setting.waitForExistence(timeout: 5))
        XCTAssertEqual(setting.value as? String, "0")

        app.tabBars.buttons["Clipboard"].tap()
        let fixture = "Manual paste while automatic sync is off " + UUID().uuidString
        UIPasteboard.general.string = fixture
        let paste = app.buttons["clipboard.paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 5))
        paste.tap()
        XCTAssertTrue(app.staticTexts[fixture].waitForExistence(timeout: 10))

        app.tabBars.buttons["Settings"].tap()
        XCTAssertTrue(setting.waitForExistence(timeout: 5))
        switchControl.tap()
        XCTAssertEqual(setting.value as? String, "1")
    }

    @MainActor
    func testImagePasteOpensViewerAndExtractsText() {
        let sampleText = "BLUE OCEAN"
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let bounds = CGRect(x: 0, y: 0, width: 1600, height: 500)
        let png = UIGraphicsImageRenderer(size: bounds.size, format: format).pngData { context in
            UIColor.white.setFill()
            context.fill(bounds)
            (sampleText as NSString).draw(at: CGPoint(x: 100, y: 100), withAttributes: [
                .font: UIFont.systemFont(ofSize: 96, weight: .semibold),
                .foregroundColor: UIColor.black,
            ])
        }
        UIPasteboard.general.setData(png, forPasteboardType: UTType.png.identifier)
        let app = launchApp()

        let paste = app.buttons["clipboard.paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 10))
        XCTAssertTrue(paste.isEnabled)
        paste.tap()
        let library = app.buttons["clipboard.libraryView"]
        library.tap()
        app.buttons["Images"].firstMatch.tap()
        let clip = app.staticTexts["Image"].firstMatch
        XCTAssertTrue(clip.waitForExistence(timeout: 10))
        clip.tap()

        let view = app.buttons["View Actual Size"].firstMatch
        XCTAssertTrue(view.waitForExistence(timeout: 5))
        view.tap()
        XCTAssertTrue(app.buttons["Fit to Screen"].waitForExistence(timeout: 5))
        app.buttons["Fit to Screen"].tap()
        app.buttons["Actual Size"].tap()
        app.buttons["imageViewer.done"].tap()

        XCTAssertTrue(app.navigationBars["Image details"].waitForExistence(timeout: 10))
        let extract = app.buttons["Extract Text"].firstMatch
        for _ in 0..<3 where !extract.isHittable { app.swipeUp() }
        XCTAssertTrue(extract.isHittable)
        extract.tap()
        XCTAssertTrue(app.staticTexts[sampleText].firstMatch.waitForExistence(timeout: 10))
    }

    @MainActor
    func testNativePairingOffersRotateAndExposeTheirAddress() throws {
        let app = launchApp()
        app.tabBars.buttons["Circle"].tap()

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
        app.tabBars.buttons["Circle"].tap()
        let joinCircle = app.buttons["Join a Circle"].firstMatch
        for _ in 0..<3 where !joinCircle.isHittable { app.swipeUp() }
        XCTAssertTrue(joinCircle.isHittable)
        joinCircle.tap()

        let pin = app.textFields["6-digit PIN"].firstMatch
        XCTAssertTrue(pin.waitForExistence(timeout: 10))
        pin.tap()
        pin.typeText(code)
        let addressField = app.descendants(matching: .any)["Host:port or device ID"].firstMatch
        addressField.tap()
        addressField.typeText(address)
        let submit = app.buttons["Join with PIN"].firstMatch
        for _ in 0..<2 where !submit.isHittable { app.swipeUp() }
        XCTAssertTrue(submit.isEnabled)
        submit.tap()
        let dismiss = app.alerts.buttons["OK"].firstMatch
        if dismiss.waitForExistence(timeout: 10) { dismiss.tap() }

        app.tabBars.buttons["Clipboard"].tap()
        XCTAssertTrue(app.navigationBars["Clipboard"].waitForExistence(timeout: 5))
        let matchingFiles = app.staticTexts.matching(identifier: name)
        let file = matchingFiles.firstMatch
        XCTAssertTrue(file.waitForExistence(timeout: 25))
        XCTAssertEqual(matchingFiles.count, 1)
        file.tap()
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
    private func launchApp() -> XCUIApplication {
        let app = XCUIApplication()
        app.launch()
        let startLocal = app.buttons["Start Local"]
        if startLocal.waitForExistence(timeout: 5) { startLocal.tap() }
        XCTAssertTrue(app.tabBars.buttons["Clipboard"].waitForExistence(timeout: 10))
        return app
    }
}
