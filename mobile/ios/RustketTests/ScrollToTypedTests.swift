import SwiftUI
import UIKit
import XCTest

@testable import RustketApp

/// The part that is typed in stays wholly above the keyboard, whatever the system does at the same time.
@MainActor
final class ScrollToTypedTests: XCTestCase {
    @Observable final class Form {
        var typing: Int?
        var height: CGFloat = 170
    }

    private struct Screen: View {
        let form: Form

        var body: some View {
            ScrollViewReader { scroll in
                ScreenColumn {
                    VStack(spacing: 0) {
                        Color.gray.frame(height: 300)
                        Color.blue.frame(height: form.height).part(1)
                        Color.gray.frame(height: 600)
                    }
                    .modifier(ScrollToTyped(part: form.typing, scroll: scroll))
                }
            }
        }
    }

    private let form = Form()
    private var window: UIWindow!
    private var scroll: UIScrollView!

    override func setUp() async throws { try await show() }

    private func show() async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.frame = CGRect(x: 0, y: 0, width: 402, height: 402)
        window.rootViewController = UIHostingController(rootView: Screen(form: form))
        window.isHidden = false
        try await waitUntil("the column") {
            scroll = scrollViews(in: window).first
            return (scroll?.contentSize.height ?? 0) > 1000
        }
        // As on a phone on its side: nothing lies over the top.
        window.rootViewController?.additionalSafeAreaInsets.top = -scroll.adjustedContentInset.top
        try await waitUntil("a column with nothing over it") { scroll.adjustedContentInset.top == 0 }
    }

    override func tearDown() async throws {
        window?.isHidden = true
        window = nil
    }

    private func scrollViews(in view: UIView) -> [UIScrollView] {
        view.subviews.flatMap { (($0 as? UIScrollView).map { [$0] } ?? []) + scrollViews(in: $0) }
    }

    /// The keyboard: so high from the window's edge.
    private func cover(_ height: CGFloat) {
        let edge = window.safeAreaInsets.bottom
        window.rootViewController?.additionalSafeAreaInsets.bottom = height - edge
        window.layoutIfNeeded()
    }

    /// Where the part ends in the window; the column begins 24 points above it.
    private var end: CGFloat { 24 + 300 + form.height - scroll.contentOffset.y }

    private var top: CGFloat { end - form.height }

    private func expectWhole(above edge: CGFloat, line: UInt = #line) async throws {
        try await waitUntil("the part above the keyboard", line: line) { end <= edge + 0.5 && top >= 0 }
        // And nothing brings it away again.
        try await Task.sleep(for: .milliseconds(600))
        XCTAssertLessThanOrEqual(end, edge + 0.5, line: line)
    }

    /// What the system does: only the line of text, which ends before the field does.
    private func systemScrolls(edge: CGFloat) {
        scroll.setContentOffset(CGPoint(x: 0, y: 24 + 300 + form.height - edge - 1.33), animated: false)
    }

    func testAKeyboardComes() async throws {
        form.typing = 1
        cover(224)
        try await expectWhole(above: 402 - 224)
    }

    func testAKeyboardThatBecomesLowerAtOnce() async throws {
        form.typing = 1
        cover(224)
        try await Task.sleep(for: .milliseconds(20))
        cover(208)
        systemScrolls(edge: 402 - 208)
        try await expectWhole(above: 402 - 208)
    }

    func testTheSystemScrollsLater() async throws {
        for wait in [30, 200, 500, 900] {
            form.typing = 1
            cover(208)
            try await Task.sleep(for: .milliseconds(wait))
            systemScrolls(edge: 402 - 208)
            XCTAssertGreaterThan(end, 402 - 208 + 1, "\(wait)")
            try await expectWhole(above: 402 - 208)
            form.typing = nil
            cover(0)
            scroll.setContentOffset(.zero, animated: false)
            try await Task.sleep(for: .milliseconds(200))
        }
    }

    /// A password field grows with its first letter, however long after the keyboard that comes.
    func testThePartGrowsLater() async throws {
        form.height = 170 + 1 / 3
        form.typing = 1
        cover(208)
        try await expectWhole(above: 402 - 208)
        // By then the last round is over.
        try await Task.sleep(for: .seconds(3))
        form.height += 4 / 3
        try await expectWhole(above: 402 - 208)
    }

    /// Whoever scrolls without a finger once all is at rest, as with VoiceOver, is not brought back.
    func testAScrollAtRestIsLeftAlone() async throws {
        form.typing = 1
        cover(208)
        try await expectWhole(above: 402 - 208)
        try await Task.sleep(for: .seconds(3))
        scroll.setContentOffset(.zero, animated: false)
        try await Task.sleep(for: .milliseconds(1500))
        XCTAssertEqual(scroll.contentOffset.y, 0, accuracy: 0.5)
    }

    /// It may be pulling the keyboard down.
    func testAFingerOnTheColumnIsLeftAlone() async throws {
        form.typing = 1
        cover(208)
        try await expectWhole(above: 402 - 208)
        let method = try XCTUnwrap(
            class_getInstanceMethod(type(of: scroll!), #selector(getter: UIScrollView.isTracking)))
        let original = method_getImplementation(method)
        var isDown = true
        let tracking: @convention(block) (UIScrollView) -> Bool = { _ in isDown }
        method_setImplementation(method, imp_implementationWithBlock(tracking))
        defer { method_setImplementation(method, original) }
        for height in [180, 150, 190] as [CGFloat] {
            cover(height)
            systemScrolls(edge: 402 - height + 60)
            let place = scroll.contentOffset.y
            try await Task.sleep(for: .milliseconds(700))
            XCTAssertEqual(scroll.contentOffset.y, place, accuracy: 0.5, "\(height)")
        }
        // The keyboard comes back as the finger lets go.
        isDown = false
        cover(208)
        try await expectWhole(above: 402 - 208)
    }

    /// A part that is higher than the room: it must not go to and fro, and its field, which it begins with, is seen.
    /// Not every height tells: SwiftUI looks for the last fraction of a point.
    func testAPartThatDoesNotFitComesToRest() async throws {
        for height in [195 + 1 / 3, 196, 196 + 2 / 3, 210 + 1 / 3, 400] as [CGFloat] {
            window.isHidden = true
            form.height = height
            form.typing = nil
            try await show()
            form.typing = 1
            cover(208)
            var places: [CGFloat] = []
            for _ in 0..<150 {
                if places.last != scroll.contentOffset.y { places.append(scroll.contentOffset.y) }
                try await Task.sleep(for: .milliseconds(16))
            }
            let steps = zip(places, places.dropFirst()).map { $1 - $0 }
            XCTAssertTrue(steps.allSatisfy { $0 > 0 }, "\(height): \(places)")
            XCTAssertEqual(top, 0, accuracy: 0.5, "\(height)")
        }
    }
}
