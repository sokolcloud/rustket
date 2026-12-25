import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class FailedSaidTests: XCTestCase {
    private func failed(_ id: String, _ kind: ErrorKind = .notConnected, maybe: Bool = false) -> MessageRow {
        Records.message(
            id, mine: true, delivery: .failed(error: ErrorInfo(kind: kind, reason: nil)), maybeSent: maybe)
    }

    private func sending(_ id: String) -> MessageRow { Records.message(id, mine: true, delivery: .sending) }

    private func room(_ version: UInt64, _ rows: MessageRow..., epoch: UInt64 = 1) -> TimelineSnapshot {
        Records.timeline(rows, epoch: epoch, version: version)
    }

    /// Android's `aFailedSendIsSaidOnceAlsoWhenItWasNeverSeenOnItsWay`.
    func testAFailureIsSaidOnceAlsoWhenItWasNeverSeenOnItsWay() async {
        var said = FailedSaid()
        func next(_ room: TimelineSnapshot) -> [String] { said.next(room).map(\.id) }
        XCTAssertEqual(next(room(1, failed("old"), sending("a"))), [])
        XCTAssertEqual(next(room(2, failed("old"), failed("a"))), ["a"])
        XCTAssertEqual(next(room(3, failed("old"), failed("a"))), [])
        XCTAssertEqual(next(room(4, failed("old"), failed("a"), failed("b"), failed("c"))), ["b", "c"])
        // On its way again, and failed again.
        XCTAssertEqual(next(room(5, sending("a"))), [])
        XCTAssertEqual(next(room(6, failed("a"))), ["a"])
        // A timeline that loads anew has no rows for a moment.
        XCTAssertEqual(next(room(1, epoch: 2)), [])
        XCTAssertEqual(next(room(2, failed("old"), failed("a"), epoch: 2)), [])
    }

    /// Android's `aRetryThatFailsAtOnceIsSaidAgainAndOnce`.
    func testARetryThatFailsAtOnceIsSaidAgainAndOnce() async {
        var said = FailedSaid()
        func next(_ room: TimelineSnapshot) -> [String] { said.next(room).map(\.id) }
        XCTAssertEqual(next(room(1)), [])
        XCTAssertEqual(next(room(2, failed("a"))), ["a"])
        said.retried("a", before: room(4, failed("a")), after: room(5, sending("a")))
        XCTAssertEqual(next(room(4, failed("a"))), [], "the old failure still")
        XCTAssertEqual(next(room(6, failed("a"))), ["a"])
        XCTAssertEqual(next(room(7, failed("a"))), [])
        // Said already when the answer comes.
        XCTAssertEqual(next(room(8, sending("a"))), [])
        XCTAssertEqual(next(room(9, failed("a"))), ["a"])
        said.retried("a", before: room(7, failed("a")), after: room(9, failed("a")))
        XCTAssertEqual(next(room(9, failed("a"))), [])
        // One that went out, and a timeline that was replaced.
        said.retried("a", before: room(9, failed("a")), after: room(10, sending("a")))
        XCTAssertEqual(next(room(11, Records.message("a", mine: true))), [])
        XCTAssertEqual(next(room(12, failed("b"))), ["b"])
        said.retried("b", before: room(12, failed("b")), after: room(13, sending("b")))
        XCTAssertEqual(next(room(1, failed("b"), epoch: 2)), [])
    }

    /// Android's `aFailedSendSaysWhyAndSeveralTheirNumber`.
    func testAFailureSaysWhyAndSeveralTheirNumber() async {
        func words(_ rows: MessageRow...) -> String? {
            WritingSaid(id: 1, failed: rows, send: .allowed)?.words(.english)
        }
        XCTAssertNil(words())
        XCTAssertEqual(
            words(failed("a")), "Message not sent: Not connected to the server: the message was not sent.")
        XCTAssertEqual(words(failed("a", .timeout, maybe: true)), "This message may have been sent")
        XCTAssertEqual(words(failed("a"), failed("b")), "Messages not sent: 2")
        // Whoever hears "not sent" writes it again.
        XCTAssertEqual(
            words(failed("a", .timeout, maybe: true), failed("b", .timeout, maybe: true)),
            "Messages that may have been sent: 2")
        XCTAssertEqual(
            words(failed("a", .timeout, maybe: true), failed("b"), failed("c")),
            "Messages not sent: 2, Messages that may have been sent: 1")
    }

    // In a room

    /// Android's `aRetryTheFacadeTookTellsFromWhenAFailureIsNew`, with what is said; while nobody looks it waits.
    func testARoomSaysASendAFailureAndADiscard() async throws {
        let account = FakeAccount()
        var isInFront = true
        let model = RoomModel(
            rid: "general", account: account, tracker: CallTracker(),
            around: RoomSurroundings(isInFront: { isInFront }), onGone: {}, log: { _ in })
        let writing = model.writing
        try await waitUntil("open") { model.phase == .open }
        let fake = try XCTUnwrap(account.opened.first)
        func said(_ what: LocalizedText, _ id: Int) async throws {
            try await waitUntil("said \(id)") { writing.said?.id == id }
            XCTAssertEqual(writing.said, WritingSaid(id: id, what))
        }
        writing.composer.send("hello", base: 0)
        try await said(L10n.mobile_room_sending, 1)
        try fake.settle("own-1", .failed(error: ErrorInfo(kind: .timeout, reason: nil)), maybeSent: true)
        try await said(L10n.mobile_room_maybe_sent, 2)
        // No timeline is looked at in which it is on its way: only the call tells that the failure is a new one.
        isInFront = false
        writing.retry("own-1")
        try await waitUntil("tried") { fake.snapshot().onItsWay == ["own-1"] }
        try fake.settle("own-1", .failed(error: ErrorInfo(kind: .timeout, reason: nil)), maybeSent: true)
        try await waitUntil("failed") { writing.composer.state == .ready && !writing.isRetrying("own-1") }
        try await quietWindow(0.1)
        XCTAssertEqual(writing.said?.id, 2)
        isInFront = true
        writing.refresh()
        try await said(L10n.mobile_room_maybe_sent, 3)
        writing.discard("own-1")
        try await said(L10n.mobile_room_discarded, 4)
        writing.discard("own-1")
        XCTAssertEqual(writing.said?.id, 4)
        model.close()
    }
}
