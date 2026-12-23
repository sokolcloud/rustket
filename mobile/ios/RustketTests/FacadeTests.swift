import Foundation
import RustketCore
import XCTest
import os

final class FacadeTests: XCTestCase {
    /// Fresh absolute directories under the test's temporary directory.
    private func makeDirs() throws -> HostDirs {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("rustket-tests-\(UUID().uuidString)", isDirectory: true)
        let config = root.appendingPathComponent("config", isDirectory: true)
        let data = root.appendingPathComponent("data", isDirectory: true)
        let cache = root.appendingPathComponent("cache", isDirectory: true)
        for dir in [config, data, cache] {
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        }
        addTeardownBlock {
            try? FileManager.default.removeItem(at: root)
        }
        return HostDirs(configDir: config.path, dataDir: data.path, cacheDir: cache.path)
    }

    func testHelloAndFfiVersion() {
        let version = ffiVersion()
        XCTAssertNotNil(
            version.range(of: #"^[0-9]+\.[0-9]+\.[0-9]+"#, options: .regularExpression),
            "unexpected version \(version)")
        XCTAssertEqual(hello(name: "Ann"), "Hello, Ann, from Rustket \(version)")
    }

    func testPingReportsStatesInOrder() async throws {
        let rustket = try Rustket.withMemorySecrets(dirs: try makeDirs())
        let listener = RecordingListener()
        rustket.setConnectionListener(listener: listener)

        let result = try await rustket.ping(delayMs: 50)

        XCTAssertEqual(result, "pong")
        XCTAssertEqual(listener.states, [.connecting, .online])
        rustket.setConnectionListener(listener: nil)
    }

    func testMemorySecrets() async throws {
        let rustket = try Rustket.withMemorySecrets(dirs: try makeDirs())
        let status = try await rustket.secretsStatus()
        XCTAssertEqual(status.backend, .memory)
    }

    func testHostSecretsUsesTheHostStore() async throws {
        let store = InMemorySecretStore()
        let rustket = try Rustket.withHostSecrets(dirs: try makeDirs(), secrets: store)
        let status = try await rustket.secretsStatus()
        XCTAssertEqual(status.backend, .platform)
        XCTAssertTrue(store.isEmpty, "the store keeps \(store.count) entries")
    }

    func testFailingHostSecretsFallBackToMemory() async throws {
        let rustket = try Rustket.withHostSecrets(dirs: try makeDirs(), secrets: FailingSecretStore())
        let status = try await rustket.secretsStatus()
        XCTAssertEqual(status.backend, .memory)
    }

    func testAppleKeychain() async throws {
        let rustket = try Rustket.withAppleKeychain(dirs: try makeDirs(), accessGroup: nil)
        let status = try await rustket.secretsStatus()
        // An unsigned or ad-hoc signed test host may have no keychain access, so
        // the backend is only recorded.
        print("RUSTKET_TEST withAppleKeychain backend on this test host: \(status.backend)")
    }

    func testServerInfoRejectsUnparsableUrl() async throws {
        let rustket = try Rustket.withMemorySecrets(dirs: try makeDirs())
        do {
            let info = try await rustket.serverInfo(url: "http://[::1")
            XCTFail("expected FfiError.InvalidUrl, got \(info)")
        } catch let error as FfiError {
            guard case .InvalidUrl = error else {
                XCTFail("expected FfiError.InvalidUrl, got \(error)")
                return
            }
        }
    }
}

/// Records states in call order; called on Rust's threads.
private final class RecordingListener: ConnectionListener {
    private let recorded = OSAllocatedUnfairLock(initialState: [ConnectionState]())

    var states: [ConnectionState] {
        recorded.withLock { $0 }
    }

    func onConnectionState(state: ConnectionState) throws {
        recorded.withLock { $0.append(state) }
    }
}

private struct EntryKey: Hashable, Sendable {
    let service: String
    let account: String
}

private final class InMemorySecretStore: HostSecretStore {
    private let entries = OSAllocatedUnfairLock(initialState: [EntryKey: Data]())

    var count: Int {
        entries.withLock { $0.count }
    }

    var isEmpty: Bool {
        entries.withLock { $0.isEmpty }
    }

    func get(service: String, account: String) throws -> Data? {
        let key = EntryKey(service: service, account: account)
        return entries.withLock { $0[key] }
    }

    func set(service: String, account: String, value: Data) throws {
        let key = EntryKey(service: service, account: account)
        entries.withLock { $0[key] = value }
    }

    func delete(service: String, account: String) throws -> Bool {
        let key = EntryKey(service: service, account: account)
        return entries.withLock { $0.removeValue(forKey: key) != nil }
    }
}

private final class FailingSecretStore: HostSecretStore {
    func get(service: String, account: String) throws -> Data? {
        throw HostSecretStoreError.Unavailable(reason: "test store")
    }

    func set(service: String, account: String, value: Data) throws {
        throw HostSecretStoreError.Unavailable(reason: "test store")
    }

    func delete(service: String, account: String) throws -> Bool {
        throw HostSecretStoreError.Unavailable(reason: "test store")
    }
}
