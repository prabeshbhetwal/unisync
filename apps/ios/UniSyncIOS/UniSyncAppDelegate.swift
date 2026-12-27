@preconcurrency import BackgroundTasks
import OSLog
import UIKit

@MainActor final class UniSyncAppDelegate: NSObject, UIApplicationDelegate {
    private nonisolated static let refreshID = "org.unisync.ios.refresh"
    private nonisolated static let processingID = "org.unisync.ios.processing"
    private nonisolated static let log = Logger(subsystem: "org.unisync.ios", category: "background")
    private static var scheduleRequest: Task<Void, Never>?
    private var scheduledTasks: [ObjectIdentifier: BGTask] = [:]
    private var scheduledWork: Task<Void, Never>?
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

    static func scheduleBackgroundSync() {
        // Keep existing requests so frequent app switches do not keep moving the earliest start.
        guard scheduleRequest == nil else { return }
        scheduleRequest = Task {
            defer { scheduleRequest = nil }
            let pending = await BGTaskScheduler.shared.pendingTaskRequests()
            let missing = [refreshID, processingID].filter { identifier in
                !pending.contains(where: { $0.identifier == identifier })
            }
            await Task.detached(priority: .utility) {
                for identifier in missing { submit(identifier) }
            }.value
        }
    }

    private nonisolated static func submit(_ identifier: String) {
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
        let identifier = task.identifier
        Task.detached(priority: .utility) { Self.submit(identifier) }
        let key = ObjectIdentifier(task)
        scheduledTasks[key] = task
        task.expirationHandler = { [weak self] in
            Task { @MainActor [weak self] in self?.expire(key) }
        }
        guard scheduledWork == nil else { return }
        let processing = task is BGProcessingTask
        scheduledWork = Task { [weak self] in
            guard let self else { return }
            let success = await store.runScheduledSync(processing: processing)
            let completed = Array(scheduledTasks.values)
            scheduledTasks.removeAll()
            scheduledWork = nil
            for task in completed { finish(task, success: success) }
        }
    }

    private func expire(_ key: ObjectIdentifier) {
        guard let task = scheduledTasks[key] else { return }
        if scheduledTasks.count == 1 {
            // Keep the last grant until cancellation has stopped the engine and released the profile.
            scheduledWork?.cancel()
        } else {
            scheduledTasks.removeValue(forKey: key)
            finish(task, success: false)
        }
    }

    private func finish(_ task: BGTask, success: Bool) {
        task.expirationHandler = nil
        task.setTaskCompleted(success: success)
    }
}
