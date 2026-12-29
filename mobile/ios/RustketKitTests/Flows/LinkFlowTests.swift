import RustketCore
import XCTest

@testable import RustketKit

/// The links and quotes of the mock server's scene `reading`, and the setting that marks a room by opening it. A
/// failure names no room and no message.
@MainActor
final class LinkFlowTests: TimelineFlowTestCase {
    /// Requests that would make a room or bring the person into one.
    private static let making = ["create", "join", "invite", "open", "addAll"]

    override func tearDown() async throws {
        if mock != nil {
            let paths = Set(try await mock.requests().map(\.path))
            for path in paths where !path.hasPrefix("/avatar/") {
                XCTAssertFalse(Self.making.contains { path.localizedCaseInsensitiveContains("." + $0) }, path)
            }
        }
        try await super.tearDown()
    }

    private func follow(_ message: String, in room: RoomModel) async -> Bool {
        await phone.app.follow(link: mock.url + message, in: room)
    }

    private static let far = "/channel/release-planning?msg=demo-long-h200"
    private static let outside = "/channel/guests?msg=demo-outside-h010"
    private static let missing = "/channel/release-planning?msg=demo-long-h999"
    private static let closed = "/group/leads?msg=demo-closed-h001"

    private func places(_ rids: String...) -> Bool { phone.app.places == rids.map { .room(rid: $0) } }

    private func said(_ text: LocalizedText, line: UInt = #line) async throws {
        try await waitUntil("the sentence", timeout: 30) { phone.app.messages.current != nil }
        XCTAssertTrue(phone.app.messages.current?.text == text, line: line)
        phone.closeMessages()
        XCTAssertFalse(phone.app.isOnTheWay, line: line)
    }

    /// The room is on top, and the list has gone to this message of it.
    private func arrived(at message: String, in rid: String) async throws -> (room: RoomModel, list: ScreenList) {
        let room = try XCTUnwrap(phone.app.room(rid), "no such room")
        room.draw(in: Records.setting())
        try await waitUntil("its lines", timeout: 30) { room.content == .lines && !room.savedRows }
        let list = ScreenList(room)
        try await list.stand()
        try await waitUntil("the way", timeout: 60) {
            list.lay()
            return room.reading.target != nil
        }
        try await list.go()
        XCTAssertTrue(list.shown.contains(message))
        XCTAssertTrue(room.reading.lit == TimelineLines.id(ofMessage: message))
        return (room, list)
    }

    /// The places of the loaded messages of the scene's long rooms, by their numbers.
    private func numbers(_ room: RoomModel) -> [Int] { messages(room).compactMap { Int($0.suffix(3)) } }

    // A message

    func testALinkToAnOldMessageOfAnotherRoom() async throws {
        try await start()
        let blocks = try await read("demo-blocks")
        let isForBrowser = await follow(Self.far, in: blocks)
        XCTAssertFalse(isForBrowser)
        XCTAssertTrue(places("demo-blocks", "demo-long"))
        let (room, list) = try await arrived(at: "demo-long-h200", in: "demo-long")
        // The pages up to it are whole: nothing is missing between it and the newest one.
        let numbers = numbers(room)
        XCTAssertEqual(numbers, Array((numbers.first ?? 0)...400))
        let newest = try XCTUnwrap(phone.core.timelines.last { $0.rid == room.rid })
        XCTAssertEqual(newest.reading, .firstUnread)
        XCTAssertTrue(newest.firstUnreadId == "demo-long-h280")
        XCTAssertNotNil(room.reading.toNewest)
        // The page of the newest messages was before the eyes, and this one: nothing between them is seen.
        try await quietWindow(0.5)
        XCTAssertEqual(phone.core.count("shown demo-long-h280"), 0)
        try await nothingWasMarked()
        room.reading.goToNewest()
        try await list.go()
        XCTAssertNil(room.reading.toNewest)
        XCTAssertNotNil(room.reading.bar)
        try await quietWindow(0.5)
        XCTAssertEqual(phone.core.count("shown demo-long-h280"), 0)
        try await nothingWasMarked()
    }

    private func nothingWasMarked(line: UInt = #line) async throws {
        let count = try await mock.reads().count
        XCTAssertEqual(count, 0, line: line)
    }

