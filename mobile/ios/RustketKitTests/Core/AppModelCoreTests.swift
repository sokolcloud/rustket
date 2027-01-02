import RustketCore
import XCTest

@testable import RustketKit

/// The app model as the app makes it, over the real library.
@MainActor
final class AppModelCoreTests: XCTestCase {
    private let cleaner: FileCleaner = { _, _, _ in throw FilePlaceError.unclean }

    func testCloseEndsTheRustketThatTheClosureMade() async throws {
        let dirs = try TempDirs()
        defer { dirs.remove() }
        weak var made: Rustket?
        let app = try AppModel(
            log: { _ in }, window: FakeWindow(), pictures: PictureLoader<Int> { _, _ in nil },
            messagePictures: PictureLoader<Int> { _, _ in nil },
            emojiPictures: PictureLoader<Int> { _, _ in nil }, cleaner: cleaner,
            makeCore: {
                let rustket = try Rustket.withMemorySecrets(dirs: dirs.host)
                made = rustket
                return rustket
            })
        XCTAssertEqual(app.settings.language, .system)
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .terms }
        XCTAssertNotNil(made)
        try await closeInTime(app)
        try await waitUntil("the core gone") { made == nil }
    }

    func testAFailureToMakeTheCoreIsThrown() async {
        XCTAssertThrowsError(
            try AppModel(
                log: { _ in }, window: FakeWindow(), pictures: PictureLoader<Int> { _, _ in nil },
                messagePictures: PictureLoader<Int> { _, _ in nil },
                emojiPictures: PictureLoader<Int> { _, _ in nil }, cleaner: cleaner,
                makeCore: { throw NoFfiError() })
        ) {
            XCTAssertTrue($0 is NoFfiError)
        }
    }
}
