import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A room that comes back from its thread, or a thread that comes over its room, while a keyboard is open: it belongs
/// to the page that goes, and its place says nothing of the one that comes. Each page is looked at in every frame. No
/// failure names a message.
final class RoomSlideTests: RoomReadingTestCase {
    /// How a page stands in one frame.
    private struct Shot {
        let isMoving: Bool
        let composer: CGFloat
        /// The button that hides the keyboard.
        let hasButton: Bool
        let lines: [String: CGFloat]
    }

    @MainActor
    private final class Watch: NSObject {
        private var link: CADisplayLink?
        private let page: WritingController
        /// The page that goes has no transition of its own.
        private let pages: UINavigationController?
        private(set) var shots: [Shot] = []

        init(_ page: WritingController, _ pages: UINavigationController?) {
            (self.page, self.pages) = (page, pages)
            super.init()
            let link = CADisplayLink(target: self, selector: #selector(frameCame))
            link.add(to: .main, forMode: .common)
            self.link = link
        }

        func stop() { link?.invalidate() }

        @objc private func frameCame() {
            guard page.viewIfLoaded?.window != nil else { return }
            shots.append(Self.shot(page, isMoving: pages?.transitionCoordinator != nil))
        }

        static func shot(_ page: WritingController, isMoving: Bool = false) -> Shot {
            func seen(_ layer: CALayer) -> CALayer { layer.presentation() ?? layer }
            var lines: [String: CGFloat] = [:]
            if let timeline = page.timeline, let list = timeline.view as? UICollectionView {
                let lift = list.superview.map { seen($0.layer).sublayerTransform.m42 } ?? 0
                for cell in list.visibleCells {
                    guard let path = list.indexPath(for: cell) else { continue }
                    lines["\(path.item)"] = seen(cell.layer).frame.minY - seen(list.layer).bounds.minY + lift
                }
            }
            return Shot(
                isMoving: isMoving, composer: seen(page.composer.layer).frame.minY,
                hasButton: !page.hideButton.isHidden, lines: lines)
        }
    }

    /// The finger has the page a third of the way out, and rests there.
    private static let half = [2.0, 6, 12, 20, 30, 40, 55, 70, 85, 100, 110, 120] + Array(repeating: 121.0, count: 30)
    private static let out = half + [160, 200, 250, 290, 330]
    private static let givenUp = half + [110, 100, 85, 70, 55, 40, 30, 20, 10, 6, 4]

    private var watches: [Watch] = []

    override func tearDown() async throws {
        for watch in watches { watch.stop() }
        stage?.window.endEditing(true)
        try await super.tearDown()
        watches = []
    }

    private func watch(_ page: WritingController) -> Watch {
        watches.append(Watch(page, pages))
        return watches[watches.count - 1]
    }

    private var pages: UINavigationController {
        func stack(_ from: UIViewController) -> UINavigationController? {
            from as? UINavigationController ?? from.children.lazy.compactMap(stack).first
        }
        return stack(stage.window.rootViewController!)!
    }

    private func still() async throws {
        try await waitUntil("nothing slides") { self.pages.transitionCoordinator == nil }
        // Longer than a keyboard needs that comes or goes late.
        try await Task.sleep(for: .milliseconds(700))
    }

    /// A room of forty messages, the last one with a thread; `inMiddle`: away from its end.
    private func openRoom(inMiddle: Bool = false) async throws -> WritingController {
        let first = Records.message(
            "p", at: 40_000, body: RowRecords.plain("the first message"), thread: Records.summary(3))
        try await open(Records.timeline(rows(0..<40) + [first], version: 3))
        let page = try XCTUnwrap(stage.page)
        page.field.keyboardType = .asciiCapable
        if inMiddle {
            controller.scrollViewWillBeginDragging(list)
            list.contentOffset.y -= 400
            letGo()
            try await rest()
        }
        return page
    }

    /// `watched`: from its first frame on.
    private func openThread(over old: WritingController, watched: Bool = false) async throws -> WritingController {
        controller.drawing.acts.openThread("p", 40_000)
        try await waitUntil("the thread's page") { self.stage.page.map { $0 !== old } ?? false }
        let page = try XCTUnwrap(stage.page)
        if watched { _ = watch(page) }
        try await waitUntil("the thread") {
            self.stage.model?.chat.thread == "p" && self.stage.model?.phase == .open
                && self.pages.viewControllers.count == 3 && self.pages.transitionCoordinator == nil
        }
        let room = try XCTUnwrap(stage.account.opened.last { $0.tmid() == "p" })
        let parent = Records.message("p", at: 40_000, body: RowRecords.plain("the first message"))
        let thread = Records.thread(
            "p", parent: parent, error: nil, replies: 3, following: .notFollowing, also: false)
        let replies = (0..<3).map {
            Records.message("a\($0)", at: Int64(41 + $0) * 1000, body: RowRecords.plain("reply \($0)"), tmid: "p")
        }
        try await stage.publish(Records.timeline(replies, version: 20, thread: thread), in: room)
        page.field.keyboardType = .asciiCapable
        return page
    }

