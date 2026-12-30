import RustketCore
import XCTest

@testable import RustketKit

/// The pages of threads over the core and the mock server's scene `threads`. A failure names no message.
@MainActor
final class ThreadSceneFlowTests: WritingFlowTestCase {
    private static let rid = "demo-threads"
    private static let near = Chat(rid: rid)

    private var app: AppModel { phone.app }

    private static func thread(_ word: String) -> Chat { Chat(rid: rid, thread: "\(rid)-\(word)") }

    private func isAt(_ chats: Chat...) -> Bool { app.places == chats.map(HomePlace.chat) }

    /// A page with the list that plays the screen.
    private struct Page {
        let model: RoomModel
        let list: ScreenList
    }

    private func enterScene() async throws {
        try await enter("threads")
        try await live()
    }

    /// The page once its first messages are there.
    private func page(_ chat: Chat, line: UInt = #line) async throws -> Page {
        try await waitUntil("the page, line \(line)", timeout: 30) { app.places.last == .chat(chat) }
        let model = try XCTUnwrap(app.room(chat), line: line)
        model.draw(in: Records.setting())
        try await waitUntil("its messages, line \(line)", timeout: 30) {
            model.content == .lines && !model.savedRows && model.newest?.firstPageLoaded == true
                && (chat.thread == nil || model.newest?.thread?.parent != nil)
        }
        // The list begins at the end of what is drawn, which can be older than that.
        try await waitUntil("its newest one, line \(line)", timeout: 30) {
            guard let newest = model.newest?.rows.last else { return true }
            return model.view.lines.last?.id == TimelineLines.id(ofMessage: newest.id)
        }
        let list = ScreenList(model)
        list.lay()
        return Page(model: model, list: list)
    }

    private func enterRoom() async throws -> Page {
        app.open(.chat(Self.near))
        let page = try await page(Self.near)
        try await page.list.stand()
        return page
    }

    private func open(_ message: String, in under: Page, toWrite: Bool = false) {
        app.openThread(of: "\(Self.rid)-\(message)", in: under.model, toWrite: toWrite)
    }

    /// The list has gone to this message of the page.
    private func arrives(_ page: Page, at message: String, line: UInt = #line) async throws {
        try await waitUntil("the way, line \(line)", timeout: 60) {
            page.list.lay()
            return page.model.reading.target != nil
        }
        try await page.list.go()
        XCTAssertTrue(page.model.reading.lit == TimelineLines.id(ofMessage: "\(Self.rid)-\(message)"), line: line)
    }

