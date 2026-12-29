import RustketCore
import XCTest

@testable import RustketKit

/// Where the list goes when a message is sent and the person goes somewhere else too: what they wished last holds, and
/// a send is wished at the tap. The text goes through the room's own composer.
@MainActor
final class SendWishTests: XCTestCase {
    private let account = FakeAccount()
    private let tracker = CallTracker()
    private let clock = ManualClock()
    private var model: RoomModel!
    private var room: FakeRoom!
    private var list: ScreenList!
    private var version: UInt64 = 1

    private var reading: ReadingModel { model.reading }
    private var composer: ComposerModel { model.writing.composer }

    override func tearDown() async throws { try await close() }

    private func close() async throws {
        model?.close()
        model = nil
        try await waitUntil("every call back") { tracker.running == 0 }
    }

    private func timeline(_ numbers: ClosedRange<Int>, first: String? = "m-55") -> TimelineSnapshot {
        version += 1
        return Records.timeline(
            numbers.map { Records.message("m-\($0)", at: Int64($0) * 1000) }, more: true,
            reading: first == nil ? .olderMessages : .firstUnread, first: first, version: version)
    }

    /// 50 messages, `last` the last one on screen.
    private func open(last: String, first: String? = "m-55") async throws {
        try await close()
        model = RoomModel(
            chat: Chat(rid: "general"), account: account, tracker: tracker,
            around: RoomSurroundings(clock: clock.model, isInFront: { true }), onGone: {}, log: { _ in })
        model.draw(in: Records.setting())
        try await waitUntil("open") { model.phase == .open }
        room = try XCTUnwrap(account.opened.last)
        try room.publish(timeline(51...100, first: first))
        try await waitUntil("drawn") { model.view.lines.count > 50 }
        list = ScreenList(model)
        try list.put(last)
        try await list.stand()
    }

    private enum Answer: CaseIterable {
        case taken
        /// Nobody knows what became of the call, but the row is there.
        case unsure
    }

    /// The tap on "Send". The room answers once the gate is open.
    private func send(_ answer: Answer = .taken) async throws -> Gate {
        let gate = Gate()
        room.onSend { [room] text in
            await gate.pass()
            guard answer == .unsure else { return }
            let now = room!.snapshot()
            let row = Records.message("own-1", body: RowRecords.plain(text), mine: true, delivery: .sending)
            try room!.publish(Records.changed(now, rows: now.rows + [row]))
            throw FfiError.Cancelled
        }
        composer.send("hello", base: composer.version)
        try await waitUntil("the call") { room.count("send") == 1 }
        return gate
    }

    /// The message is there, and the page hears of it.
    private func arrive(_ gate: Gate) async throws {
        gate.open()
        try await waitUntil("the message") { composer.sent == 1 }
        reading.sent()
    }

    private func look(_ isThere: Bool) {
        list.place.hasAppeared = isThere
        list.lay()
    }

    func testWhoGoesElsewhereAfterTheTapStaysThere() async throws {
        let ways: [(String, @MainActor (ReadingModel) -> Void)] = [
            ("a message", { $0.show("m-60") }), ("a finger", { $0.touched() }),
            ("the first unread", { $0.jumpToFirstUnread() }), ("the status bar", { $0.moved($0.moves()) }),
            ("a link", { $0.stopSeek() }),
        ]
        for (way, go) in ways {
            for isOnScreen in [true, false] {
                for answer in Answer.allCases {
                    let what = "\(way), on screen \(isOnScreen), \(answer)"
                    try await open(last: "m-80")
                    XCTAssertNotNil(reading.toNewest)
                    let gate = try await send(answer)
                    go(reading)
                    if !isOnScreen { look(false) }
                    try await arrive(gate)
                    XCTAssertNotEqual(reading.target?.place, .newest, what)
                    look(true)
                    XCTAssertNotEqual(reading.target?.place, .newest, "\(what), afterwards")
                    if way == "a message" {
                        try await waitUntil("\(what): the message") { reading.target?.place == .line("m:m-60") }
                    }
                }
            }
        }
    }

    /// Also from the list's end, where there is no way to it: the search must not take the person away afterwards.
    func testWhoSendsOnTheWayToAMessageGoesToTheEnd() async throws {
        for last in ["m-80", "m-100"] {
            for isOnScreen in [true, false] {
                for answer in Answer.allCases {
                    let what = "from \(last), on screen \(isOnScreen), \(answer)"
                    try await open(last: last)
                    let found = Gate()
                    room.onReveal { _ in
                        await found.pass()
                        return .shown
                    }
                    reading.show("m-60")
                    try await waitUntil("looked for") { room.count("reveal m-60") == 1 }
                    let gate = try await send(answer)
                    XCTAssertTrue(reading.isSeeking, "\(what): the message may be refused")
                    if !isOnScreen { look(false) }
                    try await arrive(gate)
                    XCTAssertFalse(reading.isSeeking, what)
                    look(true)
                    XCTAssertEqual(reading.target?.place, last == "m-80" ? .newest : nil, what)
                    let target = reading.target
                    found.open()
                    try await waitUntil("found") { tracker.running == 0 }
                    try await quietWindow(0.05)
                    XCTAssertEqual(reading.target, target, "\(what): taken away again")
                }
            }
        }
    }

    /// Older pages are loaded on the way to the first unread message.
    func testWhoSendsWhilePagesLoadGoesToTheEnd() async throws {
        for last in ["m-80", "m-100"] {
            try await open(last: last, first: nil)
            let page = Gate()
            room.onOlder([timeline(1...100, first: "m-20")], at: page)
            reading.jumpToFirstUnread()
            try await waitUntil("asked") { room.count("older") == 1 }
            XCTAssertTrue(reading.isJumping)
            let gate = try await send()
            try await arrive(gate)
            XCTAssertFalse(reading.isJumping, last)
            XCTAssertEqual(reading.target?.place, last == "m-80" ? .newest : nil, last)
            let target = reading.target
            page.open()
            try await waitUntil("the page") { tracker.running == 0 }
            try await quietWindow(0.05)
            XCTAssertEqual(reading.target, target, "\(last): taken away again")
        }
    }

    /// From the list's end the list has set out, and does not say yet that it is away.
    func testWhoSendsAsTheListSetsOutGoesToTheEnd() async throws {
        try await open(last: "m-100")
        reading.show("m-60")
        try await waitUntil("on the way") { reading.target?.place == .line("m:m-60") }
        XCTAssertNil(reading.toNewest)
        let gate = try await send()
        try await arrive(gate)
        XCTAssertEqual(reading.target?.place, .newest)
    }

    func testARefusedMessageLeavesTheWay() async throws {
        try await open(last: "m-80")
        let found = Gate()
        room.onReveal { _ in
            await found.pass()
            return .shown
        }
        reading.show("m-60")
        room.onSend { _ in throw FfiError.MessageTooLong(max: 1) }
        composer.send("hello", base: composer.version)
        try await waitUntil("refused") { composer.failures == 1 }
        XCTAssertTrue(reading.isSeeking)
        found.open()
        try await waitUntil("there") { reading.target?.place == .line("m:m-60") }
    }
}
