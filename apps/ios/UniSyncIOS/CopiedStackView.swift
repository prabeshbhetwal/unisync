import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Native iOS Copied Stack & sequential paste screen (PRO-81).
///
/// Designed to be hosted inside the root app's navigation container (which supplies outer
/// navigation chrome, title, and back button). Keeps zero stack state in `UserDefaults` or disk,
/// uses ephemeral session-scoped entry IDs via `MobileWorkspace.request("stack.*", ...)`, and
/// resolves live clip payloads from `UniSyncStore` on demand.
struct CopiedStackView: View {
    var initialIDs: [String] = []

    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var scenePhase

    @StateObject private var controller: CopiedStackController
    @State private var confirmingReset = false
    @State private var showingClipPicker = false
    @State private var dropTargetEntryID: String?
    @State private var successHapticCount = 0
    @State private var selectionHapticCount = 0
    @State private var warningHapticCount = 0

    @MainActor
    init(
        initialIDs: [String] = [],
        transport: CopiedStackTransport? = nil
    ) {
        self.initialIDs = initialIDs
        let resolved = transport ?? CopiedStackView.liveTransport
        _controller = StateObject(wrappedValue: CopiedStackController(transport: resolved))
    }

    @MainActor
    private static func liveTransport(
        _ operation: String,
        _ args: [String: Any]
    ) async throws -> [String: Any] {
        try await MobileWorkspace.request(operation, args)
    }

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var state: CopiedStackState { controller.state }
    private var controlsBusy: Bool { controller.controlsBusy }
    private var canUseStack: Bool { store.nativeReady && scenePhase == .active }

    private var availableHistoryClips: [PasteItem] {
        guard canUseStack, !state.locked else { return [] }
        let now = Date()
        var byID: [UUID: PasteItem] = [:]
        for otp in store.activeOtps where !otp.isOtpExpired(at: now) {
            byID[otp.id] = otp
        }
        for item in store.items where !(item.isOtp && item.isOtpExpired(at: now)) {
            if byID[item.id] == nil {
                byID[item.id] = item
            }
        }
        return byID.values.sorted { lhs, rhs in
            if lhs.isOtp != rhs.isOtp { return lhs.isOtp }
            if lhs.pinned != rhs.pinned { return lhs.pinned }
            return lhs.wasCopiedAfter(rhs)
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                if !canUseStack {
                    engineStatusBanner
                } else if state.locked {
                    lockedStateCard
                } else if !controller.hasLoadedOnce && controller.isLoading {
                    loadingStateCard
                } else {
                    if let error = controller.errorMessage {
                        errorBanner(error)
                    }

                    if let notice = controller.notice {
                        noticeBanner(notice)
                    }

                    heroPasteNextCard

                    if let staged = state.lastStaged {
                        activeStagedBanner(staged)
                    }

                    controlsAndModesCard

                    if state.staleCount > 0 {
                        staleItemsBanner
                    }

                    if state.items.isEmpty {
                        emptyQueueSection
                    } else {
                        orderedQueueSection
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 12)
            .padding(.bottom, 28)
        }
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme).ignoresSafeArea())
        .confirmationDialog("Empty this stack?", isPresented: $confirmingReset, titleVisibility: .visible) {
            Button("Empty stack", role: .destructive) { Task { await performClear(resetSession: true) } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("This removes every clip from the stack and can't be undone. Your clipboard history stays.")
        }
        .task(id: canUseStack ? initialIDs : nil) {
            guard canUseStack else { return }
            await controller.bootstrap(initialIDs: initialIDs)
        }
        .onChange(of: canUseStack) { _, active in
            if !active {
                showingClipPicker = false
                dropTargetEntryID = nil
                controller.suspend()
            }
        }
        .onDisappear { controller.suspend() }
        .onChange(of: store.workspaceSummary?.spaceTitle) { old, new in
            guard old != new, canUseStack, controller.hasLoadedOnce else { return }
            showingClipPicker = false
            controller.suspend()
            Task { await controller.refresh() }
        }
        .onChange(of: store.items) { _, _ in
            if canUseStack && controller.hasLoadedOnce {
                Task { await controller.refresh() }
            }
        }
        .onChange(of: store.activeOtps) { _, _ in
            if canUseStack && controller.hasLoadedOnce {
                Task { await controller.refresh() }
            }
        }
        .onChange(of: state.locked) { _, locked in
            if locked {
                showingClipPicker = false
                dropTargetEntryID = nil
            }
        }
        .sheet(isPresented: $showingClipPicker) {
            CopiedStackClipPickerSheet(
                clips: availableHistoryClips,
                controller: controller,
                onAdded: { count in
                    if count > 0 { successHapticCount += 1 }
                }
            )
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
        }
        .sensoryFeedback(.success, trigger: successHapticCount)
        .sensoryFeedback(.selection, trigger: selectionHapticCount)
        .sensoryFeedback(.warning, trigger: warningHapticCount)
    }

    // MARK: - Locked, Loading & Status Banners

    private var lockedStateCard: some View {
        SectionCard {
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 12) {
                    Image(systemName: "lock.shield.fill")
                        .font(.title2.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                        .frame(width: 44, height: 44)
                        .background(
                            UniSyncTokens.color("e2ee.attention.bg", effectiveScheme),
                            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                        )
                        .accessibilityHidden(true)

                    VStack(alignment: .leading, spacing: 3) {
                        Text("Copied Stack locked")
                            .font(.headline)
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        Text(state.lockReason ?? "Queue entries and previews are hidden while locked.")
                            .font(.footnote)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }
                }

                Text("No queued clip content is displayed or retained on screen while the stack is locked.")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))

