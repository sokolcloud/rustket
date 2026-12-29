import RustketCore
import XCTest

@testable import RustketKit

/// What was typed in a form before a sign-in, when a link or another workspace takes the screen and the person comes
/// back.
@MainActor
final class HalfWrittenFormTests: XCTestCase {
    private let log = FakeLog()
    private let (a, b) = (FakeAccount("a"), FakeAccount("b"))
    private var core: FakeCore!
    private var app: AppModel!

    private static let address = "https://chat.example.com/team"

    /// Two workspaces, nobody signed in.
    override func setUp() async throws {
        core = FakeCore([a, b])
        let log = log
        app = AppModel(core: core, log: { log.write($0) })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .login(id: "a") }
    }

    override func tearDown() async throws {
        try await closeInTime(app)
        app = nil
        XCTAssertFalse(log.lines.contains { $0.contains("alice") || $0.contains("example") }, "in the log")
    }

    private var login: LoginModel { app.accounts[0].login }

    private func link(_ outcome: LinkOutcome) async throws {
        let before = core.links.count
        core.onLink { _ in outcome }
        app.handleLink("rocketchat://x")
        try await waitUntil("the answer") { core.links.count == before + 1 && app.browser.linksUnderWay == 0 }
    }

    private func room(of id: String) -> LinkOutcome {
        .openRoom(serverId: id, rid: "general", path: nil, messageId: nil)
    }

    private func write(_ address: String = HalfWrittenFormTests.address) {
        app.openAddServer()
        app.addServer.setAddress(address)
    }

    private func found() async throws {
        app.addServer.probe()
        try await waitUntil("found") { if case .found = app.addServer.phase { true } else { false } }
    }

    private static let empty = AddServerPhase.edit(error: nil, adding: false)

    // The address

    func testTheAddressIsThereAfterWhateverTookTheScreen() async throws {
        let takers: [(String, @MainActor () async throws -> Void)] = [
            ("a link to a room", { try await self.link(self.room(of: "b")) }),
            (
                "another workspace's sign-in",
                {
                    try self.b.notify(.loginProgress(outcome: .signedIn))
                    try await waitUntil("shown") { self.app.selectedAccount?.id == "b" }
                }
            ),
        ]
        for (what, take) in takers {
            write()
            try await take()
            XCTAssertEqual(app.screen, .login(id: "b"), what)
            app.openAddServer()
            XCTAssertTrue(app.addServer.address == Self.address, what)
            XCTAssertEqual(app.addServer.phase, Self.empty, what)
            app.select("a")
        }
    }

    /// The server that was found is asked again.
    func testTheAddressOfAFoundServerIsBackInItsField() async throws {
        write()
        try await found()
        try await link(room(of: "b"))
        app.openAddServer()
        XCTAssertEqual(app.addServer.phase, Self.empty)
        XCTAssertTrue(app.addServer.address == Self.address)
        XCTAssertEqual(core.servers.added, [])
    }

    func testTheAddressGoesByThePersonsOwnButton() async throws {
        for (what, close) in [("Cancel", { $0.back() }), ("the workspace there", { $0.select("b") })]
            as [(String, @MainActor (AppModel) -> Void)]
        {
            write()
            close(app)
            app.openAddServer()
            XCTAssertEqual(app.addServer.address, "", what)
            app.back()
        }
    }

    /// Refused after a link took the screen: the address is there. After "Cancel" it is not.
    func testAnAddThatIsRefusedLater() async throws {
        for isCancelled in [false, true] {
            let gate = Gate()
            core.servers.onAdd { _ in
                await gate.pass()
                throw FfiError.Timeout
            }
            write()
            try await found()
            app.addServer.add()
            if isCancelled { app.back() } else { try await link(room(of: "b")) }
            gate.open()
            try await waitUntil("refused") { if case .edit = app.addServer.phase { true } else { false } }
            app.openAddServer()
            XCTAssertEqual(app.addServer.phase, Self.empty)
            XCTAssertTrue(app.addServer.address == (isCancelled ? "" : Self.address), "cancelled: \(isCancelled)")
            app.back()
        }
    }

    /// The one before was given up; this one was not.
    func testALinksAddressAfterAnAddThatWasGivenUp() async throws {
        let gate = Gate()
        core.servers.onAdd { _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        write()
        try await found()
        app.addServer.add()
        app.back()
        gate.open()
        try await waitUntil("refused") { if case .edit = app.addServer.phase { true } else { false } }
        let other = "https://x.example.com"
        try await link(.offerAddServer(url: other))
        try await link(room(of: "b"))
        app.openAddServer()
        XCTAssertTrue(app.addServer.address == other)
    }

    /// Cancelled and opened again while it is added, and only then taken away.
    func testAnAddThatIsLookedAtAgain() async throws {
        let gate = Gate()
        core.servers.onAdd { _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        write()
        try await found()
        app.addServer.add()
        app.back()
        app.openAddServer()
        try await link(room(of: "b"))
        gate.open()
        try await waitUntil("refused") { if case .edit = app.addServer.phase { true } else { false } }
        app.openAddServer()
        XCTAssertTrue(app.addServer.address == Self.address)
    }

    func testTheAddressGoesWhenItsWorkspaceWasAdded() async throws {
        let gate = Gate()
        let new = FakeAccount("new")
        core.servers.onAdd { _ in
            await gate.pass()
            return new
        }
        write()
        try await found()
        app.addServer.add()
        try await link(room(of: "b"))
        gate.open()
        try await waitUntil("added") { app.accounts.count == 3 }
        app.openAddServer()
        XCTAssertEqual(app.addServer.address, "")
    }

    /// "Add a workspace" then shows by itself.
    func testTheAddressIsThereWhenTheLastWorkspaceGoes() async throws {
        write()
        try await link(room(of: "b"))
        for id in ["b", "a"] {
            app.leave.ask(.remove, serverId: id)
            try await waitUntil("the question") { app.leave.ask?.step == .confirm }
            app.leave.confirmed()
            try await waitUntil("removed") { app.account(id) == nil }
        }
        XCTAssertEqual(app.screen, .addServer(cancellable: false))
        XCTAssertTrue(app.addServer.address == Self.address)
    }

    /// It also says where it came from for as long as it stands there.
    func testTheAddressOfALinkWins() async throws {
        write()
        let other = "https://x.example.com"
        try await link(.offerAddServer(url: other))
        XCTAssertTrue(app.addServer.address == other)
        try await link(room(of: "b"))
        write()
        try await link(room(of: "b"))
        try await link(.offerAddServer(url: other))
        XCTAssertTrue(app.addServer.address == other)
        try await link(room(of: "b"))
        app.openAddServer()
        XCTAssertTrue(app.addServer.address == other)
        XCTAssertEqual(app.addServer.linkNotice, L10n.mobile_add_server_link_notice(server: other))
        app.back()
        app.openAddServer()
        XCTAssertNil(app.addServer.linkNotice)
        XCTAssertEqual(app.addServer.address, "")
    }

    /// An address can hold a password or a token, also one that is half typed.
    func testAnAddressWithASecretIsNotKept() async throws {
        let secret = [
            "https://leo:hunter2@chat.example.com", "leo@chat.example.com", "https://leo:hunter2", "leo:hunter2",
            "https://chat.example.com/?token=hunter2", "https://chat.example.com/#hunter2",
        ]
        let plain = [
            "chat.example.com", "localhost:3000", "http://[::1]:3000/", " https://chat.example.com:8443/team\n",
            "https:", "https://chat.example.com:",
        ]
        for (number, address) in (secret + plain).enumerated() {
            write(address)
            try await link(room(of: "b"))
            app.openAddServer()
            let isKept = app.addServer.address == address
            XCTAssertTrue(isKept || app.addServer.address.isEmpty)
            XCTAssertEqual(isKept, number >= secret.count, "address \(number)")
        }
    }

    // The user name

    private func publish(_ phase: AccountPhase) async throws {
        a.move(to: phase)
        try a.publish()
        try await waitUntil("the state") { app.accounts[0].state.phase == phase }
    }

    func testTheUserNameIsThereAfterWhateverTookTheScreen() async throws {
        login.setUser(" alice")
        let takers: [(String, @MainActor () async throws -> Void)] = [
            ("a link to a room", { try await self.link(self.room(of: "b")) }),
            ("an unknown server", { try await self.link(.offerAddServer(url: "https://x.example.com")) }),
            (
                "another workspace's sign-in",
                {
                    try self.b.notify(.loginProgress(outcome: .signedIn))
                    try await waitUntil("shown") { self.app.selectedAccount?.id == "b" }
                }
            ),
            ("the person", { self.app.select("b") }),
        ]
        for (what, take) in takers {
            try await take()
            XCTAssertNotEqual(app.screen, .login(id: "a"), what)
            app.select("a")
            XCTAssertTrue(login.user == " alice", what)
            XCTAssertEqual(app.accounts[1].login.user, "", "another workspace has it")
        }
    }

    func testARefusalAndACancelledCodeKeepTheUserName() async throws {
        login.setUser("alice")
        a.onLogin { _, _ in throw FfiError.Unauthorized(rejection: .invalidCredentials) }
        await login.signIn(user: "alice", password: "secret-pw")
        XCTAssertTrue(login.user == "alice")
        login.cancel()
        XCTAssertTrue(login.user == "alice")
        XCTAssertEqual(log.lines, ["sign-in failed: unauthorized"])
    }

    func testTheUserNameGoesWithTheSignInTheSignOutAndTheWorkspace() async throws {
        login.setUser("alice")
        try await publish(.signedIn)
        XCTAssertEqual(login.user, "")
        // The field may still write while it goes.
        login.setUser("alice")
        XCTAssertEqual(login.user, "")
        try await publish(.signedOut(reason: .forceLogout))
        XCTAssertEqual(login.user, "")
        login.setUser("alice")
        await app.accounts[0].signOut()
        XCTAssertEqual(login.user, "")
        login.setUser("alice")
        let gone = login
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
        try await waitUntil("removed") { app.accounts.count == 1 }
        XCTAssertEqual(gone.user, "")
        gone.setUser("alice")
        XCTAssertEqual(gone.user, "")
    }

    /// The way that was chosen is in the state of the account: its code, or its sign-in in the browser.
    func testTheChosenWayIsThereOnReturn() async throws {
        for state in [Records.login(browser: .polling), Records.login(prompt: Records.prompt())] {
            a.show(state)
            try a.publish()
            try await waitUntil("the panel") { app.accounts[0].state.login == state }
            let panel = LoginRules.panel(state, login)
            XCTAssertNotEqual(panel, .form)
            try await link(.offerAddServer(url: "https://x.example.com"))
            app.select("a")
            XCTAssertEqual(LoginRules.panel(try XCTUnwrap(app.accounts[0].state.login), login), panel)
            XCTAssertFalse(a.calls.contains("cancel"))
        }
    }

    func testNothingOfAFormIsPrinted() async throws {
        write()
        login.setUser("alice")
        try await link(room(of: "b"))
        for value in [app!, app.addServer, app.accounts[0], login] as [Any] {
            var text = "\(value)" + String(reflecting: value)
            dump(value, to: &text)
            XCTAssertFalse(text.contains("alice") || text.contains("chat.example"), "\(type(of: value))")
        }
    }
}
