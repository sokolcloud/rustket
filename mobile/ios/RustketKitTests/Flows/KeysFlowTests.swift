import RustketCore
import XCTest

@testable import RustketKit

/// The encryption keys through the real core, with the scene `keys` of the mock server. After each flow nothing went
/// readable into an encrypted room, and neither the password nor a message was printed.
@MainActor
final class KeysFlowTests: WritingFlowTestCase {
    private static let password = "interop pass phrase words here"
    private static let party = "demo-party"

    private static let button = Texts.english.resolve(L10n.e2e_banner_enter_password_action)

    private var keys: EncryptionModel { account.encryption }

    override func tearDown() async throws {
        if phone?.app != nil {
            // A refusal and a failure stand in the log by their names alone.
            phone.expectedLog = phone.log.lines.filter {
                $0 == "keys not unlocked: refused" || $0.hasPrefix("keys not tried again: ")
            }
            var printed = phone.log.lines.joined(separator: "\n")
            let page = phone.app.unlocking
            for value in [keys, page as Any, keys.banner as Any, phone.app!] as [Any] {
                printed += "\(value)" + String(reflecting: value)
                dump(value, to: &printed)
            }
            if let lines = try await CoreLog.shared?.settled() { printed += lines.joined(separator: "\n") }
            XCTAssertFalse(printed.contains("interop pass"), "the password is printed")
            let plain = try await mock.plain()
            XCTAssertEqual(plain, MockServer.Plain())
        }
        try await super.tearDown()
    }

    private func asked(for password: String, line: UInt = #line) async throws -> UnlockModel {
        phone.app.openKeys(in: room)
        let page = try XCTUnwrap(phone.app.unlocking, line: line)
        page.edit(Secret(password))
        page.unlock()
        XCTAssertTrue(page.isBusy, line: line)
        try await waitUntil("checked, line \(line)", timeout: 30) { !keys.isUnlocking }
        return page
    }

    /// Signed in, the password asked for, and the room on the screen.
    private func enterParty(allowsReadable: Bool = false) async throws {
        try await enter("keys")
        if allowsReadable { try await mock.set("E2E_Allow_Unencrypted_Messages", "true") }
        try await live()
        try await waitUntil("asked for the password", timeout: 30) { asks }
        try await openRoom(Self.party)
        try await waitUntil("the messages", timeout: 30) { row("last") != nil }
    }

    private func unlock() async throws {
        _ = try await asked(for: Self.password)
        XCTAssertNil(phone.app.unlocking)
        try await waitUntil("all open", timeout: 30) { row("last").map(isRead) == true }
    }

    private var asks: Bool { keys.banner?.opens == .unlock && !keys.isResting }

    private func row(_ word: String) -> RowFace? { face("\(Self.party)-\(word)") }

    private func face(_ id: String) -> RowFace? {
        if case .message(let row)? = room.view.item("m:\(id)") { row.face(startsGroup: true) } else { nil }
    }

    private func isRead(_ row: RowFace) -> Bool {
        row.parts.contains { if case .text = $0 { true } else { false } }
    }

    private func placeholder(_ word: String) -> RowPlaceholder? {
        row(word)?.parts.lazy.compactMap { if case .placeholder(let it) = $0 { it } else { nil } }.first
    }

    private func opens(_ part: RowPart) -> Bool {
        if case .placeholder(let it) = part { it.unlock != nil } else { false }
    }

    // The password

    func testThePasswordOpensTheRoomThatIsRead() async throws {
        try await enterParty()
        let before = messages(room)
        XCTAssertEqual(placeholder("last")?.text, Texts.english.resolve(L10n.e2e_msg_locked))
        XCTAssertEqual(placeholder("last")?.unlock, Self.button)
        XCTAssertEqual(EncryptionRules.words(.passphraseNeeded(lastWrong: false)), keys.words)

        let page = try await asked(for: "interop pass phrase words her")
        XCTAssertTrue(phone.app.unlocking === page)
        XCTAssertEqual(page.line?.text, L10n.e2e_wrong_password)
        XCTAssertTrue(page.isEmpty)
        XCTAssertEqual(placeholder("last")?.unlock, Self.button)
        phone.app.closeKeys()

        try await unlock()
        XCTAssertEqual(phone.app.messages.current?.text, L10n.e2e_enabled_toast)
        XCTAssertEqual(keys.words, EncryptionRules.words(.ready))
        XCTAssertNil(keys.banner)
        try await waitUntil("the lower end", timeout: 30) { room.writing.line == .field }
        XCTAssertEqual(messages(room), before, "the same rows")
        for word in ["own", "edited", "markup"] { XCTAssertEqual(row(word).map(isRead), true, word) }
        // No password opens these.
        for word in ["no-key", "broken"] where row(word) != nil {
            XCTAssertNotNil(placeholder(word), word)
            XCTAssertNil(placeholder(word)?.unlock, word)
        }
    }

