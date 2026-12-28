/// What happened to a team send so far. Only a confirmed receipt counts as delivered.
enum TeamSendOutcome {
    static func text(delivered: Int, waiting: Int, failed: Int = 0, leftOut: Int = 0) -> String {
        func devices(_ count: Int) -> String { count == 1 ? "1 device" : "\(count) devices" }
        var parts: [String] = []
        if delivered > 0 { parts.append("Delivered to \(devices(delivered))") }
        if waiting > 0 { parts.append("Waiting for \(devices(waiting))") }
        if failed > 0 { parts.append("Not delivered to \(devices(failed))") }
        if leftOut > 0 { parts.append("\(leftOut) sensitive \(leftOut == 1 ? "clip" : "clips") left out") }
        return parts.isEmpty ? "Check Sent for delivery." : parts.joined(separator: " · ") + "."
    }
}
