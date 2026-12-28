import AVFoundation
import CoreImage.CIFilterBuiltins
import SwiftUI
import UniformTypeIdentifiers
import VisionKit

struct CirclePairingView: View {
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var showingOffer = false
    @State private var peerToRevoke: CirclePeer?

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        NavigationStack {
            List {
                Section {
                    Text("Pairing shares your clipboard history. To share with someone else, use Team.")
                        .font(.footnote).foregroundStyle(.secondaryText)
                    if let prompt = store.nearbyPairing, prompt.incoming, prompt.isWaitingForOtherDevice {
                        NearbyApprovalNotice(prompt: prompt)
                    }
                    if let prompt = store.nearbyPairing, !prompt.incoming {
                        if prompt.isWaitingForOtherDevice {
                            Text(prompt.waitingText)
                                .font(.subheadline.monospacedDigit())
                        } else {
                            Text("Does \(prompt.device_name) show the code \(prompt.verification_code)?")
                                .font(.subheadline.monospacedDigit())
                            Button("The codes match") { store.respondToNearbyPairing(prompt, approve: true) }
                                .accessibilityIdentifier("pairing.outgoing.approve")
                        }
                        Button("Cancel pairing", role: .destructive) {
                            store.respondToNearbyPairing(prompt, approve: false)
                        }
                        .accessibilityIdentifier("pairing.outgoing.cancel")
                    }
                    if store.nearbyDevices.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("No devices found yet").font(.subheadline.weight(.semibold))
                            Text("On the other device, open UniSync and its Devices page. Check that both are on the same Wi-Fi and that Local Network is allowed. You can also pair with a QR code or PIN below.")
                                .font(.footnote)
                                .foregroundStyle(.secondaryText)
                        }
                    }
                    ForEach(store.nearbyDevices) { peer in
                        HStack(spacing: 12) {
                            Image(systemName: "dot.radiowaves.left.and.right")
                                .foregroundStyle(.tint)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(peer.device_name)
                                    .font(.body)
                                Text(peer.platform)
                                    .font(.caption)
                                    .foregroundStyle(.secondaryText)
                            }
                            Spacer()
                            Button("Pair") { store.requestPairing(peer) }
                                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                                .accessibilityLabel("Pair with \(peer.device_name)")
                                .disabled(!store.nativeReady || store.requestingPairing || store.nearbyPairing != nil)
                        }
                    }
                } header: {
                    Label("Nearby on this network", systemImage: "antenna.radiowaves.left.and.right").foregroundStyle(.secondaryText)
                        .symbolEffect(.bounce, options: .nonRepeating, value: reduceMotion ? [] : store.nearbyDevices.map(\.id))
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                .animation(reduceMotion ? nil : .easeInOut(duration: 0.18), value: store.nearbyDevices.map(\.id))

                TitledSection("Pair a device") {
                    DeviceNameRow()
                    Button {
                        showingOffer = true
                    } label: {
                        Label("Show PIN or QR code", systemImage: "qrcode")
                    }
                    .frame(minHeight: 44)
                    .accessibilityIdentifier("circle.showPIN")

                    NavigationLink {
                        JoinCircleView()
                    } label: {
                        Label("Scan a code or enter a PIN", systemImage: "qrcode.viewfinder")
                            .frame(minHeight: 44)
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                .disabled(!store.nativeReady)

                TitledSection("Your devices") {
                    if store.circle.peers.isEmpty {
                        Text("Your paired devices will appear here.")
                            .foregroundStyle(.secondaryText)
                    }
                    ForEach(store.circle.peers) { peer in
                        DisclosureGroup {
                            VStack(alignment: .leading, spacing: 10) {
                                Text(
                                    peer.online
                                        ? "Connected and syncing"
                                        : peer.seenOnLan
                                            ? "Nearby on this network"
                                            : "Offline"
                                )
                                .font(.footnote)
                                .foregroundStyle(.secondaryText)
                                Button(role: .destructive) {
                                    peerToRevoke = peer
                                } label: {
                                    Label("Remove this device", systemImage: "person.badge.minus")
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                }
                                .frame(minHeight: 44)
                                .disabled(store.nativeMode && !store.nativeReady)
                                .accessibilityIdentifier("circle.revoke.\(peer.deviceId)")
                            }
                            .padding(.top, 4)
                        } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(peer.name)
                                ViewThatFits(in: .horizontal) {
                                    HStack {
                                        Text(peer.platform)
                                        TransportTierBadge(tier: peer.badgeTier)
                                    }
                                    VStack(alignment: .leading) {
                                        Text(peer.platform)
                                        TransportTierBadge(tier: peer.badgeTier)
                                    }
                                }
                                .font(.caption)
                                .foregroundStyle(.secondaryText)
                            }
                        }
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
            }
            .scrollContentBackground(.hidden)
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .navigationTitle("Devices")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }.accessibilityIdentifier("circle.done")
                }
            }
            .refreshable {
                if store.nativeReady {
                    await NativeCalls.run { _ = UniSyncIOSBridge.shared.refreshConnectivity() }
                    try? await Task.sleep(for: .milliseconds(350))
                }
                store.refresh()
            }
            .sheet(isPresented: $showingOffer) {
                PairingOfferView()
                    .presentationDragIndicator(.visible)
            }
            .confirmationDialog(
                "Remove \(peerToRevoke?.name ?? "device")?",
                isPresented: Binding(
                    get: { peerToRevoke != nil },
                    set: { if !$0 { peerToRevoke = nil } }
                ),
                titleVisibility: .visible
            ) {
                if let peer = peerToRevoke {
                    Button("Remove device", role: .destructive) {
                        store.revokeDevice(peer)
                        peerToRevoke = nil
                    }
                }
                Button("Cancel", role: .cancel) {
                    peerToRevoke = nil
                }
            } message: {
                Text("This device will lose access to future clipboard sync. You can pair it again later.")
            }
        }
    }
}

