import XCTest

@testable import RustketApp
@testable import RustketKit

extension XCTestCase {
    /// From now on no rest of a view ends before the test moves this clock, or lets the phone's go on: on a slow machine
    /// a look "at once" comes after any rest.
    @MainActor
    func stopRests() -> ManualClock {
        let clock = ManualClock()
        RestClock.now = { clock.now }
        RestClock.wait = clock.model.wait
        addTeardownBlock { await RestClock.goOn() }
        return clock
    }
}

extension RestClock {
    static func goOn() {
        now = { .now }
        wait = { try await Task.sleep(until: $0, clock: .continuous) }
    }
}
