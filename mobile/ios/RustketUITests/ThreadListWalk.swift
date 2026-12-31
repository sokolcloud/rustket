import XCTest

/// Pass 31: the list of a room's threads. Each test starts by itself on a server of its own.
final class ThreadListWalk: WalkCase {
    private typealias Asked = Walk.Asked
    private typealias Thread = Walk.Thread
    private static let room = Walk.Place.roadmap

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    /// The button says that something is unread, and the list begins with that; the three filters; words that find one,
    /// and words that find none; a finger on the list closes the keyboard. Nobody searches in an encrypted room.
    @MainActor
    func testFiltersAndSearch() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        let button = walk.button("room.threads")
        try await walk.need(button, "room.threads")
        XCTAssertEqual(button.label, try walk.words("room_header.threads"))
        XCTAssertFalse((button.value as? String ?? "").isEmpty, "the button does not say that threads are unread")
        XCTAssertGreaterThanOrEqual(min(button.frame.width, button.frame.height), 43.5, "the button is small")
        try await walk.openThreads()
        try await walk.needFilter("unread")
        try await walk.needThreads(Thread.unread, alone: true, "unread")
        try await walk.shoot("list-01-unread")
        try await walk.choose(filter: "all")
        try await walk.needThreads(Array(Thread.all.prefix(5)), "all")
        try await walk.shoot("list-02-all")
        try await walk.choose(filter: "following")
        try await walk.needThreads(Array(Thread.following.prefix(5)), "followed")

