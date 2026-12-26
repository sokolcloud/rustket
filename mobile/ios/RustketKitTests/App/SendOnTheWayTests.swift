import RustketCore
import XCTest

@testable import RustketKit

/// A message is sent while the server is still asked where a quote leads.
@MainActor
final class SendOnTheWayTests: XCTestCase {
    private let account = FakeAccount("a")
    private var app: AppModel!

    override func setUp() async throws {
        account.set(Records.state(2, id: "a", phase: .signedIn, connection: .online, user: "alice"))
        let section = RoomSection(
            id: "channels", kind: nil, title: .verbatim(text: "x"), rooms: [Records.row("general")], folded: nil)
        account.set(RoomListSnapshot(revision: 2, filter: "", loaded: true, sections: [section]))
        app = AppModel(core: FakeCore([account]), clock: ManualClock().model, log: { _ in })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .home(id: "a") }
    }

    override func tearDown() async throws {
        try await closeInTime(app)
        app = nil
    }

    /// `isLate`: the answer about the quote comes after the message is there.
    private func sendOnTheWay(isLate: Bool) async throws -> (RoomModel, FakeRoom) {
        app.open(.room(rid: "general"))
        let model = try XCTUnwrap(app.room("general"))
        try await waitUntil("open") { model.phase == .open }
        let room = try XCTUnwrap(account.opened.last)
        try room.publish(Records.timeline([Records.message("m1", at: 1000)]))
        let (quote, message, found) = (Gate(), Gate(), Gate())
        room.onQuote { _ in
            await quote.pass()
            return nil
        }
        room.onReveal { _ in
            await found.pass()
            return .shown
        }
        room.onSend { _ in await message.pass() }
        let way = Task { await app.follow(quote: "q1", of: "m1", in: model) }
        try await waitUntil("asked") { room.count("quote q1") == 1 }
        let composer = model.writing.composer
        composer.send("hello", base: composer.version)
        try await waitUntil("the call") { room.count("send") == 1 }
        func arrive() async throws {
            message.open()
            try await waitUntil("the message") { composer.sent == 1 }
            model.reading.sent()
        }
        if isLate { try await arrive() }
        quote.open()
        await way.value
        if !isLate {
            XCTAssertTrue(model.reading.seeks, "the message may be refused")
            try await arrive()
        }
        found.open()
        return (model, room)
    }

    func testAQuoteThatIsFoundAfterTheMessageLeadsNowhere() async throws {
        let (model, room) = try await sendOnTheWay(isLate: true)
        XCTAssertFalse(model.reading.seeks, "the quote takes the person away")
        try await quietWindow(0.05)
        XCTAssertEqual(room.count("reveal q1"), 0)
    }

    func testAQuoteThatIsFoundBeforeTheMessageEndsWithIt() async throws {
        let (model, _) = try await sendOnTheWay(isLate: false)
        XCTAssertFalse(model.reading.seeks, "the quote takes the person away")
    }
}