                HStack(spacing: 10) {
                    Button {
                        Task { await performUnlock() }
                    } label: {
                        Label("Unlock stack", systemImage: "lock.open.fill")
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(
                        UniSyncProminentButtonStyle(
                            accent: appearance.accent,
                            schemeOverride: effectiveScheme,
                            fullWidth: true
                        )
                    )
                    .disabled(controlsBusy)
                    .accessibilityIdentifier("copiedStack.unlock")

                    Button {
                        confirmingReset = true
                    } label: {
                        Label("Clear", systemImage: "trash")
                    }
                    .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                    .disabled(controlsBusy)
                    .accessibilityIdentifier("copiedStack.clearWhileLocked")
                }
            }
        }
        .accessibilityIdentifier("copiedStack.lockedCard")
    }

    private var loadingStateCard: some View {
        SectionCard {
            HStack(spacing: 12) {
                ProgressView()
                    .tint(appearance.accent.fg(for: effectiveScheme))
                VStack(alignment: .leading, spacing: 2) {
                    Text("Loading Copied Stack…")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    Text("Getting the clips you queued.")
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }
            }
            .padding(.vertical, 6)
        }
        .accessibilityIdentifier("copiedStack.loadingCard")
    }

    private var engineStatusBanner: some View {
        SectionCard {
            HStack(spacing: 10) {
                if store.nativeState == .starting {
                    ProgressView()
                        .controlSize(.small)
                } else {
                    Image(systemName: "bolt.slash.circle.fill")
                        .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                        .accessibilityHidden(true)
                }
                Text(
                    store.nativeState == .starting
                        ? "Starting encrypted clipboard engine…"
                        : "UniSync is still starting. Try again in a moment."
                )
                .font(.footnote)
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                Spacer(minLength: 4)
                Button("Retry") {
                    Task { await controller.refresh() }
                }
                .font(.footnote.weight(.semibold))
                .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                .frame(minHeight: 44)
                .disabled(controlsBusy)
            }
        }
    }

    private func errorBanner(_ message: String) -> some View {
        HStack(spacing: 10) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                .accessibilityHidden(true)
            Text(message)
                .font(.footnote)
                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                .frame(maxWidth: .infinity, alignment: .leading)
            Button("Retry") {
                Task { await controller.refresh() }
            }
            .font(.caption.weight(.semibold))
            .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
            .frame(minHeight: 44)
            Button {
                controller.clearError()
            } label: {
                Image(systemName: "xmark")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    .frame(minWidth: 44, minHeight: 44)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss error")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .background(
            UniSyncTokens.color("surface.raised", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(UniSyncTokens.color("status.danger.solid", effectiveScheme).opacity(0.45), lineWidth: 1)
        )
        .accessibilityIdentifier("copiedStack.errorBanner")
    }

    private func noticeBanner(_ text: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "checkmark.circle.fill")
                .font(.footnote.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                .accessibilityHidden(true)
            Text(text)
                .font(.footnote.weight(.medium))
                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                .frame(maxWidth: .infinity, alignment: .leading)
            Button {
                controller.clearNotice()
            } label: {
                Image(systemName: "xmark")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    .frame(minWidth: 44, minHeight: 44)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss status")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(
            UniSyncTokens.color("e2ee.online.bg", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .stroke(UniSyncTokens.color("e2ee.online.border", effectiveScheme), lineWidth: 1)
        )
    }

    private var staleItemsBanner: some View {
        HStack(spacing: 10) {
            Image(systemName: "exclamationmark.circle.fill")
                .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                .accessibilityHidden(true)
            Text(
                "\(state.staleCount) queued \(state.staleCount == 1 ? "clip is" : "clips are") no longer available in history."
            )
            .font(.footnote)
            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
            .frame(maxWidth: .infinity, alignment: .leading)
            Button("Prune") {
                Task { await performPrune() }
            }
            .font(.footnote.weight(.semibold))
            .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
            .frame(minWidth: 44, minHeight: 44)
            .disabled(controlsBusy)
            .accessibilityIdentifier("copiedStack.pruneStale")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .background(
            UniSyncTokens.color("e2ee.attention.bg", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(UniSyncTokens.color("e2ee.attention.border", effectiveScheme), lineWidth: 1)
        )
    }

    // MARK: - Hero Copy Next / Paste Next Card

    private var heroPasteNextCard: some View {
        SectionCard {
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 6) {
                    Circle()
                        .fill(
                            state.armed
                                ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                                : UniSyncTokens.color("text.disabled", effectiveScheme)
                        )
                        .frame(width: 8, height: 8)
                        .accessibilityHidden(true)

                    UniSyncPill(
                        text: state.mode.title,
                        symbol: state.mode == .fifo ? "arrow.down.to.line" : "arrow.up.to.line",
                        variant: .accent
                    )

                    UniSyncPill(
                        text: state.keepItems ? "Keeps clips" : "Removes after copy",
                        symbol: state.keepItems ? "repeat" : "tray.and.arrow.up",
                        variant: state.keepItems ? .status("syncing") : .neutral
                    )

                    if state.workSafe {
                        UniSyncPill(
                            text: "Work Safe",
                            symbol: "briefcase.fill",
                            variant: .status("attention")
                        )
                    }

                    Spacer(minLength: 4)

                    Text(progressSummaryText)
                        .font(.caption.weight(.semibold).monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }

                if state.stagedCount > 0 || (state.keepItems && state.count > 0) {
                    ProgressView(value: state.progressFraction)
                        .tint(appearance.accent.solid(for: effectiveScheme))
                        .accessibilityLabel("Clips copied so far")
                }

                if let next = state.nextItem {
                    nextUpPreviewBox(next)
                } else {
                    HStack(spacing: 10) {
                        Image(systemName: "square.stack.3d.up")
                            .font(.title3)
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("No clip queued next")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            Text("Add clips from your clipboard history to step through them in sequence.")
                                .font(.caption)
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        }
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        UniSyncTokens.color("surface.recess", effectiveScheme),
                        in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                    )
                }

                Button {
                    controller.startCopy(in: store) { await performPasteNext(plainTextOnly: false) }
                } label: {
                    HStack(spacing: 8) {
                        if controller.isMutating {
                            ProgressView()
                                .controlSize(.small)
                                .tint(appearance.accent.onSolid(for: effectiveScheme))
                        } else {
                            Image(systemName: "doc.on.clipboard.fill")
                                .accessibilityHidden(true)
                        }
                        Text(copyNextButtonTitle)
                    }
                    .frame(maxWidth: .infinity)
                }
                .buttonStyle(
                    UniSyncProminentButtonStyle(
                        accent: appearance.accent,
                        schemeOverride: effectiveScheme,
                        fullWidth: true
                    )
                )
                .disabled(!state.armed || state.nextItem == nil || controlsBusy)
                .accessibilityIdentifier("copiedStack.copyNext")
                .accessibilityHint("Advances the stack and copies the next clip to the iOS clipboard.")

                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        if let next = state.nextItem, next.isTextLike && !next.isOtp {
                            compactActionButton(
                                title: "Plain text",
                                symbol: "text.alignleft",
                                disabled: !state.armed || controlsBusy,
                                identifier: "copiedStack.copyNextPlain"
                            ) {
                                controller.startCopy(in: store) { await performPasteNext(plainTextOnly: true) }
                            }
                        }

                        if state.canUndo {
                            compactActionButton(
                                title: state.formattedUndoAction,
                                symbol: "arrow.uturn.backward",
                                disabled: controlsBusy,
                                identifier: "copiedStack.undo"
                            ) {
                                Task { await performUndo() }
                            }
                        }

                        if state.canRedo {
                            compactActionButton(
                                title: "Redo",
                                symbol: "arrow.uturn.forward",
                                disabled: controlsBusy,
                                identifier: "copiedStack.redo"
                            ) {
                                Task { await performRedo() }
                            }
                        }

                        if state.count > 1 {
                            Menu {
                                TitledSection("Copy and remove joined text") {
                                    ForEach(CopiedStackJoinSeparator.allCases) { sep in
                                        Button("Join with \(sep.title)") {
                                            controller.startCopy(in: store) { await performJoinAll(separator: sep.rawValue, clear: true) }
                                        }
                                    }
                                }
                                TitledSection("Copy text and keep queue") {
                                    ForEach(CopiedStackJoinSeparator.allCases) { sep in
                                        Button("Join with \(sep.title) (Keep)") {
                                            controller.startCopy(in: store) { await performJoinAll(separator: sep.rawValue, clear: false) }
                                        }
                                    }
                                }
                            } label: {
                                compactActionLabel(title: "Join text", symbol: "text.append")
                            }
                            .disabled(controlsBusy)
                            .accessibilityIdentifier("copiedStack.joinAll")
                        }
                    }
                }
            }
        }
    }

    private var progressSummaryText: String {
        if state.keepItems && state.count > 0 {
            let current = min(max(state.cursorIndex, 0), state.count - 1) + 1
            return "Slot \(current)/\(state.count) · \(state.stagedCount) copied"
        }
        if state.stagedCount > 0 {
            return "\(state.stagedCount) staged · \(state.count) left"
        }
        return "\(state.count) queued"
    }

    private var copyNextButtonTitle: String {
        if state.count > 0 && !state.armed { return "Stack paused" }
        guard let next = state.nextItem else { return "Copy next" }
        if state.keepItems {
            return "Copy next (\(next.position)/\(max(state.count, 1)))"
        }
        return state.count == 1 ? "Copy final clip" : "Copy next (\(state.count) left)"
    }

    private func nextUpPreviewBox(_ item: CopiedStackItem) -> some View {
        let liveClip = resolveLiveClip(for: item)
        return HStack(spacing: 12) {
            opticalAnchor(for: item, liveClip: liveClip)

            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text("NEXT UP")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                    Text("·")
                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    Text(item.displayTypeTitle)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }

                Text(displayTitle(for: item, liveClip: liveClip))
                    .font(
                        item.isCodeSnippet || item.primaryType == "Color" || item.isOtp
                            ? .system(.subheadline, design: .monospaced).weight(.semibold)
                            : .subheadline.weight(.semibold)
                    )
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    .lineLimit(2)

                Text(displaySubtitle(for: item, liveClip: liveClip))
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            if let liveClip, liveClip.isOtp {
                Button {
                    store.toggleRevealOtp(liveClip)
                } label: {
                    Image(systemName: store.isOtpMasked(liveClip) ? "eye" : "eye.slash")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(store.isOtpMasked(liveClip) ? "Show code" : "Hide code")
            }
        }
        .padding(12)
        .background(
            UniSyncTokens.color("surface.recess", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .stroke(appearance.accent.color("border", for: effectiveScheme), lineWidth: 1)
        )
        .accessibilityIdentifier("copiedStack.nextPreview")
    }

    // MARK: - Active Staged Clip Banner

    private func activeStagedBanner(_ staged: CopiedStackItem) -> some View {
        let liveClip = resolveLiveClip(for: staged)
        let canRecopy = staged.available && !staged.stale && !staged.workSafeHidden && !staged.isExpired
        return HStack(spacing: 10) {
            Image(systemName: canRecopy ? "checkmark.circle.fill" : "clock.arrow.circlepath")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(
                    canRecopy
                        ? UniSyncTokens.color("status.success.fg", effectiveScheme)
                        : UniSyncTokens.color("text.tertiary", effectiveScheme)
                )
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 2) {
                Text(canRecopy ? "On the clipboard · Switch app and paste" : "Last clip · No longer available")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(
                        canRecopy
                            ? UniSyncTokens.color("status.success.fg", effectiveScheme)
                            : UniSyncTokens.color("text.tertiary", effectiveScheme)
                    )
                Text(displayTitle(for: staged, liveClip: liveClip))
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            if canRecopy {
                Button("Re-Copy") {
                    controller.startCopy(in: store) { await performPasteNext(plainTextOnly: false, entryID: staged.entryId) }
                }
                .font(.caption.weight(.semibold))
                .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                .frame(minWidth: 44, minHeight: 44)
                .disabled(controlsBusy)
                .accessibilityIdentifier("copiedStack.recopyStaged")
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(
            UniSyncTokens.color("surface.raised", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(
                    canRecopy
                        ? UniSyncTokens.color("e2ee.online.border", effectiveScheme)
                        : UniSyncTokens.color("border.subtle", effectiveScheme),
                    lineWidth: 1
                )
        )
        .accessibilityIdentifier("copiedStack.stagedBanner")
    }

    // MARK: - Modes & Queue Controls Card

    private var controlsAndModesCard: some View {
        SectionCard {
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    Text("Queue mode")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    Spacer()
                    Text(state.mode.subtitle)
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                }

                Picker(
                    "Queue order",
                    selection: Binding(
                        get: { state.mode },
                        set: { nextMode in
                            guard nextMode != state.mode else { return }
                            Task { await performSetMode(mode: nextMode) }
                        }
                    )
                ) {
                    ForEach(CopiedStackMode.allCases) { mode in
                        Text(mode.title).tag(mode)
                    }
                }
                .pickerStyle(.segmented)
                .disabled(controlsBusy)
                .accessibilityIdentifier("copiedStack.modePicker")

                Divider()
                    .overlay(UniSyncTokens.color("border.subtle", effectiveScheme))

                Toggle(
                    isOn: Binding(
                        get: { state.keepItems },
                        set: { keep in
                            guard keep != state.keepItems else { return }
                            Task { await performSetMode(keepItems: keep) }
                        }
                    )
                ) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Keep clips and repeat")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        Text("Clips stay in the stack after Copy next, and it starts again at the end.")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }
                }
                .tint(appearance.accent.solid(for: effectiveScheme))
                .disabled(controlsBusy)
                .accessibilityIdentifier("copiedStack.keepItemsToggle")

                Toggle(
                    isOn: Binding(
                        get: { state.armed },
                        set: { armed in
                            guard armed != state.armed else { return }
                            Task { await performSetMode(armed: armed) }
                        }
                    )
                ) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Keep copying in order")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        Text("Remembers your place in the stack. Come back and tap Copy next for each clip.")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }
                }
                .tint(appearance.accent.solid(for: effectiveScheme))
                .disabled(controlsBusy)
                .accessibilityIdentifier("copiedStack.armedToggle")

                Divider()
                    .overlay(UniSyncTokens.color("border.subtle", effectiveScheme))

                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        Button {
                            selectionHapticCount += 1
                            showingClipPicker = true
                        } label: {
                            HStack(spacing: 5) {
                                Image(systemName: "plus.circle.fill")
                                    .font(.caption.weight(.semibold))
                                    .accessibilityHidden(true)
                                Text("Add clips")
                                    .font(.caption.weight(.semibold))
                            }
                            .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                            .padding(.horizontal, 12)
                            .frame(minHeight: 38)
                            .background(
                                appearance.accent.color("subtle", for: effectiveScheme),
                                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    .stroke(appearance.accent.color("border", for: effectiveScheme), lineWidth: 1)
                            )
                            .frame(minHeight: 44)
                        }
                        .buttonStyle(.plain)
                        .disabled(controlsBusy)
                        .accessibilityIdentifier("copiedStack.addClips")

                        compactActionButton(
                            title: "Reverse",
                            symbol: "arrow.up.arrow.down",
                            disabled: state.count < 2 || controlsBusy,
                            identifier: "copiedStack.reverse"
                        ) {
                            Task { await performReverse() }
                        }

                        Menu {
                            Button("Lock stack", systemImage: "lock.fill") {
                                Task { await performLock(clear: false) }
                            }
                            Button("Lock and clear queue", systemImage: "lock.slash.fill", role: .destructive) {
                                Task { await performLock(clear: true) }
                            }
                        } label: {
                            compactActionLabel(title: "Lock", symbol: "lock.fill")
                        }
                        .disabled(controlsBusy)
                        .accessibilityIdentifier("copiedStack.lockMenu")

                        Menu {
                            Button("Clear queue (undoable)", systemImage: "trash", role: .destructive) {
                                Task { await performClear(resetSession: false) }
                            }
                            Button("Empty stack and undo history", systemImage: "arrow.counterclockwise", role: .destructive) {
                                confirmingReset = true
                            }
                        } label: {
                            compactActionLabel(title: "Clear", symbol: "trash")
                        }
                        .disabled((state.count == 0 && !state.canUndo && !state.canRedo) || controlsBusy)
                        .accessibilityIdentifier("copiedStack.clearMenu")
                    }
                }
            }
        }
    }

    // MARK: - Ordered Queue Section

    private var orderedQueueSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Queue order · \(state.count)")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                Spacer()
                Text("Drag or use arrows to reorder")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
            }
            .padding(.horizontal, 4)

            LazyVStack(spacing: 8) {
                ForEach(Array(state.items.enumerated()), id: \.element.entryId) { index, item in
                    queueItemRow(item: item, index: index, total: state.items.count)
                        .draggable(item.entryId) {
                            HStack(spacing: 8) {
                                Text(item.isNext ? "NEXT" : "#\(item.position)")
                                    .font(.caption.weight(.semibold).monospacedDigit())
                                    .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                                Text(item.displayTypeTitle)
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            }
                            .padding(.horizontal, 12)
                            .padding(.vertical, 8)
                            .background(
                                UniSyncTokens.color("surface.floating", effectiveScheme),
                                in: Capsule()
                            )
                        }
                        .dropDestination(for: String.self) { droppedEntryIDs, _ in
                            defer {
                                dropTargetEntryID = nil
                            }
                            guard !state.locked,
                                  !controlsBusy,
                                  let sourceEntryID = droppedEntryIDs.first,
                                  sourceEntryID != item.entryId,
                                  state.items.contains(where: { $0.entryId == sourceEntryID }) else {
                                return false
                            }
                            Task { await performReorder(entryID: sourceEntryID, toIndex: index) }
                            return true
                        } isTargeted: { targeted in
                            withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
                                dropTargetEntryID = targeted ? item.entryId : (dropTargetEntryID == item.entryId ? nil : dropTargetEntryID)
                            }
                        }
                }
            }
        }
    }

    private func queueItemRow(item: CopiedStackItem, index: Int, total: Int) -> some View {
        let liveClip = resolveLiveClip(for: item)
        let isDropTarget = dropTargetEntryID == item.entryId
        let canMoveUp = index > 0 && !controlsBusy
        let canMoveDown = index < total - 1 && !controlsBusy

        return HStack(spacing: 10) {
            VStack(spacing: 2) {
                Text(item.isNext ? "NEXT" : "#\(item.position)")
                    .font(.system(.caption, design: .monospaced).weight(.semibold))
                    .monospacedDigit()
                    .foregroundStyle(
                        item.isNext
                            ? appearance.accent.onSolid(for: effectiveScheme)
                            : UniSyncTokens.color("text.secondary", effectiveScheme)
                    )
                    .padding(.horizontal, 6)
                    .padding(.vertical, 3)
                    .background(
                        item.isNext
                            ? appearance.accent.solid(for: effectiveScheme)
                            : UniSyncTokens.color("surface.overlay", effectiveScheme),
                        in: Capsule()
                    )
            }
            .frame(minWidth: 42)

            opticalAnchor(for: item, liveClip: liveClip)

            VStack(alignment: .leading, spacing: 2) {
                Text(displayTitle(for: item, liveClip: liveClip))
                    .font(
                        item.isCodeSnippet || item.primaryType == "Color" || item.isOtp
                            ? .system(.subheadline, design: .monospaced).weight(.medium)
                            : .subheadline.weight(.medium)
                    )
                    .foregroundStyle(
                        item.stale || item.workSafeHidden || item.isExpired
                            ? UniSyncTokens.color("text.tertiary", effectiveScheme)
                            : UniSyncTokens.color("text.primary", effectiveScheme)
                    )
                    .lineLimit(2)

                Text(displaySubtitle(for: item, liveClip: liveClip))
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            HStack(spacing: 0) {
                Button {
                    Task { await performReorder(entryID: item.entryId, direction: .up) }
                } label: {
                    Image(systemName: "chevron.up")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(
                            canMoveUp
                                ? UniSyncTokens.color("text.secondary", effectiveScheme)
                                : UniSyncTokens.color("text.disabled", effectiveScheme)
                        )
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(!canMoveUp)
                .accessibilityLabel("Move up")

                Button {
                    Task { await performReorder(entryID: item.entryId, direction: .down) }
                } label: {
                    Image(systemName: "chevron.down")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(
                            canMoveDown
                                ? UniSyncTokens.color("text.secondary", effectiveScheme)
                                : UniSyncTokens.color("text.disabled", effectiveScheme)
                        )
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(!canMoveDown)
                .accessibilityLabel("Move down")

                Menu {
                    if !item.isNext {
                        Button("Make next (move to top)", systemImage: "arrow.up.to.line") {
                            Task { await performReorder(entryID: item.entryId, direction: .next) }
                        }
                    }
                    if index < total - 1 {
                        Button("Move to bottom", systemImage: "arrow.down.to.line") {
                            Task { await performReorder(entryID: item.entryId, direction: .bottom) }
                        }
                    }
                    if !item.stale && !item.workSafeHidden && !item.isExpired {
                        Button("Copy clip now", systemImage: "doc.on.doc") {
                            controller.startCopy(in: store) { await performPasteNext(plainTextOnly: false, entryID: item.entryId) }
                        }
                    }
                    Divider()
                    Button("Remove from stack", systemImage: "minus.circle", role: .destructive) {
                        Task { await performRemove(entryID: item.entryId) }
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                        .font(.subheadline)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .disabled(controlsBusy)
                .accessibilityLabel("More actions for position \(item.position)")
            }
        }
        .padding(.leading, 10)
        .padding(.trailing, 6)
        .padding(.vertical, 8)
        .background(
            item.isNext
                ? appearance.accent.color("subtleOnCanvas", for: effectiveScheme)
                : UniSyncTokens.color("surface.raised", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(
                    isDropTarget
                        ? appearance.accent.solid(for: effectiveScheme)
                        : (item.isNext
                            ? appearance.accent.color("border", for: effectiveScheme)
                            : UniSyncTokens.color("border.subtle", effectiveScheme)),
                    lineWidth: isDropTarget ? 2 : 1
                )
        )
        .accessibilityIdentifier("copiedStack.row.\(item.position)")
    }

    // MARK: - Empty Queue & Quick Recent Picker

    private var emptyQueueSection: some View {
        VStack(alignment: .leading, spacing: 14) {
            SectionCard {
                VStack(spacing: 12) {
                    Image(systemName: "square.stack.3d.up")
                        .font(.largeTitle)
                        .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                        .accessibilityHidden(true)

                    Text("Your Copied Stack is empty")
                        .font(.headline)
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))

                    Text("Queue clips from your clipboard history, then tap Copy next to step through them in order without hunting through your feed.")
                        .font(.footnote)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        .multilineTextAlignment(.center)

                    HStack(spacing: 10) {
                        Button {
                            selectionHapticCount += 1
                            showingClipPicker = true
                        } label: {
                            Label("Add from history", systemImage: "plus.circle.fill")
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(
                            UniSyncProminentButtonStyle(
                                accent: appearance.accent,
                                schemeOverride: effectiveScheme,
                                fullWidth: true
                            )
                        )
                        .disabled(controlsBusy)
                        .accessibilityIdentifier("copiedStack.emptyAddButton")

                        if state.canUndo {
                            Button {
                                Task { await performUndo() }
                            } label: {
                                Label("Undo", systemImage: "arrow.uturn.backward")
                            }
                            .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                            .disabled(controlsBusy)
                        }
                    }
                }
                .padding(.vertical, 6)
            }

            let recentClips = Array(availableHistoryClips.prefix(5))
            if !recentClips.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("Add from recent clips")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        Spacer()
                        Button("See all") {
                            selectionHapticCount += 1
                            showingClipPicker = true
                        }
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                    }
                    .padding(.horizontal, 4)

                    VStack(spacing: 8) {
                        ForEach(recentClips) { clip in
                            quickAddClipRow(clip)
                        }
                    }
                }
            }
        }
    }

    private func quickAddClipRow(_ clip: PasteItem) -> some View {
        HStack(spacing: 10) {
            liveClipAnchor(clip)

            VStack(alignment: .leading, spacing: 2) {
                Text(liveClipDisplayTitle(clip))
                    .font(clip.type == .code || clip.type == .color || clip.isOtp
                          ? .system(.subheadline, design: .monospaced).weight(.medium)
                          : .subheadline.weight(.medium))
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    .lineLimit(1)

                Text("\(clip.sourceDevice) · \(clip.type.title)")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Button {
                Task { await performEnqueue(clipID: clip.id.uuidString.lowercased(), toggle: false) }
            } label: {
                Label("Add", systemImage: "plus")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                    .padding(.horizontal, 10)
                    .frame(minHeight: 34)
                    .background(
                        appearance.accent.color("subtle", for: effectiveScheme),
                        in: Capsule()
                    )
                    .overlay(
                        Capsule().stroke(appearance.accent.color("border", for: effectiveScheme), lineWidth: 1)
                    )
                    .frame(minHeight: 44)
            }
            .buttonStyle(.plain)
            .disabled(controlsBusy)
            .accessibilityLabel("Add \(liveClipDisplayTitle(clip)) to Copied Stack")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(
            UniSyncTokens.color("surface.raised", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
        )
    }

    // MARK: - Optical Anchors & Live Resolution

    private func resolveLiveClip(for item: CopiedStackItem) -> PasteItem? {
        CopiedStackCodec.resolveLiveClip(for: item, in: store.items, activeOtps: store.activeOtps)
    }

    @ViewBuilder
    private func opticalAnchor(for item: CopiedStackItem, liveClip: PasteItem?) -> some View {
        if item.stale || item.workSafeHidden || item.isExpired {
            Image(systemName: item.symbolName)
                .font(.caption.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                .frame(width: 30, height: 30)
                .background(
                    UniSyncTokens.color("e2ee.attention.bg", effectiveScheme),
                    in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                )
                .accessibilityHidden(true)
        } else if let liveClip {
            liveClipAnchor(liveClip)
        } else if item.primaryType == "Color", let parsed = ParsedColor(item.previewText) {
            Circle()
                .fill(parsed.color)
                .frame(width: 28, height: 28)
                .overlay(Circle().stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1))
                .accessibilityHidden(true)
        } else {
            Image(systemName: item.symbolName)
                .font(.caption.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color(item.contentTypeColorToken, effectiveScheme))
                .frame(width: 30, height: 30)
                .background(
                    UniSyncTokens.color("surface.overlay", effectiveScheme),
                    in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                )
                .accessibilityHidden(true)
        }
    }

    @ViewBuilder
    private func liveClipAnchor(_ clip: PasteItem) -> some View {
        if clip.isOtp {
            Image(systemName: "key.fill")
                .font(.caption.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color("contentType.otp", effectiveScheme))
                .frame(width: 30, height: 30)
                .background(
                    UniSyncTokens.color("e2ee.attention.bg", effectiveScheme),
                    in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                )
                .accessibilityHidden(true)
        } else if clip.type == .color, let parsed = ParsedColor(clip.text) {
            Circle()
                .fill(parsed.color)
                .frame(width: 28, height: 28)
                .overlay(Circle().stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1))
                .accessibilityHidden(true)
        } else {
            #if canImport(UIKit)
            if clip.type == .image, let data = clip.data, let image = UIImage(data: data) {
                Image(uiImage: image)
                    .resizable()
                    .scaledToFill()
                    .frame(width: 30, height: 30)
                    .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                    )
                    .accessibilityHidden(true)
            } else {
                standardTypeGlyph(symbol: clip.type.symbol, token: "contentType.\(clip.type.token)")
            }
            #else
            standardTypeGlyph(symbol: clip.type.symbol, token: "contentType.\(clip.type.token)")
            #endif
        }
    }

    private func standardTypeGlyph(symbol: String, token: String) -> some View {
        Image(systemName: symbol)
            .font(.caption.weight(.semibold))
            .foregroundStyle(UniSyncTokens.color(token, effectiveScheme))
            .frame(width: 30, height: 30)
            .background(
                UniSyncTokens.color("surface.overlay", effectiveScheme),
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
            )
            .accessibilityHidden(true)
    }

    private func displayTitle(for item: CopiedStackItem, liveClip: PasteItem?) -> String {
        if item.workSafeHidden { return "Hidden in this space" }
        if item.stale { return "Clip no longer available" }
        if item.isExpired || (item.isOtp && item.expiresAtMs.map { Double($0) <= Date().timeIntervalSince1970 * 1000 } == true) {
            return "Expired verification code"
        }
        if let liveClip {
            return liveClipDisplayTitle(liveClip)
        }
        return item.fallbackTitle
    }

    private func liveClipDisplayTitle(_ clip: PasteItem) -> String {
        if let otp = clip.otpInfo {
            let code = store.isOtpMasked(clip) ? otp.maskedDisplayCode : otp.formattedDisplayCode
            return "\(code) · \(otp.displayServiceName)"
        }
        if clip.type == .file { return clip.fileName ?? clip.text }
        if clip.type == .image {
            let trimmed = clip.text.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? (clip.fileName ?? "Image") : trimmed
        }
        if clip.type == .color, let parsed = ParsedColor(clip.text) {
            return parsed.hex
        }
        let cleaned = clip.text.replacingOccurrences(of: "\n", with: " ↵ ").trimmingCharacters(in: .whitespacesAndNewlines)
        return cleaned.isEmpty ? clip.type.title : cleaned
    }

    private func displaySubtitle(for item: CopiedStackItem, liveClip: PasteItem?) -> String {
        if item.workSafeHidden { return "Switch Spaces to use this clip" }
        if item.stale { return "Deleted or pruned from history" }
        if item.isExpired { return "Expired code · Skipped on Copy next" }

        var parts: [String] = []
        let device = item.originDeviceName.isEmpty ? (liveClip?.sourceDevice ?? "This device") : item.originDeviceName
        parts.append(device)
        if let app = item.sourceAppName ?? liveClip?.sourceApp, !app.isEmpty {
            parts.append(app)
        }
        if item.primaryType == "File" || item.primaryType == "Image", item.totalSizeBytes > 0 {
            parts.append(ByteCountFormatter.string(fromByteCount: item.totalSizeBytes, countStyle: .file))
        } else {
            parts.append(item.displayTypeTitle)
        }
        return parts.joined(separator: " · ")
    }

    // MARK: - Compact Button Helpers

    private func compactActionButton(
        title: String,
        symbol: String,
        disabled: Bool,
        identifier: String,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            compactActionLabel(title: title, symbol: symbol)
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .opacity(disabled ? 0.5 : 1.0)
        .accessibilityIdentifier(identifier)
    }

    private func compactActionLabel(title: String, symbol: String) -> some View {
        HStack(spacing: 5) {
            Image(systemName: symbol)
                .font(.caption.weight(.semibold))
                .accessibilityHidden(true)
            Text(title)
                .font(.caption.weight(.semibold))
                .lineLimit(1)
        }
        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
        .padding(.horizontal, 12)
        .frame(minHeight: 38)
        .background(
            UniSyncTokens.color("surface.overlay", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1)
        )
        .frame(minHeight: 44)
    }

    // MARK: - Controller & Clipboard Actions

    private func performPasteNext(plainTextOnly: Bool, entryID: String? = nil) async {
        let response = await controller.pasteNext(plainTextOnly: plainTextOnly, entryID: entryID) { record, validate in
            #if canImport(UIKit)
            let item = try CopiedStackCodec.decode(NativeRecord.self, from: record).item
            var previousChange: Int?
            if let otp = item.otpInfo {
                try await validate()
                try requireClipboardAccess(ids: [item.id])
                guard !otp.normalizedCode.isEmpty, !item.isOtpExpired(at: Date()) else {
                    throw CopiedStackError.transport("This verification code has expired.")
                }
                previousChange = store.copyBoard.changeCount
                store.writePreparedText(
                    otp.normalizedCode, expirationDate: item.clipboardExpiration(fullText: nil), toastMessage: nil
                )
            } else {
                try await store.writeClipboard(item, plainText: plainTextOnly, beforeWrite: {
                    try await validate()
                    try requireClipboardAccess(ids: [item.id])
                    previousChange = store.copyBoard.changeCount
                })
            }
            guard let previousChange, store.copyBoard.changeCount != previousChange else {
                throw CopiedStackError.transport("Couldn’t confirm the clipboard write.")
            }
            #else
            throw CopiedStackError.transport("Clipboard staging requires iOS.")
            #endif
        }
        guard !Task.isCancelled else { return }
        guard let staged = response?.staged else {
            warningHapticCount += 1
            return
        }
        if staged.isOtp { store.refresh() }
        successHapticCount += 1
    }

    private func performJoinAll(separator: String, clear: Bool) async {
        // Joining can clear the stack, so read the expiry of its clips first.
        let staged = controller.state.items
        let response = await controller.joinAll(separator: separator, clear: clear) { text, ids, validate in
            #if canImport(UIKit)
            let expiration = try await CopiedStackItem.earliestExpiry(of: ids, in: staged + controller.state.items) {
                try await store.fullText(PasteItem(id: $0, text: ""))
            }
            try await validate()
            try requireClipboardAccess(ids: ids.compactMap(UUID.init(uuidString:)))
            let previousChange = store.copyBoard.changeCount
            store.writePreparedText(text, expirationDate: expiration, toastMessage: nil)
            guard store.copyBoard.changeCount != previousChange else {
                throw CopiedStackError.transport("Couldn’t confirm the clipboard write.")
            }
            #else
            throw CopiedStackError.transport("Clipboard staging requires iOS.")
            #endif
        }
        guard !Task.isCancelled else { return }
        guard let response, response.joinedCount > 0 else {
            warningHapticCount += 1
            return
        }
        successHapticCount += 1
    }

    #if canImport(UIKit)
    private func requireClipboardAccess(ids: [UUID]) throws {
        try Task.checkCancellation()
        guard canUseStack, UIApplication.shared.applicationState == .active, !state.locked,
              !store.pendingDeletes.contains(where: { ids.contains($0.item.id) }) else {
            throw CopiedStackError.transport("The clipboard or clip is no longer available.")
        }
    }
    #endif

    private func performEnqueue(clipID: String, toggle: Bool) async {
        if let response = await controller.enqueue(clipID: clipID, toggle: toggle) {
            switch response.action {
            case .enqueued, .dequeued:
                selectionHapticCount += 1
            case .alreadyQueued, .rejectedMissing, .rejectedExpiredOtp, .rejectedWorkSafe:
                warningHapticCount += 1
            }
        } else {
            warningHapticCount += 1
        }
    }

    private func performRemove(entryID: String) async {
        if let response = await controller.remove(entryID: entryID), response.removed {
            selectionHapticCount += 1
        } else {
            warningHapticCount += 1
        }
    }

    private func performReorder(entryID: String, direction: CopiedStackReorderDirection) async {
        if let response = await controller.reorder(entryID: entryID, direction: direction), response.moved {
            selectionHapticCount += 1
        }
    }

    private func performReorder(entryID: String, toIndex: Int) async {
        if let response = await controller.reorder(entryID: entryID, toIndex: toIndex), response.moved {
            selectionHapticCount += 1
        }
    }

    private func performReverse() async {
        if let response = await controller.reverseOrder(), response.reversed {
            selectionHapticCount += 1
        }
    }

    private func performSetMode(
        mode: CopiedStackMode? = nil,
        keepItems: Bool? = nil,
        armed: Bool? = nil
    ) async {
        if await controller.setMode(mode: mode, keepItems: keepItems, armed: armed) != nil {
            selectionHapticCount += 1
        } else {
            warningHapticCount += 1
        }
    }

    private func performUndo() async {
        if let response = await controller.undo(), response.undone {
            successHapticCount += 1
        } else {
            warningHapticCount += 1
        }
    }

    private func performRedo() async {
        if let response = await controller.redo(), response.redone {
            successHapticCount += 1
        } else {
            warningHapticCount += 1
        }
    }

    private func performClear(resetSession: Bool) async {
        if await controller.clear(resetSession: resetSession) != nil {
            warningHapticCount += 1
        }
    }

    private func performLock(clear: Bool) async {
        if await controller.setLocked(true, clear: clear, reason: "Locked by user") != nil {
            warningHapticCount += 1
        }
    }

    private func performUnlock() async {
        if await controller.setLocked(false, clear: false, reason: nil) != nil {
            successHapticCount += 1
        } else {
            warningHapticCount += 1
        }
    }

    private func performPrune() async {
        if await controller.prune() != nil {
            selectionHapticCount += 1
        }
    }
}

// MARK: - Add Clips From History Sheet

private struct CopiedStackClipPickerSheet: View {
    let clips: [PasteItem]
    @ObservedObject var controller: CopiedStackController
    let onAdded: (Int) -> Void

    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.dismiss) private var dismiss

    @State private var query = ""
    @State private var selectedIDs: [UUID] = []

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    private var filteredClips: [PasteItem] {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return clips }
        return clips.filter { clip in
            ((!clip.isOtp || !store.isOtpMasked(clip)) && clip.text.localizedCaseInsensitiveContains(trimmed))
                || (clip.fileName?.localizedCaseInsensitiveContains(trimmed) ?? false)
                || clip.sourceDevice.localizedCaseInsensitiveContains(trimmed)
                || (clip.sourceApp?.localizedCaseInsensitiveContains(trimmed) ?? false)
                || (clip.codeLanguage?.localizedCaseInsensitiveContains(trimmed) ?? false)
                || (clip.otpInfo?.displayServiceName.localizedCaseInsensitiveContains(trimmed) ?? false)
                || clip.tags.contains { $0.localizedCaseInsensitiveContains(trimmed) }
        }
    }

    var body: some View {
        NavigationStack {
            Group {
                if clips.isEmpty {
                    ContentUnavailableView {
                        Label("No clipboard history yet", systemImage: "doc.on.clipboard")
                    } description: {
                        Text("Copy items on any paired device or capture from the Clipboard tab, then add them to your Copied Stack.").foregroundStyle(.secondaryText)
                    }
                } else {
                    List {
                        if filteredClips.isEmpty {
                            Text("No clips match \"\(query)\".")
                                .font(.footnote)
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                                .listRowBackground(Color.clear)
                        } else {
                            ForEach(filteredClips) { clip in
                                pickerRow(for: clip)
                                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                            }
                        }
                    }
                    .listStyle(.insetGrouped)
                    .scrollContentBackground(.hidden)
                }
            }
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .navigationTitle("Add clips")
            .navigationBarTitleDisplayMode(.inline)
            .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "Search clipboard history")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
                if !selectedIDs.isEmpty {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Add \(selectedIDs.count)") {
                            Task { await addSelectedBatch() }
                        }
                        .disabled(controller.isMutating || controller.state.locked)
                    }
                }
            }
            .safeAreaInset(edge: .bottom) {
                if !selectedIDs.isEmpty {
                    Button {
                        Task { await addSelectedBatch() }
                    } label: {
                        Label("Add \(selectedIDs.count) selected \(selectedIDs.count == 1 ? "Clip" : "Clips")", systemImage: "plus.circle.fill")
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(
                        UniSyncProminentButtonStyle(
                            accent: appearance.accent,
                            schemeOverride: effectiveScheme,
                            fullWidth: true
                        )
                    )
                    .disabled(controller.isMutating || controller.state.locked)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background {
                        if reduceTransparency {
                            UniSyncTokens.color("surface.floating", effectiveScheme)
                        } else {
                            Rectangle().fill(.thinMaterial)
                        }
                    }
                    .accessibilityIdentifier("copiedStack.pickerConfirm")
                }
            }
            .onChange(of: controller.state.locked) { _, locked in
                if locked {
                    query = ""
                    selectedIDs = []
                    dismiss()
                }
            }
        }
    }

    private func pickerRow(for clip: PasteItem) -> some View {
        let queuedPosition = controller.queuePosition(for: clip.id)
        let selectionOrder = selectedIDs.firstIndex(of: clip.id).map { $0 + 1 }

        return HStack(spacing: 10) {
            Button {
                if queuedPosition != nil {
                    Task {
                        _ = await controller.enqueue(clipID: clip.id.uuidString.lowercased(), toggle: true)
                    }
                } else {
                    toggleSelection(clip.id)
                }
            } label: {
                HStack(spacing: 10) {
                    if let selectionOrder {
                        Text("\(selectionOrder)")
                            .font(.caption.weight(.semibold).monospacedDigit())
                            .foregroundStyle(appearance.accent.onSolid(for: effectiveScheme))
                            .frame(width: 24, height: 24)
                            .background(appearance.accent.solid(for: effectiveScheme), in: Circle())
                    } else {
                        Image(systemName: queuedPosition != nil ? "checkmark.circle.fill" : "circle")
                            .font(.body)
                            .foregroundStyle(
                                queuedPosition != nil
                                    ? UniSyncTokens.color("status.success.fg", effectiveScheme)
                                    : UniSyncTokens.color("text.tertiary", effectiveScheme)
                            )
                            .frame(width: 24, height: 24)
                    }

                    VStack(alignment: .leading, spacing: 2) {
                        Text(clipTitle(clip))
                            .font(clip.type == .code || clip.type == .color || clip.isOtp
                                  ? .system(.subheadline, design: .monospaced).weight(.medium)
                                  : .subheadline.weight(.medium))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .lineLimit(2)

                        Text("\(clip.sourceDevice) · \(clip.type.title)")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                            .lineLimit(1)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if let queuedPosition {
                Button {
                    Task {
                        _ = await controller.enqueue(clipID: clip.id.uuidString.lowercased(), toggle: true)
                    }
                } label: {
                    UniSyncPill(
                        text: queuedPosition == 1 ? "NEXT" : "#\(queuedPosition)",
                        variant: .accent
                    )
                    .frame(minWidth: 44, minHeight: 44)
                }
                .buttonStyle(.plain)
                .disabled(controller.isMutating)
                .accessibilityLabel("Remove clip at queue position \(queuedPosition)")
            } else {
                Button {
                    Task {
                        if let res = await controller.enqueue(clipID: clip.id.uuidString.lowercased(), toggle: false),
                           res.action == .enqueued {
                            selectedIDs.removeAll { $0 == clip.id }
                            onAdded(1)
                        }
                    }
                } label: {
                    Image(systemName: "plus.circle")
                        .font(.body.weight(.semibold))
                        .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(controller.isMutating)
                .accessibilityLabel("Add clip immediately")
            }
        }
    }

    private func toggleSelection(_ id: UUID) {
        if let index = selectedIDs.firstIndex(of: id) {
            selectedIDs.remove(at: index)
        } else {
            selectedIDs.append(id)
        }
    }

    private func addSelectedBatch() async {
        let ids = selectedIDs.map { $0.uuidString.lowercased() }
        guard !ids.isEmpty else { return }
        if let response = await controller.load(clipIDs: ids, mode: nil, replace: false) {
            selectedIDs = []
            onAdded(response.loaded)
            dismiss()
        }
    }

    private func clipTitle(_ clip: PasteItem) -> String {
        if let otp = clip.otpInfo {
            let digits = store.isOtpMasked(clip) ? otp.maskedDisplayCode : otp.formattedDisplayCode
            return "\(digits) · \(otp.displayServiceName)"
        }
        if clip.type == .file { return clip.fileName ?? clip.text }
        if clip.type == .image {
            let trimmed = clip.text.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? (clip.fileName ?? "Image") : trimmed
        }
        let cleaned = clip.text.replacingOccurrences(of: "\n", with: " ↵ ").trimmingCharacters(in: .whitespacesAndNewlines)
        return cleaned.isEmpty ? clip.type.title : cleaned
    }
}

extension CopiedStackController {
    var controlsBusy: Bool { isLoading || isMutating }

    func startCopy(in store: UniSyncStore, _ work: @escaping @MainActor () async -> Void) {
        guard !controlsBusy else { return }
        store.startCopy { _, _ in await work() }
    }
}
