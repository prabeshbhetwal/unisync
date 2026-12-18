import Foundation

struct UpgradeGuide: Identifiable {
    struct Tip: Identifiable {
        let id: String
        let changedIn: String
        let title: String
        let instruction: String
    }

    let id: String
    let tips: [Tip]

    // One entry per iOS feature, dated to its last change in behaviour.
    static let catalog = [
        Tip(
            id: "attachment-limit", changedIn: "0.9.0",
            title: "Choose an automatic download limit",
            instruction: "In Settings → Clipboard & Sync, set a custom size limit or turn it off to download attachments of any size."
        )
    ]

    private static func release(_ value: String) -> [UInt]? {
        let parts = value.split(separator: ".", omittingEmptySubsequences: false)
        let numbers = parts.compactMap { UInt($0) }
        return parts.count == 3 && numbers.count == 3 ? numbers : nil
    }

    static func take(
        installed: String?,
        onboardingComplete: Bool,
        defaults: UserDefaults = .standard,
        catalog: [Tip] = catalog
    ) -> UpgradeGuide? {
        guard let installed, let current = release(installed) else { return nil }
        let key = "onboarding.guideVersion"
        // Completed profiles without a record predate the guide.
        let seen = release(defaults.string(forKey: key) ?? "0.8.0")
        if let seen, !seen.lexicographicallyPrecedes(current) { return nil }
        defaults.set(installed, forKey: key)
        guard onboardingComplete, let seen else { return nil }
        let tips = catalog.filter { tip in
            guard let changed = release(tip.changedIn) else { return false }
            return seen.lexicographicallyPrecedes(changed) && !current.lexicographicallyPrecedes(changed)
        }
        return tips.isEmpty ? nil : UpgradeGuide(id: installed, tips: tips)
    }
}
