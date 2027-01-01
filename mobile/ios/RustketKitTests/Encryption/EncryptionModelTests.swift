import RustketCore
import XCTest

@testable import RustketKit

/// What the banner, the row in "My account" and the rooms show of the keys, and that nothing of it moves while they
/// are loaded anew.
@MainActor
final class EncryptionModelTests: KeysTestCase {
    private static let failed = Encryption.failed(failure: .network, retrying: false)
    private static let tried = Encryption.failed(failure: .network, retrying: true)

    /// All that a view reads.
    private struct Seen: Equatable {
        let words: LocalizedText
        let banner, row: EncryptionBanner?
        let opens: EncryptionPage?
        let takesTap: Bool
    }

    private var seen: Seen {
        Seen(words: keys.words, banner: keys.banner, row: keys.row, opens: keys.opens, takesTap: keys.takesTap)
    }

    private func shows(_ what: String, _ shown: Bool) async throws {
        try await waitUntil(what) { keys.banner?.takesTap == shown }
    }

    func testNothingIsShownBeforeTheFirstState() async throws {
        core(says: .off)
        a.move(to: .signedOut(reason: nil))
        account.readState()
        a.set(Records.state(20, phase: .signedIn, connection: .online, user: "alice"))
        a.set(.loading)
        account.readState()
        XCTAssertNil(keys.banner)
        XCTAssertNil(keys.opens)
        XCTAssertEqual(keys.words, L10n.e2e_account_state_loading)
    }

    func testLoadingBetweenTwoEqualStatesMovesNothing() async throws {
        for state in [Encryption.passphraseNeeded(lastWrong: false), Self.failed, .readOnly, .ready, .passphraseToSave]
        {
            core(says: state)
            let before = seen
            core(says: .loading)
            XCTAssertEqual(seen, before)
            XCTAssertTrue(keys.isResting)
            core(says: state)
            XCTAssertEqual(seen, before)
            XCTAssertFalse(keys.isResting)
        }
    }

    /// The buttons do nothing at once, and are shown so only when it lasts.
    func testAButtonRestsWhileTheKeysLoad() async throws {
        core(says: .loading)
        app.openKeys(of: "a")
        XCTAssertNil(app.keysPage)
        try await waitUntil("counted") { clock.waits.contains(EncryptionModel.quiet) }
        XCTAssertTrue(keys.takesTap)
        clock.advance(by: EncryptionModel.quiet)
        try await shows("off", false)
        XCTAssertFalse(keys.takesTap)
        XCTAssertEqual(keys.words, L10n.e2e_account_state_locked)
        core(says: .passphraseNeeded(lastWrong: false))
        XCTAssertEqual(keys.banner?.takesTap, true)
        XCTAssertTrue(keys.takesTap)
        app.openKeys(of: "a")
        XCTAssertNotNil(app.keysPage)
    }

    func testTheTimeRunsAnewAfterAReturn() async throws {
        core(says: .loading)
        try await waitUntil("counted") { clock.waits.contains(EncryptionModel.quiet) }
        app.scene(.background)
        clock.advance(by: .seconds(60))
        app.scene(.active)
        try await waitUntil("counted anew") { clock.waits.contains(EncryptionModel.quiet) }
        XCTAssertTrue(keys.takesTap)
    }

    /// However often the core tries by itself: between two of its tries the person may be back in the network.
    func testRetryTakesATapWhileTheCoreTriesByItself() async throws {
        for state in [Self.failed, Self.tried, Self.failed, Self.tried] {
            core(says: state)
            XCTAssertEqual(keys.banner?.takesTap, true)
            XCTAssertEqual(keys.row?.takesTap, true)
        }
        clock.advance(by: EncryptionModel.quiet)
        try await quietWindow(0.05)
        XCTAssertEqual(keys.banner?.takesTap, true)
        keys.retry()
        try await waitUntil("asked") { a.calls.contains("retryKeys") }
    }

    func testRetryRestsWhileAReturnLoadsTheKeys() async throws {
        core(says: Self.tried)
        app.scene(.background)
        app.scene(.active)
        core(says: .loading)
        XCTAssertEqual(keys.banner?.takesTap, true)
        try await waitUntil("counted") { clock.waits.contains(EncryptionModel.quiet) }
        clock.advance(by: EncryptionModel.quiet)
        try await shows("off", false)
        core(says: Self.failed)
        XCTAssertEqual(keys.banner?.takesTap, true)
    }

