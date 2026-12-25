import Foundation
import XCTest

@testable import RustketKit

/// A list that plays the screen: each line is 50 high, ten of them fill it. It shows and tells only what the test
/// says.
@MainActor
final class ScreenList {
    static let lines = 10
    private static let height: CGFloat = 50

    let room: RoomModel
    var place = ListOnScreen(isInKeyWindow: true, hasAppeared: true, isInTransition: false, isPresentedOver: false)
    /// The number of the last line on screen. That line stays the last one, whatever comes above it or below.
    private(set) var last: Int {
        get {
            let lines = room.view.lines
            return lines.lastIndex { $0.id == held.id } ?? min(held.index, lines.count - 1)
        }
        set { held = (room.view.lines.indices.contains(newValue) ? room.view.lines[newValue].id : nil, newValue) }
    }
    private var held: (id: String?, index: Int) = (nil, 0)
    /// The numbers of the targets it went to.
    private(set) var went: [Int] = []

    init(_ room: RoomModel) {
        self.room = room
        last = room.view.lines.count - 1
    }

    /// One layout as it is now.
    func lay(settled: Bool = true) {
        let lines = room.view.lines
        let last = last
        let shown = lines.indices.filter { $0 <= last && $0 > last - Self.lines }
        let standing = TimelineStanding(
            lines: shown.map { index in
                let bottom = 500 - CGFloat(last - index) * Self.height
                return TimelineStanding.Line(lines[index], top: bottom - Self.height, bottom: bottom)
            }, free: 0...500, isAtBottom: settled && last == lines.count - 1)
        room.reading.laidOut(
            RoomLayout(
                number: room.view.number, viewing: room.view.viewing, standing: standing, isSettled: settled,
                list: place))
    }

    /// The lines of the viewing that the app tells of are drawn, or it tells of none, as of a room that is only looked
    /// at.
    var isCurrent: Bool {
        let reporter = room.reading.reporter
        return !reporter.isVisible || room.header?.send == .notJoined || reporter.viewing == room.view.viewing
    }

    /// It stands still until it has laid out the lines of the viewing that began with it.
    func stand() async throws {
        lay()
        for _ in 0..<5 where !isCurrent {
            try await waitUntil("the next viewing", timeout: 30) { isCurrent }
            lay()
        }
        XCTAssertTrue(isCurrent, "one viewing after the other")
    }

    func toEnd() { last = room.view.lines.count - 1 }

    /// By so many lines; without a layout.
    func scroll(by lines: Int) { last = min(max(last + lines, Self.lines - 1), room.view.lines.count - 1) }

    /// The message is the last one on screen; without a layout.
    func put(_ id: String, file: StaticString = #filePath, line: UInt = #line) throws {
        last = try XCTUnwrap(index(id), "it is not loaded", file: file, line: line)
    }

    func index(_ id: String) -> Int? { room.view.lines.firstIndex { $0.id == TimelineLines.id(ofMessage: id) } }

    /// The messages on screen.
    var shown: [String] {
        let last = last
        return room.view.lines.enumerated().filter {
            $0.offset <= last && $0.offset > last - Self.lines && $0.element.isMessage
        }
        .map { TimelineLines.message(ofLine: $0.element.id) }
    }

    /// A finger moves it so far, line by line.
    func drag(to id: String) async throws {
        room.reading.touched()
        let goal = try XCTUnwrap(index(id), "it is not loaded")
        while last != goal {
            last += last < goal ? 1 : -1
            lay()
        }
        try await stand()
    }

    /// As `drag`, without a finger: no frame of it is settled, and it does not come to rest.
    func fling(to id: String, by step: Int = 5) throws {
        let goal = try XCTUnwrap(index(id), "it is not loaded")
        while last != goal {
            last = last < goal ? min(last + step, goal) : max(last - step, goal)
            lay(settled: false)
        }
    }

    /// Does what the model wants, frame by frame, and says that it is done.
    func go(file: StaticString = #filePath, line: UInt = #line) async throws {
        let target = try XCTUnwrap(room.reading.target, "nowhere to go", file: file, line: line)
        XCTAssertFalse(went.contains(target.number), "gone there already", file: file, line: line)
        went.append(target.number)
        let goal: Int
        switch target.place {
        case .newest: goal = room.view.lines.count - 1
        case .line(let id):
            let at = try XCTUnwrap(room.view.lines.firstIndex { $0.id == id }, "not drawn", file: file, line: line)
            // A quarter of the screen stays above it.
            goal = min(max(at + 7, Self.lines - 1), room.view.lines.count - 1)
        }
        while last != goal {
            last = last < goal ? min(last + 5, goal) : max(last - 5, goal)
            lay(settled: false)
        }
        room.reading.moved(target.number)
        try await stand()
    }
}
