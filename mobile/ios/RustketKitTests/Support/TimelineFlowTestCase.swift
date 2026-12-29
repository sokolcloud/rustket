import RustketCore
import XCTest

@testable import RustketKit

/// A flow over the rooms of the mock server's scene `reading`. After each one nothing of a message was printed.
@MainActor
class TimelineFlowTestCase: RoomFlowTestCase {
    private var coreLines = 0

    override func setUp() async throws {
        try await super.setUp()
        coreLines = try await CoreLog.shared?.settled().count ?? 0
    }

    override func tearDown() async throws {
        if mock != nil, phone?.app != nil { try await nothingWasTold() }
        try await super.tearDown()
    }

    /// Neither our log nor a printed value holds an id, a name or a word of the timelines, nor a line of the core's
    /// a name or a word. (It does name rooms by their id.)
    private func nothingWasTold() async throws {
        let words = TimelineWords(phone.core.timelines)
        XCTAssertFalse(words.texts.isEmpty)
        var printed = phone.log.lines.joined(separator: "\n")
        let app = phone.app!
        var values: [Any] = [app, app.navigator, app.messages, app.places] + app.accounts
        for case .chat(let chat) in app.places {
            guard let room = app.room(chat) else { continue }
            values += [room, room.view, room.phase, room.top, room.place as Any] + room.view.lines.suffix(3)
            values += room.view.lines.suffix(3).compactMap { room.view.item($0.id) }
        }
        for value in values {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        // Words of `dump` itself.
        printed = printed.replacingOccurrences(of: "key/value pairs", with: "")
        // Never what was found, only how much.
        XCTAssertEqual(words.ids.union(words.texts).filter { printed.contains($0) }.count, 0, "our own")
        var lines = try await CoreLog.shared?.settled().dropFirst(coreLines).joined(separator: "\n") ?? ""
        for rid in Set(phone.core.timelines.map(\.rid)) { lines = lines.replacingOccurrences(of: rid, with: "") }
        XCTAssertEqual(words.texts.filter { lines.contains($0) }.count, 0, "the core's")
    }

    func start() async throws {
        try await enter("reading")
        try await live()
    }

    func open(_ rid: String) throws -> RoomModel {
        phone.app.open(.room(rid: rid))
        let room = try XCTUnwrap(phone.app.room(rid), "no such room")
        room.draw(in: Records.setting())
        return room
    }

    func messages(_ room: RoomModel) -> [String] {
        room.view.lines.filter(\.isMessage).map { String($0.id.dropFirst(2)) }
    }

    /// The first page is there.
    func read(_ rid: String) async throws -> RoomModel {
        let room = try open(rid)
        try await waitUntil("the first page", timeout: 30) { room.content != .loading && !room.savedRows }
        return room
    }
}
