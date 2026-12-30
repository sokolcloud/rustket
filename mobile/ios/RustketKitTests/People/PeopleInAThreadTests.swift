import RustketCore
import XCTest

@testable import RustketKit

private typealias P = PeopleRecords

/// A card and a report over the page of a thread, whose room lies under it.
@MainActor
final class PeopleInAThreadTests: ThreadTestCase {
    private var people: People { app.accounts[0].people }

    private func card(in page: Page, _ shown: UserCard) async throws -> CardModel {
        a.people.shows(shown)
        app.openCard(ofAuthor: "u-bob", in: page.model)
        let card = try XCTUnwrap(people.card)
        try await waitUntil("read") { card.person != nil && !card.isReading }
        return card
    }

    func testACardLiesOverThePageOnTopAndGoesWithIt() async throws {
        let under = try await enterRoom()
        let thread = try await enterThread(from: under)
        app.openCard(ofAuthor: "u-bob", in: under.model)
        XCTAssertNil(people.over, "from the page underneath")
        _ = try await card(in: thread, P.card())
        XCTAssertEqual(a.people.calls, [.card(.id(userId: "u-bob"), "general")])
        back()
        XCTAssertNil(people.over)
        isAt(Self.general)
        _ = try await card(in: under, P.card())
        XCTAssertNotNil(people.over)
    }

    /// By the handle of the page, and told with the room's name once that page is not on top.
    func testAnActionFromAThread() async throws {
        let thread = try await enterThread(from: try await enterRoom())
        for isLeft in [false, true] {
            let gate = Gate()
            thread.room.people.onMember { _ in
                await gate.pass()
                throw FfiError.NotConnected
            }
            let card = try await card(in: thread, P.card(member: P.everything))
            let before = thread.room.people.deeds.count
            card.choose(.ignore)
            try await waitUntil("asked") { thread.room.people.deeds.count == before + 1 }
            if isLeft { back() } else { people.dismiss(card.number) }
            gate.open()
            try await waitUntil("told") { app.messages.current != nil }
            let told = messages()
            XCTAssertEqual(told.count, 1)
            let named = L10n.mobile_notice_in_room(room: "", text: L10n.mobile_admin_not_connected).key
            XCTAssertEqual(told.first?.key, isLeft ? named : L10n.mobile_admin_not_connected.key)
        }
    }

    func testMessageFromAThreadOpensOverItOrGoesBackToTheRoom() async throws {
        let thread = try await enterThread(from: try await enterRoom())
        app.write(to: try await card(in: thread, P.card(direct: "random")))
        try await waitUntil("open") { app.places.count == 3 }
        isAt(Self.general, Self.thread, Chat(rid: "random"))
        back()
        app.write(to: try await card(in: thread, P.card(direct: "general")))
        try await waitUntil("back") { app.places.count == 1 }
        isAt(Self.general)
    }

    func testAReportOfAReply() async throws {
        let thread = try await enterThread(from: try await enterRoom())
        app.report(message: "r2", in: thread.model)
        let report = try XCTUnwrap(people.report)
        _ = report.edit("Spam")
        report.send()
        try await waitUntil("sent") { people.over == nil }
        XCTAssertEqual(thread.room.people.deeds, [.reportMessage("r2")])
        XCTAssertEqual(messages().map(\.key), [L10n.room_timeline_reported.key])
        isAt(Self.general, Self.thread)
    }
}
