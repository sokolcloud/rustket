import XCTest

@testable import RustketKit

/// The rules for a message's pictures that Android has too.
final class FilesTableTests: XCTestCase {
    func testThePlaceOfAPicture() throws {
        let cases = try FilesTable.read().place
        XCTAssertFalse(cases.isEmpty)
        for one in cases {
            let place = PicturePlace.of(width: one.width, height: one.height)
            XCTAssertEqual(place, PicturePlace(width: one.wide, height: one.high), one.name)
        }
    }

    func testWhatATapOnAPictureDoes() throws {
        let cases = try FilesTable.read().picture
        for one in cases {
            XCTAssertEqual(PictureTap.on(one.shown, hasOriginal: one.original), one.does, one.name)
        }
        XCTAssertEqual(Set(cases.map(\.shown)), Set(PictureShown.allCases))
        XCTAssertEqual(Set(cases.map(\.does)), Set(PictureTap.allCases))
    }
}
