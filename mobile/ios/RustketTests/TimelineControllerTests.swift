import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What the list of a room's messages does when something ends, is covered or is told twice.
@MainActor
final class TimelineControllerTests: XCTestCase {
    private var window: UIWindow!
    private var room: MadeRoom!

    override func tearDown() async throws {
        window?.leave()
        window = nil
        room = nil
    }

    private var list: UICollectionView { room.controller.view as! UICollectionView }

    private func open(
        _ numbers: Range<Int> = 100_000..<100_100, size: UIContentSizeCategory = .large
    ) async throws {
        room = MadeRoom(numbers)
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.traitOverrides.preferredContentSizeCategory = size
        window.rootViewController = UINavigationController(rootViewController: room.controller)
        window.isHidden = false
        try await waitUntil("the lines") { !self.list.visibleCells.isEmpty }
        try await still()
    }

    /// Until the list has stopped changing.
    private func still() async throws {
        var last = (CGFloat.nan, CGFloat.nan)
        try await waitUntil("a list at rest") {
            let now = (self.list.contentOffset.y, self.list.contentSize.height)
            defer { last = now }
            return now == last
        }
    }

    private var atTop: CGFloat { -list.adjustedContentInset.top }

    /// Lines get their heights on the way.
    private func scroll(to place: () -> CGFloat) {
        for _ in 1...8 {
            list.contentOffset.y = place()
            list.layoutIfNeeded()
        }
    }

    private func toTheEnd() {
        scroll { list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height }
    }

    private func end() throws -> CGFloat {
        let frame = try XCTUnwrap(TimelineRecorder.frame(of: room.controller))
        let last = try XCTUnwrap(frame.lines[try XCTUnwrap(room.rows.last).id], "the newest line is not on screen")
        return last.upperBound - frame.free.upperBound
    }

    /// Not whenever the same lines are drawn again.
    func testATapHoldsItsLineOnce() async throws {
        try await open()
        room.toggle(room.rows[room.rows.count - 3].id)
        toTheEnd()
        try await still()
        XCTAssertEqual(try end(), 0, accuracy: 1)
        room.controller.show(room.view, room.drawing, end: RoomEnd(more: L10n.mobile_room_encryption_later))
        try await still()
        let frame = try XCTUnwrap(TimelineRecorder.frame(of: room.controller))
        XCTAssertEqual(
            try XCTUnwrap(frame.lines["end.note"]).upperBound, frame.free.upperBound, accuracy: 1,
            "the list left its end")
    }

    /// The newest message is on screen to its end, and a tap opens it.
    func testATappedLineAtTheEndKeepsItsPlace() async throws {
        try await open()
        toTheEnd()
        try await still()
        let id = try XCTUnwrap(room.rows.last).id
        let top = try XCTUnwrap(TimelineRecorder.frame(of: room.controller)?.lines[id]).lowerBound
        room.toggle(id)
        try await still()
        let now = try XCTUnwrap(TimelineRecorder.frame(of: room.controller)?.lines[id]).lowerBound
        XCTAssertEqual(now, top, accuracy: 1)
        XCTAssertGreaterThan(try end(), 10)
    }

    /// Apple's audit of the text sizes goes back to a place from before, behind the end of lines that are lower now.
    func testAListThatIsScrolledPastItsEndComesBack() async throws {
        try await open()
        for past in [5, 1000] as [CGFloat] {
            toTheEnd()
            try await still()
            list.contentOffset.y += past
            window.layoutIfNeeded()
            try await still()
            XCTAssertEqual(try end(), 0, accuracy: 1, "\(past) points past the end")
        }
        // Whoever pulls it does so on purpose.
        room.controller.scrollViewWillBeginDragging(list)
        let end = list.contentOffset.y
        list.contentOffset.y = end + 50
        window.layoutIfNeeded()
        XCTAssertEqual(list.contentOffset.y, end + 50, accuracy: 1)
        room.controller.scrollViewDidEndDragging(list, willDecelerate: false)
    }

    /// VoiceOver stays on what a tap has changed, once.
    func testATapIsToldToVoiceOverOnce() async throws {
        try await open()
        var told: [UIView] = []
        Say.heard = { told.append($0) }
        defer { Say.heard = nil }
        let row = room.rows[room.rows.count - 2]
        room.toggle(row.id)
        XCTAssertEqual(told.count, 1)
        let item = try XCTUnwrap(
            (0..<list.numberOfItems(inSection: 0)).first { room.controller.line($0)?.id == row.id })
        XCTAssertTrue(told.first === list.cellForItem(at: IndexPath(item: item, section: 0)), "of another line")
        room.controller.show(room.view, room.drawing, end: RoomEnd())
        room.append()
        XCTAssertEqual(told.count, 1, "told again of the same tap")
    }

