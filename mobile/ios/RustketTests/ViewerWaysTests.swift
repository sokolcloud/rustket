import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Whatever its finger does, it goes down.
private final class DownwardPan: UIPanGestureRecognizer {
    override func velocity(in view: UIView?) -> CGPoint { CGPoint(x: 0, y: 900) }
}

/// The ways into the viewer and out of it, and what they leave behind.
@MainActor
final class ViewerWaysTests: ViewerTestCase {
    func testATapOpensThePictureAndCloseClosesIt() async throws {
        serve(3)
        try await open(rows(3))
        let page = try await show("p2")
        XCTAssertEqual(viewer?.picture.place, FilePlace(message: "p2", number: 0))
        XCTAssertEqual(page.modalPresentationStyle, .overFullScreen)
        XCTAssertEqual(page.traitCollection.userInterfaceStyle, .dark)
        XCTAssertEqual(page.preferredStatusBarStyle, .lightContent)
        XCTAssertTrue(page.view.accessibilityViewIsModal)
        XCTAssertTrue(model.isCovered)
        try await hit("viewer.close")
        try await waitGone()
        XCTAssertFalse(model.isCovered)
        // And once more: nothing of the first one is left.
        try await show("p1")
        XCTAssertEqual(viewer?.picture.place.message, "p1")
    }

