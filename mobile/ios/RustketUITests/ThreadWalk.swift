import XCTest

/// Pass 31: a thread as a page: the ways into it and back, what is read, answering, the bell, and where a typed text
/// goes when the thread is deleted. Each test starts by itself on a server of its own.
final class ThreadWalk: WalkCase {
    private typealias Asked = Walk.Asked
    private typealias Sent = Walk.Sent
    private typealias Thread = Walk.Thread
    private static let room = Walk.Place.roadmap

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    /// The first message stands first, then the line with the number, then these replies, which end the list.
    @MainActor
    private func expectThread(
        _ walk: Walk, _ thread: Thread, _ replies: [String], file: StaticString = #filePath, line: UInt = #line
    ) throws {
        let ids = try (walk.frame.lines ?? []).map(\.id).filter { $0 == "top" || $0.hasPrefix("m:") }
        XCTAssertEqual(ids, [thread.line, "top"] + replies.map { "m:\($0)" }, "the page", file: file, line: line)
        let words = try walk.words("room_panel.thread_replies", count: replies.count)
        XCTAssertEqual(walk.element("thread.replies").label, words, "the line", file: file, line: line)
    }

    // The ways into a thread and back

    /// By the line under a message, by the one over a reply that the room shows, by the quote of a reply, and by the
    /// menu, which brings the keyboard. Back, the room stands where it stood.
    @MainActor
    func testWaysInAndBack() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        let followed = Thread.followed
        let line = try await walk.way(followed.id, .replies)
        XCTAssertTrue(line.label.contains(try walk.words("room_timeline.replies", count: 1)), "the line's words")
        XCTAssertGreaterThanOrEqual(line.frame.height, 43.5, "the line under a message")
        try await walk.shoot("ways-01-room", audited: true)
        var before = try walk.frame
        try await walk.touch(line, "row.thread")
        try await walk.needThread(followed)
        try expectThread(walk, followed, [followed.reply(1)])
        XCTAssertNil(walk.keyboard, "the keyboard comes with a thread that is only read")
        try await walk.shoot("ways-02-thread")
        try await walk.leaveThread()
        try walk.expectSamePlace(before, "back from the line under a message")

        let shown = Thread.shown
        let over = try await walk.way(shown.reply(2), .inThread)
        XCTAssertGreaterThanOrEqual(over.frame.height, 43.5, "the line over a reply")
        before = try walk.frame
        try await walk.touch(over, "row.inThread")
        try await walk.needThread(shown)
        try expectThread(walk, shown, [shown.reply(1), shown.reply(2)])
        try await walk.leaveThread()
        try walk.expectSamePlace(before, "back from the line over a reply")

        let quoting = try await aQuote(walk, of: shown.reply(2))
        before = try walk.frame
        let quoted = walk.element("row.\(quoting)").descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", "On Friday, for everybody."))
        let card = try XCTUnwrap(
            quoted.allElementsBoundByIndex.map(\.frame).min { $0.height < $1.height }, "no card of the quote")
        walk.tapWindow(at: card.center)
        try await walk.needThread(shown)
        try expectThread(walk, shown, [shown.reply(1), shown.reply(2)])
        try await walk.leaveThread()
        try walk.expectSamePlace(before, "back from a quote")

