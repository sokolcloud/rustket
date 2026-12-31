import RustketCore
import XCTest

@testable import RustketKit

/// The way to a message of a room, with a list that plays the screen.
@MainActor
final class MessageSeekTests: XCTestCase {
    private let account = FakeAccount()
    private let tracker = CallTracker()
    private let clock = ManualClock()
    private let log = FakeLog()
    private var isInFront = true
    private var messages: [LocalizedText] = []
    private var elsewhere: [FoundElsewhere] = []
    private var model: RoomModel!
    private var room: FakeRoom!
    private var list: ScreenList!
    private var told = 0
    private var version: UInt64 = 1

    private var reading: ReadingModel { model.reading }

    override func tearDown() async throws {
        model?.close()
        try await waitUntil("every call back") { tracker.running == 0 }
        for line in log.lines { XCTAssertFalse(line.contains("m-") || line.contains("reply")) }
    }

    private func make() {
        let around = RoomSurroundings(
            clock: clock.model, isInFront: { [weak self] in self?.isInFront ?? false },
            tell: { [weak self] in self?.messages.append($0) },
            elsewhere: { [weak self] in self?.elsewhere.append($0) })
        let log = log
        model = RoomModel(
            chat: Chat(rid: "general"), account: account, tracker: tracker, around: around, onGone: {},
            log: { log.write($0) })
        model.draw(in: Records.setting())
    }

    private func timeline(
        _ numbers: ClosedRange<Int>, _ reading: RoomReading = .notWaiting, epoch: UInt64 = 1, first: Int? = nil,
        send: SendAvailability = .allowed, join: JoinOffer? = nil
    ) -> TimelineSnapshot {
        version += 1
        return Records.timeline(
            numbers.map { Records.message("m-\($0)", at: Int64($0) * 1000) }, epoch: epoch, more: true,
            reading: reading, first: first.map { "m-\($0)" }, version: version, send: send, join: join)
    }

    private func publish(_ timeline: TimelineSnapshot) async throws {
        let mark = L10n.mobile_text(text: "\(timeline.version)")
        try room.publish(Records.marked(timeline, typing: mark))
        try await waitUntil("drawn") { model.typing == mark }
    }

    /// 50 messages, the list at their end.
    private func open(_ timeline: TimelineSnapshot? = nil) async throws {
        make()
        try await waitUntil("open") { model.phase == .open }
        room = try XCTUnwrap(account.opened.last)
        try await publish(timeline ?? self.timeline(51...100))
        list = ScreenList(model)
        try await list.stand()
        _ = new()
    }

    private func new() -> [String] {
        defer { told = room.calls.count }
        return Array(room.calls[told...])
    }

    /// `reveal` brings these messages.
    private func brings(_ timeline: TimelineSnapshot, at gate: Gate? = nil) {
        room.onReveal { [room] _ in
            await gate?.pass()
            try room!.publish(timeline)
            return .shown
        }
    }

    private func target() async throws {
        try await waitUntil("the way") { reading.target != nil }
        XCTAssertFalse(reading.isSeeking)
    }

    func testTheListGoesToTheMessageAndItIsLitForAMoment() async throws {
        try await open(timeline(51...100, .firstUnread, first: 52))
        let gate = Gate()
        brings(timeline(1...100, .firstUnread, first: 52), at: gate)
        reading.show("m-20")
        XCTAssertTrue(reading.isSeeking)
        try await waitUntil("asked") { room.count("reveal m-20") == 1 }
        XCTAssertEqual(new(), ["locate m-20", "reveal m-20"])
        XCTAssertNil(reading.target)
        gate.open()
        try await target()
        XCTAssertEqual(reading.target?.place, .line("m:m-20"))
        XCTAssertNil(reading.lit)
        try await list.go()
        XCTAssertTrue(list.shown.contains("m-20"))
        XCTAssertEqual(reading.lit, "m:m-20")
        // What passed by was not seen, and what was seen before is another viewing.
        let calls = new()
        XCTAssertEqual(calls.first, "renewed")
        XCTAssertEqual(Set(calls.dropFirst()), Set(list.shown.map { "shown \($0)" }))
        // It stays lit under a finger.
        reading.touched()
        clock.advance(by: .milliseconds(2900))
        try await quietWindow(0.05)
        XCTAssertEqual(reading.lit, "m:m-20")
        clock.advance(by: .milliseconds(100))
        try await waitUntil("dark") { reading.lit == nil }
        XCTAssertEqual(messages, [])
        XCTAssertEqual(log.lines, [])
    }

