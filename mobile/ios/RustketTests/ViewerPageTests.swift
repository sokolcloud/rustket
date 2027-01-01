import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The picture, the fingers on it, the bars and the words of the viewer.
@MainActor
final class ViewerPageTests: ViewerTestCase {
    private func atRest(_ page: ViewerPage) async throws {
        try await waitUntil("at rest") {
            page.pane.transform == .identity && page.pane.layer.animationKeys()?.isEmpty != false
                && page.pane.superview?.subviews.count { $0 is PicturePane } == 1
        }
    }

    private func panes(_ page: ViewerPage) -> [PicturePane] {
        page.pane.superview?.subviews.compactMap { $0 as? PicturePane } ?? []
    }

    // The picture

    func testTheLargeOneComesWithoutAJump() async throws {
        files.set("/large/p0", .held(done: 1, total: 10))
        try await open(rows(1), small: PictureStage.image(480, 300, .blue))
        let page = try await show("p0", isThere: false)
        let image = try XCTUnwrap(page.pane.subviews.compactMap { $0 as? UIImageView }.first)
        try await waitUntil("the small one") { page.pane.shown?.size.width == 480 }
        let small = image.convert(image.bounds, to: page.view)
        XCTAssertEqual(small.width, page.view.bounds.width, accuracy: 0.5)
        var frames: [CGRect] = []
        var wasEmpty = false
        files.set("/large/p0", Self.png(PictureStage.image(2400, 1501, .red)))
        try await waitUntil("the large one") {
            frames.append(image.convert(image.bounds, to: page.view))
            wasEmpty = wasEmpty || page.pane.isEmpty
            return page.pane.shown?.size.width == 2400
        }
        frames.append(image.convert(image.bounds, to: page.view))
        XCTAssertFalse(wasEmpty)
        for frame in frames {
            XCTAssertEqual(frame.midY, small.midY, accuracy: 1)
            XCTAssertEqual(frame.height, small.height, accuracy: 1)
        }
    }

    func testAFingerBringsTheNeighbourAndTheEndIsSoft() async throws {
        serve(3)
        try await open(rows(3))
        let page = try await show("p1")
        let width = page.view.bounds.width
        var most = 0
        try await drag(from: CGPoint(x: 330, y: 400), by: CGVector(dx: -200, dy: 0)) {
            most = max(most, panes(page).count)
        }
        XCTAssertEqual(most, 2, "no neighbour under the finger")
        XCTAssertEqual(viewer?.picture.place.message, "p2")
        try await atRest(page)
        // The end: it gives way a little and comes back.
        var furthest = CGFloat(0)
        try await drag(from: CGPoint(x: 330, y: 400), by: CGVector(dx: -300, dy: 0)) {
            furthest = max(furthest, -page.pane.transform.tx)
        }
        XCTAssertEqual(viewer?.picture.place.message, "p2")
        XCTAssertGreaterThan(furthest, 20)
        XCTAssertLessThan(furthest, width / 2)
        try await atRest(page)
        // Too short a way.
        try await drag(from: CGPoint(x: 100, y: 400), by: CGVector(dx: 60, dy: 0))
        XCTAssertEqual(viewer?.picture.place.message, "p2")
        try await atRest(page)
        try await drag(from: CGPoint(x: 60, y: 400), by: CGVector(dx: 200, dy: 0))
        XCTAssertEqual(viewer?.picture.place.message, "p1")
        try await atRest(page)
    }

