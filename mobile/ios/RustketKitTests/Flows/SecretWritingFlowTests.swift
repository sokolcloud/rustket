import RustketCore
import XCTest

@testable import RustketKit

/// Writing in encrypted rooms through the real core, with the scene `keys` of the mock server. After each flow nothing
/// went readable into an encrypted room, and no file of the phone holds a byte of what was typed. No failure names a
/// text.
@MainActor
final class SecretWritingFlowTests: WritingFlowTestCase {
    private static let password = "interop pass phrase words here"
    private static let party = "demo-party"

    /// What was typed under the lock, in words that stand nowhere else.
    private var secrets: [String] = []

    private var keys: EncryptionModel { account.encryption }

    override func tearDown() async throws {
        if phone?.app != nil {
            try await nothingIsOnTheDisk()
            let plain = try await mock.plain()
            XCTAssertEqual(plain, MockServer.Plain())
        }
        try await super.tearDown()
    }

    // The phone

    /// Every file of the app's folders, its own and the core's, in the two ways in which a text may stand there.
    private func nothingIsOnTheDisk(line: UInt = #line) async throws {
        try await FakeLife.returns("written") { await self.account.saveTexts().value }
        XCTAssertEqual(traces(of: secrets), 0, line: line)
    }

    private func traces(of texts: [String]) -> Int {
        var found = 0
        let all = FileManager.default.enumerator(at: phone.dirs.root, includingPropertiesForKeys: nil)
        var files = 0
        while let file = all?.nextObject() as? URL {
            guard let bytes = try? Data(contentsOf: file) else { continue }
            files += 1
            for text in texts {
                for coding in [String.Encoding.utf8, .utf16LittleEndian, .utf16BigEndian] {
                    guard let word = text.data(using: coding), bytes.range(of: word) != nil else { continue }
                    found += 1
                }
            }
        }
        XCTAssertGreaterThan(files, 0)
        return found
    }

    /// The core writes a moment later what it writes at all.
    private func settled() async throws {
        let line = phone.app.places.isEmpty ? nil : room.writing.line
        try await FakeLife.returns("the background") { await self.phone.app.scene(.background)?.value }
        try await nothingIsOnTheDisk()
        phone.app.scene(.active)
        try await online()
        if let line { try await waitUntil("as before", timeout: 30) { room.writing.line == line } }
    }

    /// Ends the process and starts the next one.
    private func restart() async throws {
        try await needSaved()
        phone.texts.die()
        (room, field) = (nil, nil)
        try await background()
        account = nil
        try await phone.stop()
        XCTAssertEqual(traces(of: secrets), 0, "between two processes")
        try await phone.start()
        account = try XCTUnwrap(phone.app.accounts.first)
        try await live()
    }

    // The person

    private func secret(_ text: String) -> String {
        secrets.append(text)
        return text
    }

    private func page(_ rid: String = party) async throws {
        try await openRoom(rid)
        field = FakeField(room.writing)
    }

    /// Signed in, the password given, and the room on the screen with its field.
    private func enterParty() async throws {
        try await enter("keys")
        try await live()
        try await waitUntil("asked for the password", timeout: 30) {
            keys.banner?.opens == .unlock && !keys.isResting
        }
        try await page()
        phone.app.openKeys(in: room)
        let unlocking = try XCTUnwrap(phone.app.unlocking)
        unlocking.edit(Secret(Self.password))
        unlocking.unlock()
        try await waitUntil("the field", timeout: 30) { room.writing.line == .field && !keys.isUnlocking }
        XCTAssertEqual(room.writing.mark?.isClosed, true)
    }

    private func isOff() async throws {
        try await mock.state(Self.party, .encrypted, false)
        try await waitUntil("the question", timeout: 30) { room.writing.line == .question(.roomOff) }
    }

    private func agrees() async throws {
        room.writing.agree(.roomOff)
        try await waitUntil("the field", timeout: 30) { room.writing.line == .field }
    }

