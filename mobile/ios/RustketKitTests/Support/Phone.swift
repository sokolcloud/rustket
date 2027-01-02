import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// What stays on a device between two runs of the app (the directories, the secret store), and the
/// app that runs on it. Every test ends with `remove()`.
@MainActor
final class Phone {
    let dirs: TempDirs
    let store = MemoryStore()
    private(set) var app: AppModel!
    /// Of the running app: its lifecycle calls and the errors its models got.
    private(set) var core: RecordingCore!
    /// Of the running app.
    private(set) var window: FakeWindow!
    /// The avatars of the running app; a picture is its bytes.
    private(set) var pictures: PictureLoader<Data>!
    /// And the pictures of its messages, as whole files.
    private(set) var messagePictures: PictureLoader<Data>!
    /// And the servers' own emoji, as their bytes.
    private(set) var emojiPictures: PictureLoader<Data>!
    /// Of every app that ran here.
    let sendingTime = FakeTime()
    /// Of the pauses between tries for a picture, and of nothing else.
    let pictureClock = ManualClock()
    /// What the models of every app that ran here logged; it holds no address and no secret.
    let log = FakeLog()
    /// The lines the test's own mistakes bring; compared at its end.
    var expectedLog: [String] = []
    /// Lines that may come at any time, also at the end of the test, and are not compared. The core says `storage` when
    /// it could not read its saved messages within two seconds, as on a busy machine; it is asked again then.
    var passingLog: Set<String> = ["messages of the core not looked up: storage"]
    /// The copies of files for other apps.
    var shared: URL { dirs.root.appendingPathComponent("shared", isDirectory: true) }
    /// The files that are to be sent.
    var outgoing: URL { dirs.root.appendingPathComponent("outgoing", isDirectory: true) }
    /// The files with what was typed, of the running app.
    private(set) var texts: HeldFiles
    /// Before the next app that starts touches them.
    var preparesTexts: (HeldFiles) -> Void = { _ in }
    /// The system's notifications for the next app that starts; without them its build can receive none.
    var push: FakePush?
    private weak var rustket: Rustket?

    init() throws {
        dirs = try TempDirs()
        texts = HeldFiles(dirs.texts)
    }

    /// Starts the app and brings it to the front.
    func start() async throws {
        let rustket = try Rustket.withHostSecrets(dirs: dirs.host, secrets: store)
        self.rustket = rustket
        let core = RecordingCore(FacadeCore(rustket))
        self.core = core
        window = FakeWindow()
        pictures = PictureLoader(clock: pictureClock.model) { asset, _ in asset.bytes }
        messagePictures = PictureLoader(
            clock: pictureClock.model,
            .messages(size: \.count) { asset, _ in PictureFile(asset.bytes) == nil ? nil : asset.bytes })
        emojiPictures = PictureLoader(clock: pictureClock.model, .emoji(size: \.count) { asset, _ in asset.bytes })
        texts = HeldFiles(dirs.texts)
        preparesTexts(texts)
        app = AppModel(
            core: core, window: window, pictures: pictures, messagePictures: messagePictures,
            emojiPictures: emojiPictures, sendingTime: sendingTime, texts: texts,
            disk: SharedFolder(shared), outgoing: OutgoingFolder(outgoing), push: push,
            pushName: PushEnvironment.name(bundle: "io.github.sokolcloud.rustket", word: "development"),
            log: { [log] in log.write($0) })
        app.launch()
        app.scene(.active)
        try await waitUntil("started, it is \(startWord), log \(log.lines)") { app.lifecycle.state == .started }
    }

    /// The setting "mark rooms as read when they are opened", for which the app has no switch.
    func marksOnOpen(_ on: Bool) { rustket?.setMarkReadOnOpen(on: on) }

    /// Ends the app of a signed-in account so that a second core may take the directories: two on
    /// them at once would write over each other.
    func stop() async throws {
        let app = app!
        try await waitUntil("the token in the store") { store.hasToken }
        // Writes the config and the saved data to disk.
        try await FakeLife.returns("the background") { await app.lifecycle.background() }
        try await closeInTime(app)
        self.app = nil
        core = nil
        window = nil
        pictures = nil
        messagePictures = nil
        emojiPictures = nil
        try await waitUntil("the core gone") { rustket == nil }
        try await waitUntil("the user in the config") { dirs.configText().contains("user_id") }
        // The thread that writes it outlives the core: the next one would read what is there by then.
        try await waitUntil("the saved data written", timeout: 30) { !dirs.isSaving }
    }

    /// The core has saved these rooms and messages. To be asked before the background, where the core waits for its
    /// own writing only for a time and an app that ends then may leave nothing.
    func needSaved(rooms: Set<String>, messages: [String] = []) async throws {
        XCTAssertFalse(rooms.isEmpty)
        // A room's row is its kind, its id and its JSON.
        let texts = (rooms.map { "room\($0){" } + messages).map { Data($0.utf8) }
        try await waitUntil("the rooms and messages saved", timeout: 30) {
            let saved = dirs.savedBytes()
            return texts.allSatisfy { text in saved.contains { $0.range(of: text) != nil } }
        }
    }

