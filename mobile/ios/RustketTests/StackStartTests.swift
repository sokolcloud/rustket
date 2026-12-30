import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The way back in a stack that begins with a page over its root, as after a link into a workspace that did not show:
/// `Pages.isWay` must not take it for the old pages.
@MainActor
final class StackStartTests: XCTestCase {
    @Observable final class Way {
        var path: [Int]
        init(_ path: [Int]) { self.path = path }
    }

    private struct Screen: View {
        @Bindable var way: Way

        var body: some View {
            PageStack(path: $way.path) {
                Text(verbatim: "Root")
                    .navigationTitle(Text(verbatim: "Root"))
            } page: {
                Text(verbatim: "Page \($0)")
            }
        }
    }

    private func stack(in controller: UIViewController?) -> UINavigationController? {
        guard let controller else { return nil }
        return controller as? UINavigationController ?? controller.children.lazy.compactMap { self.stack(in: $0) }.first
    }

    /// As a finger from the edge does it: the root is drawn under the page before SwiftUI tells of the way back.
    private func drawRoot(_ pages: UINavigationController) async throws {
        let root = try XCTUnwrap(pages.viewControllers.first)
        pages.view.insertSubview(root.view, at: 0)
        root.view.frame = pages.view.bounds
        root.view.layoutIfNeeded()
        try await waitUntil("the root is drawn") { !root.children.isEmpty }
    }

