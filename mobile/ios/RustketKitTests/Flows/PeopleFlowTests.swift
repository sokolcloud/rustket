import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// Cards, what is done from them, and reports through the real core, against the mock server's scene `people`: Maya,
/// signed in, owns the room "demo-people".
@MainActor
final class PeopleFlowTests: TimelineFlowTestCase {
    private var people: People { account.people }

    private func enterPeople(_ rid: String = "demo-people") async throws -> RoomModel {
        try await enter("people")
        try await live()
        return try await read(rid)
    }

    private func card(_ user: String, in room: RoomModel) async throws -> CardModel {
        phone.app.openCard(named: user, in: room)
        let card = try XCTUnwrap(people.card)
        try await waitUntil("a card", timeout: 30) { !card.isReading }
        return card
    }

    private func ended(_ card: CardModel) async throws {
        try await waitUntil("ended", timeout: 60) { card.underWay == nil && !card.isReading }
    }

    private func choose(_ action: MemberAction, _ card: CardModel) async throws {
        XCTAssertTrue(card.offers.contains { $0.action == action }, "\(action)")
        card.choose(action)
        if let question = card.question { card.answer(question.number, yes: true) }
        XCTAssertNotNil(card.underWay, "\(action)")
        try await ended(card)
    }

    private func offers(_ card: CardModel) -> [MemberAction] { card.offers.map(\.action) }

    private func told() async throws -> LocalizedText {
        try await waitUntil("told", timeout: 60) { phone.app.messages.current != nil }
        let message = try XCTUnwrap(phone.app.messages.current)
        phone.app.messages.close(message.id)
        return message.text
    }

    private func expect(_ beginning: String, _ count: Int, line: UInt = #line) {
        let lines = phone.log.lines.filter { $0.hasPrefix(beginning) }
        XCTAssertEqual(lines.count, count, line: line)
        phone.expectedLog += lines
    }

    func testTheCardOfEachKindOfPerson() async throws {
        let room = try await enterPeople()
        let roles = ["priya": "owner", "ines": "moderator", "leo": "leader"]
        for (user, role) in roles {
            let card = try await card(user, in: room)
            XCTAssertTrue(card.person?.roles.first?.id == role)
            XCTAssertTrue(card.rows.contains(.message) && card.rows.contains(.report))
        }
        let own = try await card("maya", in: room)
        XCTAssertEqual(own.person?.isMe, true)
        XCTAssertTrue(own.offers.allSatisfy { ![.mute, .remove, .ignore, .block].contains($0.action) })
        XCTAssertFalse(own.rows.contains(.message) || own.rows.contains(.report))
        let muted = try await card("tomas", in: room)
        XCTAssertTrue(offers(muted).contains(.unmute))
        let plain = try await card("nils", in: room)
        XCTAssertTrue(
            [.setOwner, .setModerator, .setLeader, .mute, .remove, .ignore, .block].allSatisfy(offers(plain).contains))
        // By the message of theirs, as the row gives it.
        let id = try XCTUnwrap(room.newest?.rows.first { $0.author.username == "leo" }?.author.userId)
        phone.app.openCard(ofAuthor: id, in: room)
        try await waitUntil("by id", timeout: 30) { people.card?.person != nil }
        XCTAssertTrue(people.card?.person?.username == "leo")
        let deeds = try await mock.members()
        XCTAssertEqual(deeds.count, 0)
        // Nothing of a card that is open and read is printed.
        checkNothingIsPrinted(try XCTUnwrap(people.card))
    }