    /// The account has its keys, and the room waits for somebody who hands on its own.
    func testARoomWhoseKeyComesLater() async throws {
        try await enterParty()
        try await unlock()
        leave()
        try await openRoom("demo-gifts")
        let last = "demo-gifts-last"
        try await waitUntil("the messages", timeout: 30) { face(last) != nil }
        XCTAssertEqual(face(last).map(isRead), false)
        XCTAssertFalse(face(last)?.parts.contains(where: opens) ?? true)
        try await mock.offerKey("demo-gifts")
        try await waitUntil("open", timeout: 60) { face(last).map(isRead) == true }
    }

    // A return

    /// While the keys are fetched anew the screen says what it said before.
    func testAReturnMovesNothing() async throws {
        try await enterParty()
        try await unlock()
        try await heldReturn { XCTAssertNil(self.keys.banner, $0) }
        XCTAssertEqual(keys.words, EncryptionRules.words(.ready))
        try await waitUntil("open again", timeout: 30) { row("last").map(isRead) == true }
    }

    /// Messages that no key of this phone opens go on saying why, also while they are tried again.
    func testAReturnKeepsTheWordsOfWhatStaysClosed() async throws {
        try await enterParty()
        try await unlock()
        let closed: [(word: String, reason: EncryptedReason, text: LocalizedText)] = [
            ("no-key", .noKey, L10n.e2e_msg_no_key), ("broken", .keyError, L10n.e2e_msg_key_error),
        ]
        func reason(_ word: String) -> EncryptedReason? {
            let row = room.newest?.rows.first { $0.id == "\(Self.party)-\(word)" }
            guard case .encrypted(let reason)? = row?.body else { return nil }
            return reason
        }
        func check(_ when: String) {
            for (word, kept, text) in closed {
                XCTAssertEqual(reason(word), kept, "\(word), \(when)")
                XCTAssertEqual(placeholder(word)?.text, Texts.english.resolve(text), "\(word), \(when)")
            }
        }
        try await waitUntil("tried", timeout: 30) {
            closed.allSatisfy { reason($0.word) == $0.reason && placeholder($0.word) != nil }
        }
        check("before")
        try await heldReturn(check)
        // Until they have been tried with the new keys, and a while longer.
        try await waitUntil("open again", timeout: 30) { row("last").map(isRead) == true }
        let end = Date().addingTimeInterval(1)
        while Date() < end {
            check("tried again")
            try await Task.sleep(nanoseconds: 1_000_000)
        }
    }

    func testAReturnWithoutThePasswordRestsTheButtonsAlone() async throws {
        try await enterParty()
        let words = keys.banner?.text
        XCTAssertNotNil(words)
        try await heldReturn {
            XCTAssertEqual(self.keys.banner?.text, words, $0)
            XCTAssertEqual(self.placeholder("last")?.unlock, Self.button, $0)
        } atRest: {
            self.phone.app.openKeys(in: self.room)
            XCTAssertNil(self.phone.app.unlocking, "a tap while the keys are fetched")
            try await waitUntil("shown as resting") { self.keys.banner?.takesTap == false }
        }
        try await waitUntil("takes a tap", timeout: 30) { !keys.isResting && keys.banner?.takesTap == true }
        try await unlock()
    }

