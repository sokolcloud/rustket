import RustketCore
import XCTest

@testable import RustketKit

/// The app over a workspace whose encryption keys wait for the password.
@MainActor
class KeysTestCase: WritingAppTestCase {
    static let password = "walnut cedar"

    var account: AccountModel { app.accounts[0] }
    var keys: EncryptionModel { account.encryption }
    var page: UnlockModel? { app.unlocking }

    override func setUp() async throws {
        prepares = { $0.set(.passphraseNeeded(lastWrong: false)) }
        try await super.setUp()
    }

    override func tearDown() async throws {
        for line in log.lines { XCTAssertFalse(line.contains("walnut"), "the log") }
        try await super.tearDown()
    }

    /// The core tells it, and the account has it.
    func core(says state: Encryption, insecure: Bool = false) {
        a.set(state, insecure: insecure)
        account.readState()
    }

    func opened(line: UInt = #line) throws -> UnlockModel {
        app.openKeys(of: "a")
        return try XCTUnwrap(page, line: line)
    }

    /// Typed and sent. The answer comes when the gate opens.
    func sent(_ page: UnlockModel, _ answer: @escaping @Sendable (FakeAccount) throws -> Void) async throws -> Gate {
        let gate = Gate()
        let a = a!
        a.onUnlock { [weak a] _ in
            await gate.pass()
            if let a { try answer(a) }
        }
        let before = a.calls.count { $0 == "unlock" }
        page.edit(Secret(Self.password))
        page.unlock()
        XCTAssertTrue(page.isBusy)
        try await waitUntil("asked") { a.calls.count { $0 == "unlock" } == before + 1 }
        return gate
    }

    /// As its page does it: before that nothing of the room is shown.
    func drawn(_ model: RoomModel) async throws {
        let rows: @Sendable (RoomHeader) -> RowContext = {
            RowContext($0, formats: RowRecords.formats(), texts: .english, me: "alice", now: Records.noon)
        }
        model.draw(in: TimelineSetting(zone: .gmt, now: { Records.noon }, rows: rows))
        try await waitUntil("drawn") { model.view.lines.contains(where: \.isMessage) }
    }

    func answered() async throws { try await waitUntil("answered") { !keys.isUnlocking } }

    static func wrong(_ a: FakeAccount) throws {
        a.set(.passphraseNeeded(lastWrong: true))
        throw FfiError.Refused(refusal: .encryptionPassphraseWrong)
    }
}

extension SaveModel {
    /// The answers to "Have you saved it?"; nothing when that is not asked.
    func agree() { if let asks { answer(asks, yes: true) } }
    func decline() { if let asks { answer(asks, yes: false) } }
}
