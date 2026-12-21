@preconcurrency import BackgroundTasks
import OSLog
import UIKit

@MainActor final class UniSyncAppDelegate: NSObject, UIApplicationDelegate {
    private static let refreshID = "org.unisync.ios.refresh"
    private static let processingID = "org.unisync.ios.processing"
    private static let log = Logger(subsystem: "org.unisync.ios", category: "background")
    let store = UniSyncStore()

    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        for identifier in [Self.refreshID, Self.processingID] {
            let registered = BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: .main) { [weak self] task in
                MainActor.assumeIsolated {
                    guard let self else { task.setTaskCompleted(success: false); return }
                    self.run(task)
                }
            }
            if !registered { Self.log.error("Could not register background sync task") }
        }
        return true
    }

    func applicationDidEnterBackground(_ application: UIApplication) {
        store.handleDidEnterBackground()
    }

    static func scheduleBackgroundSync() {
        // Keep existing requests so frequent app switches do not keep moving the earliest start.
        Task {
            let pending = await BGTaskScheduler.shared.pendingTaskRequests()
            for identifier in [refreshID, processingID] where !pending.contains(where: { $0.identifier == identifier }) {
                submit(identifier)
            }
        }
    }

    private static func submit(_ identifier: String) {
        let request: BGTaskRequest
        if identifier == processingID {
            let processing = BGProcessingTaskRequest(identifier: identifier)
            processing.requiresNetworkConnectivity = true
            processing.earliestBeginDate = Date().addingTimeInterval(60 * 60)
            request = processing
        } else {
            let refresh = BGAppRefreshTaskRequest(identifier: identifier)
            refresh.earliestBeginDate = Date().addingTimeInterval(15 * 60)
            request = refresh
        }
        do { try BGTaskScheduler.shared.submit(request) }
        catch { log.info("iOS did not schedule a background sync request (code \((error as NSError).code))") }
    }

    private func run(_ task: BGTask) {
        Self.submit(task.identifier)
        let processing = task is BGProcessingTask
        let work = Task { await store.runScheduledSync(processing: processing) }
        task.expirationHandler = { work.cancel() }
        Task {
            let success = await work.value
            task.setTaskCompleted(success: success)
        }
    }
}