    private func rested() async throws { try await waitUntil("rested") { room.writing.restsUntil == nil } }

    private func sealed(_ text: String, line: UInt = #line) async throws {
        let all = try await mock.sent().filter { $0.text == text }
        XCTAssertFalse(all.isEmpty, line: line)
        XCTAssertTrue(all.allSatisfy { $0.encrypted == true && $0.opened == true }, line: line)
    }

    /// The server has no request in which this text could be read.
    private func isUnknownToTheServer(_ text: String, line: UInt = #line) async throws {
        let readable = try await mock.sent().filter { $0.text == text && $0.encrypted != true }.count
        XCTAssertEqual(readable, 0, line: line)
    }

    // The flows

    func testWriteAnswerAndTryAgain() async throws {
        try await enterParty()
        let first = secret("Lanterns behind the shed 🏮")
        write(first)
        try await row(first, .sent)
        try await sealed(first)
        try await ready()

        // Refused, and tried again.
        try await mock.answer(.send, .refused)
        let second = secret("Cake for eleven people")
        write(second)
        let id = try await row(second, .notSent)
        try await ready()
        // The core marks as encrypted only what the server has given back.
        XCTAssertNil(rows(second).first?.encrypted)
        try await waitUntil("drawn") { room.copy(id) != nil }
        XCTAssertEqual(room.copy(id)?.staysHere, true)
        try await settled()
        try await mock.answer(.send, .ok)
        try await waitUntil("the field", timeout: 30) { room.writing.line == .field }
        XCTAssertEqual(rows(second).first?.isFailed, true)
        room.writing.retry(id)
        try await row(second, .sent)
        try await sealed(second)

        // An answer in a thread of it.
        phone.app.openThread(of: id, in: room)
        room = try XCTUnwrap(phone.app.room(Chat(rid: Self.party, thread: id)))
        room.draw(in: Records.setting())
        field = FakeField(room.writing)
        try await waitUntil("the thread", timeout: 30) { room.phase == .open && room.writing.line == .field }
        XCTAssertEqual(room.writing.mark?.isClosed, true)
        let third = secret("Nut free please")
        write(third)
        try await arrived(third)
        try await sealed(third)
        let reply = try await mock.sent().first { $0.text == third }
        XCTAssertEqual(reply?.tmid, id)
        try await settled()
    }

    /// Away and back, with letters typed while the keys are fetched anew.
    func testAwayAndBackWithAText() async throws {
        try await enterParty()
        let begun = secret("Hide the presents")
        type(begun)
        try await background()
        try await mock.answer(.fetchKeys, .hold)
        phone.app.scene(.active)
        try await waitUntil("held", timeout: 30) { room.writing.line == .held }
        XCTAssertEqual(room.writing.mark?.isClosed, true)
        type(" upstairs")
        field.send()
        XCTAssertTrue(field.shown == "Hide the presents upstairs")
        // Nobody asks for the time on the clock: the sentence comes by itself.
        try await waitUntil("said", timeout: 30) { room.composerNote?.kind == .keys }
        try await mock.answer(.fetchKeys, .ok)
        try await waitUntil("the field", timeout: 30) { room.writing.line == .field }
        XCTAssertTrue(field.shown == "Hide the presents upstairs")
        XCTAssertNil(room.composerNote)
        let none = try await mock.sent().count
        XCTAssertEqual(none, 0)
        try await rested()
        field.send()
        try await row("Hide the presents upstairs", .sent)
        try await sealed("Hide the presents upstairs")
    }

