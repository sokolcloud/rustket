import RustketCore
import XCTest

@testable import RustketKit

/// A room in which the person edits a message, with a field that follows the owner of the text. No failure prints a
/// text.
@MainActor
class EditTestCase: KeptTextsTestCase {
    private(set) var model: RoomModel!
    private(set) var room: FakeRoom!
    private(set) var field: FakeField!
    private var timelines: UInt64 = 1000

    let own = Records.message("m", at: 10, body: RowRecords.plain("old"), mine: true)
    let next = Records.message("n", at: 20, body: RowRecords.plain("other"), mine: true)
    let theirs = Records.message("q", at: 30, body: RowRecords.plain("a question"))

    var edit: MessageEdit { model.writing.edit }
    var composer: ComposerModel { model.writing.composer }
    var edits: FakeEdits { room.edits }

    override func tearDown() async throws {
        field?.ends()
        (model, room, field) = (nil, nil, nil)
        try await super.tearDown()
    }

    func enter(thread: String? = nil) async throws {
        (model, room) = try await open(own, next, theirs, thread: thread)
        model.draw(in: Records.setting())
        try await waitUntil("drawn") { model.header != nil }
        field = FakeField(model.writing, clock: clock)
    }

    /// As the pages do it: the field goes after the room.
    func leaveRoom() {
        leave()
        field.ends()
    }

    func begin(_ id: String = "m", line: UInt = #line) async throws {
        model.edit(id)
        try await waitUntil("the edit, line \(line)") { edit.message == id }
    }

    /// `text` in place of all that stands in the field.
    func change(_ text: String) {
        while !field.text.isEmpty { field.deleteLast() }
        field.type(text)
    }

    func saves(_ count: Int, line: UInt = #line) async throws {
        try await waitUntil("asked, line \(line)") { edits.saves.count == count }
    }

    /// The call has ended.
    func answered(line: UInt = #line) async throws {
        try await waitUntil("answered, line \(line)") { account.changes.count == 0 }
    }

    /// A tap on "Save" and its end.
    func save(line: UInt = #line) async throws {
        let before = edits.saves.count
        field.send()
        try await saves(before + 1, line: line)
        try await answered(line: line)
    }

    /// `from`: older messages are not loaded.
    func publish(
        _ rows: [MessageRow]? = nil, from: Int64? = nil, send: SendAvailability = .allowed, encrypted: Bool = false
    ) async throws {
        // Of a room that was opened often the first one is newer: an older one says nothing.
        timelines = max(timelines, room.snapshot().version) + 1
        let next = Records.timeline(
            rows ?? [own, self.next, theirs], more: from != nil, version: timelines, send: send, encrypted: encrypted,
            from: from)
        try room.publish(next)
        try await waitUntil("taken") { model.newest?.version == timelines }
    }

    /// "Save" with a blank field.
    func saveEdit() {
        field.rested()
        model.saveEdit(for: model.writing.button)
    }

    /// The message that the app shows, in words; nil: none.
    func told() -> String? {
        guard let message = app.messages.current else { return nil }
        app.messages.close(message.id)
        return Texts.english.resolve(message.text)
    }

    func toldSoon(line: UInt = #line) async throws -> String {
        try await waitUntil("told, line \(line)") { app.messages.current != nil }
        return told() ?? ""
    }

    func error() -> String? { edit.error.map(Texts.english.resolve) }

    /// The field has the text of this owner and no other.
    func shows(_ text: String, edit isEdit: Bool, line: UInt = #line) {
        XCTAssertEqual(edit.isOpen, isEdit, line: line)
        XCTAssertTrue(field.shown == text, "the field", line: line)
        XCTAssertTrue((isEdit ? edit.text : composer.text) == text, "the owner", line: line)
    }

    // The file

    func kept(_ message: String, _ base: String?, _ text: String, atMs: Int64? = nil, at: Int64 = 5) -> KeptTexts.Edit {
        KeptTexts.Edit(message: message, base: base, text: text, atMs: atMs, at: at)
    }

    func put(_ texts: KeptTexts) throws { try texts.encoded()!.write(to: files!.file("a.json")) }
}
