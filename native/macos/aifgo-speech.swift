// 在本機把麥克風的聲音轉成有時間的文字，逐行輸出 JSON。錄音不會存檔，也不會離開這台電腦。
//
//   aifgo-speech               從麥克風收音，stdin 關閉時結束
//   aifgo-speech --file a.wav  辨識音檔（測試用）

import AVFoundation
import Foundation
import Speech

let vocabulary = [
  "從者", "寶具", "禮裝", "助戰", "御主", "御主技能", "令咒", "換人", "充能", "指令卡", "周回",
  "一號從者", "二號從者", "三號從者", "第一波", "第二波", "第三波", "前排", "後排", "敵人", "小怪",
  "紅卡", "藍卡", "綠卡", "Buster", "Arts", "Quick", "NP", "概念禮裝", "孔明", "術師", "騎階",
]

let outputLock = NSLock()

func emit(_ fields: [String: Any]) {
  guard var line = try? JSONSerialization.data(withJSONObject: fields) else { return }
  line.append(0x0A)
  outputLock.withLock { FileHandle.standardOutput.write(line) }
}

struct Failure: Error { let message: String }

/// 依停頓與句號切成短句，讓每句話的時間能對上操作。
func emitSentences(_ text: AttributedString) {
  var words = ""
  var start = 0.0
  var end = 0.0
  func flush() {
    let t = words.trimmingCharacters(in: .whitespacesAndNewlines)
    if t.contains(where: { $0.isLetter || $0.isNumber }) {
      emit(["type": "text", "start": start, "end": end, "text": t])
    }
    words = ""
  }
  for run in text.runs {
    let piece = String(text[run.range].characters)
    if let r = run.audioTimeRange {
      if !words.isEmpty && r.start.seconds - end > 0.8 { flush() }
      if words.isEmpty { start = r.start.seconds }
      end = r.end.seconds
    }
    words += piece
    if let last = piece.last, "。？！?!".contains(last) { flush() }
  }
  flush()
}

final class Microphone {
  private let engine = AVAudioEngine()

  /// 轉成辨識器要的格式後送出。
  func start(format: AVAudioFormat, onBuffer: @escaping (AVAudioPCMBuffer) -> Void) throws {
    let input = engine.inputNode
    let source = input.outputFormat(forBus: 0)
    guard source.sampleRate > 0, let converter = AVAudioConverter(from: source, to: format) else {
      throw Failure(message: "找不到可用的麥克風")
    }
    input.installTap(onBus: 0, bufferSize: 4096, format: source) { buffer, _ in
      let ratio = format.sampleRate / source.sampleRate
      let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 64
      guard let out = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: capacity) else { return }
      var used = false
      var error: NSError?
      converter.convert(to: out, error: &error) { _, status in
        status.pointee = used ? .noDataNow : .haveData
        used = true
        return buffer
      }
      if error == nil && out.frameLength > 0 { onBuffer(out) }
    }
    try engine.start()
  }

  func stop() {
    engine.inputNode.removeTap(onBus: 0)
    engine.stop()
  }
}

func run() async throws {
  let args = CommandLine.arguments
  let file = args.firstIndex(of: "--file").flatMap { args.indices.contains($0 + 1) ? args[$0 + 1] : nil }

  guard let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: "zh-TW")) else {
    throw Failure(message: "這台 Mac 不支援中文離線語音辨識")
  }
  let transcriber = SpeechTranscriber(
    locale: locale, transcriptionOptions: [], reportingOptions: [], attributeOptions: [.audioTimeRange])
  if let request = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
    emit(["type": "status", "message": "第一次使用，正在下載中文語音辨識模型…"])
    try await request.downloadAndInstall()
  }
  let analyzer = SpeechAnalyzer(modules: [transcriber])
  let context = AnalysisContext()
  context.contextualStrings[.general] = vocabulary
  try await analyzer.setContext(context)

  let results = Task {
    for try await r in transcriber.results { emitSentences(r.text) }
  }

  if let file {
    let audio = try AVAudioFile(forReading: URL(fileURLWithPath: file))
    emit(["type": "ready"])
    if let end = try await analyzer.analyzeSequence(from: audio) {
      try await analyzer.finalizeAndFinish(through: end)
    } else {
      await analyzer.cancelAndFinishNow()
    }
  } else {
    guard await AVCaptureDevice.requestAccess(for: .audio) else {
      throw Failure(message: "沒有麥克風權限，請到「系統設定 → 隱私權與安全性 → 麥克風」允許")
    }
    guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber]) else {
      throw Failure(message: "語音辨識模型無法使用")
    }
    let (stream, input) = AsyncStream<AnalyzerInput>.makeStream()
    try await analyzer.start(inputSequence: stream)
    let mic = Microphone()
    var ready = false
    try mic.start(format: format) { buffer in
      if !ready {
        ready = true
        emit(["type": "ready"])
      }
      input.yield(AnalyzerInput(buffer: buffer))
    }
    // 主程式關閉 stdin（或結束）時停止
    await withCheckedContinuation { done in
      Thread.detachNewThread {
        while !FileHandle.standardInput.availableData.isEmpty {}
        done.resume()
      }
    }
    mic.stop()
    input.finish()
    try await analyzer.finalizeAndFinishThroughEndOfInput()
  }
  try await results.value
}

@main struct Main {
  static func main() async {
    do {
      try await run()
    } catch {
      let message = (error as? Failure)?.message ?? "語音辨識失敗：\(error.localizedDescription)"
      emit(["type": "error", "message": message])
      exit(1)
    }
  }
}