    private func checkNothingIsPrinted(_ card: CardModel) {
        var printed = phone.log.lines.joined(separator: "\n")
        let values: [Any] = [card, people, people.over as Any, card.person as Any, card.offers]
        for value in values {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        let person = card.core
        let secrets = [person?.userId, person?.username, person?.name, person?.bio, person?.statusText]
        XCTAssertEqual(secrets.compactMap { $0 }.filter { !$0.isEmpty && printed.contains($0) }.count, 0)
    }

    func testARoleIsGivenAndTaken() async throws {
        let room = try await enterPeople()
        let card = try await card("nils", in: room)
        try await choose(.setModerator, card)
        XCTAssertEqual(card.said?.isError, false)
        XCTAssertTrue(offers(card).contains(.removeModerator))
        XCTAssertTrue(card.person?.roles.contains { $0.id == "moderator" } ?? false)
        try await choose(.removeModerator, card)
        XCTAssertTrue(offers(card).contains(.setModerator))
        XCTAssertNil(phone.app.messages.current)
        let deeds = try await mock.members()
        XCTAssertEqual(deeds.map(\.done), [true, true])
    }

    func testIgnoringCollapsesByTheCoresRows() async throws {
        let room = try await enterPeople()
        let card = try await card("sam", in: room)
        try await choose(.ignore, card)
        XCTAssertTrue(offers(card).contains(.unignore))
        try await waitUntil("collapsed", timeout: 30) {
            room.newest?.rows.contains { $0.author.username == "sam" && $0.collapsed != nil } ?? false
        }
        let deeds = try await mock.members()
        XCTAssertEqual(deeds.map(\.what), ["ignoreUser"])
        XCTAssertEqual(deeds.map(\.on), [true])
    }

    /// With a direct message, and without one: that one is made, and hidden again.
    func testABlockFromARoom() async throws {
        let room = try await enterPeople()
        let leo = try await card("leo", in: room)
        try await choose(.block, leo)
        XCTAssertEqual(leo.said?.text.key, L10n.mobile_block_done_here(user: "").key)
        XCTAssertTrue(offers(leo).contains(.unblock))
        var deeds = try await mock.members()
        XCTAssertEqual(deeds.map(\.what), ["ignoreUser", "blockUser"])
        let sam = try await card("sam", in: room)
        try await choose(.block, sam)
        XCTAssertTrue(offers(sam).contains(.unblock))
        deeds = try await mock.members()
        XCTAssertEqual(deeds.dropFirst(2).map(\.what), ["ignoreUser", "create", "blockUser", "hide"])
        XCTAssertEqual(deeds.compactMap(\.made), [true])
        XCTAssertTrue(deeds.allSatisfy(\.done))
    }

    func testABlockThatEndsHalfWayAndIsAskedAgain() async throws {
        let room = try await enterPeople()
        let card = try await card("sam", in: room)
        try await mock.answer(.block, .refused)
        try await choose(.block, card)
        XCTAssertEqual(card.said?.isError, true)
        XCTAssertEqual(card.said?.text.key, L10n.mobile_block_half(user: "", why: L10n.moderation_block).key)
        XCTAssertTrue(offers(card).contains(.block))
        var deeds = try await mock.members()
        XCTAssertEqual(deeds.map(\.what), ["ignoreUser", "create", "blockUser"])
        try await mock.answer(.block, .ok)
        try await choose(.block, card)
        XCTAssertEqual(card.said?.isError, false)
        XCTAssertTrue(offers(card).contains(.unblock))
        deeds = try await mock.members()
        XCTAssertEqual(deeds.dropFirst(3).map(\.what), ["blockUser", "hide"])
        expect("block ended half-way", 1)
    }

    func testMessageMakesADirectMessageOnlyWhereThereIsNone() async throws {
        let room = try await enterPeople()
        phone.app.write(to: try await card("priya", in: room))
        try await waitUntil("the old one", timeout: 30) { phone.app.places.count == 2 }
        var deeds = try await mock.members()
        XCTAssertEqual(deeds.count, 0)
        phone.app.setPath([.room(rid: "demo-people")], for: account.id)
        phone.app.write(to: try await card("sam", in: room))
        try await waitUntil("a new one", timeout: 30) { phone.app.places.count == 2 }
        deeds = try await mock.members()
        XCTAssertEqual(deeds.map(\.what), ["create"])
        XCTAssertEqual(deeds.map(\.made), [true])
        XCTAssertTrue(phone.app.places.last == .room(rid: "demo-dm-sam"))
        let opened = try XCTUnwrap(phone.app.room("demo-dm-sam"))
        try await waitUntil("its timeline", timeout: 30) { opened.phase == .open }
    }

    // Reports

    /// So many reports have reached the server.
    private func came(_ count: Int) async throws {
        let end = Date().addingTimeInterval(30)
        while try await mock.reports().count < count {
            guard Date() < end else { throw TimedOut(what: "a report") }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
    }

    private func send(_ open: () -> Void) async throws -> ReportModel {
        open()
        let report = try XCTUnwrap(people.report)
        report.edit("It is not true.")
        report.send()
        try await waitUntil("ended", timeout: 60) { !report.isSending }
        return report
    }

    func testAMessageAndAPersonAreReportedOnce() async throws {
        let room = try await enterPeople()
        let message = "demo-people-leo"
        _ = try await send { phone.app.report(message: message, in: room) }
        var sentence = try await told()
        XCTAssertEqual(sentence, L10n.room_timeline_reported)
        _ = try await send { phone.app.report(authorOf: message, in: room) }
        sentence = try await told()
        XCTAssertEqual(sentence, L10n.moderation_user_reported)
        let card = try await card("leo", in: room)
        _ = try await send { phone.app.report(from: card) }
        sentence = try await told()
        XCTAssertEqual(sentence, L10n.moderation_user_reported)
        XCTAssertNil(people.over)
        let reports = try await mock.reports()
        XCTAssertEqual(reports.map(\.what), ["message", "user", "user"])
        XCTAssertTrue(reports.allSatisfy { $0.done && $0.length == 15 })
    }

    func testEachEndOfAReportThatIsNotSent() async throws {
        let room = try await enterPeople()
        let ends: [(MockServer.Answer, isUnsure: Bool, done: Bool)] = [
            (.refused, false, false), (.limit, false, false), (.cut, true, false), (.lost, true, true),
        ]
        var count = 0
        for ofPerson in [false, true] {
            for (how, isUnsure, done) in ends {
                let what = "\(ofPerson ? "a person" : "a message"), \(how.rawValue)"
                let card = ofPerson ? try await card("leo", in: room) : nil
                try await mock.answer(.report, how)
                let report = try await send {
                    guard let card else { return phone.app.report(message: "demo-people-leo", in: room) }
                    phone.app.report(from: card)
                }
                count += 1
                XCTAssertEqual(report.said?.isUnsure, isUnsure, what)
                XCTAssertFalse(report.text.isEmpty, what)
                let reports = try await mock.reports()
                XCTAssertEqual(reports.count, count, "\(what): once")
                XCTAssertEqual(reports.last?.done, done, what)
                XCTAssertEqual(reports.last?.what, ofPerson ? "user" : "message", what)
                people.dismiss(report.number)
                XCTAssertNil(phone.app.messages.current, what)
            }
        }
        try await mock.answer(.report, .ok)
        expect("report not sent", count)
    }

    /// The room is left while the report is held: it is sent all the same, and said with the name of the room.
    func testAReportWhoseSheetGoesOnItsWay() async throws {
        let room = try await enterPeople()
        try await mock.answer(.report, .hold)
        phone.app.report(message: "demo-people-leo", in: room)
        let report = try XCTUnwrap(people.report)
        report.edit("It is not true.")
        report.send()
        phone.app.setPath([], for: account.id)
        XCTAssertNil(people.over)
        try await came(1)
        try await mock.answer(.report, .ok)
        let sentence = try await told()
        XCTAssertEqual(sentence.key, L10n.mobile_notice_in_room(room: "", text: sentence).key)
        XCTAssertEqual(sentence.nested("text"), L10n.room_timeline_reported.key)
        let reports = try await mock.reports()
        XCTAssertEqual(reports.map(\.done), [true])
    }
}
