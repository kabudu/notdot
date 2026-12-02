import AVFoundation
import Foundation

/// The paired computer, as a voice turn needs it (faked in unit tests).
protocol VoiceTurnClient: Sendable {
    func ensureConnected() async throws
    func turn(requestId: String, pcm16: Data, listener: VoiceReplyListener) async throws -> VoiceTurnResult
    func cancel(requestId: String) async
    func probeInterrupt(id: String, pcm: Data, reply: String) async throws -> SpokenInterruption
    func replace(previous: String, id: String, pcm: Data, listener: VoiceReplyListener) async throws -> VoiceTurnResult
}

extension VoiceTurnClient {
    func probeInterrupt(id: String, pcm: Data, reply: String) async throws -> SpokenInterruption { .ignore }
    func replace(previous: String, id: String, pcm: Data, listener: VoiceReplyListener) async throws -> VoiceTurnResult {
        await cancel(requestId: previous)
        return try await turn(requestId: id, pcm16: pcm, listener: listener)
    }
}

/// Plays reply clips in order; `stopAll` drops anything queued or playing.
protocol ReplySink: AnyObject {
    func play(clip: UInt32, mime: String, audio: Data)
    func stopAll()
}

/// What the screen shows during a voice turn.
enum VoiceUi: Equatable {
    case listening, sending
    case heard(String), replying(String), reconnecting(UInt32)
    case finished(cancelled: Bool, hasReply: Bool)
    case nothingHeard(String), failed(String)
}

struct PhoneLinkClient: VoiceTurnClient, @unchecked Sendable {
    let link: @Sendable () async -> PhoneLink?
    func ensureConnected() async throws {
        guard let link = await link(), await link.pairedRecord() != nil else {
            throw MobileError.Offline(detail: "Link this phone to your computer first.")
        }
        if await link.route() == .disconnected { _ = try await link.connect(relayOnly: false) }
    }
    func turn(requestId: String, pcm16: Data, listener: VoiceReplyListener) async throws -> VoiceTurnResult {
        guard let link = await link() else { throw MobileError.Offline(detail: "Link this phone to your computer first.") }
        return try await link.voiceTurn(requestId: requestId, pcm16: pcm16, listener: listener)
    }
    func probeInterrupt(id: String, pcm: Data, reply: String) async throws -> SpokenInterruption {
        guard let link = await link() else { return .ignore }
        return try await link.probeVoiceInterruption(requestId: id, pcm16: pcm, reply: reply)
    }
    func replace(previous: String, id: String, pcm: Data, listener: VoiceReplyListener) async throws -> VoiceTurnResult {
        guard let link = await link() else { throw MobileError.Offline(detail: "Link this phone to your computer first.") }
        return try await link.replaceVoice(previous: previous, requestId: id, pcm16: pcm, listener: listener)
    }
    func cancel(requestId: String) async {
        _ = try? await link()?.cancelVoice(requestId: requestId)
    }
}

/// The plain-language detail every core error carries.
func plainDetail(_ error: Error) -> String {
    switch error as? MobileError {
    case .Invalid(let d), .Link(let d), .Unpaired(let d), .Wake(let d), .Cancelled(let d), .Denied(let d),
         .Expired(let d), .Offline(let d), .Unavailable(let d): return d
    default: return "Couldn't reach your computer."
    }
}

/// One voice turn at a time: after the wake phrase, capture the request
/// (endpointed in the Rust core), send it, and play the reply clip by clip.
/// A new wake phrase or Stop cancels the turn in progress. Request audio is
/// kept in memory only and dropped once sent. Thread-safe: audio arrives on
/// the capture thread, UI updates go to `ui`.
final class VoiceTurns: @unchecked Sendable {
    private let client: VoiceTurnClient
    private let sink: ReplySink
    private let ui: @Sendable (VoiceUi) -> Void
    private let lock = NSLock()
    private var capture: RequestCapture?
    private var requestId: String?
    private var replyId: String?
    private var replyText = ""
    private var hasReplyAudio = false

    init(client: VoiceTurnClient, sink: ReplySink, ui: @escaping @Sendable (VoiceUi) -> Void) {
        self.client = client
        self.sink = sink
        self.ui = ui
    }

    var listening: Bool { lock.withLock { capture != nil } }

    /// A request is being sent or its reply is still arriving.
    var busy: Bool { lock.withLock { requestId != nil } }

    /// Once a reply has started, a gap between streamed clips is still part of that reply.
    func interruptionReplyID(playing: Bool) -> String? {
        lock.withLock {
            guard hasReplyAudio, let replyId, playing || requestId == replyId else { return nil }
            return replyId
        }
    }

    /// The wake phrase was heard: start capturing the request.
    func wake() {
        lock.withLock {
            cancelCurrent()
            capture = RequestCapture()
        }
        ui(.listening)
    }

    /// Microphone audio after the wake phrase, at the hardware rate.
    func feed(samples: [Float], rate: UInt32) {
        guard let current = lock.withLock({ capture }) else { return }
        guard let state = try? current.pushSamples(samples: samples, rate: rate) else { return }
        lock.lock()
        guard capture === current else { lock.unlock(); return }
        switch state {
        case .done, .tooLong:
            capture = nil
            let pcm = current.takePcm16()
            let id = newRequestId()
            beginReply(id)
            lock.unlock()
            send(pcm, id: id)
        case .noSpeech:
            capture = nil
            lock.unlock()
            ui(.nothingHeard("I didn't hear a request."))
        default:
            lock.unlock()
        }
    }

    /// Call with the lock held.
    private func beginReply(_ id: String) {
        requestId = id
        replyId = id
        replyText = ""
        hasReplyAudio = false
    }

