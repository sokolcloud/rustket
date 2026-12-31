import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// Files that are sent from the rooms of the mock server's scene `files`, against the core. No failure names a file.
@MainActor
final class SendFilesFlowTests: TimelineFlowTestCase {
    private static let files = "demo-files"
    private static let thread = Chat(rid: files, thread: "demo-files-thread")
    private let words = "Zebra words"

    override func tearDown() async throws {
        if phone?.app != nil {
            var printed = phone.log.lines.joined() + (CoreLog.shared?.lines.joined() ?? "")
            dump(phone.app, to: &printed)
            for word in ["zebra", "Zebra", phone.outgoing.lastPathComponent + "/"] {
                XCTAssertFalse(printed.contains(word), "of a file or its words")
            }
        }
        try await super.tearDown()
    }

    private func enterRoom() async throws -> RoomModel {
        try await enter("files")
        try await live()
        return try await read(Self.files)
    }

    private func openThread() async throws -> RoomModel {
        phone.app.navigator.path = HomePath(
            server: account.id, places: [.chat(Chat(rid: Self.files)), .chat(Self.thread)])
        let model = try XCTUnwrap(phone.app.room(Self.thread))
        model.draw(in: Records.setting())
        try await waitUntil("the thread", timeout: 30) { model.newest?.firstPageLoaded == true }
        return model
    }

    private func leave() { phone.app.setPath([], for: account.id) }

    private var folders: Int {
        ((try? FileManager.default.contentsOfDirectory(atPath: phone.outgoing.path)) ?? []).count
    }

    private func choose(_ files: [(String, Int)], in room: RoomModel) async throws {
        for (name, size) in files {
            let file = phone.dirs.root.appendingPathComponent(name)
            try Data(repeating: 65, count: size).write(to: file)
            let seat = try XCTUnwrap(room.sheet.expect(1, from: .files).first)
            await Task.detached { seat.take(file, type: nil) }.value
        }
        try await waitUntil("ready") { room.sheet.files.allSatisfy { $0.state == .ready } }
    }

    private func send(_ files: [(String, Int)], _ words: String = "", from room: RoomModel) async throws {
        try await choose(files, in: room)
        room.sheet.type(words)
        XCTAssertTrue(room.sheet.canSend)
        room.sheet.send(room.sheet.button)
        try await waitUntil("accepted", timeout: 30) { !room.sheet.isSending }
    }

