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
    ]
    private static let loading = SendAvailability.encryptionRequired(block: .keysLoading)
    private static let questions: [(UnencryptedReason, LocalizedText)] = [
        (.roomOff, L10n.e2e_ask_room_off), (.serverOff, L10n.e2e_ask_server_off), (.noKey, L10n.e2e_ask_no_key),
    ]
    /// All that the header can say.
    static let sends: [SendAvailability] =
        [.allowed, loading] + rights.map(\.0) + blocks.map(\.0)
        + questions.map { .askUnencrypted(why: $0.0, keyLocked: false) }

    /// Readable text in an encrypted room.
    private static let notYet = ComposerLine.closed(L10n.mobile_room_no_encrypted_writing)

    private func line(_ send: SendAvailability, encrypted: Bool = false) -> ComposerLine {
        ComposerLine.of(Records.header(send: send, encrypted: encrypted))
    }

    // In the order of the rule

    func testWhoMayNotWriteReadsWhyAlsoInAnEncryptedRoom() async {
        for (send, why) in Self.rights {
            for encrypted in [false, true] { XCTAssertEqual(line(send, encrypted: encrypted), .closed(why)) }
        }
    }

    func testAnEncryptedRoomHasItsFieldWhereWhatIsSentGoesOutEncrypted() async {
        XCTAssertEqual(line(.allowed, encrypted: true), .field)
        for sending in [SendEncryption.off, .encrypted, .agreed, .notEncrypted] {
            let header = Records.header(encrypted: true, sending: sending)
            XCTAssertEqual(ComposerLine.of(header), sending == .notEncrypted ? Self.notYet : .field, "\(sending)")
        }
    }

    func testWhatTheEncryptionWaitsFor() async {
        for encrypted in [false, true] {
            for (send, why) in Self.blocks { XCTAssertEqual(line(send, encrypted: encrypted), .closed(why)) }
            XCTAssertEqual(line(Self.loading, encrypted: encrypted), .held)
        }
    }

    /// Nobody took the person a right away: a field may come back at once.
    func testWhatTheEncryptionAloneCloses() async {
        for send in Self.sends {
            let isClosed = if case .closed = line(send) { true } else { false }
            let isRight = Self.rights.contains { $0.0 == send }
            XCTAssertEqual(
                ComposerLine.isClosedByKeys(Records.header(send: send)), isClosed && !isRight, "\(send)")
        }
        XCTAssertTrue(ComposerLine.isClosedByKeys(Records.header(encrypted: true, sending: .notEncrypted)))
    }

    /// Quotes and edits of encrypted rooms are not here yet.
    func testTheRowsOfAnEncryptedRoomChangeNothing() async {
        XCTAssertEqual(ComposerLine.ofRows(Records.header()), .field)
        for sending in [SendEncryption.encrypted, .agreed, .notEncrypted] {
            XCTAssertEqual(ComposerLine.ofRows(Records.header(encrypted: true, sending: sending)), Self.notYet)
        }
        for send in Self.sends where send != .allowed {
            // The header would contradict itself: no yes is asked for there.
            let isAsked = if case .question = line(send) { true } else { false }
            let header = Records.header(send: send, encrypted: true)
            XCTAssertEqual(ComposerLine.ofRows(header), isAsked ? Self.notYet : line(send))
            XCTAssertEqual(ComposerLine.of(header), isAsked ? Self.notYet : line(send))
        }
        XCTAssertEqual(ComposerLine.ofRows(nil), .unknown)
    }

    func testARoomWhoseEncryptionIsOffAsks() async {
        for isLocked in [false, true] {
            XCTAssertEqual(line(.askUnencrypted(why: .roomOff, keyLocked: isLocked)), .question(.roomOff))
            XCTAssertEqual(line(.askUnencrypted(why: .serverOff, keyLocked: isLocked)), Self.notYet)
        }
    }

    /// Also where the server would take readable text one can write there, with the key: the line says how it comes.
    func testARoomWithoutItsKeySaysWhatItWaitsFor() async {
        let asks = Encryption.passphraseNeeded(lastWrong: false)
        for encrypted in [false, true] {
            let cases: [(Bool, LocalizedText, EncryptionPage?)] = [
                (true, L10n.e2e_composer_locked, .unlock), (false, L10n.e2e_composer_waiting, nil),
            ]
            for (isLocked, why, opens) in cases {
                let header = Records.header(
                    send: .askUnencrypted(why: .noKey, keyLocked: isLocked), encrypted: encrypted,
                    sending: .notEncrypted)
                XCTAssertEqual(ComposerLine.of(header), .closed(why))
                XCTAssertEqual(ComposerLine.ofRows(header), .closed(why))
                XCTAssertTrue(ComposerLine.isClosedByKeys(header) && ComposerLine.refusesPlainText(header))
                XCTAssertEqual(ComposerLine.opens(header, asks), opens)
                XCTAssertNil(ComposerLine.opens(header, .ready))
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
        for sending in [SendEncryption.off, .encrypted] {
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