private struct JoinCircleView: View {
    private enum Field { case link, pin, address }

    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @FocusState private var field: Field?
    @State private var useLink = false
    @State private var link = ""
    @State private var pin = ""
    @State private var address = ""
    @State private var showingScanner = false
    @State private var scanned: String?
    @State private var cameraDenied = false

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var trimmedAddress: String { address.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var trimmedLink: String { link.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        Form {
            Section {
                Button {
                    requestCameraAndScan()
                } label: {
                    Label("Scan QR code", systemImage: "qrcode.viewfinder")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
                .disabled(store.joiningPairing || !store.nativeReady)
                .accessibilityIdentifier("circle.scanQR")

                if cameraDenied {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Camera permission is required to scan a pairing QR code.")
                            .font(.footnote)
                            .foregroundStyle(.secondaryText)
                        if let settingsURL = URL(string: UIApplication.openSettingsURLString) {
                            Link("Open Settings", destination: settingsURL)
                                .font(.footnote.weight(.semibold))
                                .frame(minHeight: 44)
                        }
                    }
                }
            }
            .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

            Section {
                Picker("Join with", selection: $useLink) {
                    Text("6-digit PIN").tag(false)
                    Text("Pairing link").tag(true)
                }
                .pickerStyle(.segmented)
            }
            .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

            if useLink { linkSection } else { pinSection }
        }
        .scrollContentBackground(.hidden)
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .disabled(!store.nativeReady)
        .scrollDismissesKeyboard(.interactively)
        .toolbar {
            ToolbarItemGroup(placement: .keyboard) {
                Spacer()
                Button("Done") { field = nil }.accessibilityIdentifier("circle.keyboardDone")
            }
        }
        .navigationTitle("Join a device")
        .navigationBarTitleDisplayMode(.inline)
        // The confirmation is presented after the scanner has gone, so the two sheets never overlap.
        .sheet(isPresented: $showingScanner, onDismiss: {
            guard let payload = scanned else { return }
            scanned = nil
            store.requestPairing(link: payload)
        }) {
            QRScannerSheetView { payload in
                scanned = payload
                showingScanner = false
            }
            .presentationDragIndicator(.visible)
        }
    }

    private var linkSection: some View {
        TitledSection("Pairing link") {
            TextField("unisync://…", text: $link, axis: .vertical)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .focused($field, equals: .link)
            Button("Join with link") {
                field = nil
                store.requestPairing(link: trimmedLink)
            }
            .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
            .disabled(trimmedLink.isEmpty || store.joiningPairing)
        }
        .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
    }

    private var pinSection: some View {
        Section {
            TextField("6-digit PIN", text: $pin)
                .keyboardType(.numberPad)
                .textContentType(.oneTimeCode)
                .focused($field, equals: .pin)
                .onChange(of: pin) { _, value in
                    pin = String(value.filter { $0.isASCII && $0.isNumber }.prefix(6))
                }
            TextField("Address, such as 192.168.1.20:4433", text: $address, axis: .vertical)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .focused($field, equals: .address)
                .accessibilityIdentifier("circle.joinAddress")
            Button(store.joiningPairing ? "Joining…" : "Join with PIN") {
                field = nil
                store.requestPairing(pin: pin, address: trimmedAddress)
            }
            .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
            .disabled(pin.count != 6 || trimmedAddress.isEmpty || store.joiningPairing)
        } footer: {
            Text("Both are on the other device, under Show PIN or QR code.").foregroundStyle(.secondaryText)
        }
        .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
    }

    private func requestCameraAndScan() {
        cameraDenied = false
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            showingScanner = true
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .video) { granted in
                Task { @MainActor in
                    if granted {
                        showingScanner = true
                    } else {
                        cameraDenied = true
                    }
                }
            }
        default:
            cameraDenied = true
        }
    }

}

