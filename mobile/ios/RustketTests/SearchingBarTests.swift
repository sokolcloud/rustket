import SwiftUI
import UIKit
import XCTest

@testable import RustketApp

@MainActor
final class SearchingBarTests: XCTestCase {
    private var window: UIWindow!

    override func tearDown() async throws {
        window?.rootViewController = nil
        window?.isHidden = true
        window = nil
    }

    private func picture() -> Data? {
        UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
            window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }.pngData()
    }

    func testItMovesOnlyWhileSomethingIsOnItsWay() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled, "nothing moves")
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.isHidden = false
        for (waits, phase) in [(false, ScenePhase.active), (true, .active), (false, .background)] {
            window.rootViewController = UIHostingController(
                rootView: SearchingBar(waits: waits).environment(\.scenePhase, phase))
            let first = picture()
            XCTAssertNotNil(first)
            if !waits, phase == .active {
                try await waitUntil("it moves") { self.picture() != first }
            } else {
                for _ in 0..<5 {
                    try await Task.sleep(for: .milliseconds(100))
                    XCTAssertEqual(picture() == first, true, "waits \(waits)")
                }
            }
        }
    }
}
