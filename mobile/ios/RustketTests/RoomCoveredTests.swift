import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What lies over the list, and what takes it away.
final class RoomCoveredTests: RoomReadingTestCase {
    /// Another message comes, which the list shows at its end.
    private func add(_ number: Int) async throws {
        try await stage.publish(Records.timeline(rows(0..<number + 1)), in: room)
        try await rest()
        XCTAssertTrue(try seen().contains("\(number)"), "it does not stand there")
    }

    private func expectUnseen(_ what: String, line: UInt = #line, _ cover: () async throws -> Void) async throws {
        let count = tellings
        try await cover()
        try await add(60)
        XCTAssertEqual(tellings, count, "\(what): told", line: line)
        XCTAssertEqual(room.calls.last, "hidden", "\(what): not hidden", line: line)
    }

    private func expectSeen(_ what: String, line: UInt = #line) async throws {
        try await waitUntil("\(what): shown again", line: line) { self.room.calls.last?.hasPrefix("shown") ?? false }
        try await expectTold(what, line: line)
    }

    func testUnderWhatIsPresentedNothingIsRead() async throws {
        let words = UILabel()
        let sheet = UIViewController()
        sheet.view = words
        sheet.sheetPresentationController?.detents = [.medium()]
        let alert = UIAlertController(title: "words", message: nil, preferredStyle: .alert)
        let share = UIActivityViewController(activityItems: [URL(fileURLWithPath: "/")], applicationActivities: nil)
        let pop = UIViewController()
        pop.modalPresentationStyle = .popover
        for (what, over) in [("a sheet", sheet), ("an alert", alert), ("sharing", share), ("a popover", pop)] {
            for fromList in [true, false] {
                try await open(Records.timeline(rows(0..<60)))
                let from = fromList ? controller : try XCTUnwrap(stage.window.rootViewController)
                over.popoverPresentationController?.sourceView = from.view
                try await expectUnseen(what) {
                    from.present(over, animated: true)
                    try await waitUntil("hidden") { self.room.calls.last == "hidden" }
                }
                over.dismiss(animated: true)
                try await expectSeen(what)
                try await stage.close()
                stage = nil
            }
        }
    }

    /// It is told as open, without which it would stay unread for good, and nothing as seen.
    func testARoomWithoutMessagesIsOpen() async throws {
        for body in [nil, EncryptedBody.waitingKeys] {
            stage = try await RoomStage()
            room = try await stage.open(Records.timeline(loading: true, loaded: false, body: body))
            XCTAssertNil(stage.controller)
            // Twice as long as the page waits between two looks at itself.
            try await Task.sleep(for: .seconds(1))
            XCTAssertFalse(room.calls.contains("visible"), "open before the server has said that it is empty")
            try await stage.publish(Records.timeline(body: body, reading: .askingServer), in: room)
            XCTAssertNil(stage.controller)
            try await waitUntil("open") { self.room.calls.last == "visible" }
            let sheet = UIViewController()
            stage.window.rootViewController?.present(sheet, animated: false)
            try await waitUntil("under a sheet") { self.room.calls.last == "hidden" }
            sheet.dismiss(animated: false)
            try await waitUntil("open again") { self.room.calls.last == "visible" }
            XCTAssertEqual(tellings, 0)
            // The first message comes: from now on the list tells.
            try await stage.publish(Records.timeline(rows(0..<1), body: body), in: room)
            try await waitUntil("the first message") { self.room.calls.last == "shown 0" }
            try await stage.close()
            (stage, room) = (nil, nil)
        }
    }

    /// The page has a list then, with an error for its only line. When the page of messages comes after all, the list
    /// is at rest and has to be asked.
    func testARoomWhosePageFailedIsNotOpen() async throws {
        stage = try await RoomStage()
        room = try await stage.open()
        try room.publish(Records.timeline(loaded: false, error: ErrorInfo(kind: .timeout, reason: nil)))
        try await stage.list()
        // Longer than the page waits between two looks at itself.
        try await Task.sleep(for: .seconds(1))
        XCTAssertFalse(room.calls.contains("visible"), "told as open, and only an error is on screen")
        try await stage.publish(Records.timeline(rows(0..<60), reading: .firstUnread, first: "59"), in: room)
        try await expectSeen("the page came")
        XCTAssertEqual(room.count("visible"), 1)
    }

    func testInAWindowThatIsNotTheKeyOneNothingIsRead() async throws {
        try await open(Records.timeline(rows(0..<60)))
        let other = UIWindow(windowScene: try XCTUnwrap(stage.window.windowScene))
        other.frame = CGRect(x: 0, y: 0, width: 100, height: 100)
        other.rootViewController = UIViewController()
        try await expectUnseen("another key window") { other.makeKeyAndVisible() }
        other.isHidden = true
        stage.window.makeKey()
        try await expectSeen("the key window")
    }

