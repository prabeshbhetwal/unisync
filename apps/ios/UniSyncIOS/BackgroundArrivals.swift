import Foundation
import OSLog
import UserNotifications

struct BackgroundTeamOffers: Decodable, Sendable {
    struct Offer: Decodable, Sendable {
        let id: String
        let time: Double
    }

    let offers: [Offer]
}

@MainActor enum BackgroundArrivals {
    static let enabledKey = "workspace.backgroundArrivalNotifications"
    private nonisolated static let log = Logger(subsystem: "org.unisync.ios", category: "background-arrivals")

    enum Kind: String {
        case code, file, team

        var message: String {
            switch self {
            case .code: "A verification code is available."
            case .file: "An incoming file transfer is available."
            case .team: "A Team Inbox offer is available."
            }
        }
    }

    static func observe(_ ids: [String], kind: Kind, background: Bool) {
        let defaults = UserDefaults.standard
        guard defaults.bool(forKey: enabledKey) else { return }
        let key = "workspace.observedBackgroundArrivals." + kind.rawValue
        let previous = defaults.stringArray(forKey: key)
        let known = Set(previous ?? [])
        let new = ids.filter { !known.contains($0) }
        guard !new.isEmpty || previous == nil else { return }

        // The first snapshot establishes a baseline so existing offers do not generate alerts at opt-in.
        defaults.set(Array((new + (previous ?? [])).prefix(max(256, ids.count))), forKey: key)
        guard background, previous != nil else { return }
        for id in new {
            let content = UNMutableNotificationContent()
            content.title = "UniSync"
            content.body = kind.message
            content.sound = .default
            let request = UNNotificationRequest(identifier: "unisync.\(kind.rawValue).\(id)", content: content, trigger: nil)
            UNUserNotificationCenter.current().add(request) { error in
                if error != nil { log.info("iOS could not present an arrival notification") }
            }
        }
    }
}