    /// The server answers while the app is away: the person comes back to the place that they left.
    func testAWayThatTheBackgroundEnds() async throws {
        try await start()
        let blocks = try await read("demo-blocks")
        for (asked, path, link) in [
            (MockServer.Asked.info, "rooms.info", Self.outside), (.message, "chat.getMessage", Self.far),
        ] {
            try await mock.answer(asked, .hold)
            let tap = Task { await follow(link, in: blocks) }
            try await mock.heard(1, "GET", "/api/v1/" + path)
            // The second link leads to a room of the list, whose page is there at once.
            let isFar = asked == .message
            await phone.app.scene(.background)?.value
            try await mock.answer(asked, .ok)
            _ = await tap.value
            phone.app.scene(.active)
            try await quietWindow(1)
            XCTAssertTrue(isFar ? places("demo-blocks", "demo-long") : places("demo-blocks"))
            XCTAssertFalse(phone.app.isOnTheWay)
            XCTAssertNil(phone.app.messages.current)
        }
    }

    func testTheQuotes() async throws {
        try await start()
        let blocks = try await read("demo-blocks")
        let list = ScreenList(blocks)
        try await list.stand()
        await phone.app.follow(quote: "demo-blocks-text", of: "demo-blocks-reply-here", in: blocks)
        XCTAssertTrue(places("demo-blocks"))
        try await waitUntil("the way", timeout: 30) { blocks.reading.target != nil }
        try await list.go()
        XCTAssertTrue(list.shown.contains("demo-blocks-text"))
        await phone.app.follow(quote: "demo-long-h280", of: "demo-blocks-reply", in: blocks)
        XCTAssertTrue(places("demo-blocks", "demo-long"))
        _ = try await arrived(at: "demo-long-h280", in: "demo-long")
        // This one is really seen.
        try await mock.heard(1, "POST", "/api/v1/subscriptions.read")
    }

    func testAMessageThatIsNotThere() async throws {
        phone.expectedLog = Array(repeating: "message not located: refused", count: 2)
        try await start()
        let blocks = try await read("demo-blocks")
        _ = await follow(Self.missing, in: blocks)
        XCTAssertTrue(places("demo-blocks", "demo-long"))
        try await said(L10n.mobile_show_not_found)
        XCTAssertTrue(places("demo-blocks", "demo-long"))
        phone.app.setPath([.room(rid: "demo-blocks")], for: account.id)
        await phone.app.follow(quote: "demo-blocks-h999", of: "demo-blocks-reply-here", in: blocks)
        try await said(L10n.mobile_show_quote_not_found)
        let isForBrowser = await phone.app.follow(link: "https://example.com/channel/x?msg=y", in: blocks)
        XCTAssertTrue(isForBrowser)
    }

    // A room that the list lacks

    func testAPreview() async throws {
        try await start()
        let blocks = try await read("demo-blocks")
        _ = await follow(Self.outside, in: blocks)
        XCTAssertTrue(places("demo-blocks", "demo-outside"))
        let (room, list) = try await arrived(at: "demo-outside-h010", in: "demo-outside")
        XCTAssertEqual(room.header?.send, .notJoined)
        XCTAssertNotNil(room.header?.join)
        XCTAssertNil(room.unreadable)
        XCTAssertNil(rooms.row("demo-outside"))
        list.toEnd()
        try await list.stand()
        // The list comes anew without it.
        let revision = rooms.latest.revision
        _ = try await mock.message(in: "demo-short", from: "leo", "Anything new?")
        try await waitUntil("another list", timeout: 30) { rooms.latest.revision > revision }
        XCTAssertTrue(places("demo-blocks", "demo-outside"))
        XCTAssertNil(phone.app.messages.current)
        XCTAssertEqual(phone.core.calls.filter { $0.hasPrefix("shown demo-outside") }.count, 0)
        try await nothingWasMarked()
        // Let go of, it leaves no trace.
        phone.app.setPath([], for: account.id)
        XCTAssertNil(rooms.row("demo-outside"))
        try await waitUntil("both let go of") { phone.core.count("detach") == 2 }
    }

    func testARoomThatNobodyIsShown() async throws {
        try await start()
        let blocks = try await read("demo-blocks")
        _ = await follow(Self.closed, in: blocks)
        try await said(L10n.mobile_link_room_not_found)
        XCTAssertTrue(places("demo-blocks"))
        // From outside: the room stays, and is the same.
        for link in ["rid=demo-closed", "path=direct/nobody"] {
            phone.app.handleLink("rocketchat://room?host=\(mock.url)&" + link)
            try await said(L10n.mobile_link_room_not_found)
            XCTAssertTrue(places("demo-blocks"))
            XCTAssertTrue(phone.app.room("demo-blocks") === blocks)
        }
        XCTAssertEqual(phone.core.count("detach"), 0)
    }