    func testWhatIsPassedByOnTheWayStaysUnread() async throws {
        try await open(timeline(51...100, .olderMessages))
        brings(timeline(1...100, .firstUnread, first: 45))
        reading.show("m-20")
        try await target()
        try await list.go()
        XCTAssertNotNil(reading.toNewest)
        XCTAssertEqual(room.count("shown m-45"), 0)
        // It waits below, where the button leads.
        XCTAssertNil(reading.bar)
        reading.goToNewest()
        try await list.go()
        XCTAssertNil(reading.toNewest)
        XCTAssertNotNil(reading.bar)
        XCTAssertEqual(room.count("shown m-45"), 0)
    }

    func testEveryEndHasItsSentence() async throws {
        try await open()
        let gone = FfiError.Refused(refusal: .messageGone)
        let server = FfiError.Server(reason: "reason-7Hq")
        let ofServer = Sentences.inRoom(server)
        let ends: [((any Error)?, reveal: Result<Reveal, FfiError>, isQuote: Bool, LocalizedText?)] = [
            (gone, .success(.shown), false, L10n.mobile_show_not_found),
            (gone, .success(.shown), true, L10n.mobile_show_quote_not_found),
            (FfiError.UnknownRoom, .success(.shown), false, nil),
            (FfiError.Cancelled, .success(.shown), false, nil),
            (FfiError.NotConnected, .success(.shown), false, Sentences.inRoom(FfiError.NotConnected)),
            (server, .success(.shown), false, ofServer),
            (nil, .success(.gone), false, L10n.mobile_show_gone),
            (nil, .success(.notLoaded), false, L10n.room_timeline_jump_not_loaded),
            (nil, .failure(.Cancelled), false, nil),
            (nil, .failure(.UnknownRoom), false, nil),
            (nil, .failure(.NotConnected), false, nil),
            (nil, .failure(server), false, ofServer),
        ]
        for (number, end) in ends.enumerated() {
            messages = []
            room.onLocate { _ in
                if let error = end.0 { throw error }
                return MessagePlace(threadId: nil, tsMs: 0)
            }
            room.onReveal { _ in try end.reveal.get() }
            reading.show("m-1", isQuote: end.isQuote)
            try await waitUntil("the end \(number)") { !reading.isSeeking }
            XCTAssertEqual(messages, end.3.map { [$0] } ?? [], "\(number)")
            XCTAssertNil(reading.target, "\(number)")
            XCTAssertNil(reading.lit, "\(number)")
        }
        XCTAssertFalse(log.lines.isEmpty)
        XCTAssertFalse(log.lines.joined().contains("7Hq"))
    }

    func testANewerOneTakesThePlaceOfTheOlder() async throws {
        try await open(timeline(1...100))
        let gate = Gate()
        room.onLocate { id in
            if id == "m-10" { await gate.pass() }
            return MessagePlace(threadId: nil, tsMs: 0)
        }
        reading.show("m-10")
        try await waitUntil("the older") { room.count("locate m-10") == 1 }
        reading.show("m-20")
        try await target()
        gate.open()
        try await waitUntil("the older is back") { tracker.running == 0 }
        try await quietWindow(0.05)
        // The core would end the newer one by it.
        XCTAssertEqual(room.count("reveal m-10"), 0)
        XCTAssertEqual(reading.target?.place, .line("m:m-20"))
        try await list.go()
        XCTAssertEqual(reading.lit, "m:m-20")
        XCTAssertEqual(messages, [])
    }

    func testWhateverThePersonDoesEndsIt() async throws {
        let ways: [(String, @MainActor (ReadingModel) -> Void)] = [
            ("a finger", { $0.touched() }), ("the status bar", { $0.moved($0.moves()) }),
            ("the newest", { $0.goToNewest() }), ("another page", { $0.stopSeek() }),
        ]
        try await open(timeline(1...100))
        for (what, act) in ways {
            let gate = Gate()
            room.onReveal { _ in
                await gate.pass()
                return .gone
            }
            let before = room.count("reveal m-20")
            reading.show("m-20")
            try await waitUntil("asked") { room.count("reveal m-20") == before + 1 }
            act(reading)
            XCTAssertFalse(reading.isSeeking, what)
            if reading.target != nil { try await list.go() }
            gate.open()
            try await waitUntil("back") { tracker.running == 0 }
            try await quietWindow(0.05)
            XCTAssertNil(reading.target, what)
            XCTAssertNil(reading.lit, what)
            XCTAssertEqual(messages, [], what)
        }
    }

