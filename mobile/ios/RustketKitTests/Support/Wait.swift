import Foundation

@testable import RustketKit

struct TimedOut: Error, CustomStringConvertible {
    let what: String
    var description: String { "timed out waiting: \(what)" }
}

/// Waits until `condition` holds; throws after `timeout` seconds, which ends the test. `what` is read
/// only then, so it can tell how things stand.
@MainActor
func waitUntil(
    _ what: @autoclosure @MainActor () -> String, timeout: TimeInterval = 10, _ condition: @MainActor () -> Bool
) async throws {
    let end = Date().addingTimeInterval(timeout)
    while !condition() {
        guard Date() < end else { throw TimedOut(what: what()) }
        try await Task.sleep(nanoseconds: 5_000_000)
    }
}

/// A window in which something must not happen; correct code passes at any speed.
func quietWindow(_ seconds: TimeInterval = 0.5) async throws {
    try await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
}

/// `close()` of the app with a timeout: one that never returns fails the test, not hangs it. Longer
/// than the core's own limit for a request, which it may have to wait for.
@MainActor
func closeInTime(_ app: AppModel) async throws {
    try await FakeLife.returns("the close", timeout: 30) { await app.close() }
}
