import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The search, the choices of the display and the links to rooms, against the mock server.
@MainActor
final class FindFlowTests: RoomFlowTestCase {
    private var ids: [String] { rooms.shown.items.map(\.id) }

    /// The texts that the lists which came were made for, without repetitions.
    private var filters: [String] {
        phone.core.lists.reduce(into: []) { if $0.last != $1.filter { $0.append($1.filter) } }
    }

    private func search(_ text: String) {
        rooms.openSearch()
        rooms.type(text)
    }

    private func answered() async throws {
        try await waitUntil("the answer", timeout: 30) { [.rooms, .nothingFound].contains(rooms.content) }
    }

    // The search

    func testTheSearchFindsInCyrillicWhateverTheCase() async throws {
        try await enter("many-rooms")
        try await live()
        for text in ["Дизайн", "дизайн"] {
            search(text)
            XCTAssertEqual(rooms.content, .searching)
            try await answered()
            XCTAssertEqual(rooms.shown.roomCount, 1)
            XCTAssertNotNil(rooms.shown.row("demo-room-060"))
            XCTAssertEqual(rooms.outcome?.text, L10n.mobile_find_found(count: 1))
            rooms.closeSearch()
            // At once: nothing is awaited.
            XCTAssertEqual(rooms.shown.roomCount, 360)
        }
        search("nobody has this name")
        try await answered()
        XCTAssertEqual(rooms.content, .nothingFound)
        XCTAssertEqual(rooms.outcome?.text, L10n.mobile_rooms_none_match)
    }

    func testThreeLettersFastAreOneFilterAndClosingShowsTheListAsBefore() async throws {
        try await enter("rooms")
        try await live()
        let section = try XCTUnwrap(rooms.latest.sections.first { [$0].row("demo-design") != nil })
        rooms.toggle(section.id)
        let before = ids
        rooms.openSearch()
        for text in ["d", "de", "des"] { rooms.type(text) }
        try await answered()
        XCTAssertEqual(filters, ["", "des"])
        // Folded before the search: not in it.
        XCTAssertNotNil(rooms.shown.row("demo-design"))
        XCTAssertLessThan(rooms.shown.roomCount, Self.roomCount)
        phone.app.open(.room(rid: "demo-design"))
        XCTAssertEqual(phone.app.places.count, 1)
        phone.app.setPath([], for: account.id)
        XCTAssertEqual(rooms.searchText, "des")
        rooms.toggle(section.id)
        rooms.closeSearch()
        XCTAssertEqual(ids, before)
        try await waitUntil("the whole list from the core", timeout: 30) { filters == ["", "des", ""] }
        try await quietWindow()
        XCTAssertEqual(ids, before)
        XCTAssertEqual(filters, ["", "des", ""])
    }

    func testARoomOpenedFromTheSearchIsRenamed() async throws {
        try await enter("rooms")
        try await live()
        search("design")
        try await answered()
        phone.app.open(.room(rid: "demo-design"))
        try await mock.rename("demo-design", to: "sketches")
        try await waitUntil("out of the search", timeout: 30) { rooms.latest.sections.row("demo-design") == nil }
        XCTAssertEqual(phone.app.places.count, 1)
        guard case .shown = rooms.place("demo-design") else { return XCTFail("the page has no name") }
        rooms.closeSearch()
        XCTAssertEqual(phone.app.places.count, 1)
        try await waitRow("the new name", "demo-design") { $0.name == "sketches" }
        XCTAssertEqual(rooms.place("demo-design"), .shown(try XCTUnwrap(rooms.shown.row("demo-design"))))
        XCTAssertEqual(phone.app.places.count, 1)
    }

    /// Typed just before the app goes away: the core keeps what it is told while it is suspended.
    func testASearchDuringASuspension() async throws {
        try await enter("rooms")
        try await live()
        search("design")
        try await background()
        try await waitUntil("suspended") { account.state.phase == .suspended }
        try await mock.rename("demo-random", to: "design-too")
        phone.app.scene(.active)
        try await waitRow("the room renamed meanwhile", "demo-random") { $0.name == "design-too" }
        try await online()
        XCTAssertEqual(rooms.content, .rooms)
        XCTAssertEqual(rooms.shown.filter, "design")
        XCTAssertNotNil(rooms.shown.row("demo-design"))
        XCTAssertNil(rooms.shown.row("demo-releases"))
        rooms.closeSearch()
        try await waitUntil("the whole list", timeout: 30) { rooms.shown.roomCount == Self.roomCount }
        XCTAssertEqual(rooms.shown.row("demo-random")?.name, "design-too")
    }

    // The display

    private var prefs: RoomPrefsModel { phone.app.roomPrefs }

