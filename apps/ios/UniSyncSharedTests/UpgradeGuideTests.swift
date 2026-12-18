import XCTest

final class UpgradeGuideTests: XCTestCase {
    private let suite = "UpgradeGuideTests.\(UUID().uuidString)"
    private lazy var defaults = UserDefaults(suiteName: suite)!

    override func tearDown() {
        defaults.removePersistentDomain(forName: suite)
        super.tearDown()
    }

    func testFreshInstallDoesNotGetASecondWelcome() {
        XCTAssertNil(UpgradeGuide.take(installed: "0.9.0", onboardingComplete: false, defaults: defaults))
        XCTAssertNil(UpgradeGuide.take(installed: "0.9.0", onboardingComplete: true, defaults: defaults))
    }

    func testInterruptedSheetIsEligibleUntilItAppears() {
        func pending() -> UpgradeGuide? {
            UpgradeGuide.take(installed: "0.9.0", onboardingComplete: true, defaults: defaults, deferUntilPresented: true)
        }
        XCTAssertNotNil(pending())
        let retry = pending()
        XCTAssertNotNil(retry)
        retry?.markPresented(defaults: defaults)
        XCTAssertNil(pending())
    }

    func testLegacyProfileGetsOnlyMobileChangesOnce() {
        let guide = UpgradeGuide.take(installed: "0.9.0", onboardingComplete: true, defaults: defaults)
        XCTAssertEqual(guide?.tips.map(\.id), ["attachment-limit"])
        for version in ["0.9.0", "0.9.1", "0.8.0", "0.9.1"] {
            XCTAssertNil(UpgradeGuide.take(installed: version, onboardingComplete: true, defaults: defaults))
        }
        XCTAssertEqual(defaults.string(forKey: "onboarding.guideVersion"), "0.9.1")
    }

    func testSkippedVersionsStopAtInstalledBuild() {
        let catalog = UpgradeGuide.catalog + [
            .init(id: "second", changedIn: "0.10.0", title: "Second", instruction: "New"),
            .init(id: "later", changedIn: "1.0.0", title: "Later", instruction: "Future")
        ]
        func tips(_ version: String?) -> [String]? {
            UpgradeGuide.take(installed: version, onboardingComplete: true, defaults: defaults, catalog: catalog)?.tips.map(\.id)
        }
        XCTAssertNil(tips("0.8.0"))
        XCTAssertNil(tips(nil))
        XCTAssertNil(tips("dev"))
        XCTAssertEqual(tips("0.10.1"), ["attachment-limit", "second"])
        XCTAssertEqual(tips("0.11.0"), ["mobile-workspace"])
        XCTAssertNil(tips("0.11.0"))
        XCTAssertEqual(tips("1.0.0"), ["later"])
    }
}
