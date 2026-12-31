import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The files and the pictures of the mock server's scene `files`: loaded, opened, and gone through in the viewer. A
/// large picture here is its file's path.
@MainActor
final class FileFlowTests: TimelineFlowTestCase {
    private static let files = "demo-files"
    private static let pictures = "demo-pictures"

    private func enterRoom(_ rid: String) async throws -> RoomModel {
        try await enter("files")
        try await live()
        return try await read(rid)
    }

    private func place(_ word: String, in room: RoomModel, _ number: Int = 0) -> FilePlace {
        FilePlace(message: "\(room.rid)-\(word)", number: number)
    }

    private func file(_ word: String, in room: RoomModel) throws -> MessageFile {
        try XCTUnwrap(room.file(at: place(word, in: room)), "no such file")
    }

    private func state(_ word: String, in room: RoomModel) throws -> DownloadState {
        room.files.state(of: try file(word, in: room))
    }

    /// How often the server was asked for the file of this message, whole.
    private func asked(_ word: String, in rid: String) async throws -> Int {
        try await mock.requests().map(\.path)
            .filter { $0.contains("/\(rid)-\(word)-file") && !$0.contains("-file-thumb") }.count
    }

    private func waitAsked(_ word: String, in rid: String, _ count: Int) async throws {
        let end = Date().addingTimeInterval(30)
        while try await asked(word, in: rid) < count {
            guard Date() < end else { throw TimedOut(what: "\(count) requests for \(word)") }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
    }

    private func copies() -> [String] {
        (try? FileManager.default.subpathsOfDirectory(atPath: phone.shared.path)) ?? []
    }

    func testAFileIsLoadedOnceAndOpened() async throws {
        let room = try await enterRoom(Self.files)
        var words: [DownloadState] = []
        let slow = try file("slow", in: room)
        XCTAssertEqual(room.files.tap(place("slow", in: room)), .download)
        try await waitUntil("loaded", timeout: 60) {
            let state = room.files.state(of: slow)
            if words.last != state { words.append(state) }
            return room.files.account.downloads.isThere(slow)
        }
        guard case .there(let local) = words.last else { return XCTFail("not there") }
        XCTAssertEqual(local.bytes, 3 << 20)
        var last: UInt64 = 0
        for case .running(let done, let total) in words {
            XCTAssertGreaterThanOrEqual(done, last)
            if let total { XCTAssertEqual(total, 3 << 20) }
            last = done
        }
        // An unknown type goes to the sheet, under its own name.
        try await waitUntil("shared") { room.files.handed != nil }
        guard case .share(let copy)? = room.files.handed?.how else { return XCTFail("not the sheet") }
        XCTAssertEqual(copy.lastPathComponent, "model.bin")
        XCTAssertEqual(try Data(contentsOf: copy), try Data(contentsOf: URL(fileURLWithPath: local.path)))
        room.files.close()
        try await waitUntil("the copy gone") { copies().isEmpty }
        // A second one who asks causes no request.
        room.files.account.downloads.look(slow, most: 1)
        XCTAssertEqual(room.files.tap(place("slow", in: room)), .openFile)
        try await waitUntil("shared") { room.files.handed != nil }
        let count = try await asked("slow", in: Self.files)
        XCTAssertEqual(count, 1)
        try await nothingWasRead()
    }

    func testEachKindOfFileHasItsWay() async throws {
        let room = try await enterRoom(Self.files)
        let ways: [(String, String, String)] = [
            ("pdf", "system", "plan.pdf"), ("text", "system", "friday.txt"), ("csv", "system", "boxes.csv"),
            ("html", "share", "invitation.html"), ("zip", "share", "papers.zip"), ("empty", "unreadable", "empty.txt"),
            ("unknown", "share", "lathe.bin"),
        ]
        for (word, way, name) in ways {
            XCTAssertEqual(room.files.tap(place(word, in: room)), .download, word)
            try await waitUntil("\(word) opened", timeout: 30) { room.files.handed != nil }
            switch room.files.handed?.how {
            case .system(let copy)?:
                XCTAssertEqual(way, "system", word)
                XCTAssertEqual(copy.lastPathComponent, name, word)
            case .share(let copy)?:
                XCTAssertEqual(way, "share", word)
                XCTAssertEqual(copy.lastPathComponent, name, word)
            case .unreadable?: XCTAssertEqual(way, "unreadable", word)
            default: XCTFail(word)
            }
            XCTAssertEqual(room.files.handed?.title, name, word)
            room.files.close()
        }
        room.files.tap(place("video", in: room))
        try await waitUntil("the video", timeout: 30) { room.files.handed != nil }
        guard case .video? = room.files.handed?.how else { return XCTFail("no video") }
        XCTAssertEqual(room.files.tap(place("audio", in: room)), .audio)
        room.files.close()
        room.files.tap(place("long-name", in: room))
        try await waitUntil("the long name", timeout: 30) { room.files.handed != nil }
        guard case .system(let copy)? = room.files.handed?.how else { return XCTFail("not the system's") }
        XCTAssertLessThanOrEqual(copy.lastPathComponent.utf8.count, CopyName.most)
        XCTAssertTrue(copy.lastPathComponent.hasSuffix(".pdf"))
        XCTAssertFalse(copy.lastPathComponent.unicodeScalars.contains("\u{202E}"))
    }

    func testAHeldOneIsCancelled() async throws {
        let room = try await enterRoom(Self.files)
        try await mock.answer(.file, .hold)
        room.files.tap(place("pdf", in: room))
        try await waitAsked("pdf", in: Self.files, 1)
        guard case .running = try state("pdf", in: room) else { return XCTFail("not under way") }
        XCTAssertEqual(room.files.tap(place("pdf", in: room)), .cancel)
        XCTAssertEqual(try state("pdf", in: room), .idle)
        try await mock.answer(.file, .ok)
        try await quietWindow()
        XCTAssertEqual(try state("pdf", in: room), .idle)
        XCTAssertFalse(room.isCovered)
        room.files.tap(place("pdf", in: room))
        try await waitUntil("opened", timeout: 30) { room.files.handed != nil }
    }

    func testWhyAFileIsNotThere() async throws {
        let room = try await enterRoom(Self.files)
        func fails(_ word: String) async throws -> DownloadFailure? {
            room.files.tap(place(word, in: room))
            var failure: DownloadFailure?
            try await waitUntil("\(word) failed", timeout: 60) {
                guard case .failed(let why)? = try? state(word, in: room) else { return false }
                failure = why
                return true
            }
            phone.expectedLog = phone.log.lines
            return failure
        }
        let missing = try await fails("missing")
        XCTAssertNotNil(missing)
        try await mock.answer(.file, .error)
        let refused = try await fails("text")
        XCTAssertEqual(refused?.mayPass, true)
        try await mock.answer(.file, .cut)
        let cut = try await fails("slow")
        XCTAssertEqual(cut?.mayPass, true)
        XCTAssertTrue(phone.log.lines.allSatisfy { $0.hasPrefix("file not loaded: ") })
        // The connection comes back and nothing begins by itself.
        try await mock.answer(.file, .ok)
        let before = try await asked("slow", in: Self.files)
        try await mock.kill()
        try await live()
        try await quietWindow()
        let after = try await asked("slow", in: Self.files)
        XCTAssertEqual(after, before)
        XCTAssertFalse(room.isCovered)
        room.files.tap(place("slow", in: room))
        try await waitUntil("opened", timeout: 60) { room.files.handed != nil }
    }

    func testASignOutInTheMiddleLeavesNothing() async throws {
        let room = try await enterRoom(Self.files)
        let downloads = account.downloads
        room.files.tap(place("text", in: room))
        try await waitUntil("opened", timeout: 30) { room.files.handed != nil }
        let (text, pdf) = (try file("text", in: room), try file("pdf", in: room))
        try await mock.answer(.file, .hold)
        room.files.tap(place("pdf", in: room))
        try await waitAsked("pdf", in: Self.files, 1)
        try await phone.signOut(account)
        try await mock.answer(.file, .ok)
        XCTAssertNil(room.files.handed)
        try await quietWindow()
        XCTAssertEqual(downloads.state(of: text), .idle)
        XCTAssertEqual(downloads.state(of: pdf), .idle)
        try await waitUntil("the copy gone") { copies().isEmpty }
    }

    // The viewer

    /// As the page of a viewer keeps it.
    private var pages: [LargePictures<String>] = []

    private func view(_ word: String, in room: RoomModel) throws -> (ViewerModel, LargePictures<String>) {
        XCTAssertTrue(room.openPicture(place(word, in: room)))
        let viewer = try XCTUnwrap(room.viewer)
        let large = LargePictures<String>(of: viewer, rows: nil, server: account.id) { path, _ in
            guard let data = FileManager.default.contents(atPath: path) else { return nil }
            return PictureFile(data) == nil ? nil : path
        }
        pages.append(large)
        return (viewer, large)
    }

    private func waitFor(_ state: ViewerState, _ viewer: ViewerModel, _ what: String) async throws {
        try await waitUntil(what, timeout: 60) { viewer.state == state }
    }

    func testTheRowOfThePicturesWithAnOlderPage() async throws {
        try await enter("files")
        try await live()
        // So many that the first page has not all of the pictures.
        for number in 0..<46 { try await mock.message(in: Self.pictures, from: "leo", "word \(number)") }
        let room = try await read(Self.pictures)
        XCTAssertEqual(room.top, .more)
        let first = try XCTUnwrap(room.pictureRow().pictures.first).place
        XCTAssertTrue(room.openPicture(first))
        let viewer = try XCTUnwrap(room.viewer)
        XCTAssertNil(viewer.place.position)
        viewer.turn(.older)
        XCTAssertEqual(viewer.place.older, .loading)
        try await waitUntil("the step is made", timeout: 30) { viewer.picture.place != first }
        try await waitUntil("all loaded", timeout: 30) {
            while viewer.place.turns.contains(.older), viewer.place.older == nil { viewer.turn(.older) }
            if viewer.place.older == .more { viewer.turn(.older) }
            return room.top == .start && !viewer.place.turns.contains(.older)
        }
        XCTAssertEqual(viewer.picture.place, place("landscape", in: room))
        let row = room.pictureRow().pictures.map { String($0.place.message.dropFirst(Self.pictures.count + 1)) }
        XCTAssertEqual(
            row,
            [
                "landscape", "tall", "wide", "tiny", "no-sides", "wrong-sides", "two", "two", "caption", "gif", "webp",
                "broken", "svg", "large", "missing",
            ])
        XCTAssertEqual(viewer.place.position, L10n.room_timeline_image_place(all: "\(row.count)", n: "1"))
    }

    func testWhatBecomesOfEachPicture() async throws {
        let room = try await enterRoom(Self.pictures)
        let (viewer, large) = try view("webp", in: room)
        try await waitFor(.there(moves: true), viewer, "a clock that moves")
        viewer.turn(.older)
        try await waitFor(.there(moves: true), viewer, "another")
        XCTAssertEqual(viewer.moving.map { [$0.width, $0.height] }, [320, 240])
        XCTAssertNotNil(large.large(viewer.picture))
        for word in ["broken", "svg"] {
            let (viewer, _) = try view(word, in: room)
            try await waitFor(.notAPicture, viewer, word)
        }
        // More than the loader of the rows takes, and less than the viewer does.
        let (whole, one) = try view("large", in: room)
        try await waitFor(.there(moves: false), whole, "the large one")
        XCTAssertNotNil(one.large(whole.picture))
        // In a quote: alone.
        let quoted = FilePlace(message: "\(Self.pictures)-quote", number: 1)
        XCTAssertTrue(room.openPicture(quoted))
        XCTAssertEqual(room.viewer?.place.turns, [])
        let (missing, _) = try view("missing", in: room)
        try await waitUntil("missing", timeout: 30) { if case .failed = missing.state { true } else { false } }
        phone.expectedLog = phone.log.lines
        XCTAssertEqual(phone.log.lines.count, 1)
    }

    func testAPictureThatIsDeletedWhileItIsOpen() async throws {
        let room = try await enterRoom(Self.pictures)
        let (viewer, _) = try view("wide", in: room)
        try await waitFor(.there(moves: false), viewer, "there")
        try await mock.delete("\(Self.pictures)-wide", in: Self.pictures)
        try await waitFor(.gone, viewer, "gone")
        XCTAssertTrue(room.viewer === viewer)
        XCTAssertEqual(viewer.picture.place, place("wide", in: room))
        viewer.turn(.newer)
        XCTAssertEqual(viewer.picture.place, place("tiny", in: room))
        try await waitFor(.there(moves: false), viewer, "the next")
        try await nothingWasRead()
    }
}