    func testBackFromAPageThatTheStackBeganWith() async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        /// `next`: a page that takes the place of the first one, `rest` before the way back.
        let ways: [(wait: Int, isDrawn: Bool, next: Int?, rest: Int)] = [
            (100, false, nil, 0), (1500, false, nil, 0), (1500, true, nil, 0), (1500, true, 2, 1000),
            (1500, true, 2, 50),
        ]
        for (number, (wait, isDrawn, next, rest)) in ways.enumerated() {
            let way = Way([1])
            let window = UIWindow(windowScene: try XCTUnwrap(scene))
            defer { window.leave() }
            window.rootViewController = UIHostingController(rootView: Screen(way: way))
            window.makeKeyAndVisible()
            try await waitUntil("the page") { self.stack(in: window.rootViewController)?.viewControllers.count == 2 }
            try await Task.sleep(for: .milliseconds(wait))
            let pages = try XCTUnwrap(stack(in: window.rootViewController))
            if let next {
                way.path = [next]
                try await Task.sleep(for: .milliseconds(rest))
            }
            if isDrawn { try await drawRoot(pages) }
            pages.popViewController(animated: true)
            try await waitUntil("the way back \(number)", timeout: 5) { way.path.isEmpty }
            try await Task.sleep(for: .seconds(1))
            XCTAssertEqual(pages.viewControllers.count, 1, "the page has come again")
            XCTAssertEqual(way.path, [])
        }
    }

    /// The stack was asked for its size, so it began empty; then its page came before its root was drawn.
    func testBackFromAPageThatCameBeforeTheRoot() async throws {
        let way = Way([])
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = UIWindow(windowScene: try XCTUnwrap(scene))
        defer { window.leave() }
        let screen = UIHostingController(rootView: Screen(way: way))
        _ = screen.sizeThatFits(in: window.bounds.size)
        way.path = [1]
        window.rootViewController = screen
        window.makeKeyAndVisible()
        try await waitUntil("the page") { self.stack(in: screen)?.viewControllers.count == 2 }
        let pages = try XCTUnwrap(stack(in: screen))
        // As soon as a finger can.
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(pages.viewControllers.first?.children.count, 0, "the root is drawn")
        try await drawRoot(pages)
        pages.popViewController(animated: true)
        try await waitUntil("the way back", timeout: 5) { way.path.isEmpty && pages.transitionCoordinator == nil }
        XCTAssertEqual(pages.viewControllers.count, 1, "the page has come again")
    }

    /// What iOS 26 does while an alert comes, on every system. Nothing in the root can tell of it: it was never drawn.
    func testPagesThatUIKitRefusesOverAnUndrawnRootAreAskedForAgain() async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        for (path, name) in [([1, 2], "another page"), ([], "back")] {
            let way = Way([1])
            let window = UIWindow(windowScene: try XCTUnwrap(scene))
            defer { window.leave() }
            window.rootViewController = UIHostingController(rootView: Screen(way: way))
            window.makeKeyAndVisible()
            try await waitUntil("the page") { self.stack(in: window.rootViewController)?.viewControllers.count == 2 }
            let pages = try XCTUnwrap(stack(in: window.rootViewController))
            try await waitUntil("the page at rest") { pages.transitionCoordinator == nil }
            XCTAssertEqual(pages.viewControllers.first?.children.count, 0, "the root is drawn")
            let refusal = try Refusal(pages)
            defer { refusal.end() }
            refusal.left = 1
            way.path = path
            try await waitUntil(name) { pages.viewControllers.count == path.count + 1 }
            XCTAssertEqual(refusal.left, 0, "nothing was refused: \(name)")
            XCTAssertEqual(way.path, path, "the app's own path is another one: \(name)")
        }
    }

    /// The same with the app's own screens.
    func testBackFromARoomThatAWorkspaceBeganWith() async throws {
        let stage = try await RoomStage(hasOther: true)
        try await waitUntil("the rooms") { self.stack(in: stage.window.rootViewController) != nil }
        try await Task.sleep(for: .milliseconds(700))
        // In one turn, as `AppModel.apply` does it for a link into another workspace.
        stage.app.select("b")
        stage.app.open(.room(rid: RoomStage.rid))
        try await waitUntil("its room") { stage.model?.phase == .open }
        try await waitUntil("the page") { self.stack(in: stage.window.rootViewController)?.viewControllers.count == 2 }
        try await Task.sleep(for: .seconds(1))
        let pages = try XCTUnwrap(stack(in: stage.window.rootViewController))
        try await drawRoot(pages)
        pages.popViewController(animated: true)
        let deadline = Date().addingTimeInterval(5)
        while !stage.app.places.isEmpty, Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(stage.app.places.count, 0, "the app still has the page")
        try await Task.sleep(for: .seconds(1))
        XCTAssertEqual(pages.viewControllers.count, 1, "the page has come again")
        try await stage.close()
    }
    /// A room and its own thread one after the other, another thread in the place of that, and one that is deleted.
    func testAThreadIsAPageOverItsRoom() async throws {
        let stage = try await RoomStage()
        try await waitUntil("the rooms") { self.stack(in: stage.window.rootViewController) != nil }
        let pages = try XCTUnwrap(stack(in: stage.window.rootViewController))
        try await stage.open(
            Records.timeline(["p", "q"].map { Records.message($0, thread: Records.summary(1)) }, version: 3))
        let near = Chat(rid: RoomStage.rid)
        func stands(_ chats: Chat...) async throws {
            try await waitUntil("\(chats.count) pages", timeout: 5) {
                pages.viewControllers.count == chats.count + 1 && pages.transitionCoordinator == nil
            }
            XCTAssertTrue(stage.app.places == chats.map(HomePlace.chat))
        }
        let room = try XCTUnwrap(stage.model)
        try await stands(near)
        stage.app.openThread(of: "p", in: room)
        try await stands(near, Chat(rid: near.rid, thread: "p"))
        try await waitUntil("open") { stage.model?.phase == .open }
        let next = Chat(rid: near.rid, thread: "q")
        let found = FoundElsewhere(message: "q", atMs: 0, thread: "q")
        stage.app.goes(to: found, from: Chat(rid: near.rid, thread: "p"), of: "a")
        try await stands(near, next)
        try await waitUntil("open") { stage.model?.phase == .open }
        // A finger's way back leaves the room.
        pages.popViewController(animated: true)
        try await waitUntil("back") { stage.app.places.count == 1 }
        try await stands(near)
        XCTAssertTrue(stage.model === room)
        stage.app.openThread(of: "q", in: room)
        try await stands(near, next)
        try await waitUntil("open") { stage.model?.phase == .open }
        try XCTUnwrap(stage.account.opened.last { $0.chat == next }).end(.threadGone)
        try await waitUntil("closed") { stage.app.places.count == 1 }
        try await stands(near)
        XCTAssertTrue(stage.model === room)
        try await stage.close()
    }
}