    /// The encryption is switched off while a text is on its way to the core, and the person says yes elsewhere.
    func testAYesElsewhereWhileATextWaits() async throws {
        try await enterParty()
        let gate = Gate()
        phone.core.holdSends(at: gate)
        let text = secret("Nobody tells Priya")
        write(text)
        try await waitUntil("at its call", timeout: 30) { phone.core.count("send") == 1 }
        try await isOff()
        try await agrees()
        phone.expectedLog = ["message not taken: refused"]
        gate.open()
        phone.core.holdSends(at: nil)
        try await ready()
        XCTAssertTrue(field.shown == text)
        XCTAssertEqual(composer.error, L10n.mobile_composer_less_secret)
        let none = try await mock.sent().count
        XCTAssertEqual(none, 0)
        try await settled()
        // A letter more, and the text is still none for the disk.
        let more = secret(" a word")
        type(more)
        XCTAssertEqual(room.composerNote?.text, L10n.mobile_composer_kept_until_closed)
        XCTAssertTrue(room.writing.textStaysHere)
        try await settled()
        try await isUnknownToTheServer(text)
    }

    /// Typed, sent, failed, switched off, agreed to, and the end of the process: no file has any of it.
    func testNoFileOfThePhoneHoldsATypedText() async throws {
        try await enterParty()
        let draft = secret("Balloons in the attic")
        type(draft)
        try await settled()
        while !field.text.isEmpty { field.deleteLast() }

        try await mock.answer(.send, .refused)
        let failed = secret("Cousins arrive at six")
        write(failed)
        try await row(failed, .notSent)
        try await ready()
        try await settled()

        let next = secret("Candles and matches")
        type(next)
        try await isOff()
        try await settled()
        try await agrees()
        type(", and a fuse")
        XCTAssertTrue(field.shown == "Candles and matches, and a fuse")
        XCTAssertNil(room.writing.mark)
        // So long the core's draft waits, and the core with its file.
        try await quietWindow(2)
        try await settled()
        leave()
        try await settled()
        try await restart()
        try await page()
        XCTAssertTrue(field.shown.isEmpty, "it went with the app, as it said")
        // What is typed now is no secret any more. The core keeps a sent one of a plain room: the search does
        // find what its file has.
        let plain = "Plates from the market"
        type(plain)
        try await waitUntil("on the disk", timeout: 30) { traces(of: [plain]) > 0 }
        leave()
        try await page("demo-quiet")
        try await mock.answer(.send, .ok)
        let other = "Umbrellas by the door"
        write(other)
        try await row(other, .sent)
        try await waitUntil("on the core's disk", timeout: 30) {
            phone.dirs.savedBytes().contains { $0.range(of: Data(other.utf8)) != nil }
        }
        try await isUnknownToTheServer(failed)
        try await isUnknownToTheServer(next)
    }

    /// An edit is begun in the readable room, and the room is encrypted under it. Its text goes from the disk, also when
    /// the room is readable once more.
    func testAnEditUnderWhichTheRoomIsEncrypted() async throws {
        try await enterParty()
        try await isOff()
        try await agrees()
        write("Ladder is in the yard")
        let id = try await row("Ladder is in the yard", .sent)
        try await ready()
        room.edit(id)
        try await waitUntil("the edit", timeout: 30) { room.writing.edit.isOpen }
        try await rested()
        let more = " and the good knife"
        type(more)
        try await waitUntil("on the disk", timeout: 30) { traces(of: [more]) > 0 }
        try await mock.state(Self.party, .encrypted, true)
        try await waitUntil("encrypted", timeout: 30) { room.newest?.header.encryption.encrypted == true }
        secrets.append(more)
        try await settled()
        XCTAssertTrue(room.writing.edit.isOpen)
        try await waitUntil("why it cannot be saved", timeout: 30) {
            room.composerNote?.text == L10n.mobile_refusal_encrypted
        }
        XCTAssertFalse(room.canSaveEdit)
        try await isOff()
        try await agrees()
        XCTAssertEqual(room.composerNote?.text, L10n.mobile_composer_kept_until_closed)
        try await settled()
        leave()
        try await settled()
        try await restart()
        try await page()
        XCTAssertFalse(room.writing.edit.isOpen, "it went with the app, as it said")
    }
}
