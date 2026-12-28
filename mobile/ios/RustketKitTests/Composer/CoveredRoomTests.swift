import RustketCore
import XCTest

@testable import RustketKit

/// What becomes of the messages of a room while it lies under another one: nobody sees its rows or its field.
@MainActor
final class CoveredRoomTests: KeptTextsTestCase {
    private func enter(
        _ rid: String, over: Bool = false, _ rows: MessageRow...
    ) async throws -> (model: RoomModel, room: FakeRoom) {
        let before = a.opened.count
        if over {
            app.navigator.path = HomePath(server: "a", places: app.places + [.room(rid: rid)])
        } else {
            app.open(.room(rid: rid))
        }
        let model = try XCTUnwrap(app.room(rid))
        try await waitUntil("open") { model.phase == .open && a.opened.count == before + 1 }
        let room = try XCTUnwrap(a.opened.last)
        let version = 2 + UInt64(before) * 100
        try room.publish(Records.timeline(rows, rid: rid, version: version))
        try await waitUntil("its rows") { model.writing.timeline()?.version == version }
        return (model, room)
    }

    private func messages() -> [LocalizedText] {
        var all: [LocalizedText] = []
        while let next = app.messages.current {
            all.append(next.text)
            app.messages.close(next.id)
        }
        return all
    }

