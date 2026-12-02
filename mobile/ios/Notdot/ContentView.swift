import SwiftUI
import VisionKit
import AVFoundation
import UniformTypeIdentifiers

/// Voice-only home: the orb, one status line and Tap to talk (the default
/// way to speak to the computer); hands-free wake is an opt-in experiment.
/// There is no conversation text field; text appears only in setup (pairing).
struct ContentView: View {
    private enum Tab { case talk, settings }

    @ObservedObject var link: LinkModel
    @EnvironmentObject private var model: AppModel
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityReduceMotion) private var systemReduceMotion
    @Environment(\.openURL) private var openURL
    @AppStorage("interruptReplies") private var interruptReplies = false
    @AppStorage("reduceOrbMotion") private var reduceMotion = false
    @State private var taskStatus: PhoneTaskStatus?
    @State private var tab: Tab = Self.openSensitive ? .settings : .talk
    @State private var showingLink = Self.openSensitive
    #if DEBUG
    /// Debug-only: open the sensitive-actions screen at launch (UI tests).
    static let openSensitive = ProcessInfo.processInfo.arguments.contains("-NotdotSensitiveScenario")
    #else
    static let openSensitive = false
    #endif

    var body: some View {
        TabView(selection: $tab) {
            talkScreen
                .tabItem { Label("Talk", systemImage: "mic") }
                .tag(Tab.talk)
            settingsScreen
                .tabItem { Label("Settings", systemImage: "slider.horizontal.3") }
                .tag(Tab.settings)
        }
        .onChange(of: tab) { _, selected in
            if selected == .settings { model.leaveConversation() }
        }
        .onChange(of: link.paired) { _, paired in
            if paired && tab == .talk { showingLink = false }
        }
        .sheet(isPresented: $showingLink) { PairingView(link: link) }
        .task(id: allowInterruption) { model.setReplyInterruption(allowInterruption) }
        .task(id: showTask) {
            guard showTask else { taskStatus = nil; return }
            while !Task.isCancelled {
                let status = await link.taskStatus()
                guard !Task.isCancelled else { return }
                taskStatus = status
                do { try await Task.sleep(for: .seconds(10)) } catch { return }
            }
        }
    }

    private var talkScreen: some View {
        ZStack {
            Color(red: 0.02, green: 0.04, blue: 0.08).ignoresSafeArea()
            GeometryReader { geometry in
                ScrollView {
                    VStack(spacing: 16) {
                        OrbView(state: taskOrb)
                            .frame(maxWidth: .infinity)
                            .frame(height: min(320, max(140, geometry.size.height * 0.44)))
                        if showTask, let taskStatus, !taskStatus.heading.isEmpty {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(taskStatus.heading).font(.headline)
                                Text(taskStatus.detail).font(.subheadline).lineLimit(3)
                                Text("Ask “How are my tasks doing?”").font(.caption)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(14)
                            .background(.thinMaterial, in: RoundedRectangle(cornerRadius: 14))
                        }
                        if talkStatus != "Tap to talk" {
                            Text(talkStatus)
                                .font(.title3)
                                .multilineTextAlignment(.center)
                                .foregroundStyle(.white)
                                .accessibilityAddTraits(.updatesFrequently)
                        }
                        Button {
                            if link.paired { model.tapTalk() }
                            else { showingLink = true }
                        } label: {
                            Text(talkTitle).frame(maxWidth: .infinity, minHeight: 44)
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.large)
                        .accessibilityHint(link.paired ? "Talk to your linked computer." : "Opens the QR code scanner and pairing options.")
                        if link.paired && !model.effects.surface && !model.conversation && model.talk == .idle {
                            Button("Start conversation") { model.tapTalk(startConversation: true) }
                                .frame(minHeight: 44)
                                .accessibilityHint("Listens again briefly after each reply. Say That’s all to end.")
                        }
                        if model.effects.surface {
                            Button("Stop hands-free") { model.handle(.stop) }
                                .frame(minHeight: 44)
                        } else if link.paired && !model.conversation && model.talk == .idle {
                            Button("Start hands-free") { model.start(source: .app) }
                                .frame(minHeight: 44)
                                .accessibilityHint("Listens for your companion's name until you stop or it goes quiet.")
                        }
                    }
                    .padding()
                    .frame(maxWidth: 520)
                    .frame(maxWidth: .infinity)
                }
            }
        }
    }

    private var settingsScreen: some View {
        NavigationStack {
            Form {
                Section {
                    Button { showingLink = true } label: {
                        LabeledContent("Linked computer", value: link.paired ? "Linked" : "Not linked")
                    }
                }
                Section("Voice and wake") {
                    Text("Change the reply voice in Settings on your linked computer.")
                    Toggle("Interrupt replies by voice", isOn: $interruptReplies)
                    Text("While a reply is playing on the Talk screen, say “Stop” or start a correction with “Actually…”.")
                    Text("Hands-free is in beta. Start it on the Talk tab, then say “Hey Ava”. Stop it from the Live Activity or the Talk tab.")
                }
                Section("Appearance") {
                    Toggle("Reduce orb motion", isOn: $reduceMotion)
                }
                Section("Permissions") {
                    Button("App permissions") {
                        if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
                    }
                }
            }
            .navigationTitle("Settings")
        }
    }

    private var allowInterruption: Bool {
        interruptReplies && scenePhase == .active && tab == .talk && link.paired && !showingLink && !model.effects.microphone
    }

    private var showTask: Bool {
        scenePhase == .active && tab == .talk && link.paired && !showingLink &&
            model.talk == .idle && !model.effects.surface && !model.conversation
    }

    private var taskOrb: OrbState {
        var orb = model.orb
        orb.reducedMotion = reduceMotion || systemReduceMotion
        if showTask, let taskStatus { orb.task = taskStatus.task }
        return orb
    }

    private var talkStatus: String {
        if model.conversation && model.talk == .listening { return "Listening · say ‘That’s all’ to end" }
        return link.paired ? model.status : "Link this phone to your computer to talk."
    }

    private var talkTitle: String {
        if !link.paired { return "Link this phone" }
        return switch model.talk {
        case .idle: model.conversation ? "End conversation" : "Tap to talk"
        case .listening: "Listening · tap to stop"
        case .replying: "Stop"
        }
    }
}

