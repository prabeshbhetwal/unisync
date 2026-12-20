import AppIntents
import SwiftUI

enum WorkspaceTool: String, AppEnum, Sendable {
    case members, inbox, shelf, stack

    static var typeDisplayRepresentation: TypeDisplayRepresentation { "Workspace tool" }
    static var caseDisplayRepresentations: [WorkspaceTool: DisplayRepresentation] {
        [.members: "Teams & members", .inbox: "Team Inbox", .shelf: "Quick Shelf", .stack: "Copied Stack"]
    }
}

/// Keep only the requested destination while the app starts and unlocks its profile.
@MainActor final class WorkspaceShortcuts: ObservableObject {
    static let shared = WorkspaceShortcuts()
    @Published var request: WorkspaceTool?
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
