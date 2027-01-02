import RustketCore
import XCTest

@testable import RustketKit

/// The one line of a room, over fakes of its handles.
@MainActor
final class OutLineTests: XCTestCase {
    private let log = FakeLog()
    private let clock = ManualClock()
    private let time = FakeTime()
    private var desk: Composers.Desk!
    private var told: [LocalizedText] = []

    private var line: OutLine { desk.line }
    private var composer: ComposerModel { desk.composer }

    override func setUp() async throws {
        desk = Composers(clock: clock.model, time: time, log: { [log] in log.write($0) }).desk("general")
    }

    /// A handle of the room, whose timelines come as they do in the app.
    @MainActor
    private final class Handle {
        let feed = RoomFeed()
        let room: FakeRoom
        let exit: RoomExit

        /// `hears`: without it nothing comes but the answers of the calls.
        init(
            _ rows: [MessageRow], _ line: OutLine, hears: Bool = true, log: FakeLog,
            tell: @escaping @MainActor (LocalizedText) -> Void
        ) {
            room = FakeRoom("general", observer: feed.relay)
            room.set(Records.timeline(rows))
            exit = RoomExit(room, line: line, tracker: CallTracker(), log: { log.write($0) })
            exit.page = RoomExit.Page(tell: tell)
            if hears { feed.listen(onTimeline: { [exit] in exit.take($0) }, onClosed: { _ in }) }
        }

        var made: [String] { room.calls.filter { $0 == "send" || $0.hasPrefix("retry") } }
    }

    private func handle(_ rows: MessageRow..., hears: Bool = true) -> Handle {
        let handle = Handle(rows, line, hears: hears, log: log) { [weak self] in self?.told.append($0) }
        composer.open(handle.exit)
        return handle
    }

    private func failed(_ id: String) -> MessageRow {
        Records.message(id, body: RowRecords.plain("words of \(id)"), mine: true, delivery: Self.failure)
    }

    private func sending(_ id: String) -> MessageRow { Records.message(id, mine: true, delivery: .sending) }

    private static let failure = Delivery.failed(error: ErrorInfo(kind: .network, reason: nil))

    private func write(_ text: String) {
        composer.typed(text, base: composer.version)
        composer.send(text, base: composer.version)
    }

    /// A quick send draws none, and what the button waits for is known at once.
    func testTheRingComesAfterAWhile() async throws {
        let handle = handle()
        let sent = Gate()
        handle.room.onSend { _ in await sent.pass() }
        write("one")
        XCTAssertNotEqual(composer.state, .ready)
        XCTAssertFalse(composer.hasRing || composer.canSend)
        try await waitUntil("the clock") { clock.waits.contains(OutLine.quick) }
        clock.advance(by: OutLine.quick - .milliseconds(1))
        try await quietWindow(0.05)
        XCTAssertFalse(composer.hasRing)
        clock.advance(by: .milliseconds(1))
        try await waitUntil("the ring") { composer.hasRing }
        sent.open()
        try await waitUntil("its row") { handle.room.snapshot().onItsWay.count == 1 }
        XCTAssertTrue(composer.hasRing, "the same message")
        try handle.room.settle(try XCTUnwrap(handle.room.snapshot().onItsWay.first))
        try await waitUntil("through") { composer.state == .ready }
        XCTAssertFalse(composer.hasRing || line.isLasting)
        // The next one has its own time.
        write("two")
        try await waitUntil("the clock again") { clock.waits.contains(OutLine.quick) }
        XCTAssertFalse(composer.hasRing)
    }

    func testRetriesGoOutOneAfterTheOtherInTheOrderOfTheTaps() async throws {
        let handle = handle(failed("a"), failed("b"), failed("c"))
        for id in ["b", "a", "b", "c"] { handle.exit.retry(id) }
        XCTAssertTrue(line.isRetrying("a") && line.isRetrying("b") && line.isRetrying("c"))
        try await waitUntil("the first") { handle.room.snapshot().onItsWay == ["b"] }
        try await quietWindow(0.1)
        XCTAssertEqual(handle.made, ["retry b"])
        XCTAssertTrue(line.isRetrying("a"))
        XCTAssertEqual(composer.state, .waiting)
        // However it ended.
        try handle.room.settle("b", Self.failure)
        try await waitUntil("the second") { handle.room.snapshot().onItsWay == ["a"] }
        try await quietWindow(0.1)
        XCTAssertEqual(handle.made, ["retry b", "retry a"])
        try handle.room.settle("a")
        try await waitUntil("the third") { handle.room.snapshot().onItsWay == ["c"] }
        try handle.room.settle("c")
        try await waitUntil("through") { !line.isBusy }
        XCTAssertEqual(handle.made, ["retry b", "retry a", "retry c"])
        XCTAssertEqual(told, [])
    }