    func testAClosedRoomSaysNothing() async throws {
        try await open()
        let gate = Gate()
        room.onLocate { _ in
            await gate.pass()
            throw FfiError.Refused(refusal: .messageGone)
        }
        reading.show("m-20")
        try await waitUntil("asked") { room.count("locate m-20") == 1 }
        model.close()
        gate.open()
        try await waitUntil("back") { tracker.running == 0 }
        try await quietWindow(0.05)
        XCTAssertEqual(messages, [])
        XCTAssertEqual(log.lines, [])
    }

    func testItWaitsForTheRoomToOpenAlsoAfterARetry() async throws {
        account.onOpen { _ in throw FfiError.Timeout }
        make()
        reading.show("m-20")
        try await waitUntil("failed") { if case .failed = model.phase { true } else { false } }
        account.onOpen { _ in }
        model.retry()
        try await waitUntil("open") { model.phase == .open }
        room = try XCTUnwrap(account.opened.last)
        try await waitUntil("asked") { room.count("reveal m-20") == 1 }
        try await publish(timeline(1...100))
        list = ScreenList(model)
        try await list.stand()
        try await target()
        try await list.go()
        XCTAssertEqual(reading.lit, "m:m-20")
    }

    func testTheWayWaitsWhileTheRoomIsNotOnScreen() async throws {
        try await open()
        brings(timeline(1...100))
        func front(_ on: Bool) {
            isInFront = on
            reading.refresh()
        }
        front(false)
        reading.show("m-20")
        try await waitUntil("found") { !reading.isSeeking && model.view.lines.count > 100 }
        XCTAssertNil(reading.target)
        front(true)
        XCTAssertEqual(reading.target?.place, .line("m:m-20"))
        // Cut on the way.
        front(false)
        XCTAssertNil(reading.target)
        XCTAssertNil(reading.lit)
        front(true)
        try await list.stand()
        try await list.go()
        XCTAssertEqual(reading.lit, "m:m-20")
        front(false)
        front(true)
        XCTAssertNil(reading.target)
    }

    /// The answer speaks of the timeline that is there when it comes; one that is replaced later is looked in anew.
    func testAnotherTimelineOnTheWay() async throws {
        try await open(timeline(1...100))
        reading.show("m-20")
        try await target()
        try await publish(timeline(1...100, epoch: 2))
        list.toEnd()
        try await list.stand()
        try await waitUntil("anew") { room.count("reveal m-20") == 2 && reading.target != nil }
        try await list.go()
        XCTAssertEqual(reading.lit, "m:m-20")
        XCTAssertEqual(room.count("reveal m-20"), 2)
    }

    func testTheWayAndTheJumpToTheFirstUnreadEndEachOther() async throws {
        try await open(timeline(51...100, .olderMessages))
        let gate = Gate()
        room.onOlder([timeline(1...100, .firstUnread, first: 5)], at: gate)
        reading.jumpToFirstUnread()
        XCTAssertTrue(reading.isJumping)
        room.onReveal { _ in
            await gate.pass()
            return .shown
        }
        reading.show("m-60")
        XCTAssertFalse(reading.isJumping)
        reading.jumpToFirstUnread()
        XCTAssertFalse(reading.isSeeking)
        XCTAssertTrue(reading.isJumping)
        gate.open()
        try await target()
        XCTAssertEqual(reading.target?.place, .line("m:m-5"))
        try await list.go()
        XCTAssertNil(reading.lit)
    }

