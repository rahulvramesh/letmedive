// Letmedive's ear. It streams the microphone into Apple's on-device speech
// recognizer (SpeechAnalyzer) and reports words while you are still talking.
// Rust links this file as a static library and calls `ear_start` and
// `ear_stop`; every event comes back as one JSON line through the callback.
//
// On a Mac that can't run on-device recognition (older macOS, or the speech
// model can't be downloaded), it keeps listening, finds where each spoken
// phrase starts and ends, and hands Rust the phrase as 16 kHz WAV so a cloud
// model can transcribe it.
//
// Events: engine, note, level, speech, partial, final, utterance, error, stopped.

import AVFoundation
import Foundation
import Speech

public typealias EarCallback = @convention(c) (UnsafePointer<CChar>?) -> Void

private let lock = NSLock()
private var current: Ear?

/// Starts listening. `options` is JSON: {"locale": "en-US", "engine": "auto" | "apple" | "cloud"}.
@_cdecl("ear_start")
public func ear_start(_ options: UnsafePointer<CChar>?, _ callback: EarCallback) {
    let raw = options.map { String(cString: $0) } ?? "{}"
    let opts = (try? JSONSerialization.jsonObject(with: Data(raw.utf8))) as? [String: Any] ?? [:]
    let ear = Ear(callback: callback)
    lock.lock()
    let old = current
    current = ear
    lock.unlock()
    old?.stop()
    Task { await ear.run(opts) }
}

/// Stops listening; the last words still arrive, then `stopped`.
// Microphone permission, for the settings window: AVAuthorizationStatus as
// a number (0 not asked, 1 restricted, 2 denied, 3 allowed), and asking.
@_cdecl("ear_mic_status")
public func earMicStatus() -> Int32 {
    Int32(AVCaptureDevice.authorizationStatus(for: .audio).rawValue)
}

@_cdecl("ear_mic_request")
public func earMicRequest() {
    AVCaptureDevice.requestAccess(for: .audio) { _ in }
}

@_cdecl("ear_stop")
public func ear_stop() {
    lock.lock()
    let ear = current
    current = nil
    lock.unlock()
    ear?.stop()
}

private protocol Recognizer: AnyObject {
    var name: String { get }
    func feed(_ buffer: AVAudioPCMBuffer)
    func finish() async
}

private struct EarError: LocalizedError {
    let errorDescription: String?
    init(_ text: String) { errorDescription = text }
}

private final class Ear: @unchecked Sendable {
    let callback: EarCallback
    let state = NSLock()
    var stopped = false
    var engine: AVAudioEngine?
    var recognizer: Recognizer?
    var lastLevel = Date.distantPast

    init(callback: EarCallback) { self.callback = callback }

    func emit(_ event: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: event),
              let line = String(data: data, encoding: .utf8) else { return }
        line.withCString { callback($0) }
    }

    func run(_ opts: [String: Any]) async {
        let locale = (opts["locale"] as? String).map(Locale.init(identifier:)) ?? Locale.current
        let choice = (opts["engine"] as? String) ?? "auto"
        var recognizer: Recognizer?
        if choice != "cloud" {
            if #available(macOS 26, *) {
                do {
                    recognizer = try await AppleRecognizer.make(locale: locale, emit: emit)
                } catch {
                    emit(["t": "note", "msg": "On-device speech unavailable: \(error.localizedDescription)"])
                }
            } else {
                emit(["t": "note", "msg": "On-device speech needs macOS 26"])
            }
        }
        if recognizer == nil && choice == "apple" {
            emit(["t": "error", "msg": "On-device speech recognition isn't available on this Mac"])
            emit(["t": "stopped"])
            return
        }
        let chosen = recognizer ?? PhraseDetector(emit: emit)

        let engine = AVAudioEngine()
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else {
            emit(["t": "error", "msg": "No microphone"])
            emit(["t": "stopped"])
            return
        }
        state.lock()
        if stopped {
            state.unlock()
            await chosen.finish()
            emit(["t": "stopped"])
            return
        }
        self.engine = engine
        self.recognizer = chosen
        state.unlock()

        input.installTap(onBus: 0, bufferSize: 1024, format: format) { [weak self] buffer, _ in
            self?.heard(buffer, by: chosen)
        }
        engine.prepare()
        do {
            try engine.start()
        } catch {
            emit(["t": "error", "msg": "Microphone: \(error.localizedDescription)"])
            stop()
            return
        }
        emit(["t": "engine", "name": chosen.name])
    }

    func heard(_ buffer: AVAudioPCMBuffer, by recognizer: Recognizer) {
        if Date().timeIntervalSince(lastLevel) > 0.05, let level = loudness(buffer) {
            lastLevel = Date()
            emit(["t": "level", "v": level])
        }
        recognizer.feed(buffer)
    }

    func stop() {
        state.lock()
        let first = !stopped
        stopped = true
        let engine = self.engine
        let recognizer = self.recognizer
        state.unlock()
        guard first, let engine, let recognizer else { return }
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
        Task {
            await recognizer.finish()
            emit(["t": "stopped"])
        }
    }
}

