import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The page around the list and the field: who tells the list what is covered, what counts as read, and its end.
final class WritingPageTests: WritingTestCase {
    /// The messages that the reading was told of as seen since the last look.
    private var read: Set<String> = []

    private func listen() {
        room.controller.witness.looked = { [unowned self] layout in
            guard layout.isSettled, RoomOnScreen.holds(isOpen: true, isInFront: true, list: layout.list) else { return }
            read.formUnion(VisibleRows.of(layout.standing).map(\.id))
        }
    }

    // 1c

    /// SwiftUI says the same numbers at each of its updates.
    func testTheSameNumbersMoveNothing() async throws {
        try await open()
        page.cover(top: 30, bottom: 20)
        try await rest()
        for step in [openKeyboard, closeKeyboard] {
            recorder.clear()
            recorder.beforeFrame = { [unowned self] in page.cover(top: 30, bottom: 20) }
            try await step()
            let last = try XCTUnwrap(room.rows.last).id
            let away = recorder.frames.map { frame in
                frame.list.lines[last].map { abs($0.upperBound - frame.composer.lowerBound + 20) } ?? .infinity
            }
            print("writing: 1c the same numbers in each frame: away \(away.max() ?? -1) pt in \(away.count) frames")
            XCTAssertLessThanOrEqual(away.max() ?? .infinity, 1)
            XCTAssertGreaterThan(Set(recorder.frames.map { $0.composer.lowerBound.rounded() }).count, 5)
        }
        XCTAssertEqual(list.contentInset.top, 30)
        XCTAssertEqual(list.contentInset.bottom, page.composer.bounds.height + 20)
    }

    /// The edge of iOS 26 ends above a strip that stands below the bar.
    func testNoWordsBetweenTheBarAndAStrip() async throws {
        try await open()
        func isCovered() -> Bool {
            let end = page.view.safeAreaInsets.top
            return page.view.subviews.contains { view in
                view is UIVisualEffectView && !view.isHidden && view.frame.minY == 0 && abs(view.frame.maxY - end) < 0.5
            }
        }
        page.cover(top: 30, bottom: 0)
        try await rest()
        if #available(iOS 27, *) { XCTAssertFalse(isCovered()) } else { XCTAssertTrue(isCovered()) }
        page.cover(top: 0, bottom: 0)
        try await rest()
        XCTAssertFalse(isCovered())
    }

    // 9b

    func testWhatIsCoveredIsNotRead() async throws {
        try await open {
            $0.lines = 1
            $0.hasFile = false
        }
        try await openKeyboard()
        list.contentOffset.y -= 100
        try await rest()
        listen()
        room.append()
        try await rest()
        let new = try XCTUnwrap(room.rows.last).id
        let place = try XCTUnwrap(now().list.lines[new])
        XCTAssertGreaterThan(place.lowerBound, try now().composer.lowerBound, "it is not under the keyboard")
        XCTAssertFalse(read.isEmpty, "nothing was told at all")
        XCTAssertFalse(read.contains(new), "read under the keyboard")
        list.contentOffset.y += place.upperBound - (try now().composer.lowerBound)
        try await waitUntil("it is read above the composer") { self.read.contains(new) }

        // Seen, then covered.
        try await closeKeyboard()
        list.contentOffset.y -= 150
        try await rest()
        let low = try XCTUnwrap(
            now().list.lines.filter { $0.key.hasPrefix("m:") }.max { $0.value.lowerBound < $1.value.lowerBound }?.key)
        try await openKeyboard()
        read = []
        room.change(try XCTUnwrap(room.rows.first).id) { $0.lines += 1 }
        try await waitUntil("something is told") { !self.read.isEmpty }
        try await rest()
        XCTAssertGreaterThan(try XCTUnwrap(now().list.lines[low]).lowerBound, try now().composer.lowerBound)
        XCTAssertFalse(read.contains(low), "read under the keyboard")
    }

    // The home indicator

    func testTheHomeIndicatorCountsOnce() async throws {
        try await open()
        for turned in [false, true] {
            if turned { try await turn(.landscapeRight) }
            for isOpen in [false, true] {
                if isOpen { try await openKeyboard() }
                let home = page.view.safeAreaInsets.bottom
                XCTAssertGreaterThan(home, 0, "a phone without a home indicator")
                let frame = try now()
                let end = page.view.bounds.height - (isOpen ? page.view.keyboardLayoutGuide.layoutFrame.height : home)
                XCTAssertEqual(frame.composer.upperBound, end, accuracy: 0.5)
                XCTAssertEqual(
                    list.adjustedContentInset.bottom, page.view.bounds.height - frame.composer.lowerBound, accuracy: 0.5
                )
                let last = try XCTUnwrap(frame.list.lines[XCTUnwrap(room.rows.last).id])
                XCTAssertEqual(last.upperBound, frame.composer.lowerBound, accuracy: 1)
            }
            try await closeKeyboard()
        }
    }

    /// A phone that was turned has another width, and a keyboard that is not there needs no button.
    func testTheFieldAfterATurn() async throws {
        try await open()
        for to in [UIInterfaceOrientationMask.landscapeRight, .portrait] {
            try await turn(to)
            XCTAssertTrue(page.hideButton.isHidden, "a button for a keyboard that never was")
        }
        try await openKeyboard()
        field.insertText(String(repeating: "some words ", count: 9))
        try await closeKeyboard()
        let upright = field.bounds.height
        for to in [UIInterfaceOrientationMask.landscapeRight, .portrait] {
            try await turn(to)
            XCTAssertTrue(page.hideButton.isHidden, "a button for no keyboard")
            let whole = field.sizeThatFits(CGSize(width: field.bounds.width, height: .infinity)).height
            XCTAssertEqual(field.bounds.height, whole.rounded(.up), accuracy: 1, "the field has another width's height")
        }
        XCTAssertEqual(field.bounds.height, upright)
    }

    // The life of the page

    func testTheListHearsOfItsPage() async throws {
        try await open()
        let witness = room.controller.witness
        let stack = try XCTUnwrap(page.navigationController)
        XCTAssertEqual(witness.told?.hasAppeared, true)
        XCTAssertEqual(room.left.count, 0)
        stack.pushViewController(UIViewController(), animated: false)
        try await waitUntil("the list is told that it goes") { witness.told?.hasAppeared == false }
        XCTAssertEqual(room.left.count, 1)
        stack.popViewController(animated: false)
        try await waitUntil("the list is told that it is back") { witness.told?.hasAppeared == true }
        XCTAssertEqual(room.left.count, 1)
    }

    /// A page that stays would keep the room's messages. Its field does stay, with its text: UIKit holds the one that
    /// had the keyboard last until another gets it, a plain `UITextView` too.
    func testNothingKeepsAClosedPage() async throws {
        try await open()
        try await openKeyboard()
        field.insertText("some words")
        try await closeKeyboard()
        weak var gone = page
        weak var list = page.timeline
        recorder.stop()
        window.leave()
        (window, room, page, recorder) = (nil, nil, nil, nil)
        try await waitUntil("the page goes") { gone == nil && list == nil }
    }
}
