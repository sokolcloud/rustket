import RustketCore
import XCTest

@testable import RustketKit

private typealias P = PeopleRecords

/// The card of a person: read, and never shown after it has gone.
@MainActor
final class CardModelTests: PeopleTestCase {
    func testACardIsLoadingThenShownWithTheRoomItWasAskedFor() async throws {
        let gate = Gate()
        asked.onCard { _ in
            await gate.pass()
            return P.card(name: "As the server says", member: P.everything)
        }
        app.openCard(ofAuthor: "u-bob", in: model)
        let card = try XCTUnwrap(card)
        XCTAssertTrue(card.isReading)
        XCTAssertNil(card.person)
        XCTAssertTrue(card.rows.isEmpty && card.offers.isEmpty)
        XCTAssertTrue(app.isRoomCovered)
        gate.open()
        try await waitUntil("shown") { card.person != nil }
        XCTAssertFalse(card.isReading)
        XCTAssertTrue(card.person?.name == "As the server says")
        XCTAssertEqual(asked.calls, [.card(.id(userId: "u-bob"), "general")])
        people.dismiss(card.number)
        XCTAssertNil(people.over)
        XCTAssertFalse(app.isRoomCovered)
    }

    func testACardIsAskedByUserNameForMentionsAndPartners() async throws {
        asked.shows(P.card())
        app.openCard(named: "leo", in: model)
        try await waitUntil("a mention") { card?.person != nil }
        app.openCard(named: "", in: model)
        app.openPartner(of: model)
        XCTAssertNil(model.partner, "a channel has none")
        XCTAssertEqual(asked.calls, [.card(.username(username: "leo"), "general")])
        let row = Records.row("general", name: "Priya Nair", roomName: "priya", kind: .direct)
        a.set(Records.list(9, loaded: true, Records.section("direct", row)))
        try a.observer?.onRoomList(
            list: Records.list(9, loaded: true, Records.section("direct", row)))
        try await waitUntil("a direct message") { model.partner != nil }
        app.openPartner(of: model)
        try await waitUntil("asked") { asked.cards == 2 }
        XCTAssertEqual(asked.calls.last, .card(.username(username: "priya"), "general"))
        // Several people, and one whose user name is not known.
        let others = [
            Records.row("general", roomName: "priya", kind: .groupDirect),
            Records.row("general", name: "Priya Nair", roomName: "", kind: .direct),
        ]
        for (index, row) in others.enumerated() {
            let next = Records.list(UInt64(10 + index), loaded: true, Records.section("direct", row))
            a.set(next)
            try a.observer?.onRoomList(list: next)
            try await waitUntil("the list") { app.accounts[0].rooms.latest.revision == next.revision }
            XCTAssertNil(model.partner, "case \(index)")
        }
    }

    func testNothingOfAPersonComesOverFilesThatAreChosen() async throws {
        asked.shows(P.card())
        func refuses(_ what: String) {
            app.openCard(ofAuthor: "u-bob", in: model)
            app.openCard(named: "bob", in: model)
            app.report(message: "m", in: model)
            app.report(authorOf: "m", in: model)
            XCTAssertNil(people.over, what)
        }
        XCTAssertEqual(model.sheet.expect(1, from: .clipboard).count, 1)
        refuses("the sheet")
        model.sheet.close()
        model.isUnderSystem = true
        refuses("a page of the system")
        model.isUnderSystem = false
        XCTAssertEqual(asked.cards, 0)
        app.openCard(ofAuthor: "u-bob", in: model)
        XCTAssertNotNil(card, "once they have gone")
        try await waitUntil("read") { card?.person != nil }
    }

    func testAnUnknownUserSaysSoWithoutRetry() async throws {
        app.openCard(ofAuthor: "u-bob", in: model)
        try await waitUntil("failed") { card?.failure != nil }
        failures = 1
        XCTAssertEqual(card?.failure?.text, L10n.mobile_card_unknown_user)
        XCTAssertEqual(card?.mayRetry, false)
        card?.retry()
        XCTAssertEqual(card?.isReading, false)
        XCTAssertEqual(asked.cards, 1)
    }