/// 0 for silence to 1 for loud speech, from the buffer's RMS in decibels.
private func loudness(_ buffer: AVAudioPCMBuffer) -> Double? {
    guard let data = buffer.floatChannelData, buffer.frameLength > 0 else { return nil }
    let n = Int(buffer.frameLength)
    var sum: Float = 0
    for i in 0..<n { sum += data[0][i] * data[0][i] }
    let db = 20 * log10(max(sqrt(sum / Float(n)), 1e-7))
    return Double(min(max((db + 55) / 45, 0), 1))
}

/// Converts mic buffers into another format, keeping the converter's state
/// between buffers so resampling stays continuous.
private final class Resampler {
    let target: AVAudioFormat
    var converter: AVAudioConverter?

    init(target: AVAudioFormat) { self.target = target }

    func convert(_ buffer: AVAudioPCMBuffer) -> AVAudioPCMBuffer? {
        if converter?.inputFormat != buffer.format {
            converter = AVAudioConverter(from: buffer.format, to: target)
        }
        guard let converter else { return nil }
        let ratio = target.sampleRate / buffer.format.sampleRate
        let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio + 32)
        guard let out = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else { return nil }
        var fed = false
        var error: NSError?
        converter.convert(to: out, error: &error) { _, status in
            if fed {
                status.pointee = .noDataNow
                return nil
            }
            fed = true
            status.pointee = .haveData
            return buffer
        }
        return error == nil && out.frameLength > 0 ? out : nil
    }
}

/// Apple's on-device recognizer. SpeechTranscriber is the newer, more accurate
/// model; DictationTranscriber covers Macs where it isn't supported.
@available(macOS 26, *)
private final class AppleRecognizer: Recognizer, @unchecked Sendable {
    let name: String
    let analyzer: SpeechAnalyzer
    let input: AsyncStream<AnalyzerInput>.Continuation
    let resampler: Resampler
    var reader: Task<Void, Never>?

    init(name: String, analyzer: SpeechAnalyzer, input: AsyncStream<AnalyzerInput>.Continuation, format: AVAudioFormat) {
        self.name = name
        self.analyzer = analyzer
        self.input = input
        self.resampler = Resampler(target: format)
    }

    static func make(locale: Locale, emit: @escaping ([String: Any]) -> Void) async throws -> AppleRecognizer {
        let module: any SpeechModule
        let name: String
        if SpeechTranscriber.isAvailable,
           let loc = await SpeechTranscriber.supportedLocale(equivalentTo: locale) {
            module = SpeechTranscriber(
                locale: loc, transcriptionOptions: [],
                reportingOptions: [.volatileResults, .fastResults], attributeOptions: [])
            name = "apple-speech"
        } else if let loc = await DictationTranscriber.supportedLocale(equivalentTo: locale) {
            module = DictationTranscriber(
                locale: loc, contentHints: [.shortForm], transcriptionOptions: [.punctuation],
                reportingOptions: [.volatileResults, .frequentFinalization], attributeOptions: [])
            name = "apple-dictation"
        } else {
            throw EarError("no on-device model for \(locale.identifier)")
        }
        if let request = try await AssetInventory.assetInstallationRequest(supporting: [module]) {
            emit(["t": "note", "msg": "Downloading Apple's speech model…"])
            try await request.downloadAndInstall()
        }
        guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [module]) else {
            throw EarError("no audio format for the speech model")
        }
        let analyzer = SpeechAnalyzer(modules: [module])
        try await analyzer.prepareToAnalyze(in: format)
        let (stream, input) = AsyncStream<AnalyzerInput>.makeStream()
        try await analyzer.start(inputSequence: stream)

        let recognizer = AppleRecognizer(name: name, analyzer: analyzer, input: input, format: format)
        recognizer.reader = Task {
            func report(_ final: Bool, _ text: AttributedString) {
                let words = String(text.characters).trimmingCharacters(in: .whitespacesAndNewlines)
                if final {
                    if !words.isEmpty { emit(["t": "final", "text": words]) }
                } else {
                    emit(["t": "partial", "text": words])
                }
            }
            do {
                if let m = module as? SpeechTranscriber {
                    for try await r in m.results { report(r.isFinal, r.text) }
                } else if let m = module as? DictationTranscriber {
                    for try await r in m.results { report(r.isFinal, r.text) }
                }
            } catch {
                emit(["t": "error", "msg": "Speech: \(error.localizedDescription)"])
            }
        }
        return recognizer
    }

    func feed(_ buffer: AVAudioPCMBuffer) {
        if let out = resampler.convert(buffer) {
            input.yield(AnalyzerInput(buffer: out))
        }
    }

    func finish() async {
        input.finish()
        try? await analyzer.finalizeAndFinishThroughEndOfInput()
        await reader?.value
    }
}