    /// A link was followed over the room; its message comes back.
    func testACoveredRoomGivesATextBack() async throws {
        let (model, room) = try await enter("general")
        let gate = hold(room, .MessageTooLong(max: 3))
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("called") { room.count("send") == 1 }
        _ = try await enter("random", over: true)
        XCTAssertEqual(app.places.count, 2)
        gate.open()
        try await waitUntil("back") { model.writing.composer.text == "Hazelnuts" }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: "general (Server a)")])
        leave()
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [], "once")
        _ = log.taken()
    }

    /// The same with a row that failed, and another workspace.
    func testACoveredRoomHasAFailedRow() async throws {
        let (model, room) = try await enter("general")
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        _ = try await enter("random", over: true)
        let said = model.writing.said
        try room.settle("own-1", Self.failure)
        try await quietWindow(0.05)
        XCTAssertEqual(model.writing.said, said)
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: "general (Server a)")])
        app.select("b")
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [], "once")
    }

    /// Of one that goes out by itself the list says it.
    func testACoveredRoomHasAMessageThatWaits() async throws {
        let (model, room) = try await enter("general")
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        _ = try await enter("random", over: true)
        try room.settle("own-1", .waiting(reason: .connection))
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
        try room.settle("own-1", Self.failure)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: "general (Server a)")])
    }

    /// It is left while its message is at its call: told once, by whoever has it then.
    func testACoveredRoomIsLeft() async throws {
        let (model, room) = try await enter("general")
        let gate = hold(room, .MessageTooLong(max: 3))
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("called") { room.count("send") == 1 }
        _ = try await enter("random", over: true)
        leave()
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
        gate.open()
        try await waitUntil("told") { app.messages.current != nil }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: "general (Server a)")])
        _ = log.taken()
    }

    /// The page under the other one is shown again before the answer is there: the row says it.
    func testARoomThatIsOnTopAgain() async throws {
        let (model, room) = try await enter("general")
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        _ = try await enter("random", over: true)
        app.navigator.path = HomePath(server: "a", places: [.room(rid: "general")])
        let said = model.writing.said
        try room.settle("own-1", Self.failure)
        try await waitUntil("said") { model.writing.said != said }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
    }

    private let notSent = L10n.mobile_room_left_not_sent(room: "general (Server a)")

    /// The core knows the end of the retry before its call has returned, and the timeline between is skipped.
    func testARetryFailsBeforeItsCallReturns() async throws {
        let (model, room) = try await enter("general", failed("x"))
        let (gate, end) = (Gate(), Gate())
        room.onRetry { _ in await gate.pass() }
        room.onRetried { await end.pass() }
        model.writing.retry("x")
        try await waitUntil("called") { room.count("retry x") == 1 }
        _ = try await enter("random", over: true)
        // Without a pause: the first timeline has its taker, and of the two that follow only the last one is taken.
        try room.publish(Records.changed(room.snapshot()))
        gate.open()
        let limit = ContinuousClock.now + .seconds(10)
        while room.snapshot().onItsWay.isEmpty, ContinuousClock.now < limit { usleep(1000) }
        XCTAssertEqual(room.snapshot().onItsWay, ["x"])
        try room.settle("x", Self.failure)
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [], "the call has not returned")
        end.open()
        try await waitUntil("told") { app.messages.current != nil }
        try room.publish(Records.changed(room.snapshot()))
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [notSent])
    }

    func testARetryFailsAfterItsCall() async throws {
        let (model, room) = try await enter("general", failed("x"))
        let gate = Gate()
        room.onRetry { _ in await gate.pass() }
        model.writing.retry("x")
        try await waitUntil("called") { room.count("retry x") == 1 }
        _ = try await enter("random", over: true)
        gate.open()
        try await waitUntil("on its way") { room.snapshot().onItsWay == ["x"] }
        try await quietWindow(0.05)
        try room.settle("x", Self.failure)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [notSent])
    }

    /// It waits for the message before it, and by then nobody may write there.
    func testARetryIsNotMade() async throws {
        for isMaybe in [false, true] {
            let x = Records.message("x", at: 1, mine: true, delivery: Self.failure, maybeSent: isMaybe)
            let (model, room) = try await enter("general", x, sending("m"))
            model.writing.retry("x")
            XCTAssertTrue(model.writing.isRetrying("x"))
            _ = try await enter("random", over: true)
            let now = room.snapshot()
            try room.publish(Records.changed(now, header: Records.header(now.header.name, send: .readOnly)))
            try room.settle("m")
            try await waitUntil("told") { app.messages.current != nil }
            XCTAssertEqual(room.count("retry x"), 0)
            let maybeSent = L10n.mobile_room_left_maybe_sent(room: "general (Server a)")
            XCTAssertEqual(messages(), [isMaybe ? maybeSent : notSent])
            leave()
        }
    }

    /// Sent, left and opened again: the call was the first page's.
    func testATextComesBackByAnEarlierPage() async throws {
        for isCovered in [true, false] {
            let (first, room) = try await enter("general")
            let gate = hold(room, .MessageTooLong(max: 3))
            tap("Hazelnuts", first.writing.composer)
            try await waitUntil("called") { room.count("send") == 1 }
            leave()
            let (second, _) = try await enter("general")
            if isCovered { _ = try await enter("random", over: true) }
            gate.open()
            try await waitUntil("back") { second.writing.composer.text == "Hazelnuts" }
            try await quietWindow(0.05)
            XCTAssertEqual(messages(), isCovered ? [notSent] : [], "covered: \(isCovered)")
            type("", second.writing.composer)
            leave()
            try await quietWindow(0.05)
            XCTAssertEqual(messages(), [], "once")
        }
        _ = log.taken()
    }

    /// Its row fails for the page that is there now and for the one that was left.
    func testARowOfAnEarlierPageFails() async throws {
        let (first, room) = try await enter("general")
        tap("Hazelnuts", first.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        leave()
        let sent = room.snapshot().rows
        let (_, next) = try await enter("general", sent[0])
        _ = try await enter("random", over: true)
        try next.settle("own-1", Self.failure)
        try room.settle("own-1", Self.failure)
        try await waitUntil("told") { app.messages.current != nil }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [notSent])
    }

    /// The process has ended meanwhile, and the server does not have it.
    func testAMessageFromBeforeComesBack() async throws {
        let (model, room) = try await enter("general")
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        try await written()
        try await restart()
        try await waitUntil("marked") { isMarked() }
        let gate = Gate()
        app.open(.room(rid: "general"))
        let after = try XCTUnwrap(app.room("general"))
        try await waitUntil("open") { after.phase == .open && a.opened.count == 1 }
        let next = try XCTUnwrap(a.opened.last)
        next.onLocate { _ in
            await gate.pass()
            throw FfiError.Refused(refusal: .messageGone)
        }
        try next.publish(Records.timeline([], version: 2))
        try await waitUntil("asked") { next.calls.contains { $0.hasPrefix("locate") } }
        _ = try await enter("random", over: true)
        gate.open()
        try await waitUntil("back") { after.writing.composer.text == "Hazelnuts" }
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [notSent])
        _ = log.taken()
    }

    /// It fails while the app is in the background; the person comes back into another room, or into this one.
    func testAFailureInTheBackground() async throws {
        enum Return: CaseIterable { case covered, left, there }
        for next in Return.allCases {
            let (model, room) = try await enter("general")
            tap("Hazelnuts", model.writing.composer)
            try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
            app.scene(.inactive)
            try await app.scene(.background)?.value
            try room.settle(try XCTUnwrap(room.snapshot().onItsWay.first), Self.failure)
            try await quietWindow(0.05)
            XCTAssertEqual(messages(), [], "it is not known yet what is seen")
            // As a link does that brings the app to the front.
            app.scene(.inactive)
            if next == .left { leave() }
            if next == .covered {
                app.navigator.path = HomePath(server: "a", places: app.places + [.room(rid: "random")])
            }
            app.scene(.active)
            try await quietWindow(0.05)
            XCTAssertEqual(messages(), next == .there ? [] : [notSent], "\(next)")
            if next == .there { _ = try await enter("random", over: true) }
            leave()
            try await quietWindow(0.05)
            XCTAssertEqual(messages(), [], "once: \(next)")
        }
    }

    /// One has failed, the next is on its way: one message for both.
    func testTwoMessages() async throws {
        for isLeft in [false, true] {
            let (model, room) = try await enter("general")
            tap("Hazelnuts", model.writing.composer)
            try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
            let own = try XCTUnwrap(room.snapshot().onItsWay.first)
            _ = try await enter("random", over: true)
            let now = room.snapshot()
            try room.publish(Records.changed(now, rows: now.rows + [failed("y")]))
            try await quietWindow(0.05)
            if isLeft { leave() }
            try await quietWindow(0.05)
            XCTAssertEqual(messages(), [], "left: \(isLeft)")
            try room.settle(own)
            try await waitUntil("told") { app.messages.current != nil }
            XCTAssertEqual(messages(), [notSent], "left: \(isLeft)")
            leave()
            try await quietWindow(0.05)
            XCTAssertEqual(messages(), [], "once")
        }
    }

    /// The person has been there meanwhile and has seen the row.
    func testWhatWasSeenIsNotTold() async throws {
        let (model, room) = try await enter("general")
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        _ = try await enter("random", over: true)
        let now = room.snapshot()
        try room.publish(Records.changed(now, rows: now.rows + [failed("y")]))
        try await quietWindow(0.05)
        app.navigator.path = HomePath(server: "a", places: [.room(rid: "general")])
        try await quietWindow(0.05)
        _ = try await enter("random", over: true)
        try room.settle("own-1")
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
    }

    func testNobodyKnowsWhetherItWasSent() async throws {
        let (model, room) = try await enter("general")
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        _ = try await enter("random", over: true)
        try room.settle("own-1", Self.failure, maybeSent: true)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [L10n.mobile_room_left_maybe_sent(room: "general (Server a)")])
    }

    private func remove(_ id: String) async throws {
        app.leave.ask(.remove, serverId: id)
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
        try await waitUntil("asked") { core.removals.last == id }
    }

    /// The only workspace needs no name.
    func testOneWorkspace() async throws {
        app.select("b")
        try await remove("b")
        try await waitUntil("alone") { app.accounts.count == 1 }
        _ = messages()
        let (model, room) = try await enter("general")
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        _ = try await enter("random", over: true)
        try room.settle("own-1", Self.failure)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: "general")])
    }

    /// What the workspace says then is of no use, also when the removal fails.
    func testAWorkspaceThatIsBeingRemoved() async throws {
        let (model, room) = try await enter("general")
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        leave()
        let answer = Gate()
        core.onRemove {
            await answer.pass()
            throw FfiError.Timeout
        }
        try await remove("a")
        try room.settle("own-1", Self.failure)
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
        answer.open()
        try await waitUntil("refused") { app.removing.isEmpty }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [Sentences.told(FfiError.Timeout)].compactMap { $0 })
        _ = log.taken()
    }
}
