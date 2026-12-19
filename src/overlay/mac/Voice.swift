// One on-device utterance per shortcut. All state except the audio tap lives on
// AppKit's main thread. No Rust pointers escape into asynchronous callbacks.
import AVFoundation
import Speech

private final class Utterance {
    enum Kind: Int32 { case progress = 1, final = 2, failure = 3, audio = 4 }
    let chinese: Bool
    let local: Bool
    var samples: [Float] = []
    private var voiced = 0
    private var quiet = 0
    var update: (Kind, String)?
    var active = true
    private var recognizer: SFSpeechRecognizer?
    private var task: SFSpeechRecognitionTask?
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var engine: AVAudioEngine?
    private var silence: DispatchWorkItem?
    private var finishing = false

    init(_ chinese: Bool, _ local: Bool) {
        self.chinese = chinese
        self.local = local
    }
    private func tr(_ en: String, _ zh: String) -> String { chinese ? zh : en }

    private func fail(_ en: String, _ zh: String) {
        cancel()
        update = (.failure, tr(en, zh))
    }

    func begin() {
        guard AVCaptureDevice.default(for: .audio) != nil else {
            fail("Connect a microphone and try ⌘D again.", "未检测到麦克风。连接耳机或麦克风后再按 ⌘D。")
            return
        }
        update = (.progress, tr("Waiting for microphone access…", "等待麦克风权限…"))
        AVCaptureDevice.requestAccess(for: .audio) { [weak self] granted in
            DispatchQueue.main.async { [weak self] in
                guard let self, self.active else { return }
                guard granted else {
                    self.fail("Allow microphone access in Privacy & Security.", "请在隐私与安全性设置中允许使用麦克风。")
                    return
                }
                if self.local { self.listen() } else { self.authorizeSpeech() }
            }
        }
    }

    private func authorizeSpeech() {
        let locale = Locale(identifier: chinese ? "zh-CN" : "en-US")
        guard let speech = SFSpeechRecognizer(locale: locale), speech.supportsOnDeviceRecognition else {
            fail("Enable on-device dictation for this language in Keyboard settings.",
                 "请在系统设置的键盘选项中启用当前语言的本机听写。")
            return
        }
        recognizer = speech
        update = (.progress, tr("Waiting for speech recognition access…", "等待语音识别权限…"))
        SFSpeechRecognizer.requestAuthorization { [weak self] status in
            DispatchQueue.main.async { [weak self] in
                guard let self, self.active else { return }
                guard status == .authorized else {
                    self.fail("Allow Speech Recognition in Privacy & Security.", "请在隐私与安全性设置中允许语音识别。")
                    return
                }
                self.listen()
            }
        }
    }

    private func listen() {
        let audio = AVAudioEngine()
        let input = audio.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.channelCount > 0, format.sampleRate > 0 else {
            fail("No active microphone.", "没有可用的麦克风。")
            return
        }
        if local {
            guard let converter = MonoConverter(format) else {
                fail("Unsupported microphone format.", "麦克风音频格式不可用。")
                return
            }
            input.installTap(onBus: 0, bufferSize: 1024, format: format) { [weak self] buffer, _ in
                let chunk = converter.samples(buffer)
                DispatchQueue.main.async { [weak self] in self?.collect(chunk) }
            }
        } else {
            guard let recognizer, recognizer.isAvailable else { unavailable(); return }
            startDictation(input, format, recognizer)
        }
        engine = audio
        do {
            try audio.start()
            update = (.progress, tr("Listening…  ⌘D Finish · Esc Cancel", "正在听…  ⌘D 说完了 · Esc 取消"))
            DispatchQueue.main.asyncAfter(deadline: .now() + 20) { [weak self] in self?.finish() }
        } catch {
            fail("Couldn’t start the microphone.", "无法启动麦克风，请检查输入设备。")
        }
    }

    private func collect(_ chunk: [Float]) {
        guard active, !finishing, !chunk.isEmpty else { return }
        samples.append(contentsOf: chunk.prefix(320_000 - samples.count))
        let energy = chunk.reduce(Float(0)) { $0 + $1 * $1 } / Float(chunk.count)
        if energy > 0.000063 { // about -42 dBFS
            voiced += chunk.count
            quiet = 0
        } else {
            quiet += chunk.count
        }
        if (voiced >= 3200 && quiet >= 22_400) || samples.count == 320_000 { finish() }
    }

