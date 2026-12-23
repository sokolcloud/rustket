import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The room list against the mock server. A failure names a room by its number in the scene's table.
@MainActor
final class RoomListFlowTests: FlowTestCase {
    private var mock: MockServer!
    private var account: AccountModel!

    private var rooms: RoomListModel { account.rooms }

    /// Signed in to the scene as its user, with the first load running or done.
    private func enter(_ scene: String, _ answer: MockServer.Answer = .ok) async throws {
        mock = try await MockServer.start(scene: scene)
        try await phone.start()
        try await phone.acceptTerms()
        account = try await phone.add(mock.url)
        try await mock.answer(.rooms, answer)
        try await signIn()
    }

    private func signIn() async throws { try await phone.signIn(account, user: "maya", password: "any") }

    /// The rooms are there and the session is live.
    private func live() async throws {
        try await waitUntil("the list loaded", timeout: 30) { rooms.shown.loaded }
        try await online()
    }

    private func online() async throws {
        try await waitUntil("online", timeout: 30) {
            account.state.connection == .online && account.state.sync == .idle
        }
    }

    private func waitRow(_ what: String, _ rid: String, _ holds: (RoomRow) -> Bool) async throws {
        try await waitUntil(what, timeout: 30) { rooms.shown.row(rid).map(holds) ?? false }
    }

    private func look(_ rid: String) throws -> RowLook {
        RowRules.look(try XCTUnwrap(rooms.shown.row(rid), "no such room"), presence: account.showsPresence)
    }

    private func preview(_ row: RoomRow) -> String? { row.preview.map { Texts.english.resolve($0.text) } }

    /// The ids of the lines below the header of `rid`'s section.
    private func section(of rid: String) -> [String] {
        var sections: [[String]] = []
        for item in rooms.shown.items {
            switch item {
            case .header: sections.append([])
            case .room: sections[sections.count - 1].append(item.id)
            }
        }
        return sections.first { $0.contains("r:\(rid)") } ?? []
    }

    private var headers: [SectionHeader] {
        rooms.shown.items.compactMap { if case .header(let header) = $0 { header } else { nil } }
    }

    private func isEmpty(_ list: RoomListSnapshot) -> Bool { list.sections.allSatisfy(\.rooms.isEmpty) }

    private func background() async throws {
        try await FakeLife.returns("the background") { await self.phone.app.scene(.background)?.value }
        try await mock.waitForSockets("none live") { $0.live == 0 }
    }

    // Every row

    func testEveryRowOfTheSceneAsItIsDrawnAndSpoken() async throws {
        try await enter("rooms")
        try await live()
        try await waitUntil("presence", timeout: 30) {
            account.showsPresence && rooms.shown.row("demo-dm-leo")?.dmStatus == .busy
        }
        XCTAssertEqual(rooms.shown.roomCount, SceneRow.all.count)
        let now = try SceneRow.date("2026-12-21T12:00:00Z")
        for (index, expected) in SceneRow.all.enumerated() {
            let number = "row \(index + 1)"
            let row = try XCTUnwrap(rooms.shown.row(expected.rid), number)
            XCTAssertEqual(try look(expected.rid), expected.look, number)
            let at = try XCTUnwrap(row.lastActivityMs, number)
            let time = Texts.english.resolve(
                SceneRow.time().format(Date(timeIntervalSince1970: Double(at) / 1000), now: now))
            XCTAssertEqual(time, expected.time, number)
            let spoken = RowRules.spoken(row, expected.look, time: time, texts: .english)
            XCTAssertTrue(spoken.label == expected.label, "\(number): the label")
            XCTAssertEqual(spoken.value, expected.value, number)
        }
    }

    func testTheSectionsAndWhatAFoldedOneSays() async throws {
        try await enter("rooms")
        try await live()
        XCTAssertEqual(
            headers.map(\.id),
            ["favorites", "teams", "discussions", "channels", "private_groups", "direct_messages"])
        XCTAssertTrue(headers.allSatisfy { !$0.folded && $0.mark == nil })
        let design = try look("demo-design")
        XCTAssertTrue(design.bold)
        XCTAssertNil(design.badge)
        let section = try XCTUnwrap(rooms.latest.sections.first { [$0].row("demo-build-log") != nil })
        let folded = try XCTUnwrap(section.folded)
        let before = rooms.shown.items.count
        rooms.toggle(section.id)
        XCTAssertEqual(rooms.shown.items.count, before - section.rooms.count)
        let header = try XCTUnwrap(headers.first { $0.id == section.id })
        XCTAssertTrue(header.folded)
        XCTAssertEqual(header.mark, .count(Badge(count: folded.count, tone: .mention)))
        // The room that hides its unread state is not among them.
        XCTAssertEqual(folded.rooms, UInt64(section.rooms.filter(\.indicator.marked).count))
        XCTAssertFalse(try XCTUnwrap(rooms.latest.sections.row("demo-build-log")).indicator.marked)
    }

