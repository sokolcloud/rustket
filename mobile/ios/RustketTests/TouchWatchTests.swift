import SwiftUI
import UIKit
import XCTest

@testable import RustketApp

/// The recognizer that starts the confirmation's second again, on a real window.
@MainActor
final class TouchWatchTests: XCTestCase {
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

    func testAHoldEndsAfterTheTapsActionAndWhenTheViewGoes() async throws {
        let place = TouchWatch.Place()
        place.frame = CGRect(x: 0, y: 0, width: 100, height: 100)
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.addSubview(place)
        var told: [Bool] = []
        place.touches.held = { told.append($0) }
        let finger = Finger(CGPoint(x: 10, y: 20))
        func down() { place.touches.touchesBegan([finger], with: UIEvent()) }
        func up() { place.touches.touchesEnded([finger], with: UIEvent()) }

        down()
        XCTAssertEqual(told, [true])
        XCTAssertEqual(place.touches.downAt, CGPoint(x: 10, y: 20))
        up()
        XCTAssertEqual(told, [true])
        try await waitUntil("the end") { told == [true, false] }

        // Down again before the end was told: the first touch's end does not end the second.
        told = []
        down()
        up()
        down()
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(told, [true, true])
        place.removeFromSuperview()
        XCTAssertEqual(told, [true, true, false])
        XCTAssertNil(place.touches.view)
    }
}