    func testTheZoomStaysOnATurnedPhoneAndHoldsTheFinger() async throws {
        serve(2)
        try await open(rows(2))
        let page = try await show("p0")
        let middle = CGPoint(x: page.view.bounds.midX, y: page.view.bounds.midY)
        page.pane.doubleTapped(at: CGPoint(x: middle.x + 60, y: middle.y))
        try await waitUntil("zoomed") { page.pane.zoom.scale == 2.5 }
        let before = page.pane.zoom
        XCTAssertLessThan(before.x, -10)
        try await drag(from: middle, by: CGVector(dx: 150, dy: 0))
        XCTAssertEqual(viewer?.picture.place.message, "p0", "a zoomed picture is moved, not turned")
        XCTAssertGreaterThan(page.pane.zoom.x, before.x + 50, "it does not move")
        try await waitUntil("it lies still") { !page.pane.isDecelerating && !page.pane.isDragging }
        let zoom = page.pane.zoom
        try await stage.turn(.landscapeRight)
        XCTAssertEqual(page.pane.zoom.scale, 2.5, accuracy: 0.01)
        XCTAssertEqual(page.pane.zoomScale, 2.5, accuracy: 0.01)
        XCTAssertEqual(viewer?.picture.place.message, "p0")
        let image = try XCTUnwrap(page.pane.subviews.compactMap { $0 as? UIImageView }.first)
        // What was in the middle is there again, but for the picture's edge.
        let edge = (image.frame.width - page.view.bounds.width) / 2
        XCTAssertEqual(
            page.pane.zoom.x, min(edge, zoom.x * image.frame.width / (page.view.bounds.height * 2.5)), accuracy: 2)
        page.pane.doubleTapped(at: .zero)
        try await waitUntil("whole") { !page.pane.zoom.isZoomed }
    }

    func testWithLessMotionNothingFlies() async throws {
        serve(2)
        try await open(rows(2))
        let page = try await show("p0")
        page.reducesMotion = { true }
        page.turn(.newer)
        XCTAssertEqual(page.pane.picture.place.message, "p1")
        XCTAssertEqual(page.pane.transform, .identity)
        let moves = panes(page).flatMap { $0.layer.animationKeys() ?? [] }
        XCTAssertFalse(moves.isEmpty, "no fade")
        XCTAssertFalse(moves.contains { $0.hasPrefix("transform") || $0.hasPrefix("position") }, "it slides")
        try await atRest(page)
        XCTAssertEqual(page.pane.alpha, 1)
        // Down: it fades where the finger has left it.
        try await drag(by: CGVector(dx: 0, dy: 330))
        XCTAssertLessThan(page.pane.transform.ty, page.view.bounds.height / 2)
        try await waitGone()
    }

    // The bars

    func testATapHidesTheBarsAndShowsThem() async throws {
        serve(1)
        try await open(rows(1))
        let page = try await show("p0")
        let middle = CGPoint(x: page.view.bounds.midX, y: page.view.bounds.midY)
        try await TestFinger.tap(middle, in: stage.window)
        try await waitUntil("hidden") { !page.areBarsShown }
        XCTAssertTrue(page.prefersStatusBarHidden)
        XCTAssertNil(element("viewer.close"))
        XCTAssertNil(element("viewer.share"))
        XCTAssertNotNil(element("viewer.picture"))
        try await TestFinger.tap(middle, in: stage.window)
        try await waitUntil("shown") { page.areBarsShown }
        XCTAssertNotNil(element("viewer.close"))
        // With VoiceOver they stay, and come when it begins.
        try await TestFinger.tap(middle, in: stage.window)
        try await waitUntil("hidden") { !page.areBarsShown }
        page.needsBars = { true }
        NotificationCenter.default.post(name: UIAccessibility.voiceOverStatusDidChangeNotification, object: nil)
        try await waitUntil("shown for VoiceOver") { page.areBarsShown }
        try await TestFinger.tap(middle, in: stage.window)
        try await Task.sleep(for: .milliseconds(600))
        XCTAssertTrue(page.areBarsShown)
    }