    // Changes while online

    func testChangesWhileOnline() async throws {
        try await enter("rooms")
        try await live()
        let rid = "demo-quiet-corner"
        XCTAssertFalse(section(of: rid).first == "r:\(rid)", "first before the message")
        try await mock.message(in: rid, from: "leo", "1 + 1 & more #2", mention: .me)
        // The number comes with the subscription, the preview and the place with the room: two events.
        try await waitRow("the message", rid) {
            $0.indicator.count == 1 && preview($0)?.hasSuffix("1 + 1 & more #2") == true
        }
        XCTAssertTrue(section(of: rid).first == "r:\(rid)", "not first after the message")
        XCTAssertEqual(try look(rid).badge, Badge(count: 1, tone: .mention))
        try await mock.read(rid)
        try await waitRow("read", rid) { !$0.indicator.marked }
        XCTAssertNil(try look(rid).badge)
        XCTAssertFalse(try look(rid).bold)

        let added = try await mock.add("autumn")
        try await waitRow("the new room", added) { $0.name == "autumn" }
        try await mock.rename(added, to: "winter")
        try await waitRow("the new name", added) { $0.name == "winter" }
        try await mock.remove(added)
        try await waitUntil("the removal", timeout: 30) { rooms.shown.row(added) == nil }
        XCTAssertTrue(rooms.shown.loaded)
    }

    func testARoomRemovedElsewhereClosesItsPage() async throws {
        try await enter("rooms")
        try await live()
        phone.app.open(.room(rid: "demo-design"))
        XCTAssertEqual(phone.app.places.count, 1)
        try await mock.remove("demo-design")
        try await waitUntil("back at the list", timeout: 30) { phone.app.places.isEmpty }
        XCTAssertEqual(phone.app.screen, .home(id: account.id))
    }

    // The background

    func testWhatHappenedInTheBackgroundIsThereAfterTheReturn() async throws {
        try await enter("rooms")
        try await live()
        try await waitRow("the partner's status", "demo-dm-leo") { $0.dmStatus == .busy }
        try await background()
        try await waitUntil("suspended") { account.state.phase == .suspended }
        let before = rooms.latest
        let asked = try await mock.requests().count
        try await mock.message(in: "demo-random", from: "leo", "While away")
        let added = try await mock.add("autumn")
        try await mock.remove("demo-design")
        try await mock.presence("leo", .offline)
        try await quietWindow()
        XCTAssertTrue(rooms.latest == before, "the list changed in the background")
        let sockets = try await mock.sockets()
        XCTAssertEqual(sockets, .init(opened: 1, live: 0))
        let after = try await mock.requests().count
        XCTAssertEqual(after, asked)

        phone.app.scene(.active)
        try await waitRow("the message", "demo-random") { preview($0)?.hasSuffix("While away") == true }
        try await waitRow("the new room", added) { _ in true }
        try await waitUntil("the removal", timeout: 30) { rooms.shown.row("demo-design") == nil }
        try await waitRow("the partner's status", "demo-dm-leo") { $0.dmStatus == .offline }
        try await online()
        try await mock.waitForSockets("one live, two in all") { $0 == .init(opened: 2, live: 1) }
        let requests = try await mock.requests().dropFirst(asked)
        func has(_ path: String, _ parameter: String) -> Bool {
            requests.contains { request in
                let items = URLComponents(string: "?\(request.query ?? "")")?.queryItems ?? []
                return request.path == "/api/v1/\(path)"
                    && items.contains { $0.name == parameter && $0.value?.isEmpty == false }
            }
        }
        XCTAssertTrue(has("rooms.get", "updatedSince"))
        XCTAssertTrue(has("users.presence", "from"))
        neverEmpty()
    }

