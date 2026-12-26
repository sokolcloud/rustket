import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class ConnectionVoiceTests: XCTestCase {
    private let timeout = ErrorInfo(kind: .timeout, reason: nil)
    private var lost: AccountSnapshot { state(.reconnecting(attempt: 1, retryInMs: 1000, reason: timeout)) }
    private var trying: AccountSnapshot { state(.reconnecting(attempt: 1, retryInMs: nil, reason: timeout)) }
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
            // Neither the attempt nor the reason nor the seconds, nor that a try runs.
            (trying, .lost, "mobile.connection.lost"),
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

    private struct Word: Equatable {
        let at: Int
        let key: String
    }

    private static let lostKey = "mobile.connection.lost"

    /// The states as they come, each with the milliseconds it lasts; what is said and when, as `HomeStack`
    /// does it: an equal key's wait goes on.
    private func saysAt(_ said: ConnectionSaid, _ states: [(AccountSnapshot, Int)]) -> [Word] {
        var words: [Word] = []
        var waits: ConnectionSaid.Key?
        var (now, since) = (0, 0)
        var isJudged = false
        for (state, lasts) in states {
            let key = said.key(state)
            XCTAssertEqual(key, said.key(state))
            if key != waits {
                (waits, since, isJudged) = (key, now, false)
            }
            now += lasts
            guard let wait = key.wait else { continue }
            let due = since + Int(wait.wholeMilliseconds)
            if isJudged || now < due { continue }
            isJudged = true
            if let sentence = said.next(key) { words.append(Word(at: due, key: sentence.key)) }
        }
        return words
    }

    private func says(_ said: ConnectionSaid, _ states: (AccountSnapshot, Int)...) -> [String] {
        saysAt(said, states).map(\.key)
    }

    func testTheConnectionIsSaidOnceItHeld() async {
        let said = ConnectionSaid()
        // A start that connects, a loss and a return within the delay, the background and back.
        XCTAssertEqual(
            says(said, (connecting, 500), (online, 60_000), (lost, 1000), (trying, 500), (online, 60_000)), [])
        XCTAssertEqual(says(said, (suspended, 60_000), (connecting, 800), (online, 60_000)), [])
        // Lost, tried again and again: once; back: once.
        let second = state(.reconnecting(attempt: 2, retryInMs: 9000, reason: timeout))
        let secondTry = state(.reconnecting(attempt: 2, retryInMs: nil, reason: timeout))
        let both = ["mobile.connection.lost", "mobile.connection.online"]
        XCTAssertEqual(
            says(
                said, (lost, 3000), (trying, 5000), (second, 5000), (secondTry, 5000), (online, 1),
                (online, 60_000)), both)
        // The first try is still running when the loss has held.
        XCTAssertEqual(says(said, (lost, 500), (trying, 5000), (online, 1)), both)
        // What was said stands over the background.
        XCTAssertEqual(
            says(said, (lost, 500), (trying, 3000), (suspended, 60_000), (connecting, 800), (online, 1)), both)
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
        XCTAssertEqual(said.key(failed).wait, .seconds(2))
        XCTAssertEqual(says(said, (failed, 2000)), ["connection.failed"])
        XCTAssertEqual(said.key(failed).wait, .zero)
        // "Connecting…" was said by the tap.
        said.tapped()
        XCTAssertEqual(says(said, (connecting, 5000), (lost, 500), (trying, 3000)), [Self.lostKey])
        said.tapped()
        XCTAssertEqual(said.key(online).wait, .zero)
        XCTAssertEqual(says(said, (connecting, 500), (online, 1)), ["mobile.connection.online"])
        // Tapped while lost: once more, however many tries follow.
        XCTAssertEqual(says(said, (lost, 500), (trying, 3000)), [Self.lostKey])
        said.tapped()
        XCTAssertEqual(says(said, (trying, 5000), (lost, 3000), (trying, 5000)), [Self.lostKey])
    }

    /// "Connecting…" is what a person heard: nothing against it until that try has ended.
    func testAfterATapNothingIsSaidWhileItsTryRuns() async {
        let second = state(.reconnecting(attempt: 2, retryInMs: 900, reason: timeout))
        let third = state(.reconnecting(attempt: 3, retryInMs: 9000, reason: timeout))
        let itsTry = state(.reconnecting(attempt: 3, retryInMs: nil, reason: timeout))
        for before in [third, itsTry] {
            let said = ConnectionSaid()
            XCTAssertEqual(says(said, (before, 1)), [Self.lostKey])
            said.tapped()
            // The wait begins with the failure and goes on through the tries that follow.
            let words = saysAt(
                said,
                [(before, 100), (itsTry, 60_000), (lost, 500), (trying, 700), (second, 900), (itsTry, 60_000)])
            XCTAssertEqual(words, [Word(at: 62_100, key: Self.lostKey)])
        }
        // It got through.
        let said = ConnectionSaid()
        _ = says(said, (third, 1))
        said.tapped()
        XCTAssertEqual(
            saysAt(said, [(third, 100), (itsTry, 30_000), (online, 1)]),
            [Word(at: 30_100, key: "mobile.connection.online")])
    }

    /// Most losses heal in the first repeat, which has the whole wait for it.
    func testALossThatHealsInTheFirstRepeatIsNotSaid() async {
        let second = state(.reconnecting(attempt: 2, retryInMs: 4000, reason: timeout))
        for before in [connecting, online] {
            XCTAssertEqual(
                says(ConnectionSaid(), (before, 900), (lost, 2000), (trying, 1900), (online, 60_000)), [])
            // Longer, or failed too: said.
            XCTAssertEqual(
                saysAt(ConnectionSaid(), [(before, 900), (lost, 2000), (trying, 5000)]),
                [Word(at: 4900, key: Self.lostKey)])
            XCTAssertEqual(
                saysAt(ConnectionSaid(), [(before, 900), (lost, 2000), (trying, 100), (second, 4000)]),
                [Word(at: 3000, key: Self.lostKey)])
        }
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
        XCTAssertEqual(said.key(state(.online, saved: SavedData(atMs: nil))).wait, .zero)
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
        XCTAssertEqual(says(a.said, (lost, 500), (trying, 3000)), [Self.lostKey])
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
            XCTAssertEqual(model.said.key(state(.offline)).wait, .zero)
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
