import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class ComposerLineTests: XCTestCase {
    /// The person's own rights.
    private static let rights: [(SendAvailability, LocalizedText)] = [
        (.notJoined, L10n.room_composer_block_not_subscribed), (.archived, L10n.room_composer_block_archived),
        (.muted, L10n.room_composer_block_muted), (.readOnly, L10n.room_composer_block_read_only),
        (.youBlocked, L10n.room_composer_block_you_blocked), (.blockedByPartner, L10n.room_composer_block_blocked),
    ]
    private static let blocks: [(SendAvailability, LocalizedText)] = [
        (.encryptionRequired(block: .settingsUnknown), L10n.e2e_composer_settings_unknown),
        (.encryptionRequired(block: .roomUnknown), L10n.e2e_composer_room_unknown),
        (.encryptionRequired(block: .locked), L10n.e2e_composer_locked),
        (.encryptionRequired(block: .waitingKeys), L10n.e2e_composer_waiting),
        (.encryptionRequired(block: .unavailable), L10n.e2e_composer_unavailable),
        (.encryptionRequired(block: .keysLoading), L10n.e2e_account_state_loading),
    ]
    private static let questions: [(UnencryptedReason, LocalizedText)] = [
        (.roomOff, L10n.e2e_ask_room_off), (.serverOff, L10n.e2e_ask_server_off), (.noKey, L10n.e2e_ask_no_key),
    ]
    /// All that the header can say.
    static let sends: [SendAvailability] =
        [.allowed] + rights.map(\.0) + blocks.map(\.0)
        + questions.map { .askUnencrypted(why: $0.0, keyLocked: false) }

    private static let encrypted = ComposerLine.closed(L10n.mobile_room_no_encrypted_writing)

    private func line(_ send: SendAvailability, encrypted: Bool = false) -> ComposerLine {
        ComposerLine.of(Records.header(send: send, encrypted: encrypted))
    }

    // In the order of the rule

    func testWhoMayNotWriteReadsWhyAlsoInAnEncryptedRoom() async {
        for (send, why) in Self.rights {
            for encrypted in [false, true] { XCTAssertEqual(line(send, encrypted: encrypted), .closed(why)) }
        }
    }

    func testAnEncryptedRoomHasNoFieldWhateverTheFacadeSays() async {
        let rest = Self.sends.filter { send in !Self.rights.contains { $0.0 == send } }
        XCTAssertTrue(rest.contains(.allowed))
        for send in rest {
            // What the person can do about it comes before that this app cannot write there.
            let isLocked = send == .encryptionRequired(block: .locked)
            XCTAssertEqual(
                line(send, encrypted: true), isLocked ? .closed(L10n.e2e_composer_locked) : Self.encrypted, "\(send)")
        }
    }

    func testWhatTheEncryptionWaitsFor() async {
        for (send, why) in Self.blocks { XCTAssertEqual(line(send), .closed(why)) }
    }

    func testARoomWhoseEncryptionIsOffAsks() async {
        for isLocked in [false, true] {
            XCTAssertEqual(line(.askUnencrypted(why: .roomOff, keyLocked: isLocked)), .question(.roomOff))
            for why in [UnencryptedReason.serverOff, .noKey] {
                XCTAssertEqual(line(.askUnencrypted(why: why, keyLocked: isLocked)), Self.encrypted)
            }
        }
    }

    func testElseThereIsAField() async {
        XCTAssertEqual(line(.allowed), .field)
        XCTAssertEqual(ComposerLine.of(nil), .unknown)
    }

    func testEachReasonHasItsOwnSentence() async {
        for (why, text) in Self.questions { XCTAssertEqual(ComposerLine.text(of: why), text) }
        let sentences =
            (Self.rights + Self.blocks).map(\.1) + Self.questions.map(\.1) + [L10n.mobile_room_no_encrypted_writing]
        assertResolvable(sentences + [L10n.e2e_ask_agree])
        XCTAssertEqual(Set(sentences.map(\.key)).count, sentences.count)
    }

    func testTheEmptyFieldSaysThatNothingIsEncryptedAfterAYes() async {
        let readable = L10n.room_composer_placeholder_room_readable(room: "Lounge")
        XCTAssertEqual(ComposerLine.placeholder(Records.header(sending: .agreed)), readable)
        for sending in [SendEncryption.off, .encrypted, .notEncrypted] {
            XCTAssertEqual(
                ComposerLine.placeholder(Records.header(sending: sending)), L10n.room_composer_placeholder)
        }
        XCTAssertEqual(ComposerLine.placeholder(nil), L10n.room_composer_placeholder)
        assertResolvable([readable, L10n.room_composer_placeholder])
    }

    /// A read-only room whose rights come later: with the next timeline, without another opening.
    func testTheFieldComesWithTheRights() async throws {
        let account = FakeAccount()
        let model = RoomModel(
            chat: Chat(rid: "general"), account: account, tracker: CallTracker(), onGone: {}, log: { _ in })
        model.draw(in: Records.setting())
        try await waitUntil("open") { model.phase == .open }
        let room = try XCTUnwrap(account.opened.first)
        try room.publish(Records.timeline(version: 2, send: .readOnly))
        try await waitUntil("closed") {
            ComposerLine.of(model.header) == .closed(L10n.room_composer_block_read_only)
        }
        let composer = model.writing.composer
        composer.send("hello", base: composer.version)
        XCTAssertFalse(composer.text.isEmpty)
        try room.publish(Records.changed(room.snapshot(), header: Records.header()))
        try await waitUntil("the field") { ComposerLine.of(model.header) == .field }
        composer.send(composer.text, base: composer.version)
        try await waitUntil("sent") { composer.sent == 1 }
        XCTAssertEqual(account.opened.count, 1)
        model.close()
    }
}
