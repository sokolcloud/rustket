import XCTest

/// Pass 35: a thread and the list of a room's threads at the largest text, in the language with the longest words, in
/// the dark, and on a turned phone.
final class ThreadGalleryWalk: WalkCase {
    private typealias Thread = Walk.Thread
    private static let room = Walk.Place.roadmap

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    /// Upright and turned.
    @MainActor
    private func both(
        _ walk: Walk, rest: @MainActor () async throws -> Void, _ steps: @MainActor (String) async throws -> Void
    ) async throws {
        try await steps("")
        try await walk.turn()
        try await rest()
        try await steps("-turned")
        try await walk.turn(to: .portrait)
        try await rest()
    }

    @MainActor
    private func bothOfPage(_ walk: Walk, _ steps: @MainActor (String) async throws -> Void) async throws {
        try await both(walk, rest: { try await walk.needPageRest() }, steps)
    }

    @MainActor
    private func bothOfList(_ walk: Walk, _ steps: @MainActor (String) async throws -> Void) async throws {
        try await both(walk, rest: { try await walk.needStillList() }, steps)
    }

    /// The lines of the room that lead into a thread, the thread, its bell and its box with a text.
    @MainActor
    func testAThread() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        let shown = Thread.shown
        try await bothOfPage(walk) { turned in
            try await walk.reachPart(shown.line, least: 60)
            try await walk.shoot("room-01\(turned)", audited: true)
        }
        try await walk.enter(shown)
        try await bothOfPage(walk) { turned in
            try await walk.shoot("thread-01-end\(turned)")
            try await walk.reach(shown.line, least: 44)
            try await walk.shoot("thread-02-first\(turned)", audited: true)
        }
        try await walk.needBell(following: false)
        try await walk.mock.answer(server, on: .follow, how: .hold)
        try await walk.touch(walk.bell, "thread.bell")
        try await walk.need("the bell does not wait") { !walk.bell.isEnabled }
        try await walk.shoot("bell-01-waits", audited: true, still: false)
        let asked = Date()
        try await walk.mock.answer(server, on: .follow, how: .lost)
        try await walk.needMessage("nobody is told that the answer was lost", since: asked)
        try await walk.shoot("bell-02-lost", audited: true)
        try await walk.closeMessage()
        // It was done, and the server tells so.
        try await walk.mock.answer(server, on: .follow, how: .ok)
        try await walk.needBell(following: true)