    /// A reply that lives in its thread alone is in no page of the room, and the core would look for it far back.
    func testAReplyInAThread() async throws {
        try await open()
        room.onLocate { _ in MessagePlace(threadId: "m-1", tsMs: 2000) }
        reading.show("reply")
        try await waitUntil("the end") { !elsewhere.isEmpty }
        XCTAssertEqual(elsewhere, [FoundElsewhere(message: "reply", atMs: 2000, thread: "m-1")])
        XCTAssertEqual(messages, [])
        XCTAssertFalse(reading.isSeeking)
        XCTAssertNil(reading.target)
        // One that was sent to the room too, and is loaded, is shown among the others as well.
        reading.show("m-60")
        try await waitUntil("the end of the next") { elsewhere.count == 2 }
        XCTAssertNil(reading.target)
        XCTAssertFalse(room.calls.contains { $0.hasPrefix("reveal") })
    }

    /// No page of a thread opens then: the reply is looked for here.
    func testAReplyWhileThreadsAreOff() async throws {
        try await open()
        try room.publish(Records.changed(room.snapshot(), header: Records.header(threads: false)))
        try await waitUntil("off") { model.header?.threads == false }
        room.onLocate { _ in MessagePlace(threadId: "m-1", tsMs: 60_000) }
        reading.show("m-60")
        try await target()
        try await list.go()
        XCTAssertEqual(reading.lit, "m:m-60")
        XCTAssertEqual(elsewhere, [])
        XCTAssertEqual(room.count("reveal m-60"), 1)
        // Its thread alone has it.
        room.onReveal { _ in .notLoaded }
        reading.show("reply")
        try await waitUntil("the end") { !messages.isEmpty }
        XCTAssertEqual(messages, [L10n.mobile_refusal_threads_off])
        // It was sent to the room too, and was deleted.
        room.onReveal { _ in .gone }
        reading.show("reply")
        try await waitUntil("the end of the next") { messages.count == 2 }
        XCTAssertEqual(messages.last, L10n.mobile_show_gone)
    }

    func testAMessageThatGoesBeforeItIsDrawn() async throws {
        try await open()
        let found = timeline(1...100)
        room.onReveal { [room] _ in
            room!.set(found)
            return .shown
        }
        reading.show("m-20")
        try await waitUntil("found") { room.count("reveal m-20") == 1 && !reading.isSeeking }
        XCTAssertEqual(messages, [])
        try await publish(timeline(51...100))
        XCTAssertEqual(messages, [L10n.mobile_show_gone])
        XCTAssertNil(reading.target)
        try await list.stand()
        XCTAssertNil(reading.lit)
    }

    /// The list goes nowhere under a finger that rests on it, and says that it is done.
    func testAWayThatEndsElsewhereLightsNothing() async throws {
        try await open(timeline(1...100))
        reading.show("m-20")
        try await target()
        reading.moved(try XCTUnwrap(reading.target).number)
        try await list.stand()
        XCTAssertNil(reading.lit)
        // Nor when the message comes by later.
        try await list.drag(to: "m-22")
        XCTAssertTrue(list.shown.contains("m-20"))
        XCTAssertNil(reading.lit)
        XCTAssertNil(reading.target)
        XCTAssertEqual(messages, [])
    }

    func testAPageThatFailedIsSaidOnce() async throws {
        try await open()
        let error = FfiError.Timeout
        let failed = Records.timeline(
            timeline(51...100).rows, more: true, error: error.info(), version: 40)
        room.onReveal { [room] _ in
            try room!.publish(failed)
            throw error
        }
        reading.show("m-20")
        try await waitUntil("said") { !messages.isEmpty }
        XCTAssertEqual(messages, [Sentences.inRoom(error)])
        // The line at the top says it, before the person's eyes.
        list.scroll(by: -100)
        try await list.stand()
        reading.show("m-20")
        try await waitUntil("the end") { room.count("reveal m-20") == 2 && !reading.isSeeking }
        XCTAssertEqual(messages.count, 1)
        XCTAssertEqual(model.top, .failed(Sentences.inRoom(error)))
        // One that is no page's.
        try room.publish(timeline(51...100))
        room.onReveal { _ in throw error }
        reading.show("m-20")
        try await waitUntil("said") { messages.count == 2 }
    }