    func testAListWithoutRoomReadsNothing() async throws {
        try await open(Records.timeline(rows(0..<60)))
        let frame = stage.window.frame
        stage.window.frame.size.height = 190
        try await waitUntil("hidden") { self.room.calls.last == "hidden" }
        let count = tellings
        try room.publish(Records.timeline(rows(0..<61)))
        try await stage.frames(40)
        XCTAssertEqual(tellings, count)
        XCTAssertNil(Ear.element("button.newest", in: stage.window), "a way to a list that is not there")
        stage.window.frame = frame
        try await expectSeen("with room again")
    }

    func testUnderAnotherPageNothingIsRead() async throws {
        try await open(Records.timeline(rows(0..<60)))
        let over = UIViewController()
        over.modalPresentationStyle = .fullScreen
        try XCTUnwrap(stage.window.rootViewController).present(over, animated: true)
        try await waitUntil("hidden") { self.room.calls.last == "hidden" }
        let count = tellings
        try await Task.sleep(for: .seconds(1))
        XCTAssertEqual(tellings, count)
        over.dismiss(animated: true)
        try await expectSeen("back again")
    }

    /// A page that is pushed, or pulled back half way, tells nothing on its way.
    func testAPageThatSlidesReadsNothing() async throws {
        try await open(Records.timeline(rows(0..<60)))
        let account = try XCTUnwrap(stage.app.selectedAccount)
        let way = SwipeBack()
        let page = UIHostingController(
            rootView: RoomScreen(app: stage.app, account: account, rid: RoomStage.rid)
                .environment(\.texts, stage.shown.texts))
        let stack = UINavigationController(rootViewController: UIViewController())
        stack.delegate = way
        stage.stopRecording()
        stage.window.rootViewController = stack
        try await waitUntil("hidden") { self.room.calls.last == "hidden" }
        try await stage.pause()
        stack.pushViewController(page, animated: true)
        let begun = tellings
        try await waitUntil("the page slides", timeout: 3) { page.transitionCoordinator != nil }
        while page.transitionCoordinator != nil {
            XCTAssertEqual(tellings, begun, "told while the page comes")
            try await Task.sleep(for: .milliseconds(5))
        }
        _ = try await stage.list()
        try await expectSeen("the page is there")

        let interaction = UIPercentDrivenInteractiveTransition()
        way.interaction = interaction
        stack.popViewController(animated: true)
        try await waitUntil("hidden") { self.room.calls.last == "hidden" }
        let (count, calls) = (tellings, room.calls.count)
        for step in 1...20 {
            interaction.update(CGFloat(step) / 50)
            try await Task.sleep(for: .milliseconds(20))
        }
        try room.publish(Records.timeline(rows(0..<61)))
        try await Task.sleep(for: .milliseconds(700))
        XCTAssertEqual(tellings, count, "told while the page slides")
        XCTAssertEqual(room.calls.count, calls)
        interaction.cancel()
        try await expectSeen("the swipe was given up")
        XCTAssertTrue(told.contains("60"))
    }

    /// The rooms' search is presented too, and must not hide a room that was opened from it.
    func testARoomOpenedFromTheSearchIsRead() async throws {
        stage = try await RoomStage()
        stage.app.selectedAccount?.rooms.openSearch()
        try await Task.sleep(for: .milliseconds(700))
        room = try await stage.open(Records.timeline(rows(0..<60)))
        try await expectSeen("from the search")
    }

    func testAPageThatIsGoneIsHidden() async throws {
        try await open(Records.timeline(rows(0..<60)))
        let count = tellings
        stage.app.setPath([], for: "a")
        try await waitUntil("the page is gone") { self.stage.controller == nil }
        XCTAssertEqual(tellings, count)
        XCTAssertEqual(room.calls.last, "detach")
    }
}

private final class SwipeBack: NSObject, UINavigationControllerDelegate, UIViewControllerAnimatedTransitioning {
    var interaction: UIPercentDrivenInteractiveTransition?

    func navigationController(
        _ stack: UINavigationController, animationControllerFor operation: UINavigationController.Operation,
        from: UIViewController, to: UIViewController
    ) -> (any UIViewControllerAnimatedTransitioning)? { self }

    func navigationController(
        _ stack: UINavigationController, interactionControllerFor animation: any UIViewControllerAnimatedTransitioning
    ) -> (any UIViewControllerInteractiveTransitioning)? { interaction }

    func transitionDuration(using context: (any UIViewControllerContextTransitioning)?) -> TimeInterval { 0.4 }

    func animateTransition(using context: any UIViewControllerContextTransitioning) {
        guard let to = context.view(forKey: .to), let from = context.view(forKey: .from) else { return }
        context.containerView.addSubview(to)
        to.frame = context.containerView.bounds
        from.superview?.bringSubviewToFront(from)
        UIView.animate(withDuration: 0.4, delay: 0, options: .curveLinear) {
            from.transform = CGAffineTransform(translationX: 400, y: 0)
        } completion: { _ in
            from.transform = .identity
            context.completeTransition(!context.transitionWasCancelled)
        }
    }
}
