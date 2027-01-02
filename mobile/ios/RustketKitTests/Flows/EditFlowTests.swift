import RustketCore
import XCTest

@testable import RustketKit

/// The edit of a message through the real core. A failure names no text.
@MainActor
final class EditFlowTests: WritingFlowTestCase {
    private static let rid = "demo-owner"
    private static let own = "demo-owner-own"

    private var edit: MessageEdit { room.writing.edit }
    private var source = ""
    private var refused: [String] { phone.log.lines.filter { $0.hasPrefix("message not changed") } }

    override func tearDown() async throws {
        // Each stands in the log by its name alone.
        if phone?.app != nil { phone.expectedLog = refused }
        try await super.tearDown()
    }

    private func enterEditing() async throws {
        try await enter("changes")
        try await live()
        try await page()
        try await begin()
    }

    private func page() async throws {
        try await openRoom(Self.rid)
        field = FakeField(room.writing)
    }

    private func begin(line: UInt = #line) async throws {
        XCTAssertTrue(room.newest.map { ComposerLine.of($0.header) } == .field, line: line)
        room.edit(Self.own)
        try await waitUntil("the edit, line \(line)", timeout: 30) { edit.isOpen }
        source = edit.text
        XCTAssertFalse(source.isEmpty, line: line)
        XCTAssertTrue(field.text == source, line: line)
    }

    private func change(_ text: String) {
        while !field.text.isEmpty { field.deleteLast() }
        type(text)
    }

    private func ended(line: UInt = #line) async throws {
        try await waitUntil("answered, line \(line)", timeout: 60) { account.changes.count == 0 }
    }

    /// The button takes a tap.
    private func rested(line: UInt = #line) async throws {
        try await waitUntil("rested, line \(line)") { room.writing.restsUntil == nil }
    }

    private func saveBlank() async throws {
        try await rested()
        room.saveEdit(for: room.writing.button)
    }

    private func save(line: UInt = #line) async throws {
        try await rested(line: line)
        field.send()
        try await ended(line: line)
    }

    /// Each request that came in: its length, and whether it changed something.
    private func updates() async throws -> [String] {
        try await mock.changes().filter { $0.what == "update" }.map { "\($0.length ?? -1) \($0.done)" }
    }

    private func shows(_ text: String, line: UInt = #line) async throws {
        try await waitUntil("the row, line \(line)", timeout: 30) {
            guard case .rich(let rich, _)? = now?.rows.first(where: { $0.id == Self.own })?.body else { return false }
            return rich.blocks.flatMap(\.spans).map(\.text).joined() == text
        }
    }

    // The ends

    func testASavedEditIsAskedForOnce() async throws {
        try await enterEditing()
        change("The bench is oiled now 🪵")
        try await mock.answer(.edit, .hold)
        try await rested()
        field.send()
        try await waitUntil("asked", timeout: 30) { edit.isSaving }
        // A second tap, and a word typed after the first one.
        field.send()
        type(", twice")
        let asked = Date().addingTimeInterval(30)
        while try await updates().isEmpty, Date() < asked { try await Task.sleep(nanoseconds: 10_000_000) }
        try await mock.answer(.edit, .ok)
        try await ended()
        XCTAssertTrue(edit.isOpen && edit.isChanged)
        try await shows("The bench is oiled now 🪵")
        try await save()
        XCTAssertFalse(edit.isOpen)
        try await shows("The bench is oiled now 🪵, twice")
        let all = try await updates()
        XCTAssertEqual(all, ["25 true", "32 true"])
        XCTAssertNil(phone.app.messages.current)
    }

    /// The text stays with each, and the next save ends the edit: what the server has already is not asked for again.
    func testEachWayInWhichASaveIsNotDone() async throws {
        let table: [(how: MockServer.Answer, isUnsure: Bool, requests: [String])] = [
            (.refused, false, ["9 false", "9 true"]), (.error, true, ["9 false", "9 true"]),
            (.cut, true, ["9 false", "9 true"]), (.lost, true, ["9 true"]),
        ]
        try await enterEditing()
        var before = 0
        for (index, one) in table.enumerated() {
            let what = "\(one.how)"
            if !edit.isOpen { try await begin() }
            change("Notice \(index + 1)\(index + 1)")
            try await mock.answer(.edit, one.how)
            try await save()
            XCTAssertTrue(edit.isOpen, what)
            XCTAssertNotNil(edit.error, what)
            XCTAssertEqual(edit.isUnsure, one.isUnsure, what)
            XCTAssertEqual(edit.error == L10n.mobile_composer_edit_maybe_saved, one.isUnsure, what)
            try await mock.answer(.edit, .ok)
            try await save()
            XCTAssertFalse(edit.isOpen, what)
            try await shows("Notice \(index + 1)\(index + 1)")
            let all = try await updates()
            XCTAssertEqual(Array(all.dropFirst(before)), one.requests, what)
            before = all.count
        }
        XCTAssertNil(phone.app.messages.current)
    }