    /// Android's `aFailedRowIsRetriedOnceAtATimeAndCanBeDiscarded`.
    func testARefusedRetryIsToldOnlyOfARowThatIsStillFailed() async throws {
        let handle = handle(failed("a"), failed("b"))
        handle.room.onRetry { [room = handle.room] id in
            if id == "a" { try room.settle("a") }
            throw FfiError.Refused(refusal: .roomNotWritable)
        }
        handle.exit.retry("a")
        try await waitUntil("answered") { !line.isBusy && !handle.made.isEmpty }
        XCTAssertEqual(told, [])
        handle.exit.retry("b")
        try await waitUntil("told") { !told.isEmpty }
        XCTAssertEqual(told, [L10n.mobile_refusal_room_not_writable])
        XCTAssertFalse(line.isRetrying("b"))
        XCTAssertEqual(log.lines, ["retry refused: refused"])
        // What is not failed is not tried again.
        handle.exit.retry("a")
        handle.exit.retry("nobody's")
        try await quietWindow(0.1)
        XCTAssertEqual(handle.made, ["retry a", "retry b"])
        XCTAssertFalse(handle.exit.discard("a"))
        XCTAssertTrue(handle.exit.discard("b"))
        XCTAssertEqual(handle.room.snapshot().rows.map(\.id), ["a"])
    }

    /// "Send now" of a message that the core sends by itself. Without a network the core takes it, and it waits on.
    func testOneThatWaitsIsSentNowAndHasItsRingUntilItIsDrawn() async throws {
        let waiting = Records.message("a", mine: true, delivery: .waiting(reason: .nextTry))
        let handle = handle(waiting)
        XCTAssertFalse(line.isBusy, "it holds up nothing")
        line.drew(handle.room.snapshot())
        handle.room.onRetry { [room = handle.room] _ in
            try room.settle("a", .waiting(reason: .connection))
            // The fake would send it.
            throw FfiError.Network(reason: "x")
        }
        handle.exit.retry("a")
        XCTAssertTrue(line.hasRing("a"))
        try await waitUntil("answered") { !line.isBusy }
        XCTAssertFalse(line.hasRing("a"))
        XCTAssertEqual(told, [SendFailure.text(FfiError.Network(reason: "x"), send: .allowed, isGone: false)])
        XCTAssertEqual(log.lines, ["retry refused: network"])

        line.took("a", after: Records.timeline([sending("a")], version: 90))
        XCTAssertTrue(line.hasRing("a"))
        line.drew(Records.timeline([waiting], version: 91))
        XCTAssertFalse(line.hasRing("a"), "it waits again")
        XCTAssertTrue(handle.exit.discard("a"))
    }

    /// The answer of the call and the drawing overtake each other.
    func testTheRingOfARetryThatWasTaken() async {
        func room(_ version: UInt64, _ rows: MessageRow..., epoch: UInt64 = 1) -> TimelineSnapshot {
            Records.timeline(rows, epoch: epoch, version: version)
        }
        XCTAssertFalse(line.hasRing("a"))
        line.drew(room(3, failed("a")))
        line.took("a", after: room(5, sending("a")))
        XCTAssertTrue(line.hasRing("a"))
        line.drew(room(4, failed("a")))
        XCTAssertTrue(line.hasRing("a"), "the old failure still")
        line.drew(room(7, failed("a")))
        XCTAssertFalse(line.hasRing("a"), "it has failed again")
        // Drawn before the answer: nobody would take the ring away.
        line.took("a", after: room(6, sending("a")))
        XCTAssertFalse(line.hasRing("a"))
        line.took("a", after: room(9, sending("a")))
        line.drew(room(1, failed("a"), epoch: 2))
        XCTAssertFalse(line.hasRing("a"), "another timeline")
        // The room as it is opened later says all anew.
        let handle = handle(failed("a"))
        line.took("a", after: room(3, sending("a"), epoch: 2))
        XCTAssertTrue(line.hasRing("a"))
        handle.exit.close()
        XCTAssertFalse(line.hasRing("a"))
        line.drew(room(1, failed("a"), epoch: 2))
        line.took("a", after: room(3, sending("a"), epoch: 2))
        XCTAssertTrue(line.hasRing("a"))
        line.drop()
        XCTAssertFalse(line.hasRing("a"))
    }