    func testOneRetryOfOursAtATime() async throws {
        core(says: Self.failed)
        let gate = Gate()
        a.onKeysRetry { [weak a] in
            await gate.pass()
            a?.set(.passphraseNeeded(lastWrong: false))
        }
        keys.retry()
        XCTAssertEqual(keys.banner?.takesTap, false)
        core(says: Self.tried)
        XCTAssertEqual(keys.banner?.takesTap, false)
        keys.retry()
        try await waitUntil("asked") { a.calls.contains("retryKeys") }
        gate.open()
        try await waitUntil("done") { keys.opens == .unlock }
        try await waitUntil("over") { !keys.isRetrying }
        XCTAssertEqual(a.calls.count { $0 == "retryKeys" }, 1)
        XCTAssertNil(app.messages.current)
    }

    func testWhyARetryDidNotRun() async throws {
        core(says: Self.failed)
        a.onKeysRetry { throw FfiError.NotConnected }
        keys.retry()
        try await waitUntil("over") { !keys.isRetrying }
        XCTAssertEqual(try said(), L10n.mobile_admin_not_connected)
        a.onKeysRetry { throw FfiError.Refused(refusal: .encryptionNotWaiting) }
        keys.retry()
        try await waitUntil("over") { !keys.isRetrying }
        XCTAssertNil(app.messages.current)
        core(says: .ready)
        keys.retry()
        XCTAssertFalse(keys.isRetrying)
    }

    func testLaterLastsUntilAnotherState() async throws {
        keys.later()
        XCTAssertNil(keys.banner)
        XCTAssertNotNil(keys.row?.action)
        for state in [Encryption.loading, .passphraseNeeded(lastWrong: true), .passphraseNeeded(lastWrong: false)] {
            core(says: state)
            XCTAssertNil(keys.banner)
        }
        app.openKeys(of: "a")
        XCTAssertNotNil(page)
        app.closeKeys()
        core(says: .ready)
        core(says: .passphraseNeeded(lastWrong: false))
        XCTAssertNotNil(keys.banner)
    }

    func testEachWorkspaceHasItsOwn() async throws {
        core(says: .passphraseNeeded(lastWrong: false), insecure: true)
        keys.later()
        let other = app.accounts[1].encryption
        XCTAssertNil(other.banner)
        XCTAssertFalse(other.isInsecure)
        XCTAssertTrue(keys.isInsecure)
        app.openKeys(of: "b")
        XCTAssertNil(app.keysPage)
        _ = try opened()
        XCTAssertNil(other.page)
        app.select("b")
        XCTAssertNil(app.keysPage)
        XCTAssertNil(keys.page)
        app.openKeys(of: "a")
        XCTAssertNil(app.keysPage, "it is not on screen")
    }

    /// Of whoever signs in next nothing is known.
    func testAnotherPersonBeginsAnew() async throws {
        keys.later()
        a.set(Records.state(50, phase: .signedIn, connection: .online, user: "bob"))
        a.set(.loading)
        account.readState()
        XCTAssertNil(keys.banner)
        core(says: .passphraseNeeded(lastWrong: false))
        XCTAssertNotNil(keys.banner)
    }

    // The rooms

    private func room() async throws -> (model: RoomModel, room: FakeRoom) {
        let locked = Records.message("m", at: 1000, body: .encrypted(reason: .locked))
        let (model, room) = try await open(locked)
        try await drawn(model)
        try publish(room, 200, .encryptionRequired(block: .locked), .enterPassphrase)
        try await waitUntil("the body") { model.header?.encryption.body == .enterPassphrase }
        return (model, room)
    }

    private func publish(
        _ room: FakeRoom, _ version: UInt64, _ send: SendAvailability, _ body: EncryptedBody?
    ) throws {
        let locked = Records.message("m", at: 1000, body: .encrypted(reason: .locked))
        try room.publish(Records.timeline([locked], body: body, version: version, send: send, encrypted: true))
    }