    /// Signs out whoever is still signed in, also after a test that failed: no token stays valid on a
    /// server that others use.
    func remove() async throws {
        store.releaseReads()
        defer {
            app = nil
            core = nil
            window = nil
            pictures = nil
            messagePictures = nil
            emojiPictures = nil
            dirs.remove()
        }
        guard let app else { return }
        do {
            for account in app.accounts where [.signedIn, .suspended].contains(account.state.phase) {
                closeMessages()
                try await FakeLife.returns("the sign-out", timeout: 30) { await account.signOut() }
                XCTAssertNil(app.messages.current?.text.key, "a token may still be valid")
            }
        } catch {
            try? await closeInTime(app)
            throw error
        }
        try await closeInTime(app)
    }

    /// The driver's state without the sentence of a failure.
    private var startWord: String {
        switch app.lifecycle.state {
        case .starting: "starting"
        case .started: "started"
        case .failed: "failed"
        }
    }

    // The steps of a person, each checked.

    func acceptTerms() async throws {
        XCTAssertEqual(app.screen, .terms)
        app.terms.accept()
        try await waitUntil("the terms accepted") { app.screen == .addServer(cancellable: false) }
    }

    func probe(_ url: String) async throws -> AddServerPhase {
        app.openAddServer()
        app.addServer.setAddress(url)
        app.addServer.probe()
        try await waitUntil("the probe's answer") { app.addServer.phase != .probing }
        return app.addServer.phase
    }

    /// Adds the server and waits for its login options.
    func add(_ url: String) async throws -> AccountModel {
        let before = app.accounts.count
        guard case .found(let info, adding: false) = try await probe(url) else { throw notFound() }
        XCTAssertNil(info.existingServerId)
        app.addServer.add()
        try await waitUntil("the server added") { app.accounts.count == before + 1 }
        let account = try XCTUnwrap(app.selectedAccount)
        XCTAssertEqual(account.info.url, info.url)
        XCTAssertEqual(app.screen, .login(id: account.id))
        try await waitUntil("the login options") { account.state.login?.options != nil }
        return account
    }

    func signIn(_ account: AccountModel, user: String = "alice", password: String = "alicepass") async throws {
        await account.login.signIn(user: user, password: password)
        XCTAssertNil(account.login.error?.key)
        XCTAssertEqual(account.state.phase, .signedIn)
        XCTAssertEqual(app.screen, .home(id: account.id))
    }

    /// Waits for the loaded list, which holds at least `rooms`; the names of all its rooms.
    @discardableResult
    func loaded(_ account: AccountModel, holds rooms: Set<String>) async throws -> [String] {
        try await waitUntil("the list loaded", timeout: 30) { account.rooms.latest.loaded }
        let names = account.rooms.latest.sections.flatMap { $0.rooms.map(\.name) }
        XCTAssertTrue(rooms.isSubset(of: names), "missing: \(rooms.subtracting(names))")
        return names
    }

    func signOut(_ account: AccountModel) async throws {
        await account.signOut()
        XCTAssertNil(app.messages.current?.text.key)
        XCTAssertEqual(account.state.phase, .signedOut(reason: nil))
        XCTAssertEqual(app.screen, .login(id: account.id))
    }

    /// Asks to leave the shown workspace and waits for what comes first.
    func leave(_ leave: Leave, _ account: AccountModel, reaches step: LeaveAsk.Step) async throws {
        app.leave.ask(leave, serverId: account.id)
        try await waitUntil("\(step)") { app.leave.ask.map { $0.step != .asking } ?? true }
        XCTAssertEqual(app.leave.ask?.step, step)
    }

    func closeMessages() {
        while let message = app.messages.current {
            app.messages.close(message.id)
        }
    }

    /// Terms, server, sign-in, loaded list.
    @discardableResult
    func setUp(_ url: String, user: String = "alice", password: String = "alicepass", rooms: Set<String>) async throws
        -> (account: AccountModel, names: [String])
    {
        try await start()
        try await acceptTerms()
        let account = try await add(url)
        try await signIn(account, user: user, password: password)
        return (account, try await loaded(account, holds: rooms))
    }

    /// Why the probe found nothing, without the address.
    private func notFound() -> NotFound {
        let phase =
            switch app.addServer.phase {
            case .edit: "edit"
            case .probing: "probing"
            case .found(_, let adding): "found, adding: \(adding)"
            }
        return NotFound(description: "not found: \(phase), errors: \(core.errors.map(ErrorName.of))")
    }

    private struct NotFound: Error, CustomStringConvertible { let description: String }
}

/// A flow of its own phone, gone after the test.
@MainActor
class FlowTestCase: XCTestCase {
    /// The rooms of the scene `demo`.
    static let demo: Set<String> = [
        "engineering", "design", "releases", "random", "platform-team", "Priya Raman", "Leo Fischer",
    ]

    private(set) var phone: Phone!

    override func setUp() async throws {
        phone = try Phone()
    }

    override func tearDown() async throws {
        guard let phone else { return }
        self.phone = nil
        defer {
            let lines = phone.log.lines.filter { !phone.passingLog.contains($0) }
            XCTAssertEqual(lines, phone.expectedLog, "the log")
        }
        try await phone.remove()
    }
}
