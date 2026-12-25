import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The first unread message is far above the end where the room opens. What a finger does with the list frame by frame
/// goes through `SettledRule`, as in the app.
@MainActor
final class FlickedPastTests: TimelineFlowTestCase {
    private static let row: CGFloat = 60
    private static let first = "demo-long-h280"

    private var room: RoomModel!
    private var list: ScreenList!
    private var rule = SettledRule()
    private var time: TimeInterval = 0
    private var offset: CGFloat = 0
    private var finger: CGFloat = 0

    override func tearDown() async throws {
        (list, room) = (nil, nil)
        try await super.tearDown()
    }

    /// At the end, with the pages up to above the first unread message.
    private func open() async throws {
        try await start()
        room = try await read("demo-long")
        list = ScreenList(room)
        try await list.stand()
        while list.index("demo-long-h240") == nil {
            let before = messages(room).count
            room.topReached(room.view.number)
            try await waitUntil("the next page", timeout: 30) {
                messages(room).count > before && room.top != .loading
            }
        }
        (rule, time, offset, finger) = (SettledRule(), 0, 10_000, 200)
    }

    /// The list goes up by so many points, in a sixtieth of a second.
    private func frame(_ way: CGFloat, underFinger: Bool) async throws {
        // Time for what the frame before has told.
        try await Task.sleep(for: .milliseconds(16))
        let rows = Int((10_000 - offset + way) / Self.row) - Int((10_000 - offset) / Self.row)
        list.scroll(by: -rows)
        time += 1.0 / 60
        offset -= way
        if underFinger { finger += way }
        let frame = SettledRule.Frame(
            time: time, offset: offset, finger: underFinger ? finger : nil, isMovedByApp: false)
        list.lay(settled: rule.next(frame))
    }

    private func marks() async throws -> Int {
        try await list.stand()
        try await quietWindow(1)
        return try await mock.reads().filter { $0.rid == room.rid }.count
    }

    /// The fling of one flick is caught when the message is on screen. The next one moves the list for so many frames
    /// and lets go.
    private func flick(_ frames: Int) async throws {
        try await open()
        while !list.shown.contains(Self.first) { try await frame(120, underFinger: false) }
        room.reading.touched()
        try await frame(0, underFinger: true)
        for _ in 0..<frames { try await frame(120, underFinger: true) }
        for _ in 0..<20 { try await frame(120, underFinger: false) }
        XCTAssertFalse(list.shown.contains(Self.first), "still on screen")
        let marks = try await marks()
        XCTAssertEqual(marks, 0, "marked by a flick of \(frames) frames")
    }

    func testAFlickOfTwoFrames() async throws { try await flick(2) }

    func testAFlickOfFourFrames() async throws { try await flick(4) }

    func testAFlickOfSixFrames() async throws { try await flick(6) }

    /// Past the same message, at 600 points a second.
    func testASlowDragReadsIt() async throws {
        try await open()
        while !list.shown.contains(Self.first) { try await frame(120, underFinger: false) }
        room.reading.touched()
        try await frame(0, underFinger: true)
        while list.shown.contains(Self.first) { try await frame(10, underFinger: true) }
        let marks = try await marks()
        XCTAssertEqual(marks, 1, "marked by a slow drag")
    }
}