    /// The number is that of the lines whose top is on screen: with it a page is asked for.
    func testNewLinesAboveAreNotTakenForTheTopThatWasOnScreen() async throws {
        try await open()
        scroll { atTop }
        try await still()
        XCTAssertEqual(room.tops.last, room.view.number)
        // A layout is still to come when the page does.
        room.controller.view.setNeedsLayout()
        room.page()
        XCTAssertGreaterThan(list.contentOffset.y, atTop + 1000, "the new top is on screen")
        XCTAssertFalse(room.tops.contains(room.view.number), "told of a top that nobody sees")
        scroll { atTop }
        XCTAssertEqual(room.tops.last, room.view.number)
    }

    private func place(_ item: Int) throws -> CGFloat {
        let path = IndexPath(item: item, section: 0)
        return try XCTUnwrap(list.layoutAttributesForItem(at: path)).frame.minY - list.contentOffset.y
    }

    /// Leaves so much of the list free below its upper bar.
    private func leave(_ height: CGFloat) {
        let bars = list.adjustedContentInset.bottom - list.contentInset.bottom
        room.controller.cover(top: 0, bottom: list.bounds.height - list.adjustedContentInset.top - height - bars)
    }

    private func messagesInSight() throws -> Int {
        let frame = try XCTUnwrap(TimelineRecorder.frame(of: room.controller))
        return frame.lines.filter { $0.key.hasPrefix("m:") && $0.value.overlaps(frame.free) }.count
    }

    /// At the largest text there may be no message between what lies over the list.
    func testWithoutAMessageInSightTheListStays() async throws {
        try await open()
        let failed = TopState.failed(L10n.room_timeline_history_failed)
        for movement in [false, true] {
            (room.top, _) = (failed, room.show())
            scroll { atTop }
            leave(30)
            scroll { atTop }
            XCTAssertEqual(try messagesInSight(), 0)
            if movement { room.controller.scrollViewWillBeginDragging(list) }
            for (top, grows) in [(TopState.loading, false), (failed, true), (.start, false), (failed, true)] {
                let before = try place(1)
                room.top = top
                room.show()
                list.layoutIfNeeded()
                if grows { XCTAssertEqual(try place(1), before, accuracy: 1, "the first message moved") }
                XCTAssertLessThan(list.contentOffset.y, atTop + 300, "the list left its top")
                if !grows { scroll { atTop } }
            }
            let before = try place(1)
            leave(25)
            XCTAssertEqual(try place(1), before, accuracy: 1, "a bar moved the list")
            room.page()
            XCTAssertEqual(room.rows.count, movement ? 200 : 150)
            let first = try place(51)
            XCTAssertEqual(first, before, accuracy: 40, "a page moved the first message")
            if movement { room.controller.scrollViewDidEndDragging(list, willDecelerate: false) }
            leave(400)
        }
    }

    /// The reason at the end can be higher than the screen: whoever reads it is not taken away by a new message.
    func testAMessageAboveTheEndThatIsReadMovesNothing() async throws {
        try await open(size: .accessibilityExtraExtraExtraLarge)
        room.end = RoomEnd(
            reason: L10n.room_composer_block_read_only, more: L10n.mobile_room_encryption_later)
        room.show()
        toTheEnd()
        try await still()
        leave(100)
        let end = room.rows.count + 1
        scroll { list.contentOffset.y + (try! place(end)) - list.adjustedContentInset.top + 20 }
        try await still()
        XCTAssertEqual(try messagesInSight(), 0)
        let before = try place(end)
        XCTAssertEqual(before, list.adjustedContentInset.top - 20, accuracy: 1)
        room.append()
        list.layoutIfNeeded()
        XCTAssertEqual(try place(end + 1), before, accuracy: 1)
    }

    /// Of a number without other lines the list hears too.
    func testTheSameLinesUnderANewNumberAreToldUnderIt() async throws {
        try await open(100_000..<100_002)
        room.show()
        list.setNeedsLayout()
        list.layoutIfNeeded()
        XCTAssertEqual(room.tops.last, room.view.number)
    }

    /// A list without room asks for no page.
    func testACoveredListTellsNothingOfItsTop() async throws {
        try await open(100_000..<100_002)
        let told = room.tops.count
        XCTAssertGreaterThan(told, 0)
        room.controller.isCovered = true
        room.append()
        list.layoutIfNeeded()
        XCTAssertEqual(room.tops.count, told)
        room.controller.isCovered = false
        XCTAssertEqual(room.tops.last, room.view.number)
        XCTAssertGreaterThan(room.tops.count, told, "not told when it is back")
    }