    /// The server has heard of the reading of these, and of no other thread.
    private func wasRead(_ words: Set<String>, on page: Page, line: UInt = #line) async throws {
        let wanted = Set(words.map { "\(Self.rid)-\($0)" })
        let end = Date().addingTimeInterval(30)
        while try await !wanted.isSubset(of: Set(mock.reads().compactMap(\.tmid))) {
            guard Date() < end else { throw TimedOut(what: "the reading of a thread, line \(line)") }
            page.list.lay()
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        let reads = try await mock.reads()
        XCTAssertTrue(Set(reads.compactMap(\.tmid)) == wanted, line: line)
        XCTAssertFalse(reads.contains(where: \.readThreads), line: line)
    }

    private func send(_ text: String, in page: Page) {
        page.model.writing.composer.typed(text, base: page.model.writing.composer.version)
        page.model.writing.composer.send(text, base: page.model.writing.composer.version)
    }

    private func sent(_ text: String, line: UInt = #line) async throws -> MockServer.Outgoing {
        try await arrived(text, line: line)
        let all = try await mock.sent()
        return try XCTUnwrap(all.first { $0.text == text && $0.stored }, line: line)
    }

    // The ways in

    func testByTheLineAndByAReplyThatTheRoomShows() async throws {
        try await enterScene()
        let room = try await enterRoom()
        open("own", in: room)
        let own = try await page(Self.thread("own"))
        XCTAssertTrue(isAt(Self.near, Self.thread("own")))
        XCTAssertTrue(messages(own.model) == ["demo-threads-own", "demo-threads-own-r1"])
        try await own.list.stand()
        // It was unread, and is read by its rows alone.
        try await wasRead(["own"], on: own)
        app.setPath([.chat(Self.near)], for: account.id)
        try await waitUntil("let go of", timeout: 30) { phone.core.count("detach") == 1 }
        open("shown-r2", in: room)
        let shown = try await page(Self.thread("shown"))
        try await arrives(shown, at: "shown-r2")
        XCTAssertNil(app.messages.current)
        // The room under it is read as ever, once somebody sees it.
        app.setPath([], for: account.id)
        XCTAssertEqual(phone.core.count("open"), 3)
        try await waitUntil("each let go of once", timeout: 30) { phone.core.count("detach") == 3 }
    }

    func testBothPagesAreReadEachByItself() async throws {
        try await enterScene()
        let room = try await enterRoom()
        // While a thread is unread the core cannot tell a plain message of the room by the server's mark.
        open("own", in: room)
        let own = try await page(Self.thread("own"))
        try await own.list.stand()
        try await wasRead(["own"], on: own)
        app.setPath([.chat(Self.near)], for: account.id)
        open("mention", in: room)
        let thread = try await page(Self.thread("mention"))
        try await thread.list.stand()
        try await wasRead(["own", "mention"], on: thread)
        let reply = try await mock.reply(to: "demo-threads-mention", in: Self.rid, from: "leo", "With you in a minute")
        try await waitUntil("the reply", timeout: 30) {
            thread.list.toEnd()
            thread.list.lay()
            return thread.list.shown.contains(reply)
        }
        try await waitUntilRead(on: thread) { $0.tmid == "demo-threads-mention" && $0.newest == reply }
        // A message in the room under it is not seen. After the reply: the server takes the room's mark away with the
        // reading of its last unread thread.
        let under = try await mock.message(in: Self.rid, from: "leo", "And gone again")
        try await waitUntil("it has come", timeout: 30) { messages(room.model).contains(under) }
        try await quietWindow(0.5)
        let isUnderRead = try await mock.reads().contains { $0.tmid == nil && $0.newest == under }
        XCTAssertFalse(isUnderRead)
        app.setPath([.chat(Self.near)], for: account.id)
        try await waitUntil("the room again", timeout: 30) {
            room.list.toEnd()
            room.list.lay()
            return room.list.shown.contains(under)
        }
        try await waitUntilRead(on: room) { $0.tmid == nil && $0.newest == under }
    }

    private func waitUntilRead(on page: Page, line: UInt = #line, _ holds: (MockServer.Read) -> Bool) async throws {
        let end = Date().addingTimeInterval(30)
        while try await !mock.reads().contains(where: holds) {
            guard Date() < end else { throw TimedOut(what: "a reading, line \(line)") }
            page.list.lay()
            try await Task.sleep(nanoseconds: 20_000_000)
        }
    }

    /// A link in a message to an old reply: the thread is paged to it, and nothing is reported before.
    func testALinkToAnOldReplyAndBackToTheRoomByAnother() async throws {
        try await enterScene()
        let room = try await enterRoom()
        let isOut = await app.follow(
            link: mock.url + "/channel/roadmap?msg=demo-threads-long-r010", in: room.model)
        XCTAssertFalse(isOut)
        let thread = try await page(Self.thread("long"))
        try await arrives(thread, at: "long-r010")
        XCTAssertTrue(thread.list.shown.contains("demo-threads-long-r010"))
        // The newest replies stood on screen while it was looked for.
        XCTAssertEqual(phone.core.count("shown demo-threads-long-r120"), 0)
        // Inside it to a message of the room: the page that lies under it.
        _ = await app.follow(link: mock.url + "/channel/roadmap?msg=demo-threads-last", in: thread.model)
        try await waitUntil("the room", timeout: 30) { isAt(Self.near) }
        XCTAssertTrue(app.room(Self.near) === room.model)
        try await arrives(room, at: "last")
        XCTAssertNil(app.messages.current)
    }

    /// With the app not running: the room opens, and over it the thread at the reply.
    func testALinkFromOutsideToAReplyStartsTheApp() async throws {
        try await enterScene()
        try await stopSaved()
        try await phone.start()
        account = try XCTUnwrap(app.accounts.first)
        app.handleLink(
            "rocketchat://room?host=\(mock.url)&rid=\(Self.rid)&path=channel%2Froadmap%3Fmsg%3Ddemo-threads-far-r1")
        let thread = try await page(Self.thread("far"))
        XCTAssertTrue(isAt(Self.near, Self.thread("far")))
        try await arrives(thread, at: "far-r1")
        XCTAssertNil(app.messages.current)
    }

    func testATapOnANotificationOfAReply() async throws {
        let push = FakePush(.granted, answer: .token(FakePush.bytes()))
        phone.push = push
        phone.passingLog.formUnion(["push token given", "push token cleared"])
        try await enterScene()
        let payload = try await mock.push(
            .thread, in: Self.rid, thread: "demo-threads-one", from: "sam", "Dry as a bone")
        try await stopSaved()
        // Another process, and nobody is there yet to open it.
        let next = FakePush(.granted, answer: .token(FakePush.bytes()))
        phone.push = next
        next.tap(DeliveredPush(id: "1", date: .now, userInfo: payload))
        try await phone.start()
        account = try XCTUnwrap(app.accounts.first)
        _ = try await page(Self.thread("one"))
        XCTAssertTrue(isAt(Self.near, Self.thread("one")))
        XCTAssertNil(app.messages.current)
    }

    // Writing

    func testAnAnswerAndOneThatTheRoomIsToShowToo() async throws {
        try await enterScene()
        let room = try await enterRoom()
        open("one", in: room, toWrite: true)
        let thread = try await page(Self.thread("one"))
        XCTAssertTrue(thread.model.writing.wantsField)
        XCTAssertEqual(thread.model.alsoToRoom, false)
        send("Nearly dry", in: thread)
        let first = try await sent("Nearly dry")
        XCTAssertEqual(first.tmid, "demo-threads-one")
        XCTAssertEqual(first.tshow, false)
        try await waitUntil("the button", timeout: 30) { thread.model.writing.composer.state == .ready }
        thread.model.sendAlsoToRoom(true)
        send("Dry by noon", in: thread)
        let second = try await sent("Dry by noon")
        XCTAssertEqual([second.tmid, "\(second.tshow == true)"], ["demo-threads-one", "true"])
        try await waitUntil("both in the thread", timeout: 30) {
            let ids = Set(messages(thread.model))
            return ids.isSuperset(of: [first.id, second.id])
        }
        app.setPath([.chat(Self.near)], for: account.id)
        try await waitUntil("one in the room", timeout: 30) { messages(room.model).contains(second.id) }
        XCTAssertFalse(messages(room.model).contains(first.id))
    }

    func testAReplyThatFailsAfterItsThreadWasLeft() async throws {
        try await enterScene()
        let room = try await enterRoom()
        open("one", in: room)
        let thread = try await page(Self.thread("one"))
        try await mock.answer(.send, .refused)
        send("Never told", in: thread)
        app.setPath([.chat(Self.near)], for: account.id)
        try await said(L10n.mobile_room_left_not_sent(room: "roadmap"))
        XCTAssertTrue(isAt(Self.near))
        try await mock.answer(.send, .ok)
        // The line of the thread says it by the core's mark, and the thread has the row.
        try await waitUntil("the core's mark", timeout: 30) {
            room.model.newest?.row("demo-threads-one")?.threadUnsent == .failed
        }
        try await waitUntil("the line", timeout: 30) { threadMark("one", in: room) == L10n.mobile_room_mark_not_sent }
        open("one", in: room)
        let again = try await page(Self.thread("one"))
        XCTAssertEqual(again.model.newest?.rows.filter(\.isUnsent).count, 1)
        let failed = try XCTUnwrap(again.model.newest?.rows.first(where: \.isUnsent))
        again.model.writing.discard(failed.id)
        try await waitUntil("discarded", timeout: 30) { account.lostTexts().isEmpty }
    }

    /// The mark of the thread's line on the room's page.
    private func threadMark(_ word: String, in room: Page) -> LocalizedText? {
        let view = room.model.view
        guard let line = view.lines.first(where: { $0.id == TimelineLines.id(ofMessage: "\(Self.rid)-\(word)") }),
            case .message(let row)? = view.item(line.id)
        else { return nil }
        let face = row.face(startsGroup: line.startsGroup, hasThreadText: line.hasThreadText)
        let mark = face.parts.lazy.compactMap { if case .thread(let line) = $0 { line.text } else { nil } }.first
        return [L10n.mobile_room_mark_not_sent, L10n.mobile_room_mark_draft, L10n.mobile_uploads_waiting].first {
            Texts.english.resolve($0) == mark
        }
    }

    private func failsForBoth(in thread: Page) async throws {
        try await mock.answer(.send, .refused)
        thread.model.sendAlsoToRoom(true)
        send("Nobody hears", in: thread)
        try await waitUntil("failed", timeout: 30) { thread.model.newest?.rows.contains(where: \.isFailed) == true }
        try await mock.answer(.send, .ok)
    }

    /// The row says it on the thread's page. Thrown away in the room, whose row it is as well, it does not come back.
    func testAReplyToTheRoomTooThatFailsAndIsThrownAwayThere() async throws {
        try await enterScene()
        let room = try await enterRoom()
        open("one", in: room)
        let thread = try await page(Self.thread("one"))
        try await thread.list.stand()
        try await failsForBoth(in: thread)
        try await waitUntil("in the room", timeout: 30) { room.model.newest?.rows.contains(where: \.isFailed) == true }
        try await quietWindow(0.3)
        XCTAssertNil(app.messages.current)
        app.setPath([.chat(Self.near)], for: account.id)
        let failed = try XCTUnwrap(room.model.newest?.rows.first(where: \.isUnsent))
        room.model.writing.discard(failed.id)
        try await waitUntil("not there", timeout: 30) { room.model.newest?.rows.contains(where: \.isUnsent) == false }
        try await waitUntil("nothing left", timeout: 30) { account.lostTexts().isEmpty }
        open("one", in: room)
        let again = try await page(Self.thread("one"))
        XCTAssertTrue(again.model.writing.composer.text.isEmpty)
        XCTAssertFalse(again.model.newest?.rows.contains(where: \.isUnsent) == true)
        XCTAssertNil(app.messages.current)
    }

    func testALinkInAThreadToItsOwnReplyOpensNothingAnew() async throws {
        try await enterScene()
        let room = try await enterRoom()
        open("long", in: room)
        let thread = try await page(Self.thread("long"))
        try await thread.list.stand()
        let opens = phone.core.count("open")
        _ = await app.follow(link: mock.url + "/channel/roadmap?msg=demo-threads-long-r119", in: thread.model)
        XCTAssertTrue(isAt(Self.near, Self.thread("long")))
        try await arrives(thread, at: "long-r119")
        XCTAssertTrue(app.room(Self.thread("long")) === thread.model)
        XCTAssertEqual(phone.core.count("open"), opens)
        XCTAssertNil(app.messages.current)
    }

    /// One in the room and one in a thread of it, with the process between.
    func testTwoTextsOfOneRoomOutliveTheProcess() async throws {
        try await enterScene()
        let room = try await enterRoom()
        room.model.writing.composer.typed("For the room", base: room.model.writing.composer.version)
        open("one", in: room)
        let thread = try await page(Self.thread("one"))
        thread.model.writing.composer.typed("For the thread", base: thread.model.writing.composer.version)
        await account.saveTexts().value
        try await stopSaved()
        try await phone.start()
        account = try XCTUnwrap(app.accounts.first)
        try await waitUntil("marked", timeout: 30) { account.marked == [Self.rid] }
        let again = try await enterRoom()
        XCTAssertTrue(again.model.writing.composer.text == "For the room")
        let line = again.model.view.lines.first { $0.id == TimelineLines.id(ofMessage: "demo-threads-one") }
        XCTAssertEqual(line?.hasThreadText, true)
        open("one", in: again)
        let next = try await page(Self.thread("one"))
        XCTAssertTrue(next.model.writing.composer.text == "For the thread")
        for page in [again, next] {
            page.model.writing.composer.typed("", base: page.model.writing.composer.version)
        }
        try await waitUntil("no mark", timeout: 30) { account.marked.isEmpty }
    }

    // The bell and the end

    func testTheBellAtTheServer() async throws {
        try await enterScene()
        let room = try await enterRoom()
        open("one", in: room)
        let thread = try await page(Self.thread("one"))
        try await waitUntil("the bell", timeout: 30) { thread.model.bell?.offers == [.follow] }
        thread.model.ring(.follow)
        XCTAssertEqual(thread.model.bell?.isBusy, true)
        try await waitUntil("followed", timeout: 30) { thread.model.bell?.offers == [.unfollow] }
        let changes = try await mock.changes()
        XCTAssertEqual(changes.map(\.what), ["followMessage"])
        XCTAssertNil(app.messages.current)
    }

    /// What was typed there stands in the room, and the core has nothing of it any more.
    func testTheTextsOfAThreadThatIsDeletedGoToTheRoom() async throws {
        try await enterScene()
        let room = try await enterRoom()
        open("alone", in: room)
        let thread = try await page(Self.thread("alone"))
        try await mock.answer(.send, .refused)
        send("Never told", in: thread)
        try await waitUntil("failed", timeout: 30) { thread.model.newest?.rows.contains(where: \.isFailed) == true }
        try await waitUntil("the button", timeout: 30) { thread.model.writing.composer.state == .ready }
        try await mock.answer(.send, .ok)
        let composer = thread.model.writing.composer
        composer.typed("And the rest", base: composer.version)
        try await mock.delete("demo-threads-alone", in: Self.rid)
        try await waitUntil("closed", timeout: 30) { isAt(Self.near) }
        try await said(L10n.mobile_room_left_not_sent(room: "roadmap"))
        try await isOnlyInTheRoom("Never told\nAnd the rest", room)
        try await startsAgain()
        let again = try await enterRoom()
        try await isOnlyInTheRoom("Never told\nAnd the rest", again)
        try await quietWindow(0.3)
        try await isOnlyInTheRoom("Never told\nAnd the rest", again)
        XCTAssertNil(app.messages.current)
        again.model.writing.composer.typed("", base: again.model.writing.composer.version)
        try await waitUntil("nothing left", timeout: 30) { account.lostTexts().isEmpty }
    }

    /// Another process over the same folder.
    private func startsAgain() async throws {
        await account.saveTexts().value
        try await stopSaved()
        try await phone.start()
        account = try XCTUnwrap(app.accounts.first)
        try await waitUntil("marked", timeout: 30) { account.marked == [Self.rid] }
    }

    /// The room's field has it, and neither the core nor the app's file has anything else.
    private func isOnlyInTheRoom(_ text: String, _ room: Page, line: UInt = #line) async throws {
        try await waitUntil("the field, line \(line)", timeout: 30) { room.model.writing.composer.text == text }
        try await waitUntil("the core has forgotten it, line \(line)", timeout: 30) {
            account.lostTexts() == [.drafts]
        }
        try await waitUntil("no mark of it, line \(line)", timeout: 30) {
            account.rooms.shown.row(Self.rid)?.unsent == nil
        }
        await account.saveTexts().value
        let read = try await phone.texts.read(account.id)
        let kept = try XCTUnwrap(read, line: line)
        XCTAssertEqual(kept.messages.count, 0, line: line)
        XCTAssertTrue(Array(kept.drafts.keys) == [Self.near] && kept.drafts[Self.near]?.text == text, line: line)
    }

    /// Nobody was in the room as it went, and the process ended before somebody was: the next one finds it out.
    func testAThreadThatIsDeletedBeforeANewStart() async throws {
        _ = try await leavesTexts()
        app.setPath([], for: account.id)
        try await mock.delete("demo-threads-alone", in: Self.rid)
        try await startsAgain()
        let room = try await enterRoom()
        try await said(L10n.mobile_thread_closed_gone)
        try await isOnlyInTheRoom("Never told\nAnd the rest", room)
        room.model.writing.composer.typed("", base: room.model.writing.composer.version)
        try await waitUntil("nothing left", timeout: 30) { account.lostTexts().isEmpty }
    }

    /// The core was still trying as its thread went, and the server refuses it afterwards.
    func testAReplyThatFailsAfterItsThreadWasDeleted() async throws {
        try await enterScene()
        let room = try await enterRoom()
        open("alone", in: room)
        let thread = try await page(Self.thread("alone"))
        try await mock.answer(.send, .error)
        send("Never told", in: thread)
        try await waitUntil("waits", timeout: 30) { thread.model.newest?.rows.contains(where: \.isWaiting) == true }
        let composer = thread.model.writing.composer
        try await waitUntil("the button", timeout: 30) { composer.state == .ready }
        composer.typed("And the rest", base: composer.version)
        try await mock.delete("demo-threads-alone", in: Self.rid)
        try await waitUntil("closed", timeout: 30) { isAt(Self.near) }
        try await waitUntil("the draft", timeout: 30) { room.model.writing.composer.text == "And the rest" }
        try await mock.answer(.send, .refused)
        try await waitUntil("the reply", timeout: 60) {
            room.model.writing.composer.text == "Never told\nAnd the rest"
        }
        try await mock.answer(.send, .ok)
        try await isOnlyInTheRoom("Never told\nAnd the rest", room)
        app.messages.close(app.messages.current?.id ?? -1)
        room.model.writing.composer.typed("", base: room.model.writing.composer.version)
        try await waitUntil("nothing left", timeout: 30) { account.lostTexts().isEmpty }
    }

    /// A failed reply and a draft wait in the thread that is about to be deleted, and its page was left.
    private func leavesTexts() async throws -> Page {
        try await enterScene()
        let room = try await enterRoom()
        open("alone", in: room)
        let thread = try await page(Self.thread("alone"))
        try await mock.answer(.send, .refused)
        send("Never told", in: thread)
        try await waitUntil("failed", timeout: 30) { thread.model.newest?.rows.contains(where: \.isFailed) == true }
        try await waitUntil("the button", timeout: 30) { thread.model.writing.composer.state == .ready }
        try await mock.answer(.send, .ok)
        thread.model.writing.composer.typed("And the rest", base: thread.model.writing.composer.version)
        app.setPath([.chat(Self.near)], for: account.id)
        XCTAssertNil(app.messages.current)
        return room
    }

    private func hasTheTexts(_ room: Page) async throws {
        try await said(L10n.mobile_thread_closed_gone)
        try await isOnlyInTheRoom("Never told\nAnd the rest", room)
        try await quietWindow(0.3)
        XCTAssertNil(app.messages.current)
        XCTAssertTrue(isAt(Self.near))
        room.model.writing.composer.typed("", base: room.model.writing.composer.version)
        try await waitUntil("nothing left", timeout: 30) { account.lostTexts().isEmpty }
    }

    /// Nobody has a handle of the thread as it goes: the room finds it out.
    func testAThreadThatIsDeletedWhileOnlyItsRoomIsOpen() async throws {
        let room = try await leavesTexts()
        try await mock.delete("demo-threads-alone", in: Self.rid)
        try await hasTheTexts(room)
    }

    func testAThreadThatIsDeletedWhileItsRoomIsNotOpen() async throws {
        _ = try await leavesTexts()
        app.setPath([], for: account.id)
        try await mock.delete("demo-threads-alone", in: Self.rid)
        app.open(.chat(Self.near))
        try await hasTheTexts(try await page(Self.near))
    }

    /// The room has the row too, and the thread neither a page nor a handle.
    func testAReplyToTheRoomTooThatIsTriedAgainThereIsToldOfByTheRoom() async throws {
        try await enterScene()
        let room = try await enterRoom()
        open("one", in: room)
        try await failsForBoth(in: try await page(Self.thread("one")))
        try await waitUntil("in the room", timeout: 30) { room.model.newest?.rows.contains(where: \.isFailed) == true }
        app.setPath([.chat(Self.near)], for: account.id)
        let failed = try XCTUnwrap(room.model.newest?.rows.first(where: \.isUnsent))
        // Whether it has arrived is asked, and the answer waits.
        let before = try await mock.count("GET", "/api/v1/chat.getMessage")
        try await mock.answer(.message, .hold)
        try await mock.answer(.send, .cut)
        room.model.writing.retry(failed.id)
        try await mock.heard(before + 1, "GET", "/api/v1/chat.getMessage")
        try await waitUntil("on its way", timeout: 30) {
            room.model.newest?.row(failed.id)?.delivery == .sending && !room.model.writing.isRetrying(failed.id)
        }
        XCTAssertNil(app.messages.current)
        app.setPath([], for: account.id)
        try await mock.answer(.send, .refused)
        try await mock.answer(.message, .ok)
        try await said(L10n.mobile_room_left_not_sent(room: "roadmap"))
        try await quietWindow(0.3)
        XCTAssertNil(app.messages.current)
        try await mock.answer(.send, .ok)
    }

    func testAThreadThatIsDeleted() async throws {
        try await enterScene()
        let room = try await enterRoom()
        open("alone", in: room)
        _ = try await page(Self.thread("alone"))
        phone.expectedLog.append("message not located: refused")
        try await mock.delete("demo-threads-alone", in: Self.rid)
        try await waitUntil("closed", timeout: 30) { isAt(Self.near) }
        try await said(L10n.mobile_thread_closed_gone)
        XCTAssertTrue(app.room(Self.near) === room.model)
        try await waitUntil("its handle", timeout: 30) { phone.core.count("detach") == 1 }
        // By a link: it is not there any more, and the room stays.
        _ = await app.follow(link: mock.url + "/channel/roadmap?msg=demo-threads-alone", in: room.model)
        try await said(L10n.mobile_show_not_found)
        XCTAssertTrue(isAt(Self.near))
    }
}
