// Silent QA worker. A single resident synthesiser returns mono PCM over stdout.
import Foundation
import AVFoundation

guard let voice = AVSpeechSynthesisVoice.speechVoices().first(where: {
    $0.name == "Samantha" && $0.language == "en-US" && $0.quality == .default
}) else { exit(2) }

let synth = AVSpeechSynthesizer()
while let line = readLine() {
    let text = try JSONDecoder().decode(String.self, from: Data(line.utf8))
    guard !text.isEmpty, text.utf8.count <= 4096 else { exit(3) }
    let utterance = AVSpeechUtterance(string: text)
    utterance.voice = voice
    let done = DispatchSemaphore(value: 0)
    synth.write(utterance) { buffer in
        guard let pcm = buffer as? AVAudioPCMBuffer else { exit(4) }
        let frames = Int(pcm.frameLength)
        guard frames > 0 else {
            FileHandle.standardOutput.write(Data(count: 8))
            done.signal()
            return
        }
        guard let samples = pcm.floatChannelData, pcm.format.channelCount == 1 else { exit(5) }
        let header: [UInt32] = [UInt32(pcm.format.sampleRate), UInt32(frames)]
        header.withUnsafeBytes { FileHandle.standardOutput.write(Data($0)) }
        FileHandle.standardOutput.write(Data(bytes: samples[0], count: frames * 4))
    }
    let deadline = Date().addingTimeInterval(15)
    while done.wait(timeout: .now()) != .success {
        if Date() > deadline { exit(6) }
        RunLoop.current.run(until: Date().addingTimeInterval(0.005))
    }
}