    func testTheBarsAreDarkOverAWhitePicture() async throws {
        let white = PictureStage.image(400, 900, .white)
        files.set("/large/p", Self.png(white))
        try await open([picture("p", at: 1000, width: 400, height: 900)], small: white)
        let page = try await show("p", byEar: true)
        let bounds = page.view.bounds
        XCTAssertGreaterThan(try color(at: CGPoint(x: bounds.midX, y: bounds.midY)).green, 0.95)
        for y in [4, bounds.height - 4] {
            // White on it has a contrast of 7 to 1.
            XCTAssertLessThan(try color(at: CGPoint(x: bounds.midX, y: y)).green, 0.35)
        }
    }

    // The states

    private var saidFrame: CGRect? {
        page?.view.subviews.compactMap { $0 as? ViewerBar }.first {
            $0.layer.cornerRadius > 0 && !$0.isHidden
        }?.frame
    }

    func testAPictureThatLoadsSaysSoOnlyAfterAWhile() async throws {
        files.set("/large/p0", .held(done: 1_200_000, total: 3_000_000))
        try await open(rows(1))
        let clock = stopRests()
        try await TestFinger.tap(try place("p0"), in: stage.window)
        try await waitUntil("the page") { self.page != nil }
        XCTAssertNil(element("viewer.said"), "at once")
        clock.advance(by: ViewerPage.quiet)
        let said = try await waitElement("viewer.said")
        XCTAssertTrue(said.label.contains("MB"), "no size")
        XCTAssertNil(element("viewer.retry"))
        serve(1)
        try await waitUntil("there") { self.isThere && self.element("viewer.said") == nil }
    }

    func testAFailureHasARetryThatRests() async throws {
        files.set("/large/p0", .fails(FfiError.Timeout))
        try await open(rows(1))
        let clock = stopRests()
        let page = try await show("p0", isThere: false)
        let texts = stage.shown.texts
        let retry = try await waitElement("viewer.retry")
        XCTAssertEqual(retry.label, texts.resolve(L10n.room_timeline_retry))
        XCTAssertFalse(page.pane.isEmpty, "the small one has gone")
        let count = stage.account.downloads.count
        // One that comes in the place of another, tapped at once.
        serve(1)
        retry.activate()
        guard case .failed? = viewer?.state else { return XCTFail("it takes the tap at once") }
        XCTAssertEqual(stage.account.downloads.count, count)
        clock.advance(by: QuestionGate.delay)
        retry.activate()
        try await waitUntil("asked again") { self.isThere }
        XCTAssertNil(element("viewer.retry"))
    }

    func testWhatCanNotBeShownIsSaidAndCanBeShared() async throws {
        files.set("/large/p0", .bytes(Data("no picture".utf8), "image/png"))
        try await open(rows(1) + [picture("big", at: 9_000_000, size: 100 << 20)])
        let texts = stage.shown.texts
        for (id, words) in [
            ("p0", L10n.mobile_viewer_not_a_picture), ("big", L10n.mobile_refusal_file_too_large),
        ] {
            try await show(id, isThere: false, byEar: true)
            let said = try await waitElement("viewer.said")
            XCTAssertEqual(said.label, texts.resolve(words))
            XCTAssertNil(element("viewer.retry"))
            let share = try XCTUnwrap(element("viewer.share"))
            XCTAssertFalse(share.object.accessibilityTraits.contains(.notEnabled))
            page?.accessibilityPerformEscape()
            try await waitGone()
        }
    }

    func testAGonePictureStaysAndSaysSo() async throws {
        serve(2)
        try await open(rows(2))
        let page = try await show("p1")
        try await stage.publish(Records.timeline(rows(1), version: 8), in: room)
        let said = try await waitElement("viewer.said")
        XCTAssertEqual(said.label, stage.shown.texts.resolve(L10n.room_timeline_image_gone))
        XCTAssertEqual(page.pane.picture.place.message, "p1")
        XCTAssertTrue(try XCTUnwrap(element("viewer.share")).object.accessibilityTraits.contains(.notEnabled))
    }

