import SwiftUI
import UIKit
import XCTest

@testable import RustketApp

/// The recognizer that starts the confirmation's second again, on a real window.
@MainActor
final class TouchWatchTests: XCTestCase {
    /// A finger at a point of the window.
    private final class Finger: UITouch {
        private let point: CGPoint

        init(_ point: CGPoint) {
            self.point = point
            super.init()
        }

        override func location(in view: UIView?) -> CGPoint { view?.convert(point, from: nil) ?? point }
    }

    func testEveryTouchWithinThePanelIsHeard() async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = UIWindow(windowScene: try XCTUnwrap(scene))
        defer { window.isHidden = true }
        var heard = 0
        let panel = Button(String()) {}.disabled(true).frame(width: 200, height: 120).onEveryTouch { heard += 1 }
        window.rootViewController = UIHostingController(rootView: panel)
        window.isHidden = false
        func touches() -> TouchWatch.Touches? {
            window.gestureRecognizers?.compactMap { $0 as? TouchWatch.Touches }.first
        }
        try await waitUntil("the recognizer at its place") {
            touches()?.place?.bounds.size == CGSize(width: 200, height: 120)
        }
        let recognizer = try XCTUnwrap(touches())
        let place = try XCTUnwrap(recognizer.place)
        let frame = place.convert(place.bounds, to: nil)
        recognizer.touchesBegan([Finger(CGPoint(x: frame.midX, y: frame.midY))], with: UIEvent())
        XCTAssertEqual(heard, 1)
        recognizer.touchesBegan([Finger(CGPoint(x: frame.midX, y: frame.maxY + 20))], with: UIEvent())
        XCTAssertEqual(heard, 1)
    }
}
