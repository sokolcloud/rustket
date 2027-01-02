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
        let opening = room.openMenu(id)
        try await waitUntil("filled", timeout: 30) { opening.isWhole }
        return Array(opening.menu.groups.joined())
    }

    private func ended() async throws {
        try await waitUntil("answered", timeout: 60) { account.changes.count == 0 }
    }

    /// The mock has the emoji `:tea_time:`, a reaction of this row and a word of another.
    func testAnOwnEmojiIsFetchedOnceForAllThatShowIt() async throws {
        let room = try await enterChanges()
        let own: [String: Any] = [
            "type": "EMOJI", "value": ["type": "PLAIN_TEXT", "value": "tea_time"], "shortCode": "tea_time",
        ]
        let other = try await RestUser(mock.url, "maya", "2718281")
        let sent = try await other.send(
            "Time for :tea_time:", in: "demo-owner",
            parts: [["type": "PARAGRAPH", "value": [["type": "PLAIN_TEXT", "value": "Time for "], own]]])
        try await waitUntil("the message", timeout: 30) { room.view.item("m:\(sent)") != nil }
        func emoji(_ id: String) -> Set<EmojiLook> {
            guard case .message(let value)? = room.view.item("m:\(id)") else { return [] }
            return value.face(startsGroup: true).emoji
        }
        let (text, reactions) = (emoji(sent), emoji("demo-owner-leo"))
        XCTAssertEqual(text.count, 1)
        XCTAssertEqual(text == reactions, true)
        let look = try XCTUnwrap(text.first)
        let rows = [RowEmoji<Data>(), RowEmoji<Data>()]
        func shown(_ row: RowEmoji<Data>) -> PictureShown {
            row.look(look, inLargestText: false, from: phone.emojiPictures, server: account.id).shown
        }
        try await waitUntil("the picture", timeout: 30) {
            rows.map(shown) == [.bitmap, .bitmap]
        }
        try await mock.heard(1, "GET", "/emoji-custom/tea_time.png")
        // What it keeps goes with the others.
        phone.emojiPictures.emptyCache()
        XCTAssertEqual(phone.emojiPictures.wanted, 2)
        for row in rows { row.leave() }
        XCTAssertEqual(phone.emojiPictures.wanted, 0)
    }

    /// Each shows at its row only once it is so, and is asked for once.
    func testEachChangeIsMadeOnce() async throws {
        let room = try await enterChanges()
        let (leo, starred, sam) = ("demo-owner-leo", "demo-owner-starred", "demo-owner-sam")
        for one in room.picks(["🎉"], for: leo) { room.react(one, to: leo) }
        try await waitUntil("a reaction", timeout: 30) { mine(leo).count == 2 }
        // The row can show it before the answer is here, and a second tap until then counts for nothing. The page takes
        // the core's rows a moment later.
        try await ended()
        try await waitUntil("on the page", timeout: 30) { room.picks(["🎉"], for: leo).allSatisfy(\.isGiven) }
        for one in room.picks(["🎉"], for: leo) { room.react(one, to: leo) }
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
        phone.app.markUnread(id, in: room.chat)
        XCTAssertEqual(phone.app.places, [])
        try await mock.heard(1, "POST", "/api/v1/subscriptions.unread")
        try await waitUntil("answered", timeout: 30) { account.changes.count == 0 }
        // `detach` came first here, and waited in the handle.
        XCTAssertEqual(phone.core.calls.filter { ["unread", "detach"].contains($0) }, ["detach", "unread"])
        try await waitRow("unread", room.rid) { !$0.read }
        XCTAssertNil(phone.app.messages.current)
    }

    /// Left in one step with a reaction under way, under the setting "mark rooms as read when they are opened": nobody
    /// sees what comes then, and nothing of it is marked read.
    func testWhatComesAfterTheRoomWasLeftStaysUnread() async throws {
        let room = try await leaveWithAReaction()
        let before = try await mock.reads().count
        try await mock.message(in: room.rid, from: "leo", "Later words")
        try await waitRow("unread", room.rid) { $0.indicator.marked }
        try await quietWindow(1)
        let after = try await mock.reads().count
        XCTAssertEqual(after, before)
        XCTAssertEqual(rooms.shown.row(room.rid)?.indicator.marked, true)
        try await mock.answer(.react, .ok)
        try await ended()
    }

    /// The old handle is hidden before the new one is shown, and its detach comes long after that.
    func testARoomThatIsOpenedAgainAtOnceStaysVisible() async throws {
        let old = try await leaveWithAReaction()
        let room = try await read(old.rid)
        XCTAssertFalse(room === old)
        try await ScreenList(room).stand()
        let told = phone.core.calls.filter { ["visible", "hidden"].contains($0) }
        XCTAssertEqual(told, ["visible", "hidden", "visible"])
        let before = try await mock.reads().count
        try await mock.answer(.react, .ok)
        try await ended()
        let id = try await mock.message(in: room.rid, from: "leo", "Later words")
        try await waitUntil("it has come", timeout: 30) { messages(room).contains(id) }
        // Seen: the core marks it read by itself.
        for _ in 0..<300 where try await mock.reads().count == before { try await quietWindow(0.1) }
        let after = try await mock.reads().count
        XCTAssertGreaterThan(after, before)
    }

    private func leaveWithAReaction() async throws -> RoomModel {
        try await enter("changes")
        phone.marksOnOpen(true)
        try await live()
        let room = try await read("demo-owner")
        try await ScreenList(room).stand()
        try await quietWindow(0.5)
        try await mock.answer(.react, .hold)
        for one in room.picks(["🎉"], for: "demo-owner-leo") { room.react(one, to: "demo-owner-leo") }
        try await waitUntil("asked", timeout: 30) { phone.core.calls.contains("react") }
        phone.app.navigator.path = nil
        return room
    }

    /// Slow server: marked unread, opened again, which reads it, and marked unread again.
    func testMarkedUnreadTwiceStaysUnread() async throws {
        let room = try await enterChanges()
        let (rid, id) = (room.rid, "demo-owner-leo")
        try await ScreenList(room).stand()
        try await mock.answer(.unread, .hold)
        phone.app.markUnread(id, in: Chat(rid: rid))
        try await waitUntil("asked", timeout: 30) { phone.core.calls.contains("unread") }
        try await waitRow("unread", rid) { !$0.read }
        let again = try await read(rid)
        try await ScreenList(again).stand()
        try await quietWindow(1)
        phone.app.markUnread(id, in: Chat(rid: rid))
        try await waitUntil("asked again", timeout: 30) { phone.core.count("unread") == 2 }
        try await mock.answer(.unread, .ok)
        try await ended()
        try await quietWindow(1)
        try await waitRow("unread at the end", rid) { !$0.read }
        XCTAssertNil(phone.app.messages.current)
    }

    /// The server has it, and the timeline has not.
    func testADeletionOfWhatIsNotLoadedAsksNothingAndSaysSo() async throws {
        try await enter("changes")
        try await live()
        let room = try await read("demo-long")
        let id = "demo-long-h001"
        XCTAssertFalse(messages(room).contains(id))
        XCTAssertFalse(room.change(id, .delete, atMs: 1))
        let said = try await text()
        XCTAssertEqual(said, "Delete failed")
        let asked = try await mock.changes()
        XCTAssertEqual(asked.count, 0)
        XCTAssertNil(account.lastDone)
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