    func testAFailureOffersRetryAndALimitAfterItsTime() async throws {
        asked.onCard { _ in throw FfiError.RateLimited(retryAfterMs: 2000) }
        app.openCard(ofAuthor: "u-bob", in: model)
        let card = try XCTUnwrap(card)
        try await waitUntil("limited") { card.failure != nil }
        XCTAssertEqual(card.failure?.offersRetry, true)
        XCTAssertFalse(card.mayRetry)
        card.retry()
        XCTAssertFalse(card.isReading)
        try await waitUntil("waits") { clock.waits.contains(.milliseconds(2000)) }
        clock.advance(by: .milliseconds(1999))
        XCTAssertFalse(card.mayRetry)
        clock.advance(by: .milliseconds(1))
        try await waitUntil("may") { card.mayRetry }
        XCTAssertEqual(asked.cards, 1, "nothing is asked by itself")
        asked.onCard { _ in throw FfiError.NotConnected }
        card.retry()
        try await waitUntil("failed at once") { !card.isReading }
        XCTAssertTrue(card.mayRetry)
        asked.shows(P.card())
        card.retry()
        try await waitUntil("shown") { card.person != nil }
        XCTAssertNil(card.failure)
        failures = 2
    }

    /// Nothing of a card that has gone comes back, by whatever it went.
    func testALateAnswerIsNotShown() async throws {
        var ways = leaves
        ways.insert(("its button", { self.people.dismiss(self.card?.number ?? 0) }), at: 0)
        ways.append(("the question about a link", { self.app.handleLink("rocketchat://x") }))
        core.onLink { _ in .otherOrigin(serverId: "a", url: "http://a.example.com") }
        for (what, way) in ways {
            let gate = Gate()
            asked.onCard { _ in
                await gate.pass()
                return P.card()
            }
            app.openCard(ofAuthor: "u-bob", in: model)
            let card = try XCTUnwrap(card, what)
            way()
            try await waitUntil("\(what): gone") { people.over == nil }
            gate.open()
            try await waitUntil("\(what): answered") { people.calls.count == 0 }
            try await settled()
            XCTAssertNil(card.person, what)
            XCTAssertNil(people.over, what)
            XCTAssertFalse(card.takesTap || card.mayRetry, what)
            app.dismissWarning()
            try await back()
        }
    }

    /// The answers come the other way round.
    func testTheAnswerOfAnotherCardIsNotShown() async throws {
        let gates = [Gate(), Gate()]
        asked.onCard { who in
            let isFirst = who == .id(userId: "u-one")
            await gates[isFirst ? 0 : 1].pass()
            return P.card(isFirst ? "u-one" : "u-two", name: isFirst ? "One" : "Two")
        }
        app.openCard(ofAuthor: "u-one", in: model)
        let first = try XCTUnwrap(card)
        app.openCard(ofAuthor: "u-two", in: model)
        let second = try XCTUnwrap(card)
        XCTAssertGreaterThan(second.number, first.number)
        gates[1].open()
        try await waitUntil("the second") { second.person != nil }
        gates[0].open()
        try await waitUntil("both answered") { people.calls.count == 0 }
        try await settled()
        XCTAssertNil(first.person)
        XCTAssertTrue(card === second)
        XCTAssertTrue(second.person?.name == "Two")
        // The end of the first one's sheet.
        people.dismiss(first.number)
        XCTAssertTrue(card === second)
    }

    func testTheBackgroundClosesNothing() async throws {
        let gate = Gate()
        asked.onCard { _ in
            await gate.pass()
            return P.card()
        }
        app.openCard(ofAuthor: "u-bob", in: model)
        let card = try XCTUnwrap(card)
        await app.scene(.background)?.value
        XCTAssertTrue(self.card === card)
        gate.open()
        try await waitUntil("shown") { card.person != nil }
        app.scene(.active)
        XCTAssertTrue(self.card === card)
        try await waitUntil("in front") { a.observer != nil }
    }

    func testACardGoesWithTheSession() async throws {
        let card = try await shown(P.card(canReport: true))
        let state = Records.state(9, phase: .signedOut(reason: nil))
        a.set(state)
        try a.observer?.onState(state: state)
        try await waitUntil("signed out") { people.over == nil }
        XCTAssertFalse(card.takesTap)
        app.openCard(ofAuthor: "u-bob", in: model)
        XCTAssertNil(people.over)
    }

