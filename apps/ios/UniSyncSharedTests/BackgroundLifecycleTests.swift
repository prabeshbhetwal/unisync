import Foundation
import XCTest

final class BackgroundLifecycleTests: XCTestCase {
    func testArrivalLedgerKeepsVisibleHistoryWhenNewItemsDisplaceOldEntries() {
        let historical = (0..<50).map { "historical-\($0)" }
        let active = (0..<206).map { "active-\($0)" }
        let current = active + ["new", "new"]

        let update = BackgroundArrivalLedger.update(previous: historical + active, current: current)
        XCTAssertEqual(update.arrivals, ["new"])
        XCTAssertEqual(update.known.count, 256)
        XCTAssertTrue(Set(active).isSubset(of: Set(update.known)))
        XCTAssertEqual(BackgroundArrivalLedger.update(previous: update.known, current: current).arrivals, [])
    }

    func testArrivalLedgerBaselinesFirstReadAndPreservesAllVisibleItems() {
        let active = (0..<300).map(String.init)
        let baseline = BackgroundArrivalLedger.update(previous: nil, current: active)
        XCTAssertEqual(baseline.arrivals, [])
        XCTAssertEqual(baseline.known.count, 300)
        XCTAssertEqual(BackgroundArrivalLedger.update(previous: baseline.known, current: active + ["next"]).arrivals, ["next"])
    }

    func testEngineGateClosesAdmissionAndWaitsForExistingCall() {
        let gate = NativeCallGate()
        XCTAssertFalse(gate.begin())
        gate.open()
        guard gate.begin() else { return XCTFail("An open gate must admit a call") }
        gate.close()
        XCTAssertFalse(gate.begin())

        let waiting = DispatchSemaphore(value: 0)
        let drained = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            waiting.signal()
            gate.waitUntilIdle()
            drained.signal()
        }
        XCTAssertEqual(waiting.wait(timeout: .now() + 1), .success)
        XCTAssertEqual(drained.wait(timeout: .now() + 0.05), .timedOut)
        gate.end()
        XCTAssertEqual(drained.wait(timeout: .now() + 1), .success)
        XCTAssertFalse(gate.begin())
    }
}
