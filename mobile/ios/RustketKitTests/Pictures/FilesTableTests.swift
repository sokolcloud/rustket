import RustketCore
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

    func testWhatATapOnAFileDoes() throws {
        let cases = try FilesTable.read().tap
        for one in cases {
            let state: DownloadState =
                switch one.state {
                case .idle: .idle
                case .running: .running(done: 1, total: nil)
                case .done: .there(LocalFile(path: "/x", type: nil, bytes: 1))
                case .failed: .failed(DownloadFailure(FfiError.Timeout))
                }
            XCTAssertEqual(
                FileTap.on(one.kind, hasAddress: one.address, state, isThere: one.there), one.does, one.name)
        }
        XCTAssertEqual(Set(cases.map(\.does)), Set(FileTap.allCases))
        XCTAssertEqual(Set(cases.map(\.state)), Set(FilesTable.TapCase.State.allCases))
    }

    func testTheTypeThatIsGoneBy() throws {
        let cases = try FilesTable.read().types
        XCTAssertFalse(cases.isEmpty)
        for one in cases { XCTAssertEqual(FileTypes.clean(one.given), one.sent, one.name) }
    }

    func testTheNameOfACopy() throws {
        let cases = try FilesTable.read().names
        XCTAssertFalse(cases.isEmpty)
        for one in cases {
            let name = CopyName.of(one.given, type: one.type) { _ in one.ending }
            XCTAssertEqual(name, one.sent, one.name)
        }
    }
}