    private func section(_ account: AccountModel, _ id: String) -> [RoomRow] {
        account.rooms.shown.items.reduce(into: (here: false, rows: [RoomRow]())) { found, item in
            switch item {
            case .header(let header): found.here = header.id == id
            case .room(let row, _): if found.here { found.rows.append(row) }
            }
        }.rows
    }

    private func has(_ account: AccountModel, _ id: String) -> Bool {
        account.rooms.shown.items.contains { $0.id == "s:\(id)" }
    }

    func testEachChoiceChangesTheListsOfBothWorkspacesAndStays() async throws {
        try await enter("rooms")
        try await live()
        let first = account!
        mock = try await MockServer.start(scene: "rooms")
        let second = try await phone.add(mock.url)
        account = second
        try await signIn()
        try await live()
        XCTAssertNotNil(prefs.prefs)

        func both(_ what: String, _ holds: @escaping (AccountModel) -> Bool) async throws {
            for (number, account) in [first, second].enumerated() {
                XCTAssertFalse(holds(account), "\(what), workspace \(number), already")
            }
            try await choose(what)
            for (number, account) in [first, second].enumerated() {
                try await waitUntil("\(what), workspace \(number)", timeout: 30) { holds(account) }
            }
        }
        func choose(_ what: String) async throws {
            switch what {
            case "order": prefs.set { $0.order = .alphabetical }
            case "names": prefs.set { $0.names = .usernames }
            case "unread": prefs.set { $0.unreadFirst = true }
            default: prefs.set { $0.groupsByType = false }
            }
        }
        try await both("order") { [self] in
            let names = section($0, "direct_messages").map(\.name)
            return names == names.sorted()
        }
        try await both("names") { $0.rooms.shown.row("demo-dm-tomas")?.name == "tomas" }
        try await both("unread") { [self] in has($0, "unread") }
        try await both("groups") { [self] in !has($0, "direct_messages") }
        let shown = [first, second].map { $0.rooms.shown.items.map(\.id) }
        XCTAssertEqual(shown[0], shown[1])
        let chosen = try XCTUnwrap(prefs.prefs)

        try await FakeLife.returns("the background") { await self.phone.app.scene(.background)?.value }
        account = nil
        try await restart()
        XCTAssertEqual(phone.app.accounts.count, 2)
        try await waitUntil("the choices") { prefs.prefs != nil }
        XCTAssertEqual(prefs.prefs, chosen)
        for account in phone.app.accounts {
            try await waitUntil("the list", timeout: 30) { account.rooms.shown.loaded }
            XCTAssertEqual(account.rooms.shown.items.map(\.id), shown[0])
        }
        account = phone.app.accounts.last
    }

    private func restart() async throws {
        try await phone.stop()
        try await phone.start()
    }

    // The links

    private func link(_ rest: String) -> String { "rocketchat://room?host=\(mock.url)&\(rest)" }

    private func opens(_ rest: String, _ rid: String) async throws {
        phone.app.setPath([], for: account.id)
        phone.app.handleLink(link(rest))
        try await waitUntil("the room", timeout: 30) { phone.app.places == [.room(rid: rid)] }
        XCTAssertNil(phone.app.messages.current)
        XCTAssertTrue(phone.app.roomRequest == nil)
    }

    func testALinkOpensItsRoom() async throws {
        try await enter("rooms")
        try await live()
        try await opens("rid=demo-design", "demo-design")
        try await opens("path=channel/releases", "demo-releases")
        try await opens("path=direct/leo", "demo-dm-leo")
        // The search is left for it.
        phone.app.setPath([], for: account.id)
        search("design")
        try await answered()
        try await opens("path=channel/random", "demo-random")
        XCTAssertNil(rooms.searchText)
        try await waitUntil("the whole list", timeout: 30) { rooms.shown.roomCount == Self.roomCount }

        phone.app.setPath([], for: account.id)
        phone.app.handleLink(link("rid=nobody-7Hq"))
        try await waitUntil("the message") { phone.app.messages.current != nil }
        XCTAssertEqual(phone.app.messages.current?.text, L10n.mobile_link_room_not_found)
        XCTAssertEqual(phone.app.places, [])
        phone.closeMessages()
        try await nothingWasRead()
    }

    func testALinkWaitsForTheFirstLoad() async throws {
        try await enter("rooms", .hold)
        try await waitUntil("asked for the rooms", timeout: 30) { account.state.sync == .loading }
        phone.app.handleLink(link("path=direct/leo"))
        try await waitUntil("the request") { phone.app.roomRequest != nil }
        try await quietWindow()
        XCTAssertEqual(phone.app.places, [])
        XCTAssertNil(phone.app.messages.current)
        try await mock.answer(.rooms, .ok)
        try await waitUntil("the room", timeout: 30) { phone.app.places == [.room(rid: "demo-dm-leo")] }
    }

