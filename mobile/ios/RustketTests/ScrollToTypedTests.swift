import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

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
                    .modifier(ScrollToTyped(part: form.typing, field: form.typing, scroll: scroll))
                }
            }
        }
    }

    private let form = Form()
    private var window: UIWindow!
    private var scroll: UIScrollView!

    override func setUp() async throws { try await show() }

    private func show() async throws { try await show(Screen(form: form)) }

    private func show(_ screen: some View, text: UIContentSizeCategory = .large) async throws {
        window?.isHidden = true
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.frame = CGRect(x: 0, y: 0, width: 402, height: 402)
        window.traitOverrides.preferredContentSizeCategory = text
        window.rootViewController = UIHostingController(rootView: screen)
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
        window?.rootViewController = nil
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

    /// A row that is higher than the room: it must not go to and fro, and its typed line, with which it ends, is seen.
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
            XCTAssertEqual(end, 402 - 208, accuracy: 0.5, "\(height)")
        }
    }

    /// Two rows of the same height: only which of them is typed in changes.
    func testAnotherRowOfTheSameForm() async throws {
        try await show(TwoRows(form: form))
        cover(224)
        for row in [1, 2, 1] {
            form.typing = row
            let place = 24 + 300 + CGFloat(row - 1) * 120
            try await waitUntil("row \(row)") { abs(scroll.contentOffset.y - place) < 0.5 }
        }
    }

    /// The form does not fit.
    private struct TwoRows: View {
        let form: Form

        var body: some View {
            ScrollViewReader { scroll in
                ScreenColumn {
                    VStack(spacing: 0) {
                        Color.gray.frame(height: 300)
                        VStack(spacing: 0) {
                            Color.blue.frame(height: 120).part(1)
                            Color.green.frame(height: 120).part(2)
                        }
                        .part(0)
                        Color.gray.frame(height: 600)
                    }
                    .modifier(
                        ScrollToTyped(part: form.typing == nil ? nil : 0, field: form.typing, scroll: scroll))
                }
            }
        }
    }

    // Real rows at the largest text. No cursor and no keyboard of the system: after other suites SwiftUI does not
    // always take the height of one. The walks of the sign-in have it.

    private enum Part { case row, form }

    @Observable final class Row {
        var isTyping = false
        var text = ""
        /// Above and below the typed line.
        var more: CGFloat = 0
        var height: CGFloat = 0
    }

    private struct RowScreen: View {
        @Bindable var row: Row
        let name: LocalizedText
        /// What is scrolled to.
        let part: Part

        var body: some View {
            ScrollViewReader { scroll in
                ScreenColumn {
                    VStack(spacing: 0) {
                        Color.gray.frame(height: 300)
                        VStack(spacing: 12) {
                            Color.blue.frame(height: 170)
                            FieldRow(name: name) {
                            } field: {
                                TextField(text: $row.text, prompt: nil) { Text(verbatim: String()) }
                                    .padding(.vertical, row.more)
                            }
                            .onGeometryChange(for: CGFloat.self) {
                                $0.size.height
                            } action: {
                                row.height = $0
                            }
                            .part(Part.row)
                            Color.blue.frame(height: 120)
                        }
                        .part(Part.form)
                        Color.gray.frame(height: 600)
                    }
                    .modifier(
                        ScrollToTyped(
                            part: row.isTyping ? part : nil, field: row.isTyping ? .row : nil, scroll: scroll))
                }
            }
        }
    }

    private let row = Row()
    private var line: UITextField!

    private func find<Found: UIView>(_ type: Found.Type, in view: UIView) -> Found? {
        view as? Found ?? view.subviews.lazy.compactMap { self.find(type, in: $0) }.first
    }

    /// Where the keyboard begins; nothing lies over the top.
    private var edge: CGFloat { window.bounds.height - scroll.adjustedContentInset.bottom }

    /// The typed line in the window.
    private var typed: CGRect { line.convert(line.bounds, to: window) }

    /// The row goes on 12 points under its line.
    private var rowEnd: CGFloat { typed.maxY + row.more + 12 }

    /// Waits until nothing has moved for longer than the pause between two rounds: the line is whole then, and the
    /// column has not gone to and fro.
    private func expectLineWhole(_ what: String, line at: UInt = #line) async throws {
        var (places, since) = ([scroll.contentOffset.y], Date())
        try await waitUntil("a column at rest \(what)", line: at) {
            if places.last != scroll.contentOffset.y {
                places.append(scroll.contentOffset.y)
                since = Date()
            }
            return Date().timeIntervalSince(since) > 1.5
        }
        let steps = zip(places, places.dropFirst()).map { $1 - $0 }
        XCTAssertTrue(steps.allSatisfy { $0 > 0 } || steps.allSatisfy { $0 < 0 }, "\(what): \(places)", line: at)
        XCTAssertGreaterThanOrEqual(typed.minY, -0.5, "the typed line \(what)", line: at)
        XCTAssertLessThanOrEqual(typed.maxY, edge + 0.5, "the typed line \(what)", line: at)
    }

    /// `endsAtEdge`: the row is higher than the room, and its lower end is seen; otherwise all of it.
    private func expectLineWholeAllTheTime(
        _ name: LocalizedText, part: Part, endsAtEdge: Bool, line at: UInt = #line
    ) async throws {
        func check(_ what: String) async throws {
            try await expectLineWhole(what, line: at)
            XCTAssertEqual(row.height > edge, endsAtEdge, "the row's height \(row.height) \(what)", line: at)
            XCTAssertEqual(rowEnd, endsAtEdge ? edge : row.height, accuracy: 0.5, "the row's end \(what)", line: at)
        }
        let texts = Texts(directory: KitFiles.strings, language: .ru) { XCTFail($0) }
        try await show(
            RowScreen(row: row, name: name, part: part).environment(\.texts, texts),
            text: .accessibilityExtraExtraExtraLarge)
        line = try XCTUnwrap(find(UITextField.self, in: window))
        row.isTyping = true
        cover(224)
        try await check("at first")
        row.text = "a"
        try await waitUntil("the letter", line: at) { line.text == "a" }
        try await check("after a letter")
        row.more = 2 / 3
        try await check("after the growth")
    }

    /// Its name takes several lines.
    func testTheTypedLineOfARowThatDoesNotFit() async throws {
        try await expectLineWholeAllTheTime(L10n.login_user, part: .row, endsAtEdge: true)
    }

    func testTheRowInAFormThatDoesNotFit() async throws {
        try await expectLineWholeAllTheTime(L10n.login_password, part: .form, endsAtEdge: false)
    }

    func testTheTypedLineInAFormWhoseRowDoesNotFit() async throws {
        try await expectLineWholeAllTheTime(L10n.login_user, part: .form, endsAtEdge: true)
    }
}