    /// The way back; nil: by the button.
    private func goBack(_ finger: [Double]?) async throws {
        if let finger {
            // A made touch is now and then lost before any recognizer has it: nothing has slid then.
            for _ in 1...3 {
                try await TestFinger.drag(finger.map { CGPoint(x: $0, y: 300) }, in: stage.window)
                if watches.last?.shots.contains(where: \.isMoving) != false { break }
            }
        } else {
            pages.popViewController(animated: true)
        }
        try await still()
    }

    /// A slow Mac can build a new page for as long as it slides, and draws one frame of it or none. Where none was seen, it
    /// is made again with another stage.
    private func untilSeen(_ what: String, line: UInt = #line, _ slide: () async throws -> Watch) async throws {
        for turn in 1...3 {
            let watch = try await slide()
            watch.stop()
            if watch.shots.contains(where: \.isMoving) { return }
            print("slide: \(what): no frame of it was seen, turn \(turn)")
            stage.window.endEditing(true)
            try await still()
            try await stage.close()
            stage = nil
        }
        XCTFail("\(what): no frame of three slides was seen", line: line)
    }

    private func isKeyboardUp(_ page: WritingController) -> Bool {
        page.view.keyboardLayoutGuide.layoutFrame.height > page.view.safeAreaInsets.bottom + 100
    }

    /// In every frame it stands as it does now, with or without a keyboard.
    private func expectStill(
        _ watch: Watch, _ page: WritingController, isUp: Bool, _ what: String, line: UInt = #line
    ) {
        let end = Watch.shot(page)
        let lowest = page.view.bounds.height - page.view.safeAreaInsets.bottom - page.composer.bounds.height
        if isUp {
            XCTAssertLessThan(end.composer, lowest - 100, "\(what): not above the keyboard", line: line)
        } else {
            XCTAssertEqual(end.composer, lowest, accuracy: 0.5, "\(what): not at the lower edge", line: line)
        }
        XCTAssertEqual(end.hasButton, isUp, "\(what): the button at the end", line: line)
        let shots = watch.shots
        XCTAssertTrue(shots.contains(where: \.isMoving), "\(what): no frame of the slide was seen", line: line)
        let off = shots.map { abs($0.composer - end.composer) }.max() ?? 0
        XCTAssertLessThan(off, 0.6, "\(what): the composer was elsewhere", line: line)
        XCTAssertEqual(shots.count { $0.hasButton != isUp }, 0, "\(what): frames with another button", line: line)
        let ways = shots.flatMap { shot in
            shot.lines.compactMap { id, place in end.lines[id].map { abs($0 - place) } }
        }
        XCTAssertGreaterThan(ways.count, shots.count, "\(what): too few lines", line: line)
        XCTAssertLessThan(ways.max() ?? 0, 0.6, "\(what): the lines have moved", line: line)
    }

    func testTheRoomThatComesBackStandsAsWithoutAKeyboard() async throws {
        for (finger, what) in [(nil, "the button"), (Self.out, "a finger")] {
            for inMiddle in [false, true] {
                let what = "\(what), \(inMiddle ? "in the middle" : "at the end")"
                let room = try await openRoom(inMiddle: inMiddle)
                let before = Watch.shot(room)
                let thread = try await openThread(over: room)
                try await stage.openKeyboard()
                let watch = watch(room)
                try await goBack(finger)
                watch.stop()
                XCTAssertTrue(stage.page === room && !thread.field.isFirstResponder, what)
                XCTAssertFalse(room.isApart, what)
                expectStill(watch, room, isUp: false, what)
                let now = Watch.shot(room).lines
                for (id, place) in before.lines {
                    XCTAssertEqual(now[id] ?? .nan, place, accuracy: 1, "\(what): not where it was left")
                }
                // From here on it follows the keyboard as ever.
                try await stage.openKeyboard()
                XCTAssertTrue(Watch.shot(room).hasButton, what)
                XCTAssertEqual(
                    room.composer.frame.maxY, room.view.keyboardLayoutGuide.layoutFrame.minY, accuracy: 0.5, what)
                stage.window.endEditing(true)
                try await still()
                try await stage.close()
                stage = nil
            }
        }
    }

