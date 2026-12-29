import RustketCore
import XCTest

@testable import RustketKit

/// The changes of a message through the real core.
@MainActor
final class ChangesFlowTests: TimelineFlowTestCase {
    private func enterChanges() async throws -> RoomModel {
        try await enter("changes")
        try await live()
        return try await read("demo-owner")
    }

    private func row(_ id: String) -> MessageRow? { phone.core.timelines.last?.rows.first { $0.id == id } }

    private func mine(_ id: String) -> [String] { row(id)?.reactions.filter(\.mine).map(\.key) ?? [] }

    private func asked(_ what: String, _ id: String) async throws -> [Bool] {
        try await mock.changes().filter { $0.what == what && $0.id == id }.map(\.done)
    }

    private func entries(_ id: String, _ room: RoomModel) async throws -> [MenuEntry] {
        let opening = room.menu(for: id)
        try await waitUntil("filled", timeout: 30) { opening.isWhole }
        return Array(opening.menu.groups.joined())
    }

    private func ended() async throws {
        try await waitUntil("answered", timeout: 60) { account.changes.count == 0 }
    }

    /// Each shows at its row only once it is so, and is asked for once.
    func testEachChangeIsMadeOnce() async throws {
        let room = try await enterChanges()
        let (leo, starred, sam) = ("demo-owner-leo", "demo-owner-starred", "demo-owner-sam")
        room.pick("🎉", for: leo)
        try await waitUntil("a reaction", timeout: 30) { mine(leo).count == 2 }
        room.pick("🎉", for: leo)
        try await waitUntil("taken back", timeout: 30) { mine(leo).count == 1 }
        XCTAssertTrue(room.change(sam, .pin(true)))
        XCTAssertTrue(room.change(sam, .star(true)))
        XCTAssertTrue(room.change(starred, .star(false)))
        try await ended()
        let menus = (try await entries(sam, room), try await entries(starred, room))
        XCTAssertTrue(menus.0.contains(.unstar) && menus.0.contains(.unpin))
        XCTAssertTrue(menus.1.contains(.star))
        XCTAssertTrue(room.change(sam, .delete))
        try await waitUntil("deleted", timeout: 30) { row(sam).map { $0.body == .removed } ?? true }
        try await ended()
        XCTAssertNil(phone.app.messages.current)
        let all = try await mock.changes()
        XCTAssertEqual(all.filter(\.done).count, all.count)
        XCTAssertEqual(
            all.map(\.what).sorted(),
            ["delete", "pinMessage", "react", "react", "starMessage", "unStarMessage"])
    }

    /// What the server did and did not say is told as unknown, what it refused with why: neither is asked for again.
    func testAnAnswerThatIsLostAndOneThatRefuses() async throws {
        let room = try await enterChanges()
        let leo = "demo-owner-leo"
        try await mock.answer(.star, .lost)
        XCTAssertTrue(room.change(leo, .star(true)))
        try await waitUntil("asked", timeout: 30) { account.changes.count == 1 }
        let lost = try await text()
        XCTAssertEqual(lost, "Star: The server did not confirm this. It may have been done all the same.")
        try await mock.answer(.star, .ok)
        try await mock.answer(.pin, .refused)
        XCTAssertTrue(room.change(leo, .pin(true)))
        let refused = try await text()
        XCTAssertTrue(refused.hasPrefix("Pin: "))
        XCTAssertFalse(refused.contains("may have been"))
        try await ended()
        let (stars, pins) = (try await asked("starMessage", leo), try await asked("pinMessage", leo))
        XCTAssertEqual(stars, [true])
        XCTAssertEqual(pins, [false])
        XCTAssertEqual(phone.log.lines.filter { $0.hasPrefix("message not changed") }.count, 2)
        phone.expectedLog = phone.log.lines.filter { $0.hasPrefix("message not changed") }
    }

    private func text() async throws -> String {
        try await waitUntil("told", timeout: 30) { phone.app.messages.current != nil }
        let message = try XCTUnwrap(phone.app.messages.current)
        phone.app.messages.close(message.id)
        return Texts.english.resolve(message.text)
    }

    /// The page goes in the same step in which the choice was made: the core takes the call all the same.
    func testMarkUnreadGoesOutAfterThePageHasGone() async throws {
        try await start()
        let room = try await read("demo-long")
        let id = try XCTUnwrap(messages(room).last)
        phone.app.markUnread(id, in: room.rid)
        XCTAssertEqual(phone.app.places, [])
        try await mock.heard(1, "POST", "/api/v1/subscriptions.unread")
        try await waitUntil("answered", timeout: 30) { account.changes.count == 0 }
        // `detach` came first here, and waited in the handle.
        XCTAssertEqual(phone.core.calls.filter { ["unread", "detach"].contains($0) }, ["detach", "unread"])
        try await waitRow("unread", room.rid) { !$0.read }
        XCTAssertNil(phone.app.messages.current)
    }

    /// What the core lists for a message of somebody else, without the network.
    func testTheMenuOfARealMessage() async throws {
        try await start()
        let room = try await read("demo-long")
        let id = try XCTUnwrap(messages(room).last)
        let entries = try await entries(id, room)
        for entry in [MenuEntry.quote, .copyText, .selectText, .copyLink, .markUnread] {
            XCTAssertEqual(entries.filter { $0 == entry }.count, 1, "\(entry)")
        }
        var links = 0
        room.copyLink(id) { _ in links += 1 }
        try await waitUntil("the link", timeout: 30) { links == 1 }
        room.showWho(id)
        let who = try XCTUnwrap(room.who)
        try await waitUntil("who", timeout: 30) { who.phase != .loading }
        XCTAssertEqual(who.phase, .ready([], more: 0))
    }
}
