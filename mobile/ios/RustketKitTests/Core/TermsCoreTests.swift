import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The gate of the terms over the real library: pending is read before the first resume, the core
/// stays suspended until the acceptance, what comes from outside is dropped meanwhile, a save that
/// failed says so. The raised version with a signed-in account is a flow (`TermsFlowTests`).
@MainActor
final class TermsCoreTests: XCTestCase {
    private var dirs: TempDirs!
    private var core: RecordingCore!
    private var app: AppModel!

    override func setUp() async throws {
        dirs = try TempDirs()
        core = RecordingCore(FacadeCore(try Rustket.withMemorySecrets(dirs: dirs.host)))
        app = AppModel(core: core, log: { _ in })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.lifecycle.state == .started }
    }

    override func tearDown() async throws {
        defer {
            app = nil
            core = nil
            dirs?.remove()
        }
        if let app { try await closeInTime(app) }
    }

    /// The moves so far are handled once a move to the background is.
    private func settled() async throws {
        let app = app!
        try await FakeLife.returns("background") { await app.scene(.background)?.value }
    }

    func testAFreshInstallShowsTheTermsAndResumesOnlyAfterTheAcceptance() async throws {
        XCTAssertTrue(app.terms.state.pending)
        XCTAssertEqual(app.screen, .terms)
        try await settled()
        XCTAssertEqual(core.count("suspend"), 1)
        XCTAssertEqual(core.count("resume"), 0)
        // Back in front: still held.
        app.scene(.active)
        app.terms.accept()
        try await waitUntil("accepted") { app.terms.state == TermsState(pending: false) }
        try await waitUntil("resumed") { core.count("resume") == 1 }
        XCTAssertFalse(core.termsPending())
        let config = dirs.configText()
        XCTAssertNotNil(config.range(of: #"(?m)^accepted_terms = [1-9]"#, options: .regularExpression), config)
        XCTAssertEqual(app.screen, .addServer(cancellable: false))
        // A second "I agree" (a double tap) changes nothing.
        app.terms.accept()
        try await settled()
        XCTAssertEqual(core.count("resume"), 1)
    }

    func testALinkWhilePendingIsDropped() async throws {
        XCTAssertFalse(app.fromOutside("link"))
        app.terms.accept()
        try await waitUntil("accepted") { !app.terms.state.pending }
        XCTAssertTrue(app.fromOutside("link"))
    }

    func testAFailedSaveSaysSoAndTheTermsStay() async throws {
        core.refuseTerms(with: FfiError.Storage(failure: .other))
        app.terms.accept()
        try await waitUntil("failed") { app.terms.state.failed }
        XCTAssertEqual(app.terms.state, TermsState(pending: true, failed: true))
        XCTAssertEqual(app.screen, .terms)
        try await settled()
        XCTAssertEqual(core.count("resume"), 0)
        core.refuseTerms(with: nil)
        app.scene(.active)
        app.terms.accept()
        XCTAssertEqual(app.terms.state, TermsState(pending: true, saving: true))
        try await waitUntil("accepted") { app.terms.state == TermsState(pending: false) }
        try await waitUntil("resumed") { core.count("resume") == 1 }
    }
}
