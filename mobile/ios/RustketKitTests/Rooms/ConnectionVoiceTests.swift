import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class ConnectionVoiceTests: XCTestCase {
    private let timeout = ErrorInfo(kind: .timeout, reason: nil)
    private var lost: AccountSnapshot { state(.reconnecting(attempt: 1, retryInMs: 1000, reason: timeout)) }
    private var connecting: AccountSnapshot { state(.connecting) }
    private var online: AccountSnapshot { state(.online) }
    private var failed: AccountSnapshot { state(.failed(error: timeout)) }
    private var suspended: AccountSnapshot { state(.offline, .suspended) }

    private func state(
        _ connection: Connection, _ phase: AccountPhase = .signedIn, revision: UInt64 = 1, saved: SavedData? = nil
    ) -> AccountSnapshot {
        Records.state(revision, phase: phase, connection: connection, saved: saved)
    }

    func testTheConnectionIsOneOfFiveKinds() async {
        let said = ConnectionSaid()
        let table: [(AccountSnapshot, ConnectionKind, String?)] = [
            (online, .online, "mobile.connection.online"), (connecting, .connecting, "connection.connecting"),
            (state(.offline), .lost, "mobile.connection.lost"), (lost, .lost, "mobile.connection.lost"),
            // Neither the attempt nor the reason nor the seconds.
            (state(.reconnecting(attempt: 7, retryInMs: 9000, reason: timeout)), .lost, "mobile.connection.lost"),
            (failed, .failed, "connection.failed"), (suspended, .quiet, nil),
            (state(.connecting, .restoring), .quiet, nil), (state(.offline, .signedOut(reason: nil)), .quiet, nil),
        ]
        for (state, kind, key) in table {
            XCTAssertEqual(said.key(state).kind, kind)
            XCTAssertEqual(said.key(state).sentence?.key, key)
        }
        XCTAssertEqual(said.key(state(.reconnecting(attempt: 7, retryInMs: 9000, reason: timeout))).sentence?.args, [])
        assertResolvable(table.compactMap { said.key($0.0).sentence })
    }

    /// The states as they come, each with the milliseconds it lasts; what is said.
    private func says(_ said: ConnectionSaid, _ states: (AccountSnapshot, Int)...) -> [String] {
        states.compactMap { state, lasts in
            let key = said.key(state)
            return Duration.milliseconds(lasts) < said.wait(key) ? nil : said.next(key)?.key
        }
    }

    func testTheConnectionIsSaidOnceItHeld() async {
        let said = ConnectionSaid()
        // A start that connects, a loss and a return within the delay, the background and back.
        XCTAssertEqual(
            says(said, (connecting, 500), (online, 60_000), (lost, 1000), (connecting, 500), (online, 60_000)), [])
        XCTAssertEqual(says(said, (suspended, 60_000), (connecting, 800), (online, 60_000)), [])
        // Lost, tried again and again: once; back: once.
        let second = state(.reconnecting(attempt: 2, retryInMs: 9000, reason: timeout))
        let both = ["mobile.connection.lost", "mobile.connection.online"]
        XCTAssertEqual(
            says(
                said, (lost, 3000), (connecting, 5000), (second, 5000), (connecting, 5000), (online, 1),
                (online, 60_000)), both)
        // What was said stands over the background.
        XCTAssertEqual(says(said, (lost, 3000), (suspended, 60_000), (connecting, 800), (online, 1)), both)
        // A slow start.
        XCTAssertEqual(
            says(said, (connecting, 5000), (online, 1)), ["connection.connecting", "mobile.connection.online"])
        // Another reason is another failure; the same one is not.
        let other = state(.failed(error: ErrorInfo(kind: .network, reason: nil)))
        XCTAssertEqual(says(said, (failed, 1), (failed, 1), (other, 1)), ["connection.failed", "connection.failed"])
    }

    func testARetrysOutcomeIsSaidAlsoWhenTheStateNeverChanged() async {
        let said = ConnectionSaid()
        XCTAssertEqual(says(said, (failed, 1)), ["connection.failed"])
        let before = said.key(failed)
        said.tapped()
        XCTAssertNotEqual(said.key(failed), before)
        // Not in the same breath as "Connecting…", then again.
        XCTAssertEqual(said.wait(said.key(failed)), .seconds(2))
        XCTAssertEqual(says(said, (failed, 2000)), ["connection.failed"])
        XCTAssertEqual(said.wait(said.key(failed)), .zero)
        // "Connecting…" was said by the tap.
        said.tapped()
        XCTAssertEqual(says(said, (connecting, 5000), (lost, 3000)), ["mobile.connection.lost"])
        said.tapped()
        XCTAssertEqual(said.wait(said.key(online)), .zero)
        XCTAssertEqual(says(said, (connecting, 500), (online, 1)), ["mobile.connection.online"])
    }

    /// A busy account: its states come faster than the wait.
    func testOtherStatesDoNotStartTheWaitAgain() async {
        let said = ConnectionSaid()
        let key = said.key(lost)
        for revision in 2...11 {
            let next = state(
                .reconnecting(attempt: 1, retryInMs: 900, reason: timeout), revision: UInt64(revision))
            XCTAssertEqual(said.key(next), key)
        }
        XCTAssertEqual(said.next(key), L10n.mobile_connection_lost)
        XCTAssertNil(said.next(key))
    }

    /// Saved data on screen makes the strip wait, not the word.
    func testConnectedIsSaidWhileTheFirstLoadRuns() async {
        let said = ConnectionSaid()
        XCTAssertEqual(said.wait(said.key(state(.online, saved: SavedData(atMs: nil)))), .zero)
    }

    /// One in each account: "Connected" is not said of a workspace that was never lost.
    func testAnotherWorkspaceHasAVoiceOfItsOwn() async {
        let (a, b) = (
            AccountModel(calls: FakeAccount("a"), tracker: CallTracker(), log: { _ in }),
            AccountModel(calls: FakeAccount("b"), tracker: CallTracker(), log: { _ in })
        )
        defer {
            a.close()
            b.close()
        }
        XCTAssertEqual(says(a.said, (lost, 3000)), ["mobile.connection.lost"])
        XCTAssertEqual(says(b.said, (online, 60_000)), [])
        XCTAssertEqual(says(a.said, (online, 1)), ["mobile.connection.online"])
    }

    /// Whoever signs in next was told nothing.
    func testWhatWasSaidGoesWithTheSession() async throws {
        let calls = FakeAccount()
        let model = AccountModel(calls: calls, tracker: CallTracker(), log: { _ in })
        defer { model.close() }
        var revision: UInt64 = 10
        func show(_ connection: Connection, _ phase: AccountPhase = .signedIn) async throws {
            revision += 1
            let next = revision
            calls.set(state(connection, phase, revision: next))
            try calls.observer?.onState(state: calls.state())
            try await waitUntil("the state") { model.state.revision == next }
        }
        for tap in [false, true] {
            try await show(.offline)
            XCTAssertEqual(says(model.said, (model.state, 3000)), ["mobile.connection.lost"])
            if tap { model.said.tapped() }
            try await show(.offline, .signedOut(reason: nil))
            XCTAssertEqual(model.said.wait(model.said.key(state(.offline))), .zero)
            try await show(.online)
            XCTAssertEqual(says(model.said, (model.state, 60_000)), [])
        }
    }

    func testAFailuresSentenceIsNotPrinted() async {
        let said = ConnectionSaid()
        let key = said.key(state(.failed(error: ErrorInfo(kind: .server, reason: "Words-7Hq"))))
        _ = said.next(key)
        var text = "\(key)\(said)"
        dump(key, to: &text)
        dump(said, to: &text)
        XCTAssertFalse(text.contains("7Hq"))
    }
}
