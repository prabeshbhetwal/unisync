import UIKit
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
        XCTAssertTrue(app.navigationBars["More"].waitForExistence(timeout: 5))
        for title in ["Quick Shelf", "Copied Stack", "Pinned clips", "Devices", "Team", "Team inbox",
                      "Send to team", "Spaces"] {
            let button = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", title)).firstMatch
            scrollToHittable(button, in: app)
        }
        app.buttons["Devices"].firstMatch.tap()
        XCTAssertTrue(app.navigationBars["Devices"].waitForExistence(timeout: 5))
    }

    @MainActor
    private func openCircle(in app: XCUIApplication) {
        app.buttons["dock.shelf"].tap()
        let circle = app.buttons["Devices"].firstMatch
        scrollToHittable(circle, in: app)
        circle.tap()
        XCTAssertTrue(app.navigationBars["Devices"].waitForExistence(timeout: 5))
    }

    @MainActor
    func testJoinOffersNearbyDevicesWithoutAnAdvertisedRoom() {
        let app = launchApp()
        app.buttons["dock.shelf"].tap()
        let members = app.buttons["Team"].firstMatch
        scrollToHittable(members, in: app)
        members.tap()
        let join = app.buttons["teams.toggleJoin"].firstMatch
        XCTAssertTrue(join.waitForExistence(timeout: 10))
        join.tap()
        XCTAssertTrue(app.staticTexts["teams.join.nearby"].waitForExistence(timeout: 5))
        scrollToHittable(app.buttons["Scan team QR"].firstMatch, in: app)
    }

    @MainActor
    func testTeamInboxRefreshesAfterResuming() throws {
        let app = launchApp()
        app.buttons["dock.shelf"].tap()
        let inbox = app.buttons["Team inbox"].firstMatch
        scrollToHittable(inbox, in: app)
        inbox.tap()
        let refresh = app.buttons["inbox.refresh"].firstMatch
        XCTAssertTrue(refresh.waitForExistence(timeout: 10))
        let first = try inboxRefreshState(refresh)
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 5) || app.state == .runningBackgroundSuspended)
        RunLoop.current.run(until: Date().addingTimeInterval(6))
        app.activate()
        XCTAssertTrue(refresh.waitForExistence(timeout: 10))
        let resumed = try inboxRefreshState(refresh)
        XCTAssertGreaterThan(resumed.engine, first.engine, "Returning to the inbox must restart the backgrounded engine")
        XCTAssertGreaterThan(resumed.loads, first.loads, "The inbox must finish a successful read after the restart")
        refresh.tap()
        let nextRead = NSPredicate { _, _ in
            guard refresh.exists, let state = try? self.inboxRefreshState(refresh) else { return false }
            return state.loads > resumed.loads
        }
        expectation(for: nextRead, evaluatedWith: refresh)
        waitForExpectations(timeout: 10)
        XCTAssertFalse(app.staticTexts["Couldn’t refresh your inbox. Try again."].exists)

        let beforeHistory = try inboxRefreshState(refresh)
        let history = app.buttons["History"].firstMatch
        XCTAssertTrue(history.isHittable)
        history.tap()
        expectation(for: NSPredicate { _, _ in
            guard history.isSelected, refresh.exists, let state = try? self.inboxRefreshState(refresh) else { return false }
            return state.loads > beforeHistory.loads
        }, evaluatedWith: refresh)
        waitForExpectations(timeout: 10)
    }

    @MainActor
    private func inboxRefreshState(_ control: XCUIElement) throws -> (engine: Int, loads: Int) {
        let current = control.value as? String
        let value = try XCTUnwrap(current)
        let parts = value.split(separator: ":").compactMap { Int($0) }
        XCTAssertEqual(parts.count, 2)
        return (try XCTUnwrap(parts.first), try XCTUnwrap(parts.last))
    }

    @MainActor
    func testCreatesTeamsWithEachDurationAndJoinPolicy() {
        let app = launchApp(skipAnimations: false)
        app.buttons["dock.shelf"].tap()
        let members = app.buttons["Team"].firstMatch
        scrollToHittable(members, in: app)
        members.tap()

        let suffix = String(UUID().uuidString.prefix(6))
        let combinations = [
            ("4 hours", "Code, QR or nearby approval", "Short"),
            ("12 hours", "Code or QR only", "Today"),
            ("Until dissolved", "Locked", "Persistent"),
        ]
        for (duration, policy, label) in combinations {
            let create = app.buttons["teams.toggleCreate"].firstMatch
            for _ in 0..<3 where !create.isHittable { app.swipeDown() }
            scrollToHittable(create, in: app)
            waitForEnabled(create, timeout: 10)
            create.tap()
            let name = app.textFields["Team name"].firstMatch
            scrollToHittable(name, in: app)
            let title = "QA \(label) \(suffix)"
            focus(name)
            name.typeText(title + "\n")

            for (identifier, option) in [("teams.duration", duration), ("teams.joinPolicy", policy)] {
                let picker = app.buttons[identifier].firstMatch
                scrollToHittable(picker, in: app)
                choose(option, from: picker, in: app)
            }
            let submit = app.buttons["teams.submitCreate"].firstMatch
            scrollToHittable(submit, in: app)
            waitForEnabled(submit, timeout: 15)
            submit.tap()
            let current = app.buttons["teams.current"].firstMatch
            expectation(for: NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", title, title), evaluatedWith: current)
            waitForExpectations(timeout: 30)
            let persistedPolicy = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", policy)).firstMatch
            XCTAssertTrue(persistedPolicy.waitForExistence(timeout: 15))
            XCTAssertEqual(app.buttons["Show invite"].firstMatch.exists, policy != "Locked")
            if duration == "Until dissolved" {
                XCTAssertTrue(app.staticTexts[duration].exists)
            } else {
                XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Expires '")).firstMatch.exists)
            }
        }
    }

    @MainActor
    func testClipboardPasteAndIndependentPinnedDestination() {
        let fixture = "UniSyncClipboard" + UUID().uuidString.replacingOccurrences(of: "-", with: "")
        let app = launchApp(clipboardText: fixture)

        let paste = app.buttons["clipboard.paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 10))
        waitForEnabled(paste, timeout: 10)
        tapPaste(paste)

        let clip = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", fixture)).firstMatch
        XCTAssertTrue(clip.waitForExistence(timeout: 10))

        selectLibraryFilter("Pinned", in: app)
        XCTAssertFalse(clip.exists)

        selectLibraryFilter("All", in: app)
        XCTAssertTrue(clip.waitForExistence(timeout: 5))

        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        XCTAssertLessThan(search.frame.maxY, app.buttons["dock.Clips"].frame.minY)
        focus(search)
        search.typeText("AbsentFixture" + UUID().uuidString.prefix(8))
        expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: clip)
        waitForExpectations(timeout: 15)
        app.buttons["Clear text"].firstMatch.tap()
        focus(search)
        search.typeText(fixture)
        XCTAssertTrue(clip.waitForExistence(timeout: 20))
    }

    @MainActor
    func testFilterUnderMoreShowsAsActive() {
        let app = launchApp()
        selectLibraryFilter("Colors", in: app)
        let more = app.buttons["smartView.more"].firstMatch
        XCTAssertTrue(more.waitForExistence(timeout: 5), "A phone has no room for every filter")
        XCTAssertEqual(more.value as? String, "Colors")
        selectLibraryFilter("All", in: app)
        XCTAssertTrue(app.buttons["smartView.All"].firstMatch.isSelected)
    }

    @MainActor
    func testSmartViewsAndOtpCaptureMaskAndBurnFlow() {
        verifyMaskAndBurn(maskByDefault: false)
    }

    @MainActor
    func testInitiallyMaskedCodeCanBeRevealedAndMaskedAgain() {
        verifyMaskAndBurn(maskByDefault: true)
    }

    @MainActor
    private func verifyMaskAndBurn(maskByDefault: Bool) {
        let app = launchApp()

        let codesList = app.descendants(matching: .any)["codes.list"].firstMatch
        let codes = codesList.staticTexts.matching(NSPredicate(format: "identifier BEGINSWITH %@", "otp.codeText."))
        app.buttons["dock.Codes"].tap()
        XCTAssertTrue(app.navigationBars["Codes"].waitForExistence(timeout: 10))
        let previousCodes = codes.allElementsBoundByIndex.map(\.identifier)

        // The test action should open the dedicated Codes destination.
        let settingsTab = app.buttons["dock.Settings"]
        XCTAssertTrue(settingsTab.waitForExistence(timeout: 10))
        settingsTab.tap()

        let enabled = app.switches["settings.otp.enabled"].firstMatch
        scrollToSettingsControl(enabled, in: app)
        setSwitch(enabled, to: "1")
        let maskSetting = app.switches["settings.otp.maskByDefault"].firstMatch
        scrollToSettingsControl(maskSetting, in: app)
        let expected = maskByDefault ? "1" : "0"
        setSwitch(maskSetting, to: expected)
        let testCapture = app.buttons["settings.otp.testCapture"].firstMatch
        scrollToSettingsControl(testCapture, in: app)
        testCapture.tap()
        XCTAssertTrue(app.navigationBars["Codes"].waitForExistence(timeout: 10))
        let capturedCode = codes.matching(NSPredicate(format: "NOT (identifier IN %@)", previousCodes)).firstMatch
        XCTAssertTrue(capturedCode.waitForExistence(timeout: 10))
        let identifier = capturedCode.identifier
        let recordID = String(identifier.dropFirst("otp.codeText.".count))
        let otpCode = codesList.staticTexts[identifier].firstMatch
        let hidden = NSPredicate(format: "label == %@", "Hidden verification code")
        let revealed = NSPredicate(format: "label MATCHES %@", "Verification code [0-9]( [0-9]){5}")
        let initial = maskByDefault ? hidden : revealed
        expectation(for: initial, evaluatedWith: otpCode)
        waitForExpectations(timeout: 10)
        let initialLabel = otpCode.label

        // Exercise both transitions on the captured card, including the async visibility check.
        let toggleMask = codesList.buttons["otp.toggleMask.\(recordID)"].firstMatch
        XCTAssertTrue(toggleMask.waitForExistence(timeout: 5))
        scrollToHittable(toggleMask, in: app)
        toggleMask.tap()
        expectation(for: maskByDefault ? revealed : hidden, evaluatedWith: otpCode)
        waitForExpectations(timeout: 10)
        toggleMask.tap()
        expectation(for: initial, evaluatedWith: otpCode)
        waitForExpectations(timeout: 10)
        XCTAssertEqual(otpCode.label, initialLabel)

        // Burn button removes the active OTP code cleanly.
        let burnButton = codesList.buttons["otp.burn.\(recordID)"].firstMatch
        scrollToHittable(burnButton, in: app)
        burnButton.tap()

        let disappeared = NSPredicate(format: "exists == false")
        expectation(for: disappeared, evaluatedWith: otpCode)
        waitForExpectations(timeout: 10)
    }

    @MainActor
    func testStatusChipOpensDevicesAndWorkspaceControlsAreReachable() {
        let app = launchApp()
        let devices = app.buttons["app.devices"].firstMatch
        XCTAssertTrue(devices.waitForExistence(timeout: 10))
        devices.tap()
        XCTAssertTrue(app.navigationBars["Devices"].waitForExistence(timeout: 5))
        app.buttons["circle.done"].tap()
        XCTAssertTrue(app.navigationBars["Clips"].waitForExistence(timeout: 5))

        openCircle(in: app)
        let nearby = app.staticTexts.matching(NSPredicate(format: "label ==[c] %@", "Nearby on this network"))
        XCTAssertTrue(nearby.firstMatch.waitForExistence(timeout: 5))
        app.buttons["circle.done"].tap()
        app.buttons["dock.Transfers"].tap()
        XCTAssertTrue(app.navigationBars["Transfers"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["send.chooseFiles"].firstMatch.waitForExistence(timeout: 5))
        app.buttons["dock.Settings"].tap()
        let appearance = app.staticTexts.matching(NSPredicate(format: "label ==[c] %@", "Appearance"))
        XCTAssertTrue(appearance.firstMatch.waitForExistence(timeout: 5))
        let clipboardSync = app.staticTexts.matching(NSPredicate(format: "label ==[c] %@", "Clipboard & Sync"))
        scrollToHittable(clipboardSync.firstMatch, in: app)
        scrollToHittable(app.staticTexts["settings.policy.effectiveSummary"], in: app)
        let applyCircle = app.buttons["settings.policy.applyCircle"].firstMatch
        scrollToHittable(applyCircle, in: app)
        let search = app.searchFields.firstMatch
        if !search.isHittable { app.swipeDown() }
        XCTAssertTrue(search.isHittable)
        XCTAssertLessThan(search.frame.maxY, app.buttons["dock.Settings"].frame.minY)
    }

    @MainActor
    func testSettingsSearchFindsTheBackgroundNotificationControl() {
        let app = launchApp()
        app.buttons["dock.Settings"].tap()
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        XCTAssertLessThan(search.frame.maxY, app.buttons["dock.Settings"].frame.minY)
        focus(search)
        search.typeText("background arrival notifications")

        let notifications = app.switches["settings.backgroundArrivals"].firstMatch
        XCTAssertTrue(notifications.waitForExistence(timeout: 5))
        XCTAssertTrue(notifications.isHittable)
        XCTAssertFalse(app.buttons["settings.policy.applyCircle"].firstMatch.exists)
    }

    @MainActor
    func testAutomaticClipboardSyncCanBeDisabledWithoutDisablingManualPaste() {
        let fixture = "ManualPaste" + UUID().uuidString.replacingOccurrences(of: "-", with: "")
        let app = launchApp(skipAnimations: false)
        let settingsTab = app.buttons["dock.Settings"]
        XCTAssertTrue(settingsTab.waitForExistence(timeout: 10))
        settingsTab.tap()

        let setting = app.switches["settings.automaticClipboardSync"].firstMatch
        scrollToSettingsControl(setting, in: app)
        setSwitch(setting, to: "1")
        setSwitch(setting, to: "0")

        // Press Home and settle briefly so cfprefsd flushes UserDefaults and SQLite WAL checkpoints cleanly.
        XCUIDevice.shared.press(.home)
        RunLoop.current.run(until: Date().addingTimeInterval(1.5))

        app.terminate()
        useLoopback(in: app)
        app.launchEnvironment["UNISYNC_UI_TEST_CLIPBOARD_TEXT"] = fixture
        app.launch()
        waitForWorkspace(in: app)
        let relaunchedSettings = app.buttons["dock.Settings"]
        XCTAssertTrue(relaunchedSettings.waitForExistence(timeout: 10))
        relaunchedSettings.tap()
        let relaunchedSetting = app.switches["settings.automaticClipboardSync"].firstMatch
        scrollToSettingsControl(relaunchedSetting, in: app)
        waitForSwitchValue(relaunchedSetting, expected: "0", timeout: 15)

        let clipboardTab = app.buttons["dock.Clips"]
        XCTAssertTrue(clipboardTab.waitForExistence(timeout: 10))
        clipboardTab.tap()
        let paste = app.buttons["clipboard.paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 10))
        waitForEnabled(paste, timeout: 10)
        tapPaste(paste)
        let clip = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", fixture)).firstMatch
        XCTAssertTrue(clip.waitForExistence(timeout: 10))

        relaunchedSettings.tap()
        scrollToSettingsControl(relaunchedSetting, in: app)
        setSwitch(relaunchedSetting, to: "1")
    }

    @MainActor
    func testImagePasteOpensViewerAndExtractsText() {
        // A previous run's image must never satisfy the OCR assertion.
        let sampleText = "BLUE OCEAN \(Int.random(in: 10_000_000...99_999_999))"
        let app = launchApp(clipboardImageText: sampleText)
        let paste = app.buttons["clipboard.paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 10))
        waitForEnabled(paste, timeout: 10)
        let images = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "clipboard.row.image."))
        selectLibraryFilter("Images", in: app)
        let previousImages = images.allElementsBoundByIndex.map(\.identifier)
        selectLibraryFilter("All", in: app)

        waitForEnabled(paste, timeout: 10)
        tapPaste(paste)
        selectLibraryFilter("Images", in: app)
        let clip = images.matching(NSPredicate(format: "NOT (identifier IN %@)", previousImages)).firstMatch
        XCTAssertTrue(clip.waitForExistence(timeout: 10))
        clip.tap()
        let openDetails = app.buttons["inline.openDetails"].firstMatch
        if openDetails.waitForExistence(timeout: 3) {
            openDetails.tap()
        }

        let view = app.buttons["View full screen"].firstMatch
        scrollToHittable(view, in: app)
        view.tap()
        XCTAssertTrue(app.buttons["Fit to screen"].waitForExistence(timeout: 5))
        app.buttons["Fit to screen"].tap()
        app.buttons["Actual size"].tap()
        app.buttons["imageViewer.done"].tap()

        XCTAssertTrue(app.navigationBars["Image details"].waitForExistence(timeout: 10))
        let extract = app.buttons["detail.extractText"].firstMatch
        scrollToHittable(extract, in: app)
        extract.tap()
        let extracted = app.staticTexts[sampleText].firstMatch
        if !extracted.waitForExistence(timeout: 10) {
            app.swipeUp()
        }
        // A cold simulator can still be loading Vision. Require the exact new fixture.
        XCTAssertTrue(extracted.waitForExistence(timeout: 30))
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
    func testPeerFileDownloadsAndSyncCatchesUpAfterBackgrounding() throws {
        let environment = ProcessInfo.processInfo.environment
        try XCTSkipUnless(environment["UNISYNC_QA_PEER_ADDR"] != nil, "The live peer fixture is started by test-simulator.sh.")
        let address = try XCTUnwrap(environment["UNISYNC_QA_PEER_ADDR"])
        let code = try XCTUnwrap(environment["UNISYNC_QA_PEER_PIN"])
        let name = try XCTUnwrap(environment["UNISYNC_QA_FILE_NAME"])
        let outbound = try XCTUnwrap(environment["UNISYNC_QA_OUTBOUND_CLIP"])
        let background = try XCTUnwrap(environment["UNISYNC_QA_BACKGROUND_CLIP"])
        let backgroundPublished = try XCTUnwrap(environment["UNISYNC_QA_BACKGROUND_PUBLISHED"])
        let direct = try XCTUnwrap(environment["UNISYNC_QA_DIRECT_FILE_NAME"])
        let app = launchApp(clipboardText: outbound, skipAnimations: false)
        app.buttons["dock.Transfers"].tap()
        XCTAssertTrue(app.navigationBars["Transfers"].waitForExistence(timeout: 10))
        let transferSettings = app.buttons["transfers.settings"].firstMatch
        XCTAssertTrue(transferSettings.waitForExistence(timeout: 5))
        transferSettings.tap()
        let autoAccept = app.switches["transfers.autoAccept"].firstMatch
        XCTAssertTrue(autoAccept.waitForExistence(timeout: 5))
        setSwitch(autoAccept, to: "0")
        app.navigationBars["Transfer settings"].buttons["Done"].tap()
        app.buttons["dock.Clips"].tap()

        openCircle(in: app)
        let joinCircle = app.buttons["Scan a code or enter a PIN"].firstMatch
        for _ in 0..<3 where !joinCircle.isHittable { app.swipeUp() }
        XCTAssertTrue(joinCircle.isHittable)
        joinCircle.tap()

        let pin = app.textFields["6-digit PIN"].firstMatch
        XCTAssertTrue(pin.waitForExistence(timeout: 10))
        focus(pin)
        pin.typeText(code)
        let addressField = app.descendants(matching: .any)["circle.joinAddress"].firstMatch
        if addressField.waitForExistence(timeout: 5) {
            focus(addressField)
            addressField.typeText(address)
        } else {
            let fallbackField = app.descendants(matching: .any)["Device address"].firstMatch
            focus(fallbackField)
            fallbackField.typeText(address)
        }
        // The keyboard toolbar can cover part of Join even when XCTest reports it as hittable.
        // A simulator with a hardware keyboard may have no software keyboard to dismiss.
        let keyboard = app.keyboards.firstMatch
        if keyboard.exists {
            let keyboardDone = app.buttons["circle.keyboardDone"].firstMatch
            XCTAssertTrue(keyboardDone.waitForExistence(timeout: 5))
            keyboardDone.tap()
            XCTAssertTrue(keyboard.waitForNonExistence(timeout: 10))
        }
        let submit = app.buttons["Join with PIN"].firstMatch
        for _ in 0..<2 where !submit.isHittable { app.swipeUp() }
        XCTAssertTrue(submit.isHittable)
        XCTAssertTrue(submit.isEnabled)
        submit.tap()
        // Joining starts only after the confirmation names the device and the change.
        let confirm = app.buttons["pairing.confirm"].firstMatch
        XCTAssertTrue(confirm.waitForExistence(timeout: 10))
        confirm.tap()
        XCTAssertTrue(confirm.waitForNonExistence(timeout: 30))
        let failure = app.alerts.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "Pairing failed:")).firstMatch
        XCTAssertFalse(failure.exists)

        if !app.buttons["circle.done"].isHittable {
            app.navigationBars["Join a device"].buttons.firstMatch.tap()
        }
        app.buttons["circle.done"].tap()
        XCTAssertTrue(app.navigationBars["Clips"].waitForExistence(timeout: 5))
        let matchingFiles = app.staticTexts.matching(identifier: name)
        let file = matchingFiles.firstMatch
        XCTAssertTrue(file.waitForExistence(timeout: 25))
        XCTAssertEqual(matchingFiles.count, 1)
        let paste = app.buttons["clipboard.paste"]
        waitForEnabled(paste, timeout: 10)
        tapPaste(paste)
        let pasted = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", outbound)).firstMatch
        XCTAssertTrue(pasted.waitForExistence(timeout: 10))
        XCUIDevice.shared.press(.home)
        let isBackgrounded = NSPredicate { _, _ in
            let state = app.state
            return state == .runningBackground || state == .runningBackgroundSuspended
        }
        expectation(for: isBackgrounded, evaluatedWith: app)
        waitForExpectations(timeout: 15)
        // The peer watches the real owner lock and publishes only after suspension handoff.
        let publishedWhileBackgrounded = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            FileManager.default.fileExists(atPath: backgroundPublished)
        }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [publishedWhileBackgrounded], timeout: 45), .completed,
                       "The peer did not publish the clip after iOS released the profile lock.")
        app.activate()
        let caughtUp = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", background)).firstMatch
        XCTAssertTrue(caughtUp.waitForExistence(timeout: 20))
        XCTAssertTrue(pasted.exists)

        app.buttons["dock.Transfers"].tap()
        let accept = app.buttons["Accept"].firstMatch
        scrollToHittable(accept, in: app)
        accept.tap()
        XCTAssertTrue(app.staticTexts[direct].firstMatch.waitForExistence(timeout: 20))
        transferSettings.tap()
        XCTAssertTrue(autoAccept.waitForExistence(timeout: 5))
        XCTAssertEqual(autoAccept.value as? String, "0")
        setSwitch(autoAccept, to: "1")
        app.navigationBars["Transfer settings"].buttons["Done"].tap()

        app.buttons["dock.Settings"].tap()
        let applyCircle = app.buttons["settings.policy.applyCircle"].firstMatch
        scrollToSettingsControl(applyCircle, in: app)
        applyCircle.tap()
        let confirmApply = app.buttons["Apply to all"].firstMatch
        XCTAssertTrue(confirmApply.waitForExistence(timeout: 10))
        confirmApply.tap()
        XCTAssertTrue(app.staticTexts["Applied rule to all paired devices."].firstMatch.waitForExistence(timeout: 10))

        app.buttons["dock.Clips"].tap()
        scrollToHittable(file, in: app)
        file.tap()
        let openDetails = app.buttons["inline.openDetails"].firstMatch
        if openDetails.waitForExistence(timeout: 3) {
            openDetails.tap()
        }
        let fileDetails = app.navigationBars["File details"]
        XCTAssertTrue(fileDetails.waitForExistence(timeout: 5))
        let open = app.buttons["detail.openFile"]
        XCTAssertTrue(open.waitForExistence(timeout: 10))
        XCTAssertTrue(app.buttons["Save to Files"].firstMatch.exists)
        let keepOffline = app.buttons["detail.keepOffline"].firstMatch
        scrollFileDetails(to: keepOffline, in: app)
        keepOffline.tap()
        XCTAssertTrue(keepOffline.waitForNonExistence(timeout: 10), "Keep offline did not complete.")
        let keptOffline = app.staticTexts["detail.keptOfflineBadge"].firstMatch
        scrollFileDetails(to: keptOffline, in: app, towardTop: true)
        scrollFileDetails(to: open, in: app)
        waitForEnabled(open, timeout: 5)
        let done = fileDetails.buttons["Done"]
        XCTAssertTrue(done.isHittable)
        XCTAssertTrue(open.isHittable)
        open.tap()
        // Quick Look can open while the File details Done button stays hittable.
        let quickLook = app.navigationBars["QLPreviewControllerView"].firstMatch
        XCTAssertTrue(quickLook.waitForExistence(timeout: 10))
    }

    @MainActor
    private func scrollFileDetails(
        to element: XCUIElement,
        in app: XCUIApplication,
        towardTop: Bool = false,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        let header = app.navigationBars["File details"]
        let actions = app.descendants(matching: .any)["detail.actions"].firstMatch
        guard header.exists, actions.exists else {
            XCTFail("The file details form is missing its title or action bar.", file: file, line: line)
            return
        }

        let top = header.frame.maxY
        let bottom = actions.frame.minY
        let height = bottom - top
        guard height > 0 else {
            XCTFail("The file details form has no visible area to scroll.", file: file, line: line)
            return
        }

        func isVisible() -> Bool {
            guard element.isHittable else { return false }
            let frame = element.frame
            return !frame.isEmpty && frame.minY >= top && frame.maxY <= bottom
        }

        // SwiftUI removes offscreen rows from the accessibility tree. Drag within the
        // form in short steps so a full-screen swipe cannot skip the target row.
        let origin = app.coordinate(withNormalizedOffset: .zero)
        let appFrame = app.frame
        let upper = origin.withOffset(CGVector(dx: appFrame.width / 2, dy: top - appFrame.minY + height * 0.35))
        let lower = upper.withOffset(CGVector(dx: 0, dy: height * 0.3))
        let start = towardTop ? upper : lower
        let end = towardTop ? lower : upper
        for _ in 0..<8 {
            if isVisible() { return }
            start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .slow, thenHoldForDuration: 0.2)
        }
        XCTAssertTrue(isVisible(), "The file details control \(element.identifier) is outside the visible form.", file: file, line: line)
    }

    @MainActor
    private func selectLibraryFilter(_ title: String, in app: XCUIApplication) {
        XCTAssertTrue(app.descendants(matching: .any)["clipboard.smartViews"].firstMatch.waitForExistence(timeout: 10))
        let pinned = app.buttons["smartView.Pinned"].firstMatch
        if pinned.isSelected != (title == "Pinned") { pinned.tap() }
        expectation(for: NSPredicate(format: "selected == %@", NSNumber(value: title == "Pinned")), evaluatedWith: pinned)
        waitForExpectations(timeout: 5)
        guard title != "Pinned" else { return }
        let chip = app.buttons["smartView.\(title)"].firstMatch
        let more = app.buttons["smartView.more"].firstMatch
        let isInMenu = !chip.exists
        if isInMenu { more.tap() }
        XCTAssertTrue(chip.waitForExistence(timeout: 5))
        expectation(for: NSPredicate(format: "hittable == true"), evaluatedWith: chip)
        waitForExpectations(timeout: 5)
        chip.tap()
        // On a slow machine the menu can still be opening and miss the tap. Left open, it takes the next one.
        // A menu that is only slow to close must not be tapped again.
        if isInMenu {
            if !chip.waitForNonExistence(timeout: 3), !(more.exists && more.value as? String == title), chip.isHittable {
                chip.tap()
            }
            XCTAssertTrue(chip.waitForNonExistence(timeout: 3), "The filter menu is still open.")
        }
        // A closed menu does not prove that the filter changed. A filter under More shows as the value of that button.
        if isInMenu {
            expectation(for: NSPredicate(format: "value == %@", title), evaluatedWith: more)
        } else {
            expectation(for: NSPredicate(format: "selected == true"), evaluatedWith: chip)
        }
        waitForExpectations(timeout: 5)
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
        // A sheet that is still sliding in is not hittable yet. Swiping then would scroll past the element.
        let settled = Date().addingTimeInterval(2)
        while element.exists, !element.isHittable, Date() < settled { usleep(200_000) }
        // The clip details keep their main actions at the bottom, over the rows that scroll.
        let bar = app.descendants(matching: .any)["detail.actions"].firstMatch
        let limit = bar.exists ? bar.frame.minY : .infinity
        for _ in 0..<maxSwipes where !element.isHittable || element.frame.maxY > limit {
            app.swipeUp()
        }
        // A long swipe can leave the element under the title bar, where a tap misses it. Only the clip details
        // need this. In a short sheet the same drag would close it.
        let title = app.navigationBars.allElementsBoundByIndex.map(\.frame.maxY).max() ?? 0
        for _ in 0..<3 where bar.exists && element.exists && element.frame.minY < title {
            let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.45))
            start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: 160)),
                        withVelocity: .slow, thenHoldForDuration: 0.2)
        }
        XCTAssertTrue(element.waitForExistence(timeout: 5), file: file, line: line)
        XCTAssertTrue(element.isHittable, file: file, line: line)
    }

    @MainActor
    private func scrollToSettingsControl(
        _ control: XCUIElement,
        in app: XCUIApplication,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        scrollToHittable(control, in: app, maxSwipes: 8, file: file, line: line)
        // XCTest can hit a sliver of a row while its switch is behind the dock or search bar.
        // Drag inside the list and stop before lifting to avoid flinging past the control.
        let dock = app.buttons["dock.Settings"]
        for _ in 0..<3 where control.frame.maxY >= dock.frame.minY {
            let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.6))
            let end = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.35))
            start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .slow, thenHoldForDuration: 0.2)
        }
        XCTAssertLessThan(control.frame.maxY, dock.frame.minY, file: file, line: line)
        XCTAssertTrue(control.isHittable, file: file, line: line)
    }

    /// A slow runner can drop a tap while the list still settles, so tap again if nothing changed.
    /// The final check still requires the exact value.
    @MainActor
    private func setSwitch(
        _ setting: XCUIElement,
        to expected: String,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        for _ in 0..<3 {
            if setting.value as? String == expected { break }
            tapSwitchControl(setting)
            if hasSwitchValue(setting, expected: expected, timeout: 10) { break }
        }
        waitForSwitchValue(setting, expected: expected, timeout: 5, file: file, line: line)
    }

    /// The first keyboard on a cold simulator can take seconds to load and drop the field's focus.
    @MainActor
    private func focus(_ field: XCUIElement, file: StaticString = #filePath, line: UInt = #line) {
        let focused = NSPredicate(format: "hasKeyboardFocus == true")
        for _ in 0..<3 {
            if focused.evaluate(with: field) { return }
            field.tap()
            let wait = XCTNSPredicateExpectation(predicate: focused, object: field)
            if XCTWaiter().wait(for: [wait], timeout: 15) == .completed { return }
        }
        XCTAssertTrue(focused.evaluate(with: field), "The field never received the keyboard", file: file, line: line)
    }

    /// Picks a menu option and waits for the picker to show it. The menu can still be opening
    /// when its items first appear, so an item that is still on screen is tapped again.
    @MainActor
    private func choose(
        _ option: String,
        from picker: XCUIElement,
        in app: XCUIApplication,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        func isChosen() -> Bool { picker.value as? String == option || picker.label.contains(option) }
        if isChosen() { return }
        picker.tap()
        // The picker's own label is not the option yet, so this can only match the open menu.
        let choice = app.buttons[option].firstMatch
        XCTAssertTrue(choice.waitForExistence(timeout: 15), file: file, line: line)
        for _ in 0..<3 {
            guard choice.exists, !isChosen() else { break }
            XCTAssertTrue(app.frame.contains(choice.frame), file: file, line: line)
            // SwiftUI menu buttons can expose a frame before XCTest exposes a hit point.
            choice.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
            let deadline = Date().addingTimeInterval(10)
            while Date() < deadline, !(picker.exists && isChosen()) {
                RunLoop.current.run(until: Date().addingTimeInterval(0.25))
            }
        }
        XCTAssertTrue(isChosen(), "\(option) was not selected", file: file, line: line)
    }

    @MainActor
    private func tapSwitchControl(_ setting: XCUIElement) {
        let innerSwitch = setting.switches.firstMatch
        if innerSwitch.exists && innerSwitch.isHittable {
            innerSwitch.tap()
        } else {
            setting.coordinate(withNormalizedOffset: CGVector(dx: 0.90, dy: 0.5)).tap()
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
        if !hasSwitchValue(element, expected: expected, timeout: timeout) {
            XCTAssertEqual(element.value as? String, expected, file: file, line: line)
        }
    }

    @MainActor
    private func hasSwitchValue(_ element: XCUIElement, expected: String, timeout: TimeInterval) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if (element.value as? String) == expected { return true }
            RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        }
        return false
    }

    @MainActor
    private func tapPaste(_ paste: XCUIElement) {
        paste.tap()
        let permission = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow Paste"]
        if permission.waitForExistence(timeout: 3) {
            permission.tap()
        }
    }

    @MainActor
    private func waitForEnabled(_ element: XCUIElement, timeout: TimeInterval) {
        let predicate = NSPredicate(format: "isEnabled == true")
        expectation(for: predicate, evaluatedWith: element)
        waitForExpectations(timeout: timeout)
    }

    @MainActor
    private func launchApp(
        clipboardText: String? = nil,
        clipboardImageText: String? = nil,
        skipAnimations: Bool = true
    ) -> XCUIApplication {
        let app = XCUIApplication()
        // Keep automated simulator UI tests off the real LAN mDNS bus, public iroh relays,
        // and host UDP port 14129 unless explicitly opted in for live LAN QA.
        if clipboardText != nil || clipboardImageText != nil || ProcessInfo.processInfo.environment["UNISYNC_QA_ALLOW_LAN"] != "1" {
            useLoopback(in: app)
        }
        app.launchEnvironment["UNISYNC_UI_TEST_CLIPBOARD_TEXT"] = clipboardText
        app.launchEnvironment["UNISYNC_UI_TEST_CLIPBOARD_IMAGE_TEXT"] = clipboardImageText
        if skipAnimations { app.launchEnvironment["UNISYNC_UI_TEST_SKIP_ANIMATIONS"] = "1" }
        Self.launchedApps.append(app)
        app.launch()
        let startLocal = app.buttons["onboarding.local"]
        if startLocal.waitForExistence(timeout: 5) { startLocal.tap() }
        waitForWorkspace(in: app)
        return app
    }
    @MainActor
    private func useLoopback(in app: XCUIApplication) {
        app.launchEnvironment["UNISYNC_LOOPBACK_ONLY"] = "1"
        app.launchEnvironment["UNISYNC_DISABLE_MDNS"] = "1"
        app.launchEnvironment["UNISYNC_DISABLE_IROH"] = "1"
    }

    @MainActor
    private func waitForWorkspace(in app: XCUIApplication) {
        let guide = app.navigationBars["What’s new in UniSync"]
        let clips = app.buttons["dock.Clips"]
        let deadline = Date().addingTimeInterval(15)
        repeat {
            let done = guide.buttons["Done"]
            if guide.exists && done.exists && done.isHittable {
                done.tap()
                expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: guide)
                waitForExpectations(timeout: 5)
            }
            if !guide.exists && clips.exists && clips.isHittable { return }
            RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        } while Date() < deadline
        XCTAssertFalse(guide.exists)
        XCTAssertTrue(clips.isHittable)
    }

}