    /// One thing lies over a room, and a card takes the place of what is there.
    func testACardTakesThePlaceOfWhatLiesOverTheRoom() async throws {
        model.showWho("m")
        XCTAssertNotNil(model.over)
        _ = try await shown(P.card())
        XCTAssertNil(model.over)
        XCTAssertTrue(app.isRoomCovered)
        // Not of a room that is not on top.
        app.navigator.path = HomePath(server: "a", places: [.room(rid: "general"), .account])
        XCTAssertTrue(app.room("general") === model)
        app.openCard(ofAuthor: "u-bob", in: model)
        XCTAssertNil(people.over, "under another page")
        app.navigator.path = HomePath(server: "a", places: [.room(rid: "random")])
        app.openCard(ofAuthor: "u-bob", in: model)
        XCTAssertNil(people.over)
    }

    func testWhatIsHeardOfACard() async throws {
        let gate = Gate()
        asked.onCard { _ in
            await gate.pass()
            return P.card()
        }
        var heard: [TextLabel] = []
        app.openCard(ofAuthor: "u-bob", in: model)
        let card = try XCTUnwrap(card)
        card.seen { heard += $0 }
        gate.open()
        try await waitUntil("shown") { card.person != nil }
        XCTAssertTrue(heard == [.verbatim(text: "Bob")])
        // One that was read before its sheet has come up.
        let early = try await shown(P.card())
        heard = []
        early.seen { heard += $0 }
        XCTAssertTrue(heard == [.verbatim(text: "Bob")])
        asked.onCard { _ in throw FfiError.NotConnected }
        app.openCard(ofAuthor: "u-bob", in: model)
        self.card?.seen { heard += $0 }
        try await waitUntil("failed") { self.card?.failure != nil }
        failures = 1
        XCTAssertTrue(heard.last == .localized(text: Sentences.inRoom(FfiError.NotConnected)))
    }

    func testNothingOfACardIsPrinted() async throws {
        let card = try await shown(
            P.card(statusText: "secret words", bio: "secret words", member: P.everything, canReport: true))
        card.choose(.remove)
        var printed = ""
        let values: [Any] = [
            card, people, people.over as Any, card.person as Any, card.offers, card.question as Any,
            card.core.map(ReportAbout.person) as Any, card.place as Any, CardMessage.person("bob"),
            RoleChip(id: "bob", word: nil),
            MemberRules.end(.mute, "Bob", nil),
            CardLine(text: .init(key: "x", args: []), isError: true),
        ]
        for value in values {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        for secret in ["Bob", "bob", "secret words", "Lounge", "general"] {
            XCTAssertFalse(printed.contains(secret), "\(secret.count) characters")
        }
    }

    func testNoWayFromBeforeTakesACard() async throws {
        asked.shows(P.card())
        try await assertNoWayTakesIt {
            app.openCard(ofAuthor: "u-bob", in: model)
            return try XCTUnwrap(people.over)
        }
    }

    /// Nor does it come once that has gone.
    func testNothingIsLaidOverTheRoomUnderACardOrAReport() async throws {
        model.draw(in: Records.setting())
        try await waitUntil("drawn") { model.view.lines.contains { $0.id == "m:m" } }
        let ways: [(String, @MainActor (RoomModel) -> Void)] = [
            ("the text", { $0.selectText("m") }), ("the menu", { $0.showMenu("m") }),
            ("the picker", { $0.showPicker("m") }), ("who reacted", { $0.showWho("m") }),
            ("the question", { $0.askDelete("m") }),
        ]
        asked.shows(P.card())
        for (what, way) in ways {
            for isCard in [true, false] {
                if isCard { app.openCard(ofAuthor: "u-bob", in: model) } else { app.report(message: "m", in: model) }
                let over = try XCTUnwrap(people.over, what)
                way(model)
                XCTAssertNil(model.over, what)
                XCTAssertEqual(people.over?.number, over.number, what)
                people.dismiss(over.number)
                XCTAssertNil(model.over, what)
            }
            way(model)
            XCTAssertNotNil(model.over, what)
            model.closeOver()
        }
        try await waitUntil("answered") { people.calls.count == 0 }
    }

    /// The core of the account ends only after it.
    func testTheAppsEndWaitsForACard() async throws {
        let gate = Gate()
        asked.onCard { _ in
            await gate.pass()
            return P.card()
        }
        app.openCard(ofAuthor: "u-bob", in: model)
        try await waitUntil("asked") { asked.cards == 1 }
        try await assertTheEndWaits(gate)
    }
}
