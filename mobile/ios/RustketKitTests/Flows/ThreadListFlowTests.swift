import RustketCore
import XCTest

@testable import RustketKit

/// The list of a room's threads over the core and the mock server's scene `threads`. A failure names no message.
@MainActor
final class ThreadListFlowTests: WritingFlowTestCase {
    private static let rid = "demo-threads"
    private static let begins = ["far", "followed", "own", "mention", "shown", "removed", "one", "long", "t30"]

    private var app: AppModel { phone.app }

    private static func ids(_ words: [String]) -> [String] { words.map { "\(rid)-\($0)" } }

    private func enterList(filter: ThreadFilter = .unread) async throws -> ThreadListModel {
        try await enter("threads")
        try await live()
        return try await openList(filter: filter)
    }

    private func openList(filter: ThreadFilter = .unread) async throws -> ThreadListModel {
        app.open(.room(rid: Self.rid))
        let room = try XCTUnwrap(app.room(Self.rid))
        room.draw(in: Records.setting())
        try await waitUntil("the room", timeout: 30) { room.newest?.firstPageLoaded == true && !room.savedRows }
        try await waitUntil("the button", timeout: 30) { room.threadsButton?.opens == filter }
        app.openThreads(of: room)
        let list = try XCTUnwrap(app.threads(of: Self.rid))
        list.draw(in: Records.setting())
        XCTAssertEqual(list.filter, filter)
        return list
    }

    private func shows(_ list: ThreadListModel, _ count: Int, line: UInt = #line) async throws {
        try await waitUntil("\(count) rows, line \(line)", timeout: 30) {
            list.rows.count == count && list.footer != .loading
        }
    }

    private func open(_ word: String, from list: ThreadListModel) async throws -> RoomModel {
        app.openThread("\(Self.rid)-\(word)", from: list)
        let model = try XCTUnwrap(app.room(Chat(rid: Self.rid, thread: "\(Self.rid)-\(word)")))
        model.draw(in: Records.setting())
        try await waitUntil("the thread", timeout: 30) { model.newest?.firstPageLoaded == true }
        return model
    }

    private func back() { app.setPath(app.places.dropLast(), for: account.id) }

    func testTheFiltersAndTheSecondPage() async throws {
        let list = try await enterList()
        try await shows(list, 2)
        XCTAssertTrue(list.rows.map(\.id) == Self.ids(["own", "mention"]))
        XCTAssertEqual(list.rows.map { $0.unread?.tone }, [.thread, .mention])
        list.choose(.all)
        try await shows(list, 25)
        XCTAssertTrue(Array(list.rows.map(\.id).prefix(9)) == Self.ids(Self.begins))
        XCTAssertEqual(list.outcome?.text, L10n.mobile_find_found(count: 38))
        list.endReached(list.number)
        try await shows(list, 38)
        XCTAssertEqual(list.footer, .none)
        XCTAssertTrue(list.rows.last?.id == "\(Self.rid)-t01")
        list.endReached(list.number)
        try await quietWindow(0.3)
        XCTAssertEqual(phone.core.count("threads more"), 1)
        list.choose(.following)
        try await shows(list, 14)
        XCTAssertTrue(list.rows.allSatisfy { list.bell(of: $0)?.offers == [.unfollow] })
        app.setPath([], for: account.id)
        try await waitUntil("let go of", timeout: 30) { phone.core.count("threads detach") == 3 }
        XCTAssertNil(app.messages.current)
    }

    func testTheWordsOfASearch() async throws {
        let list = try await enterList()
        try await shows(list, 2)
        list.choose(.all)
        list.type("LANTERNS ")
        try await shows(list, 1)
        XCTAssertTrue(list.rows[0].id == "\(Self.rid)-far")
        list.type("nobody wrote this")
        try await waitUntil("nothing", timeout: 30) { list.footer == .empty }
        XCTAssertEqual(list.outcome?.text, L10n.room_panel_no_threads)
        list.type("")
        try await shows(list, 25)
    }

