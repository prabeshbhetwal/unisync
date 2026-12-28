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

struct BackgroundTeamHistory: Decodable, Sendable {
    struct Delivery: Decodable, Sendable { let status: String }
    let history: [Delivery]
}

@MainActor enum BackgroundArrivals {
    static let enabledKey = "workspace.backgroundArrivalNotifications"
    private nonisolated static let log = Logger(subsystem: "org.unisync.ios", category: "background-arrivals")

    enum Kind: String, CaseIterable {
        case code, file, team

        var message: String {
            switch self {
            case .code: "A verification code is available."
            case .file: "An incoming file transfer is available."
            case .team: "Your team inbox has something new."
            }
        }
    }

    static func resetBaseline() {
        for kind in Kind.allCases { UserDefaults.standard.removeObject(forKey: ledgerKey(kind)) }
    }

    private static func ledgerKey(_ kind: Kind) -> String {
        "workspace.observedBackgroundArrivals." + kind.rawValue
    }

    // Returns whether a tracked arrival can justify a short extension of the current sync window.
    static func observe(_ ids: [String], kind: Kind, background: Bool) -> Bool {
        let defaults = UserDefaults.standard
        let key = ledgerKey(kind)
        let previous = defaults.stringArray(forKey: key)
        let update = BackgroundArrivalLedger.update(previous: previous, current: ids)
        if previous != update.known { defaults.set(update.known, forKey: key) }
        guard !update.arrivals.isEmpty else { return false }
        guard background, defaults.bool(forKey: enabledKey) else { return true }

        for id in update.arrivals {
            let content = UNMutableNotificationContent()
            content.title = "UniSync"
            content.body = kind.message
            content.sound = .default
            let request = UNNotificationRequest(identifier: "unisync.\(kind.rawValue).\(id)", content: content, trigger: nil)
            UNUserNotificationCenter.current().add(request) { error in
                if error != nil { log.info("iOS could not present an arrival notification") }
            }
        }
        return true
    }
}
