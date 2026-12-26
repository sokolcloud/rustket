import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// When the strip shows, with the time handed in.
final class StripTests: XCTestCase {
    private let start = ContinuousClock.now
    private let why = ErrorInfo(kind: .network, reason: nil)
    private var revision: UInt64 = 0

    private func at(_ ms: Int64) -> ContinuousClock.Instant { start.advanced(by: .milliseconds(ms)) }

    private func state(
        _ connection: Connection, sync: SyncStatus = .idle, phase: AccountPhase = .signedIn, saved: SavedData? = nil
    ) -> AccountSnapshot {
        Records.state(phase: phase, connection: connection, sync: sync, saved: saved)
    }

    private func attempt(_ number: UInt32, _ ms: UInt64? = nil) -> AccountSnapshot {
        state(.reconnecting(attempt: number, retryInMs: ms, reason: why))
    }

    private func inFront() -> Strip {
        var strip = Strip()
        strip.scene(inFront: true, now: start)
        return strip
    }

    private func keys(_ strip: Strip, _ ms: Int64) -> [String] {
        strip.lines(now: at(ms), time: { _ in "11:04" }).map(\.text.key)
    }

    func testAMomentWithoutAConnectionDoesNotShow() {
        var strip = inFront()
        strip.show(state(.connecting), at: at(0), now: at(0))
        XCTAssertNil(strip.drawn)
        XCTAssertEqual(strip.next(after: at(0)), at(2000))
        strip.update(at(1999))
        XCTAssertNil(strip.drawn)
        strip.update(at(2000))
        XCTAssertEqual(keys(strip, 2000), ["connection.connecting"])
        XCTAssertNil(strip.next(after: at(2000)))
        strip.show(state(.online), at: at(3000), now: at(3000))
        XCTAssertNil(strip.drawn)
        XCTAssertEqual(keys(strip, 3000), [])
    }

    /// The same lines and the button, whether the next attempt is waited for or runs; also when the
    /// attempts are counted from 1 again, which alone would wait two seconds.
    func testTheStripKeepsItsLinesFromAttemptToAttempt() {
        var strip = inFront()
        func detail(_ ms: Int64) -> LocalizedText? {
            let lines = strip.lines(now: at(ms), time: { _ in "" })
            XCTAssertEqual(lines.map(\.retry), [true])
            return lines.first?.detail
        }
        strip.show(attempt(2, 800), at: at(0), now: at(0))
        XCTAssertEqual(keys(strip, 0), ["connection.reconnecting_reason"])
        XCTAssertEqual(detail(0), L10n.mobile_connection_next_attempt(count: 1))
        XCTAssertEqual(detail(800), L10n.connection_connecting)
        strip.show(attempt(2), at: at(810), now: at(810))
        XCTAssertEqual(keys(strip, 810), ["connection.reconnecting_reason"])
        XCTAssertEqual(detail(810), L10n.connection_connecting)
        strip.show(attempt(3, 4000), at: at(900), now: at(900))
        XCTAssertEqual(keys(strip, 900), ["connection.reconnecting_reason"])
        XCTAssertEqual(detail(900), L10n.mobile_connection_next_attempt(count: 4))
        strip.show(attempt(1, 2000), at: at(1000), now: at(1000))
        XCTAssertEqual(detail(1000), L10n.mobile_connection_next_attempt(count: 2))
    }

    func testTheDelayRunsFromTheFirstOfSeveralStates() {
        var strip = inFront()
        strip.show(attempt(1, 500), at: at(0), now: at(0))
        strip.show(attempt(1), at: at(1500), now: at(1500))
        XCTAssertNil(strip.drawn)
        XCTAssertEqual(strip.next(after: at(1500)), at(2000))
        // Online in between: it starts again.
        strip.show(state(.online), at: at(1600), now: at(1600))
        XCTAssertNil(strip.next(after: at(1600)))
        strip.show(state(.connecting), at: at(1700), now: at(1700))
        XCTAssertEqual(strip.next(after: at(1700)), at(3700))
    }

    func testAfterTheBackgroundItWaitsFromTheReturn() {
        var strip = inFront()
        strip.show(attempt(2), at: at(0), now: at(0))
        XCTAssertNotNil(strip.drawn)
        strip.scene(inFront: false, now: at(100))
        XCTAssertNil(strip.drawn)
        strip.show(state(.offline, phase: .suspended), at: at(200), now: at(200))
        // Nothing of ours runs in the background.
        XCTAssertNil(strip.next(after: at(200)))
        let back: Int64 = 600_000
        strip.update(at(back))
        XCTAssertNil(strip.drawn)
        strip.scene(inFront: true, now: at(back))
        XCTAssertNil(strip.drawn)
        XCTAssertEqual(strip.next(after: at(back)), at(back + 2000))
        strip.show(state(.connecting), at: at(back + 300), now: at(back + 300))
        strip.update(at(back + 1999))
        XCTAssertNil(strip.drawn)
        strip.update(at(back + 2000))
        XCTAssertEqual(keys(strip, back + 2000), ["connection.connecting"])
        // Active again without a background in between.
        strip.scene(inFront: true, now: at(back + 2100))
        XCTAssertNotNil(strip.drawn)
    }

