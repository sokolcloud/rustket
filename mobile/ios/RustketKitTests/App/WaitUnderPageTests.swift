import RustketCore
import XCTest

@testable import RustketKit

/// The room of a link is looked for while the page that was open stays: what shows of that, and what ends it.
@MainActor
final class WaitUnderPageTests: WritingAppTestCase {
    private var revision: UInt64 = 10

    private var general: HomePlace { .room(rid: "general") }
    private var outside: HomePlace { .room(rid: "outside") }

    private func link(_ rid: String?, path: String? = nil, message: String? = nil) async throws {
        core.onLink { _ in .openRoom(serverId: "a", rid: rid, path: path, messageId: message) }
        app.handleLink("rocketchat://x")
        try await waitUntil("the answer") { app.answered == app.links }
    }

    /// In "general", with a message, one that did not go out, a quote and a text in the field.
    private func enter() async throws -> RoomModel {
        let row = Records.message("m1", at: 1000, body: RowRecords.plain("words"))
        let model = try await open(row, failed("old")).model
        model.draw(in: Records.setting())
        try await waitUntil("drawn") { model.view.lines.contains { $0.id == "m:old" } }
        let composer = model.writing.composer
        if composer.text.isEmpty { composer.typed("whole", base: composer.version) }
        return model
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

    private func publish(_ connection: Connection) async throws {
        revision += 1
        let next = revision
        a.set(Records.state(next, id: "a", phase: .signedIn, connection: connection, user: "alice"))
        try a.publish()
        try await waitUntil("the state") { app.accounts[0].state.revision == next }
    }

    private func isCalm() async throws {
        try await waitUntil("the moment") { clock.waits.contains(.seconds(1)) }
        clock.advance(by: .seconds(1))
    }

    /// The server answers when the gate opens.
    private func holdTheServer() -> Gate {
        let gate = Gate()
        a.onTarget { _ in
            await gate.pass()
            return Records.timeline(rid: "outside", send: .notJoined)
        }
        return gate
    }

    // The thin line

    func testTheLineShowsWhileAPageWaits() async throws {
        let gate = holdTheServer()
        for place in [general, .account] {
            app.setPath([], for: "a")
            app.open(place)
            XCTAssertFalse(app.isOnTheWay)
            var numbers = [app.wayNumber]
            for rid in ["nobody", "outside"] {
                try await link(rid)
                XCTAssertTrue(app.isOnTheWay)
                numbers.append(app.wayNumber)
            }
            XCTAssertEqual(Set(numbers).count, 3, "a wait without a number of its own")
            app.dropRequest()
            XCTAssertFalse(app.isOnTheWay)
        }
        // The way that comes of a wait is the same one to the ear.
        try await link("outside", message: "m1")
        let number = app.wayNumber
        let before = a.targets.count
        try await isCalm()
        try await waitUntil("asked") { a.targets.count == before + 1 }
        XCTAssertTrue(app.isOnTheWay)
        XCTAssertEqual(app.wayNumber, number)
        gate.open()
        try await waitUntil("the room") { app.places == [outside] }
        XCTAssertEqual(app.wayNumber, number)
    }

    /// Of a wait that was dropped it is not taken over.
    func testAWayAfterADroppedWaitHasItsOwnNumber() async throws {
        let model = try await enter()
        try await link("outside")
        let number = app.wayNumber
        a.onLink { _ in LinkTarget(target: .room(rid: "general"), messageId: "m1") }
        _ = await app.follow(link: "https://a.example.com/x", in: model)
        XCTAssertNotEqual(app.wayNumber, number)
    }

    func testOverTheRoomsNoLineShows() async throws {
        try await link("nobody")
        XCTAssertNotNil(app.roomRequest)
        XCTAssertFalse(app.isOnTheWay)
        app.dropRequest()
        // The page goes by itself.
        _ = try await enter()
        try await link("nobody")
        XCTAssertTrue(app.isOnTheWay)
        app.leaveGoneRoom("general", of: "a", hasEnded: true)
        XCTAssertNotNil(app.roomRequest)
        XCTAssertFalse(app.isOnTheWay)
    }

    // What the person does

    private static let acts: [(String, @MainActor (RoomModel) -> Void)] = [
        ("typing", { $0.writing.composer.typed("whole t", base: $0.writing.composer.version) }),
        (
            "a word that is being composed",
            { $0.writing.composer.typed("whole", base: $0.writing.composer.version, withWord: "whole w") }
        ),
        ("sending", { $0.writing.composer.send("whole", base: $0.writing.composer.version, seen: []) }),
        ("Retry", { $0.writing.retry("old") }),
        ("Discard", { $0.writing.discard("old") }),
        ("the yes", { $0.writing.agree(.roomOff) }),
        ("Quote", { _ = $0.quote("m1") }),
        ("the menu", { $0.reading.menu(isOpen: true) }),
        ("Select text", { $0.selectText("m1") }),
        ("a reaction", { $0.change("m1", .react(key: "👍", emoji: "👍", on: true)) }),
        ("who reacted", { $0.showWho("m1") }),
        ("the menu's sheet", { _ = $0.openMenu("m1") }),
    ]

    func testWhoeverGoesOnInTheRoomEndsIt() async throws {
        for isAsked in [false, true] {
            for (what, act) in Self.acts {
                let gate = holdTheServer()
                let model = try await enter()
                try await link("outside")
                if isAsked {
                    let before = a.targets.count
                    try await isCalm()
                    try await waitUntil("asked") { a.targets.count == before + 1 }
                }
                XCTAssertTrue(app.isOnTheWay, what)
                act(model)
                XCTAssertNil(app.roomRequest, what)
                XCTAssertFalse(app.isOnTheWay, what)
                gate.open()
                if isAsked {
                    try await waitUntil("let go of") {
                        a.opened.last?.rid() == "outside" && a.opened.last?.count("detach") == 1
                    }
                }
                try await publish("general", "random", "outside")
                XCTAssertEqual(app.places, [general], what)
                XCTAssertTrue(app.room("general") === model, what)
                XCTAssertNil(app.messages.current, what)
                // Another process, with nothing of this one.
                try await closeInTime(app)
                try await start()
            }
        }
    }

    func testAQuoteThatIsTakenAwayEndsIt() async throws {
        let model = try await enter()
        model.quote("m1")
        try await link("outside")
        model.writing.composer.removeQuote("m1")
        XCTAssertNil(app.roomRequest)
    }

    func testTypingInAnEditEndsIt() async throws {
        let edit = try await enter().writing.edit
        edit.restore([KeptTexts.Edit(message: "m1", base: "words", text: "half")])
        try await link("outside")
        XCTAssertNotNil(app.roomRequest)
        edit.typed("half a", base: edit.version, withWord: nil)
        XCTAssertNil(app.roomRequest)
    }

    /// Nor does what the app does itself.
    func testAFingerOnTheListDoesNotEndIt() async throws {
        let (model, room) = try await open(Records.message("m1", at: 1000, body: RowRecords.plain("words")))
        let composer = model.writing.composer
        let refusal = hold(room, .NotConnected)
        composer.typed("sent", base: composer.version)
        composer.send("sent", base: composer.version, seen: [])
        composer.typed("half", base: composer.version, withWord: "half a")
        try await link("outside")
        model.reading.touched()
        _ = model.reading.moves()
        // The field tells again what stands there.
        composer.typed("half", base: composer.version, withWord: "half a")
        XCTAssertNotNil(app.roomRequest, "by a finger")
        refusal.open()
        try await waitUntil("it is back") { composer.text.contains("sent") }
        var written: (text: String, version: UInt64) = ("", 0)
        let field = FieldLink(composer) { written = ($0, $1) }
        field.typed(written.text, base: written.version)
        composer.restore(Written(text: "a draft", quotes: []))
        field.typed(written.text, base: written.version)
        model.reading.menu(isOpen: false)
        XCTAssertNotNil(app.roomRequest, "by the app")
        XCTAssertTrue(app.isOnTheWay)
    }

    /// A way that began in the room itself goes on, as ever.
    func testTypingDoesNotEndTheWayOfALinkInAMessage() async throws {
        let gate = holdTheServer()
        let model = try await enter()
        a.onLink { _ in LinkTarget(target: .room(rid: "outside"), messageId: "m1") }
        let app = app!
        let tap = Task { await app.follow(link: "https://a.example.com/x", in: model) }
        try await waitUntil("asked") { a.targets.count == 1 }
        model.writing.composer.typed("whole t", base: model.writing.composer.version)
        XCTAssertTrue(app.isOnTheWay)
        gate.open()
        _ = await tap.value
        XCTAssertEqual(app.places, [general, outside])
    }

    // Without a connection

    private var patience: Duration { .seconds(15) }

    func testWithoutAConnectionTheWaitUnderAPageEnds() async throws {
        _ = try await enter()
        try await publish(.offline)
        try await link("outside")
        try await waitUntil("the wait") { clock.waits.contains(patience) }
        clock.advance(by: patience - .milliseconds(1))
        try await quietWindow(0.05)
        XCTAssertNotNil(app.roomRequest)
        XCTAssertNil(app.messages.current)
        clock.advance(by: .milliseconds(1))
        try await waitUntil("given up") { app.roomRequest == nil }
        XCTAssertEqual(try said(), L10n.mobile_invite_not_connected)
        XCTAssertFalse(app.isOnTheWay)
        try await publish(.online)
        clock.advance(by: .seconds(60))
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(app.places, [general])
        XCTAssertEqual(a.targets.count, 0)
    }

    /// Only the time without a connection counts, and that from its beginning.
    func testWithAConnectionTheWaitGoesOn() async throws {
        let gate = holdTheServer()
        gate.open()
        _ = try await enter()
        try await publish(.offline)
        try await link("outside")
        try await waitUntil("the wait") { clock.waits.contains(patience) }
        clock.advance(by: .seconds(14))
        try await publish(.online)
        try await publish(.offline)
        try await waitUntil("the wait anew") { clock.waits.contains(patience) }
        clock.advance(by: .seconds(14))
        try await quietWindow(0.05)
        XCTAssertNotNil(app.roomRequest)
        try await publish(.online)
        try await isCalm()
        try await waitUntil("the room") { app.places == [outside] }
        XCTAssertNil(app.messages.current)
    }

    func testOverTheRoomsALinkWaitsWithoutAnEnd() async throws {
        try await publish(.offline)
        try await link("outside")
        clock.advance(by: .seconds(3600))
        try await quietWindow(0.05)
        XCTAssertNotNil(app.roomRequest)
        app.dropRequest()
        // The page has gone by itself.
        _ = try await enter()
        try await link("outside")
        try await waitUntil("the wait") { clock.waits.contains(patience) }
        app.leaveGoneRoom("general", of: "a", hasEnded: true)
        XCTAssertEqual(try said(), L10n.mobile_room_closed_gone)
        clock.advance(by: .seconds(3600))
        try await quietWindow(0.05)
        XCTAssertNotNil(app.roomRequest)
        XCTAssertNil(app.messages.current)
    }

    // A room that is open already, and that the list lacks

    /// It lies under another page: the server is asked for it.
    func testARoomUnderAnotherPageIsOpenedAnew() async throws {
        a.onOpen { rid in if rid == "outside" { throw FfiError.UnknownRoom } }
        holdTheServer().open()
        a.onLink { link in
            LinkTarget(target: .room(rid: link.hasSuffix("outside") ? "outside" : "random"), messageId: "m1")
        }
        _ = await app.follow(link: "https://a.example.com/outside", in: try await enter())
        _ = await app.follow(link: "https://a.example.com/random", in: try XCTUnwrap(app.room("outside")))
        XCTAssertEqual(app.places, [general, outside, .room(rid: "random")])
        try await link("outside")
        try await isCalm()
        try await waitUntil("the room") { app.places == [outside] }
        try await quietWindow(0.05)
        XCTAssertEqual(app.places, [outside])
        XCTAssertEqual(app.room("outside")?.phase, .open)
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(a.targets.count, 2)
    }

    /// It is on top, and only the server knows that the link means it.
    func testTheRoomOnTopStaysAsItIs() async throws {
        holdTheServer().open()
        try await link("outside")
        try await isCalm()
        try await waitUntil("the room") { app.places == [outside] }
        let model = try XCTUnwrap(app.room("outside"))
        try await link(nil, path: "channel/guests", message: "m7")
        try await isCalm()
        try await waitUntil("asked") { a.targets.count == 2 && !app.isOnTheWay }
        XCTAssertTrue(app.room("outside") === model)
        XCTAssertEqual(a.opened.map { $0.count("detach") }, [0, 1])
        try await waitUntil("its message") { a.opened.first?.count("reveal m7") == 1 }
    }
}
