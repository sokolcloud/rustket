import RustketCore
import XCTest

@testable import RustketKit

/// The one sentence beside what was typed. No failure prints a text.
@MainActor
final class ComposerNoteTests: XCTestCase {
    private final class Out: RoomOut {
        var isBusy = false
        var isSlow = false
        var isGone = false
        func snapshot() -> TimelineSnapshot { Records.timeline() }
        func takePlace() -> Int { 1 }
        func send(_ text: String, at place: Int) async throws -> String { throw FfiError.MessageTooLong(max: 5) }
        func leave(_ place: Int, _ end: OutEnd) {}
    }

    private let composer = ComposerModel(log: { _ in })
    private let out = Out()

    private func note(_ hasLocked: Bool = true) -> ComposerNote? { ComposerNote.of(composer, hasLocked: hasLocked) }

    /// Each one goes in the place of those that come after it.
    func testWhatOneHasToActOnGoesFirst() async {
        XCTAssertNil(note(false))
        XCTAssertEqual(note(), ComposerNote(kind: .locked, text: L10n.mobile_room_encryption_later))
        composer.open(out)
        composer.typed("Walnuts", base: composer.version)
        (out.isBusy, out.isSlow) = (true, true)
        XCTAssertEqual(note(), ComposerNote(kind: .waiting, text: L10n.mobile_composer_waits))
        composer.isUnconfirmed = true
        XCTAssertEqual(note(), ComposerNote(kind: .waiting, text: L10n.mobile_composer_unsent_waiting))
        composer.isInMemoryOnly = true
        XCTAssertEqual(note(), ComposerNote(kind: .kept, text: L10n.mobile_composer_kept_memory))
        composer.returns("Pecans", isCertain: true)
        XCTAssertEqual(note(), ComposerNote(kind: .error, text: L10n.mobile_composer_came_back))
        // The error goes with another text, the rest does not.
        composer.typed("Almonds", base: composer.version)
        XCTAssertEqual(note()?.kind, .kept)
        // Nothing is kept of nothing.
        composer.typed("", base: composer.version)
        XCTAssertEqual(note()?.kind, .waiting)
    }

    // By ear

    private let kept = ComposerNote(kind: .kept, text: L10n.mobile_composer_kept_memory)
    private let waits = ComposerNote(kind: .waiting, text: L10n.mobile_composer_waits)
    private let unsent = ComposerNote(kind: .waiting, text: L10n.mobile_composer_unsent_waiting)

    private func said(_ notes: [ComposerNote?], isBusy: Bool = false, isSeen: Bool = true) -> [LocalizedText?] {
        var ear = NoteEar()
        return notes.map { ear.next($0, isBusy: isBusy, isSeen: isSeen) }
    }

    func testANoteIsSaidOnceWhenItComes() async {
        XCTAssertEqual(said([nil, kept, kept, nil, kept]), [nil, kept.text, nil, nil, kept.text])
        XCTAssertEqual(said([unsent, kept, unsent]), [unsent.text, kept.text, unsent.text])
    }

    /// The first letter of a text brings the line back that its last one took away.
    func testWhatATextWaitsForIsSaidOnceForAMessage() async {
        XCTAssertEqual(said([waits, nil, waits], isBusy: true), [waits.text, nil, nil])
        var ear = NoteEar()
        XCTAssertNotNil(ear.next(waits, isBusy: true, isSeen: true))
        XCTAssertNil(ear.next(nil, isBusy: false, isSeen: true))
        XCTAssertNotNil(ear.next(waits, isBusy: true, isSeen: true), "the next message")
    }

    func testWhatIsSaidElsewhereIsNotSaidHere() async {
        let error = ComposerNote(kind: .error, text: L10n.mobile_composer_came_back)
        let locked = ComposerNote(kind: .locked, text: L10n.mobile_room_encryption_later)
        XCTAssertEqual(said([error, locked]), [nil, nil])
    }

    func testNobodyIsToldLate() async {
        XCTAssertEqual(said([kept], isSeen: false), [nil])
        var ear = NoteEar()
        XCTAssertNil(ear.next(kept, isBusy: false, isSeen: false))
        XCTAssertNil(ear.next(kept, isBusy: false, isSeen: true))
    }
}
