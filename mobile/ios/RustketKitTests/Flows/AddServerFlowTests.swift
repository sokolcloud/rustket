import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class AddServerFlowTests: FlowTestCase {
    func testAServerIsAddedOnce() async throws {
        let mock = try await MockServer.start(scene: "fixtures")
        try await phone.start()
        try await phone.acceptTerms()
        let account = try await phone.add(mock.url)
        guard case .found(let info, adding: false) = try await phone.probe(mock.url) else {
            return XCTFail("not found again")
        }
        XCTAssertEqual(info.existingServerId, account.id)
        phone.expectedLog = ["add failed: serverExists"]
        phone.app.addServer.add()
        try await waitUntil("refused") {
            if case .edit(let sentence, adding: true) = phone.app.addServer.phase {
                sentence?.key == "add_server.duplicate"
            } else {
                false
            }
        }
        guard case .ServerExists(let id)? = phone.core.errors.last as? FfiError else {
            return XCTFail("\(phone.core.errors.map(ErrorName.of))")
        }
        XCTAssertEqual(id, account.id)
        XCTAssertEqual(phone.app.accounts.count, 1)
        XCTAssertTrue(phone.app.accounts[0] === account)
        XCTAssertEqual(phone.app.screen, .addServer(cancellable: true))
        XCTAssertTrue(phone.app.back())
        XCTAssertEqual(phone.app.screen, .login(id: account.id))
    }

    func testAnotherPageIsNotRocketChat() async throws {
        let page = try MockServer.controlURL()
        try await phone.start()
        try await phone.acceptTerms()
        phone.expectedLog = ["probe failed: notRocketChat"]
        guard case .edit(let sentence, adding: false) = try await phone.probe(page) else { return XCTFail("found") }
        XCTAssertEqual(sentence?.key, "errors.not_rocketchat")
        XCTAssertEqual(phone.core.errors.count, 1)
        guard case .NotRocketChat? = phone.core.errors.first as? FfiError else {
            return XCTFail("\(phone.core.errors.map(ErrorName.of))")
        }
    }

    // On the calls themselves.

    func testTheProbeReadsInfoAndLoginOptions() async throws {
        let mock = try await MockServer.start(scene: "fixtures")
        let core = FacadeCore(try Rustket.withMemorySecrets(dirs: phone.dirs.host))
        _ = try await core.start()
        let info = try await core.probeServer("  \(mock.url)/?x=1 ").info()
        XCTAssertEqual(info.url, mock.url)
        XCTAssertEqual(info.version, "8.9")
        XCTAssertEqual(info.siteName, "Mock Chat")
        XCTAssertTrue(info.login.form)
        XCTAssertFalse(info.login.ldap)
        XCTAssertNil(info.existingServerId)
        // settings_oauth.json: the services the server shows, in its order.
        XCTAssertEqual(
            info.login.services.map(\.name), ["cas", "gitlab", "google", "github", "keycloak", "saml"])
        XCTAssertEqual(info.login.services.map(\.kind), [.cas, .oAuth, .oAuth, .oAuth, .oAuth, .saml])
        XCTAssertEqual(info.login.services.last?.label, "Company SSO")
        let probes = try await mock.count("GET", "/api/info")
        XCTAssertEqual(probes, 1)
    }

    func testAddServerBeforeTheStartIsNotInitialized() async throws {
        let mock = try await MockServer.start(scene: "fixtures")
        let core = FacadeCore(try Rustket.withMemorySecrets(dirs: phone.dirs.host))
        let candidate = try await core.probeServer(mock.url)
        let error = await failure { try await core.addServer(candidate) }
        guard case .NotInitialized? = error as? FfiError else {
            return XCTFail(error.map(ErrorName.of) ?? "no error")
        }
    }
}