private struct PairingOfferView: View {
    private enum OfferMethod: Hashable { case pin, qr }

    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @State private var method: OfferMethod = .pin
    @State private var visible = false
    @State private var startingPeers: Set<String> = []
    @State private var joined = false
    @State private var copied: String?
    @State private var savedBrightness: CGFloat?

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var active: Bool { visible && scenePhase == .active && store.nativeReady && !joined }

    private func startCurrentOffer() {
        switch method {
        case .pin: store.offerPairing()
        case .qr: store.offerQrPairing()
        }
    }

    var body: some View {
        NavigationStack {
            List {
                if !joined {
                    Section {
                        Picker("Pairing method", selection: $method) {
                            Text("PIN").tag(OfferMethod.pin)
                            Text("QR code").tag(OfferMethod.qr)
                        }
                        .pickerStyle(.segmented)
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }
                if joined {
                    Label("Device paired", systemImage: "checkmark.shield")
                        .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                        .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                } else if active, let offer = store.pairingSession {
                    if method == .pin {
                        Section {
                            pinRow(offer)
                        }
                        .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                        addressSection(offer)
                            .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                    } else {
                        if let payload = offer.qrPayload {
                            Section {
                                HStack {
                                    Spacer()
                                    QRCodeCardView(payload: payload)
                                    Spacer()
                                }
                                .padding(.vertical, 8)
                                Button(copied == "qr" ? "Pairing link copied" : "Copy pairing link", systemImage: "doc.on.doc") {
                                    copy(payload, field: "qr", offer: offer)
                                }
                                .frame(minHeight: 44)
                            }
                            .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                        }
                        Section {
                            TimelineView(.periodic(from: .now, by: 1)) { context in
                                let seconds = max(0, Int(ceil(offer.expiresAt.timeIntervalSince(context.date))))
                                Text(seconds > 0 ? "Expires in \(seconds)s" : "Preparing a fresh QR code…")
                                    .font(.footnote.monospacedDigit())
                                    .foregroundStyle(.secondaryText)
                            }
                        }
                        .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                    }
                } else if active && !store.offeringPairing {
                    Section {
                        if let message = store.message { Text(message).foregroundStyle(.secondaryText) }
                        Button("Try again", systemImage: "arrow.clockwise") { startCurrentOffer() }
                            .frame(minHeight: 44)
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                } else if active {
                    Section {
                        ProgressView(method == .pin ? "Preparing PIN…" : "Preparing QR code…")
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }
            }
            .scrollContentBackground(.hidden)
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .navigationTitle("Pair a device")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        // An invitation opened meanwhile needs an answer, and this sheet would cover it.
        .onChange(of: store.pairingRequest?.id) { _, request in
            if request != nil { dismiss() }
        }
        .sensoryFeedback(.success, trigger: joined) { _, now in now }
        .onAppear {
            startingPeers = Set(store.circle.peers.map(\.id))
            visible = true
            boostBrightnessForQR()
        }
        .onDisappear {
            visible = false
            restoreBrightness()
            store.cancelPairing()
        }
        .onChange(of: scenePhase) { _, phase in
            if phase != .active {
                restoreBrightness()
            } else if visible && !joined {
                boostBrightnessForQR()
            }
        }
        .onChange(of: method) { _, _ in
            copied = nil
            if method == .qr { boostBrightnessForQR() } else { restoreBrightness() }
            store.cancelPairing()
            if active { startCurrentOffer() }
        }
        .task(id: active) {
            copied = nil
            guard active else { return }
            await Task.yield()
            if active && !Task.isCancelled && store.pairingSession == nil { startCurrentOffer() }
        }
        .onChange(of: store.circle.peers.map(\.id)) { _, peers in
            if !Set(peers).isSubset(of: startingPeers) {
                joined = true
                store.cancelPairing()
                restoreBrightness()
            }
        }
        .onChange(of: store.pairingSession?.expiresAt) { old, current in
            copied = nil
            if active, current == nil, let old, old <= Date() { startCurrentOffer() }
        }
    }

    private func boostBrightnessForQR() {
        guard method == .qr, savedBrightness == nil else { return }
        let screen = currentScreen()
        savedBrightness = screen?.brightness
        screen?.brightness = 1.0
    }

    private func restoreBrightness() {
        guard let original = savedBrightness else { return }
        savedBrightness = nil
        currentScreen()?.brightness = original
    }

    private func currentScreen() -> UIScreen? {
        UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .first { $0.activationState == .foregroundActive }?
            .screen
    }

    private func pinRow(_ offer: PairingSession) -> some View {
        let spokenPIN = offer.pin.map { String($0) }.joined(separator: " ")
        return TimelineView(.periodic(from: .now, by: 1)) { context in
            let seconds = max(0, Int(ceil(offer.expiresAt.timeIntervalSince(context.date))))
            if seconds > 0 {
                VStack(alignment: .leading, spacing: 8) {
                    Text(verbatim: "\(offer.pin.prefix(3)) \(offer.pin.suffix(3))")
                        .font(.system(.largeTitle, design: .monospaced, weight: .semibold))
                        .monospacedDigit()
                        .accessibilityLabel(Text(verbatim: "PIN " + spokenPIN))
                        .accessibilityValue(Text(verbatim: offer.pin))
                        .accessibilityIdentifier("circle.activePIN")
                        .privacySensitive()
                    Text("New PIN in \(seconds)s")
                        .font(.footnote.monospacedDigit())
                        .foregroundStyle(.secondaryText)
                    Button(copied == "pin" ? "PIN copied" : "Copy PIN", systemImage: "doc.on.doc") {
                        copy(offer.pin, field: "pin", offer: offer)
                    }
                    .frame(minHeight: 44)
                }
            } else {
                ProgressView("Preparing the next PIN…")
            }
        }
    }

    private func addressSection(_ offer: PairingSession) -> some View {
        Section {
            if let address = offer.address, !address.isEmpty {
                Text(address)
                    .font(.system(.body, design: .monospaced))
                    .accessibilityIdentifier("circle.connectionAddress")
                Button(copied == "address" ? "Address copied" : "Copy address", systemImage: "doc.on.doc") {
                    copy(address, field: "address", offer: offer)
                }
                .frame(minHeight: 44)
                .accessibilityIdentifier("circle.copyAddress")
            } else {
                Text("No address available. Check your network, or pair with a nearby device.")
                    .foregroundStyle(.secondaryText)
            }
        } header: {
            Text("Address").foregroundStyle(.secondaryText)
        } footer: {
            Text("Enter this address and the current PIN on the other device.").foregroundStyle(.secondaryText)
        }
    }

    private func copy(_ text: String, field: String, offer: PairingSession) {
        guard active, store.pairingSession?.expiresAt == offer.expiresAt, offer.expiresAt > Date() else { return }
        store.writeLocalText(
            text,
            expirationDate: offer.expiresAt,
            toastMessage: field == "pin" ? "PIN copied" : field == "qr" ? "Pairing link copied" : "Address copied"
        )
        copied = field
    }
}

/// High-contrast white-plate QR code card per `DESIGN.md` §6 (always white quiet zone, even in Dark Mode).
private struct QRCodeCardView: View {
    let payload: String

    var body: some View {
        if let qrImage = Self.generateQRCode(from: payload) {
            ZStack {
                Image(uiImage: qrImage)
                    .interpolation(.none)
                    .resizable()
                    .scaledToFit()
                    .frame(width: 200, height: 200)
                UniSyncLogoMark()
                    .frame(width: 34, height: 34)
                    .padding(4)
                    .background(Color(hex: "#FFFFFF"), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
            .padding(16)
            .background(Color(hex: "#FFFFFF"), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("UniSync pairing QR code")
        }
    }

    private static func generateQRCode(from string: String) -> UIImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(string.utf8)
        filter.correctionLevel = "H"
        guard let output = filter.outputImage else { return nil }
        let colorFilter = CIFilter.falseColor()
        colorFilter.inputImage = output
        colorFilter.color0 = CIColor(color: UIColor(UniSyncTokens.color("surface.canvas", .dark)))
        colorFilter.color1 = CIColor(color: UIColor(UniSyncTokens.color("surface.raised", .light)))
        let colored = colorFilter.outputImage ?? output
        let scaled = colored.transformed(by: CGAffineTransform(scaleX: 10, y: 10))
        let context = CIContext()
        guard let cgImage = context.createCGImage(scaled, from: scaled.extent) else { return nil }
        return UIImage(cgImage: cgImage)
    }
}

struct QRScannerSheetView: View {
    let onScan: (String) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Group {
                if DataScannerViewController.isSupported && DataScannerViewController.isAvailable {
                    VisionKitQRScanner(onScan: onScan)
                } else if AVCaptureDevice.default(for: .video) != nil {
                    AVFoundationQRScanner(onScan: onScan)
                } else {
                    ContentUnavailableView(
                        "Camera unavailable",
                        systemImage: "camera.fill",
                        description: Text("This device does not have an available camera. Use the 6-digit PIN or pairing link instead.").foregroundStyle(.secondaryText)
                    )
                }
            }
            .navigationTitle("Scan QR code")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
            }
        }
    }
}

private struct VisionKitQRScanner: UIViewControllerRepresentable {
    let onScan: (String) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(onScan: onScan) }

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let controller = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])],
            qualityLevel: .balanced,
            recognizesMultipleItems: false,
            isPinchToZoomEnabled: true,
            isGuidanceEnabled: true,
            isHighlightingEnabled: true
        )
        controller.delegate = context.coordinator
        try? controller.startScanning()
        return controller
    }

    func updateUIViewController(_ uiViewController: DataScannerViewController, context: Context) {}

    static func dismantleUIViewController(_ uiViewController: DataScannerViewController, coordinator: Coordinator) {
        uiViewController.stopScanning()
    }

    @MainActor
    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        let onScan: (String) -> Void
        private var delivered = false

        init(onScan: @escaping (String) -> Void) { self.onScan = onScan }

        func dataScanner(_ dataScanner: DataScannerViewController, didAdd addedItems: [RecognizedItem], allItems: [RecognizedItem]) {
            guard !delivered else { return }
            for item in addedItems {
                if case .barcode(let barcode) = item, let payload = barcode.payloadStringValue, !payload.isEmpty {
                    delivered = true
                    dataScanner.stopScanning()
                    onScan(payload)
                    return
                }
            }
        }
    }
}

