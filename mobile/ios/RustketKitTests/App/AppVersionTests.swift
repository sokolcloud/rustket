import XCTest

@testable import RustketKit

final class AppVersionTests: XCTestCase {
    func testTheAppsVersionAndBuild() {
        XCTAssertEqual(
            AppVersion.line(["CFBundleShortVersionString": "0.7.0", "CFBundleVersion": "12"]), "Rustket 0.7.0 (12)")
        XCTAssertEqual(AppVersion.line(["CFBundleVersion": "12"]), "Rustket (12)")
        XCTAssertEqual(
            AppVersion.line(["CFBundleShortVersionString": "0.7.0", "CFBundleVersion": ""]), "Rustket 0.7.0")
        XCTAssertEqual(AppVersion.line([:]), "Rustket")
    }
}
