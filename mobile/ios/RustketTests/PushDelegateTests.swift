import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The system's answers to a registration for notifications, on their way to the app. The system itself is not asked.
@MainActor
final class PushDelegateTests: XCTestCase {
    private struct Refused: Error {}

    private var given: [String] = []
    private var failures = 0

    override func setUp() async throws {
        PushCenter.shared.connect(
            token: { [weak self] in self?.given.append($0.hex) }, failed: { [weak self] in self?.failures += 1 })
    }

    override func tearDown() async throws { PushCenter.shared.connect(token: { _ in }, failed: {}) }

    func testTheTokenGoesOnInHex() async throws {
        let app = try XCTUnwrap(UIApplication.shared.delegate)
        app.application?(
            .shared, didRegisterForRemoteNotificationsWithDeviceToken: Data((0..<32).map { $0 * 8 }))
        XCTAssertEqual(given.count, 1)
        let hex = try XCTUnwrap(given.first)
        XCTAssertEqual(hex.count, 64)
        XCTAssertTrue(hex.allSatisfy { "0123456789abcdef".contains($0) })
        XCTAssertTrue(hex.hasPrefix("00081018") && hex.hasSuffix("f0f8"))
        XCTAssertEqual(failures, 0)
    }

    func testAFailureGoesOnWithoutAWord() async throws {
        let app = try XCTUnwrap(UIApplication.shared.delegate)
        app.application?(.shared, didFailToRegisterForRemoteNotificationsWithError: Refused())
        XCTAssertEqual(failures, 1)
        XCTAssertEqual(given, [])
    }

    /// A walk gets no question of the system that it did not ask for, and never registers with Apple.
    func testAnAppWithFoldersOfItsOwnHasNoneButAMadeAnswer() async throws {
        let real = FakePush()
        func platform(_ environment: [String: String]) -> (any PushPlatform)? { LaunchOptions(environment).push(real) }
        XCTAssertTrue(platform([:]) === real)
        XCTAssertNil(platform(["RUSTKET_UI_STATE": "a"]))
        for (environment, token) in [
            (["RUSTKET_UI_PUSH_TOKEN": "00fFa1"], "00ffa1"), (["RUSTKET_UI_PUSH_TOKEN": "0g"], nil),
            (["RUSTKET_UI_PUSH_TOKEN": "abc"], nil), (["RUSTKET_UI_PUSH_FAIL": "1"], nil),
        ] as [([String: String], String?)] {
            (given, failures) = ([], 0)
            let made = try XCTUnwrap(platform(environment.merging(["RUSTKET_UI_STATE": "a"]) { $1 }))
            made.connect(
                token: { [weak self] in self?.given.append($0.hex) }, failed: { [weak self] in self?.failures += 1 })
            made.register()
            try await waitUntil("the answer") { self.given.count + self.failures == 1 }
            XCTAssertEqual(given.first, token)
        }
        XCTAssertEqual(real.registered, 0)
        // The simulator's build says which of Apple's two services it would belong to.
        XCTAssertEqual(
            Bundle.main.object(forInfoDictionaryKey: "RustketPushEnvironment") as? String, "development")
    }
}
