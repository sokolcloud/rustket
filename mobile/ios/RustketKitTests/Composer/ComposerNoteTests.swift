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
        func load(_ quotes: [Quote]) async -> QuotePages.End { .stopped }
        func stopLoading() {}
        func send(_ message: Written, as newId: String?, at place: Int) async throws -> String {
            throw FfiError.MessageTooLong(max: 5)
        }
        func leave(_ place: Int, _ end: OutEnd) {}
    }

    private let composer = ComposerModel(log: { _ in })
    private let out = Out()

    private func note(_ hasLocked: Bool = true, _ header: RoomHeader? = Records.header()) -> ComposerNote? {
        ComposerNote.of(composer, header: header, hasLocked: hasLocked)
    }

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
        composer.isRefusedByDisk = true
        XCTAssertEqual(note(), ComposerNote(kind: .kept, text: L10n.mobile_composer_kept_until_closed))
        composer.isOnDisk = true
        XCTAssertEqual(note()?.kind, .waiting, "the file has this text")
        composer.isInMemoryOnly = true
        XCTAssertEqual(note(), ComposerNote(kind: .kept, text: L10n.mobile_composer_kept_until_closed))
        composer.isRefusedByDisk = false
        XCTAssertEqual(note(), ComposerNote(kind: .kept, text: L10n.mobile_composer_kept_until_closed))
        composer.returns("Pecans", isCertain: true)
        XCTAssertEqual(note(), ComposerNote(kind: .error, text: L10n.mobile_composer_came_back))
        // The error goes with another text, the rest does not.
        composer.typed("Almonds", base: composer.version)
        XCTAssertEqual(note()?.kind, .kept)
        // Nothing is kept of nothing.
        composer.typed("", base: composer.version)
        XCTAssertEqual(note()?.kind, .waiting)
    }

    /// "Encrypted now" only while the header says so, whatever stands at the room's end. Before there is a header there is
    /// no note.
    func testTheWordsOfWhatIsOnlyInMemory() async {
        composer.open(out)
        composer.typed("Walnuts", base: composer.version)
        composer.isInMemoryOnly = true
        let table: [(RoomHeader?, LocalizedText?)] = [
            (nil, nil),
            (Records.header(), L10n.mobile_composer_kept_until_closed),
            (Records.header(encrypted: true), L10n.mobile_composer_kept_memory),
            (Records.header(send: .readOnly, encrypted: true), L10n.mobile_composer_kept_memory),
            (Records.header(send: .readOnly), L10n.mobile_composer_kept_until_closed),
            (
                Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false)),
                L10n.mobile_composer_kept_until_closed
            ),
        ]
        for (number, (header, text)) in table.enumerated() {
            XCTAssertEqual(note(true, header), text.map { ComposerNote(kind: .kept, text: $0) }, "number \(number)")
        }
        // The sentence of an encrypted room goes before that of a disk that refuses.
        composer.isRefusedByDisk = true
        XCTAssertEqual(note(true, Records.header(encrypted: true))?.text, L10n.mobile_composer_kept_memory)
        composer.returns("Pecans", isCertain: true)
        XCTAssertNil(note(true, nil), "an error before anything is known")
    }

    // By ear

    private let asked = ComposerNote(kind: .kept, text: L10n.mobile_composer_kept_until_closed)
    private let kept = ComposerNote(kind: .kept, text: L10n.mobile_composer_kept_memory)
    private let waits = ComposerNote(kind: .waiting, text: L10n.mobile_composer_waits)
    private let unsent = ComposerNote(kind: .waiting, text: L10n.mobile_composer_unsent_waiting)

    /// Each is told as soon as it comes. `isKept`: without a text too nothing would be kept.
    private func said(_ notes: [ComposerNote?], isBusy: Bool = false, isKept: Bool = false) -> [LocalizedText?] {
        var ear = NoteEar()
        return notes.map {
            ear.next($0, isBusy: isBusy, isKeptNowhere: isKept || $0?.kind == .kept)
            return ear.tell()
        }
    }

    /// Nothing is told before all of them have come.
    private func untold(_ notes: [ComposerNote?], isBusy: Bool = false) -> LocalizedText? {
        var ear = NoteEar()
        for note in notes { ear.next(note, isBusy: isBusy, isKeptNowhere: true) }
        return ear.untold
    }

    func testANoteIsSaidOnceWhenItComes() async {
        XCTAssertEqual(said([nil, kept, kept, nil, kept]), [nil, kept.text, nil, nil, kept.text])
        XCTAssertEqual(said([unsent, kept, unsent]), [unsent.text, kept.text, unsent.text])
        // The same thing in the words that stand beside a question.
        XCTAssertEqual(said([kept, asked, kept, nil, asked]), [kept.text, nil, nil, nil, asked.text])
    }

    /// An empty field has no note, and the next message's first letter brings it back.
    func testThatATextIsNotKeptIsSaidOnceAsLongAsItIsSo() async {
        XCTAssertEqual(said([kept, nil, kept, nil, asked], isKept: true), [kept.text, nil, nil, nil, nil])
        XCTAssertEqual(said([kept, waits, kept], isKept: true), [kept.text, waits.text, nil])
        let error = ComposerNote(kind: .error, text: L10n.mobile_composer_came_back)
        XCTAssertEqual(said([kept, error, kept], isKept: true), [kept.text, nil, nil])
        XCTAssertEqual(untold([kept, nil, kept]), kept.text, "it was never said")
    }

    /// The note in whose place it stands comes back after it.
    func testTheLoadingIsSaidOnceEachTime() async {
        let loads = ComposerNote(kind: .loading, text: L10n.mobile_composer_quote_loading)
        XCTAssertEqual(said([nil, loads, loads, nil, loads], isBusy: true), [nil, loads.text, nil, nil, loads.text])
        XCTAssertEqual(said([kept, loads, kept]), [kept.text, loads.text, nil])
        XCTAssertEqual(untold([kept, loads]), loads.text)
        XCTAssertEqual(untold([kept, loads, kept]), kept.text, "it was never said")
        XCTAssertNil(untold([loads, nil], isBusy: true), "it was over at once")
    }

    /// The first letter of a text brings the line back that its last one took away.
    func testWhatATextWaitsForIsSaidOnceForAMessage() async {
        XCTAssertEqual(said([waits, nil, waits], isBusy: true), [waits.text, nil, nil])
        var ear = NoteEar()
        ear.next(waits, isBusy: true, isKeptNowhere: false)
        XCTAssertNotNil(ear.tell())
        ear.next(nil, isBusy: false, isKeptNowhere: false)
        ear.next(waits, isBusy: true, isKeptNowhere: false)
        XCTAssertNotNil(ear.tell(), "the next message")
    }

    func testWhatIsSaidElsewhereIsNotSaidHere() async {
        let error = ComposerNote(kind: .error, text: L10n.mobile_composer_came_back)
        let locked = ComposerNote(kind: .locked, text: L10n.mobile_room_encryption_later)
        XCTAssertEqual(said([error, locked]), [nil, nil])
    }

    /// It waits for the page to be seen, as long as it stands there.
    func testOnlyWhatStillStandsIsSaidLater() async {
        XCTAssertEqual(untold([kept, kept]), kept.text)
        XCTAssertEqual(untold([waits, kept]), kept.text)
        XCTAssertEqual(untold([kept, asked]), asked.text)
        let error = ComposerNote(kind: .error, text: L10n.mobile_composer_came_back)
        for isBusy in [true, false] {
            XCTAssertNil(untold([kept, nil], isBusy: isBusy))
            XCTAssertNil(untold([kept, error], isBusy: isBusy))
            XCTAssertEqual(untold([waits, nil, waits], isBusy: isBusy), waits.text, "it was never said")
        }
    }
}
