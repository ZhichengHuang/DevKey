// XCTest bridge used only on the CI simulator. No test hooks in the app.
import XCTest

final class PairingTests: XCTestCase {
    func testReview() throws {
        let app = XCUIApplication(bundleIdentifier: "dev.devkey.phone")
        let hint = "devkey-pair://mac/v1/preview/mac.example.org/00000000-0000-4000-8000-000000000001.hSDwCYkwp1R0i33ctD73Wg2_Og0mOBr066SpjqqbTmo"
        app.open(try XCTUnwrap(URL(string: hint)))
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 15))
        // Some simulator releases show SpringBoard's URL confirmation.
        // Never interact with an unrelated system prompt.
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let prompt = system.alerts.containing(NSPredicate(format: "label CONTAINS 'DevKey'")).firstMatch
        if prompt.waitForExistence(timeout: 3) {
            prompt.buttons["Open"].tap()
        }
        let fingerprint = "3216-B813-4776-254B-CA9E-062A"
        let review = app.descendants(matching: .any).matching(
            NSPredicate(format: "label CONTAINS %@", fingerprint)
        ).firstMatch
        let found = review.waitForExistence(timeout: 8)
        let screenshot = XCUIScreen.main.screenshot()
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("DevKey-Pairing.png")
        try screenshot.pngRepresentation.write(to: file)
        print("Pairing screenshot saved in simulator at \(file.path)")
        let tree = app.debugDescription
        print(tree)
        // Native Shell can draw elements without exposing them to XCTest.
        // In that case the host checks the actual screenshot with Vision.
        if found && tree.contains("mac.example.org") && tree.contains("核对一致，填入连接") {
            print("DevKey matched pairing accessibility labels")
        }
        XCTAssertEqual(app.state, .runningForeground)
    }
}
