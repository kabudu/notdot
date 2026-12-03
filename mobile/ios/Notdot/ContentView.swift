import SwiftUI
import VisionKit
import AVFoundation
import UniformTypeIdentifiers

/// Voice-only home: the orb, one status line and Tap to talk (the default
/// way to speak to the computer); hands-free wake is an opt-in experiment.
/// There is no conversation text field; text appears only in setup (pairing).
struct ContentView: View {
    private enum Tab { case talk, history, notes, settings }

    @ObservedObject var link: LinkModel
    @EnvironmentObject private var model: AppModel
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityReduceMotion) private var systemReduceMotion
    @Environment(\.openURL) private var openURL
    @AppStorage("interruptReplies") private var interruptReplies = false
    @AppStorage("reduceOrbMotion") private var reduceMotion = false
    @State private var taskStatus: PhoneTaskStatus?
    @State private var taskCheckedAt: Date?
    @State private var taskRefreshFailed = false
    @State private var showingTasks = false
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
            PhoneLibrary(
                title: "History", subtitle: "Completed conversations from this phone.",
                empty: "No conversations yet.", paired: link.paired,
                status: link.computerStatus, linkPhone: { showingLink = true }, read: link.readHistory
            ) { turn in
                LibraryCard(title: "You", text: turn.heard)
                LibraryCard(title: "notdot", text: turn.reply + (turn.truncated ? "…" : ""))
            }
            .tabItem { Label("History", systemImage: "clock") }
            .tag(Tab.history)
            PhoneLibrary(
                title: "Notes", subtitle: "Your notes and lists from your computer.",
                empty: "No notes or lists yet.", paired: link.paired,
                status: link.computerStatus, linkPhone: { showingLink = true }, read: link.readNotes
            ) { note in
                let lines = note.components(separatedBy: "\n")
                if lines.count >= 2, !lines[1].isEmpty, lines[1].allSatisfy({ $0 == "=" }) {
                    LibraryCard(title: lines[0], text: lines.dropFirst(2).joined(separator: "\n")
                        .trimmingCharacters(in: .whitespacesAndNewlines))
                } else {
                    LibraryCard(title: "Note", text: note)
                }
            }
            .tabItem { Label("Notes", systemImage: "note.text") }
            .tag(Tab.notes)
            settingsScreen
                .tabItem { Label("Settings", systemImage: "slider.horizontal.3") }
                .tag(Tab.settings)
        }
        .onChange(of: tab) { _, selected in
            if selected != .talk { model.leaveConversation() }
        }
        .onChange(of: link.paired) { _, paired in
            if paired && tab != .settings { showingLink = false }
            if !paired {
                taskStatus = nil
                taskCheckedAt = nil
                taskRefreshFailed = false
                showingTasks = false
            }
        }
        .onChange(of: showingLink) { _, open in
            if open {
                taskStatus = nil
                taskCheckedAt = nil
                taskRefreshFailed = false
            }
        }
        .sheet(isPresented: $showingTasks) {
            PhoneTasksSheet(snapshot: taskStatus, checked: taskCheckedAt,
                            online: link.computerStatus == .online, refreshFailed: taskRefreshFailed, openChat: link.openTaskChat)
        }
        .sheet(isPresented: $showingLink) { PairingView(link: link) }
        .task(id: allowInterruption) { model.setReplyInterruption(allowInterruption) }
        .task(id: refreshTaskTab) {
            guard refreshTaskTab != nil else { return }
            repeat {
                let status = await link.taskStatus()
                guard !Task.isCancelled else { return }
                taskRefreshFailed = status == nil
                if let status {
                    taskStatus = status
                    taskCheckedAt = Date()
                }
                if tab == .talk {
                    do { try await Task.sleep(for: .seconds(10)) } catch { return }
                }
            } while tab == .talk
        }
        .task(id: showTask) {
            guard showTask else { return }
            while !Task.isCancelled {
                await link.refreshOrbHue()
                do { try await Task.sleep(for: .seconds(30)) } catch { return }
            }
        }
    }

    private var talkScreen: some View {
        ZStack {
            Color(red: 0.02, green: 0.04, blue: 0.08).ignoresSafeArea()
            GeometryReader { geometry in
                ScrollView {
                    VStack(spacing: 16) {
                        ConnectionPill(status: link.computerStatus)
                            .environment(\.colorScheme, .dark)
                        OrbView(state: taskOrb)
                            .frame(maxWidth: .infinity)
                            .frame(height: min(320, max(140, geometry.size.height * 0.44)))
                        if showTask, !taskRefreshFailed, link.computerStatus == .online, let taskStatus, !taskStatus.heading.isEmpty {
                            Button { showingTasks = true } label: {
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(taskStatus.heading).font(.headline)
                                    Text(taskStatus.detail).font(.subheadline).lineLimit(3)
                                    Text("View tasks").font(.caption)
                                }
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(14)
                                .background(.thinMaterial, in: RoundedRectangle(cornerRadius: 14))
                            }
                            .buttonStyle(.plain)
                        } else if showTask {
                            Button("Tasks") { showingTasks = true }.frame(minHeight: 44)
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
                Section("Standing instruction") {
                    if let instruction = taskStatus?.standingInstruction {
                        Text(instruction)
                        Text("Say “Clear my standing instruction” to remove it.")
                    } else {
                        Text("Say “Save my standing instruction” followed by what you want notdot to remember for conversations.")
                    }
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

    private var refreshTaskTab: Tab? {
        if showTask { return .talk }
        if scenePhase == .active && link.paired && tab == .settings && !showingLink { return .settings }
        return nil
    }

    private var taskOrb: OrbState {
        var orb = model.orb
        if let hue = link.orbHue { orb.hue = Double(hue) }
        orb.reducedMotion = reduceMotion || systemReduceMotion
        orb.offline = link.computerStatus != .online
        if showTask, !taskRefreshFailed, link.computerStatus == .online, let taskStatus { orb.task = taskStatus.task }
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

private struct ConnectionPill: View {
    let status: ComputerStatus

    private var tint: Color {
        switch status {
        case .online: .green
        case .reconnecting: .orange
        case .removed: .red
        default: .secondary
        }
    }

    var body: some View {
        HStack(spacing: 7) {
            Circle().fill(tint).frame(width: 7, height: 7).accessibilityHidden(true)
            Text(status.rawValue).font(.subheadline.weight(.medium))
                .accessibilityAddTraits(.updatesFrequently)
        }
        .foregroundStyle(.primary)
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(tint.opacity(0.16), in: Capsule())
    }
}

private struct LibraryCard: View {
    let title: String
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).font(.headline).accessibilityAddTraits(.isHeader)
            if !text.isEmpty { Text(text).font(.body).textSelection(.enabled) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(16)
        .background(.thinMaterial, in: RoundedRectangle(cornerRadius: 14))
    }
}

private struct PhoneLibrary<Item, Card: View>: View {
    let title: String
    let subtitle: String
    let empty: String
    let paired: Bool
    let status: ComputerStatus
    let linkPhone: () -> Void
    let read: () async throws -> [Item]
    @ViewBuilder let item: (Item) -> Card
    @State private var entries: [Item]?
    @State private var failed = false
    @State private var refresh = 0
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        NavigationStack {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 14) {
                    ConnectionPill(status: status)
                    Text(subtitle).foregroundStyle(.secondary)
                    if !paired {
                        Button("Link this phone", action: linkPhone).frame(minHeight: 44)
                    } else if failed {
                        Text("Couldn't load \(title.lowercased()). Try again when your computer is reachable.")
                        Button("Try again") { refresh += 1 }.frame(minHeight: 44)
                    } else if let entries {
                        if entries.isEmpty { Text(empty) }
                        Button("Refresh") { refresh += 1 }.frame(minHeight: 44)
                        ForEach(Array(entries.enumerated()), id: \.offset) { _, entry in item(entry) }
                    } else {
                        ProgressView("Loading…")
                    }
                }
                .padding()
                .frame(maxWidth: 600)
                .frame(maxWidth: .infinity)
            }
            .navigationTitle(title)
            .task(id: "\(paired)-\(scenePhase == .active)-\(refresh)") {
                entries = nil
                failed = false
                guard paired && scenePhase == .active else { return }
                do {
                    let value = try await read()
                    if !Task.isCancelled { entries = value }
                } catch {
                    if !Task.isCancelled { failed = true }
                }
            }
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

struct PhoneTasksSheet: View {
    let snapshot: PhoneTaskStatus?
    let checked: Date?
    let online: Bool
    let refreshFailed: Bool
    let openChat: (String) async throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var opening = false
    @State private var feedback: (key: String, message: String)?

    var body: some View {
        NavigationStack {
            List {
                if !online || refreshFailed {
                    Text(online ? "Task updates are unavailable. Trying again." : "Waiting for your computer.")
                }
                if snapshot == nil && online && !refreshFailed { Text("Checking for tasks…") }
                if let checked {
                    Text("Last checked \(checked.formatted(date: .abbreviated, time: .shortened)).")
                }
                if let snapshot {
                    if snapshot.receipts.isEmpty { Text("No tasks to show.") }
                    ForEach(snapshot.receipts, id: \.key) { receipt in
                        VStack(alignment: .leading, spacing: 6) {
                            Text(receipt.title).font(.headline).accessibilityAddTraits(.isHeader)
                            Text(receipt.status).font(.subheadline)
                            Text(receipt.detail)
                            if receipt.openOnComputer && online && !refreshFailed {
                                Button {
                                    opening = true
                                    Task {
                                        defer { opening = false }
                                        do {
                                            try await openChat(receipt.key)
                                            feedback = (receipt.key, "Asked your computer to open this chat.")
                                        } catch {
                                            feedback = (receipt.key, "Couldn’t open the chat. Open it in Codex on your computer.")
                                        }
                                    }
                                } label: {
                                    Text("Open in Codex").frame(minHeight: 44)
                                        .contentShape(Rectangle())
                                }
                                .disabled(opening)
                            }
                            if receipt.shareable {
                                ShareLink(item: "\(receipt.title)\n\(receipt.status)\n\(receipt.detail)") {
                                    Text("Share report").frame(minHeight: 44)
                                        .contentShape(Rectangle())
                                }
                            }
                            if let feedback, feedback.key == receipt.key {
                                Text(feedback.message).accessibilityAddTraits(.updatesFrequently)
                            }
                        }
                        .buttonStyle(.borderless)
                    }
                    if !snapshot.checkins.isEmpty {
                        Section("Check-ins") {
                            ForEach(Array(snapshot.checkins.enumerated()), id: \.offset) { _, entry in
                                VStack(alignment: .leading) {
                                    Text(entry.message)
                                    if let due = entry.due {
                                        Text(Date(timeIntervalSince1970: Double(due)), format: .dateTime.month().day().hour().minute())
                                            .font(.caption)
                                    }
                                }
                            }
                            Text("Say “Stop my task check-ins” to stop watching tasks.").font(.caption)
                        }
                    }
                }
            }
            .navigationTitle("Tasks")
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Close") { dismiss() } } }
        }
    }
}