        let alone = Thread.alone
        try await walk.reachWhole(alone.line)
        before = try walk.frame
        try await walk.change(alone.line, .thread)
        try await walk.needThread(alone)
        try await walk.needWritable()
        XCTAssertTrue(walk.typed.isEmpty, "a text in the field of a new thread")
        try await walk.shoot("ways-03-write", audited: true)
        // The server's word for the box: on for the first reply of a thread, and off for the one after it.
        try await walk.needAlso(true, "a thread without a reply")
        try await walk.write("Thank you.")
        try await walk.needSent(try await walk.send("Thank you."))
        try await walk.needAlso(false, "after the first reply")
        try await walk.leaveThread()
        try await walk.expectNoKeyboard(after: "the way back")
        // Its message has a line more now, for which those below give way.
        let own = try XCTUnwrap(before.line(alone.line)).top
        let below = Set((before.lines ?? []).filter { $0.top > own }.map(\.id))
        try walk.expectSamePlace(before, except: below, "back from \"Reply in thread\"")
        // The menu in the thread does not lead to where one is.
        try await walk.enter(followed)
        for id in [followed.id, followed.reply(1)] {
            try await walk.openMenu("m:\(id)")
            XCTAssertFalse(try walk.choices().contains(.thread), "\"Reply in thread\" within the thread")
            try await walk.closeMenu()
        }
        try await walk.leaveThread()
        let sent = try await walk.mock.sent(server).last
        XCTAssertEqual(sent?.tmid, alone.id, "the thread of the first reply")
        XCTAssertEqual(sent?.tshow, true, "the first reply goes to the room as well")
        try await walk.expectChanges(server, [])
    }

    /// Sends one, with the keyboard closed again.
    @MainActor
    private func aQuote(_ walk: Walk, of message: String) async throws -> String {
        try await walk.quote("m:\(message)")
        try await walk.openField()
        try await walk.write("Good to know.")
        let id = try await walk.send("Good to know.")
        try await walk.needSent(id)
        try await walk.closeKeyboardByButton()
        try await walk.needPageRest()
        return id
    }

    /// From outside the app, over the list of the rooms: to a reply far above in its thread.
    @MainActor
    func testALinkToAReply() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading("threads")
        let reply = Thread.long.reply(5)
        try walk.openLink(to: "path=channel/roadmap%3Fmsg%3D\(reply)", of: server)
        try await walk.needThread(.long)
        try await walk.need("\(reply) is not on screen") { (try? walk.frame.showsWhole("m:\(reply)")) == true }
        try await walk.shoot("link-01", audited: true)
        try await walk.leaveThread()
        try await walk.goBack()
    }

    /// Of 120 replies the newest are there; the others come from above, and over them all stands the first message.
    @MainActor
    func testALongThread() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        let long = Thread.long
        try await walk.enter(long)
        try walk.expectAtBottom("m:\(long.reply(120))")
        try await walk.shoot("long-01-end", audited: true)
        let mark = try await walk.needPageRest()
        try await walk.reachTop()
        try await walk.reach(long.line)
        let ids = try (walk.frame.lines ?? []).map(\.id).filter { $0 == "top" || $0.hasPrefix("m:") }
        XCTAssertEqual(Array(ids.prefix(3)), [long.line, "top", "m:\(long.reply(1))"], "the upper end")
        XCTAssertEqual(walk.element("thread.replies").label, try walk.words("room_panel.thread_replies", count: 120))
        // Never two that do not follow each other.
        for frame in try walk.seen(since: mark) {
            let numbers = frame.messages.compactMap { line in
                line.id.hasPrefix("\(long.line)-r") ? Int(line.id.suffix(3)) : nil
            }
            let follows = zip(numbers, numbers.dropFirst()).allSatisfy { $1 == $0 + 1 }
            XCTAssertTrue(follows, "frame \(frame.number) shows \(numbers)")
            guard follows else { break }
        }
        try await walk.shoot("long-02-top", audited: true)
        try await walk.leaveThread()
        try await walk.expectSent(server, [], [])
    }

    // What is read

    /// A thread that was open is read, once, and the room under it is not; a reply that comes meanwhile is read as
    /// well, one that comes after the page has gone is not. A message of the room is read once one is back. (The core
    /// marks no room by itself in which another thread is unread.)
    @MainActor
    func testRead() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        let (own, mention, room) = (Thread.own, Thread.mention, Self.room.rid)
        try await walk.enter(mention)
        try await walk.expectReads(server, [mention.id], "a thread")
        try await walk.leaveThread()
        try await walk.enter(own)
        let more = try await walk.mock.reply(server, to: own.id, in: room, from: "leo", "And the cups.")
        try await walk.need("the new reply does not come") { walk.element("row.\(more)").exists }
        try await walk.needThread(own, replies: 2)
        let threads = [mention.id, own.id, own.id]
        // The read of the last unread thread takes the mark of its room along, so the message comes after it.
        try await walk.expectReads(server, threads, "a reply in the open thread")
        let covered = try await walk.mock.message(server, in: room, from: "sam", "Who has the ladder?")
        try await walk.expectReads(server, threads, "a message in the room under the thread")
        try await walk.leaveThread()
        try await walk.reachWhole("m:\(covered)")
        try await walk.expectReads(server, threads + [room], "back in the room")
        try await walk.mock.reply(server, to: own.id, in: room, from: "leo", "Four of them.")
        try await walk.expectReads(server, threads + [room], "a reply to a thread that was left")
    }

    // Answering

    /// A reply goes to its thread, with the box also to the room, which shows it. The box is off again for the next
    /// one. A refused reply stays, says so and goes out by "Retry", to the thread alone.
    @MainActor
    func testAnswering() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        let one = Thread.one
        let texts = ["Not yet, I think.", "It is dry now.", "Come and see.", "Bring a cloth."]
        try await walk.enter(one)
        try await walk.needAlso(false, "a thread with a reply")
        try await walk.openField()
        try await walk.write(texts[0])
        let first = try await walk.send(texts[0])
        try await walk.needSent(first)
        try await walk.setAlso(true)
        try await walk.shoot("answer-01-box")
        try await walk.write(texts[1])
        let second = try await walk.send(texts[1])
        try await walk.needSent(second)
        try await walk.needAlso(false, "after a reply that went to the room as well")
        try await walk.write(texts[2])
        let third = try await walk.send(texts[2])
        try await walk.needSent(third)
        try await walk.mock.answer(server, on: .send, how: .refused)
        try await walk.write(texts[3])
        let fourth = try await walk.send(texts[3])
        try await walk.needFailed(fourth, maybeSent: false)
        try await walk.shoot("answer-02-refused", audited: true)
        try await walk.mock.answer(server, on: .send, how: .ok)
        try await walk.tapRetry(of: fourth)
        try await walk.needSent(fourth)
        try await walk.needThread(one, replies: 5)
        try await walk.leaveThread()
        try await walk.reachWhole("m:\(second)")
        XCTAssertTrue(walk.button("row.\(second).inThread").exists, "the room does not say that it is a reply")
        for id in [first, third, fourth] {
            XCTAssertFalse(walk.element("row.\(id)").exists, "the room shows a reply that is the thread's alone")
        }
        try await walk.shoot("answer-03-room", audited: true)
        try await walk.expectSent(
            server, texts,
            [
                Sent(text: 1, thread: one.id, shown: false, stored: true),
                Sent(text: 2, thread: one.id, shown: true, stored: true),
                Sent(text: 3, thread: one.id, shown: false, stored: true),
                Sent(text: 4, thread: one.id, shown: false, stored: false),
                Sent(text: 4, thread: one.id, shown: false, stored: true),
            ])
    }

    /// The text of the thread and that of its room are two, over a new start as well. The mark is at the room and at
    /// the line of the thread.
    @MainActor
    func testTwoTexts() async throws {
        let state = Walk.freshState()
        let (walk, server) = try await Walk.inThreads(self, state: state)
        let (one, ofThread, ofRoom) = (Thread.one, "Ask Sam about it.", "Who brings the lamps?")
        let draft = try walk.words("mobile.room_mark.draft")
        try await walk.enter(one)
        try await walk.openField()
        try await walk.write(ofThread)
        try await walk.leaveThread()
        XCTAssertTrue(walk.typed.isEmpty, "the thread's text is in the room's field")
        let line = try await walk.way(one.id, .replies)
        XCTAssertTrue(line.label.contains(draft), "the line of the thread does not say that a text waits")
        XCTAssertTrue((walk.button("room.threads").value as? String ?? "").contains(draft), "the button does not")
        try await walk.shoot("texts-01-mark", audited: true)
        // In the list the thread stands first with it, whatever the filter.
        try await walk.openThreads()
        try await walk.needWaiting(one, ofThread, "texts-02-list")
        try await walk.leaveThread()
        try await walk.openField()
        try await walk.write(ofRoom)
        try await walk.goBack()
        try await walk.needDraft(in: Self.room.rid, true)
        try await walk.endInBackground(server)
        walk.launch(state: state)
        try await walk.needRoomsTitle()
        try await walk.needLiveRooms()
        try await walk.enter(Self.room)
        XCTAssertTrue(walk.typed == ofRoom, "another text in the room after a new start")
        try await walk.enter(one)
        XCTAssertTrue(walk.typed == ofThread, "another text in the thread after a new start")
        try await walk.expectSent(server, [], [])
    }

    // The bell

    /// Each tap of a finger is one request; the bell shows what the server has, waits while it is asked, and a refusal
    /// is told.
    @MainActor
    func testTheBell() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        let followed = Thread.followed
        try await walk.enter(followed)
        try await walk.needBell(following: true)
        try await walk.shoot("bell-01-followed", audited: true)
        try await walk.touch(walk.bell, "thread.bell")
        try await walk.needBell(following: false)
        try await walk.expectChanges(server, [Asked(.unfollowMessage, followed.id)])
        try await walk.shoot("bell-02-not", audited: true)

        try await walk.mock.answer(server, on: .follow, how: .hold)
        try await walk.touch(walk.bell, "thread.bell")
        let busy = try walk.words("mobile.details.busy")
        try await walk.need("the bell does not wait") {
            (walk.bell.value as? String ?? "").hasSuffix(busy) && !walk.bell.isEnabled
        }
        try await walk.mock.answer(server, on: .follow, how: .ok)
        try await walk.needBell(following: true)
        let two = [Asked(.unfollowMessage, followed.id), Asked(.followMessage, followed.id)]
        try await walk.expectChanges(server, two)
        try await walk.expectNoSentence("a bell that worked")

        try await walk.mock.answer(server, on: .follow, how: .refused)
        let asked = Date()
        try await walk.touch(walk.bell, "thread.bell")
        let failure = try walk.words(
            "mobile.report.failed_why",
            [
                "failed": walk.words("room_panel.thread_follow_failed"),
                "why": walk.words("admin.not_allowed"),
            ])
        try await walk.needSentence(failure, "a bell that was refused", since: asked)
        try await walk.shoot("bell-03-refused", audited: true)
        try await walk.closeMessage()
        try await walk.needBell(following: true)
        let three = two + [Asked(.unfollowMessage, followed.id, done: false)]
        try await walk.expectChanges(server, three)

        // The menu of the first message says the same, in the thread and in the room.
        try await walk.mock.answer(server, on: .follow, how: .ok)
        try await walk.change(followed.line, .unfollow)
        try await walk.needBell(following: false)
        try await walk.leaveThread()
        try await walk.reachWhole(followed.line)
        try await walk.change(followed.line, .follow)
        let five = three + [Asked(.unfollowMessage, followed.id), Asked(.followMessage, followed.id)]
        try await walk.expectChanges(server, five)
        try await walk.enter(followed)
        try await walk.needBell(following: true)
        // Not the symbol alone takes a finger. The bar of iOS 26 gives a button 36 points and draws a circle of 44.
        var (isFollowed, all) = (true, five)
        for edge in [
            CGVector(dx: -17, dy: 0), CGVector(dx: 17, dy: 0), CGVector(dx: 0, dy: -17), CGVector(dx: 0, dy: 17),
        ] {
            let center = try await walk.restingFrame(of: walk.bell, "thread.bell").center
            walk.tapWindow(at: CGPoint(x: center.x + edge.dx, y: center.y + edge.dy))
            isFollowed.toggle()
            all.append(Asked(isFollowed ? .followMessage : .unfollowMessage, followed.id))
            try await walk.needBell(following: isFollowed)
        }
        try await walk.expectChanges(server, all)
    }

    // A thread that is deleted

    /// The page goes and says so; a refused reply and the text in the field stand in the room's field, once.
    @MainActor
    func testDeletedWhileOpen() async throws {
        let state = Walk.freshState()
        let (walk, server) = try await Walk.inThreads(self, state: state)
        try await leaveTexts(walk, server)
        let asked = Date()
        try await walk.mock.delete(server, Thread.alone.id, in: Self.room.rid)
        try await walk.need("the page of the thread stays") {
            walk.element("room.title").exists && !walk.element("thread.bar").exists
        }
        // Something of it was not sent: the sentence says that, with the room's name.
        let sentence = try walk.words("mobile.room.left_not_sent", ["room": Self.room.name])
        try await expectTextsInRoom(walk, sentence, "deleted-open", since: asked)
        // Over a new start as well.
        try await walk.goBack()
        try await walk.needDraft(in: Self.room.rid, true)
        try await walk.endInBackground(server)
        walk.launch(state: state)
        try await walk.needRoomsTitle()
        try await walk.needLiveRooms()
        try await walk.enter(Self.room)
        XCTAssertTrue(walk.typed == Self.both, "after a new start the field does not have both texts, once")
        XCTAssertFalse(walk.element("row.\(Thread.alone.id)").exists, "the deleted message is there")
        try await walk.expectSent(
            server, [Self.refused], [Sent(text: 1, thread: Thread.alone.id, shown: false, stored: false)])
    }

    /// The same when the thread was left before.
    @MainActor
    func testDeletedAfterItWasLeft() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        try await leaveTexts(walk, server)
        try await walk.leaveThread()
        XCTAssertTrue(walk.typed.isEmpty, "the room has the texts before the thread is gone")
        let asked = Date()
        try await walk.mock.delete(server, Thread.alone.id, in: Self.room.rid)
        try await expectTextsInRoom(walk, try walk.words("mobile.thread.closed_gone"), "deleted-left", since: asked)
    }

    private static let refused = "The third step is loose."
    private static let rest = "Mind your head."
    private static let both = "\(refused)\n\(rest)"

    @MainActor
    private func leaveTexts(_ walk: Walk, _ server: Mock.Server) async throws {
        let alone = Thread.alone
        try await walk.reachWhole(alone.line)
        try await walk.change(alone.line, .thread)
        try await walk.needThread(alone)
        try await walk.needWritable()
        try await walk.setAlso(false)
        try await walk.mock.answer(server, on: .send, how: .refused)
        try await walk.write(Self.refused)
        let id = try await walk.send(Self.refused)
        try await walk.needFailed(id, maybeSent: false)
        try await walk.mock.answer(server, on: .send, how: .ok)
        try await walk.write(Self.rest)
    }

    @MainActor
    private func expectTextsInRoom(
        _ walk: Walk, _ sentence: String, _ name: String, since asked: Date
    ) async throws {
        let said = try await walk.needMessage("no word of the thread's end", since: asked)
        XCTAssertTrue(said == sentence, "\(name): another sentence")
        try await walk.need("the room's field does not have both texts, once") { walk.typed == Self.both }
        try await walk.shoot(name, audited: true)
        try await walk.closeMessage()
    }
}
