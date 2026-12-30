import RustketCore
import XCTest

@testable import RustketKit

private typealias R = RowRecords

/// The app with a room on screen from which cards and reports are opened.
@MainActor
class PeopleTestCase: WritingAppTestCase {
    var model: RoomModel!
    var room: FakeRoom!
    /// How many failures the log has named.
    var failures = 0

    var people: People { app.accounts[0].people }
    /// Of the fake account.
    var asked: FakePeople { a.people }
    var card: CardModel? { people.card }

    override func setUp() async throws {
        try await super.setUp()
        (model, room) = try await open(Records.message("m", at: 1000, body: R.plain("words")))
    }

    override func tearDown() async throws {
        let lines = log.lines
        XCTAssertEqual(lines.count, failures, "the log")
        for secret in ["Bob", "bob", "u-bob", "secret words", "Lounge", "general", "demo"] {
            XCTAssertFalse(lines.contains { $0.contains(secret) })
        }
        (model, room) = (nil, nil)
        try await super.tearDown()
        XCTAssertTrue(a.opened.allSatisfy { $0.count("detach") == 1 }, "a room is still held")
    }

    /// The card of an author, read.
    func shown(_ card: UserCard) async throws -> CardModel {
        asked.shows(card)
        app.openCard(ofAuthor: card.userId, in: model)
        let opened = try XCTUnwrap(self.card)
        try await waitUntil("read") { opened.person != nil && !opened.isReading }
        return opened
    }

    /// The question of `action`, answered.
    func confirm(_ action: MemberAction, _ card: CardModel) throws {
        card.choose(action)
        let question = try XCTUnwrap(card.question)
        XCTAssertTrue(question.offer.action == action)
        card.answer(question.number, yes: true)
        XCTAssertNil(card.question)
        XCTAssertTrue(card.underWay == action)
    }

    /// The app ends only once the gate has let the calls go on, and tells nothing.
    func assertTheEndWaits(_ gate: Gate) async throws {
        let app = app!
        var isClosed = false
        let end = Task {
            await app.close()
            isClosed = true
        }
        try await quietWindow(0.1)
        XCTAssertFalse(isClosed)
        gate.open()
        await end.value
        XCTAssertNil(app.messages.current)
    }

    /// Nothing more comes of what has been answered.
    func settled() async throws { try await quietWindow(0.05) }

    func told(_ what: String = "told") async throws -> LocalizedText {
        try await waitUntil(what) { app.messages.current != nil }
        return try said()
    }

    /// It names the room when it is told anywhere else.
    func assert(_ told: LocalizedText, is text: LocalizedText, onTop: Bool, _ what: String, line: UInt = #line) {
        guard !onTop else { return XCTAssertEqual(told, text, what, line: line) }
        XCTAssertEqual(told.key, L10n.mobile_notice_in_room(room: "", text: text).key, what, line: line)
        XCTAssertEqual(told.nested("text"), text.key, what, line: line)
        XCTAssertTrue(Texts.english.resolve(told).contains("Lounge"), what, line: line)
    }

    /// Each way to leave a card or a report, but for its own button.
    var leaves: [(String, @MainActor () -> Void)] {
        [
            ("the room is left", { self.leave() }),
            (
                "another page",
                { self.app.navigator.path = HomePath(server: "a", places: [.room(rid: "general"), .account]) }
            ),
            ("another room", { self.app.navigator.path = HomePath(server: "a", places: [.room(rid: "random")]) }),
            ("another workspace", { self.app.navigator.path = HomePath(server: "b", places: []) }),
        ]
    }

    /// Each way that can still run when something is opened over the room. The server answers when the gate opens;
    /// `lets`: the room that is let go of then.
    var waysOut: [(what: String, lets: String?, begin: @MainActor (Gate) async throws -> Void)] {
        [
            // First: the lists that come afterwards have its room.
            (
                "a link from outside", nil,
                { _ in
                    self.core.onLink { _ in .openRoom(serverId: "a", rid: "later", path: nil, messageId: nil) }
                    self.app.handleLink("rocketchat://x")
                    try await waitUntil("waited for") { self.app.roomRequest != nil }
                }
            ),
            (
                "Message", "d-bob",
                { gate in
                    self.asked.onOpen { _ in
                        await gate.pass()
                        return Records.timeline(rid: "d-bob")
                    }
                    let before = self.asked.deeds.count
                    self.app.write(to: try await self.shown(PeopleRecords.card()))
                    try await waitUntil("asked") { self.asked.deeds.count == before + 1 }
                }
            ),
            (
                "a link in a message", "outside",
                { gate in
                    self.a.onTarget { _ in
                        await gate.pass()
                        return Records.timeline(rid: "outside")
                    }
                    let before = self.a.targets.count
                    self.follow(.room(rid: "outside"))
                    try await waitUntil("asked") { self.a.targets.count == before + 1 }
                }
            ),
            (
                "a message of this room", nil,
                { gate in
                    self.room.onLocate { _ in
                        await gate.pass()
                        throw FfiError.Timeout
                    }
                    self.follow(.room(rid: "general"))
                    try await waitUntil("looked for") { self.model.reading.seeks }
                }
            ),
        ]
    }

    private func follow(_ target: RoomTarget) {
        a.onLink { _ in LinkTarget(target: target, messageId: "old") }
        let (app, model) = (app!, model!)
        Task { _ = await app.follow(link: "https://a.example.com/x", in: model) }
    }

    /// `open` ends each of them: the page and what lies over it stay, whatever comes.
    func assertNoWayTakesIt(_ open: @MainActor () throws -> PersonOver) async throws {
        for (index, (what, lets, begin)) in waysOut.enumerated() {
            let gate = Gate()
            try await begin(gate)
            let over = try open()
            XCTAssertNil(app.roomRequest, what)
            XCTAssertFalse(model.reading.seeks, what)
            XCTAssertFalse(app.isOnTheWay, what)
            gate.open()
            if let lets {
                try await waitUntil("\(what): let go") {
                    a.opened.contains { $0.rid() == lets && $0.count("detach") == 1 }
                }
            }
            let next = list(UInt64(50 + index), "general", "random", "later")
            a.set(next)
            try a.observer?.onRoomList(list: next)
            try await waitUntil("\(what): the list") { app.accounts[0].rooms.latest.revision == next.revision }
            try await settled()
            XCTAssertEqual(app.places, [.room(rid: "general")], what)
            XCTAssertEqual(people.over?.number, over.number, what)
            XCTAssertNil(app.messages.current, what)
            try await back()
        }
    }

    func back() async throws {
        leave()
        app.navigator.path = HomePath(server: "a", places: [])
        let version = UInt64(a.opened.count) * 1000
        (model, room) = try await open(Records.message("m", at: 1000, body: R.plain("words")), version: version)
    }
}
