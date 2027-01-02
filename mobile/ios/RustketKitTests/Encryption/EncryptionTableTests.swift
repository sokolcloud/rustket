import RustketCore
import XCTest

@testable import RustketKit

/// The rules for encrypted rooms that Android has too. `question` is read and not followed yet, but for its first words:
/// of a server whose encryption is off, and of a room whose key is missing where the server allows readable text, this
/// app asks nothing and has no field (`ComposerLine.of`), nor one where readable text goes out without a question
/// (`notEncrypted`). Of that one `mark` is followed all the same.
final class EncryptionTableTests: XCTestCase {
    func testTheAccount() throws {
        let cases = try EncryptionTable.read().account
        for one in cases {
            XCTAssertEqual(EncryptionRules.words(one.state).key, one.words, one.name)
            let banner = EncryptionRules.banner(one.state, laterTapped: one.laterTapped, ourRetry: one.ourRetry)
            let opens = EncryptionRules.opens(one.state)
            XCTAssertEqual(banner.map(EncryptionTable.AccountCase.Banner.init), one.banner, one.name)
            XCTAssertEqual(opens, one.opens.map(page), one.name)
            if let banner { XCTAssertEqual(banner.opens, one.opens.map(page), one.name) }
        }
        XCTAssertEqual(cases.count, 64)
        let states = Set(cases.map(\.state))
        XCTAssertEqual(
            states,
            Set(EncryptionTable.State.allCases.filter { $0 != .failed }.map(\.value)).union(
                EncryptionTable.Failure.allCases.flatMap { why in
                    [true, false].map { .failed(failure: why.value, retrying: $0) }
                }))
    }

    func testTheLine() throws {
        let cases = try EncryptionTable.read().line
        typealias Block = EncryptionTable.LineCase.Block
        XCTAssertEqual(cases.count, Block.allCases.count * EncryptionTable.State.allCases.count)
        XCTAssertEqual(Set(cases.map(\.block)), Set(Block.allCases))
        XCTAssertEqual(Set(cases.map(\.state)), Set(EncryptionTable.State.allCases))
        for one in cases {
            for isEncrypted in [false, true] {
                let header = Records.header(
                    send: .encryptionRequired(block: one.block.value), encrypted: isEncrypted)
                let line = ComposerLine.of(header)
                XCTAssertEqual(line == .held, one.held, one.name)
                XCTAssertEqual(line.why?.key, one.words, one.name)
                let opens = ComposerLine.opens(header, one.state.value)
                XCTAssertEqual(opens, one.opens.map(page), one.name)
                XCTAssertEqual(opens.map { EncryptionRules.action($0).key }, one.action, one.name)
            }
        }
    }

    func testTheMarkBesideTheField() throws {
        let cases = try EncryptionTable.read().mark
        for one in cases {
            let sending = one.sending.value
            let mark = EncryptionRules.mark(sending, isHeld: one.held, isEditing: one.editing)
            XCTAssertEqual(mark.map { $0.isClosed ? .closed : .open }, one.mark, one.name)
            XCTAssertEqual(mark?.words.key, one.words, one.name)
            let header = Records.header(encrypted: true, sending: sending)
            XCTAssertEqual(ComposerLine.placeholder(header).key, one.emptyRoom, one.name)
            XCTAssertEqual(ComposerLine.placeholder(header, isThread: true).key, one.emptyThread, one.name)
        }
        XCTAssertEqual(Set(cases.map(\.sending)), Set(FilesTable.Sending.allCases))
        XCTAssertEqual(Set(cases.map(\.mark)), [.open, .closed, nil])
    }

    func testTheLock() throws {
        let cases = try EncryptionTable.read().lock
        for one in cases {
            let lock = EncryptionRules.lock(one.encrypted?.value, openLock: one.openLock)
            XCTAssertEqual(lock.map { $0.isClosed ? .closed : .open }, one.lock, one.name)
            XCTAssertEqual(lock?.words.key, one.words, one.name)
            XCTAssertEqual(lock?.note?.key, one.note, one.name)
        }
        XCTAssertEqual(Set(cases.compactMap(\.encrypted)), Set(EncryptionTable.LockCase.Mark.allCases))
        XCTAssertEqual(Set(cases.compactMap(\.lock)), Set(EncryptionTable.Lock.allCases))
    }

    /// As a row shows it.
    func testWhatStandsInPlaceOfAText() throws {
        let cases = try EncryptionTable.read().placeholder
        for one in cases {
            let opens = EncryptionRules.opens(one.reason.value, in: one.state.value)
            XCTAssertEqual(opens == .unlock, one.opensUnlock, one.name)
            // Where the table knows no key (Android's searches) a room's header says `off`.
            let context = RowRecords.context(
                body: one.explained ? .enterPassphrase : nil, key: one.key?.value ?? .off, account: one.state.value)
            let row = RowValue(RowRecords.row(.encrypted(reason: one.reason.value)), in: context)
            let face = row.face(startsGroup: true)
            guard case .placeholder(let shown)? = face.parts.last else { return XCTFail(one.name) }
            XCTAssertEqual(
                shown.text, Texts.english.resolve(LocalizedText(key: one.words, args: [])), one.name)
            XCTAssertEqual(shown.unlock != nil, one.opensUnlock, one.name)
            XCTAssertEqual(face.spoken.shows == .unlock, one.opensUnlock, one.name)
        }
        typealias Case = EncryptionTable.PlaceholderCase
        XCTAssertEqual(cases.count, 588)
        XCTAssertEqual(Set(cases.map(\.reason)), Set(Case.Reason.allCases))
        XCTAssertEqual(Set(cases.map(\.state)), Set(EncryptionTable.State.allCases))
        XCTAssertEqual(Set(cases.map(\.key)), Set(Case.Key.allCases.map(Optional.some) + [nil]))
    }

    func testWhatStandsInPlaceOfTheMessages() throws {
        let cases = try EncryptionTable.read().body
        for one in cases {
            let shown = one.body.map { EncryptionRules.body($0.value, room: "walnuts") }
            XCTAssertEqual(shown?.title.key, one.shows?.title, one.name)
            XCTAssertEqual(shown?.words.key, one.shows?.words, one.name)
            XCTAssertEqual(shown?.action?.key, one.shows?.action, one.name)
            XCTAssertEqual(shown?.opens, one.shows?.opens.map(page), one.name)
        }
        XCTAssertEqual(Set(cases.compactMap(\.body)), Set(EncryptionTable.BodyCase.Body.allCases))
    }

    /// Read whole, so that a member or a word that is not known fails.
    func testWhatIsNotFollowedYet() throws {
        let table = try EncryptionTable.read()
        XCTAssertEqual(table.question.count, 6)
        for one in table.question {
            let line = ComposerLine.of(
                Records.header(send: .askUnencrypted(why: one.why.value, keyLocked: one.keyLocked)))
            // Only the first of them is asked yet.
            switch one.why {
            case .roomOff: XCTAssertEqual(line.why?.key, one.words, one.name)
            case .serverOff: XCTAssertEqual(line, .closed(L10n.mobile_room_no_encrypted_writing), one.name)
            case .noKey:
                let why = one.keyLocked ? L10n.e2e_composer_locked : L10n.e2e_composer_waiting
                XCTAssertEqual(line, .closed(why), one.name)
            }
        }
    }

    private func page(_ page: EncryptionTable.Page) -> EncryptionPage {
        switch page {
        case .unlock: .unlock
        case .save: .save
        }
    }
}
