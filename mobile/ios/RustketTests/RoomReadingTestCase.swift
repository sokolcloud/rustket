import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What of a room is told as seen, by the real page over a core that only listens. Where the lines stand is measured
/// on the window each time, before it is compared with what was told. No failure names a message.
@MainActor
class RoomReadingTestCase: XCTestCase {
    var stage: RoomStage!
    var room: FakeRoom!

    override func setUp() async throws { try Ear.listen() }

    override func tearDown() async throws {
        (Say.heard, Say.said, Say.standing) = (nil, nil, nil)
        try await stage?.close()
        (stage, room) = (nil, nil)
    }

    var list: UICollectionView { stage.controller!.view as! UICollectionView }
    var controller: TimelineController { stage.controller! }

    func rows(_ numbers: Range<Int>, lines: Int? = nil) -> [MessageRow] {
        numbers.map { number in
            let words = String(repeating: "some words ", count: lines.map { $0 * 4 } ?? 1 + number % 7 * 3)
            return Records.message(
                "\(number)", at: Int64(number) * 1000, body: RowRecords.plain("\(number) \(words)"),
                follows: number % 3 != 0)
        }
    }

    /// A room whose first message is the first unread one.
    func unread(_ rows: [MessageRow], version: UInt64 = 1) -> TimelineSnapshot {
        Records.timeline(rows, reading: .firstUnread, first: rows.first?.id, version: version)
    }

    func unread(_ numbers: Range<Int>) -> TimelineSnapshot { unread(rows(numbers)) }

    func open(
        _ timeline: TimelineSnapshot, _ size: UIContentSizeCategory = .large, clock: ModelClock = .system
    ) async throws {
        stage = try await RoomStage(size: size, clock: clock)
        room = try await stage.open(timeline)
        try await rest()
    }

    // What was told

    /// All of them, also of earlier viewings.
    var toldEver: Set<String> { Set(room.calls.filter { $0.hasPrefix("shown ") }.map { String($0.dropFirst(6)) }) }

    /// In the viewing that the core is in.
    var told: Set<String> { room.isShown ? Set(room.viewings.last ?? []) : [] }

    /// All that the core was asked, but for what a menu or a sheet over the list shows: their questions run beside the
    /// list, and on a slow Mac one is noted after what the list told later.
    var asked: [String] { room.calls.filter { !$0.hasPrefix("actions ") && !$0.hasPrefix("who ") } }

    var tellings: Int { room.calls.count { $0.hasPrefix("shown ") } }

    // Where the lines stand

    /// The messages of which half is seen, or as much as half of what is free.
    func seen(_ frame: TimelineRecorder.Frame) -> Set<String> {
        let area = frame.free.upperBound - frame.free.lowerBound
        return Set(
            frame.lines.filter { id, line in
                let height = line.upperBound - line.lowerBound
                let inside = min(line.upperBound, frame.free.upperBound) - max(line.lowerBound, frame.free.lowerBound)
                return id.hasPrefix("m:") && inside > 0 && inside >= min(height, area) / 2
            }.keys.map { String($0.dropFirst(2)) })
    }

    func seen() throws -> Set<String> { seen(try stage.now()) }

    /// Until nothing moves and nothing more is told.
    func rest() async throws {
        var last = (CGFloat.nan, CGFloat.nan, -1)
        var same = 0
        try await waitUntil("a list at rest") {
            let now = (self.list.contentOffset.y, self.list.contentSize.height, self.room.calls.count)
            same = now == last && self.list.window != nil ? same + 1 : 0
            last = now
            return same == 40
        }
    }

    /// What stands there is what was told in this viewing, but for what was there before it.
    func expectTold(before: Set<String> = [], _ what: String, line: UInt = #line) async throws {
        try await rest()
        let seen = try seen()
        XCTAssertGreaterThan(seen.count, 0, "\(what): nothing stands there", line: line)
        XCTAssertTrue(seen.isSubset(of: told), "\(what): \(seen.subtracting(told).count) seen, not told", line: line)
        let more = told.subtracting(seen).subtracting(before)
        XCTAssertTrue(more.isEmpty, "\(what): \(more.count) told, not seen", line: line)
    }

    // Movements

    /// Scrolls before each frame; `finger`: how far the finger goes meanwhile, nil: there is none.
    func scroll(by step: CGFloat, finger: CGFloat? = nil, frames count: Int, each: (() -> Void)? = nil) async throws {
        var number = 0
        var place: CGFloat = 400
        controller.witness.finger = { finger == nil ? nil : place }
        let recorder = try XCTUnwrap(stage.recorder)
        recorder.beforeFrame = { [unowned self] in
            guard number < count else { return }
            number += 1
            each?()
            list.contentOffset.y += step
            place += finger ?? 0
        }
        try await waitUntil("the scroll", timeout: 30) { number == count }
        recorder.beforeFrame = nil
    }

    /// A finger moves the list, back in time, at so many points a second, however long the frames are.
    func drag(speed: Double, frames count: Int) async throws {
        var (number, place, last) = (0, CGFloat(400), CACurrentMediaTime())
        controller.witness.finger = { place }
        let recorder = try XCTUnwrap(stage.recorder)
        recorder.beforeFrame = { [unowned self] in
            guard number < count else { return }
            number += 1
            let now = CACurrentMediaTime()
            let way = speed * (now - last)
            last = now
            list.contentOffset.y -= way
            place += way
        }
        try await waitUntil("the drag", timeout: 30) { number == count }
        recorder.beforeFrame = nil
    }

    func beginFling() {
        controller.scrollViewWillBeginDragging(list)
        controller.scrollViewDidEndDragging(list, willDecelerate: true)
    }

    func letGo() {
        controller.witness.finger = { nil }
        controller.scrollViewDidEndDragging(list, willDecelerate: false)
    }
}
