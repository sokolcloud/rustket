import RustketCore
import XCTest

@testable import RustketKit

/// The rules for encrypted rooms that Android has too. Two differences: this app shows no password that waits to be
/// saved yet, so nothing leads there; and it writes nothing into encrypted rooms, so of `line` only the
/// locked room is followed, and `mark`, `question` and `tap` are read and not followed.
final class EncryptionTableTests: XCTestCase {
    func testTheAccount() throws {
        let cases = try EncryptionTable.read().account
        for one in cases {
            XCTAssertEqual(EncryptionRules.words(one.state).key, one.words, one.name)
            let banner = EncryptionRules.banner(one.state, laterTapped: one.laterTapped, ourRetry: one.ourRetry)
            let opens = EncryptionRules.opens(one.state)
            if one.state == .passphraseToSave {
                XCTAssertNotNil(one.banner, one.name)
                XCTAssertEqual(one.opens, .save, one.name)
                XCTAssertNil(banner, one.name)
                XCTAssertNil(opens, one.name)
                continue
            }
            XCTAssertEqual(banner.map(EncryptionTable.AccountCase.Banner.init), one.banner, one.name)
            XCTAssertEqual(opens, one.opens.flatMap(page), one.name)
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

    func testTheLineOfALockedRoom() throws {
        let cases = try EncryptionTable.read().line
        XCTAssertEqual(Set(cases.map(\.block)), Set(EncryptionTable.LineCase.Block.allCases))
        let locked = cases.filter { $0.block == .locked }
        XCTAssertEqual(Set(locked.map(\.state)), Set(EncryptionTable.State.allCases))
        for one in locked {
            let header = Records.header(send: .encryptionRequired(block: .locked), encrypted: true)
            guard case .closed(let words) = ComposerLine.of(header) else { return XCTFail(one.name) }
            XCTAssertEqual(words.key, one.words, one.name)
            let opens = ComposerLine.opens(header, one.state.value)
            XCTAssertEqual(opens, one.opens.flatMap(page), one.name)
            XCTAssertEqual(opens.map { EncryptionRules.action($0).key }, one.action, one.name)
        }
        for one in cases where one.block != .locked { XCTAssertNil(one.opens, one.name) }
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
            guard one.body != .savePassphrase else {
                XCTAssertEqual(one.shows?.opens, .save, one.name)
                XCTAssertNil(shown?.action, one.name)
                XCTAssertNil(shown?.opens, one.name)
                continue
            }
            XCTAssertEqual(shown?.action?.key, one.shows?.action, one.name)
            XCTAssertEqual(shown?.opens, one.shows?.opens.flatMap(page), one.name)
        }
        XCTAssertEqual(Set(cases.compactMap(\.body)), Set(EncryptionTable.BodyCase.Body.allCases))
    }

    /// Read whole, so that a member or a word that is not known fails.
    func testWhatIsNotFollowedYet() throws {
        let table = try EncryptionTable.read()
        for count in [table.mark.count, table.question.count, table.tap.count] { XCTAssertGreaterThan(count, 0) }
    }

    /// Nil also for the page that this app does not have yet.
    private func page(_ page: EncryptionTable.Page) -> EncryptionPage? { page == .unlock ? .unlock : nil }
}
