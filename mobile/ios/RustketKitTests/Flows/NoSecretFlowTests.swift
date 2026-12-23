import RustketCore
import XCTest

@testable import RustketKit

/// A run through the sign-in whose log and printed models hold nothing of a password, a code or a token.
@MainActor
final class NoSecretFlowTests: FlowTestCase {
    /// Of this test alone, so that what is found is theirs.
    private let typed = ["Pw-7Hq2-wrong", "Pw-7Hq2-right", "918273", "123456", "rocketchat://"]
    private var secrets: Set<String> = []

    /// Never the secret itself in the failure, only its place in the list.
    private func check(_ step: String, line: UInt = #line) {
        secrets.formUnion(phone.store.secrets)
        let app = phone.app!
        var printed = phone.log.lines.joined(separator: "\n")
        let models: [Any] =
            [app, app.lifecycle, app.terms, app.addServer, app.leave, app.messages, app.browser, app.warning as Any]
            + app.accounts.flatMap { [$0, $0.login] as [Any] }
        for model in models {
            printed += "\(model)" + String(describing: model) + String(reflecting: model)
            dump(model, to: &printed)
        }
        for (number, secret) in (typed + secrets.sorted()).enumerated() where !secret.isEmpty {
            XCTAssertFalse(printed.contains(secret), "\(step): secret \(number)", line: line)
        }
    }

    func testNoSecretAnywhere() async throws {
        let mock = try await MockServer.start(scene: "two-factor-mail")
        try await phone.start()
        try await phone.acceptTerms()
        let account = try await phone.add(mock.url)
        let login = account.login
        try await mock.answer(.login, .cut)
        await login.signIn(user: "maya", password: typed[0])
        XCTAssertNotNil(login.error)
        check("a failed sign-in")
        try await mock.answer(.login, .hold)
        let held = Task { await login.signIn(user: "maya", password: self.typed[1]) }
        try await waitUntil("busy") { account.state.login?.busy == true }
        check("a sign-in under way")
        try await mock.answer(.login, .ok)
        try await FakeLife.returns("the prompt") { await held.value }
        XCTAssertNotNil(account.state.login?.twoFactor)
        check("the prompt")
        await login.submitCode(typed[2])
        XCTAssertNotNil(login.error)
        check("a refused code")
        await login.resendCode()
        check("a new mail")
        phone.app.handleLink("rocketchat://auth?token=\(typed[1])")
        try await quietWindow(0.1)
        check("a link")
        await login.submitCode(typed[3])
        XCTAssertEqual(account.state.phase, .signedIn)
        try await waitUntil("the token in the store") { phone.store.hasToken }
        check("signed in")
        XCTAssertFalse(secrets.isEmpty)
        try await phone.leave(.remove, account, reaches: .confirm)
        check("the question")
        phone.app.leave.confirmed()
        try await waitUntil("removed", timeout: 30) { phone.app.accounts.isEmpty }
        check("removed")
        phone.expectedLog = [
            "sign-in failed: network", "code not accepted: twoFactorInvalid",
        ]
    }

    /// The page's address, the link, the token in it and what the server says of its account.
    func testNoSecretOfABrowserSignInAnywhere() async throws {
        let mock = try await MockServer.start(scene: "services")
        try await phone.start()
        try await phone.acceptTerms()
        let account = try await phone.add(mock.url)
        let (login, window) = (account.login, phone.window!)
        let service = try XCTUnwrap(account.state.login?.options?.services.first { $0.name == "keycloak" })
        await login.begin(service)
        let link = try XCTUnwrap(URLComponents(string: mock.link)?.queryItems)
        let page = try XCTUnwrap(window.opened.first)
        secrets = [page, "/oauth/authorize", "credentialToken", mock.link]
        secrets.formUnion(link.filter { $0.name != "host" }.compactMap(\.value))
        XCTAssertEqual(secrets.count, 6)
        check("the window")
        let refusal = "rocketchat://auth?host=\(mock.url)/&type=oauth&error=Reason-4kX"
        secrets.insert("Reason-4kX")
        window.finish(.returned(refusal))
        try await waitUntil("the answer") { !login.returning }
        XCTAssertEqual(login.error?.key, "mobile.link.auth_error")
        check("an error of the page")
        await login.begin(nil)
        secrets.insert("loginClient")
        try await mock.answer(.me, .cut)
        window.end(.returned(mock.link))
        check("a link looked at")
        try await waitUntil("the answer", timeout: 30) { !login.returning }
        window.leave()
        check("a look-up that failed")
        try await mock.answer(.me, .ok)
        phone.app.handleLink(mock.link)
        try await waitUntil("the confirmation", timeout: 30) { account.state.login?.confirmation != nil }
        check("the confirmation")
        phone.app.handleLink("rocketchat://room?host=http://127.0.0.1:1&rid=Room-9Zq")
        secrets.formUnion(["Room-9Zq", "http://127.0.0.1:1"])
        try await waitUntil("the warning") { phone.app.warning != nil }
        check("another address of the server")
        phone.app.dismissWarning()
        await login.confirm(try XCTUnwrap(account.state.login?.confirmation?.id), accept: true)
        XCTAssertEqual(account.state.phase, .signedIn)
        try await waitUntil("the token in the store") { phone.store.hasToken }
        check("signed in")
        phone.expectedLog = ["link of the window failed: network"]
    }
}
