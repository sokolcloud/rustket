import UIKit
import XCTest

@testable import RustketApp

/// What of the sign-in window can be tried without its page: what it must not open.
@MainActor
final class BrowserSessionTests: XCTestCase {
    /// iOS ends the app at such an address instead of refusing it, and an administrator can type one in
    /// for CAS.
    func testAnAddressThatIsNotTheWebsOpensNothing() async throws {
        // Without such a window nothing opens, whatever the address.
        try await waitUntil("a window in front") {
            UIApplication.shared.connectedScenes.contains {
                $0.activationState == .foregroundActive && ($0 as? UIWindowScene)?.keyWindow != nil
            }
        }
        let session = BrowserSession()
        for address in ["cas.example.com/login?service=a", "ftp://127.0.0.1/", "rocketchat://auth", "/login", ""] {
            let silent = expectation(description: "neither closure runs")
            silent.isInverted = true
            let opened = session.open(
                address, scheme: "rocketchat", ended: { _ in silent.fulfill() }, gone: { silent.fulfill() })
            XCTAssertFalse(opened)
            session.close()
            await fulfillment(of: [silent], timeout: 0.1)
        }
    }
}
