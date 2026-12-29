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
    private var taps: [DeliveredPush] = []
    private var arrivals: [String] = []
    private let center = PushCenter.shared

    override func setUp() async throws {
        connect(center)
    }

    override func tearDown() async throws {
        center.connect(token: { _ in }, failed: {}, arrived: { _ in false }, tapped: { _ in })
    }

    private func connect(_ platform: any PushPlatform) {
        platform.connect(
            token: { [weak self] in self?.given.append($0.hex) }, failed: { [weak self] in self?.failures += 1 },
            arrived: { [weak self] in
                self?.arrivals.append($0)
                return $0.contains("yes")
            },
            tapped: { [weak self] in self?.taps.append($0) })
    }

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

    /// The tap that starts the app comes to nobody else.
    func testTheAppHearsOfTapsAndArrivals() async throws {
        XCTAssertTrue(center.isListening)
    }

    /// As Apple's service gives it: a string of JSON inside, numbers, lists.
    func testWhatANotificationHoldsGoesOnAsJSON() async throws {
        let userInfo: [AnyHashable: Any] = [
            "aps": ["alert": ["title": "#garden", "body": "Leo: \u{201C}ü\u{201D} / 1"], "badge": 3, "args": ["a"]],
            "ejson": #"{"host":"https://chat.example.com/","rid":"r1"}"#,
            "userId": "u1",
            "notId": 7,
        ]
        let json = PushCenter.json(userInfo)
        let read = try JSONSerialization.jsonObject(with: Data(json.utf8))
        XCTAssertEqual(read as? NSDictionary, userInfo as NSDictionary)
        // What JSON cannot say makes an exception where it is not asked for first.
        for other in [["a": Date.now], ["a": Double.nan], [1: "a"], ["a": Data()]] as [[AnyHashable: Any]] {
            XCTAssertEqual(PushCenter.json(other), "{}")
        }
        XCTAssertEqual(PushCenter.json([:]), "{}")
    }

    func testATapGoesOnOnce() async throws {
        let date = Date(timeIntervalSince1970: 1_000)
        center.opened("tap", date, ["userId": "u1"])
        center.opened("tap", date, ["userId": "u1"])
        XCTAssertEqual(taps.map(\.id), ["tap"])
        XCTAssertEqual(taps.first?.date, date)
        XCTAssertEqual(taps.first?.userInfo, #"{"userId":"u1"}"#)
        center.opened("tap", date + 1, [:])
        XCTAssertEqual(taps.count, 2)
    }

    func testAnArrivalIsAnswered() async throws {
        let shown = [await center.arrives(["a": "yes"]), await center.arrives(["a": "no"])]
        XCTAssertEqual(shown, [true, false])
        XCTAssertEqual(arrivals, [#"{"a":"yes"}"#, #"{"a":"no"}"#])
    }

    func testTheFileOfTheWalks() async throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: url) }
        XCTAssertEqual(LaunchOptions(["RUSTKET_UI_PUSH_LOG": url.path]).pushLog?.path, url.path)
        XCTAssertNil(LaunchOptions([:]).pushLog)
        // The app started twice.
        for line in ["tapped", "arrived silent"] { try XCTUnwrap(PushFile(url)).write(line) }
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8), "tapped\narrived silent\n")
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
            connect(made)
            made.register()
            try await waitUntil("the answer") { self.given.count + self.failures == 1 }
            XCTAssertEqual(given.first, token)
        }
        XCTAssertEqual(real.registered, 0)
        // All but the answer is the system's.
        real.tap(DeliveredPush(id: "1", date: .now, userInfo: "{}"))
        XCTAssertEqual(taps.count, 1)
        let isShown = await real.arrive("yes")
        XCTAssertTrue(isShown)
        // The simulator's build says which of Apple's two services it would belong to.
        XCTAssertEqual(
            Bundle.main.object(forInfoDictionaryKey: "RustketPushEnvironment") as? String, "development")
    }
}
