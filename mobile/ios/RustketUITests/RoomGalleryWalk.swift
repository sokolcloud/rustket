import XCTest

/// Passes 13 and 14: every state of a room in another language, look and text size; pass 14 also turns the phone.
final class RoomGalleryWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// What stands in place of the messages, or at the end of a room where nobody can write.
    @MainActor
    func testRooms() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        for (rid, name) in [
            ("demo-empty", "new-room"), ("demo-notices", "notices"), ("demo-secret", "platform-team"),
            ("demo-quiet", "quiet-corner"),
        ] {
            try await walk.openRoom(rid, name)
            // Where there is something to say: nobody can write, or a message is locked.
            let says = ["notices", "platform-team"].contains(name)
            if walk.isLargest { XCTAssertEqual(walk.element("room.bottom").exists, says, "the last line of \(name)") }
            try await walk.shoot("room-\(name)", to: walk.lastLine)
            if name == "quiet-corner" {
                try await walk.reachTop()
                try await walk.shoot("room-start")
            }
            try await walk.goBack()
        }
        // All of them were read before.
        try await walk.expectOnlyRead(server, [])
    }

    /// Encryption is on, and the person has no key.
    @MainActor
    func testLocked() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading("new-keys")
        try await walk.openRoom("demo-platform-team", "platform-team")
        try await walk.needRest()
        if walk.isLargest {
            // The note under the newest message would leave it no room at the list's end.
            let frame = try walk.frame
            let (newest, free) = (try XCTUnwrap(frame.messages.last), try XCTUnwrap(frame.free))
            XCTAssertLessThanOrEqual(newest.bottom, free.upperBound + 1, "the newest message ends below")
            XCTAssertGreaterThan(newest.bottom, free.lowerBound, "the newest message ends above")
            XCTAssertFalse(walk.button("button.newest").exists, "a way to where the list is")
        }
        try await walk.shoot("locked", to: walk.lastLine)
        // It was read before.
        try await walk.expectOnlyRead(server, [])
    }

    /// The ring before the first messages and above the oldest, a page that failed, somebody who types.
    @MainActor
    func testLoading() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        try await walk.mock.answer(server, on: .history, how: .hold)
        try await walk.tapRow("room.demo-long")
        try await walk.need(walk.element("room.opening"), "room.opening")
        try await walk.shoot("loading-01-first", audited: true, still: false)
        XCTAssertTrue(walk.element("room.opening").exists, "the picture shows another state")
        try await walk.mock.answer(server, on: .history, how: .ok)
        try await walk.need("no messages") { (try? walk.frame.messages.isEmpty) == false }
        try await walk.needRest()
        // At the largest text the line gives way to the list between the bar and the field: pass 20 has it in a room
        // without the bar.
        if !walk.isLargest {
            try await walk.needTyping(server, in: "demo-long", "leo")
            try await walk.shoot("loading-02-typing", audited: true)
            XCTAssertTrue(walk.element("room.typing").exists, "the picture shows another state")
            // The core forgets it after 15 seconds.
            try await walk.needTyping(server, in: "demo-long", "leo")
            try walk.auditAlone("loading-02-typing")
        }

        try await walk.mock.answer(server, on: .history, how: .error)
        let retry = walk.button("timeline.retry")
        try await walk.needFailedTop()
        try await walk.shoot("loading-03-failed", still: false)
        try await walk.reachTop()
        try await walk.mock.answer(server, on: .history, how: .hold)
        try await walk.tapRetry()
        try await walk.need("no ring after \"Retry\"") { !retry.exists }
        try await walk.shoot("loading-04-page", audited: true, still: false)
        XCTAssertFalse(retry.exists, "the picture shows another state")
        try await walk.mock.answer(server, on: .history, how: .ok)
        try await walk.need("\"Retry\" brings nothing") { (try? walk.frame.line(Walk.message(350))) != nil }
        // The first unread message is far above.
        try await walk.expectOnlyRead(server, [])
    }

    /// The bar over unread messages and the button to the newest.
    @MainActor
    func testUnread() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        try await walk.shootUnread(server, turned: walk.isLargest)
    }

    /// The app gives a page up after 60 seconds, and the audit may take as long: a server for each of the two rings,
    /// however it ends.
    @MainActor
    func testRings() async throws {
        let walk = try Walk(self)
        var server = try await walk.enterReading()
        try await walk.mock.answer(server, on: .history, how: .hold)
        try await walk.tapRow("room.demo-long")
        try await walk.need(walk.element("room.opening"), "room.opening")
        try walk.auditAlone("ring-first")
        // Nothing of the room came.
        try await walk.expectOnlyRead(server, [])

        server = try await walk.enterReading()
        try await walk.openRoom("demo-long", "release-planning")
        try await walk.mock.answer(server, on: .history, how: .hold)
        try await walk.reachTop()
        try await walk.needRing()
        try walk.auditAlone("ring-above")
        // The first unread message is far above.
        try await walk.expectOnlyRead(server, [])
    }

    /// The strip over messages, whose newest one stays in view.
    @MainActor
    func testStrip() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        try await walk.openRoom("demo-long", "release-planning")
        try await walk.loseServer(server)
        try await walk.needCountdown(atLeast: 1)
        try await walk.needRest()
        try walk.expectAtBottom(Walk.message(400))
        try await walk.shoot("strip", still: false)
        // The first unread message is far above.
        try await walk.expectOnlyRead(server, [])
    }

    /// Pass 14: messages and a room without any on a turned phone.
    @MainActor
    func testTurned() async throws {
        let walk = try Walk(self)
        try XCTSkipUnless(walk.isLargest, "only at the largest text")
        let server = try await walk.enterReading()
        for (rid, name) in [("demo-quiet", "quiet-corner"), ("demo-empty", "new-room")] {
            try await walk.openRoom(rid, name)
            try await walk.turn()
            if rid == "demo-quiet" { try await typing(walk, server, in: rid) }
            try await walk.shoot("turned-\(name)", to: walk.lastLine)
            try await walk.turn(to: .portrait)
            try await walk.goBack()
        }
        // Both were read before.
        try await walk.expectOnlyRead(server, [])
    }

    /// The line has its place before somebody types: nothing moves for it.
    @MainActor
    private func typing(_ walk: Walk, _ server: Mock.Server, in rid: String) async throws {
        let mark = try await walk.needRest()
        try await walk.needTyping(server, in: rid, "leo")
        try await walk.shoot("turned-typing", audited: true)
        XCTAssertTrue(walk.element("room.typing").exists, "the picture shows another state")
        try await walk.mock.typing(server, in: rid, "leo", false)
        try await walk.need("somebody still types") { !walk.element("room.typing").exists }
        try await walk.needRest()
        walk.expectStill(try walk.seen(since: mark), after: "somebody typed on a turned phone")
        try walk.expectAtBottom("m:demo-quiet-h005")
    }

    override func tearDown() { Walk.end() }
}