    /// Such a room has neither strip nor panel, and no key beside its name. The line in place of the field leads to the
    /// password, also while the keys load.
    func testAReturnWhereTheServerAllowsReadableText() async throws {
        try await enterParty(allowsReadable: true)
        try await waitUntil("no key beside the name", timeout: 30) { look?.marks.isEmpty == true }
        XCTAssertNil(room.header?.encryption.body)
        XCTAssertEqual(room.newest?.header.send, .askUnencrypted(why: .noKey, keyLocked: true))
        XCTAssertEqual(look?.line, .closed(L10n.e2e_composer_locked))
        XCTAssertEqual(look?.opens, .unlock)
        try await heldReturn { XCTAssertEqual(self.placeholder("last")?.unlock, Self.button, $0) }
        try await waitUntil("taken", timeout: 30) { room.newest?.header.encryption.key == .locked }
        XCTAssertEqual(look?.marks, [])
        try await unlock()
        try await waitUntil("the key", timeout: 30) { look?.marks == [.encrypted] }
        try await waitUntil("its room's key", timeout: 30) { room.newest?.header.encryption.key == .ready }
        try await heldReturn { XCTAssertNil(self.keys.banner, $0) }
        try await waitUntil("open again", timeout: 30) { row("last").map(isRead) == true }
    }

    /// What the page draws of the header. All else of it is for whoever writes.
    private struct Look: Equatable {
        let name: String
        let kind: RoomKind
        let marks: [RowMark]
        let body: EncryptedBody?
        let search: SearchBlock?
        let line: ComposerLine
        let opens: EncryptionPage?
    }

    private var look: Look? {
        // A field that is held looks as one that is not.
        let line = room.writing.line == .held ? ComposerLine.field : room.writing.line
        return room.header.map {
            Look(
                name: $0.name, kind: $0.kind, marks: RowRules.marks([.encrypted], header: $0),
                body: $0.encryption.body, search: $0.encryption.search, line: line,
                opens: ComposerLine.opens($0, keys))
        }
    }

    private func heldReturn(
        _ check: @MainActor (String) -> Void, atRest: @MainActor () async throws -> Void = {}
    ) async throws {
        let words = keys.words
        let look = look
        XCTAssertNotNil(look)
        try await background()
        try await mock.answer(.fetchKeys, .hold)
        phone.app.scene(.active)
        try await waitUntil("the keys are fetched", timeout: 30) { keys.isResting }
        let held = Date().addingTimeInterval(1)
        func same(_ when: String) {
            check(when)
            XCTAssertEqual(keys.words, words, when)
            XCTAssertEqual(self.look, look, when)
        }
        while Date() < held {
            same("held")
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        try await atRest()
        XCTAssertTrue(keys.isResting)
        try await mock.answer(.fetchKeys, .ok)
        let end = Date().addingTimeInterval(30)
        while keys.isResting, Date() < end {
            same("until the answer")
            try await Task.sleep(nanoseconds: 1_000_000)
        }
        XCTAssertFalse(keys.isResting)
        same("answered")
    }

    // Keys that could not be loaded

    func testKeysThatCouldNotBeLoadedAreTriedAgain() async throws {
        mock = try await MockServer.start(scene: "keys")
        try await mock.answer(.fetchKeys, .error)
        try await phone.start()
        try await phone.acceptTerms()
        account = try await phone.add(mock.url)
        try await signIn()
        try await live()
        try await waitUntil("failed", timeout: 30) { keys.isBroken }
        try await openRoom(Self.party)
        XCTAssertEqual(keys.banner?.text, L10n.e2e_banner_error)
        XCTAssertEqual(keys.banner?.action, L10n.e2e_retry)
        XCTAssertNil(keys.opens)
        try await tried()
        XCTAssertTrue(keys.isBroken)
        try await mock.answer(.fetchKeys, .ok)
        try await tried()
        try await waitUntil("asked for the password", timeout: 30) { asks }
        try await unlock()
    }

    /// What "Retry" calls.
    private func tried() async throws {
        let before = try await fetches()
        try await waitUntil("takes a tap", timeout: 30) {
            keys.retry()
            return keys.isRetrying || !keys.isBroken
        }
        try await waitUntil("answered", timeout: 60) { !keys.isRetrying }
        let after = try await fetches()
        XCTAssertGreaterThan(after, before)
    }

    private func fetches() async throws -> Int { try await mock.count("GET", "/api/v1/e2e.fetchMyKeys") }
}
