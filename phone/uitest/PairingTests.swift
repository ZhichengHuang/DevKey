// Standalone XCTest driver for the simulator. No test hooks in the app.
import XCTest

final class PairingTests: XCTestCase {
    @MainActor
    func testReview() throws {
        let hint = "devkey-pair://mac/v1/preview/mac.example.org/00000000-0000-4000-8000-000000000001.hSDwCYkwp1R0i33ctD73Wg2_Og0mOBr066SpjqqbTmo"
        // Deliver through iOS. XCUIApplication.open also waits on the
        // target process's accessibility service, which may be unavailable.
        XCUIDevice.shared.system.open(try XCTUnwrap(URL(string: hint)))
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let prompt = system.alerts.containing(NSPredicate(format: "label CONTAINS 'DevKey'")).firstMatch
        if prompt.waitForExistence(timeout: 8) {
            prompt.buttons["Open"].tap()
        }
        sleep(5)
        let screen = XCUIScreen.main.screenshot()
        let screenshot = XCTAttachment(screenshot: screen)
        screenshot.name = "DevKey-Pairing"
        screenshot.lifetime = .keepAlways
        add(screenshot)
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("DevKey-Pairing.png")
        try screen.pngRepresentation.write(to: file)
        print("Pairing screenshot saved in simulator at \(file.path)")
    }
}