    /// The server has so many messages with files, and so many files.
    private func arrived(_ count: Int, files: Int? = nil, line: UInt = #line) async throws {
        let end = Date().addingTimeInterval(30)
        while try await mock.uploads().filter(\.confirmed).count < count {
            guard Date() < end else { throw TimedOut(what: "\(count) files at the server, line \(line)") }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        let there = try await mock.uploads()
        XCTAssertEqual(there.filter(\.confirmed).count, count, line: line)
        XCTAssertEqual(there.count, files ?? count, line: line)
    }

    private func gone(_ count: Int = 0, line: UInt = #line) async throws {
        try await waitUntil("\(count) folders, line \(line)", timeout: 30) { folders == count }
    }

    private func shows(_ room: RoomModel, _ shows: [UploadLine.Shows], line: UInt = #line) async throws {
        try await waitUntil("the strip, line \(line)", timeout: 30) { room.uploads.lines.map(\.shows) == shows }
    }

    func testOneFileWithWords() async throws {
        let room = try await enterRoom()
        XCTAssertTrue(room.mayAttach)
        try await send([("zebra.txt", 2000)], words, from: room)
        XCTAssertFalse(room.sheet.isOpen)
        try await arrived(1)
        try await gone()
        try await shows(room, [])
        let upload = try await mock.uploads().first
        XCTAssertEqual(upload?.size, 2000)
        XCTAssertEqual(upload?.textLength, words.count)
        XCTAssertNil(upload?.tmid)
        try await waitUntil("said") { room.uploads.said?.what == .ended }
        XCTAssertNil(phone.app.messages.current)
    }

    /// The room refuses the kind of the second one, and the size of another before anything is copied.
    func testThreeOfWhichOneIsRefused() async throws {
        phone.expectedLog = ["file not taken: tooLarge", "file not accepted: refused"]
        let room = try await enterRoom()
        let seat = try XCTUnwrap(room.sheet.expect(1, from: .files).first)
        let large = phone.dirs.root.appendingPathComponent("zebra-large")
        try Data(count: (5 << 20) + 1).write(to: large)
        seat.take(large, type: nil)
        try await waitUntil("refused") { room.sheet.files.first?.state == .failed }
        XCTAssertEqual(
            room.sheet.files.first?.why(in: Records.context())?.key, L10n.room_composer_upload_too_large(max: "").key)
        XCTAssertEqual(folders, 0)
        room.sheet.remove(try XCTUnwrap(room.sheet.files.first?.id))

        try await send([("zebra-1.txt", 10), ("zebra-2.svg", 20), ("zebra-3.txt", 30)], words, from: room)
        XCTAssertEqual(room.sheet.files.map(\.name), ["zebra-2.svg"])
        XCTAssertEqual(
            room.sheet.files.first?.why(in: Records.context())?.key, L10n.mobile_refusal_file_type_not_allowed.key)
        XCTAssertEqual(room.sheet.words, "")
        try await arrived(2)
        let uploads = try await mock.uploads()
        XCTAssertEqual(uploads.map(\.size).sorted(), [10, 30])
        XCTAssertEqual(uploads.first { $0.size == 10 }?.textLength, words.count)
        XCTAssertEqual(uploads.first { $0.size == 30 }?.textLength, 0)
        try await gone(1)
        XCTAssertTrue(room.sheet.close())
        try await gone()
    }

    func testACommandIsNotSentWithAFile() async throws {
        phone.expectedLog = ["file not accepted: refused"]
        let room = try await enterRoom()
        try await send([("zebra.txt", 10)], "/zebra", from: room)
        XCTAssertEqual(room.sheet.wordsError?.key, L10n.mobile_refusal_command_not_sent.key)
        XCTAssertEqual(room.sheet.words, "/zebra")
        XCTAssertEqual(room.sheet.files.map(\.state), [.ready])
        let uploads = try await mock.uploads()
        XCTAssertEqual(uploads.count, 0)
        XCTAssertTrue(room.sheet.close())
        try await gone()
    }

    func testOneIsHeldAndStopped() async throws {
        let room = try await enterRoom()
        try await mock.answer(.media, .hold)
        try await send([("zebra-1.txt", 10), ("zebra-2.txt", 20)], from: room)
        try await waitUntil("on their way") { room.uploads.lines.count == 2 }
        try await waitUntil("the app knows", timeout: 30) { phone.app.hasUploads }
        XCTAssertEqual(room.uploads.lines.map(\.name), ["zebra-1.txt", "zebra-2.txt"])
        for line in room.uploads.lines { room.uploads.cancel(line.id) }
        try await shows(room, [])
        try await gone()
        try await waitUntil("the app knows", timeout: 30) { !phone.app.hasUploads }
        try await mock.answer(.media, .ok)
        try await quietWindow(0.5)
        let uploads = try await mock.uploads()
        XCTAssertEqual(uploads.filter(\.confirmed).count, 0)
        XCTAssertNil(phone.app.messages.current)
    }

    /// The message is there and its answer is not: one that may have arrived is looked for before it goes again.
    func testALostAnswerAndItsRetry() async throws {
        let room = try await enterRoom()
        // The sockets would tell of the message, and the row would go by itself.
        try await mock.echo(.never)
        try await mock.answer(.confirm, .lost)
        try await send([("zebra.txt", 10)], from: room)
        try await shows(room, [.failed])
        try await gone(1)
        XCTAssertEqual(room.uploads.lines.first?.behind, L10n.room_composer_upload_maybe_there)
        XCTAssertEqual(room.uploads.said?.what, .notSent)
        try await mock.answer(.confirm, .ok)
        room.uploads.retry(try XCTUnwrap(room.uploads.lines.first?.id))
        try await shows(room, [])
        try await arrived(1)
        try await gone()
    }

    func testAThread() async throws {
        _ = try await enterRoom()
        let thread = try await openThread()
        try await send([("zebra.txt", 10)], words, from: thread)
        try await arrived(1)
        try await gone()
        let upload = try await mock.uploads().first
        XCTAssertEqual(upload?.tmid, "demo-files-thread")
        XCTAssertEqual(upload?.textLength, words.count)
    }

    /// Its handle stays with the core until the last file has gone.
    func testTheRoomIsLeftWhileItSends() async throws {
        let room = try await enterRoom()
        try await mock.answer(.media, .hold)
        try await send([("zebra-1.txt", 10), ("zebra-2.txt", 20)], from: room)
        leave()
        XCTAssertNil(phone.app.room(Chat(rid: Self.files)))
        try await gone(2)
        try await mock.answer(.media, .ok)
        try await arrived(2)
        try await gone()
        XCTAssertNil(phone.app.messages.current)
    }

    func testAFailureAfterTheRoomWasLeft() async throws {
        let room = try await enterRoom()
        try await mock.answer(.media, .hold)
        try await send([("zebra.txt", 10)], from: room)
        leave()
        try await mock.answer(.media, .cut)
        try await waitUntil("told", timeout: 60) { phone.app.messages.current != nil }
        let message = try XCTUnwrap(phone.app.messages.current)
        XCTAssertEqual(message.button, L10n.mobile_notice_show)
        phone.app.show(message)
        try await waitUntil("there") { phone.app.places == [.room(rid: Self.files)] }
        let again = try await read(Self.files)
        try await shows(again, [.failed])
        try await gone(1)
        try await mock.answer(.media, .ok)
        again.uploads.retry(try XCTUnwrap(again.uploads.lines.first?.id))
        // The one that was cut counts too.
        try await arrived(1, files: 2)
        try await gone()
        XCTAssertNil(phone.app.messages.current, "told once")
    }

    func testASignOutWithOneWaiting() async throws {
        let room = try await enterRoom()
        try await mock.answer(.media, .hold)
        try await send([("zebra.txt", 10)], from: room)
        try await choose([("zebra-2.txt", 10)], in: room)
        try await phone.leave(.signOut, account, reaches: .warning)
        XCTAssertEqual(phone.app.leave.ask?.losses, [.files])
        phone.app.leave.cancel()
        XCTAssertEqual(folders, 2)
        await account.signOut()
        XCTAssertEqual(folders, 0)
        XCTAssertFalse(room.sheet.isOpen)
        try await mock.answer(.media, .ok)
        XCTAssertFalse(phone.app.hasUploads)
        // The next one who signs in finds nothing.
        try await signIn()
        try await live()
        let again = try await read(Self.files)
        XCTAssertFalse(again.sheet.isOpen)
        XCTAssertEqual(again.uploads.lines, [])
        let uploads = try await mock.uploads()
        XCTAssertEqual(uploads.filter(\.confirmed).count, 0)
    }

    func testTwoAccounts() async throws {
        let room = try await enterRoom()
        try await mock.answer(.media, .hold)
        try await send([("zebra-1.txt", 10)], from: room)
        let other = try await MockServer.start(scene: "files")
        let second = try await phone.add(other.url)
        try await phone.signIn(second, user: "maya", password: "any")
        try await waitUntil("the list", timeout: 30) { second.rooms.shown.loaded }
        let there = try await read(Self.files)
        XCTAssertFalse(there === room)
        try await send([("zebra-2.txt", 20)], from: there)
        let end = Date().addingTimeInterval(30)
        while try await other.uploads().filter(\.confirmed).map(\.size) != [20] {
            guard Date() < end else { throw TimedOut(what: "the file of the second") }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        try await gone(1)
        XCTAssertTrue(phone.app.hasUploads, "of the first")
        await second.signOut()
        XCTAssertEqual(folders, 1)
        try await mock.answer(.media, .ok)
        try await arrived(1)
        try await gone()
        let sizes = try await mock.uploads().map(\.size)
        XCTAssertEqual(sizes, [10])
    }

    /// Accepted, and the process ends before the server has it: the next one says so, once.
    func testTheProcessEndsBeforeItIsSent() async throws {
        let room = try await enterRoom()
        try await mock.answer(.media, .hold)
        try await send([("zebra.txt", 10)], from: room)
        try await waitUntil("on the disk", timeout: 30) {
            phone.dirs.savedBytes().contains { $0.range(of: Data("zebra.txt".utf8)) != nil }
        }
        try await stopSaved()
        try await mock.answer(.media, .ok)
        try await phone.start()
        account = try XCTUnwrap(phone.app.accounts.first)
        try await waitUntil("told", timeout: 30) { phone.app.messages.current != nil }
        let message = try XCTUnwrap(phone.app.messages.current)
        XCTAssertEqual(message.text.key, "mobile.uploads.cut_file")
        phone.app.messages.close(message.id)
        try await live()
        phone.app.scene(.inactive)
        phone.app.scene(.active)
        try await quietWindow(0.5)
        XCTAssertNil(phone.app.messages.current)
        XCTAssertEqual(folders, 0)
        _ = try await read(Self.files)
        let uploads = try await mock.uploads()
        XCTAssertEqual(uploads.filter(\.confirmed).count, 0, "none goes by itself")
    }
}
