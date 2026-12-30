import RustketCore
import XCTest

@testable import RustketKit

/// A room with threads in a whole app over fakes, each page with a list that plays the screen: "p" has the replies
/// "r1" and "r2", of which the room shows "r2" too, and "q" begins another thread. No failure prints a text.
@MainActor
class ThreadTestCase: KeptTextsTestCase {
    @MainActor
    struct Page {
        let model: RoomModel
        let room: FakeRoom
        let list: ScreenList

        var composer: ComposerModel { model.writing.composer }
        var detached: Int { room.count("detach") }
        /// What stands before the person's eyes, as the core knows it.
        var seen: Set<String> { room.isShown ? Set(room.viewings.last ?? []) : [] }
    }

    static let general = Chat(rid: "general")
    static let thread = Chat(rid: "general", thread: "p")
    static let named = "Lounge (Server a)"

    let parent = Records.message("p", at: 10, body: RowRecords.plain("the plan"), thread: Records.summary(2))
    let first = Records.message("r1", at: 20, mine: true, tmid: "p")
    let second = Records.message("r2", at: 30, tmid: "p", inThread: "the plan")
    let question = Records.message("q", at: 40, body: RowRecords.plain("a question"), thread: Records.summary(1))
    private var timelines: UInt64 = 1000

    var top: HomePlace? { app.places.last }

    override func setUp() async throws {
        try await super.setUp()
        a.onTarget { asked in
            guard case .id(let rid) = asked else { throw FfiError.UnknownRoom }
            return Records.timeline([Records.message("m-\(rid)")], rid: rid)
        }
    }

    /// The page of this place once it is open, with these rows drawn. `parent`: of a thread.
    func page(
        _ chat: Chat, _ rows: [MessageRow], thread: ThreadInfo? = nil, line: UInt = #line
    ) async throws -> Page {
        let model = try XCTUnwrap(app.room(chat), line: line)
        model.draw(in: Records.setting())
        try await waitUntil("open, line \(line)") { model.phase == .open }
        let room = try XCTUnwrap(a.opened.last { $0.chat == chat }, line: line)
        let page = Page(model: model, room: room, list: ScreenList(model))
        try await publish(rows, in: page, thread: thread)
        page.list.toEnd()
        try await page.list.stand()
        return page
    }

    func publish(
        _ rows: [MessageRow], in page: Page, thread: ThreadInfo? = nil, more: Bool = false
    ) async throws {
        timelines += 1
        let number = timelines
        let known = page.room.tmid().map { thread ?? Records.thread($0, parent: $0 == "p" ? parent : nil) }
        try page.room.publish(
            Records.timeline(rows, rid: page.room.rid(), more: more, version: number, thread: known))
        try await waitUntil("taken") { page.model.newest?.version == number }
    }

    func enterRoom() async throws -> Page {
        app.open(.chat(Self.general))
        return try await page(Self.general, [parent, second, question])
    }

    /// By the line at its first message.
    func enterThread(from under: Page, _ id: String = "p", _ rows: [MessageRow]? = nil) async throws -> Page {
        app.openThread(of: id, in: under.model)
        return try await page(Chat(rid: "general", thread: id), rows ?? [first, second])
    }

    /// What the app says in short messages, all of it.
    func messages() -> [LocalizedText] {
        var all: [LocalizedText] = []
        while let next = app.messages.current {
            all.append(next.text)
            app.messages.close(next.id)
        }
        return all
    }

    func isAt(_ chats: Chat..., line: UInt = #line) {
        XCTAssertTrue(app.places == chats.map(HomePlace.chat), line: line)
    }

    func back(line: UInt = #line) {
        XCTAssertFalse(app.places.isEmpty, line: line)
        app.setPath(app.places.dropLast(), for: "a")
    }
}