        try await walk.openField()
        try await walk.write("В пятницу, в семь.")
        try await walk.setAlso(true)
        try await bothOfPage(walk) { turned in
            // Turned, field and keyboard leave no room for the box.
            if turned.isEmpty || walk.also.exists {
                XCTAssertGreaterThanOrEqual(walk.also.frame.height, 43.5, "the box is low\(turned)")
            }
            try await walk.shoot("box-01-on\(turned)")
        }
        try await walk.closeKeyboardByButton()
        try await walk.shoot("box-02-no-keyboard", audited: true)
    }

    /// The first message is far above in the room and is asked for by itself: on its way, failed, there and, of a
    /// thread whose first message was deleted, gone.
    @MainActor
    func testTheFirstMessage() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        let far = Thread.far
        let reply = try await walk.mock.reply(
            server, to: far.id, in: Self.room.rid, from: "leo", "Они в подвале.", shown: true)
        let line = try await walk.way(reply, .inThread)
        try await walk.mock.answer(server, on: .message, how: .hold)
        try await walk.touch(line, "row.inThread")
        try await walk.need("the reply does not come") {
            walk.element("thread.bar").exists && walk.element("row.\(reply)").exists
        }
        try await walk.needPageRest()
        try await walk.shoot("first-01-held", audited: true, still: false)
        try await walk.leaveThread()
        // What is held stays held: the page is opened once more.
        try await walk.mock.answer(server, on: .message, how: .error)
        try await walk.touch(try await walk.way(reply, .inThread), "row.inThread")
        try await walk.reachWhole("parent")
        try await walk.need(walk.element("thread.parent.retry"), "thread.parent.retry")
        try await bothOfPage(walk) { turned in
            try await walk.reachPart("parent", least: 60)
            try await walk.shoot("first-02-failed\(turned)", audited: true)
        }
        try await walk.reachWhole("parent")
        try await walk.mock.answer(server, on: .message, how: .ok)
        try await walk.touch(walk.element("thread.parent.retry"), "thread.parent.retry")
        try await walk.need("the first message does not come") { walk.element("thread.bar").label == far.title }
        try await walk.reach(far.line, least: 60)
        try await walk.needPageRest()
        try await walk.shoot("first-03-there", audited: true)
        try await walk.leaveThread()

        try await walk.openThreads()
        try await walk.choose(filter: "all")
        try await walk.reachThread("removed")
        try await walk.tapThread("removed")
        try await walk.need("no page of the thread") {
            walk.element("thread.bar").label == (try? walk.words("sidebar.thread_removed"))
        }
        try await walk.needPageRest()
        try await bothOfPage(walk) { turned in try await walk.shoot("first-04-gone\(turned)", audited: true) }
        try await walk.backToThreads()
    }

    /// While the first message is asked for once more its place says so.
    @MainActor
    func testTheFirstMessageOnceMore() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        let reply = try await walk.mock.reply(
            server, to: Thread.far.id, in: Self.room.rid, from: "leo", "Они в подвале.", shown: true)
        let line = try await walk.way(reply, .inThread)
        try await walk.mock.answer(server, on: .message, how: .error)
        try await walk.touch(line, "row.inThread")
        try await walk.need("no page of the thread") { walk.element("thread.bar").exists }
        try await walk.reachWhole("parent")
        try await walk.mock.answer(server, on: .message, how: .hold)
        try await walk.touch(walk.element("thread.parent.retry"), "thread.parent.retry")
        try await walk.need(walk.element("thread.parent.loading"), "thread.parent.loading")
        try await walk.shoot("again-01-held", audited: true, still: false)
    }

    /// Every kind of row: with a text that waits, unread, one's own, with a deleted first message, and plain.
    @MainActor
    func testTheList() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        try await walk.enter(.followed)
        try await walk.openField()
        try await walk.write("Спрошу у соседей.")
        try await walk.leaveThread()
        try await walk.shoot("list-01-button", audited: true)
        try await walk.openThreads()
        try await bothOfList(walk) { turned in
            try await walk.needThreads([Thread.followed.word], "the text that waits stands first\(turned)")
            try await walk.shoot("list-02-unread\(turned)")
        }
        try await walk.choose(filter: "all")
        try await walk.needThreads([Thread.followed.word], "all")
        for (number, word) in ["far", "own", "removed"].enumerated() {
            try await walk.reachThread(word)
            try await walk.shoot("list-0\(number + 3)-\(word)", audited: number > 0)
        }
        try await walk.turn()
        try await walk.needStillList()
        try await walk.reachThread("removed")
        try await walk.shoot("list-06-removed-turned", audited: true)
        try await walk.turn(to: .portrait)
        try await walk.needStillList()
        try await walk.leaveThread()
        try await walk.expectChanges(server, [])
    }

    @MainActor
    func testTheListWithoutRows() async throws {
        let (walk, server) = try await Walk.inThreads(self)
        try await walk.mock.answer(server, on: .threads, how: .hold)
        try await walk.openThreads()
        try await walk.need(walk.element("threads.loading"), "threads.loading")
        try await bothOfList(walk) { turned in
            try await walk.shoot("none-01-held\(turned)", audited: true, still: false)
        }
        try await walk.mock.answer(server, on: .threads, how: .error)
        try await walk.choose(filter: "all")
        try await walk.need(walk.button("threads.retry"), "threads.retry")
        try await bothOfList(walk) { turned in try await walk.shoot("none-02-failed\(turned)", audited: true) }
        try await walk.mock.answer(server, on: .threads, how: .ok)
        try await walk.touch(walk.button("threads.retry"), "threads.retry")
        try await walk.needThreads(Array(Thread.all.prefix(1)), "after \"Retry\"")
        try await walk.searchThreads("zebra")
        try await walk.need(walk.element("threads.empty"), "threads.empty")
        try await bothOfList(walk) { turned in try await walk.shoot("none-03-empty\(turned)") }
        try await walk.clearSearchOfThreads()
        try await walk.mock.set(server, Self.room.rid, .encrypted, true)
        try await walk.need(walk.element("threads.block"), "threads.block")
        try await bothOfList(walk) { turned in try await walk.shoot("none-04-encrypted\(turned)", audited: true) }
    }
}
