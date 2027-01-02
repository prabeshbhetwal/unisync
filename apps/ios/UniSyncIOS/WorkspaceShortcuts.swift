import AppIntents
import SwiftUI

enum WorkspaceTool: String, AppEnum, Sendable {
    case members, inbox, shelf, stack

    static var typeDisplayRepresentation: TypeDisplayRepresentation { "Workspace tool" }
    static var caseDisplayRepresentations: [WorkspaceTool: DisplayRepresentation] {
        [.members: "Team", .inbox: "Team inbox", .shelf: "Quick Shelf", .stack: "Copied Stack"]
    }
}

/// Keep only the requested destination while the app starts and unlocks its profile.
@MainActor final class WorkspaceShortcuts: ObservableObject {
    static let shared = WorkspaceShortcuts()
    @Published var request: WorkspaceTool?

    /// SwiftUI drops a sheet that opens while an alert is still animating, and then More cannot open again.
    /// Returns nil when a newer request has taken over, so only the latest one opens.
    static func whenScreenSettles(_ tool: WorkspaceTool?,
                                  isChanging: () -> Bool = { screenIsChanging }) async -> WorkspaceTool? {
        while tool != nil, isChanging() {
            do { try await Task.sleep(for: .milliseconds(50)) } catch { return nil }
        }
        return Task.isCancelled ? nil : tool
    }

    private static var screenIsChanging: Bool {
        UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows).contains { window in
            var controller = window.rootViewController?.presentedViewController
            while let shown = controller {
                if shown.isBeingPresented || shown.isBeingDismissed { return true }
                controller = shown.presentedViewController
            }
            return false
        }
    }
}

struct OpenWorkspaceIntent: AppIntent {
    static var title: LocalizedStringResource { "Open UniSync workspace" }
    static var openAppWhenRun: Bool { true }

    @Parameter(title: "Tool") var tool: WorkspaceTool

    @MainActor
    func perform() async throws -> some IntentResult {
        WorkspaceShortcuts.shared.request = tool
        return .result()
    }
}