    /// A thread whose first message is deleted has a bell too, which the room's own page of it does not have.
    func testTheBellOfARow() async throws {
        let list = try await enterList()
        list.choose(.all)
        try await shows(list, 25)
        for word in ["one", "removed"] {
            let id = "\(Self.rid)-\(word)"
            let row = try XCTUnwrap(list.rows.first { $0.id == id })
            XCTAssertEqual(list.bell(of: row)?.offers, [.follow])
            list.ring(.follow, of: id)
            try await waitUntil("followed", timeout: 30) {
                let bell = list.rows.first { $0.id == id }.flatMap { list.bell(of: $0) }
                return bell?.offers == [.unfollow] && bell?.isBusy == false
            }
        }
        let changes = try await mock.changes()
        XCTAssertEqual(changes.map(\.what), ["followMessage", "followMessage"])
        try await mock.answer(.follow, .refused)
        list.ring(.unfollow, of: "\(Self.rid)-one")
        try await waitUntil("the sentence", timeout: 30) { app.messages.current != nil }
        phone.expectedLog.append("message not changed: refused")
        let said = app.messages.current.map { Texts.english.resolve($0.text) }
        XCTAssertEqual(said?.hasPrefix(Texts.english.resolve(L10n.room_panel_thread_follow_failed)), true)
        app.messages.close(app.messages.current?.id ?? -1)
        let row = try XCTUnwrap(list.rows.first { $0.id == "\(Self.rid)-one" })
        XCTAssertEqual(list.bell(of: row)?.offers, [.unfollow])
        try await mock.answer(.follow, .ok)
    }

    func testATextLeftInAThreadIsFoundFromTheList() async throws {
        let list = try await enterList()
        list.choose(.all)
        try await shows(list, 25)
        list.endReached(list.number)
        try await shows(list, 38)
        let thread = try await open("t01", from: list)
        thread.writing.composer.typed("Half a reply", base: thread.writing.composer.version)
        back()
        XCTAssertEqual(app.places.count, 2)
        XCTAssertTrue(app.threads(of: Self.rid) === list)
        XCTAssertTrue(list.rows.first?.id == "\(Self.rid)-t01")
        XCTAssertEqual(list.rows.first?.mark, .draft)
        XCTAssertEqual(list.rows.count, 38)
        // Not on its first page, in another process, without a server. The room asks for the thread's first message,
        // and the port can close over that.
        phone.passingLog.insert("first message of a thread not looked up: network")
        await account.saveTexts().value
        try await stopSaved()
        try await phone.start()
        account = try XCTUnwrap(app.accounts.first)
        try await live()
        app.open(.room(rid: Self.rid))
        let room = try XCTUnwrap(app.room(Self.rid))
        room.draw(in: Records.setting())
        try await waitUntil("the room", timeout: 30) { room.newest?.firstPageLoaded == true && !room.savedRows }
        try await waitUntil("the button", timeout: 30) { room.threadsButton?.mark == .draft }
        try await mock.port(open: false)
        try await mock.kill()
        try await waitUntil("offline", timeout: 30) { account.state.connection != .online }
        app.openThreads(of: room)
        let next = try XCTUnwrap(app.threads(of: Self.rid))
        next.draw(in: Records.setting())
        XCTAssertTrue(next.rows.map(\.id) == ["\(Self.rid)-t01"])
        try await waitUntil("failed", timeout: 60) { next.footer.isFailure }
        XCTAssertTrue(next.rows.map(\.id) == ["\(Self.rid)-t01"])
        XCTAssertNil(app.messages.current)
        try await mock.port(open: true)
        next.retry()
        try await waitUntil("there", timeout: 60) {
            if next.footer.isFailure { next.retry() }
            return next.rows.count > 1 && next.footer != .loading
        }
        XCTAssertTrue(next.rows.first?.id == "\(Self.rid)-t01")
        try await waitUntil("online", timeout: 60) { account.state.connection == .online }
        if next.filter != .all { next.choose(.all) }
        let again = try await open("t01", from: next)
        XCTAssertTrue(again.writing.composer.text == "Half a reply")
        again.writing.composer.typed("", base: again.writing.composer.version)
        try await waitUntil("not first any more", timeout: 30) { next.rows.first?.id != "\(Self.rid)-t01" }
    }

    // A reply that was not sent

    /// It stands first in the list and marks the room's button.
    private func isFirst(_ list: ThreadListModel, _ what: String, line: UInt = #line) async throws {
        try await waitUntil("first \(what), line \(line)", timeout: 30) {
            list.rows.first?.id == "\(Self.rid)-t01" && list.rows.first?.mark == .notSent
        }
        let text = Texts.english.resolve(L10n.mobile_thread_unsent(text: "Never told"))
        XCTAssertTrue(list.rows.first?.waits == text, what, line: line)
        XCTAssertEqual(list.rows.filter { $0.id == "\(Self.rid)-t01" }.count, 1, what, line: line)
        XCTAssertEqual(app.room(Self.rid)?.threadsButton?.mark, .draft, what, line: line)
    }

    private func send(in thread: RoomModel) {
        let composer = thread.writing.composer
        composer.typed("Never told", base: composer.version)
        composer.send("Never told", base: composer.version)
    }

