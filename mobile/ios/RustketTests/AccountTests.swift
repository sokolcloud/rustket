import Foundation
import RustketCore
import XCTest
import os

/// The M2 facade through the Swift bindings: a workspace without servers, then an account of
/// a REST stub on 127.0.0.1 (`StubServer`). Written against a generated copy of the bindings;
/// compiled and run only on a Mac (CI job "iOS (simulator)").
final class AccountTests: XCTestCase {
    private func startedRustket() async throws -> Rustket {
        let rustket = try Rustket.withMemorySecrets(dirs: try makeTestDirs(self))
        let accounts = try await rustket.start()
        XCTAssertEqual(accounts, [])
        return rustket
    }

    // MARK: Without a server

    func testWorkspaceWithoutServers() async throws {
        let rustket = try await startedRustket()
        XCTAssertEqual(rustket.accounts(), [])
        do {
            let account = try rustket.account(serverId: "no-such-server")
            XCTFail("expected FfiError.UnknownServer, got \(account.serverId())")
        } catch let error as FfiError {
            XCTAssertEqual(error, .UnknownServer)
        }
        do {
            try await rustket.removeServer(serverId: "no-such-server")
            XCTFail("expected FfiError.UnknownServer")
        } catch let error as FfiError {
            XCTAssertEqual(error, .UnknownServer)
        }
        try await rustket.suspend()
        rustket.resume()
        rustket.networkChanged(online: false)
        rustket.networkChanged(online: true)
        XCTAssertEqual(rustket.accounts(), [])
    }

    func testProbeOfAClosedPortIsANetworkError() async throws {
        try skipIfProxied()
        // A port that was just in use: nothing listens there now.
        let closed = try StubServer()
        let url = closed.url
        closed.stop()
        let rustket = try await startedRustket()
        do {
            _ = try await rustket.probeServer(url: url)
            XCTFail("expected FfiError.Network")
        } catch let error as FfiError {
            guard case .Network = error else {
                XCTFail("expected FfiError.Network, got \(error)")
                return
            }
        }
    }

    func testProbeOfAnUnparsableAddressIsInvalidUrl() async throws {
        let rustket = try await startedRustket()
        do {
            _ = try await rustket.probeServer(url: "http://[::1")
            XCTFail("expected FfiError.InvalidUrl")
        } catch let error as FfiError {
            guard case .InvalidUrl = error else {
                XCTFail("expected FfiError.InvalidUrl, got \(error)")
                return
            }
        }
    }

    func testLinksWithoutServers() async throws {
        let rustket = try await startedRustket()
        let notALink = try await rustket.handleUrl(url: "not a link")
        XCTAssertEqual(notALink, .ignored)
        let unknown = try await rustket.handleUrl(
            url: "rocketchat://room?host=https://chat.example.com&rid=R1&path=channel/general")
        XCTAssertEqual(unknown, .offerAddServer(url: "https://chat.example.com"))
    }

    // MARK: With a stub server

    func testAccountOfAStubServer() async throws {
        try skipIfProxied()
        let stub = try StubServer()
        defer { stub.stop() }
        let rustket = try await startedRustket()

        let candidate = try await rustket.probeServer(url: stub.url)
        let info = candidate.info()
        XCTAssertEqual(info.url, stub.url)
        XCTAssertEqual(info.version, "8.9.1")
        XCTAssertEqual(info.siteName, StubServer.siteName)
        XCTAssertTrue(info.login.form)
        XCTAssertFalse(info.login.ldap)
        XCTAssertEqual(info.login.services, [])
        XCTAssertNil(info.existingServerId)

        let account = try rustket.addServer(candidate: candidate)
        let serverId = account.serverId()
        XCTAssertEqual(rustket.accounts().map(\.serverId), [serverId])

        // Callbacks come on the facade's thread, not on the test's.
        let observer = RecordingObserver()
        account.setObserver(observer: observer)
        try await waitUntil("the first state") { !observer.states.isEmpty }
        XCTAssertNotEqual(observer.threadNames.first, currentThreadName())
        XCTAssertEqual(observer.threadNames.first, "rustket-cb")
        guard case .some(.signedOut) = observer.states.last?.phase else {
            XCTFail("expected a signed-out state, got \(String(describing: observer.states.last?.phase))")
            return
        }

        // A wrong password: the stub refuses every login.
        do {
            _ = try await account.loginPassword(user: "alice", password: "wrong")
            XCTFail("expected FfiError.Unauthorized")
        } catch let error as FfiError {
            XCTAssertEqual(error, .Unauthorized(rejection: .invalidCredentials))
        }
        XCTAssertEqual(account.state().login?.busy, false)
        XCTAssertTrue(stub.requests.contains("POST /api/v1/login"))

        // An observer that throws: no crash, and later states still reach it.
        let failing = RecordingObserver(failing: true)
        account.setObserver(observer: failing)
        try await waitUntil("the failing observer's first state") { !failing.states.isEmpty }
        let before = failing.states.count
        do {
            _ = try await account.loginPassword(user: "alice", password: "wrong again")
            XCTFail("expected FfiError.Unauthorized")
        } catch is FfiError {
            // expected
        }
        let last = account.state().revision
        try await waitUntil("states after the failed login") {
            failing.states.count > before && failing.states.contains { $0.revision >= last }
        }
        account.setObserver(observer: nil)

        try await rustket.removeServer(serverId: serverId)
        XCTAssertEqual(rustket.accounts(), [])
        do {
            _ = try rustket.account(serverId: serverId)
            XCTFail("expected FfiError.UnknownServer")
        } catch let error as FfiError {
            XCTAssertEqual(error, .UnknownServer)
        }
    }
}

/// Records the states it gets and the name of the thread of each call; with `failing`, every
/// `onState` throws after recording. Called on the facade's thread `rustket-cb`.
private final class RecordingObserver: AccountObserver {
    struct Failure: Error {}

    private let failing: Bool
    private let recorded = OSAllocatedUnfairLock(initialState: [AccountSnapshot]())
    private let threads = OSAllocatedUnfairLock(initialState: [String]())

    init(failing: Bool = false) {
        self.failing = failing
    }

    var states: [AccountSnapshot] {
        recorded.withLock { $0 }
    }

    var threadNames: [String] {
        threads.withLock { $0 }
    }

    func onState(state: AccountSnapshot) throws {
        let name = currentThreadName()
        threads.withLock { $0.append(name) }
        recorded.withLock { $0.append(state) }
        if failing {
            throw Failure()
        }
    }

    func onRoomList(list: RoomListSnapshot) throws {}

    func onNotice(notice: AccountNotice) throws {}
}