    /// What a person reads stays, and no line keeps the height of the other letters. Of a line that goes on above the
    /// upper edge the same share stays above it: its words wrap anew.
    func testBoldText() async throws {
        for part in [2, 3, 4] as [CGFloat] {
            window?.leave()
            try await open(size: .extraExtraExtraLarge)
            scroll { list.contentSize.height / part }
            try await still()
            let before = try XCTUnwrap(TimelineRecorder.frame(of: room.controller))
            let edge = before.free.lowerBound
            let first = try XCTUnwrap(
                before.lines.filter { $0.key.hasPrefix("m:") && $0.value.upperBound > edge + 0.5 }
                    .min { $0.value.lowerBound < $1.value.lowerBound })
            let known = room.controller.heightsKnown
            XCTAssertGreaterThan(known, 0)
            window.traitOverrides.legibilityWeight = .bold
            window.layoutIfNeeded()
            XCTAssertLessThan(room.controller.heightsKnown, known, "heights of the other letters")
            try await still()
            let after = try XCTUnwrap(TimelineRecorder.frame(of: room.controller))
            XCTAssertEqual(after.free.lowerBound, edge)
            let now = try XCTUnwrap(after.lines[first.key])
            func height(_ line: ClosedRange<CGFloat>) -> CGFloat { line.upperBound - line.lowerBound }
            let above = edge - first.value.lowerBound
            let wanted = above > 0 ? above / height(first.value) * height(now) : above
            print(
                "timeline: bold 1/\(part): \(height(first.value)) high, then \(height(now)), \(above) above, then "
                    + "\(edge - now.lowerBound), by the rule \(wanted)")
            XCTAssertEqual(edge - now.lowerBound, wanted, accuracy: 1)
        }
    }

    /// Something that goes on for good must not hold the list for good.
    func testAnotherSizeHoldsTheListForAWhileOnly() async throws {
        try await open()
        scroll { list.contentSize.height / 2 }
        window.traitOverrides.preferredContentSizeCategory = .extraLarge
        window.layoutIfNeeded()
        var (held, free) = (0, 0)
        try await waitUntil("a list that can be moved") {
            // Something of it changes in every frame.
            self.room.append()
            let place = self.list.contentOffset.y - 5
            self.list.contentOffset.y = place
            self.list.setNeedsLayout()
            self.window.layoutIfNeeded()
            if abs(self.list.contentOffset.y - place) < 1 { free += 1 } else { (held, free) = (held + 1, 0) }
            return free == 5
        }
        XCTAssertGreaterThan(held, 5, "it was never held")
    }

    /// The end of a scroll to the top that a finger stops is never told.
    func testAMovementWithoutAnEndEnds() async throws {
        try await open()
        for begin in [
            { self.room.controller.scrollViewWillBeginDragging(self.list) },
            { _ = self.room.controller.scrollViewShouldScrollToTop(self.list) },
        ] {
            begin()
            XCTAssertNotEqual(room.controller.movement, .none)
            try await waitUntil("its end") { self.room.controller.movement == .none }
        }
    }

    func testATapOnTheStatusBarAtTheTopBeginsNothing() async throws {
        try await open()
        scroll { atTop }
        try await still()
        XCTAssertFalse(room.controller.scrollViewShouldScrollToTop(list))
        XCTAssertEqual(room.controller.movement, .none)
        toTheEnd()
        XCTAssertTrue(room.controller.scrollViewShouldScrollToTop(list))
        XCTAssertEqual(room.controller.movement, .app)
    }

    /// Between two sizes the lines stand nowhere: how they stood before is told.
    func testAListThatLeavesWhileItsSizeChangesTellsHowItStood() async throws {
        try await open()
        scroll { list.contentSize.height / 2 }
        try await still()
        room.controller.viewWillDisappear(false)
        let before = room.left.last?.0
        XCTAssertNotNil(before)
        window.traitOverrides.preferredContentSizeCategory = .accessibilityExtraExtraExtraLarge
        window.layoutIfNeeded()
        list.contentOffset.y += 700
        room.controller.viewWillDisappear(false)
        XCTAssertEqual(room.left.count, 2)
        XCTAssertTrue(room.left.last?.0 == before, "it stands elsewhere")
    }

    /// The edges beside the camera are no insets of the list: UIKit does not lay it out again for them.
    func testTheLinesGoBesideAnEdgeThatGrows() async throws {
        try await open()
        let before = try XCTUnwrap(list.visibleCells.first).frame
        room.controller.additionalSafeAreaInsets.left = 40
        window.layoutIfNeeded()
        let after = try XCTUnwrap(list.visibleCells.first).frame
        XCTAssertEqual(after.minX, before.minX + 40)
        XCTAssertEqual(after.width, before.width - 40)
    }
}