    /// From the list on top: the room, the list opened anew, and another process, until the reply is thrown away.
    private func staysFirst() async throws {
        back()
        XCTAssertEqual(app.room(Self.rid)?.threadsButton?.mark, .draft)
        app.openThreads(of: try XCTUnwrap(app.room(Self.rid)))
        let again = try XCTUnwrap(app.threads(of: Self.rid))
        again.draw(in: Records.setting())
        // The filter does not show the thread.
        XCTAssertEqual(again.filter, .unread)
        try await shows(again, 3)
        try await isFirst(again, "opened anew")
        await account.saveTexts().value
        try await stopSaved()
        try await phone.start()
        account = try XCTUnwrap(app.accounts.first)
        try await live()
        let next = try await openList()
        try await shows(next, 3)
        try await isFirst(next, "after a new start")
        next.choose(.all)
        // It is on the second page.
        try await shows(next, 26)
        try await isFirst(next, "of all")
        let thread = try await open("t01", from: next)
        try await waitUntil("its row", timeout: 30) { thread.newest?.rows.contains(where: \.isFailed) == true }
        XCTAssertTrue(thread.writing.composer.text.isEmpty)
        back()
        try await isFirst(next, "seen and left")
        let last = try await open("t01", from: next)
        try await waitUntil("its row", timeout: 30) { last.newest?.rows.contains(where: \.isFailed) == true }
        last.writing.discard(try XCTUnwrap(last.newest?.rows.first(where: \.isFailed)).id)
        try await waitUntil("thrown away", timeout: 30) { next.rows.count == 25 }
        XCTAssertNil(app.room(Self.rid)?.threadsButton?.mark)
    }

    func testAReplyThatFailsInItsThreadStandsFirstInTheList() async throws {
        let list = try await enterList()
        list.choose(.all)
        try await shows(list, 25)
        list.endReached(list.number)
        try await shows(list, 38)
        let thread = try await open("t01", from: list)
        try await mock.answer(.send, .refused)
        send(in: thread)
        try await waitUntil("failed", timeout: 30) { thread.newest?.rows.contains(where: \.isFailed) == true }
        try await isFirst(list, "while the thread is open")
        back()
        try await mock.answer(.send, .ok)
        // The core is asked once nobody hears of the row.
        try await quietWindow(0.5)
        try await isFirst(list, "once it was left")
        try await staysFirst()
    }

    func testAReplyThatFailsAfterItsThreadWasLeftStandsFirstInTheList() async throws {
        let list = try await enterList()
        list.choose(.all)
        try await shows(list, 25)
        list.endReached(list.number)
        try await shows(list, 38)
        let thread = try await open("t01", from: list)
        // It is tried again and again.
        try await mock.answer(.send, .cut)
        send(in: thread)
        try await waitUntil("not yet", timeout: 30) { thread.newest?.rows.contains(where: \.isWaiting) == true }
        back()
        try await mock.answer(.send, .refused)
        try await isFirst(list, "failed unseen")
        try await waitUntil("the sentence", timeout: 30) { app.messages.current != nil }
        app.messages.close(app.messages.current?.id ?? -1)
        try await mock.answer(.send, .ok)
        try await staysFirst()
        XCTAssertNil(app.messages.current)
    }

    /// A page that does not come: the rows stay, and nothing is asked for until "Retry".
    func testAPageThatFails() async throws {
        let list = try await enterList()
        list.choose(.all)
        try await shows(list, 25)
        try await mock.answer(.threads, .error)
        list.endReached(list.number)
        try await waitUntil("failed", timeout: 30) { list.footer.isFailure }
        XCTAssertEqual(list.rows.count, 25)
        list.endReached(list.number)
        try await quietWindow(0.3)
        XCTAssertEqual(phone.core.count("threads more"), 1)
        phone.expectedLog.append("threads not loaded: server")
        try await mock.answer(.threads, .ok)
        list.retry()
        try await shows(list, 38)
        XCTAssertNil(app.messages.current)
    }

    func testARoomThatIsTakenAwayUnderItsList() async throws {
        let list = try await enterList()
        try await shows(list, 2)
        try await mock.remove(Self.rid)
        try await waitUntil("closed", timeout: 30) { app.places.isEmpty }
        try await waitUntil("the sentence", timeout: 30) { app.messages.current != nil }
        app.messages.close(app.messages.current?.id ?? -1)
        try await quietWindow(0.3)
        XCTAssertNil(app.messages.current)
        try await waitUntil("let go of", timeout: 30) { phone.core.count("threads detach") == 1 }
    }
}