    func testAnOlderPageIsWaitedForAndAFailedOneAskedForAgain() async throws {
        serve(3)
        try await open(rows(2), more: true)
        let page = try await show("p0")
        page.turn(.older)
        try await waitUntil("a page is asked for") { self.room.calls.contains("older") }
        try await stage.publish(Records.timeline(rows(2), more: true, loading: true, version: 7), in: room)
        try await waitElement("viewer.older")
        XCTAssertEqual(viewer?.picture.place.message, "p0")
        try await stage.publish(
            Records.timeline(
                rows(2), more: true, error: ErrorInfo(kind: .network, reason: nil), version: 8), in: room)
        let retry = try await waitElement("viewer.older.retry")
        try await Task.sleep(for: QuestionGate.delay)
        retry.activate()
        files.set("/large/p-1", Self.png(Self.red))
        try await stage.publish(Records.timeline(rows(3, from: -1), version: 9), in: room)
        try await waitUntil("the step is made") { page.pane.picture.place.message == "p-1" }
        try await waitUntil("nothing is said") { self.element("viewer.older") == nil }
    }

    /// At the largest text, upright and turned, in the longest language.
    func testTheWordsLieBetweenTheBars() async throws {
        files.set("/large/p0", .fails(FfiError.Timeout))
        let long = String(repeating: "a long name ", count: 12) + ".png"
        try await open(
            [picture("p0", at: 1000, name: long)], .es, size: .accessibilityExtraExtraExtraLarge)
        let page = try await show("p0", isThere: false)
        try await waitElement("viewer.retry")
        for turned in [false, true] {
            if turned { try await stage.turn(.landscapeRight) }
            let bars = page.view.subviews.compactMap { $0 as? ViewerBar }
            let (top, said, bottom) = (bars[0].frame, bars[1].frame, bars[2].frame)
            XCTAssertLessThanOrEqual(top.maxY, said.minY)
            XCTAssertLessThanOrEqual(said.maxY, bottom.minY)
            XCTAssertGreaterThanOrEqual(said.height, 100)
            XCTAssertLessThanOrEqual(top.height, page.view.bounds.height * 0.4 + 1)
            let close = try XCTUnwrap(element("viewer.close")).object.accessibilityFrame
            XCTAssertTrue(top.insetBy(dx: -1, dy: -1).contains(close))
            XCTAssertGreaterThanOrEqual(min(close.width, close.height), 44)
        }
    }

    /// An older page and the picture before it are both on their way.
    func testBothThatLoadAreSaid() async throws {
        serve(2)
        files.set("/large/p0", .held(done: 0, total: 0))
        try await open(rows(2), more: true)
        let page = try await show("p1")
        page.turn(.older)
        try await stage.publish(Records.timeline(rows(2), more: true, loading: true, version: 7), in: room)
        try await waitElement("viewer.older")
        try await waitElement("viewer.said")
        serve(1)
        try await waitUntil("the picture alone") { self.isThere && self.element("viewer.said") == nil }
        XCTAssertNotNil(element("viewer.older"))
    }

