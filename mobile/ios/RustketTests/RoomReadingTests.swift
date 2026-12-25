import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What the list tells of its lines while it moves and changes.
final class RoomReadingTests: RoomReadingTestCase {
    func testWhatStandsThereAtTheOpeningIsTold() async throws {
        try await open(Records.timeline(rows(0..<60)))
        try await expectTold("opened")
        XCTAssertTrue(told.contains("59"))
        XCTAssertLessThan(told.count, 40, "more than fits on a phone")
        XCTAssertEqual(room.calls.first, "visible", "told before it was shown")
    }

    /// Nothing moves, nothing looks another way, and a list at rest tells of it all the same.
    func testTheSameLinesWithAnotherNumber() async throws {
        let timeline = Records.timeline(rows(0..<60))
        try await open(timeline)
        let (seen, count, place) = (try seen(), tellings, list.contentOffset.y)
        room.beginViewing()
        try room.publish(timeline)
        try await waitUntil("told") { self.tellings > count }
        try await expectTold("the same lines")
        XCTAssertEqual(tellings, count + seen.count)
        XCTAssertEqual(list.contentOffset.y, place)
        XCTAssertEqual(room.count("visible"), 1)
        XCTAssertFalse(room.calls.contains { $0.hasPrefix("late") })
    }

    /// The strip and the bar lie over the first lines, the typing line and the line at the end over the last ones.
    func testNothingUnderTheBarsIsTold() async throws {
        stage = try await RoomStage()
        try stage.connect(.offline)
        room = try await stage.open(Records.timeline(rows(0..<60, lines: 2), more: true, reading: .olderMessages))
        try await rest()
        try await expectTold("under the bars")
        let bar = try XCTUnwrap(Ear.element("bar.read", in: stage.window), "no bar").object.accessibilityFrame
        let bottom = try XCTUnwrap(Ear.element("room.bottom", in: stage.window)).object.accessibilityFrame
        XCTAssertNotNil(Ear.element("strip.0", in: stage.window))
        let lines = try stage.now().lines
        for id in told {
            let line = try XCTUnwrap(lines["m:\(id)"])
            let half = (line.lowerBound + line.upperBound) / 2
            XCTAssertGreaterThanOrEqual(half + 1, bar.maxY, "a line under the bar")
            XCTAssertLessThanOrEqual(half - 1, bottom.minY, "a line under the lower end")
        }
        XCTAssertEqual(try stage.now().free.lowerBound, bar.maxY, accuracy: 1.5)
    }

    func testAFlingTellsNothingUntilItRests() async throws {
        try await open(unread(0..<200))
        let (before, count) = (told, tellings)
        stage.recorder?.clear()
        beginFling()
        try await scroll(by: -80, frames: 40)
        XCTAssertEqual(tellings, count, "told in the fling")
        let passed = try XCTUnwrap(stage.recorder).frames.map(seen).reduce(into: Set()) { $0.formUnion($1) }
        controller.scrollViewDidEndDecelerating(list)
        try await expectTold(before: before, "after the fling")
        XCTAssertGreaterThan(passed.subtracting(toldEver).count, 10, "what flew past was told")
    }

    /// A finger that lies on a list which still moves reads nothing; one that moves it reads.
    func testAFingerCatchesAFling() async throws {
        try await open(unread(0..<200))
        let count = tellings
        beginFling()
        try await scroll(by: -80, frames: 20)
        controller.scrollViewWillBeginDragging(list)
        try await scroll(by: -30, finger: 0, frames: 10)
        XCTAssertEqual(tellings, count, "told while the fling goes on under the finger")
        let before = told
        stage.recorder?.clear()
        try await scroll(by: -10, finger: 10, frames: 60)
        XCTAssertGreaterThan(tellings, count, "nothing told under the finger")
        let passed = try XCTUnwrap(stage.recorder).frames.map(seen).reduce(into: Set()) { $0.formUnion($1) }
        letGo()
        try await expectTold(before: before.union(passed), "after the finger")
        XCTAssertGreaterThan(passed.intersection(told).count, try seen().count, "only the last page was told")
    }

    /// It is announced as a finger, and the list goes much further.
    func testTheScrollIndicatorReadsNothing() async throws {
        try await open(unread(0..<200))
        let (before, count) = (told, tellings)
        controller.scrollViewWillBeginDragging(list)
        try await scroll(by: -60, finger: -4, frames: 40)
        XCTAssertEqual(tellings, count)
        letGo()
        try await expectTold(before: before, "where it was let go")
    }