    func testARetryThatWaitsAsksTheLineWhenItsTurnComes() async throws {
        let waits = Records.header(send: .encryptionRequired(block: .waitingKeys), encrypted: true)
        for header in [waits, Records.header(send: .readOnly)] {
            try await setUp()
            let handle = handle(failed("a"), failed("b"))
            handle.exit.retry("a")
            handle.exit.retry("b")
            try await waitUntil("the first") { handle.room.snapshot().onItsWay == ["a"] }
            try handle.room.publish(Records.changed(handle.room.snapshot(), header: header))
            try handle.room.settle("a")
            try await waitUntil("through") { !line.isBusy }
            XCTAssertEqual(handle.made, ["retry a"])
            handle.exit.retry("b")
            XCTAssertFalse(line.isBusy, "no button there")
        }
        XCTAssertEqual(told, [])
    }

    func testADiscardedRetryDoesNotGoOut() async throws {
        let handle = handle(failed("a"), failed("b"))
        handle.exit.retry("a")
        handle.exit.retry("b")
        try await waitUntil("the first") { handle.room.snapshot().onItsWay == ["a"] }
        XCTAssertTrue(handle.exit.discard("b"))
        XCTAssertFalse(line.isRetrying("b"))
        // Nor does one on its way hold the line any more.
        XCTAssertTrue(handle.exit.discard("a"))
        try await waitUntil("through") { !line.isBusy }
        XCTAssertEqual(handle.made, ["retry a"])
        XCTAssertEqual(told, [])
    }

    /// The timelines are late: what the call answered holds the line.
    func testBetweenTheTapAndTheFirstTimelineTheLineIsBusy() async throws {
        let handle = handle(failed("a"), hears: false)
        let gate = Gate()
        handle.room.onSend { _ in await gate.pass() }
        write("No")
        handle.exit.retry("a")
        write("Shall I?")
        XCTAssertTrue(composer.text == "Shall I?")
        gate.open()
        try await waitUntil("taken") { composer.sent == 1 }
        let early = handle.room.snapshot()
        XCTAssertEqual(composer.state, .waiting)
        write("Shall I?")
        try await quietWindow(0.1)
        XCTAssertEqual(handle.made, ["send"])
        // One from before the call comes only now.
        handle.exit.take(Records.timeline([failed("a")]))
        try await quietWindow(0.1)
        XCTAssertEqual(handle.made, ["send"])
        try handle.room.settle(try XCTUnwrap(early.onItsWay.first))
        handle.exit.take(handle.room.snapshot())
        try await waitUntil("the retry") { handle.made == ["send", "retry a"] }
    }

    /// Not the timeline that was drawn, nor the one that came last.
    func testTheRoomAsItIsNowCounts() async throws {
        let handle = handle(failed("a"), hears: false)
        let rows = [failed("a"), Records.message("other", mine: true, delivery: .sending)]
        handle.room.set(Records.changed(handle.room.snapshot(), rows: rows))
        XCTAssertFalse(line.isBusy)
        write("hello")
        XCTAssertTrue(composer.text == "hello")
        XCTAssertEqual(composer.state, .waiting)
        handle.exit.retry("a")
        try await quietWindow(0.1)
        XCTAssertEqual(handle.made, [])
        try handle.room.settle("other")
        handle.exit.take(handle.room.snapshot())
        try await waitUntil("the retry") { handle.made == ["retry a"] }
    }

    /// A message that another handle of the room has begun, between the turn and the call.
    func testTheRoomIsAskedDirectlyBeforeTheCall() async throws {
        let handle = handle(failed("a"))
        handle.exit.retry("a")
        let rows = [failed("a"), Records.message("other", mine: true, delivery: .sending)]
        handle.room.set(Records.changed(handle.room.snapshot(), rows: rows))
        try await waitUntil("seen") { line.isSending("other") }
        XCTAssertEqual(handle.made, [])
        XCTAssertTrue(line.isRetrying("a"))
        try handle.room.settle("other")
        try await waitUntil("the retry") { handle.made == ["retry a"] }
    }

