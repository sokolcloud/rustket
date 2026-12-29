import RustketCore
import XCTest

@testable import RustketKit

/// `mobile/rules/save-button.json`, which Android's button and edits read too.
@MainActor
final class SaveButtonTableTests: EditTestCase {
    private typealias Case = SaveButtonTable.BaseCase

    /// The table's messages by those of the room.
    private static let messages = ["m1": "m", "m2": "n"]

    func testWhichTapCounts() async throws {
        let taps = try SaveButtonTable.read().taps
        for one in taps {
            try await fresh()
            func tap(_ button: SaveButtonTable.Button) throws -> FieldTap {
                let message = try button.editing.map { try XCTUnwrap(Self.messages[$0], one.name) }
                return FieldTap(message: message, failures: button.failures)
            }
            let now = try tap(one.now)
            try await comes(to: now, from: try tap(one.drawn), isNew: one.ms == nil)
            XCTAssertEqual(model.writing.button, now, one.name)
            if let ms = one.ms { clock.advance(by: .milliseconds(ms)) }
            XCTAssertEqual(model.writing.takes(try tap(one.drawn)), one.counts, one.name)
        }
        XCTAssertEqual(Set(taps.map(\.counts)), [true, false])
    }

    func testWhatTheNextSaveReplaces() async throws {
        let bases = try SaveButtonTable.read().bases
        for one in bases {
            try await fresh([kept("m", one.base, one.text)])
            if one.outcome != .restored { try await ends(one) }
            XCTAssertEqual(edit.isOpen, one.open, one.name)
            XCTAssertEqual(edit.error == L10n.mobile_composer_edit_changed, one.says, one.name)
            guard one.open else { continue }
            edits.onSave { _ in }
            try await save()
            XCTAssertTrue(edits.saves.last?.base == one.after, one.name)
        }
        XCTAssertEqual(Set(bases.map(\.outcome)), Set(Case.Outcome.allCases))
    }

    /// A new process with nothing but these edits, and its room.
    private func fresh(_ edits: [KeptTexts.Edit] = []) async throws {
        field?.ends()
        try await restart {
            for name in files!.names { try FileManager.default.removeItem(at: files!.file(name)) }
            if !edits.isEmpty { try put(KeptTexts(user: "alice", edits: [Chat(rid: "general"): edits])) }
        }
        if !edits.isEmpty { try await waitUntil("read") { isMarked() } }
        try await enter()
        XCTAssertEqual(edit.isOpen, !edits.isEmpty)
    }

    /// The field has changed last from what a button was drawn for to what it is for now.
    private func comes(to now: FieldTap, from drawn: FieldTap, isNew: Bool) async throws {
        if isNew { return }
        if let message = drawn.message ?? now.message { try await begin(message) }
        if let message = now.message, message != edit.message { try await begin(message) }
        if now.message == nil, edit.isOpen || now.failures == 0 {
            if !edit.isOpen { try await begin() }
            model.endEdit()
        }
        for _ in 0..<now.failures {
            if now.message == nil { try await failsToSend() } else { try await failsToSave() }
        }
    }

    private func failsToSave() async throws {
        edits.fail(FfiError.NotConnected)
        field.type("er")
        try await save()
    }

    private func failsToSend() async throws {
        let failures = composer.failures
        room.onSend { _ in throw FfiError.MessageTooLong(max: 3) }
        field.type("Hazelnuts")
        field.send()
        try await waitUntil("back") { composer.failures == failures + 1 }
    }

    /// The case's save and its end.
    private func ends(_ one: Case) async throws {
        let gate = edits.hold(Self.error(one.outcome))
        field.send()
        try await saves(1)
        XCTAssertTrue(edits.saves.last?.base == one.base, one.name)
        if one.typedOn { field.type(" and more") }
        gate.open()
        try await answered()
    }

    private static func error(_ outcome: Case.Outcome) -> FfiError? {
        switch outcome {
        case .saved, .restored: nil
        case .changedMeanwhile: .Refused(refusal: .changedMeanwhile)
        case .refused: .Refused(refusal: .notAllowed)
        case .notConnected: .NotConnected
        case .lost: .Timeout
        }
    }
}
