// Run on macOS after XCTest. A system URL confirmation or an unrelated
// view is never sufficient evidence, even if the app is still running.
import Foundation
import Vision

let file = URL(fileURLWithPath: CommandLine.arguments[1])
func recognize(_ languages: [String]) throws -> String {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.recognitionLanguages = languages
    request.usesLanguageCorrection = false
    try VNImageRequestHandler(url: file, options: [:]).perform([request])
    let lines = (request.results ?? []).compactMap { $0.topCandidates(1).first?.string }
    print(lines.joined(separator: "\n"))
    return lines.joined().filter { !$0.isWhitespace }
}

let text = try recognize(["zh-Hans", "en-US"]) + "\n" + recognize(["en-US"])
if CommandLine.arguments.dropFirst(2).first == "build-id" {
    let digits = text.filter { $0.isNumber }
    guard digits.contains("86752463283746594765283962594837") else {
        print("Missing development build ID in the visible connection settings")
        exit(1)
    }
    print("Verified all four synthetic development build ID groups in the simulator.")
} else {
    guard text.contains("mac.example.org"),
          text.contains("3216-B813-4776-254B-CA9E-062A")
    else {
        print("Missing pairing host or fingerprint in the visible review")
        exit(1)
    }
}
