import Foundation

/// The question asked before clips leave for a team: how many, and to whom.
enum TeamSendReview {
    static func title(clips: Int, names: [String], team: String) -> String {
        let what = clips == 1 ? "1 clip" : "\(clips) clips"
        guard !names.isEmpty else { return "Send \(what) to \(team)?" }
        // Three names fit on a phone. The count keeps the rest from being missed.
        let shown = names.count <= 3 ? names : Array(names.prefix(2)) + ["\(names.count - 2) more"]
        return "Send \(what) to \(shown.formatted(.list(type: .and))) in \(team)?"
    }
}
