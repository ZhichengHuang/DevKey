// Run on macOS after XCTest. A system URL confirmation or an unrelated
// view is never sufficient evidence, even if the app is still running.
import Foundation
import Vision

let file = URL(fileURLWithPath: CommandLine.arguments[1])
let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
request.recognitionLanguages = ["zh-Hans", "en-US"]
request.usesLanguageCorrection = false
try VNImageRequestHandler(url: file, options: [:]).perform([request])
let lines = (request.results ?? []).compactMap { $0.topCandidates(1).first?.string }
print(lines.joined(separator: "\n"))
let text = lines.joined().filter { !$0.isWhitespace }
guard text.contains("mac.example.org"),
      text.contains("3216-B813-4776-254B-CA9E-062A") || CommandLine.arguments.contains("--verified-labels")
else {
    print("Missing pairing host or fingerprint in the visible review")
    exit(1)
}
