import RustketCore
import XCTest

@testable import RustketKit

/// The place of a thread among the pages, its opening and its end.
@MainActor
final class ThreadPagesTests: ThreadTestCase {
    func testAThreadShowsOverItsRoomAndBackReturnsToTheRoom() async throws {
        let room = try await enterRoom()
        XCTAssertEqual(room.seen, ["p", "r2", "q"])
        let thread = try await enterThread(from: room)
        isAt(Self.general, Self.thread)
        XCTAssertEqual(a.openers, [nil, "p"])
        XCTAssertNil(thread.model.reading.lit)
        // The room is open still, and nobody sees it.
        try await waitUntil("hidden") { !room.room.isShown }
        XCTAssertEqual(room.detached, 0)
        let seenBefore = room.room.viewings.count
        try await publish([parent, second, question, Records.message("new", at: 50)], in: room)
        room.list.toEnd()
        room.list.lay()
        XCTAssertFalse(room.room.calls.contains("shown new"))
        XCTAssertEqual(thread.seen, ["p", "r1", "r2"])
        back()
        isAt(Self.general)
        XCTAssertEqual(thread.detached, 1)
        XCTAssertTrue(app.room(Self.general) === room.model)
        try await waitUntil("shown") { room.room.isShown }
        try await room.list.stand()
        XCTAssertGreaterThan(room.room.viewings.count, seenBefore)
        XCTAssertEqual(room.seen, ["p", "r2", "q", "new"])
        XCTAssertEqual(messages(), [])
    }

