import AVFoundation

/// Microphone capture for wake detection. It never plays audio. In silent
/// test mode it never touches the audio session or the microphone at all.
final class AudioCapture {
    private let engine = AVAudioEngine()
    private(set) var isRunning = false
    let silent: Bool
    var onSamples: (([Float], UInt32) -> Void)?
    var onInterruption: ((Bool, Bool) -> Void)?

    init(silent: Bool) {
        self.silent = silent
        if !silent {
            NotificationCenter.default.addObserver(self, selector: #selector(interrupted(_:)),
                                                   name: AVAudioSession.interruptionNotification, object: nil)
        }
    }

    static var permitted: Bool { AVAudioApplication.shared.recordPermission == .granted }

    /// Ask for the microphone only from a user action, never unattended.
    static func requestPermission() async -> Bool {
        await AVAudioApplication.requestRecordPermission()
    }

    func start(echoCancellation: Bool = false) throws {
        guard !silent, !isRunning, AudioCapture.permitted else { return }
        let session = AVAudioSession.sharedInstance()
        // Voice processing (echo cancellation) for later reply playback; the
        // `audio` background mode keeps recording through lock.
        try session.setCategory(.playAndRecord, mode: .voiceChat, options: [.allowBluetoothHFP, .defaultToSpeaker])
        try session.setActive(true)
        let input = engine.inputNode
        if echoCancellation && !input.isVoiceProcessingEnabled {
            try input.setVoiceProcessingEnabled(true)
        }
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else {
            throw CaptureError.noInput
        }
        input.installTap(onBus: 0, bufferSize: AVAudioFrameCount(format.sampleRate / 50), format: format) { [weak self] buffer, _ in
            guard let channel = buffer.floatChannelData?[0] else { return }
            let samples = Array(UnsafeBufferPointer(start: channel, count: Int(buffer.frameLength)))
            self?.onSamples?(samples, UInt32(format.sampleRate))
        }
        do {
            try engine.start()
            isRunning = true
        } catch {
            input.removeTap(onBus: 0)
            throw error
        }
    }

    func stop(deactivateSession: Bool = true) {
        guard isRunning else { return }
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
        if deactivateSession {
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        }
        isRunning = false
    }

    @objc private func interrupted(_ note: Notification) {
        guard let raw = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
              let type = AVAudioSession.InterruptionType(rawValue: raw) else { return }
        switch type {
        case .began:
            onInterruption?(true, false)
        case .ended:
            let options = (note.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt).map(AVAudioSession.InterruptionOptions.init) ?? []
            onInterruption?(false, options.contains(.shouldResume))
        @unknown default:
            break
        }
    }
}

private enum CaptureError: Error { case noInput }

/// One echo-cancelled candidate at a time. The input callback never waits on
/// the paired computer, and discards samples collected during recognition.
final class ReplyInterruptionCapture: @unchecked Sendable {
    private let lock = NSLock()
    private var capture: RequestCapture?
    private var replyID: String?
    private var pending: RequestCapture?
    private var epoch = 0

    var isProbing: Bool { lock.withLock { pending != nil } }

    func begin(replyID: String) {
        lock.withLock {
            if self.replyID != replyID {
                epoch &+= 1
                self.replyID = replyID
                capture = nil
            }
            if capture == nil { capture = RequestCapture.interruption() }
        }
    }

    func stop(discardPending: Bool) {
        lock.withLock {
            capture = nil
            if discardPending {
                epoch &+= 1
                replyID = nil
            }
        }
    }

    func feed(samples: [Float], rate: UInt32, turns: VoiceTurns, finished: @escaping @Sendable () -> Void) {
        let candidate = lock.withLock { () -> (Int, String, Data)? in
            guard let capture, let replyID, pending == nil else { return nil }
            switch try? capture.pushSamples(samples: samples, rate: rate) {
            case .done:
                let pcm = capture.takePcm16()
                pending = capture
                return (epoch, replyID, pcm)
            case .tooLong, .noSpeech: _ = capture.takePcm16()
            default: break
            }
            return nil
        }
        guard let (requestEpoch, replyID, pcm) = candidate else { return }
        Task.detached { [self] in
            await turns.interrupt(pcm, previous: replyID) { self.lock.withLock { self.epoch == requestEpoch } }
            lock.withLock { pending = nil }
            finished()
        }
    }
}
