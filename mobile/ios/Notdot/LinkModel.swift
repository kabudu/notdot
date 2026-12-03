import Foundation

enum ComputerStatus: String {
    case notLinked = "Computer not linked"
    case reconnecting = "Reconnecting"
    case online = "Computer online"
    case offline = "Computer offline"
    case removed = "This phone was removed"
}

/// Pairing and the encrypted link to the computer (via the Rust core).
/// The phone's identity and the paired computer are kept in the Keychain
/// (see IdentityStore), so a restarted app reconnects without pairing.
@MainActor
final class LinkModel: ObservableObject {
    @Published private(set) var paired = false
    @Published private(set) var code: String?
    @Published private(set) var message = "Not linked"
    @Published private(set) var route: LinkRoute = .disconnected
    @Published private(set) var computerStatus: ComputerStatus = .notLinked
    @Published private(set) var notes: [String] = []
    @Published private(set) var orbHue: UInt16?
    /// Sensitive actions (set up, confirm, results); created once.
    private(set) var sensitive: SensitiveActionsModel!
    private let store: IdentityStore
    private var link: PhoneLink

    init(store: IdentityStore = .standard) {
        self.store = store
        // Restoring reads the Keychain only; nothing is created until the
        // user starts pairing. If it cannot be read, start unpaired.
        let record = try? store.pairedRecord()
        if let identity = try? store.identity(),
           let restored = try? PhoneLink.restore(identity: identity, paired: record) {
            link = restored
            paired = record != nil
            if paired {
                orbHue = try? store.orbHue()
                message = "Linked; not connected"
                computerStatus = .reconnecting
            }
        } else {
            link = PhoneLink()
        }
        var backend: SensitiveActionsBackend = CoreSensitiveActions(link: { [unowned self] in self.link })
        #if DEBUG
        if let scripted = ScriptedSensitiveActions.fromLaunchArguments() { backend = scripted }
        #endif
        sensitive = SensitiveActionsModel(backend: backend) { [unowned self] detail in self.forget(detail) }
    }

    func pair(qr: String, name: String) async {
        do {
            // The identity is created (once) by this user action.
            if try store.identity() == nil {
                link = try PhoneLink.restore(identity: try store.identityCreatingIfNeeded(), paired: nil)
            }
            code = try await link.pair(qr: qr, name: name)
            message = "Check the computer shows the same code, then choose Allow there."
            switch try await link.awaitApproval() {
            case .approved:
                try store.savePairedRecord(await link.pairedRecord())
                orbHue = nil
                paired = true
                message = "Linked"
                await reconnect(relayOnly: false)
            case .denied:
                message = "Pairing was declined on your computer. Scan a new QR code to try again."
            case .rejected(let reason):
                message = reason
            }
        } catch {
            report(error)
        }
    }

    /// Show an error. If the computer no longer accepts this phone, forget
    /// everything stored for the link, so the next pairing starts afresh.
    private func report(_ error: Error) {
        guard case MobileError.Unpaired(let detail) = error else {
            message = error is MobileError ? plainDetail(error) :
                "Couldn't save the link on this phone. Unlock your phone and try pairing again."
            return
        }
        forget(detail)
    }

    /// Delete the identity, paired record and step-up keys.
    private func forget(_ detail: String) {
        try? store.clear()
        ActiveStepUpKey.clear()
        link = PhoneLink()
        paired = false
        code = nil
        route = .disconnected
        computerStatus = .removed
        notes = []
        orbHue = nil
        message = detail
    }

    /// The link voice turns use (whichever this model holds now).
    var current: PhoneLink { link }

    func reconnect(relayOnly: Bool) async {
        do {
            _ = try await readComputer { try await $0.connect(relayOnly: relayOnly) }
        } catch { report(error) }
    }

    func refreshOrbHue() async {
        let current = link
        guard let hue = try? await readComputer({ try await $0.readOrbHue() }),
              link === current, hue != orbHue else { return }
        orbHue = hue
        try? store.saveOrbHue(hue)
    }

    func taskStatus() async -> PhoneTaskStatus? {
        try? await readComputer { try await $0.readTaskStatus() }
    }

    func openTaskChat(_ key: String) async throws {
        try await readComputer { try await $0.openTaskChat(key: key) }
    }

    func readHistory() async throws -> [PhoneHistoryTurn] {
        try await readComputer { try await $0.readPhoneHistory() }
    }

    func readNotes() async throws -> [String] {
        try await readComputer { try await $0.listNotes() }
    }

    func refreshNotes() async {
        do { notes = try await readNotes() } catch { report(error) }
    }

    func voice(_ ui: VoiceUi) {
        guard paired else { return }
        switch ui {
        case .reconnecting: computerStatus = .reconnecting
        case .heard, .replying: computerStatus = .online
        default: break
        }
    }

    private func readComputer<T: Sendable>(_ action: (PhoneLink) async throws -> T) async throws -> T {
        guard paired else { throw MobileError.Offline(detail: "Link this phone first.") }
        let current = link
        if computerStatus != .online { computerStatus = .reconnecting }
        do {
            let response = try await action(current)
            try Task.checkCancellation()
            let currentRoute = await current.route()
            guard link === current else { throw CancellationError() }
            route = currentRoute
            computerStatus = .online
            return response
        } catch let error as MobileError {
            guard link === current else { throw CancellationError() }
            switch error {
            case .Unpaired(let detail): forget(detail)
            case .Offline:
                let record = await current.pairedRecord()
                if link === current {
                    if record == nil {
                        forget("Link this phone again to talk.")
                    } else {
                        route = .disconnected
                        computerStatus = .offline
                    }
                }
            default:
                let currentRoute = await current.route()
                if link === current {
                    route = currentRoute
                    computerStatus = route == .disconnected ? .offline : .online
                }
            }
            throw error
        }
    }

    #if DEBUG
    /// Debug-only: proves idempotent retries. Not a conversation surface.
    func addTestNote(id: String) async {
        do { _ = try await link.addNote(requestId: id, text: "Synthetic test note"); await refreshNotes() } catch { report(error) }
    }
    #endif
}
