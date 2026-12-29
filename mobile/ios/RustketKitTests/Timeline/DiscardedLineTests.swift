import RustketCore
import XCTest

@testable import RustketKit

final class DiscardedLineTests: XCTestCase {
    private let old = DiscardedLineTests.lines("a", "b", "c")

    /// Between a day and the list's own last line.
    private static func lines(_ messages: String..., revision: UInt64 = 7) -> [TimelineLine] {
        func other(_ id: String) -> TimelineLine { TimelineLine(id: id, atMs: 0, isMessage: false) }
        return [other("top"), other("d:2026-12-21")]
            + messages.map { TimelineLine(id: "m:\($0)", revision: $0 == "b" ? revision : 1, atMs: 0) }
            + [other("end")]
    }

    private func next(_ id: String, _ new: [TimelineLine]) -> DiscardedLine.Next {
        let row = RowRecords.row()
        let value = RowValue(
            MessageRow(
                id: id, revision: id == "b" ? 7 : 1, tsMs: row.tsMs, author: row.author, body: row.body, edited: false,
                thread: nil, tmid: nil, inThread: nil, attachments: [], moreAttachments: 0, partHidden: false,
                reactions: [], moreReactions: 0, delivery: .sending, ephemeral: false, followsPrevious: false),
            in: RowRecords.context())
        return DiscardedLine(value).next(from: old, to: new)
    }

    func testTheNextMessageElseTheOneAbove() {
        XCTAssertEqual(next("b", Self.lines("a", "c")), .line("m:c"))
        XCTAssertEqual(next("c", Self.lines("a", "b")), .line("m:b"))
        XCTAssertEqual(next("a", Self.lines("b", "c")), .line("m:b"))
        // The next one went with it; one that is new is no neighbour.
        XCTAssertEqual(next("b", Self.lines("a", "d")), .line("m:a"))
        XCTAssertEqual(next("b", Self.lines()), .nowhere)
    }

    /// The server takes its time, and somebody reacts to it meanwhile.
    func testOneThatIsToBeDeletedMayChangeBeforeItGoes() {
        let one = DiscardedLine(deleted: "b")
        XCTAssertEqual(one.next(from: old, to: old), .notYet)
        let changed = Self.lines("a", "b", "c", revision: 8)
        XCTAssertEqual(one.next(from: old, to: changed), .notYet)
        XCTAssertEqual(one.next(from: changed, to: Self.lines("a", "c")), .line("m:c"))
        XCTAssertEqual(one.next(from: changed, to: Self.lines("a")), .line("m:a"))
        XCTAssertEqual(one.next(from: Self.lines("a", "c"), to: Self.lines("a")), .nowhere)
    }

    func testOnlyOnceItHasGone() {
        XCTAssertEqual(next("b", old), .notYet)
        // It was sent before the tap: it stays, and VoiceOver on it.
        XCTAssertEqual(next("b", Self.lines("a", "b", "c", revision: 8)), .nowhere)
        XCTAssertEqual(next("x", old), .nowhere)
    }
}