struct PairingView: View {
    @ObservedObject var link: LinkModel
    @Environment(\.dismiss) private var dismiss
    @State private var path: [String] = ContentView.openSensitive ? ["sensitive"] : []
    @State private var scanning = false
    @State private var pairing = false
    @State private var scannerMessage = ""
    @State private var name = "My phone"
    #if DEBUG
    @State private var noteID = newRequestId()
    #endif

    var body: some View {
        NavigationStack(path: $path) {
            Form {
                Section("Link to your computer") {
                    TextField("This phone's name", text: $name)
                    Button("Scan QR code") { Task { await openScanner() } }
                        .disabled(pairing)
                    PasteButton(payloadType: String.self) { values in
                        if let invitation = values.first { acceptInvitation(invitation) }
                    }
                    .accessibilityLabel("Paste pairing code")
                    .disabled(pairing)
                    if !scannerMessage.isEmpty { Text(scannerMessage) }
                }
                if let code = link.code {
                    Section("Compare this code") {
                        Text(code).font(.largeTitle.monospacedDigit()).accessibilityLabel("Code \(code)")
                    }
                }
                Section("Status") {
                    Text(link.message)
                    Text(routeText).accessibilityIdentifier("route")
                }
                Section {
                    NavigationLink("Sensitive actions", value: "sensitive")
                        .accessibilityHint("Set up Face ID or Touch ID confirmation, and erase memories.")
                }
                #if DEBUG
                Section("Debug") {
                    Button("Reconnect over the internet only") { Task { await link.reconnect(relayOnly: true) } }
                    Button("Add test note (same id each tap)") { Task { await link.addTestNote(id: noteID) } }
                    Text("\(link.notes.count) note(s)").accessibilityIdentifier("noteCount")
                }
                #endif
            }
            .navigationTitle("Linked computer")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Done") { dismiss() } }
            }
            .navigationDestination(for: String.self) { _ in
                SensitiveActionsView(model: link.sensitive)
            }
        }
        .sheet(isPresented: $scanning) {
            NavigationStack {
                PairingScanner { invitation in
                    scanning = false
                    if let invitation { acceptInvitation(invitation) }
                    else { scannerMessage = "Could not start the camera. Try again or paste the pairing code." }
                }
                .navigationTitle("Scan pairing QR code")
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Cancel") { scanning = false }
                    }
                }
            }
        }
    }

    @MainActor
    private func openScanner() async {
        guard DataScannerViewController.isSupported else {
            scannerMessage = "Camera scanning is unavailable. Copy the pairing code from your computer, then paste it here."
            return
        }
        guard await AVCaptureDevice.requestAccess(for: .video), DataScannerViewController.isAvailable else {
            scannerMessage = "Allow camera access in Settings, or paste the pairing code."
            return
        }
        scannerMessage = ""
        scanning = true
    }

    private func acceptInvitation(_ invitation: String) {
        guard !pairing else { return }
        let code = invitation.trimmingCharacters(in: .whitespacesAndNewlines)
        guard code.hasPrefix("notdot-pair:1:") else {
            scannerMessage = "That is not a notdot pairing QR code."
            return
        }
        scannerMessage = ""
        pairing = true
        Task {
            await link.pair(qr: code, name: name)
            pairing = false
        }
    }

    private var routeText: String {
        switch link.route {
        case .direct: "On this network"
        case .relay: "Over the internet (encrypted relay)"
        case .unknown: "Connecting"
        case .disconnected: "Not connected"
        }
    }
}


@MainActor
private struct PairingScanner: UIViewControllerRepresentable {
    var result: (String?) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(result: result) }

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])])
        scanner.delegate = context.coordinator
        do { try scanner.startScanning() }
        catch {
            let coordinator = context.coordinator
            Task { coordinator.finish(nil) }
        }
        return scanner
    }

    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {}

    static func dismantleUIViewController(_ scanner: DataScannerViewController, coordinator: Coordinator) {
        scanner.stopScanning()
    }

    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        private var result: ((String?) -> Void)?

        init(result: @escaping (String?) -> Void) { self.result = result }

        func finish(_ invitation: String?) {
            let callback = result
            result = nil
            callback?(invitation)
        }

        func dataScanner(_ scanner: DataScannerViewController,
                         didAdd addedItems: [RecognizedItem], allItems: [RecognizedItem]) {
            for case .barcode(let barcode) in addedItems {
                if let invitation = barcode.payloadStringValue {
                    scanner.stopScanning()
                    finish(invitation)
                    return
                }
            }
        }

        func dataScanner(_ scanner: DataScannerViewController,
                         becameUnavailableWithError error: DataScannerViewController.ScanningUnavailable) {
            finish(nil)
        }
    }
}