    func testWhileHeldItNeitherComesNorGoesNorChangesItsLines() {
        var strip = inFront()
        strip.hold(true, now: at(0))
        strip.show(attempt(2, 5000), at: at(0), now: at(0))
        XCTAssertNil(strip.drawn)
        XCTAssertNil(strip.next(after: at(0)))
        strip.hold(false, now: at(100))
        XCTAssertEqual(keys(strip, 100), ["connection.reconnecting_reason"])
        strip.hold(true, now: at(200))
        strip.show(state(.connecting), at: at(300), now: at(300))
        XCTAssertEqual(keys(strip, 300), ["connection.reconnecting_reason"])
        // Only the seconds run on.
        XCTAssertEqual(strip.next(after: at(300)), at(1000))
        strip.show(state(.online), at: at(400), now: at(400))
        strip.update(at(2000))
        XCTAssertEqual(
            strip.lines(now: at(2000), time: { _ in "" }).first?.detail, L10n.mobile_connection_next_attempt(count: 3))
        strip.hold(false, now: at(2000))
        XCTAssertNil(strip.drawn)
    }

    /// The delay may end while a finger is down: let go, the strip is there at once.
    func testADelayThatEndedWhileHeld() {
        var strip = inFront()
        strip.show(state(.connecting), at: at(0), now: at(0))
        strip.hold(true, now: at(500))
        XCTAssertNil(strip.next(after: at(500)))
        strip.hold(false, now: at(2500))
        XCTAssertEqual(keys(strip, 2500), ["connection.connecting"])
    }

    func testItIsDrawnAgainWhenACountdownShowsItsNextSecond() {
        var strip = inFront()
        strip.show(attempt(2, 2500), at: at(0), now: at(100))
        func detail(_ ms: Int64) -> LocalizedText? { strip.lines(now: at(ms), time: { _ in "" }).first?.detail }
        XCTAssertEqual(detail(100), L10n.mobile_connection_next_attempt(count: 3))
        XCTAssertEqual(strip.next(after: at(100)), at(500))
        XCTAssertEqual(detail(500), L10n.mobile_connection_next_attempt(count: 2))
        XCTAssertEqual(strip.next(after: at(500)), at(1500))
        XCTAssertEqual(detail(1500), L10n.mobile_connection_next_attempt(count: 1))
        XCTAssertEqual(strip.next(after: at(1500)), at(2500))
        XCTAssertEqual(detail(2500), L10n.connection_connecting)
        XCTAssertNil(strip.next(after: at(2500)))
        // The nearer of two.
        let sync = SyncStatus.retrying(attempt: 1, retryInMs: 3200, error: why)
        strip.show(
            state(.reconnecting(attempt: 2, retryInMs: 9000, reason: why), sync: sync), at: at(3000), now: at(3000))
        XCTAssertEqual(strip.next(after: at(3000)), at(3200))
        XCTAssertEqual(strip.next(after: at(3200)), at(4000))
        // Any number a server sends.
        strip.show(attempt(2, .max), at: at(5000), now: at(5000))
        XCTAssertNotNil(strip.next(after: at(5000)))
        // Nothing runs for a line without a countdown.
        strip.show(attempt(2), at: at(6000), now: at(6000))
        XCTAssertNil(strip.next(after: at(6000)))
    }

    /// The countdown runs from the state's arrival, not from when it came to be shown.
    func testTheTimesAreTheStatesOwn() {
        var strip = inFront()
        strip.show(attempt(1, 9000), at: at(0), now: at(0))
        strip.update(at(2000))
        XCTAssertEqual(
            strip.lines(now: at(2000), time: { _ in "" }).first?.detail, L10n.mobile_connection_next_attempt(count: 7))
    }

    func testSavedDataSaysWhenItWasSaved() {
        var strip = inFront()
        strip.show(state(.offline, saved: SavedData(atMs: 5)), at: at(0), now: at(0))
        let lines = strip.lines(now: at(0), time: { "at \($0)" })
        XCTAssertEqual(lines.map(\.text), [L10n.connection_offline, L10n.mobile_cache_saved_from(time: "at 5")])
        strip.show(state(.offline, saved: SavedData(atMs: nil)), at: at(0), now: at(0))
        XCTAssertEqual(keys(strip, 0), ["connection.offline", "mobile.cache.saved"])
        // Online, the first load running: not at once.
        strip.show(state(.online), at: at(10), now: at(10))
        strip.show(state(.online, saved: SavedData(atMs: 5)), at: at(20), now: at(20))
        XCTAssertNil(strip.drawn)
        strip.update(at(2020))
        XCTAssertEqual(keys(strip, 2020), ["cache.updating_from"])
    }

    /// Over a room, also when the list of rooms was live before.
    func testSavedMessagesHaveTheirWordWhileNothingIsLive() {
        var strip = inFront()
        func keys(_ ms: Int64) -> [String] {
            strip.lines(now: at(ms), savedRows: true, time: { _ in "" }).map(\.text.key)
        }
        strip.show(state(.offline), at: at(0), now: at(0))
        XCTAssertEqual(keys(0), ["connection.offline", "mobile.cache.saved"])
        strip.show(state(.connecting), at: at(10), now: at(10))
        XCTAssertEqual(keys(10), ["cache.updating"])
        // The account's own line knows since when.
        strip.show(state(.offline, saved: SavedData(atMs: 5)), at: at(20), now: at(20))
        XCTAssertEqual(keys(20), ["connection.offline", "mobile.cache.saved_from"])
        // The messages are on their way.
        strip.show(state(.online, sync: .retrying(attempt: 1, retryInMs: 500, error: why)), at: at(30), now: at(30))
        XCTAssertFalse(keys(30).contains { $0.contains("cache") })
    }

    func testTheEndOfASessionTakesItAwayAlsoWhileHeld() {
        var strip = inFront()
        strip.show(attempt(2), at: at(0), now: at(0))
        strip.hold(true, now: at(10))
        strip.drop()
        XCTAssertNil(strip.drawn)
        strip.show(state(.connecting), at: at(20), now: at(20))
        XCTAssertEqual(strip.next(after: at(20)), at(2020))
    }
}
