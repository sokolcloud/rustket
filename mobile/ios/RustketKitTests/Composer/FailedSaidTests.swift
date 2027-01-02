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

    private func waiting(_ id: String, _ reason: WaitReason = .connection, maybe: Bool = false) -> MessageRow {
        Records.message(id, mine: true, delivery: .waiting(reason: reason), maybeSent: maybe)
    }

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

    /// The core tries it over and over: that is said once, and again after a tap of the person or when it fails.
    func testAMessageThatWaitsIsSaidOnceHoweverOftenItIsTried() async {
        var said = FailedSaid()
        func next(_ room: TimelineSnapshot) -> [String] { said.next(room).map(\.id) }
        XCTAssertEqual(next(room(1, waiting("old"), sending("a"))), [], "it was there from the start")
        XCTAssertEqual(next(room(2, waiting("old"), waiting("a"))), ["a"])
        XCTAssertEqual(next(room(3, waiting("old", .nextTry), waiting("a", .earlier))), [], "another reason")
        XCTAssertEqual(next(room(4, sending("old"), waiting("a"))), [])
        XCTAssertEqual(next(room(5, waiting("old"), sending("a"))), [], "the core has tried it")
        XCTAssertEqual(next(room(6, waiting("old"), waiting("a"))), [], "and it waits again")
        // The person's tap, without a timeline between.
        said.retried("a", before: room(6, waiting("a")), after: room(8, sending("a")))
        XCTAssertEqual(next(room(7, waiting("old"), waiting("a"))), [], "from before the tap")
        XCTAssertEqual(next(room(9, waiting("old"), waiting("a"))), ["a"])
        XCTAssertEqual(next(room(10, waiting("old"), waiting("a"))), [])
        // And with one.
        said.retried("a", before: room(10, waiting("a")), after: room(11, sending("a")))
        XCTAssertEqual(next(room(11, waiting("old"), sending("a"))), [])
        XCTAssertEqual(next(room(12, waiting("old"), waiting("a"))), ["a"])
        // Refused, and tapped again without a network.
        XCTAssertEqual(next(room(13, failed("old"), failed("a"))), ["old", "a"])
        XCTAssertEqual(next(room(14, failed("old"), failed("a"))), [])
        said.retried("a", before: room(14, failed("a")), after: room(15, waiting("a")))
        XCTAssertEqual(next(room(15, failed("old"), waiting("a"))), ["a"])
        XCTAssertEqual(next(room(16, failed("old"), waiting("a"))), [])
    }

    func testWhatWaitsIsSaidWithWhatForAndSeveralByTheirNumber() async {
        func words(_ rows: MessageRow...) -> String? {
            WritingSaid(id: 1, unsent: rows, in: Records.header(sending: .agreed))?.words(.english)
        }
        let texts = Texts.english
        XCTAssertEqual(
            words(waiting("a")),
            SpokenRules.about(texts.resolve(L10n.mobile_room_waiting), texts.resolve(L10n.mobile_room_waiting_why)))
        XCTAssertEqual(words(waiting("a", .roomKey, maybe: true)), texts.resolve(L10n.cache_waiting_key_plain))
        let two = texts.resolve(L10n.mobile_room_waiting_count(count: "2"))
        XCTAssertEqual(words(waiting("a"), waiting("b", maybe: true)), two)
        XCTAssertEqual(
            words(waiting("a"), failed("b"), waiting("c"), failed("d", .timeout, maybe: true)),
            "Messages not sent: 1, Messages that may have been sent: 1, \(two)")
        XCTAssertNil(words(sending("a")))
    }

    /// "Send now" is off where nobody may write: nothing is promised of it.
    func testWhatWaitsForTheKeyWhereNobodyMayWrite() async {
        let texts = Texts.english
        func words(_ reason: WaitReason, _ header: RoomHeader) -> String? {
            WritingSaid(id: 1, unsent: [waiting("a", reason)], in: header)?.words(.english)
        }
        for (header, why) in [
            (Records.header(encrypted: true), nil),
            (Records.header(encrypted: true, sending: .notEncrypted), L10n.mobile_room_no_encrypted_writing),
            (Records.header(send: .readOnly, encrypted: true), L10n.room_composer_block_read_only),
        ] {
            let waits = texts.resolve(L10n.cache_waiting_key)
            XCTAssertEqual(
                words(.roomKey, header), why.map { SpokenRules.about(waits, texts.resolve($0)) } ?? waits)
            XCTAssertEqual(words(.nextTry, header), texts.resolve(L10n.cache_waiting_retry))
        }
    }

    /// Android's `aFailedSendSaysWhyAndSeveralTheirNumber`.
    func testAFailureSaysWhyAndSeveralTheirNumber() async {
        func words(_ rows: MessageRow...) -> String? {
            WritingSaid(id: 1, unsent: rows, in: Records.header())?.words(.english)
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
            chat: Chat(rid: "general"), account: account, tracker: CallTracker(),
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