    private func send(_ pcm16: Data, id: String, previous: String? = nil) {
        guard isCurrent(id) else { return }
        ui(.sending)
        let listener = Listener(owner: self, id: id)
        Task.detached { [client, weak self] in
            var outcome: VoiceUi
            do {
                try await client.ensureConnected()
                guard self?.isCurrent(id) == true else { return }
                let result: VoiceTurnResult
                if let previous {
                    result = try await client.replace(previous: previous, id: id, pcm: pcm16, listener: listener)
                } else {
                    result = try await client.turn(requestId: id, pcm16: pcm16, listener: listener)
                }
                if !result.cancelled && result.heard.isEmpty {
                    outcome = .nothingHeard("I didn't hear a request. Tap and try speaking again.")
                } else {
                    outcome = .finished(cancelled: result.cancelled, hasReply: !result.reply.isEmpty)
                }
            } catch {
                outcome = .failed(plainDetail(error))
            }
            guard let self else { return }
            let current = self.lock.withLock {
                guard self.requestId == id else { return false }
                self.requestId = nil
                return true
            }
            if current { self.ui(outcome) }
        }
    }

    private func isCurrent(_ id: String) -> Bool { lock.withLock { requestId == id } }

    fileprivate func deliver(_ id: String, _ action: () -> Void) {
        if isCurrent(id) { action() }
    }

    func interrupt(_ pcm: Data, previous: String, allowed: @Sendable () -> Bool) async {
        let spoken = lock.withLock { replyId == previous ? replyText : nil }
        guard let spoken, !spoken.isEmpty, allowed() else { return }
        let id = newRequestId()
        guard let decision = try? await client.probeInterrupt(id: id, pcm: pcm, reply: spoken),
              decision != .ignore else { return }
        let applied = lock.withLock {
            guard replyId == previous, allowed() else { return false }
            replyId = nil
            replyText = ""
            hasReplyAudio = false
            requestId = nil
            sink.stopAll()
            if decision == .replace { beginReply(id) }
            return true
        }
        guard applied else { return }
        if decision == .stop {
            Task.detached { [client] in await client.cancel(requestId: previous) }
            ui(.finished(cancelled: true, hasReply: false))
        } else {
            send(pcm, id: id, previous: previous)
        }
    }

    /// Stop: drop the capture, stop playback, and cancel the turn there too.
    func stop() {
        lock.withLock { cancelCurrent() }
    }

    /// Call with the lock held.
    private func cancelCurrent() {
        capture = nil
        sink.stopAll()
        let previous = replyId
        replyId = nil
        replyText = ""
        hasReplyAudio = false
        requestId = nil
        guard let id = previous else { return }
        Task.detached { [client] in await client.cancel(requestId: id) }
    }

    private final class Listener: VoiceReplyListener, @unchecked Sendable {
        weak var owner: VoiceTurns?
        let id: String
        init(owner: VoiceTurns, id: String) { self.owner = owner; self.id = id }
        func heard(text: String) { owner?.deliver(id) { owner?.ui(.heard(text)) } }
        func replyText(text: String) {
            guard let owner else { return }
            let current = owner.lock.withLock {
                guard owner.requestId == id else { return false }
                owner.replyText = String((owner.replyText + " " + text).suffix(3000))
                return true
            }
            if current { owner.ui(.replying(text)) }
        }
        func replyClip(clip: UInt32, mime: String, audio: Data) {
            guard let owner else { return }
            owner.lock.withLock {
                guard owner.requestId == id else { return }
                owner.hasReplyAudio = true
                owner.sink.play(clip: clip, mime: mime, audio: audio)
            }
        }
        func reconnecting(attempt: UInt32) { owner?.deliver(id) { owner?.ui(.reconnecting(attempt)) } }
    }
}

/// Plays reply clips one after another from memory (nothing is written to
/// storage). In silent test mode it never plays; it only counts clips.
final class ReplyPlayer: NSObject, ReplySink, AVAudioPlayerDelegate, @unchecked Sendable {
    private let silent: Bool
    private var queue: [Data] = []
    private var player: AVAudioPlayer?
    private(set) var clipsReceived = 0
    /// True when a reply starts sounding, false once it has finished or stopped.
    var onPlaying: ((Bool) -> Void)?
    private let state = NSLock()
    private var audible = false
    private var pending = 0
    /// A reply is sounding or has a clip queued for the main thread.
    var playing: Bool { state.withLock { audible || pending > 0 } }

    init(silent: Bool) { self.silent = silent }

    private func sounding(_ active: Bool) {
        let changed = state.withLock { () -> Bool in defer { audible = active }; return audible != active }
        if changed { onPlaying?(active) }
    }

    func play(clip: UInt32, mime: String, audio: Data) {
        state.withLock { pending += 1 }
        DispatchQueue.main.async { [self] in
            clipsReceived += 1
            if !silent {
                queue.append(audio)
                if player == nil { next() }
            }
            let drained = state.withLock { () -> Bool in
                pending -= 1
                return pending == 0 && !audible
            }
            if drained { onPlaying?(false) }
        }
    }

    func stopAll() {
        DispatchQueue.main.async { [self] in
            queue.removeAll()
            player?.stop()
            player = nil
            sounding(false)
        }
    }

    private func next() {
        player = nil
        while !queue.isEmpty {
            let audio = queue.removeFirst()
            // A clip that can't play is skipped, not fatal to the reply.
            if let p = try? AVAudioPlayer(data: audio) {
                p.delegate = self
                player = p
                if p.play() {
                    sounding(true)
                    return
                }
            }
        }
        sounding(false)
    }

    func audioPlayerDidFinishPlaying(_ p: AVAudioPlayer, successfully: Bool) {
        DispatchQueue.main.async { [self] in if player === p { next() } }
    }
}