    /// The thread keeps keyboard, text and place, and the room comes back as well the next time.
    func testAWayBackThatIsGivenUp() async throws {
        let room = try await openRoom()
        let thread = try await openThread(over: room)
        try await stage.openKeyboard()
        thread.field.insertText("half a text")
        try await still()
        let (below, above) = (watch(room), watch(thread))
        try await goBack(Self.givenUp)
        XCTAssertTrue(stage.page === thread, "the thread is gone")
        XCTAssertTrue(thread.field.isFirstResponder, "the field has lost the keyboard")
        XCTAssertTrue(isKeyboardUp(thread), "the keyboard is down")
        XCTAssertTrue(thread.field.text == "half a text")
        expectStill(above, thread, isUp: true, "the thread")
        let composer = Set(below.shots.map { $0.composer.rounded() })
        XCTAssertEqual(composer.count, 1, "the room behind it has moved")
        XCTAssertFalse(below.shots.contains { $0.hasButton }, "the room behind it takes the keyboard for its own")
        let watch = watch(room)
        try await goBack(nil)
        expectStill(watch, room, isUp: false, "the next time")
    }

    /// UIKit gives it back the focus that it had: the keyboard is the room's from the first frame on.
    func testARoomWhoseFieldGetsTheKeyboardBackStandsOnIt() async throws {
        for finger in [nil, Self.out] {
            for isUsed in [false, true] {
                let what = "\(finger == nil ? "the button" : "a finger"), \(isUsed ? "used" : "not used") in the thread"
                let room = try await openRoom()
                try await stage.openKeyboard()
                let thread = try await openThread(over: room)
                if isUsed { try await stage.openKeyboard() }
                XCTAssertEqual(thread.field.isFirstResponder, isUsed, what)
                let watch = watch(room)
                try await goBack(finger)
                watch.stop()
                XCTAssertTrue(room.field.isFirstResponder && isKeyboardUp(room), what)
                expectStill(watch, room, isUp: true, what)
                stage.window.endEditing(true)
                try await still()
                try await stage.close()
                stage = nil
            }
        }
    }

    /// The other way the guide says at once that no keyboard is there: over a room, and over the list's search.
    func testAPageThatComesOverAKeyboardStandsBelow() async throws {
        try await untilSeen("over a room") {
            let room = try await openRoom()
            try await stage.openKeyboard()
            let thread = try await openThread(over: room, watched: true)
            try await still()
            let watch = try XCTUnwrap(watches.last)
            let end = Watch.shot(thread)
            XCTAssertFalse(watch.shots.contains { $0.hasButton } || end.hasButton || thread.isApart)
            // The box over its field comes with the thread's first answer.
            let lowest = thread.view.bounds.height - thread.view.safeAreaInsets.bottom - 160
            XCTAssertGreaterThan(watch.shots.map(\.composer).min() ?? 0, lowest, "at the height of a keyboard")
            return watch
        }
    }

    func testARoomThatIsOpenedFromTheSearchStandsBelow() async throws {
        func field(_ view: UIView) -> UISearchTextField? {
            view as? UISearchTextField ?? view.subviews.lazy.compactMap(field).first
        }
        try await untilSeen("over the search") {
            stage = try await RoomStage()
            try await waitUntil("the search") { field(self.stage.window) != nil }
            XCTAssertEqual(field(stage.window)?.becomeFirstResponder(), true)
            try await Task.sleep(for: .seconds(1))
            stage.app.open(.room(rid: RoomStage.rid))
            try await waitUntil("the room's page") { self.stage.page != nil }
            let page = try XCTUnwrap(stage.page)
            let watch = watch(page)
            try await waitUntil("the room") { self.stage.model?.phase == .open }
            room = try XCTUnwrap(stage.account.opened.last)
            try await stage.publish(Records.timeline(rows(0..<40)), in: room)
            try await still()
            XCTAssertFalse(watch.shots.contains { $0.hasButton } || page.isApart)
            let end = Watch.shot(page).composer
            let off = watch.shots.map { abs($0.composer - end) }.max() ?? 0
            XCTAssertLessThan(off, 0.6, "the composer was elsewhere")
            return watch
        }
    }

    func testAPhoneThatIsTurnedDuringTheSlide() async throws {
        let room = try await openRoom()
        _ = try await openThread(over: room)
        try await stage.openKeyboard()
        pages.popViewController(animated: true)
        try await stage.turn(.landscapeRight)
        try await still()
        for way in [UIInterfaceOrientationMask.landscapeRight, .portrait] {
            try await stage.turn(way)
            try await still()
            XCTAssertEqual(
                room.composer.frame.maxY, room.view.bounds.height - room.view.safeAreaInsets.bottom, accuracy: 0.5)
            XCTAssertTrue(room.hideButton.isHidden, "a button for no keyboard")
        }
        // iOS 27.3 can leave the guide where the thread's keyboard was, though none is on screen, until the next one.
        // Then it looks open to the test before it is, and the page follows a frame later.
        try await stage.openKeyboard()
        try await waitUntil("the composer on the keyboard") {
            !room.isApart && !room.hideButton.isHidden
                && abs(room.composer.frame.maxY - room.view.keyboardLayoutGuide.layoutFrame.minY) < 0.5
        }
    }
}
