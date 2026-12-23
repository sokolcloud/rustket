import RustketCore
import XCTest

@testable import RustketKit

/// The adapter over the real library, without a server.
final class FacadeCoreTests: XCTestCase {
    private var dirs: TempDirs!

    override func setUpWithError() throws {
        dirs = try TempDirs()
    }

    override func tearDown() {
        dirs.remove()
    }

    func testAFreshCoreStartsWithoutAccounts() async throws {
        let core = FacadeCore(try Rustket.withMemorySecrets(dirs: dirs.host))
        XCTAssertTrue(core.termsPending())
        XCTAssertEqual(core.appSettings().language, .system)
        core.beginSuspended()
        let accounts = try await core.start()
        XCTAssertEqual(accounts, [])
        XCTAssertThrowsError(try core.account("nobody")) { error in
            guard case .UnknownServer? = error as? FfiError else { return XCTFail("\(type(of: error))") }
        }
    }
}