    func testALinkFromOutsideGoesOnToItsMessage() async throws {
        try await start()
        phone.app.handleLink("rocketchat://room?host=\(mock.url)&path=channel%2Fguests%3Fmsg%3Ddemo-outside-h010")
        try await waitUntil("the room", timeout: 30) { places("demo-outside") }
        _ = try await arrived(at: "demo-outside-h010", in: "demo-outside")
        XCTAssertNil(phone.app.messages.current)
    }

    private static let guests = "&path=channel%2Fguests"

    /// It lies under another page, and the core opens it by no id.
    func testALinkFromOutsideToAPreviewUnderAnotherPage() async throws {
        try await start()
        _ = await follow(Self.outside, in: try await read("demo-blocks"))
        let (outside, _) = try await arrived(at: "demo-outside-h010", in: "demo-outside")
        _ = await follow(Self.far, in: outside)
        XCTAssertTrue(places("demo-blocks", "demo-outside", "demo-long"))
        phone.app.handleLink("rocketchat://room?host=\(mock.url)&rid=demo-outside" + Self.guests)
        try await waitUntil("the room", timeout: 30) { places("demo-outside") }
        let room = try XCTUnwrap(phone.app.room("demo-outside"))
        room.draw(in: Records.setting())
        try await waitUntil("its lines", timeout: 30) { room.content == .lines && !room.savedRows }
        XCTAssertTrue(places("demo-outside"))
        XCTAssertNil(phone.app.messages.current)
    }

    /// The link names it by its path alone, which only the server knows.
    func testALinkFromOutsideToThePreviewOnTop() async throws {
        try await start()
        let link = "rocketchat://room?host=\(mock.url)" + Self.guests
        phone.app.handleLink(link)
        try await waitUntil("the room", timeout: 30) { places("demo-outside") }
        let room = try XCTUnwrap(phone.app.room("demo-outside"))
        phone.app.handleLink(link + "%3Fmsg%3Ddemo-outside-h010")
        try await waitUntil("the second handle is let go of", timeout: 30) { phone.core.count("detach") == 1 }
        XCTAssertTrue(phone.app.room("demo-outside") === room, "opened anew")
        _ = try await arrived(at: "demo-outside-h010", in: "demo-outside")
        XCTAssertNil(phone.app.messages.current)
    }

    /// The person goes away while the message of a link from outside is looked for: the way goes on when they are back.
    private func comesBack(to message: String, _ path: String, in rid: String, isOnTop: Bool = false) async throws {
        try await start()
        if isOnTop { _ = try await read(rid) }
        try await mock.answer(.message, .hold)
        // A page that comes first may hold the message, and then the server is not asked for it.
        try await mock.answer(.history, .hold)
        phone.app.handleLink("rocketchat://room?host=\(mock.url)&path=\(path)%3Fmsg%3D\(message)")
        try await mock.heard(1, "GET", "/api/v1/chat.getMessage")
        try await mock.answer(.history, .ok)
        XCTAssertTrue(places(rid))
        await phone.app.scene(.background)?.value
        XCTAssertFalse(phone.app.isOnTheWay)
        try await mock.answer(.message, .ok)
        try await quietWindow(0.5)
        XCTAssertEqual(phone.core.count("reveal"), 0)
        phone.app.scene(.active)
        let (room, _) = try await arrived(at: message, in: rid)
        XCTAssertTrue(places(rid))
        XCTAssertNil(phone.app.messages.current)
        // Once.
        await phone.app.scene(.background)?.value
        phone.app.scene(.active)
        try await quietWindow(0.5)
        XCTAssertFalse(phone.app.isOnTheWay)
        XCTAssertNil(room.reading.target)
    }

    func testBackToALinkIntoARoomOfTheList() async throws {
        try await comesBack(to: "demo-long-h200", "channel%2Frelease-planning", in: "demo-long")
    }

    func testBackToALinkIntoTheRoomOnTop() async throws {
        try await comesBack(to: "demo-long-h200", "channel%2Frelease-planning", in: "demo-long", isOnTop: true)
    }

    func testBackToALinkIntoARoomThatTheListLacks() async throws {
        try await comesBack(to: "demo-outside-h010", "channel%2Fguests", in: "demo-outside")
        XCTAssertEqual(phone.core.count("open"), 1)
    }

