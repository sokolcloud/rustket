import SwiftUI
import UIKit
import XCTest

@testable import RustketApp

/// Other pages in the moment in which a question comes over them, for a notification, a link or a sign-out waits for
/// nobody. UIKit of iOS 26 refuses them then.
@MainActor
final class StackOverTests: XCTestCase {
    @Observable final class Way {
        var path: [Int]
        var isAsked = false
        init(_ path: [Int]) { self.path = path }
    }

    private struct Screen: View {
        @Bindable var way: Way

        var body: some View {
            PageStack(path: $way.path) {
                Text(verbatim: "Root")
            } page: {
                Text(verbatim: "Page \($0)")
            }
            // Over the whole app, as the question before a sign-out.
            .alert(Text(verbatim: "Question"), isPresented: $way.isAsked) {
                Button(role: .cancel) {
                } label: {
                    Text(verbatim: "No")
                }
            }
        }
    }

    private func stack(in controller: UIViewController?) -> UINavigationController? {
        guard let controller else { return nil }
        return controller as? UINavigationController ?? controller.children.lazy.compactMap { self.stack(in: $0) }.first
    }

    /// `hasRoot`: the stack began with its root, which was drawn; else with these pages.
    private func go(from: [Int], to: [Int], hasRoot: Bool, after wait: Int) async throws {
        let what = "\(from) to \(to), \(hasRoot ? "the root" : "pages") first, after \(wait) ms"
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let way = Way(hasRoot ? [] : from)
        let window = UIWindow(windowScene: try XCTUnwrap(scene))
        defer { window.leave() }
        window.rootViewController = UIHostingController(rootView: Screen(way: way))
        window.makeKeyAndVisible()
        try await waitUntil("the stack") { self.stack(in: window.rootViewController) != nil }
        let pages = try XCTUnwrap(stack(in: window.rootViewController))
        if hasRoot { try await waitUntil("the root") { pages.viewControllers.first?.children.isEmpty == false } }
        way.path = from
        try await waitUntil("the first pages") {
            pages.viewControllers.count == from.count + 1 && pages.transitionCoordinator == nil
        }
        way.isAsked = true
        try await waitUntil("the question comes") { pages.transitionCoordinator != nil }
        try await Task.sleep(for: .milliseconds(wait))
        let before = pages.viewControllers
        var others: [UIViewController] = []
        way.path = to
        try await waitUntil(what) {
            others += pages.viewControllers.filter { !before.contains($0) && !others.contains($0) }
            return pages.viewControllers.count == to.count + 1 && pages.transitionCoordinator == nil
        }
        XCTAssertEqual(way.path, to, "the app's own path is another one: \(what)")
        // SwiftUI makes old pages anew when it is told of them once more: an empty one comes, and goes.
        XCTAssertEqual(others.count, max(0, to.count - from.count), "a page that nobody asked for: \(what)")
        way.isAsked = false
        try await waitUntil("nothing over it") { window.rootViewController?.presentedViewController == nil }
    }

    func testOtherPagesWhileAQuestionComes() async throws {
        for (from, to) in [([1], []), ([1], [2]), ([1], [1, 2]), ([1, 2], [1])] {
            for hasRoot in [true, false] {
                for wait in [0, 150] { try await go(from: from, to: to, hasRoot: hasRoot, after: wait) }
            }
        }
    }

    /// Of whatever kind it is, UIKit of iOS 26 refuses other pages while it comes: the search field is of these two.
    func testAPageGoesWhileSomethingElseComes() async throws {
        for style in [UIModalPresentationStyle.currentContext, .overCurrentContext] {
            let stage = try await StackStage([1])
            let before = stage.pages.viewControllers
            let over = UIViewController()
            over.modalPresentationStyle = style
            stage.window.rootViewController?.present(over, animated: true)
            try await waitUntil("it comes") { stage.pages.transitionCoordinator != nil }
            stage.way.path = []
            var hasNew = false
            try await waitUntil("the root") {
                hasNew = hasNew || !stage.pages.viewControllers.allSatisfy(before.contains)
                return stage.pages.viewControllers.count == 1 && stage.pages.transitionCoordinator == nil
            }
            XCTAssertFalse(hasNew, "a page that nobody asked for: \(style.rawValue)")
            XCTAssertEqual(stage.way.path, [])
            try await stage.close()
        }
    }

    /// Not only by the repetition, which looks ten times before it begins.
    func testAPageThatWaitedComesAsSoonAsTheQuestionStands() async throws {
        for (from, to) in [([1], [1, 2]), ([1, 2], [1])] {
            let stage = try await StackStage(from)
            try await stage.ask()
            stage.way.path = to
            try await waitUntil("the question stands, or the pages have come") {
                stage.pages.transitionCoordinator == nil || stage.pages.viewControllers.count == to.count + 1
            }
            var looks = 0
            while stage.pages.viewControllers.count != to.count + 1, looks < 100 {
                looks += 1
                try await Task.sleep(for: .milliseconds(30))
            }
            XCTAssertLessThan(looks, 8, "\(from) to \(to)")
            try await stage.close()
        }
    }

    func testAPageInThePlaceOfAnotherWaitsForNothing() async throws {
        let stage = try await StackStage([1])
        try await stage.ask()
        stage.way.path = [2]
        var hasWaited = false
        try await waitUntil("the other page") {
            let hasCome = stage.top == "page 2"
            hasWaited = hasWaited || !hasCome && stage.pages.transitionCoordinator == nil
            return hasCome
        }
        XCTAssertFalse(hasWaited, "it waits until the question stands")
        try await stage.close()
    }
}
