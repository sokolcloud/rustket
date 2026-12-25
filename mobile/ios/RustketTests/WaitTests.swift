import XCTest

/// `waitUntil` itself.
@MainActor
final class WaitTests: XCTestCase {
    private var isDone = false

    private func stop() { Thread.sleep(forTimeInterval: 1) }

    func testAStopOfTheMainThreadIsNotWaited() async throws {
        Task {
            stop()
            // Only now anybody can go on.
            try? await Task.sleep(for: .milliseconds(50))
            isDone = true
        }
        try await waitUntil("what comes after the stop", timeout: 0.5) { isDone }
    }

    func testAWaitForNothingEnds() async throws {
        XCTExpectFailure("it fails the test, too")
        do {
            try await waitUntil("nothing", timeout: 0.1) { false }
            XCTFail("it held")
        } catch is TimedOut {}
    }
}
