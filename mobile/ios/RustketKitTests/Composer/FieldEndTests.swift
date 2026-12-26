import RustketCore
import XCTest

@testable import RustketKit

final class FieldEndTests: XCTestCase {
    private let readOnly = ComposerLine.closed(L10n.room_composer_block_read_only)
    private let muted = ComposerLine.closed(L10n.room_composer_block_muted)

    private func said(_ lines: [ComposerLine], isSeen: Bool = true) -> [LocalizedText?] {
        var end = FieldEnd()
        return lines.map { end.next($0, isSeen: isSeen) }
    }

    func testOnceForEachField() {
        XCTAssertEqual(said([.unknown, .field, readOnly]), [nil, nil, L10n.room_composer_block_read_only])
        XCTAssertEqual(
            said([.field, readOnly, muted, .field, muted]),
            [nil, L10n.room_composer_block_read_only, nil, nil, L10n.room_composer_block_muted])
    }

    func testARoomThatIsClosedFromTheBeginning() {
        XCTAssertEqual(said([.unknown, readOnly, muted]), [nil, nil, nil])
        XCTAssertEqual(said([readOnly]), [nil])
    }

    /// The question says its own words; what comes after it without a field is the end of the field all the same.
    func testAQuestionInItsPlace() {
        XCTAssertEqual(said([.field, .question(.roomOff), .field]), [nil, nil, nil])
        XCTAssertEqual(said([.field, .question(.roomOff), muted]), [nil, nil, L10n.room_composer_block_muted])
        XCTAssertEqual(said([.question(.roomOff), muted]), [nil, nil])
    }

    /// A message comes back because the room was closed: whichever is told first says it.
    func testAMessageThatComesBackForTheSameReason() {
        let (why, other) = (L10n.room_composer_block_read_only, L10n.mobile_composer_not_connected)
        var end = FieldEnd()
        _ = end.next(.field, isSeen: true)
        XCTAssertEqual(end.next(readOnly, isSeen: true), why)
        XCTAssertFalse(end.tells(why))
        XCTAssertTrue(end.tells(other))
        _ = end.next(.field, isSeen: true)
        XCTAssertTrue(end.tells(other))
        XCTAssertTrue(end.tells(other), "the same failure twice is two of them")
        XCTAssertTrue(end.tells(why))
        XCTAssertNil(end.next(readOnly, isSeen: true))
        _ = end.next(.field, isSeen: true)
        XCTAssertEqual(end.next(readOnly, isSeen: true), why, "closed once more")
        // Closed while nobody looked.
        _ = end.next(.field, isSeen: true)
        XCTAssertNil(end.next(readOnly, isSeen: false))
        XCTAssertTrue(end.tells(why))
    }

    func testAPageThatNobodySees() {
        XCTAssertEqual(said([.field, readOnly], isSeen: false), [nil, nil])
        var end = FieldEnd()
        _ = end.next(.field, isSeen: true)
        XCTAssertNil(end.next(readOnly, isSeen: false))
        XCTAssertNil(end.next(muted, isSeen: true), "said late")
    }
}
