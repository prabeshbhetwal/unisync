import XCTest

/// Starts the app on loopback with animations off, past onboarding and the upgrade guide.
@MainActor
enum UITestApp {
    static func launch(_ test: XCTestCase, clipboardText: String? = nil, arguments: [String] = [],
                       environment: [String: String] = [:]) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchEnvironment["UNISYNC_LOOPBACK_ONLY"] = "1"
        app.launchEnvironment["UNISYNC_DISABLE_MDNS"] = "1"
        app.launchEnvironment["UNISYNC_DISABLE_IROH"] = "1"
        app.launchEnvironment["UNISYNC_UI_TEST_SKIP_ANIMATIONS"] = "1"
        app.launchEnvironment["UNISYNC_UI_TEST_CLIPBOARD_TEXT"] = clipboardText
        app.launchEnvironment.merge(environment) { $1 }
        app.launchArguments += arguments
        test.addTeardownBlock { @MainActor in app.terminate() }
        app.launch()

        let startLocal = app.buttons["onboarding.local"]
        if startLocal.waitForExistence(timeout: 5) { startLocal.tap() }
        let guide = app.navigationBars["What’s new in UniSync"]
        let clips = app.buttons["dock.Clips"]
        let deadline = Date().addingTimeInterval(20)
        while Date() < deadline {
            let done = guide.buttons["Done"]
            if done.exists && done.isHittable { done.tap() }
            if !guide.exists && clips.exists && clips.isHittable { return app }
            RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        }
        XCTFail("The workspace did not become ready.")
        return app
    }
}