    func testEveryWayToAnOpenChatGoesBackToIt() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        // From the thread to the room and back to the thread, by messages that stand elsewhere.
        app.goes(to: FoundElsewhere(message: "q", atMs: 40, thread: nil), from: Self.thread, of: "a")
        isAt(Self.general)
        XCTAssertTrue(app.room(Self.general) === room.model)
        XCTAssertEqual(thread.detached, 1)
        let again = try await enterThread(from: room)
        XCTAssertFalse(again.model === thread.model)
        // A room over it, and from there to the thread.
        app.navigator.path = HomePath(server: "a", places: app.places + [.room(rid: "random")])
        try await waitUntil("open") { app.room("random")?.phase == .open }
        a.onLink { _ in LinkTarget(target: .room(rid: "general"), messageId: "r1") }
        room.room.onLocate { _ in MessagePlace(threadId: "p", tsMs: 20) }
        let isOut = await app.follow(link: "x", in: try XCTUnwrap(app.room("random")))
        XCTAssertFalse(isOut)
        try await waitUntil("the thread") { app.places.count == 2 }
        isAt(Self.general, Self.thread)
        XCTAssertTrue(app.room(Self.general) === room.model)
        XCTAssertEqual(messages(), [])
    }

    /// What was looked for in the room, and what lies over it, end when a thread of it comes over it: the room is not in
    /// front, though its id is that of the page that is.
    func testARoomUnderItsThreadHasNothingOnTheWayAndNothingOverIt() async throws {
        let room = try await enterRoom()
        let gate = Gate()
        room.room.onLocate { _ in
            await gate.pass()
            return MessagePlace(threadId: nil, tsMs: 1)
        }
        a.onLink { _ in LinkTarget(target: .room(rid: "general"), messageId: "old") }
        _ = await app.follow(link: "x", in: room.model)
        try await waitUntil("looks for it") { room.model.reading.isSeeking }
        room.model.showMenu("q")
        XCTAssertNotNil(room.model.over)
        let thread = try await enterThread(from: room)
        XCTAssertFalse(room.model.reading.isSeeking)
        XCTAssertNil(room.model.over)
        XCTAssertEqual([room.room.isShown, thread.room.isShown], [false, true])
        gate.open()
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
        isAt(Self.general, Self.thread)
    }

    func testAThreadFromAThreadOfTheSameRoomTakesItsPlace() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        app.goes(to: FoundElsewhere(message: "x1", atMs: 50, thread: "q"), from: Self.thread, of: "a")
        let other = Chat(rid: "general", thread: "q")
        isAt(Self.general, other)
        XCTAssertEqual(thread.detached, 1)
        XCTAssertEqual(room.detached, 0)
        let next = try await page(other, [Records.message("x1", at: 50, tmid: "q")])
        back()
        isAt(Self.general)
        XCTAssertEqual(next.detached, 1)
        // One that came for a page which has gone leads nowhere.
        app.goes(to: FoundElsewhere(message: "x1", atMs: 50, thread: "q"), from: other, of: "a")
        app.goes(to: FoundElsewhere(message: "x1", atMs: 50, thread: "q"), from: Self.general, of: "b")
        isAt(Self.general)
    }

    func testARoomOpenedFromAThreadStandsAboveAndBothAreFoundAsTheyWere() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        type("half a reply", thread.composer)
        a.onLink { _ in LinkTarget(target: .room(rid: "random"), messageId: "z") }
        _ = await app.follow(link: "x", in: thread.model)
        let random = Chat(rid: "random")
        try await waitUntil("the room") { app.places.count == 3 }
        isAt(Self.general, Self.thread, random)
        let above = try await page(random, [Records.message("z")])
        try await waitUntil("the way") { above.model.reading.target != nil }
        try await above.list.go()
        XCTAssertEqual([room.seen, thread.seen, above.seen], [[], [], ["z"]])
        back()
        XCTAssertTrue(app.room(Self.thread) === thread.model)
        XCTAssertTrue(thread.composer.text == "half a reply")
        try await waitUntil("shown") { thread.room.isShown }
        XCTAssertFalse(room.room.isShown)
        back()
        XCTAssertTrue(app.room(Self.general) === room.model)
        XCTAssertEqual([room.detached, thread.detached, above.detached], [0, 1, 1])
    }

    /// A link to a message of a thread in a room that is not open: the room comes with it, and is under it.
    func testAThreadWithoutItsRoomComesWithIt() async throws {
        let room = try await enterRoom()
        a.onLink { _ in LinkTarget(target: .room(rid: "random"), messageId: "r9") }
        a.onOpen { _ in }
        _ = await app.follow(link: "x", in: room.model)
        let random = Chat(rid: "random")
        let above = try await page(random, [Records.message("z")])
        app.goes(to: FoundElsewhere(message: "r9", atMs: 5, thread: "t9"), from: random, of: "a")
        isAt(Self.general, random, Chat(rid: "random", thread: "t9"))
        app.navigator.path = HomePath(server: "a", places: [.chat(Self.general)])
        XCTAssertEqual(above.detached, 1)
        app.goes(to: FoundElsewhere(message: "r1", atMs: 5, thread: "p"), from: Self.general, of: "a")
        isAt(Self.general, Self.thread)
    }

    func testAnotherRoomOrASignOutClosesTheThread() async throws {
        var room = try await enterRoom()
        var thread = try await enterThread(from: room)
        app.navigator.path = HomePath(server: "a", places: [.room(rid: "random")])
        XCTAssertEqual([room.detached, thread.detached], [1, 1])
        leave()
        room = try await enterRoom()
        thread = try await enterThread(from: room)
        app.select("b")
        XCTAssertEqual([room.detached, thread.detached], [1, 1])
        app.select("a")
        room = try await enterRoom()
        thread = try await enterThread(from: room)
        // The session ends, and the handles hear of it.
        try room.room.end(.signedOut)
        try thread.room.end(.signedOut)
        a.set(Records.state(30, id: "a", phase: .signedOut(reason: nil), connection: .online))
        try a.publish()
        try await waitUntil("closed") { room.detached == 1 && thread.detached == 1 }
        XCTAssertTrue(app.places.isEmpty)
        XCTAssertEqual(messages(), [])
    }

    // The opening

    /// Whoever asked is not there any more: the handle that comes is let go of once, and nothing is said.
    func testALateHandleIsDetachedOnce() async throws {
        let ways: [(String, @MainActor () async throws -> Void)] = [
            ("back", { self.back() }),
            (
                "another room",
                { self.app.navigator.path = HomePath(server: "a", places: [.room(rid: "random")]) }
            ),
            ("another workspace", { self.app.select("b") }),
            (
                "another message",
                {
                    let found = FoundElsewhere(message: "q", atMs: 40, thread: nil)
                    self.app.goes(to: found, from: Self.thread, of: "a")
                }
            ),
            ("the background", { try await self.inBackground() }),
            (
                "a sign-out",
                {
                    self.a.set(Records.state(40, id: "a", phase: .signedOut(reason: nil), connection: .online))
                    try self.a.publish()
                    try await waitUntil("signed out") { self.app.places.isEmpty }
                }
            ),
        ]
        for (what, act) in ways {
            app.select("a")
            let room = try await enterRoom()
            let gate = Gate()
            a.onOpenChat { chat in if chat.thread != nil { await gate.pass() } }
            let (asked, before) = (a.openers.count, a.opened.count)
            app.openThread(of: "p", in: room.model)
            isAt(Self.general, Self.thread)
            try await waitUntil("asked") { a.openers.count == asked + 1 }
            try await act()
            gate.open()
            try await waitUntil("the handle after \(what)") { a.opened[before...].contains { $0.tmid() == "p" } }
            let late = try XCTUnwrap(a.opened.last { $0.tmid() == "p" })
            try await waitUntil("let go after \(what)") { late.count("detach") > 0 }
            try await quietWindow(0.02)
            XCTAssertEqual(late.calls, ["detach"], what)
            XCTAssertNil(app.room(Self.thread), what)
            XCTAssertEqual(messages(), [], what)
            a.onOpenChat(nil)
            leave()
        }
        _ = log.taken()
    }

    private func inBackground() async throws {
        app.scene(.inactive)
        try await FakeLife.returns("the background") { [app] in await app!.scene(.background)?.value }
        // The room is there when the person comes back.
        isAt(Self.general)
        app.scene(.active)
    }

    func testARefusedOpeningClosesThePageAndSaysWhyOnce() async throws {
        let room = try await enterRoom()
        let ends: [(FfiError, LocalizedText?)] = [
            (.Refused(refusal: .messageGone), Sentences.inRoom(FfiError.Refused(refusal: .messageGone))),
            (.Refused(refusal: .threadsOff), Sentences.inRoom(FfiError.Refused(refusal: .threadsOff))),
            (.Timeout, Sentences.inRoom(FfiError.Timeout)), (.UnknownRoom, nil), (.NotSignedIn, nil),
        ]
        for (error, sentence) in ends {
            a.onOpenChat { chat in if chat.thread != nil { throw error } }
            app.openThread(of: "p", in: room.model)
            isAt(Self.general, Self.thread)
            try await waitUntil("closed") { app.places.count == 1 }
            XCTAssertTrue(app.room(Self.general) === room.model)
            try await quietWindow(0.02)
            XCTAssertEqual(messages(), sentence.map { [$0] } ?? [])
        }
        _ = log.taken()
    }

    /// Opened from under another page, its place goes and that one stays.
    func testARefusedOpeningUnderAnotherPage() async throws {
        let room = try await enterRoom()
        let gate = Gate()
        a.onOpenChat { chat in
            guard chat.thread != nil else { return }
            await gate.pass()
            throw FfiError.Timeout
        }
        app.openThread(of: "p", in: room.model)
        app.navigator.path = HomePath(server: "a", places: app.places + [.room(rid: "random")])
        gate.open()
        try await waitUntil("gone") { app.places.count == 2 }
        isAt(Self.general, Chat(rid: "random"))
        XCTAssertEqual(messages().count, 1)
        _ = log.taken()
    }

    /// One that has not been sent yet names its thread by the first message.
    func testAThreadOpensAsItsOwnThreadAndAnUnsentReplyByItsParent() async throws {
        let room = try await enterRoom()
        let own = Records.message("own", at: 50, mine: true, delivery: Self.failure, tmid: "p")
        try await publish([parent, second, own], in: room)
        app.openThread(of: "own", in: room.model)
        isAt(Self.general, Self.thread)
        try await waitUntil("asked") { a.openers.count == 2 }
        XCTAssertEqual(a.openers.last, "p")
        back()
        // A reply that is shown in the room: the thread, at that reply.
        app.openThread(of: "r2", in: room.model)
        try await waitUntil("asked") { a.openers.count == 3 }
        XCTAssertEqual(a.openers.last, "r2")
        let thread = try await page(Self.thread, [first, second])
        try await waitUntil("there") { thread.model.reading.target != nil }
        XCTAssertFalse(thread.room.calls.contains { $0.hasPrefix("locate") })
        // One that is not there any more opens nothing.
        app.openThread(of: "gone", in: thread.model)
        isAt(Self.general, Self.thread)
        XCTAssertEqual(messages().count, 1)
    }

    // The end

    func testAThreadThatIsGoneClosesAlone() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        try thread.room.end(.threadGone)
        try await waitUntil("closed") { app.places.count == 1 }
        isAt(Self.general)
        XCTAssertEqual([room.detached, thread.detached], [0, 1])
        XCTAssertEqual(messages(), [L10n.mobile_thread_closed_gone])
        try await waitUntil("shown") { room.room.isShown }
    }

    /// Under another page the sentence says where.
    func testAThreadThatIsGoneUnderAnotherPage() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        app.navigator.path = HomePath(server: "a", places: app.places + [.room(rid: "random")])
        try await waitUntil("open") { app.room("random")?.phase == .open }
        try thread.room.end(.threadGone)
        try await waitUntil("closed") { app.places.count == 2 }
        isAt(Self.general, Chat(rid: "random"))
        XCTAssertEqual(
            messages(), [L10n.mobile_notice_in_room(room: Self.named, text: L10n.mobile_thread_closed_gone)])
    }

    func testARoomThatEndsSaysItOnceNotAlsoForItsThread() async throws {
        for isThreadFirst in [false, true] {
            let room = try await enterRoom()
            let thread = try await enterThread(from: room)
            for page in isThreadFirst ? [thread, room] : [room, thread] { try page.room.end(.gone) }
            try await waitUntil("closed") { app.places.isEmpty }
            try await quietWindow(0.02)
            XCTAssertEqual([room.detached, thread.detached], [1, 1])
            XCTAssertEqual(messages(), [L10n.mobile_room_closed_gone])
        }
    }

    /// A message that did not go out: the thread's own sentence would not say so.
    func testAMessageThatWaitsInAThreadThatIsGone() async throws {
        let ends: [(MessageRow, LocalizedText)] = [
            (failed("own"), L10n.mobile_room_left_not_sent(room: Self.named)),
            (sending("own"), L10n.mobile_room_left_maybe_sent(room: Self.named)),
        ]
        for (row, sentence) in ends {
            let room = try await enterRoom()
            let thread = try await enterThread(from: room, "p", [first, row])
            try thread.room.end(.threadGone)
            try await waitUntil("closed") { app.places.count == 1 }
            try await quietWindow(0.02)
            XCTAssertEqual(messages(), [sentence])
            XCTAssertEqual(room.detached, 0)
        }
    }

    /// While its page was left already: the room and its other messages stay.
    func testAThreadThatWasLeftIsGone() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let gate = Gate()
        thread.room.onSend { _ in
            await gate.pass()
            throw FfiError.UnknownRoom
        }
        tap("Pecans", thread.composer)
        try await waitUntil("called") { thread.room.count("send") == 1 }
        back()
        tap("Walnuts", room.composer)
        try await waitUntil("a row") { room.room.snapshot().onItsWay.count == 1 }
        leave()
        gate.open()
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
        try thread.room.end(.threadGone)
        try await waitUntil("told") { app.messages.current != nil }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: Self.named)])
        XCTAssertEqual([room.detached, thread.detached], [0, 1])
        // The room's own message is told of as ever.
        try room.room.settle(try XCTUnwrap(room.room.snapshot().onItsWay.first), Self.failure)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: Self.named)])
        _ = log.taken()
    }

    // A link in a thread

    private func names(_ id: String, _ pages: [Page], _ answer: @escaping @Sendable () async throws -> MessagePlace) {
        a.onLink { _ in LinkTarget(target: .room(rid: "general"), messageId: id) }
        for page in pages { page.room.onLocate { _ in try await answer() } }
    }

    func testALinkInAThreadToItsOwnReplyStaysThere() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        names("r1", [room, thread]) { MessagePlace(threadId: "p", tsMs: 20) }
        _ = await app.follow(link: "x", in: thread.model)
        isAt(Self.general, Self.thread)
        try await waitUntil("the way") { thread.model.reading.target != nil }
        XCTAssertTrue(app.room(Self.thread) === thread.model)
        XCTAssertEqual(thread.detached, 0)
        // One of the room leads there.
        names("q", [room, thread]) { MessagePlace(threadId: nil, tsMs: 40) }
        _ = await app.follow(link: "x", in: thread.model)
        try await waitUntil("the room") { app.places.count == 1 }
        XCTAssertTrue(app.room(Self.general) === room.model)
        XCTAssertEqual(messages(), [])
    }

    /// They were switched off while its page stands there: its own reply is shown there still, one of another thread in
    /// the room.
    func testLinksInAThreadWhileThreadsAreOff() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        for page in [room, thread] {
            let now = page.room.snapshot()
            try page.room.publish(Records.changed(now, header: Records.header(threads: false)))
            try await waitUntil("off") { page.model.header?.threads == false }
        }
        names("r1", [room, thread]) { MessagePlace(threadId: "p", tsMs: 20) }
        _ = await app.follow(link: "x", in: thread.model)
        try await waitUntil("the way") { thread.model.reading.target != nil }
        isAt(Self.general, Self.thread)
        names("x1", [room, thread]) { MessagePlace(threadId: "q", tsMs: 50) }
        room.room.onReveal { _ in .notLoaded }
        _ = await app.follow(link: "x", in: thread.model)
        try await waitUntil("the room") { app.places.count == 1 }
        isAt(Self.general)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(room.room.count("reveal x1"), 1)
        XCTAssertEqual(messages(), [L10n.mobile_refusal_threads_off])
    }

    func testALinkInAThreadThatLeadsNowhereLeavesOneThere() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        names("x9", [room, thread]) { throw FfiError.Refused(refusal: .messageGone) }
        _ = await app.follow(link: "x", in: thread.model)
        try await waitUntil("told") { app.messages.current != nil }
        isAt(Self.general, Self.thread)
        XCTAssertEqual(messages(), [L10n.mobile_show_not_found])
        _ = log.taken()
    }

    /// What came to the room meanwhile is not before the person's eyes on the way.
    func testALinkInAThreadReadsNothingInTheRoom() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        try await publish([parent, second, question, Records.message("new", at: 50)], in: room)
        let gate = Gate()
        names("r9", [room, thread]) {
            await gate.pass()
            return MessagePlace(threadId: "p", tsMs: 20)
        }
        _ = await app.follow(link: "x", in: thread.model)
        try await waitUntil("asked") { (room.room.calls + thread.room.calls).contains("locate r9") }
        XCTAssertFalse(room.room.isShown)
        XCTAssertFalse(room.room.calls.contains("shown new"))
        isAt(Self.general, Self.thread)
        gate.open()
        leave()
    }

    // The opening and the end, once more

    /// Under another page the sentence says where.
    func testARefusedOpeningUnderAnotherPageNamesTheRoom() async throws {
        let room = try await enterRoom()
        let gate = Gate()
        a.onOpenChat { chat in
            guard chat.thread != nil else { return }
            await gate.pass()
            throw FfiError.Timeout
        }
        app.openThread(of: "p", in: room.model)
        app.navigator.path = HomePath(server: "a", places: app.places + [.room(rid: "random")])
        gate.open()
        try await waitUntil("gone") { app.places.count == 2 }
        let why = Sentences.inRoom(FfiError.Timeout)
        XCTAssertEqual(messages(), [L10n.mobile_notice_in_room(room: "general (Server a)", text: why)])
        _ = log.taken()
    }

    /// Nobody did anything wrong, and nothing can be done.
    func testAnOpeningThatIsBrokenOffSaysNothing() async throws {
        let room = try await enterRoom()
        a.onOpenChat { chat in if chat.thread != nil { throw FfiError.Cancelled } }
        app.openThread(of: "p", in: room.model)
        try await waitUntil("closed") { app.places.count == 1 }
        try await quietWindow(0.02)
        XCTAssertEqual(messages(), [])
        _ = log.taken()
    }

    /// It was left with a message on its way, is open again, and then deleted.
    func testAThreadThatIsGoneIsToldOnceAlsoWithAHandleFromBefore() async throws {
        for isPageFirst in [true, false] {
            let room = try await enterRoom()
            let old = try await enterThread(from: room, "p", [first, sending("own")])
            back()
            let next = try await enterThread(from: room, "p", [first, sending("own")])
            XCTAssertEqual(old.detached, 0)
            for page in isPageFirst ? [next, old] : [old, next] { try page.room.end(.threadGone) }
            try await waitUntil("closed") { app.places.count == 1 }
            try await quietWindow(0.05)
            XCTAssertEqual(messages(), [L10n.mobile_room_left_maybe_sent(room: Self.named)], "\(isPageFirst)")
            XCTAssertEqual([old.detached, next.detached], [1, 1])
            leave()
        }
    }

    /// The line of the room knows of it, and no row does.
    func testAMessageAtItsCallWhenTheThreadGoesMayHaveBeenSent() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let gate = hold(thread.room, .Refused(refusal: .messageGone))
        tap("Walnuts", thread.composer)
        try await waitUntil("called") { thread.room.count("send") == 1 }
        try thread.room.end(.threadGone)
        try await waitUntil("closed") { app.places.count == 1 }
        XCTAssertEqual(messages(), [L10n.mobile_room_left_maybe_sent(room: Self.named)])
        gate.open()
        try await waitUntil("in the room") { room.composer.text == "Walnuts" }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [], "it was told")
        _ = log.taken()
    }

    /// The handle that was left has the message, the page has none: one sentence, whichever hears of the end first.
    func testAMessageAtItsCallOnALeftHandleIsToldWithTheThread() async throws {
        for isPageFirst in [true, false] {
            let room = try await enterRoom()
            let left = try await enterThread(from: room)
            let gate = hold(left.room, .Refused(refusal: .messageGone))
            tap("Walnuts", left.composer)
            try await waitUntil("called") { left.room.count("send") == 1 }
            back()
            let page = try await enterThread(from: room)
            for handle in isPageFirst ? [page, left] : [left, page] { try handle.room.end(.threadGone) }
            try await waitUntil("closed") { app.places.count == 1 && left.detached == 1 && page.detached == 1 }
            try await quietWindow(0.05)
            XCTAssertEqual(messages(), [L10n.mobile_room_left_maybe_sent(room: Self.named)], "\(isPageFirst)")
            gate.open()
            try await waitUntil("in the room") { room.composer.text == "Walnuts" }
            try await quietWindow(0.05)
            XCTAssertEqual(messages(), [], "it was told")
            type("", room.composer)
            leave()
        }
        _ = log.taken()
    }

    /// A notification of a thread whose opening is given up in the background asks for the thread again.
    func testAThreadFromANotificationIsAskedForAnewAfterTheBackground() async throws {
        let gate = Gate()
        a.onOpenChat { chat in if chat.thread != nil { await gate.pass() } }
        app.roomRequest = RoomRequest(server: "a", room: "general", thread: "p")
        app.followRequest()
        isAt(Self.general, Self.thread)
        let asked = a.openers.count
        app.scene(.inactive)
        try await FakeLife.returns("the background") { [app] in await app!.scene(.background)?.value }
        isAt(Self.general)
        app.scene(.active)
        try await waitUntil("asked anew") { a.openers.count > asked && app.places.count == 2 }
        isAt(Self.general, Self.thread)
        gate.open()
        try await waitUntil("open") { app.room(Self.thread)?.phase == .open }
    }

    /// The list does not have the room: the server opens it, and the thread comes over it.
    func testAThreadOfARoomThatOnlyTheServerKnows() async throws {
        app.roomRequest = RoomRequest(server: "a", rid: "far", thread: "t9", path: nil, message: nil)
        app.followRequest()
        try await waitUntil("waits") { !clock.waits.isEmpty }
        clock.advance(by: .seconds(1))
        try await waitUntil("the thread") { app.places.count == 2 }
        isAt(Chat(rid: "far"), Chat(rid: "far", thread: "t9"))
    }
}