    /// From the first list with rooms on, also those that the stream dropped.
    private func neverEmpty(line: UInt = #line) {
        let lists = phone.core.lists.drop { isEmpty($0) }
        XCTAssertFalse(lists.isEmpty, line: line)
        XCTAssertFalse(lists.contains { isEmpty($0) }, "an empty list in between", line: line)
    }

    // Without a server

    func testAStartWithoutAServerShowsTheSavedRooms() async throws {
        try await enter("rooms")
        try await live()
        try await background()
        account = nil
        try await phone.stop()
        try await mock.refuse(true)
        try await phone.start()
        account = try XCTUnwrap(phone.app.selectedAccount)
        try await waitUntil("the workspace's screen", timeout: 30) { phone.app.screen == .home(id: account.id) }
        try await waitUntil("the saved rooms", timeout: 30) { rooms.shown.roomCount == SceneRow.all.count }
        XCTAssertFalse(rooms.shown.loaded)
        XCTAssertEqual(rooms.content, .rooms)
        XCTAssertNotNil(account.state.savedData)
        XCTAssertFalse(account.showsPresence)
        XCTAssertNil(try look("demo-dm-leo").presence)
        let saved = L10n.mobile_cache_saved_from(time: "then").key
        try await waitUntil("the strip's two lines", timeout: 30) {
            let lines = account.strip.lines(time: { _ in "then" })
            return lines.count == 2 && lines[1].text.key == saved && lines[0].retry
        }
        try await mock.refuse(false)
        account.reconnect()
        try await live()
        XCTAssertNil(account.state.savedData)
        try await waitUntil("no strip") { !account.strip.isShown }
        try await waitUntil("presence", timeout: 30) {
            account.showsPresence && rooms.shown.row("demo-dm-leo")?.dmStatus == .busy
        }
        neverEmpty()
    }

    /// The core comes back by itself too: only a pause much longer than the wait here proves the call.
    func testRetryDoesNotWaitForThePause() async throws {
        try await enter("rooms")
        try await live()
        try await mock.refuse(true)
        try await mock.kill()
        var pause = Duration.zero
        try await waitUntil("a long pause", timeout: 90) {
            guard case .reconnecting(_, let ms?, _) = account.state.connection, ms >= 8000 else { return false }
            pause = .milliseconds(ms)
            return true
        }
        let since = account.stateSince
        XCTAssertTrue(account.strip.isShown)
        try await mock.refuse(false)
        account.reconnect()
        try await mock.waitForSockets("one live") { $0.live == 1 }
        // By itself the app comes back at the pause's end.
        XCTAssertLessThan(since.duration(to: .now), pause / 2)
        try await online()
        try await waitUntil("no strip") { !account.strip.isShown }
    }

    // The first load

    /// What each list that came would show.
    private var contents: [ListContent] {
        phone.core.lists.map { ListRules.content(RoomListView($0, folded: []), wanted: "") }
    }

    func testAHeldFirstLoadIsNoEmptyWorkspace() async throws {
        try await enter("rooms", .hold)
        try await waitUntil("asked for the rooms", timeout: 30) { account.state.sync == .loading }
        XCTAssertEqual(rooms.content, .loading)
        try await quietWindow()
        XCTAssertEqual(rooms.content, .loading)
        try await mock.answer(.rooms, .ok)
        try await live()
        XCTAssertEqual(rooms.content, .rooms)
        XCTAssertFalse(contents.contains(.noRooms))
    }

    func testAnEmptyWorkspaceSaysSoOnlyOnceLoaded() async throws {
        try await enter("empty", .hold)
        try await waitUntil("asked for the rooms", timeout: 30) { account.state.sync == .loading }
        XCTAssertEqual(rooms.content, .loading)
        XCTAssertFalse(contents.contains(.noRooms))
        try await mock.answer(.rooms, .ok)
        try await live()
        XCTAssertEqual(rooms.content, .noRooms)
    }

    func testAFailedFirstLoadIsSaidWithoutRetry() async throws {
        try await enter("rooms", .cut)
        try await waitUntil("the sync's line", timeout: 30) {
            guard case .retrying = account.state.sync, account.state.connection == .online else { return false }
            return account.strip.isShown
        }
        let lines = account.strip.lines(time: { _ in "" })
        XCTAssertEqual(lines.count, 1)
        XCTAssertEqual(lines.first?.retry, false)
        XCTAssertEqual(rooms.content, .loading)
        XCTAssertFalse(contents.contains(.noRooms))
        try await mock.answer(.rooms, .ok)
        try await live()
        XCTAssertEqual(rooms.content, .rooms)
    }

