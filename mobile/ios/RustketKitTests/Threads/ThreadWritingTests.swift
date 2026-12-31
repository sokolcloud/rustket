import RustketCore
import XCTest

@testable import RustketKit

/// What the person writes in a thread, and what they do with it and its messages.
@MainActor
final class ThreadWritingTests: ThreadTestCase {
    private func rows(_ page: Page, _ rows: [MessageRow], also: Bool?, following: FollowState? = .notFollowing)
        async throws
    {
        try await publish(
            rows, in: page, thread: Records.thread("p", parent: parent, following: following, also: also))
    }

    private func bell(_ page: Page, _ state: FollowState?) async throws {
        try await rows(page, [first, second], also: false, following: state)
    }

    // "Also send to channel"

    func testAThreadSendsWithTheBox() async throws {
        let room = try await enterRoom()
        XCTAssertNil(room.model.alsoToRoom)
        room.model.sendAlsoToRoom(true)
        let thread = try await enterThread(from: room)
        XCTAssertEqual(thread.model.alsoToRoom, false)
        thread.model.sendAlsoToRoom(true)
        XCTAssertEqual(thread.model.alsoToRoom, true)
        tap("Walnuts", thread.composer)
        try await waitUntil("a row") { thread.room.snapshot().onItsWay.count == 1 }
        try await waitUntil("ready") { thread.composer.state == .ready || thread.composer.state == .waiting }
        // The server's word again.
        XCTAssertEqual(thread.model.alsoToRoom, false)
        try thread.room.settle(try XCTUnwrap(thread.room.snapshot().onItsWay.first))
        try await waitUntil("sent") { thread.composer.state == .ready }
        tap("Pecans", thread.composer)
        try await waitUntil("both") { thread.room.count("send") == 2 }
        XCTAssertEqual(thread.room.alsoToRoom, [true, false])
        back()
        tap("Hazelnuts", room.composer)
        try await waitUntil("sent") { room.room.count("send") == 1 }
        XCTAssertEqual(room.room.alsoToRoom, [false])
    }

