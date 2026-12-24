import Observation
import RustketCore
import XCTest

@testable import RustketKit

/// Reading a room of the mock server's scene `reading`. After each flow the server has been told of no room as read
/// and nothing of a message was printed. A failure names a message by its place.
@MainActor
final class ReadingFlowTests: RoomFlowTestCase {
    private var coreLines = 0

    override func setUp() async throws {
        try await super.setUp()
        coreLines = try await CoreLog.shared?.settled().count ?? 0
    }

    override func tearDown() async throws {
        if mock != nil, phone?.app != nil {
            try await nothingWasRead()
            try await nothingWasTold()
        }
        try await super.tearDown()
    }

    /// Neither our log nor a printed value holds an id, a name or a word of the timelines, nor a line of the core's
    /// a name or a word. (It does name rooms by their id.)
    private func nothingWasTold() async throws {
        let words = TimelineWords(phone.core.timelines)
        XCTAssertFalse(words.texts.isEmpty)
        var printed = phone.log.lines.joined(separator: "\n")
        let app = phone.app!
        var values: [Any] = [app, app.navigator, app.messages, app.places] + app.accounts
        for case .room(let rid) in app.places {
            guard let room = app.room(rid) else { continue }
            values += [room, room.view, room.phase, room.top, room.place as Any] + room.view.lines.suffix(3)
            values += room.view.lines.suffix(3).compactMap { room.view.item($0.id) }
        }
        for value in values {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        // Words of `dump` itself.
        printed = printed.replacingOccurrences(of: "key/value pairs", with: "")
        // Never what was found, only how much.
        XCTAssertEqual(words.ids.union(words.texts).filter { printed.contains($0) }.count, 0, "our own")
        var lines = try await CoreLog.shared?.settled().dropFirst(coreLines).joined(separator: "\n") ?? ""
        for rid in Set(phone.core.timelines.map(\.rid)) { lines = lines.replacingOccurrences(of: rid, with: "") }
        XCTAssertEqual(words.texts.filter { lines.contains($0) }.count, 0, "the core's")
    }

    private func start() async throws {
        try await enter("reading")
        try await live()
    }

    private func open(_ rid: String) throws -> RoomModel {
        phone.app.open(.room(rid: rid))
        let room = try XCTUnwrap(phone.app.room(rid), "no such room")
        room.draw(in: Records.setting())
        return room
    }

    private func messages(_ room: RoomModel) -> [String] {
        room.view.lines.filter(\.isMessage).map { String($0.id.dropFirst(2)) }
    }

    /// The first page is there.
    private func read(_ rid: String) async throws -> RoomModel {
        let room = try open(rid)
        try await waitUntil("the first page", timeout: 30) { room.content != .loading && !room.savedRows }
        return room
    }

    private func pages() async throws -> Int { try await mock.count("GET", "/api/v1/rooms.history") }

    // The history

    func testALongRoomToItsStart() async throws {
        try await start()
        let room = try await read("demo-long")
        XCTAssertEqual(room.phase, .open)
        XCTAssertEqual(room.header?.name, "release-planning")
        while room.top != .start {
            let before = messages(room).count
            room.topReached(room.view.number)
            try await waitUntil("the next page", timeout: 30) { messages(room).count > before && room.top != .loading }
            XCTAssertLessThanOrEqual(messages(room).count, 400)
        }
        XCTAssertTrue(messages(room) == (1...400).map { "demo-long-h" + String(1000 + $0).dropFirst() })
        let asked = try await pages()
        XCTAssertEqual(asked, 9)
        // Nothing more is asked for at the start.
        room.topReached(room.view.number)
        room.loadOlder()
        try await quietWindow(0.2)
        let after = try await pages()
        XCTAssertEqual(after, 9)

        let days = room.view.lines.map(\.id).filter { $0.hasPrefix("d:") }
        XCTAssertEqual(days, days.sorted())
        XCTAssertEqual(Set(days).count, days.count)
        XCTAssertEqual(days.first, "d:2026-12-01")
        XCTAssertEqual(days.last, "d:2026-12-21")
        var rules = DayRules(zone: .gmt, now: Records.noon)
        var day = ""
        for (index, line) in room.view.lines.enumerated() {
            if line.id.hasPrefix("d:") { day = String(line.id.dropFirst(2)) }
            if line.isMessage { XCTAssertEqual(rules.key(DayRules.date(line.atMs)), day, "line \(index)") }
        }
        // Six authors in runs of three.
        let first = room.view.lines.filter(\.isMessage).prefix(6).map(\.startsGroup)
        XCTAssertEqual(first, [true, false, false, true, false, false])
        // The divider stands above the first unread one.
        let divider = try XCTUnwrap(room.view.lines.firstIndex { room.view.item($0.id) == .divider })
        XCTAssertTrue(room.view.lines[divider + 1].id == "m:demo-long-h280")
        XCTAssertTrue(room.view.lines[divider + 1].startsGroup)
    }

    /// Each message of the scene but `long`, oldest first, and what its row is made of.
    private static let blocks: [(word: String, parts: String)] = [
        ("text", "header, text(p p)"),
        ("headings", "text(h1 h2 h3 h4)"),
        ("lists", "text(item item item number number)"),
        ("tasks", "text(done open)"),
        ("code", "text(code)"),
        // The server's parser leaves the second sign of the inner quote in the text.
        ("quote", "text(>p >p >p)"),
        ("spoiler", "text(p p p)"),
        ("links", "text(p p p p p p p)"),
        ("mentions", "header, text(p)"),
        ("emoji", "text(emoji)"),
        ("rule", "text(p rule p)"),
        ("time", "text(p)"),
        ("table", "text(code code code)"),
        ("image", "header, attachments(picture)"),
        ("audio", "header, attachments(audio)"),
        ("video", "header, attachments(video)"),
        ("file", "header, text(p), attachments(other)"),
        ("file-removed", "header, attachments(removed)"),
        ("encrypted", "header, placeholder"),
        ("call", "system, call"),
        ("reply", "header, text(p), attachments(quote)"),
        ("reply-here", "text(p), attachments(quote)"),
        ("card", "header, text(p), attachments(card)"),
        ("preview", "text(p), attachments(card)"),
        ("many", "text(p), attachments(card*32), note"),
        ("reactions", "header, text(p), reactions"),
        ("reactions-many", "text(p), reactions"),
        ("thread", "header, text(p), thread"),
        ("in-thread", "inThread, header, text(p)"),
        ("in-thread-far", "inThread, header, text(p)"),
        ("edited", "header, text(p)"),
        ("alias", "header, text(p)"),
        ("system", "system"),
        ("removed", "header, placeholder"),
        ("line", "text(p)"),
        ("rtl", "text(p)"),
        ("tall", "text(p)"),
        ("ignored", "header, collapsed"),
    ]

    private func face(_ word: String, in room: RoomModel) throws -> RowFace {
        let id = "m:demo-blocks-\(word)"
        let line = try XCTUnwrap(room.view.lines.first { $0.id == id }, "no line")
        let shown = room.view.item(id).flatMap { if case .message(let row) = $0 { row } else { nil } }
        let row = try XCTUnwrap(shown, "no row")
        return row.face(
            startsGroup: line.startsGroup, showsAnyway: line.showsAnyway, showsSpoilers: line.opensSpoilers)
    }

    /// The scene's room with all its messages.
    private func readBlocks() async throws -> RoomModel {
        try await start()
        let room = try await read("demo-blocks")
        while room.top == .more {
            room.topReached(room.view.number)
            try await waitUntil("the start", timeout: 30) { room.top == .start }
        }
        return room
    }

    func testEveryKindOfMessageHasItsRow() async throws {
        let room = try await readBlocks()
        let expected = Self.blocks.map { "demo-blocks-\($0.word)" }
        XCTAssertTrue(messages(room).filter(expected.contains) == expected, "another order")
        for (index, line) in room.view.lines.enumerated() {
            guard let item = room.view.item(line.id) else { return XCTFail("line \(index) shows nothing") }
            if line.isMessage, case .message(let row) = item { XCTAssertEqual(row.revision, line.revision) }
        }
        for (index, block) in Self.blocks.enumerated() {
            XCTAssertEqual(try face(block.word, in: room).outline, block.parts, "message \(index)")
        }
    }

    /// Nothing covered is in what is drawn or said, until the person taps.
    func testWhatIsCoveredIsNowhereUntilATap() async throws {
        let room = try await readBlocks()
        let cases: [(String, [String], RowAction.Kind, @MainActor () -> Void)] = [
            (
                "spoiler", ["gardener", "under the mat", "lamp"], .uncover,
                { room.openSpoilers(of: "demo-blocks-spoiler") }
            ),
            ("ignored", ["You only see"], .show, { room.showAnyway("demo-blocks-ignored") }),
        ]
        for (index, (word, covered, action, tap)) in cases.enumerated() {
            let before = try face(word, in: room)
            let shown = strings(in: before).joined(separator: " ")
            XCTAssertFalse(covered.contains { shown.contains($0) }, "case \(index)")
            XCTAssertTrue(before.spoken.actions.contains { $0.kind == action }, "case \(index)")
            tap()
            let after = try face(word, in: room)
            for part in [strings(in: after.spoken), after.parts.flatMap(strings)] {
                let shown = part.joined(separator: " ")
                XCTAssertTrue(covered.allSatisfy { shown.contains($0) }, "case \(index)")
            }
            XCTAssertFalse(after.spoken.actions.contains { $0.kind == action }, "case \(index)")
        }
        // Of a removed one only that it was removed, by whom and when.
        let removed = try face("removed", in: room)
        let sentence = Texts.english.resolve(L10n.room_render_sys_rm)
        XCTAssertTrue(removed.parts.last == .placeholder(RowPlaceholder(text: sentence, symbol: nil)))
        XCTAssertTrue(removed.spoken.label.hasSuffix("9:20\n\(sentence)"))
        XCTAssertEqual(removed.spoken.actions.count, 0)
    }

    func testWhatIsSpecialInSomeRows() async throws {
        let room = try await readBlocks()
        let texts = Texts.english
        XCTAssertTrue(try face("call", in: room).parts.last == .call(texts.resolve(L10n.videoconf_call)))
        // Drawn without its time, which is said.
        let system = try face("system", in: room)
        XCTAssertFalse(system.parts.flatMap(strings).contains { $0.contains("9:16") })
        XCTAssertTrue(system.spoken.label.hasSuffix("\n9:16"))
        guard case .header(let header)? = try face("alias", in: room).parts.first else { return XCTFail("no header") }
        XCTAssertTrue(header.author.name == "Build Bot")
        let parent = L10n.room_timeline_in_thread_of(text: "Where do we put the plants?")
        XCTAssertTrue(try face("in-thread", in: room).parts.first == .inThread(texts.resolve(parent)))
        XCTAssertTrue(
            try face("in-thread-far", in: room).parts.first == .inThread(texts.resolve(L10n.room_timeline_in_thread)))
        guard case .reactions(let reactions)? = try face("reactions-many", in: room).parts.last else {
            return XCTFail("no reactions")
        }
        XCTAssertEqual(reactions.chips.count, 50)
        XCTAssertTrue(reactions.more == "+2")
        // Cut, and it says so.
        let long = try face("long", in: room)
        XCTAssertEqual(long.names, ["header", "text", "note"])
        XCTAssertTrue(long.notes == [texts.resolve(L10n.room_render_text_cut)])
        XCTAssertLessThanOrEqual(long.text.count, 300)
        XCTAssertLessThanOrEqual(long.text.plain.count, 12_400)
        // One letter with 200 marks above and below it.
        let tall = try face("tall", in: room).text.plain
        XCTAssertEqual(tall.count, 1)
        XCTAssertEqual(tall.unicodeScalars.count, 201)
    }

    func testARoomWithoutAMessage() async throws {
        try await start()
        let room = try await read("demo-empty")
        XCTAssertEqual(room.content, .empty)
        XCTAssertEqual(room.top, .start)
    }

    func testTheFirstPageIsHeldCutOrRefused() async throws {
        try await start()
        try await mock.answer(.history, .hold)
        var room = try open("demo-quiet")
        try await waitUntil("open", timeout: 30) { room.phase == .open && room.header != nil }
        try await waitUntil("the ring") { room.content == .loading && room.top == .loading }
        XCTAssertEqual(messages(room), [])
        try await mock.answer(.history, .ok)
        try await waitUntil("the page", timeout: 30) { room.content == .lines }
        XCTAssertEqual(messages(room).count, 5)
        XCTAssertEqual(room.top, .start)
        phone.app.setPath([], for: account.id)

        let failures: [(MockServer.Answer, String, LocalizedText)] = [
            (.cut, "demo-short", L10n.errors_network), (.error, "demo-notices", L10n.mobile_error_server_generic),
        ]
        for (answer, rid, sentence) in failures {
            try await mock.answer(.history, answer)
            room = try open(rid)
            try await waitUntil("failed", timeout: 30) { room.top == .failed(sentence) }
            XCTAssertEqual(room.phase, .open)
            XCTAssertEqual(room.content, .lines)
            XCTAssertEqual(messages(room), [])
            // Not by itself.
            let before = try await pages()
            room.topReached(room.view.number)
            try await quietWindow(0.2)
            let after = try await pages()
            XCTAssertEqual(after, before)
            try await mock.answer(.history, .ok)
            room.loadOlder()
            try await waitUntil("the page", timeout: 30) { !messages(room).isEmpty && room.top == .start }
            phone.app.setPath([], for: account.id)
        }
    }

    // Without a server

    func testSavedMessagesUntilTheServerAnswers() async throws {
        try await start()
        var room = try await read("demo-short")
        let shown = messages(room)
        XCTAssertEqual(shown.count, 12)
        try await background()
        account = nil
        try await phone.stop()
        try await mock.refuse(true)
        try await phone.start()
        account = try XCTUnwrap(phone.app.selectedAccount)
        try await waitUntil("the saved list", timeout: 30) { rooms.place("demo-short") != .waiting }
        room = try open("demo-short")
        try await waitUntil("the saved messages", timeout: 30) { room.savedRows && messages(room) == shown }
        XCTAssertNotEqual(room.top, .start)
        // From the saved messages on nothing blank is seen, not even for a moment.
        let blanks = Blanks(room)
        try await waitUntil("the page failed", timeout: 60) { if case .failed = room.top { true } else { false } }
        XCTAssertEqual(messages(room), shown)
        try await mock.refuse(false)
        account.reconnect()
        try await online()
        let id = try await mock.message(in: "demo-short", from: "leo", "Back again")
        try await waitUntil("the page and the new message", timeout: 30) {
            !room.savedRows && room.top == .start && messages(room) == shown + [id]
        }
        // Until the workspace's first load is in: it may begin the timeline anew.
        try await quietWindow(1)
        blanks.isOn = false
        XCTAssertEqual(blanks.seen, 0)
        XCTAssertEqual(messages(room), shown + [id])
    }

    // The end of a room

    func testARoomThatComesAfterThePersonWentBack() async throws {
        try await start()
        let gate = Gate()
        phone.core.holdRooms(at: gate)
        let model = FakeLife.Weak(object: try open("demo-quiet"))
        let workspace = FakeLife.Weak(object: account)
        try await waitUntil("a timeline", timeout: 30) { !phone.core.timelines.isEmpty }
        phone.app.setPath([], for: account.id)
        try await waitUntil("the model is freed") { model.object == nil }
        XCTAssertEqual(phone.core.count("detach"), 0)
        gate.open()
        try await waitUntil("let go of") { phone.core.count("detach") == 1 }
        XCTAssertEqual(phone.core.count("open"), 1)
        try await nothingWasRead()
        // Nothing holds the workspace any more either.
        phone.app.leave.ask(.remove, serverId: account.id)
        try await waitUntil("the question") { phone.app.leave.ask?.step == .confirm }
        account = nil
        phone.app.leave.confirmed()
        try await waitUntil("removed", timeout: 30) { phone.app.accounts.isEmpty }
        try await waitUntil("the workspace is freed") { workspace.object == nil }
    }

    func testARoomThatIsRemovedWhileItIsRead() async throws {
        try await start()
        let room = try await read("demo-quiet")
        let shown = messages(room)
        try await mock.remove("demo-quiet")
        try await waitUntil("back at the list", timeout: 30) { phone.app.places.isEmpty }
        XCTAssertNil(phone.app.room("demo-quiet"))
        try await waitUntil("let go of") { phone.core.count("detach") == 1 }
        try await waitUntil("the list without it", timeout: 30) { rooms.latest.sections.row("demo-quiet") == nil }
        try await quietWindow(0.2)
        let said = try XCTUnwrap(phone.app.messages.current)
        XCTAssertEqual(said.text, L10n.mobile_room_closed_gone)
        phone.app.messages.close(said.id)
        XCTAssertNil(phone.app.messages.current)
        // The page that slides away.
        XCTAssertTrue(messages(room) == shown)
    }

    func testASignOutWhileARoomIsRead() async throws {
        try await start()
        _ = try await read("demo-quiet")
        await account.signOut()
        XCTAssertEqual(phone.app.screen, .login(id: account.id))
        XCTAssertNil(phone.app.room("demo-quiet"))
        XCTAssertEqual(phone.core.count("detach"), 1)
        try await quietWindow(0.2)
        XCTAssertNil(phone.app.messages.current)
    }

    // Changes while it is read

    func testChangesWhileARoomIsRead() async throws {
        try await start()
        let room = try await read("demo-quiet")
        let before = messages(room)
        let id = try await mock.message(in: "demo-quiet", from: "leo", "A new line for the corner")
        try await waitUntil("the message", timeout: 30) { messages(room) == before + [id] }
        func revision() -> UInt64? { room.view.lines.first { $0.id == "m:\(id)" }?.revision }
        let (old, number) = (try XCTUnwrap(revision()), room.view.number)
        try await mock.edit(id, in: "demo-quiet", "Another line for the corner")
        try await waitUntil("the edit", timeout: 30) { revision().map { $0 != old } ?? false }
        XCTAssertGreaterThan(room.view.number, number)
        try await mock.typing("leo", in: "demo-quiet", true)
        try await waitUntil("typing", timeout: 30) { room.typing != nil }
        let typed = room.view.number
        try await mock.typing("leo", in: "demo-quiet", false)
        try await waitUntil("no typing", timeout: 30) { room.typing == nil }
        XCTAssertEqual(room.view.number, typed)
        try await mock.delete(id, in: "demo-quiet")
        try await waitUntil("the deletion", timeout: 30) { messages(room) == before }
    }

    func testARoomIsReadOnAfterTheBackground() async throws {
        try await start()
        let room = try await read("demo-quiet")
        let (before, epoch) = (messages(room), room.view.epoch)
        try await background()
        let id = try await mock.message(in: "demo-quiet", from: "leo", "Written while away")
        phone.app.scene(.active)
        try await online()
        try await waitUntil("the message", timeout: 30) { messages(room) == before + [id] }
        XCTAssertEqual(room.view.epoch, epoch)
        XCTAssertTrue(phone.app.room("demo-quiet") === room)
        XCTAssertEqual(phone.core.count("detach"), 0)
    }

    /// The person reads in the middle, and the message at the upper edge goes.
    func testTheMessageThatHoldsTheListIsDeleted() async throws {
        try await start()
        let room = try await read("demo-long")
        let old = room.view.lines
        let place = try XCTUnwrap(old.firstIndex { $0.id == "m:demo-long-h370" })
        let seen = old[place..<place + 6].enumerated().map { index, line in
            TimelineStanding.Line(line, top: 100 + CGFloat(index) * 60, bottom: 160 + CGFloat(index) * 60)
        }
        let standing = TimelineStanding(lines: seen, free: 100...460, isAtBottom: false)
        XCTAssertTrue(TimelineAnchor.hold(standing, new: old) == .line(id: "m:demo-long-h370", edge: .top, at: 100))
        try await mock.delete("demo-long-h370", in: "demo-long")
        try await waitUntil("the deletion", timeout: 30) { !room.view.lines.contains { $0.id == "m:demo-long-h370" } }
        guard case .line(let id, _, _)? = TimelineAnchor.hold(standing, new: room.view.lines) else {
            return XCTFail("nothing is held")
        }
        XCTAssertTrue(id == "m:demo-long-h371")
    }
}

/// Counts the changes of a room after which no message is seen.
@MainActor
private final class Blanks {
    var isOn = true
    private(set) var seen = 0
    private let room: RoomModel

    init(_ room: RoomModel) {
        self.room = room
        look()
    }

    private func look() {
        guard isOn else { return }
        let isBlank = withObservationTracking {
            room.content != .lines || !room.view.lines.contains(where: \.isMessage)
        } onChange: { [weak self] in
            // Before the change; the model makes the whole of it in one go.
            Task { @MainActor in self?.look() }
        }
        if isBlank { seen += 1 }
    }
}