    /// Without a picture the sign for one stands in the middle of the page, wherever the pane was scrolled to.
    func testTheSignStandsInTheMiddle() async throws {
        serve(1)
        try await open(rows(1))
        let gate = Gate()
        defer { gate.open() }
        stage.account.onAsset { _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        files.set("/large/late", .held(done: 0, total: 0))
        try await stage.publish(
            Records.timeline(rows(1) + [picture("late", at: 5_000_000)], version: 6), in: room)
        try await stage.frames(30)
        let page = try await show("late", isThere: false)
        func expectMiddle(_ what: String, line: UInt = #line) throws {
            let sign = try XCTUnwrap(page.pane.subviews.compactMap { $0 as? UIImageView }.last)
            let place = sign.convert(CGPoint(x: sign.bounds.midX, y: sign.bounds.midY), to: page.view)
            XCTAssertFalse(sign.isHidden, what, line: line)
            XCTAssertEqual(place.x, page.view.bounds.midX, accuracy: 0.5, what, line: line)
            XCTAssertEqual(place.y, page.view.bounds.midY, accuracy: 0.5, what, line: line)
        }
        try await waitElement("viewer.said")
        try expectMiddle("on its way")
        try await stage.turn(.landscapeRight)
        try expectMiddle("on its way, turned")
        files.set("/large/late", .fails(FfiError.Timeout))
        try await waitElement("viewer.retry")
        try expectMiddle("failed, turned")
        try await stage.turn(.portrait)
        try expectMiddle("failed")
        page.turn(.older)
        try await waitUntil("there") { self.isThere }
        try await atRest(page)
        page.pane.doubleTapped(at: .zero)
        try await waitUntil("zoomed") { page.pane.zoom.isZoomed }
        page.pane.show(nil, of: page.pane.picture)
        page.pane.layoutIfNeeded()
        try expectMiddle("a zoomed one that has gone")
    }

    /// On a turned phone at the largest text two sentences have no room: that of the picture is whole, since a part of it
    /// can say the opposite, and the way to ask for the older messages again is there.
    func testWhatThePictureSaysIsWhole() async throws {
        for language in [TextLanguage.ru, .th] {
            for isGone in [false, true] {
                files.set("/large/p0", .bytes(Data("no picture".utf8), "image/png"))
                try await open(rows(2), language, size: .accessibilityExtraExtraExtraLarge, more: true)
                // At this size it is not on screen.
                XCTAssertTrue(model.openPicture(FilePlace(message: "p0", number: 0)))
                try await waitUntil("the viewer") { self.isUp }
                try await stage.turn(.landscapeRight)
                page?.turn(.older)
                try await waitUntil("a page is asked for") { self.room.calls.contains("older") }
                let left = rows(2).filter { !isGone || $0.id != "p0" }
                let error = ErrorInfo(kind: .network, reason: nil)
                // It lies in the loaded part of the history.
                let timeline = Records.timeline(left, more: true, error: error, version: 8, from: 1)
                try await stage.publish(timeline, in: room)
                let words = isGone ? L10n.room_timeline_image_gone : L10n.mobile_viewer_not_a_picture
                let what = "\(language), gone \(isGone)"
                try await waitUntil("said, \(what)") {
                    self.element("viewer.said")?.label == self.stage.shown.texts.resolve(words)
                }
                try await waitElement("viewer.older.retry")
                try await stage.frames(5)
                XCTAssertTrue(try isWhole("viewer.said", inBar: 1), "the sentence is cut, \(what)")
                XCTAssertTrue(try isWhole("viewer.older.retry", inBar: 1), "no way to ask again, \(what)")
                let retry = try XCTUnwrap(element("viewer.older.retry"))
                XCTAssertGreaterThanOrEqual(retry.object.accessibilityFrame.height, 44)
                if #available(iOS 18, *) {
                    for id in ["viewer.close", "viewer.said", "viewer.older.retry", "viewer.share"] {
                        XCTAssertEqual(try found(at: id), id, what)
                    }
                }
                let picture = try XCTUnwrap(element("viewer.picture")).object.accessibilityFrame
                XCTAssertGreaterThanOrEqual(picture.height, 44, "no finger finds the picture, \(what)")
                XCTAssertTrue(retry.label.hasSuffix(stage.shown.texts.resolve(L10n.room_timeline_retry)))
                try await stage.close()
                stage = nil
            }
        }
    }