    /// For the next reply, while the call of the one before has not returned.
    func testAChoiceMadeWhileAReplyIsOnItsWayStays() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        try await rows(thread, [first, second], also: true)
        let other = Records.thread("p", parent: parent, also: true)
        for (number, on) in [true, false].enumerated() {
            thread.model.sendAlsoToRoom(on)
            let gate = Gate()
            thread.room.onSent { await gate.pass() }
            tap("Walnuts", thread.composer)
            try await waitUntil("called") { thread.room.count("send") == number + 1 }
            thread.model.sendAlsoToRoom(!on)
            gate.open()
            try await waitUntil("returned") { thread.composer.state == .waiting }
            XCTAssertEqual(thread.model.alsoToRoom, !on)
            try thread.room.settle(try XCTUnwrap(thread.room.snapshot().onItsWay.first))
            try await waitUntil("sent") { thread.composer.state == .ready }
            try await publish([first, second], in: thread, thread: other)
            XCTAssertEqual(thread.model.alsoToRoom, !on)
        }
        thread.room.onSent {}
        tap("Pecans", thread.composer)
        try await waitUntil("called") { thread.room.count("send") == 3 }
        XCTAssertEqual(thread.room.alsoToRoom, [true, false, true])
        try await waitUntil("returned") { thread.composer.state == .waiting }
        XCTAssertEqual(thread.model.alsoToRoom, true, "the server's word")
    }

    func testTheBoxFollowsTheServerUnlessThePersonHasChosen() async throws {
        let room = try await enterRoom()
        var thread = try await enterThread(from: room)
        back()
        // Another word of the server's for the next page.
        let info = Records.thread("p", parent: parent, also: true)
        a.onOpened { $0.set(Records.timeline(thread: info)) }
        app.openThread(of: "p", in: room.model)
        thread = try await page(Self.thread, [first], thread: info)
        XCTAssertEqual(thread.model.alsoToRoom, true)
        thread.model.sendAlsoToRoom(false)
        type("half a reply", thread.composer)
        back()
        app.openThread(of: "p", in: room.model)
        thread = try await page(Self.thread, [first], thread: info)
        XCTAssertEqual(thread.model.alsoToRoom, false, "it stays with the text")
        // It is not there while the field is another one's, or none is.
        thread.model.edit("r1")
        try await waitUntil("the edit") { thread.model.writing.edit.isOpen }
        XCTAssertNil(thread.model.alsoToRoom)
        thread.model.endEdit()
        try await waitUntil("no edit") { !thread.model.writing.edit.isOpen }
        XCTAssertNotNil(thread.model.alsoToRoom)
        let now = thread.room.snapshot()
        try thread.room.publish(Records.changed(now, header: Records.header(send: .readOnly)))
        try await waitUntil("read only") { thread.model.header?.send == .readOnly }
        XCTAssertNil(thread.model.alsoToRoom)
        thread.model.sendAlsoToRoom(true)
        try thread.room.publish(Records.changed(thread.room.snapshot(), header: now.header))
        try await waitUntil("allowed") { thread.model.header?.send == .allowed }
        XCTAssertEqual(thread.model.alsoToRoom, false)
        // The other thread has its own, and so has another process.
        app.goes(to: FoundElsewhere(message: "x", atMs: 1, thread: "q"), from: Self.thread, of: "a")
        XCTAssertEqual(app.room(Chat(rid: "general", thread: "q"))?.writing.composer.isAlsoToRoom, false)
    }

    /// The text comes back, and with it where it was to go.
    func testAMessageThatComesBackBringsTheBoxBack() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        thread.model.sendAlsoToRoom(true)
        let gate = hold(thread.room, .MessageTooLong(max: 3))
        tap("Walnuts", thread.composer)
        try await waitUntil("called") { thread.room.count("send") == 1 }
        gate.open()
        try await waitUntil("back") { thread.composer.text == "Walnuts" }
        XCTAssertEqual(thread.model.alsoToRoom, true)
        // Its page was left meanwhile.
        let again = hold(thread.room, .MessageTooLong(max: 3))
        thread.composer.send("Walnuts", base: thread.composer.version)
        try await waitUntil("called") { thread.room.count("send") == 2 }
        back()
        again.open()
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: Self.named)])
        let next = try await enterThread(from: room)
        XCTAssertTrue(next.composer.text == "Walnuts")
        XCTAssertEqual(next.model.alsoToRoom, true)
        XCTAssertEqual(thread.room.alsoToRoom, [true, true])
        _ = log.taken()
    }

    /// "Reply in thread" of the menu.
    func testTheFieldIsWantedByWhoeverComesToWrite() async throws {
        let room = try await enterRoom()
        app.openThread(of: "p", in: room.model)
        XCTAssertEqual(app.room(Self.thread)?.writing.wantsField, false)
        // An opening that ends after the next one would be taken for it.
        try await waitUntil("open") { app.room(Self.thread)?.phase == .open }
        back()
        app.openThread(of: "p", in: room.model, toWrite: true)
        let thread = try await page(Self.thread, [first, second])
        XCTAssertTrue(thread.model.writing.wantsField)
        XCTAssertFalse(room.model.writing.wantsField)
        thread.model.writing.fieldHasFocus()
        XCTAssertFalse(thread.model.writing.wantsField)
        back()
        app.openThread(of: "p", in: room.model, toWrite: true)
        let model = try XCTUnwrap(app.room(Self.thread))
        try await waitUntil("open") { model.phase == .open }
        let closed = Records.changed(
            Records.timeline([first], version: 7000), header: Records.header(send: .readOnly))
        try XCTUnwrap(a.opened.last).publish(closed)
        try await waitUntil("nobody writes here") { !model.writing.wantsField }
    }

    /// Who comes back from the home screen has not asked for the keyboard just now.
    func testTheWishForTheFieldEndsInTheBackground() async throws {
        let room = try await enterRoom()
        app.openThread(of: "p", in: room.model, toWrite: true)
        let thread = try await page(Self.thread, [first, second])
        app.scene(.inactive)
        XCTAssertTrue(thread.model.writing.wantsField, "a look at the notifications")
        app.scene(.background)
        XCTAssertFalse(thread.model.writing.wantsField)
        app.scene(.active)
        XCTAssertFalse(thread.model.writing.wantsField)
    }

    // The marks

    func testATextInAThreadMarksItsRoomAndTheThreadsLine() async throws {
        let room = try await enterRoom()
        func mark() -> String? {
            let view = room.model.view
            guard let line = view.lines.first(where: { $0.id == TimelineLines.id(ofMessage: "p") }),
                case .message(let row)? = view.item(line.id)
            else { return nil }
            let face = row.face(
                startsGroup: line.startsGroup, showsAnyway: line.showsAnyway, showsSpoilers: line.opensSpoilers,
                hasThreadText: line.hasThreadText)
            let threads = face.parts.compactMap { if case .thread(let line) = $0 { line.text } else { nil } }
            // By ear too.
            if let words = threads.first { XCTAssertTrue(face.spoken.label.contains(words)) }
            return threads.first
        }
        XCTAssertNil(mark())
        let thread = try await enterThread(from: room)
        type("half a reply", thread.composer)
        XCTAssertTrue(isMarked())
        XCTAssertEqual(mark(), Texts.english.resolve(L10n.mobile_room_mark_draft))
        back()
        XCTAssertNotNil(mark())
        // The room's own text is none of a thread.
        type("half a message", room.composer)
        XCTAssertNotNil(mark())
        leave()
        let again = try await enterRoom()
        let words = again.model.view.lines.first { $0.id == TimelineLines.id(ofMessage: "p") }
        XCTAssertEqual(words?.hasThreadText, true, "a page that opens knows of it")
        let next = try await enterThread(from: again)
        type("", next.composer)
        let line = again.model.view.lines.first { $0.id == TimelineLines.id(ofMessage: "p") }
        XCTAssertEqual(line?.hasThreadText, false)
        XCTAssertTrue(isMarked(), "the room's own")
    }

    // The bell

    func testTheBellShowsWhatTheSnapshotSays() async throws {
        let room = try await enterRoom()
        XCTAssertNil(room.model.bell)
        let thread = try await enterThread(from: room)
        for state in [FollowState.following, .notFollowing, .unknown, nil] {
            try await bell(thread, state)
            XCTAssertEqual(thread.model.bell, ThreadRules.bell(state, isBusy: false))
        }
    }

    func testTheBellCallsOnceAtATimeAndSaysAFailure() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let gate = Gate()
        thread.room.onChange { _ in
            await gate.pass()
            throw FfiError.Refused(refusal: .notAllowed)
        }
        // What it does not offer it does not do.
        thread.model.ring(.unfollow)
        thread.model.ring(.follow)
        XCTAssertEqual(thread.model.bell?.isBusy, true)
        thread.model.ring(.follow)
        // The menu of the first message, here and in the room, means the same thread.
        XCTAssertFalse(thread.model.follow(true, threadOf: "p"))
        XCTAssertFalse(room.model.follow(false, threadOf: "p"))
        try await waitUntil("asked") { thread.room.count("follow p") == 1 }
        XCTAssertEqual(thread.model.bell?.label, L10n.room_panel_thread_not_following, "nothing before it is so")
        gate.open()
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(
            messages().map(Texts.english.resolve),
            [
                Texts.english.resolve(
                    ChangeFailure.text(
                        L10n.room_panel_thread_follow_failed,
                        Sentences.text(FfiError.Refused(refusal: .notAllowed))))
            ])
        XCTAssertEqual(thread.model.bell?.isBusy, false)
        XCTAssertEqual(thread.room.calls.filter { $0.contains("follow") }, ["follow p"])
        XCTAssertFalse(room.room.calls.contains { $0.contains("follow") })
        // Nobody knows whether it was done.
        thread.room.onChange { _ in throw FfiError.Timeout }
        thread.model.ring(.follow)
        try await waitUntil("told") { app.messages.current != nil }
        let unsure = try XCTUnwrap(messages().first.map(Texts.english.resolve))
        XCTAssertTrue(unsure.contains("may have been done"), "the end")
        thread.room.onChange { _ in }
        thread.model.ring(.follow)
        try await waitUntil("done") { thread.model.bell?.isBusy == false && account.changes.count == 0 }
        try await bell(thread, .following)
        XCTAssertEqual(thread.model.bell?.offers, [.unfollow])
        XCTAssertEqual(messages(), [])
        _ = log.taken()
    }

    func testTheMenuFollowsAndUnfollowsTheThreadOfAMessage() async throws {
        let room = try await enterRoom()
        // By the message itself: the first one of its thread may not be loaded.
        XCTAssertTrue(room.model.follow(true, threadOf: "r2"))
        XCTAssertTrue(room.model.state(of: "p").isUnderWay(.follow))
        XCTAssertFalse(room.model.follow(true, threadOf: "p"), "the same thread")
        XCTAssertTrue(room.model.change("q", .follow(false)))
        try await waitUntil("both") { account.changes.count == 0 }
        XCTAssertEqual(room.room.calls.filter { $0.contains("follow") }.sorted(), ["follow r2", "unfollow q"])
        XCTAssertFalse(room.model.follow(true, threadOf: "gone", atMs: 25))
        XCTAssertEqual(messages().count, 1)
    }

    func testTheMenuOfAThreadHasNoReplyInThread() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        for page in [thread, room] {
            page.room.onActions { _ in [.replyInThread, .quote, .follow] }
            let menu = page.model.openMenu("p")
            try await waitUntil("the menu") { menu.menu.groups.joined().contains(.follow) }
            let isRoom = page.model === room.model
            XCTAssertEqual(menu.menu.groups.joined().contains(.replyThread), isRoom)
        }
    }

    /// It is the same message on both pages.
    func testADeletionInAThreadEndsTheEditInTheRoom() async throws {
        let own = Records.message("r2", at: 30, body: RowRecords.plain("old"), mine: true, tmid: "p", inThread: "x")
        let room = try await enterRoom()
        try await publish([parent, own, question], in: room)
        room.model.edit("r2")
        try await waitUntil("the edit") { room.model.writing.edit.message == "r2" }
        let thread = try await enterThread(from: room, "p", [first, own])
        XCTAssertTrue(thread.model.change("r2", .delete))
        try await waitUntil("deleted") { account.changes.count == 0 }
        try await waitUntil("no edit") { !room.model.writing.edit.isOpen }
        XCTAssertEqual(thread.room.count("delete r2"), 1)
        XCTAssertTrue(room.composer.text.isEmpty)
    }

    /// The first message stands above the page, whatever older replies are not loaded.
    func testTheFirstMessageIsLoadedForAQuote() async throws {
        let room = try await enterRoom()
        app.openThread(of: "p", in: room.model)
        let reply = Records.message("r9", at: 900, tmid: "p")
        let thread = try await page(Self.thread, [reply])
        try await publish([reply], in: thread, more: true)
        thread.model.quote("p")
        XCTAssertEqual(thread.composer.quotes.map(\.id), ["p"])
        tap("Walnuts", thread.composer)
        try await waitUntil("sent") { thread.room.count("send") == 1 }
        XCTAssertEqual(thread.room.quotes, [["p"]])
        XCTAssertEqual(thread.room.count("older"), 0)
    }

    func testNothingOfAThreadIsPrinted() async throws {
        let room = try await enterRoom()
        let id = "p-7Hq"
        try await publish([Records.message(id, at: 10, thread: Records.summary(2))], in: room)
        app.openThread(of: id, in: room.model)
        let chat = Chat(rid: "general", thread: id)
        let info = Records.thread(id, parent: Records.message(id), title: "title-7Hq", following: .unknown)
        let thread = try await page(chat, [Records.message("r-7Hq", at: 20, tmid: id)], thread: info)
        let values: [Any] = [
            thread.model, thread.model.thread as Any, thread.model.bell as Any, thread.model.view,
            thread.model.reading, thread.model.writing, app.places, app.openRooms, account,
            ThreadRules.opening(Records.message(id)), FoundElsewhere(message: id, atMs: 1, thread: id),
            ThreadParent.failed(L10n.mobile_text(text: id)), RoomRequest(server: "a", room: "general", thread: id),
        ]
        for (number, value) in values.enumerated() {
            var text = "\(value)" + String(reflecting: value)
            dump(value, to: &text)
            XCTAssertFalse(text.contains("7Hq"), "value \(number)")
        }
        for line in log.lines { XCTAssertFalse(line.contains("7Hq")) }
    }

    // A reply that the room shows too

    /// As the core has it: with its thread, in the room and there.
    private func own(_ delivery: Delivery, _ revision: UInt64 = 1) -> MessageRow {
        Records.message(
            "own", at: 60, revision: revision, body: RowRecords.plain("words"), mine: true, delivery: delivery,
            tmid: "p")
    }

    private func fails(_ pages: Page...) throws {
        for page in pages {
            let now = page.room.snapshot()
            let rows = now.rows.map { $0.id == "own" ? own(Self.failure, 2) : $0 }
            try page.room.publish(Records.changed(now, rows: rows))
        }
    }

    private func enterBoth() async throws -> (room: Page, thread: Page) {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room, "p", [first, own(.sending)])
        try await publish([parent, second, own(.sending)], in: room)
        return (room, thread)
    }

    func testAReplyToTheRoomTooThatFailsOnceBothAreLeftIsToldOnce() async throws {
        let (room, thread) = try await enterBoth()
        back()
        leave()
        XCTAssertEqual(thread.detached, 0)
        try fails(room, thread)
        try await waitUntil("told") { app.messages.current != nil }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: Self.named)])
        XCTAssertEqual([room.detached, thread.detached], [1, 1])
    }

    func testAReplyToTheRoomTooThatFailsUnderAnotherRoomIsToldOnce() async throws {
        let (room, thread) = try await enterBoth()
        app.navigator.path = HomePath(server: "a", places: app.places + [.room(rid: "random")])
        try await waitUntil("open") { app.room("random")?.phase == .open }
        try fails(room, thread)
        try await waitUntil("told") { app.messages.current != nil }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: Self.named)])
    }

    /// The row says it, on whichever page the person is.
    func testAReplyToTheRoomTooThatFailsBeforeTheEyesIsNotToldBesides() async throws {
        let (room, thread) = try await enterBoth()
        try fails(thread, room)
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
        leave()
        _ = messages()
        // Back in the room, whose row it is as well.
        let (next, left) = try await enterBoth()
        back()
        try await waitUntil("shown") { next.room.isShown }
        try fails(next, left)
        try await waitUntil("let go of") { left.detached == 1 }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
        leave()
        // In the background nobody sees the row.
        let (last, gone) = try await enterBoth()
        back()
        app.scene(.inactive)
        try fails(last, gone)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: Self.named)])
        app.scene(.active)
    }

    /// "own" failed and is tried again on the room's page; the core has taken it.
    private func triedInTheRoom(_ room: Page, _ row: MessageRow) async throws {
        try await publish([parent, second, row], in: room)
        room.model.writing.retry("own")
        try await waitUntil("on its way") { room.room.snapshot().onItsWay == ["own"] }
        // As a rule the call has returned by then; it is told once in either order.
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
    }

    private func toAnotherRoom() async throws {
        app.navigator.path = HomePath(server: "a", places: app.places + [.room(rid: "random")])
        try await waitUntil("open") { app.room("random")?.phase == .open }
    }

    private func fails(once pages: Page..., line: UInt = #line) async throws {
        for page in pages { try fails(page) }
        try await waitUntil("told, line \(line)") { app.messages.current != nil }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: Self.named)], line: line)
    }

    /// The thread has no page and no handle that would tell of it.
    func testAReplyThatIsTriedAgainInTheRoomIsToldOfByTheRoom() async throws {
        let room = try await enterRoom()
        try await triedInTheRoom(room, own(Self.failure))
        leave()
        XCTAssertEqual(room.detached, 0)
        try await fails(once: room)
        XCTAssertEqual(room.detached, 1)
        let next = try await enterRoom()
        try await triedInTheRoom(next, own(Self.failure))
        try await toAnotherRoom()
        try await fails(once: next)
    }

    /// One of the room itself is the room's in any case.
    func testAMessageThatIsTriedAgainInTheRoomIsToldOfByTheRoom() async throws {
        let room = try await enterRoom()
        try await triedInTheRoom(room, Records.message("own", at: 50, mine: true, delivery: Self.failure))
        leave()
        try await fails(once: room)
    }

    /// The thread was opened since: over the room its page shows the row, and under another one the room alone tells.
    func testAReplyThatIsTriedAgainInTheRoomIsToldOnceBesideItsThread() async throws {
        let room = try await enterRoom()
        try await triedInTheRoom(room, own(Self.failure))
        let thread = try await enterThread(from: room, "p", [first, own(.sending)])
        try await toAnotherRoom()
        try await fails(once: room, thread)
        leave()
        let next = try await enterRoom()
        try await triedInTheRoom(next, own(Self.failure))
        let above = try await enterThread(from: next, "p", [first, own(.sending)])
        try fails(next)
        try fails(above)
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
        // Tried again there it is the thread's once more.
        above.model.writing.retry("own")
        try await waitUntil("on its way") { above.room.snapshot().onItsWay == ["own"] }
        try await publish([parent, second, own(.sending, 3)], in: next)
        back()
        leave()
        try await fails(once: above)
        try fails(next)
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
        XCTAssertEqual([next.detached, above.detached], [1, 1])
    }

    /// A text that came back to one thread is told of, whatever becomes of another thread of the room.
    func testAThreadThatEndsDoesNotSilenceAnother() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let gate = hold(thread.room, .MessageTooLong(max: 3))
        try await publish([first, waiting("later")], in: thread)
        tap("Pecans", thread.composer)
        try await waitUntil("called") { thread.room.count("send") == 1 }
        back()
        // This one knows by its call that it has ended; the core's word of it does not come.
        let other = try await enterThread(from: room, "q", [])
        let end = hold(other.room, .UnknownRoom)
        tap("Walnuts", other.composer)
        try await waitUntil("called") { other.room.count("send") == 1 }
        back()
        end.open()
        try await waitUntil("back") { other.composer.text == "Walnuts" }
        gate.open()
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: Self.named)])
        _ = log.taken()
    }

    private func waiting(_ id: String) -> MessageRow {
        Records.message(
            id, body: RowRecords.plain("words"), mine: true, delivery: .waiting(reason: .connection), tmid: "p")
    }

    // An edit

    /// As in a room: the text stays, and the next save takes the place of the same one.
    func testAnEditInAThreadWhileTheCoreIsCatchingUpKeepsItsTextAndBase() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        thread.model.edit("r1")
        let edit = thread.model.writing.edit
        try await waitUntil("the edit") { edit.isOpen }
        edit.typed("new", base: edit.version, withWord: nil)
        thread.room.edits.fail(FfiError.Refused(refusal: .catchingUp))
        for number in 1...2 {
            edit.save()
            try await waitUntil("refused") { edit.failures == number && !thread.model.isSavingEdit }
            XCTAssertEqual(edit.error, L10n.mobile_composer_edit_catching_up)
            XCTAssertTrue(edit.text == "new" && edit.kept.first?.base == "old")
            XCTAssertTrue(thread.room.edits.saves.last?.base == "old")
        }
        XCTAssertFalse(room.model.writing.edit.isOpen)
        _ = log.taken()
    }

    /// The first message of a thread is on both pages: the one's save holds up the other's.
    func testAnEditOfTheFirstMessageOnBothPages() async throws {
        let mine = Records.message(
            "p", at: 10, body: RowRecords.plain("the plan"), mine: true, thread: Records.summary(2))
        let room = try await enterRoom()
        try await publish([mine, second, question], in: room)
        room.model.edit("p")
        try await waitUntil("the edit") { room.model.writing.edit.isOpen }
        let there = room.model.writing.edit
        there.typed("of the room", base: there.version, withWord: nil)
        let thread = try await enterThread(from: room)
        try await publish([first], in: thread, thread: Records.thread("p", parent: mine))
        thread.model.edit("p")
        let edit = thread.model.writing.edit
        try await waitUntil("the edit") { edit.isOpen }
        edit.typed("of the thread", base: edit.version, withWord: nil)
        let gate = thread.room.edits.hold()
        edit.save()
        try await waitUntil("asked") { thread.room.count("edit p") == 1 }
        XCTAssertTrue(room.model.isSavingEdit && thread.model.isSavingEdit)
        gate.open()
        try await waitUntil("saved") { !edit.isOpen }
        XCTAssertFalse(room.model.isSavingEdit)
        XCTAssertTrue(there.isOpen && there.text == "of the room")
        XCTAssertNil(room.model.untoldOfEdit())
        // It takes the place of a text that is not there any more: the core says so, on the page where it was asked.
        room.room.edits.fail(FfiError.Refused(refusal: .changedMeanwhile))
        back()
        there.save()
        try await waitUntil("refused") { there.error != nil }
        XCTAssertEqual(room.model.untoldOfEdit(), there.error)
        XCTAssertNil(room.model.untoldOfEdit())
        XCTAssertNil(thread.model.untoldOfEdit())
        _ = messages()
        _ = log.taken()
    }
}
