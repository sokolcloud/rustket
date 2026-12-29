import RustketCore
import XCTest

@testable import RustketKit

/// When a room's notifications go because it was read elsewhere, against the table that holds Android's rule too
/// (docs/mobile.md, "Rule tables").
final class ReadElsewhereTableTests: XCTestCase {
    private func list(_ one: ReadElsewhereCase) -> RoomListSnapshot {
        let unread = Indicator(count: 1, variant: nil, dot: false, highlighted: false, marked: true)
        let rows = [one.row].compactMap { $0 }.map { row in
            Records.row(
                "r1", indicator: row.read ? Records.quiet : unread, lastSeen: row.lastSeen,
                lastMessage: row.lastMessage, isOwn: row.own)
        }
        let section = RoomSection(id: "all", kind: nil, title: .verbatim(text: "all"), rooms: rows, folded: nil)
        return Records.list(loaded: true, filter: one.filter, caughtUp: one.caughtUp, section)
    }

    private func note(_ push: ReadElsewhereCase.Push) -> PushNote {
        switch push.kind {
        case .message: Records.note("a", "r1", sent: push.sent)
        case .thread: Records.note("a", "r1", thread: "t1", sent: push.sent)
        case .threadUnknown: Records.note("a", "r1", isInThread: true, sent: push.sent)
        case .call: Records.note("a", "r1", isCall: true, sent: push.sent)
        case .idOnly: Records.note("a", "r1", kind: .idOnly, sent: push.sent)
        }
    }

    func testTheTableHolds() throws {
        let cases = try ReadElsewhereTable.read().goes
        XCTAssertFalse(cases.isEmpty)
        XCTAssertEqual(Set(cases.map(\.name)).count, cases.count, "two cases of one name")
        for one in cases {
            let readUpTo = ReadElsewhere.readUpTo(list(one))
            let account = Records.account(
                "a", phase: .signedIn, user: "user-a",
                list: .init(revision: 1, isLoaded: true, isCaughtUp: one.caughtUp, unread: 0, readUpTo: readUpTo))
            let rooms = ReadElsewhere.rooms(of: one.pushes.map(note), accounts: [account])
            XCTAssertEqual(rooms.count, one.goes ? 1 : 0, one.name)
        }
        XCTAssertEqual(
            Set(cases.flatMap(\.pushes).map(\.kind)), Set(ReadElsewhereCase.Push.Kind.allCases),
            "every kind has a case")
    }

    /// A thread's own always stays, whatever goes of its room.
    func testAThreadsOwnIsOfNoRoom() {
        XCTAssertNil(ReadElsewhere.room(of: Records.note("a", "r1", thread: "t1", sent: 1)))
        XCTAssertNotNil(ReadElsewhere.room(of: Records.note("a", "r1", isInThread: true, sent: 1)))
    }

    func testWhatIsUnknownFailsTheReading() throws {
        func read(_ text: String) throws -> ReadElsewhereCase {
            try JSONDecoder().decode(ReadElsewhereCase.self, from: Data(text.utf8))
        }
        func text(kind: String, more: String = "", goes: String = #","goes":true"#) -> String {
            #"{"name":"x","caughtUp":true,"filter":"","row":null,"pushes":[{"sent":null,"kind":"\#(kind)"\#(more)}]"#
                + goes + "}"
        }
        XCTAssertNoThrow(try read(text(kind: "message")))
        XCTAssertThrowsError(try read(text(kind: "other")))
        XCTAssertThrowsError(try read(text(kind: "message", more: #","more":1"#)))
        XCTAssertThrowsError(try read(text(kind: "message", goes: "")))
    }

    func testWhatIsAFurtherReading() {
        for (next, known, isFurther) in [
            ([:], ["a": 1], false), (["a": 1], [:], true), (["a": 1], ["a": 1], false), (["a": 1], ["a": 2], false),
            (["a": 1, "b": 3], ["a": 1, "b": 2], true),
        ] as [([String: Int64], [String: Int64], Bool)] {
            XCTAssertEqual(ReadElsewhere.isFurther(next, than: known), isFurther, "\(next.count) and \(known.count)")
        }
    }
}
