import RustketCore
import XCTest

@testable import RustketKit

/// Servers on the real library, without one that answers.
final class ServersTests: XCTestCase {
    func testAClosedPortIsNetwork() async throws {
        let dirs = try TempDirs()
        defer { dirs.remove() }
        let core = FacadeCore(try Rustket.withMemorySecrets(dirs: dirs.host))
        _ = try await core.start()
        let error = await failure { try await core.probeServer("http://127.0.0.1:\(try closedPort())") }
        guard case .Network? = error as? FfiError else {
            return XCTFail(error.map { "\(type(of: $0))" } ?? "no error")
        }
    }
}
