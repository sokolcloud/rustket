import XCTest

/// Pass 27: a change whose room is left, and what goes with its message or its room. Each test starts by itself on a
/// server of its own, and its end compares what that was asked to change, and what to mark as read.
final class LeftWalk: WalkCase {
    private typealias Asked = Walk.Asked
    private static let maybe = "mobile.action.maybe_done"

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    // "Mark unread"

    /// The page goes at once, the room is unread in the list, and nothing marks it as read until it is opened again.
    @MainActor
    func testMarkUnread() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        try await walk.mock.answer(server, on: .unread, how: .hold)
        try await walk.change(room.line("starred"), .unread)
        try await walk.needRoomsTitle()
        try await walk.needMark(room.rid, true)
        try await walk.mock.answer(server, on: .unread, how: .ok)
        try await walk.expectChanges(server, [Asked(.unread, room.id("starred"))])
        try await walk.expectNoRead(server, after: 0, "a room was marked unread")
        try await walk.shoot("unread-01-list")
        // Another room, and back.
        try await walk.enter(.rules)
        try await walk.goBack()
        try await walk.needMark(room.rid, true)
        try await walk.expectNoRead(server, after: 0, "another room was opened")
        try await walk.enter(room)
        try await walk.needRead(server, room.rid)
        XCTAssertNotNil(try walk.frame.line("unread:\(room.id("starred"))"), "no line over the unread messages")
        try await walk.goBack()
        try await walk.needMark(room.rid, false)
        try await walk.expectChanges(server, [Asked(.unread, room.id("starred"))])
    }

    /// Refused: the page is gone, so it is said in the list, with the room's name, and the room is as it was.
    @MainActor
    func testUnreadRefused() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        let leo = room.id("leo")
        try await walk.mock.answer(server, on: .unread, how: .refused)
        let asked = Date()
        try await walk.change(room.line("leo"), .unread)
        try await walk.needRoomsTitle()
        try await walk.needSentence(try walk.words("app.mark_unread_failed"), room: room.name, "refused", since: asked)
        try await walk.shoot("unread-02-refused", audited: true)
        try await walk.closeMessage()
        try await walk.needMark(room.rid, false)
        try await walk.mock.answer(server, on: .unread, how: .cut)
        try await walk.enter(room)
        try await walk.change(room.line("leo"), .unread)
        try await walk.needSentence(try walk.words("mobile.action.maybe_unread"), room: room.name, "cut")
        try await walk.expectChanges(server, [Asked(.unread, leo, done: false), Asked(.unread, leo, done: false)])
        try await walk.expectNoRead(server, after: 0, "\"Mark unread\" failed")
    }

    /// A slow server: marked, opened again and marked again before the first answer. The second one counts too.
    @MainActor
    func testMarkUnreadTwice() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        let leo = room.id("leo")
        try await walk.mock.answer(server, on: .unread, how: .hold)
        try await walk.change(room.line("leo"), .unread)
        try await walk.needRoomsTitle()
        try await walk.needMark(room.rid, true)
        try await walk.enter(room)
        try await walk.change(room.line("leo"), .unread)
        try await walk.needRoomsTitle()
        try await walk.needMark(room.rid, true)
        try await walk.mock.answer(server, on: .unread, how: .ok)
        try await walk.expectChanges(server, [Asked(.unread, leo), Asked(.unread, leo)])
        try await walk.needMark(room.rid, true)
        try await walk.expectNoSentence("a room that is unread")
    }

    // A change under way

    /// While the answer waits the person goes to the list and into another room: the sentence comes there, with the name
    /// of the room that it is about.
    @MainActor
    func testUnderWayElsewhere() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        let (sam, leo) = (room.id("sam"), room.id("leo"))
        try await walk.mock.answer(server, on: .change, how: .hold)
        try await walk.change(room.line("sam"), .star)
        try await walk.needRing(at: sam)
        try await walk.goBack()
        try await walk.enter(.kitchen)
        try await walk.expectChanges(server, [Asked(.starMessage, sam)])
        try await walk.expectNoSentence("a change that is on its way")
        let asked = Date()
        try await walk.mock.answer(server, on: .change, how: .lost)
        try await walk.needSentence(
            try walk.failure(.star, Self.maybe), room: room.name, "in another room", since: asked)
        try await walk.shoot("elsewhere-01-room", audited: true)
        try await walk.closeMessage()
        try await walk.goBack()

        // The same with one that is told over the list.
        try await walk.mock.answer(server, on: .change, how: .hold)
        try await walk.enter(room)
        let sent = Date()
        try await walk.touch(walk.chip(leo, "👍"), "a reaction")
        try await walk.needRing(at: leo)
        try await walk.goBack()
        // The page that comes anew has the ring as well.
        try await walk.enter(room)
        try await walk.needRing(at: leo)
        try await walk.shoot("elsewhere-02-ring", audited: true, still: false)
        let changes = [Asked(.starMessage, sam), Asked(.react, leo, on: false)]
        guard try await walk.isUnderWay("elsewhere-02-ring", since: sent, { walk.hasRing(at: leo) }) else {
            // It has been told in its room.
            return try await walk.expectChanges(server, changes)
        }
        try await walk.goBack()
        try await walk.mock.answer(server, on: .change, how: .lost)
        let taken = try walk.words(
            "mobile.report.failed_why",
            ["failed": walk.words("mobile.room.remove_reaction"), "why": walk.words(Self.maybe)])
        try await walk.needSentence(taken, room: room.name, "in the list")
        try await walk.shoot("elsewhere-03-list", audited: true)
        try await walk.expectChanges(server, changes)
    }

    /// The answer is lost while the app is in the background: it is said once it is back, in its room without a name.
    @MainActor
    func testUnderWayInTheBackground() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        let sam = room.id("sam")
        try await walk.mock.answer(server, on: .change, how: .hold)
        try await walk.change(room.line("sam"), .star)
        try await walk.needRing(at: sam)
        try await walk.leaveApp(server)
        try await walk.mock.answer(server, on: .change, how: .lost)
        try await Task.sleep(nanoseconds: 1_000_000_000)
        walk.app.activate()
        try await walk.needSentence(try walk.failure(.star, Self.maybe), "after the background")
        try await walk.shoot("background-01-back", audited: true)
        try await walk.needNoRing(at: sam)
        try await walk.expectChanges(server, [Asked(.starMessage, sam)])
    }

    /// The room is left while its message is being deleted: it is deleted all the same, and nothing is said.
    @MainActor
    func testDeletedAfterLeaving() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        let own = room.id("own")
        try await walk.mock.answer(server, on: .change, how: .hold)
        try await walk.askToDelete(room.line("own"))
        try await walk.shoot("deleted-01-question", audited: true)
        try await walk.confirmDelete()
        try await walk.needRing(at: own)
        try await walk.goBack()
        try await walk.mock.answer(server, on: .change, how: .ok)
        try await walk.expectChanges(server, [Asked(.delete, own)])
        try await walk.expectNoSentence("a deletion that worked")
        try await walk.enter(room)
        try await walk.need("the deleted message is there") { !walk.element("row.\(own)").exists }
        try await walk.expectChanges(server, [Asked(.delete, own)])
    }

    /// With "read when opened": a room that was left with a change under way is not on screen, and what comes there
    /// meanwhile stays unread.
    @MainActor
    func testLeftIsNotSeen() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading("changes")
        try await walk.openAccount()
        try await walk.tap("readrule.open")
        try await walk.goBack()
        let room = Walk.Place.kitchen
        try await walk.enter(room)
        // The opened room is read then, each time.
        try await Task.sleep(nanoseconds: 2_000_000_000)
        let reads = try await walk.mock.reads(server).count
        try await walk.mock.answer(server, on: .change, how: .hold)
        try await walk.change(room.line("priya"), .star)
        try await walk.needRing(at: room.id("priya"))
        // By a link: the other page stands there at once.
        try walk.openLink(to: "path=channel/house-rules", of: server)
        try await walk.needPlace(Walk.Place.rules.name)
        try await walk.needPageRest()
        try await walk.mock.message(server, in: room.rid, from: "leo", "Is the oven off?")
        try await walk.expectNoRead(server, after: reads, "a message came into a room that was left")
        try await walk.goBack()
        try await walk.needMark(room.rid, true)
        try await walk.mock.answer(server, on: .change, how: .ok)
        try await walk.expectChanges(server, [Asked(.starMessage, room.id("priya"))])
        try await walk.expectNoRead(server, after: reads, "the change has ended")
    }

    // What goes with its message or its room

    /// The person is removed from a room under the question, the emoji and who reacted: each goes with its room.
    @MainActor
    func testTheRoomGoes() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading("changes")
        func isRemoved(from room: Walk.Place, _ what: String) async throws {
            let asked = Date()
            try await walk.mock.remove(server, room.rid)
            try await walk.need("\(what) or its page stays") {
                walk.element("rooms.title").exists && !walk.element("room.title").exists
                    && !walk.button("sheet.close").exists && !walk.app.alerts.firstMatch.exists
            }
            try await walk.needSentence(try walk.words("mobile.room.closed_gone"), what, since: asked)
            try await walk.shoot("goes-\(what)", audited: true)
            try await walk.closeMessage()
        }
        try await walk.enter(.workshop)
        try await walk.askToDelete(Walk.Place.workshop.line("own"))
        try await isRemoved(from: .workshop, "question")
        try await walk.enter(.kitchen)
        try await walk.openPicker(Walk.Place.kitchen.line("leo"))
        try await walk.shoot("goes-00-picker")
        try await isRemoved(from: .kitchen, "picker")
        try await walk.enter(.bulletin)
        try await walk.openWho(Walk.Place.bulletin.line("leo"))
        try await walk.shoot("goes-00-who")
        try await isRemoved(from: .bulletin, "who")
        try await walk.expectChanges(server, [])
    }

    /// The message is deleted by its author under the emoji, the question and who reacted.
    @MainActor
    func testTheMessageGoes() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        try await walk.openPicker(room.line("sam"))
        try await walk.mock.delete(server, room.id("sam"), in: room.rid)
        try await walk.needNoSheet()
        try await walk.askToDelete(room.line("starred"))
        try await walk.mock.delete(server, room.id("starred"), in: room.rid)
        try await walk.needNoAlert()
        try await walk.needPageRest()
        try await walk.openWho(room.line("leo"))
        try await walk.mock.delete(server, room.id("leo"), in: room.rid)
        try await walk.needNoSheet()
        try await walk.expectChanges(server, [])
    }

    /// What was missed cannot be asked for, so the room begins anew with its newest page, and the message under the question
    /// is only not loaded: the question goes, and nobody believes that the message was deleted.
    @MainActor
    func testNotLoaded() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        let own = room.id("own")
        try await walk.askToDelete(room.line("own"))
        try await walk.loseServer(server)
        for number in 1...70 {
            try await walk.mock.message(server, in: room.rid, from: number % 2 == 0 ? "leo" : "sam", "Shelf \(number)")
        }
        try await walk.mock.answer(server, on: .sync, how: .error)
        try await walk.mock.refuse(server, false)
        try await walk.need("the question stays over a message that is not loaded", timeout: 90) {
            !walk.app.alerts.firstMatch.exists
        }
        try await walk.mock.answer(server, on: .sync, how: .ok)
        try await walk.needLiveRoom()
        try await walk.expectChanges(server, [])
        let kept = try await walk.mock.messages(server, in: room.rid).contains { $0.id == own }
        XCTAssertTrue(kept, "the message is not on the server any more")
    }
}
