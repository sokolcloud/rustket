import RustketCore
import XCTest

@testable import RustketKit

/// A flow in which messages are written. At its end the room of the server and the requests are what the test says,
/// and no word that was typed stands in a log line or a printed value. A failure names no text.
@MainActor
class WritingFlowTestCase: TimelineFlowTestCase {
    static let quiet = "demo-quiet"

    var room: RoomModel!
    var field: FakeField!
    private var typed: Set<String> = []
    /// Of the room before anything was written.
    private var before = 0

    var composer: ComposerModel { room.writing.composer }
    var time: FakeTime { phone.sendingTime }

    override func tearDown() async throws {
        if phone?.app != nil { nothingTypedIsPrinted() }
        (room, field) = (nil, nil)
        try await super.tearDown()
    }

    private func nothingTypedIsPrinted() {
        var printed = phone.log.lines.joined(separator: "\n")
        let app = phone.app!
        var values: [Any] = [app, app.messages, time] + app.accounts
        if let room {
            values += [room, room.writing, room.writing.composer, room.writing.said as Any, room.view]
            values += [composer.note as Any, composer.error as Any]
        }
        for value in values {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        if let lines = CoreLog.shared?.lines { printed += lines.joined(separator: "\n") }
        XCTAssertEqual(typed.filter { printed.contains($0) }.count, 0, "a typed text is printed")
    }

    // The person

    func enterRoom(_ rid: String = quiet) async throws {
        try await start()
        try await openRoom(rid)
        before = try await mock.history(rid).count
    }

    func openRoom(_ rid: String = quiet) async throws {
        room = try await read(rid)
        // What a row offers depends on the header.
        let rows: @Sendable (RoomHeader) -> RowContext = {
            RowContext($0, formats: RowRecords.formats(), texts: .english, me: "maya", now: Records.noon)
        }
        room.draw(in: TimelineSetting(zone: .gmt, now: { Records.noon }, rows: rows))
        field = FakeField(composer)
    }

    func leave() { phone.app.setPath([], for: account.id) }

    /// Types and taps on "Send". The words are looked for in all that is printed: none that stands there anyway.
    func write(_ text: String) {
        type(text)
        field.send()
    }

    func type(_ text: String) {
        typed.insert(text)
        field.type(text)
    }

    // The room

    /// As the core published it last. The room has it a moment later: before a test asks the room it waits for
    /// `room.newest`.
    var now: TimelineSnapshot? { phone.core.timelines.last { $0.rid == room.rid } }

    /// The person's messages with this text.
    func rows(_ text: String) -> [MessageRow] {
        (now?.rows ?? []).filter { row in
            guard row.author.isMe, case .rich(let rich, _) = row.body else { return false }
            return rich.blocks.flatMap(\.spans).map(\.text).joined() == text
        }
    }

    enum Ends {
        case sending, sent, notSent
        /// The core sends it by itself; nil: for whatever reason not yet.
        case waits(WaitReason?)
    }

    /// The one row with this text has come to this; its id.
    @discardableResult
    func row(_ text: String, _ ends: Ends, line: UInt = #line) async throws -> String {
        try await waitUntil("a row that is \(ends), line \(line)", timeout: 30) {
            guard let row = rows(text).first else { return false }
            return switch ends {
            case .sending: row.delivery == .sending
            case .sent: row.delivery == .sent
            case .notSent: row.isFailed && !row.maybeSent
            case .waits(nil): row.isWaiting
            case .waits(let reason?): row.delivery == .waiting(reason: reason)
            }
        }
        XCTAssertEqual(rows(text).count, 1, line: line)
        return try XCTUnwrap(rows(text).first?.id)
    }

    /// Written, and on its way until the mock is told otherwise.
    func hold(_ text: String) async throws {
        try await mock.answer(.send, .hold)
        write(text)
        try await row(text, .sending)
        // The row can come before the call's answer, and before the server has the message.
        try await waitUntil("the send waits") { composer.state == .waiting }
        try await arrived(text)
    }

    /// The server has the message: only one that is there stays there when its answer breaks off.
    func arrived(_ text: String, line: UInt = #line) async throws {
        let end = Date().addingTimeInterval(30)
        while try await !mock.sent().contains(where: { $0.text == text && $0.stored }) {
            guard Date() < end else { throw TimedOut(what: "a message at the server, line \(line)") }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
    }

    /// The server has the request, answered or not: what is discarded before is never sent.
    func asked(_ text: String, line: UInt = #line) async throws {
        let end = Date().addingTimeInterval(30)
        while try await !mock.sent().contains(where: { $0.text == text }) {
            guard Date() < end else { throw TimedOut(what: "a request at the server, line \(line)") }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
    }

    func ready() async throws {
        try await waitUntil("the button", timeout: 30) { composer.state == .ready }
        field.update()
    }

    func said(_ text: LocalizedText, line: UInt = #line) async throws {
        try await waitUntil("the sentence, line \(line)", timeout: 30) { phone.app.messages.current != nil }
        XCTAssertTrue(phone.app.messages.current?.text == text, line: line)
        phone.app.messages.close(phone.app.messages.current?.id ?? -1)
        XCTAssertNil(phone.app.messages.current, line: line)
    }

    /// The room on the server holds these messages, each once and in this order, after those from before; and these
    /// requests were made: the text, and whether it was stored. The core tries again by itself what the server did not
    /// store: such requests of one after the other count once.
    func server(
        holds texts: [String], sent requests: [(String, Bool)], in rid: String = quiet, line: UInt = #line
    ) async throws {
        let stored = try await mock.history(rid).dropFirst(before)
        let sent: [MockServer.Outgoing] = try await mock.sent().reduce(into: []) { all, next in
            if let last = all.last, last.id == next.id, !last.stored, !next.stored { return }
            all.append(next)
        }
        XCTAssertTrue(stored.map(\.msg) == texts, "the room, \(stored.count) messages", line: line)
        XCTAssertTrue(sent.map(\.text) == requests.map(\.0), "the requests, \(sent.count)", line: line)
        XCTAssertEqual(sent.map(\.stored), requests.map(\.1), line: line)
        // A retry has the id of the first request.
        for text in Set(sent.map(\.text)) {
            XCTAssertEqual(Set(sent.filter { $0.text == text }.map(\.id)).count, 1, line: line)
        }
        let ids = Dictionary(grouping: sent, by: \.text).compactMapValues { $0.first?.id }
        for message in stored { XCTAssertEqual(message.id, ids[message.msg], line: line) }
    }

    /// The time of the system was given back once for each time it was asked for.
    func timeEnded(_ times: Int, line: UInt = #line) {
        XCTAssertEqual(time.started, times, line: line)
        XCTAssertEqual(time.ended, Array(1..<(times + 1)), line: line)
    }
}