    private func placeholder(_ model: RoomModel) -> RowPlaceholder? {
        for line in model.view.lines {
            guard case .message(let row)? = model.view.item(line.id) else { continue }
            if case .placeholder(let shown)? = row.face(startsGroup: true).parts.last { return shown }
        }
        return nil
    }

    /// While the keys load the core says nothing of the password: the panel, the line and the rows stay.
    func testARoomKeepsWhatItSaidWhileTheKeysLoad() async throws {
        let (model, room) = try await room()
        try await waitUntil("a row that leads there") { placeholder(model)?.unlock != nil }
        let (header, row, line) = (model.header, placeholder(model), ComposerLine.of(model.header))
        XCTAssertEqual(line, .closed(L10n.e2e_composer_locked))
        XCTAssertEqual(ComposerLine.opens(model.header, .passphraseNeeded(lastWrong: false)), .unlock)
        for isFirst in [true, false] {
            // The room and the account tell it in either order.
            if isFirst { core(says: .loading) }
            try publish(room, isFirst ? 201 : 203, .encryptionRequired(block: .keysLoading), nil)
            try await waitUntil("taken") { model.newest?.version == (isFirst ? 201 : 203) }
            if !isFirst { core(says: .loading) }
            try await quietWindow(0.05)
            XCTAssertEqual(model.header, header)
            XCTAssertEqual(placeholder(model), row)
            XCTAssertFalse(model.isHeaderBehind)
            core(says: .passphraseNeeded(lastWrong: false))
            try publish(room, isFirst ? 202 : 204, .encryptionRequired(block: .locked), .enterPassphrase)
            try await waitUntil("taken") { model.newest?.version == (isFirst ? 202 : 204) }
            XCTAssertEqual(model.header, header)
        }
        // Opened: the room's own key is still on its way, and nobody asks for a password any more.
        try publish(room, 205, .encryptionRequired(block: .keysLoading), nil)
        try await waitUntil("taken") { model.newest?.version == 205 }
        core(says: .ready)
        try await waitUntil("nothing asks") { model.header?.encryption.body == nil }
        XCTAssertEqual(ComposerLine.of(model.header), .closed(L10n.mobile_room_no_encrypted_writing))
        try await waitUntil("nor does a row") { placeholder(model)?.unlock == nil }
    }

    /// What waits says what for by the state of the room's key, which is set up anew after each return.
    func testTheRoomsKeyStaysWhileItIsSetUp() async {
        let asks = Encryption.passphraseNeeded(lastWrong: false)
        let now = RowRecords.header(encrypted: true, key: .establishing)
        for (key, settled, isHeld) in [
            (RoomKeyState.waitingKeys, Encryption.ready, true), (.ready, .ready, true), (.failed, .ready, true),
            (.locked, asks, true), (.locked, .ready, false), (.waitingKeys, asks, false), (.off, .ready, false),
        ] {
            let held = HeldRoom(RowRecords.header(encrypted: true, key: key), KeysNow(settled: settled))
            for isLoading in [true, false] {
                let drawn = held?.header(now, KeysNow(settled: settled, isLoading: isLoading))
                XCTAssertEqual(drawn?.encryption.key, isHeld ? key : .establishing, "\(key), \(settled)")
            }
        }
    }

    /// The core has no way to copy a header with another member in it: a new one must not be lost here.
    func testAHeldHeaderHasEveryMember() async {
        let first = Records.header(
            "Lounge", send: .encryptionRequired(block: .keysLoading), encrypted: true, sending: .notEncrypted,
            marked: true, canReact: false, threads: false, unreadThreads: ["x"], search: .encrypted,
            upload: .blocked, maxBytes: 7, filesEncrypted: true, kind: .private)
        let other = first.with(
            body: .waitingKeys, send: .encryptionRequired(block: .locked), key: .failed, marked: false)
        XCTAssertFalse(other.encryption.marked)
        XCTAssertEqual(other.encryption.key, .failed)
        XCTAssertEqual(other.encryption.body, .waitingKeys)
        XCTAssertEqual(other.send, .encryptionRequired(block: .locked))
        XCTAssertEqual(
            other.with(body: nil, send: first.send, key: first.encryption.key, marked: true), first)
    }
}