    /// Where not even that has room it scrolls, between two buttons that stay.
    func testWhatHasNoRoomScrolls() async throws {
        files.set("/large/p0", .fails(FfiError.Tls(reason: "x")))
        try await open(rows(1), .ru, size: .accessibilityExtraExtraExtraLarge, more: true)
        let page = try await show("p0", isThere: false, byEar: true)
        try await stage.turn(.landscapeRight)
        try await stage.publish(
            Records.timeline(
                rows(1), more: true, error: ErrorInfo(kind: .network, reason: nil), version: 8), in: room)
        try await waitElement("viewer.older.retry")
        try await waitElement("viewer.said")
        try await stage.frames(5)
        XCTAssertTrue(try isWhole("viewer.older.retry", inBar: 1))
        XCTAssertTrue(try isWhole("viewer.close", inBar: 0))
        XCTAssertFalse(try isWhole("viewer.said", inBar: 1), "it has room: nothing is tried here")
        func scroll(_ view: UIView) -> UIScrollView? {
            view as? UIScrollView ?? view.subviews.lazy.compactMap(scroll).first
        }
        let bar = page.view.subviews.compactMap { $0 as? ViewerBar }[1]
        let list = try XCTUnwrap(scroll(bar), "it is cut and does not scroll")
        XCTAssertGreaterThan(list.contentSize.height, list.bounds.height)
    }

    func testTheRingStandsInItsLine() async throws {
        serve(1)
        try await open(rows(1), more: true)
        let page = try await show("p0")
        page.turn(.older)
        try await stage.publish(Records.timeline(rows(1), more: true, loading: true, version: 7), in: room)
        try await waitElement("viewer.older")
        func ring(_ view: UIView) -> UIActivityIndicatorView? {
            view as? UIActivityIndicatorView ?? view.subviews.lazy.compactMap(ring).first
        }
        let bar = page.view.subviews.compactMap { $0 as? ViewerBar }[1]
        try await waitUntil("a ring") { ring(bar) != nil }
        // Until the bar lies where it stays.
        try await stage.frames(10)
        let found = try XCTUnwrap(ring(bar))
        // Of the ring and the words: one line is as high as a ring, unless they stand askew.
        let line = try XCTUnwrap(element("viewer.older")).object.accessibilityFrame
        XCTAssertEqual(found.convert(found.bounds, to: nil).midY, line.midY, accuracy: 1)
        XCTAssertEqual(line.height, found.bounds.height, accuracy: 1.5)
    }

    // By ear and by keys

    /// A finger of VoiceOver on a button finds that, and beside all of them the picture.
    func testAFingerFindsWhatItLiesOn() async throws {
        files.set("/large/p0", .fails(FfiError.Timeout))
        try await open(rows(1))
        let page = try await show("p0", isThere: false)
        try await waitElement("viewer.retry")
        guard #available(iOS 18, *) else { throw XCTSkip("the system has no such question") }
        for id in ["viewer.close", "viewer.title", "viewer.said", "viewer.retry", "viewer.share", "viewer.picture"] {
            XCTAssertEqual(try found(at: id), id)
        }
        XCTAssertEqual(Ear.elements(page.view).first?.id, "viewer.picture", "it is not the first any more")
        let close = try XCTUnwrap(element("viewer.close")).object.accessibilityFrame
        try await TestFinger.tap(CGPoint(x: page.view.bounds.midX, y: 300), in: stage.window)
        try await waitUntil("hidden") { !page.areBarsShown }
        XCTAssertEqual(found(CGPoint(x: close.midX, y: close.midY)), "viewer.picture")
    }