    /// Whoever scrolls there has given it up.
    func testAFingerEndsTheWayOfALinkFromOutside() async throws {
        try await start()
        try await mock.answer(.message, .hold)
        let path = "channel%2Frelease-planning%3Fmsg%3Ddemo-long-h200"
        phone.app.handleLink("rocketchat://room?host=\(mock.url)&path=" + path)
        try await mock.heard(1, "GET", "/api/v1/chat.getMessage")
        try XCTUnwrap(phone.app.room("demo-long")).reading.touched()
        await phone.app.scene(.background)?.value
        try await mock.answer(.message, .ok)
        phone.app.scene(.active)
        try await quietWindow(1)
        XCTAssertFalse(phone.app.isOnTheWay)
        XCTAssertEqual(phone.core.count("reveal"), 0)
    }

    // One after the other

    func testOfTwoTapsTheNewerCounts() async throws {
        try await start()
        let blocks = try await read("demo-blocks")
        try await mock.answer(.info, .hold)
        let app = phone.app!
        let (outside, far) = (mock.url + Self.outside, mock.url + Self.far)
        let older = Task { await app.follow(link: outside, in: blocks) }
        try await waitUntil("under way", timeout: 30) { app.isOnTheWay }
        try await heardInfo(1)
        let newer = Task { await app.follow(link: far, in: blocks) }
        try await waitUntil("the newer", timeout: 30) { places("demo-blocks", "demo-long") }
        try await mock.answer(.info, .ok)
        for tap in [older, newer] {
            let isForBrowser = await tap.value
            XCTAssertFalse(isForBrowser)
        }
        _ = try await arrived(at: "demo-long-h200", in: "demo-long")
        XCTAssertTrue(places("demo-blocks", "demo-long"))
        XCTAssertNil(app.messages.current)
        try await waitUntil("the older is let go of", timeout: 30) { phone.core.count("detach") == 1 }
    }

    private func heardInfo(_ times: Int) async throws {
        try await mock.heard(times, "GET", "/api/v1/rooms.info")
    }

    func testBackWhileTheRoomIsAskedFor() async throws {
        try await start()
        let blocks = try await read("demo-blocks")
        try await mock.answer(.info, .hold)
        let app = phone.app!
        let link = mock.url + Self.outside
        let tap = Task { await app.follow(link: link, in: blocks) }
        try await heardInfo(1)
        XCTAssertTrue(app.isOnTheWay)
        app.setPath([], for: account.id)
        XCTAssertFalse(app.isOnTheWay)
        try await mock.answer(.info, .ok)
        _ = await tap.value
        XCTAssertTrue(app.places.isEmpty)
        XCTAssertEqual(phone.core.count("open"), 2)
        XCTAssertEqual(phone.core.count("detach"), 2)
        XCTAssertNil(app.messages.current)
    }

    func testBackWhileTheMessageIsLookedFor() async throws {
        try await start()
        let blocks = try await read("demo-blocks")
        try await mock.answer(.message, .hold)
        _ = await follow(Self.far, in: blocks)
        try await mock.heard(1, "GET", "/api/v1/chat.getMessage")
        XCTAssertTrue(phone.app.isOnTheWay)
        phone.app.setPath([.room(rid: "demo-blocks")], for: account.id)
        XCTAssertFalse(phone.app.isOnTheWay)
        try await mock.answer(.message, .ok)
        try await quietWindow(0.5)
        XCTAssertEqual(phone.core.count("reveal"), 0)
        XCTAssertEqual(phone.core.count("detach"), 1)
        XCTAssertTrue(places("demo-blocks"))
        XCTAssertNil(phone.app.messages.current)
    }

    // The setting

    func testOpeningMarksOnlyWhileTheSettingIsOn() async throws {
        try await start()
        let rule = phone.app.readRule
        try await waitUntil("the setting") { rule.marksOnOpen == false }
        rule.set(marksOnOpen: true)
        let core = phone.core!
        try await waitUntil("saved") { core.markReadOnOpen() }
        // By opening alone: the first unread message is two pages above.
        let long = try await read("demo-long")
        XCTAssertEqual(long.content, .lines)
        var list = ScreenList(long)
        try await list.stand()
        try await mock.heard(1, "POST", "/api/v1/subscriptions.read")
        XCTAssertNil(list.index("demo-long-h280"))
        try await waitUntil("no bar", timeout: 30) { long.reading.bar == nil }
        rule.set(marksOnOpen: false)
        try await waitUntil("saved") { !core.markReadOnOpen() }
        phone.app.setPath([], for: account.id)
        let direct = try await read("demo-dm-priya")
        list = ScreenList(direct)
        try await list.stand()
        try await quietWindow(0.5)
        try await mock.heard(1, "POST", "/api/v1/subscriptions.read")
    }
}
