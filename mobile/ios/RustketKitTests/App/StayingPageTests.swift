import RustketCore
import XCTest

@testable import RustketKit

/// While the room of a link or of a notification is looked for, whatever is open stays; it leaves only for that room.
@MainActor
final class StayingPageTests: WritingAppTestCase {
    private var revision: UInt64 = 10

    private var general: HomePlace { .room(rid: "general") }

    private func link(_ rid: String, on server: String = "a", message: String? = nil) async throws {
        core.onLink { _ in .openRoom(serverId: server, rid: rid, path: nil, messageId: message) }
        app.handleLink("rocketchat://x")
        try await waitUntil("the answer") { app.answered == app.links }
    }

    private func enter() async throws -> RoomModel {
        try await open(Records.message("m1", at: 1000, body: RowRecords.plain("words"))).model
    }

    private func publish(_ rids: String...) async throws {
        revision += 1
        let next = revision
        let section = RoomSection(
            id: "s", kind: nil, title: .verbatim(text: "s"), rooms: rids.map { Records.row($0) }, folded: nil)
        a.set(Records.list(next, loaded: true, section))
        try a.publish()
        try await waitUntil("the list") { app.accounts[0].rooms.latest.revision == next }
    }

    /// The list has lacked the room for long enough: the server is asked for it, and answers when the gate opens.
    private func asked(for rid: String, _ error: FfiError? = nil, _ message: String? = nil) async throws -> Gate {
        let gate = Gate()
        let before = a.targets.count
        a.onTarget { _ in
            await gate.pass()
            if let error { throw error }
            return Records.timeline(rid: rid, send: .notJoined)
        }
        try await link(rid, message: message)
        try await waitUntil("the moment") { clock.waits.contains(.seconds(1)) }
        clock.advance(by: .seconds(1))
        try await waitUntil("asked") { a.targets.count == before + 1 }
        return gate
    }

    // It stays

    func testTheOpenRoomStaysWhenTheRoomOfALinkDoesNotOpen() async throws {
        let model = try await enter()
        let composer = model.writing.composer
        composer.typed("half a wor", base: composer.version)
        let errors: [(FfiError, LocalizedText)] = [
            (.UnknownRoom, L10n.mobile_link_room_not_found),
            (.Timeout, L10n.mobile_room_open_failed(error: Sentences.inRoom(FfiError.Timeout))),
        ]
        for (error, sentence) in errors {
            try await link("nobody")
            XCTAssertEqual(app.places, [general], "while the list is waited for")
            let gate = try await asked(for: "nobody", error)
            XCTAssertEqual(app.places, [general], "while the server is asked")
            XCTAssertTrue(app.isOnTheWay)
            XCTAssertNil(app.messages.current)
            gate.open()
            try await waitUntil("told") { app.messages.current != nil }
            XCTAssertEqual(try said(), sentence)
            XCTAssertEqual(app.places, [general])
            XCTAssertTrue(app.room("general") === model, "another model")
            XCTAssertEqual(composer.text, "half a wor")
            XCTAssertFalse(app.isOnTheWay)
        }
        XCTAssertEqual(a.opened.count, 1)
        detached(try XCTUnwrap(a.opened.first), 0)
    }

    func testMyAccountStays() async throws {
        app.open(.account)
        let gate = try await asked(for: "nobody", .UnknownRoom)
        XCTAssertEqual(app.places, [.account])
        gate.open()
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(app.places, [.account])
    }

    /// It is the room before the person's eyes for as long as it is there: what comes there is read.
    func testTheRoomThatStaysGoesOnBeingRead() async throws {
        let (model, room) = try await open(Records.message("m1", at: 1000, body: RowRecords.plain("words")))
        model.draw(in: Records.setting())
        try await waitUntil("drawn") { model.view.lines.contains(where: \.isMessage) }
        let list = ScreenList(model)
        list.lay()
        try await waitUntil("seen") { model.reading.isSeen && room.isShown }
        let gate = try await asked(for: "outside")
        defer { gate.open() }
        XCTAssertEqual(app.chatInFront?.rid, "general")
        XCTAssertTrue(model.reading.isSeen && room.isShown)
        XCTAssertEqual(room.count("hidden"), 0)
        try room.publish(
            Records.timeline(
                [
                    Records.message("m1", at: 1000, body: RowRecords.plain("words")),
                    Records.message("m2", at: 2000, body: RowRecords.plain("more")),
                ], version: 9))
        try await waitUntil("told") {
            list.toEnd()
            list.lay()
            clock.advance(by: .seconds(1))
            return room.count("shown m2") > 0
        }
        XCTAssertEqual(app.places, [general])
        gate.open()
        try await waitUntil("the room") { app.places == [.room(rid: "outside")] }
        XCTAssertEqual(app.chatInFront?.rid, "outside")
        detached(room)
    }

    // It leaves when the room is there

    func testTheRoomThatTheServerGivesTakesItsPlace() async throws {
        _ = try await enter()
        let gate = try await asked(for: "outside")
        XCTAssertEqual(app.places, [general])
        detached(a.opened[0], 0)
        gate.open()
        try await waitUntil("the room") { app.places == [.room(rid: "outside")] }
        XCTAssertNil(app.room("general"))
        detached(a.opened[0])
        XCTAssertNil(app.messages.current)
    }