    /// What is awaited before a send does not let a later tap pass.
    func testARetryDoesNotOvertakeASendThatWaitsForItsStore() async throws {
        let (gate, slow) = (Gate(), handle(failed("a")))
        let model = ComposerModel(before: { await gate.pass() }, log: { _ in })
        model.open(slow.exit)
        model.typed("hello", base: 0)
        model.send("hello", base: 0)
        slow.exit.retry("a")
        try await quietWindow(0.1)
        XCTAssertEqual(slow.made, [])
        gate.open()
        try await waitUntil("sent") { slow.room.snapshot().onItsWay.count == 1 }
        try await quietWindow(0.1)
        XCTAssertEqual(slow.made, ["send"])
        try slow.room.settle("own-1")
        try await waitUntil("the retry") { slow.made == ["send", "retry a"] }
    }

    func testAMessageFromBeforeHoldsTheLineFromTheStart() async throws {
        let handle = handle(Records.message("old", mine: true, delivery: .sending), hears: false)
        XCTAssertEqual(composer.state, .waiting)
        handle.exit.close()
        XCTAssertFalse(line.isBusy, "nobody would hear of its end")
    }

    /// the row went on its way by itself before the call, and fails again: nobody tapped a second time.
    func testARetryOfAMessageOnItsWayIsNotMadeLater() async throws {
        let handle = handle(failed("x"))
        let room = handle.room
        handle.exit.retry("x")
        room.set(Records.changed(room.snapshot(), rows: [sending("x")]))
        try await waitUntil("asked") { !line.isRetrying("x") || room.count("retry x") > 0 }
        try room.settle("x", Self.failure)
        try await quietWindow(0.2)
        XCTAssertEqual(room.count("retry x"), 0)
    }

    /// a message of ours is on its way at the call, which nobody knew at the tap.
    func testASendAsksForAMessageOnItsWayBeforeItsCall() async throws {
        let handle = handle()
        let room = handle.room
        composer.send("hello", base: 0)
        room.set(Records.changed(room.snapshot(), rows: [sending("other")]))
        try await quietWindow(0.2)
        XCTAssertEqual(room.count("send"), 0)
        try room.settle("other")
        try await waitUntil("sent") { room.count("send") == 1 }
        try room.settle("own-1")
    }

    // How old a tap may be

    /// `pocket`: how long the phone lay there, with the first message on its way.
    private func twoRetries(_ pocket: Duration) async throws -> Handle {
        try await setUp()
        let handle = handle(failed("a"), failed("b"))
        for id in ["a", "b"] { handle.exit.retry(id) }
        try await waitUntil("the first") { handle.room.snapshot().onItsWay == ["a"] }
        line.scene(inFront: false)
        clock.advance(by: pocket)
        line.scene(inFront: true)
        return handle
    }

    func testNoRetryGoesOutHoursAfterItsTap() async throws {
        for pocket in [OutLine.longest + .seconds(1), .seconds(3 * 3600)] {
            let handle = try await twoRetries(pocket)
            XCTAssertTrue(line.isRetrying("b"))
            try handle.room.settle("a", Self.failure)
            try await waitUntil("through") { !line.isBusy }
            XCTAssertEqual(handle.made, ["retry a"])
            XCTAssertFalse(line.isRetrying("b"))
            XCTAssertNotNil(handle.room.snapshot().unsent("b"))
            // As before the tap: the next one is a new one.
            handle.exit.retry("b")
            try await waitUntil("the second") { handle.made == ["retry a", "retry b"] }
        }
        XCTAssertEqual(told, [])
        XCTAssertEqual(log.lines, [])
        // In time.
        let handle = try await twoRetries(OutLine.longest)
        try handle.room.settle("a")
        try await waitUntil("the second") { handle.made == ["retry a", "retry b"] }
    }

    /// The last start is long ago, the tap is not.
    func testARetryTappedAfterThePocketGoesOut() async throws {
        let handle = handle(failed("a"), failed("b"))
        handle.exit.retry("a")
        try await waitUntil("the first") { handle.room.snapshot().onItsWay == ["a"] }
        clock.advance(by: .seconds(3 * 3600))
        handle.exit.retry("b")
        clock.advance(by: .seconds(5))
        try handle.room.settle("a")
        try await waitUntil("the second") { handle.made == ["retry a", "retry b"] }
    }

