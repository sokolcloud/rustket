import SwiftUI
import UIKit
import XCTest

@testable import RustketApp

/// A stack of pages with a word on each, on a window, and a question that comes over the whole app.
@MainActor
final class StackStage {
    @Observable final class Way {
        var path: [Int]
        var isAsked = false
        init(_ path: [Int]) { self.path = path }
    }

    private struct Mark: UIViewRepresentable {
        let text: String
        func makeUIView(context: Context) -> UILabel { UILabel() }
        func updateUIView(_ view: UILabel, context: Context) { view.text = text }
    }

    /// As in the app a question does not make the stack anew: that would hide a path that nothing follows.
    private struct Stack: View {
        @Bindable var way: Way

        var body: some View {
            PageStack(path: $way.path) {
                // A tap anywhere on it is one on a room.
                Mark(text: "root").contentShape(.rect).onTapGesture { way.path = [2] }
            } page: {
                Mark(text: "page \($0)")
            }
        }
    }

    private struct Screen: View {
        @Bindable var way: Way

        var body: some View {
            Stack(way: way).alert(Text(verbatim: "Question"), isPresented: $way.isAsked) {
                Button(role: .cancel) {
                } label: {
                    Text(verbatim: "No")
                }
            }
        }
    }

    let way: Way
    let window: UIWindow
    let pages: UINavigationController

    init(_ path: [Int]) async throws {
        way = Way(path)
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        let screen = UIHostingController(rootView: Screen(way: way))
        window.rootViewController = screen
        window.makeKeyAndVisible()
        try await waitUntil("the stack") { Self.stack(in: screen) != nil }
        pages = try XCTUnwrap(Self.stack(in: screen))
        try await waitUntil("the first pages") { self.isRight }
    }

    private static func stack(in controller: UIViewController) -> UINavigationController? {
        controller as? UINavigationController ?? controller.children.lazy.compactMap { self.stack(in: $0) }.first
    }

    private static func label(in view: UIView) -> UILabel? {
        view as? UILabel ?? view.subviews.lazy.compactMap { self.label(in: $0) }.first
    }

    /// The word on the page on screen; nil: nothing is there.
    var top: String? {
        guard let view = pages.topViewController?.viewIfLoaded, view.window != nil else { return nil }
        return Self.label(in: view)?.text
    }

    /// The pages of the path are there, the last one is on screen, and nothing moves.
    var isRight: Bool {
        pages.viewControllers.count == way.path.count + 1 && pages.transitionCoordinator == nil
            && top == (way.path.last.map { "page \($0)" } ?? "root")
    }

    var words: String { "path \(way.path), \(pages.viewControllers.count - 1) pages, on top \(top ?? "nothing")" }

    /// They come, and stay for longer than a movement takes.
    func settle(_ what: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let start = Date()
        while !isRight, Date().timeIntervalSince(start) < 8 { try await Task.sleep(for: .milliseconds(10)) }
        try await Task.sleep(for: .milliseconds(isRight ? 600 : 0))
        XCTAssertTrue(isRight, "\(what): \(words)", file: file, line: line)
    }

    func ask() async throws {
        way.isAsked = true
        try await waitUntil("the question comes") { self.pages.transitionCoordinator != nil }
    }

    func close() async throws {
        way.isAsked = false
        let start = Date()
        while window.rootViewController?.presentedViewController != nil, Date().timeIntervalSince(start) < 1.5 {
            try await Task.sleep(for: .milliseconds(10))
        }
        // SwiftUI can lose the end of a question that comes and goes at once.
        window.rootViewController?.dismiss(animated: false)
        // A window that goes in the middle of a slide leaves a keyboard that moves in no later test of this process.
        try await waitUntil("nothing over it, and nothing moves") {
            self.window.rootViewController?.presentedViewController == nil && self.pages.transitionCoordinator == nil
        }
        window.leave()
    }
}