    // The end of a session

    func testAForcedLogoutWithARoomOpen() async throws {
        try await enter("rooms")
        try await live()
        let section = try XCTUnwrap(headers.last)
        rooms.toggle(section.id)
        rooms.touch(true)
        phone.app.open(.room(rid: "demo-design"))
        XCTAssertEqual(phone.app.places.count, 1)
        try await mock.forceLogout()
        try await waitUntil("signed out", timeout: 30) { phone.app.screen == .login(id: account.id) }
        XCTAssertNil(phone.app.navigator.path)
        XCTAssertTrue(rooms.shown == .empty)
        try await signIn()
        try await live()
        XCTAssertEqual(phone.app.places, [])
        XCTAssertEqual(headers.filter(\.folded).map(\.id), [section.id])
    }

    // Nothing is read, nothing is told

    func testNothingIsReadAndNothingOfARoomIsPrinted() async throws {
        try await enter("rooms")
        check("signed in")
        try await live()
        check("the list")
        for item in rooms.shown.items {
            rooms.touch(true)
            if case .room(let row, _) = item {
                phone.app.open(.room(rid: row.rid))
                XCTAssertEqual(phone.app.places.count, 1)
                check("a room's page")
                phone.app.setPath([], for: account.id)
            }
            rooms.touch(false)
        }
        for header in headers { rooms.toggle(header.id) }
        check("folded")
        for header in headers { rooms.toggle(header.id) }
        rooms.scroll(true)
        try await mock.message(in: "demo-random", from: "leo", "Held")
        try await waitUntil("the held list", timeout: 30) {
            rooms.latest.sections.row("demo-random")?.indicator.marked == true
        }
        check("a held list")
        rooms.scroll(false)
        phone.app.open(.account)
        check("the account")
        try await background()
        check("the background")
        phone.app.scene(.active)
        try await waitUntil("signed in", timeout: 30) { account.state.phase == .signedIn }
        try await online()
        phone.app.setPath([], for: account.id)
        phone.app.open(.room(rid: "demo-design"))
        try await mock.kill()
        try await waitUntil("lost", timeout: 30) { account.state.connection != .online }
        check("a lost connection")
        try await online()
        try await mock.remove("demo-design")
        try await waitUntil("back at the list", timeout: 30) { phone.app.places.isEmpty }
        check("a room that is gone")

        // Whatever marks a room as read or fetches its messages.
        let words = ["read", "history", "messages", "sync", "openRoom", "chat."]
        let paths = Set(try await mock.requests().map(\.path))
        XCTAssertTrue(paths.contains("/api/v1/rooms.get"))
        for path in paths {
            XCTAssertFalse(words.contains { path.localizedCaseInsensitiveContains($0) }, path)
        }
    }

    /// Never what was found in the failure, only its place.
    private func check(_ step: String, line: UInt = #line) {
        let app = phone.app!
        var printed = phone.log.lines.joined(separator: "\n")
        let models: [Any] =
            [app, app.navigator, app.lifecycle, app.messages, app.leave]
            + app.accounts.flatMap { [$0, $0.rooms, $0.strip, $0.said, $0.login] as [Any] }
            + [rooms.shown, rooms.shown.items, app.places, rooms.place("demo-design"), account.said.key(account.state)]
        for model in models {
            printed += "\(model)" + String(reflecting: model)
            dump(model, to: &printed)
        }
        for (number, row) in rooms.latest.sections.flatMap(\.rooms).enumerated() {
            let parts = [row.rid, row.name, row.roomName, row.avatarUrl, preview(row)]
            for (part, text) in parts.enumerated() {
                guard let text, !text.isEmpty else { continue }
                XCTAssertFalse(printed.contains(text), "\(step): row \(number), part \(part)", line: line)
            }
        }
        XCTAssertFalse(printed.contains("/avatar/"), step, line: line)
    }
}

/// What a row of the scene `rooms` looks and sounds like at 12:00 UTC on Monday, 21 December 2026.
private struct SceneRow {
    let rid: String
    let look: RowLook
    let time: String
    let label: String
    let value: String