private struct AVFoundationQRScanner: UIViewControllerRepresentable {
    let onScan: (String) -> Void

    func makeUIViewController(context: Context) -> AVQRScannerViewController {
        AVQRScannerViewController(onScan: onScan)
    }

    func updateUIViewController(_ uiViewController: AVQRScannerViewController, context: Context) {}
}

private final class SendableCaptureSession: @unchecked Sendable {
    let session = AVCaptureSession()
}

private final class AVQRScannerViewController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    private let onScan: (String) -> Void
    private let captureBox = SendableCaptureSession()
    private var previewLayer: AVCaptureVideoPreviewLayer?
    private var delivered = false

    init(onScan: @escaping (String) -> Void) {
        self.onScan = onScan
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        let session = captureBox.session
        guard let device = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device),
              session.canAddInput(input) else {
            return
        }
        session.addInput(input)
        let metadataOutput = AVCaptureMetadataOutput()
        guard session.canAddOutput(metadataOutput) else { return }
        session.addOutput(metadataOutput)
        metadataOutput.setMetadataObjectsDelegate(self, queue: .main)
        metadataOutput.metadataObjectTypes = [.qr]

        let preview = AVCaptureVideoPreviewLayer(session: session)
        preview.videoGravity = .resizeAspectFill
        preview.frame = view.bounds
        view.layer.addSublayer(preview)
        previewLayer = preview

        let box = captureBox
        DispatchQueue.global(qos: .userInitiated).async {
            box.session.startRunning()
        }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        previewLayer?.frame = view.bounds
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        let box = captureBox
        DispatchQueue.global(qos: .userInitiated).async {
            if box.session.isRunning {
                box.session.stopRunning()
            }
        }
    }

    nonisolated func metadataOutput(
        _ output: AVCaptureMetadataOutput,
        didOutput metadataObjects: [AVMetadataObject],
        from connection: AVCaptureConnection
    ) {
        let code = metadataObjects
            .compactMap { ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue }
            .first { !$0.isEmpty }
        guard let code else { return }
        Task { @MainActor [weak self] in
            guard let self, !self.delivered else { return }
            self.delivered = true
            let box = self.captureBox
            DispatchQueue.global(qos: .userInitiated).async {
                box.session.stopRunning()
            }
            self.onScan(code)
        }
    }
}
