#if targetEnvironment(simulator)
    import Foundation
    import RustketCore
    import Security
    import XCTest

    /// `Rustket.cleanFirstStart()` on the system's keychain. Never on a phone: the keychain there is
    /// the one of the installed app.
    final class CleanFirstStartTests: XCTestCase {
        private let user = "MAYA-TEST"

        func testOnlyTheCallAtAFirstStartDeletesWhatIsLeft() async throws {
            try skipIfProxied()
            let foreign = "io.github.sokolcloud.rustket.tests.\(UUID().uuidString)"
            try write(service: foreign, account: "rustket:old:user")
            addTeardownBlock { Self.delete(service: foreign) }

            // An installation with an account, and an unsaved encryption password beside it.
            var routes = StubServer.defaultRoutes
            routes["/api/v1/login"] = StubServer.Reply(
                status: 200,
                body: #"{"status":"success","data":{"userId":"\#(user)","authToken":"T-1","#
                    + #""me":{"_id":"\#(user)","username":"maya","name":"Maya Chen","success":true}}}"#)
            let stub = try StubServer(routes: routes)
            defer { stub.stop() }
            let old = try makeTestDirs(self)
            let server = try await signIn(old, stub.url)
            let left = ["rustket:\(server):\(user)", "rustket-e2e:\(server):\(user):pending_passphrase"]
            try write(service: "rustket", account: left[1])
            XCTAssertTrue(try accounts("rustket").isSuperset(of: left))

            // Without the call nothing goes: a core with folders of its own, as those of the walks.
            try await start(try makeTestDirs(self), clean: false)
            XCTAssertTrue(try accounts("rustket").isSuperset(of: left))

            // Nor with it where there is a config.
            try await start(old, clean: true)
            XCTAssertTrue(try accounts("rustket").isSuperset(of: left))

            try await start(try makeTestDirs(self), clean: true)
            XCTAssertEqual(try accounts("rustket"), [])
            XCTAssertEqual(try accounts(foreign), ["rustket:old:user"])

            try await start(old, clean: false) { rustket in
                let account = try rustket.account(serverId: server)
                try await waitUntil("the account without its token") {
                    account.state().phase == .signedOut(reason: nil)
                }
            }
        }

        /// Signs in and ends the core; the server's id.
        private func signIn(_ dirs: HostDirs, _ url: String) async throws -> String {
            var id = ""
            try await start(dirs, clean: false) { rustket in
                let account = try rustket.addServer(candidate: try await rustket.probeServer(url: url))
                id = account.serverId()
                _ = try await account.loginPassword(user: "maya", password: "any")
                XCTAssertEqual(account.state().phase, .signedIn)
            }
            return id
        }

        /// One core at a time over the keychain: it is gone when this returns.
        private func start(
            _ dirs: HostDirs, clean: Bool, _ body: (Rustket) async throws -> Void = { _ in }
        ) async throws {
            weak var gone: Rustket?
            do {
                let rustket = try Rustket.withAppleKeychain(dirs: dirs, accessGroup: nil)
                gone = rustket
                if clean { rustket.cleanFirstStart() }
                _ = try await rustket.start()
                let status = try await rustket.secretsStatus()
                XCTAssertEqual(status.backend, .platform)
                try await body(rustket)
                // Writes the config to disk.
                try await rustket.suspend()
            }
            try await waitUntil("the core gone") { gone == nil }
        }

        // MARK: The keychain, without the core

        private struct KeychainError: Error { let status: OSStatus }

        private func write(service: String, account: String) throws {
            let status = SecItemAdd(
                [
                    kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecAttrAccount: account,
                    kSecValueData: Data("x".utf8),
                ] as CFDictionary, nil)
            guard status == errSecSuccess else { throw KeychainError(status: status) }
        }

        private func accounts(_ service: String) throws -> Set<String> {
            var found: CFTypeRef?
            let status = SecItemCopyMatching(
                [
                    kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecMatchLimit: kSecMatchLimitAll,
                    kSecReturnAttributes: true,
                ] as CFDictionary, &found)
            if status == errSecItemNotFound { return [] }
            guard status == errSecSuccess, let items = found as? [[CFString: Any]] else {
                throw KeychainError(status: status)
            }
            return Set(items.compactMap { $0[kSecAttrAccount] as? String })
        }

        private static func delete(service: String) {
            SecItemDelete([kSecClass: kSecClassGenericPassword, kSecAttrService: service] as CFDictionary)
        }
    }
#endif