    func testTheRoomThatTheListBringsTakesItsPlace() async throws {
        _ = try await enter()
        try await link("new")
        XCTAssertEqual(app.places, [general])
        try await publish("general", "new")
        XCTAssertEqual(app.places, [.room(rid: "new")])
        XCTAssertNil(app.roomRequest)
        XCTAssertNil(app.messages.current)
        detached(a.opened[0])
    }

    /// As one that is left and entered.
    func testARoomThatDidNotOpenIsOpenedAnewByItsLink() async throws {
        a.onOpen { _ in throw FfiError.Timeout }
        app.open(general)
        let failed = try XCTUnwrap(app.room("general"))
        try await waitUntil("failed") { failed.phase != .opening && failed.phase != .open }
        a.onOpen { _ in }
        try await link("general")
        XCTAssertEqual(app.places, [general])
        let anew = try XCTUnwrap(app.room("general"))
        XCTAssertFalse(anew === failed)
        try await waitUntil("open") { anew.phase == .open }
    }

    // What ends the wait

    func testWhoeverGoesBackMeanwhileIsNotTakenAnywhere() async throws {
        _ = try await enter()
        try await link("new")
        app.setPath([], for: "a")
        XCTAssertNil(app.roomRequest)
        try await publish("general", "new", "random")
        XCTAssertEqual(app.places, [])
        // While the server is asked.
        app.open(general)
        let gate = try await asked(for: "outside")
        app.setPath([], for: "a")
        XCTAssertFalse(app.isOnTheWay)
        gate.open()
        try await waitUntil("let go of") { a.opened.last?.count("detach") == 1 && a.opened.last?.rid() == "outside" }
        XCTAssertEqual(app.places, [])
        XCTAssertNil(app.messages.current)
    }

    func testAnotherWayMeanwhileEndsIt() async throws {
        let model = try await enter()
        try await link("new")
        a.onLink { _ in LinkTarget(target: .room(rid: "random"), messageId: "m9") }
        _ = await app.follow(link: "https://a.example.com/channel/x?msg=m9", in: model)
        XCTAssertEqual(app.places, [general, .room(rid: "random")])
        XCTAssertNil(app.roomRequest)
        try await publish("general", "new", "random")
        XCTAssertEqual(app.places, [general, .room(rid: "random")])
    }

    /// That is not the person's doing.
    func testTheOpenRoomThatGoesDoesNotEndIt() async throws {
        _ = try await enter()
        let gate = try await asked(for: "outside")
        app.leaveGoneRoom("general", of: "a", hasEnded: true)
        XCTAssertEqual(app.places, [])
        XCTAssertEqual(try said(), L10n.mobile_room_closed_gone)
        gate.open()
        try await waitUntil("the room") { app.places == [.room(rid: "outside")] }
    }

    /// What was looked for in the room that stays is not any more, and is not taken for the link's after a return.
    func testTheWayInTheOpenRoomEndsWithTheLink() async throws {
        let model = try await enter()
        let gate = Gate()
        defer { gate.open() }
        try XCTUnwrap(a.opened.first).onLocate { _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        try await link("general", message: "old")
        try await waitUntil("looked for") { model.reading.seeks }
        try await link("new", message: "m7")
        XCTAssertFalse(model.reading.seeks)
        await app.scene(.background)?.value
        XCTAssertEqual(app.roomRequest?.chat?.rid, "new")
        XCTAssertEqual(app.roomRequest?.message, "m7")
    }

    // As before

    func testUnderSomethingThePageLeavesAtOnce() async throws {
        let covers: [(String, @MainActor (RoomModel) async throws -> Void)] = [
            ("the menu", { $0.reading.menu(isOpen: true) }),
            (
                "a sheet",
                {
                    $0.reading.listChanged(
                        ListOnScreen(
                            isInKeyWindow: true, hasAppeared: true, isInTransition: false, isPresentedOver: true))
                }
            ),
            (
                "the page of a text",
                { model in
                    model.draw(in: Records.setting())
                    try await waitUntil("drawn") { model.view.lines.contains { $0.id == "m:m1" } }
                    model.selectText("m1")
                    XCTAssertTrue(self.app.isRoomCovered)
                }
            ),
            (
                "the question",
                { _ in
                    self.app.leave.ask(.remove, serverId: "a")
                    try await waitUntil("the question") { self.app.leave.ask?.step == .confirm }
                }
            ),
            (
                "a warning",
                { _ in
                    self.core.onLink { _ in .otherOrigin(serverId: "a", url: "http://a.example.com") }
                    self.app.handleLink("rocketchat://x")
                    try await waitUntil("the warning") { self.app.warning != nil }
                }
            ),
            ("the search", { _ in self.app.accounts[0].rooms.openSearch() }),
        ]
        for (what, cover) in covers {
            let model = try await enter()
            try await cover(model)
            try await link("nobody")
            XCTAssertEqual(app.places, [], what)
            XCTAssertNotNil(app.roomRequest, what)
            app.leave.cancel()
            app.dismissWarning()
            app.dropRequest()
        }
    }

    func testAnotherWorkspaceShowsItsListAtOnce() async throws {
        _ = try await enter()
        try await link("nobody", on: "b")
        XCTAssertEqual(app.selectedAccount?.id, "b")
        XCTAssertNil(app.navigator.path)
    }

    /// A page of the workspace under "Add a workspace" was left for it.
    func testALinkLeadsOutOfAddAWorkspace() async throws {
        app.openAddServer()
        try await link("nobody")
        XCTAssertEqual(app.screen, .home(id: "a"))
        XCTAssertEqual(app.places, [])
    }
}