    /// The server asks to be asked later: nothing was changed.
    func testAServerThatIsAskedTooOften() async throws {
        try await enterEditing()
        change("Slowly now")
        try await mock.answer(.edit, .limit)
        try await save()
        if edit.isOpen {
            XCTAssertFalse(edit.isUnsure)
            try await quietWindow(2.1)
            try await save()
        }
        XCTAssertFalse(edit.isOpen)
        try await shows("Slowly now")
        let all = try await updates()
        XCTAssertEqual(all.filter { $0.hasSuffix("true") }.count, 1)
    }

    func testAMessageThatWasChangedElsewhereIsReplacedOnlyByASecondSave() async throws {
        try await enterEditing()
        change("Mine")
        try await mock.edit(Self.own, in: Self.rid, "Theirs")
        try await shows("Theirs")
        try await save()
        XCTAssertTrue(edit.error == L10n.mobile_composer_edit_changed)
        XCTAssertTrue(edit.text == "Mine")
        var all = try await updates()
        XCTAssertEqual(all, [])
        try await save()
        XCTAssertFalse(edit.isOpen)
        try await shows("Mine")
        all = try await updates()
        XCTAssertEqual(all, ["4 true"])
    }

    // The room

    func testNothingLeavesOnceTheRoomIsEncrypted() async throws {
        try await enterEditing()
        change("Between us")
        try await mock.state(Self.rid, .encrypted, true)
        try await waitUntil("encrypted", timeout: 30) { room.newest?.header.encryption.encrypted == true }
        // The field is still there at first, and may come back before the line closes.
        try await waitUntil("closed", timeout: 30) {
            if case .closed = room.writing.line { true } else { false }
        }
        try await save()
        try await saveBlank()
        try await ended()
        XCTAssertTrue(edit.isOpen && edit.text == "Between us")
        XCTAssertNotNil(edit.error)
        try await waitUntil("off the disk", timeout: 30) { !phone.texts.holds("Between us") }
        leave()
        try await page()
        XCTAssertTrue(edit.isOpen && field.text == "Between us")
        try await saveBlank()
        try await ended()
        let all = try await updates()
        XCTAssertEqual(all, [])
    }

    func testASaveGoesOnAfterTheRoomWasLeft() async throws {
        try await enterEditing()
        change("On the way out")
        try await rested()
        field.send()
        leave()
        try await ended()
        XCTAssertNil(phone.app.messages.current)
        try await page()
        XCTAssertFalse(edit.isOpen)
        try await shows("On the way out")
        let all = try await updates()
        XCTAssertEqual(all, ["14 true"])
    }

    // The process

    /// It ends once `text` is on the disk; the next one has the edit with it.
    private func dies(with text: String, _ meanwhile: () async throws -> Void = {}) async throws {
        try await waitUntil("on the disk", timeout: 30) { phone.texts.holds(text) }
        try await needSaved()
        phone.texts.die()
        (room, field) = (nil, nil)
        try await background()
        account = nil
        try await phone.stop()
        try await meanwhile()
        try await phone.start()
        account = try XCTUnwrap(phone.app.accounts.first)
        try await live()
        try await waitRow("marked", Self.rid) { $0.hasDraft }
        try await page()
        XCTAssertTrue(edit.isOpen && field.text == text)
    }

    /// The next core knows nothing of what this one has saved.
    func testAnEditThatGoesOnAfterASaveIsNoForeignChangeInTheNextProcess() async throws {
        try await enterEditing()
        change("One")
        try await mock.answer(.edit, .hold)
        try await rested()
        field.send()
        try await waitUntil("asked", timeout: 30) { edit.isSaving }
        type(" and two")
        try await mock.answer(.edit, .ok)
        try await ended()
        try await shows("One")
        try await dies(with: "One and two")
        try await save()
        XCTAssertNil(edit.error)
        XCTAssertFalse(edit.isOpen)
        try await shows("One and two")
        let all = try await updates()
        XCTAssertEqual(all, ["3 true", "11 true"])
    }

    func testAnEditOutlivesTheProcessAndKnowsItsMessage() async throws {
        try await enterEditing()
        for isOther in [false, true] {
            let text = isOther ? "Second try" : "First try"
            if !edit.isOpen { try await begin() }
            change(text)
            try await dies(with: text) {
                if isOther { try await self.mock.edit(Self.own, in: Self.rid, "Theirs") }
            }
            if isOther {
                try await shows("Theirs")
                try await save()
                XCTAssertTrue(edit.error == L10n.mobile_composer_edit_changed)
            }
            try await save()
            XCTAssertFalse(edit.isOpen)
            try await shows(text)
            try await waitUntil("no file", timeout: 30) { phone.texts.names.isEmpty }
        }
        let all = try await updates()
        XCTAssertEqual(all, ["9 true", "10 true"])
    }

    /// Where the core lists it, and only as long as something can be written there.
    func testTheMenuHasEditOnlyWhereItCanBeWritten() async throws {
        try await enter("changes")
        try await live()
        for (rid, has) in [("demo-owner", true), ("demo-ro", false)] {
            try await openRoom(rid)
            let opening = room.openMenu("\(rid)-own")
            try await waitUntil("filled", timeout: 30) { opening.isWhole }
            XCTAssertEqual(opening.menu.groups.joined().contains(.edit), has, rid)
            leave()
        }
    }
}