    /// As VoiceOver turns a page: nobody announces it.
    func testAPageThatNobodyAnnounces() async throws {
        try await open(unread(0..<200))
        let (before, place) = (toldEver, list.contentOffset.y)
        let count = tellings
        list.setContentOffset(CGPoint(x: 0, y: place - 600), animated: true)
        try await waitUntil("half of it") { abs(self.list.contentOffset.y - place) > 200 }
        XCTAssertEqual(tellings, count, "told on its way")
        try await expectTold(before: before, "the other page")
        XCTAssertGreaterThan(try seen().subtracting(before).count, 2)
    }

    func testATapOnTheStatusBarReadsNothingOnItsWay() async throws {
        for isStopped in [false, true] {
            try await open(unread(0..<200))
            let (first, count) = (toldEver, tellings)
            XCTAssertTrue(controller.scrollViewShouldScrollToTop(list))
            try await scroll(by: -90, frames: 30)
            XCTAssertEqual(tellings, count, "told on its way")
            if isStopped {
                // Nobody tells its end then.
                controller.scrollViewWillBeginDragging(list)
                letGo()
            } else {
                controller.scrollViewDidScrollToTop(list)
            }
            try await rest()
            try await expectTold("where it ended")
            XCTAssertTrue(toldEver.subtracting(first).subtracting(try seen()).isEmpty, "told on its way")
            XCTAssertEqual(room.count("visible"), 2, "a viewing of its own")
            try await stage.close()
            stage = nil
        }
    }

    func testAStatusBarScrollWithoutAnEndIsOverAllTheSame() async throws {
        try await open(unread(0..<200))
        XCTAssertTrue(controller.scrollViewShouldScrollToTop(list))
        try await scroll(by: -90, frames: 10)
        try await waitUntil("its end") { self.room.count("visible") == 2 }
        try await expectTold("where it stands")
    }

    func testATurnTellsOnlyWhatStandsBeforeAndAfter() async throws {
        try await open(unread(0..<200))
        beginFling()
        try await scroll(by: -80, frames: 20)
        controller.scrollViewDidEndDecelerating(list)
        try await rest()
        for way in [UIInterfaceOrientationMask.landscapeRight, .portrait] {
            let before = toldEver
            let hidden = room.count("hidden")
            try await stage.turn(way)
            XCTAssertGreaterThan(room.count("hidden"), hidden, "shown while the phone turns")
            try await expectTold(before: before, "after a turn")
        }
    }

    func testAnotherTextSizeTellsOnlyWhatStandsBeforeAndAfter() async throws {
        try await open(unread(0..<200))
        for size in [UIContentSizeCategory.accessibilityExtraExtraExtraLarge, .extraSmall] {
            let before = toldEver
            stage.window.traitOverrides.preferredContentSizeCategory = size
            try await stage.frames(30)
            try await expectTold(before: before, "after another size")
        }
    }

    /// What is held stays where it is, also under a finger; what the row pushes away is not told.
    func testARowAboveThatGrows() async throws {
        let timeline = unread(0..<60)
        try await open(timeline)
        beginFling()
        try await scroll(by: -80, frames: 10)
        controller.scrollViewDidEndDecelerating(list)
        try await rest()
        let before = toldEver
        var changed = timeline.rows
        let top = try XCTUnwrap(try seen().compactMap(Int.init).min())
        changed[top - 1] = Records.message(
            "\(top - 1)", at: Int64(top - 1) * 1000, revision: 2,
            body: RowRecords.plain(String(repeating: "many words ", count: 200)),
            follows: changed[top - 1].followsPrevious)
        try await stage.publish(timeline.with(rows: changed), in: room)
        try await expectTold(before: before, "after a row above has grown")
    }

    /// While a page comes above, the offset jumps, and the lines under the finger do not.
    func testAPageAboveIsNoMovement() async throws {
        let timeline = Records.timeline(rows(100..<200), more: true)
        try await open(timeline)
        controller.scrollViewWillBeginDragging(list)
        try await scroll(by: -10, finger: 10, frames: 5)
        var (settled, frames) = (0, 0)
        let old = controller.witness.finger
        // A finger that goes on, exactly with the list.
        var place: CGFloat = 200
        controller.witness.finger = { place }
        controller.witness.heard = { isSettled in
            frames += 1
            if isSettled { settled += 1 }
        }
        let recorder = try XCTUnwrap(stage.recorder)
        recorder.beforeFrame = { [unowned self] in
            list.contentOffset.y -= 3
            place += 3
        }
        try await stage.frames(5)
        (settled, frames) = (0, 0)
        try await stage.publish(timeline.with(rows: rows(0..<200)), in: room)
        recorder.beforeFrame = nil
        controller.witness.finger = old
        XCTAssertGreaterThan(frames, 20)
        XCTAssertLessThanOrEqual(frames - settled, 2, "the page counted as a movement")
        letGo()
    }
}
