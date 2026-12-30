import RustketCore
import XCTest

@testable import RustketKit

private typealias P = PeopleRecords

/// "Message" on a card: the only way of the app to a direct message with a person.
@MainActor
final class PersonMessageTests: PeopleTestCase {
    private func rooms(_ rids: String...) -> [HomePlace] { rids.map { .room(rid: $0) } }

    func testMessageOpensTheDirectMessageOverTheRoom() async throws {
        let card = try await shown(P.card(direct: "random"))
        app.write(to: card)
        XCTAssertNil(people.over, "the card goes first")
        app.write(to: card)
        try await waitUntil("open") { app.places == rooms("general", "random") }
        XCTAssertEqual(asked.deeds, [])
        XCTAssertEqual(a.targets, [])
        // From there back to the first one, which is on the path already.
        let random = try XCTUnwrap(app.room("random"))
        try await waitUntil("its timeline") { random.phase == .open }
        asked.shows(P.card(direct: "general"))
        app.openCard(ofAuthor: "u-bob", in: random)
        try await waitUntil("read") { self.card?.person != nil }
        app.write(to: try XCTUnwrap(self.card))
        try await waitUntil("back") { app.places == rooms("general") }
        XCTAssertTrue(app.room("general") === model)
    }

    func testWithoutADirectMessageItAsksByUserNameOnce() async throws {
        let gate = Gate()
        asked.onOpen { _ in
            await gate.pass()
            return Records.timeline(rid: "d-bob")
        }
        let card = try await shown(P.card())
        app.write(to: card)
        app.write(to: card)
        try await waitUntil("asked") { !asked.deeds.isEmpty }
        XCTAssertTrue(app.isOnTheWay)
        XCTAssertEqual(app.places, rooms("general"))
        gate.open()
        try await waitUntil("open") { app.places == rooms("general", "d-bob") }
        XCTAssertFalse(app.isOnTheWay)
        XCTAssertEqual(asked.deeds, [.open("bob")])
        XCTAssertEqual(a.targets, [], "never as a link does")
        let opened = try XCTUnwrap(app.room("d-bob"))
        try await waitUntil("its timeline") { opened.phase == .open }
    }

    func testALateOneOpensNothingAndIsLetGo() async throws {
        for (index, (what, way)) in leaves.enumerated() {
            let gate = Gate()
            asked.onOpen { _ in
                await gate.pass()
                return Records.timeline(rid: "d-bob")
            }
            let card = try await shown(P.card())
            let before = asked.deeds.count
            app.write(to: card)
            try await waitUntil("\(what): asked") { asked.deeds.count == before + 1 }
            way()
            let places = app.places
            gate.open()
            try await waitUntil("\(what): let go") {
                let late = a.opened.filter { $0.rid() == "d-bob" }
                return late.count == index + 1 && late.allSatisfy { $0.count("detach") == 1 }
            }
            XCTAssertEqual(app.places, places, what)
            XCTAssertNil(app.messages.current, what)
            try await back()
        }
    }

    func testARefusedOneSaysWhy() async throws {
        let ends: [(FfiError, LocalizedText)] = [
            (.Refused(refusal: .other), L10n.mobile_find_unknown_user),
            (.InvalidArgument(reason: "x"), L10n.directory_open_failed),
            (.NotConnected, Sentences.inRoom(FfiError.NotConnected)),
        ]
        for (error, sentence) in ends {
            asked.onOpen { _ in throw error }
            app.write(to: try await shown(P.card()))
            let words = try await told()
            XCTAssertEqual(words, sentence)
            XCTAssertEqual(app.places, rooms("general"))
            XCTAssertFalse(app.isOnTheWay)
        }
        failures = ends.count
    }

    func testOnesOwnCardHasNoMessage() async throws {
        let card = try await shown(P.card(isMe: true))
        app.write(to: card)
        XCTAssertNotNil(people.card)
        XCTAssertEqual(asked.deeds, [])
        XCTAssertFalse(card.rows.contains(.message))
    }

    /// The newer one counts, whichever room comes first.
    func testTwoWhoseRoomsComeTheOtherWayRound() async throws {
        let (one, two) = (Gate(), Gate())
        asked.onOpen { name in
            await (name == "one" ? one : two).pass()
            return Records.timeline(rid: "d-" + name)
        }
        for (index, name) in ["one", "two"].enumerated() {
            app.write(to: try await shown(P.card("u-" + name, username: name)))
            try await waitUntil("asked") { asked.deeds.count == index + 1 }
        }
        two.open()
        try await waitUntil("open") { app.places == rooms("general", "d-two") }
        one.open()
        try await waitUntil("let go") { a.opened.contains { $0.rid() == "d-one" && $0.count("detach") == 1 } }
        try await settled()
        XCTAssertEqual(app.places, rooms("general", "d-two"))
        XCTAssertNil(app.messages.current)
    }

    /// A link from outside to a message of the room under the card.
    func testItEndsWhatALinkLooksForUnderTheCard() async throws {
        core.onLink { _ in .openRoom(serverId: "a", rid: "general", path: nil, messageId: "old") }
        for isAway in [false, true] {
            let (gate, seek) = (Gate(), Gate())
            asked.onOpen { _ in
                await gate.pass()
                return Records.timeline(rid: "d-bob")
            }
            room.onLocate { _ in
                await seek.pass()
                throw FfiError.Timeout
            }
            let card = try await shown(P.card())
            if isAway { await app.scene(.background)?.value }
            app.handleLink("rocketchat://x")
            try await waitUntil("looked for") { isAway ? app.roomRequest != nil : model.reading.seeks }
            XCTAssertTrue(people.card === card)
            app.write(to: card)
            XCTAssertNil(app.roomRequest)
            XCTAssertFalse(model.reading.seeks)
            if isAway { app.scene(.active) }
            gate.open()
            try await waitUntil("open") { app.places == rooms("general", "d-bob") }
            seek.open()
            try await settled()
            XCTAssertEqual(app.places, rooms("general", "d-bob"))
            try await back()
        }
    }
}