    private init(
        _ rid: String, _ kind: KindIcon, _ time: String, _ label: String, badge: (UInt64, BadgeTone)? = nil,
        bold: Bool = false, presence: PresenceStatus? = nil, marks: [RowMark] = [], value: String = ""
    ) {
        self.rid = "demo-\(rid)"
        look = RowLook(
            kind: kind, bold: bold || badge != nil, badge: badge.map { Badge(count: $0.0, tone: $0.1) }, dot: nil,
            presence: presence, marks: marks)
        self.time = time
        self.label = label
        self.value = value
    }

    static func date(_ text: String) throws -> Date { try XCTUnwrap(ISO8601DateFormatter().date(from: text)) }

    static func time() -> RoomTime {
        RoomTime(zone: .gmt, time: formatter("HH:mm"), dayMonth: formatter("d MMM"), full: formatter("d MMM yyyy"))
    }

    private static func formatter(_ format: String) -> (Date) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = .gmt
        formatter.dateFormat = format
        return { formatter.string(from: $0) }
    }

    static let all = [
        SceneRow(
            "engineering", .channel, "09:41",
            "Channel, engineering, Favorite, 09:41, Sam Okafor: Heads-up: the staging database is in maintenance "
                + "tonight at 22:00 UTC.",
            marks: [.favorite]),
        SceneRow(
            "design", .channel, "09:32",
            "Channel, design, 09:32, Inês Duarte: Love the outline weight. Can we get a 16 px variant?", bold: true,
            value: "Unread messages"),
        SceneRow(
            "releases", .channel, "09:15",
            "Channel, releases, 09:15, Leo Fischer: @maya the changelog is ready for review", badge: (1, .mention),
            value: "1 unread message, Mentions you"),
        SceneRow(
            "announcements", .channel, "09:05",
            "Channel, announcements, 09:05, Priya Raman: @all the office closes at 15:00 on Thursday",
            badge: (1, .groupMention), value: "1 unread message, Mentions everyone"),
        SceneRow(
            "random", .channel, "Yesterday", "Channel, random, Notifications off, Yesterday, Tomás Novak: Count me in",
            marks: [.muted]),
        SceneRow(
            "support", .channel, "Yesterday",
            "Channel, support, Notifications off, Yesterday, Sam Okafor: @maya two customers ask about the export",
            badge: (2, .mention), marks: [.muted], value: "2 unread messages, Mentions you"),
        SceneRow(
            "build-log", .channel, "08:00", "Channel, build-log, 08:00, Leo Fischer: Nightly build: green"),
        SceneRow("quiet-corner", .channel, "1 Dec", "Channel, quiet-corner, 1 Dec"),
        SceneRow(
            "platform-team", .privateGroup, "Yesterday",
            "Private group, platform-team, Encrypted, Yesterday, Tomás Novak: Encrypted message", marks: [.encrypted]),
        SceneRow(
            "offsite", .privateGroup, "1 Dec", "Private group, offsite, Invitation, 1 Dec", badge: (1, .mention),
            marks: [.invited], value: "1 unread message, Mentions you"),
        SceneRow(
            "mobile", .team, "Thursday", "Team, Mobile, Thursday, Priya Raman: File: roadmap.pdf"),
        SceneRow(
            "board", .privateTeam, "Wednesday",
            "Private team, Board, Wednesday, You: The agenda is in the calendar"),
        SceneRow(
            "thread-panel", .discussion, "07:30",
            "Discussion, Thread panel: one pane or two?, 07:30, Inês Duarte: Two panes from 900 px on, one below",
            badge: (2, .thread), value: "2 unread messages, Unread messages in threads"),
        SceneRow(
            "dm-priya", .direct, "11:20",
            "Online, Direct message, Priya Raman, 11:20, Can you look at the new icons?", badge: (2, .unread),
            presence: .online, value: "2 unread messages"),
        SceneRow(
            "dm-leo", .direct, "Saturday",
            "Busy, Direct message, Leo Fischer, Saturday, Got a minute to pair on the thread panel?", presence: .busy),
        SceneRow(
            "dm-sam", .direct, "Friday", "Away, Direct message, Sam Okafor, Favorite, Friday, Image: whiteboard.png",
            presence: .away, marks: [.favorite]),
        SceneRow(
            "dm-tomas", .direct, "3 Dec", "Offline, Direct message, Tomás Novak, 3 Dec, Audio: Audio record.mp3",
            presence: .offline),
        SceneRow(
            "dm-leo-priya", .groupDirect, "30 Nov 2025",
            "Group direct message, Leo Fischer, Priya Raman, 30 Nov 2025, Leo Fischer: leo joined"),
    ]
}
