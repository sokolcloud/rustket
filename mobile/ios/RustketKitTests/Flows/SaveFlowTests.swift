import RustketCore
import XCTest

@testable import RustketKit

/// The password that this phone makes, through the real core, with the scene `keys-new` of the mock server. No failure
/// names it.
@MainActor
final class SaveFlowTests: RoomFlowTestCase {
    private var keys: EncryptionModel { account.encryption }
    /// Every password that was shown.
    private var shown: [String] = []

    override func tearDown() async throws {
        if phone?.app != nil {
            var printed = phone.log.lines.joined(separator: "\n")
            for value in [keys, keys.saving as Any, phone.app!] as [Any] {
                printed += "\(value)" + String(reflecting: value)
                dump(value, to: &printed)
            }
            if let lines = try await CoreLog.shared?.settled() { printed += lines.joined(separator: "\n") }
            XCTAssertFalse(shown.contains { printed.contains($0) }, "the password is printed")
            let plain = try await mock.plain()
            XCTAssertEqual(plain, MockServer.Plain())
        }
        try await super.tearDown()
    }

    private func offered() async throws {
        try await waitUntil("the banner", timeout: 30) { keys.banner?.opens == .save && !keys.isResting }
    }

    /// Opened from the rooms, with the words.
    private func opened(line: UInt = #line) async throws -> (page: SaveModel, words: String) {
        phone.app.openKeys(of: account.id)
        let page = try XCTUnwrap(phone.app.saving, line: line)
        page.seen(true)
        try await waitUntil("the words, line \(line)", timeout: 30) { page.secret != nil }
        let words = try XCTUnwrap(page.secret, line: line).reveal()
        if !shown.contains(words) { shown.append(words) }
        return (page, words)
    }

    /// Shown, saved, and asked for at the next sign-in: no other one opens the keys.
    func testThePasswordThatIsSavedIsAskedForNextTime() async throws {
        try await enter("keys-new")
        try await live()
        try await offered()
        let (page, words) = try await opened()
        XCTAssertEqual(words.split(separator: " ").count, 12)
        XCTAssertTrue(words.allSatisfy { $0 == " " || $0.isASCII && $0.isLowercase })
        // A return fetches the keys anew, and shows the same words.
        page.seen(false)
        try await background()
        XCTAssertNil(page.secret)
        phone.app.scene(.active)
        page.seen(true)
        try await waitUntil("the words again", timeout: 30) { page.secret != nil }
        XCTAssertTrue(page.secret?.reveal() == words, "another password after a return")
        page.inSight()
        page.saved()
        page.agree()
        try await waitUntil("saved", timeout: 30) { phone.app.keysPage == nil && !keys.isSaving }
        XCTAssertEqual(keys.settled, .ready)
        XCTAssertNil(keys.banner)
        XCTAssertEqual(phone.app.messages.current?.text, L10n.e2e_enabled_toast)
        phone.closeMessages()

        // Nothing is left to be lost.
        phone.app.leave.ask(.signOut, serverId: account.id)
        try await waitUntil("signed out", timeout: 30) {
            phone.app.screen == .login(id: account.id) && !account.signingOut
        }
        XCTAssertNil(phone.app.leave.ask)
        try await phone.signIn(account, user: "maya", password: "maya-pass")
        try await waitUntil("asked for", timeout: 30) { keys.banner?.opens == .unlock && !keys.isResting }
        for (password, opens) in [(String(words.dropLast()), false), (words, true)] {
            phone.app.openKeys(of: account.id)
            let unlock = try XCTUnwrap(phone.app.unlocking)
            unlock.edit(Secret(password))
            unlock.unlock()
            try await waitUntil("checked", timeout: 30) { !keys.isUnlocking }
            XCTAssertEqual(keys.settled == .ready, opens)
            phone.app.closeKeys()
        }
        phone.expectedLog = phone.log.lines.filter { $0 == "keys not unlocked: refused" }
    }

    /// Before the server has the keys nobody is told of a password, and a sign-out leads to it once it has.
    func testThePasswordWaitsForTheServer() async throws {
        mock = try await MockServer.start(scene: "keys-new")
        try await mock.answer(.saveKeys, .hold)
        try await phone.start()
        try await phone.acceptTerms()
        account = try await phone.add(mock.url)
        try await signIn()
        try await live()
        try await mock.heard(1, "POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")
        account.readState()
        XCTAssertTrue(keys.isResting)
        XCTAssertNil(keys.banner)
        phone.app.openKeys(of: account.id)
        XCTAssertNil(phone.app.keysPage)
        try await mock.answer(.saveKeys, .ok)
        try await offered()
        try await phone.leave(.signOut, account, reaches: .warning)
        XCTAssertEqual(phone.app.leave.ask?.showsPassword, true)
        phone.app.leave.showsPassword()
        let page = try XCTUnwrap(phone.app.saving)
        page.seen(true)
        try await waitUntil("the words", timeout: 30) { page.secret != nil }
        shown.append(page.secret?.reveal() ?? "")
        phone.app.closeKeys()
        XCTAssertEqual(account.state.phase, .signedIn)
        let logouts = try await mock.count("POST", "/api/v1/logout")
        XCTAssertEqual(logouts, 0)
        // Put off, it is the same one.
        let first = shown[0]
        let words = try await opened().words
        XCTAssertTrue(first == words, "another password")
    }
}