    func testAPictureOpensWhileItsSmallOneLoads() async throws {
        serve(1)
        files.set("/large/p0", .held(done: 0, total: 0))
        try await open(rows(1))
        let gate = Gate()
        defer { gate.open() }
        stage.account.onAsset { _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        try await stage.publish(
            Records.timeline(rows(1) + [picture("late", at: 5_000_000)], version: 6), in: room)
        files.set("/large/late", .held(done: 0, total: 0))
        try await stage.frames(30)
        let page = try await show("late", isThere: false)
        XCTAssertEqual(viewer?.picture.place.message, "late")
        XCTAssertTrue(page.pane.isEmpty)
    }

    func testTwoQuickTapsOpenOneViewer() async throws {
        serve(2)
        try await open(rows(2))
        let places = [try place("p1"), try place("p0")]
        for place in places { try await TestFinger.tap(place, in: stage.window) }
        try await waitUntil("the viewer") { self.isUp }
        XCTAssertEqual(presented.count, 1)
        XCTAssertEqual(viewer?.picture.place.message, "p1")
        page?.accessibilityPerformEscape()
        try await waitGone()
        // Before the page of the first one is there.
        let acts = try XCTUnwrap(stage.controller).drawing.acts
        for id in ["p1", "p0"] { acts.openPicture(FilePlace(message: id, number: 0)) }
        XCTAssertEqual(viewer?.picture.place.message, "p1")
        try await waitUntil("the viewer") { self.isUp }
        XCTAssertEqual(presented.count, 1)
        page?.accessibilityPerformEscape()
        try await waitGone()
    }

    /// Whatever ends the page under it ends it, and nothing lies over what is shown then.
    func testWhateverTakesTheRoomTakesTheViewer() async throws {
        let ways: [(String, (ViewerWaysTests) async throws -> Void)] = [
            ("another room", { $0.stage.app.navigator.path = HomePath(server: "a", places: [.room(rid: "random")]) }),
            ("closeOver", { $0.model.closeOver() }),
            (
                "a sign-out",
                {
                    $0.stage.account.set(Records.state(900, id: "a", phase: .signedOut(reason: nil)))
                    try $0.stage.account.publish()
                }
            ),
            ("back", { $0.stage.app.setPath([], for: "a") }),
        ]
        for (what, way) in ways {
            for early in [false, true] {
                serve(1)
                try await open(rows(1))
                let model = model
                if early {
                    // While it is still on its way.
                    try await TestFinger.tap(try place("p0"), in: stage.window)
                } else {
                    try await show("p0")
                }
                try await way(self)
                try await waitUntil("\(what), early \(early): the viewer has gone") {
                    model.viewer == nil && self.presented.isEmpty
                }
                try await Task.sleep(for: .milliseconds(300))
                XCTAssertTrue(presented.isEmpty, what)
                try await stage.close()
                stage = nil
            }
        }
    }

    func testUnderItNothingIsReadAndTheListStays() async throws {
        serve(8)
        try await open(rows(8), more: true)
        let list = try XCTUnwrap(stage.controller?.view as? UICollectionView)
        try await stage.list()
        // Not at its end: there it would go on with what comes.
        list.contentOffset.y -= 500
        try await stage.frames(30)
        let id = try XCTUnwrap((0..<8).map { "p\($0)" }.last { ((try? place($0))?.y ?? 0) < 600 && isInSight($0) })
        try await show(id)
        try await waitUntil("hidden") { self.room.calls.last == "hidden" }
        let before = try stage.now().lines["m:\(id)"]
        let told = room.calls.count { $0.hasPrefix("shown ") }
        // An older page and a new message.
        let more = rows(1, from: -2) + rows(8) + [Records.message("new", at: 9_000_000)]
        try await stage.publish(Records.timeline(more, version: 9), in: room)
        try await stage.frames(30)
        XCTAssertEqual(room.calls.count { $0.hasPrefix("shown ") }, told)
        let after = try stage.now().lines["m:\(id)"]
        XCTAssertEqual(try XCTUnwrap(before).lowerBound, try XCTUnwrap(after).lowerBound, accuracy: 1)
        page?.accessibilityPerformEscape()
        try await waitGone()
        try await waitUntil("shown again") { self.room.calls.last?.hasPrefix("shown") == true }
    }

    func testTheKeyboardComesBackOnlyIfItWasThere() async throws {
        for was in [true, false] {
            serve(2)
            try await open(rows(2))
            if was { try await stage.openKeyboard() }
            let field = try XCTUnwrap(stage.page).field
            // A made tap finds no row beside a keyboard.
            try await openByEar("p1")
            try await waitUntil("no keyboard") { !field.isFirstResponder }
            page?.accessibilityPerformEscape()
            try await waitGone()
            if was {
                try await waitUntil("the keyboard") { field.isFirstResponder }
            } else {
                try await Task.sleep(for: .milliseconds(300))
                XCTAssertFalse(field.isFirstResponder)
            }
            try await stage.close()
            stage = nil
        }
    }

    func testByEarARowOpensItsPicturesAndStandsThereAgain() async throws {
        serve(2)
        try await open(rows(2))
        try await openByEar("p1")
        XCTAssertEqual(viewer?.picture.place.message, "p1")
        var stood: [UIView] = []
        Say.heard = { stood.append($0) }
        page?.accessibilityPerformEscape()
        try await waitGone()
        let cell = try XCTUnwrap(stage.controller?.cell("m:p1"))
        try await waitUntil("VoiceOver is back") { stood.contains { $0 === cell } }
    }

    /// The last picture seen when its row is in sight, else the one it came from.
    func testVoiceOverComesBackToTheLastPictureSeen() async throws {
        for (count, steps, back) in [(3, 1, "p1"), (12, 11, "p11")] {
            serve(count)
            try await open(rows(count))
            try await openByEar("p\(count - 1)")
            let page = try XCTUnwrap(page)
            for _ in 0..<steps { page.turn(.older) }
            let last = try XCTUnwrap(viewer?.picture.place.message)
            XCTAssertEqual(isInSight(last), last == back)
            var stood: [UIView] = []
            Say.heard = { stood.append($0) }
            page.accessibilityPerformEscape()
            try await waitGone()
            let cell = try XCTUnwrap(stage.controller?.cell("m:\(back)"))
            try await waitUntil("VoiceOver is back") { stood.last === cell }
            Say.heard = nil
            try await stage.close()
            stage = nil
        }
    }

    func testADragDownShowsTheRoomAndCloses() async throws {
        serve(1)
        try await open(rows(1))
        let page = try await show("p0")
        let corner = CGPoint(x: stage.window.bounds.midX, y: stage.window.bounds.height * 0.2)
        let dark = try color(at: corner)
        XCTAssertLessThan(dark.green, 0.1)
        var brightest = CGFloat(0)
        try await drag(by: CGVector(dx: 0, dy: 60)) { brightest = max(brightest, 1) }
        try await waitUntil("back") { page.pane.transform == .identity }
        XCTAssertNotNil(viewer, "a short one closes nothing")
        brightest = 0
        try await drag(by: CGVector(dx: 0, dy: 330)) { brightest = max(brightest, try self.color(at: corner).green) }
        XCTAssertGreaterThan(brightest, 0.3, "the room does not come to light")
        try await waitGone()
    }

    /// Neither a key nor another finger holds a picture that is on its way out.
    func testNothingTurnsAPictureThatLeaves() async throws {
        serve(2)
        try await open(rows(2))
        let page = try await show("p1")
        let pane = page.pane
        let pan = try XCTUnwrap(page.view.gestureRecognizers?.first { type(of: $0) == UIPanGestureRecognizer.self })
        object_setClass(pan, DownwardPan.self)
        XCTAssertTrue(page.gestureRecognizerShouldBegin(pan))
        try await drag(by: CGVector(dx: 0, dy: 330))
        XCTAssertNil(viewer)
        XCTAssertFalse(page.gestureRecognizerShouldBegin(pan))
        let away = pane.transform.ty
        XCTAssertGreaterThan(away, page.view.bounds.height)
        page.turn(.older)
        XCTAssertTrue(page.pane === pane, "it turns")
        XCTAssertEqual(pane.transform.ty, away)
        try await waitGone()
    }
}
