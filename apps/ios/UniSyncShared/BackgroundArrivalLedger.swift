import Foundation

enum BackgroundArrivalLedger {
    static func update(previous: [String]?, current: [String]) -> (known: [String], arrivals: [String]) {
        var active = Set<String>()
        let live = current.filter { active.insert($0).inserted }
        guard let previous else { return (live, []) }
        let seen = Set(previous)
        let arrivals = live.filter { !seen.contains($0) }
        let history = previous.lazy.filter { !active.contains($0) }.prefix(max(0, 256 - live.count))
        return (live + history, arrivals)
    }
}