    func testTheServersLimitIsWaitedFor() async throws {
        try await open()
        room.onReveal { _ in throw FfiError.RateLimited(retryAfterMs: 5000) }
        reading.show("m-20")
        for count in 1...3 {
            try await waitUntil("a rest") { clock.waits == [.seconds(5)] }
            XCTAssertEqual(room.count("reveal m-20"), count)
            XCTAssertTrue(reading.isSeeking)
            XCTAssertEqual(model.top, .loading)
            XCTAssertEqual(messages, [])
            if count == 3 { break }
            clock.advance(by: .seconds(5))
        }
        brings(timeline(1...100))
        clock.advance(by: .seconds(5))
        try await target()
        try await list.go()
        XCTAssertEqual(reading.lit, "m:m-20")
        XCTAssertEqual(room.count("locate m-20"), 1)
        // Not for ever.
        room.onReveal { _ in throw FfiError.RateLimited(retryAfterMs: 5000) }
        reading.show("m-1")
        try await waitUntil("said") {
            clock.advance(by: .seconds(5))
            return !messages.isEmpty
        }
        XCTAssertEqual(room.count("reveal m-1"), 4)
        // Whoever goes elsewhere waits for nothing.
        reading.show("m-2")
        try await waitUntil("a rest") { clock.waits == [.seconds(5)] }
        reading.touched()
        try await waitUntil("no rest") { clock.waits.isEmpty }
        try await quietWindow(0.05)
        XCTAssertEqual(room.count("reveal m-2"), 1)
        XCTAssertEqual(messages.count, 1)
    }

    // A room the person is no member of

    /// The core would ask for a page by the way alone, and the server's refusal would stand in place of the sentence.
    func testAMessageOfAPreviewThatNobodyMayReadWaitsForTheJoin() async throws {
        version += 1
        try await open(
            Records.timeline(loaded: false, version: version, send: .notJoined, join: JoinOffer(codeRequired: false)))
        XCTAssertEqual(model.unreadable, L10n.mobile_join_to_read)
        let before = room.calls.count
        reading.show("m-30")
        try await quietWindow(0.05)
        XCTAssertFalse(reading.isSeeking)
        XCTAssertEqual(room.calls.count, before)
        XCTAssertEqual(messages, [])
        try await publish(timeline(1...100))
        list = ScreenList(model)
        try await list.stand()
        try await target()
        try await list.go()
        XCTAssertEqual(reading.lit, "m:m-30")
        XCTAssertEqual(room.count("locate m-30"), 1)
    }

    func testAPreviewTellsNothingOfReading() async throws {
        try await open(timeline(1...100, send: .notJoined))
        XCTAssertFalse(room.calls.contains { $0 == "visible" || $0 == "hidden" || $0.hasPrefix("shown") })
        reading.show("m-20")
        try await target()
        try await list.go()
        XCTAssertEqual(reading.lit, "m:m-20")
        isInFront = false
        reading.refresh()
        isInFront = true
        reading.refresh()
        try await list.stand()
        XCTAssertEqual(room.calls, ["locate m-20", "reveal m-20"])
        // Joined, before the person's eyes.
        try await publish(timeline(1...100, .firstUnread, first: 90))
        try await list.stand()
        let calls = new()
        XCTAssertEqual(calls.first { !$0.hasSuffix("m-20") }, "visible")
        XCTAssertEqual(calls.filter { $0.hasPrefix("shown") }.count, list.shown.count)
        // And left again.
        try await publish(timeline(1...100, send: .notJoined))
        try await list.stand()
        XCTAssertEqual(new(), ["hidden"])
        model.close()
        XCTAssertEqual(new(), ["detach"])
    }

    func testAPreviewThatNobodyMayRead() async throws {
        make()
        try await waitUntil("open") { model.phase == .open }
        room = try XCTUnwrap(account.opened.last)
        func show(_ send: SendAvailability, _ join: JoinOffer?, loading: Bool = false, loaded: Bool = false)
            async throws
        {
            version += 1
            try await publish(
                Records.timeline(loading: loading, loaded: loaded, version: version, send: send, join: join))
        }
        try await show(.notJoined, nil, loading: true)
        XCTAssertNil(model.unreadable)
        try await show(.notJoined, nil)
        XCTAssertEqual(model.unreadable, L10n.mobile_join_cannot_read)
        try await show(.notJoined, JoinOffer(codeRequired: false))
        XCTAssertEqual(model.unreadable, L10n.mobile_join_to_read)
        try await show(.allowed, nil)
        XCTAssertNil(model.unreadable)
        try await show(.notJoined, nil, loaded: true)
        XCTAssertNil(model.unreadable)
    }
}
