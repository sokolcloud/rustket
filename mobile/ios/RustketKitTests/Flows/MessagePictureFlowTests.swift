import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The pictures of the mock server's room `demo-pictures`: the rows, and what the server gives for each. A picture here
/// is its file, whole.
@MainActor
final class MessagePictureFlowTests: TimelineFlowTestCase {
    private static let rid = "demo-pictures"
    private var rows: [String: RowPictures<Data>] = [:]

    private func enter() async throws -> RoomModel {
        try await enter("files")
        try await live()
        return try await read(Self.rid)
    }

    private func face(_ word: String, in room: RoomModel) throws -> RowFace {
        guard case .message(let row)? = room.view.item("m:\(Self.rid)-\(word)") else {
            throw TimedOut(what: "no row \(word)")
        }
        return row.face(startsGroup: true)
    }

    /// As the row on screen asks.
    private func shown(_ word: String, in room: RoomModel) throws -> [PictureShown] {
        let row = rows[word] ?? RowPictures()
        rows[word] = row
        return row.shown(
            try face(word, in: room).pictures, from: phone.messagePictures, server: account.id, scale: 3)
    }

    private func shows(_ word: String, _ wanted: [PictureShown], in room: RoomModel) async throws {
        let end = Date().addingTimeInterval(30)
        while try shown(word, in: room) != wanted {
            guard Date() < end else { throw TimedOut(what: "\(word): \(try shown(word, in: room))") }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
    }

    /// How often the server was asked for the file, or its small picture, of this message.
    private func asked(_ word: String) async throws -> Int {
        try await mock.requests().map(\.path).filter { $0.contains("/\(Self.rid)-\(word)-file") }.count
    }

    private func waitAsked(_ word: String, _ count: Int) async throws {
        let end = Date().addingTimeInterval(30)
        while try await asked(word) < count {
            guard Date() < end else { throw TimedOut(what: "\(count) requests for \(word)") }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
    }

    func testEachPictureHasItsPlaceAndItsEnd() async throws {
        let room = try await enter()
        // The small pictures of the large ones lie within 480 × 360.
        let places: [(String, [(Double, Double)])] = [
            ("landscape", [(280, 175)]), ("tall", [(75, 300)]), ("wide", [(280, 45)]), ("tiny", [(16, 16)]),
            ("no-sides", [(240, 180)]), ("wrong-sides", [(280, 280)]), ("two", [(280, 210), (280, 140)]),
            ("caption", [(280, 210)]), ("quote", [(140, 88)]), ("gif", [(280, 210)]), ("webp", [(240, 180)]),
            ("large", [(280, 175)]),
        ]
        for (word, wanted) in places {
            let looks = try face(word, in: room).pictures
            XCTAssertEqual(looks.map(\.place), wanted.map { PicturePlace(width: $0.0, height: $0.1) }, word)
            try await shows(word, wanted.map { _ in .bitmap }, in: room)
        }
        for word in ["broken", "svg"] { try await shows(word, [.file], in: room) }
        try await shows("missing", [.failed], in: room)
        // None of them comes again by itself.
        XCTAssertEqual(phone.pictureClock.waits, [])
        let spoken = try face("missing", in: room).spoken.with(shown("missing", in: room), .english)
        XCTAssertEqual(spoken.actions.first?.name, "Retry")
        try await nothingWasRead()
    }

    /// The small one of a large file stands in the row; the file itself is more than is taken for one.
    func testAFileThatIsTooLargeIsNeverAPicture() async throws {
        let room = try await enter()
        let original = try XCTUnwrap(try face("large", in: room).pictures.first?.original)
        let viewer = PictureViewer<Data>()
        try await waitUntil("its end", timeout: 60) {
            viewer.look(from: phone.messagePictures, server: account.id, address: original, pixels: 4096).shown == .file
        }
        XCTAssertEqual(phone.messagePictures.bytes, 0)
    }

    func testAHeldOneComesWhenItIsLetGo() async throws {
        let room = try await enter()
        try await mock.answer(.file, .hold)
        XCTAssertEqual(try shown("landscape", in: room), [.loading])
        try await waitAsked("landscape", 1)
        try await quietWindow()
        XCTAssertEqual(try shown("landscape", in: room), [.loading])
        try await mock.answer(.file, .ok)
        try await shows("landscape", [.bitmap], in: room)
        let count = try await asked("landscape")
        XCTAssertEqual(count, 1)
    }

    func testOneThatWasRefusedComesAfterATap() async throws {
        let room = try await enter()
        try await mock.answer(.file, .error)
        try await shows("tall", [.failed], in: room)
        try await mock.answer(.file, .ok)
        try await quietWindow()
        XCTAssertEqual(try shown("tall", in: room), [.failed])
        let before = try await asked("tall")
        rows["tall"]?.again()
        try await shows("tall", [.bitmap], in: room)
        let after = try await asked("tall")
        XCTAssertEqual(after, before + 1)
    }

    func testWhatFailedComesWhenTheConnectionIsBack() async throws {
        let room = try await enter()
        try await mock.answer(.file, .cut)
        try await shows("wide", [.failed], in: room)
        try await mock.answer(.file, .ok)
        try await mock.kill()
        try await shows("wide", [.bitmap], in: room)
    }

    func testNothingOfTheLastSessionIsKept() async throws {
        let room = try await enter()
        try await shows("landscape", [.bitmap], in: room)
        let look = try XCTUnwrap(try face("tall", in: room).pictures.first)
        try await mock.answer(.file, .hold)
        XCTAssertEqual(try shown("tall", in: room), [.loading])
        try await waitAsked("tall", 1)
        try await phone.signOut(account)
        try await mock.answer(.file, .ok)
        try await quietWindow()
        XCTAssertEqual(phone.messagePictures.bytes, 0)
        let left = rows["tall"]?.shown([look], from: phone.messagePictures, server: account.id, scale: 3)
        XCTAssertNotEqual(left, [.bitmap])
    }
}
