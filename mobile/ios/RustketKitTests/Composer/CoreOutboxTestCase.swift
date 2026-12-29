import RustketCore
import XCTest

@testable import RustketKit

/// An app whose core has messages over the end of the process, or a store alone.
@MainActor
class CoreOutboxTestCase: KeptTextsTestCase {
    /// What the core says that it has; nil: an error.
    final class Core: @unchecked Sendable {
        private let lock = NSLock()
        private var has: [CoreMessage]?
        init(_ has: [CoreMessage]?) { self.has = has }
        var messages: [CoreMessage]? {
            get { lock.withLock { has } }
            set { lock.withLock { has = newValue } }
        }

        func answer() throws -> [CoreMessage] {
            guard let messages else { throw FfiError.Storage(failure: .other) }
            return messages
        }
    }

    /// Also the first question of the session is over: what the core says next belongs to another one.
    override func ready() async throws {
        try await super.ready()
        try await isTaken()
    }

    let gone = FfiError.Refused(refusal: .messageGone)

    func message(_ id: String, isOnDisk: Bool = true) -> CoreMessage {
        CoreMessage(chat: Chat(rid: "general"), id: id, isOnDisk: isOnDisk)
    }

    func lost(_ id: String, name: String? = "Lounge") -> CoreMessage {
        CoreMessage(chat: Chat(rid: "general"), id: id, isOnDisk: false, isRoomGone: true, roomName: name)
    }

    static let left = L10n.mobile_room_left_gone(room: "Lounge (Server a)")

    /// A start over a file with "Walnuts" as `m1`. `gate`: the core answers no sooner. `other`: the text of an `m2`.
    func start(_ core: Core, gate: Gate? = nil, other: String? = nil) async throws {
        prepares = { account in
            account.answerKept {
                await gate?.pass()
                return try core.answer()
            }
        }
        var texts = KeptTexts(
            user: "alice", drafts: [:], messages: [.init(chat: Chat(rid: "general"), id: "m1", text: "Walnuts", at: 1)])
        if let other { texts.messages.append(.init(chat: Chat(rid: "general"), id: "m2", text: other, at: 2)) }
        try await restart { [texts] in try texts.encoded()!.write(to: files!.file("a.json")) }
        try await waitUntil("read and asked") { account.hasTexts() && a.askedForKept == 1 }
    }

    /// The core publishes a list with this mark for the room.
    func mark(_ mark: RowMark?, _ revision: UInt64) throws {
        let list = list(revision, "general", "random")
        let rooms = list.sections[0].rooms.map { row in
            row.rid == "general" ? Records.row("general", marks: mark.map { [$0] } ?? []) : row
        }
        let section = RoomSection(id: "channels", kind: nil, title: .verbatim(text: "x"), rooms: rooms, folded: nil)
        a.set(RoomListSnapshot(revision: revision, filter: "", loaded: true, sections: [section]))
        try a.publish()
    }

    func enter(_ error: FfiError? = nil) async throws -> (composer: ComposerModel, room: FakeRoom) {
        app.open(.room(rid: "general"))
        let model = try XCTUnwrap(app.room("general"))
        try await waitUntil("open") { model.phase == .open }
        let room = try XCTUnwrap(a.opened.last)
        room.onLocate { _ in
            if let error { throw error }
            return MessagePlace(threadId: nil, tsMs: 0)
        }
        try room.publish(Records.timeline(version: 100))
        return (model.writing.composer, room)
    }

    /// The core's list is another one: a state has this number.
    func number(_ number: UInt64) throws {
        a.set(kept: number)
        try a.publish()
    }

    /// The first answer was taken in.
    func isTaken() async throws { try await waitUntil("taken in") { a.takenKept > 0 } }

    /// The same for the answer to a question that `question` brings about.
    func isTaken(after question: () throws -> Void) async throws {
        let before = a.takenKept
        try question()
        try await waitUntil("taken in") { a.takenKept > before }
    }

    /// From now on an answer comes only once the gate is open.
    func holdAnswers(_ core: Core) -> Gate {
        let gate = Gate()
        a.answerKept {
            await gate.pass()
            return try core.answer()
        }
        return gate
    }

    /// The server ends the session.
    func endSession() async throws {
        a.set(Records.state(5, phase: .signedOut(reason: .forceLogout)))
        try a.publish()
        try await waitUntil("ended") { account.state.me == nil }
    }

    /// The same person is back.
    func beginSession() throws {
        a.set(Records.state(6, phase: .signedIn, connection: .online, user: "alice"))
        a.set(list(6, "general", "random"))
        try a.publish()
    }

    // The store alone

    /// With "Walnuts" as `m1`, of which the core has not been asked.
    func store(isFull: Bool = false) async throws -> (store: TextStore, number: Int) {
        let store = TextStore(server: "s", files: disk, asksCore: true, clock: clock.model, log: { _ in })
        store.signedIn("alice")
        await store.idle()
        store.coreHas([], of: [])
        if isFull { disk.refuseWrites(CocoaError(.fileWriteOutOfSpace)) }
        let number = try XCTUnwrap(store.took(Chat(rid: "general"), Written(text: "Walnuts", quotes: []), rest: .none))
        store.noted(number, "m1", isWatched: false)
        await store.idle()
        return (store, number)
    }
}
