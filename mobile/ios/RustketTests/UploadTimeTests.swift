import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The time in which files go on behind another app.
@MainActor
final class UploadTimeTests: XCTestCase {
    private final class Phone {
        var ended: [Int] = []
        var over: [@MainActor @Sendable () -> Void] = []
        var isOut = false

        @MainActor
        var calls: SystemTime.Calls {
            SystemTime.Calls(
                start: {
                    guard !self.isOut else { return .invalid }
                    self.over.append($0)
                    return UIBackgroundTaskIdentifier(rawValue: self.over.count)
                }, end: { self.ended.append($0.rawValue) })
        }
    }

    private final class Uploads: UploadsUnderWay {
        var hasUploads = true
        /// Of those that nobody has stopped.
        var waiting = 0
        private var gate = Gate()

        func uploadsAreOver() async {
            guard hasUploads else { return }
            waiting += 1
            await gate.pass()
            waiting -= 1
        }

        func end() {
            hasUploads = false
            gate.open()
            gate = Gate()
        }
    }

    private let phone = Phone()
    private let uploads = Uploads()
    private lazy var time = UploadTime(phone.calls)

    /// Only bounds the time in which nothing more may end.
    private func settle() async throws { try await Task.sleep(for: .milliseconds(100)) }

    func testTheFilesAreOverFirst() async throws {
        time.away(uploads)
        try await waitUntil("it waits") { self.uploads.waiting == 1 }
        XCTAssertEqual(phone.ended, [])
        uploads.end()
        try await waitUntil("the end") { self.phone.ended == [1] }
        phone.over[0]()
        time.back()
        XCTAssertEqual(phone.ended, [1], "ended twice")
    }

    func testTheSystemTakesTheTimeBackFirst() async throws {
        time.away(uploads)
        try await waitUntil("it waits") { self.uploads.waiting == 1 }
        phone.over[0]()
        XCTAssertEqual(phone.ended, [1], "not in the system's own call")
        uploads.end()
        time.back()
        try await settle()
        XCTAssertEqual(phone.ended, [1], "ended twice")
    }

    func testBackInFrontAndAwayAgain() async throws {
        time.away(uploads)
        try await waitUntil("it waits") { self.uploads.waiting == 1 }
        time.back()
        XCTAssertEqual(phone.ended, [1])
        time.away(uploads)
        time.away(uploads)
        XCTAssertEqual(phone.over.count, 2, "one for each way out")
        // Those of the first way end nothing of the second.
        phone.over[0]()
        XCTAssertEqual(phone.ended, [1])
        uploads.end()
        try await waitUntil("the end") { self.phone.ended == [1, 2] }
        try await settle()
        XCTAssertEqual(phone.ended, [1, 2])
    }

    func testNothingIsAskedForWithoutFiles() {
        uploads.hasUploads = false
        time.away(uploads)
        time.back()
        XCTAssertTrue(phone.over.isEmpty)
        XCTAssertEqual(phone.ended, [])
    }

    func testAPhoneWithoutTimeToGive() async throws {
        phone.isOut = true
        time.away(uploads)
        uploads.end()
        time.back()
        try await settle()
        XCTAssertEqual(phone.ended, [])
    }
}