        try await walk.choose(filter: "all")
        try await walk.searchThreads("paint dry")
        try await walk.needThreads(["one"], alone: true, "words that find one")
        try await walk.shoot("list-03-found", audited: true)
        try await walk.clearSearchOfThreads()
        try await walk.needThreads(Array(Thread.all.prefix(3)), "no words any more")
        try await walk.searchThreads("zebra")
        try await walk.need(walk.element("threads.empty"), "threads.empty")
        XCTAssertEqual(walk.element("threads.empty").label, try walk.words("room_panel.no_threads"))
        XCTAssertEqual(try walk.threadList.words, [], "rows beside \"No threads\"")
        try await walk.shoot("list-04-none", audited: true)
        // Few lines: the finger closes the keyboard here too.
        XCTAssertNotNil(walk.keyboard, "no keyboard before the finger")
        walk.drag(by: -80, in: walk.free)
        try await walk.expectNoKeyboard(after: "a finger on the list")
        try await walk.clearSearchOfThreads()
        try await walk.needThreads(Array(Thread.all.prefix(3)), "the whole list again")
        // The room gets encrypted: the server cannot search there, and a sentence stands in place of the field.
        try await walk.searchThreads("paint dry")
        try await walk.needThreads(["one"], alone: true, "before the encryption")
        try await walk.mock.set(server, Self.room.rid, .encrypted, true)
        try await walk.need(walk.element("threads.block"), "threads.block")
        XCTAssertEqual(walk.element("threads.block").label, try walk.words("e2e.search_encrypted"))
        XCTAssertFalse(walk.searchOfThreads.exists, "the field beside the sentence")
        try await walk.expectNoKeyboard(after: "the field has gone")
        try await walk.needThreads(Array(Thread.all.prefix(3)), "the whole list in place of what was found")
        try await walk.shoot("list-05-encrypted", audited: true)
        try await walk.leaveThread()
        try await walk.expectReads(server, [], "the list alone")
    }

    /// Into a thread far down and back: the list stands where it stood, with its filter. The bell of a row changes this
    /// thread and opens nothing.
    @MainActor
    func testIntoAThreadAndBack() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        try await walk.openThreads()
        try await walk.choose(filter: "all")
        try await walk.needThreads(Array(Thread.all.prefix(3)), "all")
        try await walk.reachThread("t28")
        let before = try await walk.needStillList()
        try await walk.tapThread("t28")
        try await walk.need("no page of the thread") {
            walk.element("thread.bar").exists && !walk.element("threads.list").exists
        }
        try await walk.needPageRest()
        XCTAssertNotNil(try walk.frame.line(Self.room.line("t28")), "the page is another thread's")
        try await walk.backToThreads()
        let after = try await walk.needStillList()
        XCTAssertEqual(after.words, before.words, "other rows than before")
        for (old, new) in zip(before.rows, after.rows) {
            XCTAssertEqual(new.frame.minY, old.frame.minY, accuracy: 1, "the place of \(old.word)")
        }

        let bell = walk.bell(of: "t28")
        let offers = try walk.words("room_panel.thread_not_following")
        let follows = try walk.words("room_panel.thread_following")
        let row = walk.element("threads.row.\(Self.room.id("t28"))")
        XCTAssertTrue(row.label.contains(offers), "the row does not say that it is not followed")
        try await walk.touch(bell, "the bell of t28")
        try await walk.need("the row does not say that it is followed") { row.label.hasSuffix(follows) }
        try await walk.expectChanges(server, [Asked(.followMessage, Self.room.id("t28"))])
        XCTAssertTrue(walk.element("threads.list").exists, "the bell opens the thread")
        try await walk.shoot("bell-04-list", audited: true)

        // Held, it says so, and a second finger neither asks again nor opens the thread.
        try await walk.mock.answer(server, on: .follow, how: .hold)
        try await walk.touch(bell, "the bell of t28")
        let busy = try walk.words("mobile.details.busy")
        try await walk.need("the row does not say that its bell waits") { row.value as? String == busy }
        try await walk.touch(bell, "the bell of t28")
        XCTAssertTrue(walk.element("threads.list").exists, "a bell that waits opens the thread")
        try await walk.mock.answer(server, on: .follow, how: .ok)
        try await walk.need("the row does not say that it is not followed any more") { row.label.hasSuffix(offers) }
        try await walk.expectChanges(
            server,
            [
                Asked(.followMessage, Self.room.id("t28")), Asked(.unfollowMessage, Self.room.id("t28")),
            ])
        try await walk.leaveThread()
    }

    /// The first page is held, fails and comes by "Retry"; so does the second one, under the rows that are there.
    @MainActor
    func testHeldAndFailed() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        try await walk.mock.answer(server, on: .threads, how: .hold)
        try await walk.openThreads()
        try await walk.need(walk.element("threads.loading"), "threads.loading")
        try await walk.shoot("held-01", audited: true, still: false)
        try await walk.mock.answer(server, on: .threads, how: .error)
        try await walk.choose(filter: "all")
        try await walk.need(walk.button("threads.retry"), "threads.retry")
        let list = try walk.threadList
        XCTAssertEqual(list.words, [], "rows beside a list that failed")
        XCTAssertFalse(list.parts.contains("threads.loading"), "the ring stays beside \"Retry\"")
        try await walk.shoot("failed-01")
        try await walk.mock.answer(server, on: .threads, how: .ok)
        try await walk.touch(walk.button("threads.retry"), "threads.retry")
        try await walk.needThreads(Array(Thread.all.prefix(3)), "after \"Retry\"")

        // A finger goes from the first row to the last: each thread once, in the order of its newest reply.
        try await walk.mock.answer(server, on: .threads, how: .error)
        var all: [String] = []
        func toTheEnd() async throws {
            repeat {
                all += try await walk.needStillList().words.filter { !all.contains($0) }
            } while try await walk.dragThreads(down: true)
        }
        try await toTheEnd()
        try await walk.need(walk.button("threads.retry"), "threads.retry")
        XCTAssertEqual(all, Array(Thread.all.prefix(25)), "the first page")
        try await walk.shoot("failed-02-page", audited: true)
        try await walk.mock.answer(server, on: .threads, how: .ok)
        let before = try await walk.mock.threadPages(server).count
        try await walk.touch(walk.button("threads.retry"), "threads.retry")
        try await walk.need("no second page after \"Retry\"") {
            !walk.button("threads.retry").exists && (try? walk.threadList.words.contains(Thread.all[25])) == true
        }
        try await toTheEnd()
        XCTAssertEqual(all, Thread.all, "the threads from top to end")
        let pages = try await walk.mock.threadPages(server).count - before
        XCTAssertEqual(pages, 1, "the pages that were asked for")
        try await walk.leaveThread()
    }

    /// The administrator switches threads off for the whole server.
    @MainActor
    func testSwitchedOff() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        try await walk.openThreads()
        try await walk.needThreads(Thread.unread, alone: true, "unread")
        try await walk.mock.threads(server, on: false)
        try await walk.choose(filter: "all")
        try await walk.need(walk.button("threads.retry"), "threads.retry")
        try await walk.need("the list does not say why") {
            walk.app.staticTexts[(try? walk.words("mobile.refusal.threads_off")) ?? "-"].exists
        }
        try await walk.shoot("off-01-list", audited: true)
        try await walk.leaveThread()
        try await walk.need("the button to the threads stays") { !walk.button("room.threads").exists }
        try await walk.shoot("off-02-room", audited: true)

        try await walk.mock.threads(server, on: true)
        try await walk.need(walk.button("room.threads"), "room.threads")
        try await walk.enter(.followed)
        try await walk.mock.threads(server, on: false)
        let (text, sentence) = ("I bring it down.", try walk.words("mobile.refusal.threads_off"))
        // What was read stays, and so does what is written, in the field.
        try await walk.openField()
        try await walk.write(text)
        try await walk.touch(walk.button("composer.send"), "composer.send")
        let why = walk.app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", sentence)).firstMatch
        try await walk.need("nothing says why") { why.exists }
        XCTAssertTrue(walk.typed == text, "the text goes though nobody took it")
        try await walk.shoot("off-03-thread", audited: true)
        try await walk.leaveThread()
    }

    // What waits in a thread

    /// A reply that was not sent stands first, whatever the filter, also after its thread was left.
    @MainActor
    func testANotSentReplyStandsFirst() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        let (one, text) = (Thread.one, "Almost dry.")
        try await walk.mock.answer(server, on: .send, how: .refused)
        try await walk.enter(one)
        try await walk.openField()
        try await walk.write(text)
        try await walk.needFailed(try await walk.send(text), maybeSent: false)
        try await walk.leaveThread()
        try await walk.openThreads()
        try await walk.needWaiting(one, text, "unsent-01-list")
        // The row leads to the reply.
        try await walk.tapThread(one.word)
        try await walk.needThread(one)
        XCTAssertTrue(walk.row(text).exists, "the thread does not have the reply")
    }
}
