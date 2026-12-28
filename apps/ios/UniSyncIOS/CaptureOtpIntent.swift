import AppIntents
import Foundation
import UIKit

@available(iOS 16.0, *)
enum OtpChannelAppEnum: String, AppEnum {
    case sms
    case email
    case notification
    case shortcut

    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Where the code came from")

    static let caseDisplayRepresentations: [OtpChannelAppEnum: DisplayRepresentation] = [
        .sms: DisplayRepresentation(title: "SMS", subtitle: "Messages automation", image: .init(systemName: "message.fill")),
        .email: DisplayRepresentation(title: "Email", subtitle: "Mail automation", image: .init(systemName: "envelope.fill")),
        .notification: DisplayRepresentation(title: "Notification", subtitle: "App alert", image: .init(systemName: "bell.badge.fill")),
        .shortcut: DisplayRepresentation(title: "Shortcut", subtitle: "Manual or custom shortcut", image: .init(systemName: "bolt.horizontal.fill")),
    ]

    var modelChannel: OtpChannel {
        switch self {
        case .sms: .sms
        case .email: .email
        case .notification: .notification
        case .shortcut: .shortcut
        }
    }
}

/// Apple Shortcuts `AppIntent` for background OTP capture from Messages / Mail Personal Automations.
///
/// Extracts only the verification code and service metadata locally via `UniSyncIOSBridge.captureOtp`
/// (or safely queues a sanitized handoff in the App Group container if UniSync is suspended) so full
/// SMS/email message bodies are never stored or synced to the Circle.
@available(iOS 16.0, *)
struct CaptureOtpIntent: AppIntent {
    static let title: LocalizedStringResource = "Capture code in UniSync"
    static let description = IntentDescription(
        "Finds a verification code in a message on this device and syncs only the code to your devices."
    )
    static let openAppWhenRun: Bool = false

    @Parameter(
        title: "Message text",
        description: "The incoming SMS, email, or notification text containing a verification code."
    )
    var messageText: String

    @Parameter(
        title: "Sender",
        description: "Optional sender name, phone number, or email address."
    )
    var sender: String?

    @Parameter(
        title: "Channel",
        description: "Where this verification code arrived.",
        default: .sms
    )
    var channel: OtpChannelAppEnum

    init() {}

    init(messageText: String, sender: String? = nil, channel: OtpChannelAppEnum = .sms) {
        self.messageText = messageText
        self.sender = sender
        self.channel = channel
    }

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let defaultDeviceName = await MainActor.run { UIDevice.current.name }
        let outcome = await Task.detached(priority: .userInitiated) {
            OtpCapturePipeline.capture(
                messageText: messageText,
                sender: sender,
                channel: channel.modelChannel,
                defaultDeviceName: defaultDeviceName
            )
        }.value
        return .result(dialog: IntentDialog(stringLiteral: outcome.dialogMessage))
    }
}

@available(iOS 16.0, *)
struct UniSyncShortcutsProvider: AppShortcutsProvider {
    static var shortcutTileColor: ShortcutTileColor { .teal }

    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: OpenWorkspaceIntent(),
            phrases: ["Open \(\.$tool) in \(.applicationName)"],
            shortTitle: "Open workspace",
            systemImageName: "tray.2"
        )
        AppShortcut(
            intent: CaptureOtpIntent(),
            phrases: [
                "Capture code in \(.applicationName)",
                "Capture OTP in \(.applicationName)",
                "Sync verification code with \(.applicationName)",
            ],
            shortTitle: "Capture code",
            systemImageName: "key.fill"
        )
    }
}