    func testATextWhoseTurnComesTooLateComesBack() async throws {
        let (gate, slow) = (Gate(), handle())
        let model = ComposerModel(before: { await gate.pass() }, log: { [log] in log.write($0) })
        model.open(slow.exit)
        model.typed("hello", base: 0)
        model.send("hello", base: 0)
        clock.advance(by: OutLine.longest + .seconds(1))
        gate.open()
        try await waitUntil("back") { model.state == .ready }
        XCTAssertEqual(slow.made, [])
        XCTAssertTrue(model.text == "hello")
        XCTAssertEqual(model.error, L10n.room_timeline_not_sent)
        model.send("hello", base: model.version)
        try await waitUntil("sent") { slow.made == ["send"] }
    }

    /// Two taps whose turn comes while the keys load.
    private func twoWithoutKeys() async throws -> Handle {
        let handle = handle(failed("a"), failed("b"), sending("x"))
        for id in ["a", "b"] { handle.exit.retry(id) }
        let header = Records.header(send: .encryptionRequired(block: .keysLoading), encrypted: true)
        try handle.room.publish(
            Records.timeline([failed("a"), failed("b"), Records.message("x", mine: true)], version: 50, header: header))
        try await waitUntil("the keys load") { line.onItsWay.isEmpty }
        return handle
    }

    /// Nobody has to come back with the keys for that, and nothing goes out when they do.
    func testKeysThatStayAwayGiveTheTapsBack() async throws {
        let handle = try await twoWithoutKeys()
        clock.advance(by: OutLine.longest - .milliseconds(1))
        try await quietWindow(0.05)
        XCTAssertTrue(line.isRetrying("a") && line.isRetrying("b"))
        clock.advance(by: .milliseconds(1))
        try await waitUntil("given back") { !line.isBusy }
        XCTAssertFalse(time.isRunning)
        try handle.room.publish(
            Records.timeline([failed("a"), failed("b")], version: 51, header: Records.header(encrypted: true)))
        try await quietWindow(0.05)
        XCTAssertEqual(handle.made, [])
    }

    /// At the return, not a while after it.
    func testKeysThatAreAwayAfterThePocketGiveTheTapsBackAtOnce() async throws {
        let handle = try await twoWithoutKeys()
        line.scene(inFront: false)
        clock.advance(by: .seconds(3 * 3600))
        try await quietWindow(0.05)
        XCTAssertTrue(line.isRetrying("a"), "in the pocket nobody stops waiting")
        line.scene(inFront: true)
        try await waitUntil("given back") { !line.isBusy }
        XCTAssertEqual(handle.made, [])
    }

    private func three() async throws -> Handle {
        let handle = handle(failed("a"), failed("b"), failed("c"))
        for id in ["a", "b", "c"] { handle.exit.retry(id) }
        try await waitUntil("the first") { handle.room.snapshot().onItsWay == ["a"] }
        return handle
    }

    /// One that is given up makes none behind it young.
    func testAllOldTapsAreGivenUp() async throws {
        let handle = try await three()
        clock.advance(by: .seconds(3 * 3600))
        try handle.room.settle("a")
        try await waitUntil("through") { !line.isBusy }
        XCTAssertEqual(handle.made, ["retry a"])
    }

    /// Two slow ones before it are no reason to give a tap up.
    func testATapBehindSlowOnesGoesOut() async throws {
        let handle = try await three()
        for (id, next) in [("a", "b"), ("b", "c")] {
            clock.advance(by: OutLine.longest - .seconds(3))
            try handle.room.settle(id)
            try await waitUntil("the next") { handle.room.snapshot().onItsWay == [next] || !line.isBusy }
        }
        XCTAssertEqual(handle.made, ["retry a", "retry b", "retry c"])
    }

    /// The parts of a retry in the core, as `longest` names them.
    func testTheLongestRetryIsWaitedFor() async {
        XCTAssertGreaterThanOrEqual(OutLine.longest, .seconds(2 + 10 + 10 + 60 + 10))
    }

    /// The row is made, the room ends, and only then the call returns.
    func testALineWithoutAHandleIsNotBusy() async throws {
        let (handle, disk) = (handle(), Gate())
        handle.room.onSent { await disk.pass() }
        write("hello")
        try await waitUntil("a row") { line.isSending("own-1") }
        handle.exit.ended(isGone: true)
        XCTAssertFalse(line.isBusy)
        disk.open()
        try await waitUntil("returned") { composer.state != .taking }
        XCTAssertFalse(line.isBusy, "nobody would hear of its end")
        line.scene(inFront: false)
        line.scene(inFront: true)
        XCTAssertFalse(time.isRunning)
        XCTAssertEqual(time.started, 1)
    }