/// The fallback: finds where each spoken phrase starts and ends by loudness
/// against the room's noise floor, and emits the phrase as 16 kHz mono WAV.
/// At each short pause inside a phrase, such as a comma, it also emits the
/// audio so far marked partial, so the agent can start before you finish.
private final class PhraseDetector: Recognizer {
    let name = "cloud"
    let emit: ([String: Any]) -> Void
    let resampler = Resampler(
        target: AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000, channels: 1, interleaved: true)!)
    var preroll: [Int16] = []
    var phrase: [Int16] = []
    var speaking = false
    var loudMs = 0.0
    var quietMs = 0.0
    var floor: Float = 0.004
    /// Numbers phrases, and the partial snapshots within the current one.
    var index = 0
    var snapshots = 0
    var snapshotAt = 0
    /// Where a pause began; sent as a snapshot once speech resumes, so the
    /// pause that ends a phrase never sends one.
    var pausedAt: Int?

    static let prerollSamples = 16000 * 3 / 10
    static let startMs = 80.0
    static let endMs = 650.0
    /// A pause this long inside a phrase sends what was said so far.
    static let pauseMs = 200.0
    /// Speech needed since the last snapshot before sending another.
    static let snapshotSamples = 16000 / 2
    static let maxSamples = 16000 * 15

    init(emit: @escaping ([String: Any]) -> Void) { self.emit = emit }

    func feed(_ buffer: AVAudioPCMBuffer) {
        guard let out = resampler.convert(buffer), let data = out.int16ChannelData else { return }
        let samples = Array(UnsafeBufferPointer(start: data[0], count: Int(out.frameLength)))
        var sum: Float = 0
        for s in samples { sum += Float(s) * Float(s) }
        let rms = sqrt(sum / Float(max(samples.count, 1))) / 32768
        let ms = Double(samples.count) / 16.0
        let loud = rms > max(0.012, floor * 3.5)
        if !speaking {
            // The quietest recent level is the room's noise floor.
            floor = rms < floor ? rms : floor * 0.998 + rms * 0.002
            preroll.append(contentsOf: samples)
            if preroll.count > Self.prerollSamples { preroll.removeFirst(preroll.count - Self.prerollSamples) }
            loudMs = loud ? loudMs + ms : 0
            if loudMs >= Self.startMs {
                speaking = true
                quietMs = 0
                phrase = preroll
                preroll = []
                emit(["t": "speech"])
            }
            return
        }
        phrase.append(contentsOf: samples)
        let wasQuietMs = quietMs
        quietMs = loud ? 0 : quietMs + ms
        if quietMs >= Self.endMs || phrase.count >= Self.maxSamples {
            end()
        } else if wasQuietMs < Self.pauseMs && quietMs >= Self.pauseMs
                    && phrase.count - snapshotAt >= Self.snapshotSamples {
            pausedAt = phrase.count
        } else if loud, let at = pausedAt {
            pausedAt = nil
            snapshotAt = at
            emit(["t": "utterance", "wav": wav(Array(phrase[..<at])).base64EncodedString(),
                  "phrase": index, "partial": true, "k": snapshots])
            snapshots += 1
        }
    }

    func end() {
        speaking = false
        loudMs = 0
        let voiced = Double(phrase.count) / 16.0 - quietMs
        if voiced > 250 {
            emit(["t": "utterance", "wav": wav(phrase).base64EncodedString(),
                  "phrase": index, "partial": false, "k": snapshots])
        }
        index += 1
        snapshots = 0
        snapshotAt = 0
        pausedAt = nil
        phrase = []
    }

    func finish() async {
        if speaking { end() }
    }
}

private func wav(_ samples: [Int16]) -> Data {
    var d = Data()
    func u32(_ v: UInt32) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
    func u16(_ v: UInt16) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
    let bytes = UInt32(samples.count * 2)
    d.append(contentsOf: Array("RIFF".utf8)); u32(36 + bytes)
    d.append(contentsOf: Array("WAVEfmt ".utf8)); u32(16); u16(1); u16(1); u32(16000); u32(32000); u16(2); u16(16)
    d.append(contentsOf: Array("data".utf8)); u32(bytes)
    samples.withUnsafeBytes { d.append(contentsOf: $0) }
    return d
}