    func testThePictureIsOneElementWithItsActions() async throws {
        serve(3)
        try await open(rows(3))
        var told: [String] = []
        Say.told = { told.append($0) }
        let page = try await show("p1")
        let texts = stage.shown.texts
        let picture = try XCTUnwrap(Ear.elements(page.view).first)
        XCTAssertEqual(picture.id, "viewer.picture")
        XCTAssertTrue(picture.label.hasPrefix(texts.resolve(L10n.preview_image)))
        XCTAssertTrue(picture.label.contains("p1.png"))
        XCTAssertTrue(picture.object.accessibilityTraits.contains(.adjustable))
        func value() -> String { picture.object.accessibilityValue ?? "" }
        try await waitUntil("its place") { value().hasPrefix("2 of 3") }
        XCTAssertEqual(
            picture.actions.map(\.name),
            [L10n.room_timeline_image_previous, L10n.room_timeline_image_next].map(texts.resolve))
        for _ in 0..<3 { picture.object.accessibilityIncrement() }
        try await waitUntil("larger") { value().contains("2.5") }
        XCTAssertEqual(picture.actions.count, 4, "to the sides, but the picture is not high enough for more")
        picture.object.accessibilityDecrement()
        try await waitUntil("smaller") { value().contains("2×") }
        XCTAssertEqual(told, [], "nothing of this is told")
        try XCTUnwrap(picture.actions.first { $0.name == texts.resolve(L10n.room_timeline_image_next) }).act()
        try await waitUntil("told") { !told.isEmpty }
        try await waitUntil("there") { self.isThere }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(told, ["p2.png, 3 of 3"])
        try await stage.publish(Records.timeline(rows(2), version: 8), in: room)
        try await waitUntil("told") { told.count == 2 }
        XCTAssertEqual(told.last, texts.resolve(L10n.room_timeline_image_gone))
        try await waitUntil("said") { value().contains(texts.resolve(L10n.room_timeline_image_gone)) }
        XCTAssertEqual(told.count, 2)
    }

    func testTheKeysOfAKeyboard() async throws {
        serve(3)
        try await open(rows(3))
        let page = try await show("p1")
        func press(_ input: String) throws {
            let key = try XCTUnwrap(page.keyCommands?.first { $0.input == input })
            XCTAssertTrue(key.wantsPriorityOverSystemBehavior)
            page.perform(try XCTUnwrap(key.action))
        }
        try press(UIKeyCommand.inputLeftArrow)
        XCTAssertEqual(viewer?.picture.place.message, "p0")
        try press(UIKeyCommand.inputRightArrow)
        try press(UIKeyCommand.inputRightArrow)
        XCTAssertEqual(viewer?.picture.place.message, "p2")
        try press(UIKeyCommand.inputEscape)
        try await waitGone()
    }

    // What is left

    /// The system's warning, and the background: the row's small picture stays.
    func testAWarningAndTheBackgroundTakeTheLargePicture() async throws {
        files.set("/large/p0", Self.png(PictureStage.image(2400, 1500, .red)))
        try await open(rows(1))
        let page = try await show("p0")
        try await waitUntil("the large one") { page.pane.shown?.size.width == 2400 }
        NotificationCenter.default.post(
            name: UIApplication.didReceiveMemoryWarningNotification, object: UIApplication.shared)
        try await waitUntil("the small one") { page.pane.shown?.size.width == 480 }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(page.pane.shown?.size.width, 480, "it comes back by itself")
        // The person does something.
        page.pane.doubleTapped(at: .zero)
        viewer?.stays()
        try await waitUntil("the large one again") { page.pane.shown?.size.width == 2400 }
        stage.app.scene(.background)
        try await waitUntil("the small one") { page.pane.shown?.size.width == 480 }
        stage.app.scene(.active)
        try await waitUntil("and back") { page.pane.shown?.size.width == 2400 }
    }

    func testTenStepsHoldTwoPicturesAndNothingStays() async throws {
        serve(11)
        try await open(rows(11))
        weak var gone: ViewerPage?
        weak var pane: PicturePane?
        try await {
            let page = try await show("p10")
            gone = page
            var images: [Weak] = []
            for _ in 0..<10 {
                images.append(Weak(page.pane.shown))
                page.turn(.older)
                try await waitUntil("there") { self.isThere }
            }
            XCTAssertEqual(viewer?.picture.place.message, "p0")
            try await atRest(page)
            pane = page.pane
            try await waitUntil("the large ones have gone") { images.count { $0.one != nil } <= 1 }
            page.accessibilityPerformEscape()
        }()
        try await waitGone()
        try await waitUntil("the page has gone") { gone == nil && pane == nil }
    }

    private struct Weak {
        weak var one: UIImage?
        init(_ one: UIImage?) { self.one = one }
    }
}
