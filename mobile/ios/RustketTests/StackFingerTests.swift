import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Other pages while a finger has the page half-way back, as when a link that was tapped in it answers only then.
@MainActor
final class StackFingerTests: XCTestCase {
    private static let half = [2.0, 6, 12, 20, 30, 40, 55, 70, 85, 100, 110, 120]
    private static let back = half + [160, 200, 250, 290, 330]
    private static let givenUp = half + [110, 100, 85, 70, 55, 40, 30, 20, 10, 6, 4]

    /// `then`: when the page is under way.
    private func drag(
        _ places: [Double], on pages: UINavigationController, in window: UIWindow, then: () -> Void = {}
    ) async throws {
        var (step, isUnderWay) = (0, false)
        try await TestFinger.drag(places.map { CGPoint(x: $0, y: 400) }, in: window) {
            step += 1
            guard step == 10 else { return }
            isUnderWay = pages.transitionCoordinator?.isInteractive == true
            then()
        }
        XCTAssertTrue(isUnderWay, "the finger does not have the page")
    }

    func testPagesThatComeUnderAFingerAreThereAfterIt() async throws {
        for (places, end) in [(Self.back, "back"), (Self.givenUp, "given up")] {
            for (from, to) in [([1], [1, 2]), ([1], [2]), ([1, 2], []), ([1, 2], [1]), ([1], [])] {
                let stage = try await StackStage(from)
                try await drag(places, on: stage.pages, in: stage.window) { stage.way.path = to }
                try await stage.settle("\(from) to \(to), \(end)")
                XCTAssertEqual(stage.way.path, to, "the app's own path is another one: \(from) to \(to), \(end)")
                try await stage.close()
            }
        }
    }

    /// Nobody holds a person who goes back, nor brings the page once more.
    func testAFingerAloneGoesBackAtOnce() async throws {
        for (from, to) in [([1], []), ([1, 2], [1])] {
            let stage = try await StackStage(from)
            let before = stage.pages.viewControllers
            try await drag(Self.back, on: stage.pages, in: stage.window)
            var hasNew = false
            try await waitUntil("the way back") {
                hasNew = hasNew || !stage.pages.viewControllers.allSatisfy(before.contains)
                return stage.isRight && stage.way.path == to
            }
            XCTAssertFalse(hasNew, "a page that nobody asked for: \(from) to \(to)")
            try await stage.settle("\(from) back")
            XCTAssertEqual(stage.way.path, to)
            try await stage.close()
        }
        let stage = try await StackStage([1])
        try await drag(Self.givenUp, on: stage.pages, in: stage.window)
        try await stage.settle("given up")
        XCTAssertEqual(stage.way.path, [1])
        try await stage.close()
    }

    /// The list slides in, and is tapped before it stands.
    func testATapOnTheListThatSlidesInOpensItsRoomAtOnce() async throws {
        for hasFinger in [false, true] {
            let stage = try await StackStage([])
            stage.way.path = [1]
            try await stage.settle("the page")
            if hasFinger {
                try await drag(Self.back, on: stage.pages, in: stage.window)
            } else {
                stage.pages.popViewController(animated: true)
            }
            try await waitUntil("SwiftUI tells of the way back") { stage.way.path.isEmpty }
            XCTAssertNotNil(stage.pages.transitionCoordinator, "the list stands already")
            try await TestFinger.tap(CGPoint(x: 330, y: 500), in: stage.window)
            try await waitUntil("the tap") { stage.way.path == [2] }
            var hasWaited = false
            try await waitUntil("the room") {
                let hasCome = stage.pages.viewControllers.count == 2
                hasWaited = hasWaited || !hasCome && stage.pages.transitionCoordinator == nil
                return hasCome
            }
            XCTAssertFalse(hasWaited, "it waits until the list stands: \(hasFinger ? "a finger" : "the button")")
            try await stage.settle("the room")
            try await stage.close()
        }
    }

    /// The same with the app's own screens: the room of the link comes.
    func testARoomOfALinkThatAnswersUnderAFingerIsThereAfterIt() async throws {
        let stage = try await RoomStage()
        let rows = (0..<9).map {
            RowRecords.row(RowRecords.plain("words \($0)")).named("\($0)", atMs: Int64($0) * 1000)
        }
        try await stage.open(Records.timeline(rows))
        func stack(in controller: UIViewController) -> UINavigationController? {
            controller as? UINavigationController ?? controller.children.lazy.compactMap { stack(in: $0) }.first
        }
        let pages = try XCTUnwrap(stage.window.rootViewController.flatMap { stack(in: $0) })
        try await waitUntil("the page at rest") {
            pages.viewControllers.count == 2 && pages.transitionCoordinator == nil
        }
        let old = stage.page
        try await drag(Self.back, on: pages, in: stage.window) {
            stage.app.navigator.path = HomePath(
                server: "a", places: [.room(rid: RoomStage.rid), .room(rid: "random")])
        }
        try await waitUntil("the room of the link") {
            pages.viewControllers.count == 3 && pages.transitionCoordinator == nil
                && stage.page !== old && stage.page?.view.window != nil
        }
        XCTAssertEqual(stage.app.places, [.room(rid: RoomStage.rid), .room(rid: "random")])
        try await stage.close()
    }
}