    /// Invited while the app was away; the link comes with the return.
    func testALinkAroundTheReturnToARoomThatCameMeanwhile() async throws {
        try await enter("rooms")
        try await live()
        for isBefore in [true, false] {
            try await background()
            try await waitUntil("suspended") { account.state.phase == .suspended }
            let added = try await mock.add(isBefore ? "autumn" : "winter")
            if isBefore { phone.app.handleLink(link("rid=\(added)")) }
            phone.app.scene(.active)
            if !isBefore { phone.app.handleLink(link("rid=\(added)")) }
            try await waitUntil("the room", timeout: 30) {
                phone.app.places == [.room(rid: added)] || phone.app.messages.current != nil
            }
            XCTAssertNil(phone.app.messages.current?.text.key)
            phone.closeMessages()
            phone.app.setPath([], for: account.id)
        }
    }

    func testASearchDuringTheFirstLoadFindsNothingYet() async throws {
        try await enter("rooms", .hold)
        try await waitUntil("asked for the rooms", timeout: 30) { account.state.sync == .loading }
        search("design")
        try await waitUntil("the filter's list", timeout: 30) { rooms.latest.filter == "design" }
        XCTAssertEqual(rooms.content, .searching)
        XCTAssertNil(rooms.outcome)
        try await mock.answer(.rooms, .ok)
        try await answered()
        XCTAssertEqual(rooms.content, .rooms)
    }

    /// The saved rooms are there, the room of the link is not.
    func testARowThatIsOpenedMeanwhileEndsTheWait() async throws {
        try await enter("rooms")
        try await live()
        try await background()
        account = nil
        try await phone.stop()
        let added = try await mock.add("autumn")
        try await mock.answer(.rooms, .hold)
        try await phone.start()
        account = try XCTUnwrap(phone.app.selectedAccount)
        try await waitUntil("the saved rooms", timeout: 30) { rooms.shown.roomCount == Self.roomCount }
        phone.app.handleLink(link("rid=\(added)"))
        try await waitUntil("the request") { phone.app.roomRequest != nil }
        XCTAssertEqual(phone.app.places, [])
        phone.app.open(.room(rid: "demo-design"))
        XCTAssertEqual(phone.app.places, [.room(rid: "demo-design")])
        try await mock.answer(.rooms, .ok)
        try await live()
        XCTAssertNotNil(rooms.latest.sections.row(added))
        XCTAssertEqual(phone.app.places, [.room(rid: "demo-design")])
        XCTAssertNil(phone.app.messages.current)
    }

    // Nothing is read, nothing is told

    func testNothingIsReadAndNothingIsPrintedOfASearchAPictureOrALink() async throws {
        try await enter("rooms")
        try await live()
        let whole = [rooms.latest]
        let typed = ["design", "typed-7Hq", "rid-7Hq", mock.url]
        search("design")
        check("a search under way", typed, lists: whole)
        try await answered()
        check("a search", typed, lists: whole)
        rooms.type("typed-7Hq")
        try await answered()
        check("nothing found", typed, lists: whole)
        for row in whole[0].sections.flatMap(\.rooms) {
            _ = phone.pictures.ask(server: account.id, address: row.avatarUrl, pixels: 96, for: UUID())
        }
        check("pictures under way", typed, lists: whole)
        try await waitUntil("a picture", timeout: 30) { phone.pictures.changes > 5 }
        check("pictures", typed, lists: whole)
        prefs.set { $0.names = .usernames }
        check("the choices", typed, lists: whole)
        try await mock.answer(.rooms, .hold)
        phone.app.handleLink(link("rid=demo-design"))
        try await waitUntil("the room", timeout: 30) { phone.app.places.count == 1 }
        check("a link", typed, lists: whole)
        try await background()
        check("the background", typed, lists: whole)
        account = nil
        try await phone.stop()
        try await phone.start()
        account = try XCTUnwrap(phone.app.selectedAccount)
        try await waitUntil("the saved rooms", timeout: 30) { rooms.shown.roomCount == Self.roomCount }
        phone.app.handleLink(link("rid=rid-7Hq"))
        try await waitUntil("the request") { phone.app.roomRequest != nil }
        check("a link that waits", typed, lists: whole)
        try await mock.answer(.rooms, .ok)
        try await waitUntil("not found", timeout: 30) { phone.app.messages.current != nil }
        check("a link to no room", typed, lists: whole)
        try await nothingWasRead()
    }
}
