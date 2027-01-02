import AppIntents
import SwiftUI

enum WorkspaceTool: String, AppEnum, Sendable {
    case members, inbox, shelf, stack

    static var typeDisplayRepresentation: TypeDisplayRepresentation { "Workspace tool" }
    static var caseDisplayRepresentations: [WorkspaceTool: DisplayRepresentation] {
        [.members: "Team", .inbox: "Team inbox", .shelf: "Quick Shelf", .stack: "Copied Stack"]
    }
}

/// A page in More. Send to team is not a shortcut, so it is not a `WorkspaceTool`.
enum WorkspacePage: Hashable {
    case tool(WorkspaceTool), send

    /// An unsent draft lives in Send to team, so a tool opened from outside goes on top of it.
    static func opening(_ tool: WorkspaceTool, from path: [WorkspacePage]) -> [WorkspacePage] {
        guard let draft = path.firstIndex(of: .send) else { return [.tool(tool)] }
        return path[...draft] + [.tool(tool)]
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