    private func startDictation(_ input: AVAudioInputNode, _ format: AVAudioFormat, _ recognizer: SFSpeechRecognizer) {
        let request = SFSpeechAudioBufferRecognitionRequest()
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = true
        request.contextualStrings = ["Chrome", "Google Chrome", "Bing", "百度", "谷歌浏览器"]
        self.request = request
        input.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in
            request.append(buffer)
        }
        task = recognizer.recognitionTask(with: request) { [weak self] result, error in
            let text = result?.bestTranscription.formattedString
            let final = result?.isFinal == true
            let failed = error != nil
            DispatchQueue.main.async { [weak self] in
                guard let self, self.active else { return }
                if final, let text, !text.isEmpty {
                    self.cancel()
                    self.update = (.final, text)
                } else if failed {
                    self.unavailable()
                } else if let text, !text.isEmpty, !self.finishing {
                    self.update = (.progress, self.tr("Listening · ", "正在听 · ") + text)
                    self.silence?.cancel()
                    let work = DispatchWorkItem { [weak self] in self?.finish() }
                    self.silence = work
                    DispatchQueue.main.asyncAfter(deadline: .now() + 1.5, execute: work)
                }
            }
        }
    }

    private func unavailable() {
        fail("No speech recognized. Check Dictation in Keyboard settings.",
             "未识别到语音，请检查系统设置里键盘的听写选项。")
    }

    private func stopInput() {
        silence?.cancel()
        silence = nil
        if let audio = engine {
            audio.stop()
            audio.inputNode.removeTap(onBus: 0)
            engine = nil
            request?.endAudio()
        }
    }

    func finish() {
        guard active, !finishing, engine != nil else { return }
        finishing = true
        stopInput()
        if local {
            guard voiced >= 3200 else {
                fail("No speech detected.", "没听到说话声。")
                return
            }
            update = (.audio, tr("Recognizing…", "正在识别…"))
            return
        }
        update = (.progress, tr("Recognizing…", "正在识别…"))
        DispatchQueue.main.asyncAfter(deadline: .now() + 4) { [weak self] in
            guard let self, self.active else { return }
            self.unavailable()
        }
    }

    func cancel() {
        active = false
        stopInput()
        task?.cancel()
        task = nil
        request = nil
        recognizer = nil
    }
}

// The tap owns the converter. Only mono 16 kHz floats reach the main queue.
private final class MonoConverter {
    private let converter: AVAudioConverter
    private let format: AVAudioFormat

    init?(_ input: AVAudioFormat) {
        guard let output = AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1),
              let converter = AVAudioConverter(from: input, to: output) else { return nil }
        self.converter = converter
        format = output
    }

    func samples(_ buffer: AVAudioPCMBuffer) -> [Float] {
        let frames = ceil(Double(buffer.frameLength) * 16_000 / buffer.format.sampleRate)
        guard let output = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: UInt32(frames) + 32) else { return [] }
        var supplied = false
        let status = converter.convert(to: output, error: nil) { _, state in
            if supplied { state.pointee = .noDataNow; return nil }
            supplied = true
            state.pointee = .haveData
            return buffer
        }
        guard status != .error, let data = output.floatChannelData else { return [] }
        return Array(UnsafeBufferPointer(start: data[0], count: Int(output.frameLength)))
    }
}

@_cdecl("nova_voice_copy_audio")
public func copyAudio(_ ptr: UnsafeMutableRawPointer, _ output: UnsafeMutablePointer<Float>, _ capacity: Int32) -> Int32 {
    let session = Unmanaged<Utterance>.fromOpaque(ptr).takeUnretainedValue()
    guard session.samples.count <= Int(capacity) else { return 0 }
    let count = session.samples.count
    guard count > 0 else { return 0 }
    session.samples.withUnsafeBufferPointer { output.initialize(from: $0.baseAddress!, count: count) }
    session.samples.removeAll()
    return Int32(count)
}

@_cdecl("nova_voice_start")
public func start(_ chinese: Int32, _ local: Int32) -> UnsafeMutableRawPointer {
    let session = Utterance(chinese != 0, local != 0)
    session.begin()
    return Unmanaged.passRetained(session).toOpaque()
}

@_cdecl("nova_voice_active")
public func isActive(_ ptr: UnsafeMutableRawPointer) -> Int32 {
    Unmanaged<Utterance>.fromOpaque(ptr).takeUnretainedValue().active ? 1 : 0
}

@_cdecl("nova_voice_finish")
public func finish(_ ptr: UnsafeMutableRawPointer) {
    Unmanaged<Utterance>.fromOpaque(ptr).takeUnretainedValue().finish()
}

@_cdecl("nova_voice_poll")
public func pollVoice(_ ptr: UnsafeMutableRawPointer, _ kind: UnsafeMutablePointer<Int32>) -> UnsafeMutablePointer<CChar>? {
    let session = Unmanaged<Utterance>.fromOpaque(ptr).takeUnretainedValue()
    guard let (state, text) = session.update else { return nil }
    session.update = nil
    kind.pointee = state.rawValue
    return strdup(text)
}

@_cdecl("nova_voice_release")
public func releaseVoice(_ ptr: UnsafeMutableRawPointer) {
    Unmanaged<Utterance>.fromOpaque(ptr).takeRetainedValue().cancel()
}
