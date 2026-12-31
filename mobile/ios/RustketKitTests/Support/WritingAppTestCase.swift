import RustketCore
import XCTest

@testable import RustketKit

/// A whole app over fakes, with two workspaces, in which somebody writes in the room "general" of the first.
@MainActor
class WritingAppTestCase: XCTestCase {
    let log = FakeLog()
    let clock = ManualClock()
    let time = FakeTime()
    var a: FakeAccount!
    var core: FakeCore!
    var app: AppModel!
    /// Nil: what is typed lives as long as the app.
    var files: HeldFiles?
    /// The pictures of the rows; nil: there are none.
    var rowPictures: PictureLoader<String>?
    /// The loaded files, and the copies of them.
    let loadedFiles = FakeDisk()
    let sound = FakeSound()
    /// For the files that are to be sent; without one nothing can be chosen.
    var outgoing: any OutgoingDisk = NoOutgoing()
    var cleaner: FileCleaner?
    /// Before the app of a new process has asked the first workspace anything.
    var prepares: (FakeAccount) -> Void = { _ in }

    override func setUp() async throws { try await start() }

    /// A new process.
    func start(user: String? = "alice") async throws {
        a = FakeAccount("a")
        let b = FakeAccount("b")
        for account in [a!, b] {
            account.set(Records.state(2, id: account.id, phase: .signedIn, connection: .online, user: user))
            account.set(list(2, "general", "random"))
        }
        prepares(a)
        core = FakeCore([a, b])
        app = AppModel(
            core: core, messagePictures: rowPictures, clock: clock.model, sendingTime: time, texts: files,
            disk: loadedFiles, outgoing: outgoing, cleaner: cleaner, sound: sound,
            log: { [log] in log.write($0) })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .home(id: "a") }
    }

    override func tearDown() async throws {
        if let app { try await closeInTime(app) }
        app = nil
        XCTAssertFalse(time.isRunning)
    }

    func list(_ revision: UInt64, _ rids: String...) -> RoomListSnapshot {
        let rooms = rids.map { Records.row($0) }
        return RoomListSnapshot(
            revision: revision, filter: "", loaded: true,
            sections: [
                RoomSection(id: "channels", kind: nil, title: .verbatim(text: "x"), rooms: rooms, folded: nil)
            ])
    }

    /// `version`: every handle of a room shows the same timeline. `lacks`: the server has none of the messages that it is
    /// asked for. `thread`: of the room, in place of the room itself.
    func open(
        _ rows: MessageRow..., rid: String = "general", thread: String? = nil, version: UInt64? = nil,
        lacks: Bool = false
    ) async throws -> (model: RoomModel, room: FakeRoom) {
        let before = a.opened.count
        let chat = Chat(rid: rid, thread: thread)
        if thread == nil {
            app.open(.chat(chat))
        } else {
            app.navigator.path = HomePath(server: "a", places: [.chat(chat)])
        }
        let model = try XCTUnwrap(app.room(chat))
        try await waitUntil("open") { model.phase == .open && a.opened.count == before + 1 }
        let room = try XCTUnwrap(a.opened.last)
        if lacks { room.onLocate { _ in throw FfiError.Refused(refusal: .messageGone) } }
        let version = version ?? 2 + UInt64(before) * 100
        try room.publish(Records.timeline(rows, version: version))
        // Nobody does anything with a message before its row is there.
        try await waitUntil("its timeline") { model.newest.map { $0.version >= version } ?? false }
        // Else a text from before is at its call.
        if model.writing.composer.state != .taking {
            try await waitUntil("its rows") { model.writing.composer.state == (rows.sending ? .waiting : .ready) }
        }
        return (model, room)
    }

    func leave() { app.setPath([], for: "a") }

    func hold(_ room: FakeRoom, _ error: FfiError? = nil) -> Gate {
        let gate = Gate()
        room.onSend { _ in
            await gate.pass()
            if let error { throw error }
        }
        return gate
    }

    func detached(_ room: FakeRoom, _ times: Int = 1, line: UInt = #line) {
        XCTAssertEqual(room.count("detach"), times, line: line)
    }

    /// The one message there is.
    func said() throws -> LocalizedText {
        let message = try XCTUnwrap(app.messages.current)
        app.messages.close(message.id)
        XCTAssertNil(app.messages.current)
        return message.text
    }

    static let failure = Delivery.failed(error: ErrorInfo(kind: .network, reason: nil))

    func failed(_ id: String) -> MessageRow {
        Records.message(id, body: RowRecords.plain("words"), mine: true, delivery: Self.failure)
    }

    func sending(_ id: String, _ words: String = "words") -> MessageRow {
        Records.message(id, body: RowRecords.plain(words), mine: true, delivery: .sending)
    }
}

extension [MessageRow] {
    fileprivate var sending: Bool { contains { $0.delivery == .sending } }
}