    /// In the pocket nobody stops waiting, also in a room that was not there when the app went away.
    func testALineMadeInTheBackgroundKnowsIt() async throws {
        for isInFront in [false, true] {
            let composers = Composers(clock: clock.model, log: { _ in })
            composers.scene(inFront: isInFront)
            desk = composers.desk("general")
            let handle = handle(sending("a"))
            var isOver = false
            handle.exit.leaveRoom { if $0 { isOver = true } }
            clock.advance(by: OutLine.longest)
            if isInFront { try await waitUntil("over") { isOver } } else { try await quietWindow(0.1) }
            XCTAssertEqual(isOver, isInFront)
        }
    }

    /// Also one that starts after the time was over.
    func testEachStartHasTheSystemsTime() async throws {
        let handle = handle(failed("a"), failed("b"))
        for id in ["a", "b"] { handle.exit.retry(id) }
        try await waitUntil("the first") { handle.room.snapshot().onItsWay == ["a"] }
        clock.advance(by: OutLine.longest)
        try await waitUntil("over") { !time.isRunning }
        try handle.room.settle("a")
        try await waitUntil("the second") { handle.room.snapshot().onItsWay == ["b"] }
        XCTAssertTrue(time.isRunning)
        try handle.room.settle("b")
        try await waitUntil("through") { !line.isBusy }
        XCTAssertEqual(time.ended, [1, 2])
    }

    // How long

    func testAfterTwoSecondsATextThatWaitsIsToldWhy() async throws {
        let handle = handle()
        write("hello")
        try await waitUntil("taken") { composer.sent == 1 }
        composer.typed("next", base: composer.version)
        clock.advance(by: .seconds(1))
        try await quietWindow(0.05)
        XCTAssertNil(composer.note)
        clock.advance(by: .seconds(1))
        try await waitUntil("told") { composer.note == L10n.mobile_composer_waits }
        composer.typed("", base: composer.version)
        XCTAssertNil(composer.note, "nothing waits")
        try handle.room.settle("own-1")
        try await waitUntil("through") { !line.isBusy }
        composer.typed("next", base: composer.version)
        XCTAssertNil(composer.note)
    }

    func testTheSystemsTimeIsAskedForOnceAndGivenBackOnce() async throws {
        let handle = handle(failed("a"))
        write("hello")
        handle.exit.retry("a")
        XCTAssertEqual(time.started, 1)
        try await waitUntil("taken") { composer.sent == 1 }
        XCTAssertEqual(time.ended, [])
        try handle.room.settle("own-1")
        try await waitUntil("the retry") { handle.room.snapshot().onItsWay == ["a"] }
        XCTAssertEqual(time.ended, [])
        try handle.room.settle("a")
        try await waitUntil("through") { !line.isBusy }
        XCTAssertEqual(time.ended, [1])

        // The system wants it back: the message still settles, and a new tap asks anew.
        write("more")
        XCTAssertTrue(time.takeBack())
        try await waitUntil("taken") { composer.sent == 2 }
        try handle.room.settle("own-2")
        try await waitUntil("through") { !line.isBusy }
        XCTAssertEqual(time.ended, [1, 2])
        // Not longer than `longest` after the last start.
        write("again")
        try await waitUntil("taken") { composer.sent == 3 }
        clock.advance(by: OutLine.longest - .seconds(1))
        try await quietWindow(0.05)
        XCTAssertTrue(time.isRunning)
        clock.advance(by: .seconds(1))
        try await waitUntil("over") { !time.isRunning }
        XCTAssertEqual(time.ended, [1, 2, 3])
        XCTAssertTrue(line.isBusy)
    }

    func testNothingIsPrinted() async throws {
        let handle = handle(failed("secretid"))
        handle.exit.retry("secretid")
        for value in [line, handle.exit, desk as Any, NotYet(room: handle.room.snapshot())] as [Any] {
            var dumped = "\(value)" + String(reflecting: value)
            dump(value, to: &dumped)
            XCTAssertFalse(dumped.contains("secretid"), "printed by \(type(of: value))")
        }
    }
}
