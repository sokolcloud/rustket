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

    func testAPageThatNobodySees() {
        XCTAssertEqual(said([.field, readOnly], isSeen: false), [nil, nil])
        var end = FieldEnd()
        _ = end.next(.field, isSeen: true)
        XCTAssertNil(end.next(readOnly, isSeen: false))
        XCTAssertNil(end.next(muted, isSeen: true), "said late")
    }
}
